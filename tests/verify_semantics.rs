mod common;

use common::{run_wat_if_wasmtime, run_wat_output_if_wasmtime};
use wilo::verify::{ObligationKind, VerifyOptions};
use wilo::{compile_to_wat, verify_to_report};

#[test]
fn operational_semantics_boundary_valid_inputs_never_trap() {
    let src = r#"
        (defn main []
          ;; i64::MIN % -1 == 0 and i32::MIN % -1 == 0 (Wasm rem_s never traps on MIN % -1)
          (assert (= (% -9223372036854775808 -1) 0))
          (assert (= (% -2147483648i32 -1i32) 0i32))
          ;; Wrapping abs(MIN) == MIN
          (assert (= (abs -9223372036854775808) -9223372036854775808))
          ;; Shift masking modulo bit width (shl 1 64 == 1, shl 1i32 32i32 == 1i32)
          (assert (= (shl 1 64) 1))
          (assert (= (shl 1i32 32i32) 1i32))
          ;; Saturating float-to-int conversions (NaN -> 0, overflow -> MAX/MIN)
          (let [nan (/ 0.0 0.0)
                pos-inf (/ 1.0 0.0)
                neg-inf (/ -1.0 0.0)]
            (assert (= (f64->i64 nan) 0))
            (assert (= (f64->i64 pos-inf) 9223372036854775807))
            (assert (= (f64->i64 neg-inf) -9223372036854775808)))
          ;; Valid Unicode scalar boundaries around surrogate gap (0xD7FF, 0xE000)
          (assert (= (char->i32 (i32->char 55295i32)) 55295i32))
          (assert (= (char->i32 (i32->char 57344i32)) 57344i32))
          ;; Multi-byte bytes-get-i64-le at exact boundary len - 8
          (let [b (bytes-from-str "ABCDEFGH")]
            (assert (= (bytes-len b) 8))
            (assert (!= (bytes-get-i64-le b 0) 0)))
          ;; array-insert at exact end index `len`
          (let [xs (array-insert (array 1 2) 2 3)]
            (assert (= (array-len xs) 3))
            (assert (= (array-get xs 2) 3)))
          (println "SEMANTICS_VALID_OK"))
    "#;
    let wat = compile_to_wat(src).expect("compile boundary-valid semantics");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "SEMANTICS_VALID_OK\n");
    }
}

#[test]
fn operational_semantics_boundary_violations_trap_in_wasmtime() {
    let cases = [
        // Integer division traps: MIN / -1 and div-by-zero
        r#"(defn main [] (let [_ (/ -9223372036854775808 -1)] nil))"#,
        r#"(defn main [] (let [_ (/ -2147483648i32 -1i32)] nil))"#,
        r#"(defn main [] (let [_ (/ 1 0)] nil))"#,
        r#"(defn main [] (let [_ (% 1 0)] nil))"#,
        // Invalid Unicode scalar values (surrogate 0xD800, > 0x10FFFF)
        r#"(defn main [] (let [_ (i32->char 55296i32)] nil))"#,
        r#"(defn main [] (let [_ (i32->char 1114112i32)] nil))"#,
        // Bytes bounds including i64::MAX offset overflow guard
        r#"(defn main [] (let [_ (bytes-get-i64-le (bytes-from-str "ABCDEFGH") 9223372036854775807)] nil))"#,
        r#"(defn main [] (let [_ (bytes-get-i32-be (bytes-from-str "ABCD") 1)] nil))"#,
        // Array insert out-of-bounds (len + 1)
        r#"(defn main [] (let [_ (array-insert (array 1 2) 3 99)] nil))"#,
        // str-slice bounds
        r#"(defn main [] (let [_ (str-slice "abc" 0 4)] nil))"#,
    ];

    for src in cases {
        let wat = compile_to_wat(src).unwrap_or_else(|e| panic!("failed to compile {src}: {e}"));
        if let Some(out) = run_wat_output_if_wasmtime(&wat) {
            assert!(
                !out.status.success(),
                "expected trap for `{src}`, but execution succeeded"
            );
        }
    }
}

#[test]
fn rfc18_end_to_end_header_and_ascii_prefix_safety_obligations() {
    let src = r#"
        (defn ^total read-header-len [^bytes buf ^i64 off] -> i64
          (requires
            (<= 0 off)
            (<= (+ (i64->int off) 12) (i64->int (bytes-len buf))))
          (let [magic (bytes-get-i32-be buf off)
                plen (bytes-get-i64-be buf (+ off 4))]
            (if (= magic 1464421455i32)
              plen
              -1)))

        (defn ^total safe-ascii-prefix [^str s] -> str
          (requires
            (> (str-len s) 0)
            (< (str-byte-at s 0) 128i32)
            (==> (> (str-len s) 1)
                 (!= (bit-and (str-byte-at s 1) 192i32) 128i32)))
          (str-slice s 0 1))

        (defn main []
          (let [b (bytes-builder-zeroed 12)]
            (bytes-builder-set-i32-be b 0 1464421455i32)
            (bytes-builder-set-i64-be b 4 77)
            (let [buf (bytes-builder-freeze b)]
              (print-i64 (read-header-len buf 0))
              (print-char \space)
              (println (safe-ascii-prefix "Wilo")))))
    "#;

    let report = verify_to_report(src, &VerifyOptions::default()).expect("verify report");
    let header_safety: Vec<&str> = report
        .obligations
        .iter()
        .filter(|o| o.function == "read-header-len" && o.kind == ObligationKind::SafetyTrapFree)
        .map(|o| o.label.as_str())
        .collect();
    assert_eq!(header_safety, vec!["bytes_bounds", "bytes_bounds"]);

    let prefix_safety: Vec<&str> = report
        .obligations
        .iter()
        .filter(|o| o.function == "safe-ascii-prefix" && o.kind == ObligationKind::SafetyTrapFree)
        .map(|o| o.label.as_str())
        .collect();
    assert_eq!(prefix_safety, vec!["str_bounds", "str_utf8_boundary"]);

    let wat = compile_to_wat(src).expect("compile rfc18 end-to-end");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "77 W\n");
    }
}
