<p align="center">
  <img src="assets/banner.svg" alt="Lust — A Rust-native, agent-first Lisp" width="100%">
</p>

<h1 align="center">Lust</h1>

<p align="center">
  A <strong>Rust-native, agent-first Lisp</strong> that compiles homoiconic <code>.lust</code> source to readable, native Rust with zero hidden GC and a frozen JSON/MCP/LSP compiler protocol.
</p>

<p align="center">
  <a href="Cargo.toml"><img alt="Version" src="https://img.shields.io/badge/version-v1.0.0-f97316?style=flat-square"></a>
  <img alt="Roadmap" src="https://img.shields.io/badge/v3.0-WebGPU%20browser%20games-38bdf8?style=flat-square">
  <img alt="Backend" src="https://img.shields.io/badge/backend-rustc%20(native)-1e293b?style=flat-square">
  <img alt="Protocol" src="https://img.shields.io/badge/protocol-JSON%20%C2%B7%20MCP%20%C2%B7%20LSP-a855f7?style=flat-square">
  <img alt="Tests" src="https://img.shields.io/badge/tests-124%20unit%20%2B%20253%20e2e-22c55e?style=flat-square">
</p>

---

Lust is a **Rust-native, agent-first Lisp**. Source files use `.lust` and the compiler binary is `lust`.

It is not merely parentheses around Rust syntax, and it does not reimplement a garbage collector or borrow checker. The core bet is:

1. a small homoiconic language can be generated, inspected, and repaired reliably by coding agents;
2. Rust should own the hard parts of systems semantics — type checking, ownership, borrowing, drops, optimization, and native code generation;
3. the compiler should expose a frozen machine protocol (JSON, MCP, LSP, source maps) rather than only human terminal text.

Status: **`v1.0.0`** core contract frozen (`schemaVersion: 1`, MCP stdio `2025-06-18`, locked `LST0001`/`LST1xxx`–`LST8xxx` diagnostic registry, reproducible builds), with **all `v2.0` Scheme/tooling milestones and the complete `v3.0` browser WebGPU platform shipped on `master`**. v3 adds versioned Lust packages + `lust.lock`, Cargo `[crates]`, `wasm32-unknown-unknown`, `lust build --web`/`lust serve`, typed async Rust/JS FFI, GPU layout types, naga-checked WGSL, `std/wgpu.lust`, `std/game.lust`, headless-Chromium browser oracles, and the playable `examples/webgpu_game/` + `examples/webgpu_compute/` demos. The banner (`assets/banner.svg`) is generated from `Cargo.toml` + `ROADMAP.md` by `scripts/generate_banner.py`.

## What works today

The examples in `examples/` compile and run. Implemented language features include:

