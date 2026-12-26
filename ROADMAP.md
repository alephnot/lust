# Lust Roadmap

Grounded path from **`v0.1.0`** through **`v1.0.0`**, **`v2.0`**, and **`v3.0`** (browser WebGPU games). `Cargo.toml` follows SemVer 2.0.0 (currently `1.0.0` for the frozen `v1.0` contract); section headings below track milestone series, and `scripts/generate_banner.py` automatically derives the `assets/banner.svg` pill (`v3.0-dev`) from `Cargo.toml` and these checklists. All `v0.2.x`–`v1.0.0` milestones, **all Scheme Nice-to-Haves**, **all Tooling & Ecosystem** items, and core **`v3.0` foundation items** (target/cfg, embedded assets, GPU layouts/arrays, math, re-exports, `lust new`, Cargo `[crates]`, `lust build --web`, `lust serve`, `std/math.lust`, `std/ecs.lust`) are implemented; remaining `v2.0` compiler architecture and live WebGPU/WASM items remain open.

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

- [ ] Separate/incremental compilation database with content-addressed definitions
- [ ] Ownership inference hints and automated borrow/lifetime tightening above the `rustc` safety floor
- [ ] Effect and capability annotations for agent-safe automation (e.g. pure / io / fs / net / thread markers)
- [ ] Trait system expansion: generic traits, generic `impl`s, supertraits, trait objects (`dyn Trait`), and default associated types
- [ ] Richer bidirectional generic and closure inference (reducing annotation ceremony at nested call sites)
- [ ] Published-package registry, lockfile (`lust.lock`), and Cargo crate build-graph integration (no manual `.rlib` paths)
- [ ] Native `async`/`await` or structured concurrency built cleanly on Rust futures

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
- [ ] Versioned library packages with semver resolution, git/registry/path sources, and reproducible `lust.lock` lockfiles
- [x] Module re-exports (`(pub use mod/item [alias])`), hierarchical namespaces, and library packaging templates (`lust new`, `lust new --lib`, `lust new --webgpu`)
- [x] Conditional compilation & target-gated modules (`cfg` / `cfg-if` with `target-arch`, `target-os`, `target-family`, `wasm`, `native`, `not`/`all`/`any`, skipping inactive `(mod ...)` files)
- [x] Compile-time asset embedding (`(include-str "path")`, `(include-bytes "path")`) with path-traversal safety and SHA-256 cache-key invalidation

### WASM Target & Browser Build Pipeline

- [x] First-class `--target <triple>` (e.g. `wasm32-unknown-unknown`) across `check`, `emit`, `build`, and `test` (with `[build].target`, target-keyed cache, and `LST6022` installed-target detection + `rustup target add` hint)
- [x] `lust build --web` pipeline emitting a self-contained browser bundle (`index.html`, `loader.js`, `.lustmap.json`, `.wasm`, plus automatic `wasm-bindgen`/`wasm-opt` passes when installed)
- [x] `lust serve` local dev server with `application/wasm` MIME types, COOP/COEP headers, strict path-traversal rejection, and live browser reload (`/__lust_reload` SSE)
- [ ] WASM-safe stdlib audit (explicit browser adapters for `time`/`mono-time-ms` via `performance.now()`, `println`/`eprintln` via `console.log`/`console.error`, `env-var`/`fs` honestly gated or backed by `fetch` / `localStorage`)
- [ ] Browser panic hook wiring WASM stack traces through `lust map-trace` back to `.lust` files and macro stacks

### Rust/WebGPU FFI & Data Layout

- [ ] Expanded `defextern`: opaque external handle types, methods & associated functions, generic extern functions, extern trait impls, and `extern "C"` / JS callback bridges (`wasm-bindgen` exports & imports)
- [x] Memory-layout attributes for GPU buffers: `(repr C)` / `(repr transparent)` structs/enums and opt-in `(derive Copy Pod Zeroable Default)` propagation with frontend validation (`LST2047`)
- [x] Fixed-size arrays (`(array T N)` -> `[T; N]`), `array-repeat`, `array-len`, `array-get`, `array-set!`, `array-to-vec`, `for` iteration, `size-of`, `align-of`, and safe `to-le-bytes`
- [ ] Async/await & browser futures (required by WebGPU's `request_adapter` / `request_device` and asset `fetch`, lowered cleanly to Rust futures + `wasm-bindgen-futures::spawn_local`)
- [ ] Safe callback lifetime/closure handles (`Arc`/arena/slab indices or `'static move` closures) for `requestAnimationFrame` and DOM/input event listeners

### Game Runtime, Math & WGSL Shader Story

- [x] `f32`/`f64` math stdlib (`sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `sqrt`, `pow`, `exp`, `log`, `floor`, `ceil`, `round`, `min`, `max`, `clamp`, `abs`, `lerp`, `to-radians`, `to-degrees`, `pi`, `tau`) plus zero-alloc `std/math.lust` (`Vec2`/`Vec3`/`Vec4`/`Mat4`/`Quat`)
- [ ] WebGPU graphics library (`lust/wgpu`): device/surface/swapchain init, render & compute pipelines, bind groups, textures/samplers, vertex/index/uniform/storage buffers, and WebGL2 fallback configuration
- [ ] Typed WGSL shader workflow: external `.wgsl` files validated at build time via `naga` (surfacing shader errors as structured `LST....` diagnostics with spans), plus an optional homoiconic Lisp-to-WGSL DSL macro library built on `defproc`/`defsyntax`
- [ ] Browser game loop & platform library (`lust/game`): `requestAnimationFrame` fixed-timestep simulation loop, keyboard/mouse/pointer/touch/gamepad input state, window resize & DPR scaling, Web Audio API sound/music playback, and async `fetch` texture/mesh/audio loading
- [x] Deterministic generational-handle ECS helper library (`std/ecs.lust`: `Entity`, `World`, `spawn!`, `is-alive`, `despawn!`, `alive-count`, explicit allocation, zero GC pauses)

### Verification & Reference Dogfood Game

- [ ] Headless WebGPU / software-adapter integration tests (CI shader validation via `naga` + `wasm32-unknown-unknown` build verification in `./verify` / GitHub Actions)
- [ ] Frame-time & allocation profiler hooks (browser `performance.mark` / structured JSON frame telemetry matching Lust's machine-first ethos)
- [ ] Real runnable `examples/webgpu_game/` browser demo written in `.lust` (fixed-timestep loop, input, textures/sprites or 3D mesh, custom WGSL shader, audio, built via `lust build --web` and played via `lust serve`)
