<h1 align="center">rust-ps3</h1>

<p align="center">
    <a href="https://www.rust-lang.org/">
        <img src="https://img.shields.io/badge/rust-nightly-orange.svg?style=flat-square">
    </a>
    <a href="https://github.com/rui314/mold">
        <img src="https://img.shields.io/badge/linker-mold-blue.svg?style=flat-square">
    </a>
    <a href="LICENSE">
        <img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg?style=flat-square">
    </a>
    <a href="#">
        <img src="https://img.shields.io/badge/platform-PlayStation%203%20(CellOS)-purple.svg?style=flat-square">
    </a>
</p>
<p align="center">
    The Rust platform ecosystem for the Sony PlayStation 3 (Cell Broadband Engine &amp; RSX) — compiler target, <code>std</code> &amp; <code>no_std</code> SDK, SPU/WGSL compilers, and pure-Rust deployment tools <i>(formerly <code>hello-cell</code>)</i>.
</p>

```rust
#![no_std]
#![no_main]

use ps3::alloc::boxed::Box;
use ps3::alloc::format;
use ps3::allocator;
use ps3::println;
use ps3::sys::syscalls;

#[ps3::main]
fn main() -> i32 {
    println!("Hello PlayStation 3 from Rust!");

    let boxed_val = Box::new(0x1337_4242_u64);
    println!("Boxed Value: {:#X}", *boxed_val);

    let stats = allocator::get_heap_stats();
    println!("Active Allocs: {}, Active Bytes: {} bytes", stats.active_allocations, stats.active_bytes);

    0
}
```

See `examples/` for sample programs (`hello-world`, `http-server`, `spu-hello`, `rsx-triangle`, `rsx-snowfall`, and `tiny-llm`).

## Features

| Feature | Details |
| --- | --- |
| **Full Rust `std` & `#![no_std]`** | Full `std` (`std::thread`, `std::net`, `std::fs`, `std::sync`, etc.) alongside lightweight `#![no_std]` (`core` & `alloc` via `talc`) |
| **RSX Graphics & WGSL Compiler** | Compile-time **WGSL → Naga → NV40/RSX microcode** (`wgsl_vp!` / `wgsl_fp!`), NV40 assembly macros (`rsx_vp!` / `rsx_fp!`), GCM command FIFO, 480p/720p/1080p swapchains, textures, VRAM/DMA transfers, semaphore labels, and tiled/Z-cull bindings (`rsx` / `rsx-wgsl`) |
| **SPU Compiler & IPC** | `ps3-spu-asm` assembler, `spu_asm!` / `spu_program!` compile-time proc-macros, SPU thread groups, raw SPUs, MFC DMA transfers, and mailboxes (`spu` / `spu-asm`) |
| **`moldier`, `moldiest` & `cargo-ps3`** | Pure-Rust ELF post-linker, OPD/TOC patcher, FSELF (`EBOOT.BIN`) builder & signer, and OpenTM DEX deployer for fast iteration |
| **Zero Legacy Toolchains** | Direct compilation via Rust `json-target-spec` / custom `rustc` and `mold` (no PS3DEV GCC required) |

### Additional Features

| Component | Details |
| --- | --- |
| **PowerPC64 ELFv1 ABI** | Big-Endian Cell PPU runtime and startup (`#[ps3::main]`) |
| **LV2 Syscall Dispatcher** | Direct inline assembly syscalls (`sc 11`) with `sdk-192`, `sdk-270`, and `sdk-370` ABI profiles |
| **TTY & Filesystem I/O** | `sys_tty_write`, `sys_tty_read`, `sys_fs_open`, `sys_fs_read`, `sys_fs_write`, etc. |
| **SPRX Stub Generator** | Automated Sony PRX dynamic import stub generation and linker binding from `sprx.toml` |
| **Network Socket Layer** | `sys_net` / `cellSysmodule` stubs, TCP listener, and streams |

### Platform & Toolchain Architecture

