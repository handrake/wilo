use std::env;
use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use wilo::{compile_sources_to_wat, compile_to_wat, expand_sources_to_source, expand_to_source};

static TMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn has_wasmtime() -> bool {
    Command::new("wasmtime")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn run_wat_output_if_wasmtime(wat: &str) -> Option<std::process::Output> {
    if !has_wasmtime() {
        return None;
    }
    let id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = env::temp_dir().join(format!("wilo_test_{}_{id}.wat", std::process::id()));
    fs::write(&tmp, wat).expect("write temp wat");
    let out = Command::new("wasmtime")
        .arg("run")
        .arg("-W")
        .arg("gc=y,function-references=y,tail-call=y")
        .arg(&tmp)
        .output()
        .expect("spawn wasmtime");
    let _ = fs::remove_file(&tmp);
    Some(out)
}

fn run_wat_if_wasmtime(wat: &str) -> Option<String> {
    let out = run_wat_output_if_wasmtime(wat)?;
    assert!(
        out.status.success(),
        "wasmtime failed:\nstderr: {}\nWAT:\n{wat}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(String::from_utf8(out.stdout).expect("utf8 stdout"))
}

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

// --- RFC-2: Compound Data (Tuples, Records, ADTs) & Pattern Matching ---

#[test]
fn rfc2_end_to_end_list_example() {
    let src = include_str!("../examples/list.wilo");
    let wat = compile_to_wat(src).expect("compile RFC-2 example");

    assert!(wat.contains("(type $adt_0 (sub (struct)))"));
    assert!(wat.contains("br_on_cast"));
    assert!(wat.contains("struct.new $rec_0"));
    assert!(wat.contains("struct.new $tup_0"));
    assert!(wat.contains("return_call $f"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "OK\n");
    }
}

#[test]
fn tuples_records_and_unique_field_inference() {
    let src = r#"
        (defrecord Point [^i64 x ^i64 y])
        (defrecord Boxed [a] [^a val])

        (defn dist2 [p]
          (+ (* (get p x) (get p x))
             (* (get p y) (get p y))))

        (defn unbox [b]
          (get b val))

        (defn main []
          (let [pt (Point 3 4)
                b (Boxed (tuple (dist2 pt) \Z))
                t (unbox b)]
            (match t
              [(tuple 25 c) (print-char c)]
              [(tuple _ _) (print-char \X)])))
    "#;
    let wat = compile_to_wat(src).expect("compile tuples & records");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "Z");
    }
}

#[test]
fn recursive_tree_adt_and_first_class_ctors() {
    let src = r#"
        (deftype Option [a]
          (None)
          (Some a))

        (deftype Tree [a]
          (Leaf a)
          (Node (Tree a) (Tree a)))

        (defn tree-sum [t]
          (match t
            [(Leaf x) x]
            [(Node l r) (+ (tree-sum l) (tree-sum r))]))

        (defn apply1 [f x] (f x))

        (defn main []
          (let [t (Node (Leaf 10) (Node (Leaf 20) (Leaf 12)))
                opt (apply1 Some (tree-sum t))]
            (match opt
              [(Some 42) (print-char \T)]
              [(Some _) (print-char \F)]
              [(None) (print-char \N)])))
    "#;
    let wat = compile_to_wat(src).expect("compile tree & first-class ctor");
    assert!(wat.contains("wrap_var_Some"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "T");
    }
}

#[test]
fn deeply_nested_patterns_with_backtracking() {
    let src = r#"
        (deftype Option [a]
          (None)
          (Some a))

        (deftype List [a]
          (Nil)
          (Cons a (List a)))

        (defn score [xs]
          (match xs
            [(Cons (Some (tuple 0 y)) _) (+ y 100)]
            [(Cons (Some (tuple x y)) (Cons (None) _)) (+ x y)]
            [(Cons (Some (tuple x y)) _) (* x y)]
            [(Cons (None) t) (score t)]
            [(Nil) -1]))

        (defn main []
          (let [a (score (Cons (Some (tuple 0 5)) (Nil)))
                b (score (Cons (Some (tuple 3 4)) (Cons (None) (Nil))))
                c (score (Cons (None) (Cons (Some (tuple 6 7)) (Nil))))
                d (score (Nil))]
            (if (and (= a 105) (= b 7) (= c 42) (= d -1))
              (print-char \P)
              (print-char \F))))
    "#;
    let wat = compile_to_wat(src).expect("compile nested patterns");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "P");
    }
}