- explicitly typed functions, structs, and enums, including an initial generics slice
- sequential `let` / `let*` bindings with irrefutable destructuring (`(pair a b)` and `(Struct field (mut f) (f pat) _)` across `let`, `let*`, internal `define`, and `for`, including nesting, hygiene, and field `rename`), internal `define` value and function definitions (consecutive function `define`s group into `letrec`), `letrec` local recursive and mutually-recursive helper functions (zero-allocation Rust inner `fn` lowering with explicit capture forwarding), multi-arity `defn` clauses, optional/default (`(name Type default)`) and rest (`(& name (vec T))`) `defn` parameters, proper tail-call lowering (`loop`/`continue` for self-recursion and enum state-machine dispatchers for mutual tail-recursive `defn`/`letrec` SCCs), `case` shorthand over literal `match`, mutable locals, generalized `set!` places, `if`, `while`, ownership-aware `for`, `return`, `break`, and `continue`
- integer, float, boolean, string, vector, reference, and mutable-reference types
- explicit `ref`, `mutref`, `deref`, and `clone`
- vector construction/indexing/iteration/pushing, struct construction and field access
- assignment through mutable variables, fields, vector indices, and mutable references
- parameterized tuple variants plus exhaustive expression-oriented `match` with nested type-directed patterns and reference matching
- no implicit numeric conversion; explicit numeric `as` casts
- template, pattern, and procedural macros: `defmacro` (multi-clause arity discrimination, `quasiquote`/`unquote`/`unquote-splicing`), `defsyntax` (R7RS `syntax-rules`-style pattern macros with `_`, literal symbols/datums, nested structural matching, and `...` ellipsis repetitions), and `defproc` (sandboxed, step-capped pure AST evaluator with `sym`/`concat`/`gensym`/`list`/`cons`/`append`/`reverse`/`car`/`cdr`/`len`/`null?`/`if`/`let`/`quasiquote`/`error` — no compile-time I/O). All three support `pub` cross-module export, hygiene, and natural-span `expansionStack` provenance
- value-level `quote`, nested `quasiquote`/`unquote`/`unquote-splicing`, and the demand-emitted `sexpr` runtime type (`sexpr-sym`/`int`/`float`/`str`/`bool`/`char`/`list`/`to-string`/`tag`/`items`)
- opt-in numeric tower (demand-emitted pure-Rust runtimes, zero bloat when unused, no implicit promotion): arbitrary-precision `bigint` (base-$10^9$ limbs), always-reduced exact `rational`, and `Copy` Cartesian `complex` (Smith division, honestly unordered)
- opt-in persistent immutable collections with `std::rc::Rc` structural sharing (demand-emitted): `(plist T)`, 32-way radix trie `(pvec T)`, 32-way bitmap-indexed HAMT `(pmap K V)`, and `(pset T)`
- zero-allocation generators: `(defgen pub? name ((param Type) ...) ElemType body ...)` with `(yield expr)` and `(gen-next! g)`, lowered to stack-frame `Iterator` state machines
- scoped unwind/cleanup guards and structured restarts: `(dynamic-wind before thunk after)` and `(unwind-protect body cleanup ...)` via a zero-allocation stack `Drop` guard, plus prelude `Condition` / `(Restart T E)` (`Retry`, `UseValue`, `Propagate`), `with-restarts`, `or-recover`, and `cond-err`
- built-in `when`, `unless`, `cond`, `unwrap`, and `expect` prelude macros
- a shared prelude `Result` type with compiler-builtin `try` propagation — the analogue of Rust's `?` — so recoverable errors move through types instead of panic-driven control flow
- multi-file modules: `(mod geometry)` imports sibling files, `pub` controls visibility, qualified references like `geometry/distance-from-origin`, circular imports tolerated, per-file diagnostic attribution
- trait bounds on function type parameters: `(defn same ((T PartialEq)) ...)`, with structural capability propagation and instantiation-site validation
- user-defined traits with static dispatch: `(deftrait Measurable (area ((value (ref Self))) f64))`, per-type impls, generic functions bounded by user traits, default methods inherited or overridden per impl, and transactional cross-file method rename
- ergonomic coercions at mechanical boundaries: any integer type indexes vectors (widening to usize), `str` allocates into owned `string` positions, and explicit references to owned strings borrow freely into `str` — so user inspection functions accept both literals and `(ref owned)` without consuming; borrow-through returns use conservative implicit lifetimes, and `examples/sx.lust` uses `str` at its text/operator inspection boundaries
- reference transparency at operator boundaries: arithmetic and comparisons peel one reference layer per side, and mutable references coerce into shared-reference expectations — match-through-reference bindings compute directly without `deref` ceremony
- `(range lo hi)` numeric iteration — half-open Rust ranges in `for` loops, so counting loops need no manual counter-increment ceremony and `(range 0 (len xs))` loop variables index vectors directly
- standard-library surface for real programs: string manipulation (`lines`, `split`, `split-whitespace`, `join`, `trim`, `replace`, `contains`, `starts-with`, `ends-with`, `uppercase`, `lowercase`, `parse-int`, `int-parses?`) that never consumes its operands, character access (`char` literals, `chars`, `digit?`/`alphabetic?`/`whitespace?` classification, `push!` into strings) with the byte/character distinction kept explicit, file and process I/O (`read-file`, `write-file`, `file-exists?`, `args`, `exit`) with `Result`-returning failure semantics, and `swap!` for reordering non-copy vector elements — validated by `examples/wordfreq.lust` and `examples/sx.lust`, an s-expression parser and evaluator whose char-accurate lexer handles string literals with spaces and escapes and whose parse/evaluate pipeline propagates errors with `try`
- closures and first-class `defn` values: `(fn ((x i64)) (+ x 1))` literals with lexical captures, bare `defn` (and imported `pub` `module/fn`) references in higher-order, combinator, `sort-by!`, and storage positions without manual eta-expansion (with expected-type generic instantiation and graph `rename`), `(fn (T ...) R)` types in parameter/return position, optional `(fn move ...)` capture and `-> Type` return annotations that seed constructor inference, user-definable higher-order generics like `map` and `fold`, and storage of function-typed `defn` parameters through automatic `+ 'static` inference — forwarding functions inherit the bound across modules while non-storing parameters keep borrow-friendly bare `impl Fn`
- pairwise iteration: `(zip a b)` and `(enumerate v)` consume vectors into prelude `(Pair A B)` elements that move rather than clone — eliminating the clone-through-ref gymnastics parallel index iteration forced
- process execution: `(run-program program args [stdin])` captures status/stdout/stderr into the prelude `ProcessOutput` struct (with optional piped stdin) — nonzero exit is data, spawn failure is Err — and `examples/harness.lust` dogfoods it as a meta-circular test harness written in Lust that tests Lust programs
- text slicing: `(slice s lo [hi])` extracts character-indexed substrings as borrowing `str` — never splitting multi-byte characters — with `(char-len s)` as the coherent length unit
- substring search: `(index-of haystack needle)` returns `(Maybe usize)` character indices coherent with slice — find-then-slice composes — with `(Maybe T)` joining the prelude types and Maybe combinators (`map-some`, `and-then`, `or-else`, `unwrap-or`, `unwrap-or-else`)
- Result combinators: `map-ok`, `map-error`, `and-then`, `or-else`, `unwrap-or`, `unwrap-or-else` — compiler forms that decompose operand types structurally, so transformation chains never hit the mirror-match inference wall — plus `ok`/`ok-or` bridges between `Result` and `Maybe` and `try` propagation on `(Maybe T)`, so the two optional types compose instead of parallel-matching everywhere
- shared ownership: `(rc value)` moves values into immutable refcounted sharing — clone is a bump, recursion through rc indirection makes linked structures finite-sized, match/field access read transparently — and `examples/interp.lust` runs its lexical environments as persistent rc chains where capture is O(1)
- mutable shared ownership: `(rc-mut T)` is single-threaded `Rc<RefCell<T>>` interior mutability — `(with-ref cell f)` / `(with-mut cell f)` scope the borrows inside callbacks so no guard types or lifetimes leak into the language, `(rc-set! cell value)` evaluates the replacement before borrowing so self-referential updates never trip the `RefCell`, and conflicting borrows panic dynamically exactly like Rust
- streaming I/O: `reader`/`writer` are move-only buffered stream handles — `open-reader`/`open-writer`/`open-appender`/`stdin-reader` compose files and pipes in one type, `read-line!`/`write-line!`/`flush!` mutate in the `push!` place discipline with honest nested `Result`s, invalid UTF-8 is an `Err` rather than a panic, and handles are `Send` so worker threads can own them
- threads: `(arc T)` / `(arc-mut T)` / `(thread T)` mirror `Arc`/`Mutex`/`JoinHandle` exactly — `thread-spawn` runs a `move` closure, `thread-join` consumes the handle for `(Result T string)` with panic payloads extracted, `with-lock` scopes the guard inside a callback, poisoned mutexes panic rather than reading inconsistent state, and rustc remains the `Send` authority so capturing single-threaded `rc` cells in a thread is the compiler error it should be
- hash maps and sets: `(hashmap K V)` / `(hashset T)` with move-in insertion, copy-or-borrow lookups (`map-get` / `map-get-ref` / `map-get-mut` into the prelude `Maybe`), zero-cost `str` lookup keys against `string`-keyed tables, and ownership-shaped iteration yielding `(Pair K V)` — user structs/enums derive `Eq`/`Hash` exactly when their contents admit them, so user types work as keys, and `examples/wordfreq.lust` counts with the insert-or-increment loop instead of sort-then-scan gymnastics
- vector sorting: `(sort! place)` ascending stable sort for totally ordered elements, `(cmp a b)` three-way comparison into the prelude `Ordering` enum, and `(sort-by! place comparator)` for user-defined ordering — floats are deliberately refused so NaN policy is never a silent default, user types order explicitly through comparators instead of incidental field-order lexicographic derives, and `examples/wordfreq.lust` ranks with a one-line frequency comparator instead of hand-rolled quicksort
- environment, time, and paths: `(env-var name)` into the prelude `Maybe` (mutation deliberately absent — it is unsafe in Rust 2024), `(unix-time-ms)` wall clock and `(mono-time-ms)` monotonic measurement with negative-clamping `(sleep-ms n)`, and textual `std::path` decomposition (`path-join`/`path-parent`/`path-file-name`/`path-stem`/`path-extension`) plus recursive `create-dir-all` and `remove-file` — scripts traverse and manipulate real filesystems without leaving the language
- variant constructor shorthand: `(Ok x)` in call position constructs the enum with type arguments inferred from payloads and expected-type context, ambiguity and visibility errors naming candidates and qualified paths — interpreter-shaped code reads like the ML it is, and `examples/interp.lust`, a lexically-scoped Lisp interpreter with closures and environments, never writes a make-wrapped enum
- explicit lifetimes: `'a`/`'static`/`'_` on `defstruct`/`defenum`/`defn` and `(str 'a)`/`(ref 'a T)`/`(mutref 'a T)` unblock reference-typed struct and enum fields (`View<'a>`, `Slice<'a, T>`, `MutSlot<'a>`) while keeping unannotated borrows ergonomic and `rustc` as the lifetime authority
- trait associated types: `(type Item)` in `deftrait`, `(type Item Type)` in `impl`, and `(assoc T Item)` / `(assoc T Trait Item)` projections with eager normalization at concrete types
- bidirectional Rust interop: call external Rust `.rlib` crates via `[extern]` in `lust.toml` + `(defextern ...)` (SHA-256 cache-tracked), and export Lust libraries via `lust build --lib` / `lust emit --lib` with `pub` Rust visibility
- real-world multi-file dogfood CLI: `examples/logtool/` combines `lust.toml`, modules, explicit lifetimes, trait associated types and default methods, streaming I/O, hash maps, `sort-by!`, threads + `arc-mut`, `Result`/`Maybe` + `try`, and hygienic macros
- self-contained WebGPU scaffolding: `lust new --webgpu` embeds and copies `std/wgpu.lust`, `std/game.lust`, and the two host crates, producing a package whose native headless checksum and browser triangle both run without a Lust source checkout
- versioned library packages: `[dependencies]` supports path, local-directory registry, and git sources with semver requirements, transitive dependency/crate merging, pinned commits and content hashes, atomic deterministic `lust.lock`, `--locked` verification, and cycle/tamper diagnostics
- Cargo-backed Rust crates: `[crates]` generates a Cargo build graph automatically (including crates required by Lust libraries), merges features and `default-features` across the package graph, seeds exact `Cargo.lock` contents into `lust.lock`, shares one dependency build cache, and uses fat-LTO/single-codegen-unit release profiles for small optimized browser wasm artifacts
- first-class browser/WASM pipeline: `--target wasm32-unknown-unknown` across `check`/`emit`/`build`/`test`, `cfg`/`cfg-if` target conditional compilation, `lust build --web` self-contained browser bundles (`index.html`, ABI-aware `loader.js`, `.wasm`, `.lustmap.json`, scripts/assets), and `lust serve` with correct MIME/COOP/COEP/path hardening plus recursive live-reload SSE
- typed browser interop: `defopaque` foreign handles, `defextern` methods/associated functions/generics/external Rust trait bounds, `(callback ...)`, `(async ...)`, `(js ...)`, trusted `(c ...)` imports, `defexport js|c`, `defasync`/`await`/`block-on`/`spawn-local`, and local trait impls for opaque types
- GPU data layout: `(repr C)`/`(repr transparent)`, validated `(derive Copy Pod Zeroable Default)`, fixed-size `(array T N)` lowering to `[T; N]`, `size-of`/`align-of`/`to-le-bytes`, `include-str`/`include-bytes`, and `f32`/`f64` math plus `std/math.lust` vector/matrix/quaternion types
- browser-safe host behavior: `println`/`eprintln` lower to console imports and clocks to `performance.now()` on WASM, while filesystem/environment/process/thread/sleep builtins are rejected up front with actionable `LST6028` diagnostics instead of dead stubs
- checked shader workflow: inline `(wgsl "...")` literals and embedded `.wgsl` assets are parsed and semantically validated by `naga` as `LST6027` diagnostics with shader spans; `std/wgsl.lust` is an optional macro-library fragment builder that still produces compile-time-checked literals
- WebGPU and game libraries: `std/wgpu.lust` exposes explicit handle-based device/pipeline/buffer/texture/sampler/bind-group/render/compute/readback APIs with explicit deterministic resource teardown through `host/lust-wgpu`; `std/game.lust` exposes persistent rAF game loops, fixed timestep, keyboard/mouse/pointer/touch/gamepad input, DPR/resize state, Web Audio with explicit decoded-buffer teardown and input-gesture autoplay resume, async `fetch`, and frame/memory telemetry through `host/lust-game`
- live browser verification: `scripts/browser_smoke_test.sh` drives headless Chromium/Chrome over CDP — raw and wasm-bindgen boot, JS import/export FFI, WebGPU adapter, sprite-game render/input/asset/audio checksums plus canvas-compositor screenshot validation, compute readback, panic source/macro mapping, and live reload — in `./verify` and CI
- canonical formatting
- native binaries through `rustc`

