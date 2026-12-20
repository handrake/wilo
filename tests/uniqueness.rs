mod common;

use common::{run_wat_if_wasmtime, run_wat_output_if_wasmtime};
use wilo::compile_to_wat;

#[test]
fn rfc10_illustrative_example_runs_and_uses_in_place_helpers() {
    let src = r#"
        (defn fill-squares [^i64 i ^i64 n ^(uniq (array i64)) xs] -> (uniq (array i64))
          (if (= i n)
            xs
            (fill-squares (+ i 1) n (array-set! xs i (* i i)))))

        (defn sum-first-last [^(read (array i64)) xs] -> i64
          (let [n (array-len xs)]
            (+ (array-get xs 0) (array-get xs (- n 1)))))

        (defn main []
          (let [u0 (array-make-uniq 10 0)
                u1 (fill-squares 0 10 u0)
                total (sum-first-last u1)
                u2 (array-set! u1 0 total)
                frozen (as (array i64) u2)]
            (assert (= (array-get frozen 0) 81))
            (assert (= (array-get frozen 9) 81))
            (println "RFC10_OK")))
    "#;

    let wat = compile_to_wat(src).expect("compile RFC-10 example");
    assert!(wat.contains("$arr_0_make"));
    assert!(wat.contains("$arr_0_set_mut"));
    assert!(wat.contains("return_call"));
    assert!(!wat.contains("$arr_1"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "RFC10_OK\n");
    }
}

#[test]
fn rfc10_in_place_array_ops_gc_refs_unit_and_letrec_tail_loop() {
    let src = r#"
        (defrecord Box [^i64 v])

        (defn reverse-range [^i64 lo ^i64 hi ^(uniq (array i64)) xs] -> (uniq (array i64))
          (if (>= lo hi)
            xs
            (reverse-range (+ lo 1) (- hi 1) (array-swap! xs lo hi))))

        (defn main []
          ;; 1. Deep tail-recursive letrec loop filling + reversing 5,000 elements in place
          (let [n 5000
                filled (letrec [fill (fn [^i64 i ^(uniq (array i64)) xs] -> (uniq (array i64))
                                       (if (= i n)
                                         xs
                                         (fill (+ i 1) (array-set! xs i i))))]
                         (fill 0 (array-make-uniq n 0)))
                rev (reverse-range 0 (- n 1) filled)
                frozen (as (array i64) rev)]
            (assert (= (array-get frozen 0) 4999))
            (assert (= (array-get frozen 2500) 2499))
            (assert (= (array-get frozen 4999) 0))

            ;; 2. Clone produces an independent unique copy; mutating clone does not alter frozen
            (let [cloned (array-clone-uniq frozen)
                  mutated (array-set! cloned 0 99999)]
              (assert (= (array-get frozen 0) 4999))
              (assert (= (array-get mutated 0) 99999))))

          ;; 3. GC reference elements (str and records) with array-set! and array-swap!
          (let [s0 (array-make-uniq 3 "init")
                s1 (array-set! s0 0 "alpha")
                s2 (array-set! s1 2 "omega")
                s3 (array-swap! s2 0 2)]
            (assert (= (array-get s3 0) "omega"))
            (assert (= (array-get s3 1) "init"))
            (assert (= (array-get s3 2) "alpha")))

          (let [b0 (array-make-uniq 2 (Box 10))
                b1 (array-set! b0 1 (Box 20))
                b2 (array-swap! b1 0 1)]
            (assert (= (get (array-get b2 0) v) 20))
            (assert (= (get (array-get b2 1) v) 10)))

          ;; 4. Zero-sized unit arrays support clone/set!/swap! with bounds checks and side effects
          (let [u0 (array-make-uniq 3 nil)
                u1 (array-set! u0 1 (print-char \A))
                u2 (array-swap! u1 0 2)
                u3 (array-clone-uniq u2)]
            (assert (= (array-len u3) 3)))

          (println "OK"))
    "#;

    let wat = compile_to_wat(src).expect("compile array ops");
    assert!(wat.contains("_swap_mut"));
    assert!(wat.contains("_clone"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "AOK\n");
    }
}

