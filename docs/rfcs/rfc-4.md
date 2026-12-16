# RFC-4: Compile-Time Hygienic Macro Expansion (`defmacro`)

- **Status:** Implemented
- **Date:** 2026-12-17
- **Depends on:** RFC-1 (`docs/rfcs/rfc-1.md`), RFC-2 (`docs/rfcs/rfc-2.md`), RFC-3 (`docs/rfcs/rfc-3.md`)
- **Target:** Pre-parse S-expression expansion pass (`src/sexpr.rs`, `src/macro_expand.rs`) feeding Wilo's existing AST parser, HM typechecker, monomorphizer, and WasmGC WAT emitter

---

## 1. Summary

RFC-4 adds **compile-time, declarative, hygienic macro expansion** to Wilo via top-level `defmacro` definitions with pattern-matching clauses, ellipsis (`...`) repetition, automatic lexical hygiene, top-level `splice` expansion, and a `wilo expand` CLI subcommand.

Because Wilo is a zero-dependency AOT compiler targeting WasmGC with no runtime `eval` or embedded interpreter, RFC-4 adopts a **declarative pattern/template macro system** (inspired by Scheme's `syntax-rules` and Rust's `macro_rules!`, dressed in Clojure-style S-expressions). Macro expansion runs purely at compile time on a lightweight spanned `SExpr` tree—requiring zero external dependencies, zero `wasmtime` invocation during compilation, and zero changes to Wilo's HM typechecker, monomorphizer, or WasmGC lowering passes.

### Goals (Milestone 4)
- Top-level `(defmacro ...)` supporting both single-clause shorthand and multi-clause pattern matching with optional `:literals [...]`.
- Expressive S-expression patterns and templates with postfix ellipsis (`...`) repetition (including nested repetitions and list/vector/caret-annotation matching).
- **Automatic hygiene:** template-introduced binders (`let`, `letrec`, `fn`, `match` patterns) are uniquely renamed per expansion so macros can never accidentally capture caller variables or collide with nested expansions.
- **Lexical scoping:** local bindings shadowing a macro name invoke the local value rather than expanding the macro.
- **Top-level macro expansion & `splice`:** macros invoked at top level can generate single or multiple `defn`, `defrecord`, and `deftype` declarations.
- **Multi-file macro sharing:** macros defined in one CLI input file (e.g. `wilo build macros.wilo app.wilo`) are visible across all companion files while preserving per-file diagnostics.
- **Expansion inspection CLI:** `wilo expand <file.wilo>...` pretty-prints the fully expanded Wilo source for debugging.
- Bounded expansion depth (`MAX_EXPANSION_DEPTH = 128`) with clear call-site span diagnostics.

### Non-Goals (Deferred to Future RFCs)
- Procedural macros executing arbitrary Wilo code at compile time (no embedded interpreter or Wasmtime-during-compile).
- Unhygienic / anaphoric macro escape hatches (deliberate variable capture).
- Local `let-syntax` or macro-generating macros (a `defmacro` expanding into another `defmacro`).
- Type-directed macros (expansion happens strictly before typechecking).
- Custom reader macros (`#...` lexer hooks).

---

## 2. Language Surface

### 2.1 Single-Clause and Multi-Clause `defmacro`

A `defmacro` binds a macro name at top level to one or more pattern/template clauses:

```clojure
;; Single-clause shorthand: (defmacro name [pat ...] template)
(defmacro when [cond body ...]
  (if cond
    (do body ...)
    nil))

(defmacro unless [cond body ...]
  (if cond
    nil
    (do body ...)))

;; Multi-clause form: (defmacro name ([pat ...] template) ...)
(defmacro cond
  :literals [else]
  ([] nil)
  ([else expr] expr)
  ([test expr rest ...]
   (if test
     expr
     (cond rest ...))))
```

Clauses are tried top-to-bottom; the first matching clause is instantiated. If no clause matches an invocation, the compiler emits a `"macro"` stage error at the call site.

### 2.2 Threading & Control-Flow Idioms

