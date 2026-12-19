mod common;

use common::{run_wat_if_wasmtime, run_wat_output_if_wasmtime};
use wilo::verify::{CompileOptions, ObligationKind, VerifyMode, VerifyOptions};
use wilo::{compile_to_wat, compile_to_wat_with_options, expand_to_source, verify_to_report};

#[test]
fn record_and_adt_invariants_erase_byte_for_byte_and_verify_obligations() {
    let plain = r#"
        (defrecord Slice [a]
          [^(array a) data
           ^i64 start
           ^i64 end])

        (deftype Interval
          (Empty)
          (Closed i64 i64))

        (deftype IntList
          (INil)
          (ICons i64 IntList))

        (defn slice-get [s ^i64 i]
          (match s
            [(Slice data lo _) (array-get data (+ lo i))]))

        (defn main []
          (let [s (Slice (array 10 20 30 40) 1 3)
                iv (Closed 2 5)
                xs (ICons 1 (ICons 2 (INil)))
                iv-len (match iv [(Empty) 0] [(Closed a b) (- b a)])
                head (match xs [(INil) 0] [(ICons h _) h])]
            (print-i64 (+ (slice-get s 1) (+ iv-len head)))
            (println "")))
    "#;

    let annotated = r#"
        (defrecord Slice [a]
          [^(array a) data
           ^i64 start
           ^i64 end]
          (invariant
            (<= 0 start)
            (<= start end)
            (<= end (array-len data))))

        (deftype Interval
          (Empty)
          (Closed i64 i64 (invariant [lo hi] (<= lo hi))))

        (deftype IntList
          (INil)
          (ICons i64 IntList)
          (invariant [self] (sorted-list? self)))

        (defspec sorted-list? [^IntList xs] -> bool
          (match xs
            [(INil) true]
            [(ICons h t)
             (match t
               [(INil) true]
               [(ICons h2 _) (and (<= h h2) (sorted-list? t))])]))

        (defn ^total slice-get [s ^i64 i]
          (requires (<= 0 i))
          (match s
            [(Slice data lo _) (array-get data (+ lo i))]))

        (defn main []
          (let [s (Slice (array 10 20 30 40) 1 3)
                iv (Closed 2 5)
                xs (ICons 1 (ICons 2 (INil)))
                iv-len (match iv [(Empty) 0] [(Closed a b) (- b a)])
                head (match xs [(INil) 0] [(ICons h _) h])]
            (print-i64 (+ (slice-get s 1) (+ iv-len head)))
            (println "")))
    "#;

    let wat_plain = compile_to_wat(plain).expect("plain compile");
    let wat_ann = compile_to_wat(annotated).expect("annotated compile");
    assert_eq!(wat_plain, wat_ann);

    if let Some(stdout) = run_wat_if_wasmtime(&wat_ann) {
        assert_eq!(stdout, "34\n");
    }

    let report = verify_to_report(annotated, &VerifyOptions::default()).expect("verify report");
    let inv_count = report
        .obligations
        .iter()
        .filter(|o| o.kind == ObligationKind::DataInvariant)
        .count();
    assert!(
        inv_count >= 5,
        "expected data invariant obligations, got {inv_count}"
    );
}

