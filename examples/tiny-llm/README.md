# `example-tiny-llm` — Pure-Rust `std` SmolLM2 / Llama 2 Inference on PS3

A pure-Rust `std` Transformer inference engine for the PlayStation 3 Cell PPU, supporting:

- **GGUF (`Q8_0` / `F16` / `F32`)** — e.g. `SmolLM2-135M-Instruct-Q8_0.gguf` (~138 MB, single self-contained file with ChatML instruction following and integer `Q8_0` matmul)
- **`llama2.c` `.bin`** — e.g. `stories42M.bin` / `stories15M.bin` + `tokenizer.bin`
- Endian-safe loading for the big-endian Cell PPU
- Multi-threaded `matmul` across both PPU hardware threads (`std::thread::scope`)
- Live token streaming over TTY and `tiny_http` web UI (`http://<ps3-ip>:8080/`)

## 1. Download `SmolLM2-135M-Instruct-Q8_0.gguf` (Recommended)

Single self-contained file (~138 MB, includes both weights and tokenizer):

```sh
curl -L -o SmolLM2-135M-Instruct-Q8_0.gguf \
  https://huggingface.co/bartowski/SmolLM2-135M-Instruct-GGUF/resolve/main/SmolLM2-135M-Instruct-Q8_0.gguf
```

Place `SmolLM2-135M-Instruct-Q8_0.gguf` in `/app_home/` (or `/dev_hdd0/tmp/` on PS3 / RPCS3, or the working directory when testing on host).

## 2. Quick host sanity check

```sh
cargo run --release -p example-tiny-llm
```

## 3. Build for PlayStation 3 (`powerpc64-sony-ps3` with `std`)

```sh
cargo +ps3 build --release --target powerpc64-sony-ps3 -Z build-std=std,panic_abort -p example-tiny-llm
moldier patch target/powerpc64-sony-ps3/release/EBOOT.ELF
```

Boot `EBOOT.ELF` on PS3 or RPCS3, then use the WebUI on `http://<ps3-ip>:8080/`.
