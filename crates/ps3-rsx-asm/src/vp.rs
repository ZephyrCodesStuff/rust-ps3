//! NV40 / RSX Vertex Program (VP) instruction encoder and builder.

use alloc::vec::Vec;

use crate::{Swizzle, WriteMask};

/// RSX Vertex Program vector pipeline opcodes (`VEC_OP`, 5 bits).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VpVecOp {
    Nop = 0x00,
    Mov = 0x01,
    Mul = 0x02,
    Add = 0x03,
    Mad = 0x04,
    Dp3 = 0x05,
    Dph = 0x06,
    Dp4 = 0x07,
    Dst = 0x08,
    Min = 0x09,
    Max = 0x0A,
    Slt = 0x0B,
    Sge = 0x0C,
    Arl = 0x0D,
    Frc = 0x0E,
    Flr = 0x0F,
    Seq = 0x10,
    Sfl = 0x11,
    Sgt = 0x12,
    Sle = 0x13,
    Sne = 0x14,
    Str = 0x15,
    Ssg = 0x16,
    Txl = 0x17,
}

/// RSX Vertex Program scalar pipeline opcodes (`SCA_OP`, 5 bits).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VpScaOp {
    Nop = 0x00,
    Mov = 0x01,
    Rcp = 0x02,
    Rcc = 0x03,
    Rsq = 0x04,
    Exp = 0x05,
    Log = 0x06,
    Lit = 0x07,
    Bra = 0x08,
    Bri = 0x09,
    Cal = 0x0A,
    Cli = 0x0B,
    Ret = 0x0C,
    Lg2 = 0x0D,
    Ex2 = 0x0E,
    Sin = 0x0F,
    Cos = 0x10,
    Brk = 0x11,
    Kil = 0x12,
}

/// A destination operand in an RSX Vertex Program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VpDst {
    /// Temporary register `r0..=r31` (`0..=31`).
    Temp(u8),
    /// Output varying register `o[0..=15]` (`0=HPOS, 1=COL0, 2=COL1, 7=TEX0, ...`).
    Output(u8),
    /// No destination written.
    None,
}

impl VpDst {
    /// Temporary register `r0..=r31`.
    #[must_use]
    pub const fn r(idx: u8) -> Self {
        assert!(idx < 32, "RSX VP temp register must be in 0..32");
        Self::Temp(idx)
    }

    /// Output register `o[0..=15]`.
    #[must_use]
    pub const fn o(idx: u8) -> Self {
        assert!(idx < 16, "RSX VP output register must be in 0..16");
        Self::Output(idx)
    }

    /// Output position (`o[0]`).
    pub const HPOS: Self = Self::Output(0);
    /// Primary output color (`o[1]`).
    pub const COL0: Self = Self::Output(1);
    /// Secondary output color (`o[2]`).
    pub const COL1: Self = Self::Output(2);
    /// Output fog coordinate (`o[5]`).
    pub const FOGC: Self = Self::Output(5);
    /// Output point size (`o[6]`).
    pub const PSIZ: Self = Self::Output(6);
    /// Output texture coordinate 0 (`o[7]`).
    pub const TEX0: Self = Self::Output(7);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VpSrcKind {
    None = 0,
    Temp = 1,
    Input = 2,
    Const = 3,
}

/// A source operand in an RSX Vertex Program with swizzle and negate modifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VpSrc {
    kind: VpSrcKind,
    index: u16,
    swizzle: Swizzle,
    neg: bool,
    abs: bool,
}

impl VpSrc {
    /// Unused source slot (encodes as `0x1b02` in hardware, matching `sce-cgc`).
    pub const NONE: Self = Self {
        kind: VpSrcKind::None,
        index: 0,
        swizzle: Swizzle::XYZW,
        neg: false,
        abs: false,
    };

    /// Temporary register `r0..=r31`.
    #[must_use]
    pub const fn r(idx: u8) -> Self {
        assert!(idx < 32, "RSX VP temp register must be in 0..32");
        Self {
            kind: VpSrcKind::Temp,
            index: idx as u16,
            swizzle: Swizzle::XYZW,
            neg: false,
            abs: false,
        }
    }

