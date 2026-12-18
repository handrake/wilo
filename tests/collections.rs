mod common;

use common::run_wat_if_wasmtime;
use wilo::{compile_sources_to_wat, compile_to_wat, expand_sources_to_source};

const STD_OPTION: &str = include_str!("../std/option.wilo");
const STD_RESULT: &str = include_str!("../std/result.wilo");
const STD_VEC: &str = include_str!("../std/vec.wilo");
const STD_ORDMAP: &str = include_str!("../std/ordmap.wilo");
const STD_HASHMAP: &str = include_str!("../std/hashmap.wilo");
const EXAMPLE_VEC: &str = include_str!("../examples/vec.wilo");
const EXAMPLE_ORDMAP: &str = include_str!("../examples/ordmap.wilo");
const EXAMPLE_HASHMAP: &str = include_str!("../examples/hashmap.wilo");

fn compile_with_std(app_src: &str) -> String {
    compile_sources_to_wat(&[
        ("std/option.wilo", STD_OPTION),
        ("std/vec.wilo", STD_VEC),
        ("app.wilo", app_src),
    ])
    .unwrap_or_else(|e| panic!("compile failed:\n{}", e.format()))
}

#[test]
fn option_helpers_and_combinators() {
    let src = r#"
        (defn safe-div [^i64 a ^i64 b]
          (if (= b 0) (None) (Some (/ a b))))

        (defn main []
          (let [s (Some 21)
                n (as (Option i64) (None))]
            (assert (option-some? s))
            (assert (not (option-none? s)))
            (assert (option-none? n))
            (assert (not (option-some? n)))
            (assert (= (option-unwrap-or s 0) 21))
            (assert (= (option-unwrap-or n 99) 99))
            (assert (= (option-unwrap-or (option-map (fn [x] (* x 2)) s) 0) 42))
            (assert (option-none? (option-map (fn [x] (* x 2)) n)))
            (assert (= (option-unwrap-or (option-and-then (fn [x] (safe-div x 3)) s) 0) 7))
            (assert (option-none? (option-and-then (fn [x] (safe-div x 0)) s)))
            (assert (option-none? (option-and-then (fn [x] (safe-div x 3)) n)))
            ;; Reference and unit element types
            (let [ss (option-map (fn [x] (str-concat x "!")) (Some "hi"))
                  su (option-map (fn [_] (print-char \U)) (Some nil))]
              (assert (= (option-unwrap-or ss "") "hi!"))
              (assert (option-some? su)))
            ;; Eager default evaluation in option-unwrap-or
            (assert (= (option-unwrap-or (Some 1) (do (print-char \E) 2)) 1))
            (println "OPT_OK")))
    "#;
    let wat = compile_sources_to_wat(&[("std/option.wilo", STD_OPTION), ("app.wilo", src)])
        .unwrap_or_else(|e| panic!("compile failed:\n{}", e.format()));
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "UEOPT_OK\n");
    }
}

#[test]
fn vec_empty_single_and_bounds() {
    let src = r#"
        (defn main []
          (let [e1 (as (Vec i64) (vec-empty))
                e2 (as (Vec i64) (vec))]
            (assert (vec-empty? e1))
            (assert (vec-empty? e2))
            (assert (= (vec-len e1) 0))
            (assert (= (vec-len e2) 0))
            (assert (option-none? (vec-peek e1)))
            (assert (option-none? (vec-pop e1)))
            (assert (option-none? (vec-get e1 0)))
            (assert (option-none? (vec-get e1 -1)))
            (assert (option-none? (vec-set e1 0 10)))
            (assert (option-none? (vec-set e1 -1 10)))
            ;; 0 -> 1 -> 0
            (let [one (vec-push e1 42)
                  back (option-unwrap-or (vec-pop one) one)]
              (assert (not (vec-empty? one)))
              (assert (= (vec-len one) 1))
              (assert (= (option-unwrap-or (vec-peek one) -1) 42))
              (assert (= (option-unwrap-or (vec-get one 0) -1) 42))
              (assert (option-none? (vec-get one -1)))
              (assert (option-none? (vec-get one 1)))
              (assert (option-none? (vec-set one -1 0)))
              (assert (option-none? (vec-set one 1 0)))
              (let [one2 (option-unwrap-or (vec-set one 0 77) one)]
                (assert (= (option-unwrap-or (vec-get one2 0) -1) 77))
                (assert (= (option-unwrap-or (vec-get one 0) -1) 42)))
              (assert (vec-empty? back))
              (assert (= (vec-len back) 0))
              (assert (option-none? (vec-peek back)))
              (assert (option-none? (vec-pop back)))
              ;; Original empty remains empty
              (assert (vec-empty? e1))
              (println "BOUNDS_OK"))))
    "#;
    let wat = compile_with_std(src);
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "BOUNDS_OK\n");
    }
}

