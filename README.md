<p align="center">
  <img src="assets/banner.svg" alt="Lust — A Rust-native, agent-first Lisp" width="100%">
</p>

<h1 align="center">Lust</h1>

<p align="center">
  A <strong>Rust-native, agent-first Lisp</strong> that compiles homoiconic <code>.lust</code> source to readable, native Rust with zero hidden GC and a frozen JSON/MCP/LSP compiler protocol.
</p>

<p align="center">
  <a href="Cargo.toml"><img alt="Version" src="https://img.shields.io/badge/version-v1.0.0-f97316?style=flat-square"></a>
  <img alt="Roadmap" src="https://img.shields.io/badge/v5.0-complete-38bdf8?style=flat-square">
  <img alt="Backend" src="https://img.shields.io/badge/backend-rustc%20(native)-1e293b?style=flat-square">
  <img alt="Protocol" src="https://img.shields.io/badge/protocol-JSON%20%C2%B7%20MCP%20%C2%B7%20LSP-a855f7?style=flat-square">
  <img alt="Tests" src="https://img.shields.io/badge/tests-134%20unit%20%2B%20286%20e2e-22c55e?style=flat-square">
</p>

---

Lust is a **Rust-native, agent-first Lisp**. Source files use `.lust` and the compiler binary is `lust`.

It is not merely parentheses around Rust syntax, and it does not reimplement a garbage collector or borrow checker. The core bet is:

1. a small homoiconic language can be generated, inspected, and repaired reliably by coding agents;
2. Rust should own the hard parts of systems semantics — type checking, ownership, borrowing, drops, optimization, and native code generation;
3. the compiler should expose a frozen machine protocol (JSON, MCP, LSP, source maps) rather than only human terminal text.

**Status:** **`v1.0.0`** core contract frozen (`Cargo.toml` `1.0.0`, `schemaVersion: 1`, MCP stdio `2025-06-18`, locked `132`-code `LST0001`/`LST1xxx`–`LST8xxx` diagnostic registry, reproducible builds), with **all `v2.0`, `v3.0`, `v4.0`, and `v5.0` P0–P3 milestones shipped on `master`**. The banner (`assets/banner.svg`) is auto-generated from `Cargo.toml` + `ROADMAP.md` by `scripts/generate_banner.lust`.

## What works today

### Core language, types, and control flow

- explicitly typed `defn`, `defconst`, `deftype`, `defstruct`, `defenum`, `deftrait`, and `impl`, with generics on structs, enums, type aliases, and functions (structural local inference, expected-type propagation, trait bounds including `(rust "crate::Trait")` external FFI bounds, default trait methods, and associated types with `(assoc T Item)` / `(assoc T Trait Item)` projections)
- primitives and built-in types: `unit`, `bool`, `char`, `i8`–`i128`/`isize`, `u8`–`u128`/`usize`, `f32`/`f64` (with `inf`/`neg-inf` and `is-nan?`/`is-finite?`/`is-infinite?`), bitwise/shift/bit-count/euclid and explicit `wrapping-*`/`saturating-*`/`checked-*` integer ops, `never`, `str`/`string`, `(vec T)`, `(array T N)`, `(tuple A B ...)`, `(hashmap K V)`/`(hashset T)`, `(ref T)`/`(mutref T)`, `(rc T)`/`(rc-mut T)`, `(arc T)`/`(arc-mut T)`/`(thread T)`, `reader`/`writer`, `(iter T)`, and `(future T)` — with no implicit numeric conversion (explicit `as` casts)
- explicit lifetimes (`'a`/`'static`/`'_`) on `defstruct`/`defenum`/`defn` and `(str 'a)`/`(ref 'a T)`/`(mutref 'a T)`, unblocking borrowed struct/enum fields while keeping unannotated borrows ergonomic and `rustc` as the lifetime authority
- closures and first-class `defn` values: `(fn ((x T) ...) [-> R] body ...)`, `(fn move ...)`, bare `defn` and `pub module/fn` values (zero-overhead `impl Fn` in call positions, automatic `Box<dyn Fn>` + `+ 'static` inference for storage positions)
- `let`/`let*` with irrefutable destructuring (`(pair a b)`, `(tuple a b ...)`, `(Struct field (mut f) (f pat) _)`, nested patterns across `let`/`let*`/internal `define`/`for`), struct update syntax (`(make Point (.. prev) (x 2))`), internal `define` (value and mutually recursive function groups), `letrec` (zero-allocation inner `fn` lowering with capture forwarding), multi-arity `defn` clauses, and optional/default (`(name Type default)`) + rest (`(& name (vec T))`) parameters
- proper tail-call lowering (`loop`/`continue` for self-recursion and enum state-machine dispatchers for mutual tail-recursive `defn`/`letrec` SCCs)
- expression-oriented `if`, `while`, `for` (vectors, maps, sets, generators, and `(range lo hi)`), `case` literal shorthand, exhaustive `match` (enum variants, structs with `..`, tuples, fixed-size arrays, `(range lo hi)` / `(range= lo hi)`, nested patterns, `or`-patterns, guards, arbitrary-depth reference/`rc` matching, variant constructor shorthand), `return`, `break`, `continue`, generalized `set!` places, `dynamic-wind`/`unwind-protect` (stack `Drop` guards), and zero-allocation `defgen`/`yield`/`gen-next!` lazy `Iterator` generators

