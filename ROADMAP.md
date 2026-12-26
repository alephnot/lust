# Lust Roadmap

Grounded path from **`v0.1.0`** to a production-ready **`v1.0.0`**. All planned milestones through **`v1.0.0`** are implemented.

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