    /// Vertex input attribute `v[0..=15]`.
    #[must_use]
    pub const fn v(idx: u8) -> Self {
        assert!(idx < 16, "RSX VP input attribute must be in 0..16");
        Self {
            kind: VpSrcKind::Input,
            index: idx as u16,
            swizzle: Swizzle::XYZW,
            neg: false,
            abs: false,
        }
    }

    /// Constant register `c[0..=467]`.
    #[must_use]
    pub const fn c(idx: u16) -> Self {
        assert!(idx < 468, "RSX VP constant register must be in 0..468");
        Self {
            kind: VpSrcKind::Const,
            index: idx,
            swizzle: Swizzle::XYZW,
            neg: false,
            abs: false,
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

    const fn encode_17bit(self) -> u32 {
        let reg_type = match self.kind {
            VpSrcKind::None => 2,
            other => other as u32,
        };
        let tmp = if matches!(self.kind, VpSrcKind::Temp) {
            (self.index as u32) & 0x3F
        } else {
            0
        };
        let neg = if self.neg { 1u32 } else { 0 };
        (neg << 16) | ((self.swizzle.vp_bits() as u32) << 8) | (tmp << 2) | reg_type
    }
}

/// Maps RSX VP output slot (`o[0..=15]`) to the `0x1ff4` attribute output mask bit.
const fn output_mask_bit(out_idx: u8) -> u32 {
    match out_idx {
        0 => 1 << 0,  // HPOS (implicit, always active)
        1 => 1 << 1,  // COL0
        2 => 1 << 2,  // COL1
        3 => 1 << 3,  // BFC0
        4 => 1 << 4,  // BFC1
        5 => 1 << 5,  // FOGC
        6 => 1 << 6,  // PSIZ
        7..=14 => 1 << (14 + (out_idx - 7)), // TEX0..=TEX7 (bit 14..=21)
        _ => 0,
    }
}

/// Fluent NV40 / RSX Vertex Program assembler.
#[derive(Clone, Debug, Default)]
pub struct VpAsm {
    words: Vec<u32>,
    input_mask: u16,
    output_mask: u32,
    max_temp: Option<u8>,
}

impl VpAsm {
    /// Creates an empty RSX Vertex Program assembler.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            words: Vec::new(),
            input_mask: 0,
            output_mask: 0,
            max_temp: None,
        }
    }

    /// Returns the number of 128-bit VP instructions emitted so far.
    #[must_use]
    pub const fn instruction_count(&self) -> u16 {
        (self.words.len() / 4) as u16
    }

    /// Returns the bitmask of vertex input attributes (`v[0..=15]`) read.
    #[must_use]
    pub const fn attribute_input_mask(&self) -> u16 {
        self.input_mask
    }

    /// Returns the `0x1ff4` output varying mask (excluding `HPOS` bit 0).
    #[must_use]
    pub const fn attribute_output_mask(&self) -> u32 {
        self.output_mask
    }

    /// Returns the number of temporary registers required (minimum 1, matching Cell GCM).
    #[must_use]
    pub fn registers(&self) -> u8 {
        self.max_temp.map_or(1, |r| r + 1)
    }

    fn record_src(&mut self, src: VpSrc) {
        match src.kind {
            VpSrcKind::Input => self.input_mask |= 1u16 << src.index,
            VpSrcKind::Temp => {
                let r = src.index as u8;
                self.max_temp = Some(self.max_temp.map_or(r, |m| m.max(r)));
            }
            VpSrcKind::None | VpSrcKind::Const => {}
        }
    }