#[test]
fn recursive_adt_closure_cycle_stream() {
    let src = r#"
        (deftype Stream [a]
          (Step a (fn [] (Stream a))))

        (defn nats-from [n]
          (Step n (fn [] (nats-from (+ n 1)))))

        (defn nth-stream [s k]
          (match s
            [(Step head tail-fn)
             (if (= k 0)
               head
               (nth-stream (tail-fn) (- k 1)))]))

        (defn main []
          (if (= (nth-stream (nats-from 10) 5) 15)
            (print-char \S)
            (print-char \F)))
    "#;
    let wat = compile_to_wat(src).expect("compile recursive ADT+closure stream");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "S");
    }
}

#[test]
fn unit_fields_elided_in_compound_types() {
    let src = r#"
        (deftype Option [a]
          (None)
          (Some a))

        (defrecord Tagged [a] [^a payload ^unit marker])

        (defn main []
          (let [t (tuple (print-char \A) 7)
                _ (get t 0)
                r (Tagged (get t 1) (print-char \B))
                opt (Some (get r marker))]
            (match opt
              [(Some nil)
               (if (= (get r payload) 7)
                 (print-char \C)
                 nil)]
              [(None) nil])))
    "#;
    let wat = compile_to_wat(src).expect("compile unit fields in compound types");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "ABC");
    }
}

#[test]
fn tail_call_100k_linked_list() {
    let src = r#"
        (deftype List [a]
          (Nil)
          (Cons a (List a)))

        (defn build-list [n acc]
          (if (= n 0)
            acc
            (build-list (- n 1) (Cons 1 acc))))

        (defn sum-list [xs acc]
          (match xs
            [(Nil) acc]
            [(Cons h t) (sum-list t (+ acc h))]))

        (defn main []
          (let [xs (build-list 100000 (Nil))]
            (if (= (sum-list xs 0) 100000)
              (print-char \L)
              (print-char \F))))
    "#;
    let wat = compile_to_wat(src).expect("compile 100k list");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "L");
    }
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

// --- Benchmark Runtime Primitives & Multi-File Compilation ---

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
// --- RFC-3: Local Recursion (`letrec`), UTF-8 Strings (`str`), and Immutable Arrays ---

#[test]
fn rfc3_end_to_end_sequences_example() {
    let src = include_str!("../examples/sequences.wilo");
    let wat = compile_to_wat(src).expect("compile RFC-3 example");

    assert!(wat.contains("(type $str (array (mut i8)))"));
    assert!(wat.contains("(type $arr_0 (array (mut i64)))"));
    assert!(wat.contains("(data $str_lit_"));
    assert!(wat.contains("array.new_data $str"));
    assert!(wat.contains("return_call_ref"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "OK\n");
    }
}

#[test]
fn letrec_self_and_mutual_recursion_with_captures_and_tail_calls() {
    let src = r#"
        (defn main []
          ;; Self-recursive 1,000,000-step local tail loop (must not overflow stack)
          (let [step 1
                total (letrec [loop (fn [n acc]
                                      (if (= n 0)
                                        acc
                                        (loop (- n step) (+ acc step))))]
                        (loop 1000000 0))]
            (assert (= total 1000000)))

          ;; Mutually recursive closures capturing outer state + nested closure capturing sibling
          (let [delta 1]
            (letrec [even? (fn [n]
                             (if (= n 0)
                               true
                               (odd? (- n delta))))
                     odd?  (fn [n]
                             (if (= n 0)
                               false
                               (even? (- n delta))))
                     make-checker (fn [k]
                                    (fn [m] (even? (+ k m))))]
              (assert (even? 20))
              (assert (odd? 19))
              (assert (not (even? 17)))
              (let [check (make-checker 3)]
                (assert (check 5))
                (assert (not (check 4))))))

          (println "LETREC_OK"))
    "#;
    let wat = compile_to_wat(src).expect("compile letrec");
    // Mutual `letrec` uses mutable nullable capture fields + struct.set backpatching
    assert!(wat.contains("(mut (ref null $clo_"));
    assert!(wat.contains("struct.set $clo_sub_"));
    assert!(wat.contains("return_call_ref"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "LETREC_OK\n");
    }
}

