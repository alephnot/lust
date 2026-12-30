# lust❤️‍🔥 Roadmap

Grounded path from **`v0.1.0`** through **`v1.0.0`**, **`v2.0`**, **`v3.0`** (browser WebGPU games), **`v4.0`** (language completeness, modular architecture, and 3D host), **`v5.0`** (incremental `.rlib` caching, full LSP/formatter, higher-order effects, scoped async, workspaces/registry fetch, fuzzing, zero `include!` splits, `examples/webgpu_3d`, and docs), **`v9.0`** (lean `--separate --lib`/`wasm32`, 24-tool MCP parity + `doc`, cached LSP `LineIndex`, inline stdlib `deftest`s, repo-wide sub-`2.8k` LOC splits, and differential fuzzing), **`v10.0`** (5/5 green Linux/macOS/Windows/MSRV-`1.89`/benchmark CI, structured `codegen::EmitOptions`, cross-module `pub` macro auto-qualification, persistent-collection & user-trait `Iterable` `for`, first-class `Trait/method` values, multi-param generic `inline-function`, JSON serializer + typed `JsonError`/`IoError`, `std/io`+`time`+`collections` with `21` `deftest`s across `10` pure-Lust modules, VS Code/Neovim configs, `scripts/install.sh`, Windows release target, and published `v10.0` release), and **`v11.0`** (generic `std/collections.lust`, `std/csv.lust`, `std/fs.lust`, 100% `std/*.lust` inline `deftest`s, bounded-generic/lifetime `inline-function` & AST-driven `change-signature`, type-directed numeric tower literals, `check_captures.rs` split, interactive 7-cube instanced `examples/webgpu_3d/`, `scripts/doc_check.lust`, differential `for`/`Iterable`/`EmitOptions` fuzzing, deterministic `--bench`, `.vsix` packager, `scripts/install.ps1`, 5 release targets, and PR benchmark deltas), and **`v12.0`** (Draft 2020-12 JSON Schemas + `lust schema`, uniform `--max-bytes`/`--cursor` token budgets, enriched `Diagnostic` `relatedInformation`/`tags`/`why`/`fix.cost`, 25-tool MCP with `outputSchema`/annotations/`resources/*`/`prompts/*`/`logging/setLevel`/`notifications/progress`/`notifications/cancelled`/`batch`, LSP 3.17 pull diagnostics + `$/cancelRequest` + `rangeFormatting` + refresh notifications + `codeAction.data` + `lust.explainDiagnostic`/`lust.previewPatch` + `lsp_extras.rs` split, `sessionId`/`etag` bridge, IDE telemetry, and cross-protocol parity/cancellation fuzzing). `Cargo.toml` follows SemVer 2.0.0 (currently `1.0.0` for the frozen `v1.0` contract); section headings below track milestone series, and `scripts/generate_banner.lust` automatically derives the `assets/banner.svg` pill (`v12.0`) from `Cargo.toml` and these checklists. All `v0.2.x`–`v12.0` milestones are complete and verified on `master`.

## `v0.2.x` — Compiler & Tooling Foundation

- [x] Content-hash check/build cache (including warning-bearing checks, ~7.9× warm speedup on 500 functions)
- [x] Include `rustc --version` in backend cache key so toolchain upgrades invalidate stale stamps
- [x] GitHub Actions CI running `./verify` on push/PR and tagged release builds
- [x] Modularize `src/main.rs` into focused CLI/orchestration modules
- [x] Per-module emitted `.rs` files (`mod geometry;`) instead of a single monolithic `main.rs`
- [x] Subdirectory modules (`(mod foo/bar)`) and a minimal `lust.toml` manifest (dependencies, reproducible builds)
- [x] Closure return-type annotations on `(fn ...)` literals

## `v0.3.x` — Language Expressiveness & Ownership

- [x] Explicit lifetimes / scoped borrow syntax (`'a` / `'static` / `'_` on `defstruct`/`defenum`/`defn`, `(str 'a)` / `(ref 'a T)` / `(mutref 'a T)`, `(View 'a)` applications, unblocking `LST2017`)
- [x] Single-threaded mutable shared ownership (`(rc-mut T)` / `Rc<RefCell<T>>` with `with-ref`, `with-mut`, `rc-set!`)
- [x] Thread-safe shared ownership and threads (`(arc T)` / `(arc-mut T)` / `(thread T)` with `thread-spawn`, `thread-join`, `with-lock`, `arc-set!`)
- [x] Stored function-typed parameters (`defn` params entering storage via automatic boxing)
- [x] Trait default methods in `deftrait` (inherited or overridden by `impl`)
- [x] Trait associated types (`(type Item)` in `deftrait`, `(type Item Type)` in `impl`, `(assoc T Item)` / `(assoc T Trait Item)` projections)
- [x] `Result` / `Maybe` bridge helpers (`ok-or`, `ok`) and `try` on `(Maybe T)`
- [x] `HashMap`/`HashSet` with `Hash` capability, derivation lattice, and ownership-shaped iteration
- [x] Vector sorting: `cmp`/`sort!`/`sort-by!` with the prelude `Ordering` enum and honest float semantics
- [x] env/time/path primitives: `env-var`, `unix-time-ms`/`mono-time-ms`/`sleep-ms`, textual `std::path` decomposition, `create-dir-all`/`remove-file`
- [x] Expanded stdlib: buffered streaming I/O (`reader`/`writer` handles, `open-reader`/`open-writer`/`open-appender`/`stdin-reader`, `read-line!`/`read-rest!`/`write-string!`/`write-line!`/`flush!`, `eprint`/`eprintln`)

## `v0.4.x` — Macro Hygiene & Diagnostics

- [x] Hygienic macros preventing accidental capture across module boundaries and nested expansions (alpha-renaming template-introduced `let`/`for`/`fn`/`match` binders before substitution)
- [x] Multi-span macro provenance stacks for recursive/nested macro diagnostics (`expansionStack` in JSON and full stack in human output)
- [x] More verified, behavior-preserving machine-applicable repairs in `lust fix` (`empty-list-to-pass`, `add-mut-*`, `unused-prefix-*`, `remove-unused-mut-*`)

## `v1.0.0` — Production Readiness

- [x] Freeze `schemaVersion`, JSON/MCP protocol contract, and diagnostic code registry (`LST0001`, `LST1xxx`–`LST8xxx`, locked by unit test and exposed in `guide --json`)
- [x] Documented Rust interop (calling Cargo/rlib crates via `[extern]` + `defextern` and exporting Lust libraries via `lust build --lib` / `lust emit --lib`)
- [x] Hardened `run-program` (deadlock-free threaded stdin pipe, `BrokenPipe` handling), path handling (`[package].name`/`entry` validation), and reproducible build/cache guarantees (deterministic trait ordering, atomic cache writes, binary SHA-256 stamp verification, `LUST_CACHE_DIR`, extern crate hashing)
- [x] Real-world multi-file dogfood CLI (`examples/logtool/`) with CI benchmark regression tracking (`./bench/run --check` in GitHub Actions)

## `v2.0` — Scale, Tooling & Scheme Nice-to-Haves

Post-1.0 priorities keep Lust's core invariants intact: Rust owns safety and codegen, allocation/conversion costs stay explicit, and no hidden GC or runtime is introduced.

### Language & Compiler Architecture

- [x] Separate/incremental compilation database with content-addressed definitions (`src/db.rs` + `backend::compile_cached_rlib` — completed in `v4.0` P2)
- [x] Ownership inference hints and automated borrow/lifetime tightening above the `rustc` safety floor (`src/ownership.rs` + `LST3502` — completed in `v4.0` P2)
- [x] Effect and capability annotations for agent-safe automation (`src/effects.rs` + `LST3044` — completed in `v4.0` P2)
- [x] Trait system expansion: generic traits, generic `impl`s, supertraits, trait objects (`dyn Trait`), and default associated types (completed in `v4.0` P1)
- [x] Richer bidirectional generic and closure inference (completed in `v4.0` P1)
- [x] Published central package registry catalog & artifact caching (`lust registry index`, `index.json` verification, `packages::cache_verified_package` — completed in `v4.0` P2; hosted external registry server remains out-of-repo infrastructure)
- [x] Structured concurrency and cooperative cancellation (`std/concurrency.lust`, `thread-finished?`, `join-timeout-ms`, `select-first` — completed in `v4.0` P2)

### Scheme Nice-to-Haves (Rust-native, explicit-cost)

- [x] Proper tail-call lowering for self-recursive and mutually recursive `defn` and `letrec` functions (zero-allocation `loop`/`continue` and enum state-machine dispatchers)
- [x] Built-in demand-emitted numeric tower (`bigint`, `rational`, `complex`) with explicit constructors and conversions — zero flags/imports, zero emitted Rust when unused, no implicit promotion or silent boxing
- [x] `syntax-rules`-style pattern macros (`(defsyntax pub? name (literals ...) ((name pat ...) template) ...)` with wildcards, literal symbols/datums, nested structural matching, ellipsis `...` repetitions, hygiene, and cross-module `pub` exports)
- [x] Procedural / compile-time macro hooks (`(defproc pub? name (param ...) body)` — sandboxed, step-capped pure AST evaluator with `sym`/`concat`/`gensym`/`list`/`cons`/`append`/`reverse`/`car`/`cdr`/`len`/`null?`/`if`/`let`/`quasiquote`/`error` and cross-module `pub` exports)
- [x] First-class `defn` values (zero-overhead bare function references in higher-order, combinator, `sort-by!`, and storage positions, with expected-type generic inference and `fn-value` graph `rename`)
- [x] Multi-arity `defn` clauses (zero-overhead per-arity compilation with `pub`/cross-module privacy, TCO, expected-type `FnValue`, formatting, and unified graph `rename`)
- [x] Optional, default, and rest parameters on `defn` (`(name Type default)` chained private-module wrappers and `(& name (vec T))` call-site packing, including generics, `FnValue`, TCO, and unified `rename`)
- [x] Persistent immutable collections (`(plist T)`, 32-way radix trie `(pvec T)`, 32-way bitmap HAMT `(pmap K V)`, `(pset T)` with `Rc` structural sharing, demand-emitted pure-Rust runtimes)
- [x] Destructuring bindings in `let`, `let*`, internal `define`, and `for` (`(pair a b)`, `(Struct field (field pat) (mut f) _)`, nested patterns, hygiene, and field `rename`)
- [x] Quasiquote as a value-level s-expression builder (`sexpr` type, `quote`, nested `quasiquote`/`unquote`/`unquote-splicing`, explicit `sexpr-*` constructors/accessors, demand-emitted runtime)
- [x] Generators / lazy iterators (`(defgen pub? name ((param Type) ...) ElemType body ...)` with `yield` and `gen-next!`, lowered to zero-allocation stack-frame `Iterator` state machines)
- [x] `dynamic-wind` and `unwind-protect` scoped unwind/cleanup guards (zero-allocation stack `Drop` guard running on normal exit, `return`, `try`, `break`, `continue`, and panic unwind)
- [x] Structured condition/restart conventions layered over `Result` (prelude `Condition` & `(Restart T E)` with `Retry`/`UseValue`/`Propagate`, zero-alloc `with-restarts`, `or-recover`, `cond-err`)
- [x] `letrec` local recursive and mutually-recursive helper functions (zero-allocation inner `fn` lowering, binding-id-exact capture forwarding, hygiene, formatting, `inspect`, and graph `rename`)
- [x] Other ergonomic Lisp forms: `let*`, `case` shorthand over literal `match`, and `define`-style local value/function bindings
- [x] Interactive REPL (`lust repl`) evaluating forms incrementally against a warm compilation session (`:load`, `:type`, `:expand`, `:rust`, `:defs`, `:clear`, `--json`)

### Tooling & Ecosystem

- [x] LSP server (`lust lsp`) built directly on the frozen `inspect`, `check`, `fmt`, and `patch` engine (Content-Length stdio, live diagnostics, hover, definition, references, documentSymbol, prepareRename, rename, formatting)
- [x] Built-in `lust test` runner (`(deftest name body ...)`, recursive file discovery, `--filter`, `catch_unwind` isolation, JSON/human output)
- [x] Property-based test helpers (`prop-check`, `prop-int`, `prop-bool`, `prop-string`, `--seed`) and fenced ```` ```lust ```` doc-test extraction for `lust test` (`--no-doc`)
- [x] Graph-aware `rename` for `(assoc T Item)` / `(assoc T Trait Item)` projections, `defextern` symbols, and lifetime parameters (`defstruct`/`defenum`/`defn`)
- [x] Debug info / source-map integration (`--source-map` on `emit`/`build` and `lust map-trace` remapping `.rs:line:col` panic/DWARF/PDB frames back to `.lust` files and lines)
- [x] Formatter upgrade preserving special-form layout even with comments between header items
- [x] `lust cache` management CLI (`status`, `prune`, `clear`, `--dir` and `LUST_CACHE_DIR`, JSON output)
- [x] `lust cache` offline bundle export/import (`export`/`import`, deterministic `LUSTCACHE1` format with per-entry SHA-256 verification and path-safety checks)

## `v3.0` — Browser WebGPU Games, Library System & WASM Platform

Goal: author, type-check, bundle, and run real 60 FPS **WebGPU games in the browser** directly in `.lust` — still obeying Lust's core contract: Rust owns memory safety, layout, and codegen; zero hidden GC; explicit GPU/allocation costs; and machine-readable diagnostics for both host and shader code.

### Library & Package System

- [x] Cargo-backed `[crates]` dependencies in `lust.toml` (auto-generating `Cargo.toml` + deterministic `lust.lock` and invoking `cargo build` — replacing manual `.rlib` paths for crates like `wgpu`, `winit`, `web-sys`, `wasm-bindgen`, `bytemuck`, `glam`)
- [x] Versioned library packages with semver resolution, git/registry/path sources, reproducible `lust.lock` lockfiles, pinned git commits/content hashes, `--locked` verification, and tamper/cycle diagnostics
- [x] Module re-exports (`(pub use mod/item [alias])`), hierarchical namespaces, and library packaging templates (`lust new`, `lust new --lib`, and self-contained browser-verified `lust new --webgpu` with embedded std/host runtime copies)
- [x] Conditional compilation & target-gated modules (`cfg` / `cfg-if` with `target-arch`, `target-os`, `target-family`, `wasm`, `native`, `not`/`all`/`any`, skipping inactive `(mod ...)` files)
- [x] Compile-time asset embedding (`(include-str "path")`, `(include-bytes "path")`) with path-traversal safety and SHA-256 cache-key invalidation

### WASM Target & Browser Build Pipeline

- [x] First-class `--target <triple>` (e.g. `wasm32-unknown-unknown`) across `check`, `emit`, `build`, and `test` (with `[build].target`, target-keyed cache, and `LST6022` installed-target detection + `rustup target add` hint)
- [x] `lust build --web` pipeline emitting a self-contained browser bundle (`index.html`, `loader.js`, `.lustmap.json`, `.wasm`, plus automatic `wasm-bindgen`/`wasm-opt` passes when installed)
- [x] `lust serve` local dev server with `application/wasm` MIME types, COOP/COEP headers, strict path-traversal rejection, and live browser reload (`/__lust_reload` SSE)
- [x] WASM-safe stdlib audit (explicit browser adapters for `time`/`mono-time-ms` via `performance.now()`, `println`/`eprintln` via `console.log`/`console.error`; filesystem, environment, process, sleep, and thread builtins are exhaustively rejected with action-oriented `LST6028` guidance instead of dead stubs)
- [x] Browser panic hook wiring WASM panic locations through `.lustmap.json` back to `.lust` files and macro expansion stacks (live Chromium oracle: `[lust panic] file.lust:line:col (macros: ...)`, preserving panic status over the trailing wasm trap)

### Rust/WebGPU FFI & Data Layout

- [x] Expanded `defextern`: `defopaque` external handle types, methods & associated functions, generic externs (including external Rust trait bounds), local trait impls for opaque types, and `extern "C"` / JS / `'static` callback bridges (`wasm-bindgen` exports & imports)
- [x] Memory-layout attributes for GPU buffers: `(repr C)` / `(repr transparent)` structs/enums and opt-in `(derive Copy Pod Zeroable Default)` propagation with frontend validation (`LST2047`)
- [x] Fixed-size arrays (`(array T N)` -> `[T; N]`), `array-repeat`, `array-len`, `array-get`, `array-set!`, `array-to-vec`, `for` iteration, `size-of`, `align-of`, and safe `to-le-bytes`
- [x] Async/await & browser futures (`defasync`, `(future T)`, `await`, `block-on`, browser `spawn-local`, async extern futures with expected-type inference — powering WebGPU adapter/device init, readback, and asset/audio `fetch`)
- [x] Safe callback lifetime/closure handles for `requestAnimationFrame` and DOM/pointer/keyboard input listeners (persistent `'static` closure registrations in `lust-game-host`; one rAF closure total, no per-frame JS closure leak)