The agent-facing tooling adds: a transactional patch API (byte-exact span operations, whole-definition operations, graph-aware rename that follows references across module files and rewrites every file in one rolled-back transaction) and an MCP stdio server exposing every compiler surface as tools.

Example:

```lisp
(defn fib ((n i64)) i64
  (if (< n 2)
    n
    (+ (fib (- n 1)) (fib (- n 2)))))

(defn main () unit
  (println (fmt "fib(20) = {}" (fib 20))))
```

Generic types and functions use explicit type parameters while inferring call-site arguments structurally (and `(Maybe T)` is built into the prelude):

```lisp
(defn main () unit
  (println (unwrap-or (index-of "hello world" "world") 0))
  (println (unwrap-or (map-some (index-of "abc" "b") (fn ((i usize)) (+ i 10))) 0)))
```

## Why this is different

Closest prior art:

| Project | Relationship |
| --- | --- |
| Carp | Closest philosophical ancestor: statically typed Lisp with ownership/linear types and no GC, but it implements its own memory system and compiles to C rather than delegating those semantics to Rust. |
| Knave | Closest direct competitor: Lisp compiled to readable Rust with inferred types/ownership. Lust differs by emphasizing explicit cost/type boundaries and an agent/compiler protocol. |
| rust-but-lisp / rlisp | Demonstrates the thin s-expression-to-Rust translation strategy, but is primarily a syntax experiment. |
| Oxur | Explores Rust semantics and bidirectional Rust interop through an s-expression surface. |
| Loon | Explores ownership inference, effects, macros, tooling, and AI integration, but is not principally a Rust-codegen native compiler. |
| crab-scheme, scheme-rs, CapyScheme | Sophisticated Scheme implementations in Rust, but they implement Scheme semantics rather than Rust ownership semantics. |
| Zerolang, Lom, fastC, ANCP, Anvil | Important agent-native language/tooling prior art; generally not the combination of static Rust-native ownership semantics and homoiconic macros. |