    /// Emits a single vector-slot VP instruction.
    pub fn emit_vec(
        &mut self,
        op: VpVecOp,
        dst: VpDst,
        mask: WriteMask,
        src0: VpSrc,
        src1: VpSrc,
        src2: VpSrc,
    ) -> &mut Self {
        self.record_src(src0);
        self.record_src(src1);
        self.record_src(src2);

        let mut const_idx: u32 = 0;
        let mut in_idx: u32 = 0;
        let mut abs_bits: u32 = 0;
        for (slot, s) in [src0, src1, src2].into_iter().enumerate() {
            match s.kind {
                VpSrcKind::Const => const_idx = u32::from(s.index),
                VpSrcKind::Input => in_idx = u32::from(s.index),
                VpSrcKind::None | VpSrcKind::Temp => {}
            }
            if s.abs {
                abs_bits |= 1 << (21 + slot);
            }
        }

        let (dst_tmp, out_reg, vec_to_out) = match dst {
            VpDst::Temp(r) => {
                self.max_temp = Some(self.max_temp.map_or(r, |m| m.max(r)));
                (u32::from(r), 0x1Fu32, 0u32)
            }
            VpDst::Output(o) => {
                self.output_mask |= output_mask_bit(o);
                (0x3Fu32, u32::from(o) & 0x1F, 1u32)
            }
            VpDst::None => (0x3Fu32, 0x1Fu32, 0u32),
        };

        // NV40 VP default condition: ALWAYS (7) with .xyzw swizzle, cond_test_en = 0.
        // Matches `0x401f_9c6c` when dst_tmp = 0x3F and sca_op = NOP.
        let d0 = (1u32 << 30)
            | abs_bits
            | ((dst_tmp & 0x3F) << 15)
            | (0b111 << 10)
            | (0x1B << 2);

        let s0 = src0.encode_17bit();
        let s1 = src1.encode_17bit();
        let s2 = src2.encode_17bit();

        let d1 = ((op as u32) << 22)
            | ((const_idx & 0x3FF) << 12)
            | ((in_idx & 0xF) << 8)
            | (s0 >> 9);

        let d2 = ((s0 & 0x1FF) << 23) | (s1 << 6) | (s2 >> 11);

        let d3 = ((s2 & 0x7FF) << 21)
            | (u32::from(mask.bits()) << 13)
            | (0x1Fu32 << 8)
            | (vec_to_out << 7)
            | (out_reg << 2);

        self.words.extend_from_slice(&[d0, d1, d2, d3]);
        self
    }

