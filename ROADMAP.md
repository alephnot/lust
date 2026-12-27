# Lust Roadmap

Grounded path from **`v0.1.0`** through **`v1.0.0`**, **`v2.0`**, **`v3.0`** (browser WebGPU games), and **`v4.0`** (language completeness, modular architecture, and production 3D/ecosystem scale). `Cargo.toml` follows SemVer 2.0.0 (currently `1.0.0` for the frozen `v1.0` contract); section headings below track milestone series, and `scripts/generate_banner.py` automatically derives the `assets/banner.svg` pill from `Cargo.toml` and these checklists. All `v0.2.x`–`v1.0.0` milestones, **all Scheme Nice-to-Haves**, **all Tooling & Ecosystem** items, and the complete **`v3.0` Browser WebGPU Games / library / WASM platform** milestone are implemented and browser-verified; the remaining `v2.0` compiler-architecture items are carried forward and sequenced inside **`v4.0`** below.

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
- [x] Real-world multi-file dogfood CLI (`examples/logtool/`) with CI benchmark regression tracking (`bench/run.py --check` in GitHub Actions)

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
- [x] Opt-in numeric tower stdlib (`bigint`, `rational`, `complex`) with explicit constructors and conversions — demand-emitted pure-Rust runtimes, no implicit promotion or silent boxing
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

Triaged from the post-v3.0 language audit. Every item preserves Lust's core contract: explicit types and costs, zero hidden GC, Rust as the memory/ownership/codegen authority, and versioned machine-readable diagnostics. The 7 open `v2.0` Language & Compiler Architecture items above are sequenced into P1/P2 below.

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
