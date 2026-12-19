mod common;

use common::{run_wat_if_wasmtime, run_wat_output_if_wasmtime};
use wilo::verify::{CompileOptions, ObligationKind, VerifyMode, VerifyOptions};
use wilo::{compile_to_wat, compile_to_wat_with_options, expand_to_source, verify_to_report};

#[test]
fn contracts_erased_byte_for_byte_and_polymorphic_check_contracts() {
    let plain = r#"
        (defn max2 [a b]
          (if (>= a b) a b))

        (defn safe-sub-nonneg [^i64 a ^i64 b] -> i64
          (- a b))

        (defn main []
          (print-i64 (+ (safe-sub-nonneg 10 3) (max2 4 9)))
          (println ""))
    "#;

    let contracted = r#"
        (defn max2 [a b]
          (ensures [r]
            (>= r a)
            (>= r b))
          (if (>= a b) a b))

        (defn ^total safe-sub-nonneg [^i64 a ^i64 b] -> i64
          (requires (>= a b) (>= b 0))
          (ensures [res]
            (>= res 0)
            (= (+ res b) a))
          (ensures (>= a b))
          (- a b))

        (defn main []
          (print-i64 (+ (safe-sub-nonneg 10 3) (max2 4 9)))
          (println ""))
    "#;

    let wat_plain = compile_to_wat(plain).expect("plain compile");
    let wat_erased = compile_to_wat(contracted).expect("erased compile");
    assert_eq!(wat_plain, wat_erased);

    let wat_checked = compile_to_wat_with_options(
        contracted,
        &CompileOptions {
            verify_mode: VerifyMode::CheckContracts { strict: true },
        },
    )
    .expect("checked compile");
    assert_ne!(wat_checked, wat_erased);
    if let Some(stdout) = run_wat_if_wasmtime(&wat_checked) {
        assert_eq!(stdout, "16\n");
    }

    let report = verify_to_report(contracted, &VerifyOptions::default()).expect("verify report");
    assert!(
        report
            .obligations
            .iter()
            .any(|o| o.function == "safe-sub-nonneg" && o.kind == ObligationKind::Postcondition)
    );
    assert!(
        report
            .obligations
            .iter()
            .any(|o| o.function == "main" && o.kind == ObligationKind::Precondition)
    );
}

#[test]
fn runtime_contract_checking_traps_order_single_eval_and_unit_return() {
    let check_opts = CompileOptions {
        verify_mode: VerifyMode::CheckContracts { strict: true },
    };

    // Violated `requires` traps BEFORE executing an effectful body
    let bad_req = r#"
        (defn f [^i64 x] -> i64
          (requires (> x 0))
          (println "BODY_RAN")
          x)
        (defn main [] (print-i64 (f -1)))
    "#;
    let wat = compile_to_wat_with_options(bad_req, &check_opts).expect("compile bad_req");
    if let Some(out) = run_wat_output_if_wasmtime(&wat) {
        assert!(!out.status.success(), "violated requires must trap");
        assert!(
            !String::from_utf8_lossy(&out.stdout).contains("BODY_RAN"),
            "body must not execute before requires check"
        );
    }

    // Violated `ensures` traps after body execution
    let bad_ens = r#"
        (defn buggy [^i64 x] -> i64
          (ensures [r] (> r x))
          (- x 1))
        (defn main [] (print-i64 (buggy 5)))
    "#;
    let wat = compile_to_wat_with_options(bad_ens, &check_opts).expect("compile bad_ens");
    if let Some(out) = run_wat_output_if_wasmtime(&wat) {
        assert!(!out.status.success(), "violated ensures must trap");
    }

    // Side-effect count proves body with `ensures` is evaluated exactly once, including `unit` return
    let single_eval = r#"
        (defn emit-once [^i64 x] -> i64
          (ensures [r] (= r (+ x 1)) (> r 0))
          (print-char \X)
          (+ x 1))

        (defn unit-fn [^i64 x] -> unit
          (requires (> x 0))
          (ensures [u] (= u nil))
          (print-char \U))

        (defn main []
          (let [v (emit-once 4)]
            (unit-fn v)
            (print-i64 v)
            (println "")))
    "#;
    let wat = compile_to_wat_with_options(single_eval, &check_opts).expect("compile single_eval");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "XU5\n");
    }
}

