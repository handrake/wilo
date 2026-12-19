# RFC-84: Module System (`require`, `:as`, `:refer`, and Module-Private Visibility)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-1 (`docs/rfcs/rfc-1.md`), RFC-2 (`docs/rfcs/rfc-2.md`), RFC-4 (`docs/rfcs/rfc-4.md`)
- **Target:** Frontend module loader, per-module hygienic macro expansion, visibility enforcement, and canonical name resolution (`src/module.rs`, `src/macro_expand.rs`, `src/parser.rs`, `src/lib.rs`, `src/main.rs`)

---

## 1. Summary

Wilo currently compiles multi-file programs by concatenating CLI-ordered source files into a single flat global namespace (`src/lib.rs:run_multi_source`). While simple for early prototypes, flat concatenation breaks down as `std/` and user applications grow (e.g., formal verification libraries in RFC-12–53 and storage/LSM modules in RFC-54–83): callers must manually list transitive dependencies in topological order on the command line, libraries must emulate encapsulation via double-hyphen naming (`ordmap--*`, `hashmap--*`), and record field names can collide across unrelated files.

RFC-84 introduces a **Clojure-style, file-backed module system** directly in Wilo's frontend with **zero lexer changes**, **zero external Rust crates**, and **zero changes to lowering (`src/lower/`) or WAT emission (`src/emit_wat/`)**:

1. **Declarative imports (`require`):** Top-level `(require [mod.path :as alias] [mod.path :refer [Sym ...]] ...)` loads transitive dependencies automatically from project search paths and `std/`.
2. **Qualified identifiers (`alias/name`):** Reuses Wilo's existing lexer (`/` alone remains division; `alias/name` already lexes as a single `Token::Ident`).
3. **Module-private visibility (`defn-`, `defrecord-`, `deftype-`, `defmacro-`):** Prevents callers from depending on internal representations and helpers while still allowing exported macros in the same module to expand into private helpers hygienically.
4. **Canonical frontend name resolution:** Resolves each module's definitions and references into canonical `<module>/<name>` symbols prior to whole-program typechecking, monomorphization, and dead-definition pruning—keeping WasmGC codegen untouched and emitting zero WAT for unused imported definitions.

### Goals
- Replace manual dependency-ordered CLI file lists (`wilo run std/option.wilo std/result.wilo std/ordmap.wilo app.wilo`) with single-entry compilation (`wilo run app.wilo`).
- Require **zero lexer changes** and **zero changes** to `src/lower/` or `src/emit_wat/`.
- Preserve full whole-program monomorphization, dead-definition pruning, and `std`-only Rust compilation.
- Support hygienic cross-module `defmacro` expansion (including exported macros that reference module-private `defn-` helpers).
- Eliminate cross-module name collisions across functions, records, ADTs, variant constructors, macros, and record field projections.
- Preserve 100% backwards compatibility for existing single-file and legacy multi-file CLI programs that do not use `require`.

### Non-Goals (Deferred to Future RFCs)
- Circular module dependencies (mutual recursion remains supported *within* a single module via SCCs, but the module graph must be a strict DAG).
- Wildcard imports (`:refer :all`) or implicit re-export globbing (explicit `:as` / `:refer` keeps dependencies auditable for humans, tools, and formal verification).
- Separate `.wasm` compilation or dynamic linking (Wilo continues to emit one standalone, dead-code-pruned `.wat` per entrypoint).
- Package registries, lockfiles, or network fetching (module discovery is strictly local filesystem + `-I` / `WILO_PATH`).
- First-class modules, functors, or trait/typeclass coherence.

---

## 2. Surface Syntax

### 2.1 `require` Form

A module may declare zero or more top-level `(require ...)` forms before its definitions (or interleaved at top level, though idiomatic style places a single `require` block at the top of the file). Each clause is a bracketed vector `[module-path options...]`:

```clojure
(require
  [std.option :refer [Option Some None option-unwrap-or]]
  [std.result :refer [Result Ok Err]]
  [std.ordmap :as om :refer [OrdMap]]
  [db.memtable :as mt])
```

Grammar:

