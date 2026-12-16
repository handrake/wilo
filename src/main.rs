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
            let mut inputs: Vec<String> = Vec::new();
            let mut output: Option<PathBuf> = None;
            let mut i = 1;
            while i < args.len() {
                if args[i] == "-o" {
                    let Some(p) = args.get(i + 1) else {
                        eprintln!("error: `-o` requires an output path");
                        process::exit(1);
                    };
                    output = Some(PathBuf::from(p));
                    i += 2;
                } else {
                    inputs.push(args[i].clone());
                    i += 1;
                }
            }
            if inputs.is_empty() {
                eprintln!("error: `wilo build` requires at least one input file");
                print_usage();
                process::exit(1);
            }

            let wat = compile_files(&inputs);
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
            let inputs: Vec<String> = args[1..].to_vec();
            if inputs.is_empty() {
                eprintln!("error: `wilo run` requires at least one input file");
                print_usage();
                process::exit(1);
            }
            let wat = compile_files(&inputs);
            let tmp = env::temp_dir().join(format!("wilo_run_{}.wat", process::id()));
            if let Err(e) = fs::write(&tmp, &wat) {
                eprintln!(
                    "error: failed to write temporary WAT `{}`: {e}",
                    tmp.display()
                );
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
        "expand" => {
            let inputs: Vec<String> = args[1..].to_vec();
            if inputs.is_empty() {
                eprintln!("error: `wilo expand` requires at least one input file");
                print_usage();
                process::exit(1);
            }
            let expanded = expand_files(&inputs);
            print!("{expanded}");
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

fn load_files(paths: &[String]) -> Vec<(String, String)> {
    let mut loaded: Vec<(String, String)> = Vec::with_capacity(paths.len());
    for path in paths {
        let source = match fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: failed to read `{path}`: {e}");
                process::exit(1);
            }
        };
        loaded.push((path.clone(), source));
    }
    loaded
}

fn compile_files(paths: &[String]) -> String {
    let loaded = load_files(paths);
    let refs: Vec<(&str, &str)> = loaded
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    match wilo::compile_sources_to_wat(&refs) {
        Ok(wat) => wat,
        Err(err) => {
            eprintln!("{}", err.format());
            process::exit(1);
        }
    }
}

fn expand_files(paths: &[String]) -> String {
    let loaded = load_files(paths);
    let refs: Vec<(&str, &str)> = loaded
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    match wilo::expand_sources_to_source(&refs) {
        Ok(src) => src,
        Err(err) => {
            eprintln!("{}", err.format());
            process::exit(1);
        }
    }
}

fn print_usage() {
    eprintln!(
        "wilo — statically typed Lisp-to-WasmGC compiler\n\n\
         USAGE:\n\
         \x20 wilo build <file.wilo>... [-o <out.wat>]   Compile one or more files to WAT (stdout if -o omitted)\n\
         \x20 wilo run <file.wilo>...                    Compile and execute via wasmtime\n\
         \x20 wilo expand <file.wilo>...                 Expand macros and print Wilo source"
    );
}