### Macros, metaprogramming, and opt-in Scheme runtimes

- `defmacro` (multi-clause arity discrimination, `quasiquote`/`unquote`/`unquote-splicing`), `defsyntax` (R7RS `syntax-rules`-style pattern macros with `_`, literals, `x:ident`/`x:expr`/`x:ty` fragment specifiers, nested structural matching, and `...` ellipses), and `defproc` (sandboxed, 10,000-step-capped pure AST evaluator with recursive/sibling helper proc calls, checked integer arithmetic, and zero compile-time I/O) — all supporting `pub` cross-module export, lexical binder hygiene, and natural-span `expansionStack` provenance
- prelude macros (`when`, `unless`, `cond`, `unwrap`, `expect`) and prelude types (`Result`, `Maybe`, `Pair`, `ProcessOutput`, `Ordering`, `Condition`, `Restart`)
- `Result`/`Maybe` combinators (`map-ok`, `map-error`, `and-then`, `or-else`, `unwrap-or`, `unwrap-or-else`, `map-some`, `ok`, `ok-or`), early-return `try` (with optional `(try expr map-err-fn)` error conversion and early `return`/`try` in `-> ReturnType`-annotated closures), `(with-context res msg)`, and structured restart conventions (`cond-err`, `with-restarts`, `or-recover`)
- value-level `quote`, nested `quasiquote`/`unquote`/`unquote-splicing`, and demand-emitted `sexpr` runtime (`sexpr-sym`/`int`/`float`/`str`/`bool`/`char`/`list`/`to-string`/`tag`/`items`)
- demand-emitted numeric tower (zero bloat when unused, no implicit promotion): arbitrary-precision `bigint`, exact reduced `rational`, and `Copy` Cartesian `complex`
- demand-emitted persistent immutable collections (`Rc` structural sharing): `(plist T)`, 32-way radix trie `(pvec T)`, 32-way bitmap HAMT `(pmap K V)`, and `(pset T)`

### Ownership, concurrency, and standard library

