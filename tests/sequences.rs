mod common;

use common::{run_wat_if_wasmtime, run_wat_output_if_wasmtime};
use wilo::{compile_sources_to_wat, compile_to_wat};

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
                mixed "aéb"
                dyn (bytes-to-str (bytes-from-str (str-concat "aé" u)))
                dyn-slice (str-slice dyn 1 9)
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
            (assert (= (str-slice "" 0 0) ""))
            (assert (= (str-slice u 0 3) "안"))
            (assert (= (str-slice u 3 6) "녕"))
            (assert (= (str-slice u 6 10) "\u{1F600}"))
            (assert (= (str-slice u 3 3) ""))
            (assert (= (str-slice u 10 10) ""))
            (assert (= (str-slice mixed 0 3) "aé"))
            (assert (= (str-slice mixed 1 3) "é"))
            (assert (= (str-slice mixed 1 4) "éb"))
            (assert (= (str-slice mixed 0 4) "aéb"))
            (assert (= (str-slice mixed 1 1) ""))
            (assert (= dyn-slice "é안녕"))
            (assert (bytes-valid-utf8? (bytes-from-str dyn-slice)))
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
fn recursive_array_interned_before_enclosing_type() {
    let src = r#"
        (deftype Json
          (JInt i64)
          (JArr (array Json)))

        (defrecord Node [^i64 val ^(array Node) children])

        (deftype Grid
          (Cell i64)
          (Rows (array (array Grid))))

        (defn main []
          ;; ADT: lower (array Json) before JArr so Json lowering re-enters intern_array_target
          (let [xs (array (JInt 10))
                ys (array (JInt 20))
                doc (JArr (array-concat xs ys))
                first (match doc
                        [(JArr items) (match (array-get items 0) [(JInt n) n] [_ 0])]
                        [_ 0])
                second (match doc
                         [(JArr items) (match (array-get items 1) [(JInt n) n] [_ 0])]
                         [_ 0])]
            (assert (= (+ first second) 30)))

          ;; Record: lower empty (array Node) before Node constructor
          (let [empty (as (array Node) (array))
                leaf (Node 7 empty)
                kids (array leaf)
                root (Node 3 kids)]
            (assert (= (+ (get root val) (get (array-get (get root children) 0) val)) 10)))

          ;; Nested recursive array: lower (array (array Grid)) before Rows
          (let [row (array (Cell 42))
                rows (array row)
                g (Rows rows)
                v (match g
                    [(Rows rs) (match (array-get (array-get rs 0) 0) [(Cell n) n] [_ 0])]
                    [_ 0])]
            (assert (= v 42))
            (println "REC_ARR_OK")))
    "#;
    let wat = compile_to_wat(src).expect("compile recursive arrays before enclosing types");
    // Exactly 4 distinct array types: (array Json), (array Node), (array Grid), (array (array Grid))
    assert_eq!(wat.matches("(type $arr_").count(), 4, "WAT:\n{wat}");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "REC_ARR_OK\n");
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
        r#"(defn main [] (let [_ (str-slice "abc" -1 1)] nil))"#,
        r#"(defn main [] (let [_ (str-slice "abc" 0 4)] nil))"#,
        r#"(defn main [] (let [_ (str-slice "é" 0 1)] nil))"#,
        r#"(defn main [] (let [_ (str-slice "é" 1 2)] nil))"#,
        r#"(defn main [] (let [_ (str-slice "안녕" 0 1)] nil))"#,
        r#"(defn main [] (let [_ (str-slice "안녕" 0 2)] nil))"#,
        r#"(defn main [] (let [_ (str-slice "안녕" 1 3)] nil))"#,
        r#"(defn main [] (let [_ (str-slice "안녕" 1 1)] nil))"#,
        r#"(defn main [] (let [_ (str-slice "안녕" 3 4)] nil))"#,
        r#"(defn main [] (let [_ (str-slice "안녕" 1 4)] nil))"#,
        r#"(defn main [] (let [_ (str-slice "\u{1F600}" 0 3)] nil))"#,
        r#"(defn main [] (let [_ (str-slice "\u{1F600}" 2 4)] nil))"#,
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
fn rfc8_end_to_end_example() {
    let src = r#"
        (defn main []
          ;; Build a 4096-byte page in place, then freeze with zero copy
          (let [b (bytes-builder-zeroed 4096)]
            (bytes-builder-set-i32-be b 0 1464421455i32) ;; magic "WILO"
            (bytes-builder-set-i64-le b 8 123456789012345)
            (let [page (bytes-builder-freeze b)]
              (assert (= (bytes-len page) 4096))
              (assert (= (bytes-get-i32-be page 0) 1464421455i32))
              (assert (= (bytes-get-i64-le page 8) 123456789012345))
              (assert (< (bytes-from-str "abc") (bytes-from-str "abd")))
              (println "RFC8_OK"))))
    "#;
    let wat = compile_to_wat(src).expect("compile RFC-8 example");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "RFC8_OK\n");
    }
}

