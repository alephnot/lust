# Getting Started with lust❤️‍🔥

Lust compiles homoiconic `.lust` source to readable native Rust (or
`wasm32-unknown-unknown`) with zero hidden GC and rustc-enforced ownership.

## Install / Build

```sh
cargo install --path . --locked
lust --version
```

For repository development, `cargo build` and `./target/debug/lust` are enough;
the install step is for using `lust` as an everyday command.

## Your First Program

```sh
lust new hello_app
lust run hello_app
lust test hello_app
```

## Everyday Commands

- `lust check FILE_OR_DIR [--errors-only] [--json]` — parse, macro-expand, type-check, and run `rustc --emit=metadata` (`--errors-only` omits warnings/notes)
- `lust fmt FILE_OR_DIR [--write | --check | --range START:END]` or `lust fmt --stdin` — canonical formatting preserving comments
- `lust fix FILE [--dry-run | --apply-reviewed | --hint ID [--function F] | --all-hints]` — apply mechanical/behavior-preserving repairs or one-shot/batch ownership hints
- `lust inspect FILE --json` — symbols, references, `persistentId`, `effects`, `ownershipHints`; add `--summary`, `--symbol`, `--callers`, `--callees`, `--effects-only`, `--hints-only`, or `--max-items` to bound agent context
- `lust explain CODE [--json]` — explain `LSTxxxx` and common remapped `rustc` diagnostics in Lust vocabulary
- `lust check|build|test WORKSPACE --member NAME` — operate on one package inside a `[workspace]` root (`lust build --separate` links root binaries against cached `.rlib`s)
- `lust build PKG --web [--prod] [--verify-budgets]` — emit a browser bundle (`--prod` omits `.lustmap.json`, skips eager source-map fetch, and precompresses `.wasm`, `index.html`, `loader.js`, and bindgen `{stem}.js` to `.br`/`.gz` when `brotli`/`gzip` are installed; switching between dev and `--prod` removes stale artifacts; `--verify-budgets` enforces `[web].max_wasm_bytes`/`max_wasm_br_bytes`). `[web].scripts`/`[web].assets` accept multiline TOML arrays, and `js` `defextern`/`defexport` support `bool`, `char`, `str` (param-only), `string`, scalar `(vec T)`, zero-copy `(ref (vec T))`/`(mutref (vec T))`, and flat `#[repr(C)]` scalar/`bool` structs.
- `lust run FILE [--release] [--map-trace] [-- ARGS...]` — build and execute (`--map-trace` remaps Rust panic/stack frames on stderr to `.lust:LINE:COL`).
- `lust serve DIR [--port N] [--tls-cert CERT --tls-key KEY]` — local dev server with COOP/COEP headers, `.webmanifest` (`application/manifest+json`) MIME type, live-reload SSE, `Accept-Encoding` negotiation (`.br`/`.gz` siblings with `Content-Encoding`, `Vary: Accept-Encoding`, `;q=0`, and `*`), encoding-specific `ETag` + `304 Not Modified`, and optional HTTPS (`--features serve-tls`).
- `lust daemon [--port N | --unix PATH]` — run the shared local warm workspace daemon (auto-discovered via `LUST_DAEMON_ADDR` or `$XDG_RUNTIME_DIR/lust.sock`).
- `lust cache status | stats | prune | clear | export | import` — cache inspection (`stats` prints `incrementalDb` hit rates), pruning, clearing, and offline bundles.
- `lust doc PATH` / `scripts/build_docs_site.lust` / `lust watch PATH [--test]` — generate Markdown API docs, build a static linked HTML docs + cookbook site, or re-run verification on source changes
- `lust completions bash|zsh|fish` — emit zero-dependency shell completion scripts
- `lust repl [--load FILE] [--json]` — warm REPL with persistent history and `:effects`/`:hints`/`:doc`
- `lust test PATH [--parallel | --jobs N] [--snapshot | --update-snapshots] [--bench]`
- `lust tree | outdated | audit [PATH] [--json]` — package and workspace inspection
- `lust registry index DIR [-o index.json]` / `lust registry fetch URL_OR_PATH`

Standard library modules live under `std/` (`args.lust`, `collections.lust`, `concurrency.lust`, `csv.lust`, `ecs.lust`, `fs.lust`, `game.lust`, `http.lust`, `io.lust`, `json.lust`, `math.lust`, `path.lust`, `time.lust`, `wgpu.lust`, `wgsl.lust`).

## Prebuilt Releases & Editors

- **Linux / macOS** (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin`): run `scripts/install.sh` (downloads tarball + verifies `.sha256` from GitHub Releases).
- **Windows** (`x86_64-pc-windows-msvc`): run `scripts/install.ps1` in PowerShell (downloads `.zip` + verifies `.sha256` from GitHub Releases and installs `lust.exe` to `%LOCALAPPDATA%\lust\bin`).
- **Homebrew / Scoop** (templates rendered in `release.yml` as `lust.rb` / `lust.json`): `release.yml` automatically updates `alephnot/homebrew-tap` (`Formula/lust.rb`) and `alephnot/scoop-bucket` (`bucket/lust.json`) once those repos exist and `PACKAGING_TAP_TOKEN` is configured.
- **VS Code**: install the `.vsix` attached to each GitHub Release with `code --install-extension lust-lang-<version>.vsix` (or package locally via `scripts/package_vsix.sh dist`). `release.yml` publishes automatically to Open VSX / VS Code Marketplace once `OVSX_PAT` / `VSCE_PAT` secrets are configured.
- **Neovim**: load `editors/neovim/lust.lua` to attach `lust lsp`.

## Verification & Benchmarks

```sh
./verify
./bench/run --check
./bench/run --ide
```

Both suites are completely Python-free and dogfood pure-Lust tools under `scripts/`. Optional libFuzzer targets (`lexer`, `parser`, `formatter`, `schema_max_bytes`) live in the standalone `fuzz/` crate (`cargo +nightly fuzz run <target>`).
