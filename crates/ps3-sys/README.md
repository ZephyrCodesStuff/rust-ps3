<h1 align="center">ps3-sys</h1>

<p align="center">
    <a href="https://crates.io/crates/ps3-sys">
        <img src="https://img.shields.io/crates/v/ps3-sys.svg?style=flat-square">
    </a>
    <a href="https://www.rust-lang.org/">
        <img src="https://img.shields.io/badge/rust-nightly-orange.svg?style=flat-square">
    </a>
    <a href="LICENSE">
        <img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg?style=flat-square">
    </a>
    <a href="#">
        <img src="https://img.shields.io/badge/platform-PlayStation%203%20(CellOS)-purple.svg?style=flat-square">
    </a>
</p>
<p align="center">
    Low-level Sony PlayStation 3 (CellOS LV2) syscall bindings and C-ABI types. Part of the <code>rust-ps3</code> project.
</p>

`ps3-sys` is a `#![no_std]`, zero-dependency crate providing raw PlayStation 3 Level 2 (LV2) kernel syscall bindings, error codes (`CELL_*` / `Lv2Error`), and C-ABI record types for the `powerpc64-sony-ps3` target.

It is designed for both Rust's `std` implementation for `powerpc64-sony-ps3` and higher-level PS3 SDK crates such as `ps3`.

## Features

- **`#![no_std]` & zero runtime dependencies** (only uses `rustc-std-workspace-core` when built with `rustc-dep-of-std` inside `std`).
- **Direct LV2 syscall traps** (`sc` via inline assembly) preserving `r2` (TOC) and the PowerPC64 ELFv1 red zone.
- **Compile-time ABI layout checks** (`assert_layout!`) verifying sizes, alignments, and field offsets for all CellOS structs.
- **Typed modules**:
  - `error` — `CELL_OK`, `CELL_E*` status codes, and `Lv2Error`.
  - `syscalls::raw` — raw LV2 syscall bindings and structs (memory, threads, sync, timers, PRX, SPU, debug, process, platform).
  - `syscalls::fs` — direct `sys_fs_*` LV2 filesystem syscalls (`801`–`834`).
  - `syscalls::net` — direct `sys_net_bnet_*` LV2 BSD socket syscalls (`700`–`715`).
  - `syscalls::nr` — LV2 syscall selector numbers for the active SDK ABI.
  - `syscalls::portable` / convenience wrappers — `sys_process_exit`, `sys_tty_write`, `sys_memory_allocate`, `sys_time_get_timebase`, `sys_ppu_thread_create`, `sys_ss_random_number_generator`, etc.

## Usage

```rust
#![no_std]

use ps3_sys::error::Lv2Error;
use ps3_sys::raw::{sys_memory_get_user_memory_size, SysMemoryInfo};

fn available_memory() -> Result<u32, Lv2Error> {
    let mut info = SysMemoryInfo::default();
    Lv2Error::check(unsafe { sys_memory_get_user_memory_size(&mut info) })?;
    Ok(info.available_user_memory)
}
```

> **Note:** On `powerpc64-sony-ps3`, Rust pointers are 64-bit, while embedded CellOS SDK pointers and `size_t` fields retain their 32-bit representation.

## SDK ABI Features

Select **exactly one** SDK ABI feature across the dependency graph (`sdk-370` is enabled by default and matches SDKs 3.70, 4.60, and 4.75):

| Feature | Target SDK(s) |
| --- | --- |
| `sdk-370` *(default)* | 3.70 / 4.60 / 4.75 |
| `sdk-270` | 2.70 |
| `sdk-192` | 1.92 |

For an older ABI:

```toml
[dependencies]
ps3-sys = { version = "0.1", default-features = false, features = ["sdk-192"] }
```

| Call | SDK 1.92 | SDK 2.70 | SDK 3.70 / 4.60 / 4.75 |
| --- | ---: | ---: | ---: |
| `sys_memory_container_create` | 341 | 324 | 324 |
| `sys_memory_container_destroy` | 342 | 325 | 325 |
| `sys_rwlock_trywlock` | 126 | 126 | 148 |

- `rustc-dep-of-std` — internal feature used when `ps3-sys` is compiled as part of `library/std`.

## Related

- [`rust-ps3`](https://github.com/ZephyrCodesStuff/rust-ps3) — full PS3 Rust SDK (`ps3`), `moldier` post-linker, RSX/GCM bindings, and examples.

## License

Dual-licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or http://www.apache.org/licenses/LICENSE-2.0)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT)

at your option.