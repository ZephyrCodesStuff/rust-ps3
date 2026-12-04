//! NV40 / RSX Fragment Program (FP) instruction encoder and builder.

use alloc::vec::Vec;

use crate::{Swizzle, WriteMask};

/// RSX Fragment Program opcodes (6 bits).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FpOp {
    Nop = 0x00,
    Mov = 0x01,
    Mul = 0x02,
    Add = 0x03,
    Mad = 0x04,
    Dp3 = 0x05,
    Dp4 = 0x06,
    Dst = 0x07,
    Min = 0x08,
    Max = 0x09,
    Slt = 0x0A,
    Sge = 0x0B,
    Sle = 0x0C,
    Sgt = 0x0D,
    Sne = 0x0E,
    Seq = 0x0F,
    Frc = 0x10,
    Flr = 0x11,
    Kil = 0x12,
    Ddx = 0x15,
    Ddy = 0x16,
    Tex = 0x17,
    Txp = 0x18,
    Txd = 0x19,
    Rcp = 0x1A,
    Rsq = 0x1B,
    Ex2 = 0x1C,
    Lg2 = 0x1D,
    Lit = 0x1E,
    Lrp = 0x1F,
    Cos = 0x22,
    Sin = 0x23,
    Pow = 0x26,
    Txl = 0x2F,
    Nrm = 0x31,
}

/// Destination register in an RSX Fragment Program (`R0..=R47` or `H0..=H47`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FpReg {
    pub index: u8,
    pub half: bool,
}

impl FpReg {
    /// 32-bit float temporary/output register `R0..=R47` (`R0` is final `COL0`).
    #[must_use]
    pub const fn r(index: u8) -> Self {
        assert!(index < 48, "RSX FP register must be in 0..48");
        Self { index, half: false }
    }

    /// 16-bit half-float temporary register `H0..=H47`.
    #[must_use]
    pub const fn h(index: u8) -> Self {
        assert!(index < 48, "RSX FP register must be in 0..48");
        Self { index, half: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FpSrcKind {
    Temp = 0,
    Input = 1,
    Const = 2,
}

/// A source operand in an RSX Fragment Program.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FpSrc {
    kind: FpSrcKind,
    index: u8,
    half: bool,
    swizzle: Swizzle,
    neg: bool,
    abs: bool,
    const_val: [f32; 4],
}

impl FpSrc {
    /// Default unused source slot (`R0.xyzw`).
    pub const ZERO_REG: Self = Self::r(0);

    /// 32-bit float temporary register `R0..=R47`.
    #[must_use]
    pub const fn r(index: u8) -> Self {
        assert!(index < 48, "RSX FP register must be in 0..48");
        Self {
            kind: FpSrcKind::Temp,
            index,
            half: false,
            swizzle: Swizzle::XYZW,
            neg: false,
            abs: false,
            const_val: [0.0; 4],
        }
    }

    /// 16-bit half-float temporary register `H0..=H47`.
    #[must_use]
    pub const fn h(index: u8) -> Self {
        assert!(index < 48, "RSX FP register must be in 0..48");
        Self {
            kind: FpSrcKind::Temp,
            index,
            half: true,
            swizzle: Swizzle::XYZW,
            neg: false,
            abs: false,
            const_val: [0.0; 4],
        }
    }

    /// Fragment input varying (`0=WPOS, 1=COL0, 2=COL1, 3=FOGC, 4..=13=TEX0..=TEX9`).
    #[must_use]
    pub const fn input(attr: u8) -> Self {
        assert!(attr < 16, "RSX FP input attribute must be in 0..16");
        Self {
            kind: FpSrcKind::Input,
            index: attr,
            half: false,
            swizzle: Swizzle::XYZW,
            neg: false,
            abs: false,
            const_val: [0.0; 4],
        }
    }

    /// Fragment input primary color (`COL0`).
    pub const COL0: Self = Self::input(1);
    /// Fragment input secondary color (`COL1`).
    pub const COL1: Self = Self::input(2);
    /// Fragment input fog (`FOGC`).
    pub const FOGC: Self = Self::input(3);

    /// Fragment input texture coordinate `TEX0..=TEX9`.
    #[must_use]
    pub const fn texcoord(unit: u8) -> Self {
        assert!(unit < 10, "RSX FP texcoord must be in 0..10");
        Self::input(4 + unit)
    }

    /// Inline 4x `f32` embedded constant (emits an extra 16-byte constant slot).
    #[must_use]
    pub const fn const4(value: [f32; 4]) -> Self {
        Self {
            kind: FpSrcKind::Const,
            index: 0,
            half: false,
            swizzle: Swizzle::XYZW,
            neg: false,
            abs: false,
            const_val: value,
        }
    }

    /// Applies a component swizzle.
    #[must_use]
    pub const fn swz(mut self, swizzle: Swizzle) -> Self {
        self.swizzle = swizzle;
        self
    }

    /// Negates this source operand.
    #[must_use]
    pub const fn neg(mut self) -> Self {
        self.neg = !self.neg;
        self
    }

    /// Takes the absolute value of this source operand.
    #[must_use]
    pub const fn abs(mut self) -> Self {
        self.abs = true;
        self
    }

    const fn encode(self, upper_bits: u32) -> u32 {
        let reg_type = self.kind as u32;
        let tmp = if matches!(self.kind, FpSrcKind::Temp) {
            (self.index as u32) & 0x3F
        } else {
            0
        };
        let half = if self.half { 1u32 } else { 0 };
        let neg = if self.neg { 1u32 } else { 0 };
        let abs = if self.abs { 1u32 } else { 0 };
        upper_bits
            | (abs << 29)
            | (neg << 17)
            | ((self.swizzle.fp_bits() as u32) << 9)
            | (half << 8)
            | (tmp << 2)
            | reg_type
    }
}

const fn fp_input_to_output_mask_bit(attr: u8) -> u32 {
    match attr {
        1 => 1 << 1,          // COL0
        2 => 1 << 2,          // COL1
        3 => 1 << 5,          // FOGC
        4..=11 => 1 << (14 + (attr - 4)), // TEX0..=TEX7
        _ => 0,
    }
}

/// Fluent NV40 / RSX Fragment Program assembler.
///
/// Automatically tracks register count, input attribute mask, `texcoords` masks,
/// and halfword-swaps emitted microcode words to match Cell RSX hardware layout.
#[derive(Clone, Debug, Default)]
pub struct FpAsm {
    words: Vec<u32>,
    last_insn_idx: Option<usize>,
    attribute_input_mask: u32,
    texcoords: u16,
    texcoords_2d: u16,
    uses_kil: bool,
    max_reg: u8,
}

impl FpAsm {
    /// Creates an empty RSX Fragment Program assembler.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            words: Vec::new(),
            last_insn_idx: None,
            attribute_input_mask: 0,
            texcoords: 0,
            texcoords_2d: 0,
            uses_kil: false,
            max_reg: 0,
        }
    }

