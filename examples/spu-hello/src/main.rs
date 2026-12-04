//! Minimal Raw SPU Example for PlayStation 3
//!
//! Demonstrates assembling Cell SPU bytecode using both the `spu_asm!` macro
//! and the fluent `SpuAsm` builder API, uploading it to a Raw SPU's Local Store,
//! executing it, and reading back the SIMD result.

#![no_std]
#![no_main]

use ps3::println;
use ps3::spu::channels::{SPU_RdInMbox, SPU_WrOutMbox};
use ps3::spu::regs::{r3, r4, r5};
use ps3::spu::{self, spu_asm, spu_program, DmaBuf, RawSpu, SpuAsm};

const LS_VEC_A: i32 = 0x1000;
const LS_VEC_B: i32 = 0x1010;
const LS_VEC_OUT: i32 = 0x1020;

/// Compile-time assembled SPU kernel (zero runtime allocation on PPU).
const CONST_SIMD_KERNEL: &[u8] = &spu_program! {
        lqa  r3, 0x1000;
        lqa  r4, 0x1010;
        il   r5, 4;
    loop_start:
        fa   r3, r3, r4;
        ai   r5, r5, -1;
        brnz r5, loop_start;
        stqa r3, 0x1020;
        stop 0x2000;
        align_16;
};

#[ps3::main]
fn main() -> i32 {
    println!("========================================");
    println!(" PS3 Raw SPU Assembler Example");
    println!("========================================");

    // Initialize LV2 SPU subsystem: 6 usable SPUs, 1 raw SPU.
    if let Err(e) = spu::initialize(6, 1) {
        println!("[SPU] sys_spu_initialize failed: {}", e);
        return 1;
    }

    let raw_spu = match RawSpu::create() {
        Ok(s) => s,
        Err(e) => {
            println!("[SPU] RawSpu::create failed: {}", e);
            return 1;
        }
    };
    println!("[SPU] Created Raw SPU #{}", raw_spu.id());

    // ------------------------------------------------------------------
    // 1. Macro syntax: add `vec_b` to `vec_a` 4 times using 4x f32 SIMD.
    // ------------------------------------------------------------------
    let mut asm = SpuAsm::new();
    spu_asm! { asm;
            lqa  r3, LS_VEC_A;     // r3 = [1.0, 2.0, 3.0, 4.0]
            lqa  r4, LS_VEC_B;     // r4 = [0.5, 1.0, 1.5, 2.0]
            il   r5, 4;            // loop counter = 4
        loop_start:
            fa   r3, r3, r4;       // r3 += r4 (4x f32 SIMD)
            ai   r5, r5, -1;       // r5 -= 1
            brnz r5, loop_start;   // repeat while r5 != 0
            stqa r3, LS_VEC_OUT;   // store result to Local Store
            stop 0x2000;           // signal PPU we're done
            align_16;
    }
    let simd_program = asm.finish();
    assert_eq!(simd_program.as_slice(), CONST_SIMD_KERNEL);

    let vec_a = [1.0_f32, 2.0, 3.0, 4.0];
    let vec_b = [0.5_f32, 1.0, 1.5, 2.0];

    raw_spu.write_ls(0x0, &simd_program).expect("upload code");
    raw_spu
        .write_ls_f32x4(LS_VEC_A as usize, vec_a)
        .expect("upload vec_a");
    raw_spu
        .write_ls_f32x4(LS_VEC_B as usize, vec_b)
        .expect("upload vec_b");

    raw_spu.run(0x0);
    let stop_code = raw_spu.wait_stop();
    let result = raw_spu
        .read_ls_f32x4(LS_VEC_OUT as usize)
        .expect("read result");

    println!(
        "[SPU] Macro SIMD program stopped with {:#06X}; result = {:?}",
        stop_code, result
    );

    // ------------------------------------------------------------------
    // 2. Fluent builder syntax: read a u32 from Inbound Mailbox, add 100,
    //    and send it back over Outbound Mailbox.
    // ------------------------------------------------------------------
    let mut builder = SpuAsm::new();
    builder
        .rdch(3, SPU_RdInMbox)
        .ai(3, 3, 100)
        .wrch(SPU_WrOutMbox, 3)
        .stop(0x2001)
        .align_16();
    let mbox_program = builder.to_bytes();

    raw_spu.write_ls(0x0, &mbox_program).expect("upload mbox");
    raw_spu.run(0x0);
    raw_spu.write_in_mbox(32);
    let reply = raw_spu.read_out_mbox();
    let mbox_stop = raw_spu.wait_stop();

    println!(
        "[SPU] Builder mailbox program stopped with {:#06X}; 32 + 100 = {}",
        mbox_stop, reply
    );

    // ------------------------------------------------------------------
    // 3. MFC Proxy DMA round-trip: stream 128-byte-aligned DmaBuf into LS,
    //    run the compile-time `CONST_SIMD_KERNEL`, and DMA result back out.
    // ------------------------------------------------------------------
    let dma_a = DmaBuf::new([10.0_f32, 20.0, 30.0, 40.0]);
    let dma_b = DmaBuf::new([1.0_f32, 2.0, 3.0, 4.0]);
    let mut dma_out = DmaBuf::new([0.0_f32; 4]);

    unsafe {
        raw_spu
            .dma_get(LS_VEC_A as u32, dma_a.ea(), 16, 0)
            .expect("dma_get a");
        raw_spu
            .dma_get(LS_VEC_B as u32, dma_b.ea(), 16, 0)
            .expect("dma_get b");
    }
    raw_spu.dma_wait_tag(1 << 0);

    let dma_stop = raw_spu
        .load_and_run(0x0, CONST_SIMD_KERNEL)
        .expect("load_and_run");

    unsafe {
        raw_spu
            .dma_put(LS_VEC_OUT as u32, dma_out.ea_mut(), 16, 1)
            .expect("dma_put out");
    }
    raw_spu.dma_wait_tag(1 << 1);

    println!(
        "[SPU] MFC DMA kernel stopped with {:#06X}; result = {:?}",
        dma_stop,
        dma_out.read_volatile()
    );

    println!("========================================");
    println!(" Done!");
    0
}