Multi-clause matching with `...` naturally expresses Clojure's threading macros and structured control flow:

```clojure
(defmacro ->
  ([x] x)
  ([x (f args ...) more ...] (-> (f x args ...) more ...))
  ([x f more ...] (-> (f x) more ...)))

(defmacro ->>
  ([x] x)
  ([x (f args ...) more ...] (->> (f args ... x) more ...))
  ([x f more ...] (->> (f x) more ...)))

(defmacro assert-eq [actual expected]
  (let [a actual
        e expected]
    (assert (= a e))))
```

### 2.3 Pattern Grammar

Inside each clause's argument vector `[p0 p1 ...]`, patterns match the raw `SExpr` arguments passed to `(macro-name arg0 arg1 ...)`:

| Pattern Form | Matches |
| :--- | :--- |
| `_` | Any single `SExpr` without binding |
| `ident` (listed in `:literals [...]`) | Only the exact identifier `ident` |
| `ident` (not in `:literals`) | Any single `SExpr`, binding pattern variable `ident` |
| Literal (`42`, `3.14`, `true`, `false`, `nil`, `\a`, `"hi"`) | An equal literal token |
| `(p0 p1 ...)` | A parenthesized S-expression list |
| `[p0 p1 ...]` | A bracketed S-expression vector |
| `^p` | A caret-prefixed type/annotation form `^<sexpr>` |
| `p ...` | Zero or more consecutive matches of sub-pattern `p` |

**Pattern rules:**
- Duplicate pattern variable names within the same clause are a compile error.
- At most **one** `p ...` element is allowed per list or vector level, enabling deterministic O(n) prefix/middle/suffix matching (e.g. `[first mid ... last]` matches the first element, last element, and zero or more middle elements with no exponential backtracking).
- `...` cannot appear at the start of a list/vector or immediately follow another `...`.

### 2.4 Template Grammar

Templates reconstruct `SExpr` trees from matched pattern bindings:

- **Pattern variable reference:** Replaced by the matched `SExpr` (must appear at an ellipsis depth matching its pattern binding depth).
- **Repeated template `t ...`:**
  - Every pattern variable inside `t` that was bound under a pattern ellipsis is iterated in lockstep, splicing zero or more instantiated copies of `t` into the enclosing list or vector.
  - A repeated template `t ...` must reference at least one repeated pattern variable of the matching depth (compile error otherwise).
  - If two repeated pattern variables inside the same `t ...` matched different lengths at expansion time, the compiler emits a `"macro"` error at the invocation site.
  - Non-repeated pattern variables inside `t ...` are replicated across every iteration (e.g. `(defmacro all-eq [target xs ...] (and (= target xs) ...))`).
- **Nested ellipses:** Patterns like `[[k v] ...]` and templates like `(let [k v ...] ...)` or `(match x ([k v] ...))` support arbitrary nesting depth.

### 2.5 Top-Level Macros & `splice`

Macros may be invoked at top level wherever `defn`, `defrecord`, or `deftype` is expected:

```clojure
;; Single top-level definition
(defmacro def-const [name ^T val]
  (defn name [] -> T val))

(def-const answer ^i64 42)

;; Multiple top-level definitions via `splice`
(defmacro def-pair-helpers [rec-name f1 f2]
  (splice
    (defrecord rec-name [a b] [^a f1 ^b f2])
    (defn swap-pair [p]
      (rec-name (get p f2) (get p f1)))))
```

- `(splice form1 form2 ...)` is valid **only** in top-level position (including nested inside another top-level `splice`). Using `splice` in an expression position is a compile error.
- Expanding `(splice)` with zero forms emits zero top-level definitions.
- `defmacro` itself is only valid at top level; placing `(defmacro ...)` inside an expression or generating a `defmacro` from another macro is a compile error.

### 2.6 Reserved Words & Namespace Rules