#[test]
fn rfc10_bytes_uniqueness_and_read_borrows() {
    let src = r#"
        (defn xor-sum-rec [^i64 i ^i64 n ^i64 acc ^(read bytes) bs] -> i64
          (if (= i n)
            acc
            (xor-sum-rec (+ i 1) n (bit-xor acc (i32->i64-u (bytes-get bs i))) bs)))

        (defn main []
          (let [b0 (bytes-make-uniq 4 65i32)
                b1 (bytes-set! b0 1 66i32)
                b2 (bytes-set! b1 2 67i32)
                b3 (bytes-set! b2 3 68i32)
                b4 (bytes-swap! b3 0 3)
                ;; Borrow b4 multiple times via read-only built-ins and helper without consuming
                n (bytes-len b4)
                valid (bytes-valid-utf8? b4)
                xsum (xor-sum-rec 0 n 0 b4)
                h1 (hash b4)
                ;; Freeze via explicit `as`
                frozen (as bytes b4)
                ;; Clone into fresh unique buffer and mutate independently
                c0 (bytes-clone-uniq frozen)
                c1 (bytes-set! c0 0 90i32)]
            (assert (= n 4))
            (assert valid)
            (assert (= xsum (bit-xor (bit-xor 68 66) (bit-xor 67 65))))
            (assert (= h1 (hash frozen)))
            (assert (= (bytes-to-str frozen) "DBCA"))
            (assert (= (bytes-to-str c1) "ZBCA"))
            (println "BYTES_UNIQ_OK")))
    "#;

    let wat = compile_to_wat(src).expect("compile bytes uniqueness");
    assert!(wat.contains("$bytes_make"));
    assert!(wat.contains("$bytes_clone"));
    assert!(wat.contains("$bytes_set_mut"));
    assert!(wat.contains("$bytes_swap_mut"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "BYTES_UNIQ_OK\n");
    }
}

#[test]
fn rfc10_control_flow_shadowing_affine_drop_and_coercions() {
    let src = r#"
        (defrecord Holder [^i64 tag ^(array i64) data])

        (defn take-shared [^(array i64) xs] -> i64 (array-get xs 0))
        (defn peek-both [^(read (array i64)) a ^(read (array i64)) b] -> i64
          (+ (array-get a 0) (array-get b 0)))

        (defn main []
          ;; 1. Affine drop: creating a unique array and never consuming it is allowed
          (let [_unused (array-make-uniq 4 0)]
            nil)

          ;; 2. Consuming once in `then` and once in `else` of `if`
          (let [u (array-make-uniq 2 10)
                u2 (if true
                     (array-set! u 0 11)
                     (array-set! u 1 22))]
            (assert (= (array-get u2 0) 11)))

          ;; 3. Shadowing a unique binding in `let`
          (let [u (array-make-uniq 2 0)
                u (array-set! u 0 7)
                u (array-set! u 1 8)]
            (assert (= (+ (array-get u 0) (array-get u 1)) 15)))

          ;; 4. Borrowing same unique binding through two `(read ...)` parameters simultaneously
          (let [u (array-make-uniq 2 5)
                s (peek-both u u)
                u2 (array-set! u 0 s)]
            (assert (= (array-get u2 0) 10)))

          ;; 5. Borrowing through `if` expression without consuming either branch's unique binding
          (let [u1 (array-make-uniq 3 1)
                u2 (array-make-uniq 5 2)
                len (array-len (if false u1 u2))
                u1b (array-set! u1 0 len)
                u2b (array-set! u2 0 (+ len 1))]
            (assert (= (array-get u1b 0) 5))
            (assert (= (array-get u2b 0) 6)))

          ;; 6. Implicit one-way coercion `uniq -> shared` via arg, tuple, record, and let annotation
          (let [u1 (array-make-uniq 1 42)
                _ (assert (= (take-shared u1) 42))
                u2 (array-make-uniq 1 77)
                t (tuple u2 1)
                _ (assert (= (array-get (get t 0) 0) 77))
                u3 (array-make-uniq 1 88)
                h (Holder 1 u3)
                _ (assert (= (array-get (get h data) 0) 88))
                u4 (array-make-uniq 1 99)
                ^(array i64) frozen u4]
            (assert (= (array-get frozen 0) 99)))

          ;; 7. First-class read-only built-ins still work where `(fn [(array i64)] i64)` is expected
          (let [apply-fn (fn [f x] (f x))
                arr (array-make 4 0)]
            (assert (= (apply-fn array-len arr) 4)))

          ;; 8. Left-to-right argument order: borrow before consume in same call is valid
          (let [take-len-and-uniq (fn [^i64 n ^(uniq (array i64)) xs] -> (uniq (array i64))
                                    (array-set! xs 0 n))
                u (array-make-uniq 4 0)
                u2 (take-len-and-uniq (array-len u) u)]
            (assert (= (array-get u2 0) 4)))

          ;; 9. Sound higher-order function qualifiers preserve `uniq` signatures end-to-end
          (let [maker (fn [] -> (fn [(uniq (array i64)) i64 i64] (uniq (array i64))) array-set!)
                setter (maker)
                u (array-make-uniq 2 0)
                u2 (setter u 1 55)]
            (assert (= (array-get u2 1) 55)))

          (println "CF_OK"))
    "#;

    let wat = compile_to_wat(src).expect("compile control flow");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "CF_OK\n");
    }
}

