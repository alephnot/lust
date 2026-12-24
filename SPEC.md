# Parenthium v0 specification

This document describes the implemented vertical slice. Anything not listed here should be treated as unimplemented rather than implied by Lisp, Scheme, or Rust familiarity.

## Lexical syntax

Parenthium source is Unicode text tokenized as:

- parentheses `(` `)`; square brackets `[` `]` are accepted as input but canonical formatting rewrites them as parentheses
- symbols such as `name`, `set!`, `unquote-splicing`, and operator names
- integer and floating-point literals
- strings with conventional backslash escapes
- booleans `true` and `false`
- comments beginning with `;` in the lexer; comments parse; the formatter preserves top-level comments and trailing top-level comments, but rejects comments inside forms in v0

The canonical surface uses parentheses only.

## Types

Primitive types:

- `unit`
- `bool`
- signed integers `i8`, `i16`, `i32`, `i64`, `i128`, `isize`
- unsigned integers `u8`, `u16`, `u32`, `u64`, `u128`, `usize`
- floats `f32`, `f64`
- `str` (currently a borrowed static string slice)
- `string` (owned Rust `String`)

Constructors:

- `(vec T)` — owned vector
- `(ref T)` — shared reference
- `(mutref T)` — mutable reference

Function parameters, return types, struct fields, and let bindings are explicitly annotated in v0. Integer literals default to `i64` and float literals to `f64` when no expected type constrains them.

There are no implicit numeric conversions. Use `(as expr type)` for numeric casts.

## Top-level forms

```lisp
(defstruct Point
  (x f64)
  (y f64))

(defenum Shape
  (Circle f64)
  (Rect f64 f64)
  (Origin))

(defn distance ((a (ref Point)) (b (ref Point))) f64
  body ...)

(defmacro whenever (condition body ...)
  (quasiquote
    (if (unquote condition)
      (do (unquote-splicing body))
      pass)))
```

A runnable program currently requires:

```lisp
(defn main () unit ...)
```

## Expression forms

- `(do expr ...)` — sequence; value of final expression
- `(let ((name Type init) (mut name Type init) ...) body ...)` — sequential bindings
- `(set! mutable-name expr)` or `(set! (deref mutable-reference) expr)`
- `(if condition then else)` — both branches required
- `(while condition body ...)`
- `(return expr)` / `(return)`
- `break`, `continue`, `pass`
- `(vector T element ...)`
- `(len vector-or-string)`
- `(at vector index)` — copy element types only in v0
- `(at-ref vector index)` — shared reference to an element
- `(push! mutable-vector value)`
- `(make Type (field value) ...)` for structs
- `(make Enum (Variant value ...))` for enum construction
- `(match enum-value ((Variant binding ...) body ...) ... (_ body ...))`
- `(field struct-expr field-name)`
- `(ref expr)`, `(mutref expr)`, `(deref expr)`, `(clone expr)`
- `(as numeric-expr numeric-type)`
- `(fmt "template with {} holes" arg ...)`
- `(print expr)`, `(println expr)`
- `(assert bool-expr)`, `(panic display-expr)`
- arithmetic `+ - * / %`
- comparison `= != < <= > >=`
- boolean `and or not`
- numeric `sqrt`

`and`/`or` evaluate as Rust boolean operators; do not assume Scheme truthiness. Only `bool` is a condition.

## Enums and matching

`defenum` defines a concrete Rust-style tuple enum. Variants are UpperCamelCase and may have zero or more typed positional fields:

```lisp
(defenum Maybe
  (None)
  (Some i64))

(defn unwrap-or ((value Maybe) (default i64)) i64
  (match value
    ((Some x) x)
    ((None) default)))
```

Construction is explicit and type-scoped: `(make Maybe (Some 1))` or `(make Maybe (None))`.

`match` is an expression. v0 patterns are one variant with flat positional bindings, or a final wildcard `_`. Every variant must be covered unless a wildcard exists. Duplicate and unreachable arms are frontend errors. Nested patterns, or-patterns, guards, and matching through references are roadmap items. Match bindings are immutable in v0.

