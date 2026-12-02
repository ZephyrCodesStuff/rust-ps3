use serde_json::{json, Value};
use std::env;
use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

fn print_usage() {
    eprintln!(
        "cargo-ps3 — Build, patch (moldier), FSELF-pack (moldiest), and deploy PS3 binaries\n\
         \n\
         Usage:\n\
           cargo ps3 build [cargo-build-args...]\n\
           cargo ps3 run [--server HOST:PORT] [--target-handle HANDLE] [--app-home DIR] [--no-attach] [cargo-build-args...]\n\
           cargo ps3 tty [--server HOST:PORT] [--target-handle HANDLE]\n\
           cargo ps3 patch <input.elf> [output.bin]\n\
         \n\
         Environment:\n\
           OPENTM_SERVER_ADDR   Default opentm_server TCP address (default: 127.0.0.1:4300)\n\
           OPENTM_TARGET        Default target handle/name on opentm_server"
    );
}

fn package_elf(elf_path: &Path, explicit_out: Option<&Path>) -> Result<PathBuf, String> {
    println!("[cargo-ps3] Patching ELF: {}", elf_path.display());
    moldier::patch_elf_file(elf_path, None)?;

    let out_path = match explicit_out {
        Some(p) => p.to_path_buf(),
        None => moldiest::default_output_path(elf_path),
    };
    println!("[cargo-ps3] Creating FSELF: {}", out_path.display());
    moldiest::create_fself(elf_path, &out_path)
        .map_err(|e| format!("Failed to create FSELF {}: {e}", out_path.display()))?;

    Ok(out_path)
}

fn has_target_arg(args: &[String]) -> bool {
    args.iter()
        .any(|a| a == "--target" || a.starts_with("--target="))
}

fn run_cargo_build(cargo_args: &[String]) -> Result<Vec<PathBuf>, String> {
    // Always invoke `cargo` via PATH (rustup shim) rather than $CARGO:
    // custom stage1 toolchains (like `ps3-dev`) have no bundled `cargo` and
    // fall back to nightly's `bin/cargo`, which sets $CARGO to nightly's raw
    // binary and would otherwise invoke nightly's `rustc` instead of `ps3-dev`.
    let mut cmd = Command::new("cargo");
    cmd.arg("build")
        .arg("--message-format=json-render-diagnostics");
    if !has_target_arg(cargo_args) {
        cmd.args(["--target", "powerpc64-sony-ps3"]);
    }
    cmd.args(cargo_args)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to invoke `cargo build`: {e}"))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to capture cargo stdout".to_string())?;

    let mut executables = Vec::new();
    for line in BufReader::new(stdout).lines() {
        let line = line.map_err(|e| format!("Failed reading cargo output: {e}"))?;
        let Ok(val) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if val.get("reason").and_then(Value::as_str) == Some("compiler-artifact") {
            if let Some(exe) = val.get("executable").and_then(Value::as_str) {
                executables.push(PathBuf::from(exe));
            }
        }
    }

    let status = child
        .wait()
        .map_err(|e| format!("Failed waiting for cargo build: {e}"))?;
    if !status.success() {
        return Err(format!("cargo build exited with {status}"));
    }

    let mut outputs = Vec::new();
    for elf in executables {
        outputs.push(package_elf(&elf, None)?);
    }

    if outputs.is_empty() {
        eprintln!("[cargo-ps3] Warning: cargo build produced no executable artifacts.");
    }
    Ok(outputs)
}

fn rpc_call(
    writer: &mut TcpStream,
    reader: &mut BufReader<TcpStream>,
    id: u64,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let req = json!({
        "id": id,
        "method": method,
        "params": params,
    });
    let mut line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    line.push('\n');
    writer
        .write_all(line.as_bytes())
        .map_err(|e| format!("RPC write failed: {e}"))?;
    writer.flush().map_err(|e| format!("RPC flush failed: {e}"))?;

    loop {
        let mut resp = String::new();
        let n = reader
            .read_line(&mut resp)
            .map_err(|e| format!("RPC read failed: {e}"))?;
        if n == 0 {
            return Err("opentm_server closed the connection".to_string());
        }
        let val: Value = serde_json::from_str(&resp)
            .map_err(|e| format!("Invalid JSON from opentm_server: {e}"))?;
        if val.get("id").and_then(Value::as_u64) == Some(id) {
            if val.get("ok").and_then(Value::as_bool) == Some(true) {
                return Ok(val.get("result").cloned().unwrap_or(Value::Null));
            }
            let err = val
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown server error");
            return Err(format!("opentm_server `{method}` failed: {err}"));
        }
    }
}

