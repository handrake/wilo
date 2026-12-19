mod common;

use common::run_wat_if_wasmtime;
use wilo::verify::{
    CompileOptions, ObligationKind, SolverKind, VerifyMode, VerifyOptions, VerifyStatus,
};
use wilo::{
    compile_sources_to_wat, compile_sources_to_wat_with_options, compile_to_wat,
    compile_to_wat_with_options, verify_sources, verify_to_report,
};

#[test]
fn erased_mode_matches_default_compile_byte_for_byte() {
    let src = r#"
        (defn clamp [^i64 x ^i64 lo ^i64 hi] -> i64
          (if (< x lo)
            lo
            (if (> x hi) hi x)))

        (defn main []
          (assert (= (clamp 42 0 10) 10))
          (assert (= (clamp -5 0 10) 0))
          (assert (= (clamp 7 0 10) 7))
          (println "RFC12_OK"))
    "#;

    let default_wat = compile_to_wat(src).expect("default compile");
    let erased_wat = compile_to_wat_with_options(
        src,
        &CompileOptions {
            verify_mode: VerifyMode::Erased,
        },
    )
    .expect("erased compile");
    assert_eq!(default_wat, erased_wat);

    let multi_default = compile_sources_to_wat(&[("app.wilo", src)]).expect("multi default");
    let multi_erased = compile_sources_to_wat_with_options(
        &[("app.wilo", src)],
        &CompileOptions {
            verify_mode: VerifyMode::Erased,
        },
    )
    .expect("multi erased");
    assert_eq!(multi_default, multi_erased);

    if let Some(stdout) = run_wat_if_wasmtime(&erased_wat) {
        assert_eq!(stdout, "RFC12_OK\n");
    }
}

#[test]
fn verify_enumerates_assertions_and_unreachable_across_forms() {
    let src = r#"
        (defn helper [^i64 x] -> i64
          (let [y (+ x 1)]
            (assert (> y x))
            (if (< x 0)
              (unreachable)
              y)))

        (defn main []
          (letrec [loop (fn [^i64 n]
                          (if (= n 0)
                            (assert true)
                            (loop (- n 1))))]
            (loop 1)
            (println (if (= (helper 2) 3) "ok" "bad"))))
    "#;

    let report_none = verify_to_report(src, &VerifyOptions::default()).expect("verify none");
    assert_eq!(report_none.solver, SolverKind::None);
    assert_eq!(report_none.exit_code(), 0);
    assert_eq!(report_none.obligations.len(), 3);

    assert_eq!(report_none.obligations[0].function, "helper");
    assert_eq!(report_none.obligations[0].kind, ObligationKind::Assertion);
    assert_eq!(report_none.obligations[0].label, "assert");
    assert!(matches!(
        report_none.obligations[0].status,
        VerifyStatus::Skipped { .. }
    ));

    assert_eq!(report_none.obligations[1].function, "helper");
    assert_eq!(report_none.obligations[1].label, "unreachable");

    assert_eq!(report_none.obligations[2].function, "main");
    assert_eq!(report_none.obligations[2].label, "assert");

    let report_z3 = verify_to_report(
        src,
        &VerifyOptions {
            solver: SolverKind::Z3,
            ..VerifyOptions::default()
        },
    )
    .expect("verify z3");
    assert_eq!(report_z3.exit_code(), 3);
    assert!(
        report_z3
            .obligations
            .iter()
            .all(|o| matches!(o.status, VerifyStatus::Unknown { .. }))
    );
}

#[test]
fn verify_fn_filter_and_unknown_fn_error() {
    let src = r#"
        (defn f [^i64 x] -> i64
          (assert (>= x 0))
          x)

        (defn g [^i64 x] -> i64
          (assert (<= x 10))
          x)

        (defn main []
          (assert (= (f (g 1)) 1)))
    "#;

    let filtered = verify_to_report(
        src,
        &VerifyOptions {
            functions: vec!["g".to_string()],
            ..VerifyOptions::default()
        },
    )
    .expect("filtered verify");
    assert_eq!(filtered.obligations.len(), 1);
    assert_eq!(filtered.obligations[0].function, "g");

    let err = verify_to_report(
        src,
        &VerifyOptions {
            functions: vec!["does-not-exist".to_string()],
            ..VerifyOptions::default()
        },
    )
    .expect_err("unknown --fn must error");
    assert_eq!(err.stage, "verify");
    assert!(err.message.contains("does-not-exist"));
}

#[test]
fn verify_sources_remaps_multi_file_error_spans() {
    let lib_src = "(defn add1 [^i64 x] -> i64 (+ x 1))";
    let app_src = "(defn main [] (let [bad (+ (add1 1) \"oops\")] nil))";

    let err = verify_sources(
        &[("lib.wilo", lib_src), ("app.wilo", app_src)],
        &VerifyOptions::default(),
    )
    .expect_err("type error in second file must fail verification");
    assert_eq!(err.filename, "app.wilo");
    assert_eq!(err.source, app_src);
    assert!(err.error.span.start < app_src.len());
    let formatted = err.format();
    assert!(formatted.contains("app.wilo:1:"), "got:\n{formatted}");
}
