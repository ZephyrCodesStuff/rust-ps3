//! Cell SPU SIMD matmul offloader for `tiny-llm` (PlayStation 3).
//!
//! Spawns up to 5 persistent Raw SPUs running a compile-time assembled
//! [`spu_program!`] kernel featuring:
//! - **Zero bulk PPU MMIO copies**: SPUs fetch `x`/`x_q`/`x_s` via `MFC_GET_CMD`
//!   and write finished `xout` slices directly back to XDR RAM via `MFC_PUT_CMD`.
//! - **Double-buffered MFC DMA** (ping-pong buffers on tags 0 & 1) to overlap
//!   XDR RAM weight fetches with SPU SIMD compute.
//! - **4-accumulator latency-hidden SIMD** in the `Q8_0` inner loop (`lqd` +
//!   `shufb` + `xsbh` + `mpy` + `mpyhha`) to avoid Cell SPU in-order stalls.
//! - **4-float packed `LS_OUT_BUF`** (up to 16,384 rows per SPU = 81,920 rows
//!   in a single dispatch).

#![cfg(target_os = "ps3")]

use core::ptr;
use core::sync::atomic::{compiler_fence, Ordering};

use ps3_macros::spu_program;
use ps3_sys::syscalls::raw::{sys_raw_spu_create, sys_raw_spu_destroy, sys_spu_initialize};

use crate::gguf::Block32;

const RAW_SPU_BASE_ADDR: usize = 0xE000_0000;
const RAW_SPU_OFFSET: usize = 0x0010_0000;
const RAW_SPU_PROB_OFFSET: usize = 0x0004_0000;

const SPU_OUT_MBOX: usize = 0x4004;
const SPU_IN_MBOX: usize = 0x400C;
const SPU_MBOX_STAT: usize = 0x4014;
const SPU_RUNCNTL: usize = 0x401C;
const SPU_STATUS: usize = 0x4024;
const SPU_NPC: usize = 0x4034;

const LS_JOB_0: usize = 0x01000;
const LS_JOB_1: usize = 0x01010;
const LS_JOB_2: usize = 0x01020;
const LS_MASK_HI: usize = 0x01030;
const LS_MASK_LO: usize = 0x01040;
const LS_X_BUF: usize = 0x02000;
const LS_XS_BUF: usize = 0x0A000;
// Ping-pong DMA buffers:
//   W_A = 0x10000 (16 KiB), W_B = 0x14000 (16 KiB)
//   WS_A = 0x18000 (16 KiB), WS_B = 0x1C000 (16 KiB)
const LS_OUT_BUF: usize = 0x20000; // 64 KiB = 16,384 packed f32 outputs

const MAX_X_BYTES: usize = 16 * 1024;
const MAX_XS_BYTES: usize = 8 * 1024;
const MAX_W_TILE_BYTES: usize = 16 * 1024;
const MAX_WS_TILE_BYTES: usize = 16 * 1024 - 32;
const MAX_ROWS_PER_SPU_BATCH: usize = 16_384;

const MODE_F32: u32 = 0;
const MODE_Q8: u32 = 1;
const MODE_EXIT: u32 = 2;

const MASK_HI_BYTES: [u8; 16] = [
    0x80, 0, 0x80, 1, 0x80, 2, 0x80, 3, 0x80, 4, 0x80, 5, 0x80, 6, 0x80, 7,
];
const MASK_LO_BYTES: [u8; 16] = [
    0x80, 8, 0x80, 9, 0x80, 10, 0x80, 11, 0x80, 12, 0x80, 13, 0x80, 14, 0x80, 15,
];

