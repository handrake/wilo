use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

fn write_temp_wilo(prefix: &str, contents: &str) -> PathBuf {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "wilo_verify_cli_{prefix}_{}_{}.wilo",
        std::process::id(),
        id
    ));
    fs::write(&path, contents).expect("write temp wilo file");
    path
}

fn run_wilo(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wilo"))
        .args(args)
        .output()
        .expect("invoke wilo binary")
}

#[test]
fn cli_verify_solver_none_fn_filter_and_json_output() {
    let path = write_temp_wilo(
        "ok",
        r#"
            (defn helper [^i64 x] -> i64
              (assert (> x 0))
              x)

            (defn main []
              (assert (= (helper 1) 1)))
        "#,
    );
    let p = path.to_str().unwrap();

    // Default Phase 1 / --solver none -> exit 0
    let out = run_wilo(&["verify", "--solver", "none", p]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("wilo verify (solver: none): 2 total"),
        "stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("[skipped]  helper :: assertion (assert)"),
        "stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("[skipped]  main :: assertion (assert)"),
        "stdout:\n{stdout}"
    );

    // --fn filter + --json -> exit 0 with valid JSON structure
    let out_json = run_wilo(&["verify", "--fn", "helper", "--json", p]);
    assert_eq!(
        out_json.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out_json.stderr)
    );
    let json = String::from_utf8_lossy(&out_json.stdout);
    assert!(json.contains("\"solver\": \"none\""), "json:\n{json}");
    assert!(json.contains("\"exit_code\": 0"), "json:\n{json}");
    assert!(json.contains("\"total\": 1"), "json:\n{json}");
    assert!(json.contains("\"function\": \"helper\""), "json:\n{json}");
    assert!(!json.contains("\"function\": \"main\""), "json:\n{json}");

    // Explicit --solver z3 in Phase 1 -> exit 3 (incomplete)
    let out_z3 = run_wilo(&["verify", "--solver", "z3", p]);
    assert_eq!(out_z3.status.code(), Some(3));
    let z3_stdout = String::from_utf8_lossy(&out_z3.stdout);
    assert!(z3_stdout.contains("[unknown]"), "stdout:\n{z3_stdout}");

    // --emit-smt2 in Phase 1 -> exit 3 (incomplete)
    let out_smt = run_wilo(&["verify", "--emit-smt2", p]);
    assert_eq!(out_smt.status.code(), Some(3));

    let _ = fs::remove_file(&path);
}

#[test]
fn cli_verify_frontend_and_usage_errors_exit_2() {
    let bad_type = write_temp_wilo("bad_type", "(defn main [] (+ 1 \"nope\"))");
    let bad_p = bad_type.to_str().unwrap();

    // Type error -> exit 2
    let out_type = run_wilo(&["verify", bad_p]);
    assert_eq!(out_type.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out_type.stderr).contains("type error"));

    // Unknown flag -> exit 2
    let out_flag = run_wilo(&["verify", "--not-a-flag", bad_p]);
    assert_eq!(out_flag.status.code(), Some(2));

    // Invalid solver -> exit 2
    let out_solver = run_wilo(&["verify", "--solver", "bogus", bad_p]);
    assert_eq!(out_solver.status.code(), Some(2));

    // Invalid timeout -> exit 2
    let out_timeout = run_wilo(&["verify", "--timeout", "abc", bad_p]);
    assert_eq!(out_timeout.status.code(), Some(2));

    // Missing file -> exit 2
    let out_missing = run_wilo(&["verify", "/nonexistent/wilo_missing_file_12345.wilo"]);
    assert_eq!(out_missing.status.code(), Some(2));

    // No input files -> exit 2
    let out_no_args = run_wilo(&["verify"]);
    assert_eq!(out_no_args.status.code(), Some(2));

    let _ = fs::remove_file(&bad_type);
}

#[test]
fn cli_build_accepts_check_contracts_flags_and_rejects_unknown_flags() {
    let path = write_temp_wilo("build_ok", "(defn main [] (assert (= (+ 1 2) 3)))");
    let p = path.to_str().unwrap();

    let default_out = run_wilo(&["build", p]);
    assert_eq!(default_out.status.code(), Some(0));

    let contracts_out = run_wilo(&["build", "--check-contracts", p]);
    assert_eq!(contracts_out.status.code(), Some(0));
    assert_eq!(default_out.stdout, contracts_out.stdout);

    let strict_out = run_wilo(&["build", "--check-contracts=strict", p]);
    assert_eq!(strict_out.status.code(), Some(0));

    let bad_flag = run_wilo(&["build", "--unknown-flag", p]);
    assert_eq!(bad_flag.status.code(), Some(1));

    let _ = fs::remove_file(&path);
}
