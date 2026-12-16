mod common;

use common::{run_wat_if_wasmtime, run_wat_output_if_wasmtime};
use wilo::{compile_sources_to_wat, compile_to_wat};

#[test]
fn rfc1_end_to_end_example() {
    let src = include_str!("../examples/hello.wilo");
    let wat = compile_to_wat(src).expect("compile RFC-1 example");

    // Verify WasmGC closure rec group & subtype emission
    assert!(wat.contains("(rec\n    (type $clo_0 (sub (struct (field $code (ref $fn_0)))))"));
    assert!(wat.contains(
        "(type $clo_sub_0 (sub final $clo_0 (struct (field $code (ref $fn_0)) (field $cap0 i64))))"
    ));
    assert!(wat.contains("(elem declare func"));
    // Verify tail calls in print-stars and apply-twice
    assert!(wat.contains("return_call $f"));
    assert!(wat.contains("return_call_ref $fn_0"));
    // Verify WASI entrypoint and exported scratch memory
    assert!(wat.contains("(memory (export \"memory\") 1)"));
    assert!(wat.contains("(func (export \"_start\")"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "*****\n");
    }
}

#[test]
fn polymorphic_num_monomorphization_all_four_types() {
    let src = r#"
        (defn add [x y] (+ x y))

        (defn main []
          (let [a (add 1i32 2i32)
                b (add 10 20)
                c (add 1.5f32 2.5f32)
                d (add 3.25 4.75)]
            (if (and (= a 3i32)
                     (= b 30)
                     (= c 4.0f32)
                     (= d 8.0))
              (print-char \Y)
              (print-char \N))))
    "#;
    let wat = compile_to_wat(src).expect("compile");
    assert!(wat.contains("add__i32"));
    assert!(wat.contains("add__i64"));
    assert!(wat.contains("add__f32"));
    assert!(wat.contains("add__f64"));
    assert!(wat.contains("i32.add"));
    assert!(wat.contains("i64.add"));
    assert!(wat.contains("f32.add"));
    assert!(wat.contains("f64.add"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "Y");
    }
}

#[test]
fn polymorphic_mutual_recursion() {
    let src = r#"
        (defn even? [n]
          (if (= n 0) true (odd? (- n 1))))

        (defn odd? [n]
          (if (= n 0) false (even? (- n 1))))

        (defn main []
          (if (and (even? 10i32) (odd? 11i64))
            (print-char \O)
            (print-char \X)))
    "#;
    let wat = compile_to_wat(src).expect("compile mutual recursion");
    assert!(wat.contains("even_q__i32"));
    assert!(wat.contains("odd_q__i32"));
    assert!(wat.contains("even_q__i64"));
    assert!(wat.contains("odd_q__i64"));
    assert!(wat.contains("return_call"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "O");
    }
}

#[test]
fn nested_closures_and_first_class_defn_and_builtin() {
    let src = r#"
        (defn inc [x] (+ x 1))
        (defn double [x] (* x 2))

        (defn compose [f g]
          (fn [x] (f (g x))))

        (defn apply-op [op a b]
          (op a b))

        (defn make-adder3 [a]
          (fn [b]
            (fn [c]
              (+ a (+ b c)))))

        (defn main []
          (let [f (compose inc double)
                r1 (f 10)
                r2 (apply-op + 4 5)
                r3 (((make-adder3 100) 20) 3)]
            (if (and (= r1 21) (= r2 9) (= r3 123))
              (print-char \!)
              (print-char \?))))
    "#;
    let wat = compile_to_wat(src).expect("compile nested closures");
    assert!(wat.contains("wrap_inc"));
    assert!(wat.contains("wrap_double"));
    assert!(wat.contains("wrap_builtin_add"));
    assert!(wat.contains("ref.cast (ref $clo_sub_"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "!");
    }
}

#[test]
fn zero_sized_unit_elision() {
    let src = r#"
        (defn id [x] x)

        (defn run-twice [f u]
          (f u)
          (f u))

        (defn main []
          (let [u (id nil)
                n (id 42)
                cb (fn [x]
                     (if (= x u)
                       (print-char \U)
                       nil))]
            (if (= n 42)
              (run-twice cb nil)
              nil)))
    "#;
    let wat = compile_to_wat(src).expect("compile elided unit");
    // `id__unit` must have 0 params and 0 results
    assert!(wat.contains("id__unit\n"));
    assert!(!wat.contains("id__unit (param"));
    assert!(!wat.contains("id__unit (result"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "UU");
    }
}