#[test]
fn utf8_strings_ops_comparisons_and_match() {
    let src = r#"
        (deftype Res
          (Ok str)
          (Err str))

        (defn classify [r]
          (match r
            [(Ok "yes") 1]
            [(Ok "안녕") 2]
            [(Ok _) 3]
            [(Err "eof") -1]
            [(Err _) -2]))

        (defn main []
          (let [a "hello"
                b (str-concat "hel" "lo")
                u "안녕\u{1F600}"
                sliced (str-slice "abcdef" 1 4)]
            (assert (= (str-len a) 5))
            (assert (= (str-len "") 0))
            (assert (= (str-len u) 10))
            (assert (= (str-byte-at a 0) 104i32))
            (assert (= (str-byte-at a 4) 111i32))
            (assert (= a "hello"))
            (assert (= a b))
            (assert (!= a "world"))
            (assert (< "alpha" "beta"))
            (assert (< "ab" "abc"))
            (assert (<= "abc" "abc"))
            (assert (> "z" "a"))
            (assert (>= "b" "a"))
            (assert (= sliced "bcd"))
            (assert (= (str-slice "abc" 2 2) ""))
            (assert (= (classify (Ok "yes")) 1))
            (assert (= (classify (Ok (str-concat "안" "녕"))) 2))
            (assert (= (classify (Ok "other")) 3))
            (assert (= (classify (Err "eof")) -1))
            (assert (= (classify (Err "x")) -2))
            (print-str "hi ")
            (println u)))
    "#;
    let wat = compile_to_wat(src).expect("compile UTF-8 strings");
    assert!(
        wat.is_ascii(),
        "emitted WAT with UTF-8 data segments must be pure ASCII"
    );

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "hi 안녕😀\n");
    }
}

#[test]
fn print_str_large_chunked_over_64kb() {
    let src = r#"
        (defn repeat-double [s k]
          (if (= k 0)
            s
            (repeat-double (str-concat s s) (- k 1))))

        (defn main []
          ;; 10 * 2^13 = 81920 bytes (> 65472-byte scratch chunk)
          (let [big (repeat-double "0123456789" 13)]
            (assert (= (str-len big) 81920))
            (print-str big)))
    "#;
    let wat = compile_to_wat(src).expect("compile large print-str");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout.len(), 81920);
        assert!(stdout.starts_with("0123456789"));
        assert!(stdout.ends_with("0123456789"));
    }
}

#[test]
fn immutable_arrays_primitives_gc_refs_and_recursive_adt() {
    let src = r#"
        (deftype Json
          (JInt i64)
          (JStr str)
          (JArr (array Json)))

        (defn json-sum [j]
          (match j
            [(JInt n) n]
            [(JStr s) (str-len s)]
            [(JArr xs)
             (let [n (array-len xs)]
               (letrec [loop (fn [i acc]
                               (if (= i n)
                                 acc
                                 (loop (+ i 1) (+ acc (json-sum (array-get xs i))))))]
                 (loop 0 0)))]))

        (defn main []
          ;; Primitive arrays + immutability check
          (let [xs (array 10 20 30)
                ys (array-set xs 1 99)
                zs (array-push ys 40)
                sl (array-slice zs 1 3)
                cc (array-concat xs sl)
                mk (array-make 4 7)
                emp (as (array i64) (array))]
            (assert (= (array-len emp) 0))
            (assert (= (array-get xs 1) 20))
            (assert (= (array-get ys 1) 99))
            (assert (= (array-len zs) 4))
            (assert (= (array-get zs 3) 40))
            (assert (= (array-len sl) 2))
            (assert (= (array-get sl 0) 99))
            (assert (= (array-get sl 1) 30))
            (assert (= (array-len cc) 5))
            (assert (= (array-get cc 3) 99))
            (assert (= (array-len mk) 4))
            (assert (= (array-get mk 3) 7)))

          ;; GC-reference arrays: strings, tuples, nested arrays, recursive ADT
          (let [strs (array-init 3 (fn [i] (if (= i 0) "a" (if (= i 1) "bb" "ccc"))))
                tups (array (tuple 1 \X) (tuple 2 \Y))
                mat (array-init 2 (fn [r] (array-init 2 (fn [c] (+ (* r 10) c)))))
                doc (JArr (array (JInt 10) (JStr "hello") (JArr (array (JInt 5) (JInt 7)))))]
            (assert (= (array-get strs 2) "ccc"))
            (assert (= (get (array-get tups 1) 1) \Y))
            (assert (= (array-get (array-get mat 1) 1) 11))
            (assert (= (json-sum doc) 27))
            (println "ARR_OK")))
    "#;
    let wat = compile_to_wat(src).expect("compile immutable arrays");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "ARR_OK\n");
    }
}

