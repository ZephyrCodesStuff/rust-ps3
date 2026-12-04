# `example-spu-hello` — `#![no_std]` Raw SPU Assembler & DMA/Mailbox Demo

Demonstrates assembling Cell SPU bytecode directly in Rust (without an external SPU GCC toolchain), uploading it to a Raw SPU's Local Store, and communicating with the PPU:

- Compile-time SPU assembly via `spu_program!` and runtime assembly via `SpuAsm` + `spu_asm!`
- 4× `f32` SIMD loop (`fa`, `ai`, `brnz`) executed on a Raw SPU (`RawSpu::create`)
- PPU ↔ SPU communication via Local Store loads/stores, mailboxes (`SPU_WrOutMbox` / `SPU_RdInMbox`), and MFC DMA transfers (`DmaBuf`)

## Building

```sh
./scripts/build.sh spu-hello
```

Or with `cargo-ps3`:

```sh
cargo ps3 run -p example-spu-hello
```

Boot `EBOOT.ELF` in RPCS3 or `EBOOT.BIN` on PS3 hardware and check the TTY output for the SPU SIMD and DMA results.