/// Compile-time assembled Cell SPU kernel supporting both `F32` and `Q8_0`
/// matrix-vector multiplication with full EIB MFC DMA (`GET_CMD` for inputs &
/// weights, `PUT_CMD` for outputs).
const MATMUL_KERNEL: &[u8] = &spu_program! {
        // Permanent constants loaded once at startup.
        fsmbi   r49, 0x000F;       // slot-3 byte mask (0x00000000_00000000_00000000_FFFFFFFF)
        lqa     r50, 0x1030;       // MASK_HI_BYTES
        lqa     r51, 0x1040;       // MASK_LO_BYTES
        ila     r52, 0x02000;      // LS_X_BUF
        ila     r53, 0x0A000;      // LS_XS_BUF
        ila     r54, 0x10000;      // LS_W_A (toggle ^= 0x4000 -> LS_W_B = 0x14000)
        ila     r55, 0x18000;      // LS_WS_A (toggle ^= 0x4000 -> LS_WS_B = 0x1C000)
        ila     r56, 0x20000;      // LS_OUT_BUF (64 KiB)
        ila     r57, 0x04000;      // 16 KiB stride XOR mask & max PUT chunk
        il      r58, 1;            // Done mailbox signal & tag 0 mask
        il      r59, 0x40;         // MFC_GET_CMD
        il      r85, 0;            // Zero constant (eah = 0, tag 0)
        il      r86, 2;            // DMA tag 2 (for x / x_s GET)
        il      r87, 4;            // DMA tag 2 mask (1 << 2)
        il      r88, 0x20;         // MFC_PUT_CMD

    main_loop:
        // Sleep on inbound mailbox until PPU dispatches a job.
        rdch    r3, SPU_RdInMbox;

        // JOB_0 = [mode, n_rows, bpr_or_row_bytes, rows_per_tile]
        lqa     r4, 0x1000;
        mov     r10, r4;           // mode
        rotqbyi r11, r4, 4;        // rows_remaining
        rotqbyi r12, r4, 8;        // row_bytes (F32) or bpr (Q8_0)
        rotqbyi r13, r4, 12;       // rows_per_tile

        // JOB_1 = [w_ea_lo, ws_ea_lo, x_ea_lo, xs_ea_lo] (all PS3 user EAs have eah = 0)
        lqa     r5, 0x1010;
        mov     r15, r5;           // w_ea_lo
        rotqbyi r17, r5, 4;        // ws_ea_lo
        rotqbyi r80, r5, 8;        // x_ea_lo
        rotqbyi r81, r5, 12;       // xs_ea_lo

        // JOB_2 = [out_ea_lo, x_dma_bytes, xs_dma_bytes, 0]
        lqa     r7, 0x1020;
        mov     r82, r7;           // out_ea_lo (0 = PPU reads via MMIO)
        rotqbyi r83, r7, 4;        // x_dma_bytes (0 = already in LS_X_BUF)
        rotqbyi r84, r7, 8;        // xs_dma_bytes (0 = already in LS_XS_BUF)

        shli    r79, r11, 2;       // out_total_bytes = n_rows * 4 (for PUT_CMD)
        mov     r18, r56;          // out_ptr = LS_OUT_BUF
        il      r40, 0;            // out_quad accumulator
        il      r41, 0;            // out_slot (0..3)

        // Kick SPU-side MFC GET for x / x_q on tag 2 (if x_dma_bytes != 0)
        brz     r83, skip_x_dma;
        mfc_dma r52, r85, r80, r83, r86, r59;

    skip_x_dma:
        // Kick SPU-side MFC GET for x_s on tag 2 (if xs_dma_bytes != 0)
        brz     r84, no_xs_dma;
        andi    r31, r81, -16;     // xs_ea_aligned
        andi    r32, r81, 15;      // xs_lead
        a       r78, r53, r32;     // xs_base_ptr = LS_XS_BUF + xs_lead
        a       r33, r32, r84;
        ai      r33, r33, 15;
        andi    r33, r33, -16;     // xs_dma_size (16-byte aligned)
        mfc_dma r53, r85, r31, r33, r86, r59;
        br      dispatch_mode;

    no_xs_dma:
        mov     r78, r53;          // xs_base_ptr = LS_XS_BUF

    dispatch_mode:
        brz     r10, f32_start;
        ceqi    r6, r10, 1;
        brnz    r6, q8_start;
        stop    0x2000;

    // ------------------------------------------------------------------
    // F32 matmul: double-buffered MFC DMA + 4x f32 FMA
    // ------------------------------------------------------------------
    f32_start:
        brz     r11, job_done;

        // Prologue: start Tile 0 -> LS_W_A (tag 0) while x DMA (tag 2) is in flight
        mov     r44, r54;          // cur_w_buf = LS_W_A
        il      r46, 0;            // cur_tag = 0
        il      r47, 1;            // cur_tag_mask = 1 << 0

        cgt     r6, r11, r13;
        selb    r48, r11, r13, r6; // cur_tile_rows = min(rows_remaining, rows_per_tile)
        mpy     r21, r48, r12;     // tile_bytes
        mfc_dma r44, r85, r15, r21, r46, r59;
        a       r15, r15, r21;
        sf      r11, r48, r11;

        // Wait for x DMA (tag 2) before computing first tile
        mfc_wait_tag r87, r6;

    f32_tile_loop:
        // Prefetch next tile into opposite buffer before waiting on current tile
        brz     r11, f32_no_next;
        xor     r75, r44, r57;     // next_w_buf
        xori    r76, r46, 1;       // next_tag
        cgt     r6, r11, r13;
        selb    r63, r11, r13, r6; // next_tile_rows
        mpy     r21, r63, r12;
        mfc_dma r75, r85, r15, r21, r76, r59;
        a       r15, r15, r21;
        sf      r11, r63, r11;
        br      f32_wait_cur;

    f32_no_next:
        il      r63, 0;

    f32_wait_cur:
        mfc_wait_tag r47, r6;
        mov     r20, r48;          // tile_rows
        mov     r22, r44;          // w_row_ptr = cur_w_buf

    f32_row_loop:
        il      r23, 0;            // acc = [0.0; 4]
        il      r24, 0;            // k_off = 0

    f32_dot_loop:
        lqx     r25, r22, r24;
        lqx     r26, r52, r24;
        fma     r23, r25, r26, r23;
        ai      r24, r24, 16;
        cgt     r6, r12, r24;
        brnz    r6, f32_dot_loop;

        // Horizontal sum of 4x f32 in r23 -> slot 0
        rotqbyi r25, r23, 8;
        fa      r23, r23, r25;
        rotqbyi r25, r23, 4;
        fa      r23, r23, r25;

        // Pack into 4-float quadword r40 (rotate slot 0 -> slot 3 via left-rotate by 4 bytes)
        rotqbyi r23, r23, 4;
        rotqbyi r40, r40, 4;
        selb    r40, r40, r23, r49;
        ai      r41, r41, 1;
        ceqi    r6, r41, 4;
        brz     r6, f32_no_flush;
        stqd    r40, 0(r18);
        ai      r18, r18, 16;
        il      r41, 0;

    f32_no_flush:
        a       r22, r22, r12;
        ai      r20, r20, -1;
        brnz    r20, f32_row_loop;

        brz     r63, flush_tail;
        xor     r44, r44, r57;
        xori    r46, r46, 1;
        xori    r47, r47, 3;
        mov     r48, r63;
        br      f32_tile_loop;

    // ------------------------------------------------------------------
    // Q8_0 matmul: double-buffered MFC DMA + 4-accumulator SIMD inner loop
    // ------------------------------------------------------------------
    q8_start:
        brz     r11, job_done;
        shli    r28, r12, 5;       // wq_row_bytes = bpr * 32
        shli    r29, r12, 2;       // ws_row_bytes = bpr * 4

        // Prologue: start Tile 0 -> (LS_W_A, LS_WS_A) on tag 0 while x DMA (tag 2) is in flight
        mov     r44, r54;          // cur_w_buf = LS_W_A
        mov     r45, r55;          // cur_ws_buf = LS_WS_A
        il      r46, 0;            // cur_tag = 0
        il      r47, 1;            // cur_tag_mask = 1 << 0

        cgt     r6, r11, r13;
        selb    r48, r11, r13, r6; // cur_tile_rows
        mpy     r21, r48, r28;     // wq_tile_bytes
        mpy     r30, r48, r29;     // ws_tile_bytes

        mfc_dma r44, r85, r15, r21, r46, r59;
        andi    r31, r17, -16;     // ws_ea_aligned
        andi    r43, r17, 15;      // cur_ws_lead
        a       r33, r43, r30;
        ai      r33, r33, 15;
        andi    r33, r33, -16;     // ws_dma_size
        mfc_dma r45, r85, r31, r33, r46, r59;

        a       r15, r15, r21;
        a       r17, r17, r30;
        sf      r11, r48, r11;

        // Wait for x_q & x_s DMA (tag 2) before computing first tile
        mfc_wait_tag r87, r6;

    q8_tile_loop:
        // Prefetch next tile into opposite ping-pong buffer before waiting
        brz     r11, q8_no_next;
        xor     r75, r44, r57;     // next_w_buf
        xor     r77, r45, r57;     // next_ws_buf
        xori    r76, r46, 1;       // next_tag

        cgt     r6, r11, r13;
        selb    r63, r11, r13, r6; // next_tile_rows
        mpy     r21, r63, r28;
        mpy     r30, r63, r29;

        mfc_dma r75, r85, r15, r21, r76, r59;
        andi    r31, r17, -16;
        andi    r64, r17, 15;      // next_ws_lead
        a       r33, r64, r30;
        ai      r33, r33, 15;
        andi    r33, r33, -16;
        mfc_dma r77, r85, r31, r33, r76, r59;

        a       r15, r15, r21;
        a       r17, r17, r30;
        sf      r11, r63, r11;
        br      q8_wait_cur;

    q8_no_next:
        il      r63, 0;

    q8_wait_cur:
        mfc_wait_tag r47, r6;

        mov     r20, r48;          // tile_rows
        mov     r22, r44;          // wq_ptr = cur_w_buf
        a       r34, r45, r43;     // ws_ptr = cur_ws_buf + cur_ws_lead

    q8_row_loop:
        il      r23, 0;            // row_sum = 0.0
        mov     r24, r12;          // b_rem = bpr
        mov     r35, r52;          // xq_ptr = LS_X_BUF
        mov     r36, r78;          // xs_ptr = xs_base_ptr

    q8_blk_loop:
        // Issue all 6 quadword loads up front (odd pipeline)
        lqd     r26, 0(r22);       // wv0 (bytes 0..15)
        lqd     r27, 0(r35);       // xv0 (bytes 0..15)
        lqd     r65, 16(r22);      // wv1 (bytes 16..31)
        lqd     r66, 16(r35);      // xv1 (bytes 16..31)
        lqd     r67, 0(r34);       // ws quadword
        lqd     r68, 0(r36);       // xs quadword

        // Unpack all 4 x 8-byte halves independently
        shufb   r37, r26, r26, r50; // w0_hi
        shufb   r38, r27, r27, r50; // x0_hi
        shufb   r69, r26, r26, r51; // w0_lo
        shufb   r70, r27, r27, r51; // x0_lo
        shufb   r71, r65, r65, r50; // w1_hi
        shufb   r72, r66, r66, r50; // x1_hi
        shufb   r73, r65, r65, r51; // w1_lo
        shufb   r74, r66, r66, r51; // x1_lo

        xsbh    r37, r37;
        xsbh    r38, r38;
        xsbh    r69, r69;
        xsbh    r70, r70;
        xsbh    r71, r71;
        xsbh    r72, r72;
        xsbh    r73, r73;
        xsbh    r74, r74;

        // 4 independent accumulators hide the 7-cycle mpy / mpyhha latency
        mpy     r25, r37, r38;
        mpy     r60, r69, r70;
        mpy     r61, r71, r72;
        mpy     r62, r73, r74;
        rotqby  r67, r67, r34;     // w_s[b] in slot 0
        rotqby  r68, r68, r36;     // x_s[b] in slot 0

        mpyhha  r25, r37, r38;
        mpyhha  r60, r69, r70;
        mpyhha  r61, r71, r72;
        mpyhha  r62, r73, r74;
        fm      r67, r67, r68;     // scale = w_s[b] * x_s[b]

        // Tree-reduce 4 accumulators -> horizontal sum -> f32 -> fma
        a       r25, r25, r60;
        a       r61, r61, r62;
        a       r25, r25, r61;
        rotqbyi r37, r25, 8;
        a       r25, r25, r37;
        rotqbyi r37, r25, 4;
        a       r25, r25, r37;
        csflt   r25, r25, 0;
        fma     r23, r25, r67, r23;

        ai      r22, r22, 32;
        ai      r35, r35, 32;
        ai      r34, r34, 4;
        ai      r36, r36, 4;
        ai      r24, r24, -1;
        brnz    r24, q8_blk_loop;

        // Pack row_sum into 4-float quadword r40 (rotate slot 0 -> slot 3 via left-rotate by 4 bytes)
        rotqbyi r23, r23, 4;
        rotqbyi r40, r40, 4;
        selb    r40, r40, r23, r49;
        ai      r41, r41, 1;
        ceqi    r6, r41, 4;
        brz     r6, q8_no_flush;
        stqd    r40, 0(r18);
        ai      r18, r18, 16;
        il      r41, 0;

    q8_no_flush:
        ai      r20, r20, -1;
        brnz    r20, q8_row_loop;

        brz     r63, flush_tail;
        xor     r44, r44, r57;
        xor     r45, r45, r57;
        xori    r46, r46, 1;
        xori    r47, r47, 3;
        mov     r48, r63;
        mov     r43, r64;
        br      q8_tile_loop;

    flush_tail:
        brz     r41, put_out;
        sfi     r6, r41, 4;        // 4 - rem
        shli    r6, r6, 2;         // (4 - rem) * 4 bytes
        rotqby  r40, r40, r6;
        stqd    r40, 0(r18);

    // ------------------------------------------------------------------
    // DMA finished outputs directly to XDR RAM via MFC PUT_CMD (16 KiB chunks)
    // ------------------------------------------------------------------
    put_out:
        brz     r82, job_done;     // out_ea_lo == 0 -> PPU reads via MMIO
        mov     r83, r56;          // lsa = LS_OUT_BUF

    put_loop:
        cgt     r6, r79, r57;
        selb    r21, r79, r57, r6; // chunk = min(rem_bytes, 16384)
        mfc_dma r83, r85, r82, r21, r85, r88;
        a       r83, r83, r21;
        a       r82, r82, r21;
        sf      r79, r21, r79;
        brnz    r79, put_loop;
        mfc_wait_tag r58, r6;      // wait for tag 0 PUTs to commit to XDR RAM

    job_done:
        wrch    SPU_WrOutMbox, r58;
        br      main_loop;
        align_16;
};

