<p align="center">
  <img src="assets/banner.svg" alt="lust❤️‍🔥 — A Rust-native, agent-first Lisp" width="100%">
</p>

<h1 align="center">lust❤️‍🔥</h1>

<p align="center">
  A <strong>Rust-native, agent-first Lisp</strong> compiling homoiconic <code>.lust</code> source to readable native Rust and WebAssembly — zero hidden GC, explicit ownership costs, and a frozen JSON/MCP/LSP compiler protocol.
</p>

<p align="center">
  <a href="Cargo.toml"><img alt="Version" src="assets/badges/version.svg"></a>
  <a href="https://github.com/alephnot/lust/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/alephnot/lust/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="MSRV" src="assets/badges/msrv.svg">
  <img alt="Roadmap" src="assets/badges/roadmap.svg">
  <img alt="Backend" src="assets/badges/backend.svg">
  <img alt="Protocol" src="assets/badges/protocol.svg">
  <img alt="Tests" src="assets/badges/tests.svg">
</p>

---

lust❤️‍🔥 pairs a small, parentheses-only homoiconic surface with `rustc` as the authority on types, lifetimes, traits, borrowing, ABI, and optimization. Every major compiler command speaks a frozen `schemaVersion: 1` protocol (`132` locked `LSTxxxx` diagnostic codes) alongside stdio MCP (`2025-06-18`) and LSP servers.

```lisp
(defn fib ((n i64)) i64
  (effects pure)
  (if (< n 2)
    n
    (+ (fib (- n 1)) (fib (- n 2)))))

(defn main () unit
  (println (fmt "fib(20) = {}" (fib 20))))
```

## Quick start

```sh
cargo install --path . --locked
lust new hello_app
lust run hello_app
lust test hello_app --parallel
```

For browser WebGPU projects, `lust new my_game --webgpu` scaffolds a self-contained runnable package embedding `std/wgpu.lust`, `std/game.lust`, and both host crates. Prebuilt release binaries install via `scripts/install.sh`, and zero-dependency editor configs live under `editors/vscode/` and `editors/neovim/`.

## Capabilities