    /// Returns the `0x1ff4` attribute input mask required by `Context::emit_fragment_config`.
    #[must_use]
    pub const fn attribute_input_mask(&self) -> u32 {
        self.attribute_input_mask
    }

    /// Returns the bitmask of `TEX0..=TEX9` coordinates used.
    #[must_use]
    pub const fn texcoords(&self) -> u16 {
        self.texcoords
    }

    /// Returns the bitmask of 2D `TEX0..=TEX9` coordinates used.
    #[must_use]
    pub const fn texcoords_2d(&self) -> u16 {
        self.texcoords_2d
    }

    /// Returns the `SET_SHADER_CONTROL` base word (`0x440` = 32-bit `R0` export).
    #[must_use]
    pub const fn control(&self) -> u32 {
        let mut ctrl = (1u32 << 10) | (1u32 << 6);
        if self.uses_kil {
            ctrl |= 1 << 7;
        }
        ctrl
    }

    /// Returns the number of fragment registers used (clamped to hardware minimum 2).
    #[must_use]
    pub fn registers(&self) -> u8 {
        (self.max_reg + 1).max(2)
    }

    fn record_reg(&mut self, reg: FpReg) {
        let needed = if reg.half { reg.index / 2 } else { reg.index };
        self.max_reg = self.max_reg.max(needed);
    }

    fn record_src(&mut self, src: FpSrc, is_2d_tex: bool) -> (Option<u8>, Option<[f32; 4]>) {
        match src.kind {
            FpSrcKind::Temp => {
                let needed = if src.half { src.index / 2 } else { src.index };
                self.max_reg = self.max_reg.max(needed);
                (None, None)
            }
            FpSrcKind::Input => {
                self.attribute_input_mask |= fp_input_to_output_mask_bit(src.index);
                if (4..=13).contains(&src.index) {
                    let tc = src.index - 4;
                    self.texcoords |= 1u16 << tc;
                    if is_2d_tex {
                        self.texcoords_2d |= 1u16 << tc;
                    }
                }
                (Some(src.index), None)
            }
            FpSrcKind::Const => (None, Some(src.const_val)),
        }
    }