#[inline]
fn eieio() {
    #[cfg(target_arch = "powerpc64")]
    unsafe {
        core::arch::asm!("eieio", options(nostack, preserves_flags));
    }
}

/// Returns `true` if `ptr` lies in PPU main heap memory (not the `0xD000_0000`
/// PPU stack segment) so Raw SPU MFC DMA can safely access it.
#[inline]
fn is_dma_safe_addr(addr: usize) -> bool {
    addr != 0 && addr < 0xD000_0000
}

struct WorkerSpu {
    id: i32,
}

impl WorkerSpu {
    fn create() -> Option<Self> {
        let mut id: i32 = -1;
        let rc = unsafe { sys_raw_spu_create(&raw mut id, ptr::null_mut()) };
        if rc == 0 {
            Some(Self { id })
        } else {
            None
        }
    }

    #[inline]
    const fn ls_base(&self) -> usize {
        RAW_SPU_BASE_ADDR + (self.id as usize) * RAW_SPU_OFFSET
    }

    #[inline]
    const fn prob_base(&self) -> usize {
        self.ls_base() + RAW_SPU_PROB_OFFSET
    }

    #[inline]
    fn write_mmio(&self, offset: usize, value: u32) {
        unsafe {
            ptr::write_volatile((self.prob_base() + offset) as *mut u32, value);
        }
        eieio();
    }