#[test]
fn vec_trie_boundaries_and_persistence() {
    let src = r#"
        (defn val-at [^i64 i] -> i64 (+ (* i 3) 7))

        (defn push-range [v ^i64 start ^i64 end]
          (if (= start end)
            v
            (push-range (vec-push v (val-at start)) (+ start 1) end)))

        (defn check-seq [v ^i64 expected-len]
          (assert (= (vec-len v) expected-len))
          (assert (= (vec-empty? v) (= expected-len 0)))
          (if (= expected-len 0)
            (assert (option-none? (vec-peek v)))
            (assert (= (option-unwrap-or (vec-peek v) -1) (val-at (- expected-len 1)))))
          (assert (option-none? (vec-get v -1)))
          (assert (option-none? (vec-get v expected-len)))
          (assert (option-none? (vec-set v -1 0)))
          (assert (option-none? (vec-set v expected-len 0)))
          (letrec [loop (fn [^i64 i]
                          (if (= i expected-len)
                            nil
                            (do
                              (assert (= (option-unwrap-or (vec-get v i) -1) (val-at i)))
                              (loop (+ i 1)))))]
            (loop 0)))

        (defn check-set-persistent [v ^i64 idx ^i64 new-val]
          (let [orig (option-unwrap-or (vec-get v idx) -999)
                updated (option-unwrap-or (vec-set v idx new-val) v)
                n (vec-len v)]
            (assert (= (vec-len updated) n))
            (assert (= (option-unwrap-or (vec-get updated idx) -999) new-val))
            (assert (= (option-unwrap-or (vec-get v idx) -999) orig))
            (if (> idx 0)
              (assert (= (option-unwrap-or (vec-get updated (- idx 1)) -999)
                         (option-unwrap-or (vec-get v (- idx 1)) -999)))
              nil)
            (if (< (+ idx 1) n)
              (assert (= (option-unwrap-or (vec-get updated (+ idx 1)) -999)
                         (option-unwrap-or (vec-get v (+ idx 1)) -999)))
              nil)))

        (defn pop-n-check [v ^i64 expected-len]
          (assert (= (vec-len v) expected-len))
          (if (= expected-len 0)
            (do
              (assert (vec-empty? v))
              (assert (option-none? (vec-pop v)))
              nil)
            (do
              (assert (= (option-unwrap-or (vec-peek v) -1) (val-at (- expected-len 1))))
              ;; Verify boundary reads when crossing tail/trie shrink points
              (if (or (= expected-len 32)
                      (or (= expected-len 33)
                          (or (= expected-len 64)
                              (or (= expected-len 65)
                                  (or (= expected-len 1024)
                                      (or (= expected-len 1055)
                                          (or (= expected-len 1056)
                                              (or (= expected-len 1057)
                                                  (or (= expected-len 1088)
                                                      (= expected-len 1089))))))))))
                (check-seq v expected-len)
                nil)
              (let [rest (option-unwrap-or (vec-pop v) v)]
                (pop-n-check rest (- expected-len 1))))))

        (defn main []
          (let [v0 (as (Vec i64) (vec-empty))
                v31 (push-range v0 0 31)
                v32 (push-range v31 31 32)
                v33 (push-range v32 32 33)
                v63 (push-range v33 33 63)
                v64 (push-range v63 63 64)
                v65 (push-range v64 64 65)
                v1024 (push-range v65 65 1024)
                v1055 (push-range v1024 1024 1055)
                v1056 (push-range v1055 1055 1056)
                v1057 (push-range v1056 1056 1057)
                v1088 (push-range v1057 1057 1088)
                v1089 (push-range v1088 1088 1089)
                v2080 (push-range v1089 1089 2080)
                v2081 (push-range v2080 2080 2081)]
            ;; Verify all snapshots after pushing all the way to 2081
            (check-seq v31 31)
            (check-seq v32 32)
            (check-seq v33 33)
            (check-seq v63 63)
            (check-seq v64 64)
            (check-seq v65 65)
            (check-seq v1024 1024)
            (check-seq v1055 1055)
            (check-seq v1056 1056)
            (check-seq v1057 1057)
            (check-seq v1088 1088)
            (check-seq v1089 1089)
            ;; Third top-level branch at shift = 10 (2048 + 32 = 2080 -> 2081 -> 2080)
            (assert (= (vec-len v2081) 2081))
            (assert (= (option-unwrap-or (vec-get v2081 0) -1) (val-at 0)))
            (assert (= (option-unwrap-or (vec-get v2081 2048) -1) (val-at 2048)))
            (assert (= (option-unwrap-or (vec-get v2081 2080) -1) (val-at 2080)))
            (let [v2080p (option-unwrap-or (vec-pop v2081) v2081)]
              (assert (= (vec-len v2080p) 2080))
              (assert (= (option-unwrap-or (vec-peek v2080p) -1) (val-at 2079)))
              (assert (= (option-unwrap-or (vec-get v2081 2080) -1) (val-at 2080))))
            ;; Persistent updates across tail and trie boundaries
            (check-set-persistent v32 0 -1)
            (check-set-persistent v32 31 -2)
            (check-set-persistent v33 0 -3)
            (check-set-persistent v33 31 -4)
            (check-set-persistent v33 32 -5)
            (check-set-persistent v1057 0 -6)
            (check-set-persistent v1057 1023 -7)
            (check-set-persistent v1057 1024 -8)
            (check-set-persistent v1057 1055 -9)
            (check-set-persistent v1057 1056 -10)
            (check-set-persistent v2081 2048 -11)
            ;; Pop all the way from 1089 down to 0, then verify v1089 is intact
            (pop-n-check v1089 1089)
            (check-seq v1089 1089)
            (check-seq v33 33)
            (check-seq v0 0)
            (println "BOUNDARY_OK")))
    "#;
    let wat = compile_with_std(src);
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "BOUNDARY_OK\n");
    }
}