Lust's intended whitespace is the intersection: **Rust-native systems semantics + Lisp homoiconicity + machine-first compiler repair and inspection interfaces**.

## Agent-first compiler surface

Every major command can emit a versioned JSON envelope:

```json
{
  "schemaVersion": 1,
  "tool": { "name": "lust", "version": "1.0.0" },
  "command": "check",
  "input": "examples/fib.lust",
  "ok": true,
  "diagnostics": []
}
```

Diagnostics have stable `LST....` codes, source spans in both byte and line/column coordinates, expected/actual fields where applicable, backend rustc codes, and structured byte-exact fixes.

The agent loop is deliberately explicit:

1. `lust check file.lust --json` obtains normalized frontend and rustc diagnostics.
2. `lust inspect file.lust --json` obtains resolved definitions and references with token-exact spans.
3. `lust patch` applies transactional edits — byte-exact span operations, whole-definition operations, and graph-aware rename — against original-document coordinates, then recompiles and reports `verificationOk`. Optional `baseSha256` chaining prevents silently clobbering concurrent edits.
4. `lust mcp` serves all compiler surfaces as MCP tools over stdio for direct agent-harness integration.
5. `lust expand file.lust` inspects macro expansion without guessing what a macro did.
6. `lust fix file.lust --dry-run --json` previews mechanical repairs; `fix` re-verifies the repaired virtual source and reports `verificationOk`.

