//! NV40 / RSX (Reality Synthesizer) Vertex and Fragment shader microcode assembler.
//!
//! Generates native 128-bit RSX vertex program (`VpAsm`) and fragment program
//! (`FpAsm`) microcode along with the hardware configuration metadata required
//! by `ps3::rsx` (`attribute_input_mask`, `attribute_output_mask`, `registers`,
//! `texcoords`, `control`, etc.).

#![no_std]

extern crate alloc;

pub mod fp;
pub mod vp;

pub use fp::{FpAsm, FpOp, FpReg, FpSrc};
pub use vp::{VpAsm, VpDst, VpScaOp, VpSrc, VpVecOp};

/// 4-component destination write mask (`X | Y | Z | W`).
///
/// Bit layout matches NV40 VP/FP hardware: bit 3 = X, bit 2 = Y, bit 1 = Z, bit 0 = W.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WriteMask(u8);

impl WriteMask {
    pub const NONE: Self = Self(0b0000);
    pub const X: Self = Self(0b1000);
    pub const Y: Self = Self(0b0100);
    pub const Z: Self = Self(0b0010);
    pub const W: Self = Self(0b0001);
    pub const XY: Self = Self(0b1100);
    pub const XYZ: Self = Self(0b1110);
    pub const XYZW: Self = Self(0b1111);

    /// Creates a write mask from raw 4-bit flags (`bit3=X, bit2=Y, bit1=Z, bit0=W`).
    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & 0xF)
    }

    /// Returns the single-channel write mask for `0=X, 1=Y, 2=Z, 3=W`.
    ///
    /// # Panics
    ///
    /// Panics if `channel >= 4`.
    #[must_use]
    pub const fn channel(channel: u8) -> Self {
        assert!(channel < 4, "write mask channel must be 0..4");
        Self(0b1000 >> channel)
    }

    /// Returns the write mask for the first `count` channels (`1..=4`).
    ///
    /// # Panics
    ///
    /// Panics if `count > 4`.
    #[must_use]
    pub const fn first(count: u8) -> Self {
        match count {
            0 => Self::NONE,
            1 => Self::X,
            2 => Self::XY,
            3 => Self::XYZ,
            4 => Self::XYZW,
            _ => panic!("write mask channel count must be 0..=4"),
        }
    }

    /// Returns the raw 4-bit VP write mask (`bit3=X, bit2=Y, bit1=Z, bit0=W`).
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Returns the 4-bit NV40 FP write mask (`bit0=X, bit1=Y, bit2=Z, bit3=W`).
    #[must_use]
    pub const fn fp_bits(self) -> u8 {
        ((self.0 & 0b1000) >> 3)
            | ((self.0 & 0b0100) >> 1)
            | ((self.0 & 0b0010) << 1)
            | ((self.0 & 0b0001) << 3)
    }
}

/// 4-component source swizzle (`[x, y, z, w]`, each component `0..=3`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Swizzle {
    /// Vertex program order: `[x, y, z, w]` packed MSB-to-LSB (`(x<<6)|(y<<4)|(z<<2)|w`).
    vp_bits: u8,
    /// Fragment program order: `[w, z, y, x]` packed MSB-to-LSB (`(w<<6)|(z<<4)|(y<<2)|x`).
    fp_bits: u8,
}

impl Swizzle {
    pub const XYZW: Self = Self::new(0, 1, 2, 3);
    pub const XXXX: Self = Self::new(0, 0, 0, 0);
    pub const YYYY: Self = Self::new(1, 1, 1, 1);
    pub const ZZZZ: Self = Self::new(2, 2, 2, 2);
    pub const WWWW: Self = Self::new(3, 3, 3, 3);
    pub const XYXX: Self = Self::new(0, 1, 0, 0);
    pub const XYZ1: Self = Self::new(0, 1, 2, 3);

    /// Constructs a swizzle from component indices `0=x, 1=y, 2=z, 3=w`.
    ///
    /// # Panics
    ///
    /// Panics if any component index is `>= 4`.
    #[must_use]
    pub const fn new(x: u8, y: u8, z: u8, w: u8) -> Self {
        assert!(x < 4 && y < 4 && z < 4 && w < 4, "swizzle component must be 0..4");
        Self {
            vp_bits: (x << 6) | (y << 4) | (z << 2) | w,
            fp_bits: (w << 6) | (z << 4) | (y << 2) | x,
        }
    }

    /// Broadcasts a single component `0=x, 1=y, 2=z, 3=w` to all four lanes.
    #[must_use]
    pub const fn splat(c: u8) -> Self {
        Self::new(c, c, c, c)
    }

    /// Returns the four component indices `[x, y, z, w]`.
    #[must_use]
    pub const fn components(self) -> [u8; 4] {
        [
            (self.vp_bits >> 6) & 3,
            (self.vp_bits >> 4) & 3,
            (self.vp_bits >> 2) & 3,
            self.vp_bits & 3,
        ]
    }

    /// Composes `self` after `base` (i.e. `(v.base).self`).
    #[must_use]
    pub const fn then(self, outer: Self) -> Self {
        let a = self.components();
        let b = outer.components();
        Self::new(
            a[b[0] as usize],
            a[b[1] as usize],
            a[b[2] as usize],
            a[b[3] as usize],
        )
    }

    /// Returns the 8-bit VP-encoded swizzle (`(x<<6)|(y<<4)|(z<<2)|w`).
    #[must_use]
    pub const fn vp_bits(self) -> u8 {
        self.vp_bits
    }

    /// Returns the 8-bit FP-encoded swizzle (`(w<<6)|(z<<4)|(y<<2)|x`).
    #[must_use]
    pub const fn fp_bits(self) -> u8 {
        self.fp_bits
    }
}

/// Compile-time or runtime assembled RSX Vertex Program with hardware metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledVp<const N: usize> {
    pub words: [u32; N],
    pub instruction_count: u16,
    pub attribute_input_mask: u16,
    pub attribute_output_mask: u32,
    pub registers: u8,
}

/// Compile-time or runtime assembled RSX Fragment Program with hardware metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledFp<const N: usize> {
    pub words: [u32; N],
    pub attribute_input_mask: u32,
    pub texcoords: u16,
    pub texcoords_2d: u16,
    pub texcoords_centroid: u16,
    pub control: u32,
    pub registers: u8,
}
