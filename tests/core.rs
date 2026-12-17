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

#[test]
fn rfc5_numeric_and_char_conversions() {
    let src = r#"
        (defn main []
          ;; Integer width & signedness conversions
          (assert (= (i32->i64 -1i32) -1))
          (assert (= (i32->i64 42i32) 42))
          (assert (= (i32->i64-u -1i32) 4294967295))
          (assert (= (i32->i64-u 255i32) 255))
          (assert (= (i64->i32 4294967296) 0i32))
          (assert (= (i64->i32 4294967295) -1i32))
          (assert (= (i64->i32 -5) -5i32))

          ;; Integer <-> float conversions
          (assert (= (i32->f32 -7i32) -7.0f32))
          (assert (= (i32->f64 123456i32) 123456.0))
          (assert (= (i64->f32 1024) 1024.0f32))
          (assert (= (i64->f64 -9007199254740991) -9007199254740991.0))

          ;; Float <-> float conversions
          (assert (= (f32->f64 1.5f32) 1.5))
          (assert (= (f64->f32 -3.25) -3.25f32))

          ;; Saturating float -> integer conversions
          (assert (= (f32->i32 3.9f32) 3i32))
          (assert (= (f32->i32 -3.9f32) -3i32))
          (assert (= (f32->i64 100.75f32) 100))
          (assert (= (f64->i32 -42.9) -42i32))
          (assert (= (f64->i64 9999999999.9) 9999999999))
          ;; NaN saturates to 0, +Inf/-Inf saturate to MAX/MIN without trapping
          (let [nan64 (/ 0.0 0.0)
                inf64 (/ 1.0 0.0)
                ninf64 (/ -1.0 0.0)
                nan32 (/ 0.0f32 0.0f32)
                inf32 (/ 1.0f32 0.0f32)
                ninf32 (/ -1.0f32 0.0f32)]
            (assert (= (f64->i32 nan64) 0i32))
            (assert (= (f64->i64 nan64) 0))
            (assert (= (f32->i32 nan32) 0i32))
            (assert (= (f32->i64 nan32) 0))
            (assert (= (f64->i32 inf64) 2147483647i32))
            (assert (= (f64->i32 ninf64) -2147483648i32))
            (assert (= (f64->i64 inf64) 9223372036854775807))
            (assert (= (f64->i64 ninf64) -9223372036854775808))
            (assert (= (f32->i32 inf32) 2147483647i32))
            (assert (= (f32->i32 ninf32) -2147483648i32))
            (assert (= (f32->i64 inf32) 9223372036854775807))
            (assert (= (f32->i64 ninf32) -9223372036854775808)))

          ;; Char <-> i32 conversions (ASCII + multibyte Unicode)
          (assert (= (char->i32 \A) 65i32))
          (assert (= (char->i32 \한) 54620i32))
          (assert (= (char->i32 \🚀) 128640i32))
          (assert (= (i32->char 65i32) \A))
          (assert (= (char->i32 (i32->char 0i32)) 0i32))
          (assert (= (char->i32 (i32->char 55295i32)) 55295i32))
          (assert (= (char->i32 (i32->char 57344i32)) 57344i32))
          (assert (= (char->i32 (i32->char 1114111i32)) 1114111i32))
          (assert (= (i32->char 128640i32) \🚀))
          (print-char (i32->char 65i32))
          (print-char (i32->char 128640i32)))
    "#;
    let wat = compile_to_wat(src).expect("compile RFC-5 conversions");
    assert!(wat.contains("i64.extend_i32_s"));
    assert!(wat.contains("i64.extend_i32_u"));
    assert!(wat.contains("i32.wrap_i64"));
    assert!(wat.contains("i32.trunc_sat_f32_s"));
    assert!(wat.contains("i64.trunc_sat_f32_s"));
    assert!(wat.contains("i32.trunc_sat_f64_s"));
    assert!(wat.contains("i64.trunc_sat_f64_s"));
    assert!(wat.contains("call $i32_to_char"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "A🚀");
    }
}

#[test]
fn rfc5_i32_to_char_traps_on_invalid_unicode_scalars() {
    for bad in ["-1i32", "55296i32", "57343i32", "1114112i32"] {
        let src = format!(
            r#"
            (defn main []
              (let [_ (i32->char {bad})] nil))
            "#
        );
        let wat = compile_to_wat(&src).expect("compile invalid i32->char");
        if let Some(out) = run_wat_output_if_wasmtime(&wat) {
            assert!(
                !out.status.success(),
                "expected i32->char {bad} to trap in wasmtime"
            );
        }
    }
}

