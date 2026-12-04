//! Cell Broadband Engine SPU instruction encoder and assembler.
//!
//! Provides a fluent builder API ([`SpuAsm`]), named register constants ([`regs`]),
//! SPU/MFC channel constants ([`channels`]), and label resolution for generating
//! big-endian 32-bit SPU machine code suitable for uploading to an SPU's Local Store.
//!
//! # Example
//!
//! ```
//! use ps3_spu_asm::{SpuAsm, regs::*};
//!
//! let mut spu = SpuAsm::new();
//! spu.fa(r3, r1, r2)
//!    .stop(0x2000);
//!
//! let bytes = spu.to_bytes();
//! assert_eq!(bytes.len(), 8);
//! ```

#![no_std]

extern crate alloc;

use alloc::vec::Vec;
use core::fmt;

/// A Cell SPU general-purpose register (`$0`..=`$127`, each 128 bits wide).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Reg(u8);

impl Reg {
    /// Creates a new SPU register handle.
    ///
    /// # Panics
    ///
    /// Panics if `index >= 128`.
    #[must_use]
    pub const fn new(index: u8) -> Self {
        assert!(index < 128, "SPU register index must be in 0..128");
        Self(index)
    }

    /// Returns the raw register number (`0..=127`).
    #[must_use]
    pub const fn index(self) -> u8 {
        self.0
    }
}

impl From<u8> for Reg {
    #[inline]
    fn from(index: u8) -> Self {
        Self::new(index)
    }
}

/// Named SPU general-purpose register constants (`r0`..=`r127`, plus `lr` and `sp`).
#[allow(non_upper_case_globals)]
pub mod regs {
    use super::Reg;

    /// Link register (`$0`).
    pub const lr: Reg = Reg::new(0);
    /// Stack pointer (`$1`).
    pub const sp: Reg = Reg::new(1);

    macro_rules! define_regs {
        ($($name:ident = $idx:expr),* $(,)?) => {
            $(pub const $name: Reg = Reg::new($idx);)*
        };
    }

    define_regs!(
        r0 = 0, r1 = 1, r2 = 2, r3 = 3, r4 = 4, r5 = 5, r6 = 6, r7 = 7,
        r8 = 8, r9 = 9, r10 = 10, r11 = 11, r12 = 12, r13 = 13, r14 = 14, r15 = 15,
        r16 = 16, r17 = 17, r18 = 18, r19 = 19, r20 = 20, r21 = 21, r22 = 22, r23 = 23,
        r24 = 24, r25 = 25, r26 = 26, r27 = 27, r28 = 28, r29 = 29, r30 = 30, r31 = 31,
        r32 = 32, r33 = 33, r34 = 34, r35 = 35, r36 = 36, r37 = 37, r38 = 38, r39 = 39,
        r40 = 40, r41 = 41, r42 = 42, r43 = 43, r44 = 44, r45 = 45, r46 = 46, r47 = 47,
        r48 = 48, r49 = 49, r50 = 50, r51 = 51, r52 = 52, r53 = 53, r54 = 54, r55 = 55,
        r56 = 56, r57 = 57, r58 = 58, r59 = 59, r60 = 60, r61 = 61, r62 = 62, r63 = 63,
        r64 = 64, r65 = 65, r66 = 66, r67 = 67, r68 = 68, r69 = 69, r70 = 70, r71 = 71,
        r72 = 72, r73 = 73, r74 = 74, r75 = 75, r76 = 76, r77 = 77, r78 = 78, r79 = 79,
        r80 = 80, r81 = 81, r82 = 82, r83 = 83, r84 = 84, r85 = 85, r86 = 86, r87 = 87,
        r88 = 88, r89 = 89, r90 = 90, r91 = 91, r92 = 92, r93 = 93, r94 = 94, r95 = 95,
        r96 = 96, r97 = 97, r98 = 98, r99 = 99, r100 = 100, r101 = 101, r102 = 102, r103 = 103,
        r104 = 104, r105 = 105, r106 = 106, r107 = 107, r108 = 108, r109 = 109, r110 = 110, r111 = 111,
        r112 = 112, r113 = 113, r114 = 114, r115 = 115, r116 = 116, r117 = 117, r118 = 118, r119 = 119,
        r120 = 120, r121 = 121, r122 = 122, r123 = 123, r124 = 124, r125 = 125, r126 = 126, r127 = 127,
    );
}

/// An SPU/MFC channel identifier (`0..=127`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Channel(u8);

impl Channel {
    /// Creates a new SPU channel handle.
    ///
    /// # Panics
    ///
    /// Panics if `index >= 128`.
    #[must_use]
    pub const fn new(index: u8) -> Self {
        assert!(index < 128, "SPU channel index must be in 0..128");
        Self(index)
    }

    /// Returns the raw channel number (`0..=127`).
    #[must_use]
    pub const fn index(self) -> u8 {
        self.0
    }
}

impl From<u8> for Channel {
    #[inline]
    fn from(index: u8) -> Self {
        Self::new(index)
    }
}

/// Standard Cell SPU and MFC channel constants for `rdch`, `wrch`, and `rchcnt`.
#[allow(non_upper_case_globals)]
pub mod channels {
    use super::Channel;

    pub const SPU_RdEventStat: Channel = Channel::new(0);
    pub const SPU_WrEventMask: Channel = Channel::new(1);
    pub const SPU_WrEventAck: Channel = Channel::new(2);
    pub const SPU_RdSigNotify1: Channel = Channel::new(3);
    pub const SPU_RdSigNotify2: Channel = Channel::new(4);
    pub const SPU_WrDec: Channel = Channel::new(7);
    pub const SPU_RdDec: Channel = Channel::new(8);
    pub const MFC_WrMSSyncReq: Channel = Channel::new(9);
    pub const SPU_RdEventMask: Channel = Channel::new(11);
    pub const MFC_RdTagMask: Channel = Channel::new(12);
    pub const SPU_RdMachStat: Channel = Channel::new(13);
    pub const SPU_WrSRR0: Channel = Channel::new(14);
    pub const SPU_RdSRR0: Channel = Channel::new(15);
    pub const MFC_LSA: Channel = Channel::new(16);
    pub const MFC_EAH: Channel = Channel::new(17);
    pub const MFC_EAL: Channel = Channel::new(18);
    pub const MFC_Size: Channel = Channel::new(19);
    pub const MFC_TagID: Channel = Channel::new(20);
    pub const MFC_Cmd: Channel = Channel::new(21);
    pub const MFC_WrTagMask: Channel = Channel::new(22);
    pub const MFC_WrTagUpdate: Channel = Channel::new(23);
    pub const MFC_RdTagStat: Channel = Channel::new(24);
    pub const MFC_RdListStallStat: Channel = Channel::new(25);
    pub const MFC_WrListStallAck: Channel = Channel::new(26);
    pub const MFC_RdAtomicStat: Channel = Channel::new(27);
    pub const SPU_WrOutMbox: Channel = Channel::new(28);
    pub const SPU_RdInMbox: Channel = Channel::new(29);
    pub const SPU_WrOutIntrMbox: Channel = Channel::new(30);
}

