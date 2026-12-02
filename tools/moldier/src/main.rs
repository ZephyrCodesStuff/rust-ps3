use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "moldier",
    author,
    version,
    about = "PlayStation 3 ELF Post-Linker and SPRX Tool for mold"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Generate SPRX assembly stubs (.s) from a declarative sprx.toml configuration
    GenStubs {
        /// Path to input sprx.toml
        #[arg(short, long, default_value = "sprx.toml")]
        config: PathBuf,
        /// Path to output assembly file
        #[arg(short, long, default_value = "src/sprx.s")]
        output: PathBuf,
    },
    /// Apply PS3 OPD, PHDR, and SPRX fixes to an ELF linked by mold
    Patch {
        /// Path to input ELF file
        input: PathBuf,
        /// Optional output path (defaults to overwriting input in-place)
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    match &cli.command {
        Commands::GenStubs { config, output } => {
            if let Err(err) = moldier::handle_gen_stubs(config, output) {
                eprintln!("[moldier] ERROR: {}", err);
                return ExitCode::from(1);
            }
            ExitCode::SUCCESS
        }
        Commands::Patch { input, output } => {
            if let Err(err) = moldier::patch_elf_file(input, output.as_deref()) {
                eprintln!("[moldier] ERROR: {}", err);
                return ExitCode::from(1);
            }
            ExitCode::SUCCESS
        }
    }
}
