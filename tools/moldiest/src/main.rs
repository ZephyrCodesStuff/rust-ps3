use std::env;
use std::path::PathBuf;
use std::process;

fn main() {
    let args: Vec<String> = env::args().collect();
    let (input, output) = match args.len() {
        2 => {
            let inp = PathBuf::from(&args[1]);
            let out = moldiest::default_output_path(&inp);
            (inp, out)
        }
        3 => (PathBuf::from(&args[1]), PathBuf::from(&args[2])),
        _ => {
            eprintln!(
                "moldiest (make_fself) usage:\n  moldiest input.elf [output]\n  If output file is not specified, defaults to EBOOT.BIN in the same folder as input.elf"
            );
            process::exit(1);
        }
    };

    if let Err(err) = moldiest::create_fself(&input, &output) {
        eprintln!("error: {err}");
        process::exit(1);
    }
}