fn stream_tty(reader: &mut BufReader<TcpStream>, target_filter: Option<&str>) -> Result<(), String> {
    eprintln!("[cargo-ps3] Attached to TTY (press Ctrl-C to detach)");
    let mut stdout = io::stdout();

    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("TTY read error: {e}"))?;
        if n == 0 {
            eprintln!("\n[cargo-ps3] opentm_server closed the connection.");
            return Ok(());
        }
        let Ok(val) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(event) = val.get("event").and_then(Value::as_str) else {
            continue;
        };

        if event == "server_shutdown" {
            let reason = val
                .pointer("/params/reason")
                .and_then(Value::as_str)
                .unwrap_or("server shutting down");
            eprintln!("\n[cargo-ps3] Server shutdown: {reason}");
            return Ok(());
        }

        if let Some(want) = target_filter {
            if let Some(ev_target) = val.get("target").and_then(Value::as_str) {
                if ev_target != want {
                    continue;
                }
            }
        }

        match event {
            "tty" => {
                if let Some(text) = val.pointer("/params/text").and_then(Value::as_str) {
                    let _ = stdout.write_all(text.as_bytes());
                    let _ = stdout.flush();
                }
            }
            "clear_console" => {
                let _ = stdout.write_all(b"\x1b[2J\x1b[H");
                let _ = stdout.flush();
            }
            "load_reply" => {
                if let Some(st) = val.pointer("/params/status").and_then(Value::as_str) {
                    if st != "0x0" {
                        return Err(format!("LOAD_EXT failed on PS3 with LV2 status {st}"));
                    }
                    eprintln!("[cargo-ps3] LOAD_EXT accepted (status={st})");
                }
            }
            "error" => {
                if let Some(msg) = val.pointer("/params/message").and_then(Value::as_str) {
                    eprintln!("\n[cargo-ps3] target error: {msg}");
                }
            }
            "target_down" => {
                let reason = val
                    .pointer("/params/reason")
                    .and_then(Value::as_str)
                    .unwrap_or("disconnected");
                eprintln!("\n[cargo-ps3] target went down: {reason}");
            }
            _ => {}
        }
    }
}

fn deploy_via_opentm(
    eboot: &Path,
    server_addr: &str,
    target: Option<&str>,
    app_home_override: Option<&Path>,
    attach_tty: bool,
) -> Result<(), String> {
    let abs_eboot = eboot.canonicalize().unwrap_or_else(|_| eboot.to_path_buf());
    let desired_root = match app_home_override {
        Some(dir) => dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()),
        None => env::current_dir()
            .and_then(|d| d.canonicalize())
            .unwrap_or_else(|_| abs_eboot.parent().unwrap_or(Path::new(".")).to_path_buf()),
    };

    let (serve_dir, load_path) = match abs_eboot.strip_prefix(&desired_root) {
        Ok(rel) => {
            let rel_posix = rel.to_string_lossy().replace('\\', "/");
            (desired_root, format!("/app_home/{rel_posix}"))
        }
        Err(_) => {
            let parent = abs_eboot
                .parent()
                .ok_or_else(|| "EBOOT path has no parent directory".to_string())?
                .to_path_buf();
            eprintln!(
                "[cargo-ps3] Note: {} is outside {}, serving {} as /app_home/",
                abs_eboot.display(),
                desired_root.display(),
                parent.display()
            );
            (parent, abs_eboot.to_string_lossy().into_owned())
        }
    };

    eprintln!(
        "[cargo-ps3] Mounting /app_home/ -> {}",
        serve_dir.display()
    );
    eprintln!(
        "[cargo-ps3] Deploying {} via opentm_server ({server_addr})...",
        load_path
    );

    let mut stream = TcpStream::connect(server_addr).map_err(|e| {
        format!("Could not connect to opentm_server at {server_addr}: {e}")
    })?;
    let read_stream = stream
        .try_clone()
        .map_err(|e| format!("Failed to clone socket: {e}"))?;
    let mut reader = BufReader::new(read_stream);

    // Resolve the canonical target handle so event filtering works even if the user passed a display name.
    let status_params = match target {
        Some(t) => json!({ "target": t }),
        None => json!({}),
    };
    let status = rpc_call(&mut stream, &mut reader, 1, "target.status", status_params)?;
    let handle = status
        .get("target")
        .and_then(Value::as_str)
        .map(String::from);

    let serve_params = match handle.as_deref().or(target) {
        Some(t) => json!({ "target": t, "dir": serve_dir.to_string_lossy() }),
        None => json!({ "dir": serve_dir.to_string_lossy() }),
    };
    let load_params = match handle.as_deref().or(target) {
        Some(t) => json!({ "target": t, "path": load_path }),
        None => json!({ "path": load_path }),
    };

    rpc_call(&mut stream, &mut reader, 2, "target.serve_dir", serve_params)?;
    rpc_call(&mut stream, &mut reader, 3, "process.load", load_params)?;
    eprintln!("[cargo-ps3] Sent LOAD_EXT for {load_path}");

    if attach_tty {
        stream_tty(&mut reader, handle.as_deref())?;
    }
    Ok(())
}