#[test]
fn rfc8_bytes_and_builder_ops_endianness_and_ord() {
    let src = r#"
        (defn make-byte [^i32 v] -> bytes
          (let [b (bytes-builder-with-capacity 1)]
            (bytes-builder-push b v)
            (bytes-builder-freeze b)))

        (defn main []
          ;; Empty and low-8-bit wrapping
          (let [e (bytes-empty)]
            (assert (= (bytes-len e) 0))
            (assert (= e (bytes-from-str "")))
            (assert (= e (bytes-builder-freeze (bytes-builder-new)))))

          (let [b (bytes-builder-new)]
            (assert (= (bytes-builder-len b) 0))
            (bytes-builder-push b 255i32)
            (bytes-builder-push b 256i32) ;; wraps to 0
            (bytes-builder-push b -1i32)  ;; wraps to 255
            (bytes-builder-push b 513i32) ;; wraps to 1
            (assert (= (bytes-builder-len b) 4))
            (assert (= (bytes-builder-get b 0) 255i32))
            (assert (= (bytes-builder-get b 1) 0i32))
            (assert (= (bytes-builder-get b 2) 255i32))
            (assert (= (bytes-builder-get b 3) 1i32))
            (bytes-builder-set b 1 128i32)
            (assert (= (bytes-builder-get b 1) 128i32))
            ;; Trimmed freeze (cap grew to 16, len = 4)
            (let [xs (bytes-builder-freeze b)]
              (assert (= (bytes-len xs) 4))
              (assert (= (bytes-get xs 0) 255i32))
              (assert (= (bytes-get xs 1) 128i32))
              (assert (= (bytes-get xs 2) 255i32))
              (assert (= (bytes-get xs 3) 1i32))))

          ;; Growth across multiple reallocations (0 -> 16 -> 32 -> 64 -> 128 -> 256)
          (let [b (bytes-builder-new)]
            (letrec [loop (fn [^i64 i]
                            (if (= i 200)
                              nil
                              (do
                                (bytes-builder-push b (i64->i32 i))
                                (loop (+ i 1)))))]
              (loop 0))
            (bytes-builder-push-bytes b (bytes-empty))
            (bytes-builder-push-bytes b (bytes-from-str "tail"))
            (let [xs (bytes-builder-freeze b)]
              (assert (= (bytes-len xs) 204))
              (assert (= (bytes-get xs 0) 0i32))
              (assert (= (bytes-get xs 127) 127i32))
              (assert (= (bytes-get xs 128) 128i32))
              (assert (= (bytes-get xs 199) 199i32))
              (assert (= (bytes-to-str (bytes-slice xs 200 204)) "tail"))))

          ;; Zero-copy freeze (len == cap) vs trimmed freeze (len < cap)
          (let [z (bytes-builder-with-capacity 4)]
            (bytes-builder-push-i32-be z 16909060i32) ;; 0x01020304
            (let [fz (bytes-builder-freeze z)]
              (assert (= (bytes-len fz) 4))
              (assert (= (bytes-get fz 0) 1i32))
              (assert (= (bytes-get fz 1) 2i32))
              (assert (= (bytes-get fz 2) 3i32))
              (assert (= (bytes-get fz 3) 4i32))))
          (let [t (bytes-builder-with-capacity 128)]
            (bytes-builder-push-bytes t (bytes-from-str "abc"))
            (let [ft (bytes-builder-freeze t)]
              (assert (= (bytes-len ft) 3))
              (assert (= (bytes-to-str ft) "abc"))))

          ;; Endianness round-trips via push and in-place set (including negative, MIN, MAX)
          (let [b (bytes-builder-new)]
            (bytes-builder-push-i32-le b 16909060i32)          ;; 0x01020304
            (bytes-builder-push-i32-be b 16909060i32)
            (bytes-builder-push-i32-le b -2147483648i32)       ;; i32::MIN
            (bytes-builder-push-i32-be b 2147483647i32)        ;; i32::MAX
            (bytes-builder-push-i32-le b -1i32)
            (bytes-builder-push-i64-le b 72623859790382856)    ;; 0x0102030405060708
            (bytes-builder-push-i64-be b 72623859790382856)
            (bytes-builder-push-i64-le b -9223372036854775808) ;; i64::MIN
            (bytes-builder-push-i64-be b 9223372036854775807)  ;; i64::MAX
            (bytes-builder-push-i64-le b -42)
            (let [xs (bytes-builder-freeze b)]
              (assert (= (bytes-len xs) 60))
              ;; Check raw LE bytes of 0x01020304
              (assert (= (bytes-get xs 0) 4i32))
              (assert (= (bytes-get xs 3) 1i32))
              ;; Check raw BE bytes of 0x01020304
              (assert (= (bytes-get xs 4) 1i32))
              (assert (= (bytes-get xs 7) 4i32))
              (assert (= (bytes-get-i32-le xs 0) 16909060i32))
              (assert (= (bytes-get-i32-be xs 4) 16909060i32))
              (assert (= (bytes-get-i32-le xs 8) -2147483648i32))
              (assert (= (bytes-get-i32-be xs 12) 2147483647i32))
              (assert (= (bytes-get-i32-le xs 16) -1i32))
              (assert (= (bytes-get-i64-le xs 20) 72623859790382856))
              (assert (= (bytes-get-i64-be xs 28) 72623859790382856))
              (assert (= (bytes-get-i64-le xs 36) -9223372036854775808))
              (assert (= (bytes-get-i64-be xs 44) 9223372036854775807))
              (assert (= (bytes-get-i64-le xs 52) -42))))

          ;; In-place set-i32/i64 on zeroed builder
          (let [b (bytes-builder-zeroed 24)]
            (assert (= (bytes-builder-get b 10) 0i32))
            (bytes-builder-set-i32-le b 0 -123456i32)
            (bytes-builder-set-i32-be b 4 -123456i32)
            (bytes-builder-set-i64-le b 8 -9223372036854775808)
            (bytes-builder-set-i64-be b 16 9223372036854775807)
            (let [xs (bytes-builder-freeze b)]
              (assert (= (bytes-get-i32-le xs 0) -123456i32))
              (assert (= (bytes-get-i32-be xs 4) -123456i32))
              (assert (= (bytes-get-i64-le xs 8) -9223372036854775808))
              (assert (= (bytes-get-i64-be xs 16) 9223372036854775807))))

          ;; Slice & concat
          (let [a (bytes-from-str "hello")
                b (bytes-from-str " world")
                c (bytes-concat a b)]
            (assert (= (bytes-to-str c) "hello world"))
            (assert (= (bytes-to-str (bytes-slice c 3 8)) "lo wo"))
            (assert (= (bytes-len (bytes-slice c 5 5)) 0))
            (assert (= (bytes-concat (bytes-empty) a) a)))

          ;; Unsigned lexicographic comparisons (0x7F < 0x80 < 0xFF)
          (let [lo (make-byte 127i32)
                hi (make-byte 128i32)
                ff (make-byte 255i32)
                ab (bytes-from-str "ab")
                abc (bytes-from-str "abc")
                abd (bytes-from-str "abd")]
            (assert (= lo lo))
            (assert (= lo (make-byte 127i32)))
            (assert (!= lo hi))
            (assert (< lo hi))
            (assert (< hi ff))
            (assert (<= lo lo))
            (assert (<= lo hi))
            (assert (> hi lo))
            (assert (>= ff ff))
            (assert (< ab abc))
            (assert (< abc abd))
            (assert (< (bytes-empty) lo)))

          (println "BYTES_OPS_OK"))
    "#;
    let wat = compile_to_wat(src).expect("compile bytes ops");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "BYTES_OPS_OK\n");
    }
}

