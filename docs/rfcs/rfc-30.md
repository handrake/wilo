# RFC-30: Tail-Recursive `letrec` Loop Invariants and Contracts

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-3 (`docs/rfcs/rfc-3.md`), RFC-14 (`docs/rfcs/rfc-14.md`), RFC-19 (`docs/rfcs/rfc-19.md`), RFC-29 (`docs/rfcs/rfc-29.md`)
- **Target:** Loop-style `(requires ...)`, `(ensures [res] ...)`, `(invariant ...)`, and `(decreases ...)` clauses on `letrec` bindings, inductive VC generation without unrolling, and full erasure preserving WasmGC `return_call` / `return_call_ref`

---

## 1. Summary

Wilo has no imperative `while` or `for` loops. Idiomatic iteration—such as array folds, binary searches, slice scans, and HAMT/AVL traversals—is expressed as tail-recursive local functions inside `letrec` (RFC-3), capturing immutable outer bindings like `n`, `arr`, or `target` and compiling to zero-allocation WasmGC tail calls (`return_call` / `return_call_ref`).

Without dedicated `letrec` contracts, verifying any iterative Wilo function forces developers to either lift every inner loop into a top-level `defn` (threading all captured variables as noisy extra parameters) or rely on bounded SMT unrolling (incomplete for arbitrary array lengths `n`).

RFC-30 extends `letrec` bindings with modular verification contracts:

1. **`(invariant ...)` & `(requires ...)`:** Preconditions / loop invariants established at the initial call site and preserved across every recursive call inside the `letrec` group.
2. **`(ensures [res] ...)`:** Exit postcondition proved at every non-recursive return path of the `letrec` binding and assumed at every call site in the `letrec` body (and in non-tail recursive positions).
3. **`(decreases ...)`:** Well-founded loop variant (RFC-29) proving loop termination.
4. **Captured lexical scope:** Outer immutable bindings (`let` variables, enclosing `defn` parameters, and enclosing `if`/`match` path assumptions) remain directly in scope inside all `letrec` contract clauses—zero parameter threading required.
5. **Zero-cost erasure & tail-call preservation:** All contract clauses are stripped prior to `src/lower/`, guaranteeing identical WasmGC closure layouts and `return_call` / `return_call_ref` emission.

### Goals
- Verify arbitrary-length `letrec` loops in O(1) SMT queries (base case + inductive step + exit postcondition + termination) without bounded unrolling.
- Support both single-binding tail loops (`(letrec [loop (fn [i acc] ...)] (loop 0 0))`) and mutually recursive `letrec` groups (`even?`/`odd?`, state machines).
- Preserve Wilo's clean functional style: captured outer bindings stay immutable and implicitly framed (no imperative `modifies` clauses needed!).
- Guarantee that adding contracts never breaks `return_call` / `return_call_ref` tail-call optimization.

### Non-Goals
- Automatic loop invariant synthesis / Houdini / CHC inference (developers write explicit invariants; simple array-bounds invariants may be assisted by RFC-35 refinements).
- Allowing `letrec`-bound closures that escape (are returned or stored in a data structure) to rely on `(invariant ...)` without RFC-34 higher-order contracts (escaping `letrec` closures use `(requires ...)` / `(ensures ...)` via RFC-34).

---

## 2. Language Surface

### 2.1 Grammar Extension

RFC-3 defines `letrec` as `(letrec [name1 (fn [params...] body...) ...] body...)`. RFC-30 allows optional contract clauses immediately after the parameter vector (and optional `-> RetType`) of any `letrec`-bound `fn`:

```clojure
(letrec [loop (fn [^i64 i ^i64 acc] -> i64
                (invariant (<= 0 i) (<= i n))
                (invariant (= acc (sum-prefix a i)))
                (ensures [res] (= res (sum-prefix a n)))
                (decreases (- n i))
                (if (= i n)
                  acc
                  (loop (+ i 1) (+ acc (array-get a i)))))]
  (loop 0 0))
```

### 2.2 Clause Semantics & Desugaring

| Clause | Role on `letrec` Binding `f` | Shorthand / Relationship |
| :--- | :--- | :--- |
| `(invariant p1 ...)` | Must hold on **every** call to `f` (initial entry from `letrec` body and every recursive call) | Semantic synonym for `(requires p1 ...)` on a `letrec` binding; provided for loop readability |
| `(requires p1 ...)` | Same as `(invariant ...)` on `letrec` | May be combined with `(invariant ...)`; all predicates are conjoined |
| `(ensures [res] q1 ...)` | Must hold whenever `f` returns a value `res` | Assumed by callers of `f` after `f` returns |
| `(decreases e1 ...)` | Must strictly decrease across every intra-`letrec` recursive call edge | Checked via RFC-29 lexicographic order |