#[test]
fn rfc5_wasm_math_operations() {
    let src = r#"
        (defn main []
          ;; Float-only ops on f64
          (assert (= (sqrt 9.0) 3.0))
          (assert (= (floor 2.7) 2.0))
          (assert (= (floor -2.3) -3.0))
          (assert (= (ceil 2.3) 3.0))
          (assert (= (ceil -2.7) -2.0))
          (assert (= (trunc 2.9) 2.0))
          (assert (= (trunc -2.9) -2.0))
          (assert (= (nearest 2.5) 2.0))
          (assert (= (nearest 3.5) 4.0))

          ;; Float-only ops on f32
          (assert (= (sqrt 16.0f32) 4.0f32))
          (assert (= (floor -1.2f32) -2.0f32))
          (assert (= (ceil 1.2f32) 2.0f32))
          (assert (= (trunc -3.8f32) -3.0f32))
          (assert (= (nearest 2.5f32) 2.0f32))

          ;; Num ops (abs, min, max) across all 4 numeric types
          (assert (= (abs -42i32) 42i32))
          (assert (= (abs 42i32) 42i32))
          (assert (= (abs -9999999999) 9999999999))
          (assert (= (abs 0) 0))
          (assert (= (abs -3.5f32) 3.5f32))
          (assert (= (abs -7.25) 7.25))

          (assert (= (min -5i32 3i32) -5i32))
          (assert (= (max -5i32 3i32) 3i32))
          (assert (= (min 100 -200) -200))
          (assert (= (max 100 -200) 100))
          (assert (= (min 1.5f32 -2.5f32) -2.5f32))
          (assert (= (max 1.5f32 -2.5f32) 1.5f32))
          (assert (= (min 10.25 10.5) 10.25))
          (assert (= (max 10.25 10.5) 10.5))

          (print-char \M))
    "#;
    let wat = compile_to_wat(src).expect("compile RFC-5 math");
    assert!(wat.contains("f64.sqrt"));
    assert!(wat.contains("f32.sqrt"));
    assert!(wat.contains("f64.floor"));
    assert!(wat.contains("f64.ceil"));
    assert!(wat.contains("f64.trunc"));
    assert!(wat.contains("f64.nearest"));
    assert!(wat.contains("f64.abs"));
    assert!(wat.contains("f32.min"));
    assert!(wat.contains("f64.max"));
    assert!(wat.contains("call $i32_abs"));
    assert!(wat.contains("call $i64_abs"));
    assert!(wat.contains("call $i32_min"));
    assert!(wat.contains("call $i64_max"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "M");
    }
}

#[test]
fn rfc5_bitwise_and_bit_counting_operations() {
    let src = r#"
        (defn main []
          ;; i64 bitwise ops
          (assert (= (bit-and 240 15) 0))
          (assert (= (bit-and 255 42) 42))
          (assert (= (bit-or 240 15) 255))
          (assert (= (bit-xor 255 170) 85))
          (assert (= (bit-not 0) -1))
          (assert (= (bit-not -1) 0))
          (assert (= (bit-not 42) -43))
          (assert (= (shl 1 10) 1024))
          (assert (= (shr-u -1 60) 15))
          (assert (= (shr-s -1 60) -1))
          (assert (= (shr-s -16 2) -4))
          (assert (= (rotr (rotl 305419896 17) 17) 305419896))
          (assert (= (rotl 1 63) -9223372036854775808))
          (assert (= (rotr 1 1) -9223372036854775808))
          (assert (= (clz 0) 64))
          (assert (= (clz 1) 63))
          (assert (= (clz -1) 0))
          (assert (= (ctz 0) 64))
          (assert (= (ctz 8) 3))
          (assert (= (popcnt 0) 0))
          (assert (= (popcnt 255) 8))
          (assert (= (popcnt -1) 64))

          ;; i32 bitwise ops
          (assert (= (bit-and 255i32 15i32) 15i32))
          (assert (= (bit-or 240i32 15i32) 255i32))
          (assert (= (bit-xor 15i32 10i32) 5i32))
          (assert (= (bit-not 0i32) -1i32))
          (assert (= (shl 1i32 8i32) 256i32))
          (assert (= (shr-u -1i32 28i32) 15i32))
          (assert (= (shr-s -16i32 2i32) -4i32))
          (assert (= (rotr (rotl 305419896i32 13i32) 13i32) 305419896i32))
          (assert (= (clz 0i32) 32i32))
          (assert (= (clz 1i32) 31i32))
          (assert (= (ctz 16i32) 4i32))
          (assert (= (popcnt -1i32) 32i32))

          (print-char \B))
    "#;
    let wat = compile_to_wat(src).expect("compile RFC-5 bitwise");
    assert!(wat.contains("i64.and"));
    assert!(wat.contains("i64.or"));
    assert!(wat.contains("i64.xor"));
    assert!(wat.contains("i64.shl"));
    assert!(wat.contains("i64.shr_u"));
    assert!(wat.contains("i64.shr_s"));
    assert!(wat.contains("i64.rotl"));
    assert!(wat.contains("i64.rotr"));
    assert!(wat.contains("i64.clz"));
    assert!(wat.contains("i64.ctz"));
    assert!(wat.contains("i64.popcnt"));
    assert!(wat.contains("i32.and"));
    assert!(wat.contains("i32.rotl"));
    assert!(wat.contains("i32.popcnt"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "B");
    }
}

