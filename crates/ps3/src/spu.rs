//! Cell Broadband Engine SPU (Synergistic Processing Unit) support.
//!
//! Provides:
//! - [`SpuAsm`], [`regs`], [`channels`], and [`spu_asm!`] for assembling Cell SPU
//!   machine code directly from Rust.
//! - [`RawSpu`] for uploading bytecode/data to a Raw SPU's 256 KiB Local Store,
//!   starting execution via Problem State MMIO, communicating over mailboxes, and
//!   waiting for `stop` signals.

use alloc::vec::Vec;
use core::fmt;
use core::ops::{Deref, DerefMut, Index};
use core::ptr;

pub use ps3_macros::{spu_asm, spu_program};
pub use ps3_spu_asm::{channels, mfc, regs, AsmError, Channel, Label, Reg, SpuAsm, Target};

use crate::sys::raw::{sys_raw_spu_create, sys_raw_spu_destroy, sys_spu_initialize};

/// Raw SPU memory map and Problem State MMIO register offsets.
pub mod mmio {
    /// Base effective address of the Raw SPU MMIO aperture on PS3.
    pub const RAW_SPU_BASE_ADDR: usize = 0xE000_0000;
    /// Address stride between consecutive Raw SPU slots (`1 MiB`).
    pub const RAW_SPU_OFFSET: usize = 0x0010_0000;
    /// Offset of Local Store within a Raw SPU slot.
    pub const RAW_SPU_LS_OFFSET: usize = 0x0000_0000;
    /// Size of each SPU's Local Store (`256 KiB`).
    pub const RAW_SPU_LS_SIZE: usize = 256 * 1024;
    /// Offset of Problem State MMIO registers within a Raw SPU slot.
    pub const RAW_SPU_PROB_OFFSET: usize = 0x0004_0000;

    /// MFC Local Store Address register.
    pub const MFC_LSA: usize = 0x3004;
    /// MFC Effective Address High register.
    pub const MFC_EAH: usize = 0x3008;
    /// MFC Effective Address Low register.
    pub const MFC_EAL: usize = 0x300C;
    /// MFC Transfer Size / Tag ID register.
    pub const MFC_SIZE_TAG: usize = 0x3010;
    /// MFC Command / Status register.
    pub const MFC_CMD_STATUS: usize = 0x3014;
    /// Proxy DMA Query Type register (`0` = immediate, `1` = any, `2` = all).
    pub const PRXY_QUERY_TYPE: usize = 0x3204;
    /// Proxy DMA Query Mask register (bitmask of tag groups `0..32`).
    pub const PRXY_QUERY_MASK: usize = 0x321C;
    /// Proxy DMA Tag Status register (completed tag bitmask).
    pub const PRXY_TAG_STATUS: usize = 0x322C;

    /// SPU Outbound Mailbox (`SPU_WrOutMbox` -> PPU read).
    pub const SPU_OUT_MBOX: usize = 0x4004;
    /// SPU Inbound Mailbox (PPU write -> `SPU_RdInMbox`).
    pub const SPU_IN_MBOX: usize = 0x400C;
    /// SPU Mailbox Status register.
    pub const SPU_MBOX_STAT: usize = 0x4014;
    /// SPU Run Control register (`1` = run, `0` = stop).
    pub const SPU_RUNCNTL: usize = 0x401C;
    /// SPU Status register (bit 0 = running, upper 16 bits = stop-and-signal code).
    pub const SPU_STATUS: usize = 0x4024;
    /// SPU Next Program Counter register (4-byte aligned Local Store address).
    pub const SPU_NPC: usize = 0x4034;

    /// SPU Signal Notification 1 register.
    pub const SPU_SIG_NOTIFY_1: usize = 0x1400C;
    /// SPU Signal Notification 2 register.
    pub const SPU_SIG_NOTIFY_2: usize = 0x1C00C;

    /// `SPU_STATUS` bit: SPU is currently running.
    pub const SPU_STATUS_RUNNING: u32 = 1 << 0;
    /// `SPU_STATUS` bit: SPU stopped due to `stop` / `stopd` instruction.
    pub const SPU_STATUS_STOPPED_BY_STOP: u32 = 1 << 1;
    /// `SPU_STATUS` bit: SPU stopped due to `halt` instruction.
    pub const SPU_STATUS_STOPPED_BY_HALT: u32 = 1 << 2;
    /// `SPU_STATUS` bit: SPU is blocked waiting on a channel.
    pub const SPU_STATUS_WAITING_ON_CHANNEL: u32 = 1 << 3;
}