    /// Emits a general RSX Fragment Program instruction.
    #[allow(clippy::too_many_arguments)]
    pub fn emit(
        &mut self,
        op: FpOp,
        dst: FpReg,
        mask: WriteMask,
        sat: bool,
        tex_unit: u8,
        src0: FpSrc,
        src1: FpSrc,
        src2: FpSrc,
    ) -> &mut Self {
        self.record_reg(dst);
        let is_2d = matches!(op, FpOp::Tex | FpOp::Txp | FpOp::Txd | FpOp::Txl);
        if matches!(op, FpOp::Kil) {
            self.uses_kil = true;
        }

        let (a0, c0) = self.record_src(src0, is_2d);
        let (a1, c1) = self.record_src(src1, false);
        let (a2, c2) = self.record_src(src2, false);
        let in_attr = a0.or(a1).or(a2).unwrap_or(0);
        let embedded = c0.or(c1).or(c2);

        let w0 = (u32::from(sat) << 31)
            | ((op as u32) << 24)
            | (u32::from(tex_unit & 0xF) << 17)
            | (u32::from(in_attr & 0xF) << 13)
            | (u32::from(mask.fp_bits()) << 9)
            | (u32::from(dst.half) << 7)
            | (u32::from(dst.index & 0x3F) << 1);

        // NV40 FP default condition on SRC0: ALWAYS (7) with .xyzw swizzle.
        let w1 = src0.encode((0xE4u32 << 21) | (0b111u32 << 18));
        let w2 = src1.encode(0);
        // When `src2` is used (`MAD` / `LRP`), keep upper bits clear so `src2` modifiers
        // are not polluted; unused `src2` keeps the `0x1FF << 21` pattern emitted by `sce-cgc`.
        let w3_upper = if matches!(op, FpOp::Mad | FpOp::Lrp) {
            0u32
        } else {
            0x1FFu32 << 21
        };
        let w3 = src2.encode(w3_upper);

        self.last_insn_idx = Some(self.words.len());
        self.words.extend_from_slice(&[
            w0.rotate_left(16),
            w1.rotate_left(16),
            w2.rotate_left(16),
            w3.rotate_left(16),
        ]);

        if let Some(const_val) = embedded {
            for f in const_val {
                self.words.push(f.to_bits().rotate_left(16));
            }
        }
        self
    }

    /// `MOV dst.mask, src0`
    pub fn mov(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc) -> &mut Self {
        self.emit(
            FpOp::Mov,
            dst,
            mask,
            false,
            0,
            src0,
            FpSrc::ZERO_REG,
            FpSrc::ZERO_REG,
        )
    }

    /// `MUL dst.mask, src0, src1`
    pub fn mul(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc, src1: FpSrc) -> &mut Self {
        self.emit(
            FpOp::Mul,
            dst,
            mask,
            false,
            0,
            src0,
            src1,
            FpSrc::ZERO_REG,
        )
    }

    /// `ADD dst.mask, src0, src1`
    pub fn add(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc, src1: FpSrc) -> &mut Self {
        self.emit(
            FpOp::Add,
            dst,
            mask,
            false,
            0,
            src0,
            src1,
            FpSrc::ZERO_REG,
        )
    }

    /// `MAD dst.mask, src0, src1, src2`
    pub fn mad(
        &mut self,
        dst: FpReg,
        mask: WriteMask,
        src0: FpSrc,
        src1: FpSrc,
        src2: FpSrc,
    ) -> &mut Self {
        self.emit(FpOp::Mad, dst, mask, false, 0, src0, src1, src2)
    }

    /// `DP3 dst.mask, src0, src1`
    pub fn dp3(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc, src1: FpSrc) -> &mut Self {
        self.emit(
            FpOp::Dp3,
            dst,
            mask,
            false,
            0,
            src0,
            src1,
            FpSrc::ZERO_REG,
        )
    }

    /// `DP4 dst.mask, src0, src1`
    pub fn dp4(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc, src1: FpSrc) -> &mut Self {
        self.emit(
            FpOp::Dp4,
            dst,
            mask,
            false,
            0,
            src0,
            src1,
            FpSrc::ZERO_REG,
        )
    }

    /// `TEX dst.mask, coord, tex_unit`
    pub fn tex(&mut self, dst: FpReg, mask: WriteMask, coord: FpSrc, tex_unit: u8) -> &mut Self {
        self.emit(
            FpOp::Tex,
            dst,
            mask,
            false,
            tex_unit,
            coord,
            FpSrc::ZERO_REG,
            FpSrc::ZERO_REG,
        )
    }