#[test]
fn vec_polymorphism_and_unit_ordering() {
    let src = r#"
        ;; User record sharing Vec's field names must not cause ambiguity in std/vec.wilo
        (defrecord Other [^i64 len ^i64 shift ^i64 root ^i64 tail])

        (defn make-unit-vec [^i64 n acc]
          (if (= n 0)
            acc
            (make-unit-vec (- n 1) (vec-push acc nil))))

        (defn main []
          (let [o (Other 1 2 3 4)]
            (assert (= (+ (get o len) (get o tail)) 5)))
          ;; f32
          (let [vf (vec 1.5f32 2.5f32 3.5f32)]
            (assert (= (option-unwrap-or (vec-get vf 1) 0.0f32) 2.5f32)))
          ;; str
          (let [vs (vec-push (vec "a" "b") "c")
                joined (vec-fold (fn [acc s] (str-concat acc s)) "" vs)]
            (assert (= joined "abc")))
          ;; tuple
          (let [vt (vec (tuple 1 true) (tuple 2 false))
                p (option-unwrap-or (vec-get vt 1) (tuple 0 true))]
            (assert (= (get p 0) 2))
            (assert (not (get p 1))))
          ;; closure
          (let [vc (vec (fn [^i64 x] (+ x 1)) (fn [^i64 x] (* x 10)))
                f (option-unwrap-or (vec-get vc 1) (fn [^i64 x] x))]
            (assert (= (f 4) 40)))
          ;; nested Vec
          (let [vn (vec (vec 1 2) (vec 3 4 5))
                inner (option-unwrap-or (vec-get vn 1) (vec-empty))]
            (assert (= (vec-len inner) 3))
            (assert (= (option-unwrap-or (vec-get inner 2) -1) 5)))
          ;; unit across trie boundary (35 elements: 32 in trie leaf + 3 in tail)
          (let [vu (make-unit-vec 35 (vec-empty))
                vu-set (option-unwrap-or (vec-set vu 10 nil) vu)
                vu-pop (option-unwrap-or (vec-pop vu-set) vu)]
            (assert (= (vec-len vu) 35))
            (assert (= (vec-len vu-pop) 34))
            (assert (option-some? (vec-get vu 0)))
            (assert (option-some? (vec-get vu 34)))
            (assert (option-none? (vec-get vu 35)))
            (let [cnt (vec-fold (fn [^i64 acc _] (do (print-char \F) (+ acc 1))) 0 vu)
                  mapped (vec-map (fn [_] (print-char \M)) (vec nil nil nil))]
              (assert (= cnt 35))
              (assert (= (vec-len mapped) 3))))
          ;; Left-to-right side-effect ordering in vec-fold and vec-map
          (let [nums (vec 1 2 3 4 5)
                _ (vec-fold (fn [acc x] (do (print-i64 x) (+ acc x))) 0 nums)
                _ (print-char \|)
                _ (vec-map (fn [x] (do (print-i64 x) (* x 2))) nums)]
            (println "")))
    "#;
    let wat = compile_with_std(src);
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        let expected = format!("{}MMM12345|12345\n", "F".repeat(35));
        assert_eq!(stdout, expected);
    }
}

#[test]
fn vec_conversions_fold_and_map() {
    let src = r#"
        (defn check-roundtrip [^i64 n]
          (let [arr (array-init n (fn [^i64 i] (+ (* i 5) 1)))
                v (vec-from-array arr)
                back (vec-to-array v)]
            (assert (= (vec-len v) n))
            (assert (= (array-len back) n))
            (letrec [loop (fn [^i64 i]
                            (if (= i n)
                              nil
                              (do
                                (assert (= (array-get back i) (array-get arr i)))
                                (assert (= (option-unwrap-or (vec-get v i) -1) (array-get arr i)))
                                (loop (+ i 1)))))]
              (loop 0))))

        (defn expected-hash [^i64 n] -> i64
          (letrec [loop (fn [^i64 i ^i64 acc] -> i64
                          (if (= i n)
                            acc
                            (loop (+ i 1) (+ (* acc 31) i))))]
            (loop 0 0)))

        (defn check-fold-map [^i64 n]
          (let [v (vec-from-array (array-init n (fn [^i64 i] i)))
                h (vec-fold (fn [^i64 acc ^i64 x] (+ (* acc 31) x)) 0 v)
                doubled (vec-map (fn [^i64 x] (* x 2)) v)]
            (assert (= h (expected-hash n)))
            (assert (= (vec-len doubled) n))
            (letrec [loop (fn [^i64 i]
                            (if (= i n)
                              nil
                              (do
                                (assert (= (option-unwrap-or (vec-get doubled i) -1) (* i 2)))
                                (loop (+ i 1)))))]
              (loop 0))))

        (defn main []
          (check-roundtrip 0)
          (check-roundtrip 1)
          (check-roundtrip 32)
          (check-roundtrip 33)
          (check-roundtrip 1057)
          (check-fold-map 0)
          (check-fold-map 1)
          (check-fold-map 32)
          (check-fold-map 33)
          (check-fold-map 1057)
          ;; Macro constructor with 1 and >32 elements
          (let [v1 (vec 99)
                v34 (vec 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16
                         17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33)]
            (assert (= (vec-len v1) 1))
            (assert (= (option-unwrap-or (vec-get v1 0) -1) 99))
            (assert (= (vec-len v34) 34))
            (assert (= (option-unwrap-or (vec-get v34 33) -1) 33)))
          (println "CONV_OK"))
    "#;
    let wat = compile_with_std(src);
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "CONV_OK\n");
    }
}

#[test]
fn vec_expand_sources_roundtrip() {
    let app = r#"
        (defn main []
          (let [e (as (Vec i64) (vec))
                v (vec 10 20 30)
                s (vec-fold (fn [acc x] (+ acc x)) 0 v)]
            (assert (vec-empty? e))
            (assert (= s 60))
            (println "EXPAND_OK")))
    "#;
    let expanded = expand_sources_to_source(&[
        ("std/option.wilo", STD_OPTION),
        ("std/vec.wilo", STD_VEC),
        ("app.wilo", app),
    ])
    .unwrap_or_else(|e| panic!("expand failed:\n{}", e.format()));

    let wat = compile_to_wat(&expanded).unwrap_or_else(|e| panic!("re-compile failed:\n{e}"));
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "EXPAND_OK\n");
    }
}

#[test]
fn example_vec_runs() {
    let wat = compile_with_std(EXAMPLE_VEC);
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "RFC6_OK\n");
    }
}

fn compile_with_ordmap(app_src: &str) -> String {
    compile_sources_to_wat(&[
        ("std/option.wilo", STD_OPTION),
        ("std/result.wilo", STD_RESULT),
        ("std/ordmap.wilo", STD_ORDMAP),
        ("app.wilo", app_src),
    ])
    .unwrap_or_else(|e| panic!("compile failed:\n{}", e.format()))
}