    /// `MOV dst.mask, src0`
    pub fn mov(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Mov, dst, mask, src0, VpSrc::NONE, VpSrc::NONE)
    }

    /// `MUL dst.mask, src0, src1`
    pub fn mul(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc, src1: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Mul, dst, mask, src0, src1, VpSrc::NONE)
    }

    /// `ADD dst.mask, src0, src2` (note: NV40 VP `ADD` uses `src0 + src2`).
    pub fn add(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc, src2: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Add, dst, mask, src0, VpSrc::NONE, src2)
    }

    /// `MAD dst.mask, src0, src1, src2`
    pub fn mad(
        &mut self,
        dst: VpDst,
        mask: WriteMask,
        src0: VpSrc,
        src1: VpSrc,
        src2: VpSrc,
    ) -> &mut Self {
        self.emit_vec(VpVecOp::Mad, dst, mask, src0, src1, src2)
    }

    /// `DP3 dst.mask, src0, src1`
    pub fn dp3(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc, src1: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Dp3, dst, mask, src0, src1, VpSrc::NONE)
    }

    /// `DP4 dst.mask, src0, src1`
    pub fn dp4(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc, src1: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Dp4, dst, mask, src0, src1, VpSrc::NONE)
    }

    /// `MIN dst.mask, src0, src1`
    pub fn min(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc, src1: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Min, dst, mask, src0, src1, VpSrc::NONE)
    }

    /// `MAX dst.mask, src0, src1`
    pub fn max(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc, src1: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Max, dst, mask, src0, src1, VpSrc::NONE)
    }

    /// `FRC dst.mask, src0` (fractional part: `src0 - floor(src0)`).
    pub fn frc(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Frc, dst, mask, src0, VpSrc::NONE, VpSrc::NONE)
    }

    /// `FLR dst.mask, src0` (`floor(src0)`).
    pub fn flr(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Flr, dst, mask, src0, VpSrc::NONE, VpSrc::NONE)
    }

    /// `SLT dst.mask, src0, src1` (`src0 < src1 ? 1.0 : 0.0`).
    pub fn slt(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc, src1: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Slt, dst, mask, src0, src1, VpSrc::NONE)
    }

    /// `SGE dst.mask, src0, src1` (`src0 >= src1 ? 1.0 : 0.0`).
    pub fn sge(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc, src1: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Sge, dst, mask, src0, src1, VpSrc::NONE)
    }

    /// `SEQ dst.mask, src0, src1` (`src0 == src1 ? 1.0 : 0.0`).
    pub fn seq(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc, src1: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Seq, dst, mask, src0, src1, VpSrc::NONE)
    }

    /// `SNE dst.mask, src0, src1` (`src0 != src1 ? 1.0 : 0.0`).
    pub fn sne(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc, src1: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Sne, dst, mask, src0, src1, VpSrc::NONE)
    }

    /// `SGT dst.mask, src0, src1` (`src0 > src1 ? 1.0 : 0.0`).
    pub fn sgt(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc, src1: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Sgt, dst, mask, src0, src1, VpSrc::NONE)
    }

    /// `SLE dst.mask, src0, src1` (`src0 <= src1 ? 1.0 : 0.0`).
    pub fn sle(&mut self, dst: VpDst, mask: WriteMask, src0: VpSrc, src1: VpSrc) -> &mut Self {
        self.emit_vec(VpVecOp::Sle, dst, mask, src0, src1, VpSrc::NONE)
    }

    /// `SFL dst.mask` (writes `0.0` to all masked lanes without a constant register).
    pub fn sfl(&mut self, dst: VpDst, mask: WriteMask) -> &mut Self {
        self.emit_vec(VpVecOp::Sfl, dst, mask, VpSrc::NONE, VpSrc::NONE, VpSrc::NONE)
    }

    /// `STR dst.mask` (writes `1.0` to all masked lanes without a constant register).
    pub fn str_one(&mut self, dst: VpDst, mask: WriteMask) -> &mut Self {
        self.emit_vec(VpVecOp::Str, dst, mask, VpSrc::NONE, VpSrc::NONE, VpSrc::NONE)
    }

    /// Emits a single scalar-slot VP instruction (`RCP`, `RSQ`, `LG2`, `EX2`, `SIN`, `COS`, etc.).
    ///
    /// Scalar VP ops always read their operand from `src2` and broadcast the scalar result
    /// to all lanes enabled by `mask`. When writing to a temporary register, `r` must be `< 31`
    /// because `0x1F` encodes "no scalar temp destination" in hardware.
    pub fn emit_sca(
        &mut self,
        op: VpScaOp,
        dst: VpDst,
        mask: WriteMask,
        src2: VpSrc,
    ) -> &mut Self {
        self.record_src(src2);

        let mut const_idx: u32 = 0;
        let mut in_idx: u32 = 0;
        match src2.kind {
            VpSrcKind::Const => const_idx = u32::from(src2.index),
            VpSrcKind::Input => in_idx = u32::from(src2.index),
            VpSrcKind::None | VpSrcKind::Temp => {}
        }
        let abs_bits: u32 = if src2.abs { 1 << 23 } else { 0 };

        let (sca_tmp, out_reg, vec_to_out) = match dst {
            VpDst::Temp(r) => {
                assert!(r < 31, "RSX VP scalar temp destination must be in 0..31");
                self.max_temp = Some(self.max_temp.map_or(r, |m| m.max(r)));
                (u32::from(r), 0x1Fu32, 1u32)
            }
            VpDst::Output(o) => {
                self.output_mask |= output_mask_bit(o);
                (0x1Fu32, u32::from(o) & 0x1F, 0u32)
            }
            VpDst::None => (0x1Fu32, 0x1Fu32, 1u32),
        };

        let d0 = (1u32 << 30) | abs_bits | (0x3Fu32 << 15) | (0b111 << 10) | (0x1B << 2);

        let s0 = VpSrc::NONE.encode_17bit();
        let s1 = VpSrc::NONE.encode_17bit();
        let s2 = src2.encode_17bit();

        let d1 = ((op as u32) << 27)
            | ((const_idx & 0x3FF) << 12)
            | ((in_idx & 0xF) << 8)
            | (s0 >> 9);

        let d2 = ((s0 & 0x1FF) << 23) | (s1 << 6) | (s2 >> 11);

        let d3 = ((s2 & 0x7FF) << 21)
            | (u32::from(mask.bits()) << 17)
            | ((sca_tmp & 0x1F) << 8)
            | (vec_to_out << 7)
            | (out_reg << 2);

        self.words.extend_from_slice(&[d0, d1, d2, d3]);
        self
    }

    /// `RCP dst.mask, src` (`1.0 / src.x`, broadcast).
    pub fn rcp(&mut self, dst: VpDst, mask: WriteMask, src: VpSrc) -> &mut Self {
        self.emit_sca(VpScaOp::Rcp, dst, mask, src)
    }

    /// `RSQ dst.mask, src` (`1.0 / sqrt(|src.x|)`, broadcast).
    pub fn rsq(&mut self, dst: VpDst, mask: WriteMask, src: VpSrc) -> &mut Self {
        self.emit_sca(VpScaOp::Rsq, dst, mask, src)
    }

    /// `LG2 dst.mask, src` (`log2(|src.x|)`, broadcast).
    pub fn lg2(&mut self, dst: VpDst, mask: WriteMask, src: VpSrc) -> &mut Self {
        self.emit_sca(VpScaOp::Lg2, dst, mask, src)
    }

    /// `EX2 dst.mask, src` (`2^(src.x)`, broadcast).
    pub fn ex2(&mut self, dst: VpDst, mask: WriteMask, src: VpSrc) -> &mut Self {
        self.emit_sca(VpScaOp::Ex2, dst, mask, src)
    }

    /// `SIN dst.mask, src` (`sin(src.x)`, broadcast).
    pub fn sin(&mut self, dst: VpDst, mask: WriteMask, src: VpSrc) -> &mut Self {
        self.emit_sca(VpScaOp::Sin, dst, mask, src)
    }

    /// `COS dst.mask, src` (`cos(src.x)`, broadcast).
    pub fn cos(&mut self, dst: VpDst, mask: WriteMask, src: VpSrc) -> &mut Self {
        self.emit_sca(VpScaOp::Cos, dst, mask, src)
    }

    /// Sets the `END` bit on the final instruction and returns the 32-bit words.
    #[must_use]
    pub fn finish(mut self) -> Vec<u32> {
        if let Some(last_d3) = self.words.last_mut() {
            *last_d3 |= 1;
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
    use super::{VpAsm, VpDst, VpSrc};
    use crate::{Swizzle, WriteMask};

    #[test]
    fn matches_rsx_triangle_texture_vertex_shader() {
        let mut vp = VpAsm::new();
        vp.mov(VpDst::HPOS, WriteMask::XYZW, VpSrc::v(0))
            .mov(VpDst::TEX0, WriteMask::XY, VpSrc::v(8).swz(Swizzle::XYXX));

        assert_eq!(vp.attribute_input_mask(), 0x0101);
        assert_eq!(vp.attribute_output_mask(), 0x4001);
        assert_eq!(vp.registers(), 1);
        assert_eq!(vp.instruction_count(), 2);

        assert_eq!(
            vp.finish(),
            [
                0x401f_9c6c,
                0x0040_000d,
                0x8106_c083,
                0x6041_ff80,
                0x401f_9c6c,
                0x0040_0808,
                0x0106_c083,
                0x6041_9f9d,
            ]
        );
    }

    #[test]
    fn matches_rsx_triangle_mvp_color_vertex_shader() {
        let mut vp = VpAsm::new();
        vp.dp4(VpDst::HPOS, WriteMask::W, VpSrc::v(0), VpSrc::c(259))
            .dp4(VpDst::HPOS, WriteMask::Z, VpSrc::v(0), VpSrc::c(258))
            .dp4(VpDst::HPOS, WriteMask::Y, VpSrc::v(0), VpSrc::c(257))
            .dp4(VpDst::HPOS, WriteMask::X, VpSrc::v(0), VpSrc::c(256))
            .mov(VpDst::COL0, WriteMask::XYZW, VpSrc::v(3));

        assert_eq!(vp.attribute_input_mask(), 0x0009);
        assert_eq!(vp.attribute_output_mask(), 0x0003);
        assert_eq!(vp.registers(), 1);
        assert_eq!(vp.instruction_count(), 5);

        assert_eq!(
            vp.finish(),
            [
                0x401f_9c6c,
                0x01d0_300d,
                0x8106_c0c3,
                0x6040_3f80,
                0x401f_9c6c,
                0x01d0_200d,
                0x8106_c0c3,
                0x6040_5f80,
                0x401f_9c6c,
                0x01d0_100d,
                0x8106_c0c3,
                0x6040_9f80,
                0x401f_9c6c,
                0x01d0_000d,
                0x8106_c0c3,
                0x6041_1f80,
                0x401f_9c6c,
                0x0040_030d,
                0x8106_c083,
                0x6041_ff85,
            ]
        );
    }
}