#[test]
fn rfc8_utf8_validation_and_roundtrips() {
    let src = r#"
        (defn from-2 [^i32 a ^i32 b] -> bytes
          (let [x (bytes-builder-with-capacity 2)]
            (bytes-builder-push x a)
            (bytes-builder-push x b)
            (bytes-builder-freeze x)))

        (defn from-3 [^i32 a ^i32 b ^i32 c] -> bytes
          (let [x (bytes-builder-with-capacity 3)]
            (bytes-builder-push x a)
            (bytes-builder-push x b)
            (bytes-builder-push x c)
            (bytes-builder-freeze x)))

        (defn from-4 [^i32 a ^i32 b ^i32 c ^i32 d] -> bytes
          (let [x (bytes-builder-with-capacity 4)]
            (bytes-builder-push x a)
            (bytes-builder-push x b)
            (bytes-builder-push x c)
            (bytes-builder-push x d)
            (bytes-builder-freeze x)))

        (defn main []
          ;; Valid round-trips: empty, ASCII, 2/3/4-byte, Unicode boundaries
          (let [s "hello café 안녕 \u{1F600} \u{007F}\u{0080}\u{07FF}\u{0800}\u{D7FF}\u{E000}\u{FFFF}\u{10000}\u{10FFFF}"
                b (bytes-from-str s)]
            (assert (bytes-valid-utf8? (bytes-empty)))
            (assert (= (bytes-to-str (bytes-empty)) ""))
            (assert (bytes-valid-utf8? b))
            (assert (= (bytes-to-str b) s)))

          ;; Overlong encodings
          (assert (not (bytes-valid-utf8? (from-2 192i32 175i32))))          ;; C0 AF
          (assert (not (bytes-valid-utf8? (from-2 193i32 128i32))))          ;; C1 80
          (assert (not (bytes-valid-utf8? (from-3 224i32 128i32 175i32))))   ;; E0 80 AF
          (assert (not (bytes-valid-utf8? (from-3 224i32 159i32 191i32))))   ;; E0 9F BF
          (assert (bytes-valid-utf8? (from-3 224i32 160i32 128i32)))         ;; E0 A0 80 (U+0800)
          (assert (not (bytes-valid-utf8? (from-4 240i32 128i32 128i32 175i32)))) ;; F0 80 80 AF
          (assert (not (bytes-valid-utf8? (from-4 240i32 143i32 191i32 191i32)))) ;; F0 8F BF BF
          (assert (bytes-valid-utf8? (from-4 240i32 144i32 128i32 128i32)))       ;; F0 90 80 80 (U+10000)

          ;; Surrogates U+D800..U+DFFF
          (assert (bytes-valid-utf8? (from-3 237i32 159i32 191i32)))         ;; ED 9F BF (U+D7FF)
          (assert (not (bytes-valid-utf8? (from-3 237i32 160i32 128i32))))   ;; ED A0 80 (U+D800)
          (assert (not (bytes-valid-utf8? (from-3 237i32 191i32 191i32))))   ;; ED BF BF (U+DFFF)

          ;; > U+10FFFF
          (assert (bytes-valid-utf8? (from-4 244i32 143i32 191i32 191i32)))  ;; F4 8F BF BF (U+10FFFF)
          (assert (not (bytes-valid-utf8? (from-4 244i32 144i32 128i32 128i32)))) ;; F4 90 80 80
          (assert (not (bytes-valid-utf8? (from-4 245i32 128i32 128i32 128i32)))) ;; F5 80 80 80

          ;; Truncated / stray continuation / 0xFF
          (assert (not (bytes-valid-utf8? (bytes-slice (bytes-from-str "안") 0 1))))
          (assert (not (bytes-valid-utf8? (bytes-slice (bytes-from-str "안") 0 2))))
          (assert (not (bytes-valid-utf8? (bytes-slice (bytes-from-str "\u{1F600}") 0 3))))
          (assert (not (bytes-valid-utf8? (from-2 194i32 65i32))))           ;; C2 'A'
          (assert (not (bytes-valid-utf8? (from-3 226i32 130i32 65i32))))    ;; E2 82 'A'
          (assert (not (bytes-valid-utf8? (from-4 240i32 159i32 65i32 128i32))))
          (let [b1 (bytes-builder-with-capacity 1)]
            (bytes-builder-push b1 128i32)
            (assert (not (bytes-valid-utf8? (bytes-builder-freeze b1)))))
          (let [b2 (bytes-builder-with-capacity 1)]
            (bytes-builder-push b2 255i32)
            (assert (not (bytes-valid-utf8? (bytes-builder-freeze b2)))))

          (println "UTF8_OK"))
    "#;
    let wat = compile_to_wat(src).expect("compile utf8 validation");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "UTF8_OK\n");
    }
}