#[test]
fn tail_call_preservation_and_letrec_contracts() {
    // Deep tail recursion (200k) with `requires` only succeeds under --check-contracts
    let tail_req = r#"
        (defn countdown [^i64 n ^i64 acc] -> i64
          (requires (>= n 0))
          (if (= n 0)
            acc
            (countdown (- n 1) (+ acc 1))))

        (defn main []
          (letrec [local-cd (fn [^i64 n ^i64 acc] -> i64
                              (requires (>= n 0))
                              (if (= n 0) acc (local-cd (- n 1) (+ acc 1))))]
            (print-i64 (+ (countdown 200000 0) (local-cd 200000 0)))
            (println "")))
    "#;
    let wat_checked = compile_to_wat_with_options(
        tail_req,
        &CompileOptions {
            verify_mode: VerifyMode::CheckContracts { strict: true },
        },
    )
    .expect("compile tail_req");
    assert!(wat_checked.contains("return_call"));
    if let Some(stdout) = run_wat_if_wasmtime(&wat_checked) {
        assert_eq!(stdout, "400000\n");
    }

    // Same deep tail recursion with `ensures` succeeds in Erased mode
    let tail_ens = r#"
        (defn countdown [^i64 n ^i64 acc] -> i64
          (requires (>= n 0))
          (ensures [r] (>= r acc))
          (if (= n 0)
            acc
            (countdown (- n 1) (+ acc 1))))

        (defn main []
          (print-i64 (countdown 200000 0))
          (println ""))
    "#;
    let wat_erased = compile_to_wat(tail_ens).expect("compile tail_ens erased");
    assert!(wat_erased.contains("return_call"));
    if let Some(stdout) = run_wat_if_wasmtime(&wat_erased) {
        assert_eq!(stdout, "200000\n");
    }
}

#[test]
fn contract_diagnostics_and_macro_hygiene() {
    // Non-bool requires rejected
    let bad_ty = r#"
        (defn f [^i64 x] -> i64
          (requires (+ x 1))
          x)
        (defn main [] (print-i64 (f 1)))
    "#;
    assert_eq!(compile_to_wat(bad_ty).unwrap_err().stage, "type");

    // Missing body after contracts rejected
    let no_body = r#"
        (defn f [^i64 x] -> i64
          (requires (> x 0)))
        (defn main [] nil)
    "#;
    assert_eq!(compile_to_wat(no_body).unwrap_err().stage, "parse");

    // Effectful call inside contract rejected
    let impure = r#"
        (defn f [^i64 x] -> i64
          (requires (do (println "side") (> x 0)))
          x)
        (defn main [] (print-i64 (f 1)))
    "#;
    assert_eq!(compile_to_wat(impure).unwrap_err().stage, "effects");

    // `requires` in expression position rejected
    let expr_pos = r#"
        (defn main []
          (let [x (requires true)] nil))
    "#;
    assert_eq!(compile_to_wat(expr_pos).unwrap_err().stage, "parse");

    // Macro generating letrec with `(ensures [r] ...)` does not capture caller variable named `r`
    let macro_src = r#"
        (defmacro with-nonneg-fn [fname arg expr]
          (letrec [fname (fn [^i64 arg] -> i64
                           (ensures [r] (>= r 0) (= r expr))
                           expr)]
            (fname 10)))

        (defn main []
          (let [r 42]
            (print-i64 (with-nonneg-fn add-r x (+ x r)))
            (println "")))
    "#;
    let expanded = expand_to_source(macro_src).expect("expand macro with contract");
    let wat = compile_to_wat_with_options(
        &expanded,
        &CompileOptions {
            verify_mode: VerifyMode::CheckContracts { strict: true },
        },
    )
    .expect("compile expanded contract macro");
    if let Some(stdout) = run_wat_if_wasmtime(&wat) {
        assert_eq!(stdout, "52\n");
    }
}
