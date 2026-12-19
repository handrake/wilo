# RFC-37: Ghost Mathematical Models (`Seq`, `Map`, `Set`) and Representation Abstraction (`defmodel`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-16 (`docs/rfcs/rfc-16.md`), RFC-17 (`docs/rfcs/rfc-17.md`), RFC-23 (`docs/rfcs/rfc-23.md`), RFC-27 (`docs/rfcs/rfc-27.md`)
- **Target:** Built-in ghost mathematical collection sorts `(Seq a)`, `(Map k v)`, and `(Set a)` with extensional SMT-LIB2 encodings, `std/spec.wilo` ghost library surface, and `(defmodel ...)` representation abstraction (`@x` / `(model x)`) decoupling client proofs from internal data structure layouts

---

## 1. Summary

Wilo's persistent standard library collections—32-way bit-partitioned `(Vec a)` (RFC-6), AVL-tree `(OrdMap k v)` (RFC-7), and 32-way bitmap-compressed HAMT `(HashMap k v)` (RFC-11)—hide complex tree invariants behind simple functional APIs. If client proofs had to reason directly over `VecNode`, `OrdNode`, or `HashNode` constructors, verification would break encapsulation, leak internal rebalancing details, and overwhelm the SMT solver with irrelevant quantifier instantiations.

RFC-37 introduces two tightly coupled verification primitives:

1. **Ghost mathematical collection sorts (`(Seq a)`, `(Map k v)`, `(Set a)`):** Purely mathematical, unbounded-index specification types that exist solely during `wilo verify` and are 100% erased before `src/lower/`. They ship with built-in extensional SMT-LIB2 encodings and standard helper lemmas in `std/spec.wilo` (realized in full in RFC-43).
2. **Representation abstraction (`defmodel` and `@x` / `(model x)`):** A declaration binding a concrete Wilo type (such as `Vec`, `OrdMap`, `HashMap`, or a user-defined record/ADT) to its abstract mathematical model. Inside contracts and lemmas, `@x` (desugaring to `(model x)`) projects a runtime value into its abstract `Seq`/`Map`/`Set` view. Client proofs depend **only** on the abstract postconditions of the container API, completely decoupled from internal tree/trie layouts.

### Goals
- Provide built-in ghost sorts `(Seq a)`, `(Map k v)`, and `(Set a)` with total, overflow-free `int`-indexed operations (avoiding `i64` wrap-around noise in abstract specs).
- Encode `Seq`, `Map`, and `Set` extensionally in SMT-LIB2 with carefully crafted triggers that prevent quantifier matching loops.
- Allow any concrete type to define an opaque-by-default mathematical model via `(defmodel ...)` while automatically providing built-in models for `(array a)`, `bytes`, and `str`.
- Preserve Wilo's **zero runtime overhead** and **zero external Rust dependencies** invariants: ghost sorts and `defmodel` declarations never reach `src/lower/` or `src/emit_wat/`.

### Non-Goals
- Runtime execution or compilation of `Seq`, `Map`, or `Set` values to WasmGC (they are strictly ghost-only).
- Multiple independent models per concrete type (use named `defspec` projection functions when secondary views such as key multisets are needed).
- Full standard-library proof suites for `Vec`, `OrdMap`, and `HashMap` (realized in RFC-43 atop RFC-37).

---

## 2. Ghost Mathematical Collection Sorts (`Seq`, `Map`, `Set`)

### 2.1 Ghost-Only Typing Discipline
`(Seq a)`, `(Map k v)`, and `(Set a)` are recognized as built-in parameterized ghost types in `src/types.rs` (`Type::GhostSeq`, `Type::GhostMap`, `Type::GhostSet`).

- They are permitted in `defspec`, `deflemma`, `defmodel`, `requires`, `ensures`, `invariant`, `assert-by`, `calc`, `ghost` parameters, and `let-ghost` bindings.
- Referring to `(Seq a)`, `(Map k v)`, or `(Set a)` or any `seq-*`/`map-*`/`set-*` operation in non-ghost runtime code is rejected at typecheck time.
- Unlike runtime `OrdMap` or `HashMap`, ghost `(Map k v)` and `(Set a)` require **no** `Ord` or `Hash` constraint on keys/elements: they use SMT logical equality (`=`) over any concrete or ghost sort, including compound records and ADTs.

### 2.2 Built-in Operations (`std/spec.wilo` Surface)