#[test]
fn runtime_check_contracts_checks_record_and_adt_invariants_with_single_eval() {
    let strict_opts = CompileOptions {
        verify_mode: VerifyMode::CheckContracts { strict: true },
    };

    // Valid constructions pass and evaluate arguments exactly once
    let valid = r#"
        (defrecord Slice [a]
          [^(array a) data
           ^i64 start
           ^i64 end]
          (invariant
            (<= 0 start)
            (<= start end)
            (<= end (array-len data))))

        (deftype Interval
          (Empty)
          (Closed i64 i64 (invariant [lo hi] (<= lo hi))))

        (defn emit-num [^i64 n] -> i64
          (print-char \E)
          n)

        (defn main []
          (let [s (Slice (array 10 20 30 40) (emit-num 1) (emit-num 3))
                iv (Closed (emit-num 2) (emit-num 5))]
            (match iv
              [(Empty) (println "empty")]
              [(Closed a b)
               (print-i64 (+ (get s start) (- b a)))
               (println "")])))
    "#;
    let wat = compile_to_wat_with_options(valid, &strict_opts).expect("compile valid invariants");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "EEEE4\n");
    }

    // Invalid `(Slice xs 3 1)` traps at construction time
    let bad_rec = r#"
        (defrecord Slice [a]
          [^(array a) data ^i64 start ^i64 end]
          (invariant (<= 0 start) (<= start end) (<= end (array-len data))))
        (defn main [] (let [_ (Slice (array 1 2 3) 3 1)] nil))
    "#;
    let wat_bad_rec =
        compile_to_wat_with_options(bad_rec, &strict_opts).expect("compile bad record invariant");
    if let Some(out) = run_wat_output_if_wasmtime(&wat_bad_rec) {
        assert!(!out.status.success(), "invalid Slice must trap");
    }

    // Invalid `(Closed 5 2)` traps at construction time
    let bad_var = r#"
        (deftype Interval
          (Empty)
          (Closed i64 i64 (invariant [lo hi] (<= lo hi))))
        (defn main [] (let [_ (Closed 5 2)] nil))
    "#;
    let wat_bad_var =
        compile_to_wat_with_options(bad_var, &strict_opts).expect("compile bad variant invariant");
    if let Some(out) = run_wat_output_if_wasmtime(&wat_bad_var) {
        assert!(!out.status.success(), "invalid Closed must trap");
    }

    // Non-executable quantified invariant skips with warning under non-strict and fails under strict
    let quantified = r#"
        (defrecord NonNegArr
          [^(array i64) xs]
          (invariant
            (> (array-len xs) 0)
            (forall [^i64 i]
              (==> (and (<= 0 i) (< i (array-len xs)))
                   (>= (array-get xs i) 0)))))
        (defn main []
          (let [a (NonNegArr (array 1 2))]
            (print-i64 (array-len (get a xs)))
            (println "")))
    "#;
    let err = compile_to_wat_with_options(quantified, &strict_opts)
        .expect_err("strict mode must reject quantified invariant");
    assert_eq!(err.stage, "contracts");

    let wat_relaxed = compile_to_wat_with_options(
        quantified,
        &CompileOptions {
            verify_mode: VerifyMode::CheckContracts { strict: false },
        },
    )
    .expect("non-strict mode skips quantified invariant");
    if let Some(stdout) = run_wat_if_wasmtime(&wat_relaxed) {
        assert_eq!(stdout, "2\n");
    }
}

#[test]
fn invariant_diagnostics_well_foundedness_and_macro_hygiene() {
    // Non-bool invariant rejected
    let non_bool = r#"
        (defrecord R [^i64 x] (invariant (+ x 1)))
        (defn main [] nil)
    "#;
    assert_eq!(compile_to_wat(non_bool).unwrap_err().stage, "type");

    // Per-variant binder arity mismatch rejected
    let bad_arity = r#"
        (deftype T (C i64 i64 (invariant [only-one] (> only-one 0))))
        (defn main [] nil)
    "#;
    assert_eq!(compile_to_wat(bad_arity).unwrap_err().stage, "parse");

    // Effectful invariant rejected
    let impure = r#"
        (defrecord R [^i64 x] (invariant (do (println "no") (> x 0))))
        (defn main [] nil)
    "#;
    assert_eq!(compile_to_wat(impure).unwrap_err().stage, "effects");

    // Non-structurally-decreasing self-recursive invariant `defspec` rejected (RFC-17 §3.3)
    let circular = r#"
        (deftype LoopList
          (LNil)
          (LCons i64 LoopList)
          (invariant [self] (loop? self)))

        (defspec loop? [^LoopList xs] -> bool
          (loop? xs))

        (defn main [] nil)
    "#;
    let err = compile_to_wat(circular).expect_err("non-decreasing recursive invariant must fail");
    assert_eq!(err.stage, "spec");
    assert!(
        err.message.contains("structurally decreasing"),
        "msg: {}",
        err.message
    );

    // Macro generating deftype with per-variant invariant round-trips cleanly
    let macro_src = r#"
        (defmacro def-range [tname cname]
          (deftype tname
            (cname i64 i64 (invariant [a b] (<= a b)))))

        (def-range Span2 MkSpan)

        (defn main []
          (let [s (MkSpan 1 4)]
            (match s
              [(MkSpan lo hi) (print-i64 (- hi lo)) (println "")])))
    "#;
    let expanded = expand_to_source(macro_src).expect("expand deftype invariant macro");
    let wat = compile_to_wat_with_options(
        &expanded,
        &CompileOptions {
            verify_mode: VerifyMode::CheckContracts { strict: true },
        },
    )
    .expect("compile expanded invariant macro");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "3\n");
    }
}