- Additional reserved special forms in call-head position: `defmacro`, `splice`.
- A `defmacro` name:
  - Must not redefine a reserved special form (`defn`, `defrecord`, `deftype`, `defmacro`, `fn`, `let`, `letrec`, `if`, `do`, `as`, `and`, `or`, `tuple`, `get`, `match`, `array`, `splice`) or literal keyword (`true`, `false`, `nil`).
  - Must not duplicate another `defmacro`.
  - Must not collide with any top-level `defn`, `defrecord`/`deftype` constructor, or built-in function name (preventing ambiguity between macro invocation and function application).
- Local bindings (`defn`/`fn` parameters, `let`/`letrec` bindings, `match` pattern binders) **may** shadow a macro name; within that lexical scope, `(name ...)` is compiled as a normal call to the local variable rather than a macro expansion.

---

## 3. Architecture & Compilation Pipeline

RFC-4 inserts two lightweight, `std`-only modules between `src/lexer.rs` and `src/parser.rs`:

```text
Source (.wilo)
  -> src/lexer.rs         Tokenization with source spans
  -> src/sexpr.rs         Token stream -> Spanned SExpr tree (+ pretty-printer)
  -> src/macro_expand.rs  Collect `defmacro`, expand top-level & expr macros hygienically
  -> src/parser.rs        Expanded SExpr -> AST (`Program`)
  -> src/typecheck/       Constrained Rank-1 HM inference, SCCs, exhaustiveness
  -> src/lower/           Monomorphization, recursive GC type interning, closure lifting
  -> src/emit_wat/        Direct WasmGC + tail-call WAT emission
```

### 3.1 Spanned S-Expression Tree (`src/sexpr.rs`)

```rust
#[derive(Debug, Clone, PartialEq)]
pub enum SExprKind {
    Int(i128, Option<IntWidth>),
    Float(f64, Option<FloatWidth>),
    Char(char),
    Str(String),
    Ident(String),
    Caret(Box<SExpr>),
    List(Vec<SExpr>),
    Vector(Vec<SExpr>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SExpr {
    pub kind: SExprKind,
    pub span: Span,
    /// Hygiene mark (`0` = original user source; `> 0` = introduced by macro expansion `mark`).
    pub mark: u32,
}
```

- `Caret(Box<SExpr>)` attaches `^` directly to the immediately following `SExpr` (e.g. `^i64`, `^(Option i64)`, `^(fn [i64] i64)`), preserving Wilo's Clojure-style type annotation syntax inside macro patterns and templates without losing spans.
- `src/parser.rs` parses `Program`, `Defn`, `Expr`, `Pattern`, and `TypeExpr` directly from `&[SExpr]` (replacing raw token indexing while keeping identical AST output and error messages).

### 3.2 Multi-File Compilation (`compile_sources_to_wat`)

To let shared macro libraries (e.g. `wilo build std_macros.wilo app.wilo`) work cleanly across CLI input files:

1. Read each file individually with `sexpr::read(src)` first so lexical or unbalanced-delimiter errors point directly to the exact file and line/column.
2. Concatenate validated files with byte-offset tracking (as in existing `compile_sources_to_wat`), read the combined `SExpr` stream, run `macro_expand::expand`, and pass the expanded forms to `parser::parse_sexprs` -> `typecheck` -> `lower` -> `emit_wat`.
3. Macros defined in any input file are visible across all input files in the compilation unit.

---

## 4. Expansion Semantics & Hygiene Algorithm

### 4.1 Two-Pass Module Expansion

1. **Pass 1 — Collect `defmacro` definitions:**
   - Scan top-level `SExpr` forms, extracting every `(defmacro ...)` definition, validating pattern/template well-formedness (no duplicate pattern vars, valid `...` placement, non-empty repeated variable sets in template ellipses), and registering it in the macro table.
   - Order-independent: macros may expand into helper macros declared later in the module or in another CLI input file.