### Game Runtime, Math & WGSL Shader Story

- [x] `f32`/`f64` math stdlib (`sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `sqrt`, `pow`, `exp`, `log`, `floor`, `ceil`, `round`, `min`, `max`, `clamp`, `abs`, `lerp`, `to-radians`, `to-degrees`, `pi`, `tau`) plus zero-alloc `std/math.lust` (`Vec2`/`Vec3`/`Vec4`/`Mat4`/`Quat`)
- [x] WebGPU graphics library (`std/wgpu.lust` + `host/lust-wgpu`): device/surface/swapchain init, render & compute pipelines, bind groups, textures/samplers, vertex/index/uniform/storage buffers, typed buffer upload/readback, explicit deterministic resource teardown, offscreen checksum oracles, and browser WebGPU + WebGL2 fallback configuration
- [x] Typed WGSL shader workflow: external `.wgsl` files and inline `(wgsl "...")` literals validated at build time via `naga`, surfacing shader errors as structured `LST6027` diagnostics with shader-file or literal spans and cache invalidation
- [x] Optional WGSL macro-library slice plus full-DSL assessment (`std/wgsl.lust` provides `defproc`/`defsyntax` fragment builders that still emit compile-time-checked `(wgsl "...")` literals; a general homoiconic WGSL translator is deliberately deferred because doing it with current macros would either lose compile-time validation or require a richer compiler-native compile-time evaluator — external `.wgsl` remains the primary shader authoring path)
- [x] Browser game loop & platform library (`std/game.lust` + `host/lust-game`): persistent `requestAnimationFrame` loop, fixed-timestep helpers, keyboard/mouse/pointer/touch/gamepad input state, resize & DPR tracking, Web Audio beep/decode/play/stop/destroy with input-gesture autoplay resume, async `fetch` bytes, status/title control, and performance/memory telemetry)
- [x] Deterministic generational-handle ECS helper library (`std/ecs.lust`: `Entity`, `World`, `spawn!`, `is-alive`, `despawn!`, `alive-count`, explicit allocation, zero GC pauses)

### Verification & Reference Dogfood Game

- [x] Headless WebGPU / software-adapter integration tests (`scripts/browser_smoke_test.sh` in `./verify` and GitHub Actions: wasm32 target, raw + wasm-bindgen boot, JS FFI, live render/asset/compute/panic/reload/canvas-compositor oracles under headless Chromium/Chrome SwiftShader)
- [x] Frame-time & allocation-pressure profiler hooks (`game/performance-mark`, `game/performance-measure`, structured JSON frame telemetry with CPU/frame-interval/wasm-memory footprint, delta, and peak; memory fields are exact linear-memory samples, not fabricated allocation counts)
- [x] Real runnable `examples/webgpu_game/` browser demo written in `.lust` (fixed-timestep loop, keyboard input, procedural sprite texture/sampler, instanced custom WGSL rendering, looping decoded audio, bundled asset, deterministic native/browser checksum oracles, built via `lust build --web --locked` and played via `lust serve`)

## `v4.0` — Language Completeness, Modular Architecture & 3D WebGPU

Triaged from the post-v3.0 language audit. Every item preserves Lust's core contract: explicit types and costs, zero hidden GC, Rust as the memory/ownership/codegen authority, and versioned machine-readable diagnostics. The then-open `v2.0` Language & Compiler Architecture items above were sequenced into P1/P2 below and are now complete.

### P0 — Missing Core Primitives & Everyday Ergonomics (high leverage, low risk)

- [x] Bitwise and explicit-overflow integer primitives: `bit-and`, `bit-or`, `bit-xor`, `bit-not`, `shl`, `shr`, `popcount`, `leading-zeros`, `trailing-zeros`, `div-euclid`, `rem-euclid`, and `wrapping-*`/`saturating-*`/`checked-*` arithmetic (unblocking codecs, ECS bitsets, RNGs, and binary protocols)
- [x] Float predicates and constants: `is-nan?`, `is-finite?`, `is-infinite?`, `inf`, and `neg-inf`
- [x] Module-level constants (`(defconst pub? name Type expr)`) and type aliases (`(deftype pub? Name [(T ...)] Type)`), replacing zero-argument constant functions and repeated composite type annotations
- [x] Standard-library collection, buffer, and UTF-8 ergonomics: `vec-with-capacity`, `vec-clear!`, `vec-truncate!`, `vec-insert!`, `vec-remove!`, `vec-reverse!`, `vec-contains?`, `vec-extend!`, `at-mut`, `map-keys`, `map-values`, `str-as-bytes`, `from-utf8` (returning `(Result string string)`), and `bytes-slice`
- [x] First-class tuple types `(tuple A B ...)` beyond binary `(Pair A B)`, plus `defstruct` update syntax (`(make Point (.. prev) (x 2))`)
- [x] `match` destructuring over structs, fixed-size arrays, and ranges, plus relaxed reference-match depth beyond one enum layer (`LST3025`)
- [x] Hygiene and formatter polish: update stale `defmacro` help text (`src/expand.rs:2624`), and add bespoke `src/format.rs` layout rules for `deftrait`, `impl`, `defgen`, `defsyntax`, `defproc`, `cfg`, `cfg-if`, and `defn pub` (`defextern`/`defopaque` stay flat single-line declarations)

### P1 — Type System, Generics, Closures & FFI Depth (medium risk)

- [x] Richer bidirectional generic and closure inference (comparison operand propagation, unannotated closure params under expected `(fn ...)`, nested variant-shorthand expected propagation, and 2-pass bidirectional generic call inference)
- [x] Trait system expansion: generic traits `(deftrait (Name T ...) ...)`, generic `impl`s `(impl (T ...) Trait for (Type T ...) ...)`, supertraits `(super ...)`, trait objects `(dyn Trait)`, default associated types `(type Name Default)`, inherent `impl Type` methods, and `+ 'static` closure params `(name (fn ...) static)`
- [x] Closures and `try` ergonomics: early `return`/`try` inside `-> ReturnType`-annotated closures, `(try expr map-err-fn)`, `(with-context res msg)`, and first-class `letrec` function values
- [x] Generic and lifetime-parameterized generators (`defgen`), plus `try` (on `Result`/`Maybe`-yielding generators) and non-yielding nested `letrec` inside generator state machines
- [x] Enum struct variants (`(Variant (field Type) ...)`) with shorthand/`make` construction, named/`..` pattern matching, exhaustiveness, and `variant-field` `inspect`/type-directed `rename`
- [x] Richer `defexport js|c` signatures (`defexport js`: numeric scalars, `bool`, `char`, `unit`, `str` params, `string`, scalar `(vec T)`; `defexport c`: numeric scalars, `bool`, `unit`, concrete `(repr C)`/`(repr transparent)` structs)
- [x] Macro expressiveness: allow `defproc` to invoke sibling/recursive pure helper procs within the step cap, and extend `defsyntax` with optional fragment specifiers (`x:ident`, `x:expr`, `x:ty`)

### P2 — Compiler Architecture, Safety Metadata & Ecosystem Scale

- [x] Modularize monolithic compiler files into focused submodules (`src/effects.rs`, `src/ownership.rs`, `src/db.rs`, `src/check_analysis.rs`, `src/check_tests.rs`, `src/codegen_runtime.rs`, `src/codegen_tests.rs`, `src/expand_proc.rs`, and `src/expand_tests.rs` extracted with zero behavior change; further splitting of `src/check.rs` 20.0k LOC / `src/codegen.rs` 7.7k LOC / `tests/end_to_end.rs` 16.4k LOC can proceed incrementally)
- [x] Separate/incremental compilation database: `src/db.rs` content-addressed per-module/per-definition fingerprint DB wired into `src/cli/driver.rs` and `lust cache status --json`, plus content-addressed `.rlib` artifact caching and reuse in `backend::compile_cached_rlib`
- [x] Effect and capability annotations (`pure` / `io` / `fs` / `net` / `thread` / `gpu`) inferred transitively in `src/effects.rs`, surfaced on `inspect --json`, and enforced at `(effects ...)` call boundaries (`LST3044`)
- [x] Ownership inference hints and automated borrow/lifetime tightening suggestions above the `rustc` safety floor (`src/ownership.rs` borrow-param & redundant-clone hints on `inspect --json`, `LST3502` automated `remove-redundant-clone` `lust fix` repair, and `E0507` Lust-vocabulary guidance)
- [x] Structured concurrency and cancellation helpers (`std/concurrency.lust`: `CancelToken`, `join-all!` join barrier, monotonic deadlines, `poll-until`, `join-timeout-ms`, and `select-first` over `thread-finished?` / `JoinHandle::is_finished`)
- [x] Package registry index and binary package caching: `lust registry index DIR [-o PATH] [--json]`, `packages::build_registry_index` (`index.json` catalog with SHA-256 + yank checks enforced in `resolve_registry`), and `packages::cache_verified_package` content-addressed package artifact caching (hosted external registry servers remain out-of-repo infrastructure)
- [x] Expand `lust mcp` parity (`test`, `new`, `cache`, `map-trace` delegating to the exact CLI `--json` contract via `run_self_json`), plus persistent content-hashed `inspect` IDs (`persistentId` + `contentHash` alongside stable `id`)

### P3 — Production 3D WebGPU & Native Windowing

- [x] 3D and multi-pass WebGPU capabilities in `host/lust-wgpu` + `std/wgpu.lust`: depth/stencil attachments (`Depth32Float`, `Depth24Plus`, `Depth24PlusStencil8`), `cull_mode`/`front_face`, replace/alpha/additive/multiply blend modes, MSAA sample count, mipmapped RGBA8 textures, render-to-texture color targets, multi-pass `LoadOp::Load` target frames, storage textures, indirect/indexed-indirect draws, timestamp query sets (feature-gated), and explicit bind-group layouts
- [x] WebGPU robustness fixes: configurable `strip_index_format` on strip topologies (via `create-pipeline-3d`, preserving `Uint32` default on `create-pipeline`), `destroy-device`, and device-lost / uncaptured-error callbacks surfaced through `last-error`
- [x] Native desktop windowing surface host (`host/lust-wgpu::init_surface` accepting any `Into<wgpu::SurfaceTarget<'static>>` such as `Arc<winit::window::Window>`, sharing the same `DeviceState`, pipelines, and `std/wgpu.lust` API across desktop and browser without forcing a `winit` dependency on headless builds)
- [x] Evaluate a compiler-native compile-time WGSL translator once P1/P2 stabilize macro/const evaluation — decision recorded in `SPEC.md`: keep external `.wgsl` validated by `naga` (`LST6027`) + `std/wgsl.lust` primary because a translator would duplicate `naga`'s full WGSL type/layout semantics without stronger compile-time guarantees

## `v5.0` — Separate Compilation, Agent/IDE Excellence & Production 3D

Grounded in a direct post-`v4.0` audit of the 80.6k-LOC repository (`src/check.rs` 19,982 LOC, `tests/end_to_end.rs` 16,620 LOC, `src/codegen.rs` 7,659 LOC, `host/lust-wgpu/src/lib.rs` 2,674 LOC, `src/expand.rs` 2,371 LOC, `src/patch.rs` 1,851 LOC, `src/lsp_server.rs` 793 LOC, `src/cli/repl.rs` 769 LOC, `src/cli/test.rs` 495 LOC).

### Guidance for subsequent implementation sessions

- **Do not weaken frozen contracts**: keep `Cargo.toml` at `1.0.0` (unless explicitly approved for `2.0.0`), `SCHEMA_VERSION = 1` (additive fields only), `MCP_PROTOCOL_VERSION = "2025-06-18"`, and register every new `LSTxxxx` code in `src/diagnostic.rs`.
- **Keep core invariants intact**: Rust remains the ownership/borrow/codegen authority; explicit `clone` and no-implicit-numeric-conversion stay strict; no hidden GC; atomic temp-file writes go through `src/fsutil.rs`; never push without explicit user instruction; never weaken the browser canvas-compositor PNG oracle in `scripts/browser_smoke_test.sh`.
- **Recommended tranche order** (smallest, lowest-risk, highest-leverage first):
  1. P0 stale `"in v0"` cleanup + `std/math.lust` 3D expansion (pure docs/pure-Lust, instant wins).
  2. P0 `host/lust-wgpu` 3D pipeline gaps (`pipeline_layout`, MSAA `resolve_target`, viewport/scissor/stencil-ref, query resolve, texture copy/region) + matching `std/wgpu.lust` wrappers.
  3. P0 variadic arithmetic/comparisons + assignment-target audit (keep ownership/temporaries honest).
  4. P0 true per-module separate compilation via `src/db.rs` + `backend::compile_cached_rlib`.
  5. P1 LSP / formatter / higher-order effects / ownership / REPL / test runner tranches (one module per commit).
  6. P2 true `mod` submodule splits (after feature churn settles) + `src/patch.rs` rename/refactor gaps + static-HTTP registry/workspaces + fuzzing/CI.
  7. P3 `examples/webgpu_3d/`, opt-in `examples/desktop_game/`, `host/lust-game` polish, and `docs/` suite.
- **Fast verification loop per tranche**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, targeted `cargo test --lib` / `cargo test --test end_to_end <name>`, plus `host/lust-wgpu` native & `wasm32-unknown-unknown` clippy + `cargo test --manifest-path host/lust-wgpu/Cargo.toml` when touching host crates. Finish batches with `./verify` and `./bench/run --check`.
- **Explicit non-goals**: no compiler-native WGSL translator (`naga` `LST6027` + `std/wgsl.lust` stays primary), no mandatory `winit` dependency in `host/lust-wgpu`, no proprietary hosted registry server inside this repo (static HTTPS `index.json` + local cache only), and no speculative `schemaVersion: 2` break.

### P0 — Separate Compilation, Correctness & 3D Host Completeness

- [x] Wire per-module incremental `.rlib` compilation and pruning: compile unchanged/changed standalone leaf modules via `backend::compile_cached_rlib` driven by `src/db.rs` `IncrementalDiff` + `preserve_rlibs`, track `rlibHits`/`rlibMisses` in `incremental-db.json` and `rlibCount`/`rlibBytes` in `lust cache status --json`, and prune/clear `<cache_dir>/rlibs/` via `lust cache prune`/`clear`. *Note*: root binary linking stays single-crate when modules reference `crate::` prelude types (`Result`/`Maybe`); optional shared `lust_prelude` crate linking can follow if multi-module root link time ever dominates. *Done when*: editing one module in a multi-file project recompiles only that module (`rlibHits == 1`, `rlibMisses == 1`) and `lust cache prune` trims stale `.rlib`s.
- [x] Complete `host/lust-wgpu` 3D pipeline gaps: add `pipeline_layout` handles with `create_pipeline_with_layout` and `create_compute_pipeline_with_layout` (replacing hardcoded `layout: None`), MSAA `resolve_target` support in `frame_begin_target_resolve` and `frame_begin_msaa`, `frame_set_viewport`, `frame_set_scissor_rect`, `frame_set_stencil_reference`, `resolve_query_set` (with `KIND_QUERY_RESOLVE = 5` readable via `read_buffer`), `copy_texture_to_texture`, and `write_texture_region` (texture atlas updates), plus `Depth24PlusStencil8` pipeline/depth format `3` and matching `std/wgpu.lust` wrappers. *Done when*: native + `wasm32` clippy are clean and unit/headless tests cover invalid handles, layout binding, and MSAA resolve paths.
- [x] Expand `std/math.lust` for 3D WebGPU math: `mat4-look-at`, `mat4-ortho`, `mat4-scale`, `mat4-from-quat`, `mat4-inverse`, `mat4-transpose`, `mat4-transform-vec4`, `quat-mul`, `quat-slerp`, `vec3-lerp`, `lerp-f32`, and `clamp-f32`. *Done when*: `std/math.lust` formats cleanly and E2E tests verify matrix/quat identities, inverse round-trip, and look-at/ortho projection invariants within `f32` epsilon.
- [x] Variadic arithmetic/comparison operators (`(+ a b c ...)`, `(< a b c ...)`, `=`, `<=`, `>`, `>=`) with single-evaluation ownership-safe temporaries (non-`Copy` values borrowed once via `let` bindings, `mutref` operands reborrowed cleanly, `!=` with 3+ args rejected with `LST3003` for unambiguous semantics), plus auditing remaining rejected assignment targets (adding `array-set!` hint on `LST3024`) and confirming float literal pattern rejection (`LST3032`, explicit tolerance guards). *Done when*: variadic calls evaluate each operand once without extra clones or moves, and rejected cases retain precise `LST3xxx` spans/help.
- [x] Clean up stale `"in v0"` diagnostics and comments contradicting shipped `v4.0` semantics (`src/check.rs`, `src/check_analysis.rs`, `src/expand.rs`, `src/codegen.rs`, `src/types.rs`, `src/pipeline.rs`, `src/guide.rs`). *Done when*: `rg "in v0" src/` shows only genuinely intentional current limitations (if any) and every updated diagnostic matches live behavior.

### P1 — IDE/Agent Experience, Higher-Order Effects & Async Runtime

- [x] Upgrade `lust lsp` (`src/lsp_server.rs`): `textDocument/completion`, `textDocument/signatureHelp`, `textDocument/codeAction` (surfacing `lust fix`, `LST3502`, and `ownershipHints`), `textDocument/inlayHint` (inferred `effects` and ownership hints), `textDocument/semanticTokens/full`, `workspace/symbol`, and incremental ranged `didChange` sync (`textDocumentSync: 2`). *Done when*: stdio LSP protocol tests exercise each new capability end-to-end without violating Content-Length framing.
- [x] Expand `src/format.rs`: bespoke canonical rules for `(effects ...)` headers, `defstruct pub`/`defenum pub`, struct-variant `defenum`, `deftype`, multi-line `defconst`/`defexport`/`defasync`/`letrec`, atomic `fmt --write`, and `lust fmt --range START:END` for LSP/agent edits. *Done when*: formatter idempotence and comment preservation hold across all new shapes and `--range` leaves surrounding bytes untouched.
- [x] Higher-order effect polymorphism & deeper ownership analysis: track effect propagation through `dyn Trait`, trait method calls, default trait methods, `FnValue` refs, `Print`, and `Stream` operands in `src/effects.rs`; add `mutref-param`, `unused-let`, `dead-defn`, and `redundant-lifetime` hints in `src/ownership.rs`. *Done when*: `inspect --json` reports accurate transitive effects across trait/closure dispatch and `LST3044` catches violations without false positives across `examples/*.lust`.
- [x] General-purpose `defasync` & scoped concurrency: native `thread-scope` (`std::thread::scope` borrowing form, `LST6028` on browser targets), typed `mpsc`/`oneshot` channels in `std/concurrency.lust`, and cross-target (`native` + `wasm32`) zero-`unsafe` `async-select` / `async-timeout` combinators. *Done when*: native and wasm32 compile cleanly (blocking OS primitives remain `LST6028` on wasm) and E2E tests prove borrowed scoped threads and channel/select behavior deterministically.
- [x] Expand `lust repl` (`src/cli/repl.rs`) and `lust test` (`src/cli/test.rs`): persistent REPL history (`LUST_REPL_HISTORY` / `$XDG_STATE_HOME/lust/repl_history` / `$HOME/.lust_history`) plus `:history`/`:effects`/`:hints`/`:expand`/`:type`/`:doc` commands; parallel test execution (`--parallel`/`--jobs N`), snapshot verification/update (`--snapshot`/`--update-snapshots`), and `--bench`/`--bench-iters` release micro-benchmark mode. *Done when*: REPL commands return consistent compiler output and `lust test --json` remains backwards-compatible under `schemaVersion: 1`.

### P2 — Architecture, Refactoring, Ecosystem & Continuous Verification

- [x] Convert all `include!` splits into real typed Rust submodules with explicit `pub(super)` boundaries (`src/check.rs` -> `mod check_analysis` and `src/expand.rs` -> `mod expand_proc`; zero `include!` splits remain in `src/`). *Note*: deeper multi-file splits of `check.rs`/`codegen.rs`/`host/lust-wgpu`/`tests/end_to_end.rs` remain optional ongoing hygiene. *Done when*: zero `include!` splits remain, `cargo fmt --check` covers every file natively, and `./verify` passes with identical test counts/behavior.
- [x] Expand `src/patch.rs` rename & structural refactoring coverage: support `const`, `trait`, and `impl-method` in `rename` (closing `LST8007` gaps), plus atomic `convert-to-ref` and `extract-function` structural ops. *Note*: macro/`deftype` symbol-graph rename and shorthand variant-pattern expansion remain optional follow-ups. *Done when*: every supported rename and structural edit verifies cleanly and rolls back atomically on failure (`LST8013`).
- [x] Static-HTTP package registry client & workspace manifests: fetch `index.json` over `http://`/`https://`/`file://`/path via `lust registry fetch` with offline cache fallback under `<cache_dir>/registry-index-cache/` (reusing `packages::cache_verified_package`, no proprietary server required), add `[workspace]` multi-package manifests, and ship `lust tree`, `lust outdated`, and `lust audit` commands. *Done when*: tests cover index fetch, hash mismatch rejection (`LST6025`), yank filtering, offline cache fallback, and workspace resolution.
- [x] Continuous quality & cross-platform verification: grammar-aware lexer/parser/expander/checker/formatter-idempotence fuzzer + exhaustiveness/borrow/clone mutation tests (`tests/fuzz_and_mutation.rs`, 500 deterministic seeds), macOS/Windows CI matrix jobs in `.github/workflows/ci.yml`, and optional JSONL historical benchmark trend tracking (`./bench/run --history PATH` in `scripts/bench.lust`). *Done when*: fuzzer finds zero panics over a deterministic seed budget and CI covers all primary targets.

### P3 — Flagship 3D Dogfooding, Desktop Runner & Documentation

- [x] Ship `examples/webgpu_3d/`: lit textured 3D cube scene dogfooding `std/math.lust` (`look-at`, `perspective`, `quat`), `create-pipeline-with-layout` (depth buffer, back-face culling), explicit pipeline/bind-group layouts, viewport/scissor, and mipmapped textures (checked in `./verify` and executed headlessly).
- [x] Ship optional `examples/desktop_game/` example pairing headless `std/wgpu.lust` + `std/game.lust` (`fixed-alpha`, `InputRecorder`) with documentation for `winit` + `host/lust-wgpu::init_surface` (without adding `winit` to headless host builds).
- [x] Expand `host/lust-game` and `std/game.lust`: per-voice gain (`audio_set_voice_gain`), fullscreen/pointer-lock hooks (`request_fullscreen`, `exit_fullscreen`, `request_pointer_lock`, `exit_pointer_lock`), fixed-timestep interpolation (`fixed-alpha`), and deterministic `InputRecorder` helpers (`recorder-new`, `recorder-push!`, `recorder-events-at`).
- [x] User & agent documentation suite: `CHANGELOG.md`, `docs/getting-started.md`, `docs/webgpu-3d.md`, `docs/agent-workflow.md`, and SemVer policy review confirming `Cargo.toml` stays `1.0.0`.

## `v6.0` — Agent-Native Scale, Precision Context & Zero-Friction Repair

Goal: eliminate the concrete friction a coding agent hits today when reading, editing, repairing, and verifying real multi-file Lust projects inside bounded context windows — without weakening explicit types, explicit `clone`, `rustc` ownership authority, or the frozen `v1.0.0` protocol (`Cargo.toml` `1.0.0`, `SCHEMA_VERSION = 1`, `MCP_PROTOCOL_VERSION = "2025-06-18"`). Every item below is grounded in live measurements from this repository.

### Agent Design Constraints (for subsequent sessions)

- **Additive contracts only**: new CLI flags, `inspect` query options, MCP tools, and diagnostic fields must stay backwards-compatible under `schemaVersion: 1`.
- **Context budget is a first-class metric**: measured during scaffolding, `lust inspect examples/webgpu_game --json` emitted **~2.3 MB (hundreds of thousands of tokens)**, `lust inspect examples/logtool --json` emitted **~119 KB (~30k tokens)**, and `lust guide --json` emitted **~54 KB (~13k tokens)**.
- **Never guess ownership fixes**: every auto-applied edit must pass full frontend + `rustc` verification; backend ownership suggestions remain `manual-review` unless explicitly requested (`--apply-reviewed` or explicit `fix-id`).
- **Keep zero Python**: any new verification or benchmark helper is written in pure Lust under `scripts/` or Rust.
- **Recommended tranche order**: P0 (context slicing + `guide --section` + `explain`) -> P0 (`persistentId` + ownership `TextEdit`s + rustc E-code guidance) -> P1 (MCP query tools + workspace check/build/fmt/test) -> P2 (remaining patch refactors + scoped per-project `IncrementalDb` + cache/bundle parity) -> P3 (browser smoke for `webgpu_3d`, format-only sweep, `lust doc` + `lust watch`, optional online `web-sys` pan/clipboard/resize).

### P0 — Context-Window Efficiency & Precision Diagnostics

- [x] Sliced & summary `lust inspect` modes (`src/inspect.rs`, `src/cli/mod.rs`, `src/main.rs`): `--summary`, `--no-refs`, `--kind <k>`, `--file-filter <substr>`, `--symbol <id|persistentId|name>`, `--callers <id|name>`, `--callees <id|name>`, `--effects-only`, `--hints-only`, and `--max-items N` pagination with `truncated`/`totalDefinitions`/`totalReferences` counts (measured on `examples/webgpu_game`: `2.26 MB` full -> `111 KB` all-module summary -> `8.2 KB` root-file summary). *Also fixed*: exhaustive `expr_references_var` in `src/ownership.rs` eliminating 79 false-positive `unused-let` hints on `examples/webgpu_game`.
- [x] Filtered `lust guide --json` (`src/guide.rs`, `src/main.rs`): `--section <name>` and `--lookup <term>` so agents stop paying `53 KB` (~13k tokens) to inspect one form or diagnostic code. *Done when*: single-section and single-term queries return `< 4 KB` under `schemaVersion: 1`.
- [x] Actionable `lust explain <code> [--json]` (`src/diagnostic.rs`, `src/cli/mod.rs`, `src/main.rs`): cause, advice, and minimal `.lust` example for all `132` registered `LSTxxxx` codes and common remapped `rustc` codes (`E0382`/`E0499`/`E0502`/`E0505`/`E0506`/`E0507`/`E0597`/`E0373`/`E0716`/`E0277`). *Done when*: all `132` registered `LSTxxxx` codes resolve cleanly and unknown codes return structured error JSON.
- [x] Richer `rustc` ownership diagnostic translation (`src/backend.rs`): reuses `diagnostic::explain_code` to emit Lust-vocabulary `help` (mentioning `ref`, `mutref`, `clone`, `move`, `Copy`/`Send`/`Pod`/`Zeroable`) for `E0382`, `E0499`, `E0502`, `E0505`, `E0506`, `E0507`, `E0597`, `E0373`, `E0716`, and `E0277` (keeping all backend fixes `manual-review` by default).
- [x] Actionable `TextEdit`s on `ownershipHints` (`src/ownership.rs`, `src/lsp_server.rs`): attach exact `edits` and stable `fixId`s to `redundant-clone`, `unused-let` (prefix `_`), `mutref-param` (`mutref` -> `ref`), `borrow-param` (`T` -> `(ref T)`), and `dead-defn` (`remove-dead-<name>`, widened cleanly in `patch` `apply-hint`) hints so `inspect --hints-only` and LSP `textDocument/codeAction` emit real `WorkspaceEdit`s (`edit.changes`). *Note*: `redundant-lifetime` stays advisory until multi-token span tracking is added.

### P1 — MCP Agent Parity & Workspace-Wide Commands

- [x] Focused MCP query tools (`src/mcp_server.rs`, `src/guide.rs`): expose `symbol`, `references`, `callers`, `callees`, `explain`, `tree`, `outdated`, and `audit` over stdio MCP (**23** tools total, lockstep-tested against `guide.mcp.tools`), plus optional filter/slice args on MCP `inspect` and `guide`. *Done when*: every tool validates args with `-32602`, enforces `readOnlyHint`, and returns compact `< 10 KB` payloads on `examples/webgpu_game`.
- [x] First-class `[workspace]` execution (`src/cli/mod.rs`, `src/main.rs`, `src/mcp_server.rs`): `lust check <workspace-root> [--member <name>] [--json]` and `lust build <workspace-root> [--member <name>] [--json]` (auto-building `lib.lust` members as `.rlib`, rejecting multi-member `-o`/`--source-map` with `LST6020`) operate on every member deterministically (and `lust fmt` / `lust test` already recurse directories cleanly).
- [x] Directory & `--stdin` `lust fmt` (`src/cli/mod.rs`, `src/main.rs`): accept directory paths (recursing `.lust` files while skipping `target/` and hidden dirs) and `--stdin` (or `-`) for zero-temp-file agent formatting. *Done when*: `lust fmt std --check` works in a single invocation and `--stdin` handles valid/invalid input cleanly.
- [x] `lust patch` ergonomic upgrades (`src/patch.rs`): resolve `persistentId` targets alongside path-based `id` in `rename` (rejecting ambiguous hashes clearly) and add `apply-hint` referencing an `ownershipHints` `fixId`. *Done when*: an agent can round-trip `inspect --symbol` -> `patch` using `persistentId` and `apply-hint` atomically.

### P2 — Structural Refactoring, Per-Project Cache Isolation & Verification Depth

- [x] `change-signature` structural patch op: append typed parameters with defaults and update every call site across the project atomically (verified end-to-end).
- [x] Close remaining `src/patch.rs` `LST8007` gaps & refactors: `rename` for `defmacro`/`defsyntax`/`defproc` (incl. `defsyntax` rule heads and `defproc` calls) and `deftype` aliases (emitting symbol-graph entries in `src/inspect.rs`), shorthand struct/variant-pattern rename expansion (`(Circle radius)` -> `(Circle (rad radius))`), and `inline-function` (multi-file verified replacement with optional `removeDef` and recursion/generic/non-call `LST8007` guards).
- [x] Per-project `IncrementalDb` keying & accurate `.rlib` telemetry (`src/db.rs`, `src/cli/driver.rs`, `src/cli/mod.rs`): key DB files by canonical root-path hash (`incremental-db-<hash>.json`) instead of overwriting one global DB across alternating projects, and track both per-run `rlibHits`/`rlibMisses` and cumulative `totalRlibHits`/`totalRlibMisses`. *Done when*: alternating `lust check` between two projects preserves independent DB records and `.rlib` hit rates without overwriting.
- [x] `LUSTCACHE1` bundle parity (`src/backend.rs`): include `rlibs/*.rlib` in `lust cache export`/`import` with strict path-safety validation (`rlibs/` prefix only, no traversal) and report `rlibCount` via `CacheStats`. *Done when*: round-tripping an offline bundle between two cache dirs preserves both root entries and `.rlib` cache hits.
- [x] Deeper fuzzing (`tests/fuzz_and_mutation.rs`): extended deterministic fuzzer with trait/`thread-scope` samples, `patch` rollback invariants (`LST8002` stale `baseSha256` and overlapping-edit rollback), and 100 syntax-corruption rounds. *Note*: further splitting of `check.rs`/`codegen.rs`/`tests/end_to_end.rs` remains optional ongoing hygiene.

### P3 — Live Browser 3D Oracle, Dev Loop & Repo Polish

- [x] Add `examples/webgpu_3d/` to `scripts/browser_smoke_test.sh`: builds the `--web` bundle and boots it in headless Chromium (`--expect running --expect-console 'webgpu-3d browser ok' --require-webgpu`). *Done when*: `./verify` runs the live 3D browser oracle whenever Chromium and `wasm32-unknown-unknown` are installed.
- [x] Canonical format sweep across all remaining `.lust` files (`examples/desktop_game/src/main.lust`, `examples/logtool/src/*.lust`, `examples/webgpu_compute/src/main.lust`, `examples/webgpu_game/src/main.lust`, `scripts/*.lust`, `bench/kernels/closures.lust`) and enforce `lust fmt --check` across all of them in `./verify`. *Done when*: zero `.lust` files in the repo report `LST6001` under the current formatter.
- [x] Agent & human DX tools (`src/cli/mod.rs`, `src/main.rs`): `lust doc [PATH] [-o DIR|FILE] [--json]` generating concise deterministic Markdown API docs (signatures, `effects`, doc-comments), and `lust watch [PATH] [--test] [--interval-ms N] [--once] [--json]` for incremental polling check/test loops. *Done when*: `lust doc std/` generates clean deterministic Markdown and `lust watch` handles edits/debounce cleanly.
- [x] `host/lust-game` & `std/game.lust` Web APIs (using already-cached `web-sys = "0.3.82"` features): `StereoPannerNode` audio panning (`audio_set_voice_pan` / `audio-set-voice-pan`), async `Clipboard` read/write (`clipboard_write_text`/`clipboard_read_text`), and persistent `ResizeObserver` (`resize_observe`/`resize_take_changed`/`resize_last_width`/`resize_last_height`/`resize_unobserve`, zero per-frame closure allocations).

## `v7.0` — Modular Compiler Core, Cached IDE Velocity, Separate Compilation & Stdlib Depth

Goal: break up the remaining monolith files (94.4k LOC total), eliminate redundant LSP recompilation and remaining static-analysis catch-alls, unlock non-leaf separate compilation via a shared `lust_prelude` `.rlib`, infer `extract-function` signatures automatically, and promote battle-tested dogfood modules into `std/` — without weakening explicit types, explicit `clone`, `rustc` ownership authority, or the frozen `v1.0.0` contract (`Cargo.toml` `1.0.0`, `SCHEMA_VERSION = 1`, `MCP_PROTOCOL_VERSION = "2025-06-18"`).

### Measured Baseline (scaffold snapshot)

- **Largest files**: `src/check.rs` (`20,345` LOC), `tests/end_to_end.rs` (`19,087` LOC), `src/codegen.rs` (`7,727` LOC), `host/lust-wgpu/src/lib.rs` (`3,329` LOC), `src/patch.rs` (`3,222` LOC), `src/expand.rs` (`2,567` LOC), `src/inspect.rs` (`2,041` LOC), `src/cli/mod.rs` (`1,903` LOC).
- **Static-analysis catch-alls remaining**: `src/effects.rs` (`collect_direct_effects` line 380, plus line 160), `src/ownership.rs` (`collect_redundant_clones` line 741, `collect_unused_lets` line 1444); `redundant-lifetime` (`src/ownership.rs:1524`) is the last hint without automated `TextEdit`s.
- **LSP latency gap**: `src/lsp_server.rs` has 13 `handle_*` handlers and 10 `compile_with_state` call sites with zero per-revision result caching, recompiling the entire project on hover, completion, signatureHelp, inlayHint, and semanticTokens requests even when no document changed.
- **CLI/context measurements (debug)**: `lust guide --json` (`56,448` bytes, `6.0 ms`), `lust explain LST3044 --json` (`604` bytes, `2.8 ms`), `lust inspect examples/webgpu_game --json` (`2,285,309` bytes, `276.0 ms`), `--summary` (`116,096` bytes, `106.9 ms`), `--summary --file-filter webgpu_game` (`10,783` bytes, `95.0 ms`).
- **Stdlib & examples**: `std/` ships 6 modules (`concurrency`, `ecs`, `game`, `math`, `wgpu`, `wgsl`); `scripts/json.lust` is already pure Lust and tested in production tooling. `examples/webgpu_3d/` does not yet dogfood `ResizeObserver`, `StereoPannerNode`, `Clipboard`, orbit camera, or instanced/shadow rendering.

### Guiding Constraints

- **Additive contracts only**: preserve `Cargo.toml` `1.0.0`, `SCHEMA_VERSION = 1`, `MCP_PROTOCOL_VERSION = "2025-06-18"`, and all `132` registered `LSTxxxx` codes.
- **Pure `mod` splits only**: never introduce `include!`; keep `pub(super)` boundaries clean and behavior byte-identical across `./verify` and `./bench/run --check`.
- **Keep zero Python**: new tooling, scripts, and benchmarks stay pure Lust or Rust.
- **Recommended tranche order**: P0 (analysis exhaustiveness + `redundant-lifetime` edits + LSP revision cache) -> P1 (monolith submodule splits, one crate/module per commit) -> P2 (smart `extract-function`, generic/lifetime `inline-function`/`change-signature`, `lust fix --hint`, `lust check --errors-only`, `lust_prelude` `.rlib`) -> P3 (LSP navigation/call hierarchy, `std/json.lust`, richer `examples/webgpu_3d/`, expanded LSP/refactor fuzzing & latency benchmarks).

### P0 — Zero Catch-All Analysis & Cached LSP Velocity

- [x] Make `src/effects.rs` (`collect_direct_effects`) 100% exhaustive over `TypedExprKind` and `BuiltinOp` (removing both catch-alls; verified `unwind-protect` effect propagation).
- [x] Make `src/ownership.rs` `collect_redundant_clones` and `collect_unused_lets` 100% exhaustive over `TypedExprKind` (zero `TypedExprKind` catch-alls remain in `src/ownership.rs`).
- [x] Actionable `TextEdit`s for `redundant-lifetime` hints (`src/ownership.rs::redundant_lifetime_edits`, `src/inspect.rs`, `src/patch.rs`, `src/lsp_server.rs`): removes single/unused lifetime params and simplifies `(str 'a)`/`(ref 'a T)`/`(mutref 'a T)` cleanly, leaving complex forms advisory.
- [x] Per-revision compilation/inspection cache in `src/lsp_server.rs` (`compile_and_inspect` backed by `Arc<CompileResult>` + `Arc<Inspection>` keyed by `(path, with_backend)` + revision + disk mtimes, reusing backend-checked entries for read handlers across all call sites).

### P1 — Modular Compiler Core (Zero `include!`, Clean `pub(super)` Boundaries)

- [x] Split `src/check.rs` (`20,345` LOC -> `1,717` LOC) into 9 pure `#[path]` submodules (`check_decls.rs`, `check_traits.rs`, `check_sigs.rs`, `check_exprs.rs`, `check_forms.rs`, `check_collections.rs`, `check_patterns.rs`, `check_builtins.rs`, `check_calls.rs`) with zero behavior change.
- [x] Split `src/codegen.rs` (`7,727` LOC -> `1,503` LOC) into 4 pure `#[path]` submodules (`codegen_types.rs`, `codegen_gen.rs`, `codegen_tco.rs`, `codegen_exprs.rs`); all 21 `examples/*.lust` emit byte-identical Rust.
- [x] Split `tests/end_to_end.rs` (`19,190` LOC -> `~125` LOC harness root) into 5 domain submodules (`tests/end_to_end/e2e_1_core.rs`, `e2e_2_lang.rs`, `e2e_3_stdlib.rs`, `e2e_4_v2_v3.rs`, `e2e_5_v4_v7.rs`), preserving `cargo test --test end_to_end`, CI filters, and all `297` tests.
- [x] Modularize remaining oversized files: `src/patch.rs` (`3,222` -> `1,482` + `patch_refactors.rs`/`patch_tests.rs`), `src/expand.rs` (`2,567` -> `1,515` + `expand_syntax.rs`), and `host/lust-wgpu/src/lib.rs` (`3,329` -> `2,195` + `frame.rs`).

### P2 — Smart Refactoring, Agent Ergonomics & Non-Leaf Separate Compilation

- [x] Infer `params` and `returnType` automatically in `extract-function` (`src/patch.rs`, `src/patch_refactors.rs`) when omitted, computing free variables from `inspection` and return type from the typed AST (explicit overrides remain valid).
- [x] Keep `inline-function` and `change-signature` (`appendParams`/`removeParams`/`reorderParams`) verified across multi-file projects with concrete `LST8007`/`LST8010` guards for generic/lifetime/multi-arity/default/rest/recursive shapes (verified in `v6_p2_inline_function_and_guards` and `v6_change_signature_reorder_remove_and_workspace_test`).
- [x] Agent/CLI DX upgrades: `lust fix FILE --hint <fixId> [--function <id>]`, `lust check --errors-only`, and zero-dep `lust completions bash|zsh|fish`.
- [x] Shared `lust_prelude` `.rlib` separate compilation (`src/backend.rs`: `LUST_PRELUDE_RS`, `compile_cached_prelude_rlib`, `compile_cached_rlib_with_externs`): verified that editing one module keeps both `lust_prelude` and sibling module `.rlib` cache hits intact.

### P3 — LSP Navigation, Stdlib Promotion, 3D Showcase & Continuous Fuzzing

- [x] Expand `lust lsp` navigation & cache invalidation: `documentHighlight`, `foldingRange`, `selectionRange`, `prepareCallHierarchy` + `callHierarchy/incomingCalls` + `callHierarchy/outgoingCalls`, and `workspace/didChangeWatchedFiles` (verified over stdio Content-Length framing in `v7_p3_lsp_navigation_and_call_hierarchy`).
- [x] Promote `scripts/json.lust` into `std/json.lust` (checked and canonically formatted in `./verify`; `scripts/json.lust` kept beside standalone scripts for zero-manifest execution).
- [x] Upgrade `examples/webgpu_3d/` to dogfood `game/resize-observe` and `game/resize-take-changed?` on `lust-canvas` inside `boot-web` (verified on native, `wasm32`, and live Chromium smoke).
- [x] Expand `tests/fuzz_and_mutation.rs`: added `v7_p3_effects_soundness_and_extract_roundtrip_invariants` (transitive `unwind-protect` effect soundness, inferred `extract-function` round-trip, and 200-trial Unicode `SourceFile::line_col` monotonicity fuzzing).

## `v8.0` — Separate-Compilation Linking, Deep IDE Polish & Stdlib Consolidation

Grounded in the post-`v7.0` live measurements (banner stays `v7.0` until the first `v8.0` item lands):

- **Codebase baseline (`93,908` LOC across `src/`/`host/`/`tests/`; `std/`+`scripts/` `4,155` LOC)**: largest remaining files are `tests/end_to_end/e2e_4_v2_v3.rs` (`6,463`), `tests/end_to_end/e2e_5_v4_v7.rs` (`6,058`), `src/codegen_exprs.rs` (`3,866`), `src/check_forms.rs` (`3,414`), `src/check_analysis.rs` (`2,798`), `src/check_builtins.rs` (`2,641`), and `src/check_exprs.rs` (`2,446`). `std/json.lust` and `scripts/json.lust` are identical `398`-LOC copies.
- **LSP baseline**: `19` `handle_*` handlers over the per-revision `compile_and_inspect` cache; `foldingRange`, `selectionRange`, and `formatting` still call `parse_source` per request, and `typeDefinition`/`implementation`/`linkedEditingRange`/`codeLens` are not yet implemented.
- **Separate-compilation baseline**: `update_incremental_db` caches `lust_prelude`, self-qualified modules, helper-using modules, and acyclic sibling-module DAGs (`examples/logtool` caches `lust_prelude`, `report`, `stats`), with transitive `rebuilt_crates` invalidation. Root binary linking still emits a single crate, and demand-emitted tower/sexpr/persistent runtimes (`LustBigInt`, `LustRational`, `LustComplex`, `LustSExpr`, `LustPList`, `LustPVec`, `LustPMap`, `LustPSet`) are not yet in a shared `.rlib`.
- **CLI/context baseline (debug)**: `guide --json` (`58,313` B / `6.0 ms`), `explain LST3044 --json` (`604` B / `2.7 ms`), `inspect webgpu_game --json` (`2,285,309` B / `277.4 ms`), `--summary` (`116,096` B / `106.5 ms`), `--summary --file-filter webgpu_game` (`10,783` B / `97.0 ms`), `--hints-only` (`1,586` B / `91.6 ms`).
- **Recommended tranche order**: P0 (root `.rlib` linking prototype + shared demand-emitted runtime `.rlib` + `std/json.lust` dedup) -> P1 (LSP cached AST + `typeDefinition`/`implementation`/`linkedEditingRange`/`codeLens` + `def_by_id` index on `Inspection`) -> P2 (auto-`(mutref)` `extract-function`, `lust fix --all-hints`, generic `inline-function`, `std/path.lust` & `std/args.lust`) -> P3 (split `>3k` LOC submodules/e2e files, `bench/` tracking for `inspect --summary` & LSP latency, expanded `examples/webgpu_3d/` camera/instancing/audio showcase, `v8.0` banner & full `./verify`).

### P0 — True Separate-Compilation Linking & Stdlib Deduplication

- [x] Optional `--separate` root linking in `lust build` (`src/cli/driver.rs`, `src/cli/mod.rs`, `src/main.rs`): links generated root binaries directly against cached `lust_prelude`, `lust_runtime`, and acyclic sibling `.rlib` artifacts (falling back to single-crate emission on cyclic/extern/`[crates]` graphs). Verified byte-identical `examples/logtool` output in `v8_p0_separate_build_and_runtime_rlib_cache`.
- [x] Demand-emitted `lust_runtime` cached `.rlib` (`src/backend.rs::compile_cached_runtime_rlib`, `src/codegen_runtime.rs`): packages only requested runtime modules (`bigint`, `rational`, `complex`, `sexpr`, `plist`/`pvec`, `pmap`/`pset`), linked against `lust_prelude`, with zero emitted Rust/artifacts for programs not using them.
- [x] Deduplicated `scripts/json.lust` into single-source-of-truth `std/json.lust` (via `scripts/lust.toml`), updated `verify`/`bench/run`/`scripts/browser_smoke_test.sh`, and added `deftest` coverage (`json-parse-roundtrip`, `json-rejects-malformed`) passing under `lust test std/json.lust`.

### P1 — Cached-AST LSP & Deeper IDE Navigation

- [x] Cache parsed AST (`Parsed`) inside `LspState::parsed_cache` (invalidated with `revision`) and reuse it across `formatting`, `foldingRange`, and `selectionRange` so repeated reads perform zero fresh parses per revision.
- [x] Add `textDocument/typeDefinition`, `textDocument/implementation`, `textDocument/linkedEditingRange`, and `textDocument/codeLens` (inferred effects + caller counts) over cached `Arc<Inspection>` (verified over stdio Content-Length framing in `v8_p1_lsp_parsed_cache_and_deep_navigation`).
- [x] Add `Inspection::def_index(&self) -> HashMap<&str, usize>` in `src/inspect.rs` and reuse it across `src/lsp_server.rs` (`call_hierarchy_edges`, `handle_type_definition`, `handle_implementation`) and `src/patch_refactors.rs` (`resolve_extract_function`).

### P2 — Smarter Refactoring, Batch Repair & Stdlib Breadth

- [x] Automatic `(mutref T)` + `(deref ...)` rewriting in `extract-function` (`src/patch_refactors.rs`) when an extracted span mutates captured outer locals (`set!`, etc.), keeping the `LST8007` guard for overlapping/un-rewritable shapes (verified round-trip execution printing `1`).
- [x] Added `lust fix FILE --all-hints [--dry-run] [--json]` (`src/cli/fix.rs`, `src/main.rs`) applying all non-overlapping safe ownership hints (`unused-let`, `redundant-clone`, `redundant-lifetime`, `dead-defn`) transactionally with full re-verification and atomic writes.
- [x] Added pure-Lust `std/path.lust` and `std/args.lust` helpers with `deftest` suites passing under `lust test` (alongside `std/json.lust`).

### P3 — Sub-2.5k File Hygiene, Latency Tracking & 3D Showcase

- [x] Split remaining `>3k` LOC `src/` files (`src/codegen_exprs.rs` `3,866 -> 2,033` + `codegen_forms.rs` `1,837`; `src/check_forms.rs` `3,414 -> 1,497` + `check_control.rs` `1,921`). Zero non-test files in `src/` exceed `2,800` LOC (largest is `src/check_analysis.rs` at `2,798` LOC).
- [x] Added `./bench/run --ide` telemetry mode reporting release `guide --json`, `inspect examples/webgpu_game --summary`, and `--hints-only` byte sizes and wall times without turning CI noisy.
- [x] Completed full `ResizeObserver` lifecycle (`game/resize-observe` -> `game/resize-take-changed?` -> `wgpu/resize` -> `game/resize-unobserve`) in `examples/webgpu_3d/src/main.lust` (verified on native, `wasm32`, and live Chromium smoke).

## `v9.0` — Lean Separate Compilation, MCP/LSP Completion, Stdlib Tests & Differential Fuzzing

Grounded in the post-`v8.0` live measurements (banner stays `v8.0` until the first `v9.0` item lands):

- **Codebase baseline (`94,971` LOC across `src/`/`host/`/`tests/`; `std/`+`scripts/` `3,852` LOC)**: zero non-test files in `src/` exceed `2,800` LOC (largest: `src/check_analysis.rs` `2,798`, `src/check_builtins.rs` `2,641`, `src/check_exprs.rs` `2,446`). Only two test files exceed `3k`: `tests/end_to_end/e2e_4_v2_v3.rs` (`6,463`) and `tests/end_to_end/e2e_5_v4_v7.rs` (`6,369`).
- **LSP & MCP baseline**: `23` `handle_*` LSP handlers over cached `CompileResult`/`Inspection`/`Parsed` (`LineIndex` is still constructed per request); `23` MCP tools (missing `errorsOnly` on `check`, `separate` on `build`, `hint`/`allHints` on `fix`, and a `doc` tool).
- **Stdlib test baseline**: `std/json.lust` (`2`), `std/path.lust` (`1`), and `std/args.lust` (`1`) carry inline `deftest` suites; `std/math.lust`, `std/ecs.lust`, `std/wgsl.lust`, and `std/concurrency.lust` do not yet carry inline `deftest`s.
- **Release telemetry baseline (`./bench/run --ide` & `--check`)**: `guide --json` (`59,099` B / `3 ms`), `inspect webgpu_game --summary` (`116,096` B / `44 ms`), `inspect webgpu_game --hints-only` (`1,586` B / `39 ms`); runtime parity `0.959×–1.043×`; `lust check` `13.1 ms` / `15.8 ms` / `30.1 ms` (`10` / `100` / `500` fn).
- **Recommended tranche order**: P0 (lean `separate_root.rs` + `--separate` `--lib`/`wasm32` + MCP parity & `doc` tool) -> P1 (LSP cached `LineIndex`, `semanticTokens/range`, `documentLink`, `executeCommand`, generic `inline-function`) -> P2 (inline `deftest`s in `std/math`/`ecs`/`wgsl`/`concurrency` + `<3k` `e2e_4`/`e2e_5` splits) -> P3 (differential `--separate` fuzzing + LSP incremental `didChange` fuzzing + richer `examples/webgpu_3d/` orbit/instancing/audio/clipboard showcase + `v9.0` banner & full `./verify`).

### P0 — Lean Separate Compilation & MCP Parity

- [x] Strip duplicated inline prelude/runtime/helper bodies from `separate_root.rs` (`src/cli/driver.rs::strip_top_level_def_blocks`, later replaced structurally by `codegen::EmitOptions` in `v10.0`) when linking against `--extern lust_prelude` / `lust_runtime`, verified against `examples/logtool` and `bigint`/`pmap` builds identically.
- [x] Extend `lust build --separate` to `--lib` and `--target wasm32-unknown-unknown` (for pure-Lust module graphs without `[crates]` or `[extern]`) via `try_build_separate_artifact` (verified in `v9_p0_separate_lib_wasm_and_mcp_parity`).
- [x] Bring `lust mcp` to full `v8` CLI parity: added `errorsOnly` on `check`, `separate` on `build`, `hint`/`function`/`allHints` on `fix`, and the `doc` tool (`24` MCP tools total, lockstep-synced with `src/guide.rs`).

### P1 — LSP Range/Link/Command Polish & Generic `inline-function`

- [x] Cache `line_starts: Arc<Vec<usize>>` inside `LspState::parsed_cache` (invalidated on `revision`) and reuse via `LineIndex::from_cached` across `semanticTokens`, `foldingRange`, `selectionRange`, and `documentLink`.
- [x] Add `textDocument/semanticTokens/range`, `textDocument/documentLink` (clickable `(mod ...)` and `(include-str ...)`/`(include-bytes ...)` paths), and `workspace/executeCommand` (`lust.applyHint`, `lust.applyAllHints`) verified over stdio framing in `v9_p1_lsp_range_link_command_and_generic_inline`.
- [x] Extend `inline-function` (`src/patch_refactors.rs`) to handle simple single-type-parameter generic helpers without lifetime/default/rest params (verified round-trip execution on `(defn id (T) ((x T)) T x)`).

### P2 — Stdlib `deftest` Depth & Sub-3k Test Hygiene

- [x] Added inline `deftest` suites directly to `std/math.lust`, `std/ecs.lust`, `std/wgsl.lust`, and `std/concurrency.lust` (alongside `std/json.lust`, `std/path.lust`, `std/args.lust`) and wired all 7 pure-Lust stdlib modules into `./verify`.
- [x] Split `tests/end_to_end/e2e_4_v2_v3.rs` and `tests/end_to_end/e2e_5_v4_v7.rs` into balanced `< 2.8k` LOC submodules (`e2e_4a`/`4b`/`4c`, `e2e_5a`/`5b`/`5c`); all `305` integration tests preserved and no `.rs` file in the entire repository exceeds `2,798` LOC.

### P3 — Differential Fuzzing, 3D Showcase & Release Polish

- [x] Extended `tests/fuzz_and_mutation.rs` with `v9_p3_differential_separate_and_lsp_unicode_fuzz` (`--separate` vs single-crate semantic equivalence on `bigint` + `Result` + 40-round Unicode incremental `didChange` fuzzing over live stdio LSP).
- [x] Upgraded `examples/webgpu_3d/src/main.lust` with `orbit-camera-view` math and `game/audio-set-voice-pan` dogfooding (kept deterministic under native, `wasm32`, and live Chromium smoke).
- [x] Added warm-LSP request latency measurement (`documentSymbol` + `codeLens` + `foldingRange`) to `./bench/run --ide`, synced docs/`src/guide.rs`/`CHANGELOG.md`, regenerated `assets/banner.svg` to `v9.0`, and passed full `./verify`.

## `v10.0` — Cross-Platform CI Green, Structured `EmitOptions`, Ergonomics, Stdlib Depth & Editor Tooling

Every item shipped, verified locally (`./verify`), and proven green across all 5 hosted GitHub Actions jobs (`verify` with lavapipe Vulkan, `macos-latest`, `windows-latest`, `msrv` `rustc 1.89`, and `benchmark`):

### P0 — Cross-Platform CI & MSRV Portability

- [x] Boxed large `clap` subcommand payload structs with `#[derive(Args)]` in `src/main.rs` and removed `#![allow(clippy::large_unopt_stack_frames)]` (clean on both stable and nightly `rustc`).
- [x] Refactored `guide_json()` in `src/guide.rs` into `#[inline(never)]` map-building helpers guarded by `guide_json_fits_within_small_thread_stack` (`512 KiB` thread stack, fixing Windows debug stack overflow).
- [x] Accepted `E0373`/`E0597` in `closure_capture_lifetime_escape_suggests_move`, installed `libvulkan1` + `mesa-vulkan-drivers` (lavapipe) in Linux CI, added `clippy` to macOS/Windows jobs, and added `$GITHUB_STEP_SUMMARY` benchmark tables.
- [x] Pinned exact MSRV `rust-version = "1.89"` in `Cargo.toml` (enforced by `clippy::incompatible_msrv` and a dedicated `msrv` CI job) and added live CI/MSRV badges to `README.md`.

### P1 — Structured Separate Compilation & Macro Hygiene

- [x] Added `codegen::EmitOptions` (`export_pub`, `module_export_pub`, `emit_mod_decls`, `emit_prelude`, `emit_runtime`) in `src/codegen.rs` and wired `defopaque` to `vis_prefix` in `src/codegen_types.rs`.
- [x] Deleted `strip_top_level_def_blocks`, the `pub(crate) -> pub` string rewrite, and `mod`-decl line stripping from `src/cli/driver.rs`, and reused `result.rust.code` for `--separate` probing when `!library`.
- [x] Added `pub_exports` collection (`src/project.rs`) and `qualify_template_pub_refs` (`src/expand.rs`) so cross-module `defmacro`/`defsyntax` templates auto-qualify bare references to `pub` sibling items before unquote substitution.

### P2 — Language Ergonomics & Refactoring

- [x] Enabled `(for ...)` iteration over persistent collections (`plist`, `pvec`, `pmap`, `pset`) and shared references to them (`src/check_analysis.rs`, `src/check_control.rs`, `src/codegen_exprs.rs`).
- [x] Added user-trait `Iterable` protocol dispatch for `for` (`resolve_for_iterable` in `src/check_control.rs`) supporting `(iter T)`/`(vec T)`/collections with associated-type normalization and explicit receiver matching.
- [x] Added first-class trait method values (`Trait/method`, `mod/Trait/method`, or bare method names with expected `(fn ...)` types) in `src/check_calls.rs` + `src/check_exprs.rs`.
- [x] Extended `inline-function` in `src/patch_refactors.rs` to unbounded multi-type-parameter generics with conflict checking, and fixed `change-signature` `appendParams` AST lookup on zero-parameter generic functions.

### P3 — Stdlib Depth, Editor Integrations & Releases

- [x] Added RFC-8259 JSON serializer (`stringify`, `stringify-pretty`), constructors (`j-null`/`j-bool`/`j-num`/`j-str`), `keys`, typed getters (`as-obj`, `get-bool`/`get-f64`/`get-i64`/`get-str`/`get-arr`), `\u00XX` control escaping, `prop-check` round-trips, and typed `JsonError` (`parse-typed`, `json-error-message`) in `std/json.lust`.
- [x] Added `std/io.lust` (incl. typed `IoError`, `read-file-typed`, `read-lines-typed`), `std/time.lust`, and `std/collections.lust` (incl. `filter-i64`/`map-i64`/`fold-i64`/`partition-i64`/`unique-i64`), expanded `deftest` suites across `args`/`concurrency`/`ecs`/`math`/`path` (`12` modules, `21` inline `deftest`s across all `10` pure-Lust modules tested in `./verify`).
- [x] Added zero-dependency VS Code extension (`editors/vscode/` with TextMate grammar, `.vscodeignore`, and stdio LSP client covering hover/definition/typeDefinition/implementation/references/rename/documentSymbol/documentHighlight/foldingRange/codeLens/codeAction/completion/formatting/hint commands), Neovim config (`editors/neovim/lust.lua`), Windows `x86_64-pc-windows-msvc` target in `.github/workflows/release.yml`, and `scripts/install.sh`.
- [x] Regenerated `assets/banner.svg` to `v10.0`, synced `README.md`/`SPEC.md`/`CHANGELOG.md`/`src/guide.rs`/`docs/getting-started.md`, and passed 5/5 hosted CI jobs.

## `v11.0` — Generic Stdlib, Deep AST Refactors, Interactive 3D Showcase & Ecosystem Distribution

Grounded in live post-`v10.0` measurements (`assets/banner.svg` remains `v10.0` until the first `v11.0` item lands):

- **Codebase baseline**: `97,532` LOC across `src/`/`host/`/`tests/` (`4,857` LOC across `std/`/`scripts/`/`editors/`); `src/check_analysis.rs` (`2,806` LOC) is the largest file (the only `.rs` file above `2,800` LOC).
- **Stdlib baseline**: `12` `std/*.lust` modules (`2,904` LOC) with `21` inline `deftest`s across the `10` pure-Lust modules (`std/game.lust` `445` LOC and `std/wgpu.lust` `751` LOC have `0` inline `deftest`s; `std/collections.lust` specializes helpers to `i64`/`f64`/`string` instead of generic functions).
- **Refactoring baseline**: `inline-function` supports unbounded single-/multi-type-parameter generics and `change-signature` handles zero-parameter generics in `appendParams`, while bounded generics, lifetimes, default/rest parameters, and multi-arity `defn`s still guard with `LST8007`.
- **Showcase & distribution baseline**: `examples/webgpu_3d/src/main.lust` (`158` LOC) renders one indexed cube with `orbit-camera-view` math and `ResizeObserver` cleanup, without interactive drag/key orbit, instancing, audio trigger, or clipboard export. `editors/vscode/` is ready for packaging but not attached to releases; `scripts/install.sh` covers Linux/macOS (`x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`) without a Windows PowerShell installer.
- **Release telemetry (`./bench/run --ide`)**: `guide --json` (`60,634 B / 3 ms`), `inspect webgpu_game --summary` (`116,625 B / 45 ms`), `--hints-only` (`1,586 B / 40 ms`), warm LSP `sym+lens+fold` (`2.3 ms`).

### P0 — Generic Stdlib & Pure-Logic Coverage

- [x] Add generic `(T ...)` helpers alongside existing typed wrappers in `std/collections.lust` (`filter`, `map`, `fold`, `partition`, `dedup`, `unique`, `reverse`, `take`, `drop`) with `deftest` + `prop-check` suites.
- [x] Add `std/csv.lust` (RFC-4180 parser/serializer with typed `CsvError`) and `std/fs.lust` (walk/glob/extension filtering) backed by inline `deftest`s and wired into `./verify`.
- [x] Add pure-logic inline `deftest`s to `std/game.lust` (`fixed-alpha`, `InputRecorder`) and `std/wgpu.lust` (vertex layout encoding, handle/spec helpers) without requiring a GPU device (executed via `lust test examples/webgpu_3d` in `./verify`).

### P1 — Deep AST-Driven Refactors & Ergonomics

- [x] Extend `inline-function` (`src/patch_refactors.rs`) to bounded generics and explicit-lifetime functions using checked-AST substitution (`find_expr_type_by_span` + `strip_callee_lifetimes`), keeping explicit `LST8007` guards only for genuinely un-inlineable shapes (recursion, default/rest/multi-arity, `main`, non-call refs).
- [x] Extend `change-signature` to AST-driven `appendParams`/`removeParams`/`reorderParams` on functions with generics, lifetimes, and optional/default params (via shared `parse_defn_header`, with explicit `LST8007` guards on rest/multi-arity).
- [x] Add generic type-directed numeric literals for `bigint`/`rational`/`complex` bindings where expected type context already pins the target type (`src/check_exprs.rs`, preserving zero implicit promotion between *variables*).
- [x] Split `src/check_analysis.rs` (`2,806` LOC) below `2,500` LOC via pure `#[path]` submodule `src/check_captures.rs` (`1,807` + `1,001` LOC; zero `include!`).

### P2 — Interactive 3D Showcase & Real-World Dogfood App

- [x] Upgrade `examples/webgpu_3d/` into an interactive multi-cube showcase: mouse drag + keyboard orbit camera (`Arrow`/`WASD` + `KeyQ`/`KeyE` zoom + `KeyR` reset), GPU instancing (`draw-indexed` instance count `7`), Web Audio panning trigger on `Space` (`game/beep` + `game/audio-set-voice-pan`), and camera-state JSON export on `KeyC` via `Clipboard` + `std/json.lust` (`j-arr`/`j-obj`), verified on native, `wasm32`, `lust test`, and headless Chromium smoke.
- [x] Ship one substantial continuously exercised pure-Lust CLI tool (`scripts/doc_check.lust` checking Markdown headings, fenced blocks, local Markdown links, and HTML `src=`/`href=` badge/asset paths using `std/io`, `std/fs`, `std/json`, `std/args`, and `std/time`, with `--root`/`--json`/`--help` and inline `deftest`s) wired into `./verify`.
- [x] Add headless-deterministic `lust test --bench` regression checks (`--bench-iters 2 --seed 202511` in `./verify` + dual-run determinism test) and expanded differential `for`/`Iterable`/`pvec`/`plist`/`defgen`/`EmitOptions` fuzzing (`v11_p2_differential_for_iterable_emit_and_bench` in `tests/fuzz_and_mutation.rs`).

### P3 — Distribution, Editor Packaging & CI Resilience

- [x] Package `editors/vscode/` as a `.vsix` artifact via zero-dependency `scripts/package_vsix.sh` in `.github/workflows/release.yml` (attached to tagged releases alongside all binary archives) and document local/Marketplace install in `docs/getting-started.md`.
- [x] Add `scripts/install.ps1` for Windows `.zip` releases (with SHA-256 verification matching `lust-v*-x86_64-pc-windows-msvc.zip.sha256`), add `aarch64-unknown-linux-gnu` / `x86_64-apple-darwin` release targets in `.github/workflows/release.yml`, and extend `scripts/install.sh` for all 4 Unix targets.
- [x] Add PR benchmark delta comparison against `origin/${BASE_REF}:bench/results.json` and `timeout-minutes: 45` + `macos-latest` arm64 queue-retry guidance in `.github/workflows/ci.yml`.
- [x] Regenerate `assets/banner.svg` to `v11.0`, sync `README.md`/`SPEC.md`/`CHANGELOG.md`/`src/guide.rs`/`docs/`/`assets/badges/`, and pass full `./verify`.

## `v12.0` — Agent Communication: MCP, JSON & LSP

Focused on making machine-to-machine compiler communication tighter, self-describing, cancellable, and token-efficient across **MCP**, **JSON**, and **LSP** (`assets/banner.svg` remains `v11.0` until the first `v12.0` item lands).

Grounded in live post-`v11.0` measurements:

- **MCP baseline (`src/mcp_server.rs`, `1,488` LOC)**: `24` tools (`tools/list`, `tools/call`) with `structuredContent` — no `outputSchema`, no tool safety annotations (`readOnlyHint`/`destructiveHint`/`idempotentHint`), no `resources/*` or `prompts/*`, no `logging/setLevel`, no `notifications/progress` or cancellation, and no batch transaction tool.
- **LSP baseline (`src/lsp_server.rs`, `2,375` LOC)**: `27` `handle_*` handlers over cached `CompileResult`/`Inspection`/`Parsed`/`LineIndex` (`textDocumentSync: 2`) — no pull diagnostics (`textDocument/diagnostic`, `workspace/diagnostic`), no `textDocument/rangeFormatting`, no `$/cancelRequest`, no `workspace/codeLens/refresh`, and no structured `codeAction.data` carrying `LSTxxxx`/`patchOp`/`explainUri`.
- **JSON protocol baseline (`src/diagnostic.rs` `707`, `src/inspect.rs` `2,085`, `src/patch.rs` `1,477`, `src/guide.rs` `1,348` LOC)**: frozen `schemaVersion: 1` and `132` locked `LSTxxxx` codes — no published JSON Schema Draft 2020-12 files, no uniform `maxBytes` token-budgeting with cursor/truncation metadata, no diagnostic `relatedInformation`/`tags`/`why` provenance chains, and no shared `sessionId`/`etag` tokens bridging MCP and LSP.

### P0 — Formal JSON Schemas, Envelope Parity & Token-Budgeted Outputs

- [x] Publish versioned JSON Schema Draft 2020-12 documents (`lust schema [COMMAND] --write-dir DIR` + checked-in `schemas/`) for `check`, `inspect`, `patch`, `fix`, `test`, `explain`, and `guide` envelopes (additive `schemaVersion: 1`, `src/schema.rs`).
- [x] Add uniform `--max-bytes N` / `--cursor N` (`maxBytes`/`cursor` in MCP) token-budget slicing with deterministic `truncated`, `omittedCount`, `nextCursor`, and `maxBytes` metadata across `inspect`, `check`, `doc`, and `guide`.
- [x] Enrich `Diagnostic` JSON additively with `relatedInformation` (multi-span macro/secondary context), `tags` (`unnecessary`, `deprecated`), `fix.cost` (`zero`, `allocation`, `behavior-change`), and `why` provenance URIs (`lust://diagnostics/<code>`).
- [x] Add golden schema-conformance tests (`tests/schema_conformance.rs`) asserting checked-in `schemas/*.schema.json` match the generator and live CLI + MCP JSON outputs validate against the published Draft 2020-12 schemas.

### P1 — MCP Protocol Depth (Resources, Prompts, Annotations & Streaming)

- [x] Add `outputSchema` (Draft 2020-12) and full safety annotations (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`) on all 25 tools via `src/mcp_protocol.rs`, lockstep-tested with `src/guide.rs`.
- [x] Implement `resources/list`, `resources/templates/list`, and `resources/read` (`lust://guide/{section}`, `lust://guide/all`, `lust://diagnostics/{code}`, `lust://project/manifest`, `lust://project/graph`, `lust://file/{path}` with traversal rejection).
- [x] Implement `prompts/list` + `prompts/get` for curated agent workflows (`fix-diagnostic`, `refactor-safe`, `review-ownership`, `write-deftest`).
- [x] Implement `logging/setLevel`, `notifications/progress` for `check`/`build`/`test`/`batch`, `notifications/cancelled` (`-32800`), and the sequential `batch` MCP tool (`stopOnError`, nested-batch guard), backed by stdio conformance tests in `tests/schema_conformance.rs`.

### P2 — LSP Pull Diagnostics, Cancellation, Range Formatting & Agent-Aware Actions

- [x] Add LSP 3.17 pull diagnostics (`textDocument/diagnostic` + `workspace/diagnostic` with `resultId` / `unchanged` caching) and `$/cancelRequest` (`-32800`) propagation in `src/lsp_server.rs` + `src/lsp_extras.rs`.
- [x] Add `textDocument/rangeFormatting` (reusing `lust::format::format_range_with_comments`), capability-gated `workspace/codeLens/refresh`, and `workspace/inlayHint/refresh`.
- [x] Enrich `textDocument/codeAction` with structured `data` (`code`, `fixId`/`hintId`, `safety`, `cost`, `patchOp`/`patchOps`, `explainUri`), surface `tags`/`codeDescription`/`relatedInformation` in `diagnostic_to_lsp`, and add `lust.explainDiagnostic` + `lust.previewPatch` commands consumed by `editors/vscode/` and `editors/neovim/lust.lua`.
- [x] Split `src/lsp_server.rs` (`2,375` LOC -> `< 2,340` LOC) cleanly via pure `#[path]` submodule `src/lsp_extras.rs` (zero `include!`).

### P3 — Shared Session Bridge, Telemetry & Cross-Protocol Fuzzing

- [x] Add warm shared-session `sessionId` + `etag` (`patchedSha256` / `baseSha256` alias) concurrency tokens linking `inspect` -> `patch` -> `check` -> `fix` across CLI, MCP, and LSP (`src/schema.rs`, `src/cli/output.rs`, `src/mcp_server.rs`, `src/lsp_extras.rs`).
- [x] Extend `./bench/run --ide` with MCP `tools/list` + `resources/read` + `batch`, LSP pull-diagnostic `unchanged` latency, and `--max-bytes 4096` token-budget telemetry.
- [x] Add differential MCP-vs-CLI-vs-LSP parity, `etag` chaining/staleness (`LST8002`), and 20-round MCP/LSP cancellation fuzzing (`v12_p3_cross_protocol_parity_etag_and_cancel_fuzz` in `tests/fuzz_and_mutation.rs`).
- [x] Sync `SPEC.md`, `docs/agent-workflow.md`, `README.md`, `CHANGELOG.md`, `assets/badges/`, and `src/guide.rs`, regenerate `assets/banner.svg` to `v12.0`, and pass full `./verify`.

## `v13.0` — Game-Dev Field Fixes, CI Resilience, Sub-2.5k Architecture & Ecosystem Adoption

Planned from live post-`v12.0` measurements and real-world WebGPU game field notes (`kitty_jewels`) (`assets/banner.svg` remains `v12.0` until the first `v13.0` item lands):

- **CI & release baseline**: `v12.0` Release run `52159883827` is **6/6 green** (`.vsix`, Linux x64, Linux `aarch64`, macOS `arm64`+`x64`, Windows x64, publish). `v12.0` CI run `52159881489` passed all Rust/Lust tests (`132` lib, `5` bin, `309` e2e, `7` fuzz, `4` schema, `msrv`, `windows-latest`) while `browser_smoke_test.sh` exited `1` silently 8s after `live reload SSE ok` (no JSON dumped on failure) and `macos-latest` was cancelled while queued.
- **Game-dev field baseline**: `host/lust-wgpu/src/lib.rs` requests `wgpu::DeviceDescriptor::default()` (panicking on WebGL2 tablets where `max_compute_workgroups_per_dimension == 0`), does not clamp surface dims to `max_texture_dimension_2d` or normalize WebGL2/WebGPU sRGB gamma, lacks partial `write_buffer` slices and native headless PNG dump. `src/web.rs` always emits `.lustmap.json` (4.6 MB on a full game), `src/cli/serve.rs` lacks `.webmanifest` MIME type and optional LAN HTTPS, `src/manifest.rs` rejects multiline `[web].scripts`/`[web].assets` arrays, `src/check_sigs.rs` rejects `bool`/`str`/`string` on `js` externs (`LST2050`), `std/math.lust` lacks `fract`/`clamp01` (`lerp`/`lerp-f32`, `cond`, and `let*` already exist, though `cond` is under-documented in `src/guide.rs`), and `LST1001`/`E0499` lack indentation-drift and multi-`mutref`-arg hints.
- **Architecture baseline (`67,665` LOC in `src/*.rs`)**: two files remain slightly above `2,500` LOC (`src/check_builtins.rs` `2,641`, `src/check_exprs.rs` `2,516`; next largest `src/lsp_server.rs` `2,350`, `src/ownership.rs` `2,196`, `src/inspect.rs` `2,085`).
- **Stdlib & language baseline**: `14` `std/*.lust` modules (`29` inline `deftest`s); typed error enums exist for `JsonError`, `IoError`, and `CsvError`, while `std/fs.lust`, `std/path.lust`, `std/args.lust`, and `std/concurrency.lust` still return plain `string` errors or booleans. `inline-function` and `change-signature` still guard rest/multi-arity functions with `LST8007`.
- **Agent & telemetry baseline (`./bench/run --ide`)**: `guide --json` `62,229 B / 3 ms`, `inspect webgpu_game --summary` `117,237 B / 43 ms`, `--hints-only` `1,664 B / 40 ms`, `--max-bytes 4096` `5,819 B / 71 ms`, warm LSP `sym+lens+fold` `2.0 ms`, LSP pull-diagnostic `unchanged` `0.0 ms`, MCP `tools+resource+batch` `74,835 B / 3.9 ms`. Checked-in `bench/results.json` baseline ratios: `1.004x–1.119x`; `lust check` `31.5 / 51.2 / 141.1 ms` (`10 / 100 / 500` fn).

### P0 — WebGL2 Tablet Safety, Browser Smoke Diagnostics & CI Reliability

- [x] Use `wgpu::Limits::downlevel_webgl2_defaults()` on `wgpu::Backend::Gl` in `host/lust-wgpu/src/lib.rs`, clamp surface dimensions to `device.limits().max_texture_dimension_2d` (init + resize), set `GlFenceBehavior::AutoFinish` on wasm so WebGL2 `map_async` readbacks complete without compositor-driven fence signals (GL buffer reads are synchronous with prior commands), and expose `surface_is_srgb` + shared `choose_surface_format` for WebGL2/WebGPU gamma parity.
- [x] Dump failing `browser_smoke.mjs` JSON/stderr tail in `scripts/browser_smoke_test.sh` (with single transient retry for headless SwiftShader/WebGPU startup flakes in Linux CI) and add a `--disable-unsafe-webgpu` WebGL2 fallback smoke pass (`scripts/browser_smoke.mjs` omits `--enable-unsafe-webgpu` when disabled).
- [x] Pin/validate `aarch64-unknown-linux-gnu` release artifacts (`file` architecture check + optional `qemu-aarch64` `--version` smoke in `release.yml`) and document `macos-latest` queue fallback / `workflow_dispatch` retry guidance.
- [x] Add automated `> 10%` regression-threshold highlights and `::warning::` annotations in `.github/workflows/ci.yml` PR benchmark delta reporting.

### P1 — Web Build/Serve Ergonomics, JS ABI, Game Loop & Diagnostics

- [x] Add `--prod` to `lust build --web` in `src/web.rs`: omits `.lustmap.json`, emits `LUST_MAP_URL = ""` so `src/web/loader.js` skips the fetch entirely, and precompresses the wasm to `.br`/`.gz` siblings when `brotli`/`gzip` compressors are available (`WebBundleReport.wasm_encodings`).
- [x] Serve `.webmanifest` as `application/manifest+json` and honor `Accept-Encoding` with `{file}.br`/`{file}.gz` siblings (`Content-Encoding` + `Vary`, `q=0` respected, canonicalize-prefix symlink guard) in `src/cli/serve.rs`; accept multiline TOML arrays for `[web].scripts`/`[web].assets` in `src/manifest.rs`. Optional LAN HTTPS flag considered and deferred (use a tunnel or local CA for secure-context phone testing).
- [x] Allow `bool`, `char`, `str` (param-only), `string`, and scalar `(vec T)` in `js` `defextern` imports (`src/check_sigs.rs`, same ABI set as `defexport js`; `str` returns get a targeted `LST2050` help; `bool` also allowed on `c` imports). Verified end-to-end: emitted `extern "C"` signatures compile under `wasm-bindgen 0.2.105`.
- [x] Add partial `write-buffer-slice` (`count`/offset) and native headless RGBA8-to-PNG dump helpers to `host/lust-wgpu` and `std/wgpu.lust`.
- [x] Add `fract`/`fract-f32` and `clamp01`/`clamp01-f32` to `std/math.lust`; add indentation-drift help on `LST1001` (`src/parser.rs` cross-references the innermost unclosed list by line/column) and multi-`(mutref ...)`-arg help on rustc `E0499` remaps (`src/backend.rs`).
- [x] Surface existing `cond`/`let*`/`lerp` (plus `fract`/`clamp01`, `extract-constant`, `change-signature` `"arity"`, `--prod`/`--verify-budgets`, and typed stdlib errors) prominently in `src/guide.rs`.

### P2 — Sub-2.5k Compiler Hygiene, Typed Stdlib Errors & Agent Daemon

- [ ] Split `src/check_builtins.rs` (`2,641` LOC) and `src/check_exprs.rs` (`2,516` LOC) below `2,500` LOC using pure `#[path]` submodules (zero `include!`).
- [x] Add optional `cargo-fuzz` / libFuzzer targets (`fuzz/`) for lexer, parser, formatter round-trip, and `schema::apply_max_bytes`, keeping deterministic smoke fuzzing in `tests/fuzz_and_mutation.rs`. First run caught and fixed two UTF-8 continuation-byte bugs in `src/lexer.rs` (lone-`'` fallback double-consume + multi-byte string escape advance).
- [ ] Expand `lust build --separate` / `IncrementalDb` caching to cover more re-export/cyclic edge cases and refresh `bench/results.json`. (`inspect webgpu_game --max-bytes` done: `71 ms` -> `42 ms` via exact LUT `json_len`, delta accounting in `schema::apply_max_bytes`, stack-buffered `sha256_hex`, and lazy `inspect::apply_inspection_budget` — byte-identical across all 24 live `(budget, cursor)` pairs.)
- [x] Add backwards-compatible typed error enums (`FsError`, `ConcurrencyError`, `ArgError`) alongside existing `string`-returning APIs in `std/fs.lust`, `std/concurrency.lust`, and `std/args.lust`, backed by inline `deftest`s (`32` total across `std/*.lust`).
- [x] Extend AST-driven `inline-function` / `change-signature` to cover default-parameter call-site normalization and safe multi-arity target selection where unambiguous (preserving explicit `LST8007` guards for genuinely ambiguous cases and rest parameters).
- [ ] Prototype a shared local MCP<->LSP warm workspace daemon (loopback/Unix socket) so MCP tool calls and editor LSP requests share one in-memory `CompileResult`/`Inspection` cache without cold recompiles, plus lazy `codeAction/resolve` and streaming `notifications/progress` for parallel `lust test`.

### P3 — Ecosystem Packaging, Docs Site & Adoption

- [ ] Publish `editors/vscode/` (`lust-lang`) to Open VSX / VS Code Marketplace using the existing `scripts/package_vsix.sh` metadata and add Homebrew formula / Scoop manifest templates under `packaging/`.
- [ ] Build a static docs/cookbook site generator powered by `lust doc` + `scripts/doc_check.lust` (checking generated HTML/Markdown links in `./verify`).
- [ ] Ship a second substantial multi-module dogfood application in pure Lust (e.g. a static site/markdown indexer or LSP/JSON inspector CLI exercising `std/csv`, `std/fs`, `std/io`, `std/json`, `std/args`, and `std/time`).
- [ ] Sync `README.md`, `SPEC.md`, `CHANGELOG.md`, `docs/`, `assets/badges/`, and `src/guide.rs`, regenerate `assets/banner.svg` to `v13.0`, and pass full `./verify` + hosted CI.

## `v14.0` — Multi-Arity/Wasm32 Hygiene, Continuous Fuzzing, WebGPU Production Tooling & Shared Daemon

Scaffolded from live post-`v13.0` measurements (banner pill regenerated to `v14.0-dev` via `scripts/generate_banner.lust`):

- **Measured `v13.0` progress (`11/20` items shipped)**: WebGL2 downlevel limits + `max_texture_dimension_2d` clamp + `GlFenceBehavior::AutoFinish` + sRGB parity helper; diagnosable `browser_smoke_test.sh` + `--disable-unsafe-webgpu` WebGL2 pass; `aarch64` artifact check + PR `> 10%` bench warnings; `lust build --web --prod` (omit `.lustmap.json`, precompress `.wasm` to `.br`/`.gz`, stale-artifact cleanup); `lust serve` `.webmanifest` + `Accept-Encoding` negotiation (`*`, `;q=0`, `Vary: Accept-Encoding`, symlink guard); multiline TOML `[web]` arrays (basic + literal strings); widened `js` extern ABI (`bool`/`char`/`str`/string/scalar `vec`) + `c` `bool`; `std/math.lust` `fract`/`clamp01` (+`f32`); `LST1001` innermost-unclosed hint + `E0499` multi-`mutref` hint; `fuzz/` libFuzzer targets (caught and fixed 2 lexer UTF-8 continuation-byte panics); `inspect webgpu_game --max-bytes` `71 ms -> 42 ms` (CLI + MCP parity); typed `FsError`/`ConcurrencyError`/`ArgError` (`32` inline `deftest`s across `14` tracked `std/*.lust` modules); default-param & unambiguous multi-arity `inline-function` / `change-signature` + `resolve_defn_form_span`.
- **Architecture baseline (`69,056` LOC in `src/*.rs`)**: two files remain above `2,500` LOC (`src/check_builtins.rs` `2,648`, `src/check_exprs.rs` `2,562`; next largest `src/inspect.rs` `2,434`, `src/lsp_server.rs` `2,351`, `src/ownership.rs` `2,196`, `src/patch_refactors.rs` `2,193`, `src/check_sigs.rs` `2,091`).
- **Known `v13.0` technical debt**: `src/check_sigs.rs:657` still stores `clause_expr.span` on multi-arity `FunctionSig`s (so `inspect` reports clause 0's span); `std/concurrency.lust` leaves `thread-join`/`sleep-ms`/`thread-finished?` unguarded outside `(cfg native ...)` so `--target wasm32-unknown-unknown` fails with `LST6028`; `fuzz/` targets run manually without scheduled CI; `bench/results.json` dates to `v12.0` (`57ee5f2`: ratios `1.004x–1.119x`, `lust check` `31.5 / 51.2 / 141.1 ms`); `README.md`/`SPEC.md`/`src/guide.rs` still need syncing for shipped `v13.0` features.
- **Unfinished `v13.0` carry-overs**: `write-buffer-slice` + native headless PNG dump, `cond`/`let*`/`lerp` discoverability in `src/guide.rs`, sub-`2.5k` splits of `check_builtins.rs`/`check_exprs.rs`, `IncrementalDb`/`--separate` edge cases + `bench/results.json` refresh, MCP<->LSP daemon, Open VSX/Homebrew/Scoop packaging, static `lust doc` site, and second pure-Lust dogfood app.

### P0 — Compiler Hygiene, Multi-Arity Spans, Wasm32 Stdlib Parity & Continuous Fuzzing

- [x] Store the enclosing `defn` span separately from `clause_span` on multi-arity `FunctionSig`s (`defn_span` on `FunctionSig`/`CheckedFunction` -> `src/inspect.rs` and `src/db.rs`) so `inspect`, `contentHash`, `hover`, `documentSymbol`, `delete-definition`, and `replace-definition` cover the full multi-arity form.
- [x] Gate native-only threading functions in `std/concurrency.lust` (`thread-join`, `sleep-ms`, `thread-finished?`, and callers/tests) under `(cfg native ...)` so `lust check std/concurrency.lust --target wasm32-unknown-unknown` passes cleanly.
- [x] Add a scheduled/manual `.github/workflows/fuzz.yml` running bounded `cargo-fuzz` passes (e.g. 60 s per target on `lexer`, `parser`, `formatter`, `schema_max_bytes`) and uploading reproducer artifacts on failure.
- [x] Split `src/check_builtins.rs` (`2,648` -> `2,131` LOC via `src/check_builtins_ops.rs`) and `src/check_exprs.rs` (`2,562` -> `2,007` LOC via `src/check_exprs_forms.rs`) below `2,500` LOC via pure `#[path]` submodules (zero `include!`). (`src/inspect.rs` `2,434` -> `2,028` LOC via `src/inspect_budget.rs`, `src/patch_refactors.rs` `2,676` -> `2,198` LOC via `src/patch_multi_arity.rs`.)
- [x] Keep `verify` license-sync and `std/` checks in lockstep with `host/lust-http/` (`host/lust-http/LICENSE` checked, native clippy enabled, `std/http.lust` format-checked).

- **Deferred from `v14.0`**: optional `--tls-cert`/`--tls-key` flags in `lust serve` (TLS dependency decision pending), publishing `editors/vscode/` (`lust-lang`) to Open VSX / VS Code Marketplace (publisher tokens pending), generic multi-arity `defn` grammar extension, and wiring `lust lsp` to `LUST_DAEMON_ADDR` (currently `lust mcp` uses it).

### P1 — Game-Dev & Web Production Tooling

- [x] Ship partial `write-buffer-slice` (`start-elem`/`count` + `dst-offset`) and native headless RGBA8-to-PNG dump helpers (`encode_png_rgba8` / `readback-save-png` zero-dependency RFC 2083 PNG encoder) in `host/lust-wgpu` and `std/wgpu.lust`.
- [x] Ship web production bundle/serve hardening: companion text-asset precompression, encoding-specific `ETag`/`304 Not Modified`, and `[web].max_wasm_bytes`/`max_wasm_br_bytes` + `lust build --web --verify-budgets`. (Optional LAN TLS flags deferred above.)
- [x] Add typed-array zero-copy views (`(ref (vec T))` / `(mutref (vec T))` scalar parameters lowered to `&[T]` / `&mut [T]` on `js` `defextern`/`defexport` boundaries for `wasm-bindgen`, verified with `LST2050` guards).
- [x] Expand diagnostics and guide discoverability: targeted `E0502` read-before-mutate hint (`src/backend.rs`), `LST1002` opener line/column hint (`src/parser.rs`), and `cond`/`let*`/`lerp`/`fract`/`clamp01` + runnable cookbook snippets + v13/v14 updates in `src/guide.rs`.

### P2 — Incremental Build Scale, Shared Agent Daemon & Richer Refactors

- [x] Prototype and benchmark a shared local MCP<->LSP warm workspace daemon (`src/daemon.rs`, `lust daemon --port|--unix`, loopback/0600-Unix-only, SHA-256 tree fingerprint cache, `LUST_DAEMON_ADDR` wired into `lust mcp` with transparent fallback; plus `codeAction/resolve` in `src/lsp_server.rs` and per-file streaming `notifications/progress` for parallel/serial `lust test` via `LUST_TEST_PROGRESS=1`).
- [x] Expand `lust build --separate` / `IncrementalDb` caching across re-exports, cyclic modules (Tarjan SCC detection), trait/inherent-impl digests, transitive reverse-dependency invalidation, and runtime-feature `.rlib` hit reuse; add `lust cache stats --json` + `hitRate`/`totalHitRate`/`cyclicModules` and `lustCheckP50Ms`/`lustCheckP95Ms` compile-latency tracking in `scripts/bench.lust` + `bench/results.json`.
- [x] Extend refactors (`change-signature` optional `"arity": N` with collision guards, default-param normalization, `extract-constant`, and `convert-to-typed-error` patch ops). Generic multi-arity `defn` itself is not part of Lust's grammar yet (`try_parse_multi_arity_defn` parses non-generic clauses only).
- [x] Add `std/http.lust` + `host/lust-http` loopback integration test (`loopback_server_and_client_roundtrip`, run in `./verify`), audit `std/json.lust` (`JsonError`) and `std/csv.lust` (`CsvError`), and add `std/path.lust` (`PathError` + `validate-relative-path` + `deftest path-typed-errors`).

### P3 — Ecosystem Packaging, Static Docs Site & Dogfooding

- [x] Ship Homebrew and Scoop release templates (`packaging/homebrew/lust.rb`, `packaging/scoop/lust.json`) automatically rendered and validated in `release.yml`. (Open VSX / VS Code Marketplace publishing deferred above.)
- [x] Build a static docs/cookbook site generator powered by `lust doc` (`scripts/build_docs_site.lust`, emitting linked HTML + cookbook from `lust doc --json` and `lust guide --section examples --json`, link-verified and tested in `./verify`).
- [x] Ship a second substantial multi-module pure-Lust dogfood app (`examples/repo_index/`, exercising `std/fs`, `std/io`, `std/json`, `std/csv`, `std/args`, `std/path`, `std/time`, and typed error enums; human/JSON/CSV modes, tested in `./verify`).
- [x] Sync `README.md`, `SPEC.md`, `CHANGELOG.md`, `docs/getting-started.md`, `bench/results.json`, `src/guide.rs`, and `assets/banner.svg`, and run full `./verify` (incl. WebGPU + WebGL2 browser smoke).

## `v15.0` — Release Resilience, Ergonomic Macros, Shared Daemon Wiring & Ecosystem Distribution

### P0 — Release Resilience, Fuzz Indexing, Ergonomics & Temp-Dir Safety

- [x] Decouple `.github/workflows/release.yml` `publish` from `macos-latest` queue cancellations (`continue-on-error: ${{ matrix.os == 'macos-latest' }}`, skip `dist/lust.rb` with a warning when macOS tarballs are absent while always publishing Linux x64/arm64, Windows zip, `.vsix`, and `dist/lust.json`) so `v14.0` releases publish reliably.
- [x] Verify `.github/workflows/fuzz.yml` indexes and passes across all 4 targets on `master` (run `52376695396`: `lexer`, `parser`, `formatter`, and `schema_max_bytes` all **success**).
- [x] Add `if-let` / `when-let` prelude macros (`src/expand.rs`) and support owned `string` / `(ref string)` scrutinees in `case` (`src/check_forms.rs`) to eliminate nested `let`/`cond` pyramids in real CLIs and scripts.
- [x] Make `./verify` automatically fall back `TMPDIR` to `target/tmp-verify` when `/tmp` has `< 3 GiB` free (cleaned up on exit).

### P1 — Real Shared Daemon, True Lazy LSP & Large-Scale Incremental Bench

- [x] Wire CLI `lust check`/`inspect` and LSP `lust.explainDiagnostic` into `LUST_DAEMON_ADDR` with automatic `$XDG_RUNTIME_DIR/lust.sock` discovery, concurrent client threads, and a `(mtime_ns, size)` fast path before SHA-256 re-hashing.
- [x] Make `textDocument/codeAction` emit lightweight stub actions and construct `WorkspaceEdit`s + `patchOps` lazily inside `codeAction/resolve` (supporting both diagnostic fixes and ownership hints).
- [x] Add a synthetic 50-module incremental benchmark (`./bench/run --incremental`) measuring `IncrementalDb` + `--separate` rebuilds: cold `1376.8 ms` (`0/49` hits), warm `121.0 ms` (`49/49` hits, `11.4x`), leaf edit `141.6 ms` (`48/49` hits, `98.0%`), trait-impl edit `146.4 ms` (`48/49` hits, `98.0%`).
- [x] Add `lust run --map-trace` emitting `<stem>.lustmap.json` and remapping Rust panic/stack frames on stderr back to `.lust:LINE:COL` (both human and `--json` modes).

### P2 — Language Depth & Networking/Web Maturity

- [x] Support generic multi-arity `defn` (`(defn f (T) (((x T)) ...) (((x T) (y T)) ...))`) in `src/check_sigs.rs` (`parse_function_type_params`, `qualify_type_params`, shared `lifetimes`/`type_params` across clauses).
- [x] Extend `convert-to-typed-error` (`src/patch_typed_error.rs`) to automatically rewrite bare caller `(Err <binding>)` match arms into `(Err (<Variant> <binding>))` across the project in the same atomic transaction.
- [x] Add flat `#[repr(C)]` struct marshaling on `js` `defextern`/`defexport` (emitting `#[wasm_bindgen]` on concrete scalar/`bool` `#[repr(C)]` structs used across JS boundaries, rejecting non-`repr(C)`/non-scalar structs with `LST2050`, verified live against `wasm-bindgen 0.2.105`).
- [x] Add `examples/http_demo/` exercising `std/http.lust` + `host/lust-http` end-to-end (verified live and checked in `./verify`), plus optional `--tls-cert`/`--tls-key` flags in `lust serve` behind Cargo feature `serve-tls` (`rustls` + `rustls-pki-types`, default off).

### P3 — Real Ecosystem Distribution & Adoption

- [x] Tag and publish `v15.0` retroactively (finalization side-commit `dcc0501` parented on the v15.0 closeout; full binary matrix + `.vsix` + rendered manifests on the GitHub Release).

- **Deferred from `v15.0`**: publishing `editors/vscode/` (`lust-lang`) to Open VSX / VS Code Marketplace (publisher accounts and `OVSX_PAT`/`VSCE_PAT` tokens pending), and configuring `PACKAGING_TAP_TOKEN` with verified `brew install alephnot/tap/lust` / `scoop install lust` installs (`alephnot/homebrew-tap` and `alephnot/scoop-bucket` scaffolded).
- [x] Add `.github/workflows/pages.yml` building and deploying the static HTML docs/cookbook site (`scripts/build_docs_site.lust`) to GitHub Pages on release tags and manual dispatch (live at `https://alephnot.github.io/lust/`).

## `v16.0` — Full Daemon LSP, Cross-Target HTTP, Macro/Trait Depth & Ecosystem Launch

Scaffolded from live post-`v15.0` measurements:

- **Measured `v15.0` progress (`13/15` items shipped)**: `4/4` P0 (`release.yml` macOS resilience, `fuzz.yml` `4/4` green on run `52376695396`, hygienic `if-let`/`when-let`, owned `string`/`(ref string)` `case`, `./verify` `TMPDIR` fallback), `4/4` P1 (CLI/LSP daemon discovery + `(mtime_ns, size)` fast path + concurrent clients, lazy `codeAction/resolve`, 50-module incremental bench, `lust run --map-trace`), `4/4` P2 (generic multi-arity `defn`, `convert-to-typed-error` caller arm rewrites, flat `#[repr(C)]` JS struct marshaling verified live against `wasm-bindgen 0.2.105`, `examples/http_demo/` + optional `serve-tls` feature), and `1/3` P3 (`.github/workflows/pages.yml` deployed live at `https://alephnot.github.io/lust/`; `17` compile-checked cookbook recipes; Open VSX/Marketplace and tap/bucket publishing prepped in `release.yml` `publish-ecosystem`).
- **Architecture baseline (`72,214` LOC in `src/*.rs`)**: **0** files exceed `2,500` LOC (largest: `src/lsp_server.rs` `2,406`, `src/cli/mod.rs` `2,247`, `src/patch_refactors.rs` `2,198`, `src/ownership.rs` `2,196`, `src/check_sigs.rs` `2,132`, `src/check_builtins.rs` `2,131`).
- **Test baseline**: `147` lib + `11` bin + `324` e2e + `7` fuzz + `5` schema + `6` `lust-wgpu` + `1` `lust-http` + `33` inline `std/*.lust` `deftest`s across `15` `std/*.lust` modules (`7` multi-file example packages, `21` standalone `.lust` examples, `132` locked `LSTxxxx` codes).
- **Known `v15.0` technical debt**: `std/http.lust` leaves `lust_http_host::*` externs unguarded outside `(cfg native ...)` so `lust check std/http.lust --target wasm32-unknown-unknown` fails, and carries `0` inline `deftest`s; `serve-tls` has no live HTTPS loopback integration test and is not compiled in `.github/workflows/ci.yml`; `lust lsp` only queries `lust daemon` for `lust.explainDiagnostic` (not `didOpen`/`didChange`/pull diagnostics); flat `#[repr(C)]` JS structs and zero-copy typed-array views lack live headless-Chromium runtime round-trip checks; `bench/results.json` does not yet track `./bench/run --incremental`.

### P0 — Wasm32 HTTP Parity, Serve-TLS Verification & Modularization

- [x] Gate native-only externs in `std/http.lust` under `(cfg native ...)` so `lust check std/http.lust --target wasm32-unknown-unknown` passes cleanly (matching `std/concurrency.lust`), and add a typed `HttpError` enum plus inline `deftest`s (and `examples/http_demo` test coverage in `./verify`) for request/header helpers.
- [x] Add a live HTTPS loopback integration test for `lust serve --tls-cert`/`--tls-key` (`serve-tls` feature) and include `cargo test --features serve-tls` + MSRV `--features serve-tls` checks in `.github/workflows/ci.yml`.
- [x] Split `src/cli/mod.rs` (`2,247` -> `1,522` LOC) into focused `src/cli/` submodules (`registry.rs` `82`, `project.rs` `371`, `cache.rs` `294`) and `src/lsp_server.rs` (`2,406` -> `1,549` LOC) into pure `#[path]` submodules (`lsp_actions.rs` `389`, `lsp_nav.rs` `489`; zero `include!`). (Compiler-core modules `patch_refactors.rs` `2,198`–`check_exprs.rs` `2,007` remain under `2,200` LOC.)
- [x] Add an additive `incremental` section to `bench/results.json` from `./bench/run --incremental --write` and warn on `> 10%` warm/leaf-edit latency or hit-rate regressions in `.github/workflows/ci.yml`.

### P1 — Full Shared Daemon, Browser ABI Runtime Smoke & Expanded Fuzzing

- [x] Route `lust lsp` pull diagnostics (`textDocument/diagnostic` when clean on disk) through `lust daemon` (`LUST_DAEMON_ADDR` / `$XDG_RUNTIME_DIR/lust.sock`) alongside `lust.explainDiagnostic`, enrich daemon `check` diagnostics with `file`/`startByte`/`endByte`, and add daemon `doc`/`symbol`/`references` endpoints so editors and MCP agents share one warm graph.
- [x] Extend `scripts/browser_smoke_test.sh` (and `scripts/smoke_oracle.lust`) with a live headless-Chromium JS<->WASM round-trip verifying flat `#[repr(C)]` struct marshaling (`Vec2` import + `make_vec2`/`scale_vec2` export -> `{x: 7.5, y: 10}`) and zero-copy `(ref (vec u8))`/`(mutref (vec f32))` typed-array views (`Uint8Array` sum `60`, `Float32Array` scaled `[2, 4, 6]`) against `wasm-bindgen 0.2.105`.
- [x] Add `fuzz/` libFuzzer targets for `expand` (hygienic macros/provenance), `check` (typechecker panic freedom), and `patch` (multi-file UTF-8 byte-coordinate safety) alongside `lexer`/`parser`/`formatter`/`schema_max_bytes` in `.github/workflows/fuzz.yml`.
- [x] Add raw WebSocket upgrade/frame echo smoke coverage for `host/lust-http` (`raw_websocket_upgrade_and_frame_echo_roundtrip`) and a live loopback health probe (`lust run examples/http_demo`) in `./verify`.

### P2 — Language & Refactor Depth

- [x] Verify cross-module nested hygienic macros (`defmacro` / `defsyntax` import/export) emit full multi-frame `expansionStack` provenance (`m/inner` -> `m/outer`), pinned by end-to-end test.
- [x] Verify trait `impl`s targeting concrete and generic struct instantiations (`impl Label for (Box2 i64)` / `impl ((T Display)) Label for (Box2 T)`) and named structs with explicit lifetimes (`(defstruct (Wrap 'a) (val (ref 'a string)))`), pinned by end-to-end test.
- [x] Extend `convert-to-typed-error` (generic multi-arity `defn` + `if-let`/`when-let` + 2-arg `try` + self-recursive tail guard) and `extract-function` (forwarding referenced enclosing lifetimes and type parameters/bounds on generic single-/multi-arity `defn` forms) in one atomic transaction.
- [x] Add a drift check in `./verify` (`scripts/drift_check.sh`) validating `schemas/*.schema.json`, `fuzz/Cargo.toml` vs `fuzz.yml`, `guide.examples` (`>= 17` non-empty snippets), and documented counts (`std/`, `examples/`, host tests, `assets/badges/tests.svg`).

### P3 — Ecosystem Launch, Long-Form Docs & Release Hygiene

- [x] Create and scaffold `alephnot/homebrew-tap` and `alephnot/scoop-bucket` for `release.yml`'s `publish-ecosystem` job. (`PACKAGING_TAP_TOKEN` configuration and live install verification deferred below.)
- [x] Add a long-form `docs/cookbook.md` (multi-step HTTP server, WebGPU 3D/JS ABI setup, agent patch loop), render `docs/*.md` pages, and emit a client-side search index (`search-index.json` + live search box on `index.html`) in `scripts/build_docs_site.lust` while keeping `guide.examples` compact (`17` entries, `<= 20`).
- [x] Tag and publish `v15.0`/`v16.0` with synced `README.md`, `SPEC.md`, `CHANGELOG.md`, `assets/badges/`, and `assets/banner.svg` — GitHub Releases with the full binary matrix, `.vsix`, and rendered Homebrew/Scoop manifests attached (finalization side-commits `dcc0501`/`b25c37d`; fixed the `github-pages` environment to accept `v*` tag deployments, unblocking tag-triggered docs publishing for the first time). (Live external-channel publishing deferred below.)

- **Deferred from `v16.0`**: live Open VSX & VS Code Marketplace publishing (publisher accounts and `OVSX_PAT`/`VSCE_PAT` tokens pending; the secret-gated `publish-ecosystem` automation is in place), `PACKAGING_TAP_TOKEN` configuration with verified `brew`/`scoop` installs, and the hosted external registry strategy decision.

## `v18.0` — GPU-Driven Rendering, Game Platform Depth & Text (SCOPED, not started)

Scaffolded from live post-`v17.0` measurements and a full graphics-path gap analysis against `era-defender` (the 3.4k-line production consumer) and `examples/webgpu_3d`:

- **Measured architecture evidence**: every render/compute pass is its own `wgpu::CommandEncoder` and `queue.submit` (`host/lust-wgpu/src/frame.rs:672,789,896`); era-defender issues ~7 passes/frame, webgpu_3d ~8, so per-pass submission overhead is paid 7-8x per frame. GPU timestamp telemetry (shipped `bd8b308`) is wired and ready to measure the fix. `buffer_usage` never grants `BufferUsages::INDIRECT` (`lib.rs:733-743`), so the exposed `frame_draw_indirect` wrappers cannot pass wgpu validation — confirmed by inspection.
- **Duplication evidence**: fullscreen-triangle vertex shaders copy-pasted 3x across projects; two divergent bloom implementations (mip-pyramid vs separable ping-pong); manual sRGB encode in 3 shaders; ~700 lines of hand-managed render-target lifecycle in era-defender's `render.lust` alone; 397 lines of hand-rolled bitmap font atlas in `font.lust`; instance-grouping batching hand-built in two projects.
- **Platform gaps**: zero browser storage (era-defender hand-writes localStorage `defextern`s for mute persistence — games cannot save); input is absolute-position only (no wheel, no pointer delta, no gamepad edge-detection/deadzone); everything game-side is browser-only — native input/audio/run-loop are stubs.

### P0 — GPU-Driven Rendering Foundation

- [x] Fix the INDIRECT keystone: `BufferUsages::INDIRECT` granted universally in buffer creation, `compute_dispatch_indirect` added host+std — proven by real GPU-execution tests (indirect draw byte-identical to direct, indirect dispatch lands writes) through new pollster-backed host test infrastructure.
- [x] Batched frame encoding: passes/copies/resolves accumulate into a per-device batch encoder; submission only at flush points (present, readback, explicit `flush-device`, ordering-sensitive writes) — replacing 7-8 submissions/frame with 1. Measured 1.38x encode/submit throughput on the native oracle workload (0.22ms -> 0.16ms/frame over 7-pass frames, release mode); park-over-park protection proven against interleaved-pass command loss.
- [ ] Pipeline-state completeness: multiple render targets in one pass (MRT), depth-bias control (shadow acne tuning), stencil state, polygon mode, full blend/depth-compare matrices, pipeline caching — closing the hardcoded-default gaps in `pipeline.rs`.

### P1 — Game-Facing Rendering Infrastructure

- [ ] `std/postfx` module: fullscreen-pass helper (killing the 3 copy-pasted triangle shaders), resize-aware render-target lifecycle management (collapsing era-defender's ~700 hand-managed lines), and one canonical mip-chain bloom implementation both projects adopt.
- [ ] Text rendering: bitmap-font atlas generation + instanced glyph quads + measure/layout helpers as `std/text` (or host-backed), generalized from era-defender's hand-rolled `font.lust`/`hud.wgsl` — the hard prerequisite for real game UI.
- [ ] Draw-call batching helpers in std: emit→group→instance-draw pipeline generalized from the two hand-built copies, using the INDIRECT/batched-encoder foundation where profitable.

### P2 — Browser Game Platform Completeness

- [ ] Browser storage in `std/game`: localStorage-backed `save-string`/`load-string` (or JSON-typed) with wasm32 implementation and native filesystem fallback, replacing per-game hand-written externs — verified in the headless-Chromium smoke.
- [ ] Input completeness: wheel/scroll events, pointer-delta (mouse-look), gamepad pressed-edge detection + configurable deadzone helpers — the set era-defender currently hand-tracks in sim.lust.
- [ ] Telemetry unification: wire GPU timestamps into era-defender's pass structure, feed GPU timings into `frame-stats-json`, and document the browser-capability degradation path.

### P3 — Compiler Iteration & Texture/Binding Depth (carried + stretch)

- [ ] Daemon-warm builds: let `lust build` consult the daemon's warm check graph instead of re-parsing/re-checking every module per build (~220 ms frontend floor measured on era-defender scale), shrinking the dev-profile edit loop further.
- [ ] Texture/binding coverage: GPU mip generation, texture views, cubemaps/arrays, non-filterable/sampled-storage BGL kinds, bind-group dynamic offsets, full sampler controls (anisotropy, per-axis address, LOD clamp) — unblocking skyboxes, terrain splatting, and large-material shaders.
- [ ] Carried secrets-side v17 items: marketplace publishing + homebrew/scoop verification once `OVSX_PAT`/`VSCE_PAT`/`PACKAGING_TAP_TOKEN` land.

## `v17.0` — Daemon Client Completion, Sub-2.5k Hygiene, Typed Bounds & Verification Depth

Scaffolded from live post-`v16.0` measurements:

- **Measured `v16.0` progress (`13/16` items shipped)**: `4/4` P0 (wasm32 `std/http.lust` parity + `HttpError` + inline deftests, serve-tls HTTPS loopback wired into CI, `cli/mod.rs`/`lsp_server.rs` submodule splits, `bench/results.json` incremental section + CI regression warnings), `4/4` P1 (daemon-routed LSP pull diagnostics + daemon `doc`/`symbol`/`references` endpoints, headless-Chromium flat-struct/typed-array ABI smoke, `7` fuzz targets, WebSocket echo + `http_demo` loopback probe), `4/4` P2 (cross-module macro `expansionStack` provenance, trait impl verification, generic multi-arity `convert-to-typed-error` + 2-arg `try` composition fix, generic `extract-function` forwarding, `scripts/drift_check.sh`), and `1/4` P3 (`docs/cookbook.md` + docs-site search index; remaining items blocked on external secrets/accounts). Post-roadmap hardening beyond the plan: `.agents/skills/lust/SKILL.md` moved in-repo with `scripts/snippet_check.lust` compile-verifying every skill fence + cookbook example as a `./verify` gate, guide `generics` example fix, and POSIX-`grep` CI portability repair.
- **Architecture baseline (`79,827` LOC in `src/**/*.rs`)**: **0** files exceed `2,500` LOC but headroom is thin — largest: `src/patch_refactors.rs` `2,304`, `src/ownership.rs` `2,196`, `src/check_sigs.rs` `2,132`, `src/check_builtins.rs` `2,131`, `src/codegen_exprs.rs` `2,068`, `src/check_patterns.rs` `2,065`; `host/lust-wgpu/src/lib.rs` `2,475` (+ `frame.rs` `1,232`) sits at the bar. E2e test files also exceed the norm: `e2e_5c.rs` `3,370`, `e2e_2_lang.rs` `2,752`, `e2e_4b.rs` `2,720`, `e2e_4c.rs` `2,614`.
- **Test baseline**: `148` lib + `326` e2e (`9` files) + `7` fuzz + `8` host + `35` inline `std/*.lust` `deftest`s across `15` modules (`7` multi-file example packages, `21` standalone `.lust` examples, `132` locked `LSTxxxx` codes). Thin spots: `std/wgpu.lust` `1` test over `796` LOC, `std/game.lust` `1`/`459`, `std/wgsl.lust` `1`/`42`.
- **Bench baseline**: runtime parity `0.91x`–`1.03x` vs handwritten Rust across `4` kernels, check latency `13.2 ms`/`10f` -> `29.9 ms`/`500f`, incremental warm `96.2 ms` at `100%` hit rate (50 modules). `bench/run --ide` telemetry (guide/inspect bytes+ms, warm LSP, pull-diagnostic `unchanged`, MCP batch) is print-only — never persisted or CI-gated.
- **Known `v16.0` technical debt**: daemon `doc`/`symbol`/`references` endpoints serve only daemon self-tests — no MCP/LSP/CLI client routes to them; LSP `didOpen`/`didChange` still compile locally (the daemon serves pull diagnostics + `lust.explainDiagnostic` only); `std/http.lust` is effectively native-only with no wasm32 HTTP client (the browser alternative is `std/game.lust` `fetch-bytes`); no fuzz coverage for codegen/backend emission, `manifest.rs` TOML parsing, daemon/LSP/MCP protocol framing, or source maps; `docs/*.md` long-form examples (tagged ```` ```lisp ```` for GitHub highlighting) are not compile-checked by any gate; trait bounds exist only on function type parameters — struct/enum generics defer conditional-impl rejection to rustc (SPEC-documented limitation).

### P0 — Sub-2.5k Architecture & Daemon Client Completion

- [x]] Split `src/patch_refactors.rs` (`2,304` LOC) and `host/lust-wgpu/src/lib.rs` (`2,475` LOC) below `2,200` LOC using pure `#[path]` submodules (zero `include!`), matching the v16.0 `cli`/`lsp_server` split pattern.
- [x] Route MCP `symbol`/`references`/`doc` (and the CLI query surfaces) through `lust daemon` when discovered, falling back in-process when unset or unreachable, so the v16.0 daemon endpoints serve real clients; cover the routing with cross-process integration tests.
- [x]] Persist `bench/run --ide` telemetry into `bench/results.json` (additive `ide` section) and warn on `> 10%` regressions in CI benchmark deltas, matching the runtime/incremental gates.
- [x]] Split e2e test files over `2,500` LOC (`e2e_5c.rs` `3,370`, `e2e_2_lang.rs` `2,752`, `e2e_4b.rs` `2,720`, `e2e_4c.rs` `2,614`) by theme, keeping `cargo test --test end_to_end` selection stable.

### P1 — Verification Depth & Fuzzing Expansion

- [x] Add libFuzzer targets for codegen/backend emission panic-freedom, `manifest.rs` TOML parsing, and MCP/LSP protocol framing, reaching `10` targets in `.github/workflows/fuzz.yml` (with `drift_check` re-gated).
- [x] Extend `scripts/snippet_check.lust` to compile-verify the long-form `docs/*.md` examples (```` ```lisp ```` fences), stitching multi-part tutorial fragments into compilable units or marking intentional fragments with an explicit opt-out convention.
- [x] Deepen thin inline `deftest` coverage in `std/wgpu.lust`, `std/game.lust`, and `std/wgsl.lust` (currently `1` test each) with pure-logic unit coverage that does not require a live GPU.
- [x] Route clean-on-disk LSP `didOpen`/`didChange` compilation through the daemon, completing the shared warm-graph vision; measure the warm-editor latency delta in the newly persisted `bench/run --ide` telemetry.

### P2 — Iteration Velocity, Language Depth & Cross-Target HTTP

- [x] Dev-profile fast-iteration builds: a `--dev`/`--release` profile distinction injected into the materialized cargo workspace and direct-rustc paths (opt-level, thin-LTO, codegen-units), ending the era-defender pattern of paying O3 + thin-LTO on every iteration. Measured motivation (era-defender body edit, release): ~1050 ms end-to-end of which ~600 ms is codegen/LTO/link; cargo-side opt-level scaling O0 `360 ms` / O1 `720 ms` / O3 `840 ms`. Investigation also proved cross-module rlib reuse across body edits impossible (rustc E0460 cryptographic crate identity), retiring the interface-split cache design.
- [x] Warn on duplicate literal match arms (currently silently redundant per SPEC) as a new registered diagnostic with a machine-applicable fix.
- [x] Design and implement a wasm32 HTTP client surface for `std/http.lust` backed by browser `fetch` (exact API parity where possible, documented divergence where not), verified live in headless Chromium against a loopback-served endpoint.
- [x] Support trait bounds on struct/enum type parameters with checker-enforced validation at instantiation and impl sites: syntax + emission + rustc enforcement (slice 1), then `LST3045` parametric frontend validation across signatures, fields, impl targets, and body annotations with correct implication directionality (slice 2). Concrete instantiation remains rustc's domain per the instantiation-authority philosophy, consistent with hash keys and ordering.

### P3 — Ecosystem & Release Completion (carried)

- [~] Complete live Open VSX & VS Code Marketplace publishing — **extension icon shipped** (256x256 heart-flame emblem wired byte-exact through vsix packaging); `release.yml` `publish-ecosystem` automation verified complete with graceful degradation. Remaining is purely secrets-side: `OVSX_PAT`/`VSCE_PAT` tokens + publisher accounts, then end-to-end verification on the next tagged release. Carried from v15.0/v16.0 P3.
- [ ] Add `PACKAGING_TAP_TOKEN` and verify `brew install alephnot/tap/lust` + `scoop install lust` against a tagged release (`alephnot/homebrew-tap`/`alephnot/scoop-bucket` created and scaffolded). Carried from v15.0/v16.0 P3.
- [x] Tag and publish `v15.0`/`v16.0` with synced `README.md`, `SPEC.md`, `CHANGELOG.md`, `assets/badges/`, and `assets/banner.svg` — published and install-verified end-to-end via `scripts/install.sh` (sha256-checked tarball, compile+run smoke). Carried from v15.0/v16.0 P3.
- [x] Decide the hosted external registry strategy: **documented permanent static/out-of-repo status in SPEC.md** — the layout is the API, trust never depends on the transport, consumption is mirror-then-resolve. HTTP hosting leg pinned end-to-end through `lust serve` self-hosting in the registry fetch e2e.

