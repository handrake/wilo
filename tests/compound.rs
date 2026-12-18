mod common;

use common::run_wat_if_wasmtime;
use wilo::compile_to_wat;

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
fn finite_permuting_and_closed_recursive_generic_types_compile() {
    let src = r#"
        ;; Parameter permutation: finite (2 instantiations)
        (deftype Alt [a b]
          (Stop)
          (Step a (Alt b a)))

        ;; Closed concrete type argument reset: finite
        (deftype Reset [a]
          (Base a)
          (ToInts (Reset (array i64))))

        ;; Non-SCC wrapper around a regular recursive reference
        (deftype Wrap [a]
          (MkWrap (array a)))
        (deftype Boxed [a]
          (Leaf a)
          (Branch (Wrap (Boxed a))))

        (defn main []
          (let [alt (Step 10i64 (Step true (Stop)))
                r (as (Reset bool) (ToInts (Base (array 1i64 2i64))))
                b (Branch (MkWrap (array (Leaf 7i64))))
                a-val (match alt
                        [(Step n (Step flag (Stop))) (if flag n 0)]
                        [_ 0])
                r-val (match r
                        [(ToInts (Base xs)) (array-len xs)]
                        [_ 0])
                b-val (match b
                        [(Branch (MkWrap xs)) (match (array-get xs 0) [(Leaf n) n] [_ 0])]
                        [_ 0])]
            (assert (= (+ (+ a-val r-val) b-val) 19))
            (println "FINITE_REC_OK")))
    "#;
    let wat = compile_to_wat(src).expect("compile finite recursive generic types");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "FINITE_REC_OK\n");
    }
}
