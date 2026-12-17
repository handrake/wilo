use wilo::{compile_to_wat, expand_to_source};

#[test]
fn rejects_int_float_mismatch() {
    let src = r#"
        (defn main []
          (let [x (+ 1 1.5)] nil))
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("incompatible constraints"));
}

#[test]
fn rejects_rem_on_float() {
    let src = r#"
        (defn main []
          (let [x (% 1.5 2.0)] nil))
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "type");
}

#[test]
fn rejects_ord_on_bool() {
    let src = r#"
        (defn main []
          (let [x (< true false)] nil))
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "type");
}

#[test]
fn rejects_infinite_type_occurs_check() {
    let src = r#"
        (defn bad [x] (x x))
        (defn main [] nil)
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("infinite type"));
}

#[test]
fn rejects_i32_overflow_literal() {
    let src = r#"
        (defn main []
          (let [x (as i32 999999999999)] nil))
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "lower");
    assert!(err.message.contains("out of range for `i32`"));
}

#[test]
fn rejects_ambiguous_type_variable() {
    let src = r#"
        (defn main []
          (let [f (fn [x] x)] nil))
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "lower");
    assert!(err.message.contains("ambiguous type variable"));
}

#[test]
fn rejects_wrong_main_signature() {
    let src = r#"
        (defn main [x] (+ x 1))
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("`main` must have type"));
}

#[test]
fn rejects_non_exhaustive_adt_match() {
    let src = r#"
        (deftype Option [a]
          (None)
          (Some a))

        (defn main []
          (match (Some 1)
            [(Some _) nil]))
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("non-exhaustive"));
    assert!(err.message.contains("(None)"));
}

#[test]
fn rejects_non_exhaustive_nested_bool_match() {
    let src = r#"
        (deftype Option [a]
          (None)
          (Some a))

        (defn main []
          (match (Some true)
            [(Some true) nil]
            [(None) nil]))
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("non-exhaustive"));
    assert!(err.message.contains("(Some false)"));
}

#[test]
fn rejects_non_exhaustive_int_match() {
    let src = r#"
        (defn main []
          (match 1
            [0 nil]
            [1 nil]))
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("non-exhaustive"));
}

#[test]
fn rejects_duplicate_pattern_binding() {
    let src = r#"
        (defn main []
          (match (tuple 1 2)
            [(tuple x x) nil]))
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("duplicate pattern binding"));
}

#[test]
fn rejects_tuple_index_out_of_bounds() {
    let src = r#"
        (defn main []
          (let [x (get (tuple 1 2) 2)] nil))
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("out of bounds"));
}

#[test]
fn rejects_unknown_record_field() {
    let src = r#"
        (defrecord Point [^i64 x ^i64 y])
        (defn main []
          (let [z (get (Point 1 2) z)] nil))
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("has no field `z`"));
}

#[test]
fn rejects_wrong_type_arg_arity() {
    let src = r#"
        (deftype Option [a] (None) (Some a))
        (defn f [^(Option i64 bool) x] nil)
        (defn main [] nil)
    "#;
    let err = compile_to_wat(src).unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("expects 1 type argument"));
}

#[test]
fn rejects_invalid_bench_builtin_types_and_redefinition() {
    let err = compile_to_wat("(defn main [] (assert 1))").unwrap_err();
    assert_eq!(err.stage, "type");

    let err = compile_to_wat("(defn main [] (let [t (clock-ns 1)] nil))").unwrap_err();
    assert_eq!(err.stage, "type");

    let err = compile_to_wat("(defn main [] (print-i64 1.5))").unwrap_err();
    assert_eq!(err.stage, "type");

    let err = compile_to_wat("(defn clock-ns [] 0) (defn main [] nil)").unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("cannot redefine built-in"));

    let err = compile_to_wat("(defn assert [x] nil) (defn main [] nil)").unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("cannot redefine built-in"));

    let err = compile_to_wat("(defn print-i64 [x] nil) (defn main [] nil)").unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("cannot redefine built-in"));
}

#[test]
fn rejects_rfc3_type_and_lowering_errors() {
    // Duplicate binding in letrec
    let err =
        compile_to_wat("(defn main [] (letrec [f (fn [x] x) f (fn [x] x)] nil))").unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("duplicate binding `f`"));

    // str does not satisfy Num
    let err = compile_to_wat(r#"(defn main [] (let [_ (+ "a" "b")] nil))"#).unwrap_err();
    assert_eq!(err.stage, "type");

    // Non-exhaustive match on str
    let err = compile_to_wat(r#"(defn main [] (match "a" ["a" nil]))"#).unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("non-exhaustive"));

    // Heterogeneous array literal
    let err = compile_to_wat(r#"(defn main [] (let [_ (array 1 "x")] nil))"#).unwrap_err();
    assert_eq!(err.stage, "type");

    // Eq/Ord rejected on arrays
    let err = compile_to_wat("(defn main [] (let [_ (= (array 1) (array 1))] nil))").unwrap_err();
    assert_eq!(err.stage, "type");

    // Unconstrained empty array rejected at lowering
    let err = compile_to_wat("(defn main [] (let [_ (array)] nil))").unwrap_err();
    assert_eq!(err.stage, "lower");
    assert!(err.message.contains("ambiguous type variable"));

    // Cannot redefine built-in types `str` or `array`
    let err = compile_to_wat("(defrecord str [^i64 x]) (defn main [] nil)").unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("cannot redefine built-in type"));

    let err = compile_to_wat("(deftype array (A)) (defn main [] nil)").unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("cannot redefine built-in type"));

    // Cannot redefine new built-ins
    let err = compile_to_wat("(defn str-len [x] x) (defn main [] nil)").unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("cannot redefine built-in"));

    let err = compile_to_wat("(defn array-get [a i] i) (defn main [] nil)").unwrap_err();
    assert_eq!(err.stage, "type");
    assert!(err.message.contains("cannot redefine built-in"));
}