#[test]
fn result_helpers_and_combinators() {
    let src = r#"
        (defn safe-div [^i64 a ^i64 b]
          (if (= b 0) (Err "div0") (Ok (/ a b))))

        (defn main []
          (let [ok (as (Result i64 str) (Ok 21))
                err (as (Result i64 str) (Err "bad"))]
            (assert (result-ok? ok))
            (assert (not (result-err? ok)))
            (assert (result-err? err))
            (assert (not (result-ok? err)))
            (assert (= (result-unwrap-or ok 0) 21))
            (assert (= (result-unwrap-or err 99) 99))
            (assert (= (result-unwrap-or (result-map (fn [x] (* x 2)) ok) 0) 42))
            (assert (= (option-unwrap-or (result-err (result-map (fn [x] (* x 2)) err)) "") "bad"))
            (assert (= (result-unwrap-or (result-map-err (fn [e] (str-concat e "!")) ok) 0) 21))
            (assert (= (option-unwrap-or (result-err (result-map-err (fn [e] (str-concat e "!")) err)) "") "bad!"))
            (assert (= (result-unwrap-or (result-and-then (fn [x] (safe-div x 3)) ok) 0) 7))
            (assert (= (option-unwrap-or (result-err (result-and-then (fn [x] (safe-div x 0)) ok)) "") "div0"))
            (assert (= (option-unwrap-or (result-err (result-and-then (fn [x] (safe-div x 3)) err)) "") "bad"))
            (assert (= (option-unwrap-or (result-ok ok) 0) 21))
            (assert (option-none? (result-ok err)))
            (assert (option-none? (result-err ok)))
            (assert (= (option-unwrap-or (result-err err) "") "bad"))
            ;; Unit payload
            (let [ru (result-map (fn [_] (print-char \U)) (as (Result unit str) (Ok nil)))
                  reu (result-map-err (fn [_] (print-char \F)) (as (Result i64 unit) (Err nil)))]
              (assert (result-ok? ru))
              (assert (result-err? reu)))
            ;; Eager default evaluation
            (assert (= (result-unwrap-or ok (do (print-char \E) 0)) 21))
            (println "RES_OK")))
    "#;
    let wat = compile_sources_to_wat(&[
        ("std/option.wilo", STD_OPTION),
        ("std/result.wilo", STD_RESULT),
        ("app.wilo", src),
    ])
    .unwrap_or_else(|e| panic!("compile failed:\n{}", e.format()));
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "UFERES_OK\n");
    }
}

#[test]
fn ordmap_empty_single_rotations_and_invariants() {
    let src = r#"
        (defn assert-avl-node [node] -> i64
          (match node
            [(OrdEmpty) 0]
            [(OrdBranch h k _ l r)
             (let [hl (assert-avl-node l)
                   hr (assert-avl-node r)
                   bf (- hl hr)]
               (assert (= h (+ 1 (max hl hr))))
               (assert (and (>= bf -1) (<= bf 1)))
               (match l
                 [(OrdEmpty) nil]
                 [(OrdBranch _ lk _ _ _) (assert (< lk k))])
               (match r
                 [(OrdEmpty) nil]
                 [(OrdBranch _ rk _ _ _) (assert (< k rk))])
               h)]))

        (defn assert-avl [m ^i64 expected-len]
          (assert (= (ordmap-len m) expected-len))
          (assert (= (ordmap-empty? m) (= expected-len 0)))
          (match m
            [(OrdMap _ root) (let [_ (assert-avl-node root)] nil)])
          ;; Strictly ascending order and exact node count
          (let [res (ordmap-fold
                      (fn [st k _]
                        (match st
                          [(tuple cnt has-prev prev)
                           (if has-prev (assert (< prev k)) nil)
                           (tuple (+ cnt 1) true k)]))
                      (tuple 0 false 0)
                      m)]
            (match res
              [(tuple cnt _ _) (assert (= cnt expected-len))])))

        (defn insert-asc [^i64 i ^i64 n m]
          (if (= i n) m (insert-asc (+ i 1) n (ordmap-set m i (* i 10)))))

        (defn insert-desc [^i64 i m]
          (if (< i 0) m (insert-desc (- i 1) (ordmap-set m i (* i 10)))))

        (defn insert-prng [^i64 i ^i64 n m]
          (if (= i n)
            m
            ;; 37 is coprime to 256
            (let [k (% (* i 37) n)]
              (insert-prng (+ i 1) n (ordmap-set m k (+ k 1))))))

        (defn remove-every-other [^i64 i ^i64 n m]
          (if (>= i n) m (remove-every-other (+ i 2) n (ordmap-remove m i))))

        (defn remove-all [^i64 i ^i64 n m]
          (if (= i n) m (remove-all (+ i 1) n (ordmap-remove m i))))

        (defn main []
          (let [e (as (OrdMap i64 i64) (ordmap-empty))]
            (assert-avl e 0)
            (assert (option-none? (ordmap-get e 1)))
            (assert (not (ordmap-contains? e 1)))
            (assert (option-none? (ordmap-min e)))
            (assert (option-none? (ordmap-max e)))
            (assert-avl (ordmap-remove e 99) 0)
            ;; Single insert / overwrite / remove
            (let [s1 (ordmap-set e 10 100)
                  s2 (ordmap-set s1 10 200)
                  s3 (ordmap-remove s2 10)]
              (assert-avl s1 1)
              (assert-avl s2 1)
              (assert-avl s3 0)
              (assert (= (option-unwrap-or (ordmap-get s1 10) -1) 100))
              (assert (= (option-unwrap-or (ordmap-get s2 10) -1) 200))
              (assert (= (get (option-unwrap-or (ordmap-min s2) (tuple -1 -1)) 0) 10))
              (assert (= (get (option-unwrap-or (ordmap-max s2) (tuple -1 -1)) 1) 200)))
            ;; All 4 AVL insert rotations: LL, RR, LR, RL
            (let [ll (ordmap 3 3 2 2 1 1)
                  rr (ordmap 1 1 2 2 3 3)
                  lr (ordmap 3 3 1 1 2 2)
                  rl (ordmap 1 1 3 3 2 2)]
              (assert-avl ll 3)
              (assert-avl rr 3)
              (assert-avl lr 3)
              (assert-avl rl 3))
            ;; Delete rotations (LL, RR, LR, RL)
            (assert-avl (ordmap-remove (ordmap 3 0 2 0 4 0 1 0) 4) 3)
            (assert-avl (ordmap-remove (ordmap 2 0 1 0 3 0 4 0) 1) 3)
            (assert-avl (ordmap-remove (ordmap 4 0 1 0 5 0 2 0) 5) 3)
            (assert-avl (ordmap-remove (ordmap 1 0 0 0 4 0 3 0) 0) 3)
            ;; Ascending, descending, pseudo-random (n = 256)
            (let [ma (insert-asc 0 256 e)
                  md (insert-desc 255 e)
                  mp (insert-prng 0 256 e)
                  mp-half (remove-every-other 0 256 mp)
                  mp-empty (remove-all 0 256 mp)]
              (assert-avl ma 256)
              (assert-avl md 256)
              (assert-avl mp 256)
              (assert-avl mp-half 128)
              (assert-avl mp-empty 0)
              ;; Remove missing key is a no-op
              (assert-avl (ordmap-remove mp 9999) 256)
              ;; Min / max
              (assert (= (get (option-unwrap-or (ordmap-min mp) (tuple -1 -1)) 0) 0))
              (assert (= (get (option-unwrap-or (ordmap-max mp) (tuple -1 -1)) 0) 255))
              ;; Persistence: mp is untouched after mp-half and mp-empty
              (assert (= (option-unwrap-or (ordmap-get mp 0) -1) 1))
              (assert (not (ordmap-contains? mp-half 0)))
              (assert (= (option-unwrap-or (ordmap-get mp-half 1) -1) 2))
              (println "AVL_OK"))))
    "#;
    let wat = compile_with_ordmap(src);
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "AVL_OK\n");
    }
}