#[test]
fn unit_arrays_elision_and_side_effect_order() {
    let src = r#"
        (defn main []
          (let [a (array (print-char \1) (print-char \2))
                b (array-init 2 (fn [i] (if (= i 0) (print-char \3) (print-char \4))))
                c (array-make 1 (print-char \5))
                d (array-set a 0 (print-char \6))
                e (array-push d (print-char \7))
                f (array-concat b c)
                g (array-slice e 1 3)]
            (array-get g 0)
            (assert (= (array-len a) 2))
            (assert (= (array-len f) 3))
            (assert (= (array-len g) 2))
            (print-char \newline)))
    "#;
    let wat = compile_to_wat(src).expect("compile unit arrays");
    assert!(wat.contains("(type $arr_unit (struct (field $len i32)))"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "1234567\n");
    }
}

#[test]
fn first_class_str_and_array_builtins() {
    let src = r#"
        (defn apply1 [f x] (f x))
        (defn apply2 [f a b] (f a b))

        (defn main []
          (let [xs (apply2 array-init 3 (fn [i] (* i 2)))
                n (apply1 array-len xs)
                v (apply2 array-get xs 2)
                xs2 (apply2 array-push xs 10)
                s (apply2 str-concat "ab" "cd")
                sn (apply1 str-len s)]
            (assert (= n 3))
            (assert (= v 4))
            (assert (= (array-len xs2) 4))
            (assert (= sn 4))
            (apply1 println s)))
    "#;
    let wat = compile_to_wat(src).expect("compile first-class str/array builtins");
    assert!(wat.contains("wrap_builtin_array_init"));
    assert!(wat.contains("wrap_builtin_str_concat"));

    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "abcd\n");
    }
}

#[test]
fn bounds_checks_trap_in_wasmtime() {
    let cases = [
        r#"(defn main [] (let [_ (str-byte-at "abc" 3)] nil))"#,
        r#"(defn main [] (let [_ (str-byte-at "abc" -1)] nil))"#,
        r#"(defn main [] (let [_ (str-slice "abc" 2 1)] nil))"#,
        r#"(defn main [] (let [_ (str-slice "abc" 0 4)] nil))"#,
        r#"(defn main [] (let [_ (array-get (array 1 2) 2)] nil))"#,
        r#"(defn main [] (let [_ (array-get (array 1 2) -1)] nil))"#,
        r#"(defn main [] (let [_ (array-set (array 1 2) 5 0)] nil))"#,
        r#"(defn main [] (let [_ (array-make -1 0)] nil))"#,
        r#"(defn main [] (let [_ (array-init -3 (fn [i] i))] nil))"#,
        r#"(defn main [] (let [_ (array-slice (array 1 2) 1 3)] nil))"#,
        r#"(defn main [] (let [_ (array-get (array nil) 1)] nil))"#,
    ];
    for src in cases {
        let wat = compile_to_wat(src).unwrap_or_else(|e| panic!("failed to compile {src}: {e}"));
        if let Some(out) = run_wat_output_if_wasmtime(&wat) {
            assert!(
                !out.status.success(),
                "expected bounds check to trap for `{src}`, but it succeeded"
            );
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                stderr.contains("unreachable"),
                "expected unreachable trap for `{src}`, got:\n{stderr}"
            );
        }
    }
}

#[test]
fn benchmark_readiness_array_dot_product_with_clock_and_assert() {
    let src = r#"
        (defn dot [a b]
          (let [n (array-len a)]
            (assert (= n (array-len b)))
            (letrec [loop (fn [i acc]
                            (if (= i n)
                              acc
                              (loop (+ i 1)
                                    (+ acc (* (array-get a i) (array-get b i))))))]
              (loop 0 0))))

        (defn main []
          (let [a (array-init 100 (fn [i] (+ i 1)))
                b (array-make 100 2)
                t0 (clock-ns)
                res (dot a b)
                t1 (clock-ns)]
            (assert (= res 10100))
            (assert (>= (- t1 t0) 0))
            (print-i64 res)
            (print-char \newline)))
    "#;
    let wat = compile_to_wat(src).expect("compile dot-product benchmark");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "10100\n");
    }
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

// --- RFC-4: Compile-Time Hygienic Macro Expansion (`defmacro`) ---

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