## Macros

Macros are template macros over s-expression data. `...` marks a repeated/rest parameter in the parameter list. In templates:

- `quasiquote` begins template construction
- `unquote` substitutes one expression
- `unquote-splicing` splices a list of expressions

The prelude defines `when` and `unless` using this mechanism.

Current limitations:

- expansion is unhygienic
- templates are data substitution, not arbitrary compile-time programs
- recursive macros are rejected by a recursion depth limit
- expanded nodes currently point at invocation spans rather than detailed expansion provenance

## Ownership semantics

Parenthium does not implement a separate borrow checker. It emits typed Rust and invokes `rustc`, which enforces:

- moves and use-after-move
- shared/mutable aliasing rules
- lifetimes needed by generated code
- drops and ownership of vectors/strings/structs

Costs are explicit:

- values are moved by default
- `(clone expr)` is the visible copying operation
- `(at xs i)` copies only copyable elements in v0
- `(clone (at-ref xs i))` expresses an intentional clone of borrowed vector data

The frontend catches language-shape errors early, but rustc remains the authority for ownership and borrow correctness.

## Diagnostics

Every command JSON envelope contains:

- `schemaVersion`
- `tool`
- `command`
- `input`
- `ok`
- `diagnostics`

Diagnostic objects may contain:

- `severity`: `error`, `warning`, or note-level values as serialized by the compiler
- `code`: stable Parenthium `PTH....` code
- `backendCode`: original rustc error or lint code when applicable
- `message`
- `span` with byte and line/column coordinates
- `expected` / `actual`
- `help`
- `fixes`, each with `id`, `summary`, `safety`, and byte-based `edits`

Code families:

| Family | Meaning |
| --- | --- |
| `PTH0xxx` | I/O and toolchain errors |
| `PTH1xxx` | lexing/parsing |
| `PTH2xxx` | declarations, types, entrypoint |
| `PTH3xxx` | expression/type semantics, including match correctness |
| `PTH4xxx` | macro definition/expansion |
| `PTH5xxx` | rustc backend diagnostics (`5001` error, `5501` warning, `5801` note) |
| `PTH6xxx` | canonical formatting |
| `PTH7xxx` | repair orchestration |

The schema is versioned, but v0 is experimental; additions are more likely than removals, and consumers should ignore unknown fields.

## Repair semantics

`pth fix` distinguishes:

- `mechanical` — delimiter/balancing-style repairs intended for automation
- `behavior-preserving` — expected not to alter program behavior
- `manual-review` — syntactically exact after translation, but potentially meaningful semantically or expensive

In v0 rustc-derived fixes are conservatively labeled `manual-review` even if rustc says `MachineApplicable`, because ownership repairs can introduce allocation or copying costs.

Automatic mode applies only mechanical/behavior-preserving first-choice fixes. `--apply-reviewed` also applies first-choice manual-review fixes. `--fix-id ID` selects one exact published fix. Nested zero-length insertions at the same byte are merged in diagnostic order.

After edits are computed, `fix` verifies the repaired virtual source through the frontend and rustc. `verificationOk` means no error-level diagnostics remain; warnings may still exist.

Rust postfix suggestions are not inserted literally into Lisp source. In particular, rustc's `.clone()` insertion is translated into `(clone expr)` using source-map segments.

## Inspection

`pth inspect FILE --json` emits:

- definitions with stable intra-file ids such as `function/fib`, `function/fib/param/n`, and `function/main/local/x@123`
- references classified as `read`, `write`, or `call`
- owner ids, target ids, inferred/static types, and exact spans

Ids are stable within one inspected file revision, but they are not yet content hashes and should not be treated as globally durable across edits.

## Canonical formatting

The formatter emits one canonical parentheses-only layout. It currently understands common special forms (`defn`, `defstruct`, `defenum`, `defmacro`, `let`, `if`, `while`, `do`, `match`). `fmt --write` preserves top-level and trailing comments but refuses comments inside forms rather than silently deleting or misplacing them in v0.