| Area | Highlights |
| --- | --- |
| **Language & types** | `defn` (multi-arity, optional/default/rest params, TCO), `defconst`, `deftype`, `defstruct`/`defenum` (struct variants, `(repr C)`, derives), tuples, fixed arrays, futures, `deftrait`/`impl` (generics, supertraits, default & associated types, `(dyn Trait)`, inherent `impl`, first-class `Trait/method` values), `Iterable` & persistent-collection `for`, explicit lifetimes (`'a`/`'static`/`'_`), bidirectional closure/variant inference, variadic comparisons, explicit `as` casts, no implicit numeric promotion |
| **Ownership & effects** | Explicit `ref`, `mutref`, `deref`, `clone`; `(rc T)`/`(rc-mut T)`, `(arc T)`/`(arc-mut T)`, `(thread T)`, native `thread-scope`, typed `mpsc`/`oneshot` channels (`std/concurrency.lust`), cross-target `async-select`/`async-timeout`; transitive `(effects ...)` inference & enforcement (`LST3044`) across traits/`dyn Trait`/`FnValue`; `ownershipHints` + `LST3502` redundant-clone fix |
| **Macros & built-in runtimes** | Hygienic `defmacro` & R7RS `defsyntax` (`syntax-rules` + `x:ident`/`x:expr`/`x:ty`, cross-module `pub` ref auto-qualification), sandboxed recursive `defproc`, `expansionStack` provenance; built-in demand-emitted numeric tower (`bigint`/`rational`/`complex`), `sexpr`/`quote`/`quasiquote`, persistent `(plist)`/`(pvec)`/`(pmap)`/`(pset)`, lazy `defgen` iterators, `dynamic-wind`/`unwind-protect`, `Condition`/`Restart` |
| **Browser, WASM & 3D** | `--target wasm32-unknown-unknown`, `cfg`/`cfg-if`, `include-str`/`include-bytes`, `naga`-validated `.wgsl` & `(wgsl "...")` (`LST6027`), `lust build --web` + `lust serve` (COOP/COEP + live-reload SSE), browser panic remapping, `LST6028` blocking-builtin guards; `std/math.lust` 3D math, `host/lust-wgpu` (explicit layouts, depth/stencil, MSAA resolve, viewports/scissors, mipmaps, indirect draws, query resolve, texture copy, `init_surface`), `host/lust-game` (rAF, input, Web Audio gain/pan, fullscreen, pointer lock, Clipboard, ResizeObserver, `InputRecorder`) |
| **Packages & cache** | `lust.toml` (`[package]`, `[build]`, `[workspace]`, `[dependencies]` path/registry/git, `[crates]` Cargo graph, `[extern]` rlib, `[web]`), deterministic `lust.lock` + `--locked`, `lust registry index|fetch` with offline cache fallback, `lust tree`/`outdated`/`audit`, content-addressed check/build/`.rlib` cache (`lust_prelude`, demand-emitted `lust_runtime`, acyclic sibling DAGs) + `lust build --separate`, `IncrementalDb` hit/miss stats, and `LUSTCACHE1` offline bundles |
| **Tooling & verification** | Comment-preserving `lust fmt` (`--range START:END`, dir/`--stdin`, atomic writes), `lust fix` (`--hint`, `--all-hints`), `lust check --errors-only`, `lust completions`, transactional multi-file `lust patch` (`rename` by `id`/`persistentId` incl. macros, `deftype`, `const`/`trait`/`impl-method` + shorthand pattern expansion, `convert-to-ref`, inferred/auto-`(mutref)` `extract-function`, `apply-hint`, AST-aware `change-signature`, multi-param generic `inline-function`), `lust repl` (history + `:effects`/`:hints`/`:expand`/`:type`/`:doc`), `lust test` (`deftest`, doc-tests, property tests, `--parallel`, `--snapshot`, `--bench`), `--source-map` + `lust map-trace`, zero-Python pure-Lust verification/banner/bench/compositor tools |

Deep specifications and guides:

- [`SPEC.md`](SPEC.md) — full language, ABI, package, MCP/LSP, and diagnostic contract
- [`docs/getting-started.md`](docs/getting-started.md) — install, first project, and daily commands
- [`docs/cookbook.md`](docs/cookbook.md) — long-form HTTP, WebGPU/JS ABI, and agent-loop walkthroughs
- [`docs/webgpu-3d.md`](docs/webgpu-3d.md) — 3D math, explicit layouts, depth/MSAA, and examples
- [`docs/agent-workflow.md`](docs/agent-workflow.md) — MCP, LSP, and `inspect -> patch -> fix -> verify` loop
- [`CHANGELOG.md`](CHANGELOG.md) & [`ROADMAP.md`](ROADMAP.md) — release notes and completed `v0.2.x`–`v16.0` history

## Agent & IDE protocol