/// Errors returned by high-level SPU operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpuError {
    /// An LV2 syscall returned a non-zero error code.
    Lv2(i32),
    /// A Local Store access exceeded the 256 KiB Local Store bounds.
    OutOfBounds,
    /// A Local Store or DMA address/size did not meet the required alignment.
    Misaligned,
    /// A DMA transfer size exceeded the 16 KiB single-command MFC limit, or tag >= 32.
    InvalidDmaArgs,
}

impl fmt::Display for SpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lv2(code) => write!(f, "LV2 SPU syscall error: {:#010X}", *code as u32),
            Self::OutOfBounds => write!(f, "SPU Local Store access out of 256 KiB bounds"),
            Self::Misaligned => write!(f, "SPU Local Store or DMA offset/size is misaligned"),
            Self::InvalidDmaArgs => write!(f, "SPU MFC DMA size (> 16 KiB) or tag (>= 32) is invalid"),
        }
    }
}

/// A 128-byte cache-line-aligned buffer wrapper for Cell MFC DMA transfers.
///
/// Cell MFC DMA transfers perform best (and avoid cache-line sharing hazards
/// between PPU and SPU) when main-memory buffers are aligned to 128 bytes.
#[repr(C, align(128))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DmaBuf<T>(pub T);

impl<T> DmaBuf<T> {
    /// Wraps `value` in a 128-byte-aligned DMA buffer.
    #[must_use]
    pub const fn new(value: T) -> Self {
        Self(value)
    }

    /// Returns the 64-bit PPU effective address of the inner value for MFC DMA reads.
    #[must_use]
    pub fn ea(&self) -> u64 {
        (&raw const self.0) as usize as u64
    }

    /// Returns the 64-bit PPU effective address of the inner value for MFC DMA writes
    /// (taking `&mut self` so the compiler treats the buffer as potentially modified).
    #[must_use]
    pub fn ea_mut(&mut self) -> u64 {
        (&raw mut self.0) as usize as u64
    }

    /// Reads the inner value using a volatile load (useful after DMA completion).
    #[must_use]
    pub fn read_volatile(&self) -> T
    where
        T: Copy,
    {
        unsafe { ptr::read_volatile(&raw const self.0) }
    }

    /// Returns the size of the inner value in bytes.
    #[must_use]
    pub const fn size_bytes(&self) -> usize {
        core::mem::size_of::<T>()
    }
}

impl<T> Deref for DmaBuf<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> DerefMut for DmaBuf<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// Enforces in-order execution of I/O (`eieio` on PowerPC64).
#[inline]
pub fn eieio() {
    #[cfg(target_arch = "powerpc64")]
    unsafe {
        core::arch::asm!("eieio", options(nostack, preserves_flags));
    }
}

/// Initializes the LV2 SPU subsystem.
///
/// Must be called once before creating Raw SPUs or SPU thread groups.
/// On PS3 GameOS, up to 6 usable SPUs and up to 5 raw SPUs may be requested
/// (`max_raw_spu <= max_usable_spu <= 6`).
///
/// # Errors
///
/// Returns [`SpuError::Lv2`] if `sys_spu_initialize` fails.
pub fn initialize(max_usable_spu: u32, max_raw_spu: u32) -> Result<(), SpuError> {
    let rc = unsafe { sys_spu_initialize(max_usable_spu, max_raw_spu) };
    if rc == 0 {
        Ok(())
    } else {
        Err(SpuError::Lv2(rc))
    }
}

/// RAII handle to a PlayStation 3 Raw SPU.
///
/// Provides safe bounds-checked access to the SPU's 256 KiB Local Store,
/// Problem State MMIO registers, mailboxes, and execution control.
/// Automatically destroys the Raw SPU via `sys_raw_spu_destroy` on drop.
#[derive(Debug)]
pub struct RawSpu {
    id: i32,
}