    #[inline]
    fn read_mmio(&self, offset: usize) -> u32 {
        eieio();
        unsafe { ptr::read_volatile((self.prob_base() + offset) as *const u32) }
    }

    #[inline]
    fn write_ls_bytes(&self, offset: usize, data: &[u8]) {
        let dst = (self.ls_base() + offset) as *mut u8;
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
        }
    }

    #[inline]
    fn write_ls_u32x4(&self, offset: usize, words: [u32; 4]) {
        let dst = (self.ls_base() + offset) as *mut u32;
        unsafe {
            for (i, &w) in words.iter().enumerate() {
                ptr::write_volatile(dst.add(i), w);
            }
        }
    }

    #[inline]
    fn kick_mbox(&self, val: u32) {
        while ((self.read_mmio(SPU_MBOX_STAT) >> 8) & 0xFF) == 0 {
            core::hint::spin_loop();
        }
        self.write_mmio(SPU_IN_MBOX, val);
    }

    #[inline]
    fn wait_mbox(&self) -> u32 {
        let mut spins: u32 = 0;
        while (self.read_mmio(SPU_MBOX_STAT) & 0xFF) == 0 {
            spins = spins.wrapping_add(1);
            if spins == 20_000_000 {
                let st = self.read_mmio(SPU_STATUS);
                let npc = self.read_mmio(SPU_NPC);
                let mb = self.read_mmio(SPU_MBOX_STAT);
                println!(
                    "[SPU #{}] wait_mbox timeout! status={st:#010X} npc={npc:#010X} mbox_stat={mb:#010X}",
                    self.id
                );
                return 0;
            }
            core::hint::spin_loop();
        }
        self.read_mmio(SPU_OUT_MBOX)
    }

    #[inline]
    fn read_outputs(&self, dst: &mut [f32]) {
        eieio();
        let src = (self.ls_base() + LS_OUT_BUF) as *const f32;
        unsafe {
            ptr::copy_nonoverlapping(src, dst.as_mut_ptr(), dst.len());
        }
    }
}