#[test]
fn annotations_ascription_unary_neg_and_char_ord() {
    let src = r#"
        (defn sub-neg [^i32 x ^i32 y] -> i32
          (+ (- x) y))

        (defn main []
          (let [^i32 v (sub-neg (as i32 5) 12i32)
                ok (and (= v 7i32)
                        (< \a \z)
                        (not (= \a \b))
                        (or false (= (% 10 3) 1)))]
            (if ok
              (print-char \K)
              (print-char \F))))
    "#;
    let wat = compile_to_wat(src).expect("compile annotations & unary neg");
    assert!(wat.contains("i32.lt_u"));
    assert!(wat.contains("i64.rem_s"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "K");
    }
}

#[test]
fn tail_call_deep_recursion() {
    let src = r#"
        (defn count-down [n acc]
          (if (= n 0)
            acc
            (count-down (- n 1) (+ acc 1))))

        (defn main []
          (if (= (count-down 1000000 0) 1000000)
            (print-char \T)
            (print-char \F)))
    "#;
    let wat = compile_to_wat(src).expect("compile tail recursion");
    assert!(wat.contains("return_call $f"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "T");
    }
}

#[test]
fn print_i64_edge_cases() {
    let src = r#"
        (defn main []
          (print-i64 0)
          (print-char \space)
          (print-i64 42)
          (print-char \space)
          (print-i64 -7)
          (print-char \space)
          (print-i64 9223372036854775807)
          (print-char \space)
          (print-i64 -9223372036854775808)
          (print-char \newline))
    "#;
    let wat = compile_to_wat(src).expect("compile print-i64");
    assert!(wat.contains("call $print_i64"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "0 42 -7 9223372036854775807 -9223372036854775808\n");
    }
}

#[test]
fn clock_ns_monotonic_and_assert_pass() {
    let src = r#"
        (defn spin [n acc]
          (if (= n 0)
            acc
            (spin (- n 1) (+ acc n))))

        (defn main []
          (let [t0 (clock-ns)
                s (spin 10000 0)
                t1 (clock-ns)
                dt (- t1 t0)]
            (assert (= s 50005000))
            (assert (>= t0 0))
            (assert (>= dt 0))
            (print-i64 s)
            (print-char \newline)))
    "#;
    let wat = compile_to_wat(src).expect("compile clock-ns & assert");
    assert!(wat.contains("(import \"wasi_snapshot_preview1\" \"clock_time_get\""));
    assert!(wat.contains("call $clock_ns"));
    assert!(wat.contains("unreachable"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "50005000\n");
    }
}

#[test]
fn assert_false_traps_in_wasmtime() {
    let src = r#"
        (defn main []
          (assert (= 1 2))
          (print-char \X))
    "#;
    let wat = compile_to_wat(src).expect("compile failing assert");
    if let Some(out) = run_wat_output_if_wasmtime(&wat) {
        assert!(
            !out.status.success(),
            "expected `(assert (= 1 2))` to trap, but it succeeded"
        );
        assert!(
            out.stdout.is_empty(),
            "expected no stdout after trap, got {:?}",
            String::from_utf8_lossy(&out.stdout)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("unreachable"),
            "expected unreachable trap in stderr, got:\n{stderr}"
        );
    }
}

#[test]
fn bench_builtins_first_class_and_tail_calls() {
    let src = r#"
        (defn read-clock []
          (clock-ns))

        (defn emit-num [n]
          (print-i64 n))

        (defn check-eq [a b]
          (assert (= a b)))

        (defn apply0 [f] (f))
        (defn apply1 [f x] (f x))

        (defn main []
          (let [t0 (apply0 clock-ns)
                t1 (read-clock)]
            (apply1 assert (>= t1 t0))
            (check-eq 7 7)
            (apply1 print-i64 123)
            (print-char \space)
            (emit-num 456)))
    "#;
    let wat = compile_to_wat(src).expect("compile first-class & tail-call bench builtins");
    assert!(wat.contains("wrap_builtin_clock_ns"));
    assert!(wat.contains("wrap_builtin_assert"));
    assert!(wat.contains("wrap_builtin_print_i64"));
    assert!(wat.contains("return_call $clock_ns"));
    assert!(wat.contains("return_call $print_i64"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "123 456");
    }
}

