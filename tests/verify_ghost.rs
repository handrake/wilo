mod common;

use common::run_wat_if_wasmtime;
use wilo::{compile_to_wat, expand_to_source};

#[test]
fn defspec_ghost_params_fields_and_let_ghost_erase_byte_for_byte() {
    let plain = r#"
        (defrecord Counter [^i64 count])

        (deftype Tagged
          (Tag i64))

        (defn sum-loop [^(array i64) xs ^i64 i ^i64 acc] -> i64
          (if (= i (array-len xs))
            acc
            (sum-loop xs (+ i 1) (+ acc (array-get xs i)))))

        (defn main []
          (let [xs (array 10 20 30)
                c (Counter 7)
                t (Tag 5)
                tv (match t [(Tag v) v])]
            (print-i64 (+ (sum-loop xs 0 0) (+ (get c count) tv)))
            (println "")))
    "#;

    let ghosted = r#"
        (defrecord Counter
          [^(ghost int) total-ops
           ^i64 count])

        (deftype Tagged
          (Tag ^(ghost int) i64))

        (defspec sum-prefix [^(array i64) xs ^i64 n] -> int
          (if (<= n 0)
            0
            (+ (sum-prefix xs (- n 1)) (i64->int (array-get xs (- n 1))))))

        (defn ^total sum-loop [^(array i64) xs ^i64 i ^i64 acc ^(ghost int) math-acc] -> i64
          (requires
            (<= 0 i)
            (<= i (array-len xs))
            (= math-acc (sum-prefix xs i)))
          (if (= i (array-len xs))
            acc
            (let-ghost [next-math (+ math-acc (i64->int (array-get xs i)))]
              (ghost (+ next-math 0))
              (sum-loop xs (+ i 1) (+ acc (array-get xs i)) (ghost next-math)))))

        (defn main []
          (let [xs (array 10 20 30)
                c (Counter (ghost 1) 7)
                t (Tag (ghost 99) 5)
                tv (match t [(Tag _ v) v])]
            (let-ghost []
              (ghost (sum-prefix xs 3))
              (print-i64 (+ (sum-loop xs 0 0 (ghost 0)) (+ (get c count) tv)))
              (println ""))))
    "#;

    let wat_plain = compile_to_wat(plain).expect("plain compile");
    let wat_ghost = compile_to_wat(ghosted).expect("ghosted compile");
    assert_eq!(wat_plain, wat_ghost);
    assert!(wat_ghost.contains("return_call"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat_ghost) {
        assert_eq!(stdout, "72\n");
    }
}

#[test]
fn deep_tail_recursion_wrapped_in_let_ghost_runs_without_stack_overflow() {
    let src = r#"
        (defn ^total sum-to [^i64 n ^i64 acc ^(ghost int) g] -> i64
          (if (= n 0)
            acc
            (let-ghost [next-g (+ g (i64->int n))]
              (sum-to (- n 1) (+ acc 1) (ghost next-g)))))

        (defn main []
          (print-i64 (sum-to 200000 0 (ghost 0)))
          (println ""))
    "#;
    let wat = compile_to_wat(src).expect("compile tail-rec let-ghost");
    assert!(wat.contains("return_call"));
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "200000\n");
    }
}

#[test]
fn non_interference_rejects_spec_and_ghost_leaks_to_runtime() {
    let cases = [
        // Calling defspec from runtime
        (
            "(defspec sq [^i64 x] -> i64 (* x x)) (defn main [] (print-i64 (sq 3)))",
            "spec",
        ),
        // Effectful call inside defspec
        (
            "(defspec bad [^i64 x] -> i64 (println \"no\") x) (defn main [] nil)",
            "effects",
        ),
        // Reading let-ghost variable in runtime expression
        ("(defn main [] (let-ghost [g 10] (print-i64 g)))", "spec"),
        // Using ^(ghost T) parameter in runtime return / if
        (
            "(defn f [^i64 x ^(ghost i64) g] -> i64 (if (> g 0) x 0)) (defn main [] (print-i64 (f 1 (ghost 2))))",
            "spec",
        ),
        // Reading ghost record field in runtime code
        (
            "(defrecord R [^i64 a ^(ghost i64) g]) (defn main [] (let [r (R 1 (ghost 2))] (print-i64 (get r g))))",
            "spec",
        ),
        // Using match binder from ghost variant field in runtime code
        (
            "(deftype T (C ^(ghost i64) i64)) (defn main [] (let [t (C (ghost 5) 1)] (match t [(C g _) (print-i64 g)])))",
            "spec",
        ),
        // Using `(ghost ...)` as a runtime value
        ("(defn main [] (print-i64 (+ 1 (ghost 2))))", "spec"),
        // Passing defn with ghost param as first-class runtime callback
        (
            "(defn f [^i64 x ^(ghost i64) g] -> i64 x) (defn main [] (let [cb f] nil))",
            "spec",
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
fn macro_hygiene_handles_let_ghost_and_round_trips() {
    let src = r#"
        (defmacro with-witness [expr]
          (let-ghost [g 100]
            (ghost (+ g 1))
            expr))

        (defn main []
          (let [g 42]
            (print-i64 (with-witness g))
            (println "")))
    "#;
    let expanded = expand_to_source(src).expect("expand let-ghost macro");
    let wat = compile_to_wat(&expanded).expect("compile expanded let-ghost macro");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "42\n");
    }
}