1. `lust check FILE --json` — normalized frontend + `rustc` diagnostics (`LSTxxxx`, spans, expected/actual, fixes).
2. `lust inspect FILE --json` — resolved symbol/reference graph with `id`, `persistentId`, `contentHash`, `effects`, and `ownershipHints`.
3. `lust patch FILE --ops ops.json` — atomic multi-file byte/definition edits, graph-aware `rename` by `id`/`persistentId` (including macros, `deftype`, and shorthand pattern expansion), `convert-to-ref`, `extract-function`, `apply-hint`, `change-signature`, and `inline-function`, recompiled with `verificationOk` and `patchedSha256` chaining.
4. `lust fix FILE --dry-run --json` — mechanical and `behavior-preserving` (`LST3502`) repairs translated back into surface `.lust`; ownership backend suggestions stay `manual-review` by default.
5. `lust mcp` — **25** stdio JSON-RPC tools (`check`, `inspect`, `expand`, `emit`, `build`, `fix`, `run`, `patch`, `fmt`, `test`, `new`, `cache`, `registry`, `map-trace`, `guide`, `symbol`, `references`, `callers`, `callees`, `explain`, `tree`, `outdated`, `audit`, `doc`, `batch`) with Draft 2020-12 `outputSchema`, safety annotations, `resources/*`, `prompts/*`, `logging/setLevel`, `notifications/progress`, and `notifications/cancelled`.
6. `lust lsp` — zero-dependency Content-Length stdio server with per-revision compile, parsed-AST, and `LineIndex` caching (`textDocumentSync: 2`, LSP 3.17 pull diagnostics `textDocument/diagnostic` + `workspace/diagnostic` with `resultId`/`unchanged`, `$/cancelRequest`, `completion`, `signatureHelp`, `codeAction` with structured `data` incl. `redundant-lifetime`/`dead-defn`, `codeLens`/`inlayHint` + refresh notifications, `semanticTokens/full` + `range`, `workspace/symbol`, `hover`, `definition`, `typeDefinition`, `implementation`, `references`, `documentHighlight`, `linkedEditingRange`, `documentLink`, `foldingRange`, `selectionRange`, `callHierarchy`, `rename`, `executeCommand` incl. `lust.explainDiagnostic`/`lust.previewPatch`, `formatting`, `rangeFormatting`, `didChangeWatchedFiles`).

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

## CLI reference

| Command | Purpose |
| --- | --- |
| `lust check FILE\|DIR [--target T] [--member NAME] [--frontend-only] [--errors-only] [--max-bytes N] [--cursor N] [--json]` | type-check and `rustc`/`cargo` validate files, packages, or workspaces (no codegen; daemon-accelerated when running) |
| `lust expand FILE\|DIR [--json]` | inspect macro-expanded Lust |
| `lust emit FILE [-o OUT] [--target T] [--source-map MAP] [--lib] [--json]` | emit generated Rust |
| `lust build FILE [-o BIN] [--target T] [--member NAME] [--web] [--prod] [--verify-budgets] [--locked] [--separate] [--source-map MAP] [--release] [--lib] [--json]` | build native/wasm binaries (incl. `--separate` `.rlib` linking), `.rlib`s, Cargo graphs, workspaces, or production web bundles |
| `lust run FILE [--release] [--map-trace] [--json] [-- ARGS...]` | build and run, forwarding trailing args (`--map-trace` remaps panic/stack frames to `.lust:LINE:COL`) |
| `lust serve [DIR] [--port N] [--tls-cert CERT --tls-key KEY]` | loopback COOP/COEP dev server with live-reload SSE, `.br`/`.gz`, `ETag`/`304`, and optional TLS (`--features serve-tls`) |
| `lust new DIR [--lib\|--webgpu]` | scaffold binary, library, or runnable WebGPU package |
| `lust test [PATH] [--member NAME] [--filter S] [--seed N] [--no-doc] [--target T] [--parallel\|--jobs N] [--snapshot\|--update-snapshots] [--bench] [--bench-iters N] [--json]` | run tests, doc-tests, property tests, snapshots, and release timing |
| `lust repl [--load FILE] [--json]` | warm incremental REPL with persistent history & meta-commands |
| `lust fmt FILE\|DIR\|- [--check\|--write] [--stdin] [--range START:END] [--json]` | comment-preserving canonical formatting for files, directory trees, or stdin |
| `lust fix FILE [--dry-run] [--fix-id ID] [--hint ID [--function F]] [--all-hints] [--apply-reviewed] [--json]` | structured repair, one-shot/batch ownership hint application & re-verification |
| `lust inspect FILE [--summary\|--symbol Q\|--callers Q\|--callees Q\|--effects-only\|--hints-only] [--max-bytes N] [--cursor N] [--json]` | full or context-efficient sliced symbol/reference graph, effects, and ownership hints |
| `lust patch FILE [--ops FILE\|-] [--dry-run] [--require-clean] [--frontend-only] [--json]` | atomic span/definition edits plus `rename`, `convert-to-ref`, `extract-function`, `extract-constant`, `convert-to-typed-error`, `apply-hint`, `change-signature`, and `inline-function` |
| `lust map-trace --map MAP.json [--trace FILE] [--json]` | remap Rust panic/DWARF/PDB frames to `.lust` |
| `lust cache [status\|stats\|prune\|clear\|export\|import] [BUNDLE] [--dir D] [--max-entries N] [--json]` | cache, `.rlib`, `incrementalDb` hit-rate (`stats`), and `LUSTCACHE1` bundle management |
| `lust daemon [--port N \| --unix PATH] [--json]` | shared local warm workspace daemon (loopback TCP or `0o600` Unix socket; auto-discovered via `LUST_DAEMON_ADDR` or `$XDG_RUNTIME_DIR/lust.sock`) |
| `lust registry index\|fetch DIR_OR_URL [-o PATH] [--json]` | generate or fetch static `index.json` catalogs (offline fallback) |
| `lust tree\|outdated\|audit [PATH] [--json]` | workspace/package dependency inspection and lock/yank audit |
| `lust lsp` / `lust mcp` / `lust guide [--section S\|--lookup T] [--max-bytes N] [--cursor N]` | LSP server (lazy `codeAction/resolve`), 25-tool MCP server (incl. resources/prompts/batch), and sliceable language guide |
| `lust explain CODE [--json]` | explain registered `LSTxxxx` and common remapped `rustc` codes with Lust repair examples |
| `lust schema [CMD] [--write-dir DIR] [--json]` | emit Draft 2020-12 JSON Schemas for `check`, `inspect`, `patch`, `fix`, `test`, `explain`, and `guide` envelopes |
| `lust doc [PATH] [-o OUT] [--max-bytes N] [--cursor N] [--json]` | generate deterministic Markdown API docs (`scripts/build_docs_site.lust` emits a linked static HTML + cookbook site) |
| `lust watch [PATH] [--test] [--interval-ms N] [--once] [--json]` | polling check/test development loop |
| `lust completions bash\|zsh\|fish` | emit zero-dependency shell completion scripts |

