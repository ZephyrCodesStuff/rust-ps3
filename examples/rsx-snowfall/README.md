# `example-rsx-snowfall` — 60 fps WGSL Procedural Snowfall on PS3 RSX

A festive animated winter scene compiled from [WGSL](src/snowfall.wgsl) → Naga → NV40/RSX microcode at build time (`wgsl_vp!` / `wgsl_fp!`), running at **60 fps in 720p** on real PlayStation 3 hardware and RPCS3:

- **Shader (`src/snowfall.wgsl`):** Night sky gradient, swaying Northern Lights (aurora borealis), full moon with halo, two moonlit snowy hills, and three parallax layers of drifting, glowing snowflakes
- **Host (`src/main.rs`):** 1 MiB-aligned RSX I/O buffer, `1280×720` double-buffered `Swapchain` (with 1080p option commented in source), VSync flip loop, and `params` uniform upload for `time` and `aspect`

## Building

```sh
./scripts/build.sh rsx-snowfall
```

Or with `cargo-ps3`:

```sh
cargo ps3 run -p example-rsx-snowfall
```