#[test]
fn rfc10_bounds_traps_in_wasmtime() {
    let cases = [
        (
            "array-make-uniq negative",
            "(defn main [] (let [_ (array-make-uniq -1 0)] nil))",
        ),
        (
            "array-set! oob",
            "(defn main [] (let [u (array-make-uniq 2 0) _ (array-set! u 2 1)] nil))",
        ),
        (
            "array-set! neg",
            "(defn main [] (let [u (array-make-uniq 2 0) _ (array-set! u -1 1)] nil))",
        ),
        (
            "array-swap! i oob",
            "(defn main [] (let [u (array-make-uniq 2 0) _ (array-swap! u 2 0)] nil))",
        ),
        (
            "array-swap! j oob",
            "(defn main [] (let [u (array-make-uniq 2 0) _ (array-swap! u 0 -1)] nil))",
        ),
        (
            "unit array-set! oob",
            "(defn main [] (let [u (array-make-uniq 1 nil) _ (array-set! u 1 nil)] nil))",
        ),
        (
            "unit array-swap! oob",
            "(defn main [] (let [u (array-make-uniq 1 nil) _ (array-swap! u 0 1)] nil))",
        ),
        (
            "bytes-make-uniq neg",
            "(defn main [] (let [_ (bytes-make-uniq -1 0i32)] nil))",
        ),
        (
            "bytes-set! oob",
            "(defn main [] (let [b (bytes-make-uniq 2 0i32) _ (bytes-set! b 2 1i32)] nil))",
        ),
        (
            "bytes-swap! oob",
            "(defn main [] (let [b (bytes-make-uniq 2 0i32) _ (bytes-swap! b 0 2)] nil))",
        ),
    ];

    for (label, src) in cases {
        let wat = compile_to_wat(src).unwrap_or_else(|e| panic!("{label}: compile failed: {e}"));
        if let Some(output) = run_wat_output_if_wasmtime(&wat) {
            assert!(
                !output.status.success(),
                "{label}: expected wasmtime trap, got success"
            );
        }
    }
}