fn attach_only_tty(server_addr: &str, target: Option<&str>) -> Result<(), String> {
    let mut stream = TcpStream::connect(server_addr).map_err(|e| {
        format!("Could not connect to opentm_server at {server_addr}: {e}")
    })?;
    let read_stream = stream
        .try_clone()
        .map_err(|e| format!("Failed to clone socket: {e}"))?;
    let mut reader = BufReader::new(read_stream);

    let status_params = match target {
        Some(t) => json!({ "target": t }),
        None => json!({}),
    };
    let status = rpc_call(&mut stream, &mut reader, 1, "target.status", status_params)?;
    let handle = status
        .get("target")
        .and_then(Value::as_str)
        .map(String::from);

    // Dump buffered TTY history first, then follow live events.
    let read_params = match handle.as_deref().or(target) {
        Some(t) => json!({ "target": t, "since": 0 }),
        None => json!({ "since": 0 }),
    };
    if let Ok(res) = rpc_call(&mut stream, &mut reader, 2, "tty.read", read_params) {
        if let Some(lines) = res.get("lines").and_then(Value::as_array) {
            for l in lines {
                if let Some(s) = l.as_str() {
                    println!("{s}");
                }
            }
        }
    }

    stream_tty(&mut reader, handle.as_deref())
}

fn main() -> ExitCode {
    let mut args: Vec<String> = env::args().skip(1).collect();
    // When invoked as `cargo ps3 ...`, Cargo passes "ps3" as argv[1].
    if args.first().map(String::as_str) == Some("ps3") {
        args.remove(0);
    }

    let Some(subcmd) = args.first().map(String::as_str) else {
        print_usage();
        return ExitCode::from(1);
    };

    let rest = &args[1..];
    let result = match subcmd {
        "build" => run_cargo_build(rest).map(|_| ()),
        "run" => {
            let mut server_addr = env::var("OPENTM_SERVER_ADDR")
                .unwrap_or_else(|_| "127.0.0.1:4300".to_string());
            let mut target = env::var("OPENTM_TARGET").ok();
            let mut app_home: Option<PathBuf> = None;
            let mut attach_tty = true;
            let mut cargo_args = Vec::new();

            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--server" if i + 1 < rest.len() => {
                        server_addr = rest[i + 1].clone();
                        i += 2;
                    }
                    "--target-handle" if i + 1 < rest.len() => {
                        target = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--app-home" if i + 1 < rest.len() => {
                        app_home = Some(PathBuf::from(&rest[i + 1]));
                        i += 2;
                    }
                    "--no-attach" => {
                        attach_tty = false;
                        i += 1;
                    }
                    _ => {
                        cargo_args.push(rest[i].clone());
                        i += 1;
                    }
                }
            }

            run_cargo_build(&cargo_args).and_then(|outputs| {
                let eboot = outputs
                    .last()
                    .ok_or_else(|| "No executable built to deploy".to_string())?;
                deploy_via_opentm(
                    eboot,
                    &server_addr,
                    target.as_deref(),
                    app_home.as_deref(),
                    attach_tty,
                )
            })
        }
        "tty" => {
            let mut server_addr = env::var("OPENTM_SERVER_ADDR")
                .unwrap_or_else(|_| "127.0.0.1:4300".to_string());
            let mut target = env::var("OPENTM_TARGET").ok();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--server" if i + 1 < rest.len() => {
                        server_addr = rest[i + 1].clone();
                        i += 2;
                    }
                    "--target-handle" if i + 1 < rest.len() => {
                        target = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            attach_only_tty(&server_addr, target.as_deref())
        }
        "patch" => match rest {
            [elf] => package_elf(Path::new(elf), None).map(|_| ()),
            [elf, out] => package_elf(Path::new(elf), Some(Path::new(out))).map(|_| ()),
            _ => {
                print_usage();
                Err("Expected: cargo ps3 patch <input.elf> [output.bin]".to_string())
            }
        },
        "-h" | "--help" | "help" => {
            print_usage();
            return ExitCode::SUCCESS;
        }
        other => {
            print_usage();
            Err(format!("Unknown subcommand `{other}`"))
        }
    };

    if let Err(err) = result {
        eprintln!("[cargo-ps3] ERROR: {err}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