impl Drop for WorkerSpu {
    fn drop(&mut self) {
        self.write_ls_u32x4(LS_JOB_0, [MODE_EXIT, 0, 0, 0]);
        self.write_ls_u32x4(LS_JOB_2, [0, 0, 0, 0]);
        eieio();
        self.kick_mbox(1);
        while (self.read_mmio(SPU_STATUS) & 1) != 0 {
            core::hint::spin_loop();
        }
        let _ = unsafe { sys_raw_spu_destroy(self.id) };
    }
}

/// Persistent pool of Raw SPUs running [`MATMUL_KERNEL`].
pub struct SpuMatmulEngine {
    spus: Vec<WorkerSpu>,
}

impl SpuMatmulEngine {
    /// Initializes up to `max_spus` (clamped to `1..=5`) Raw SPUs and starts the
    /// resident matmul kernel on each.
    pub fn try_new(max_spus: usize) -> Option<Self> {
        let want = max_spus.clamp(1, 5);
        let _ = unsafe { sys_spu_initialize(6, want as u32) };

        let mut spus = Vec::with_capacity(want);
        for _ in 0..want {
            if let Some(spu) = WorkerSpu::create() {
                spu.write_ls_bytes(0x0, MATMUL_KERNEL);
                spu.write_ls_bytes(LS_MASK_HI, &MASK_HI_BYTES);
                spu.write_ls_bytes(LS_MASK_LO, &MASK_LO_BYTES);
                eieio();
                spu.write_mmio(SPU_NPC, 0x0);
                spu.write_mmio(SPU_RUNCNTL, 1);
                spus.push(spu);
            } else {
                break;
            }
        }

        if spus.is_empty() {
            None
        } else {
            let engine = Self { spus };
            engine.run_self_test();
            Some(engine)
        }
    }

