---
name: lust
description: Write, check, test, build, and debug Lust programs — a Rust-native Lisp with rustc-backed ownership, typed structs/enums/traits/generics, hygienic macros, async/await, and native + WebGPU/browser targets. Use when creating or editing .lust files or lust.toml projects, working in std/*.lust libraries, writing WGSL/WebGPU games, or diagnosing LST/E diagnostics in Lust code.
argument-hint: "[file-or-directory]"
allowed-tools:
  - read
  - grep
  - glob
  - exec
triggers:
  - user
  - model
---

You are writing **Lust** — a Rust-native Lisp. Lust parses s-expressions, macro-expands, type-checks, and emits real Rust that `rustc` compiles. Ownership/borrows are rustc's job, not the frontend's: write natural Lisp and let `lust check` surface real borrow errors.

Every ```lust fence in this file is a complete program that passes `lust check` — the repo verifies this in `./verify` (`scripts/snippet_check.lust`), so copy them with confidence.

## First move: query the live guide, don't guess

The installed `lust` binary is the authority. Before writing unfamiliar syntax:

```sh
lust guide --lookup <term>          # case-insensitive across grammar/forms/types/diagnostics
lust guide --section <name> --json  # grammar | forms | types | ownership | macros | traits | generics | patching | mcp | ...
lust guide --json --max-bytes 4096  # bounded full dump (truncated/omittedCount/nextCursor)
lust doc <file.lust>                # signatures + effects + doc-comments for a module
lust explain LST1234                # or a rustc E-code (E0382, E0499, ...)
```

Project facts come from structured surfaces, not prose:

```sh
lust check <file-or-dir> --json     # normalized diagnostics (relatedInformation, tags, why, fix.cost)
lust inspect <file-or-dir> --summary --json   # definitions/references/effects/ownershipHints
lust check --errors-only            # rustc errors get appended Lust-syntax help automatically
```

## Project model

- `lust.toml` — `[package] name/entry`, `[dependencies] mod = { path = "..." }`, `[crates]` (Cargo deps for `--separate`/wasm), `[web] scripts/assets`, `[workspace]`.
- Scaffold: `lust new <dir>` (bin), `--lib`, `--webgpu` (vendors `std/` + `host/` and wires `[dependencies]`).
- Modules: `(mod math)` at top of file resolves via `[dependencies]`; refer to items as `math/vec3`, including in type positions. Local `name.lust` beside the file also works. Macros need `(defmacro pub ...)` to be importable.
- `lust.lock` pins registry deps; `lust registry|tree|outdated|audit` manage them.

## Syntax essentials

Canonical surface is parentheses-only (`[ ]` parses but `lust fmt` rewrites them). Every form is `(head arg...)`.

```lust
(defstruct Vec2 (x f64) (y f64))

(defenum Shape
  (Circle f64)
  (Rect (w f64) (h f64)))

(defn describe ((s Shape)) str
  (match s
    ((Circle r) "round")
    ((Rect w h) "flat")))

(defn main () unit
  (let ((mut total i64 0))
    (for ((i i64) (range 0 5))
      (set! total (+ total i)))
    (println total))
  (println (describe (make Shape (Circle 1.0)))))
```

Reading that: typed params/return on `defn`; tuple variants `(Circle f64)` and struct variants `(Rect (w f64) (h f64))`; `match` clauses are `(pattern body)` with `when` guards and `_` wildcards available; `let` bindings are `(name Type expr)` with `mut` for assignment; `for` over a vector moves elements — use `(ref v)`/`(mutref v)` to borrow instead; `(range lo hi)` is the half-open numeric iterable; enum construction goes through `(make Shape (Circle 1.0))` or shorthand `(Circle 1.0)` where the type is known.

`let*` binds sequentially, `cond` is multi-branch `if`, `do` sequences expressions, `pass` is the unit value. Multi-arity, optional/default, and rest parameters exist:

```lust
(defn pick-opt ((x (Maybe i64))) i64
  (if-let (Some v) x (+ v 10) -1))

(defn fmt-kind ((k string)) str
  (case k
    (("json" "js") "structured")
    (("csv") "tabular")
    (else "plain")))

(defn greet
  (((name string)) string (fmt "hello {}" name))
  (((name string) (punct string)) string (fmt "hello {}{}" name punct)))

(defn main () unit
  (println (pick-opt (Some 5)))
  (println (fmt-kind (string "js")))
  (when-let (Some v) (Some 99)
    (println v))
  (println (greet (string "rex")))
  (println (greet (string "rex") (string "!"))))
```

`if-let`/`when-let` are hygienic prelude macros for pattern binding (`(if-let pat expr then else)`, `(when-let pat expr body ...)`). `case` is shorthand over literal match for integer/str/string/(ref string)/char/bool datums — string scrutinees evaluate once and compare with `=`. Multi-arity clauses are tried in order; optional params write as `(name Type default)`, rest params as `(& name (vec T))`.

Ownership cheatsheet (rustc is the authority — these are the common traps):

- Values **move** on use; `clone` is always explicit — `(clone x)`.
- `(mutref x)` / `(ref x)` borrow; `(deref r)` reads through. `set!`/`push!`-style bang forms mutate places or `mutref` params.
- Passing two `(mutref state)`-derived calls in one expression can trip `E0499` — sequence them or restructure.
- Strings: builtins never consume operands; owned `string` never coerces implicitly — `(ref s)` when you only need to read.
- **No implicit numeric conversion**: `(as 1.5 f32)`, `(as x i64)`. Comparisons peel one ref layer per side.
- Recursion must cross vector indirection for nominal types (`LST2018`); ref-typed struct fields need explicit lifetimes (`LST2017`) — `(defstruct (View 'a) (text (str 'a)))`.

Types you'll meet: `i64 i32 i16 i8 u64 u32 u16 u8 isize usize f64 f32 bool char str string unit`, `(vec T)`, `(array T N)`, `(hashmap K V)`, `(hashset T)`, `(Maybe T)`, `(Result T E)`, `(ref T)` `(mutref T)` `(str 'a)`, `(fn (T ...) R)` closures (`fn move` for 'static captures), `(dyn Trait)`, `Vec2/Vec3/Vec4/Quat/Mat4` in `std/math`.

## Traits, generics, and error handling

Traits declare signature-only methods whose first parameter is the `Self` receiver; impls dispatch statically, `(ref (dyn Trait))` goes through the vtable, and generic bounds write as `((T Measurable))`:

```lust
(deftrait Measurable
  (area ((value (ref Self))) f64))

(defstruct Circle
  (radius f64))

(impl Measurable for Circle
  (area ((value (ref Circle))) f64
    (* (* 3.14159 (field (deref value) radius)) (field (deref value) radius))))

(defn total-area ((T Measurable)) ((shapes (vec T))) f64
  (let ((mut sum f64 0.0))
    (for ((shape T) shapes)
      (set! sum (+ sum (area (ref shape)))))
    sum))

(defn main () unit
  (let ((cs (vec Circle) (vector Circle (make Circle (radius 1.0)) (make Circle (radius 2.0)))))
    (println (total-area cs))))
```

`Result`/`Maybe` flow through `try` (type-directed, like Rust `?`) with optional error conversion `(try expr map-err-fn)`, `(with-context res msg)` for Display-bounded context, and typed error enums for real applications:

```lust
(defenum AppError
  (NotFound string)
  (Failed string))

(defn read-count ((path string)) (Result i64 string)
  (let ((text string (try (read-file path))))
    (make (Result i64 string) (Ok (try (parse-int (trim text)))))))

(defn main () unit
  (match (read-count (string "missing.txt"))
    ((Ok n) (println n))
    ((Err e) (println (fmt "error: {}" e)))))
```

## Macros and compile-time evaluation

`defmacro` is template substitution (`quasiquote`/`unquote`/`unquote-splicing`), `defsyntax` is hygienic syntax-rules pattern matching, `defproc` is a sandboxed step-capped compile-time evaluator. All are hygienic over lexical bindings — template binders never capture caller variables. Export across modules with `(defmacro pub ...)`.

```lust
(defmacro whenever (condition body ...)
  (quasiquote
    (if (unquote condition)
      (do (unquote-splicing body))
      pass)))

(defsyntax pub inc! ()
  ((inc! x) (set! x (+ x 1))))

(defn main () unit
  (let ((mut n i64 0))
    (inc! n)
    (inc! n)
    (whenever (= n 2)
      (println "macros expanded")
      (println n))))
```

## Generators and concurrency

`defgen` writes lazy zero-allocation generators with `(yield x)`, iterated by `for`:

```lust
(defgen naturals ((hi i64)) i64
  (let ((mut i i64 0))
    (while (< i hi)
      (yield i)
      (set! i (+ i 1)))))

(defn main () unit
  (for ((n i64) (naturals 4))
    (println n)))
```

Ownership/concurrency builtins (compiler forms, not stdlib functions): `(arc-mut value)` makes a thread-safe `Arc<Mutex>` cell — type annotations write as `(arc-mut T)` but the constructor takes only the value; `with-lock` takes the cell plus a closure receiving `(mutref T)`; `arc-set!` replaces the contents; `thread-spawn` needs a `(fn move () ...)` closure and `thread-join` returns a `Result`:

```lust
(defn main () unit
  (let ((counter (arc-mut i64) (arc-mut 0)))
    (let ((mut handles (vec (thread unit)) (vector (thread unit))))
      (for ((i i64) (range 0 4))
        (let ((c (arc-mut i64) (clone counter)))
          (push! handles
            (thread-spawn
              (fn move ()
                (arc-set! c (+ (with-lock c (fn ((v (mutref i64))) (deref v))) 1)))))))
      (for ((h (thread unit)) handles)
        (match (thread-join h)
          ((Ok _) pass)
          ((Err e) (println e)))))
    (println (with-lock counter (fn ((v (mutref i64))) (deref v))))))
```

`rc`/`rc-mut` are the single-threaded `Rc`/`Rc<RefCell>` family (`with-ref`/`with-mut`/`rc-set!`), `thread-scope` borrows into scoped threads, and `std/concurrency.lust` adds `CancelToken`, channels, and deadline combinators. `(hashmap K V)`/`(hashset T)` tables work with `map-insert!`/`map-get`/`set-*` — iteration order is nondeterministic.

## Definitions reference

Grammar sketches (look up real usage with `lust guide --lookup`):

- `(defproc name (args...) body)` — sandboxed compile-time hook (`sym`/`concat`/`gensym`/...)
- `(defasync name ((param T) ...) Ret body)` — async fn; `(await fut)`, `(block-on fut)` native, `(spawn-local fut)` wasm
- `(defextern name [(target-spec)] ((param T) ...) Ret)` — external impl: `"path"`, `(js "name")`, `(async "path")`, `(method "n")`, `(callback "p")`
- `(defexport js name ((param T) ...) Ret body)` — `#[wasm_bindgen]` export on the wasm ABI
- `(deftype pub? Name Target)` — transparent alias; `(defconst pub? name Type expr)` — const item
- `(deftest name (assert ...))` — inline test; ```` ```lust ```` fenced blocks in doc comments also run

## stdlib map (vendored into `lust new` projects; `lust doc std/<mod>.lust` for exact sigs)

| Module | Contents |
| --- | --- |
| `math` | `Vec2/3/4`, `Quat`, `Mat4`, `vec3-*`, `mat4-*`, `lerp-f32`, `clamp-f32`, `mat4-inverse -> (Maybe Mat4)` |
| `json` | `Json` type, `parse`, `get-*`/`as-*`, `j-*` constructors, `stringify[-pretty]`, `JsonError` |
| `csv` | `parse-csv[-typed]`, `format-csv`, `CsvError` |
| `fs` | `glob-match`, `walk-files`, `find-by-ext`, `find-matching` |
| `io` | `read-file-typed`, `read-lines-typed`, `write-lines`, `append-line`, `IoError` |
| `path` | `join-all`, `has-ext`, `base-name` |
| `args` | `has-flag`, `flag-value`, `positionals` |
| `time` | `Duration`, `duration-from-*/to-*`, `format-duration`, `Stopwatch` |
| `collections` | `map-insert!`/`map-get`/`set-*`/`(hashmap K V)`, `sum/min/max`, `filter/map/fold` |
| `concurrency` | `CancelToken`, deadlines (`deadline-from-now`, `check-deadline`), `join-all!`, `poll-until`, `join-timeout-ms`, `select-first`, `mpsc-channel`, `oneshot-channel` |
| `ecs` | `World`, `spawn`, `is-alive`, `despawn`, `alive-count` |
| `http` | `Header`/`Request`/`HttpResponse`, `HttpError`, listener/conn helpers (`listen`/`accept`/`conn-read-raw`/`conn-write-text-raw`), request/header parsers |
| `game` | `run-loop`, `install-input`, `key-*`/`mouse-*`/`pointer-*`, `beep`, `fetch-bytes`, `play-audio`, `gamepad-*`, `canvas-size`, `set-status`, `set-title`, `frame-stats-json` |
| `wgpu` | `Device/Shader/Buffer/Pipeline/Texture/...` handles, `init-canvas`, `init-canvas-webgl` (pins WebGL2), `init-headless`, `frame-begin/end`, `readback-checksum[-async]`, `read-buffer`, bind groups, compute passes |
| `wgsl` | WGSL fragment/vertex builder helpers (naga-validated) |

Note `init-canvas-webgl` pins the WebGL2 backend even when `navigator.gpu` exists — use it for games targeting the WebGL2 feature set; pair with `init-canvas` when a device might lack WebGL2.

## Build / run / test loop

```sh
lust check src/main.lust            # fastest gate: parse + expand + types + rustc check
lust fmt --check src/               # verify canonical formatting
lust fmt --write src/               # apply canonical formatting — run before finishing
lust test                           # runs (deftest ...) + doc-test fences, --parallel/--json available
lust run src/main.lust              # build + execute (native); args after `--`
lust run --map-trace src/main.lust  # remap Rust panic frames on stderr back to .lust:LINE:COL
lust build --web -o dist/           # wasm-bindgen bundle (~zero-setup); then `lust serve dist/`
lust watch --test                   # re-check/test on save
```

WebGPU browser flow: `lust new game --webgpu` → edit `src/main.lust` + `src/shader.wgsl` → `lust build --web` → `lust serve` (COOP/COEP + live reload). Headless sanity: `init-headless` + `readback-checksum` works natively without a browser.

## Diagnostics & repair

- `LSTxxxx` = Lust frontend codes; `E####` = rustc backend errors remapped through `lust explain`.
- Diagnostics carry `relatedInformation`, `tags` (`unnecessary`/`deprecated`), `why` (`lust://diagnostics/<code>`), `fix.cost` (`zero`/`allocation`/`behavior-change`).
- `lust fix [--hint ID|--all-hints] [--dry-run] --json` applies mechanical repairs transactionally; backend fixes default to `manual-review`.
- `lust patch` applies JSON patch docs (`replace`/`insert`/`delete`/`rename`/`extract-function`/`inline-function`/`change-signature`/`convert-to-ref`/`apply-hint`) with atomic multi-file verification (`LST8013` stale-base rejection).

## Agent integration surfaces

- `lust mcp` — 25-tool MCP server (check/build/test/inspect/guide/fix/patch/batch + resources/prompts/logging/progress/cancel).
- `lust lsp` — full LSP: completion, hover, diagnostics (pull + push), rename, codeAction, inlayHint, semanticTokens, folding, callHierarchy.
- `lust daemon` — warm shared compile graph; CLI check/inspect and LSP pick it up automatically through `LUST_DAEMON_ADDR` or `$XDG_RUNTIME_DIR/lust.sock`.
- `lust schema [--write-dir]` — Draft 2020-12 schemas for CLI/MCP envelopes; `--max-bytes`/`--cursor` paginate JSON.

## Hard rules

1. Never invent syntax — `lust guide --lookup` first; `lust check --json` is the verdict.
2. Run `lust fmt` on files you touch; canonical form is part of the contract.
3. Respect moves/borrows: explicit `clone`, explicit `(as ...)` casts, sequence conflicting `mutref` uses.
4. Keep `deftest`s next to logic you change; pure-logic stdlib modules carry inline `deftest`s — match that pattern.
5. For wasm/WebGPU work, verify with `lust build --web` + headless readback or `lust serve`; don't assume browser-only behavior from native runs.