#[test]
fn rejects_rfc5_invalid_types_and_redefinition() {
    // Float-only math rejected on integers
    let err = compile_to_wat("(defn main [] (let [_ (sqrt 4)] nil))").unwrap_err();
    assert_eq!(err.stage, "type");

    let err = compile_to_wat("(defn main [] (let [_ (floor 4i32)] nil))").unwrap_err();
    assert_eq!(err.stage, "type");

    // Integer-only bitwise ops rejected on floats
    let err = compile_to_wat("(defn main [] (let [_ (bit-and 1.0 2.0)] nil))").unwrap_err();
    assert_eq!(err.stage, "type");

    let err = compile_to_wat("(defn main [] (let [_ (popcnt 1.5)] nil))").unwrap_err();
    assert_eq!(err.stage, "type");

    // Concrete conversion rejects wrong input width
    let err = compile_to_wat("(defn main [] (let [_ (i64->f64 1i32)] nil))").unwrap_err();
    assert_eq!(err.stage, "type");

    let err = compile_to_wat("(defn main [] (let [_ (i32->char 65i64)] nil))").unwrap_err();
    assert_eq!(err.stage, "type");

    // Num ops reject non-numeric types
    let err = compile_to_wat("(defn main [] (let [_ (abs true)] nil))").unwrap_err();
    assert_eq!(err.stage, "type");

    // Cannot redefine RFC-5 built-ins via defn or defmacro
    for name in ["sqrt", "bit-and", "i64->f64", "i32->char", "popcnt"] {
        let src = format!("(defn {name} [x] x) (defn main [] nil)");
        let err = compile_to_wat(&src).unwrap_err();
        assert_eq!(err.stage, "type");
        assert!(err.message.contains("cannot redefine built-in"));

        let macro_src = format!("(defmacro {name} [x] x) (defn main [] nil)");
        let err = compile_to_wat(&macro_src).unwrap_err();
        assert_eq!(err.stage, "macro");
        assert!(
            err.message.contains("collides with built-in"),
            "unexpected error for {name}: {}",
            err.message
        );
    }
}

#[test]
fn rejects_overflowing_float_literals_and_patterns() {
    // Non-finite f64 overflow is rejected at lex time for both compile and expand
    let repro = r#"
        (defn main []
          (let [inf.0 0.0
                x 1e309]
            (if (> x 1.0)
              (println "large")
              (println "small"))))
    "#;
    let err = compile_to_wat(repro).unwrap_err();
    assert_eq!(err.stage, "lex");
    assert!(err.message.contains("out of range"));

    let err = expand_to_source(repro).unwrap_err();
    assert_eq!(err.stage, "lex");
    assert!(err.message.contains("out of range"));

    // f32 overflow (finite as f64, non-finite as f32) is rejected at lowering
    for (src, expected_val) in [
        ("(defn main [] (let [x 1e40f32] nil))", "`1e40`"),
        ("(defn main [] (let [x -1e40f32] nil))", "`-1e40`"),
        ("(defn main [] (let [x (as f32 1e40)] nil))", "`1e40`"),
        (
            "(defn main [] (let [x 3.4028236e38f32] nil))",
            "`3.4028236e38`",
        ),
        (
            "(defn main [] (let [x -3.4028236e38f32] nil))",
            "`-3.4028236e38`",
        ),
        ("(defn main [] (let [x 1e308f32] nil))", "`1e308`"),
        (
            "(defn main [] (match 1.0f32 [1e40f32 nil] [_ nil]))",
            "`1e40`",
        ),
        ("(defn main [] (match 1.0f32 [1e40 nil] [_ nil]))", "`1e40`"),
    ] {
        let err = compile_to_wat(src).unwrap_err();
        assert_eq!(err.stage, "lower", "src: {src}");
        assert!(
            err.message.contains("out of range for `f32`") && err.message.contains(expected_val),
            "src: {src}, expected {expected_val}, got: {}",
            err.message
        );
    }

    // f32 finite boundary literals and patterns remain accepted
    for src in [
        "(defn main [] (let [x 3.4028235e38f32 y -3.4028235e38f32] nil))",
        "(defn main [] (let [x 3.4028234663852886e38f32] nil))",
        "(defn main [] (match 1.0f32 [3.4028235e38 nil] [_ nil]))",
    ] {
        compile_to_wat(src).unwrap_or_else(|err| panic!("src: {src}, unexpected error: {err}"));
    }
}

#[test]
fn rejects_unreachable_redefinition_and_ambiguous_type() {
    for src in [
        "(defn unreachable [] nil) (defn main [] nil)",
        "(defmacro unreachable [] nil) (defn main [] nil)",
        "(defrecord unreachable [^i64 x]) (defn main [] nil)",
        "(deftype Bad (unreachable)) (defn main [] nil)",
    ] {
        assert!(
            compile_to_wat(src).is_err(),
            "expected redefinition error for `{src}`"
        );
    }

    for src in [
        "(defn main [] (let [x (unreachable)] nil))",
        "(defn main [] (do (unreachable) nil))",
    ] {
        let err = compile_to_wat(src).unwrap_err();
        assert!(
            err.message.contains("ambiguous type variable"),
            "src `{src}`, expected ambiguous type variable, got: {err}"
        );
    }
}