/// Cell MFC (Memory Flow Controller) DMA command opcodes and tag update modes.
pub mod mfc {
    /// Maximum byte size of a single MFC DMA transfer (`16 KiB`).
    pub const MAX_DMA_SIZE: u32 = 16 * 1024;

    /// Transfer from Local Store to main memory (PPU EA).
    pub const PUT_CMD: u32 = 0x20;
    /// `PUT` with barrier (waits for preceding commands in the same tag group).
    pub const PUTB_CMD: u32 = 0x21;
    /// `PUT` with fence (preceding commands in the same tag group finish first).
    pub const PUTF_CMD: u32 = 0x22;
    /// List `PUT` from Local Store to main memory.
    pub const PUTL_CMD: u32 = 0x24;

    /// Transfer from main memory (PPU EA) to Local Store.
    pub const GET_CMD: u32 = 0x40;
    /// `GET` with barrier.
    pub const GETB_CMD: u32 = 0x41;
    /// `GET` with fence.
    pub const GETF_CMD: u32 = 0x42;
    /// List `GET` from main memory to Local Store.
    pub const GETL_CMD: u32 = 0x44;

    /// `MFC_WrTagUpdate`: return current tag status immediately.
    pub const TAG_UPDATE_IMMEDIATE: u32 = 0;
    /// `MFC_WrTagUpdate`: wait until any enabled tag group completes.
    pub const TAG_UPDATE_ANY: u32 = 1;
    /// `MFC_WrTagUpdate`: wait until all enabled tag groups complete.
    pub const TAG_UPDATE_ALL: u32 = 2;
}

/// A branch target label created by [`SpuAsm::create_label`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Label(usize);

/// A branch/load target: either a symbolic [`Label`] or a literal byte offset/address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A symbolic label resolved when finalizing the program.
    Label(Label),
    /// A raw signed byte displacement (for relative instructions) or byte address (for absolute).
    Offset(i32),
}

impl From<Label> for Target {
    #[inline]
    fn from(label: Label) -> Self {
        Self::Label(label)
    }
}

impl From<i32> for Target {
    #[inline]
    fn from(offset: i32) -> Self {
        Self::Offset(offset)
    }
}

/// Errors that can occur when resolving labels and finalizing SPU bytecode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsmError {
    /// A label was referenced by a branch/load but never bound with [`SpuAsm::bind_label`].
    UnboundLabel(usize),
    /// A branch or load displacement exceeded the instruction's representable range.
    DisplacementOutOfRange {
        /// Instruction index (in 4-byte words) where the fixup lives.
        insn_index: usize,
        /// Byte displacement that could not be encoded.
        byte_offset: i64,
    },
}

impl fmt::Display for AsmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnboundLabel(id) => write!(f, "SPU assembler label #{id} was never bound"),
            Self::DisplacementOutOfRange {
                insn_index,
                byte_offset,
            } => write!(
                f,
                "SPU branch/load displacement {byte_offset} bytes at instruction {insn_index} is out of range"
            ),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum FixupKind {
    /// PC-relative RI16 (`i16 = (target_bytes - pc_bytes) >> 2`).
    Rel16,
    /// Absolute RI16 (`i16 = (base_addr + target_bytes) >> 2`).
    Abs16,
}

#[derive(Clone, Copy, Debug)]
struct Fixup {
    insn_index: usize,
    label: Label,
    kind: FixupKind,
}

// ---------------------------------------------------------------------------
// Low-level Cell SPU ISA instruction encoders
// ---------------------------------------------------------------------------

#[inline]
const fn enc_rr(op: u16, rb: u8, ra: u8, rt: u8) -> u32 {
    ((op as u32) << 21)
        | (((rb as u32) & 0x7F) << 14)
        | (((ra as u32) & 0x7F) << 7)
        | ((rt as u32) & 0x7F)
}

#[inline]
const fn enc_rrr(op: u8, rt: u8, rb: u8, ra: u8, rc: u8) -> u32 {
    (((op as u32) & 0x0F) << 28)
        | (((rt as u32) & 0x7F) << 21)
        | (((rb as u32) & 0x7F) << 14)
        | (((ra as u32) & 0x7F) << 7)
        | ((rc as u32) & 0x7F)
}

#[inline]
const fn enc_ri7(op: u16, i7: i8, ra: u8, rt: u8) -> u32 {
    ((op as u32) << 21)
        | (((i7 as u32) & 0x7F) << 14)
        | (((ra as u32) & 0x7F) << 7)
        | ((rt as u32) & 0x7F)
}

#[inline]
const fn enc_ri8(op: u16, i8_val: u8, ra: u8, rt: u8) -> u32 {
    ((op as u32) << 22)
        | (((i8_val as u32) & 0xFF) << 14)
        | (((ra as u32) & 0x7F) << 7)
        | ((rt as u32) & 0x7F)
}

#[inline]
const fn enc_ri10(op: u8, i10: i16, ra: u8, rt: u8) -> u32 {
    ((op as u32) << 24)
        | (((i10 as u32) & 0x3FF) << 14)
        | (((ra as u32) & 0x7F) << 7)
        | ((rt as u32) & 0x7F)
}

#[inline]
const fn enc_ri16(op: u16, i16_val: i16, rt: u8) -> u32 {
    ((op as u32) << 23) | (((i16_val as u32) & 0xFFFF) << 7) | ((rt as u32) & 0x7F)
}

#[inline]
const fn enc_ri18(op: u8, i18: u32, rt: u8) -> u32 {
    ((op as u32) << 25) | ((i18 & 0x3_FFFF) << 7) | ((rt as u32) & 0x7F)
}

