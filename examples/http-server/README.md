# `example-http-server` — `#![no_std]` PS3 HTTP Server via SPRX Sockets

A `#![no_std]` HTTP/1.1 server running on the PlayStation 3 PPU using CellOS `sys_net` SPRX imports:

- Initializes the PS3 network stack via `ps3::net::init()` (`cellSysmodule` / `sys_net` stubs)
- Binds a `TcpListener` on `0.0.0.0:8080`
- Serves live request count and heap statistics over HTTP `200 OK` responses

## Building

```sh
./scripts/build.sh http-server
```

Or with `cargo-ps3`:

```sh
cargo ps3 run -p example-http-server
```

Boot `EBOOT.ELF` in RPCS3 or `EBOOT.BIN` on PS3 hardware, then open `http://<ps3-ip>:8080/` in your browser or `curl` it.
