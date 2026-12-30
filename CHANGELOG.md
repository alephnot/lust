# lust❤️‍🔥 Changelog

`lust` follows [Semantic Versioning 2.0.0](https://semver.org/) for `Cargo.toml`
(currently `1.0.0`, keeping the `v1.0.0` JSON/MCP/CLI contract frozen).
Roadmap milestone series (`v2.0`–`v16.0`) track backwards-compatible additive
capabilities.

## `v18.0` (in progress) — GPU-Driven Rendering, Game Platform Depth & Text

- **GPU-driven rendering foundation (P0)**:
  - Fixed the INDIRECT keystone: buffer creation now grants
    `BufferUsages::INDIRECT` universally (matching the copy-usage pattern),
    so the previously dead `frame_draw_indirect`/`frame_draw_indexed_indirect`
    bindings pass wgpu validation, and added `compute_dispatch_indirect` host
    + std bindings for GPU-driven compute. Proven with real GPU-execution
    tests (new pollster-backed host test infrastructure): indirect triangle
    draws produce byte-identical readback checksums to direct draws, and an
    indirect dispatch lands its writes in the output buffer.
  - Batched frame encoding: passes, copies, and query resolves now record
    into one command encoder per device instead of submitting individually.
    Submission happens only at flush points — surface present, readback,
    explicit `wgpu/flush-device`, or ahead of ordering-sensitive queue
    writes — so a multi-pass frame costs one queue submission instead of
    seven or eight. Measured on the native headless oracle workload
    (120 frames x 7 passes): 0.22ms -> 0.16ms per frame in release mode
    (1.38x encode/submit throughput; browser bridge overhead makes the
    wasm win larger). Interleaved passes can no longer lose encoded work:
    a park-over-park submits the older batch instead of overwriting it.

## `v17.0` (in progress) — Daemon Client Completion, Sub-2.5k Hygiene, Typed Bounds & Verification Depth

- **Sub-2.5k architecture & daemon client completion (P0)**:
  - Split `src/patch_refactors.rs` and `host/lust-wgpu/src/lib.rs` below the
    2.2k ceiling into pure `#[path]` submodules (zero `include!`), with a
    `scripts/drift_check.sh` vendoring gate keeping the `lust new --webgpu`
    embedded host sources in sync with `host/`.
  - Routed MCP `symbol`/`references`/`doc` and CLI `inspect --symbol`
    through `lust daemon` with deep response-shape parity (including a real
    fix: daemon `check`/`inspect` now emit `etag`, so agents can patch
    through daemon-routed sessions), verified by a cross-process e2e
    integration test against a live daemon socket.
  - Persisted `bench/run --ide` telemetry into `bench/results.json` with CI
    jq regression warnings (including output byte growth, since artifact
    size is agent-context cost).
  - Split the e2e suite by theme (`tests/end_to_end/e2e_*.rs`), all files
    under 2.5k LOC with exact test-count parity.
- **Verification depth & fuzzing expansion (P1)**:
  - Moved LSP/DAP-style frame parsing into the library as
    `src/protocol.rs`, capping attacker-controlled `Content-Length`
    allocations at 64 MiB — a latent memory-exhaustion hole surfaced while
    building the fuzz target. Added `fuzz/` targets for protocol framing,
    codegen, and manifest parsing (10 total); 1.2M+ runs across the new
    targets with zero crashes.
  - Extended `scripts/snippet_check.lust` to compile-verify `docs/*.md`
    fences with a ```` ```lisp-no-check ```` opt-out, guarded against
    scan-regression by a fence-count floor.
  - Deepened thin inline `deftest` coverage in `std/wgpu.lust`,
    `std/game.lust`, and `std/wgsl.lust` (35 -> 41 std deftests), the wgsl
    tests exercising compile-time naga validation directly.
  - Routed clean-on-disk LSP `publishDiagnostics` through the daemon
    (frontend-only, matching the pull-diagnostics path): measured ~31 ms
    vs ~70 ms warm steady-state and avoiding the multi-second cold rustc
    compile on first open; `lspPublishLocalMs`/`lspPublishDaemonMs`
    persisted in bench telemetry.
- **HDR bloom & shadow-mapped rendering in `host/lust-wgpu`/`std/wgpu.lust`
  (unplanned scope)**:
  - Generalized pipeline color targets: every `create-pipeline*` variant
    takes a color-format code (surface/`rgba8`/`rgba8-srgb`/`rgba16float`,
    or none for depth-only pipelines), added `create-render-target-rgba16float`,
    depth-only frame passes (`begin-depth-frame`), comparison samplers
    (`create-sampler-compare`), explicit sampler address modes
    (`Repeat`/`ClampToEdge`/`MirrorRepeat`), and bind-group-layout kinds
    6/7 for sampled depth textures (`texture_depth_2d`) and comparison
    samplers.
  - `examples/webgpu_3d` now renders a six-pass HDR pipeline: a depth-only
    shadow-map pass from an orthographic sun (hardware PCF through a
    comparison sampler with slope-scaled bias), the scene into an
    `rgba16float` target with genuinely overbright emissive albedo, a
    soft-knee bright-pass, two separable half-res gaussian blur iterations
    ping-ponging between bloom targets, and an ACES-tonemapped composite
    through the normal surface/offscreen frame path — so the same pipeline
    presents in the browser and stays checksum-verifiable natively.
    The scene pass renders at 4x MSAA resolved through
    `begin-target-frame-resolve`, with Blinn-Phong specular highlights hot
    enough to feed the bloom chain as genuine glint sources. Verified with a
    shadow-on/shadow-off checksum-difference oracle plus PNG readback
    inspection, and by the live Chromium smoke.
  - Iteration round: fixed a double-gamma correctness bug — the offscreen
    target is `Rgba8UnormSrgb`, so the hardware already encodes linear-to-sRGB
    on write while the composite shader applied `pow(1/2.2)` on top; the
    composite now takes a `surface-is-srgb`-driven uniform flag and skips the
    manual encode when the target encodes in hardware.
  - Implemented the GPU timestamp-query chain end to end (`TIMESTAMP_QUERY`
    device feature, in-pass `write-timestamp`, `resolve-query-set` with its
    own encoder, std bindings, native-oracle readback): the oracle now prints
    per-pass microsecond timings, which immediately indicted the separable
    blur chain at ~215 us of a ~400 us frame.
  - Replaced the ping-pong separable blur with a mip-chain bloom pyramid —
    bright-pass into the half-res chain root, two energy-preserving
    downsamples, two additive upsamples (in-shader addition against each
    level's own radiance rather than blend state) — measuring ~25-37%
    cheaper at demo resolution with better scaling as resolution grows.
  - Soft shadows: rotated 12-tap poisson-disk PCF (golden-angle spiral
    rotated per-pixel by interleaved gradient noise seeded in world space,
    avoiding camera-motion shimmer) replacing the rigid 3x3 grid, producing
    genuine penumbral falloff at the cost of a somewhat pricier scene pass.
  - Exposure and bloom-strength uniforms in a new `postfx` vec4 of the
    shared scene uniform block, so the composite is host-tunable without
    shader recompiles.

- **Trait bounds on struct/enum type parameters (first slice)**:
  - `defstruct`/`defenum` type parameters now accept `(Name Trait ...)`
    bounds with exactly the syntax and validation function type parameters
    use — shared parsing machinery, same `LST2027`/`LST2019` diagnostics for
    malformed entries. `(defstruct (SortedVec (T Ord)) (items (vec T)))`
    emits the bounds onto the Rust generics, so every instantiation is
    enforced by rustc: valid applications compile, violations reject with
    the offending use site's span, and impls targeting bounded generics
    re-declare the bounds in the impl header (`(impl ((T Ord)) Counted for
    (SortedVec T) ...)`) exactly as Rust requires — pinned end-to-end in
    all three directions.
  - Frontend instantiation validation (`LST3045`, completing the roadmap
    item): parametric type applications of bounded data types are checked
    against the declared bounds through the capability lattice in every
    position — function signatures, struct/enum fields, impl targets, and
    body annotations — with the implication ordering respected in both
    directions (`Ord` satisfies a `PartialOrd` requirement, not vice
    versa) and user traits validated by name through supertrait closure.
    The gate precludes rustc's noisy multi-error cascade with one precise
    diagnostic carrying the declaration fix. Concrete instantiation stays
    with rustc per the instantiation-authority philosophy. Two latent
    context bugs surfaced and fixed along the way: impl method checking
    clobbered the impl's own bounds context (and cleared it for
    subsequent methods), so capability validation inside multi-method
    impls of bounded generics was unsound.
- **Registry hosting strategy decided: static, out-of-repo, permanent**:
  - SPEC documents the registry contract as a static directory layout —
    `<root>/<name>/<semver-version>/` trees plus the `registry index`
    catalog — with the mirror-then-resolve consumption workflow and the
    structural rationale: trust never depends on the transport (content
    SHA-256 pinned in catalog and lockfile alike, tampering hard-fails),
    operations cost is zero, and dynamic server logic buys nothing the
    layout doesn't already provide.
  - The hosted leg is now pinned end-to-end: the registry fetch e2e hosts
    a tree through `lust serve` itself and verifies the HTTP catalog is
    byte-identical to the local one — the exact workflow SPEC documents.
- **VS Code extension icon & marketplace readiness**:
  - Added the extension icon (`editors/vscode/icon.png`, 256x256, derived
    from the banner's heart-flame emblem with the paren accents; the SVG
    source ships alongside) and wired it through the zero-dependency
    `package_vsix.sh` packager: the PNG rides the archive with the correct
    `image/png` content type and the `Icons.Default` manifest asset, all
    verified byte-exact against the built `.vsix`.
- **wasm32 HTTP client for `std/http.lust`**:
  - The `std/http.lust` client surface now exists on browser targets:
    `request`/`get`/`get-text`/`post-json`/`get-bytes` compile to the same
    shapes as native, diverging exactly in the `await` — browser `fetch`
    is a promise, so the wasm32 versions are `defasync`. The `resp-*`
    accessors are synchronous and identical on both targets, reading the
    shared response-handle table the host crate now maintains per-target.
  - `host/lust-http` is dual-target: the socket server and ureq client
    stay native-only while a `web-sys` fetch implementation backs wasm32,
    verified live in headless Chromium through `browser_smoke_test.sh` —
    same-origin GET returning exact status/body, 404 propagation, and
    response-header lookup — and the crate joined the wasm32 clippy gate
    in `./verify`. Browser-enforced divergences (automatic redirects,
    CORS-safelisted cross-origin headers, no server sockets) are
    documented in the module header.

- **Duplicate literal match-arm warning (`LST3503`)**:
  - Literal match arms whose literals are all claimed by earlier unguarded
    arms now emit warning `LST3503` with a machine-applicable
    `remove-duplicate-match-arm` fix (behavior-preserving, executable via
    `lust fix`) — upgrading what rustc previously reported only as a noisy
    generated-code `unreachable_patterns` backend warning into a precise
    source-spanned frontend diagnostic. Coverage spans plain literal arms,
    or-patterns made solely of literals (fully-covered arms only; partial
    overlaps stay silent), and `case` clauses on both scalar and string
    scrutinees. Guard interactions are exact: guarded arms never claim
    literals, but even a guarded arm is reported once earlier unguarded
    arms own all of its literals.

- **Dev-profile fast-iteration builds (`--dev`)**:
  - `lust build`/`lust run` gained `--dev` (mutually exclusive with
    `--release`), suppressing a manifest `release = true` pin so iterative
    development no longer pays optimized codegen on every edit. The
    effective profile drives everything consistently — `(cfg release)` /
    `(cfg debug)` conditional compilation, direct rustc emission
    (`opt-level 0` vs `-O`), and Cargo workspace invocations (dev profile
    vs the fat-LTO single-codegen-unit ship profile).
  - Motivation measured on the 3.4k-line `era-defender` WebGPU project:
    a warm body edit cost `884 ms` in the pinned release profile versus
    `319 ms` in the dev profile cargo-side (~2.8x), with the investigation
    also proving cross-module rlib reuse across body edits architecturally
    impossible (rustc's cryptographic crate identity, `E0460`) — retiring
    the interface-split cache design in favor of this profile distinction.

## `v16.0` — Full Daemon LSP, Cross-Target HTTP, Macro/Trait Depth & Ecosystem Launch

- **Wasm32 HTTP parity, serve-TLS verification, modularization & incremental bench (P0)**:
  - Gated native-only `lust_http_host::*` externs in `std/http.lust` under
    `(cfg native ...)` so `lust check std/http.lust --target wasm32-unknown-unknown`
    passes (matching `std/concurrency.lust`), adding a typed `HttpError` enum
    and inline `deftest`s for request/header helpers.
  - Added a live HTTPS loopback integration test for `lust serve
    --tls-cert`/`--tls-key` (`serve_tls_loopback_roundtrip`) and wired
    `cargo clippy/test --features serve-tls` into `.github/workflows/ci.yml`
    (plus MSRV `--features serve-tls` checks).
  - Split `src/cli/mod.rs` (`2,247` -> `1,522` LOC) into focused submodules
    (`registry.rs` `82`, `project.rs` `371`, `cache.rs` `294`) and
    `src/lsp_server.rs` (`2,406` -> `1,549` LOC) into pure `#[path]`
    submodules (`lsp_actions.rs` `389`, `lsp_nav.rs` `489`; zero `include!`).
  - Added an additive `incremental` section to `bench/results.json` (cold
    `1325.9 ms`, warm `96.2 ms` `100%` hit rate, leaf edit `133.7 ms`,
    trait-impl edit `121.5 ms`) with `> 10%` warm/leaf-edit latency and
    hit-rate regression warnings in CI benchmark delta tables.
- **Full shared daemon, browser ABI runtime smoke & expanded fuzzing (P1)**:
  - Routed `lust lsp` pull diagnostics (`textDocument/diagnostic` when clean
    on disk) through `lust daemon` alongside `lust.explainDiagnostic`,
    enriched daemon `check` diagnostics with `file`/`startByte`/`endByte`,
    and added daemon `doc`/`symbol`/`references` endpoints so editors and
    MCP agents share one warm graph.
  - Extended `scripts/browser_smoke_test.sh` with a live headless-Chromium
    JS<->WASM round-trip verifying flat `#[repr(C)]` struct marshaling
    (`Vec2` import + `make_vec2`/`scale_vec2` export -> `{x: 7.5, y: 10}`)
    and zero-copy typed-array views (`Uint8Array` sum `60`, `Float32Array`
    scaled `[2, 4, 6]`) against `wasm-bindgen 0.2.105`.
  - Added `fuzz/` libFuzzer targets for `expand` (hygienic macro
    provenance), `check` (typechecker panic freedom), and `patch` (multi-file
    UTF-8 byte-coordinate safety), reaching `7` targets in
    `.github/workflows/fuzz.yml`.
  - Added raw WebSocket upgrade/frame echo coverage for `host/lust-http`
    (`raw_websocket_upgrade_and_frame_echo_roundtrip`) and a live loopback
    health probe (`lust run examples/http_demo`) in `./verify`.
- **Language & refactor depth (P2)**:
  - Verified cross-module nested hygienic macros emit full multi-frame
    `expansionStack` provenance (`m/inner` -> `m/outer`), pinned end-to-end.
  - Verified trait `impl`s targeting concrete and generic struct
    instantiations and named structs with explicit lifetimes, pinned
    end-to-end.
  - Extended `convert-to-typed-error` to generic multi-arity `defn` with
    `if-let`/`when-let`/2-arg `try` rewriting and self-recursive tail-call
    guards, fixing 2-arg `try` composition to preserve the user mapper's
    pre-conversion string contract position-independently
    (`(try (map-error expr user-mapper) conv)`).
  - Extended `extract-function` to forward referenced enclosing explicit
    lifetimes and type parameters/bounds from generic single-/multi-arity
    `defn` forms in one atomic transaction, scanning only the extracted
    signature so body literals never false-match.
  - Added `scripts/drift_check.sh` to `./verify` validating
    `schemas/*.schema.json`, `fuzz/Cargo.toml` vs `fuzz.yml`,
    `guide.examples` (`>= 17`), and documented counts (`std/`, `examples/`,
    host tests, `assets/badges/tests.svg`); uses POSIX `grep` throughout so
    it runs on GitHub-hosted runners without `rg`.
- **Long-form docs, agent-skill verification & ecosystem launch (P3, in progress)**:
  - Added long-form `docs/cookbook.md` (multi-step HTTP server, WebGPU 3D/JS
    ABI setup, agent patch loop), rendered `docs/*.md` pages, and emitted a
    client-side search index (`search-index.json` + live search box) in
    `scripts/build_docs_site.lust`.
  - Moved the agent skill into the repo at `.agents/skills/lust/SKILL.md`
    with every ```` ```lust ```` fence rewritten as a complete verified
    program, and added `scripts/snippet_check.lust` — a pure-Lust `./verify`
    gate compile-checking every skill fence and guide cookbook example
    (browser-target snippets retried in a wasm-bindgen scaffold with
    `--frontend-only`, or counted as `wasmSkipped` without the target),
    requiring stdlib-table/MCP-tool-count sync with the live registry.
    Immediately caught the `generics` cookbook example redefining the
    prelude `Maybe` enum (fixed).
  - Pending: Open VSX / VS Code Marketplace publishing (`OVSX_PAT`/`VSCE_PAT`
    secrets), `alephnot/homebrew-tap` + `alephnot/scoop-bucket` creation and
    end-to-end `brew`/`scoop` install verification, and tagging `v15.0`.

## `v15.0` (release prep) — Release Resilience, Ergonomic Macros, Shared Daemon Wiring & Ecosystem Distribution

- **Release resilience, fuzzing, ergonomic macros & temp-dir safety (P0)**:
  - Decoupled `.github/workflows/release.yml` `publish` from `macos-latest`
    queue cancellations (`continue-on-error: ${{ matrix.os == 'macos-latest' }}`,
    skipping `dist/lust.rb` with a warning when macOS tarballs are absent while
    always publishing Linux x64/arm64, Windows zip, `.vsix`, and
    `dist/lust.json`).
  - Indexed and passed `.github/workflows/fuzz.yml` across all 4 libFuzzer
    targets (`lexer`, `parser`, `formatter`, `schema_max_bytes`; run
    `52376695396`).
  - Added hygienic `if-let` / `when-let` prelude macros (`src/expand.rs`) and
    owned `string` / `(ref string)` scrutinee support in `case`
    (`src/check_forms.rs`).
  - Made `./verify` fall back `TMPDIR` to `target/tmp-verify` when `/tmp` has
    `< 3 GiB` free (cleaned up on exit).
- **Shared daemon wiring, lazy LSP, incremental scale & trace remapping (P1)**:
  - Wired CLI `lust check`/`inspect` and LSP `lust.explainDiagnostic` into
    `LUST_DAEMON_ADDR` with automatic `$XDG_RUNTIME_DIR/lust.sock` discovery,
    concurrent client threads, and a `(mtime_ns, size)` fast path before
    SHA-256 re-hashing (`src/daemon.rs`).
  - Made `textDocument/codeAction` emit lightweight stub actions and construct
    `WorkspaceEdit`s + `patchOps` lazily inside `codeAction/resolve`.
  - Added synthetic 50-module incremental benchmark (`./bench/run --incremental`:
    cold `1376.8 ms` `0/49`, warm `121.0 ms` `49/49` `11.4x`, leaf edit
    `141.6 ms` `48/49`, trait-impl edit `146.4 ms` `48/49`).
  - Added `lust run --map-trace` emitting `<stem>.lustmap.json` and remapping
    Rust panic/stack frames on stderr to `.lust:LINE:COL`.
- **Generic multi-arity, typed-error rewrites, flat JS structs & optional TLS (P2)**:
  - Supported generic multi-arity `defn` (`(defn f (T) (((x T)) ...) (((x T) (y T)) ...))`)
    in `src/check_sigs.rs`.
  - Extended `convert-to-typed-error` (`src/patch_typed_error.rs`) to rewrite
    bare caller `(Err <binding>)` match arms into `(Err (<Variant> <binding>))`
    across the project atomically.
  - Added flat `#[repr(C)]` scalar/`bool` struct marshaling on `js`
    `defextern`/`defexport` (emitting `#[wasm_bindgen]` on JS-boundary structs,
    rejecting non-`repr(C)`/non-scalar structs with `LST2050`, verified live
    against `wasm-bindgen 0.2.105`).
  - Added `examples/http_demo/` (checked in `./verify`) and optional
    `--tls-cert`/`--tls-key` flags in `lust serve` behind Cargo feature
    `serve-tls` (`rustls` + `rustls-pki-types`, default off).
- **Docs site, cookbook & ecosystem release prep (P3)**:
  - Added and deployed `.github/workflows/pages.yml` publishing the static
    HTML docs & cookbook site (`scripts/build_docs_site.lust`) to
    `https://alephnot.github.io/lust/`.
  - Expanded `guide.examples` from `12` to `17` compile-checked cookbook
    recipes (`ifLetWhenLet`, `caseString`, `genericMultiArity`, `tryWithMapErr`,
    `jsZeroCopyView`).
  - Prepared Open VSX / VS Code Marketplace metadata in
    `editors/vscode/package.json` and isolated secret-gated `publish-ecosystem`
    steps in `.github/workflows/release.yml` (`OVSX_PAT`, `VSCE_PAT`,
    `PACKAGING_TAP_TOKEN`). Pending: external publisher tokens and creating
    `alephnot/homebrew-tap` + `alephnot/scoop-bucket`.

## `v14.0` — Wasm32 Hygiene, Continuous Fuzzing, Web/GPU Tooling, Warm Daemon & IncrementalDb

- **Wasm32 stdlib parity, fuzz CI, multi-arity spans & module splits (P0)**:
  - Stored enclosing `defn_span` separately from clause `span` on
    `FunctionSig`/`CheckedFunction` (`src/check.rs`, `src/typed.rs`,
    `src/check_sigs.rs`, `src/check_exprs.rs`, `src/inspect.rs`, `src/db.rs`)
    so multi-arity `inspect`/`contentHash`/LSP/patch/DB cover the full form.
  - Gated native-only threading helpers and thread assertions in
    `std/concurrency.lust` under `(cfg native ...)` so
    `lust check std/concurrency.lust --target wasm32-unknown-unknown` passes.
  - Added weekly scheduled and manual `.github/workflows/fuzz.yml` across
    `lexer`, `parser`, `formatter`, and `schema_max_bytes` (uploading crash
    artifacts on failure).
  - Extracted `src/inspect_budget.rs` (`src/inspect.rs` `2,434` → `2,028`
    LOC), `src/check_builtins_ops.rs` (`src/check_builtins.rs` `2,648` →
    `2,131` LOC), `src/check_exprs_forms.rs` (`src/check_exprs.rs` `2,562` →
    `2,007` LOC), `src/patch_multi_arity.rs` (`src/patch_refactors.rs`
    `2,676` → `2,198` LOC), and `src/patch_typed_error.rs` (`540` LOC).
  - Integrated `host/lust-http` (MITNC-1.0 `LICENSE` sync, native clippy, and
    `loopback_server_and_client_roundtrip` test in `./verify`) and canonically
    formatted `std/http.lust`.
- **Web/GPU production tooling, zero-copy JS views & diagnostics (P1)**:
  - Added `run-program-inherit`, `init-canvas-webgl`, `surface-is-srgb`,
    `__lust_apply1` (supporting `Fn`/`FnMut`/`FnOnce` callbacks in
    `with-lock`/`with-mut`/`with-ref` and exported in `lust_prelude`), and
    canonicalized struct/enum derive keys.
  - Added `write-buffer-slice` and zero-dependency RFC 2083
    `encode_png_rgba8` / native `readback-save-png` to `host/lust-wgpu` and
    `std/wgpu.lust`.
  - Added zero-copy scalar `(ref (vec T))` / `(mutref (vec T))` parameter
    views on `js` `defextern`/`defexport` boundaries lowered to `&[T]` /
    `&mut [T]` for `wasm-bindgen 0.2.105` (with `LST2050` guards).
  - Extended `lust build --web --prod` to precompress `index.html`,
    `loader.js`, and bindgen `{stem}.js` alongside `.wasm` and clean stale
    `.lustmap.json`/`.br`/`.gz` artifacts across dev/`--prod` switches; added
    `[web].max_wasm_bytes`/`max_wasm_br_bytes` and `--verify-budgets`
    (`LST6029`).
  - Added encoding-specific `ETag` + `If-None-Match` (`304 Not Modified`) and
    `Cache-Control: no-cache` in `lust serve`, plus `Vary: Accept-Encoding` on
    identity fallbacks and wildcard `*` negotiation.
  - Added targeted `E0502` read-before-mutate hints (`src/backend.rs`),
    `LST1002` opener line/column hints (`src/parser.rs`), and synced
    `src/guide.rs` (incl. `cond`/`let*`/`lerp`/`fract`/`clamp01`, 4 checked
    cookbook snippets, and the `25-tool` MCP count).
- **Warm daemon, IncrementalDb, LSP/MCP depth & refactors (P2)**:
  - Added `src/daemon.rs` (`lust daemon --port|--unix`, strict loopback TCP or
    owner-only `0o600` Unix socket, SHA-256 loaded-file fingerprint cache)
    wired into MCP `check`/`inspect`/`explain` via `LUST_DAEMON_ADDR` with
    transparent in-process fallback.
  - Added `codeAction/resolve` (`resolveProvider: true`) in
    `src/lsp_server.rs` and streaming per-file MCP `notifications/progress`
    for parallel/serial `lust test` via `LUST_TEST_PROGRESS=1`.
  - Completed `IncrementalDb` additive `deps`, `reexport_digest`,
    `impl_digest`, and `cyclic_modules` (Tarjan SCC cycle detection, full
    transitive reverse-dependency invalidation across re-exports and trait/
    inherent `impl`s, runtime-feature `.rlib` hit reuse, and
    `incrementalDb.cyclicModules` in `lust cache status|stats --json`).
  - Added `change-signature` optional `"arity": N` targeting with collision
    guards, `extract-constant`, and `convert-to-typed-error` (`"mapper"` or
    `"variant"`), and updated stale `LST8003` / MCP `patch` op lists.
  - Added `lust cache stats [--json]` with `incrementalDb.hitRate` /
    `totalHitRate`, and `PathError` + `validate-relative-path` in
    `std/path.lust` (`34` inline `deftest`s across `14` tracked pure/wgpu/game
    `std/*.lust` modules).
  - Refreshed `bench/results.json` and added compile-latency `p50`/`p95`
    tracking (`lustCheckP50Ms`/`lustCheckP95Ms`: 10/100/500 fn best
    `13.2/15.8/29.9 ms`, p50 `13.4/17.1/31.3 ms`, p95 `14.6/17.5/31.5 ms` vs
    `22.1/30.0/64.9 ms` bare `rustc`).
- **Packaging, static docs site & dogfooding (P3)**:
  - Added `packaging/homebrew/lust.rb` and `packaging/scoop/lust.json`
    templates automatically rendered and validated in `release.yml`.
  - Added pure-Lust `scripts/build_docs_site.lust` emitting a link-verified
    static HTML API docs and cookbook site (`verify`-tested).
  - Added multi-module pure-Lust `examples/repo_index/` CLI indexing files to
    human/JSON/CSV (`std/fs`, `std/io`, `std/json`, `std/csv`, `std/args`,
    `std/path`, `std/time`, typed errors; `verify`-tested).

## `v13.0` — WebGL2 Tablet Safety, Web Build/Serve, Fuzzing & Typed Errors

- **WebGL2 safety & CI (P0)**: `downlevel_webgl2_defaults()` on `Backend::Gl`,
  `max_texture_dimension_2d` clamp, `GlFenceBehavior::AutoFinish` on wasm,
  `surface_is_srgb` / `choose_surface_format`, diagnosable
  `browser_smoke_test.sh` + `--disable-unsafe-webgpu` WebGL2 pass, `aarch64`
  artifact checks in `release.yml`, `> 10%` benchmark warnings in `ci.yml`,
  and `assets/banner.svg` synced to `v13.0-dev`/`v14.0-dev`.
- **Web/serve, ABI, math & diagnostics (P1)**: `lust build --web --prod`
  (omits `.lustmap.json`, precompresses `.wasm`), `lust serve` `.webmanifest`
  MIME + `Accept-Encoding` negotiation, multiline TOML `[web]` arrays (basic +
  literal strings), widened `js`/`c` `defextern` ABI, `std/math.lust`
  `fract`/`clamp01` (+`f32`), `LST1001` innermost-unclosed hint, and `E0499`
  multi-`mutref` hint.
- **Fuzzing, `--max-bytes`, typed errors & refactors (P2)**: added standalone
  `fuzz/` libFuzzer crate (fixing 2 UTF-8 lexer panics), cut
  `inspect webgpu_game --max-bytes` from `71 ms` to `42 ms` (CLI + MCP parity
  via LUT `json_len`, delta accounting, stack-buffered `sha256_hex`, and
  `inspect::apply_inspection_budget`), added `FsError`, `ConcurrencyError`,
  and `ArgError`, and added default-param & unambiguous multi-arity support
  to `change-signature` / `inline-function`.

## `v12.0` — Agent Communication: MCP, JSON & LSP

- **Formal JSON Schemas, token budgets & enriched diagnostics (P0)**:
  - Added `src/schema.rs` and `lust schema [COMMAND] [--write-dir DIR] [--json]`
    emitting Draft 2020-12 JSON Schemas checked in under `schemas/`
    (`check`, `inspect`, `patch`, `fix`, `test`, `explain`, `guide`).
  - Added uniform `JsonBudget` (`--max-bytes N` / `--cursor N` on CLI,
    `maxBytes` / `cursor` in MCP) across `check`, `inspect`, `doc`, and `guide`
    emitting `truncated`, `omittedCount`, `nextCursor`, and `maxBytes`.
  - Enriched `Diagnostic` JSON additively with `relatedInformation`, `tags`
    (`unnecessary`/`deprecated`), `fix.cost` (`zero`/`allocation`/
    `behavior-change`), and `why` (`lust://diagnostics/<code>`).
- **MCP protocol depth (P1)**:
  - Added `src/mcp_protocol.rs` attaching Draft 2020-12 `outputSchema` and all
    4 annotations (`readOnlyHint`, `destructiveHint`, `idempotentHint`,
    `openWorldHint`) to all **25** tools (incl. new sequential `batch` tool
    with `stopOnError` and nested-`batch` guard).
  - Implemented `resources/list`, `resources/templates/list`, `resources/read`
    (`lust://guide/*`, `lust://diagnostics/*`, `lust://project/*`,
    `lust://file/*` with path-traversal rejection), `prompts/list`,
    `prompts/get` (`fix-diagnostic`, `refactor-safe`, `review-ownership`,
    `write-deftest`), `logging/setLevel`, `notifications/progress`, and
    `notifications/cancelled` (`-32800`).
- **LSP 3.17 pull diagnostics, cancel, rangeFormatting & agent actions (P2)**:
  - Split `src/lsp_extras.rs` (`438` LOC) from `src/lsp_server.rs` (`2,333` LOC,
    zero `include!`).
  - Added `textDocument/diagnostic` and `workspace/diagnostic` with
    content-hashed `resultId`/`unchanged` short-circuiting, `$/cancelRequest`
    (`-32800`), `textDocument/rangeFormatting`, capability-gated
    `workspace/codeLens/refresh` + `workspace/inlayHint/refresh`, LSP diagnostic
    `tags`/`codeDescription`/`relatedInformation`, structured `codeAction.data`,
    and `lust.explainDiagnostic` + `lust.previewPatch` commands (wired into
    `editors/vscode/` and `editors/neovim/lust.lua`).
- **Session bridge, telemetry & cross-protocol fuzzing (P3)**:
  - Added `sessionId` and `etag` (`patchedSha256`/`baseSha256` alias) bridging
    CLI, MCP, and LSP concurrency chains.
  - Extended `./bench/run --ide` with `--max-bytes 4096`, LSP pull-diagnostic
    `unchanged`, and MCP `tools/list` + `resources/read` + `batch` timings.
  - Added `tests/schema_conformance.rs` (`4` tests) and
    `v12_p3_cross_protocol_parity_etag_and_cancel_fuzz` in
    `tests/fuzz_and_mutation.rs`, regenerated `assets/banner.svg` to `v12.0`,
    and synced docs/badges/`src/guide.rs`.

## `v11.0` — Generic Stdlib, Deep AST Refactors, Interactive 3D Showcase & Ecosystem Distribution

- **Generic stdlib & 100% `std/*.lust` inline test coverage (P0)**:
  - Added generic `(T ...)` helpers (`filter`, `map`, `fold`, `partition`,
    `dedup`, `reverse`, `take`, `drop`, `count-if`, `all?`, `any?`) plus
    `prop-check` suites in `std/collections.lust`.
  - Added `std/csv.lust` (RFC-4180 parser/serializer with typed `CsvError` and
    round-trip property tests) and `std/fs.lust` (recursive `walk-files`,
    `glob-match?`, `find-by-ext`, `find-matching`).
  - Added `j-arr` and `j-obj` constructors to `std/json.lust` so callers stay
    behind module boundaries.
  - Added pure-logic inline `deftest`s to `std/game.lust` and `std/wgpu.lust`
    (`29` `deftest`s across all `14` `std/*.lust` modules, executed via
    `lust test examples/webgpu_3d` with zero GPU required).
- **Deep AST-driven refactors, tower literals & file hygiene (P1)**:
  - Extended `inline-function` (`src/patch_refactors.rs`) to bounded generics
    and explicit lifetimes using checked-AST substitution
    (`find_expr_type_by_span` + `strip_callee_lifetimes`), keeping `LST8007`
    guards for recursion, default/rest/multi-arity, `main`, and non-call refs.
  - Extended `change-signature` (`appendParams`, `removeParams`,
    `reorderParams`) to generic, lifetime, and optional/default-param functions
    via shared `parse_defn_header`.
  - Added type-directed literals for expected `bigint`, `rational`, and
    `complex` contexts (`src/check_exprs.rs`), preserving zero implicit
    promotion between variables.
  - Split `src/check_analysis.rs` (`2,806` LOC) into `1,806` + `1,001` LOC
    pure `#[path]` `src/check_captures.rs` (zero `include!`).
- **Interactive 3D showcase, dogfood CLI & differential fuzzing (P2)**:
  - Upgraded `examples/webgpu_3d/` to an instanced 7-cube scene with
    mouse-drag + keyboard orbit (`Arrow`/`WASD`, `KeyQ`/`KeyE` zoom, `KeyR`
    reset), `ResizeObserver` teardown/recreation, Web Audio panning trigger
    (`Space`), camera-state JSON clipboard export (`KeyC` via `std/json.lust`),
    pure-logic tests, and interactive key-tap assertions in
    `scripts/browser_smoke_test.sh`.
  - Added `scripts/doc_check.lust` (pure-Lust Markdown heading, fence, local
    link, and HTML `src=`/`href=` asset checker using `std/io`, `std/fs`,
    `std/json`, `std/args`, and `std/time`) wired into `./verify`.
  - Added `v11_p2_differential_for_iterable_emit_and_bench` in
    `tests/fuzz_and_mutation.rs` (50-seed `vec`/`pvec`/`plist`/`Iterable`/
    `defgen` `for` equivalence, `--separate` parity, `EmitOptions` matrix,
    and dual-run deterministic `lust test --bench --seed`), plus `--bench`
    verification in `./verify`.
- **Distribution, editor packaging & CI resilience (P3)**:
  - Added zero-dependency `scripts/package_vsix.sh` and wired `.vsix`
    packaging into `.github/workflows/release.yml` alongside 5 binary targets
    (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`,
    `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-pc-windows-msvc`).
  - Added `scripts/install.ps1` (Windows `.zip` + SHA-256 verification) and
    extended `scripts/install.sh` for all 4 Unix targets.
  - Added PR benchmark delta tables against `bench/results.json` and
    `timeout-minutes: 45` + `macos-latest` queue-retry guidance in
    `.github/workflows/ci.yml`.
  - Regenerated `assets/banner.svg` to `v11.0`, updated local README badges,
    and synced docs/`src/guide.rs`.

## `v10.0` — Cross-Platform CI Green, Structured `EmitOptions`, Ergonomics, Stdlib Depth & Editor Tooling

- **CI & cross-platform stack safety**:
  - Boxed large `clap` subcommand payload structs in `src/main.rs` and
    removed `#![allow(clippy::large_unopt_stack_frames)]` (fixes Linux
    stable `-D unknown-lints` and nightly clippy without lint overrides).
  - Broke `guide_json()` in `src/guide.rs` into small helper functions
    building `serde_json::Map`s incrementally (verified on a `512 KiB`
    stack thread for Windows debug safety).
  - Added `clippy` to macOS/Windows CI jobs, lavapipe software Vulkan
    on Linux CI, `E0373`/`E0597` parity in `closure_capture_lifetime_escape_suggests_move`,
    an `msrv` (`rustc 1.89`) job pinned via `Cargo.toml`, and
    `$GITHUB_STEP_SUMMARY` tables to the benchmark job in
    `.github/workflows/ci.yml`.
- **Structured separate compilation**:
  - Added `codegen::EmitOptions` (`export_pub`, `module_export_pub`,
    `emit_mod_decls`, `emit_prelude`, `emit_runtime`), deleting
    `strip_top_level_def_blocks`, the `pub(crate) -> pub` string rewrite,
    and `mod`-decl line stripping in `src/cli/driver.rs`, and skipping
    redundant root probe emission when `!library`.
- **Language ergonomics & macro hygiene**:
  - Enabled `(for ...)` iteration over persistent collections (`plist`,
    `pvec`, `pmap`, `pset`) and shared references to them.
  - Added cross-module `pub` reference auto-qualification for `defmacro`
    and `defsyntax` templates in `src/expand.rs` + `src/project.rs`.
- **Stdlib depth (`12` modules, `21` inline `deftest`s)**:
  - Added full RFC-8259 JSON serializer (`stringify`, `stringify-pretty`),
    `j-null`/`j-bool`/`j-num`/`j-str`, `keys`, control-char escaping, and
    property-test round-trips in `std/json.lust`.
  - Added `std/io.lust`, `std/time.lust`, and `std/collections.lust`
    (incl. `filter-i64`/`map-i64`/`fold-i64`/`partition-i64`/`unique-i64`),
    and expanded `deftest` suites across `args`, `concurrency`, `ecs`,
    `math`, and `path` (all `10` pure-Lust modules tested by `./verify`).
  - Added `as-obj` and `get-bool`/`get-f64`/`get-i64`/`get-str`/`get-arr`
    convenience accessors in `std/json.lust`.
- **First-class trait method values & multi-param generic inline**:
  - Enabled `Trait/method` (and bare trait method) in value positions
    when an expected `(fn ...)` type is present (`src/check_calls.rs`),
    lowering cleanly to a dispatch closure compatible with `effects`,
    `inspect`, and `dyn Trait`.
  - Extended `inline-function` in `src/patch_refactors.rs` to unbounded
    multi-type-parameter generic functions with conflict checking.
- **User-trait `Iterable` `for` protocol & typed stdlib errors**:
  - `for` now dispatches through a visible user-defined `Iterable` trait
    (`iter` method returning `(iter T)`, `(vec T)`, or any iterable
    collection, with associated-type normalization and explicit receiver
    matching).
  - Added typed `JsonError` + `parse-typed` / `json-error-message` in
    `std/json.lust` and `IoError` + `read-file-typed` / `read-lines-typed`
    / `io-error-message` in `std/io.lust`.
- **Onboarding & releases**:
  - Added zero-dependency VS Code extension (`editors/vscode/` with
    hover, definition, typeDefinition, implementation, references,
    rename, documentSymbol, documentHighlight, foldingRange, codeLens,
    codeAction, completion, formatting, and hint commands), Neovim
    LSP config (`editors/neovim/lust.lua`), Windows release target in
    `.github/workflows/release.yml`, and `scripts/install.sh`.

## `v9.0` — Lean Separate Compilation, MCP/LSP Completion, Stdlib Tests & Differential Fuzzing

- **Lean `--separate` & 24-tool MCP parity (P0)**:
  - Added `strip_top_level_def_blocks` in `src/cli/driver.rs`, removing
    duplicated inline prelude/runtime/helper bodies from
    `separate_root.rs` (`781 -> 32` lines on the `bigint`/`pmap` package),
    and generalized `try_build_separate_artifact` to `--lib` and `wasm32`.
  - Brought `lust mcp` to 24 tools with `errorsOnly` on `check`,
    `separate` on `build`, `hint`/`function`/`allHints` on `fix`, and
    the new `doc` tool (lockstep-synced with `src/guide.rs`).
- **Cached LSP `LineIndex`, range/link/command & generic inline (P1)**:
  - Cached `line_starts` inside `LspState::parsed_cache` via
    `LineIndex::from_cached`, and added `textDocument/semanticTokens/range`,
    `textDocument/documentLink`, and `workspace/executeCommand`
    (`lust.applyHint`, `lust.applyAllHints`).
  - Extended `inline-function` to simple single-type-parameter generic
    helpers (preserving `LST8007` guards for multi-param/bounded shapes).
- **Stdlib `deftest` suites & repo-wide sub-`2.8k` LOC (P2)**:
  - Added inline `deftest` suites to `std/math.lust`, `std/ecs.lust`,
    `std/wgsl.lust`, and `std/concurrency.lust`, testing all 7 pure-Lust
    `std/*.lust` modules in `./verify`.
  - Split `e2e_4_v2_v3.rs` and `e2e_5_v4_v7.rs` into `e2e_4a`/`4b`/`4c`
    and `e2e_5a`/`5b`/`5c` (no `.rs` file in the entire repository
    exceeds `2,798` LOC).
- **Differential fuzzing, orbit camera & warm-LSP telemetry (P3)**:
  - Added `v9_p3_differential_separate_and_lsp_unicode_fuzz`
    (`--separate` vs single-crate equivalence + 40-round Unicode LSP
    `didChange` fuzzing).
  - Upgraded `examples/webgpu_3d/` with `orbit-camera-view` math and
    `game/audio-set-voice-pan` dogfooding, and added warm-LSP timing to
    `./bench/run --ide`.

## `v8.0` — Separate-Compilation Linking, Deep IDE Polish & Stdlib Consolidation

- **Separate linking, `lust_runtime` `.rlib` & stdlib dedup (P0)**:
  - Added optional `lust build --separate` linking root binaries directly
    against cached `lust_prelude`, `lust_runtime`, and acyclic sibling
    `.rlib` artifacts (with single-crate fallback and `-L dependency=...`
    resolution).
  - Added `backend::compile_cached_runtime_rlib` bundling only requested
    demand-emitted runtime modules (`bigint`, `rational`, `complex`,
    `sexpr`, `plist`/`pvec`, `pmap`/`pset`).
  - Deduplicated `scripts/json.lust` into single-source-of-truth
    `std/json.lust` via `scripts/lust.toml`, with `deftest` coverage.
- **Cached-AST LSP & deep navigation (P1)**:
  - Added `LspState::parsed_cache` reused across `formatting`,
    `foldingRange`, and `selectionRange`.
  - Added `textDocument/typeDefinition`, `textDocument/implementation`,
    `textDocument/linkedEditingRange`, and `textDocument/codeLens`
    (inferred effects + caller counts), plus shared
    `Inspection::def_index`.
- **Smart refactoring, batch repair & stdlib breadth (P2)**:
  - Auto-promoted mutated outer captures in inferred `extract-function`
    to `(mutref T)` with `(deref ...)` body rewrites and `(mutref ...)`
    call arguments.
  - Added `lust fix FILE --all-hints [--dry-run] [--json]`, plus
    pure-Lust `std/path.lust` and `std/args.lust` with `deftest` suites.
- **Sub-2.8k `src/` hygiene, telemetry & 3D cleanup (P3)**:
  - Split `src/codegen_exprs.rs` (`3,866 -> 2,033` + `codegen_forms.rs`)
    and `src/check_forms.rs` (`3,414 -> 1,497` + `check_control.rs`);
    no non-test file in `src/` exceeds `2,800` LOC.
  - Added `./bench/run --ide` telemetry and `game/resize-unobserve`
    cleanup in `examples/webgpu_3d/src/main.lust`.

## `v7.0` — Modular Compiler Core, Cached IDE Velocity & Stdlib Depth

- **Exhaustive analysis & cached LSP (P0)**:
  - Removed all remaining `_ => {}` catch-alls over `TypedExprKind` and
    `BuiltinOp` in `src/effects.rs` and `src/ownership.rs`
    (`collect_redundant_clones`, `collect_unused_lets`).
  - Added `ownership::redundant_lifetime_edits` wired into
    `inspect --hints-only`, `patch apply-hint`, and LSP `codeAction`.
  - Added per-revision `Arc<CompileResult>` + `Arc<Inspection>` caching in
    `src/lsp_server.rs` (`compile_and_inspect`), invalidated on document
    events, `workspace/didChangeWatchedFiles`, and non-open disk mtimes.
- **Modular compiler core (P1, zero `include!`)**:
  - Split `src/check.rs` (`20,345` -> `1,717` LOC, 9 submodules),
    `src/codegen.rs` (`7,727` -> `1,503` LOC, 4 submodules, byte-identical
    emit across all 21 examples), `tests/end_to_end.rs` (`19,190` -> ~125
    LOC root + 5 `tests/end_to_end/e2e_*.rs` submodules), `src/patch.rs`
    (`3,222` -> `1,482`), `src/expand.rs` (`2,567` -> `1,515`), and
    `host/lust-wgpu/src/lib.rs` (`3,329` -> `2,195` + `frame.rs`).
- **Smart refactoring, CLI DX & shared prelude `.rlib` (P2)**:
  - `extract-function` now infers omitted `params` and `returnType` from
    the inspection graph and checked `TypedProgram`.
  - Added `lust fix FILE --hint <fixId> [--function <id>]`,
    `lust check --errors-only`, and zero-dep `lust completions bash|zsh|fish`.
  - Added `LUST_PRELUDE_RS`, `compile_cached_prelude_rlib`, and
    `compile_cached_rlib_with_externs` in `src/backend.rs`.
- **LSP navigation, `std/json.lust`, 3D & fuzzing (P3)**:
  - Added `documentHighlight`, `foldingRange`, `selectionRange`,
    `prepareCallHierarchy`/`incomingCalls`/`outgoingCalls`, and
    `workspace/didChangeWatchedFiles` to `lust lsp`.
  - Promoted `scripts/json.lust` to `std/json.lust`, wired
    `game/resize-observe` + `game/resize-take-changed?` into
    `examples/webgpu_3d/`, and expanded `tests/fuzz_and_mutation.rs` with
    effect soundness, inferred `extract-function`, and 200-trial Unicode
    `line_col` monotonicity fuzzing.

## `v6.0` — Agent-Native Scale, Precision Context & Zero-Friction Repair

- **Context efficiency & diagnostics (P0 complete)**:
  - Sliced/summary `lust inspect` (`--summary`, `--no-refs`, `--kind`,
    `--file-filter`, `--symbol`, `--callers`, `--callees`, `--effects-only`,
    `--hints-only`, `--max-items`), shrinking `examples/webgpu_game` from
    `2.26 MB` to `111 KB` (all modules) / `8.2 KB` (root file).
  - Fixed `expr_references_var` in `src/ownership.rs` to walk every
    `TypedExprKind` exhaustively (79 -> 0 false-positive `unused-let` hints on
    `examples/webgpu_game`).
  - `lust guide --section` / `--lookup` (`< 4 KB` slices) and
    `lust explain <code>` covering all `132` `LSTxxxx` codes + remapped
    `rustc` ownership/trait codes (`E0382`, `E0499`, `E0502`, `E0505`, `E0506`,
    `E0507`, `E0597`, `E0373`, `E0716`, `E0277`).
  - Reused `diagnostic::explain_code` in `src/backend.rs` to append Lust
    surface-syntax help even when `rustc` supplies its own help prose, and
    attached exact `TextEdit`s/`fixId`s to `redundant-clone`, `unused-let`,
    `mutref-param`, and `borrow-param` hints (wired into LSP `codeAction`
    `edit.changes`).
- **MCP parity & workspaces (P1 complete)**:
  - Expanded `lust mcp` to **23** tools (added `symbol`, `references`,
    `callers`, `callees`, `explain`, `tree`, `outdated`, `audit`, plus filter
    args on `inspect` and `section`/`lookup` on `guide`), lockstep-tested
    against `guide.mcp.tools`.
  - Added `[workspace]` execution (`--member`) to `lust check`, `lust build`,
    and `lust test` (auto-compiling `lib.lust` members as `.rlib`, also plumbed
    through MCP `check`/`build`/`test`), directory & `--stdin`/`-` modes to
    `lust fmt`, actionable `remove-dead-<name>` edits on `dead-defn` hints,
    and `persistentId` + `apply-hint` (with optional `"function"`
    disambiguation) to `lust patch`.
- **Caching, refactoring, fuzzing & DX (P2/P3)**:
  - Per-project `IncrementalDb` keying (`incremental-db-<hash>.json`) with
    cumulative `totalRlibHits`/`totalRlibMisses`, `LUSTCACHE1` `rlibs/` bundle
    parity, `change-signature` (`appendParams`, `removeParams`,
    `reorderParams`) and `inline-function` multi-file patch ops,
    `rename` for `defmacro`/`defsyntax`/`defproc` and `deftype` aliases,
    shorthand struct/variant-pattern rename expansion, extended
    `tests/fuzz_and_mutation.rs`, `lust doc`, `lust watch`, full canonical
    `.lust` format sweep enforced in `./verify`, and live Chromium smoke for
    `examples/webgpu_3d/`.
  - `host/lust-game` & `std/game.lust`: `StereoPannerNode` audio panning
    (`audio-set-voice-pan`), async `Clipboard` read/write
    (`clipboard-read-text`/`clipboard-write-text`), and persistent
    `ResizeObserver` (`resize-observe`/`resize-take-changed?`/
    `resize-last-width`/`resize-last-height`/`resize-unobserve`) using
    already-cached `web-sys = "0.3.82"` features.
  - Hardened `src/ownership.rs` (`mark_place_mutated`, exhaustive
    `scan_param_uses` including `mutref` `match` bindings, exhaustive
    `collect_called_functions`), eliminated redundant hashing/serialization
    in `inspection_json_in_filtered`, skipped full `inspect_program` inside
    `IncrementalDb::snapshot`, and removed duplicate LSP passes/scans.

## `v5.0` — Separate Compilation, IDE/Agent Excellence & Production 3D

- **Zero-Python dogfooded tooling**: replaced `scripts/generate_banner.py`,
  `bench/run.py`, and all inline Python checks in `verify` and
  `scripts/browser_smoke_test.sh` with pure-Lust tools (`scripts/json.lust`,
  `scripts/verify_json.lust`, `scripts/generate_banner.lust`,
  `scripts/bench.lust`, `scripts/smoke_oracle.lust` with RFC 1951
  DEFLATE/PNG decoding and compositor oracle). Added `read-bytes` and
  `mono-time-ns` builtins and fixed `parse_enum` variant canonicalization in
  imported modules plus `lust serve --port 0` bound-port printing.
- **P0**:
  - Per-module incremental `.rlib` caching via `IncrementalDb::preserve_rlibs`,
    `backend::compile_cached_rlib`, `rlibHits`/`rlibMisses` stats, and
    `<cache_dir>/rlibs/` pruning in `lust cache prune`/`clear`.
  - `host/lust-wgpu` 3D pipeline completeness: `pipeline_layout` handles,
    `create_pipeline_with_layout`, `create_compute_pipeline_with_layout`,
    `Depth24PlusStencil8` format `3`, MSAA `resolve_target` passes
    (`frame_begin_target_resolve`, `frame_begin_msaa`), `frame_set_viewport`,
    `frame_set_scissor_rect`, `frame_set_stencil_reference`,
    `resolve_query_set` (`KIND_QUERY_RESOLVE = 5`), `write_texture_region`, and
    `copy_texture_to_texture` with matching `std/wgpu.lust` wrappers.
  - `std/math.lust` 3D expansion (`lerp-f32`, `clamp-f32`, `vec3-lerp`,
    `quat-mul`, `quat-slerp`, `mat4-scale`, `mat4-transpose`, `mat4-from-quat`,
    `mat4-transform-vec4`, `mat4-look-at`, `mat4-ortho`, `mat4-inverse`).
  - Variadic chained comparisons (`=`, `<`, `<=`, `>`, `>=`) lowered through
    single-evaluation ownership-safe `let` temporaries (`!=` kept binary via
    `LST3003`), assignment-target audit (`array-set!` hint on `LST3024`), and
    removal of all stale `"in v0"` diagnostics/comments across `src/`.
- **P1**:
  - `lust lsp`: incremental ranged `didChange` (`textDocumentSync: 2`),
    `completion`, `signatureHelp`, `codeAction`, `inlayHint`,
    `semanticTokens/full`, and `workspace/symbol`.
  - `src/format.rs`: `(effects ...)` headers, `defstruct pub`/`defenum pub`
    header fix, struct-variant `defenum`, `deftype`, `letrec`, atomic
    `fmt --write`, and `lust fmt --range START:END`.
  - Higher-order effects (`dyn Trait`, trait methods, default trait methods,
    `FnValue`, `Print`/`Stream` operands) and deeper ownership hints
    (`mutref-param`, `unused-let`, `dead-defn`, `redundant-lifetime`).
  - Native `thread-scope` (`std::thread::scope`, `LST6028` on browser targets),
    typed `mpsc`/`oneshot` channels in `std/concurrency.lust`, and cross-target
    zero-`unsafe` `async-select`/`async-timeout`.
  - Persistent REPL history plus `:history`, `:effects`, `:hints`, `:doc`;
    `lust test --parallel`/`--jobs N`, `--snapshot`/`--update-snapshots`, and
    `--bench`/`--bench-iters`.
- **P2**:
  - Eliminated all `include!` splits in `src/` (`mod check_analysis`,
    `mod expand_proc` with `pub(super)` boundaries).
  - `src/patch.rs`: enabled `rename` on `const`, `trait`, and `impl-method`,
    and added `convert-to-ref` and `extract-function` structural operations.
  - `[workspace]` manifests, `lust registry fetch` with offline cache
    fallback, `lust tree`, `lust outdated`, and `lust audit`.
  - `tests/fuzz_and_mutation.rs` (500-seed deterministic grammar fuzzer +
    exhaustiveness/borrow/clone mutation tests), macOS/Windows CI matrix jobs,
    and `--history` JSONL benchmark trend tracking.
- **P3**:
  - `examples/webgpu_3d/` lit textured 3D cube example, `examples/desktop_game/`
    headless + `winit` runner guide, `host/lust-game` voice-gain / fullscreen /
    pointer-lock APIs, `std/game.lust` `fixed-alpha` + `InputRecorder`, and
    this documentation suite (`CHANGELOG.md`, `docs/`).

## `v4.0` — Language Completeness, Modular Architecture & 3D WebGPU Host

Shipped primitives, bitwise/overflow/euclidean math, collections & UTF-8 byte
helpers, `defconst`/`deftype`, tuples, struct update syntax, rich match
patterns, bidirectional inference, unannotated closures in expected function
contexts, closure `return`/`try`, `with-context`, recursive `defproc`,
`defsyntax` fragment specifiers, generic/lifetime `defgen`, richer
`defexport js|c`, enum struct variants, first-class `letrec` values, generator
`try`/`letrec`, supertraits, default associated types, inherent `impl`, generic
traits/impls, `dyn Trait`, `effects` (`LST3044`), ownership hints (`LST3502`),
`IncrementalDb`, `lust registry index`, `std/concurrency.lust`, then-15-tool MCP
parity, and 3D/multi-pass/surface `host/lust-wgpu`.

## `v0.2.x` – `v3.0`

Froze `Cargo.toml` `1.0.0`, `SCHEMA_VERSION = 1`, `MCP_PROTOCOL_VERSION =
"2025-06-18"`, and the 132-code `LSTxxxx` registry; added Cargo/rlib interop,
manifests & lockfiles, `lust serve`, WASM/WebGPU browser bundles, `naga` WGSL
validation, `examples/logtool`, `examples/webgpu_game`, and
`examples/webgpu_compute`.

## SemVer Review

No breaking changes to `SCHEMA_VERSION` (`1`), `MCP_PROTOCOL_VERSION`
(`"2025-06-18"`), CLI contracts, or registered `LSTxxxx` diagnostic codes were
introduced in `v4.0`, `v5.0`, `v6.0`, `v7.0`, `v8.0`, or `v9.0`. `Cargo.toml` therefore remains at `1.0.0`.