## Performance

`bench/` (`./bench/run --check`, pure Lust at `scripts/bench.lust`, baseline `bench/results.json`) tracks release runtime parity against handwritten Rust and metadata-only `lust check` latency:

| Kernel | Checked-in baseline ratio (`bench/results.json`) |
| --- | --- |
| `closures` | 1.024× (6.03 ms / 5.89 ms) |
| `fib` | 1.030× (7.29 ms / 7.08 ms) |
| `strings` | 0.912× (1.29 ms / 1.41 ms) |
| `vec_sum` | 1.010× (7.96 ms / 7.88 ms) |

Compile latency vs bare `rustc --emit=metadata` on synthetic programs (`10` / `100` / `500` functions) measured `13.2 ms` / `15.8 ms` / `29.9 ms` best (`p50`: `13.4` / `17.1` / `31.3 ms`, `p95`: `14.6` / `17.5` / `31.5 ms`) vs `22.1 ms` / `30.0 ms` / `64.9 ms` bare `rustc` in `bench/results.json`. Repeat checks hit the content-addressed cache directly, so warm incremental runs can be faster than invoking bare `rustc` cold.

## Design trade-offs

- Inherits `rustc` toolchain requirements and cold compile times; `lust check` appends Lust-syntax help on 16 common ownership/borrow/lifetime/trait errors (`E0382`/`E0384`/`E0499`/`E0502`/`E0503`/`E0505`/`E0506`/`E0507`/`E0515`/`E0521`/`E0596`/`E0597`/`E0373`/`E0621`/`E0716`/`E0277`) and automatically notes macro-crossing backend errors with `lust expand` guidance.
- Built-in with zero flags or imports (demand-emitted, so unused types add zero generated Rust): numeric tower (`bigint`, `rational`, `complex` with explicit constructors and ops), persistent collections (`plist`/`pvec`/`pmap`/`pset`), `sexpr`, `defsyntax`, `defproc`, `defgen`, `dynamic-wind`/`unwind-protect`, and automatic self/mutual TCO on eligible functions (extern, async, and foreign-ABI export functions are excluded).
- Intentionally omitted: `call/cc` (Rust lacks first-class continuations) and implicit numeric promotion across `i64`/`bigint`/`rational`/`f64`/`complex` (use explicit `(bigint n)`, `(rational a b)`, `(complex re im)`, `big-add`/`rat-add`/`cx-add`, and `(as x T)`).
- Explicit annotations, explicit `as` casts, and explicit `clone` trade brevity for cost visibility; generic inference is 2-pass local bidirectional (no whole-program Hindley-Milner).
- `defproc` is intentionally sandboxed and step-capped (`10,000` steps, no compile-time I/O).
- Leaf modules, self-qualified modules (`crate::<self>::`), prelude/runtime-helper/demand-emitted-runtime modules (`lust_prelude` + `lust_runtime`), and acyclic sibling-module DAGs compile and cache into isolated `.rlib` artifacts via structured `codegen::EmitOptions` (for example, `examples/logtool` caches `lust_prelude`, `report`, and `stats`; multi-file `bigint`/`pmap` packages also cache `lust_runtime`). Pass `lust build --separate` to link the root binary directly against those cached `.rlib`s; single-crate emission remains the default fallback for cyclic or `[extern]` graphs (`[crates]` dependencies already compile separately through Cargo), and hosted central registry servers remain out-of-repo infrastructure.
- Reading via `at` requires `Copy` elements; non-`Copy` elements use `at-ref` (plus explicit `clone`) or `at-mut`.