#### Finite Sequences `(Seq a)`
| Operation | Ghost Signature | Semantics |
| :--- | :--- | :--- |
| `seq-empty` | `forall a. (fn [] (Seq a))` | Empty sequence (`len == 0`) |
| `seq-len` | `forall a. (fn [(Seq a)] int)` | Mathematical length (`>= 0`) |
| `seq-get` | `forall a. (fn [(Seq a) int] a)` | Element at `i` (underspecified if `i < 0` or `i >= len`) |
| `seq-set` | `forall a. (fn [(Seq a) int a] (Seq a))` | Sequence with index `i` updated to `v` (`0 <= i < len`) |
| `seq-push` | `forall a. (fn [(Seq a) a] (Seq a))` | Appends `v` at index `len` (`len' == len + 1`) |
| `seq-slice` | `forall a. (fn [(Seq a) int int] (Seq a))` | Subsequence `[lo, hi)` (`0 <= lo <= hi <= len`) |
| `seq-concat` | `forall a. (fn [(Seq a) (Seq a)] (Seq a))` | Concatenation (`len' == len1 + len2`) |
| `seq-const` | `forall a. (fn [int a] (Seq a))` | Sequence of length `n >= 0` filled with `v` |
| `seq-eq?` | `forall a. (fn [(Seq a) (Seq a)] bool)` | Extensional equality (identical to `=` on `Seq`) |

#### Finite Maps `(Map k v)`
| Operation | Ghost Signature | Semantics |
| :--- | :--- | :--- |
| `map-empty` | `forall k v. (fn [] (Map k v))` | Empty map (`len == 0`, no keys present) |
| `map-contains?` | `forall k v. (fn [(Map k v) k] bool)` | `true` iff `k` is in domain of `m` |
| `map-get` | `forall k v. (fn [(Map k v) k] (Option v))` | `(Some v)` if `k -> v` in `m`, else `(None)` |
| `map-set` | `forall k v. (fn [(Map k v) k v] (Map k v))` | Updates `k -> v` (`len` increments iff `k` was absent) |
| `map-remove` | `forall k v. (fn [(Map k v) k] (Map k v))` | Removes `k` (`len` decrements iff `k` was present) |
| `map-len` | `forall k v. (fn [(Map k v)] int)` | Finite cardinality (`>= 0`) |
| `map-dom` | `forall k v. (fn [(Map k v)] (Set k))` | Domain key set (`(set-in? (map-dom m) k) <=> (map-contains? m k)`) |

#### Sets `(Set a)`
| Operation | Ghost Signature | Semantics |
| :--- | :--- | :--- |
| `set-empty` | `forall a. (fn [] (Set a))` | Empty set (`len == 0`) |
| `set-in?` | `forall a. (fn [(Set a) a] bool)` | Membership predicate `x ∈ s` |
| `set-insert` | `forall a. (fn [(Set a) a] (Set a))` | Returns `s ∪ {x}` |
| `set-remove` | `forall a. (fn [(Set a) a] (Set a))` | Returns `s \ {x}` |
| `set-union` | `forall a. (fn [(Set a) (Set a)] (Set a))` | Set union `s1 ∪ s2` |
| `set-inter` | `forall a. (fn [(Set a) (Set a)] (Set a))` | Set intersection `s1 ∩ s2` |
| `set-diff` | `forall a. (fn [(Set a) (Set a)] (Set a))` | Set difference `s1 \ s2` |
| `set-subset?` | `forall a. (fn [(Set a) (Set a)] bool)` | Subset predicate `s1 ⊆ s2` |
| `set-len` | `forall a. (fn [(Set a)] int)` | Cardinality for finite sets (`>= 0`) |

---

## 3. Extensional SMT-LIB2 Encodings (`src/verify/smt/`)

To avoid relying on non-standard solver-specific sequence theories (whose performance and completeness vary widely between Z3 and CVC5), `src/verify/smt/` encodes all three sorts using standard **SMT-LIB2 arrays (`AUFLIA`) + algebraic datatypes**, instantiated per concrete element sort by `src/verify/poly.rs`.