#[test]
fn ordmap_range_polymorphism_and_conversions() {
    let src = r#"
        ;; User record sharing OrdMap's field names must not cause ambiguity
        (defrecord OtherMap [^i64 len ^i64 root])

        (defn sum-range [m lo hi] -> i64
          (ordmap-fold-range (fn [^i64 acc ^i64 k _] (+ acc k)) 0 m lo hi))

        (defn main []
          (let [om (OtherMap 7 8)]
            (assert (= (+ (get om len) (get om root)) 15)))
          ;; Range fold combinations
          (let [m (ordmap 10 1 20 2 30 3 40 4 50 5)]
            (assert (= (sum-range m (None) (None)) 150))
            (assert (= (sum-range m (Some 30) (None)) 120))
            (assert (= (sum-range m (None) (Some 30)) 60))
            (assert (= (sum-range m (Some 20) (Some 40)) 90))
            (assert (= (sum-range m (Some 25) (Some 35)) 30))
            (assert (= (sum-range m (Some 21) (Some 29)) 0))
            (assert (= (sum-range m (Some 40) (Some 20)) 0)))
          ;; Macro: empty and duplicate last-wins
          (let [me (as (OrdMap str i64) (ordmap))
                md (ordmap "a" 1 "b" 2 "a" 99 "b" 88)]
            (assert (ordmap-empty? me))
            (assert (= (ordmap-len md) 2))
            (assert (= (option-unwrap-or (ordmap-get md "a") -1) 99))
            (assert (= (option-unwrap-or (ordmap-get md "b") -1) 88)))
          ;; from-array / to-array round-trip (last duplicate wins, output sorted)
          (let [pairs (array (tuple 3 "c") (tuple 1 "a") (tuple 2 "b") (tuple 1 "A"))
                mf (ordmap-from-array pairs)
                out (ordmap-to-array mf)]
            (assert (= (ordmap-len mf) 3))
            (assert (= (array-len out) 3))
            (assert (= (get (array-get out 0) 0) 1))
            (assert (= (get (array-get out 0) 1) "A"))
            (assert (= (get (array-get out 1) 1) "b"))
            (assert (= (get (array-get out 2) 1) "c")))
          ;; char keys, closure values, nested OrdMap, unit values
          (let [mc (ordmap \b 2 \a 1 \c 3)
                mfn (ordmap 1 (fn [^i64 x] (+ x 1)) 2 (fn [^i64 x] (* x 10)))
                mn (ordmap "x" (ordmap 1 42))
                mu (ordmap 2 nil 1 nil 3 nil)]
            (assert (= (option-unwrap-or (ordmap-get mc \a) -1) 1))
            (let [f (option-unwrap-or (ordmap-get mfn 2) (fn [^i64 x] x))]
              (assert (= (f 5) 50)))
            (let [inner (option-unwrap-or (ordmap-get mn "x") (ordmap-empty))]
              (assert (= (option-unwrap-or (ordmap-get inner 1) -1) 42)))
            ;; Ascending side-effect ordering in ordmap-fold and ordmap-map-values
            (let [_ (ordmap-fold (fn [acc k _] (do (print-i64 k) (+ acc 1))) 0 mu)
                  _ (print-char \|)
                  mapped (ordmap-map-values (fn [k _] (do (print-i64 k) (* k 10))) mu)]
              (assert (= (option-unwrap-or (ordmap-get mapped 3) -1) 30))))
          (println ""))
    "#;
    let wat = compile_with_ordmap(src);
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "123|123\n");
    }
}

#[test]
fn ordmap_macro_rejects_odd_arity_and_expands_roundtrip() {
    let bad = "(defn main [] (let [m (ordmap \"a\" 1 \"b\")] nil))";
    let err = compile_sources_to_wat(&[
        ("std/option.wilo", STD_OPTION),
        ("std/ordmap.wilo", STD_ORDMAP),
        ("bad.wilo", bad),
    ])
    .unwrap_err();
    assert_eq!(err.error.stage, "macro");

    let app = r#"
        (defn main []
          (let [m (ordmap 3 30 1 10 2 20)
                s (ordmap-fold (fn [acc _ v] (+ acc v)) 0 m)]
            (assert (= s 60))
            (println "EXPAND_OK")))
    "#;
    let expanded = expand_sources_to_source(&[
        ("std/option.wilo", STD_OPTION),
        ("std/ordmap.wilo", STD_ORDMAP),
        ("app.wilo", app),
    ])
    .unwrap_or_else(|e| panic!("expand failed:\n{}", e.format()));
    let wat = compile_to_wat(&expanded).unwrap_or_else(|e| panic!("re-compile failed:\n{e}"));
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "EXPAND_OK\n");
    }
}

#[test]
fn example_ordmap_runs() {
    let wat = compile_with_ordmap(EXAMPLE_ORDMAP);
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "RFC7_OK\n");
    }
}