## Repository layout

- `src/` — compiler library (`lexer`, `parser`, `expand` + `expand_proc`/`expand_syntax`, `check` + `check_analysis`/`check_captures`/`check_decls`/`check_traits`/`check_sigs`/`check_exprs`/`check_exprs_forms`/`check_forms`/`check_control`/`check_collections`/`check_patterns`/`check_builtins`/`check_builtins_ops`/`check_calls`, `codegen` + `codegen_runtime`/`codegen_types`/`codegen_gen`/`codegen_tco`/`codegen_exprs`/`codegen_forms`, `types`, `typed`, `effects`, `ownership`, `daemon`, `db`, `backend`, `format`, `inspect` + `inspect_budget`, `patch` + `patch_refactors`/`patch_multi_arity`/`patch_typed_error`, `manifest`, `packages`, `cargo_graph`, `web`, `shader`, `diagnostic`, `guide`, `fsutil`) + `src/cli/` (`cache`, `driver`, `fix`, `new`, `output`, `patch`, `project`, `registry`, `repl`, `serve`, `test`), `lsp_server.rs` + `lsp_actions.rs`/`lsp_extras.rs`/`lsp_nav.rs`, `mcp_server.rs` + `mcp_protocol.rs`, `main.rs`
- `std/` — `args.lust`, `collections.lust`, `concurrency.lust`, `csv.lust`, `ecs.lust`, `fs.lust`, `game.lust`, `http.lust`, `io.lust`, `json.lust`, `math.lust`, `path.lust`, `time.lust`, `wgpu.lust`, `wgsl.lust` (`15` modules, `41` inline `deftest`s across all `15` modules; `http.lust` pairs with `host/lust-http` and tests pure helpers via `lust test examples/http_demo`; `game`/`wgpu` run via `lust test examples/webgpu_3d`)
- `editors/` — `vscode/` (TextMate grammar + zero-dependency stdio LSP client) and `neovim/lust.lua`
- `host/` — `lust-wgpu` (headless, browser, WebGL2 downlevel, `write_buffer_slice`, `encode_png_rgba8`/`readback_save_png`, and `init_surface` desktop support), `lust-game`, and `lust-http`
- `packaging/` — `homebrew/lust.rb` and `scoop/lust.json` release templates (rendered and attached by `release.yml`, with secret-gated tap/Open VSX/Marketplace publishing)
- `examples/` — 21 standalone `.lust` programs + `logtool/`, `repo_index/`, `http_demo/`, `webgpu_game/`, `webgpu_compute/`, `webgpu_3d/`, `desktop_game/`
- `tests/` — `end_to_end.rs` + `end_to_end/` (`328` tests), `fuzz_and_mutation.rs` (`7` tests including a `500`-seed grammar fuzzer, Unicode `line_col` & LSP `didChange` fuzzing, `--separate`/`for`/`Iterable`/`EmitOptions` differential tests, deterministic `--bench` regression checks, cross-protocol CLI/MCP/LSP parity + `etag` + cancellation fuzzing, mutation tests, and patch/effect invariants), and `schema_conformance.rs` (`5` Draft 2020-12 schema, budget, MCP P1, streaming progress, and LSP P2 conformance tests)
- `fuzz/` — standalone `cargo-fuzz` libFuzzer crate (`lexer`, `parser`, `formatter`, `schema_max_bytes`, `expand`, `check`, `patch`, `codegen`, `manifest`, `protocol`), scheduled weekly in `.github/workflows/fuzz.yml`
- `schemas/` — checked-in Draft 2020-12 JSON Schemas (`check`, `inspect`, `patch`, `fix`, `test`, `explain`, `guide`), generated via `lust schema --write-dir schemas`
- `scripts/` — pure-Lust `verify_json.lust`, `doc_check.lust`, `build_docs_site.lust`, `generate_banner.lust`, `bench.lust`, `smoke_oracle.lust` (`scripts/lust.toml` imports `std/json.lust`, `std/io.lust`, `std/fs.lust`, `std/args.lust`, `std/time.lust`), plus `browser_smoke.mjs` / `browser_smoke_test.sh`, `package_vsix.sh`, `install.sh`, and `install.ps1` (zero Python dependency)
- `docs/`, `CHANGELOG.md`, `ROADMAP.md`, `SPEC.md`, `verify`, `bench/`