#[test]
fn rfc5_first_class_wrappers_and_tail_calls() {
    let src = r#"
        (defn apply1 [f x] (f x))
        (defn apply2 [f a b] (f a b))

        ;; Tail-call through runtime shims (abs, min, i32->char)
        (defn tail-abs [^i64 x] -> i64 (abs x))
        (defn tail-min [^i64 a ^i64 b] -> i64 (min a b))
        (defn tail-to-char [^i32 c] -> char (i32->char c))

        (defn main []
          (assert (= (apply1 sqrt 25.0) 5.0))
          (assert (= (apply1 i32->i64-u -1i32) 4294967295))
          (assert (= (apply1 popcnt 255) 8))
          (assert (= (apply2 bit-xor 255 15) 240))
          (assert (= (apply2 max 10 25) 25))
          (assert (= (tail-abs -99) 99))
          (assert (= (tail-min 7 3) 3))
          (print-char (tail-to-char 75i32)))
    "#;
    let wat = compile_to_wat(src).expect("compile RFC-5 first-class and tail calls");
    assert!(wat.contains("return_call $i64_abs"));
    assert!(wat.contains("return_call $i64_min"));
    assert!(wat.contains("return_call $i32_to_char"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "K");
    }
}

#[test]
fn unreachable_builtin_traps_and_validates() {
    // 1. Traps in wasmtime when executed (tail, non-tail, and first-class)
    for src in [
        "(defn main [] -> unit (unreachable))",
        "(defn main [] (as unit (unreachable)))",
        "(defn main [] (let [x (as i64 (unreachable))] (print-i64 x)))",
        "(defn main [] (let [f (as (fn [] i64) unreachable)] (print-i64 (f))))",
    ] {
        let wat = compile_to_wat(src).unwrap_or_else(|e| panic!("src `{src}` failed: {e}"));
        assert!(wat.contains("unreachable"), "src: {src}");
        if let Some(out) = run_wat_output_if_wasmtime(&wat) {
            assert!(!out.status.success(), "expected trap for `{src}`");
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                stderr.contains("unreachable"),
                "expected unreachable trap for `{src}`, got:\n{stderr}"
            );
        }
    }

    // 2. Validates cleanly when unreached across primitives, GC refs, closures, unit,
    //    tail/non-tail positions, first-class wrappers, and local shadowing
    let src = r#"
        (deftype Tag [a]
          (OkTag a)
          (BadTag))

        (defn unwrap-i64 [t] -> i64
          (match t
            [(OkTag x) x]
            [(BadTag) (unreachable)]))

        (defn unwrap-str [t] -> str
          (match t
            [(OkTag s) s]
            [(BadTag) (unreachable)]))

        (defn unwrap-arr [t] -> (array i64)
          (match t
            [(OkTag a) a]
            [(BadTag) (unreachable)]))

        (defn unwrap-fn [t] -> (fn [i64] i64)
          (match t
            [(OkTag f) f]
            [(BadTag) (unreachable)]))

        (defn unwrap-unit [t] -> unit
          (match t
            [(OkTag _) nil]
            [(BadTag) (unreachable)]))

        (defn or-call [keep val fallback]
          (if keep val (fallback)))

        (defn main []
          (let [n (unwrap-i64 (OkTag 42))
                s (unwrap-str (OkTag "ok"))
                a (unwrap-arr (OkTag (array 10 20)))
                f (unwrap-fn (OkTag (fn [^i64 x] (+ x 1))))
                _ (unwrap-unit (OkTag 1))
                ;; Non-tail position
                non-tail (do (if false (as i64 (unreachable)) 0) 7)
                ;; First-class wrappers
                fc1 (or-call true 99 unreachable)
                fc2 (or-call true "hi" unreachable)
                _ (or-call true nil unreachable)
                ;; Local shadowing is allowed
                unreachable (fn [] 123)]
            (assert (= n 42))
            (assert (= s "ok"))
            (assert (= (array-get a 1) 20))
            (assert (= (f 5) 6))
            (assert (= non-tail 7))
            (assert (= fc1 99))
            (assert (= fc2 "hi"))
            (assert (= (unreachable) 123))
            (println "UNREACHABLE_OK")))
    "#;
    let wat = compile_to_wat(src).expect("compile unreachable validation");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "UNREACHABLE_OK\n");
    }
}