### 3.1 `Seq` Encoding
For each monomorphized element sort `T`, emit:
```smt2
(declare-datatype Seq_T ((mk-seq-T (seq-len-T Int) (seq-arr-T (Array Int T)))))
```
- **Invariant axiom:** `(forall ((s Seq_T)) (>= (seq-len-T s) 0))` (triggered on `(seq-len-T s)`).
- **Operations:**
  - `(seq-get-T s i)` lowers directly to `(select (seq-arr-T s) i)`.
  - `(seq-set-T s i v)` lowers to `(mk-seq-T (seq-len-T s) (store (seq-arr-T s) i v))`.
  - `(seq-push-T s v)` lowers to `(mk-seq-T (+ (seq-len-T s) 1) (store (seq-arr-T s) (seq-len-T s) v))`.
  - `(seq-slice-T s lo hi)` and `(seq-concat-T s1 s2)` are uninterpreted functions axiomatized by length and elementwise `seq-get-T` rules triggered on `(seq-get-T (seq-slice-T s lo hi) i)` and `(seq-get-T (seq-concat-T s1 s2) i)`.
- **Extensionality (guarded by trigger):** Two `Seq_T` values can have identical `0..len` elements while differing at out-of-bounds indices in `seq-arr-T`. Therefore Wilo defines a canonical `seq-eq-T` predicate (used whenever `=` compares two `Seq` values):
  ```smt2
  (define-fun seq-eq-T ((a Seq_T) (b Seq_T)) Bool
    (and (= (seq-len-T a) (seq-len-T b))
         (forall ((i Int))
           (=> (and (<= 0 i) (< i (seq-len-T a)))
               (= (select (seq-arr-T a) i) (select (seq-arr-T b) i))))))
  ```
  Plus a Skolemized extensionality lemma `(seq-ext a b)` in `std/spec.wilo` so solvers only instantiate extensionality when proving equality goals rather than matching every pair of sequences in context.

### 3.2 `Map` and `Set` Encodings
- **`(Map k v)`:** Represented as a pair `(map-len : Int, map-arr : (Array K (Option V)))` (using a dedicated ghost `MapOpt_V` datatype so `Map` works even in files that do not import `std/option.wilo`).
  - `map-empty` uses `((as const (Array K MapOpt_V)) MapNone)` and `len = 0`.
  - `map-set` updates via `(store arr k (MapSome v))` and sets `len' = (ite (= (select arr k) MapNone) (+ len 1) len)`.
  - `map-remove` updates via `(store arr k MapNone)` and sets `len' = (ite (= (select arr k) MapNone) len (- len 1))`.
  - Because `Array` in SMT-LIB2 is already extensional (`(forall k. select a k = select b k) => a = b`), `map-set` / `map-remove` commutativity and idempotence discharge automatically in microseconds without user lemmas!
- **`(Set a)`:** Represented as `(Array T Bool)` with an uninterpreted finite cardinality function `set-len-T` axiomatized on `set-empty`, `set-insert`, `set-remove`, and disjoint `set-union`. Set operations (`set-union`, `set-inter`, `set-diff`) lower directly to SMT-LIB2 array `map` combinators (or triggered pointwise axioms where `map` is unavailable).

---

## 4. Representation Abstraction (`defmodel` and `@x`)

### 4.1 Syntax
```clojure
(defmodel TypeName [type-params...] -> SpecType
  (model-fn [x] <ghost-spec-expr>))
```
- `TypeName` must be a `defrecord` or `deftype` in scope; each type may have at most one `defmodel`.
- Inside any specification expression (`requires`, `ensures`, `invariant`, `defspec`, `deflemma`, `assert-by`, `calc`), **`@x`** is parsed as syntactic sugar for **`(model x)`**.
- Built-in types come with predefined compiler models:
  - `(array a)` → `(Seq a)` (`(seq-len @arr) == (array-len arr)`, `(seq-get @arr i) == (array-get arr i)`)
  - `bytes` → `(Seq i32)` (every element satisfies `0 <= b <= 255`)
  - `str` → `(Seq i32)` (UTF-8 byte sequence)

### 4.2 Abstraction Boundary & Encapsulation
To prevent internal representation details from leaking into client VCs:

1. **Opaque outside the defining file/module:** When verifying a client function that calls `ordmap-set` or `vec-push`, `src/verify/vcgen.rs` treats `(model x)` (`@x`) as an **uninterpreted projection function** governed solely by the public contracts of `OrdMap`/`Vec` (e.g., `(ensures [res] (= @res (map-set @m k v)))`). The AVL tree constructors (`OrdBranch`, `OrdEmpty`) are never unfolded.
2. **Transparent inside the defining implementation:** Inside the module declaring `(defmodel OrdMap ...)` (or within a lemma explicitly marked `^:reveal-model`), `vcgen.rs` exposes the `model-fn` body so the library author can prove that `ordmap-get`, `ordmap-set`, `ordmap-remove`, and rebalancing preserve both the structural AVL invariant and the abstract `Map` postconditions.