A key detail: backend suggestions are translated back to Lust rather than copied blindly. Rust's postfix `.clone()` suggestion becomes surface syntax `(clone value)` before it is applied.

## Commands

| Command | Purpose |
| --- | --- |
| `lust check FILE [--target TRIPLE] [--json] [--frontend-only]` | parse, expand, type-check, and rustc/cargo-check for host or wasm targets |
| `lust expand FILE [--json]` | print macro-expanded Lust |
| `lust emit FILE [-o OUT] [--target TRIPLE] [--source-map MAP] [--lib] [--json]` | print or write generated Rust (`--lib` exports `pub` items; `--source-map` writes `.rs` -> `.lust` map) |
| `lust build FILE [-o BIN] [--target TRIPLE] [--web] [--locked] [--source-map MAP] [--release] [--lib] [--json]` | build native/wasm binaries, `.rlib`s, Cargo crate graphs, or self-contained browser bundles |
| `lust map-trace --map MAP.json [--trace FILE] [--json]` | remap Rust panic, DWARF, and PDB stack frames back to `.lust` files and lines |
| `lust run FILE [--release] [--json]` | build and execute |
| `lust serve [DIR] [--port N]` | local COOP/COEP dev server with `application/wasm`, traversal hardening, and recursive live-reload SSE |
| `lust new DIR [--lib\|--webgpu]` | scaffold a binary, library, or self-contained runnable WebGPU triangle package |
| `lust test [PATH] [--filter SUBSTR] [--seed N] [--no-doc] [--json]` | run `(deftest ...)` suites, fenced ```` ```lust ```` doc-tests, and SplitMix64 property tests |
| `lust repl [--load FILE] [--json]` | interactive REPL with transactional definitions, `:load`/`:type`/`:expand`/`:rust`/`:defs`/`:clear`, and NDJSON mode |
| `lust cache [status\|prune\|clear\|export\|import] [BUNDLE] [--dir DIR] [--max-entries N] [--json]` | inspect, prune, clear, or export/import SHA-256-verified `LUSTCACHE1` offline cache bundles |
| `lust fmt FILE [--check] [--write] [--json]` | canonical formatting (preserving comments in all positions, including special-form headers) |
| `lust fix FILE [--dry-run] [--fix-id ID] [--apply-reviewed] [--json]` | structured repair and verification |
| `lust inspect FILE [--json]` | resolved symbol/reference graph |
| `lust patch FILE [--ops PATCH.json] [--dry-run] [--require-clean] [--json]` | transactional exact edits: spans, definitions, graph-aware rename (including `assoc`, `defextern`, lifetimes) |
| `lust lsp` | zero-dependency Content-Length stdio LSP server (diagnostics, hover, definition, references, symbols, rename, fmt) |
| `lust mcp` | serve compiler tools over Model Context Protocol stdio |
| `lust guide [--json]` | embedded versioned language guide |

`lust guide --json` is the most compact way for an agent to discover the implemented grammar without reading the compiler.

## Performance model and smoke benchmark

Lust does not implement a garbage collector or a bespoke optimizer. It emits Rust and lets `rustc`/LLVM optimize. Runtime performance should therefore be close to equivalent Rust for the current expression-oriented subset, aside from any explicit copies or clones written in the source.

The benchmark suite in `bench/` (`python3 bench/run.py`, results in `bench/results.json`) measures two families reproducibly:

**Runtime parity** — four kernel pairs (recursion, vector iteration, string building, closure dispatch) compiled in release mode and timed best-of-five, process wall time, with output equality validated. Lust-generated binaries land within noise of the handwritten Rust equivalents — measured ratios 0.98×–1.09× across the kernels on this machine. This is evidence the pipeline adds no runtime interpreter or GC overhead: the generated code *is* the Rust it compiles to.

**Compile latency** — `lust check` invokes rustc with `--emit=metadata`, so validation never runs codegen. End-to-end check latency scales with input size, measured on synthetic programs:

| functions | `lust check` | rustc `--emit=metadata` baseline | frontend overhead |
|---|---|---|---|
| 10 | ~27 ms | ~25 ms | ~1–2 ms |
| 100 | ~39 ms | ~34 ms | ~5–6 ms |
| 500 | ~110 ms | ~74 ms | ~26–36 ms |

rustc dominates end-to-end latency as expected; the frontend adds single-digit-millisecond overhead for typical agent-sized files. Repeat checks hit a content-hash cache keyed on the program, flags, and `rustc --version` — warm no-change checks skip the rustc invocation entirely (measured ~7.9× on 500-function programs), so agent edit-check loops mostly measure the frontend alone.

## Advantages

- native optimized binaries through the mature Rust/LLVM backend
- memory safety, ownership, moves, borrowing, and drops without designing a new borrow checker
- no garbage collector and no large language runtime
- homoiconic syntax is easy for agents to parse, generate, diff, and macro-expand
- explicit annotations and explicit cloning make costs visible to both humans and agents
- generated Rust is inspectable and auditable
- structured diagnostics/fixes make compiler-guided repair programmable
- small implementation surface: the project can focus on language design rather than reimplementing LLVM and ownership checking

## Disadvantages and design risks

- requires a Rust toolchain and inherits rustc compile times
- not a full R7RS Scheme implementation (no `call/cc` first-class continuations or full Scheme stdlib; numeric tower, persistent collections, `defsyntax`, `defproc`, `defgen`, `dynamic-wind`, and proper tail calls are explicit-cost opt-in features)
- Rust ownership errors are inherently difficult to map back through macros and generated Rust perfectly
- explicit annotations are safer for agents but more verbose than inference-first Lisp designs
- `defproc` procedural macros are deliberately sandboxed and step-capped (no compile-time filesystem, network, or process I/O)
- modules are whole-program compilations even across packages; there is no central published-package index or separate/binary package compilation yet (semver/git/path registry resolution and reproducible locks do ship)
- user traits are non-generic with concrete-type impls only (no supertraits or trait objects); generic inference is deliberately local
- reading with `at` requires copyable element types; non-copy reads use `at-ref` plus explicit `clone`

## Repository layout

- `src/lexer.rs`, `src/parser.rs` — tokenization and homoiconic AST parsing
- `src/expand.rs` — hygienic `defmacro`, `defsyntax` (`syntax-rules`), and sandboxed `defproc` procedural macros with multi-span provenance stacks
- `src/check.rs`, `src/types.rs`, `src/typed.rs` — semantic checking, explicit lifetimes, trait associated types, bidirectional closure return inference, generators, restarts, and typed AST
- `src/codegen.rs` — Rust emission (binary, `--lib`, and test harness), TCO lowering, zero-alloc generator state machines, demand-emitted tower/`sexpr`/persistent/prop runtimes, and `--source-map` / `map-trace` remapping
- `src/backend.rs` — rustc JSON ingestion, diagnostic normalization, streaming SHA-256 atomic cache with pruning and `LUSTCACHE1` offline bundles, fix translation
- `src/diagnostic.rs` — frozen `SCHEMA_VERSION`, `MCP_PROTOCOL_VERSION`, and `DIAGNOSTIC_CODES` registry
- `src/inspect.rs` — multi-file resolved symbol/reference graph (including `test`, `fn-value`, `assoc` projections, and lifetimes)
- `src/format.rs` — comment-preserving canonical formatter (including special-form header comments)
- `src/guide.rs` — embedded machine-readable language guide and diagnostic registry
- `src/project.rs`, `src/manifest.rs`, `src/packages.rs` — module-graph loading, `lust.toml` manifests, versioned path/registry/git dependencies, transitive crate merging, and authoritative `lust.lock` resolution
- `src/patch.rs` — transactional patch engine (byte-exact spans, definition operations, graph-aware rename)
- `src/lsp_server.rs` — zero-dependency Content-Length stdio LSP server
- `src/mcp_server.rs` — MCP stdio server (`2025-06-18`) exposing all 10 compiler tools
- `src/target.rs`, `src/cargo_graph.rs`, `src/web.rs`, `src/shader.rs` — target triples & `cfg`/`cfg-if`, Cargo `[crates]` graph generation, ABI-aware browser bundles, panic source remapping, and naga WGSL validation
- `src/main.rs`, `src/cli/` — `lust` CLI dispatch (`new.rs`, `serve.rs`, `test.rs`, `repl.rs`, `fix.rs`, `patch.rs`, `driver.rs`, `output.rs`)
- `std/` — pure-Lust `std/math.lust`, `std/ecs.lust`, `std/wgsl.lust`, `std/wgpu.lust`, and `std/game.lust`
- `host/` — `lust-wgpu` and `lust-game` Rust host crates implementing explicit GPU/browser capabilities behind typed Lust FFI
- `tests/end_to_end.rs` — end-to-end compiler, interop, MCP, and repair tests
- `examples/` — runnable language examples, including `examples/logtool/`, `examples/webgpu_game/`, and `examples/webgpu_compute/`
- `bench/` — runtime parity and compile-latency benchmark suite (`python3 bench/run.py --check`)
- `scripts/generate_banner.py` — auto-generates and XML-validates `assets/banner.svg` from `Cargo.toml` and `ROADMAP.md` (`--check` runs in `./verify`)
- `scripts/browser_smoke.mjs`, `scripts/browser_smoke_test.sh` — zero-npm headless Chromium/Chrome CDP oracle for raw/bindgen WASM boot, WebGPU game/compute, panic mapping, FFI, and live reload
- `verify` — full local verification gate (banner, fmt, clippy, tests, browser smoke, examples, bench kernels, `examples/logtool`, WebGPU examples)

## Verification

Fast validation tiers:

```sh
cargo check
cargo test --lib
cargo test --test end_to_end
cargo clippy --all-targets -- -D warnings
```

Full local validation and benchmark regression check:

```sh
./verify
python3 bench/run.py --check
```

`./verify` includes the browser smoke when `node`, a Chromium/Chrome executable, and the `wasm32-unknown-unknown` Rust target are installed; GitHub Actions installs the wasm target and uses the runner's Chrome. The smoke uses software WebGPU/WebGL flags and a throwaway browser profile, so it requires no GPU or display server.

## Versioning (SemVer)

Lust follows [Semantic Versioning 2.0.0](https://semver.org/) for `Cargo.toml` (`MAJOR.MINOR.PATCH`):

- **MAJOR** (`2.0.0`, `3.0.0`, …): breaking language syntax/semantics, CLI contract removals, or breaking changes to registered `LSTxxxx` diagnostic codes.
- **MINOR** (`1.x.0`): backwards-compatible language features, builtins, or CLI subcommands.
- **PATCH** (`1.0.x`): bug fixes, diagnostic span/wording fixes, performance improvements, and documentation updates.

Protocol and roadmap versions are tracked separately:

- **JSON envelope & source maps** use `schemaVersion` (`1`), which permits additive optional fields; breaking changes increment `SCHEMA_VERSION` in `src/diagnostic.rs`.
- **MCP server** tracks `MCP_PROTOCOL_VERSION` (`2025-06-18`).
- **Pre-release banner** (`assets/banner.svg`) is auto-generated from `Cargo.toml` and `ROADMAP.md` by `scripts/generate_banner.py` (currently showing `v3.0` now that the v3 roadmap milestone is complete, and checked by `./verify`).

## Roadmap

All **`v0.2.x`–`v1.0.0`** milestones, **100% of `v2.0` Scheme Nice-to-Haves**, **100% of `v2.0` Tooling & Ecosystem**, and **100% of `v3.0` Browser WebGPU Games / Library System / WASM Platform** items are implemented and browser-verified on `master`. Remaining work is the deeper **`v2.0` Language & Compiler Architecture** track: separate/incremental compilation databases, ownership inference hints, effect/capability annotations, generic traits/supertraits/trait objects, broader bidirectional inference, a central published-package index with binary artifacts, and structured concurrency.

See `ROADMAP.md` for the full checklist and `SPEC.md` for the frozen `v1.0.0` contract plus implemented `v2.0` extensions.

## License

Lust is licensed under the [MIT + NO CLAUDE License (MITNC-1.0)](LICENSE). This is a custom source-available license, not OSI-approved open source: MIT-style permissions apply except to the Excluded Parties defined in the license.

The self-contained WebGPU scaffold copies the license alongside the embedded `std/` and `host/` runtime sources so redistributed template code carries the required notice.
