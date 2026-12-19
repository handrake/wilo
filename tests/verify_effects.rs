mod common;

use common::run_wat_if_wasmtime;
use wilo::verify::{ObligationKind, VerifyOptions};
use wilo::{compile_to_wat, verify_to_report};

#[test]
fn pure_and_total_annotations_erase_to_identical_wat() {
    let unannotated = r#"
        (defn clamp-nonneg [^i64 x] -> i64
          (if (< x 0) 0 x))

        (defn array-first-or-zero [^(array i64) xs] -> i64
          (if (= (array-len xs) 0)
            0
            (array-get xs 0)))

        (defn sum-to [^i64 n] -> i64
          (letrec [loop (fn [^i64 i ^i64 acc] -> i64
                          (if (= i 0) acc (loop (- i 1) (+ acc i))))]
            (loop n 0)))

        (defn main []
          (print-i64 (+ (clamp-nonneg -5) (+ (array-first-or-zero (array 10 20)) (sum-to 4))))
          (println ""))
    "#;

    let annotated = r#"
        (defn ^total clamp-nonneg [^i64 x] -> i64
          (if (< x 0) 0 x))

        (defn ^pure array-first-or-zero [^(array i64) xs] -> i64
          (if (= (array-len xs) 0)
            0
            (array-get xs 0)))

        (defn ^pure sum-to [^i64 n] -> i64
          (letrec [^pure loop (fn [^i64 i ^i64 acc] -> i64
                                (if (= i 0) acc (loop (- i 1) (+ acc i))))]
            (loop n 0)))

        (defn main []
          (print-i64 (+ (clamp-nonneg -5) (+ (array-first-or-zero (array 10 20)) (sum-to 4))))
          (println ""))
    "#;

    let wat_plain = compile_to_wat(unannotated).expect("plain compile");
    let wat_ann = compile_to_wat(annotated).expect("annotated compile");
    assert_eq!(wat_plain, wat_ann);

    if let Some(stdout) = run_wat_if_wasmtime(&wat_ann) {
        assert_eq!(stdout, "20\n");
    }
}

#[test]
fn rejects_direct_and_transitive_effectful_calls_in_pure_and_total() {
    // Direct println in ^pure
    let direct = r#"
        (defn ^pure bad [^i64 x] -> i64
          (println "debug")
          x)
        (defn main [] (print-i64 (bad 1)))
    "#;
    let err = compile_to_wat(direct).expect_err("direct println in ^pure must fail");
    assert_eq!(err.stage, "effects");
    assert!(err.message.contains("println"), "msg: {}", err.message);

    // Transitive call across mutually recursive SCC into bytes-builder
    let transitive = r#"
        (defn make-buf [] -> bytes
          (let [b (bytes-builder-new)]
            (bytes-builder-freeze b)))

        (defn a [^i64 n] -> i64
          (if (= n 0) (bytes-len (make-buf)) (b (- n 1))))

        (defn ^total b [^i64 n] -> i64
          (if (= n 0) 0 (a (- n 1))))

        (defn main [] (print-i64 (b 2)))
    "#;
    let err =
        compile_to_wat(transitive).expect_err("transitive effectful call in ^total must fail");
    assert_eq!(err.stage, "effects");
    assert!(err.message.contains("^total"), "msg: {}", err.message);
}

#[test]
fn array_init_tracks_known_lambda_effect_and_rejects_unknown_higher_order_param() {
    let ok_init = r#"
        (defn ^pure squares [^i64 n] -> (array i64)
          (array-init n (fn [^i64 i] (* i i))))
        (defn main [] (print-i64 (array-len (squares 4))))
    "#;
    compile_to_wat(ok_init).expect("pure lambda in array-init must succeed");

    let bad_init = r#"
        (defn ^pure noisy-squares [^i64 n] -> (array i64)
          (array-init n (fn [^i64 i] (println "hi") (* i i))))
        (defn main [] (print-i64 (array-len (noisy-squares 4))))
    "#;
    let err = compile_to_wat(bad_init).expect_err("effectful lambda in array-init must fail");
    assert_eq!(err.stage, "effects");
    assert!(err.message.contains("array-init"), "msg: {}", err.message);

    let bad_ho = r#"
        (defn ^pure apply1 [f ^i64 x] -> i64
          (f x))
        (defn main [] (print-i64 (apply1 (fn [x] (+ x 1)) 5)))
    "#;
    let err = compile_to_wat(bad_ho).expect_err("unknown closure parameter in ^pure must fail");
    assert_eq!(err.stage, "effects");
}

#[test]
fn letrec_mutual_effect_propagation_and_parse_errors() {
    let bad_letrec = r#"
        (defn main []
          (letrec [^pure even (fn [^i64 n] -> bool
                                (if (= n 0) true (odd (- n 1))))
                   odd (fn [^i64 n] -> bool
                         (println "odd")
                         (if (= n 0) false (even (- n 1))))]
            (if (even 2) (println "y") (println "n"))))
    "#;
    let err =
        compile_to_wat(bad_letrec).expect_err("mutually recursive letrec effect must propagate");
    assert_eq!(err.stage, "effects");
    assert!(err.message.contains("even"), "msg: {}", err.message);

    let dup_ann = r#"
        (defn ^pure ^total f [^i64 x] -> i64 x)
        (defn main [] (print-i64 (f 1)))
    "#;
    let err = compile_to_wat(dup_ann).expect_err("both ^pure and ^total must fail parse");
    assert_eq!(err.stage, "parse");
}

#[test]
fn recursive_total_defn_emits_termination_obligation() {
    let src = r#"
        (defn ^total fact [^i64 n] -> i64
          (if (<= n 1) 1 (* n (fact (- n 1)))))
        (defn main [] (print-i64 (fact 5)))
    "#;
    let report = verify_to_report(src, &VerifyOptions::default()).expect("verify report");
    assert!(
        report
            .obligations
            .iter()
            .any(|o| o.function == "fact" && o.kind == ObligationKind::Termination)
    );
}
