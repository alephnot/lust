# Getting Started with Lust

Lust compiles homoiconic `.lust` source to readable native Rust (or
`wasm32-unknown-unknown`) with zero hidden GC and rustc-enforced ownership.

## Install / Build

```sh
cargo build --release
./target/release/lust --version
```

## Your First Program

```sh
lust new hello_app
lust run hello_app
lust test hello_app
```

## Everyday Commands

- `lust check FILE_OR_DIR [--json]` — parse, macro-expand, type-check, and run `rustc --emit=metadata`
- `lust fmt FILE [--write | --check | --range START:END]` — canonical formatting preserving comments
- `lust fix FILE [--dry-run | --apply-reviewed]` — apply mechanical/behavior-preserving repairs
- `lust inspect FILE --json` — symbols, references, `persistentId`, `effects`, `ownershipHints`
- `lust repl [--load FILE] [--json]` — warm REPL with persistent history and `:effects`/`:hints`/`:doc`
- `lust test PATH [--parallel | --jobs N] [--snapshot | --update-snapshots] [--bench]`
- `lust tree | outdated | audit [PATH] [--json]` — package and workspace inspection
- `lust registry index DIR [-o index.json]` / `lust registry fetch URL_OR_PATH`
- `lust cache status | prune | clear | export | import`

## Verification & Benchmarks

```sh
./verify
./bench/run --check
```

Both suites are completely Python-free and dogfood pure-Lust tools under `scripts/`.
