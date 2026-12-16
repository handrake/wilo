use std::env;
use std::fs;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static TMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

#[allow(dead_code)]
pub fn has_wasmtime() -> bool {
    Command::new("wasmtime")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[allow(dead_code)]
pub fn run_wat_output_if_wasmtime(wat: &str) -> Option<Output> {
    if !has_wasmtime() {
        return None;
    }
    let id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = env::temp_dir().join(format!("wilo_test_{}_{id}.wat", std::process::id()));
    fs::write(&tmp, wat).expect("write temp wat");
    let out = Command::new("wasmtime")
        .arg("run")
        .arg("-W")
        .arg("gc=y,function-references=y,tail-call=y")
        .arg(&tmp)
        .output()
        .expect("spawn wasmtime");
    let _ = fs::remove_file(&tmp);
    Some(out)
}

#[allow(dead_code)]
pub fn run_wat_if_wasmtime(wat: &str) -> Option<String> {
    let out = run_wat_output_if_wasmtime(wat)?;
    assert!(
        out.status.success(),
        "wasmtime failed:\nstderr: {}\nWAT:\n{wat}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(String::from_utf8(out.stdout).expect("utf8 stdout"))
}