```text
require-form   := '(' 'require' require-clause+ ')'
require-clause := '[' module-path require-opt* ']'
module-path    := ident ('.' ident)*            ; e.g. std.ordmap, db.wal, util
require-opt    := ':as' alias-ident
                | ':refer' '[' symbol-ident+ ']'
```

Rules:
- A clause must specify at least one of `:as <alias>` or `:refer [...]` (bare `[foo.bar]` with neither is a compile error, since Wilo modules have no top-level side effects to import for effect alone).
- Duplicate `:as` aliases in the same module are a compile error.
- Duplicate `:refer` symbol names (either across two clauses or colliding with a local top-level definition in the importing module) are a compile error.
- `:as` aliases must be unqualified identifiers (no `/` or `.`).
- `:refer` may import any public function, record type/constructor, ADT type, variant constructor, macro, or (when RFC-16 is enabled) `defspec` exported by the target module.
- Importing an ADT name `Foo` via `:refer [Foo]` does **not** automatically bring its variant constructors into unqualified scope; callers either list the constructors explicitly (`:refer [Option Some None]`) or qualify them via an alias (`opt/Some`).

### 2.2 Qualified References (`alias/name`)

Because `src/lexer.rs:is_delimiter` only splits on whitespace, `,`, `(`, `)`, `[`, `]`, `;`, `^`, and `"`:
- `/` (length 1) remains the built-in division operator.
- Any identifier containing a single `/` with non-empty left and right segments (`alias/name`) is parsed by the module resolver as a qualified reference to symbol `name` in the module bound to `alias`.
- Identifiers with leading/trailing `/` or multiple `/` characters (e.g., `a/b/c`, `/foo`, `foo/`) are rejected with a clear `module` diagnostic.
- Qualified names are valid in:
  - Value/call expressions: `(om/insert t k v)`, `(opt/Some x)`
  - Type annotations: `^om/OrdMap`, `^(om/OrdMap str i64)`, `-> (res/Result i64 str)`
  - Pattern matching: `[(opt/Some x) x]`, `[(mt/Entry k v) ...]`
  - Macro invocations: `(om/ordmap "a" 1 "b" 2)`

Local `let`, `fn`, `defn`, `letrec`, and `match` binders may **not** contain `/`, guaranteeing that qualified names can never be shadowed accidentally by local variables.

### 2.3 Module-Private Visibility (`*-` Forms)

Top-level definitions default to **public** (matching existing Wilo code without breaking any file). Appending `-` marks a definition **module-private**:

| Public Form | Private Form | Notes |
|---|---|---|
| `defn` | `defn-` | Private function; callable only within its defining module (or via hygienic macro expansion from its defining module) |
| `defrecord` | `defrecord-` | Private record type & constructor; cannot be named or constructed outside its module |
| `deftype` | `deftype-` | Private ADT type & all its variants |
| `defmacro` | `defmacro-` | Private compile-time macro |
| `defspec` (RFC-16) | `defspec-` | Private specification helper (visible to public contracts in the same module, hidden from external callers) |

Notes:
- **Opaque exported types:** A public `defrecord` or `deftype` whose internal helper types are `deftype-` / `defrecord-` (for example, `std.ordmap` exporting `OrdMap` while keeping `OrdNode` as `deftype-`) allows callers to hold values of type `OrdMap` without being able to construct or pattern-match internal nodes directly.
- Attempting to `:refer` or `alias/name`-reference a private symbol produces a `module` compile error pointing to the reference span and noting where the private definition was declared.
- **Public record fields:** If a `defrecord` is public, its fields are accessible via `(get r field)`. If a module wants an opaque record whose fields cannot be projected directly by callers, it wraps a private `defrecord-` inside a single-variant public `deftype` or exposes accessor functions (future RFCs may add field-level visibility if needed).

---

## 3. Module Path Resolution & Search Order

A module path `a.b.c` maps deterministically to the relative file path `a/b/c.wilo`:
- Path segments must match `[a-z][a-z0-9_-]*` (no `.`, `..`, empty segments, or leading slashes, preventing path traversal).
- Hyphens in module paths map directly to filenames (`my-mod` → `my-mod.wilo`) unless restricted; normalizing `-` vs `_` is intentionally avoided so path-to-file mapping is a pure bijection.

### 3.1 Search Roots

