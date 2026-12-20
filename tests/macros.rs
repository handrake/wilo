mod common;

use common::run_wat_if_wasmtime;
use wilo::{compile_sources_to_wat, compile_to_wat, expand_sources_to_source, expand_to_source};

#[test]
fn rfc4_end_to_end_macros_example_and_expand_roundtrip() {
    let src = include_str!("../examples/macros.wilo");
    let wat = compile_to_wat(src).expect("compile RFC-4 example");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "MACRO_OK\n");
    }

    // Expanded source must contain no `defmacro` and compile/run identically
    let expanded = expand_to_source(src).expect("expand RFC-4 example");
    assert!(!expanded.contains("defmacro"));
    assert!(expanded.contains("tmp__m"));
    let wat2 = compile_to_wat(&expanded).expect("compile expanded source");
    if let Some(stdout) = run_wat_if_wasmtime(&wat2) {
        assert_eq!(stdout, "MACRO_OK\n");
    }
}

#[test]
fn expand_roundtrip_preserves_scientific_notation_floats() {
    let src = r#"
        (defn main []
          (let [x 0.0000001
                y 1e-7
                big 1e20
                neg -2.5E-4
                small32 0.0000001f32
                big64 1e20f64]
            (assert (= x x))
            (assert (= x y))
            (assert (> big 1e19))
            (assert (< neg 0.0))
            (assert (= small32 1e-7f32))
            (assert (= big64 100000000000000000000.0f64))
            (println "SCI_OK")))
    "#;
    let wat = compile_to_wat(src).expect("compile scientific float source");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "SCI_OK\n");
    }

    let expanded = expand_to_source(src).expect("expand scientific float source");
    assert!(
        expanded.contains("1e-7"),
        "expected scientific notation output in:\n{expanded}"
    );
    let wat2 = compile_to_wat(&expanded).expect("recompile expanded scientific float source");
    if let Some(stdout) = run_wat_if_wasmtime(&wat2) {
        assert_eq!(stdout, "SCI_OK\n");
    }
}

#[test]
fn macros_control_flow_threading_when_let_and_single_eval() {
    let src = r#"
        (deftype Option [a]
          (None)
          (Some a))

        (defmacro unless [c body ...]
          (if c nil (do body ...)))

        (defmacro ->>
          ([x] x)
          ([x (f args ...) more ...] (->> (f args ... x) more ...))
          ([x f more ...] (->> (f x) more ...)))

        (defmacro when-let [[name opt] body ...]
          (match opt
            [(Some name) (do body ...)]
            [(None) nil]))

        (defmacro assert-eq [actual expected]
          (let [a actual
                e expected]
            (assert (= a e))))

        (defn sub [^i64 a ^i64 b] -> i64 (- a b))
        (defn inc [^i64 x] -> i64 (+ x 1))

        (defn main []
          ;; ->> threads as last argument: (sub 20 (inc 5)) = 14
          (let [v (->> 5 inc (sub 20))]
            (assert-eq v 14))
          ;; Single evaluation check: side effect in actual runs exactly once
          (assert-eq (do (print-char \1) 7) 7)
          (unless false
            (print-char \2))
          (unless true
            (print-char \X))
          (when-let [x (Some 40)]
            (assert-eq (+ x 2) 42)
            (print-char \3))
          (when-let [_ (as (Option i64) (None))]
            (print-char \X))
          (print-char \newline))
    "#;
    let wat = compile_to_wat(src).expect("compile control-flow & threading macros");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "123\n");
    }
}