/// Cell SPU assembler and fluent bytecode builder.
///
/// Instructions are accumulated as 32-bit words and serialized as big-endian bytes
/// via [`finish`](Self::finish) or [`to_bytes`](Self::to_bytes).
#[derive(Clone, Debug, Default)]
pub struct SpuAsm {
    words: Vec<u32>,
    labels: Vec<Option<usize>>,
    fixups: Vec<Fixup>,
    base_addr: u32,
}

impl SpuAsm {
    /// Creates a new empty SPU assembler targeting Local Store base address `0x0`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            words: Vec::new(),
            labels: Vec::new(),
            fixups: Vec::new(),
            base_addr: 0,
        }
    }

    /// Creates a new empty SPU assembler with an explicit Local Store base address
    /// (used for resolving absolute `bra` / `brasl` labels).
    #[must_use]
    pub const fn with_base_addr(base_addr: u32) -> Self {
        Self {
            words: Vec::new(),
            labels: Vec::new(),
            fixups: Vec::new(),
            base_addr,
        }
    }

    /// Returns the number of 32-bit instructions emitted so far.
    #[must_use]
    pub const fn len_insns(&self) -> usize {
        self.words.len()
    }

    /// Returns the current emitted code size in bytes.
    #[must_use]
    pub const fn len_bytes(&self) -> usize {
        self.words.len() * 4
    }

    /// Returns `true` if no instructions have been emitted yet.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Allocates a new unbound [`Label`].
    pub fn create_label(&mut self) -> Label {
        let id = self.labels.len();
        self.labels.push(None);
        Label(id)
    }

    /// Binds `label` to the current instruction position.
    ///
    /// # Panics
    ///
    /// Panics if `label` was already bound.
    pub fn bind_label(&mut self, label: Label) -> &mut Self {
        let slot = &mut self.labels[label.0];
        assert!(slot.is_none(), "SPU label #{} bound more than once", label.0);
        *slot = Some(self.words.len());
        self
    }

    /// Emits a raw 32-bit SPU instruction word.
    pub fn emit_raw(&mut self, word: u32) -> &mut Self {
        self.words.push(word);
        self
    }

    /// Pads the emitted instruction stream with `lnop` until its byte length is
    /// a multiple of 16 bytes (one quadword, required for SPU Local Store / DMA).
    pub fn align_16(&mut self) -> &mut Self {
        while !self.words.len().is_multiple_of(4) {
            self.lnop();
        }
        self
    }

    /// Resolves all label fixups and returns the assembled big-endian machine code.
    ///
    /// # Errors
    ///
    /// Returns [`AsmError::UnboundLabel`] if any referenced label was not bound,
    /// or [`AsmError::DisplacementOutOfRange`] if a branch/load target is too far.
    pub fn try_to_bytes(&self) -> Result<Vec<u8>, AsmError> {
        let mut resolved = self.words.clone();
        for fixup in &self.fixups {
            let target_insn = self.labels[fixup.label.0]
                .ok_or(AsmError::UnboundLabel(fixup.label.0))?;
            let word_offset: i64 = match fixup.kind {
                FixupKind::Rel16 => (target_insn as i64) - (fixup.insn_index as i64),
                FixupKind::Abs16 => ((self.base_addr as i64) >> 2) + (target_insn as i64),
            };
            let i16_val = i16::try_from(word_offset).map_err(|_| {
                AsmError::DisplacementOutOfRange {
                    insn_index: fixup.insn_index,
                    byte_offset: word_offset * 4,
                }
            })?;
            resolved[fixup.insn_index] |= ((i16_val as u32) & 0xFFFF) << 7;
        }

        let mut bytes = Vec::with_capacity(resolved.len() * 4);
        for word in resolved {
            bytes.extend_from_slice(&word.to_be_bytes());
        }
        Ok(bytes)
    }

    /// Resolves all label fixups and returns the assembled big-endian machine code,
    /// consuming `self`.
    ///
    /// # Errors
    ///
    /// Returns an [`AsmError`] if any label is unbound or out of range.
    pub fn try_finish(self) -> Result<Vec<u8>, AsmError> {
        self.try_to_bytes()
    }

    /// Resolves all label fixups and returns the assembled big-endian machine code.
    ///
    /// # Panics
    ///
    /// Panics if any referenced label is unbound or out of range.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        self.try_to_bytes()
            .unwrap_or_else(|e| panic!("SPU assembly failed: {e}"))
    }

    /// Consumes the assembler and returns the assembled big-endian machine code.
    ///
    /// # Panics
    ///
    /// Panics if any referenced label is unbound or out of range.
    #[must_use]
    pub fn finish(self) -> Vec<u8> {
        self.to_bytes()
    }

    fn emit_ri16_target(
        &mut self,
        op: u16,
        rt: u8,
        target: Target,
        kind: FixupKind,
    ) -> &mut Self {
        let insn_index = self.words.len();
        match target {
            Target::Label(label) => {
                self.words.push(enc_ri16(op, 0, rt));
                self.fixups.push(Fixup {
                    insn_index,
                    label,
                    kind,
                });
            }
            Target::Offset(byte_offset) => {
                debug_assert!(
                    byte_offset & 3 == 0,
                    "SPU RI16 branch/load target must be 4-byte aligned"
                );
                let i16_val = (byte_offset >> 2) as i16;
                self.words.push(enc_ri16(op, i16_val, rt));
            }
        }
        self
    }

    // -----------------------------------------------------------------------
    // Control & Synchronization
    // -----------------------------------------------------------------------

    /// `stop signal` — Stop and Signal (`0..=0x3FFF`).
    ///
    /// On a Raw SPU, `stop 0x2000` halts execution and reports `0x2000` in `SPU_Status`.
    /// On a managed LV2 SPU thread, `stop 0x0102` exits the thread with status in `$r3`.
    pub fn stop(&mut self, signal: u16) -> &mut Self {
        debug_assert!(signal <= 0x3FFF, "stop signal must fit in 14 bits");
        self.emit_raw(u32::from(signal & 0x3FFF))
    }

    /// `stopd ra, rb, rc` — Stop and Signal with Dependencies.
    pub fn stopd(
        &mut self,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
        rc: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x140, rc.into().0, rb.into().0, ra.into().0))
    }

    /// `lnop` — No Operation (Load/Odd pipeline).
    pub fn lnop(&mut self) -> &mut Self {
        self.emit_raw(enc_rr(0x001, 0, 0, 0))
    }

    /// `nop` — No Operation (Execute/Even pipeline).
    pub fn nop(&mut self) -> &mut Self {
        self.emit_raw(enc_rr(0x201, 0, 0, 0))
    }

    /// `sync` — Synchronize.
    pub fn sync(&mut self) -> &mut Self {
        self.emit_raw(enc_rr(0x002, 0, 0, 0))
    }

    /// `dsync` — Synchronize Data.
    pub fn dsync(&mut self) -> &mut Self {
        self.emit_raw(enc_rr(0x003, 0, 0, 0))
    }

    // -----------------------------------------------------------------------
    // Constant Formation (Immediates)
    // -----------------------------------------------------------------------

    /// `il rt, imm16` — Immediate Load Word (sign-extended to all 4 word slots).
    pub fn il(&mut self, rt: impl Into<Reg>, imm: i16) -> &mut Self {
        self.emit_raw(enc_ri16(0x081, imm, rt.into().0))
    }

    /// `ilh rt, imm16` — Immediate Load Halfword (splatted to all 8 halfwords).
    pub fn ilh(&mut self, rt: impl Into<Reg>, imm: u16) -> &mut Self {
        self.emit_raw(enc_ri16(0x083, imm as i16, rt.into().0))
    }

    /// `ilhu rt, imm16` — Immediate Load Halfword Upper (low 16 bits zeroed in all 4 words).
    pub fn ilhu(&mut self, rt: impl Into<Reg>, imm: u16) -> &mut Self {
        self.emit_raw(enc_ri16(0x082, imm as i16, rt.into().0))
    }

    /// `iohl rt, imm16` — Immediate OR Halfword Lower.
    pub fn iohl(&mut self, rt: impl Into<Reg>, imm: u16) -> &mut Self {
        self.emit_raw(enc_ri16(0x0C1, imm as i16, rt.into().0))
    }

    /// `ila rt, imm18` — Immediate Load Address (18-bit zero-extended to all 4 words).
    pub fn ila(&mut self, rt: impl Into<Reg>, imm: u32) -> &mut Self {
        debug_assert!(imm <= 0x3_FFFF, "ila immediate must fit in 18 bits");
        self.emit_raw(enc_ri18(0x21, imm, rt.into().0))
    }

    /// `fsmbi rt, mask16` — Form Select Mask for Bytes Immediate.
    pub fn fsmbi(&mut self, rt: impl Into<Reg>, mask: u16) -> &mut Self {
        self.emit_raw(enc_ri16(0x065, mask as i16, rt.into().0))
    }

    /// Convenience pseudo-instruction: loads a full 32-bit immediate into all 4 word
    /// slots of `rt` using `ilhu` + `iohl` (or just `il`/`ila` when it fits).
    pub fn li32(&mut self, rt: impl Into<Reg>, val: u32) -> &mut Self {
        let rt = rt.into();
        if val <= 0x3_FFFF {
            self.ila(rt, val)
        } else if (val as i32) >= i32::from(i16::MIN) && (val as i32) <= i32::from(i16::MAX) {
            self.il(rt, val as i16)
        } else {
            self.ilhu(rt, (val >> 16) as u16)
                .iohl(rt, (val & 0xFFFF) as u16)
        }
    }

    // -----------------------------------------------------------------------
    // Memory Load / Store (Local Store)
    // -----------------------------------------------------------------------

    /// `lqd rt, disp(ra)` — Load Quadword (d-form). `disp` is a 16-byte-aligned byte offset.
    pub fn lqd(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, disp: i16) -> &mut Self {
        debug_assert!(disp & 0xF == 0, "lqd displacement must be 16-byte aligned");
        self.emit_raw(enc_ri10(0x34, disp >> 4, ra.into().0, rt.into().0))
    }

    /// `stqd rt, disp(ra)` — Store Quadword (d-form). `disp` is a 16-byte-aligned byte offset.
    pub fn stqd(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, disp: i16) -> &mut Self {
        debug_assert!(disp & 0xF == 0, "stqd displacement must be 16-byte aligned");
        self.emit_raw(enc_ri10(0x24, disp >> 4, ra.into().0, rt.into().0))
    }

    /// `lqx rt, ra, rb` — Load Quadword (x-form, address `(ra + rb) & !0xF`).
    pub fn lqx(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x1C4, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `stqx rt, ra, rb` — Store Quadword (x-form, address `(ra + rb) & !0xF`).
    pub fn stqx(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x144, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `lqa rt, addr` — Load Quadword (a-form, absolute LS byte address).
    pub fn lqa(&mut self, rt: impl Into<Reg>, addr: impl Into<Target>) -> &mut Self {
        self.emit_ri16_target(0x061, rt.into().0, addr.into(), FixupKind::Abs16)
    }

    /// `stqa rt, addr` — Store Quadword (a-form, absolute LS byte address).
    pub fn stqa(&mut self, rt: impl Into<Reg>, addr: impl Into<Target>) -> &mut Self {
        self.emit_ri16_target(0x041, rt.into().0, addr.into(), FixupKind::Abs16)
    }

    /// `lqr rt, target` — Load Quadword Instruction Relative.
    pub fn lqr(&mut self, rt: impl Into<Reg>, target: impl Into<Target>) -> &mut Self {
        self.emit_ri16_target(0x067, rt.into().0, target.into(), FixupKind::Rel16)
    }

    /// `stqr rt, target` — Store Quadword Instruction Relative.
    pub fn stqr(&mut self, rt: impl Into<Reg>, target: impl Into<Target>) -> &mut Self {
        self.emit_ri16_target(0x047, rt.into().0, target.into(), FixupKind::Rel16)
    }

    // -----------------------------------------------------------------------
    // Integer Arithmetic
    // -----------------------------------------------------------------------

    /// `a rt, ra, rb` — Add Word (4x i32).
    pub fn a(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, rb: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x0C0, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `ah rt, ra, rb` — Add Halfword (8x i16).
    pub fn ah(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, rb: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x0C8, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `ai rt, ra, imm10` — Add Word Immediate (`-512..=511`).
    pub fn ai(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i16) -> &mut Self {
        self.emit_raw(enc_ri10(0x1C, imm, ra.into().0, rt.into().0))
    }

    /// `ahi rt, ra, imm10` — Add Halfword Immediate (`-512..=511`).
    pub fn ahi(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i16) -> &mut Self {
        self.emit_raw(enc_ri10(0x1D, imm, ra.into().0, rt.into().0))
    }

    /// `sf rt, ra, rb` — Subtract From Word (`rb - ra`).
    pub fn sf(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, rb: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x040, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `sfh rt, ra, rb` — Subtract From Halfword (`rb - ra`).
    pub fn sfh(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x048, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `sfi rt, ra, imm10` — Subtract From Word Immediate (`imm - ra`).
    pub fn sfi(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i16) -> &mut Self {
        self.emit_raw(enc_ri10(0x0C, imm, ra.into().0, rt.into().0))
    }

    /// `sfhi rt, ra, imm10` — Subtract From Halfword Immediate (`imm - ra`).
    pub fn sfhi(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i16) -> &mut Self {
        self.emit_raw(enc_ri10(0x0D, imm, ra.into().0, rt.into().0))
    }

    /// `mpy rt, ra, rb` — Multiply (16x16 -> 32 signed).
    pub fn mpy(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x3C4, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `mpyu rt, ra, rb` — Multiply Unsigned (16x16 -> 32 unsigned).
    pub fn mpyu(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x3CC, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `mpyh rt, ra, rb` — Multiply High.
    pub fn mpyh(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x3C5, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `mpyi rt, ra, imm10` — Multiply Immediate.
    pub fn mpyi(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i16) -> &mut Self {
        self.emit_raw(enc_ri10(0x74, imm, ra.into().0, rt.into().0))
    }

    /// `mpyui rt, ra, imm10` — Multiply Unsigned Immediate.
    pub fn mpyui(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i16) -> &mut Self {
        self.emit_raw(enc_ri10(0x75, imm, ra.into().0, rt.into().0))
    }

    /// `mpya rt, ra, rb, rc` — Multiply and Add (`ra * rb + rc`).
    pub fn mpya(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
        rc: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rrr(0xC, rt.into().0, rb.into().0, ra.into().0, rc.into().0))
    }

    /// `mpyhh rt, ra, rb` — Multiply High High (`ra_hi16 * rb_hi16`, signed).
    pub fn mpyhh(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x3C6, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `mpyhha rt, ra, rb` — Multiply High High and Add (`rt += ra_hi16 * rb_hi16`, signed).
    pub fn mpyhha(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x346, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `xsbh rt, ra` — Extend Sign Byte to Halfword (8x `i8` -> 8x `i16`).
    pub fn xsbh(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x2B6, 0, ra.into().0, rt.into().0))
    }

    /// `xshw rt, ra` — Extend Sign Halfword to Word (4x `i16` -> 4x `i32`).
    pub fn xshw(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x2AE, 0, ra.into().0, rt.into().0))
    }

    /// `clz rt, ra` — Count Leading Zeros (4x u32).
    pub fn clz(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x2A5, 0, ra.into().0, rt.into().0))
    }

    /// `cntb rt, ra` — Count Ones in Bytes (16x u8).
    pub fn cntb(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x2B4, 0, ra.into().0, rt.into().0))
    }

    // -----------------------------------------------------------------------
    // Logical / Bitwise
    // -----------------------------------------------------------------------

    /// `and rt, ra, rb` — Bitwise AND.
    pub fn and(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x0C1, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `andc rt, ra, rb` — Bitwise AND with Complement (`ra & !rb`).
    pub fn andc(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x2C1, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `andi rt, ra, imm10` — AND Word Immediate.
    pub fn andi(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i16) -> &mut Self {
        self.emit_raw(enc_ri10(0x14, imm, ra.into().0, rt.into().0))
    }

    /// `or rt, ra, rb` — Bitwise OR.
    pub fn or(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, rb: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x041, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `orc rt, ra, rb` — Bitwise OR with Complement (`ra | !rb`).
    pub fn orc(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x2C9, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `ori rt, ra, imm10` — OR Word Immediate.
    pub fn ori(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i16) -> &mut Self {
        self.emit_raw(enc_ri10(0x04, imm, ra.into().0, rt.into().0))
    }

    /// `xor rt, ra, rb` — Bitwise XOR.
    pub fn xor(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x241, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `xori rt, ra, imm10` — XOR Word Immediate.
    pub fn xori(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i16) -> &mut Self {
        self.emit_raw(enc_ri10(0x44, imm, ra.into().0, rt.into().0))
    }

    /// `nand rt, ra, rb` — Bitwise NAND.
    pub fn nand(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x0C9, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `nor rt, ra, rb` — Bitwise NOR.
    pub fn nor(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x049, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `eqv rt, ra, rb` — Bitwise Equivalent (`!(ra ^ rb)`).
    pub fn eqv(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x249, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `ori rt, ra, 0` — Register move pseudo-instruction (`lr` / `mov`).
    pub fn mov(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>) -> &mut Self {
        self.ori(rt, ra, 0)
    }

    // -----------------------------------------------------------------------
    // Shift, Rotate & Permute
    // -----------------------------------------------------------------------

    /// `shl rt, ra, rb` — Shift Left Word.
    pub fn shl(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x05B, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `shli rt, ra, imm7` — Shift Left Word Immediate.
    pub fn shli(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i8) -> &mut Self {
        self.emit_raw(enc_ri7(0x07B, imm, ra.into().0, rt.into().0))
    }

    /// `rot rt, ra, rb` — Rotate Word.
    pub fn rot(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x058, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `roti rt, ra, imm7` — Rotate Word Immediate.
    pub fn roti(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i8) -> &mut Self {
        self.emit_raw(enc_ri7(0x078, imm, ra.into().0, rt.into().0))
    }

    /// `rotm rt, ra, rb` — Rotate and Mask Word (logical right shift when `rb` is negative).
    pub fn rotm(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x059, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `rotmi rt, ra, imm7` — Rotate and Mask Word Immediate.
    pub fn rotmi(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i8) -> &mut Self {
        self.emit_raw(enc_ri7(0x079, imm, ra.into().0, rt.into().0))
    }

    /// `rotma rt, ra, rb` — Rotate and Mask Algebraic Word (arithmetic right shift).
    pub fn rotma(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x05A, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `rotmai rt, ra, imm7` — Rotate and Mask Algebraic Word Immediate.
    pub fn rotmai(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i8) -> &mut Self {
        self.emit_raw(enc_ri7(0x07A, imm, ra.into().0, rt.into().0))
    }

    /// `rotqby rt, ra, rb` — Rotate Quadword by Bytes.
    pub fn rotqby(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x1DC, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `rotqbyi rt, ra, imm7` — Rotate Quadword by Bytes Immediate.
    pub fn rotqbyi(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i8) -> &mut Self {
        self.emit_raw(enc_ri7(0x1FC, imm, ra.into().0, rt.into().0))
    }

    /// `shlqbyi rt, ra, imm7` — Shift Left Quadword by Bytes Immediate.
    pub fn shlqbyi(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i8) -> &mut Self {
        self.emit_raw(enc_ri7(0x1FF, imm, ra.into().0, rt.into().0))
    }

    /// `shufb rt, ra, rb, rc` — Shuffle Bytes.
    pub fn shufb(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
        rc: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rrr(0xB, rt.into().0, rb.into().0, ra.into().0, rc.into().0))
    }

    /// `selb rt, ra, rb, rc` — Select Bits (`(ra & !rc) | (rb & rc)`).
    pub fn selb(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
        rc: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rrr(0x8, rt.into().0, rb.into().0, ra.into().0, rc.into().0))
    }

    // -----------------------------------------------------------------------
    // Integer Comparisons
    // -----------------------------------------------------------------------

    /// `ceq rt, ra, rb` — Compare Equal Word.
    pub fn ceq(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x3C0, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `ceqi rt, ra, imm10` — Compare Equal Word Immediate.
    pub fn ceqi(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i16) -> &mut Self {
        self.emit_raw(enc_ri10(0x7C, imm, ra.into().0, rt.into().0))
    }

    /// `cgt rt, ra, rb` — Compare Greater Than Word (signed).
    pub fn cgt(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x240, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `cgti rt, ra, imm10` — Compare Greater Than Word Immediate (signed).
    pub fn cgti(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i16) -> &mut Self {
        self.emit_raw(enc_ri10(0x4C, imm, ra.into().0, rt.into().0))
    }

    /// `clgt rt, ra, rb` — Compare Logical Greater Than Word (unsigned).
    pub fn clgt(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x2C0, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `clgti rt, ra, imm10` — Compare Logical Greater Than Word Immediate (unsigned).
    pub fn clgti(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, imm: i16) -> &mut Self {
        self.emit_raw(enc_ri10(0x5C, imm, ra.into().0, rt.into().0))
    }

    // -----------------------------------------------------------------------
    // Floating-Point SIMD (4x f32 / 2x f64)
    // -----------------------------------------------------------------------

    /// `fa rt, ra, rb` — Floating Add (`4x f32`).
    pub fn fa(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, rb: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x2C4, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `fs rt, ra, rb` — Floating Subtract (`4x f32`: `ra - rb`).
    pub fn fs(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, rb: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x2C5, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `fm rt, ra, rb` — Floating Multiply (`4x f32`).
    pub fn fm(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, rb: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x2C6, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `fma rt, ra, rb, rc` — Floating Multiply and Add (`ra * rb + rc`, `4x f32`).
    pub fn fma(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
        rc: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rrr(0xE, rt.into().0, rb.into().0, ra.into().0, rc.into().0))
    }

    /// `fms rt, ra, rb, rc` — Floating Multiply and Subtract (`ra * rb - rc`, `4x f32`).
    pub fn fms(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
        rc: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rrr(0xF, rt.into().0, rb.into().0, ra.into().0, rc.into().0))
    }

    /// `fnms rt, ra, rb, rc` — Floating Negative Multiply and Subtract (`-(ra * rb - rc)`, `4x f32`).
    pub fn fnms(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
        rc: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rrr(0xD, rt.into().0, rb.into().0, ra.into().0, rc.into().0))
    }

    /// `dfa rt, ra, rb` — Double Floating Add (`2x f64`).
    pub fn dfa(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x2CC, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `dfs rt, ra, rb` — Double Floating Subtract (`2x f64`).
    pub fn dfs(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x2CD, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `dfm rt, ra, rb` — Double Floating Multiply (`2x f64`).
    pub fn dfm(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x2CE, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `fceq rt, ra, rb` — Floating Compare Equal (`4x f32`).
    pub fn fceq(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x3C2, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `fcgt rt, ra, rb` — Floating Compare Greater Than (`4x f32`).
    pub fn fcgt(
        &mut self,
        rt: impl Into<Reg>,
        ra: impl Into<Reg>,
        rb: impl Into<Reg>,
    ) -> &mut Self {
        self.emit_raw(enc_rr(0x2C2, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `frest rt, ra` — Floating Reciprocal Estimate.
    pub fn frest(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x1B8, 0, ra.into().0, rt.into().0))
    }

    /// `frsqest rt, ra` — Floating Reciprocal Absolute Square Root Estimate.
    pub fn frsqest(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x1B9, 0, ra.into().0, rt.into().0))
    }

    /// `fi rt, ra, rb` — Floating Interpolate.
    pub fn fi(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, rb: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x3D4, rb.into().0, ra.into().0, rt.into().0))
    }

    /// `csflt rt, ra, scale` — Convert Signed Integer to Floating (`scale` in `0..=155`).
    pub fn csflt(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, scale: u8) -> &mut Self {
        self.emit_raw(enc_ri8(0x1DA, 155u8.wrapping_sub(scale), ra.into().0, rt.into().0))
    }

    /// `cuflt rt, ra, scale` — Convert Unsigned Integer to Floating (`scale` in `0..=155`).
    pub fn cuflt(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, scale: u8) -> &mut Self {
        self.emit_raw(enc_ri8(0x1DB, 155u8.wrapping_sub(scale), ra.into().0, rt.into().0))
    }

    /// `cflts rt, ra, scale` — Convert Floating to Signed Integer (`scale` in `0..=173`).
    pub fn cflts(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, scale: u8) -> &mut Self {
        self.emit_raw(enc_ri8(0x1D8, 173u8.wrapping_sub(scale), ra.into().0, rt.into().0))
    }

    /// `cfltu rt, ra, scale` — Convert Floating to Unsigned Integer (`scale` in `0..=173`).
    pub fn cfltu(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>, scale: u8) -> &mut Self {
        self.emit_raw(enc_ri8(0x1D9, 173u8.wrapping_sub(scale), ra.into().0, rt.into().0))
    }

    // -----------------------------------------------------------------------
    // Branches
    // -----------------------------------------------------------------------

    /// `br target` — Branch Relative.
    pub fn br(&mut self, target: impl Into<Target>) -> &mut Self {
        self.emit_ri16_target(0x064, 0, target.into(), FixupKind::Rel16)
    }

    /// `bra target` — Branch Absolute.
    pub fn bra(&mut self, target: impl Into<Target>) -> &mut Self {
        self.emit_ri16_target(0x060, 0, target.into(), FixupKind::Abs16)
    }

    /// `brsl rt, target` — Branch Relative and Set Link.
    pub fn brsl(&mut self, rt: impl Into<Reg>, target: impl Into<Target>) -> &mut Self {
        self.emit_ri16_target(0x066, rt.into().0, target.into(), FixupKind::Rel16)
    }

    /// `brasl rt, target` — Branch Absolute and Set Link.
    pub fn brasl(&mut self, rt: impl Into<Reg>, target: impl Into<Target>) -> &mut Self {
        self.emit_ri16_target(0x062, rt.into().0, target.into(), FixupKind::Abs16)
    }

    /// `brz rt, target` — Branch Relative If Zero (word slot 0 of `rt` == 0).
    pub fn brz(&mut self, rt: impl Into<Reg>, target: impl Into<Target>) -> &mut Self {
        self.emit_ri16_target(0x040, rt.into().0, target.into(), FixupKind::Rel16)
    }

    /// `brnz rt, target` — Branch Relative If Not Zero (word slot 0 of `rt` != 0).
    pub fn brnz(&mut self, rt: impl Into<Reg>, target: impl Into<Target>) -> &mut Self {
        self.emit_ri16_target(0x042, rt.into().0, target.into(), FixupKind::Rel16)
    }

    /// `brhz rt, target` — Branch Relative If Halfword Zero.
    pub fn brhz(&mut self, rt: impl Into<Reg>, target: impl Into<Target>) -> &mut Self {
        self.emit_ri16_target(0x044, rt.into().0, target.into(), FixupKind::Rel16)
    }

    /// `brhnz rt, target` — Branch Relative If Halfword Not Zero.
    pub fn brhnz(&mut self, rt: impl Into<Reg>, target: impl Into<Target>) -> &mut Self {
        self.emit_ri16_target(0x046, rt.into().0, target.into(), FixupKind::Rel16)
    }

    /// `bi ra` — Branch Indirect (to word slot 0 of `ra`).
    pub fn bi(&mut self, ra: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x1A8, 0, ra.into().0, 0))
    }

    /// `bisl rt, ra` — Branch Indirect and Set Link.
    pub fn bisl(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x1A9, 0, ra.into().0, rt.into().0))
    }

    /// `biz rt, ra` — Branch Indirect If Zero.
    pub fn biz(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x128, 0, ra.into().0, rt.into().0))
    }

    /// `binz rt, ra` — Branch Indirect If Not Zero.
    pub fn binz(&mut self, rt: impl Into<Reg>, ra: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x129, 0, ra.into().0, rt.into().0))
    }

    // -----------------------------------------------------------------------
    // Channels (Mailboxes, Events, MFC DMA)
    // -----------------------------------------------------------------------

    /// `rdch rt, ca` — Read Channel.
    pub fn rdch(&mut self, rt: impl Into<Reg>, ca: impl Into<Channel>) -> &mut Self {
        self.emit_raw(enc_rr(0x00D, 0, ca.into().0, rt.into().0))
    }

    /// `rchcnt rt, ca` — Read Channel Count.
    pub fn rchcnt(&mut self, rt: impl Into<Reg>, ca: impl Into<Channel>) -> &mut Self {
        self.emit_raw(enc_rr(0x00F, 0, ca.into().0, rt.into().0))
    }

    /// `wrch ca, rt` — Write Channel.
    pub fn wrch(&mut self, ca: impl Into<Channel>, rt: impl Into<Reg>) -> &mut Self {
        self.emit_raw(enc_rr(0x10D, 0, ca.into().0, rt.into().0))
    }

    // -----------------------------------------------------------------------
    // MFC DMA Convenience Sequences
    // -----------------------------------------------------------------------

    /// Emits the 6-instruction MFC DMA issue sequence (`LSA`, `EAH`, `EAL`,
    /// `Size`, `TagID`, `Cmd`).
    ///
    /// Each argument is a register whose preferred word slot (slot 0) holds the
    /// corresponding DMA parameter.
    pub fn mfc_dma(
        &mut self,
        lsa: impl Into<Reg>,
        eah: impl Into<Reg>,
        eal: impl Into<Reg>,
        size: impl Into<Reg>,
        tag: impl Into<Reg>,
        cmd: impl Into<Reg>,
    ) -> &mut Self {
        self.wrch(channels::MFC_LSA, lsa)
            .wrch(channels::MFC_EAH, eah)
            .wrch(channels::MFC_EAL, eal)
            .wrch(channels::MFC_Size, size)
            .wrch(channels::MFC_TagID, tag)
            .wrch(channels::MFC_Cmd, cmd)
    }

    /// Emits the 4-instruction MFC tag-group completion wait sequence
    /// (`MFC_TAG_UPDATE_ALL`), storing the resulting tag status mask in `status_dst`.
    pub fn mfc_wait_tag(
        &mut self,
        tag_mask: impl Into<Reg>,
        status_dst: impl Into<Reg>,
    ) -> &mut Self {
        let dst = status_dst.into();
        self.wrch(channels::MFC_WrTagMask, tag_mask)
            .il(dst, mfc::TAG_UPDATE_ALL as i16)
            .wrch(channels::MFC_WrTagUpdate, dst)
            .rdch(dst, channels::MFC_RdTagStat)
    }
}

#[cfg(test)]
mod tests {
    use super::{channels::*, regs::*, AsmError, SpuAsm};

    fn words(bytes: &[u8]) -> alloc::vec::Vec<u32> {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_be_bytes)
            .collect()
    }

    #[test]
    fn encodes_rr_and_control_insns() {
        let mut spu = SpuAsm::new();
        spu.fa(r3, r3, r4)
            .fs(3, 1, 2)
            .fm(r5, r6, r7)
            .a(r10, r11, r12)
            .nop()
            .lnop()
            .stop(0x2000);

        let w = words(&spu.to_bytes());
        assert_eq!(
            w,
            [
                // fa $3, $3, $4 -> (0x2C4 << 21) | (4 << 14) | (3 << 7) | 3
                0x5881_0183,
                // fs $3, $1, $2 -> (0x2C5 << 21) | (2 << 14) | (1 << 7) | 3
                0x58A0_8083,
                // fm $5, $6, $7 -> (0x2C6 << 21) | (7 << 14) | (6 << 7) | 5
                0x58C1_C305,
                // a $10, $11, $12 -> (0x0C0 << 21) | (12 << 14) | (11 << 7) | 10
                0x1803_058A,
                // nop -> 0x201 << 21
                0x4020_0000,
                // lnop -> 0x001 << 21
                0x0020_0000,
                // stop 0x2000
                0x0000_2000,
            ]
        );
    }

    #[test]
    fn encodes_rrr_instructions() {
        let mut spu = SpuAsm::new();
        spu.fma(r3, r4, r5, r6)
            .shufb(r1, r2, r3, r4)
            .selb(r7, r8, r9, r10);

        let w = words(&spu.finish());
        assert_eq!(
            w,
            [
                // fma $3, $4, $5, $6 -> (0xE << 28) | (3 << 21) | (5 << 14) | (4 << 7) | 6
                0xE061_4206,
                // shufb $1, $2, $3, $4 -> (0xB << 28) | (1 << 21) | (3 << 14) | (2 << 7) | 4
                0xB020_C104,
                // selb $7, $8, $9, $10 -> (0x8 << 28) | (7 << 21) | (9 << 14) | (8 << 7) | 10
                0x80E2_440A,
            ]
        );
    }

    #[test]
    fn encodes_immediates_and_loads_stores() {
        let mut spu = SpuAsm::new();
        spu.il(r3, 42)
            .ila(r4, 0x1_0000)
            .lqd(r5, r1, 16)
            .stqd(r5, r1, -16)
            .ai(r6, r6, -1)
            .wrch(SPU_WrOutMbox, r3)
            .rdch(r4, SPU_RdInMbox);

        let w = words(&spu.finish());
        assert_eq!(
            w,
            [
                // il $3, 42 -> (0x081 << 23) | (42 << 7) | 3
                0x4080_1503,
                // ila $4, 0x10000 -> (0x21 << 25) | (0x10000 << 7) | 4
                0x4280_0004,
                // lqd $5, 16($1) -> (0x34 << 24) | (1 << 14) | (1 << 7) | 5
                0x3400_4085,
                // stqd $5, -16($1) -> (0x24 << 24) | (0x3FF << 14) | (1 << 7) | 5
                0x24FF_C085,
                // ai $6, $6, -1 -> (0x1C << 24) | (0x3FF << 14) | (6 << 7) | 6
                0x1CFF_C306,
                // wrch $SPU_WrOutMbox(28), $3 -> (0x10D << 21) | (28 << 7) | 3
                0x21A0_0E03,
                // rdch $4, $SPU_RdInMbox(29) -> (0x00D << 21) | (29 << 7) | 4
                0x01A0_0E84,
            ]
        );
    }

    #[test]
    fn resolves_backward_and_forward_labels() {
        let mut spu = SpuAsm::new();
        let loop_start = spu.create_label();
        let done = spu.create_label();

        spu.brz(r5, done) // insn 0 -> target insn 4 (+4 words = +16 bytes)
            .bind_label(loop_start) // insn 1
            .fa(r3, r3, r4) // insn 1
            .ai(r5, r5, -1) // insn 2
            .brnz(r5, loop_start) // insn 3 -> target insn 1 (-2 words = -8 bytes)
            .bind_label(done) // insn 4
            .stop(0x2000); // insn 4

        let w = words(&spu.finish());
        assert_eq!(w.len(), 5);
        // brz $5, +4 words -> (0x040 << 23) | (4 << 7) | 5
        assert_eq!(w[0], 0x2000_0205);
        // brnz $5, -2 words -> (0x042 << 23) | (0xFFFE << 7) | 5
        assert_eq!(w[3], 0x217F_FF05);
        assert_eq!(w[4], 0x0000_2000);
    }

    #[test]
    fn unbound_label_returns_error() {
        let mut spu = SpuAsm::new();
        let missing = spu.create_label();
        spu.br(missing);
        assert_eq!(spu.try_finish(), Err(AsmError::UnboundLabel(0)));
    }

    #[test]
    fn align_16_pads_with_lnop() {
        let mut spu = SpuAsm::new();
        spu.stop(0x2000).align_16();
        let w = words(&spu.finish());
        assert_eq!(w, [0x0000_2000, 0x0020_0000, 0x0020_0000, 0x0020_0000]);
    }

    #[test]
    fn encodes_mfc_dma_and_wait_sequences() {
        let mut spu = SpuAsm::new();
        spu.mfc_dma(r3, r4, r5, r6, r7, r8).mfc_wait_tag(r9, r10);
        let w = words(&spu.finish());
        assert_eq!(w.len(), 10);
        // wrch MFC_LSA(16), r3 -> (0x10D << 21) | (16 << 7) | 3
        assert_eq!(w[0], 0x21A0_0803);
        // wrch MFC_Cmd(21), r8 -> (0x10D << 21) | (21 << 7) | 8
        assert_eq!(w[5], 0x21A0_0A88);
        // wrch MFC_WrTagMask(22), r9
        assert_eq!(w[6], 0x21A0_0B09);
        // il r10, 2 (MFC_TAG_UPDATE_ALL)
        assert_eq!(w[7], 0x4080_010A);
        // wrch MFC_WrTagUpdate(23), r10
        assert_eq!(w[8], 0x21A0_0B8A);
        // rdch r10, MFC_RdTagStat(24)
        assert_eq!(w[9], 0x01A0_0C0A);
    }

    #[test]
    fn encodes_float_int_conversions() {
        let mut spu = SpuAsm::new();
        spu.csflt(r3, r4, 0)
            .cuflt(r3, r4, 0)
            .cflts(r3, r4, 0)
            .cfltu(r3, r4, 0);
        let w = words(&spu.finish());
        assert_eq!(
            w,
            [
                // csflt $3, $4, 0 -> (0x1DA << 22) | (155 << 14) | (4 << 7) | 3
                0x76A6_C203,
                // cuflt $3, $4, 0 -> (0x1DB << 22) | (155 << 14) | (4 << 7) | 3
                0x76E6_C203,
                // cflts $3, $4, 0 -> (0x1D8 << 22) | (173 << 14) | (4 << 7) | 3
                0x762B_4203,
                // cfltu $3, $4, 0 -> (0x1D9 << 22) | (173 << 14) | (4 << 7) | 3
                0x766B_4203,
            ]
        );
    }
}