    fn run_self_test(&self) {
        #[repr(C, align(16))]
        #[derive(Clone, Copy)]
        struct QuadF32([f32; 4]);

        // Test 1: 4-row F32 matmul (n = 8) using full SPU GET_CMD + PUT_CMD DMA
        let w_f32_heap = vec![
            QuadF32([1.0, 2.0, 3.0, 4.0]),
            QuadF32([0.5, 1.5, 2.5, 3.5]),
            QuadF32([-1.0, 1.0, -1.0, 1.0]),
            QuadF32([2.0, 2.0, 2.0, 2.0]),
            QuadF32([0.25, 0.5, 0.75, 1.0]),
            QuadF32([1.25, 1.5, 1.75, 2.0]),
            QuadF32([3.0, 0.0, -2.0, 1.0]),
            QuadF32([4.0, -1.0, 0.5, 0.5]),
        ];
        let x_f32_heap = vec![QuadF32([1.0, 2.0, 3.0, 4.0]), QuadF32([5.0, 6.0, 7.0, 8.0])];
        let mut out_f32_heap = vec![QuadF32([0.0; 4])];
        let w_f32: &[f32] =
            unsafe { core::slice::from_raw_parts(w_f32_heap.as_ptr().cast::<f32>(), 32) };
        let x_f32: &[f32] =
            unsafe { core::slice::from_raw_parts(x_f32_heap.as_ptr().cast::<f32>(), 8) };
        let out_f32: &mut [f32] =
            unsafe { core::slice::from_raw_parts_mut(out_f32_heap.as_mut_ptr().cast::<f32>(), 4) };
        let ok_f32 = self.matmul_f32(out_f32, x_f32, w_f32, 8);
        let ref_f32: [f32; 4] =
            core::array::from_fn(|r| crate::gguf::dot_f32(&w_f32[r * 8..(r + 1) * 8], x_f32));
        println!("[SPU self-test F32] ok={ok_f32} spu={out_f32:?} ppu={ref_f32:?}");

        // Test 2: 4-row Q8_0 matmul (bpr = 2) using full SPU GET_CMD + PUT_CMD DMA
        let mut x_q = vec![Block32([0; 32]); 2];
        for i in 0..32 {
            x_q[0].0[i] = (i as i8) - 16;
            x_q[1].0[i] = 15 - (i as i8);
        }
        let x_s = vec![0.25_f32, 0.5_f32, 0.0, 0.0, 0.0, 0.0];
        let mut w_q = vec![Block32([0; 32]); 8];
        for r in 0..4 {
            for b in 0..2 {
                for i in 0..32 {
                    w_q[r * 2 + b].0[i] = ((r as i8 + 1) * ((i as i8 % 7) - 3)) + b as i8;
                }
            }
        }
        let w_s = vec![0.5_f32, 1.0, 0.25, 0.75, 1.5, 0.5, 2.0, 0.125];
        let mut out_q8_heap = vec![QuadF32([0.0; 4])];
        let out_q8: &mut [f32] =
            unsafe { core::slice::from_raw_parts_mut(out_q8_heap.as_mut_ptr().cast::<f32>(), 4) };
        let ok_q8 = self.matmul_q8(out_q8, &x_q, &x_s[..2], &w_q, &w_s, 2);
        let ref_q8: [f32; 4] = core::array::from_fn(|r| {
            crate::gguf::dot_q8_row(&w_q[r * 2..(r + 1) * 2], &w_s[r * 2..(r + 1) * 2], &x_q, &x_s[..2])
        });
        println!("[SPU self-test Q8 ] ok={ok_q8} spu={out_q8:?} ppu={ref_q8:?}");
    }