#[test]
fn multi_file_compilation_and_error_attribution() {
    let support = r#"
        ;; shared benchmark helper (no trailing newline on purpose)
        (defn run-checked [work expected]
          (let [t0 (clock-ns)
                res (work)
                t1 (clock-ns)]
            (assert (= res expected))
            (assert (>= t1 t0))
            (print-i64 res)))"#;

    let bench = r#"
        (defn fib [n]
          (if (< n 2)
            n
            (+ (fib (- n 1)) (fib (- n 2)))))

        (defn main []
          (run-checked (fn [] (fib 10)) 55)
          (print-char \newline))
    "#;

    let wat = compile_sources_to_wat(&[("bench_support.wilo", support), ("fib.wilo", bench)])
        .expect("compile multi-file benchmark");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "55\n");
    }

    // Parse error in file 1 should attribute to file 1
    let bad_parse = compile_sources_to_wat(&[
        ("file1.wilo", "(defn broken [x"),
        ("file2.wilo", "(defn main [] nil)"),
    ])
    .unwrap_err();
    assert_eq!(bad_parse.filename, "file1.wilo");
    assert_eq!(bad_parse.error.stage, "parse");

    // Type error in file 2 should attribute to file 2 with local line numbers
    let bad_type = compile_sources_to_wat(&[
        ("file1.wilo", "(defn ok [x] (+ x 1))"),
        ("file2.wilo", "\n(defn main []\n  (assert 42))"),
    ])
    .unwrap_err();
    assert_eq!(bad_type.filename, "file2.wilo");
    assert_eq!(bad_type.error.stage, "type");
    assert!(bad_type.format().starts_with("file2.wilo:3:"));
}

#[test]
fn unit_elision_preserves_left_to_right_side_effect_order() {
    let src = r#"
        (defn take-two-units [^unit a ^unit b] nil)

        (defn main []
          (let [clo (fn [^unit a ^unit b] nil)]
            (take-two-units (print-char \1) (print-char \2))
            (clo (print-char \3) (print-char \4))
            (let [_ (= (print-char \5) (print-char \6))
                  _ (tuple (print-char \7) (print-char \8))
                  _ (get (do (print-char \9) (tuple nil 42)) 0)]
              nil)))
    "#;
    let wat = compile_to_wat(src).expect("compile unit side-effect ordering");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "123456789");
    }
}

#[test]
fn unicode_and_special_char_type_and_func_names() {
    let src = r#"
        (defrecord 쌍 [^i64 x])

        (deftype 옵션? [a]
          (없음)
          (있음 a))

        (defn id [x] x)

        (defn 두배! [n] (* n 2))

        (defn main []
          (let [p (id (쌍 42))
                opt (id (있음 p))]
            (print-i64 (get p x))
            (print-char \newline)
            (match opt
              [(있음 inner) (print-i64 (두배! (get inner x)))]
              [(없음) (print-i64 0)])
            (print-char \newline)))
    "#;
    let wat = compile_to_wat(src).expect("compile unicode and special-char identifiers");
    assert!(
        wat.is_ascii(),
        "emitted WAT must only contain ASCII identifiers and instructions"
    );
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "42\n84\n");
    }
}

#[test]
fn print_char_encodes_utf8_1_to_4_bytes() {
    let src = r#"
        (defn main []
          (print-char \A)
          (print-char \é)
          (print-char \λ)
          (print-char \한)
          (print-char \글)
          (print-char \🚀)
          (print-char \newline))
    "#;
    let wat = compile_to_wat(src).expect("compile utf8 print-char");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        let expected = "Aéλ한글🚀\n";
        assert_eq!(stdout.as_bytes(), expected.as_bytes());
        assert_eq!(stdout, expected);
    }
}
