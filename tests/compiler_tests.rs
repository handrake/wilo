use std::env;
use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use wilo::compile_to_wat;

static TMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn has_wasmtime() -> bool {
    Command::new("wasmtime")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn run_wat_if_wasmtime(wat: &str) -> Option<String> {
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
    assert!(wat.contains("(type $clo_sub_0 (sub final $clo_0 (struct (field $code (ref $fn_0)) (field $cap0 i64))))"));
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