When compiling an entry file `<entry_dir>/main.wilo`, the module loader searches roots in strict priority order:

1. **Explicit CLI include paths** (`-I <dir>` / `--include <dir>`, repeatable, searched in CLI order).
2. **Entry project root:** the directory containing the entry file (for non-`std.*` modules).
3. **`WILO_PATH` environment variable** (colon-separated on Unix, semicolon-separated on Windows).
4. **Standard library root (`std.*`):**
   - For paths starting with `std.`, checks `<exe_dir>/../std`, `<cwd>/std`, and (during `cargo run`) `CARGO_MANIFEST_DIR/std` (or embedded/configured stdlib dir).
   - If a user passes `-I <dir>` containing a `std/` directory, explicit `-I` takes precedence so tests and custom stdlibs can override `std.*` deterministically.

### 3.2 Canonical Module Identity & Deduplication

- Every resolved file is canonicalized via `std::fs::canonicalize` (when backed by disk) or its logical virtual path (when using in-memory `compile_modules_to_wat` in tests).
- A module is loaded and parsed **at most once** even when required by multiple modules in a diamond dependency graph (`A -> B`, `A -> C`, `B -> D`, `C -> D`).
- If two distinct module paths resolve to the same canonical file, or if a module file is not found across all search roots, the loader emits a `module` error listing the searched paths.

---

## 4. Compiler Pipeline Integration

RFC-84 inserts a lightweight `src/module.rs` stage ahead of `src/parser.rs`, preserving the existing lightweight compiler architecture:

```text
Entry file (.wilo) + Search Roots (-I, std/)
  -> src/module.rs (Phase A: Discovery & SExpr Parse)
       DFS require graph -> cycle check -> topological order of ModuleSExprs
  -> src/macro_expand.rs (Phase B: Per-Module Hygienic Macro Expansion)
       Expand each module using only its own + imported public macros;
       tag free symbols emitted by macro templates with defining ModuleId
  -> src/module.rs (Phase C: Visibility Check & Canonical Name Resolution)
       Resolve aliases, :refer bindings, qualified alias/name, and macro-origin tags;
       rewrite top-level names & references to canonical `<mod>/<name>`;
       merge into a single AST Program
  -> src/typecheck/  (Unchanged HM inference, SCCs, exhaustiveness)
  -> src/verify/     (Unchanged verification & erasure; RFC-12..18)
  -> src/lower/      (Unchanged monomorphization & dead-definition pruning)
  -> src/emit_wat/   (Unchanged WasmGC + tail-call WAT emission)
```

### 4.1 Phase A: Acyclic Graph & Topological Order

- The loader parses each discovered module with `sexpr::read`, extracts all top-level `(require ...)` forms, strips them from the module's body forms, and recursively visits required modules.
- **Cycle detection:** Maintains a DFS active stack; encountering a module already on the stack immediately fails with a formatted cycle trace:
  ```text
  error[module]: cyclic module dependency detected: app -> db.lsm -> db.compaction -> db.lsm
  ```
- **Intra-module recursion unaffected:** Within a single module, mutually recursive `defn`s, `defrecord`s, and `deftype`s continue to work identically via Tarjan SCCs (`src/typecheck/scc.rs`).

### 4.2 Phase B: Per-Module Hygienic Macro Expansion

RFC-4's hygienic expander (`src/macro_expand.rs`) is extended minimally so macros work cleanly across module boundaries:

1. **Macro scope isolation:** When expanding module `M`, the active macro table contains only:
   - Macros defined in `M` (`defmacro` and `defmacro-`), and
   - Public macros from required modules (callable via `alias/macro-name` or via `:refer [macro-name]`).
   - Unimported macros from transitive dependencies are **never** silently in scope.