    pub fn num_spus(&self) -> usize {
        self.spus.len()
    }

    /// Offloads `F32` matrix-vector multiplication (`xout[d] = W[d x n] * x[n]`).
    /// Returns `false` if parameters are ineligible for SPU offload (caller falls back to PPU).
    pub fn matmul_f32(&self, xout: &mut [f32], x: &[f32], w: &[f32], n: usize) -> bool {
        let row_bytes = n * 4;
        if row_bytes == 0
            || !row_bytes.is_multiple_of(16)
            || row_bytes > MAX_X_BYTES
            || row_bytes > MAX_W_TILE_BYTES
            || !(w.as_ptr() as usize).is_multiple_of(16)
        {
            return false;
        }

        let n_spus = self.spus.len();
        let rows_per_tile = (MAX_W_TILE_BYTES / row_bytes).max(1) as u32;

        let x_addr = x.as_ptr() as usize;
        let use_x_dma = is_dma_safe_addr(x_addr) && x_addr.is_multiple_of(16);
        if !use_x_dma {
            let x_bytes =
                unsafe { core::slice::from_raw_parts(x.as_ptr().cast::<u8>(), row_bytes) };
            for spu in &self.spus {
                spu.write_ls_bytes(LS_X_BUF, x_bytes);
            }
        }

        let out_base = xout.as_mut_ptr() as usize;
        let total_rows = xout.len();
        let use_out_dma = is_dma_safe_addr(out_base)
            && out_base.is_multiple_of(16)
            && total_rows.is_multiple_of(4);

        let w_base = w.as_ptr() as usize;
        let max_batch_rows = n_spus * MAX_ROWS_PER_SPU_BATCH;

        let mut batch_start = 0;
        while batch_start < total_rows {
            let batch_end = (batch_start + max_batch_rows).min(total_rows);
            let batch_rows = batch_end - batch_start;
            let chunk = if use_out_dma {
                batch_rows.div_ceil(n_spus).next_multiple_of(4)
            } else {
                batch_rows.div_ceil(n_spus)
            };

            let mut active = 0usize;
            compiler_fence(Ordering::SeqCst);
            for (i, spu) in self.spus.iter().enumerate() {
                let r0 = batch_start + i * chunk;
                let r1 = (r0 + chunk).min(batch_end);
                if r0 >= r1 {
                    break;
                }
                let count = (r1 - r0) as u32;
                let w_ea = (w_base + r0 * row_bytes) as u32;
                let out_ea = if use_out_dma {
                    (out_base + r0 * 4) as u32
                } else {
                    0
                };
                let (x_ea, x_dma_bytes) = if use_x_dma && batch_start == 0 {
                    (x_addr as u32, row_bytes as u32)
                } else {
                    (0, 0)
                };
                spu.write_ls_u32x4(LS_JOB_0, [MODE_F32, count, row_bytes as u32, rows_per_tile]);
                spu.write_ls_u32x4(LS_JOB_1, [w_ea, 0, x_ea, 0]);
                spu.write_ls_u32x4(LS_JOB_2, [out_ea, x_dma_bytes, 0, 0]);
                eieio();
                spu.kick_mbox(1);
                active += 1;
            }

            for i in 0..active {
                let _ = self.spus[i].wait_mbox();
                if !use_out_dma {
                    let r0 = batch_start + i * chunk;
                    let r1 = (r0 + chunk).min(batch_end);
                    self.spus[i].read_outputs(&mut xout[r0..r1]);
                }
            }
            compiler_fence(Ordering::SeqCst);

            batch_start = batch_end;
        }

        true
    }

