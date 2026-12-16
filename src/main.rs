use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        process::exit(1);
    }

    match args[0].as_str() {
        "build" => {
            let Some(input) = args.get(1) else {
                eprintln!("error: `wilo build` requires an input file");
                print_usage();
                process::exit(1);
            };
            let output = if args.get(2).map(String::as_str) == Some("-o") {
                match args.get(3) {
                    Some(p) => Some(PathBuf::from(p)),
                    None => {
                        eprintln!("error: `-o` requires an output path");
                        process::exit(1);
                    }
                }
            } else {
                None
            };

            let wat = compile_file(input);
            match output {
                Some(path) => {
                    if let Err(e) = fs::write(&path, &wat) {
                        eprintln!("error: failed to write `{}`: {e}", path.display());
                        process::exit(1);
                    }
                }
                None => print!("{wat}"),
            }
        }
        "run" => {
            let Some(input) = args.get(1) else {
                eprintln!("error: `wilo run` requires an input file");
                print_usage();
                process::exit(1);
            };
            let wat = compile_file(input);
            let tmp = env::temp_dir().join(format!("wilo_run_{}.wat", process::id()));
            if let Err(e) = fs::write(&tmp, &wat) {
                eprintln!("error: failed to write temporary WAT `{}`: {e}", tmp.display());
                process::exit(1);
            }
            let status = Command::new("wasmtime")
                .arg("run")
                .arg("-W")
                .arg("gc=y,function-references=y,tail-call=y")
                .arg(&tmp)
                .status();
            let _ = fs::remove_file(&tmp);
            match status {
                Ok(s) => process::exit(s.code().unwrap_or(1)),
                Err(e) => {
                    eprintln!("error: failed to invoke `wasmtime`: {e}");
                    eprintln!("hint: install wasmtime (e.g. `brew install wasmtime`)");
                    process::exit(1);
                }
            }
        }
        "-h" | "--help" | "help" => {
            print_usage();
        }
        other => {
            eprintln!("error: unknown subcommand `{other}`");
            print_usage();
            process::exit(1);
        }
    }
}

fn compile_file(path: &str) -> String {
    let source = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: failed to read `{path}`: {e}");
            process::exit(1);
        }
    };
    match wilo::compile_to_wat(&source) {
        Ok(wat) => wat,
        Err(err) => {
            eprintln!("{}", err.format_with_source(path, &source));
            process::exit(1);
        }
    }
}

fn print_usage() {
    eprintln!(
        "wilo — statically typed Lisp-to-WasmGC compiler\n\n\
         USAGE:\n\
         \x20 wilo build <file.wilo> [-o <out.wat>]   Compile to WAT (stdout if -o omitted)\n\
         \x20 wilo run <file.wilo>                    Compile and execute via wasmtime"
    );
}