- explicit `ref`, `mutref`, `deref`, and `clone`; operator transparency peels one reference layer per side, `mutref` coerces into shared `ref` expectations, `str` allocates into `string` explicitly at boundaries, and references to `string` borrow freely into `str`
- immutable shared ownership `(rc T)` and single-threaded interior mutability `(rc-mut T)` with scoped `with-ref`/`with-mut`/`rc-set!`
- thread-safe `(arc T)` / `(arc-mut T)` / `(thread T)` with `thread-spawn`, `thread-join`, `with-lock`, `arc-set!`, and `rustc`-enforced `Send`/`'static` safety
- buffered streaming I/O (`reader`/`writer`, `open-reader`/`open-writer`/`open-appender`/`stdin-reader`, `read-line!`/`read-rest!`/`write-string!`/`write-line!`/`flush!`, `eprint`/`eprintln`), filesystem/process/env/time/path ops (`read-file`, `read-dir`, `write-file`, `create-dir-all`, `remove-file`, `file-exists?`, `is-dir?`, `is-file?`, `path-*`, `env-var`, `unix-time-ms`, `mono-time-ms`, `sleep-ms`, `args`, `exit`, deadlock-free `run-program`)
- strings, chars, vectors, bytes, and tables: `lines`, `split`, `split-whitespace`, `join`, `trim`, `replace`, `contains`, `starts-with`, `ends-with`, `uppercase`, `lowercase`, `parse-int`, `int-parses?`, char-indexed `slice`/`char-len`/`index-of`, `chars`, `digit?`/`alphabetic?`/`whitespace?`, `push!`/`pop!`/`swap!`, `at-mut`, `vec-with-capacity`/`vec-clear!`/`vec-truncate!`/`vec-insert!`/`vec-remove!`/`vec-reverse!`/`vec-contains?`/`vec-extend!`, `str-as-bytes`/`from-utf8`/`bytes-slice`, `zip`/`enumerate`, `cmp`/`sort!`/`sort-by!` (refusing floats to keep NaN policy explicit), and zero-cost `str` lookup plus `map-keys`/`map-values` on `hashmap`/`hashset`

### Modules, packages, and Cargo interop

- multi-file modules (`(mod geometry)`, `(mod math/vec2)`), `pub` visibility, `(pub use mod/item [alias])` re-exports, circular imports tolerated, and per-file diagnostic attribution
- versioned `[dependencies]` in `lust.toml`: `path`, local-directory `registry`, and `git` sources with semver requirements, transitive dependency and `[crates]` merging, pinned commits and SHA-256 content hashes (symlink-escape checked before reading/hashing), atomic deterministic `lust.lock`, `--locked` verification, and cycle/tamper diagnostics (`LST6025`)
- Cargo-backed `[crates]` build graphs (including crates declared by Lust dependencies), Cargo-style feature/`default-features` unification, `Cargo.lock` seeding into `lust.lock`, one shared dependency cache, and fat-LTO/single-codegen-unit release profiles for browser wasm cdylibs (legacy `[extern]` prebuilt `.rlib` crates remain supported for single-rlib workflows)
- `lust build --lib` / `lust emit --lib` exporting `pub` Lust definitions as `pub` Rust items

### Browser, WASM, and WebGPU (`v3.0`)

- first-class `--target <triple>` (e.g. `wasm32-unknown-unknown`) across `check`/`emit`/`build`/`test`, `cfg`/`cfg-if` target conditional compilation, and `lust build --web` self-contained bundles (`index.html` with HTML-escaped metadata, ABI-aware `loader.js` with concurrent `.lustmap.json` fetching, `.wasm`, scripts/assets with collision/path checks, optional `wasm-bindgen`/`wasm-opt`)
- `lust serve` loopback dev server with `application/wasm`, COOP/COEP/`nosniff` headers, percent-decoded/backslash-rejected canonical path checks, bounded request/header reads, exact reload-route matching, and recursive `/__lust_reload` SSE
- typed browser interop: `defopaque` foreign handles, `defextern` methods/associated functions/generics/external Rust trait bounds, `(callback ...)`, `(async ...)`, `(js ...)`, trusted `(c ...)` imports, `defexport js|c`, `defasync`/`await`/`block-on`/`spawn-local` (with expected-type inference across all three), and local trait impls for opaque types
- GPU data layout & assets: `(repr C)`/`(repr transparent)`, validated `(derive Copy Pod Zeroable Default)`, fixed-size `(array T N)` -> `[T; N]`, `size-of`/`align-of`/`to-le-bytes`, `include-str`/`include-bytes`, `f32`/`f64` math stdlib, `std/math.lust` (`Vec2`/`Vec3`/`Vec4`/`Quat`/`Mat4`), and `std/ecs.lust` (generational-handle ECS)
- browser-safe host behavior: `println`/`eprintln` lower to console imports and clocks to `performance.now()` on WASM, while blocking filesystem/stream/env/process/thread/sleep builtins fail up front with actionable `LST6028` diagnostics
- `naga`-validated WGSL: embedded `.wgsl` assets and inline `(wgsl "...")` literals report structured `LST6027` diagnostics with spans; `std/wgsl.lust` offers optional fragment-builder macros that still emit compile-time-checked literals
- `std/wgpu.lust` + `host/lust-wgpu`: explicit nonzero handle-based device/pipeline/compute-pipeline/buffer/texture/sampler/bind-group/render/compute/readback APIs, deterministic `destroy-*` teardown, bounds-checked uploads/readbacks, wrap-safe handles, native `PollType::Wait` completion and automatic fallback-adapter retry
- `std/game.lust` + `host/lust-game`: persistent single-closure `requestAnimationFrame` loop, validated fixed-timestep helpers, keyboard/mouse/pointer/touch/gamepad input, batched DPR/resize metrics, Web Audio with explicit `destroy-audio` and gesture autoplay resume, async `fetch`, and frame/linear-memory telemetry
- self-contained `lust new --webgpu` scaffold embedding `std/wgpu.lust`, `std/game.lust`, both host crates, and `LICENSE` copies — runnable natively and in browsers with no Lust source checkout

