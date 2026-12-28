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
- `lust build PKG --web [--prod] [--verify-budgets]` — emit a browser bundle (`--prod` omits `.lustmap.json`, skips eager source-map fetch, and precompresses `.wasm`, `index.html`, `loader.js`, and bindgen `{stem}.js` to `.br`/`.gz` when `brotli`/`gzip` are installed; switching between dev and `--prod` removes stale artifacts; `--verify-budgets` enforces `[web].max_wasm_bytes`/`max_wasm_br_bytes`). `[web].scripts`/`[web].assets` accept multiline TOML arrays, and `js` `defextern` imports accept `bool`, `char`, `str` (param-only), `string`, and scalar `(vec T)`.
- `lust serve DIR [--port N]` — local dev server with COOP/COEP headers, `.webmanifest` (`application/manifest+json`) MIME type, live-reload SSE, `Accept-Encoding` negotiation (`.br`/`.gz` siblings with `Content-Encoding`, `Vary: Accept-Encoding`, `;q=0`, and `*`), and encoding-specific `ETag` + `304 Not Modified`.
- `lust cache status | stats | prune | clear | export | import` — cache inspection (`stats` prints `incrementalDb` hit rates), pruning, clearing, and offline bundles.
- `lust doc PATH` / `scripts/build_docs_site.lust` / `lust watch PATH [--test]` — generate Markdown API docs, build a static linked HTML docs + cookbook site, or re-run verification on source changes
- `lust completions bash|zsh|fish` — emit zero-dependency shell completion scripts
- `lust repl [--load FILE] [--json]` — warm REPL with persistent history and `:effects`/`:hints`/`:doc`
- `lust test PATH [--parallel | --jobs N] [--snapshot | --update-snapshots] [--bench]`
- `lust tree | outdated | audit [PATH] [--json]` — package and workspace inspection
- `lust registry index DIR [-o index.json]` / `lust registry fetch URL_OR_PATH`
- `lust cache status | prune | clear | export | import`

Standard library modules live under `std/` (`args.lust`, `collections.lust`, `concurrency.lust`, `csv.lust`, `ecs.lust`, `fs.lust`, `game.lust`, `io.lust`, `json.lust`, `math.lust`, `path.lust`, `time.lust`, `wgpu.lust`, `wgsl.lust`).

## Prebuilt Releases & Editors

- **Linux / macOS** (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin`): run `scripts/install.sh` (downloads tarball + verifies `.sha256` from GitHub Releases).
- **Windows** (`x86_64-pc-windows-msvc`): run `scripts/install.ps1` in PowerShell (downloads `.zip` + verifies `.sha256` from GitHub Releases and installs `lust.exe` to `%LOCALAPPDATA%\lust\bin`).
- **VS Code**: install the `.vsix` attached to each GitHub Release with `code --install-extension lust-lang-<version>.vsix` (or package locally via `scripts/package_vsix.sh dist`). Marketplace / Open VSX publication tracks the same `editors/vscode/` manifest.
- **Neovim**: load `editors/neovim/lust.lua` to attach `lust lsp`.

## Verification & Benchmarks

```sh
./verify
./bench/run --check
./bench/run --ide
```

Both suites are completely Python-free and dogfood pure-Lust tools under `scripts/`. Optional libFuzzer targets (`lexer`, `parser`, `formatter`, `schema_max_bytes`) live in the standalone `fuzz/` crate (`cargo +nightly fuzz run <target>`).