2. **Pass 2 — Expand top-level forms:**
   - Walk remaining top-level forms:
     - If a top-level list `(name args ...)` invokes a registered macro, expand it iteratively (outside-in) up to `MAX_EXPANSION_DEPTH = 128`.
     - If the result is `(splice f1 f2 ...)`, flatten and recursively process `f1, f2, ...` as top-level forms.
     - Reject any top-level `defmacro` produced by expansion.
     - For `defn`: expand body expressions with parameter names added to the shadowed-local set (do not expand parameter names or type annotations).
     - For `defrecord` / `deftype`: keep intact (no expression expansion needed; verify constructor names do not collide with any registered macro name).

### 4.2 Outside-In Expression Expansion

When expanding an expression `expr` with active shadowed-local set `locals: &HashSet<String>`:

1. **Special forms (recognized before macro lookup):**
   - `(fn [params...] (-> ret)? body...)`: bind param names in inner `locals`, expand `body...`.
   - `(let [b1 e1 b2 e2 ...] body...)`: expand each `e_i` in current `locals`, then insert `b_i` sequentially before expanding `e_{i+1}` and `body...`.
   - `(letrec [f1 lam1 f2 lam2 ...] body...)`: insert all `f_i` into inner `locals` first, then expand each `lam_i` and `body...`.
   - `(match scrutinee [pat body...] ...)`: expand `scrutinee` in `locals`; for each arm, collect pattern binder names into `arm_locals` and expand `body...` (never macro-expand inside patterns).
   - `(as Type expr)`: leave `Type` untouched, expand `expr`.
   - `(get target field)`: expand `target`, leave `field` untouched.
   - `(if c t e)`, `(do e...)`, `(and e...)`, `(or e...)`, `(tuple e...)`, `(array e...)`: expand all sub-expressions in `locals`.
2. **Macro invocation `(name args...)`:**
   - If `name` is in the macro table and **not** in `locals`:
     - Match `args...` against the macro's clauses top-to-bottom.
     - Instantiate the matching clause's template with a fresh `mark` (`next_mark += 1`).
     - Apply the hygiene rename pass for `mark` (Section 4.3).
     - Re-expand the resulting `SExpr` with `depth + 1` (error if `depth > MAX_EXPANSION_DEPTH`).
   - Otherwise, expand the callee and all arguments as an ordinary function call.

### 4.3 Automatic Hygiene via Per-Expansion Marks

Each macro invocation allocates a fresh non-zero `mark: u32`:

1. **Template stamping:** Every `SExpr` node copied from the macro's template receives `node.mark = mark` and `node.span = call_site_span`. Every `SExpr` spliced from a matched pattern variable retains its original `mark` and `span`.
2. **Scope-aware renaming for `mark`:** Walk the instantiated `SExpr` with a rename map `HashMap<String, String>` scoped to binders carrying `mark`:
   - On `let`: for each binding `(name, init)`, rewrite `init` with the current rename map; if `name.mark == mark`, rename `name` to `<name>__m<mark>` and insert `name -> <name>__m<mark>` into the inner rename map for subsequent bindings and body.
   - On `letrec`: collect all binding names with `name.mark == mark`, rename them to `<name>__m<mark>`, and rewrite all lambda bodies and the `letrec` body with those renamings active.
   - On `fn`: for each param with `p.mark == mark`, rename to `<p>__m<mark>` for the lambda body.
   - On `match`: for each arm, rename every pattern variable binder with `v.mark == mark` to `<v>__m<mark>` for that arm's body.
   - On any `Ident(name)` in expression position: if `node.mark == mark` and `rename_map` contains `name`, replace it with `rename_map[name]`.
   - Identifiers from caller arguments carry a different mark (typically `0`), so they **never** collide with `<name>__m<mark>`. Free identifiers in the template (e.g. `if`, `+`, `assert`, helper `defn`s) are not in `rename_map`, so they keep their original names.

#### Hygiene Walkthrough

```clojure
(defmacro assert-eq [actual expected]
  (let [tmp actual]
    (assert (= tmp expected))))

(defn main []
  (let [tmp 42]
    (assert-eq (+ 40 2) tmp)))
```

1. Expansion `mark = 1` matches `actual -> (+ 40 2)` (`mark = 0`) and `expected -> tmp` (`mark = 0`).
2. Template instantiation produces:
   `(let [tmp@1 (+ 40 2)@0] (assert@1 (=@1 tmp@1 tmp@0)))`.