---

## 5. Compiler & Verifier Architecture Changes

| Module | Changes |
| :--- | :--- |
| `src/lexer.rs` & `src/parser.rs` | Lex `@` prefix token in spec positions as `(model expr)`; parse `(defmodel Name [params] -> SpecType (model-fn [x] body))`. |
| `src/ast.rs` & `src/types.rs` | Add `Item::DefModel`, `Expr::Model`, and ghost types `Type::GhostSeq`, `Type::GhostMap`, `Type::GhostSet`; enforce ghost-only usage in `src/typecheck/infer.rs`. |
| `src/verify/poly.rs` | Instantiate `Seq_T`, `Map_K_V`, and `Set_T` SMT sort families on demand for every concrete type combination occurring in a VC. |
| `src/verify/vcgen.rs` | Resolve `(model x)` via the `defmodel` registry; enforce opaque-by-default abstraction boundary across module boundaries; erase all ghost types/items prior to `src/lower/`. |
| `src/verify/smt/` | Emit `Seq`/`Map`/`Set` SMT-LIB2 encodings, triggered axioms, and `seq-eq` translation. |
| `std/spec.wilo` | Declare helper lemmas (`seq-ext`, `seq-slice-concat`, `map-set-commute`, `set-union-len`) built on the primitive ghost sorts. |

---

## 6. End-to-End Example

```clojure
;; Inside std/ordmap.wilo (implementation side: model-fn is transparent here)
(defspec ordmap--node-model [node] -> (Map k v)
  (match node
    [(OrdEmpty) (map-empty)]
    [(OrdBranch _ k v l r)
     (map-set (map-union (ordmap--node-model l) (ordmap--node-model r)) k v)]))

(defmodel OrdMap [k v] -> (Map k v)
  (model-fn [m]
    (match m
      [(OrdMap _ root) (ordmap--node-model root)])))

(defn ^pure ordmap-set [m k v] -> (OrdMap k v)
  (requires (ordmap--wf? m))
  (ensures [res]
    (and (ordmap--wf? res)
         (= @res (map-set @m k v))
         (= (ordmap-len res) (map-len @res))))
  ...)

;; Inside client app.wilo (client side: @m is opaque; AVL trees are never seen!)
(defn ^pure credit-account [^(OrdMap str i64) balances ^str acct ^i64 delta]
  -> (OrdMap str i64)
  (requires (and (ordmap--wf? balances)
                 (>= delta 0)
                 (map-contains? @balances acct)))
  (ensures [res]
    (and (= (map-len @res) (map-len @balances))
         (forall [^str other]
           (==> (!= other acct)
                (= (map-get @res other) (map-get @balances other))))))
  (let [cur (option-unwrap-or (ordmap-get balances acct) 0)]
    (ordmap-set balances acct (+ cur delta))))
```

The SMT query for `credit-account` contains **zero** AVL constructors or height inequalities: it reduces purely to `(= (map-get (map-set @balances acct (+ cur delta)) other) (map-get @balances other))`, solved instantaneously by SMT array theory.

---

## 7. Verification Strategy

1. **Ghost-erasure & typecheck tests (`tests/diagnostics.rs`):**
   - Reject using `(Seq i64)`, `(Map str i64)`, `(Set i64)`, `seq-push`, or `@x` in runtime expressions.
   - Reject duplicate `defmodel` declarations for the same type and `defmodel` targeting non-ghost or mismatched type parameters.
   - Confirm compiled `.wat` for a program with `defmodel` and `Seq`/`Map`/`Set` specs is byte-for-byte identical to the same program stripped of specs.
2. **SMT encoding tests (`tests/verify_models.rs`):**
   - Verify `Seq` push/set/slice/concat/extensionality lemmas, `Map` get/set/remove/len/domain laws, and `Set` boolean algebra identities with both Z3 and CVC5 backends.
   - Regression test for quantifier trigger hygiene: ensure chained `seq-concat` and `map-set` VCs return `unsat` within `< 200ms` with no solver timeouts.
   - Confirm client proofs using `@m` succeed without unfolding `OrdNode`/`VecNode`/`HashNode`, and negative tests fail with clean abstract counterexamples (displaying concrete `Map`/`Seq` bindings).