*Why are no frame (`modifies`) clauses needed?* Because Wilo is purely immutable: every outer variable captured by `loop` (`a`, `n`, `key`, etc.) has a single fixed logical value across the entire execution of the `letrec` block. Any fact known in the enclosing path condition `Γ_outer` (such as `(>= n 0)` or `(= n (array-len a))`) is automatically invariant across every iteration!

### 2.3 Escaping vs. Non-Escaping `letrec` Bindings
- **Non-escaping (loop) `letrec` (the common case):** All bindings are only called directly in operator position `(loop ...)` within the `letrec` bindings and body.
- **Escaping `letrec`:** If a binding is passed as a first-class value, returned, or stored in a tuple/record/array, its contract is checked as a closure specification under RFC-34 (and `(invariant ...)` is discouraged via lint `W-VERIFY-012` in favor of `(requires ...)`).

---

## 3. Verification Condition Generation (`src/verify/vcgen.rs`)

Consider a `letrec` group with bindings `f_1, ..., f_m` inside enclosing path condition `Γ_outer` (containing the enclosing `defn`'s `requires`, prior `let` equalities, and enclosing branch conditions):

```text
Γ_outer ⊢ (letrec [f_1 (fn [x_1] (invariant I_1) (ensures [r] E_1) (decreases D_1) body_1)
                   ...
                   f_m (fn [x_m] (invariant I_m) (ensures [r] E_m) (decreases D_m) body_m)]
            main_body)
```

`vcgen.rs` decomposes this into **four clean, independent VC families** without unrolling:

### 3.1 Modular Call Rule (Used Both Inside `body_i` and `main_body`)
Whenever a call `(f_j arg_j)` occurs under current path condition `Γ`:
1. **Entry / Preservation VC:** Assert `Γ ⊢ I_j[x_j := arg_j]`.
   - When the call is in `main_body`, this proves the **base case** (loop invariant holds on entry).
   - When the call is in `body_i`, this proves the **inductive step** (loop invariant is preserved).
2. **Termination VC (intra-`letrec` calls only):** If `f_i` and `f_j` are in the same local SCC of the `letrec` group, emit `Γ ⊢ D_j[x_j := arg_j] ≺_lex D_i` (RFC-29).
3. **Result Assumption:** Bind a fresh SMT constant `ret` with assumption `E_j[x_j := arg_j, r := ret]`.
   - **Tail-call shortcut:** If `(f_j arg_j)` is in tail position of `body_i`, checking `E_i[r := ret]` under `E_j[x_j := arg_j, r := ret]` is immediate (and trivially true when `f_i == f_j` and `E_i` does not depend on changing parameters, e.g., `(= res (sum-prefix a n))`).

### 3.2 Body Proof (Inductive Step + Exit Postcondition)
For each binding `f_i`:
- Start a fresh VC branch assuming `Γ_outer ∧ I_i(x_i)` (note: `Γ_outer` is preserved intact because captured bindings are immutable).
- Verify all safety VCs (array bounds, division by zero, integer overflow) and recursive call VCs in `body_i`.
- On every return path yielding value `v`, prove `E_i[r := v]`.
  - On base/exit paths (no recursive call), this proves the **loop exit postcondition**.
  - On tail-recursive paths `(f_j arg_j)`, this proves `E_j[x_j := arg_j, r := ret] ==> E_i[r := ret]`.

### 3.3 Main Body Proof
In `main_body`, `vcgen.rs` continues under `Γ_outer` using only the contracts `(I_j, E_j)` of `f_1, ..., f_m`—never inspecting `body_j` again.

### 3.4 Soundness of Captured Mutable `bytes-builder` (RFC-8)
If a `letrec` captures a `bytes-builder` (which is locally mutable before `bytes-builder-freeze`), `src/verify/vcgen.rs` rejects `^pure` / implicit framing on `bytes-builder` bindings in RFC-30 (deferred to effect/builder-state specs in Phase 2/Phase 4) and emits diagnostic `E-VERIFY-031` rather than unsoundly assuming a mutated `bytes-builder` is unchanged.

---

## 4. Erasure & Tail-Call Preservation

Wilo's WasmGC tail-call guarantee (`return_call` for direct calls, `return_call_ref` for `letrec` closures) is an architectural invariant.

1. Contract clauses (`invariant`, `requires`, `ensures`, `decreases`) live as metadata fields on `ast::LetRecBinding` and `TypedLetRecBinding`, never as runtime statements inside `body`.
2. Any proof-only expressions inside `body` (`assert-proof`, `assert-by`, `let-ghost`, lemma calls from RFC-31) are erased in `src/verify/erase.rs` **before** `src/lower/` runs tail-position analysis (`in_tail_pos`).
3. Consequently, a tail call `(loop (+ i 1) ...)` followed by nothing—or preceded by ghost proof hints—remains in exact tail position in `src/lower/` and emits `return_call` / `return_call_ref` identically to an unannotated `letrec`.

---

## 5. Compiler Module Impacts

1. **`src/ast.rs` & `src/parser.rs`:** Add `contracts: ContractBlock` (`requires`, `invariants`, `ensures`, `decreases`) to `LetRecBinding`. Parse optional contract clauses after `fn` params/return type inside `letrec`.
2. **`src/typecheck/infer.rs`:** Typecheck `letrec` contract clauses in spec mode with both outer lexical scope and the binding's own parameters in scope (and `res` bound to the return type in `ensures`).
3. **`src/verify/termination.rs`:** Run local SCC analysis (`tarjan_sccs`) on each `letrec` binding group to check intra-`letrec` `(decreases ...)` obligations.
4. **`src/verify/vcgen.rs`:** Implement modular `letrec` VC splitting (base entry, inductive step, exit postcondition, tail-call postcondition chaining) while propagating immutable `Γ_outer`.
5. **`src/verify/erase.rs`:** Strip `LetRecBinding.contracts` before `src/lower/`.

---

## 6. End-to-End Example

```clojure
;; Verified binary search using tail-recursive `letrec` (zero unrolling, O(log n) tail calls)
;; Run verification: wilo verify examples/bsearch_verified.wilo
;; Run executable:   wilo run examples/bsearch_verified.wilo

(defspec sorted? [^(array i64) a] -> bool
  (forall [^i64 i ^i64 j]
    (==> (and (<= 0 i) (< i j) (< j (array-len a)))
         (<= (array-get a i) (array-get a j)))))

(defn ^total binary-search [^(array i64) a ^i64 key] -> i64
  (requires (sorted? a))
  (ensures [idx]
    (and (<= -1 idx) (< idx (array-len a))
         (==> (>= idx 0) (= (array-get a idx) key))
         (==> (= idx -1)
              (forall [^i64 k]
                (==> (and (<= 0 k) (< k (array-len a)))
                     (!= (array-get a k) key))))))
  (let [n (array-len a)]
    (letrec [search (fn [^i64 lo ^i64 hi] -> i64
                      (invariant (<= 0 lo) (<= lo hi) (<= hi n))
                      (invariant (forall [^i64 k]
                                   (==> (and (<= 0 k) (< k lo))
                                        (< (array-get a k) key))))
                      (invariant (forall [^i64 k]
                                   (==> (and (<= hi k) (< k n))
                                        (> (array-get a k) key))))
                      (ensures [res]
                        (and (<= -1 res) (< res n)
                             (==> (>= res 0) (= (array-get a res) key))
                             (==> (= res -1)
                                  (forall [^i64 k]
                                    (==> (and (<= 0 k) (< k n))
                                         (!= (array-get a k) key))))))
                      (decreases (- hi lo))
                      (if (= lo hi)
                        -1
                        (let [mid (+ lo (/ (- hi lo) 2))
                              v   (array-get a mid)]
                          (if (= v key)
                            mid
                            (if (< v key)
                              (search (+ mid 1) hi)
                              (search lo mid))))))]
      (search 0 n))))

(defn main []
  (let [a (array 2 5 9 14 27 42)]
    (assert (= (binary-search a 14) 3))
    (assert (= (binary-search a 10) -1))
    (println "RFC30_OK")))
```

Notice how `a`, `key`, and `n` are captured immutably from the outer scope, `mid` is proven overflow-free and in bounds (`0 <= mid < n`), `(- hi lo)` strictly decreases on both branches, and the compiled WasmGC loop executes purely via `return_call_ref` with zero heap allocation per iteration.

---

## 7. Verification Strategy

1. **VC generation & solver tests (`tests/verify_letrec.rs`):**
   - Verified binary search, linear array sum, reverse-with-accumulator, and mutually recursive `letrec` state machines.
   - Negative tests catching:
     - Invariant failing on initial entry (base case failure).
     - Invariant failing on recursive call (inductive step failure).
     - Exit postcondition not implied by invariant + exit guard.
     - Missing or non-decreasing `(decreases ...)` on a `^total` function's `letrec`.
     - Captured `bytes-builder` mutation rejected with `E-VERIFY-031`.
2. **Tail-call & WAT invariance tests:**
   - Assert generated `.wat` for `binary-search` contains `return_call` / `return_call_ref` and is byte-for-byte identical when contracts are stripped.
   - Run `examples/bsearch_verified.wilo` via `wasmtime` and verify `RFC30_OK`.