### Tooling and verification

- canonical comment-preserving formatting (`lust fmt`, including special-form header comments, `(effects ...)` headers, `defstruct pub`/`defenum pub`, struct-variant `defenum`, `deftype`, `letrec`, and `--range START:END`), structured repair (`lust fix` translating rustc suggestions back into `.lust` plus `LST3502` redundant-clone removal), transactional multi-file `lust patch` (byte-exact spans, whole-definition ops, graph-aware rename including `const`/`trait`/`impl-method`/variant fields, plus `convert-to-ref` and `extract-function`), `--source-map` + `lust map-trace`, `lust test` (`deftest`, SplitMix64 property tests, fenced ```` ```lust ```` doc-tests, `--parallel`/`--jobs N`, `--snapshot`/`--update-snapshots`, `--bench`), `lust repl` (persistent history + `:history`/`:effects`/`:hints`/`:expand`/`:type`/`:doc`), `lust cache` (`LUSTCACHE1` offline bundles + `incrementalDb` hit/miss stats + `.rlib` cache & pruning), `lust registry index|fetch`, `lust tree`/`outdated`/`audit`, `lust lsp` (incremental `didChange`, completion, signatureHelp, codeAction, inlayHint, semanticTokens/full, workspace/symbol, hover, definition, references, rename, fmt), and `lust mcp` (**15** core tools over stdio)
- higher-order effect inference (through `dyn Trait`, trait/default methods, `FnValue`, `Print`/`Stream`) and optional `(effects pure | io fs net thread gpu ...)` enforcement (`LST3044`), additive `ownershipHints` (`borrow-param`, `mutref-param`, `redundant-clone`, `unused-let`, `dead-defn`, `redundant-lifetime`), `contentHash`/`persistentId`, native `thread-scope`, cross-target `async-select`/`async-timeout`, and `std/concurrency.lust` (`CancelToken`, `join-all!`, `join-timeout-ms`, `select-first`, `thread-finished?`, typed `mpsc`/`oneshot` channels)
- dogfood examples: `examples/logtool/` (multi-file native CLI), `examples/webgpu_game/` (playable "Lust Starfall" browser WebGPU game), `examples/webgpu_compute/` (storage-buffer compute + typed readback), `examples/webgpu_3d/` (lit textured 3D cube with explicit layouts, depth, culling, viewport/scissor, and mipmaps), and `examples/desktop_game/` (headless runner + `winit`/`init_surface` guide)
- live browser oracle (`scripts/browser_smoke_test.sh`): headless Chromium/Chrome over CDP verifying raw and wasm-bindgen boot, JS import/export FFI, WebGPU adapter, sprite-game render/input/asset/audio checksums plus canvas-compositor screenshot validation, compute readback, panic source/macro mapping, fresh `lust new --webgpu` scaffold, and recursive live reload (all JSON/PNG assertions in pure Lust via `scripts/smoke_oracle.lust`)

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
3. `lust patch` applies transactional edits — byte-exact span operations, whole-definition operations, graph-aware rename (including `const`, `trait`, and `impl-method`), `convert-to-ref`, and `extract-function` — against original-document coordinates, then recompiles and reports `verificationOk`. Optional `baseSha256` chaining prevents silently clobbering concurrent edits.
4. `lust mcp` serves the 15 core compiler tools (`check`, `inspect`, `expand`, `emit`, `build`, `fix`, `run`, `patch`, `fmt`, `test`, `new`, `cache`, `registry`, `map-trace`, `guide`) over stdio for direct agent-harness integration.
5. `lust expand file.lust` (or a package directory) inspects macro expansion without guessing what a macro did.
6. `lust fix file.lust --dry-run --json` previews mechanical repairs; `fix` re-verifies the repaired virtual source and reports `verificationOk`.

A key detail: backend suggestions are translated back to Lust rather than copied blindly. Rust's postfix `.clone()` suggestion becomes surface syntax `(clone value)` before it is applied.

## Commands

| Command | Purpose |
| --- | --- |
| `lust check FILE [--target TRIPLE] [--json] [--frontend-only]` | parse, expand, type-check, and rustc/cargo-check for host or wasm targets |
| `lust expand FILE\|DIR [--json]` | print macro-expanded Lust (resolves `lust.toml` entry for package directories) |
| `lust emit FILE [-o OUT] [--target TRIPLE] [--source-map MAP] [--lib] [--json]` | print or write generated Rust (`--lib` exports `pub` items; `--source-map` writes `.rs` -> `.lust` map) |
| `lust build FILE [-o BIN] [--target TRIPLE] [--web] [--locked] [--source-map MAP] [--release] [--lib] [--json]` | build native/wasm binaries, `.rlib`s, Cargo crate graphs, or self-contained browser bundles |
| `lust map-trace --map MAP.json [--trace FILE] [--json]` | remap Rust panic, DWARF, and PDB stack frames back to `.lust` files and lines |
| `lust run FILE [--release] [--json] [-- ARGS...]` | build and execute, forwarding trailing arguments after `--` |
| `lust serve [DIR] [--port N]` | local COOP/COEP dev server with `application/wasm`, traversal hardening, and recursive live-reload SSE |
| `lust new DIR [--lib\|--webgpu]` | scaffold a binary, library, or self-contained runnable WebGPU triangle package |
| `lust test [PATH] [--filter SUBSTR] [--seed N] [--no-doc] [--target TRIPLE] [--parallel\|--jobs N] [--snapshot\|--update-snapshots] [--bench] [--json]` | run `(deftest ...)` suites, fenced ```` ```lust ```` doc-tests, and SplitMix64 property tests with parallel workers, snapshots, and release timing |
| `lust repl [--load FILE] [--json]` | interactive REPL with persistent history, `:load`/`:type`/`:expand`/`:rust`/`:effects`/`:hints`/`:doc`/`:history`/`:defs`/`:clear`, and NDJSON mode |
| `lust cache [status\|prune\|clear\|export\|import] [BUNDLE] [--dir DIR] [--max-entries N] [--json]` | inspect (including `incrementalDb` hit/miss & `.rlib` stats), prune, clear, or export/import SHA-256-verified `LUSTCACHE1` bundles |
| `lust fmt FILE [--check] [--write] [--range START:END] [--json]` | canonical formatting (preserving comments in all positions, including special-form headers and `(effects ...)`) |
| `lust fix FILE [--dry-run] [--fix-id ID] [--apply-reviewed] [--json]` | structured repair and verification |
| `lust inspect FILE [--json]` | resolved symbol/reference graph (`persistentId`, `contentHash`, `effects`, `ownershipHints`) |
| `lust patch FILE [--ops PATCH.json\|-] [--dry-run] [--require-clean] [--frontend-only] [--json]` | transactional exact edits: spans, definitions, graph-aware rename, `convert-to-ref`, `extract-function` |
| `lust lsp` | zero-dependency Content-Length stdio LSP server (incremental `didChange`, completion, signatureHelp, codeAction, inlayHint, semanticTokens, workspace/symbol, hover, definition, references, rename, fmt) |
| `lust registry index\|fetch DIR_OR_URL [-o PATH] [--json]` | generate deterministic `index.json` catalogs or fetch static-HTTP catalogs with offline cache fallback |
| `lust tree\|outdated\|audit [PATH] [--json]` | inspect package/workspace dependency trees, newer non-yanked versions, and lock/yank/pin audit findings |
| `lust mcp` | serve the 15 core compiler tools over Model Context Protocol stdio |
| `lust guide [--json]` | embedded versioned language guide |

`lust guide --json` is the most compact way for an agent to discover the implemented grammar without reading the compiler.

## Performance model and smoke benchmark

Lust does not implement a garbage collector or a bespoke optimizer. It emits Rust and lets `rustc`/LLVM optimize. Runtime performance should therefore be close to equivalent Rust for the current expression-oriented subset, aside from any explicit copies or clones written in the source.

The benchmark suite in `bench/` (`./bench/run`, implemented in pure Lust at `scripts/bench.lust`, checked-in baseline in `bench/results.json`) measures two families reproducibly:

**Runtime parity** — four kernel pairs (recursion, vector iteration, string building, closure dispatch) compiled in release mode and timed best-of-five, process wall time, with output equality validated:

| kernel | `bench/results.json` ratio (Lust / Rust) | outputs |
| --- | --- | --- |
| `closures` | 1.012× (8.10 ms / 8.01 ms) | agree |
| `fib` | 1.119× (9.04 ms / 8.08 ms) | agree |
| `strings` | 1.094× (1.87 ms / 1.71 ms) | agree |
| `vec_sum` | 1.004× (11.38 ms / 11.34 ms) | agree |

**Compile latency** — `lust check` invokes rustc with `--emit=metadata`, so validation never runs codegen. Checked-in baseline (`bench/results.json`) on synthetic programs:

| functions | `lust check` | rustc `--emit=metadata` baseline | pipeline overhead |
| --- | --- | --- | --- |
| 10 | 31.5 ms | 30.7 ms | 0.8 ms |
| 100 | 51.2 ms | 41.5 ms | 9.7 ms |
| 500 | 141.1 ms | 89.9 ms | 51.3 ms |

rustc dominates cold end-to-end latency as expected; repeat checks hit a content-hash cache keyed on the program, flags, embedded assets, and `rustc --version` — skipping the rustc invocation entirely on cache hits (in a warm local `./bench/run --check` run on this machine, runtime ratios measured 1.003×–1.027× and `lust check` beat uncached `rustc` at 15.3 ms / 16.2 ms / 32.6 ms vs 22.0 ms / 29.9 ms / 64.5 ms for 10 / 100 / 500 functions).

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
- standalone leaf modules cache isolated `.rlib` artifacts via `IncrementalDb`, while root binary linking remains single-crate when generated modules share prelude references; static-HTTP `index.json` discovery and offline caching ship, while hosted central registry servers remain out-of-repo infrastructure
- generic inference is deliberately local, so deeply nested generic numeric expressions can still need an intermediate annotation or cast
- reading with `at` requires copyable element types; non-copy reads use `at-ref` plus explicit `clone`

## Repository layout

- `src/lexer.rs`, `src/parser.rs` — tokenization and homoiconic AST parsing
- `src/expand.rs`, `src/expand_proc.rs`, `src/expand_tests.rs` — hygienic `defmacro`, `defsyntax` (`syntax-rules` with fragment specifiers), and sandboxed recursive `defproc` procedural macros with multi-span provenance stacks
- `src/check.rs`, `src/check_analysis.rs`, `src/check_tests.rs`, `src/types.rs`, `src/typed.rs` — semantic checking, explicit lifetimes, generic traits/impls/supertraits/`dyn Trait`, bidirectional closure and async return inference, generators, restarts, and typed AST
- `src/codegen.rs`, `src/codegen_runtime.rs`, `src/codegen_tests.rs` — Rust emission (binary, `--lib`, and test harness), TCO lowering, zero-alloc generator state machines, demand-emitted tower/`sexpr`/persistent/prop runtimes, and `--source-map` / `map-trace` remapping
- `src/backend.rs` — rustc JSON ingestion, diagnostic normalization, streaming SHA-256 atomic cache with pruning and `LUSTCACHE1` offline bundles, fix translation
- `src/fsutil.rs` — shared atomic temp-file (`create_new`) write/copy and cross-platform replacing-rename primitives
- `src/diagnostic.rs` — frozen `SCHEMA_VERSION`, `MCP_PROTOCOL_VERSION`, and `DIAGNOSTIC_CODES` registry (132 codes)
- `src/inspect.rs` — multi-file resolved symbol/reference graph (including `test`, `fn-value`, `assoc` projections, and lifetimes)
- `src/format.rs` — comment-preserving canonical formatter (including special-form header comments)
- `src/guide.rs` — embedded machine-readable language guide and diagnostic registry
- `src/effects.rs`, `src/ownership.rs`, `src/db.rs` — transitive effect inference & `(effects ...)` enforcement (`LST3044`), ownership hints & redundant-clone repair (`LST3502`), and content-addressed incremental fingerprint DB (`incremental-db.json`)
- `src/project.rs`, `src/manifest.rs`, `src/packages.rs` — module-graph loading, `lust.toml` manifests, versioned path/registry/git dependencies, transitive crate merging, and authoritative `lust.lock` resolution
- `src/patch.rs` — transactional patch engine (byte-exact spans, definition operations, graph-aware rename)
- `src/lsp_server.rs` — zero-dependency Content-Length stdio LSP server
- `src/mcp_server.rs` — MCP stdio server (`2025-06-18`) exposing the 15 core compiler tools
- `src/target.rs`, `src/cargo_graph.rs`, `src/web.rs`, `src/web/`, `src/shader.rs` — target triples & `cfg`/`cfg-if`, Cargo `[crates]` graph generation, ABI-aware browser bundles (`loader.js`, `boot_raw.js`, `boot_bindgen.js`), panic source remapping, and naga WGSL validation
- `src/main.rs`, `src/cli/` — `lust` CLI dispatch (`mod.rs`, `new.rs`, `serve.rs`, `test.rs`, `repl.rs`, `fix.rs`, `patch.rs`, `driver.rs`, `output.rs`)
- `std/` — pure-Lust `std/math.lust`, `std/ecs.lust`, `std/wgsl.lust`, `std/wgpu.lust`, `std/game.lust`, and `std/concurrency.lust`
- `host/` — `lust-wgpu` and `lust-game` Rust host crates implementing explicit GPU/browser capabilities behind typed Lust FFI
- `tests/end_to_end.rs`, `tests/fuzz_and_mutation.rs` — end-to-end compiler, interop, packaging, web, MCP, LSP, and repair tests plus 500-seed grammar fuzzer and mutation tests (alongside unit tests in `src/` and `host/lust-wgpu/src/lib.rs`)
- `examples/` — 21 standalone `.lust` examples plus multi-file `examples/logtool/`, `examples/webgpu_game/`, `examples/webgpu_compute/`, `examples/webgpu_3d/`, and `examples/desktop_game/`
- `docs/`, `CHANGELOG.md` — `docs/getting-started.md`, `docs/webgpu-3d.md`, `docs/agent-workflow.md`, and SemVer release notes
- `bench/` — runtime parity and compile-latency benchmark suite (`./bench/run --check` running `scripts/bench.lust`, baseline in `bench/results.json`, optional `--history PATH` JSONL trend tracking)
- `scripts/json.lust`, `scripts/verify_json.lust`, `scripts/bench.lust`, `scripts/smoke_oracle.lust` — dogfooded pure-Lust RFC 8259 JSON parser, verification gate, benchmark suite, and browser/PNG compositor oracle (zero Python dependency)
- `scripts/generate_banner.lust` — auto-generates and XML-validates `assets/banner.svg` from `Cargo.toml` and `ROADMAP.md` (`--check` runs in `./verify`)
- `scripts/browser_smoke.mjs`, `scripts/browser_smoke_test.sh` — zero-npm headless Chromium/Chrome CDP oracle for raw/bindgen WASM boot, WebGPU game/compute/compositor, panic mapping, FFI, and live reload (verified in pure Lust via `scripts/smoke_oracle.lust`)
- `verify` — full local verification gate (banner, license-copy sync, fmt, clippy for main + both host crates on native and `wasm32-unknown-unknown`, tests, browser smoke, examples, bench kernels, `examples/logtool`, WebGPU examples)

## Verification

Fast validation tiers:

```sh
cargo check
cargo test --lib
cargo test --test end_to_end
cargo test --manifest-path host/lust-wgpu/Cargo.toml
cargo clippy --all-targets -- -D warnings
```

Full local validation and benchmark regression check:

```sh
./verify
./bench/run --check
```

`./verify` runs the full `cargo test` suite (129 lib + 5 bin + 284 e2e + 2 fuzz tests) and includes the browser smoke when `node`, a Chromium/Chrome executable, and the `wasm32-unknown-unknown` Rust target are installed; GitHub Actions installs the wasm target and uses the runner's Chrome. The smoke uses software WebGPU/WebGL flags (SwiftShader for ANGLE and Dawn/Vulkan) and a throwaway browser profile, so it requires no GPU or display server.

## Versioning (SemVer)

Lust follows [Semantic Versioning 2.0.0](https://semver.org/) for `Cargo.toml` (`MAJOR.MINOR.PATCH`):

- **MAJOR** (`2.0.0`, `3.0.0`, …): breaking language syntax/semantics, CLI contract removals, or breaking changes to registered `LSTxxxx` diagnostic codes.
- **MINOR** (`1.x.0`): backwards-compatible language features, builtins, or CLI subcommands.
- **PATCH** (`1.0.x`): bug fixes, diagnostic span/wording fixes, performance improvements, and documentation updates.

Protocol and roadmap versions are tracked separately:

- **JSON envelope & source maps** use `schemaVersion` (`1`), which permits additive optional fields; breaking changes increment `SCHEMA_VERSION` in `src/diagnostic.rs`.
- **MCP server** tracks `MCP_PROTOCOL_VERSION` (`2025-06-18`).
- **Release banner** (`assets/banner.svg`) is auto-generated from `Cargo.toml` and `ROADMAP.md` by `scripts/generate_banner.lust` (showing `v5.0` once all `v5.0` items are checked off, and checked by `./verify`).

## Roadmap

All **`v0.2.x`–`v1.0.0`** milestones and **100% of `v2.0`, `v3.0`, `v4.0`, and `v5.0` P0–P3** are implemented and verified on `master`: zero-Python dogfooded tooling (`scripts/*.lust`), incremental `.rlib` caching & pruning, `host/lust-wgpu` 3D pipeline layouts/MSAA resolve/viewports/scissors/stencil/query-resolve/texture-copy, 3D `std/math.lust`, variadic comparisons, full `lust lsp` (completion, signature help, code actions, inlay hints, semantic tokens, workspace symbols, incremental sync), expanded `src/format.rs` + `--range`, higher-order effects & deeper ownership hints, `thread-scope` + `mpsc`/`oneshot` + `async-select`/`async-timeout`, REPL history/commands, parallel/snapshot/`--bench` `lust test`, zero `include!` splits in `src/`, `const`/`trait`/`impl-method` rename + `convert-to-ref` + `extract-function`, `[workspace]` + `lust registry fetch` + `tree`/`outdated`/`audit`, 500-seed fuzzer & mutation tests, `examples/webgpu_3d/`, `examples/desktop_game/`, `host/lust-game` polish, and `CHANGELOG.md` + `docs/`.

See `ROADMAP.md` for the full checklist, `CHANGELOG.md` for release notes, `docs/` for user/3D/agent guides, and `SPEC.md` for the frozen `v1.0.0` contract.

## License

Lust is licensed under the [MIT + NO CLAUDE License (MITNC-1.0)](LICENSE). This is a custom source-available license, not OSI-approved open source: MIT-style permissions apply except to the Excluded Parties defined in the license.

The self-contained WebGPU scaffold copies the license alongside the embedded `std/` and `host/` runtime sources so redistributed template code carries the required notice.
