# lust❤️‍🔥 Agent Workflow Guide

Lust is built around frozen, versioned machine contracts (`SCHEMA_VERSION = 1`,
`MCP_PROTOCOL_VERSION = "2025-06-18"`, 132 locked `LSTxxxx` diagnostic codes).

## MCP Server (`lust mcp`)

Exposes **24** tools over stdio JSON-RPC (lockstep-verified against
`lust guide --section mcp --json`):

- **Build & edit**: `check` (`errorsOnly`), `inspect` (filterable), `expand`,
  `emit`, `build` (`separate`), `fix` (`hint`/`function`/`allHints`), `run`,
  `patch`, `fmt` (supports `range`), `test` (supports
  `parallel`/`jobs`/`snapshot`/`bench`), `new`, `cache`, `registry`
  (`index`/`fetch`), `map-trace`, `guide` (supports `section`/`lookup`), `doc`
- **Compact queries (`< 10 KB` on `webgpu_game`, in-process for symbol/ref/callgraph)**:
  `symbol`, `references`, `callers`, `callees`, `explain`, `tree`, `outdated`,
  `audit`

## LSP Server (`lust lsp`)

Zero-dependency Content-Length stdio server with per-revision `CompileResult`,
`Inspection`, parsed-AST, and zero-copy `LineIndex` caching
(`didOpen`/`didChange`/`didSave`/`didClose`, `workspace/didChangeWatchedFiles`,
and non-open disk mtime invalidation), supporting incremental ranged `didChange`
(`textDocumentSync: 2`), `hover`, `definition`, `typeDefinition`,
`implementation`, `references`, `documentHighlight`, `linkedEditingRange`,
`documentLink`, `documentSymbol`, `workspace/symbol`, `foldingRange`,
`selectionRange`, `prepareCallHierarchy` + `callHierarchy/incomingCalls` +
`outgoingCalls`, `completion`, `signatureHelp`, `codeAction` (surfacing
`LST3502` and actionable `ownershipHints` incl. `redundant-lifetime` and
`dead-defn` `WorkspaceEdit`s), `codeLens` (inferred effects + caller counts),
`inlayHint` (inferred `effects` and ownership hints), `semanticTokens/full` +
`range`, `workspace/executeCommand` (`lust.applyHint`, `lust.applyAllHints`),
`formatting`, and graph-aware `rename`.

## Context-Efficient Agent Loop

1. **Discover cheaply**: use `lust guide --section <sec>` / `--lookup <term>`
   (`< 4 KB`) instead of dumping the full ~60 KB guide.
2. **Inspect cheaply**: use `lust inspect FILE --summary --file-filter <pkg>`
   (roughly `11 KB` vs `~2.3 MB` full on `examples/webgpu_game`; exact sizes drift with the example), or `--symbol`,
   `--callers`, `--callees`, `--effects-only`, `--hints-only`, `--max-items N`.
3. **Explain failures**: run `lust explain LSTxxxx` or `lust explain E0382` for
   Lust-vocabulary repair examples; `lust check [--errors-only]` also appends
   Lust syntax help directly on 16 common `rustc` errors (`E0382`/`E0384`/
   `E0499`/`E0502`/`E0503`/`E0505`/`E0506`/`E0507`/`E0515`/`E0521`/`E0596`/
   `E0597`/`E0373`/`E0621`/`E0716`/`E0277`) plus `lust expand` guidance when
   backend errors cross macro boundaries (`--errors-only` omits warnings/notes).
4. **Patch atomically**: apply `replace`/`insert`/`delete`/`*-definition`,
   `rename` (by `id` or `persistentId`, incl. macros, `deftype`, `const`,
   `trait`, `impl-method`, and shorthand pattern expansion), `convert-to-ref`,
   `extract-function` (auto-infers omitted `params`/`returnType` and promotes
   mutated outer captures to `(mutref T)` + `(deref ...)`), `apply-hint`,
   `change-signature`, or `inline-function`; chain `patchedSha256` as the next
   `baseSha256`.
5. **Fix & verify**: run `lust fix [--hint ID [--function F] | --all-hints]`,
   `lust fmt [DIR|--stdin]`, `lust check [WORKSPACE --member NAME]
   [--errors-only]`, `lust build --separate`, `lust test --parallel --json`, or
   `lust watch --test`. Repeat checks hit per-project `IncrementalDb` records
   and the content-addressed `.rlib`/check cache automatically (shared
   `lust_prelude` + demand-emitted `lust_runtime` + acyclic sibling DAGs via
   structured `codegen::EmitOptions`). Zero-dependency editor integrations live
   under `editors/vscode/` (packaged via `scripts/package_vsix.sh`) and
   `editors/neovim/lust.lua`; `scripts/doc_check.lust` validates docs and local
   asset links in `./verify`.