fn compile_with_hashmap(app_src: &str) -> String {
    compile_sources_to_wat(&[
        ("std/option.wilo", STD_OPTION),
        ("std/hashmap.wilo", STD_HASHMAP),
        ("app.wilo", app_src),
    ])
    .unwrap_or_else(|e| panic!("compile failed:\n{}", e.format()))
}

#[test]
fn hashmap_empty_single_scale_persistence_and_invariants() {
    let src = r#"
        (defn assert-hamt-node [node ^bool is-root] -> i64
          (match node
            [(HashEmpty)
             (assert is-root)
             0]
            [(HashLeaf _ _ _) 1]
            [(HashBitmap bitmap children)
             (let [n (array-len children)]
               (assert (= n (i32->i64-u (popcnt bitmap))))
               (assert (> n 0))
               (if (= n 1)
                 (match (array-get children 0)
                   [(HashBitmap _ _) nil]
                   [_ (assert false)])
                 nil)
               (letrec [loop (fn [^i64 i ^i64 acc] -> i64
                               (if (= i n)
                                 acc
                                 (loop (+ i 1) (+ acc (assert-hamt-node (array-get children i) false)))))]
                 (loop 0 0)))]
            [(HashCollision _ entries)
             (let [n (array-len entries)]
               (assert (>= n 2))
               n)]))

        (defn assert-hamt [m ^i64 expected-len]
          (assert (= (hashmap-len m) expected-len))
          (assert (= (hashmap-empty? m) (= expected-len 0)))
          (match m
            [(HashMap _ root)
             (assert (= (assert-hamt-node root true) expected-len))]))

        (defn insert-range [^i64 i ^i64 n m]
          (if (= i n)
            m
            ;; 1103 is coprime to 2000
            (let [k (% (* i 1103) n)]
              (insert-range (+ i 1) n (hashmap-set m k (+ (* k 3) 1))))))

        (defn remove-even [^i64 i ^i64 n m]
          (if (>= i n) m (remove-even (+ i 2) n (hashmap-remove m i))))

        (defn remove-all [^i64 i ^i64 n m]
          (if (= i n) m (remove-all (+ i 1) n (hashmap-remove m i))))

        (defn main []
          (let [e (as (HashMap i64 i64) (hashmap-empty))]
            (assert-hamt e 0)
            (assert (option-none? (hashmap-get e 1)))
            (assert (not (hashmap-contains? e 1)))
            (assert-hamt (hashmap-remove e 99) 0)

            ;; Single insert / overwrite / remove
            (let [s1 (hashmap-set e 10 100)
                  s2 (hashmap-set s1 10 200)
                  s3 (hashmap-remove s2 10)]
              (assert-hamt s1 1)
              (assert-hamt s2 1)
              (assert-hamt s3 0)
              (assert (= (option-unwrap-or (hashmap-get s1 10) -1) 100))
              (assert (= (option-unwrap-or (hashmap-get s2 10) -1) 200))
              (assert (not (hashmap-contains? s3 10))))

            ;; Multi-level scale (n = 2000), deletions, and persistence snapshots
            (let [n 2000
                  m (insert-range 0 n e)
                  m-missing (hashmap-remove m 99999)
                  m-half (remove-even 0 n m)
                  m-empty (remove-all 0 n m)]
              (assert-hamt m n)
              (assert-hamt m-missing n)
              (assert-hamt m-half 1000)
              (assert-hamt m-empty 0)
              ;; Verify every key in m, m-half, and m-empty
              (letrec [check (fn [^i64 i]
                               (if (= i n)
                                 nil
                                 (do
                                   (assert (= (option-unwrap-or (hashmap-get m i) -1) (+ (* i 3) 1)))
                                   (assert (option-none? (hashmap-get m-empty i)))
                                   (if (= (% i 2) 0)
                                     (assert (option-none? (hashmap-get m-half i)))
                                     (assert (= (option-unwrap-or (hashmap-get m-half i) -1) (+ (* i 3) 1))))
                                   (check (+ i 1)))))]
                (check 0)))
            (println "HAMT_OK")))
    "#;
    let wat = compile_with_hashmap(src);
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "HAMT_OK\n");
    }
}