## Verification

```sh
cargo check
cargo test --lib
cargo test --test end_to_end
cargo test --test fuzz_and_mutation
cargo test --manifest-path host/lust-wgpu/Cargo.toml
cargo test --manifest-path host/lust-http/Cargo.toml
cargo clippy --all-targets -- -D warnings
./verify
./bench/run --check
```

Full `./verify` runs banner validation (`scripts/generate_banner.lust --check`), pure-Lust Markdown/asset link verification (`scripts/doc_check.lust`), license-copy sync (incl. `host/lust-http/LICENSE`), `cargo fmt --check`, native + `wasm32-unknown-unknown` clippy for main and `host/lust-wgpu`/`host/lust-game` (plus native clippy + test for `host/lust-http`), all tests (`149` lib + `12` bin + `328` e2e + `7` fuzz + `5` schema + `7` `lust-wgpu` + `2` `lust-http` + `41` inline `std/*.lust` `deftest`s + `examples/repo_index` + `examples/http_demo` + `doc_check` + `build_docs_site` + deterministic `--bench` check), live browser smoke including WebGL2 fallback and interactive `examples/webgpu_3d/` (8 cubes, orbit, audio pan, JSON export, shadow-mapped sun + HDR bloom) and compositor oracle (when `node`, Chromium/Chrome, and `wasm32-unknown-unknown` are installed), and check + `lust fmt --check` across all examples, `std/*.lust`, `scripts/*.lust`, `bench/kernels/*.lust`, and all 7 multi-file packages.

## Versioning & license

`Cargo.toml` follows [SemVer 2.0.0](https://semver.org/) (`1.0.0` frozen contract; `schemaVersion: 1`, `MCP_PROTOCOL_VERSION: "2025-06-18"`). Roadmap series (`v2.0`–`v14.0` shipped, `v15.0` release-prep, `v16.0` in progress) track backwards-compatible additive milestones, and `assets/banner.svg` is auto-generated from `Cargo.toml` + `ROADMAP.md`.

Licensed under the [MIT + NO CLAUDE License (MITNC-1.0)](LICENSE) — a custom source-available license (not OSI-approved open source) granting MIT-style permissions except to the Excluded Parties defined in `LICENSE`.
