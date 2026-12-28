# lust❤️‍🔥 Cookbook

Long-form walkthroughs for common Lust workflows. Compact, compiler-checked
snippets live in `lust guide --section examples --json` (`17` entries, also
rendered on `cookbook.html`).

## 1. Loopback HTTP JSON Server & Client (`examples/http_demo/`)

Pair `std/http.lust` with `host/lust-http` in `lust.toml`:

```toml
[package]
name = "http_demo"
version = "0.1.0"
entry = "src/main.lust"

[build]
edition = "2024"

[dependencies]
http = { path = "../../std/http.lust" }

[crates]
lust-http-host = { path = "../../host/lust-http" }
```

Use `(http/listen addr)`, spawn a worker thread for `(http/accept listener)`,
handle the request with `(http/read-request conn)` + `(http/respond-json ...)`,
and close both handles. For typed errors, `std/http.lust` exports `HttpError`,
`http-error-message`, `listen-typed`, and pure `parse-request-line-typed`.
Native-only externs are gated under `(cfg native ...)`, so
`lust check std/http.lust --target wasm32-unknown-unknown` passes cleanly.

```sh
lust check examples/http_demo
lust test examples/http_demo
lust run examples/http_demo
```

For raw WebSocket upgrades, reply with `101 Switching Protocols` and switch to
`(http/conn-read-raw conn max)` and `(http/conn-write-raw conn frame)` instead
of calling `read-request` again.

## 2. Browser WebGPU, Zero-Copy Views & Flat `#[repr(C)]` Structs

Cross-boundary `js` `defextern` / `defexport` functions accept scalar types,
`bool`, `char`, `str` (params), `string`, scalar `(vec T)`, zero-copy
`(ref (vec T))` / `(mutref (vec T))` slices (`&[T]` / `&mut [T]`), and concrete
`#[repr(C)]` structs with scalar/`bool` fields (emitting `#[wasm_bindgen]` on
JS-boundary structs when `wasm-bindgen = "=0.2.105"` is declared):

```lisp
(defstruct pub Vec2
  (repr C)
  (x f32)
  (y f32))

(defextern sum-bytes (js "sumBytes") ((buf (ref (vec u8)))) u32)
(defexport js scale-vec2 ((p Vec2) (k f32)) Vec2
  (make Vec2 (x (* (field p x) k)) (y (* (field p y) k))))
(defexport js scale-floats ((buf (mutref (vec f32))) (k f32)) unit
  (let ((mut i usize 0))
    (while (< i (len (deref buf)))
      (set! (at (deref buf) i) (* (at (deref buf) i) k))
      (set! i (+ i 1)))))
```

Build a production bundle with precompressed `.br`/`.gz` siblings and budget
verification, then serve locally (or over HTTPS when built with
`--features serve-tls`):

```sh
lust build examples/webgpu_3d --web --prod --verify-budgets
lust serve target/lust/web --port 8080
```

See [`docs/webgpu-3d.md`](webgpu-3d.md) for 3D math, explicit layouts, depth,
MSAA, and `ResizeObserver` wiring.

## 3. Agent `inspect -> patch -> fix -> verify` Loop with Shared Daemon

Start a warm workspace daemon once so CLI `check`/`inspect`, MCP
`check`/`inspect`/`explain`, and LSP pull diagnostics + `lust.explainDiagnostic`
share one in-memory compile/inspection cache:

```sh
lust daemon --unix "${XDG_RUNTIME_DIR:-/tmp}/lust.sock"
```

Use targeted `lust patch` operations to refactor atomically with
`verificationOk` and `patchedSha256` chaining:

- `convert-to-typed-error` works on single-arity, multi-arity, and generic
  multi-arity `(Result T string)` `defn` forms (including `if-let`, `when-let`,
  and 2-arg `try`), skips wrapping direct self-recursive tail calls, and
  rewrites bare caller `(Err bind)` match arms across the project when given
  `"variant"`.
- `change-signature` accepts optional `"arity": N` for multi-arity definitions.
- `extract-constant` hoists repeated literal expressions to top-level
  `defconst` items.
- Run with `lust run app.lust --map-trace` to automatically remap Rust panic and
  stack frames on stderr back to `.lust:LINE:COL`.

See [`docs/agent-workflow.md`](agent-workflow.md) for the full 25-tool MCP and
LSP 3.17 contract.