    /// `MIN dst.mask, src0, src1`
    pub fn min(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc, src1: FpSrc) -> &mut Self {
        self.emit(FpOp::Min, dst, mask, false, 0, src0, src1, FpSrc::ZERO_REG)
    }

    /// `MAX dst.mask, src0, src1`
    pub fn max(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc, src1: FpSrc) -> &mut Self {
        self.emit(FpOp::Max, dst, mask, false, 0, src0, src1, FpSrc::ZERO_REG)
    }

    /// `FRC dst.mask, src0`
    pub fn frc(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc) -> &mut Self {
        self.emit(FpOp::Frc, dst, mask, false, 0, src0, FpSrc::ZERO_REG, FpSrc::ZERO_REG)
    }

    /// `FLR dst.mask, src0`
    pub fn flr(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc) -> &mut Self {
        self.emit(FpOp::Flr, dst, mask, false, 0, src0, FpSrc::ZERO_REG, FpSrc::ZERO_REG)
    }

    /// `RCP dst.mask, src0` (`1.0 / src0.x`, broadcast).
    pub fn rcp(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc) -> &mut Self {
        self.emit(FpOp::Rcp, dst, mask, false, 0, src0, FpSrc::ZERO_REG, FpSrc::ZERO_REG)
    }

    /// `RSQ dst.mask, src0` (`1.0 / sqrt(|src0.x|)`, broadcast).
    pub fn rsq(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc) -> &mut Self {
        self.emit(FpOp::Rsq, dst, mask, false, 0, src0, FpSrc::ZERO_REG, FpSrc::ZERO_REG)
    }

    /// `EX2 dst.mask, src0` (`2^(src0.x)`, broadcast).
    pub fn ex2(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc) -> &mut Self {
        self.emit(FpOp::Ex2, dst, mask, false, 0, src0, FpSrc::ZERO_REG, FpSrc::ZERO_REG)
    }

    /// `LG2 dst.mask, src0` (`log2(|src0.x|)`, broadcast).
    pub fn lg2(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc) -> &mut Self {
        self.emit(FpOp::Lg2, dst, mask, false, 0, src0, FpSrc::ZERO_REG, FpSrc::ZERO_REG)
    }

    /// `SIN dst.mask, src0` (`sin(src0.x)`, broadcast).
    pub fn sin(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc) -> &mut Self {
        self.emit(FpOp::Sin, dst, mask, false, 0, src0, FpSrc::ZERO_REG, FpSrc::ZERO_REG)
    }

    /// `COS dst.mask, src0` (`cos(src0.x)`, broadcast).
    pub fn cos(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc) -> &mut Self {
        self.emit(FpOp::Cos, dst, mask, false, 0, src0, FpSrc::ZERO_REG, FpSrc::ZERO_REG)
    }

    /// `POW dst.mask, src0, src1` (`src0.x ^ src1.x`, broadcast).
    pub fn pow(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc, src1: FpSrc) -> &mut Self {
        self.emit(FpOp::Pow, dst, mask, false, 0, src0, src1, FpSrc::ZERO_REG)
    }

    /// `LRP dst.mask, t, a, b` (`t * a + (1 - t) * b`).
    pub fn lrp(
        &mut self,
        dst: FpReg,
        mask: WriteMask,
        t: FpSrc,
        a: FpSrc,
        b: FpSrc,
    ) -> &mut Self {
        self.emit(FpOp::Lrp, dst, mask, false, 0, t, a, b)
    }

    /// `NRM dst.mask, src0` (3-component normalize).
    pub fn nrm(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc) -> &mut Self {
        self.emit(FpOp::Nrm, dst, mask, false, 0, src0, FpSrc::ZERO_REG, FpSrc::ZERO_REG)
    }

    /// `SLT dst.mask, src0, src1` (`src0 < src1 ? 1.0 : 0.0`).
    pub fn slt(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc, src1: FpSrc) -> &mut Self {
        self.emit(FpOp::Slt, dst, mask, false, 0, src0, src1, FpSrc::ZERO_REG)
    }

    /// `SGE dst.mask, src0, src1` (`src0 >= src1 ? 1.0 : 0.0`).
    pub fn sge(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc, src1: FpSrc) -> &mut Self {
        self.emit(FpOp::Sge, dst, mask, false, 0, src0, src1, FpSrc::ZERO_REG)
    }

    /// `SLE dst.mask, src0, src1` (`src0 <= src1 ? 1.0 : 0.0`).
    pub fn sle(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc, src1: FpSrc) -> &mut Self {
        self.emit(FpOp::Sle, dst, mask, false, 0, src0, src1, FpSrc::ZERO_REG)
    }