#[test]
fn macro_hygiene_across_let_letrec_fn_and_match() {
    let src = r#"
        (deftype Box [a]
          (MkBox a))

        ;; `fn` hygiene: template param `x` must not capture caller's `x`
        (defmacro const-fn [val]
          (fn [x] val))

        ;; `let` hygiene: template temp `tmp` must not capture caller's `tmp`
        (defmacro add-twice [a b]
          (let [tmp a]
            (+ tmp (+ tmp b))))

        ;; `letrec` hygiene: template `loop` must not capture caller's `loop`,
        ;; while caller-supplied binder `i` IS visible inside `body ...`
        (defmacro dotimes [[i n] body ...]
          (letrec [loop (fn [^i64 i] -> unit
                          (if (< i n)
                            (do body ... (loop (+ i 1)))
                            nil))]
            (loop 0)))

        ;; `match` hygiene: template pattern var `v` must not capture caller's `v`
        (defmacro unbox-plus [bx extra]
          (match bx
            [(MkBox v) (+ v extra)]))

        (defn main []
          ;; fn hygiene
          (let [x 42
                f (const-fn x)]
            (assert (= (f 99) 42)))

          ;; let hygiene
          (let [tmp 10]
            (assert (= (add-twice 5 tmp) 20)))

          ;; letrec hygiene with caller local named `loop`
          (let [loop 7]
            (dotimes [i 3]
              (assert (= loop 7))
              (print-i64 (+ i loop))))
          (print-char \space)

          ;; match hygiene with caller local named `v`
          (let [v 100]
            (assert (= (unbox-plus (MkBox 23) v) 123)))

          (println "HYG_OK"))
    "#;
    let wat = compile_to_wat(src).expect("compile hygiene tests");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "789 HYG_OK\n");
    }
}

#[test]
fn macro_hygiene_avoids_mangled_name_collisions() {
    let src = r#"
        (deftype Box [a]
          (MkBox a))

        (defmacro keep [x]
          (let [tmp 20] x))

        (defmacro unbox-plus [bx extra]
          (match bx
            [(MkBox v) (+ v extra)]))

        (defmacro const-fn [val]
          (fn [x] val))

        (defmacro run-once [body]
          (letrec [loop (fn [^i64 n] -> i64
                          (if (= n 0) body (loop (- n 1))))]
            (loop 1)))

        (defn main []
          ;; Exact collision with first hygienic candidate `tmp__m1` (and `tmp__m2`)
          (let [tmp__m1 10
                tmp__m2 99]
            (if (= (keep tmp__m1) 10)
              (println "10")
              (println "20"))
            (assert (= (keep tmp__m2) 99)))

          ;; Pattern-binder, lambda-param, and letrec-binder collisions
          (let [v__m1 100
                v__m2 200
                v__m3 300
                x__m4 42
                loop__m5 7]
            (assert (= (unbox-plus (MkBox 5) v__m1) 105))
            (assert (= (unbox-plus (MkBox 5) v__m2) 205))
            (assert (= (unbox-plus (MkBox 5) v__m3) 305))
            (assert (= ((const-fn x__m4) 0) 42))
            (assert (= (run-once loop__m5) 7))))
    "#;
    let wat = compile_to_wat(src).expect("compile collision-free hygiene");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "10\n");
    }

    // Expanded source must also recompile and produce identical output
    let expanded = expand_to_source(src).expect("expand collision-free hygiene");
    let wat2 = compile_to_wat(&expanded).expect("recompile expanded source");
    if let Some(stdout) = run_wat_if_wasmtime(&wat2) {
        assert_eq!(stdout, "10\n");
    }
}

#[test]
fn macro_local_shadowing_respects_lexical_scope() {
    let src = r#"
        (defmacro when [c body ...]
          (if c (do body ...) nil))

        (defn call-param [when]
          (when 10))

        (defn main []
          (let [r1 (call-param (fn [x] (+ x 5)))
                r2 (let [when (fn [x] (* x 3))]
                     (when 7))]
            (when (and (= r1 15) (= r2 21))
              (println "SHADOW_OK"))))
    "#;
    let wat = compile_to_wat(src).expect("compile macro shadowing");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "SHADOW_OK\n");
    }
}

