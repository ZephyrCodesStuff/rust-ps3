//! Low-level Sony PlayStation 3 Level 2 (LV2) Kernel syscall bindings and types.
//!
//! This crate is `#![no_std]` with zero dependencies and provides only the raw
//! LV2 syscall interface, error codes, and C-ABI types suitable for use by
//! Rust's `std` target implementation or higher-level SDK crates such as `ps3`.

#![no_std]

macro_rules! assert_layout {
    ($ty:ty, $size:literal, $align:literal $(, $field:ident = $offset:literal)* $(,)?) => {
        const _: () = {
            assert!(core::mem::size_of::<$ty>() == $size);
            assert!(core::mem::align_of::<$ty>() == $align);
            $(assert!(core::mem::offset_of!($ty, $field) == $offset);)*
        };
    };
}

pub mod error;
pub mod syscalls;

pub use syscalls::*;