impl RawSpu {
    /// Creates and maps a new Raw SPU via `sys_raw_spu_create`.
    ///
    /// Remember to call [`initialize`] with `max_raw_spu >= 1` beforehand.
    ///
    /// # Errors
    ///
    /// Returns [`SpuError::Lv2`] if `sys_raw_spu_create` fails.
    pub fn create() -> Result<Self, SpuError> {
        let mut id: i32 = -1;
        let rc = unsafe { sys_raw_spu_create(&raw mut id, ptr::null_mut()) };
        if rc == 0 {
            Ok(Self { id })
        } else {
            Err(SpuError::Lv2(rc))
        }
    }

    /// Returns the LV2 Raw SPU identifier (`0..=4`).
    #[must_use]
    pub const fn id(&self) -> i32 {
        self.id
    }

    /// Returns the PPU effective base address of this SPU's 256 KiB Local Store.
    #[must_use]
    pub const fn ls_base(&self) -> usize {
        mmio::RAW_SPU_BASE_ADDR
            + (self.id as usize) * mmio::RAW_SPU_OFFSET
            + mmio::RAW_SPU_LS_OFFSET
    }

    /// Returns the PPU effective base address of this SPU's Problem State MMIO block.
    #[must_use]
    pub const fn prob_base(&self) -> usize {
        mmio::RAW_SPU_BASE_ADDR
            + (self.id as usize) * mmio::RAW_SPU_OFFSET
            + mmio::RAW_SPU_PROB_OFFSET
    }

    /// Writes `data` into the SPU's Local Store starting at byte `offset`.
    ///
    /// Performs volatile writes followed by an `eieio` barrier so subsequent
    /// MMIO writes (such as [`run`](Self::run)) observe the uploaded bytes.
    ///
    /// # Errors
    ///
    /// Returns [`SpuError::OutOfBounds`] if `offset + data.len() > 256 KiB`.
    pub fn write_ls(&self, offset: usize, data: &[u8]) -> Result<(), SpuError> {
        let end = offset
            .checked_add(data.len())
            .ok_or(SpuError::OutOfBounds)?;
        if end > mmio::RAW_SPU_LS_SIZE {
            return Err(SpuError::OutOfBounds);
        }

        let dst = (self.ls_base() + offset) as *mut u8;
        for (i, &byte) in data.iter().enumerate() {
            unsafe {
                ptr::write_volatile(dst.add(i), byte);
            }
        }
        eieio();
        Ok(())
    }

    /// Reads bytes from the SPU's Local Store starting at byte `offset` into `dst`.
    ///
    /// # Errors
    ///
    /// Returns [`SpuError::OutOfBounds`] if `offset + dst.len() > 256 KiB`.
    pub fn read_ls(&self, offset: usize, dst: &mut [u8]) -> Result<(), SpuError> {
        let end = offset
            .checked_add(dst.len())
            .ok_or(SpuError::OutOfBounds)?;
        if end > mmio::RAW_SPU_LS_SIZE {
            return Err(SpuError::OutOfBounds);
        }

        eieio();
        let src = (self.ls_base() + offset) as *const u8;
        for (i, slot) in dst.iter_mut().enumerate() {
            *slot = unsafe { ptr::read_volatile(src.add(i)) };
        }
        Ok(())
    }

    /// Writes a big-endian `u32` word to Local Store at a 4-byte-aligned `offset`.
    ///
    /// # Errors
    ///
    /// Returns [`SpuError::Misaligned`] or [`SpuError::OutOfBounds`].
    pub fn write_ls_u32(&self, offset: usize, value: u32) -> Result<(), SpuError> {
        if !offset.is_multiple_of(4) {
            return Err(SpuError::Misaligned);
        }
        self.write_ls(offset, &value.to_be_bytes())
    }

    /// Reads a big-endian `u32` word from Local Store at a 4-byte-aligned `offset`.
    ///
    /// # Errors
    ///
    /// Returns [`SpuError::Misaligned`] or [`SpuError::OutOfBounds`].
    pub fn read_ls_u32(&self, offset: usize) -> Result<u32, SpuError> {
        if !offset.is_multiple_of(4) {
            return Err(SpuError::Misaligned);
        }
        let mut buf = [0u8; 4];
        self.read_ls(offset, &mut buf)?;
        Ok(u32::from_be_bytes(buf))
    }

