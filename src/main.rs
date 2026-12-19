use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

use wilo::verify::{CompileOptions, SolverKind, VerifyMode, VerifyOptions};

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
            let mut options = CompileOptions::default();
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "-o" => {
                        let Some(p) = args.get(i + 1) else {
                            eprintln!("error: `-o` requires an output path");
                            process::exit(1);
                        };
                        output = Some(PathBuf::from(p));
                        i += 2;
                    }
                    "--check-contracts" => {
                        options.verify_mode = VerifyMode::CheckContracts { strict: false };
                        i += 1;
                    }
                    "--check-contracts=strict" => {
                        options.verify_mode = VerifyMode::CheckContracts { strict: true };
                        i += 1;
                    }
                    flag if flag.starts_with('-') => {
                        eprintln!("error: unknown flag `{flag}` for `wilo build`");
                        print_usage();
                        process::exit(1);
                    }
                    _ => {
                        inputs.push(args[i].clone());
                        i += 1;
                    }
                }
            }
            if inputs.is_empty() {
                eprintln!("error: `wilo build` requires at least one input file");
                print_usage();
                process::exit(1);
            }

            let wat = compile_files(&inputs, &options);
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
            let mut inputs: Vec<String> = Vec::new();
            let mut options = CompileOptions::default();
            for arg in &args[1..] {
                match arg.as_str() {
                    "--check-contracts" => {
                        options.verify_mode = VerifyMode::CheckContracts { strict: false };
                    }
                    "--check-contracts=strict" => {
                        options.verify_mode = VerifyMode::CheckContracts { strict: true };
                    }
                    flag if flag.starts_with('-') => {
                        eprintln!("error: unknown flag `{flag}` for `wilo run`");
                        print_usage();
                        process::exit(1);
                    }
                    _ => inputs.push(arg.clone()),
                }
            }
            if inputs.is_empty() {
                eprintln!("error: `wilo run` requires at least one input file");
                print_usage();
                process::exit(1);
            }
            let wat = compile_files(&inputs, &options);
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
        "verify" => run_verify(&args[1..]),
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

fn run_verify(args: &[String]) {
    let mut inputs: Vec<String> = Vec::new();
    let mut options = VerifyOptions::default();
    let mut json_output = false;
    let mut emit_smt2_requested = false;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--solver" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: `--solver` requires one of `z3`, `cvc5`, or `none`");
                    process::exit(2);
                };
                let Some(solver) = SolverKind::parse(val) else {
                    eprintln!("error: unknown solver `{val}` (expected `z3`, `cvc5`, or `none`)");
                    process::exit(2);
                };
                options.solver = solver;
                i += 2;
            }
            "--timeout" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: `--timeout` requires a duration in milliseconds");
                    process::exit(2);
                };
                let Ok(ms) = val.parse::<u64>() else {
                    eprintln!(
                        "error: invalid `--timeout` value `{val}` (expected non-negative integer ms)"
                    );
                    process::exit(2);
                };
                options.timeout_ms = ms;
                i += 2;
            }
            "--rlimit" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: `--rlimit` requires a resource limit integer");
                    process::exit(2);
                };
                let Ok(limit) = val.parse::<u64>() else {
                    eprintln!(
                        "error: invalid `--rlimit` value `{val}` (expected non-negative integer)"
                    );
                    process::exit(2);
                };
                options.rlimit = Some(limit);
                i += 2;
            }
            "--fn" => {
                let Some(name) = args.get(i + 1) else {
                    eprintln!("error: `--fn` requires a function name");
                    process::exit(2);
                };
                options.functions.push(name.clone());
                i += 2;
            }
            "--json" => {
                json_output = true;
                i += 1;
            }
            "--emit-smt2" => {
                emit_smt2_requested = true;
                if let Some(next) = args.get(i + 1)
                    && !next.starts_with('-')
                    && !next.ends_with(".wilo")
                {
                    options.emit_smt2 = Some(PathBuf::from(next));
                    i += 2;
                    continue;
                }
                i += 1;
            }
            arg if arg.starts_with("--emit-smt2=") => {
                emit_smt2_requested = true;
                let path = &arg["--emit-smt2=".len()..];
                if !path.is_empty() {
                    options.emit_smt2 = Some(PathBuf::from(path));
                }
                i += 1;
            }
            flag if flag.starts_with('-') => {
                eprintln!("error: unknown flag `{flag}` for `wilo verify`");
                print_usage();
                process::exit(2);
            }
            _ => {
                inputs.push(args[i].clone());
                i += 1;
            }
        }
    }

    if inputs.is_empty() {
        eprintln!("error: `wilo verify` requires at least one input file");
        print_usage();
        process::exit(2);
    }

    let loaded = load_files_with_exit(&inputs, 2);
    let refs: Vec<(&str, &str)> = loaded
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();

    let report = match wilo::verify_sources(&refs, &options) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("{}", err.format());
            process::exit(2);
        }
    };

    if emit_smt2_requested {
        eprintln!(
            "error: `--emit-smt2` requires the Phase 2 SMT-LIB2 backend (planned for RFC-20)"
        );
        process::exit(3);
    }

    if json_output {
        print!("{}", report.format_json());
    } else {
        print!("{}", report.format_text());
    }
    process::exit(report.exit_code());
}

fn load_files(paths: &[String]) -> Vec<(String, String)> {
    load_files_with_exit(paths, 1)
}

fn load_files_with_exit(paths: &[String], exit_code: i32) -> Vec<(String, String)> {
    let mut loaded: Vec<(String, String)> = Vec::with_capacity(paths.len());
    for path in paths {
        let source = match fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: failed to read `{path}`: {e}");
                process::exit(exit_code);
            }
        };
        loaded.push((path.clone(), source));
    }
    loaded
}

fn compile_files(paths: &[String], options: &CompileOptions) -> String {
    let loaded = load_files(paths);
    let refs: Vec<(&str, &str)> = loaded
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    match wilo::compile_sources_to_wat_with_options(&refs, options) {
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
         \x20 wilo build <file.wilo>... [-o <out.wat>] [--check-contracts[=strict]]\n\
         \x20                                         Compile one or more files to WAT (stdout if -o omitted)\n\
         \x20 wilo run <file.wilo>... [--check-contracts[=strict]]\n\
         \x20                                         Compile and execute via wasmtime\n\
         \x20 wilo expand <file.wilo>...              Expand macros and print Wilo source\n\
         \x20 wilo verify <file.wilo>... [OPTIONS]    Run formal verification pipeline (RFC-12)\n\n\
         VERIFY OPTIONS:\n\
         \x20 --solver <z3|cvc5|none>                 SMT solver backend (default: none in Phase 1)\n\
         \x20 --timeout <ms>                          Per-obligation timeout in ms (default: 5000)\n\
         \x20 --rlimit <n>                            Deterministic solver resource limit\n\
         \x20 --fn <name>                             Verify only the named top-level defn (repeatable)\n\
         \x20 --json                                  Emit JSON verification report\n\
         \x20 --emit-smt2[=<path>]                    Emit generated SMT-LIB2 queries (RFC-20)"
    );
}
