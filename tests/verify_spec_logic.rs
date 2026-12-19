mod common;

use common::{run_wat_if_wasmtime, run_wat_output_if_wasmtime};
use wilo::verify::{CompileOptions, VerifyMode};
use wilo::{compile_to_wat, compile_to_wat_with_options};

#[test]
fn spec_logic_and_math_int_erase_identically_to_unannotated() {
    let plain = r#"
        (defn checked-midpoint [^i64 lo ^i64 hi] -> i64
          (+ lo (/ (- hi lo) 2)))

        (defn array-all-nonneg? [^(array i64) xs] -> bool
          (letrec [go (fn [^i64 i] -> bool
                        (if (= i (array-len xs))
                          true
                          (if (< (array-get xs i) 0)
                            false
                            (go (+ i 1)))))]
            (go 0)))

        (defn main []
          (print-i64 (checked-midpoint 100 200))
          (print-char \space)
          (if (array-all-nonneg? (array 0 5 9)) (println "Y") (println "N")))
    "#;

    let annotated = r#"
        (defn ^total checked-midpoint [^i64 lo ^i64 hi] -> i64
          (requires
            (<= 0 lo)
            (<= lo hi))
          (ensures [mid]
            (<= lo mid)
            (<= mid hi)
            (= (i64->int mid) (int-div (+ (i64->int lo) (i64->int hi)) 2))
            (<= (+ (i64->int lo) (i64->int hi)) 18446744073709551614))
          (+ lo (/ (- hi lo) 2)))

        (defn ^pure array-all-nonneg? [^(array i64) xs] -> bool
          (ensures [ok]
            (<=> ok (forall [^i64 i]
                      (==> (and (<= 0 i) (< i (array-len xs)))
                           (>= (array-get xs i) 0)))))
          (letrec [go (fn [^i64 i] -> bool
                        (if (= i (array-len xs))
                          true
                          (if (< (array-get xs i) 0)
                            false
                            (go (+ i 1)))))]
            (go 0)))

        (defn main []
          (print-i64 (checked-midpoint 100 200))
          (print-char \space)
          (if (array-all-nonneg? (array 0 5 9)) (println "Y") (println "N")))
    "#;

    let wat_plain = compile_to_wat(plain).expect("plain compile");
    let wat_ann = compile_to_wat(annotated).expect("annotated compile");
    assert_eq!(wat_plain, wat_ann);

    if let Some(stdout) = run_wat_if_wasmtime(&wat_ann) {
        assert_eq!(stdout, "150 Y\n");
    }
}

#[test]
fn rejects_spec_only_constructs_and_math_int_in_runtime_code() {
    let cases = [
        // Spec logic in runtime
        ("(defn main [] (let [_ (==> true false)] nil))", "spec"),
        ("(defn main [] (let [_ (<=> true true)] nil))", "spec"),
        (
            "(defn main [] (let [_ (forall [^i64 x] (= x x))] nil))",
            "spec",
        ),
        (
            "(defn main [] (let [_ (exists [^i64 x] (> x 0))] nil))",
            "spec",
        ),
        // Spec builtins in runtime
        ("(defn main [] (let [_ (i64->int 5)] nil))", "spec"),
        ("(defn main [] (let [_ (i32->int 5i32)] nil))", "spec"),
        ("(defn main [] (let [_ (int-div 10 3)] nil))", "spec"),
        ("(defn main [] (let [_ (int-mod 10 3)] nil))", "spec"),
        // `int` in runtime signature / record / binding
        ("(defn f [^int x] -> int x) (defn main [] nil)", "spec"),
        ("(defrecord R [^int x]) (defn main [] nil)", "spec"),
        ("(defn main [] (let [^int x 1] nil))", "spec"),
        // Disallowed operators on `int` (bitwise, hash, machine `/`)
        (
            "(defn f [^i64 x] -> i64 (requires (= (bit-and (i64->int x) 1) 0)) x) (defn main [] nil)",
            "type",
        ),
        (
            "(defn f [^i64 x] -> i64 (requires (= (hash (i64->int x)) 0)) x) (defn main [] nil)",
            "type",
        ),
        (
            "(defn f [^i64 x] -> i64 (requires (= (/ (i64->int x) 2) 0)) x) (defn main [] nil)",
            "type",
        ),
    ];

    for (src, expected_stage) in cases {
        let err = compile_to_wat(src).expect_err(&format!("expected failure for: {src}"));
        assert_eq!(
            err.stage, expected_stage,
            "wrong stage for `{src}`: {} ({})",
            err.stage, err.message
        );
    }
}

#[test]
fn check_contracts_lowers_implies_short_circuit_iff_and_handles_non_executable() {
    // `(==> (not (= d 0)) (= (/ n d) q))` short-circuits safely when d == 0
    let short_circuit = r#"
        (defn safe-div-or-zero [^i64 n ^i64 d] -> i64
          (ensures [q]
            (==> (not (= d 0)) (= (/ n d) q))
            (<=> (= d 0) (= q 0)))
          (if (= d 0) 0 (/ n d)))

        (defn main []
          (print-i64 (+ (safe-div-or-zero 10 0) (safe-div-or-zero 10 2)))
          (println ""))
    "#;
    let wat = compile_to_wat_with_options(
        short_circuit,
        &CompileOptions {
            verify_mode: VerifyMode::CheckContracts { strict: true },
        },
    )
    .expect("compile short_circuit");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "5\n");
    }

    // Violated `<=>` traps under `--check-contracts`
    let bad_iff = r#"
        (defn bad [^i64 x] -> bool
          (ensures [r] (<=> r (> x 0)))
          false)
        (defn main [] (let [_ (bad 5)] nil))
    "#;
    let wat_bad = compile_to_wat_with_options(
        bad_iff,
        &CompileOptions {
            verify_mode: VerifyMode::CheckContracts { strict: true },
        },
    )
    .expect("compile bad_iff");
    if let Some(out) = run_wat_output_if_wasmtime(&wat_bad) {
        assert!(!out.status.success(), "violated <=> must trap");
    }

    // Non-executable `forall`/`int` clause: skipped with warning under non-strict, error under strict,
    // while executable sibling clauses still run and trap on violation!
    let mixed = r#"
        (defn f [^i64 x] -> i64
          (requires
            (> x 0)
            (forall [^int k] (= (+ k 0) k)))
          (ensures [r]
            (= (i64->int r) (+ (i64->int x) 1))
            (> r 0))
          (+ x 1))

        (defn main []
          (print-i64 (f 5))
          (println ""))
    "#;

    let strict_err = compile_to_wat_with_options(
        mixed,
        &CompileOptions {
            verify_mode: VerifyMode::CheckContracts { strict: true },
        },
    )
    .expect_err("strict mode must reject non-executable forall/int clause");
    assert_eq!(strict_err.stage, "contracts");

    let wat_relaxed = compile_to_wat_with_options(
        mixed,
        &CompileOptions {
            verify_mode: VerifyMode::CheckContracts { strict: false },
        },
    )
    .expect("non-strict mode skips non-executable clauses");
    if let Some(stdout) = run_wat_if_wasmtime(&wat_relaxed) {
        assert_eq!(stdout, "6\n");
    }
}