3. Hygiene pass renames binder `tmp@1` -> `tmp__m1` and its marked reference `tmp@1` -> `tmp__m1`, leaving caller's `tmp@0` untouched:
   ```clojure
   (defn main []
     (let [tmp 42]
       (let [tmp__m1 (+ 40 2)]
         (assert (= tmp__m1 tmp)))))
   ```

### 4.4 CLI `wilo expand`

Add a new CLI subcommand in `src/main.rs`:

```sh
wilo expand <file.wilo>...
```

Reads, macro-expands, and pretty-prints the resulting Wilo top-level forms to stdout (without typechecking or emitting WAT), allowing developers to inspect expanded code directly.

---

## 5. End-to-End Example

```clojure
(defmacro when [cond body ...]
  (if cond
    (do body ...)
    nil))

(defmacro cond
  :literals [else]
  ([] nil)
  ([else expr] expr)
  ([test expr rest ...]
   (if test expr (cond rest ...))))

(defmacro ->
  ([x] x)
  ([x (f args ...) more ...] (-> (f x args ...) more ...))
  ([x f more ...] (-> (f x) more ...)))

(defmacro assert-eq [actual expected]
  (let [tmp actual]
    (assert (= tmp expected))))

(defn double [^i64 x] -> i64 (* x 2))
(defn add [^i64 x ^i64 y] -> i64 (+ x y))

(defn classify [^i64 n] -> str
  (cond
    (< n 0) "neg"
    (= n 0) "zero"
    else "pos"))

(defn main []
  (let [tmp 25
        v (-> 10 double (add 5))]
    (assert-eq v tmp)
    (when (= (classify v) "pos")
      (println "MACRO_OK"))))
```

---

## 6. Verification Strategy

1. **Unit tests (`src/sexpr.rs`, `src/macro_expand.rs`):**
   - S-expression reader/printer roundtrips (including `^Type`, strings, chars, nested vectors/lists, and source spans).
   - Pattern matching with wildcards, literals, `:literals [...]`, nested lists/vectors, `^T`, prefix/middle/suffix `...`, and nested ellipses (`[[k v] ...]`).
   - Hygiene tests verifying zero capture across `let`, `letrec`, `fn`, `match`, and nested macro-calling-macro chains.
   - Error tests: no matching clause, duplicate pattern variable, multiple `...` at the same level, template `...` without repeated variable, mismatched repetition lengths at expansion time, infinite recursion hitting `MAX_EXPANSION_DEPTH`, `defmacro` inside expression, `splice` inside expression, macro name colliding with special form / `defn` / built-in.
2. **End-to-end Wasmtime tests (`tests/compiler_tests.rs`):**
   - Full `when`, `unless`, `cond`, `->`, `->>`, `assert-eq` (verifying single evaluation + hygiene when caller uses the same variable name!).
   - Local variable shadowing a macro name (`(let [when (fn [x] (+ x 1))] (when 5))`).
   - Top-level macro generating `defn`, `defrecord`, and multi-form `splice` definitions.
   - Multi-file compilation (`compile_sources_to_wat`) where `macros.wilo` defines macros used in `app.wilo`, plus accurate per-file error spans.
   - `examples/macros.wilo` runnable via `wilo run` and inspectable via `wilo expand`.

---

## 7. Future Milestones (Post RFC-4)

- **Numeric & Bitwise Stdlib (RFC-5):** Numeric conversions (`i64->f64`, `f64->i64`, `i32<->i64`), Wasm-native float math (`sqrt`, `abs`, `floor`, `ceil`, `min`, `max`), and bitwise integer ops (`bit-and`, `bit-or`, `bit-xor`, `shl`, `shr-u`, `shr-s`, `rotl`, `rotr`) to unlock Shootout/crypto benchmarks and pure-Wilo persistent vectors/maps.
- **Module System:** Explicit namespaces/imports replacing flat CLI file concatenation.