    /// Offloads `Q8_0` matrix-vector multiplication (`xout[d] = Q8(W) * Q8(x)`).
    /// Returns `false` if parameters are ineligible for SPU offload (caller falls back to PPU).
    pub fn matmul_q8(
        &self,
        xout: &mut [f32],
        x_q: &[Block32],
        x_s: &[f32],
        w_q: &[Block32],
        w_s: &[f32],
        bpr: usize,
    ) -> bool {
        let wq_row_bytes = bpr * 32;
        let ws_row_bytes = bpr * 4;
        if bpr == 0
            || wq_row_bytes > MAX_X_BYTES
            || ws_row_bytes > MAX_XS_BYTES
            || wq_row_bytes > MAX_W_TILE_BYTES
            || ws_row_bytes > MAX_WS_TILE_BYTES
        {
            return false;
        }

        let n_spus = self.spus.len();
        let rows_per_tile = (MAX_W_TILE_BYTES / wq_row_bytes)
            .min(MAX_WS_TILE_BYTES / ws_row_bytes)
            .max(1) as u32;

        let xq_addr = x_q.as_ptr() as usize;
        let xs_addr = x_s.as_ptr() as usize;
        let use_x_dma = is_dma_safe_addr(xq_addr) && is_dma_safe_addr(xs_addr);
        if !use_x_dma {
            let xq_bytes =
                unsafe { core::slice::from_raw_parts(x_q.as_ptr().cast::<u8>(), wq_row_bytes) };
            let xs_bytes =
                unsafe { core::slice::from_raw_parts(x_s.as_ptr().cast::<u8>(), ws_row_bytes) };
            for spu in &self.spus {
                spu.write_ls_bytes(LS_X_BUF, xq_bytes);
                spu.write_ls_bytes(LS_XS_BUF, xs_bytes);
            }
        }

        let out_base = xout.as_mut_ptr() as usize;
        let total_rows = xout.len();
        let use_out_dma = is_dma_safe_addr(out_base)
            && out_base.is_multiple_of(16)
            && total_rows.is_multiple_of(4);

        let wq_base = w_q.as_ptr() as usize;
        let ws_base = w_s.as_ptr() as usize;
        let max_batch_rows = n_spus * MAX_ROWS_PER_SPU_BATCH;

        let mut batch_start = 0;
        while batch_start < total_rows {
            let batch_end = (batch_start + max_batch_rows).min(total_rows);
            let batch_rows = batch_end - batch_start;
            let chunk = if use_out_dma {
                batch_rows.div_ceil(n_spus).next_multiple_of(4)
            } else {
                batch_rows.div_ceil(n_spus)
            };

            let mut active = 0usize;
            compiler_fence(Ordering::SeqCst);
            for (i, spu) in self.spus.iter().enumerate() {
                let r0 = batch_start + i * chunk;
                let r1 = (r0 + chunk).min(batch_end);
                if r0 >= r1 {
                    break;
                }
                let count = (r1 - r0) as u32;
                let wq_ea = (wq_base + r0 * wq_row_bytes) as u32;
                let ws_ea = (ws_base + r0 * ws_row_bytes) as u32;
                let out_ea = if use_out_dma {
                    (out_base + r0 * 4) as u32
                } else {
                    0
                };
                let (xq_ea, xs_ea, xq_dma, xs_dma) = if use_x_dma && batch_start == 0 {
                    (
                        xq_addr as u32,
                        xs_addr as u32,
                        wq_row_bytes as u32,
                        ws_row_bytes as u32,
                    )
                } else {
                    (0, 0, 0, 0)
                };
                spu.write_ls_u32x4(LS_JOB_0, [MODE_Q8, count, bpr as u32, rows_per_tile]);
                spu.write_ls_u32x4(LS_JOB_1, [wq_ea, ws_ea, xq_ea, xs_ea]);
                spu.write_ls_u32x4(LS_JOB_2, [out_ea, xq_dma, xs_dma, 0]);
                eieio();
                spu.kick_mbox(1);
                active += 1;
            }

            for i in 0..active {
                let _ = self.spus[i].wait_mbox();
                if !use_out_dma {
                    let r0 = batch_start + i * chunk;
                    let r1 = (r0 + chunk).min(batch_end);
                    self.spus[i].read_outputs(&mut xout[r0..r1]);
                }
            }
            compiler_fence(Ordering::SeqCst);

            batch_start = batch_end;
        }

        true
    }
}