#[test]
fn top_level_macros_caret_annotations_and_splice() {
    let src = r#"
        (defmacro def-const [name ^T val]
          (defn name [] -> T val))

        (defmacro def-pair-kit [rec-name f1 f2 swap-fn]
          (splice
            (defrecord rec-name [a b] [^a f1 ^b f2])
            (defn swap-fn [p]
              (rec-name (get p f2) (get p f1)))))

        (defmacro empty-top [] (splice))

        (empty-top)
        (def-const answer ^i64 42)
        (def-pair-kit MyPair left right swap-my-pair)

        (defn main []
          (let [p (MyPair (answer) "ok")
                q (swap-my-pair p)]
            (assert (= (get q right) 42))
            (println (get q left))))
    "#;
    let wat = compile_to_wat(src).expect("compile top-level macros & splice");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "ok\n");
    }
}

#[test]
fn macro_nested_ellipses_replication_and_literal_clauses() {
    let src = r#"
        (defmacro all-eq [target xs ...]
          (and (= target xs) ...))

        (defmacro matrix [[x ...] ...]
          (array (array x ...) ...))

        (defmacro zero-or
          ([0 fallback] fallback)
          ([n _] n))

        (defn main []
          (assert (all-eq 5 (+ 2 3) (- 10 5) 5))
          (assert (not (all-eq 5 5 6)))
          (let [m (matrix [1 2] [3 4])]
            (assert (= (array-get (array-get m 1) 0) 3)))
          (assert (= (zero-or 0 99) 99))
          (assert (= (zero-or 7 99) 7))
          (println "PAT_OK"))
    "#;
    let wat = compile_to_wat(src).expect("compile nested ellipses & literal patterns");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "PAT_OK\n");
    }
}

#[test]
fn multi_file_macro_library_and_error_attribution() {
    let macros_lib = r#"
        (defmacro when [c body ...]
          (if c (do body ...) nil))

        (defmacro def-const [name val]
          (defn name [] val))
    "#;

    let app = r#"
        (def-const greeting "MULTI_MACRO_OK")

        (defn main []
          (when true
            (println (greeting))))
    "#;

    let expanded = expand_sources_to_source(&[("macros.wilo", macros_lib), ("app.wilo", app)])
        .expect("expand");
    assert!(!expanded.contains("defmacro"));
    assert!(expanded.contains("(defn greeting [] \"MULTI_MACRO_OK\")"));

    let wat =
        compile_sources_to_wat(&[("macros.wilo", macros_lib), ("app.wilo", app)]).expect("compile");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "MULTI_MACRO_OK\n");
    }

    // Macro error inside app.wilo must attribute to app.wilo with local line number
    let bad_app = "\n(defn main []\n  (when))";
    let err =
        compile_sources_to_wat(&[("macros.wilo", macros_lib), ("app.wilo", bad_app)]).unwrap_err();
    assert_eq!(err.filename, "app.wilo");
    assert_eq!(err.error.stage, "macro");
    assert!(err.format().starts_with("app.wilo:3:"));
}

#[test]
fn macro_hygiene_renames_underscore_binders_without_capturing_caller() {
    let src = r#"
        (defmacro let-discard [x]
          (let [_ 100] x))

        (defmacro fn-discard [x]
          ((fn [_] x) 100))

        (defmacro letrec-discard [x]
          (letrec [_ (fn [] 100)] x))

        (defmacro def-discard-fn [name]
          (defn name [_] -> i64
            (+ _ 1)))

        (defmacro match-wildcard [v]
          (match v
            [0 10]
            [_ 20]))

        (def-discard-fn inc-via-underscore)

        (defn main []
          (let [_ 42]
            (assert (= (let-discard _) 42))
            (assert (= (fn-discard _) 42))
            (assert (= (letrec-discard _) 42))
            (assert (= (inc-via-underscore 41) 42))
            (assert (= (match-wildcard 0) 10))
            (assert (= (match-wildcard 7) 20))
            (println "HYG_UNDERSCORE_OK")))
    "#;

    let expanded = expand_to_source(src).expect("expand underscore hygiene source");
    assert!(
        expanded.contains("___m"),
        "expected template `_` binders to be renamed in:\n{expanded}"
    );
    assert!(
        expanded.contains("[_ 20]"),
        "match wildcard `_` must remain unrenamed in:\n{expanded}"
    );

    let wat = compile_to_wat(src).expect("compile underscore hygiene source");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "HYG_UNDERSCORE_OK\n");
    }
}