#[test]
fn rfc8_bounds_utf8_and_post_freeze_traps() {
    let cases = [
        // bytes out-of-bounds & i64::MAX overflow attempts
        r#"(defn main [] (let [_ (bytes-get (bytes-empty) 0)] nil))"#,
        r#"(defn main [] (let [_ (bytes-get (bytes-from-str "a") -1)] nil))"#,
        r#"(defn main [] (let [_ (bytes-get (bytes-from-str "a") 1)] nil))"#,
        r#"(defn main [] (let [_ (bytes-get-i32-le (bytes-from-str "abc") 0)] nil))"#,
        r#"(defn main [] (let [_ (bytes-get-i32-le (bytes-from-str "abcd") 1)] nil))"#,
        r#"(defn main [] (let [_ (bytes-get-i32-be (bytes-from-str "abcd") 9223372036854775807)] nil))"#,
        r#"(defn main [] (let [_ (bytes-get-i32-be (bytes-from-str "abcd") -1)] nil))"#,
        r#"(defn main [] (let [_ (bytes-get-i64-le (bytes-from-str "1234567") 0)] nil))"#,
        r#"(defn main [] (let [_ (bytes-get-i64-le (bytes-from-str "12345678") 1)] nil))"#,
        r#"(defn main [] (let [_ (bytes-get-i64-be (bytes-from-str "12345678") 9223372036854775807)] nil))"#,
        r#"(defn main [] (let [_ (bytes-get-i64-be (bytes-from-str "12345678") -9223372036854775808)] nil))"#,
        r#"(defn main [] (let [_ (bytes-slice (bytes-from-str "abc") -1 1)] nil))"#,
        r#"(defn main [] (let [_ (bytes-slice (bytes-from-str "abc") 2 1)] nil))"#,
        r#"(defn main [] (let [_ (bytes-slice (bytes-from-str "abc") 0 4)] nil))"#,
        // Invalid UTF-8 in bytes-to-str
        r#"(defn main [] (let [b (bytes-builder-new)] (bytes-builder-push b 255i32) (let [_ (bytes-to-str (bytes-builder-freeze b))] nil)))"#,
        r#"(defn main [] (let [_ (bytes-to-str (bytes-slice (bytes-from-str "안") 0 2))] nil))"#,
        // Negative / overflowing builder capacity & zeroed length
        r#"(defn main [] (let [_ (bytes-builder-with-capacity -1)] nil))"#,
        r#"(defn main [] (let [_ (bytes-builder-with-capacity 2147483648)] nil))"#,
        r#"(defn main [] (let [_ (bytes-builder-zeroed -1)] nil))"#,
        r#"(defn main [] (let [_ (bytes-builder-zeroed 2147483648)] nil))"#,
        // Builder out-of-bounds (including i64::MAX overflow attempt)
        r#"(defn main [] (let [b (bytes-builder-with-capacity 10)] (let [_ (bytes-builder-get b 0)] nil)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 3)] (bytes-builder-set-i32-le b 0 1i32)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 4)] (bytes-builder-set-i32-be b 9223372036854775807 1i32)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 7)] (bytes-builder-set-i64-le b 0 1)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 8)] (bytes-builder-set-i64-be b 9223372036854775807 1)))"#,
        // Every post-freeze operation traps (all 14)
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b) _ (bytes-builder-len b)] nil))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b) _ (bytes-builder-get b 0)] nil))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b)] (bytes-builder-set b 0 1i32)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b)] (bytes-builder-set-i32-le b 0 1i32)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b)] (bytes-builder-set-i32-be b 0 1i32)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b)] (bytes-builder-set-i64-le b 0 1)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b)] (bytes-builder-set-i64-be b 0 1)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b)] (bytes-builder-push b 1i32)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b)] (bytes-builder-push-bytes b (bytes-empty))))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b)] (bytes-builder-push-i32-le b 1i32)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b)] (bytes-builder-push-i32-be b 1i32)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b)] (bytes-builder-push-i64-le b 1)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b)] (bytes-builder-push-i64-be b 1)))"#,
        r#"(defn main [] (let [b (bytes-builder-zeroed 16) _ (bytes-builder-freeze b) _ (bytes-builder-freeze b)] nil))"#,
    ];
    for src in cases {
        let wat = compile_to_wat(src).unwrap_or_else(|e| panic!("failed to compile {src}: {e}"));
        if let Some(out) = run_wat_output_if_wasmtime(&wat) {
            assert!(
                !out.status.success(),
                "expected trap for `{src}`, but it succeeded"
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
fn rfc8_first_class_wrappers_and_collections() {
    let std_option = include_str!("../std/option.wilo");
    let std_vec = include_str!("../std/vec.wilo");
    let std_ordmap = include_str!("../std/ordmap.wilo");
    let src = r#"
        (defn apply1 [f x] (f x))
        (defn apply2 [f x y] (f x y))

        (defn make-byte [^i32 v] -> bytes
          (let [b (bytes-builder-with-capacity 1)]
            (bytes-builder-push b v)
            (bytes-builder-freeze b)))

        (defn main []
          ;; First-class builtin wrappers
          (let [b (bytes-builder-new)
                _ (apply2 bytes-builder-push b 65i32)
                _ (apply2 bytes-builder-push b 66i32)
                xs (apply1 bytes-builder-freeze b)]
            (assert (= (apply1 bytes-len xs) 2))
            (assert (apply1 bytes-valid-utf8? xs)))

          ;; (Vec bytes)
          (let [v0 (as (Vec bytes) (vec-empty))
                v1 (vec-push v0 (make-byte 128i32))
                v2 (vec-push v1 (make-byte 127i32))
                v3 (vec-push v2 (bytes-from-str "hi"))]
            (assert (= (vec-len v3) 3))
            (assert (= (option-unwrap-or (vec-get v3 0) (bytes-empty)) (make-byte 128i32)))
            (assert (= (option-unwrap-or (vec-get v3 2) (bytes-empty)) (bytes-from-str "hi"))))

          ;; (OrdMap bytes i64) with unsigned ordering (0x7F < 0x80 < 0xFF)
          (let [k7f (make-byte 127i32)
                k80 (make-byte 128i32)
                kff (make-byte 255i32)
                m0 (as (OrdMap bytes i64) (ordmap-empty))
                m1 (ordmap-set m0 kff 3)
                m2 (ordmap-set m1 k80 2)
                m3 (ordmap-set m2 k7f 1)]
            (assert (= (ordmap-len m3) 3))
            (assert (= (option-unwrap-or (ordmap-get m3 k7f) -1) 1))
            (assert (= (option-unwrap-or (ordmap-get m3 k80) -1) 2))
            (assert (= (option-unwrap-or (ordmap-get m3 kff) -1) 3))
            (assert (= (option-unwrap-or (ordmap-get m3 (bytes-empty)) -1) -1))
            (match (ordmap-min m3)
              [(Some (tuple k _)) (assert (= k k7f))]
              [(None) (assert false)])
            (match (ordmap-max m3)
              [(Some (tuple k _)) (assert (= k kff))]
              [(None) (assert false)]))

          (println "BYTES_COLL_OK"))
    "#;
    let wat = compile_sources_to_wat(&[
        ("std/option.wilo", std_option),
        ("std/vec.wilo", std_vec),
        ("std/ordmap.wilo", std_ordmap),
        ("app.wilo", src),
    ])
    .unwrap_or_else(|e| panic!("compile failed:\n{}", e.format()));
    assert!(wat.contains("wrap_builtin_bytes_valid_utf8_q"));
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "BYTES_COLL_OK\n");
    }
}

#[test]
fn rfc8_bytes_without_strings_runs_in_wasmtime() {
    let src = r#"
        (defn main []
          (let [b (bytes-builder-new)]
            (bytes-builder-push-i32-le b 42i32)
            (let [xs (bytes-builder-freeze b)]
              (print-i64 (i32->i64 (bytes-get-i32-le xs 0))))))
    "#;
    let wat = compile_to_wat(src).expect("compile bytes without str");
    assert!(!wat.contains("$str"));
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "42");
    }

    let builder_only = r#"
        (defn main []
          (let [b (bytes-builder-zeroed 8)]
            (bytes-builder-set-i64-le b 0 99)
            (print-i64 (bytes-builder-len b))))
    "#;
    let wat2 = compile_to_wat(builder_only).expect("compile builder only");
    assert!(!wat2.contains("$str"));
    assert!(!wat2.contains("$bytes_eq"));
    if let Some(stdout) = run_wat_if_wasmtime(&wat2) {
        assert_eq!(stdout, "8");
    }
}

