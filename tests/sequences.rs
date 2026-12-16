mod common;

use common::{run_wat_if_wasmtime, run_wat_output_if_wasmtime};
use wilo::compile_to_wat;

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