    /// `SGT dst.mask, src0, src1` (`src0 > src1 ? 1.0 : 0.0`).
    pub fn sgt(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc, src1: FpSrc) -> &mut Self {
        self.emit(FpOp::Sgt, dst, mask, false, 0, src0, src1, FpSrc::ZERO_REG)
    }

    /// `SNE dst.mask, src0, src1` (`src0 != src1 ? 1.0 : 0.0`).
    pub fn sne(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc, src1: FpSrc) -> &mut Self {
        self.emit(FpOp::Sne, dst, mask, false, 0, src0, src1, FpSrc::ZERO_REG)
    }

    /// `SEQ dst.mask, src0, src1` (`src0 == src1 ? 1.0 : 0.0`).
    pub fn seq(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc, src1: FpSrc) -> &mut Self {
        self.emit(FpOp::Seq, dst, mask, false, 0, src0, src1, FpSrc::ZERO_REG)
    }

    /// `DDX dst.mask, src0` (screen-space X partial derivative).
    pub fn ddx(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc) -> &mut Self {
        self.emit(FpOp::Ddx, dst, mask, false, 0, src0, FpSrc::ZERO_REG, FpSrc::ZERO_REG)
    }

    /// `DDY dst.mask, src0` (screen-space Y partial derivative).
    pub fn ddy(&mut self, dst: FpReg, mask: WriteMask, src0: FpSrc) -> &mut Self {
        self.emit(FpOp::Ddy, dst, mask, false, 0, src0, FpSrc::ZERO_REG, FpSrc::ZERO_REG)
    }

    /// `KIL` (unconditional fragment discard).
    pub fn kil(&mut self) -> &mut Self {
        self.emit(
            FpOp::Kil,
            FpReg::r(0),
            WriteMask::NONE,
            false,
            0,
            FpSrc::ZERO_REG,
            FpSrc::ZERO_REG,
            FpSrc::ZERO_REG,
        )
    }

    /// Sets the `END` bit on the final instruction and returns the halfword-swapped `u32` words.
    #[must_use]
    pub fn finish(mut self) -> Vec<u32> {
        if let Some(idx) = self.last_insn_idx {
            // Bit 0 in unswapped w0 is bit 16 after `rotate_left(16)`.
            self.words[idx] |= 1u32 << 16;
        }
        self.words
    }

    /// Sets the `END` bit on the final instruction and returns big-endian microcode bytes.
    #[must_use]
    pub fn finish_bytes(self) -> Vec<u8> {
        let words = self.finish();
        let mut out = Vec::with_capacity(words.len() * 4);
        for w in words {
            out.extend_from_slice(&w.to_be_bytes());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{FpAsm, FpReg, FpSrc};
    use crate::WriteMask;

    #[test]
    fn matches_rsx_triangle_color_fragment_shader() {
        let mut fp = FpAsm::new();
        fp.mov(FpReg::r(0), WriteMask::XYZW, FpSrc::COL0);

        assert_eq!(fp.attribute_input_mask(), 0x0002);
        assert_eq!(fp.texcoords(), 0);
        assert_eq!(fp.registers(), 2);
        assert_eq!(
            fp.finish(),
            [0x3e01_0100, 0xc801_1c9d, 0xc800_0001, 0xc800_3fe1]
        );
    }

    #[test]
    fn matches_rsx_triangle_texture_fragment_shader() {
        let mut fp = FpAsm::new();
        fp.tex(FpReg::r(0), WriteMask::XYZW, FpSrc::texcoord(0), 0);

        assert_eq!(fp.attribute_input_mask(), 0x4000);
        assert_eq!(fp.texcoords(), 0x0001);
        assert_eq!(fp.texcoords_2d(), 0x0001);
        assert_eq!(fp.registers(), 2);
        assert_eq!(
            fp.finish(),
            [0x9e01_1700, 0xc801_1c9d, 0xc800_0001, 0xc800_3fe1]
        );
    }

    #[test]
    fn emits_embedded_constant_with_halfword_swap() {
        let mut fp = FpAsm::new();
        fp.mov(
            FpReg::r(0),
            WriteMask::XYZW,
            FpSrc::const4([1.0, 0.5, 0.25, 1.0]),
        );
        let words = fp.finish();
        assert_eq!(words.len(), 8);
        assert_eq!(words[4], 1.0f32.to_bits().rotate_left(16));
        assert_eq!(words[5], 0.5f32.to_bits().rotate_left(16));
    }
}