    /// Writes a 16-byte SIMD vector of four `f32` values to Local Store at a
    /// 16-byte-aligned `offset`.
    ///
    /// # Errors
    ///
    /// Returns [`SpuError::Misaligned`] or [`SpuError::OutOfBounds`].
    pub fn write_ls_f32x4(&self, offset: usize, values: [f32; 4]) -> Result<(), SpuError> {
        if !offset.is_multiple_of(16) {
            return Err(SpuError::Misaligned);
        }
        let mut buf = [0u8; 16];
        for (i, v) in values.iter().enumerate() {
            buf[i * 4..(i + 1) * 4].copy_from_slice(&v.to_be_bytes());
        }
        self.write_ls(offset, &buf)
    }

    /// Reads a 16-byte SIMD vector of four `f32` values from Local Store at a
    /// 16-byte-aligned `offset`.
    ///
    /// # Errors
    ///
    /// Returns [`SpuError::Misaligned`] or [`SpuError::OutOfBounds`].
    pub fn read_ls_f32x4(&self, offset: usize) -> Result<[f32; 4], SpuError> {
        if !offset.is_multiple_of(16) {
            return Err(SpuError::Misaligned);
        }
        let mut buf = [0u8; 16];
        self.read_ls(offset, &mut buf)?;
        Ok([
            f32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]),
            f32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]),
            f32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]),
            f32::from_be_bytes([buf[12], buf[13], buf[14], buf[15]]),
        ])
    }

    /// Reads a 32-bit Problem State MMIO register at `offset`.
    #[must_use]
    pub fn read_mmio(&self, offset: usize) -> u32 {
        eieio();
        let addr = (self.prob_base() + offset) as *const u32;
        unsafe { ptr::read_volatile(addr) }
    }

    /// Writes a 32-bit Problem State MMIO register at `offset`.
    pub fn write_mmio(&self, offset: usize, value: u32) {
        let addr = (self.prob_base() + offset) as *mut u32;
        unsafe {
            ptr::write_volatile(addr, value);
        }
        eieio();
    }

    /// Sets the SPU Next Program Counter (`SPU_NPC`) to `entry_point`.
    pub fn set_npc(&self, entry_point: u32) {
        self.write_mmio(mmio::SPU_NPC, entry_point & !3);
    }

    /// Starts SPU execution (`SPU_RunCntl = 1`).
    pub fn start(&self) {
        self.write_mmio(mmio::SPU_RUNCNTL, 1);
    }

    /// Requests the SPU to stop (`SPU_RunCntl = 0`).
    pub fn stop(&self) {
        self.write_mmio(mmio::SPU_RUNCNTL, 0);
    }

    /// Sets `SPU_NPC = entry_point` and starts execution.
    pub fn run(&self, entry_point: u32) {
        eieio();
        self.set_npc(entry_point);
        self.start();
    }

    /// Reads the raw `SPU_Status` register.
    #[must_use]
    pub fn status(&self) -> u32 {
        self.read_mmio(mmio::SPU_STATUS)
    }

    /// Returns `true` if the SPU is currently running.
    #[must_use]
    pub fn is_running(&self) -> bool {
        (self.status() & mmio::SPU_STATUS_RUNNING) != 0
    }

    /// Spins until the SPU halts and returns the 14-bit `stop` signal code
    /// (`(SPU_Status >> 16) & 0x3FFF`).
    #[must_use]
    pub fn wait_stop(&self) -> u16 {
        loop {
            let st = self.status();
            if (st & mmio::SPU_STATUS_RUNNING) == 0 {
                return ((st >> 16) & 0x3FFF) as u16;
            }
            core::hint::spin_loop();
        }
    }

    /// Writes a 32-bit word into the SPU Inbound Mailbox (`SPU_In_Mbox`),
    /// waiting until a slot is available.
    pub fn write_in_mbox(&self, value: u32) {
        while ((self.read_mmio(mmio::SPU_MBOX_STAT) >> 8) & 0xFF) == 0 {
            core::hint::spin_loop();
        }
        self.write_mmio(mmio::SPU_IN_MBOX, value);
    }

    /// Attempts to read a 32-bit word from the SPU Outbound Mailbox (`SPU_Out_Mbox`)
    /// without blocking.
    #[must_use]
    pub fn try_read_out_mbox(&self) -> Option<u32> {
        if (self.read_mmio(mmio::SPU_MBOX_STAT) & 0xFF) == 0 {
            None
        } else {
            Some(self.read_mmio(mmio::SPU_OUT_MBOX))
        }
    }

    /// Waits until a word is available in the SPU Outbound Mailbox and returns it.
    #[must_use]
    pub fn read_out_mbox(&self) -> u32 {
        loop {
            if let Some(val) = self.try_read_out_mbox() {
                return val;
            }
            core::hint::spin_loop();
        }
    }

    /// Writes a 32-bit value to Signal Notification 1 (`SPU_Sig_Notify_1`).
    pub fn write_snr1(&self, value: u32) {
        self.write_mmio(mmio::SPU_SIG_NOTIFY_1, value);
    }

    /// Writes a 32-bit value to Signal Notification 2 (`SPU_Sig_Notify_2`).
    pub fn write_snr2(&self, value: u32) {
        self.write_mmio(mmio::SPU_SIG_NOTIFY_2, value);
    }

    /// Uploads `code` to Local Store at `entry_point`, starts execution, and waits
    /// for the SPU to stop, returning the 14-bit `stop` signal code.
    ///
    /// # Errors
    ///
    /// Returns [`SpuError::Misaligned`] if `entry_point` is not 4-byte aligned,
    /// or [`SpuError::OutOfBounds`] if the code does not fit in Local Store.
    pub fn load_and_run(&self, entry_point: u32, code: &[u8]) -> Result<u16, SpuError> {
        if !entry_point.is_multiple_of(4) {
            return Err(SpuError::Misaligned);
        }
        self.write_ls(entry_point as usize, code)?;
        self.run(entry_point);
        Ok(self.wait_stop())
    }

    /// Issues a PPU-initiated MFC Proxy DMA command on this Raw SPU.
    ///
    /// - `lsa`: 16-byte-aligned Local Store address.
    /// - `ea`: 16-byte-aligned PPU main-memory effective address.
    /// - `size`: transfer size in bytes (multiple of 16, `16..=16384`).
    /// - `tag`: DMA tag group (`0..=31`).
    /// - `cmd`: MFC command opcode (e.g. [`mfc::GET_CMD`] or [`mfc::PUT_CMD`]).
    ///
    /// # Safety
    ///
    /// `ea..ea + size` must be valid, properly aligned PPU memory for the duration
    /// of the transfer (until [`dma_wait_tag`](Self::dma_wait_tag) completes).
    ///
    /// # Errors
    ///
    /// Returns [`SpuError::InvalidDmaArgs`], [`SpuError::Misaligned`], or
    /// [`SpuError::OutOfBounds`] if the parameters violate MFC hardware rules.
    pub unsafe fn dma_cmd(
        &self,
        lsa: u32,
        ea: u64,
        size: u32,
        tag: u8,
        cmd: u32,
    ) -> Result<(), SpuError> {
        if tag >= 32 || size == 0 || size > mfc::MAX_DMA_SIZE {
            return Err(SpuError::InvalidDmaArgs);
        }
        if !lsa.is_multiple_of(16) || !ea.is_multiple_of(16) || !size.is_multiple_of(16) {
            return Err(SpuError::Misaligned);
        }
        let end = (lsa as usize)
            .checked_add(size as usize)
            .ok_or(SpuError::OutOfBounds)?;
        if end > mmio::RAW_SPU_LS_SIZE {
            return Err(SpuError::OutOfBounds);
        }

        let eah = (ea >> 32) as u32;
        let eal = ea as u32;
        let size_tag = (size << 16) | u32::from(tag);

        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        loop {
            self.write_mmio(mmio::MFC_LSA, lsa);
            self.write_mmio(mmio::MFC_EAH, eah);
            self.write_mmio(mmio::MFC_EAL, eal);
            self.write_mmio(mmio::MFC_SIZE_TAG, size_tag);
            self.write_mmio(mmio::MFC_CMD_STATUS, cmd & 0xFFFF);
            if self.read_mmio(mmio::MFC_CMD_STATUS) == 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
    }

    /// Initiates a PPU Proxy DMA `GET` (main memory `ea` -> Local Store `lsa`).
    ///
    /// # Safety
    ///
    /// `ea..ea + size` must remain valid for reads until [`dma_wait_tag`](Self::dma_wait_tag)
    /// completes for `1 << tag`.
    ///
    /// # Errors
    ///
    /// Returns an error if arguments are misaligned, out of bounds, or exceed 16 KiB.
    pub unsafe fn dma_get(&self, lsa: u32, ea: u64, size: u32, tag: u8) -> Result<(), SpuError> {
        unsafe { self.dma_cmd(lsa, ea, size, tag, mfc::GET_CMD) }
    }

    /// Initiates a PPU Proxy DMA `PUT` (Local Store `lsa` -> main memory `ea`).
    ///
    /// # Safety
    ///
    /// `ea..ea + size` must remain valid for writes until [`dma_wait_tag`](Self::dma_wait_tag)
    /// completes for `1 << tag`.
    ///
    /// # Errors
    ///
    /// Returns an error if arguments are misaligned, out of bounds, or exceed 16 KiB.
    pub unsafe fn dma_put(&self, lsa: u32, ea: u64, size: u32, tag: u8) -> Result<(), SpuError> {
        unsafe { self.dma_cmd(lsa, ea, size, tag, mfc::PUT_CMD) }
    }

    /// Waits until all proxy DMA transfers in `tag_mask` (`1 << tag`) have completed.
    pub fn dma_wait_tag(&self, tag_mask: u32) {
        self.write_mmio(mmio::PRXY_QUERY_MASK, tag_mask);
        self.write_mmio(mmio::PRXY_QUERY_TYPE, mfc::TAG_UPDATE_IMMEDIATE);
        while (self.read_mmio(mmio::PRXY_TAG_STATUS) & tag_mask) != tag_mask {
            core::hint::spin_loop();
        }
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
    }
}