#[test]
fn rfc11_hash_determinism_wrappers_and_unit_side_effects() {
    let src = r#"
        (defn apply1 [f x] (f x))
        (defn tail-hash [x] (hash x))

        (defn main []
          ;; Determinism & tail calls across all 7 Hash types
          (assert (= (hash 42) (hash 42)))
          (assert (= (hash 42) (tail-hash 42)))
          (assert (!= (hash 0) (hash 1)))
          (assert (!= (hash 1) (hash 2)))
          (assert (= (hash -7i32) (hash -7i32)))
          (assert (= (hash -7i32) (tail-hash -7i32)))
          (assert (!= (hash 0i32) (hash 1i32)))
          (assert (= (hash true) (hash true)))
          (assert (!= (hash true) (hash false)))
          (assert (= (hash \a) (hash \a)))
          (assert (!= (hash \a) (hash \b)))
          (assert (= (hash "hello") (hash (str-concat "hel" "lo"))))
          (assert (= (hash "hello") (tail-hash "hello")))
          (assert (!= (hash "abc") (hash "abd")))
          (assert (= (hash (bytes-from-str "xyz")) (hash (bytes-from-str "xyz"))))
          (assert (= (hash (bytes-empty)) (hash (bytes-from-str ""))))
          (assert (!= (hash (bytes-from-str "a")) (hash (bytes-from-str "b"))))
          ;; Equal byte payloads produce equal hash for str vs bytes (same FNV-1a + SplitMix64)
          (assert (= (hash "abc") (hash (bytes-from-str "abc"))))

          ;; First-class wrapper usage
          (assert (= (apply1 hash 123) (hash 123)))
          (assert (= (apply1 hash 123i32) (hash 123i32)))
          (assert (= (apply1 hash true) (hash true)))
          (assert (= (apply1 hash \Z) (hash \Z)))
          (assert (= (apply1 hash "wilo") (hash "wilo")))
          (assert (= (apply1 hash (bytes-from-str "wilo")) (hash (bytes-from-str "wilo"))))
          (assert (= (apply1 hash (print-char \W)) 0))

          ;; Unit preserves side-effect evaluation order
          (let [h (hash (do (print-char \U) nil))]
            (assert (= h 0)))
          (println "HASH_OK"))
    "#;
    let wat = compile_to_wat(src).expect("compile hash runtime");
    assert!(wat.contains("wrap_builtin_hash__i64"));
    assert!(wat.contains("wrap_builtin_hash__str"));
    assert!(wat.contains("wrap_builtin_hash__unit"));
    assert!(wat.contains("return_call $hash_i64"));
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "WUHASH_OK\n");
    }
}