#[test]
fn rfc10_rejects_all_uniqueness_and_borrow_violations() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "double consumption",
            r#"
            (defn main []
              (let [u (array-make-uniq 4 0)
                    a (array-set! u 0 1)
                    b (array-set! u 1 2)]
                (assert (= (array-len a) (array-len b)))))
            "#,
            "already consumed",
        ),
        (
            "borrow after consume",
            r#"
            (defn main []
              (let [u (array-make-uniq 4 0)
                    _ (as (array i64) u)
                    _ (array-len u)]
                nil))
            "#,
            "already consumed",
        ),
        (
            "consumed in one if branch then used after",
            r#"
            (defn main []
              (let [u (array-make-uniq 4 0)
                    _ (if true (as (array i64) u) (array-make 4 0))
                    _ (array-set! u 0 1)]
                nil))
            "#,
            "already consumed",
        ),
        (
            "consumed in one match arm then used after",
            r#"
            (defn main []
              (let [u (array-make-uniq 4 0)
                    _ (match true
                        [true (as (array i64) u)]
                        [false (array-make 4 0)])
                    _ (array-set! u 0 1)]
                nil))
            "#,
            "already consumed",
        ),
        (
            "simultaneous borrow and consume in same call",
            r#"
            (defn bad [^(read (array i64)) r ^(uniq (array i64)) u] -> i64
              (let [u2 (array-set! u 0 99)]
                (+ (array-get r 0) (array-get u2 0))))
            (defn main []
              (let [u (array-make-uniq 4 1)]
                (assert (= (bad u u) 100))))
            "#,
            "same call",
        ),
        (
            "shared passed where uniq required",
            r#"
            (defn main []
              (let [s (array-make 4 0)
                    _ (array-set! s 0 1)]
                nil))
            "#,
            "requires `(uniq ...)`",
        ),
        (
            "shared cast to uniq via as",
            r#"
            (defn main []
              (let [s (array-make 4 0)
                    _ (as (uniq (array i64)) s)]
                nil))
            "#,
            "cannot cast `shared` value to `(uniq ...)`",
        ),
        (
            "read borrow escapes via return",
            r#"
            (defn bad-escape [^(read (array i64)) xs] -> (array i64) xs)
            (defn main [] nil)
            "#,
            "cannot escape via return",
        ),
        (
            "read borrow captured by closure",
            r#"
            (defn bad-capture [^(read (array i64)) xs] -> (fn [] i64)
              (fn [] (array-len xs)))
            (defn main [] nil)
            "#,
            "cannot capture `(read ...)` parameter `xs`",
        ),
        (
            "uniq captured by closure",
            r#"
            (defn main []
              (let [u (array-make-uniq 4 0)
                    f (fn [] (array-set! u 0 1))]
                nil))
            "#,
            "cannot capture unique binding `u`",
        ),
        (
            "uniq captured by letrec closure",
            r#"
            (defn main []
              (let [u (array-make-uniq 4 0)]
                (letrec [f (fn [] (array-len u))]
                  (assert (= (f) 4)))))
            "#,
            "cannot capture unique binding `u`",
        ),
        (
            "read borrow stored in tuple",
            r#"
            (defn bad [^(read (array i64)) xs] -> i64
              (let [t (tuple xs 1)]
                (get t 1)))
            (defn main [] nil)
            "#,
            "cannot be stored in a tuple",
        ),
        (
            "read borrow stored in array literal",
            r#"
            (defn bad [^(read (array i64)) xs] -> i64
              (let [a (array xs)]
                (array-len a)))
            (defn main [] nil)
            "#,
            "cannot be stored in an array",
        ),
        (
            "read borrow passed to shared parameter",
            r#"
            (defn store [^(array i64) xs] -> (array i64) xs)
            (defn bad [^(read (array i64)) xs] -> (array i64) (store xs))
            (defn main [] nil)
            "#,
            "cannot be passed to non-`(read ...)` argument",
        ),
        (
            "read borrow coerced with as",
            r#"
            (defn bad [^(read (array i64)) xs] -> i64
              (let [y (as (array i64) xs)]
                (array-len y)))
            (defn main [] nil)
            "#,
            "cannot be coerced with `as`",
        ),
        (
            "unsound first-class array-set! passed to shared HOF",
            r#"
            (defn apply3 [f a b c] (f a b c))
            (defn main []
              (let [s (array-make 2 0)
                    _ (apply3 array-set! s 0 1)]
                nil))
            "#,
            "function qualifier mismatch",
        ),
        (
            "uniq on non-array/bytes primitive",
            r#"
            (defn bad [^(uniq i64) x] -> i64 x)
            (defn main [] nil)
            "#,
            "only applies to `(array T)` or `bytes`",
        ),
        (
            "read on return type",
            r#"
            (defn bad [^(array i64) x] -> (read (array i64)) x)
            (defn main [] nil)
            "#,
            "only allowed on function parameters",
        ),
        (
            "uniq nested inside record field",
            r#"
            (defrecord Bad [^(uniq (array i64)) xs])
            (defn main [] nil)
            "#,
            "not allowed in this position",
        ),
        (
            "uniq nested inside array element type",
            r#"
            (defn bad [^(array (uniq (array i64))) xs] -> i64 (array-len xs))
            (defn main [] nil)
            "#,
            "not allowed in this position",
        ),
        (
            "cannot redefine uniq type name",
            r#"
            (defrecord uniq [^i64 x])
            (defn main [] nil)
            "#,
            "cannot redefine built-in type `uniq`",
        ),
        (
            "argument order: consume before borrow in same call is rejected",
            r#"
            (defn take-uniq-and-len [^(uniq (array i64)) xs ^i64 n] -> (uniq (array i64))
              (array-set! xs 0 n))
            (defn main []
              (let [u (array-make-uniq 4 0)
                    _ (take-uniq-and-len u (array-len u))]
                nil))
            "#,
            "already consumed",
        ),
        (
            "higher-order fn returning array-set! cannot mutate shared array",
            r#"
            (defn main []
              (let [maker (fn [] -> (fn [(uniq (array i64)) i64 i64] (uniq (array i64))) array-set!)
                    f (maker)
                    a (array-make 3 0)
                    _ (f a 0 99)]
                nil))
            "#,
            "requires `(uniq ...)`",
        ),
        (
            "higher-order defn aliased via let returning array-set! cannot mutate shared array",
            r#"
            (defn get-setter [] -> (fn [(uniq (array i64)) i64 i64] (uniq (array i64)))
              array-set!)
            (defn main []
              (let [g get-setter
                    f (g)
                    a (array-make 3 0)
                    _ (f a 0 99)]
                nil))
            "#,
            "requires `(uniq ...)`",
        ),
        (
            "higher-order defn aliased via let rejects shared-returning callback for uniq-returning param",
            r#"
            (defn use-uniq-maker [^(fn [i64 i64] (uniq (array i64))) mk] -> (uniq (array i64))
              (let [u (mk 3 0)]
                (array-set! u 0 42)))
            (defn main []
              (let [shared-arr (array-make 3 0)
                    bad-mk (fn [^i64 x ^i64 y] shared-arr)
                    f use-uniq-maker
                    _ (f bad-mk)]
                nil))
            "#,
            "function qualifier mismatch",
        ),
        (
            "higher-order fn rejects shared-returning callback for uniq-returning param",
            r#"
            (defn main []
              (let [shared-arr (array-make 3 0)
                    f (fn [^(fn [i64 i64] (uniq (array i64))) mk] -> (uniq (array i64))
                        (let [u (mk 3 0)]
                          (array-set! u 0 42)))
                    bad-mk (fn [^i64 x ^i64 y] shared-arr)
                    _ (f bad-mk)]
                nil))
            "#,
            "function qualifier mismatch",
        ),
        (
            "higher-order fn rejects shared-param callback where read-param callback is required",
            r#"
            (defn main []
              (let [f (fn [^(fn [(read (array i64))] (array i64)) g ^(uniq (array i64)) u] -> i64
                        (let [leaked (g u)
                              _ (array-set! u 0 77)]
                          (array-get leaked 0)))
                    id (fn [^(array i64) x] -> (array i64) x)
                    u (array-make-uniq 3 0)
                    _ (f id u)]
                nil))
            "#,
            "function qualifier mismatch",
        ),
        (
            "tuple-extracted function rejected where uniq-returning callback is required",
            r#"
            (defn use-uniq-maker [^(fn [i64 i64] (uniq (array i64))) mk] -> (uniq (array i64))
              (let [u (mk 3 0)]
                (array-set! u 0 42)))
            (defn main []
              (let [shared-arr (array-make 3 0)
                    bad-mk (fn [^i64 x ^i64 y] shared-arr)
                    pair (tuple bad-mk 1)
                    extracted (get pair 0)
                    _ (use-uniq-maker extracted)]
                nil))
            "#,
            "function qualifier mismatch",
        ),
        (
            "match arm mixing tuple-extracted shared fn and uniq-returning builtin is rejected",
            r#"
            (defn main []
              (let [shared-arr (array-make 3 0)
                    bad-mk (fn [^i64 x ^i64 y] shared-arr)
                    pair (tuple bad-mk 1)
                    chosen (match true
                             [true (get pair 0)]
                             [false array-make-uniq])
                    u (chosen 3 0)
                    _ (array-set! u 0 1)]
                nil))
            "#,
            "requires `(uniq ...)`",
        ),
        (
            "qualified function type nested inside record field is rejected",
            r#"
            (defrecord BadFnBox [^(fn [(uniq (array i64)) i64 i64] (uniq (array i64))) f])
            (defn main [] nil)
            "#,
            "not allowed in this position",
        ),
    ];

    for (label, src, expected_substr) in cases {
        let err = compile_to_wat(src)
            .expect_err(&format!("{label}: expected compile error, but succeeded"));
        assert!(
            err.message.contains(expected_substr),
            "{label}: expected error containing `{expected_substr}`, got `{}`",
            err.message
        );
    }
}

#[test]
fn rfc10_double_consumption_reports_first_consumption_note() {
    let src = "(defn main []\n  (let [u (array-make-uniq 4 0)\n        a (array-set! u 0 1)\n        b (array-set! u 1 2)]\n    (assert (= (array-len a) (array-len b)))))";
    let err = compile_to_wat(src).expect_err("expected double consumption error");
    assert!(err.message.contains("already consumed"));
    let formatted = err.format_with_source("test.wilo", src);
    assert!(
        formatted
            .contains("test.wilo:4:23: uniqueness error: unique binding `u` was already consumed"),
        "unexpected primary diagnostic:\n{formatted}"
    );
    assert!(
        formatted.contains("test.wilo:3:23: note: `u` was first consumed here"),
        "expected first-consumption note:\n{formatted}"
    );
}

#[test]
fn rfc10_zero_overhead_when_unused() {
    let src = r#"
        (defn main []
          (let [a (array-make 3 10)]
            (assert (= (array-get a 0) 10))))
    "#;
    let wat = compile_to_wat(src).expect("compile");
    assert!(!wat.contains("_clone"));
    assert!(!wat.contains("_set_mut"));
    assert!(!wat.contains("_swap_mut"));
}