#[test]
fn hashmap_collisions_and_deep_contraction() {
    let src = r#"
        (defn main []
          ;; Forced identical 64-bit hash `h` exercising collision bucket lifecycle
          (let [h 305419896
                h-other (bit-xor h (shl 1 60)) ;; differs only at top shift = 60
                h-bit63 (bit-xor h (shl 1 63)) ;; differs only at i64 sign bit (shift = 60)
                h-bit31 31                     ;; slot 31 -> bit 31 (sign bit of i32) at shift = 0
                h-bit0 0]
            ;; 1 -> 2 promotion into HashCollision
            (match (hashmap--insert (HashEmpty) 0 h "k1" 1)
              [(tuple n1 ins1)
               (assert ins1)
               (match (hashmap--insert n1 0 h "k2" 2)
                 [(tuple n2 ins2)
                  (assert ins2)
                  (match n2
                    [(HashCollision ch entries)
                     (assert (= ch h))
                     (assert (= (array-len entries) 2))]
                    [_ (assert false)])
                  ;; 3-key append, overwrite, missing-key lookup & remove
                  (match (hashmap--insert n2 0 h "k3" 3)
                    [(tuple n3 ins3)
                     (assert ins3)
                     (assert (= (option-unwrap-or (hashmap--get n3 0 h "k1") -1) 1))
                     (assert (= (option-unwrap-or (hashmap--get n3 0 h "k2") -1) 2))
                     (assert (= (option-unwrap-or (hashmap--get n3 0 h "k3") -1) 3))
                     (assert (option-none? (hashmap--get n3 0 h "missing")))
                     (assert (option-none? (hashmap--get n3 0 h-other "k1")))
                     (match (hashmap--insert n3 0 h "k2" 22)
                       [(tuple n3u ins3u)
                        (assert (not ins3u))
                        (assert (= (option-unwrap-or (hashmap--get n3u 0 h "k2") -1) 22))
                        ;; fold, map-values, to-array on HashCollision
                        (let [sum (hashmap--fold (fn [^i64 acc _ ^i64 v] (+ acc v)) 0 n3u)
                              doubled (hashmap--map-values (fn [_ ^i64 v] (* v 2)) n3u)
                              arr (hashmap--to-array doubled)]
                          (assert (= sum 26))
                          (assert (= (array-len arr) 3))
                          (assert (= (option-unwrap-or (hashmap--get doubled 0 h "k2") -1) 44)))
                        ;; Separating HashCollision from a distinct-hash HashLeaf at shift = 60
                        (match (hashmap--insert n3u 0 h-other "other" 99)
                          [(tuple sep ins-sep)
                           (assert ins-sep)
                           (assert (= (option-unwrap-or (hashmap--get sep 0 h "k1") -1) 1))
                           (assert (= (option-unwrap-or (hashmap--get sep 0 h-other "other") -1) 99))
                           ;; Removing "other" must collapse all 12 intermediate single-child bitmaps back to HashCollision
                           (match (hashmap--remove sep 0 h-other "other")
                             [(tuple back rem-back)
                              (assert rem-back)
                              (match back
                                [(HashCollision _ entries) (assert (= (array-len entries) 3))]
                                [_ (assert false)])])])
                        ;; Removing missing key is a no-op
                        (match (hashmap--remove n3u 0 h "nope")
                          [(tuple _ rem-nope) (assert (not rem-nope))])
                        ;; Remove 3 -> 2 -> 1 (HashLeaf) -> 0 (HashEmpty)
                        (match (hashmap--remove n3u 0 h "k1")
                          [(tuple r2 rem2)
                           (assert rem2)
                           (match r2
                             [(HashCollision _ entries) (assert (= (array-len entries) 2))]
                             [_ (assert false)])
                           (match (hashmap--remove r2 0 h "k3")
                             [(tuple r1 rem1)
                              (assert rem1)
                              (match r1
                                [(HashLeaf lh lk lv)
                                 (assert (= lh h))
                                 (assert (= lk "k2"))
                                 (assert (= lv 22))]
                                [_ (assert false)])
                              (match (hashmap--remove r1 0 h "k2")
                                [(tuple r0 rem0)
                                 (assert rem0)
                                 (match r0
                                   [(HashEmpty) nil]
                                   [_ (assert false)])])])])])])])])

            ;; Deep leaf-leaf separation at shift = 60 & contraction back to single HashLeaf
            (match (hashmap--insert (HashLeaf h "a" 1) 0 h-other "b" 2)
              [(tuple deep ins)
               (assert ins)
               (assert (= (option-unwrap-or (hashmap--get deep 0 h "a") -1) 1))
               (assert (= (option-unwrap-or (hashmap--get deep 0 h-other "b") -1) 2))
               (match (hashmap--remove deep 0 h-other "b")
                 [(tuple collapsed rem)
                  (assert rem)
                  (match collapsed
                    [(HashLeaf _ lk lv)
                     (assert (= lk "a"))
                     (assert (= lv 1))]
                    [_ (assert false)])])])

            ;; Bit 63 (sign bit of i64) separation at shift = 60 & contraction
            (match (hashmap--insert (HashLeaf h "a" 1) 0 h-bit63 "b" 2)
              [(tuple deep63 ins63)
               (assert ins63)
               (assert (= (option-unwrap-or (hashmap--get deep63 0 h "a") -1) 1))
               (assert (= (option-unwrap-or (hashmap--get deep63 0 h-bit63 "b") -1) 2))
               (match (hashmap--remove deep63 0 h-bit63 "b")
                 [(tuple collapsed63 rem63)
                  (assert rem63)
                  (match collapsed63
                    [(HashLeaf _ lk lv)
                     (assert (= lk "a"))
                     (assert (= lv 1))]
                    [_ (assert false)])])])

            ;; Bit 31 (sign bit of i32) ordering vs bit 0 in hashmap--two (both orders + removal)
            (assert (= (hashmap--slot h-bit0 0) 0))
            (assert (= (hashmap--slot h-bit31 0) 31))
            (assert (= (hashmap--bit h-bit0 0) 1i32))
            (assert (= (hashmap--bit h-bit31 0) (shl 1i32 31i32)))
            (match (hashmap--insert (HashLeaf h-bit0 "lo" 1) 0 h-bit31 "hi" 2)
              [(tuple m31 ins31)
               (assert ins31)
               (match m31
                 [(HashBitmap bm children)
                  (assert (= bm (bit-or 1i32 (shl 1i32 31i32))))
                  (assert (= (array-len children) 2))]
                 [_ (assert false)])
               (assert (= (option-unwrap-or (hashmap--get m31 0 h-bit0 "lo") -1) 1))
               (assert (= (option-unwrap-or (hashmap--get m31 0 h-bit31 "hi") -1) 2))
               (match (hashmap--remove m31 0 h-bit0 "lo")
                 [(tuple only-hi rem-lo)
                  (assert rem-lo)
                  (match only-hi
                    [(HashLeaf _ lk lv)
                     (assert (= lk "hi"))
                     (assert (= lv 2))]
                    [_ (assert false)])])
               (match (hashmap--remove m31 0 h-bit31 "hi")
                 [(tuple only-lo rem-hi)
                  (assert rem-hi)
                  (match only-lo
                    [(HashLeaf _ lk lv)
                     (assert (= lk "lo"))
                     (assert (= lv 1))]
                    [_ (assert false)])])])
            (match (hashmap--insert (HashLeaf h-bit31 "hi" 2) 0 h-bit0 "lo" 1)
              [(tuple m31r ins31r)
               (assert ins31r)
               (assert (= (option-unwrap-or (hashmap--get m31r 0 h-bit0 "lo") -1) 1))
               (assert (= (option-unwrap-or (hashmap--get m31r 0 h-bit31 "hi") -1) 2))])
            (println "COLLISION_OK")))
    "#;
    let wat = compile_with_hashmap(src);
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "COLLISION_OK\n");
    }
}

