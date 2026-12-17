mod common;

use common::run_wat_if_wasmtime;
use wilo::{compile_sources_to_wat, compile_to_wat, expand_sources_to_source};

const STD_OPTION: &str = include_str!("../std/option.wilo");
const STD_VEC: &str = include_str!("../std/vec.wilo");
const EXAMPLE_VEC: &str = include_str!("../examples/vec.wilo");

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
