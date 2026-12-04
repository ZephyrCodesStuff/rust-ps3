# `example-hello-world` — Minimal `#![no_std]` PS3 Hello World & Allocator Demo

A minimal `#![no_std]` PlayStation 3 application demonstrating:

- `#[ps3::main]` entry point and `ps3::println!` output over LV2 TTY (`sys_tty_write`)
- Dynamic heap allocation via `talc` (`Box`, `Vec`, `format!`)
- Heap statistics (`ps3::allocator::get_heap_stats`) and LV2 user memory probing (`sys_memory_get_user_memory_size`)

## Building

```sh
./scripts/build.sh hello-world
```

Or with `cargo-ps3`:

```sh
cargo ps3 run -p example-hello-world
```

Boot `EBOOT.ELF` in RPCS3 or `EBOOT.BIN` on PS3 hardware and check the TTY log output.
