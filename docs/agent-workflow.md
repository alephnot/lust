# Agent Workflow Guide

Lust is designed around frozen, versioned machine contracts (`SCHEMA_VERSION = 1`,
`MCP_PROTOCOL_VERSION = "2025-06-18"`, 132 locked `LSTxxxx` diagnostic codes).

## MCP Server (`lust mcp`)

Exposes 15 tools over stdio JSON-RPC: `check`, `inspect`, `expand`, `emit`,
`build`, `fix`, `run`, `patch`, `fmt`, `test`, `new`, `cache`, `registry`,
`map-trace`, and `guide`.

## LSP Server (`lust lsp`)

Zero-dependency Content-Length stdio server supporting incremental ranged
`didChange` (`textDocumentSync: 2`), `hover`, `definition`, `references`,
`documentSymbol`, `workspace/symbol`, `completion`, `signatureHelp`,
`codeAction` (surfacing `LST3502` and `ownershipHints`), `inlayHint` (inferred
`effects` and ownership hints), `semanticTokens/full`, `formatting`, and
graph-aware `rename`.

## Inspect -> Patch -> Verify Loop

1. Run `lust inspect FILE --json` to retrieve stable `id`, `persistentId`,
   `contentHash`, `effects`, and `ownershipHints` (`borrow-param`,
   `mutref-param`, `redundant-clone`, `unused-let`, `dead-defn`,
   `redundant-lifetime`).
2. Apply atomic multi-file transactions via `lust patch FILE --ops ops.json`
   using `replace`, `insert`, `delete`, `*-definition`, `rename` (including
   `const`, `trait`, `impl-method`), `convert-to-ref`, or `extract-function`.
3. Pass `patchedSha256` as the next `baseSha256` for optimistic concurrency.
4. Run `lust fix FILE` for mechanical and `behavior-preserving` (`LST3502`)
   repairs; backend ownership suggestions stay `manual-review` by default.
5. Run `lust check` / `lust test --parallel --json` to verify (repeat checks
   hit the content-addressed cache and incremental `.rlib` DB automatically).
