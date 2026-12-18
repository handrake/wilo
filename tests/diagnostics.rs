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

#[test]
fn rejects_rfc8_bytes_type_errors_and_redefinitions() {
    // bytes-builder does not implement Eq or Ord
    for op in ["=", "!=", "<", "<=", ">", ">="] {
        let src = format!(
            "(defn main [] (let [a (bytes-builder-new) b (bytes-builder-new) _ ({op} a b)] nil))"
        );
        let err = compile_to_wat(&src).unwrap_err();
        assert_eq!(err.stage, "type", "expected type error for `{op}`");
    }

    // Cannot mix bytes and str without explicit conversion
    for src in [
        r#"(defn main [] (let [_ (= (bytes-empty) "")] nil))"#,
        r#"(defn main [] (let [_ (< (bytes-empty) "a")] nil))"#,
        r#"(defn main [] (let [_ (str-len (bytes-empty))] nil))"#,
        r#"(defn main [] (let [_ (bytes-len "")] nil))"#,
        r#"(defn main [] (let [_ (bytes-concat (bytes-empty) "x")] nil))"#,
        r#"(defn main [] (let [_ (bytes-builder-push-bytes (bytes-builder-new) "x")] nil))"#,
        r#"(defn main [] (let [^bytes b "hi"] nil))"#,
        r#"(defn main [] (let [^str s (bytes-empty)] nil))"#,
    ] {
        let err = compile_to_wat(src).unwrap_err();
        assert_eq!(err.stage, "type", "expected type error for `{src}`");
    }

    // Cannot redefine built-in `bytes` / `bytes-builder` types
    for ty in ["bytes", "bytes-builder"] {
        let rec_src = format!("(defrecord {ty} [^i64 x]) (defn main [] nil)");
        let err = compile_to_wat(&rec_src).unwrap_err();
        assert_eq!(
            err.stage, "type",
            "expected type error for defrecord `{ty}`"
        );
        assert!(err.message.contains("cannot redefine built-in type"));

        let adt_src = format!("(deftype {ty} (Mk)) (defn main [] nil)");
        let err = compile_to_wat(&adt_src).unwrap_err();
        assert_eq!(err.stage, "type", "expected type error for deftype `{ty}`");
        assert!(err.message.contains("cannot redefine built-in type"));
    }

    // Cannot redefine any RFC-8 built-in via defn or defmacro
    let builtins = [
        "bytes-empty",
        "bytes-len",
        "bytes-get",
        "bytes-get-i32-le",
        "bytes-get-i32-be",
        "bytes-get-i64-le",
        "bytes-get-i64-be",
        "bytes-slice",
        "bytes-concat",
        "bytes-from-str",
        "bytes-valid-utf8?",
        "bytes-to-str",
        "bytes-builder-new",
        "bytes-builder-with-capacity",
        "bytes-builder-zeroed",
        "bytes-builder-len",
        "bytes-builder-get",
        "bytes-builder-set",
        "bytes-builder-set-i32-le",
        "bytes-builder-set-i32-be",
        "bytes-builder-set-i64-le",
        "bytes-builder-set-i64-be",
        "bytes-builder-push",
        "bytes-builder-push-bytes",
        "bytes-builder-push-i32-le",
        "bytes-builder-push-i32-be",
        "bytes-builder-push-i64-le",
        "bytes-builder-push-i64-be",
        "bytes-builder-freeze",
    ];
    for name in builtins {
        let defn_src = format!("(defn {name} [x] x) (defn main [] nil)");
        let err = compile_to_wat(&defn_src).unwrap_err();
        assert_eq!(err.stage, "type", "expected type error for defn `{name}`");
        assert!(
            err.message.contains("cannot redefine built-in"),
            "unexpected error for defn `{name}`: {}",
            err.message
        );

        let macro_src = format!("(defmacro {name} [x] x) (defn main [] nil)");
        let err = compile_to_wat(&macro_src).unwrap_err();
        assert_eq!(err.stage, "macro", "expected macro error for `{name}`");
        assert!(
            err.message.contains("collides with built-in"),
            "unexpected error for defmacro `{name}`: {}",
            err.message
        );
    }

    // Zero extra WAT when `bytes` and `bytes-builder` are unused
    let plain_wat = compile_to_wat(r#"(defn main [] (println "hi"))"#).expect("compile plain");
    assert!(!plain_wat.contains("$bytes"));
    assert!(!plain_wat.contains("$bytes_builder"));

    // Using only `bytes` emits `$bytes` without `$bytes_builder` or `$str`
    let bytes_only_wat =
        compile_to_wat("(defn main [] (print-i64 (bytes-len (bytes-empty))))").expect("compile");
    assert!(bytes_only_wat.contains("(type $bytes (array (mut i8)))"));
    assert!(!bytes_only_wat.contains("$bytes_builder"));
    assert!(!bytes_only_wat.contains("$str"));
    assert!(!bytes_only_wat.contains("$bytes_from_str"));
    assert!(!bytes_only_wat.contains("$bytes_to_str"));

    // Using only `bytes-builder` emits `$bytes` + `$bytes_builder` without `$str` or `$bytes_eq`
    let builder_only_wat =
        compile_to_wat("(defn main [] (print-i64 (bytes-builder-len (bytes-builder-new))))")
            .expect("compile");
    assert!(builder_only_wat.contains("(type $bytes (array (mut i8)))"));
    assert!(builder_only_wat.contains("(type $bytes_builder"));
    assert!(!builder_only_wat.contains("$str"));
    assert!(!builder_only_wat.contains("$bytes_eq"));
}

#[test]
fn rejects_rfc11_hash_and_array_errors_and_checks_lazy_wat() {
    // Rejects `hash` on floats, bytes-builder, and compound/function types
    let bad_hash = [
        "(defn main [] (let [_ (hash 1.0f32)] nil))",
        "(defn main [] (let [_ (hash 1.0)] nil))",
        "(defn main [] (let [_ (hash (bytes-builder-new))] nil))",
        "(defn main [] (let [_ (hash (tuple 1 2))] nil))",
        "(defn main [] (let [_ (hash (array 1 2))] nil))",
        "(defrecord Pt [^i64 x]) (defn main [] (let [_ (hash (Pt 1))] nil))",
        "(deftype Box (B i64)) (defn main [] (let [_ (hash (B 1))] nil))",
        "(defn main [] (let [_ (hash (fn [^i64 x] x))] nil))",
    ];
    for src in bad_hash {
        let err = compile_to_wat(src).unwrap_err();
        assert_eq!(err.stage, "type", "expected type error for `{src}`");
    }

    // Cannot redefine `hash`, `array-insert`, or `array-remove`
    for name in ["hash", "array-insert", "array-remove"] {
        let defn_src = format!("(defn {name} [x] x) (defn main [] nil)");
        let err = compile_to_wat(&defn_src).unwrap_err();
        assert_eq!(err.stage, "type", "expected type error for defn `{name}`");
        assert!(err.message.contains("cannot redefine built-in"));

        let macro_src = format!("(defmacro {name} [x] x) (defn main [] nil)");
        let err = compile_to_wat(&macro_src).unwrap_err();
        assert_eq!(err.stage, "macro", "expected macro error for `{name}`");
        assert!(err.message.contains("collides with built-in"));

        let rec_src = format!("(defrecord {name} [^i64 x]) (defn main [] nil)");
        let err = compile_to_wat(&rec_src).unwrap_err();
        assert_eq!(
            err.stage, "type",
            "expected type error for defrecord `{name}`"
        );

        let adt_src = format!("(deftype Bad ({name})) (defn main [] nil)");
        let err = compile_to_wat(&adt_src).unwrap_err();
        assert_eq!(
            err.stage, "type",
            "expected type error for variant `{name}`"
        );
    }

    // Zero extra WAT when `hash` is unused
    let plain_wat = compile_to_wat(r#"(defn main [] (println "hi"))"#).expect("compile plain");
    assert!(!plain_wat.contains("$hash_"));

    // Hashing `unit` only emits no `$hash_*` helpers
    let unit_wat = compile_to_wat("(defn main [] (print-i64 (hash nil)))").expect("compile unit");
    assert!(!unit_wat.contains("$hash_"));

    // Hashing `i64` only emits `$hash_i64`, no `$hash_str` / `$hash_bytes`
    let i64_wat = compile_to_wat("(defn main [] (print-i64 (hash 42)))").expect("compile i64");
    assert!(i64_wat.contains("(func $hash_i64"));
    assert!(!i64_wat.contains("$hash_str"));
    assert!(!i64_wat.contains("$hash_bytes"));

    // Hashing `str` emits `$hash_str` + `$hash_i64`, no `$hash_bytes`
    let str_wat = compile_to_wat(r#"(defn main [] (print-i64 (hash "hi")))"#).expect("compile str");
    assert!(str_wat.contains("(func $hash_i64"));
    assert!(str_wat.contains("(func $hash_str"));
    assert!(!str_wat.contains("$hash_bytes"));

    // Hashing `bytes` emits `$hash_bytes` + `$hash_i64`, no `$hash_str`
    let bytes_wat =
        compile_to_wat("(defn main [] (print-i64 (hash (bytes-empty))))").expect("compile bytes");
    assert!(bytes_wat.contains("(func $hash_i64"));
    assert!(bytes_wat.contains("(func $hash_bytes"));
    assert!(!bytes_wat.contains("$hash_str"));
}

#[test]
fn rejects_non_regular_recursive_types_and_deep_type_expansion() {
    let cases = [
        // Direct non-regular ADT (even when only Leaf is used)
        (
            "Nest",
            r#"
                (deftype Nest [a] (Leaf a) (More (Nest (array a))))
                (defn main [] (let [x (Leaf 1i64)] nil))
            "#,
        ),
        // Unused non-regular ADT
        (
            "Unused",
            r#"
                (deftype Unused [a] (U (Unused (array a))))
                (defn main [] nil)
            "#,
        ),
        // Direct non-regular record
        (
            "Rec",
            r#"
                (defrecord Rec [a] [^ (Rec (array a)) next])
                (defn main [] nil)
            "#,
        ),
        // Exponential tuple blowup
        (
            "Blow",
            r#"
                (deftype Blow [a] (Done) (Step (Blow (tuple a a))))
                (defn main [] nil)
            "#,
        ),
        // Self-application in type argument
        (
            "SelfApp",
            r#"
                (deftype SelfApp [a] (Mk (SelfApp (SelfApp a))))
                (defn main [] nil)
            "#,
        ),
        // Mutually recursive ADTs
        (
            "MutA",
            r#"
                (deftype MutA [a] (MkA (MutB (array a))))
                (deftype MutB [x] (MkB (MutA x)))
                (defn main [] nil)
            "#,
        ),
        // Mutually recursive record and ADT
        (
            "RecM",
            r#"
                (defrecord RecM [a] [^ (AdtM (tuple a i64)) inner])
                (deftype AdtM [x] (MkM (RecM x)))
                (defn main [] nil)
            "#,
        ),
        // Non-regular reference nested inside a non-SCC wrapper
        (
            "Wrapped",
            r#"
                (deftype Opt [a] (None) (Some a))
                (deftype Wrapped [a] (W (Opt (Wrapped (array a)))))
                (defn main [] nil)
            "#,
        ),
        // Non-regular reference inside a function type
        (
            "FnRec",
            r#"
                (deftype FnRec [a] (F (fn [a] (FnRec (array a)))))
                (defn main [] nil)
            "#,
        ),
    ];

    for (name, src) in cases {
        let err = compile_to_wat(src).unwrap_err();
        assert_eq!(err.stage, "type", "expected type error for `{name}`");
        assert!(
            err.message.contains("non-regular recursive type"),
            "unexpected message for `{name}`: {}",
            err.message
        );
    }

    // Lowerer depth cap catches finite-but-huge permutation expansions (S_6 = 720 states)
    let perm_src = r#"
        (deftype Perm [a b c d e f]
          (End)
          (S1 (Perm b a c d e f))
          (S2 (Perm a c b d e f))
          (S3 (Perm a b d c e f))
          (S4 (Perm a b c e d f))
          (S5 (Perm a b c d f e)))

        (defn main []
          (let [p (as (Perm i32 i64 f32 f64 bool char) (End))]
            nil))
    "#;
    let err = compile_to_wat(perm_src).unwrap_err();
    assert_eq!(err.stage, "lower");
    assert!(
        err.message.contains("exceeded maximum depth"),
        "unexpected message: {}",
        err.message
    );
}