#[test]
fn rfc11_array_insert_and_remove_runtime_and_traps() {
    let src = r#"
        (defn apply2 [f a b] (f a b))
        (defn apply3 [f a b c] (f a b c))

        (defn main []
          ;; Insert on empty, start, middle, end (primitive i64)
          (let [e (as (array i64) (array))
                a1 (array-insert e 0 20)
                a2 (array-insert a1 0 10)
                a3 (array-insert a2 2 40)
                a4 (array-insert a3 2 30)]
            (assert (= (array-len e) 0))
            (assert (= (array-len a1) 1))
            (assert (= (array-get a1 0) 20))
            (assert (= (array-len a4) 4))
            (assert (= (array-get a4 0) 10))
            (assert (= (array-get a4 1) 20))
            (assert (= (array-get a4 2) 30))
            (assert (= (array-get a4 3) 40))
            ;; Original a2 untouched
            (assert (= (array-len a2) 2))
            (assert (= (array-get a2 1) 20))
            ;; Remove middle, start, end, singleton
            (let [r1 (array-remove a4 1)
                  r2 (array-remove r1 0)
                  r3 (array-remove r2 1)
                  r4 (array-remove r3 0)]
              (assert (= (array-len r1) 3))
              (assert (= (array-get r1 0) 10))
              (assert (= (array-get r1 1) 30))
              (assert (= (array-get r1 2) 40))
              (assert (= (array-len r2) 2))
              (assert (= (array-get r2 0) 30))
              (assert (= (array-len r3) 1))
              (assert (= (array-get r3 0) 30))
              (assert (= (array-len r4) 0))
              ;; Original a4 untouched
              (assert (= (array-len a4) 4))))

          ;; GC reference array (str)
          (let [s0 (array "b" "d")
                s1 (array-insert s0 0 "a")
                s2 (array-insert s1 2 "c")
                s3 (array-remove s2 1)]
            (assert (= (array-get s2 0) "a"))
            (assert (= (array-get s2 1) "b"))
            (assert (= (array-get s2 2) "c"))
            (assert (= (array-get s2 3) "d"))
            (assert (= (array-len s3) 3))
            (assert (= (array-get s3 0) "a"))
            (assert (= (array-get s3 1) "c"))
            (assert (= (array-get s3 2) "d")))

          ;; First-class wrappers
          (let [w1 (apply3 array-insert (array 1 3) 1 2)
                w2 (apply2 array-remove w1 0)]
            (assert (= (array-len w2) 2))
            (assert (= (array-get w2 0) 2))
            (assert (= (array-get w2 1) 3)))

          ;; Unit arrays preserve side effects and lengths
          (let [u0 (as (array unit) (array))
                u1 (array-insert u0 0 (print-char \A))
                u2 (array-insert u1 1 (print-char \B))
                u3 (array-remove u2 0)]
            (assert (= (array-len u0) 0))
            (assert (= (array-len u1) 1))
            (assert (= (array-len u2) 2))
            (assert (= (array-len u3) 1)))

          (println "ARR11_OK"))
    "#;
    let wat = compile_to_wat(src).expect("compile array insert/remove");
    assert!(wat.contains("wrap_builtin_array_insert__i64"));
    assert!(wat.contains("wrap_builtin_array_remove__i64"));
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "ABARR11_OK\n");
    }

    let trap_cases = [
        "(defn main [] (let [_ (array-insert (array 1 2) -1 0)] nil))",
        "(defn main [] (let [_ (array-insert (array 1 2) 3 0)] nil))",
        "(defn main [] (let [_ (array-insert (as (array i64) (array)) 1 0)] nil))",
        "(defn main [] (let [_ (array-insert (array 1 2) 9223372036854775807 0)] nil))",
        "(defn main [] (let [_ (array-remove (array 1 2) -1)] nil))",
        "(defn main [] (let [_ (array-remove (array 1 2) 2)] nil))",
        "(defn main [] (let [_ (array-remove (as (array i64) (array)) 0)] nil))",
        "(defn main [] (let [_ (array-remove (array 1 2) 9223372036854775807)] nil))",
        "(defn main [] (let [_ (array-insert (array nil) -1 nil)] nil))",
        "(defn main [] (let [_ (array-insert (array nil) 2 nil)] nil))",
        "(defn main [] (let [_ (array-remove (array nil) 1)] nil))",
        "(defn main [] (let [_ (array-remove (as (array unit) (array)) 0)] nil))",
    ];
    for case in trap_cases {
        let twat = compile_to_wat(case).unwrap_or_else(|e| panic!("failed to compile {case}: {e}"));
        if let Some(out) = run_wat_output_if_wasmtime(&twat) {
            assert!(
                !out.status.success(),
                "expected bounds trap for `{case}`, but it succeeded"
            );
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                stderr.contains("unreachable"),
                "expected unreachable trap for `{case}`, got:\n{stderr}"
            );
        }
    }
}
