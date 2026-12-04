use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, ItemFn};

#[cfg(feature = "rsx-asm")]
mod rsx_asm;
#[cfg(feature = "rsx-wgsl")]
mod rsx_naga;
#[cfg(feature = "spu-asm")]
mod spu_asm;

/// Defines the entry point for a PlayStation 3 application.
///
/// The annotated function will be executed as the application's entry point.
/// It can return `()`, `i32`, `u32`, `!`, or `Result<(), E>` where `E: core::fmt::Debug`.
///
/// When the function returns, the process terminates cleanly via LV2 Syscall 3 (`SYS_PROCESS_EXIT`).
///
/// # Example
///
/// ```rust,ignore
/// #![no_std]
/// #![no_main]
///
/// #[ps3::main]
/// fn main() -> i32 {
///     ps3::println!("Hello PlayStation 3!");
///     0
/// }
/// ```
#[proc_macro_attribute]
pub fn main(_args: TokenStream, input: TokenStream) -> TokenStream {
    let mut f = parse_macro_input!(input as ItemFn);

    if !f.sig.inputs.is_empty() {
        return syn::Error::new_spanned(
            &f.sig.inputs,
            "PS3 `main` entry point cannot take arguments",
        )
        .to_compile_error()
        .into();
    }

    let ident = f.sig.ident;
    let user_main_ident = syn::Ident::new("__ps3_user_main", ident.span());
    f.sig.ident = user_main_ident.clone();

    let expanded = quote! {
        #f

        #[no_mangle]
        pub unsafe extern "C" fn _start() -> ! {
            // Execute user main and convert termination status
            let code = ::ps3::sys::entry::Termination::report(#user_main_ident());

            // Exit process cleanly via LV2 Syscall 3 (SYS_PROCESS_EXIT)
            ::ps3::sys::syscalls::sys_process_exit(code);

            #[allow(unreachable_code)]
            loop {}
        }
    };

    TokenStream::from(expanded)
}

/// Assembles Cell SPU assembly instructions into an [`SpuAsm`](ps3_spu_asm::SpuAsm) builder.
///
/// Supports named labels (forward and backward jumps), all core Cell SPU mnemonics,
/// `disp(ra)` syntax for `lqd`/`stqd`, and arbitrary Rust expressions for registers,
/// channels, and immediates.
///
/// # Example
///
/// ```ignore
/// use ps3::spu::{SpuAsm, spu_asm, regs::*};
///
/// let mut asm = SpuAsm::new();
/// spu_asm! { asm;
///     loop_start:
///         fa   r3, r3, r4;      // r3 += r4 (4x f32 SIMD)
///         ai   r5, r5, -1;      // r5 -= 1
///         brnz r5, loop_start;  // jump back if r5 != 0
///         stop 0x2000;          // signal PPU we're done
/// }
///
/// let spu_bytes = asm.finish();
/// ```
#[cfg(feature = "spu-asm")]
#[proc_macro]
pub fn spu_asm(input: TokenStream) -> TokenStream {
    spu_asm::expand(input)
}

/// Assembles Cell SPU assembly at compile time into a `[u8; N]` byte array literal.
///
/// Unlike [`spu_asm!`], this macro runs the SPU encoder inside the compiler so the
/// resulting machine code can live in `const` or `static` memory with zero runtime
/// allocation or PPU assembly overhead.
///
/// # Example
///
/// ```ignore
/// use ps3::spu::spu_program;
///
/// const KERNEL: &[u8] = &spu_program! {
///         lqa  r3, 0x1000;
///         lqa  r4, 0x1010;
///         il   r5, 4;
///     loop_start:
///         fa   r3, r3, r4;
///         ai   r5, r5, -1;
///         brnz r5, loop_start;
///         stqa r3, 0x1020;
///         stop 0x2000;
///         align_16;
/// };
/// ```
#[cfg(feature = "spu-asm")]
#[proc_macro]
pub fn spu_program(input: TokenStream) -> TokenStream {
    spu_asm::expand_const(input)
}

/// Assembles an RSX Vertex Program at compile time into a [`CompiledVp`](ps3_rsx_asm::CompiledVp).
#[cfg(feature = "rsx-asm")]
#[proc_macro]
pub fn rsx_vp(input: TokenStream) -> TokenStream {
    rsx_asm::expand_vp(input)
}

/// Assembles an RSX Fragment Program at compile time into a [`CompiledFp`](ps3_rsx_asm::CompiledFp).
#[cfg(feature = "rsx-asm")]
#[proc_macro]
pub fn rsx_fp(input: TokenStream) -> TokenStream {
    rsx_asm::expand_fp(input)
}

/// Compiles a WGSL vertex shader at compile time into an RSX [`CompiledVp`](ps3_rsx_asm::CompiledVp).
#[cfg(feature = "rsx-wgsl")]
#[proc_macro]
pub fn wgsl_vp(input: TokenStream) -> TokenStream {
    rsx_naga::expand_vp(input)
}

/// Compiles a WGSL fragment shader at compile time into an RSX [`CompiledFp`](ps3_rsx_asm::CompiledFp).
#[cfg(feature = "rsx-wgsl")]
#[proc_macro]
pub fn wgsl_fp(input: TokenStream) -> TokenStream {
    rsx_naga::expand_fp(input)
}