#[test]
fn hashmap_polymorphism_conversions_and_macro() {
    let src = r#"
        ;; User record sharing HashMap's field names must not cause ambiguity
        (defrecord OtherHash [^i64 len ^i64 root])

        (defn main []
          (let [oh (OtherHash 3 4)]
            (assert (= (+ (get oh len) (get oh root)) 7)))

          ;; All 7 Hash key types
          (let [mi32 (hashmap 1i32 "a" 2i32 "b" -1i32 "c")
                mi64 (hashmap 10 1 20 2)
                mbool (hashmap true 10 false 20 true 30)
                mchar (hashmap \a 1 \z 26)
                munit (hashmap nil 42)
                mstr (hashmap "x" 1 "y" 2)
                mbytes (hashmap (bytes-from-str "k1") 100 (bytes-from-str "k2") 200)]
            (assert (= (option-unwrap-or (hashmap-get mi32 -1i32) "") "c"))
            (assert (= (option-unwrap-or (hashmap-get mi64 20) -1) 2))
            (assert (= (hashmap-len mbool) 2))
            (assert (= (option-unwrap-or (hashmap-get mbool true) -1) 30))
            (assert (= (option-unwrap-or (hashmap-get mbool false) -1) 20))
            (assert (= (option-unwrap-or (hashmap-get mchar \z) -1) 26))
            (assert (= (hashmap-len munit) 1))
            (assert (= (option-unwrap-or (hashmap-get munit nil) -1) 42))
            (assert (= (hashmap-len (hashmap-remove munit nil)) 0))
            (assert (= (option-unwrap-or (hashmap-get mstr "x") -1) 1))
            (assert (= (option-unwrap-or (hashmap-get mbytes (bytes-from-str "k2")) -1) 200)))

          ;; unit, closure, and nested HashMap values
          (let [mu (hashmap 1 nil 2 nil 3 nil)
                mfn (hashmap 1 (fn [^i64 x] (+ x 1)) 2 (fn [^i64 x] (* x 10)))
                mn (hashmap "outer" (hashmap "inner" 77))]
            (assert (= (hashmap-len mu) 3))
            (assert (hashmap-contains? mu 2))
            (let [cnt (hashmap-fold (fn [^i64 acc _k _v] (+ acc 1)) 0 mu)]
              (assert (= cnt 3)))
            (let [uarr (hashmap-to-array mu)
                  umapped (hashmap-map-values (fn [^i64 k _v] (* k 2)) mu)]
              (assert (= (array-len uarr) 3))
              (assert (= (option-unwrap-or (hashmap-get umapped 3) -1) 6)))
            (let [muu (hashmap nil nil)
                  muu-arr (hashmap-to-array muu)]
              (assert (= (hashmap-len muu) 1))
              (assert (= (array-len muu-arr) 1)))
            (let [f (option-unwrap-or (hashmap-get mfn 2) (fn [^i64 x] x))]
              (assert (= (f 5) 50)))
            (let [inner (option-unwrap-or (hashmap-get mn "outer") (hashmap-empty))]
              (assert (= (option-unwrap-or (hashmap-get inner "inner") -1) 77))))

          ;; Macro: empty and duplicate last-wins
          (let [me (as (HashMap str i64) (hashmap))
                md (hashmap "a" 1 "b" 2 "a" 99 "b" 88)]
            (assert (hashmap-empty? me))
            (assert (= (hashmap-len md) 2))
            (assert (= (option-unwrap-or (hashmap-get md "a") -1) 99))
            (assert (= (option-unwrap-or (hashmap-get md "b") -1) 88)))

          ;; map-values, from-array, to-array round-trip (last duplicate wins)
          (let [pairs (array (tuple 3 30) (tuple 1 10) (tuple 2 20) (tuple 1 100))
                mf (hashmap-from-array pairs)
                mv (hashmap-map-values (fn [^i64 k ^i64 v] (+ k v)) mf)
                mb (hashmap-map-values (fn [^i64 _k ^i64 v] (> v 25)) mf)
                arr (hashmap-to-array mv)
                back (hashmap-from-array arr)]
            (assert (= (hashmap-len mf) 3))
            (assert (option-unwrap-or (hashmap-get mb 1) false))
            (assert (not (option-unwrap-or (hashmap-get mb 2) true)))
            (assert (= (array-len arr) 3))
            (assert (= (option-unwrap-or (hashmap-get back 1) -1) 101))
            (assert (= (option-unwrap-or (hashmap-get back 2) -1) 22))
            (assert (= (option-unwrap-or (hashmap-get back 3) -1) 33)))

          ;; Empty to-array
          (assert (= (array-len (hashmap-to-array (as (HashMap i64 i64) (hashmap-empty)))) 0))
          (println "POLY_OK"))
    "#;
    let wat = compile_with_hashmap(src);
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "POLY_OK\n");
    }

    // Odd-arity macro expansion error
    let bad = r#"(defn main [] (let [m (hashmap "a" 1 "b")] nil))"#;
    let err = compile_sources_to_wat(&[
        ("std/option.wilo", STD_OPTION),
        ("std/hashmap.wilo", STD_HASHMAP),
        ("bad.wilo", bad),
    ])
    .unwrap_err();
    assert_eq!(err.error.stage, "macro");

    // expand_sources_to_source round-trip
    let app = r#"
        (defn main []
          (let [m (hashmap 3 30 1 10 2 20)
                s (hashmap-fold (fn [acc _ v] (+ acc v)) 0 m)]
            (assert (= s 60))
            (println "EXPAND_OK")))
    "#;
    let expanded = expand_sources_to_source(&[
        ("std/option.wilo", STD_OPTION),
        ("std/hashmap.wilo", STD_HASHMAP),
        ("app.wilo", app),
    ])
    .unwrap_or_else(|e| panic!("expand failed:\n{}", e.format()));
    let ewat = compile_to_wat(&expanded).unwrap_or_else(|e| panic!("re-compile failed:\n{e}"));
    if let Some(stdout) = run_wat_if_wasmtime(&ewat) {
        assert_eq!(stdout, "EXPAND_OK\n");
    }
}

#[test]
fn example_hashmap_runs() {
    let wat = compile_with_hashmap(EXAMPLE_HASHMAP);
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "RFC11_OK\n");
    }
}
