# `example-rsx-triangle` — RSX 3D Pipeline, Microcode & WGSL Verification

Exercises the `ps3::rsx` hardware graphics stack end-to-end on real PS3 silicon and RPCS3:

- Maps a 1 MiB-aligned RSX I/O buffer (`sys_memory_allocate(..., SYS_MEMORY_PAGE_SIZE_1M)`) and initializes a double-buffered `Swapchain`
- **Pass 1:** Textured triangle rendered with **Layer 1** NV40/RSX assembly macros (`rsx_vp!` / `rsx_fp!`)
- **Pass 2:** Vertex-colored triangle rendered with **Layer 2** compile-time WGSL shaders (`wgsl_vp!` / `wgsl_fp!`)
- **GPU Transfers:** Exercises VRAM/main-memory `TransferMemory` and `TransferScale` blits
- Optional `--features verify-framebuffer` reads back framebuffer/transfer pixels to assert exact hardware rendering

## Building

```sh
./scripts/build.sh rsx-triangle
```

Or with `cargo-ps3`:

```sh
cargo ps3 run -p example-rsx-triangle
```