impl Drop for RawSpu {
    fn drop(&mut self) {
        let _ = unsafe { sys_raw_spu_destroy(self.id) };
    }
}

/// A managed pool of [`RawSpu`] instances for multi-SPU parallel dispatch.
#[derive(Debug)]
pub struct RawSpuPool {
    spus: Vec<RawSpu>,
}

impl RawSpuPool {
    /// Allocates `count` Raw SPUs (up to 5 on PS3 GameOS).
    ///
    /// Remember to call [`initialize`] with `max_raw_spu >= count` beforehand.
    ///
    /// # Errors
    ///
    /// Returns [`SpuError::Lv2`] if creating any Raw SPU fails (any already-created
    /// SPUs are automatically destroyed on error).
    pub fn new(count: usize) -> Result<Self, SpuError> {
        let mut spus = Vec::with_capacity(count);
        for _ in 0..count {
            spus.push(RawSpu::create()?);
        }
        Ok(Self { spus })
    }

    /// Returns the number of Raw SPUs in this pool.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.spus.len()
    }

    /// Returns `true` if the pool contains no SPUs.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.spus.is_empty()
    }

    /// Returns a slice of all [`RawSpu`] handles in the pool.
    #[must_use]
    pub fn spus(&self) -> &[RawSpu] {
        &self.spus
    }

    /// Copies `data` into every SPU's Local Store at `offset`.
    ///
    /// # Errors
    ///
    /// Returns [`SpuError::OutOfBounds`] if `offset + data.len() > 256 KiB`.
    pub fn broadcast_ls(&self, offset: usize, data: &[u8]) -> Result<(), SpuError> {
        for spu in &self.spus {
            spu.write_ls(offset, data)?;
        }
        Ok(())
    }

    /// Starts execution on every SPU in the pool at `entry_point`.
    pub fn run_all(&self, entry_point: u32) {
        for spu in &self.spus {
            spu.run(entry_point);
        }
    }

    /// Waits for every SPU in the pool to halt and returns their 14-bit `stop` codes.
    #[must_use]
    pub fn wait_all(&self) -> Vec<u16> {
        self.spus.iter().map(RawSpu::wait_stop).collect()
    }
}

impl Index<usize> for RawSpuPool {
    type Output = RawSpu;

    #[inline]
    fn index(&self, index: usize) -> &Self::Output {
        &self.spus[index]
    }
}