2. **Definition-site symbol hygiene (critical for `defn-`):**
   - Suppose `std.ordmap` defines a private helper `(defn- insert-pairs ...)` and a public macro `(defmacro ordmap [k v ...] ...)`.
   - When `app` invokes `(om/ordmap "a" 1 "b" 2)`, symbols introduced by the macro's *template* (like `insert-pairs` or `ordmap-empty`) must resolve in `std.ordmap`'s scope (including `std.ordmap`'s private definitions!), whereas symbols passed in as *arguments* (`"a"`, `1`, user local variables) must resolve in `app`'s scope.
   - Implementation: attach an optional `origin_module: Option<ModuleId>` to `SExprKind::Ident` nodes synthesized from macro templates (default `None` = current module). During Phase C name resolution, template-originated identifiers look up in `origin_module`'s full symbol table (public + private) before falling back to built-ins!
3. **`wilo expand` CLI behavior:** `wilo expand app.wilo` resolves `require` dependencies and pretty-prints the expanded, canonically resolved forms (or `--single-module` to inspect only `app.wilo`).

### 4.3 Phase C: Canonical Name Resolution & Zero-Change Backend

Before merging all topologically ordered modules into a single `ast::Program`:

- Every module `M` gets a canonical prefix `mod_prefix`:
  - For the entry module: definitions keep their plain name (especially `main`, which `src/lower/` expects as `"main"`), OR every non-`main` symbol is canonically prefixed `<module>/<name>` while entry `main` stays `"main"`.
  - Uniformly prefixing all non-entry definitions (and entry non-`main` definitions) as `<module>/<name>` guarantees **zero collisions** between any two modules, including between `std.option` and user code!
- **Record field resolution:** Because every `defrecord` type name becomes `<module>/<RecordName>`, two modules defining `(defrecord Node [val next])` produce distinct canonical types (`a/Node` and `b/Node`). In `src/typecheck/infer.rs`, when inferring `(get x field)` on a known record type, the typechecker already uses the resolved record type; when the receiver type is still an unresolved type variable, scoping field-name lookup to types visible in the current module (plus the receiver's inferred type) eliminates false cross-module field ambiguity.
- **Built-ins and primitives:** Built-in operators (`+`, `-`, `/`, `get`, `tuple`, `array-get`, `bytes-len`, `hash`, etc.) and primitive types (`i32`, `i64`, `f32`, `f64`, `bool`, `char`, `str`, `bytes`, `bytes-builder`, `unit`) live in an implicit prelude consulted after local bindings and module-local/`require`d bindings. Local variables may still shadow built-ins just as in RFC-1.
- **WAT identifier safety:** `src/types.rs:sanitize_wat_ident` already encodes `.` and `/` into valid WAT symbol characters, so `std.ordmap/insert` lowers and emits directly with **zero changes to `src/lower/` or `src/emit_wat/`**.
- **Dead-definition pruning:** `src/lower/` starts monomorphization strictly from `main`. Requiring `std.ordmap` or `std.lsm` therefore adds **zero bytes of WAT** for any unused functions or data types in imported modules.

---

## 5. Multi-File Diagnostics (`FileId` & `SourceMap`)

Today `src/lib.rs:run_multi_source` concatenates source strings and maps byte offsets back to files via range search. With a module graph, RFC-84 upgrades error attribution cleanly:

- Introduce a lightweight `SourceMap` holding `Vec<SourceFile { module_path, filename, source }>` indexed by `FileId(u32)`.
- Extend `Span` with `file_id: FileId` (default `FileId(0)` for single-source tests so existing tests require minimal edits), or keep `Span { start, end }` with per-file base offsets managed by `SourceMap` (even smaller diff across `src/typecheck/` and `src/verify/`).
- Every `CompileError` formats against the exact file that owns `error.span`, including errors inside macro expansions (preserving RFC-4 call-site spans) and cross-module type errors.

---

## 6. CLI & Library API

### 6.1 CLI Flags (`src/main.rs`)

```sh
# Single-entry compilation: automatically resolves all (require ...) dependencies
wilo run app.wilo
wilo build app.wilo -o app.wat
wilo expand app.wilo
wilo verify app.wilo          # Integrates with RFC-12 wilo verify

# Custom search paths (repeatable)
wilo run -I ./lib -I ./vendor app.wilo
```

### 6.2 Backwards Compatibility

- **Legacy multi-file CLI preserved:** Calling `wilo run std/option.wilo std/ordmap.wilo app.wilo` when none of the files use `(require ...)` continues to run the existing concatenation path unchanged, guaranteeing 100% compatibility with existing tests, benchmarks, and examples.
- **Mixing guard:** If multiple input files are passed on the CLI *and* any file contains `(require ...)`, the compiler either treats the last file as the entry module (with prior files registered as overrides) or emits a clear diagnostic advising single-entry invocation `wilo run app.wilo`. Adopting the clear diagnostic first avoids ambiguous duplicate-definition confusion.

### 6.3 Library API (`src/lib.rs`)

Add a pure-Rust, filesystem-independent module resolver trait/table so unit tests and embedded callers can compile virtual multi-module programs without touching disk:

```rust
pub trait ModuleLoader {
    fn load(&self, module_path: &str) -> Result<(String, String), String>;
}

pub fn compile_entry_with_loader(
    entry_name: &str,
    entry_source: &str,
    loader: &dyn ModuleLoader,
) -> Result<String, SourceFileError>;
```

`FsModuleLoader` implements `ModuleLoader` using `-I` roots, entry directory, `WILO_PATH`, and `std/` discovery.

---

## 7. Example: Clean `std/` & Storage Usage

With RFC-84, `std/ordmap.wilo` no longer needs manual `ordmap--*` prefixes or external `std/option.wilo` CLI ordering:

```clojure
;; std/ordmap.wilo
(require [std.option :refer [Option Some None]])

(deftype- OrdNode [k v]
  (OrdEmpty)
  (OrdBranch k v i64 (OrdNode k v) (OrdNode k v)))

(defrecord OrdMap [k v] [^i64 len ^(OrdNode k v) root])

(defn- height [node]
  (match node
    [(OrdEmpty) 0]
    [(OrdBranch _ _ h _ _) h]))

(defn empty [] (OrdMap 0 (OrdEmpty)))

(defn get [m k]
  (match m
    [(OrdMap _ root) (lookup-node root k)]))
```

And a caller writes:

```clojure
;; examples/app.wilo
(require [std.option :refer [Some None]]
         [std.ordmap :as om])

(defn main []
  (let [m (om/insert (om/empty) "key" 42)]
    (match (om/get m "key")
      [(Some v) (print-i64 v)]
      [(None) (print-i64 0)])))
```

Compiled and executed with a single command:

```sh
wilo run examples/app.wilo
```

---

## 8. Interaction with Formal Verification (RFC-12 – RFC-53)

- **RFC-12 / RFC-16 (`defspec` / `defspec-`):** Public `defspec` functions are imported via `:as` / `:refer` just like `defn`, enabling callers to write contracts referencing library specification predicates (e.g., `(ensures (om/valid? res))`). Private `defspec-` helpers remain module-scoped while still usable inside the module's own exported `requires`/`ensures`/`invariant` clauses.
- **RFC-28 (`.wilo.vsum` summaries):** Each compiled module maps 1-to-1 to a canonical `ModuleId` and verification summary unit, making separate per-module verification caching straightforward without heuristic file slicing.

---

## 9. Testing & Verification Plan

1. **Unit tests (`src/module.rs`):**
   - `require` syntax parsing (`:as`, `:refer`, combined `:as` + `:refer`, rejection of bare clause, duplicate alias, duplicate `:refer`, malformed `/` identifiers).
   - Diamond dependency graph deduplication and topological ordering.
   - Direct (`A -> A`), 2-node (`A -> B -> A`), and 3-node (`A -> B -> C -> A`) cycle detection diagnostics.
   - Search-root precedence (`-I` > entry dir > `WILO_PATH` > `std/`).
2. **Visibility & hygiene integration tests (`tests/modules.rs`):**
   - Private `defn-`, `defrecord-`, `deftype-`, `defmacro-` rejected from external modules (both `:refer` and `alias/name`).
   - Exported `defmacro` expanding cleanly into its defining module's private `defn-` helper without exposing that helper to callers.
   - Same function name (`empty`, `get`, `insert`) and same record field names (`len`, `root`) coexisting in two imported modules without ambiguity.
   - End-to-end `wasmtime` execution using `std.option`, `std.result`, `std.vec`, `std.ordmap`, and `std.hashmap` via single-file `wilo run`.
   - Zero-overhead verification: confirm unused functions in a `require`d module emit zero WAT functions.
3. **Backwards compatibility:**
   - All existing `tests/` fixtures, `examples/`, and `bench/bench.py --smoke` continue passing untouched.