`rust-ps3` (formerly `hello-cell`) brings end-to-end Rust platform support to the PlayStation 3 — spanning the `powerpc64-sony-ps3` compiler target, `std`/`no_std` runtime, SPU & RSX/WGSL compilers, and pure-Rust packaging tools:
- Targets 64-bit PowerPC ELFv1 (`powerpc64-sony-ps3` for CellOS and PPU) directly on upstream LLVM/rustc.
- Links binaries using the modern high-performance [`mold`](https://github.com/rui314/mold) linker.
- Finalizes and packages executables in pure Rust via **`moldier`** (SPRX stubs, LV2 OPD & TOC relocations), **`moldiest`** (`EBOOT.BIN` FSELF packaging), and **`cargo-ps3`** (build + DEX deployment).

## Dependencies

To compile for the PS3, you will need a Rust **nightly** toolchain with the `rust-src` component:

```sh
$ rustup default nightly && rustup component add rust-src
```

You also need the [`mold`](https://github.com/rui314/mold) linker installed and available in your `PATH`:

```sh
# macOS (Homebrew)
$ brew install mold

# Arch Linux
$ pacman -S mold

# Ubuntu / Debian
$ apt install mold
```

## Building & Running Examples

To build one of the examples (e.g. `hello-world` or `http-server`), run:

```sh
# Linux / macOS
$ ./scripts/build.sh hello-world
# or
$ ./scripts/build.sh http-server

# Windows (PowerShell)
$ .\scripts\build.ps1 -TargetExample hello-world
# or
$ .\scripts\build.ps1 -TargetExample http-server
```

The build script will:
1. Compile the host tools `moldier` and `moldiest`.
2. Generate assembly stubs (`ps3/src/sys/sprx.s`) from `ps3/sprx.toml`.
3. Compile and link the chosen example package using `rustc` and `mold`.
4. Run `moldier patch` on the output ELF to resolve LV2 OPD descriptors and SPRX imports.
5. Produce `EBOOT.ELF` and `EBOOT.BIN` (via `moldiest` / `cargo-ps3`).

## Running

### RPCS3 Emulator

You can run `EBOOT.ELF` directly in [RPCS3](https://rpcs3.net/).

### Real Hardware (PS3 with CFW / PS3HEN)

1. Place `EBOOT.BIN` inside a game directory on your PS3 internal HDD or USB drive:
   ```
   /dev_hdd0/game/HELLOCELL/USRDIR/EBOOT.BIN
   ```
2. Alternatively, mount and run directly via `webMAN MOD` or `/app_home/PS3_GAME/`.
3. Even more alternatively, use a Target Manager (see below in "Useful Tools") to upload the binary to your PS3 and run it.

## Full `std` support

[`powerpc64-sony-ps3`](https://doc.rust-lang.org/nightly/rustc/platform-support/powerpc64-sony-ps3.html) is supported as a full `std` target, currently via the [ZephyrCodesStuff/rust](https://github.com/ZephyrCodesStuff/rust) fork (PR: [#166836](https://github.com/rust-lang/rust/pull/166836)), enabling `std::thread`, `std::net`, `std::fs`, `std::sync`, as well as standard Rust ecosystem crates to work out of the box.

All compiler/assembler proc-macro features (`spu-asm`, `rsx-asm`, `rsx-wgsl`) in `ps3-macros` are opt-in, so minimal `#[ps3::main]` binaries stay lightweight should you not require those features.

## RSX graphics & WGSL shaders

Enable the `rsx` feature for `ps3::rsx` (GCM firmware imports, PPU-layout graphics records, command FIFO, swapchains, and 480p/720p/1080p video output), and `rsx-wgsl` for compile-time WGSL shader compilation:

- **Assembly (`rsx_vp!` / `rsx_fp!`)**: compile-time NV40/RSX vertex & fragment microcode macros powered by `ps3-rsx-asm`.
- **WGSL (`wgsl_vp!` / `wgsl_fp!`)**: compile-time **WGSL → Naga → NV40/RSX microcode** compiler targeting real PS3 RSX silicon:

```rust,ignore
use ps3::rsx::{wgsl_fp, wgsl_vp};

let vp = wgsl_vp!(const_base = 256, include "src/snowfall.wgsl");
let fp = wgsl_fp!(include "src/snowfall.wgsl");
```

Examples:
- `rsx-snowfall`: procedural animated 720p/1080p WGSL snowfall scene (aurora, moon + halo, rolling hills, 3 parallax snowflake layers) running at 60 fps on real PS3 hardware and RPCS3.
- `rsx-triangle`: exercises `rsx_vp!`/`rsx_fp!`, `wgsl_vp!`/`wgsl_fp!`, framebuffer clear/flip, texture sampling, and GPU transfers.

Use `moldier patch` (or `cargo ps3`) to prepare the executable's imports before running it. The [RSX notes](docs/rsx.md) describe the API and verification.

## SPU compiler & IPC

Enable the `spu` feature on `ps3` (or `spu-asm` on `ps3-macros`) to assemble SPU programs directly in Rust without an external SPU GCC toolchain:

- `ps3-spu-asm` encodes SPU instructions, branch labels, and MFC DMA / mailbox sequences.
- `spu_asm!` and `spu_program!` compile SPU kernels at build time into embeddable 128-bit instruction arrays.
- Examples: `spu-hello` (`#![no_std]` SPU DMA/mailbox demo) and `tiny-llm` (full `std` HTTP server + SPU inference).

## LV2 syscall bindings

Low-level LV2 syscall bindings live in the zero-dependency `#![no_std]` crate `ps3-sys` (re-exported as `ps3::sys` / `ps3::sys::raw`):

```rust,ignore
use ps3::sys::error::Lv2Error;
use ps3::sys::raw::{sys_memory_get_user_memory_size, SysMemoryInfo};

let mut info = SysMemoryInfo::default();
Lv2Error::check(unsafe { sys_memory_get_user_memory_size(&mut info) })?;
let available = info.available_user_memory;
```

- **SDK ABI profiles:** `sdk-370` is enabled by default (matching SDK 3.70 / 4.60 / 4.75); select `sdk-270` or `sdk-192` with `default-features = false` if targeting older firmware.
- **Firmware libraries:** Enable `sdk-imports` for `ps3::sys::sdk` (`sysPrxForUser` wrappers), plus optional `sdk-debug` (`sys_lv2dbg`) or `sdk-crashdump` (`sys_crashdump`).
- See [firmware compatibility notes](docs/lv2-compatibility.md) for ABI differences, header audit scripts, and `lv2-smoke` verification.

## SPRX Dynamic Imports (`sprx.toml`)

`rust-ps3` allows defining Sony PRX module imports cleanly in `sprx.toml`. `moldier` parses this file, generates the appropriate assembly stubs, and binds them to the binary:

```toml
[libraries.cellSysmodule]
module_id = 0x0009
functions = [
    { name = "sysModuleLoad", fnid = 0x32267A31 },
    { name = "sysModuleUnload", fnid = 0x112A5EE9 },
]

[libraries.sys_net]
module_id = 0x0009
functions = [
    { name = "netInitializeNetworkEx", fnid = 0x139a9e9b },
    { name = "netSocket", fnid = 0x9c056962 },
    { name = "netConnect", fnid = 0x64f66d35 },
    { name = "netBind", fnid = 0xb0a59804 },
    { name = "netListen", fnid = 0x28e208bb },
    { name = "netAccept", fnid = 0xc94f6939 },
]
```

## Debugging

Debug symbols are preserved in `EBOOT.ELF`. You can inspect and debug binaries using:
- **RPCS3 Built-in Debugger / GDB Server**: Enable GDB debugging in RPCS3 settings and connect `gdb-multiarch` or `powerpc64-linux-gnu-gdb`.
- **TTY Output**: View real-time standard output and panic messages via `sys_tty_write` in the RPCS3 log window or PS3 Net Server.

### Useful tools

- [sagemono/OpenTM](https://github.com/sagemono/opentm) - A fully open-source Target Manager for the PlayStation 3.
- [naehrwert/scetool](https://github.com/naehrwert/scetool) - A tool for signing and verifying PS3 EBOOTs and SPRXs.

## License

See [LICENSE](LICENSE).

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
