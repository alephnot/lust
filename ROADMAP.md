# Lust Roadmap

Grounded path from **`v0.1.0`** to **`v1.0.0`** and **`v2.0`**. All `v0.2.x`–`v1.0.0` milestones, **all Scheme Nice-to-Haves**, and **all Tooling & Ecosystem** items are implemented; only the 7 long-horizon Language & Compiler Architecture items remain open.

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
