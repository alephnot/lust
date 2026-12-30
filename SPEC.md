# lust❤️‍🔥 v1.0 specification (+ shipped v2.0–v16.0 extensions)

This document describes the implemented `v1.0.0` frozen language/protocol contract together with shipped `v2.0`–`v16.0` milestones (if-let/when-let macros, owned `string`/`(ref string)` `case`, generic multi-arity `defn`, `convert-to-typed-error` generic multi-arity + caller arm rewrites, flat `#[repr(C)]` JS struct marshaling, optional `serve-tls` + HTTPS loopback verification, `lust run --map-trace`, lazy `codeAction/resolve`, daemon CLI/LSP wiring incl. pull-diagnostics routing + `doc`/`symbol`/`references` endpoints, 17-entry checked cookbook, Draft 2020-12 JSON Schemas via `lust schema` + `schemas/*.schema.json`, uniform `--max-bytes`/`--cursor` & MCP `maxBytes`/`cursor` token-budget pagination, additive `Diagnostic` `relatedInformation`/`tags`/`why`/`fix.cost`, `sessionId` + `etag` concurrency bridge across CLI/MCP/LSP, 25-tool MCP with `outputSchema`/annotations/`resources/*`/`prompts/*`/`logging/setLevel`/`notifications/progress`/`notifications/cancelled`/`batch`, LSP 3.17 pull diagnostics `textDocument/diagnostic` + `workspace/diagnostic` with `resultId`/`unchanged` + `$/cancelRequest` + `textDocument/rangeFormatting` + refresh notifications + `codeAction.data` + `lust.explainDiagnostic`/`lust.previewPatch` + `lsp_extras.rs` split, cross-protocol parity & cancellation fuzzing, generic `std/collections.lust` helpers, `std/csv.lust` with `CsvError`, `std/fs.lust` with `FsError`, `std/path.lust` with `PathError`, `std/args.lust` with `ArgError`, `std/concurrency.lust` with `ConcurrencyError` + `(cfg native ...)` wasm32 parity, `15` `std/*.lust` modules (`41` inline `deftest`s across `15` tested modules) incl. `std/game.lust`/`std/wgpu.lust`/`std/http.lust` (`HttpError` + `(cfg native ...)` wasm32 parity) and RFC-8259 JSON serializer + `j-arr`/`j-obj` + typed `JsonError`/`IoError`, `std/math.lust` `fract`/`clamp01` (+`f32`), bounded-generic/lifetime/default-param/multi-arity `inline-function`, AST-driven `change-signature` with default-param normalization and optional `"arity": N`, `extract-constant` patch op, `lust build --web --prod` / `--verify-budgets` with companion `.br`/`.gz` precompression, `lust serve` `.webmanifest` / `Accept-Encoding` / encoding-specific `ETag`+`304`, multiline TOML `[web]` arrays, widened `js`/`c` `defextern` ABI, WebGL2 `downlevel_webgl2_defaults` + `AutoFinish` + sRGB parity, `fuzz/` libFuzzer targets + scheduled `.github/workflows/fuzz.yml`, lazy `inspect::apply_inspection_budget` (`71 ms` -> `42 ms`), `lust cache stats`, Homebrew/Scoop packaging templates rendered in `release.yml`, type-directed numeric-tower literals for `bigint`/`rational`/`complex` with zero implicit variable promotion, `check_captures.rs`/`inspect_budget.rs`/`patch_multi_arity.rs` splits, interactive 7-cube instanced `examples/webgpu_3d` with orbit/audio-pan/clipboard JSON export, `scripts/doc_check.lust` pure-Lust Markdown/asset checker, `scripts/snippet_check.lust` agent-skill/cookbook compile verification + `scripts/drift_check.sh` count gates, differential `for`/`Iterable`/`EmitOptions` fuzzing + deterministic `--bench` checks, structured `codegen::EmitOptions` & lean `lust build --separate` `--lib`/`wasm32` `.rlib` linking, demand-emitted `lust_runtime` `.rlib`, acyclic sibling DAG caching, cross-module `pub` macro auto-qualification, persistent-collection & user-trait `Iterable` `for` iteration, first-class trait method values, zero-dep VS Code/Neovim configs + `scripts/package_vsix.sh`, `scripts/install.sh` + `scripts/install.ps1`, 5 release targets, MSRV `1.89`, and PR benchmark delta CI). Anything not listed here should be treated as unimplemented; historical milestone checklists live in `ROADMAP.md`.

## Lexical syntax

Lust source is Unicode text tokenized as:

- parentheses `(` `)`; square brackets `[` `]` are accepted as input but canonical formatting rewrites them as parentheses
- symbols such as `name`, `set!`, `unquote-splicing`, and operator names
- integer and floating-point literals
- strings with conventional backslash escapes (`\\`, `\"`, `\n`, `\r`, `\t`, `\0`)
- char literals (`'a'`, `'\n'`) and lifetime tokens (`'a`, `'static`, `'_`) — discriminated by closing apostrophe
- booleans `true` and `false`
- comments beginning with `;` in the lexer; comments parse; the formatter preserves comments in every position — top-level, trailing, and inside forms

The canonical surface uses parentheses only. Unclosed lists (`LST1001`) cross-reference the innermost unclosed list by line/column, and mismatched delimiters (`LST1002`) name the opening delimiter's line/column.

## Types

Primitive types:

- `unit`
- `bool`
- signed integers `i8`, `i16`, `i32`, `i64`, `i128`, `isize`
- unsigned integers `u8`, `u16`, `u32`, `u64`, `u128`, `usize`
- floats `f32`, `f64`
- `char` (Unicode scalar value, mirroring Rust's `char`)
- `str` (borrowed string slice; omitted lifetimes are inferred conservatively and enforced by rustc, or annotated explicitly as `(str 'a)`)
- `string` (owned Rust `String`)
- `never` (the bottom type of diverging expressions — `panic`, `exit`, `break`; annotating a diverging helper's return as `never` lets it compose into any expected type)
- `reader` (move-only buffered input stream; see streaming I/O)
- `writer` (move-only buffered output stream; see streaming I/O)
- `bigint`, `rational`, `complex` (built-in numeric tower, demand-emitted with zero flags or imports; see below)
- `sexpr` (built-in demand-emitted runtime s-expression value for `quote` / value-level `quasiquote`)

Constructors:

- `(vec T)` — owned vector
- `(hashmap K V)` — owned hash map (`std::collections::HashMap`)
- `(hashset T)` — owned hash set (`std::collections::HashSet`)
- `(tuple A B ...)` — first-class heterogeneous tuple (arity >= 2), constructed with `(tuple ...)`, projected with `tuple-get`, and destructured in bindings or `match`
- `(array T N)` — fixed-size contiguous array (`[T; N]`) for exact layout, GPU data, and C ABIs
- `(future T)` — asynchronous computation produced by `defasync` or async externs
- `(plist T)` / `(pvec T)` / `(pmap K V)` / `(pset T)` — built-in demand-emitted persistent immutable collections (`Rc` structural sharing; see below)
- `(iter T)` — lazy zero-allocation generator/iterator returned by `(defgen ...)`
- `(rc T)` — shared immutable ownership (`std::rc::Rc`)
- `(rc-mut T)` — shared interior-mutable ownership (`Rc<RefCell<T>>`)
- `(arc T)` — thread-safe shared immutable ownership (`std::sync::Arc`); see threads
- `(arc-mut T)` — thread-safe shared mutable ownership (`Arc<Mutex<T>>`); see threads
- `(thread T)` — a thread join handle (`std::thread::JoinHandle`); see threads
- `(ref T)` — shared reference
- `(mutref T)` — mutable reference
- `(Name T ...)` — an instantiated generic struct or enum type
- `(fn (T ...) R)` — a closure type with parameter types `T ...` and return type `R`
- `(dyn Trait)` — a trait object type, valid behind `(ref (dyn Trait))` and `(mutref (dyn Trait))`

Function parameters, return types, struct fields, and let bindings are explicitly annotated, with local bidirectional inference for generic calls, bare-parameter closures in expected function contexts, and variant shorthand. Integer literals default to `i64` and float literals to `f64` when no expected type constrains them.

There are no implicit numeric conversions, with one boundary exception: vector indices of any integer type widen to `usize` mechanically, so indexed loops over `i64` counters need no per-index ceremony. Use `(as expr type)` for numeric casts everywhere else.

String coercions are directional and cost-visible. Where a value of type `string` is expected, a `str` value converts with a mechanical `.to_string()` allocation. This applies at every type-driven boundary — function arguments, let annotations, vector elements, constructor fields, return values, and the join of `if`/`match` branches — so string literals and `fmt` output mix freely.

The reverse borrowing direction is free but explicit about ownership: a reference chain ending at an owned `string` coerces into `str`, as does a reference chain around an existing `str`. Write `(ref owned)` at the boundary; the owned `string` itself never coerces or moves implicitly. Thus one user function taking `(s str)` accepts both a string literal and `(ref owned)` without cloning or consuming the owner.

Surface types support both erased lifetimes (for ergonomics) and explicit lifetimes (`'a`, `'src`, `'static`, `'_`), while rustc remains the authority on whether every borrow lives long enough.

- Functions without explicit lifetime parameters use conservative implicit lifetime tying: when a return type contains a borrow and an input does too, emission ties visible input/output borrows with one synthetic lifetime; when no input can provide a borrow, a returned `str` emits as `&'static str`.
- Explicit lifetime parameters may be declared on `defstruct`, `defenum`, and `defn` before any type parameters: `(defstruct (View 'a) (text (str 'a)) (count (ref 'a i64)))`, `(defstruct (Slice 'a T) (item (ref 'a T)))`, `(defn pick ('a) ((a (str 'a)) (b (str 'a)) (left bool)) (str 'a) ...)`. Borrowed types attach lifetimes as `(str 'a)`, `(ref 'a T)`, and `(mutref 'a T)`, and type applications pass lifetime arguments before type arguments: `(View 'a)`, `(View 'static)`, `(View '_)`, `(Slice 'a i64)`.
- Named struct/enum fields may store references when annotated with a declared lifetime or `'static`. Unannotated `(ref T)`/`(mutref T)` fields remain rejected with `LST2017`, undeclared lifetimes and missing lifetime arguments report `LST2046`, duplicate lifetime parameters report `LST2020`, and unused lifetime parameters report `LST2023`. Unannotated `str` fields remain `&'static str` for backwards compatibility.
- Explicit lifetimes erase at frontend shape-unification boundaries (so `(str 'a)` matches `str` and `(ref 'a T)` matches `(ref T)`), while emitted Rust carries the exact user-written lifetimes so rustc enforces outlives, escaping-local (`E0515`), and aliasing rules directly.
- Lexical borrow scopes are formed directly by `do`/`let` blocks (and dynamic guards by `with-ref`/`with-mut`/`with-lock`). Structs containing `(mutref 'a T)` drop derives because `&'a mut T` is not `Clone`; structs holding only shared references or `(str 'a)` retain derives.
- Lexically, lifetime tokens start with `'` without a closing apostrophe, so char literals (`'a'`, `'\n'`) and lifetime tokens (`'a`, `'static`, `'_`) coexist unambiguously.

## Generics

Structs and enums may declare type parameters in their type-name form, and each parameter may carry trait bounds in the same `(Name Trait ...)` form functions use:

```lisp
(defstruct (Pair2 A B)
  (first A)
  (second B))

(defenum (Opt T)
  (None)
  (Some T))

(defstruct (SortedVec (T Ord))
  (items (vec T)))
```

The prelude already provides `(Maybe T)` with exactly this shape — the hand-written version above stands as syntax demonstration; real programs use the prelude type.

Use a concrete type application at annotation/construction boundaries:

```lisp
(let ((pair (Pair2 i64 str)
       (make (Pair2 i64 str) (first 1) (second "x"))))
  ...)
```

Functions declare type parameters in a separate list before value parameters:

```lisp
(defn identity (T) ((x T)) T
  x)

(defn unwrap-or (T) ((value (Maybe T)) (default T)) T
  (match value
    ((Some x) x)
    ((None) default)))
```

Type arguments are inferred structurally from call arguments and from the expected result type. For example, `(let ((small u8 (identity 4))) ...)` infers `T = u8`. When no constraint exists, unresolved integer literals still default to `i64` and float literals to `f64`. Inference is intentionally local; a nested generic call may occasionally need an explicit intermediate binding or numeric cast.

### Trait bounds

Function type parameters may declare trait bounds in `(Name Trait ...)` form:

```lisp
(defn same-value? ((T PartialEq)) ((x T) (y T)) bool
  (= x y))

(defn clone-or ((T Clone)) ((value (Maybe T)) (fallback T)) T
  (clone (unwrap-or value fallback)))
```

The supported builtin bounds are the marker traits generated data types derive: `Clone`, `Copy`, `PartialEq`, `Eq`, `PartialOrd`, `Ord`, `Display`, `Debug`, and `Hash`. User-defined traits (see below) are also valid bounds. Stronger traits imply weaker ones the way Rust does: `Copy` implies `Clone`, `Eq` implies `PartialEq`, `Ord` implies `PartialOrd` and `PartialEq`, and `Hash` implies `Eq` — in Lust's derivation world every hashable type is also equatable, because the blockers (floats, hashmaps, hashsets, `RefCell` interiors) block `Hash` at least as strictly. Since Rust's own `Hash` trait does not imply `Eq`, emission expands a declared `Hash` bound into `Hash + Eq` so table operations typecheck.

Bounds enable operations that otherwise refuse type parameters:

| Operation | Required bound |
|---|---|
| `(clone x)` | `Clone` |
| `(= x y)` / `(!= x y)` | `PartialEq` |
| `<`, `<=`, `>`, `>=` | `PartialOrd` |
| `(at xs i)` implicit element copy | `Copy` |
| `(println x)` / `(print x)` / `(panic x)` | `Debug` |
| `(string x)` | `Display` |
| hashmap/hashset key operations | `Hash` |

Capabilities propagate through composite types the way Rust's derived implementations do: `(vec T)` is `Clone` when `T` is, and `(Maybe T)` is `PartialEq` when `T` is. Shared references are always `Clone`/`Copy` regardless of their target. Calls that pass the caller's own type parameters into a bounded generic are validated at the instantiation site — the caller must declare at least the callee's bounds — so bound errors surface as frontend `LST3034` diagnostics with the declaration syntax in the help text rather than as remapped rustc errors.

Bounds on struct/enum type parameters are enforced at every use of the type, in two layers. Parametric instantiation is a frontend gate: when a type argument mentions an enclosing type parameter — in a signature, struct/enum field, impl target, or body annotation — the argument must satisfy the declared bounds through the same implication lattice function calls use, or the checker rejects with `LST3045` naming the offending argument, the required bound, and the declaration fix. Concrete instantiation stays with rustc, the instantiation authority throughout Lust: the emitted Rust carries the bounds on the data type's generics, so `(SortedVec i64)` compiles because `i64: Ord`, while a concrete type without `Ord` fails the build with the offending use site's span as a remapped backend diagnostic. Implementing a trait for a bounded generic re-declares the parameters (and their bounds) in the impl header, exactly as Rust requires: `(impl ((T Ord)) Counted for (SortedVec T) ...)` — the impl's declared bounds form the capability context its method signatures validate against.

Core generic limits:

- concrete data-type instantiation checking stays with rustc (`LST5001` remapped to the use site) — parametric instantiation is the frontend gate `LST3045`, matching how hash keys and ordering split the same responsibility
- `PartialEq`/`PartialOrd` are the practical requirements; `Eq`/`Ord` act as shorthands implying the weaker traits
- higher-kinded type parameters and variance controls are not supported (generic traits, supertraits, default/associated types, `dyn Trait`, inherent impls, and explicit lifetimes *are* supported — see Trait expansion below)

Generics are Rust-like parametric generics with local bidirectional inference:

- struct/enum type parameters must occur in at least one field (`LST2023`), and function type parameters must occur in the value-parameter or return signature (`LST2026`)
- missing or incorrect type arguments are frontend errors (`LST2022`/`LST2021`)
- type parameters are type-scoped, cannot themselves be type constructors, and may not shadow user-defined type names
- operations on type parameters require declared bounds as described above; perform them at concrete instantiations otherwise

Generic construction, field access, mutable places, vector operations, enum construction, nested patterns, and reference matching all substitute the instantiated field/variant types.

### Variant constructor shorthand

`(Variant value ...)` in call position constructs an enum without the `make` wrapper: `(Ok x)` is `(make (Result ...) (Ok x))` with the type arguments inferred. Resolution is unqualified and mirrors type-name visibility — the current module's own enums plus bare-in-root types including the prelude `Result` — so cross-module construction still goes through the qualified make form. Inference mirrors generic function calls exactly: payloads check without an expected type, type parameters solve structurally from payload types, and anything unsolved is filled from the expected-type context (return positions, annotations, and function arguments all propagate). What remains unsolved is an error pointing at the explicit make form (`LST3039`), nested constructors inside generic payloads hit the same local-inference boundary as nested generic calls, and a variant name shared by several visible enums is ambiguous (`LST3038`) unless the expected type names one of them — listing every candidate in the error. The shorthand is purely additive: functions and closure variables resolve first, so existing program meaning never changes, and constructor sites register in the inspection graph so rename rewrites them like any other variant reference.


## Result and error handling

The compiler injects one shared generic enum before user code:

```lisp
(defenum (Result T E)
  (Ok T)
  (Err E))
```

`Result` is visible bare in every module without an import. It has one type identity across the whole program, so a `(Result i64 string)` produced inside a module is exactly the same type outside that module. User code cannot redefine it (`LST2045`). Construction and matching use the ordinary enum forms:

```lisp
(make (Result i64 string) (Ok 42))
(match outcome
  ((Ok n) n)
  ((Err message) 0))
```

`(try result-expr)` is builtin error propagation, the analogue of Rust's `?`:

```lisp
(defn read-count ((path string)) (Result i64 string)
  (let ((text string (try (read-file path))))
    (make (Result i64 string) (Ok (try (parse-int (trim text)))))))
```

When the operand is `(Result ok err)`, `try` evaluates to the `ok` value on success. On failure it returns early from the enclosing function, rebuilding the error at that function's own `Result` instantiation. The enclosing function must return a `Result`, and its error type must be exactly the operand's error type. The Ok types may differ — that is the normal propagation case, as above. There is no implicit error conversion; convert deliberately with `(try expr map-err-fn)`, `map-error`, or `match` when two error types differ.

When the operand is `(Maybe T)`, `try` evaluates to the `T` value for `Some` and returns `None` early from the enclosing function, which must return a `(Maybe U)`. Mixing `Result` and `Maybe` inside `try` is a frontend `LST3037` error suggesting `(ok expr)` or `(ok-or expr err)`.

`try` is compiler machinery rather than a macro for the same reason `?` is not a Rust macro: the correct expansion is type-directed. Inside closures, `try` and early `return` work when the closure declares `-> ReturnType` (unannotated closures still reject early return with `LST3012`); inside `defgen` bodies yielding `Result`/`Maybe`, `try` terminates the generator cleanly. The operand/context diagnostics are `LST3035` through `LST3037`.

Two prelude macros provide the deliberate panic boundary useful in scripts:

- `(unwrap result)` returns the Ok value, or panics with `unwrap called on Err: ...` including the error's Debug representation
- `(expect result message)` returns the Ok value, or panics with `message: ...` including the error's Debug representation

These are conveniences, not the primary error strategy. Real programs should handle errors with `match` or propagate them with `try`; panic remains the correct boundary for unrecoverable invariant violations, indexing mistakes, empty `pop!`, failed assertions, and script-style `unwrap`/`expect`.

Owned `string` is the idiomatic error type for composable Lust programs because the fallible builtins produce owned error strings and `try` requires exact error-type matches. Other error types are valid; propagation still requires exact matches.

## User-defined traits

Traits define named interfaces. Dispatch is static when the receiver is a concrete type or a bounded type parameter; `(dyn Trait)` objects use ordinary Rust vtable dispatch:

```lisp
(deftrait Measurable
  (area ((value (ref Self))) f64)
  (perimeter ((value (ref Self))) f64))

(impl Measurable for Circle
  (area ((value (ref Circle))) f64
    (* (* 3.14159 (field (deref value) radius)) (field (deref value) radius)))
  (perimeter ((value (ref Circle))) f64
    (* (* 2.0 3.14159) (field (deref value) radius))))
```

Rules:

- `deftrait` accepts `pub?` and either a bare UpperCamelCase name or generic parameters: `(deftrait (Tag T) ...)`, including bounded parameters such as `(deftrait (Convert (T Clone)) ...)`. Optional supertraits are declared with `(super Trait1 Trait2 ...)`; associated types use `(type AssocName)` or a defaulted `(type AssocName DefaultType)`. Method declarations have shape `(name ((param Type) ...) ReturnType [body ...])`; omitting the body declares a required method, while supplying body expressions declares an overridable default method that may call sibling methods on `Self`.
- Every method must take at least one parameter, and the first must be the receiver of type exactly `Self`, `(ref Self)`, or `(mutref Self)`. Receivers pass explicitly at call sites (`(ref x)`, `(mutref x)`, or the value itself), preserving Lust's visible ownership discipline. `Self` and the trait's declared type parameters are in scope inside method signatures and default bodies.
- Trait `impl` forms cover monomorphic and generic implementations: `(impl TraitName for TypeName ...)`, `(impl (Tag i64) for User ...)`, `(impl (T) Named for (Wrap T) ...)`, and bounded generic impls such as `(impl ((T Display)) (Tag string) for (Wrap T) ...)`. Inherent impls use `(impl Type ...)` or generic `(impl (T ...) (Type T ...) ...)` and emit Rust `impl Type` blocks. Local traits may also be implemented for `defopaque` foreign types.
- The implementing type is a struct, enum, or declared opaque alias visible in the program. Every required associated type must be defined exactly once unless the trait supplies a default; method signatures must match the trait exactly after substituting `Self`, trait type arguments, and associated types; every required method must be implemented exactly once; default methods may be omitted or overridden; and no extra items are allowed.
- Trait methods are invoked with ordinary function-call syntax: `(area (ref circle))`. Trait methods can also be used as first-class values (`Trait/method`, `mod/Trait/method`, or bare method names) whenever an expected `(fn (Recv Args...) Ret)` type is present, lowering to a dispatch closure compatible with `effects`, `inspect`, and `dyn Trait` (missing expected type reports `LST3032`). Inherent methods dispatch statically as `Type::method(...)`; trait calls through concrete/generic receivers emit static dispatch, while calls through `(ref (dyn Trait))` or `(mutref (dyn Trait))` dispatch through the vtable.
- User trait names are valid bounds on function type parameters: `(defn total-area ((T Measurable)) ...)`. Supertrait bounds are checked transitively. Unlike builtin marker traits, user trait bounds do not propagate structurally through `(vec T)` or user types: Rust only implements a trait for the types that declare it. Calling a generic function returning `(assoc T AssocName)` at a concrete type normalizes the projection straight to the impl's concrete type.
- `(dyn Trait)` is written behind references, for example `(ref (dyn Named))` or `(mutref (dyn Named))`. Concrete references coerce into trait-object references in let annotations, return positions, function results, and monomorphic call arguments when an impl is registered; object-safety and lifetime rules remain rustc-enforced.
- Visibility follows the function discipline: `pub` traits are visible across modules, private traits are module-local. Trait methods resolve with module qualification exactly like functions. Impls may appear in any module that can see both the trait and the type.
- Rename covers traits, trait methods, associated types, and impl methods transactionally across the project.

Limitations, deliberately:

- The receiver is the only dispatch input; remaining method arguments type-check ordinarily and do not participate in multimethod dispatch.
- Higher-kinded type parameters and variance controls are not supported.
- Trait objects exist only behind references, not as owned bare `(dyn Trait)` values; rustc remains the authority for object safety, lifetimes, and aliasing.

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

Direct struct/enum recursion without indirection is rejected with `LST2018` because it would have infinite size in Rust. Recursive data can use vector indirection, for example `(children (vec Node))`.

## Modules

A program can span multiple files in one directory tree. A file brings a sibling module into scope with a declaration at the top level:

```lisp
(mod geometry)
```

`(mod geometry)` loads `geometry.lust` relative to the file containing the declaration; subdirectory paths load deeper files — `(mod math/vec2)` loads `math/vec2.lust`. Explicit `.lust` extensions and invalid segments (`.`, `..`, leading or trailing slashes) are rejected. Loading is transitive and circular imports are tolerated: modules are loaded once each and definitions are checked against the whole graph.

Namespacing and visibility:

- Inside its own module, a definition is referenced by its bare name.
- From an importing module, only definitions marked `pub` are visible, and they are referenced with qualified names: `geometry/Point`, `(geometry/distance-from-origin point)`. This applies uniformly to functions, structs, enums, and type positions.
- Definitions default to private. Cross-module use of a private definition is rejected with `LST6008` at the reference site.
- Same-named definitions in different modules are distinct and coexist; each module's bare name resolves to its own.
- Type parameters, builtins, primitive types, and the shared prelude `Result` type are never qualified.

```lisp
;; geometry.lust
(defstruct pub Point
  (x f64)
  (y f64))

(defn pub distance-from-origin ((point Point)) f64
  (sqrt (+ (* (field point x) (field point x)) (* (field point y) (field point y)))))

;; main.lust
(mod geometry)

(defn main () unit
  (println (geometry/distance-from-origin (make geometry/Point (x 3.0) (y 4.0)))))
```

Module diagnostics:

- `LST6001` module file not found, reported at the declaration
- `LST6005` duplicate module declaration
- `LST6007` qualified reference to a module the file does not declare
- `LST6008` cross-module use of a private definition

Diagnostic attribution is per-file: a type error inside `geometry.lust` renders against `geometry.lust`'s own source, in both human and JSON output, whichever file was compiled. Module files can also be checked standalone — `lust check geometry.lust` compiles them as library crates, so no `main` is required; `check` never requires an entrypoint, while `build` and `run` do (`LST2014`).

Root binary linking compiles modules together into a single Rust crate so cross-module inlining, monomorphization, and dead-code analysis behave identically to a single file; standalone leaf modules without `crate::`/`super::` references also cache isolated `.rlib` artifacts under `<cache_dir>/rlibs/` via `IncrementalDb`.

Current module limitations:

- Macros cross module boundaries when marked `pub`: after `(mod helper)`, invocations of `(helper/macro-name ...)` expand using helper's definition. Visibility mirrors functions exactly — private macros expand only within their defining file. Registration is project-wide and completes before any expansion, so circular imports cannot make macro visibility order-dependent. During cross-module expansion of `defmacro` and `defsyntax` templates, bare references to `pub` top-level items declared in the defining module are auto-qualified to `helper/<item>` before unquote substitution (caller argument symbols and template-local bindings are never rewritten); macro names themselves never contain `/` (the slash is the qualifier).
- `expand` shows the expansion of the entry file only.

## Projects: `lust.toml`, Lust packages, and Cargo crates

Single files need no manifest — every command accepts a `.lust` path directly. Larger programs optionally declare a `lust.toml` at the project root, and commands then accept the project directory or the manifest path itself in place of a source file:

```toml
[package]
name = "my-app"
version = "0.1.0"
entry = "src/main.lust"

[build]
edition = "2024"
release = false
target = "wasm32-unknown-unknown" # optional default target

[dependencies]
util = { path = "../util", version = "~1.2" }
geo = { registry = "../registry", version = "^1" }
gitdep = { git = "../gitdep", tag = "v1.0.0" }
netdep = { git = "https://example.com/netdep.git", rev = "0123abcd" }
legacy = "../legacy-util" # string shorthand for an unversioned path dep

[crates]
bytemuck = { version = "1", default-features = false, features = ["derive"] }
my-rust-helper = { path = "../my-rust-helper" }

[web]
scripts = ["src/host.js"]
assets = [
  "assets/tone.wav",
  "assets/manifest.webmanifest",
]
max_wasm_bytes = 2500000    # optional, enforced by --verify-budgets
max_wasm_br_bytes = 900000  # optional, enforced by --verify-budgets (with --prod + brotli)
```

A multi-package workspace root may instead consist only of:

```toml
[workspace]
members = ["app", "corelib"]
```

- `[package]` — `name` (the output binary is `target/lust/<name>`), `version`, and `entry`, the program's root source file. Without an `entry` key the resolution order is `src/main.lust`, `main.lust`, `src/lib.lust`, `lib.lust`.
- `[build]` — `edition` (default `"2024"`, the Rust edition of the generated crate), `release` (optimized build; overridable per-invocation with `--dev`), optional `target` default triple, and `rustc_version`, a substring pin checked against the active toolchain so version-sensitive programs fail loudly (`LST6021`) rather than miscompiling.
- `[dependencies]` — Lust package aliases. `path` entries name a package directory (or, unversioned, a standalone `.lust` file); `registry` entries resolve `<registry>/<name>/<semver-version>/` in a local directory registry and require a semver `version` requirement; `git` entries accept a local path or `https://` URL plus optional `rev` or `tag` (default `HEAD`). Optional semver requirements are checked for versioned path/git packages. `(mod util)` inside the dependent resolves the dependency's own manifest entry as a module, and its subdirectory modules are reachable as `(mod util/internal)`. By default, dependency modules share whole-program single-crate compilation; `update_incremental_db` also caches isolated `.rlib` artifacts (emitted directly with `codegen::EmitOptions { module_export_pub: true, .. }` so only `pub` items export) for leaf, self-qualified, prelude/runtime-helper/demand-emitted-runtime, and acyclic sibling-module DAGs against shared content-addressed `lust_prelude` and `lust_runtime` `.rlib`s, and `lust build --separate` links root binaries directly against those cached `.rlib`s with prelude/runtime bodies omitted structurally via `EmitOptions` (falling back cleanly to single-crate emission on cyclic or `[extern]` graphs; `[crates]` dependencies already compile separately through Cargo).
- `[crates]` — Rust Cargo dependencies using Cargo-like version/path/git sources plus optional `features` and `default-features` (default true). Lust generates a temporary Cargo project, merges crates required by transitive Lust packages into one canonical graph, unions features for identical sources, ORs `default-features` across edges like Cargo feature unification, rejects conflicting sources and unsupported keys, and invokes `cargo check`/`cargo build` directly (no manual `.rlib` paths). Path crates are normalized against the manifest that declared them. Generated browser wasm cdylib release profiles use fat LTO, one codegen unit, and symbol stripping; this trades link time for substantially smaller/faster wasm payloads while sharing dependency compilation through one Cargo target cache. Native release builds keep Cargo's standard profile unless a future project-level profile surface customizes it.
- `[web]` — package-relative `.js`/`.mjs` scripts and arbitrary asset files copied into browser bundles under the same relative paths (multiline TOML arrays and inline tables are supported across both basic `"..."` and literal `'...'` strings, with per-line comment stripping), plus optional positive integer `max_wasm_bytes` and `max_wasm_br_bytes` ceilings enforced by `lust build --web --verify-budgets` (`LST6029`). Absolute paths, parent traversal, duplicates (including script/asset cross-collisions and generated bundle filenames), and special characters are rejected.
- `[extern]` — the legacy single prebuilt `.rlib` mechanism, still supported for native interop but not inside versioned dependencies; `[crates]` is the current Cargo-graph path.
- `[workspace]` — `members` is a deterministic list of package directories relative to the workspace root. `lust check WORKSPACE [--member NAME]`, `lust build WORKSPACE [--member NAME]`, and `lust test WORKSPACE [--member NAME]` operate on every member (or one member by package name/path) and report a per-member/workspace summary (`build` automatically compiles `lib.lust` members as `.rlib` and rejects `-o`/`--source-map` across multiple members with `LST6020`); `lust tree`, `lust outdated`, and `lust audit` aggregate workspace packages.

### `lust.lock` and reproducibility

A successful build publishes deterministic pretty JSON `lust.lock` atomically. Unversioned path-only graphs intentionally stay unlocked. Versioned path entries record normalized source + version; registry and git entries additionally record content SHA-256, and git entries record the exact commit. When a graph uses `[crates]`, the exact generated `Cargo.lock` text is embedded in the lock's `cargo` field and used to seed later generated Cargo projects.

Resolution honors an existing compatible lock (including pinned `HEAD` git commits). Missing versions, changed requirements, removed packages, tampered registry/git content, invalid commits, cycles, duplicate aliases, and divergent resolutions are hard `LST6025` errors rather than silent fallback. `lust build --locked` requires the committed lock to match the resolved graph exactly and, for `[crates]`, to contain a Cargo lock; it never rewrites the lock. Lock publication is atomic temp-file rename and unchanged content is not rewritten.

The TOML surface is parsed with the real `toml` crate for inline tables/arrays plus a deliberately small top-level projection — unknown or malformed dependency keys are rejected rather than ignored.

### Registry hosting strategy: static, out-of-repo, permanent

The registry contract is deliberately a **static directory layout**, not a service. A registry is a tree of `<root>/<name>/<semver-version>/` package directories plus an `index.json` catalog generated by `lust registry index DIR` — per-version content SHA-256, yank flags, and relative paths. Hosting one requires nothing beyond a static file server: the layout *is* the API. There is no dynamic registry server in this repository and none is planned; the strategy is permanent out-of-repo hosting, for reasons structural rather than incidental:

- **Trust never depends on the transport.** Every version's content is pinned by SHA-256 in the catalog, re-pinned in `lust.lock` at first resolution, and re-verified on every build — tampered content is a hard `LST6025` integrity error naming both hashes. A compromised or merely sloppy host cannot inject anything the consumer did not already pin, so the host's only job is serving bytes, which static hosting does exactly as well as a service.
- **Operations cost is zero.** No accounts, tokens, publish protocol, rate limits, or uptime surface — the entire operational footprint of a dynamic registry evaporates. Publishing is arranging a directory and running `registry index`; yanking is touching a `yanked` sentinel file and re-indexing.
- **Consumption is mirror-then-resolve.** Consumers mirror the registry tree locally — `git clone` of a registry repository is the recommended path, since it versions the catalog's own history — and point `registry = "<local-path>"` dependencies at the mirror. `lust registry fetch URL_OR_PATH` retrieves remote catalogs over HTTP(S) with an offline cache fallback under `<cache_dir>/registry-index-cache/`, so consumers can inspect and diff a hosted catalog before mirroring.

The verified end-to-end workflow: arrange `<root>/<name>/<version>/` trees with `lust.toml` manifests, run `lust registry index` to publish the catalog, host the directory on any static file server, mirror it downstream, and resolve — semver requirements select the newest non-yanked match, the lockfile records the exact content hash, and tampering anywhere in the chain hard-fails the build. Network-native resolution (fetching package trees over HTTP during dependency resolution rather than mirroring first) is intentionally absent; if real multi-consumer demand ever justifies it, the static layout and per-version integrity model already constrain the design space to a plain file-transfer problem, no server logic required.

## Expression forms

- `(defgen pub? name ((param Type) ...) ElemType body ...)` — zero-allocation lazy generator lowered to a stack-frame `struct LustGen<N>` implementing `std::iter::Iterator<Item = ElemType>`. Use `(yield expr)` inside `do`/`let`/`set!`/`if`/`while`/`for` (ranges)/`match`/`return`. Returns `(iter ElemType)` (iterable in `for` loops or stepped manually via `(gen-next! g)` -> `(Maybe ElemType)`). `(yield ...)` outside `defgen` reports `LST3018`.
- `(defproc pub? name (param ...) body)` — sandboxed, deterministic, step-capped (10,000 steps, `LST4004`) procedural compile-time macro hook evaluating pure AST transforms with `quote`, `quasiquote`/`unquote`/`unquote-splicing`, `if`, `let`, `do`, `list`, `cons`, `append`, `reverse`, `car`, `cdr`, `len`, `null?`, `sym?`/`list?`/`int?`/`str?`, `sym`, `str-of`, `concat`, `gensym`, integer `+`/`-`/`*`/`<`/`>`, `=`/`!=`/`not`, and `error` (no filesystem/network/exec access at compile time). Supports trailing `...` rest parameters and cross-module `pub` exports.
- `(defsyntax pub? name (literal ...) ((name pattern ...) template) ...)` — R7RS `syntax-rules`-style hygienic pattern macros supporting `_` wildcards, literal symbols/datums, nested structural matching, single-per-list `...` ellipsis repetitions (0 or more, including nested `((var val) ...)`), recursive rules, and cross-module `pub` export. Pattern variables stay protected from hygienic alpha-renaming while template-introduced binders are renamed safely.

- Structured condition/restart conventions layered over `Result` (zero hidden exceptions, zero globals, thread-safe): prelude `(defstruct Condition (kind string) (message string))` and `(defenum (Restart T E) (Retry) (UseValue T) (Propagate E))`; `(cond-err kind message)` builds a `Condition`; `(with-restarts max-retries action-fn handler-fn)` runs `action-fn: (fn (i64) (Result T E))` in a bounded loop invoking `handler-fn: (fn ((ref E) i64) (Restart T E))` on `Err` (borrowing `&E` with zero clone cost, returning the original `Err` when retries exhaust); `(or-recover result handler-fn)` chains `Err` recovery `(fn (E) (Result T E))`.
- `(dynamic-wind before thunk after)` — Scheme-style scoped guard taking `before: (fn () unit)`, `thunk: (fn () T)`, and `after: (fn () unit)` (including bare `defn` values); lowers to a zero-allocation stack `Drop` guard (`__LustWindGuard`) so `after` runs unconditionally on normal return or panic unwind once `before` returns
- `(unwind-protect body cleanup ...)` — runs `cleanup ...` unconditionally via the same stack `Drop` guard when `body` exits normally or via `return`, `try`, `break`, `continue`, or panic unwind (`cleanup` resets `return`/`try`/loop context so it cannot abort itself)
- `(do expr ...)` — sequence; value of final expression
- `(let ((name Type init) (mut name Type init) ...) body ...)` / `(let* ...)` — sequential bindings. Binding names may also be irrefutable destructuring patterns: `(pair first second)` for `(Pair A B)` or `(Struct field (mut field) (field pat) ...)` for structs (including through `ref`/`mutref`/`rc`), with `_` wildcards and arbitrary nesting; the same patterns work in internal `define` and `for` headers (`(for (((pair i x) (Pair usize string)) (enumerate xs)) ...)`). Struct field accesses record `member_references` for graph `rename`
- Multi-arity `defn`: `(defn pub? name [(T ...)] (((param Type) ...) ReturnType body ...) ...)` compiles each arity clause as a dedicated Rust function (supporting optional shared type/lifetime parameters, zero runtime dispatch, full TCO, and cross-module `pub` privacy). Duplicate arities report `LST2005`, arity mismatches list available arities (`LST3003`), unannotated multi-arity names in value position require a function type annotation (`LST3003`), and `inspect`/`rename` unify all clauses under `function/<name>`
- Optional/default and rest parameters on `defn`: `(name Type default)` declares an optional parameter whose default expression compiles inside a chained forwarding wrapper in the defining module (so earlier parameters are in scope, module-private helpers stay private across imports, and defaults evaluate lazily only when omitted; required parameters cannot follow optional ones, `LST2003`). `(& name (vec T))` as the final parameter packs trailing call arguments (including generics and boxed `fn` values) into an explicit `(vec T)`; default and rest parameters compose cleanly (`(defn join-opt ((sep str ",") (& parts (vec str))) ...)`), keep full TCO on the base function, and hide synthetic wrappers from `inspect` so `rename` rewrites `function/<name>` cleanly
- `(define name Type init)` / `(define mut name Type init)` / `(define (name (param Type) ...) ReturnType body ...)` — internal Scheme-style definitions valid inside block sequences (`defn`, `fn`, `let`, `let*`, `letrec`, `do`, `while`, `for`, `match` arm, `case` clause); must be followed by at least one expression in the same block (`LST3003`). Consecutive value `define`s lower to `let`, and consecutive function `define`s lower to `letrec` (enabling mutual recursion, capture forwarding, and proper tail-call lowering). Top-level `define` is rejected (`LST2001` pointing to `defn`)
- `(case expr ((datum ...) body ...) ... (else body ...))` — literal-dispatch shorthand lowered directly to `match` (supports integer, `str`, `string`, `(ref string)`, char, and bool literal datums; owned `string`/`(ref string)` scrutinees evaluate once into a local temp and dispatch via `=`; rejects empty datum lists with `LST3003` and non-literal/float datums with `LST3031`)
- `(if-let pattern expr then else)` and `(when-let pattern expr body ...)` — hygienic prelude macros matching `expr` against any irrefutable/refutable `match` pattern (e.g. `(Some v)`, `(Ok text)`) without nested `match` boilerplate
- `(letrec ((name ((param Type) ...) ReturnType body ...) ...) body ...)` — local recursive and mutually-recursive helper functions lowered to Rust inner `fn` items with zero heap allocation; all binding names are in scope across every binding body and the `letrec` body. Outer locals captured by a binding are passed explicitly (by value for scalars/`str`/shared refs, `&T` for non-Copy reads, `&mut T` for mutated places, `&mut *T` reborrow for immutable `(mutref T)`, and `&LustLrFnN` for unboxed closures/function params), closed transitively across sibling calls and keyed by unique binding id so arbitrary lexical shadowing stays exact. Each binding introduces its own `return`/`try` boundary and resets loop depth (`break`/`continue` cannot cross it). Local `letrec` names are first-class function values: value-position references lower to closure wrappers forwarding to the inner recursive function while preserving captures and recursion
- Proper tail-call lowering: self-tail-recursive `defn` and `letrec` functions lower to zero-allocation `loop`/`continue` with simultaneous temporary evaluation (and shadow-safe alpha-renaming for mutated parameters), and mutually tail-recursive SCCs (size >= 2 with matching return types, lifetimes, and type parameters) lower to a module-/block-local `enum LustTcoStateN` dispatcher loop with thin original-signature wrappers. Functions with unnameable/mutref parameter updates or non-parameter borrow arguments fall back transparently to ordinary recursion so `rustc` safety is preserved
- `(set! place expr)` where place is a mutable variable, `(field place name)`, `(at place index)`, or `(deref mutable-reference)`
- `(if condition then else)` — both branches required
- `(while condition body ...)`
- `(for ((name Type) iterable) body ...)` or `(for ((mut name Type) iterable) body ...)`
- `(range lo hi)` — a half-open integer range `[lo, hi)`, the numeric iteration value: `(for ((i i64) (range 0 10)) ...)` replaces counter-increment while loops. Both bounds unify to one integer type with inference converging as in arithmetic — `(range 0 (len xs))` counts in usize, so loop variables index vectors with no conversion ceremony. Empty when `lo >= hi` (descending counts are empty too), matching Rust exactly; negative bounds count upward through zero. Ranges are internal-only values: valid as `for` iterables and printable through Debug, but `(range T)` cannot be written in type annotations, so they cannot be stored or passed
- `(return expr)` / `(return)`
- `(try result-expr)` — unwrap the Ok value or return the Err early from the enclosing `Result`-returning function; see Result and error handling
- `break`, `continue`, `pass`
- `(vector T element ...)` / `(vector T)` — owned vector construction (the empty form requires an explicit element type)
- `(tuple element ...)` — heterogeneous tuple construction; `(tuple-get tuple index)` projects a literal index, and tuple patterns destructure in bindings/`match`
- `(array T element ...)` / `(array-repeat T value N)` — fixed-size arrays; `(array-len a)`, `(array-get a i)`, `(array-set! place i value)`, `(array-to-vec a)` expose exact layout without hidden conversion
- `(len vector-or-string)` — vector element count or string byte length; also extends to hash maps and hash sets as the entry count
- `(at vector index)` — copy element types only when read as a value; usable as a mutable assignment place for any element type
- `(at-ref vector index)` / `(at-mut vector-place index)` — shared or mutable reference to an element
- `(push! mutable-vector-place value)`
- `(pop! mutable-vector-place)` — remove and return the last element; panics on empty, mirroring `at` out-of-bounds semantics
- `(swap! mutable-vector-place index index)` — exchange two elements in place; the only way to reorder non-copy elements, mirroring `Vec::swap`
- `(sort! mutable-vector-place)` — ascending stable sort of totally ordered elements; see sorting
- `(sort-by! mutable-vector-place comparator)` — stable sort by a user comparator returning the prelude `Ordering`; see sorting
- `(cmp a b)` — three-way comparison of totally ordered operands, yielding `Ordering`
- `(hashmap K V)` / `(hashset T)` — construct empty hash tables
- `(map-insert! mutable-map-place key value)`, `(map-remove! mutable-map-place key)`, `(map-get map key)` / `(map-get-ref ...)` / `(map-get-mut ...)`, `(map-contains? map key)` — hash map operations; see hash maps and sets
- `(set-insert! mutable-set-place element)`, `(set-remove! mutable-set-place element)`, `(set-contains? set element)` — hash set operations
- `(make Type (field value) ...)` for structs
- `(make Enum (Variant value ...))` for enum construction, or the shorthand `(Variant value ...)` directly in call position
- `(match enum-value-or-ref ((Variant pattern ...) body ...) ... (_ body ...))`
- `(field struct-expr field-name)`
- `(ref expr)`, `(mutref expr)`, `(deref expr)`, `(clone expr)`
- `(as numeric-expr numeric-type)`
- `(fmt "template with {} holes" arg ...)`
- `(print expr)`, `(println expr)` — stdout; `(eprint expr)`, `(eprintln expr)` — stderr
- `(rc value)`, `(rc-mut value)`, `(arc value)`, `(arc-mut value)` — shared-ownership construction; see shared ownership and threads
- `(with-ref cell f)`, `(with-mut cell f)`, `(rc-set! cell value)` — scoped rc-mut access
- `(with-lock cell f)`, `(arc-set! cell value)` — scoped mutex access
- `(thread-spawn f)`, `(thread-scope f ...)`, `(thread-join handle)`, `(thread-finished? (ref handle))` — thread lifecycle and scoped native threads; see threads
- `(open-reader path)`, `(open-writer path)`, `(open-appender path)`, `(stdin-reader)` — stream construction
- `(read-line! rdr)`, `(read-rest! rdr)`, `(write-string! wtr s)`, `(write-line! wtr s)`, `(flush! wtr)` — streaming mutations; see streaming I/O
- `(assert bool-expr)`, `(panic display-expr)`
- arithmetic `+ - * / %` (variadic, with single-evaluation ownership-safe temporaries)
- comparison `= != < <= > >=`; chained `=`, `<`, `<=`, `>`, `>=` accept 3+ operands, while `!=` remains binary
- boolean `and or not`
- numeric `sqrt`, trigonometric/exponential/rounding/min/max/clamp/lerp helpers (`std/math.lust` adds `lerp-f32`, `clamp-f32`, `clamp01`, `clamp01-f32`, `fract`, and `fract-f32`), bitwise and explicit wrapping/saturating/checked integer operations (see target/layout primitives below)
- `(cond (test1 body1) (test2 body2) (true fallback))` — prelude macro expanding to nested `if` (no Scheme `else` keyword; panics if no clause matches)
- `(fn ((name Type) ...) body ...)` — a closure literal; `(fn move ((name Type) ...) body ...)` captures by move; `(fn ((name Type) ...) -> Type body ...)` annotates the return type explicitly
- `(f arg ...)` where `f` is any expression of `(fn ...)` type — a variable, field access, or closure literal
- `(await future)` inside `defasync`; `(block-on future)` on native targets and `(spawn-local future)` on the browser bindgen ABI; `(async-select f1 f2)` and `(async-timeout f ms)` compose futures across native/wasm targets

### Strings

String operations accept `str`, `string`, or a reference of either, and never consume their operands — emission is method-call style, which auto-borrows in Rust. Results that construct text are always owned; the allocation cost is explicit in the operation contract. The borrowed-slice type lets user functions inspect strings without consuming them, and `slice`/`index-of` results follow the borrowing and ownership contracts described below.

- `(lines s)` / `(split s sep)` — `(vec string)` of pieces
- `(split-whitespace s)` — split on Unicode whitespace runs, skipping empty pieces — the tokenization primitive, mirroring `str::split_whitespace`
- `(parse-int s)` — parse an integer as `(Result i64 string)`; invalid input is an Err whose message names the input. `(int-parses? s)` remains the validity predicate for branching without inspecting the error

### Characters

Strings are UTF-8 byte sequences, so character access is always explicit — never indexing, which Rust refuses because bytes are not characters:

- `'a'` — char literals, including Unicode (`'é'`) and the escapes `'\\n'`, `'\\r'`, `'\\t'`, `'\\0'`, `'\\\\'`, `'\\''`; a char is a Unicode scalar value, mirroring Rust's `char`: copy, ordered, displayable
- `(chars s)` — the character vector `(vec char)` of a string, collected eagerly; character positions are vector positions thereafter, with ordinary `at`/`len`/iteration
- `(char-len s)` — the Unicode scalar count directly; this is the coherent position unit for `slice` and `index-of` on strings
- `(len s)` on a string remains the **byte** length — never use it as a character count; the distinction is deliberate and visible
- `(digit? c)`, `(alphabetic? c)`, `(whitespace? c)` — classification, mirroring `char::is_ascii_digit` / `is_alphabetic` / `is_whitespace`
- `(push! string-place c)` — append a char to an owned string place, mirroring `String::push`; the accumulation primitive for lexers, with the same mutability rules as vector `push!`
- chars compare with `=` and ordering operators, print through `println`/`fmt`, and convert with `(string c)`; char literal patterns work in `match` — including or-patterns — and require a catch-all for exhaustiveness, as integer patterns do
- `(join parts sep)` — concatenate a vector of strings with a separator
- `(trim s)` — strip leading and trailing whitespace
- `(replace s from to)` — replace all occurrences
- `(contains s sub)`, `(starts-with s prefix)`, `(ends-with s suffix)` — bool tests
- `(uppercase s)`, `(lowercase s)` — Unicode-aware case conversion

### File and process I/O

I/O failures are values rather than panics. Error payloads are owned strings carrying the operation, path, and OS error. `(file-exists? path)` remains useful as a predicate, but it is not a race-free substitute for handling the Result.

- `(read-file path)` — `(Result string string)`; Ok is the file contents as an owned string
- `(read-bytes path)` — `(Result (vec u8) string)`; Ok is the raw file bytes
- `(read-dir path)` — `(Result (vec string) string)`; Ok is the sorted list of entry file names
- `(write-file path contents)` — `(Result unit string)`; writes (creating or truncating) the file on success
- `(file-exists? path)` — bool; true for anything present — compare `is-dir?`/`is-file?`
- `(create-dir-all path)` — `(Result unit string)`; recursive like `mkdir -p`, succeeding when the directory already exists, mirroring `fs::create_dir_all`
- `(remove-file path)` — `(Result unit string)`; files and symlinks only, never directories, mirroring `fs::remove_file`
- `(is-dir? path)` / `(is-file? path)` — kind predicates following symlinks, mirroring `Path::is_dir`/`Path::is_file`
- `(args)` — command-line arguments as `(vec string)`, program name at index 0, mirroring Rust's `env::args`. `lust run file.lust -- arg ...` forwards trailing arguments to the program
- `(exit code)` — terminate the process with an integer status

### Numeric tower: `bigint`, `rational`, and `complex`

Built into the compiler with zero flags or imports; programs that do not reference these types emit zero runtime helper code. No implicit promotion or silent boxing exists; every construction and conversion is explicit:

- `bigint` — arbitrary-precision signed integer (`Clone`, `PartialEq`, `Eq`, `PartialOrd`, `Ord`, `Hash`, `Display`, `Debug`; base-$10^9$ `u32` limbs). Constructors/conversions: `(bigint n)`, `(parse-bigint s)` -> `(Result bigint string)`, `(big-to-i64 a)` -> `(Result i64 string)`, `(big-to-string a)`. Non-consuming ops: `big-add`, `big-sub`, `big-mul`, `big-div`, `big-rem`, `big-neg`, `big-abs`, `big-pow`, `big-gcd`. Supports `=`, `!=`, `<`, `<=`, `>`, `>=`, `cmp`, `sort!`, and `hashmap`/`hashset` keys.
- `rational` — always-reduced exact fraction backed by `bigint` (`Clone`, `PartialEq`, `Eq`, `PartialOrd`, `Ord`, `Hash`, `Display`, `Debug`). Constructors/conversions: `(rational a b)` (both integers or both `bigint`s — mixed int+`bigint` rejected `LST3004`), `(rat-num r)`, `(rat-den r)`, `(rat-to-f64 r)`, `(rat-to-string r)`. Non-consuming ops: `rat-add`, `rat-sub`, `rat-mul`, `rat-div`, `rat-neg`, `rat-abs`. Exact cross-multiplied `=`, `<`, `cmp`, `sort!`, and `hashmap`/`hashset` keys.
- `complex` — stack-allocated `Copy` Cartesian `f64` pair (`Clone`, `Copy`, `PartialEq`, `Display`, `Debug`; honestly unordered: `<`/`cmp`/`hashset` refused). Constructor/accessors/ops: `(complex re im)` (`f64`, `f64`), `cx-re`, `cx-im`, `cx-add`, `cx-sub`, `cx-mul`, `cx-div` (Smith's overflow-safe algorithm), `cx-neg`, `cx-conj`, `cx-abs` (`hypot`), `cx-norm`, `cx-to-string`.

- `sexpr` — built-in demand-emitted runtime s-expression value (`LustSExpr`: `Sym`, `Int`, `Float`, `Str`, `Bool`, `Char`, `List`; `Clone`, `PartialEq`, `Display`, `Debug`, zero bloat when unused). Built with `(quote datum)` and value-level `(quasiquote template)` supporting nested `quasiquote`, `(unquote expr)` (`sexpr` or `(ref sexpr)`), and `(unquote-splicing expr)` (`(vec sexpr)` or `(ref (vec sexpr))` inside lists). Explicit constructors/accessors: `sexpr-sym`, `sexpr-int`, `sexpr-float`, `sexpr-str`, `sexpr-bool`, `sexpr-char`, `sexpr-list`, `sexpr-to-string`, `sexpr-tag`, `sexpr-items` -> `(Maybe (vec sexpr))`.

- `(plist T)` / `(pvec T)` / `(pmap K V)` / `(pset T)` — built-in demand-emitted persistent immutable collections with `std::rc::Rc` structural sharing and pure-Rust runtimes (zero bloat when unused; non-consuming ops):
  - `(plist T elem ...)`, `plist-cons`, `plist-head` -> `(Maybe T)`, `plist-tail` -> `(Maybe (plist T))`, `plist-empty?`, `plist-len` (O(1)), `plist-to-vec`. Implements `Clone`, `PartialEq`, `Eq`, `Hash`, `Debug`.
  - `(pvec T elem ...)` (32-way radix bit-partitioned trie), `pvec-push`, `pvec-pop` -> `(Maybe (pvec T))`, `pvec-get` -> `(Maybe T)`, `pvec-set`, `pvec-len` (O(1)), `pvec-empty?`, `pvec-to-vec`. Implements `Clone`, `PartialEq`, `Eq`, `Hash`, `Debug`.
  - `(pmap K V)` (32-way bitmap-indexed HAMT), `pmap-insert`, `pmap-remove`, `pmap-get` -> `(Maybe V)`, `pmap-contains?`, `pmap-len` (O(1)), `pmap-keys`, `pmap-entries` -> `(vec (Pair K V))`. Order-independent `PartialEq`/`Eq`; `K: Eq + Hash + Clone`, `V: Clone`.
  - `(pset T)`, `pset-insert`, `pset-remove`, `pset-contains?`, `pset-len`, `pset-to-vec` (backed by `LustPMap<T, ()>`).

### Streaming I/O: `reader` and `writer`

Whole-file `read-file`/`write-file` slurp; the streaming half is two opaque move-only handle types. `reader` is a buffered input stream (`Box<dyn BufRead + Send>` in emission — one type because files and stdin both satisfy the trait object, and `Send` keeps handles mobile across threads), `writer` the buffered output counterpart. Both close by dropping (RAII) — there is no `close` form because there is nothing to leak.

```lisp
(defn copy-uppercase ((r reader) (w writer)) (Result unit string)
  (let ((mut r reader r)
        (mut w writer w))
    (do
      (let ((mut done bool false))
        (while (not done)
          (match (try (read-line! r))
            ((Some line) (try (write-line! w (uppercase line))))
            ((None) (set! done true)))))
      (try (flush! w))
      (Ok pass))))
```

- `(open-reader path)` → `(Result reader string)` — a buffered reader over the file.
- `(open-writer path)` → `(Result writer string)` — create-or-truncate, mirroring `File::create`; `(open-appender path)` — append mode creating when missing, the shell `>>` shape.
- `(stdin-reader)` → `reader` — the process's standard input in the same type, so pipe filters compose with file processing unchanged. (`Stdin` itself implements no `BufRead` — only the lifetime-bound lock does — so emission wraps it in a `BufReader` like every file.)
- `(read-line! rdr)` → `(Result (Maybe string) string)` — `Some` line without the newline at the hit (stripping `\r\n`/`\n` exactly like `std::io::Lines`), `None` at end of input. Invalid UTF-8 is an honest `Err`, never a panic and never lossy.
- `(read-rest! rdr)` → `(Result string string)` — everything remaining, the streaming slurp.
- `(write-string! wtr s)` / `(write-line! wtr s)` / `(flush! wtr)` → `(Result unit string)`. Dropping a writer flushes best-effort like Rust's own `BufWriter` — `flush!` is the error-checked path, and the last-write-then-flush pairing above is the idiom.
- The bang forms mutate the handle in the `push!` place discipline: advancing the stream position is operand mutation, so the handle must be a mutable place or `(mutref reader)`/`(mutref writer)` parameter, and shared references are rejected with `LST3005`. Errors are nested-honest — `(Result (Maybe string) string)` composes with `try` exactly once, yielding the `Maybe` inside.
- `(eprint s)` / `(eprintln s)` write to standard error, completing the print family; `lust run` forwards stdin to the program in both output modes, so pipelines compose identically under `--json`.

Handles derive nothing — trait objects are not even `Debug` — so structs storing them drop the whole derive group, the same class as thread handles. Concrete-type honesty stays with rustc: printing a `reader`-carrying `Result` is the remapped missing-`Debug` error it should be.

### Paths, environment, and time

Path manipulation is textual — it never touches the filesystem, so decomposition composes with the I/O forms above. Paths are plain strings; decomposition mirrors `std::path` exactly, including its edge cases (the parent of `/` is `None`, dotfiles have no extension and are their own stem). Components that are not valid Unicode yield `None` rather than lossy corruption, since such a path could never round-trip through Lust's UTF-8 strings.

- `(path-join base name)` — `string`; joins with the platform separator, mirroring `Path::join` — the reconstruction half of `read-dir`'s entry names
- `(path-parent path)` / `(path-file-name path)` / `(path-stem path)` / `(path-extension path)` — `(Maybe string)` decomposition
- `(env-var name)` — `(Maybe string)`; `None` when absent or non-Unicode, always owned because process-global state cannot be borrowed. Mutation is deliberately absent: Rust 2024 marks `env::set_var` unsafe because mutating process-global environment is unsound once threads exist
- `(unix-time-ms)` — `i64` wall-clock milliseconds since the unix epoch; a pre-epoch system clock panics rather than reporting silently wrong data
- `(mono-time-ms)` — `i64` monotonic milliseconds since an arbitrary process-fixed epoch. Meaningful only as differences — subtract two samples to measure elapsed time immune to wall-clock adjustment
- `(mono-time-ns)` — `i64` monotonic nanoseconds since an arbitrary process-fixed epoch. Meaningful only as differences
- `(sleep-ms n)` — sleep the current thread for `n` milliseconds. Negative durations clamp to zero rather than panicking: the dominant dynamic input is remaining-time arithmetic (`(- deadline (mono-time-ms))`) where negative means already-overdue — Go's `time.Sleep` semantics exactly

Binary operators — comparison and arithmetic alike — inspect and never consume, so reference/owned distinctions do not matter: one reference layer per side is peeled before the operand types unify, mirroring the reference transparency of field access. `(< (at-ref words i) pivot)` comparing a `(ref string)` against an owned `string` is the canonical use, and arithmetic operands are always copy types so dereference emission is a copy, never a move. The transparency is uniform: matching a reference and computing with the bindings needs no `deref` ceremony.

A mutable reference coerces into shared-reference expectations: rustc reborrows `&mut` as `&` automatically and the source stays usable — passing a mutref to a `(ref T)` parameter is free and total. The reverse never holds.

### Pairwise iteration: zip and enumerate

`(zip a b)` and `(enumerate v)` consume owned vectors into vectors of the third prelude type, `(Pair A B)` with `first`/`second` fields. zip truncates at the shorter input exactly like Rust; enumerate pairs usize indices with elements in Rust ordering (index first).

Consumption is the point, not a limitation: elements *move* into the pairs, never clone — which is what makes these the answer to the clone-through-ref gymnastics that parallel index iteration forced. `for` over the resulting vector consumes it in turn, so the whole pipeline is move-only. References are rejected with guidance to clone explicitly when the original is still needed — the cost stays visible in the source, as always. Both operations are eager (a fresh vector is allocated); lazy iterator machinery does not exist in the language, and the allocation is the honest price of the ownership simplicity.

`examples/interp.lust` uses zip to bind closure parameters to arguments — the loop that previously cloned through references at every element now moves — and `examples/harness.lust` uses enumerate to skip fixed argument positions while consuming argv.

### Process execution

`(run-program program args [stdin])` spawns a process with stdout/stderr captured, mirroring `std::process::Command::output` (and piping the optional `stdin` string when provided). The result is `(Result ProcessOutput string)` where `ProcessOutput` is the second compiler-injected prelude type:

```
(defstruct ProcessOutput
  (status i64)    ;; exit code; -1 when killed by signal
  (stdout string)
  (stderr string))
```

A nonzero exit is a *successful run* — the caller reads `.status` to decide what exit codes mean — while `Err` means the spawn itself failed (program missing, permissions) and names the program, like `read-file` errors name the path. Streams are lossy-decoded UTF-8 because they are arbitrary bytes. The argument vector passes borrowed; the process boundary copies into the child either way. An optional 3rd string operand pipes into the child's stdin via `Stdio::piped()` before waiting for output.

`(run-program-inherit program args)` is the terminal/TUI counterpart. It mirrors `std::process::Command::status`: stdin, stdout, and stderr remain inherited from the current process, so interactive full-screen programs can control the terminal directly. The result is `(Result i64 string)` — Ok carries the exit status (or `-1` when terminated by a signal), and Err again means spawn failure. Both process forms execute the program directly with an argument vector; neither ever routes command text through a shell.

`examples/harness.lust` dogfoods it meta-circularly: a test harness written in Lust that runs the Lust compiler on Lust programs and compares their output against `.expected` files, exiting nonzero on failure. It exists because the harness-shaped program is what agents write constantly — spawn, capture, compare, report — and because every primitive it needed (run-program itself, str parameters, try propagation, exact-match comparison) already composes without new machinery.

### Text slicing

`(slice s lo)` and `(slice s lo hi)` extract substrings by **character index** — indices count Unicode scalar values, never bytes, so a slice can never split inside a multi-byte character the way Rust byte indexing can panic on. `(char-len s)` is the coherent length unit for slice indices; `len` on strings stays byte length, matching Rust exactly — the two units are distinct on purpose, and mixing them is visible in the source.

The result **borrows** the operand as `str` — the first borrowing result in the stdlib, possible because `str` is now a real type and rustc enforces the lifetime on generated code. Slicing a temporary like `(slice (trim x) 0 3)` compiles because emission routes through a crate-local helper function: the borrowed argument lives for the enclosing statement of the caller, where an inline block binding would end it at the block edge. Out-of-range slicing panics with the range and the character length — a bad slice is a logic bug, and silent clamping would hide it.

### Substring search: index-of and the prelude Maybe

`(index-of haystack needle)` searches a string or a vector and returns `(Maybe usize)` — `(Some index)` at the first occurrence, `(None)` when absent. For strings, the index counts **characters**, never bytes, coherent with `slice`: find-then-slice is the motivating composition and the two operations can never disagree about units or split a multi-byte character between them. An empty needle matches at index 0, mirroring Rust's `str::find`. For vectors, it borrows both the vector and the needle and compares elements with `==`.

The not-found representation is the fourth compiler-injected prelude type:

```
(defenum (Maybe T)
  (None)
  (Some T))
```

Maybe joins the prelude because the identical shape was being hand-written across programs — the same argument that put Result there. It composes with everything generics compose with: match decomposes it, annotations instantiate it, vectors store it. Like every prelude type it cannot be redefined (`LST2045`); programs with their own optional-shaped enums keep working under their own names.

```lisp
(match (index-of (ref text) (string "="))
  ((Some at) (slice (ref text) (+ at 1)))   ;; the value side of key=value
  ((None) (ref text)))                       ;; no separator — the whole text
```

Operands are never consumed, per the string-builtin invariant, and searching a temporary like `(index-of (trim x) "a")` compiles through the same crate-local-helper pattern as slice.

### Result and Maybe combinators

Six transformation forms compose Results without hand-written mirror matches — the shape constructor inference cannot yet handle on its own, because inference is deliberately local and each match arm only witnesses one type parameter:

```lisp
(map-ok result f)         ;; (Result T E) + (fn (T) U)         -> (Result U E)
(map-error result f)      ;; (Result T E) + (fn (E) F)         -> (Result T F)
(and-then result f)       ;; (Result T E) + (fn (T) (Result U E)) -> (Result U E)
(or-else result f)        ;; (Result T E) + (fn (E) (Result T F)) -> (Result T F)
(unwrap-or result fallback)   ;; (Result T E) + T -> T
(unwrap-or-else result f)     ;; (Result T E) + (fn (E) T) -> T
```

Five parallel forms compose `(Maybe T)` values:

```lisp
(map-some maybe f)            ;; (Maybe T) + (fn (T) U)         -> (Maybe U)
(and-then maybe f)            ;; (Maybe T) + (fn (T) (Maybe U)) -> (Maybe U)
(or-else maybe f)             ;; (Maybe T) + (fn () (Maybe T))  -> (Maybe T)
(unwrap-or maybe fallback)    ;; (Maybe T) + T -> T
(unwrap-or-else maybe f)      ;; (Maybe T) + (fn () T) -> T
```

Two bridge forms convert between `Result` and `Maybe`:

```lisp
(ok result)                   ;; (Result T E) -> (Maybe T)   (discards E)
(ok-or maybe err)             ;; (Maybe T) + E -> (Result T E)
```

For `ok-or`, an enclosing `(Result T E)` expected type propagates `E` into the error operand, so literal `"missing"` coerces into `string` and integer literals infer `E` automatically.

They are compiler forms rather than prelude source because that is what makes them correct: the checker decomposes operand types structurally (no inference variables exist), and emission is a plain Rust match so rustc performs whatever residual inference remains. Operands evaluate exactly once and eagerly, mirroring Rust argument semantics; error types must still match exactly for `and-then`, since implicit conversion remains a non-goal. `map-error` is the composition partner of `try`: convert at subsystem boundaries, propagate inside them.

The combinator names resolve in the fallback chain, after everything user-defined: a function or closure variable named `unwrap-or` or `ok` claims the name wholesale (over `Maybe`, say), and the combinator form only fires for programs that never took the name — the same resolution philosophy as variant constructor shorthand.

### Shared ownership: `(rc T)`

`(rc value)` moves a value into shared ownership, mirroring `std::rc::Rc` — the second indirection primitive after `vec`, and the first that *shares*. `(rc T)` itself is immutable sharing (use `(rc-mut T)` for single-threaded interior mutability via `Rc<RefCell<T>>`), so bare `rc` contents are read-only and cycles require `rc-mut`. `(clone x)` on an rc is the refcount bump — correct shallow semantics fall out of `.clone()` being exactly that in Rust, so no machinery pretends otherwise. rc types are owned values rather than references: no lifetimes, `'static`, valid directly in named-type fields (though `(rc (ref T))` without an explicit lifetime remains rejected). Single-threaded: `Rc` is neither `Send` nor `Sync`, so an rc captured into a thread closure fails to compile — rustc reports it as the `Send` violation it is, and `(arc T)` is the thread-safe counterpart.

Direct recursion through rc is finite-sized — linked lists, trees, and DAGs become expressible with sharing, the shape vector indirection cannot provide:

```lisp
(defenum Chain
  (Empty)
  (Link i64 (rc Chain)))
```

Reading is transparent where Rust autoderef is: field access and match both read through rc (matching binds exactly as it does through a shared reference — nothing can move out of shared contents), equality compares contents, and Debug printing delegates. Ownership-sensitive paths are deliberately not transparent: an rc is an owned value, so `peel`-style coercions that apply to references do not silently apply to it.

### Mutable shared ownership: `(rc-mut T)`

`(rc-mut value)` moves a value into single-threaded interior-mutable shared ownership, mirroring `std::rc::Rc<std::cell::RefCell<T>>`. `(clone cell)` bumps the refcount so aliases observe each other's mutations. Because `RefCell` guards cannot escape without lifetimes, borrows are scoped through closures:

```lisp
(let ((cell (rc-mut i64) (rc-mut 10))
      (alias (rc-mut i64) (clone cell)))
  (with-mut alias (fn ((x (mutref i64))) (set! (deref x) (+ (deref x) 5))))
  (println (with-ref cell (fn ((x (ref i64))) (deref x))))   ;; => 15
  (rc-set! cell (+ (with-ref cell (fn ((x (ref i64))) (deref x))) 1)))
```

- `(with-ref cell f)` borrows `(&T)` inside `cell.borrow()`, calls `f` with `(ref T)`, and returns `f`'s result without consuming `cell` (accepts `(rc-mut T)`, `(ref (rc-mut T))`, or `(mutref (rc-mut T))`).
- `(with-mut cell f)` borrows `(&mut T)` inside `cell.borrow_mut()`, calls `f` with `(mutref T)`, and returns `f`'s result without consuming `cell`.
- `(rc-set! cell value)` evaluates `value` first (so `value` may borrow `cell` without triggering a re-entrant `BorrowMutError`), then replaces the cell's contents and returns `unit`.
- `(rc-mut T)` is an owned `'static` type valid in struct/enum fields (enabling recursive mutable graphs/lists) and generics; `(rc-mut (ref T))` inside named types remains rejected (`LST2017`). Conflicting active borrows panic dynamically via `RefCell`.


### Threads: `(arc T)`, `(arc-mut T)`, and `(thread T)`

Threading composes three type formers with five forms, mirroring `std::thread` and `std::sync` exactly. `(arc T)` is `Arc<T>` — thread-safe shared immutable ownership, the counterpart of `(rc T)`. `(arc-mut T)` is `Arc<Mutex<T>>` — shared mutable ownership across threads, the counterpart of `(rc-mut T)`. `(thread T)` is `JoinHandle<T>` — a running thread whose result is collected exactly once.

```lisp
(defn worker ((cell (arc-mut i64))) (thread i64)
  (thread-spawn (fn move ()
    (with-lock cell (fn ((x (mutref i64)))
      (do (set! (deref x) (+ (deref x) 1)) (deref x)))))))

(defn main () unit
  (let ((counter (arc-mut i64) (arc-mut 0))
        (mut handles (vec (thread i64)) (vector (thread i64))))
    (for ((i i64) (range 0 4))
      (push! handles (worker (clone counter))))
    (for ((h (thread i64)) handles)
      (println (thread-join h)))                       ;; => Ok(1..4) in some order
    (println (with-lock counter (fn ((x (mutref i64))) (deref x))))))  ;; => 4
```

- `(thread-spawn f)` — spawn a zero-parameter closure on a new thread, returning `(thread T)` for its return type. `std::thread::spawn` requires the closure and its return value to be `Send + 'static`, and rustc remains that authority: capturing an `(rc T)` or `(rc-mut T)` fails with the remapped `Send` violation naming the capture, and borrowing a local fails with the `'static` violation advising `move` — which is what `fn move` exists for. The forms are `thread-spawn`/`thread-join` rather than bare `spawn`/`join` because `join` already belongs to strings and `spawn` reads as process-adjacent next to `run-program`.
- `(thread-join handle)` — consume the handle and block for its result as `(Result T string)`: `Ok` for a clean return, `Err` carrying the panic payload's string when the thread panicked. Handles are move-only — they do not clone (rustc refuses), so storing a handle anywhere consumes it, and joining twice is a use-after-move error. Discarding a handle detaches the thread; the non-unit discard warning fires deliberately, so fire-and-forget is written intentionally.
- `(arc value)` / `(arc-mut value)` — move a value into shared ownership. `(clone x)` on either is the refcount bump, exactly like rc. Immutable arc contents read transparently where Rust autoderef is — field access and match read through — and because `Arc` contents are immutable, no locking exists for the read side at all.
- `(with-lock cell f)` — lock the mutex, call `f` with `(mutref T)` scoped inside the guard's lifetime, return `f`'s result. Like `with-mut`, but blocking rather than panicking on contention. Re-locking the same cell inside its own callback deadlocks — Rust mutexes are not reentrant — the same dynamic-contract class as `RefCell` recursion, one level more final.
- `(arc-set! cell value)` — evaluate `value` first, then lock and replace, mirroring `rc-set!` so self-referential updates never deadlock against their own evaluation.
- Poisoning is honest rather than silent: a thread panicking while holding the lock poisons the mutex, and the next `with-lock`/`arc-set!` panics with `with-lock: mutex poisoned` rather than reading potentially inconsistent state — the `expect` idiom Rust itself uses.

The derive lattice extends exactly as far as the underlying impls reach. `Mutex` implements no equality, ordering, or hashing at all, so structs containing `(arc-mut T)` derive only `Debug, Clone`; `JoinHandle` is not even `Clone`, so structs containing `(thread T)` derive nothing — the same total-drop class as closure fields. Immutable `(arc T)` delegates everything, so `(arc i64)` fields keep the full derive group. Since `Arc` equality never locks, no footgun hides there.

Unpinned literals inside thread bodies default exactly as they do inside `rc` and vector constructors — inference is local, so `(thread-spawn (fn move () 1))` is an i64 thread; narrower integer payloads use the closure return annotation `(fn move () -> u8 ...)`. The annotation is also the answer for bodies that cannot return at all: a closure ending in an unconditional panic infers `never`, and while the checker joins `(thread never)` into any annotated payload type, writing `(fn move () -> unit ...)` keeps the intent local. Spawn emission annotates the closure return type explicitly because rustc pins an unannotated closure's return before `spawn`'s own inference can unify it — the one place inference order would otherwise leak through.

### Hash maps and sets: `(hashmap K V)` / `(hashset T)`

`(hashmap K V)` and `(hashset T)` construct empty tables; both type arguments are part of the form, so no inference is involved. Keys must implement `Eq + Hash` in the emitted Rust — which is where the derivation lattice matters: generated structs/enums derive `Eq` and `Hash` exactly when their transitive contents admit them. Floats block both (`f64` implements neither), hashmaps/hashsets and `(rc-mut T)` interiors block `Hash` only (their contents or iteration order can change under the table), and closure-reaching types derive nothing, as before. Concrete keys are enforced by rustc with remapped `E0599` diagnostics; generic keys need a declared `Hash` bound (`LST3043` otherwise), which implies `Eq` as described in trait bounds.

```lisp
(let ((mut counts (hashmap string i64) (hashmap string i64)))
  (map-insert! counts "hello" 1)      ;; key and value move in; str keys allocate honestly
  (match (map-get-mut (mutref counts) "hello")
    ((Some v) (set! (deref v) (+ (deref v) 1)))   ;; increment in place
    ((None) pass))
  (println (map-get counts "hello"))  ;; => Some(2), copied out
  (println (map-remove! counts "hello"))) ;; => Some(2), owned
```

- `(map-insert! place key value)` — move key and value into the map, mirroring `push!` place discipline; the evicted value of a replacement is dropped like Rust's ignored return. Insertion is a directional coercion boundary: `str` keys allocate into owned `string` because the map stores them.
- `(map-get map key)` → `(Maybe V)` — copies the value out, so value types must be `Copy` exactly like `(at xs i)`; non-copy values use `map-get-ref` and clone explicitly.
- `(map-get-ref map key)` → `(Maybe (ref V))` and `(map-get-mut map key)` → `(Maybe (mutref V))` — borrow inside the `Maybe` without consuming anything. `map-get-mut` refuses shared-reference operands (`LST3005`); owned receivers are auto-reborrowed and rustc remains the mutability authority. The classic insert-or-increment loop above is valid precisely because the lookup borrow ends before the insertion moves the key.
- `(map-remove! place key)` → `(Maybe V)` — remove and return the owned value, mirroring `pop!`.
- `(map-contains? map key)` / `(set-contains? set element)` → `bool`; `(len map-or-set)` extends `len`.
- Lookup and removal keys are only borrowed — never consumed, never allocated: a `str` operand searches a `string`-keyed table zero-cost through Rust's `Borrow` lookup, references pass straight through, and anything else must match the key type exactly. Coercion is deliberately absent here because a coerced key would allocate a throwaway `string` per lookup — exactly the cost lookup must not hide.
- Sets mirror the value-free half: `(set-insert! place element)` moves in, `(set-remove! place element)` → `bool` reporting presence (Rust's own shape), plus `set-contains?` and `len`.

Iteration consumes or borrows with the same ownership-shape rules as vectors. Hashmaps yield `(Pair K V)` — owned when consuming, `(Pair (ref K) (ref V))` over a shared reference, `(Pair (ref K) (mutref V))` over a mutable one; keys are always shared borrows because mutating a key in place would corrupt the table's hashing invariants:

```lisp
(defn total ((counts (ref (hashmap string i64)))) i64
  (let ((mut sum i64 0))
    (for ((p (Pair (ref string) (ref i64))) counts)
      (set! sum (+ sum (deref (field p second)))))
    sum))
```

Sets yield `T`/`(ref T)` elements directly. A mutable set reference is **not** iterable — `HashSet` has no `iter_mut` for the same key-invariant reason. Iteration order is nondeterministic in principle; aggregate order-insensitively or collect-then-sort. Recursive types may nest through hashmap fields (the table is heap indirection, like `vec`), and hashmaps/hashsets clone, compare structurally, and debug-print.

### Sorting: `cmp`, `sort!`, and `sort-by!`

Sorting is explicit about ordering semantics. The prelude injects a plain enum `(defenum Ordering (Less) (Equal) (Greater))` — constructed and matched like any enum — and three forms build on it:

- `(cmp a b)` → `Ordering` — three-way comparison mirroring Rust's `Ord::cmp`. Operands inspect and never consume, peeling one reference layer per side exactly like the comparison operators. Because `cmp` requires total ordering, floats are refused in the frontend (`f64` implements only `PartialOrd`) and so are unbounded type parameters (`LST3034` — declare `((T Ord))`). Every other concrete type defers to rustc, the instantiation authority.
- `(sort! mutable-vector-place)` — ascending stable sort, mirroring `Vec::sort` exactly: O(n log n) comparisons, and equal elements keep their relative order. Place discipline is shared with `push!`/`swap!` — mutable variables, field/index places, or `(deref mutable-reference)`. Element ordering follows the same rules as `cmp`: floats are a frontend error pointing at `sort-by!`, generic elements need an `Ord` bound, and user structs/enums do not derive `Ord` — ordering of user types is always explicit, because field-order lexicographic comparison rarely matches intent.
- `(sort-by! mutable-vector-place comparator)` — stable sort by a user comparator `(fn ((a (ref T)) (b (ref T))) Ordering)`. Parameters must be shared references — mutation during a comparison would corrupt the ordering, which is why Rust's `sort_by` passes shared borrows too. Emission performs exactly one comparator call per comparison, so the cost model is honest.

```lisp
(sort-by! entries
  (fn ((a (ref Count)) (b (ref Count)))
    ;; frequency descending, word ascending on ties
    (match (cmp (field (deref b) n) (field (deref a) n))
      ((Equal) (cmp (field (deref a) word) (field (deref b) word)))
      ((Less) (Less))
      ((Greater) (Greater)))))
```

Floats sort through the deliberate escape hatch — an explicit comparator built from `<`/`>` chains — so NaN policy is the user's own choice rather than a silent language default:

```lisp
(sort-by! floats (fn ((a (ref f64)) (b (ref f64)))
  (if (< (deref a) (deref b)) (Less)
    (if (> (deref a) (deref b)) (Greater) (Equal)))))
```

`and`/`or` evaluate as Rust boolean operators; do not assume Scheme truthiness. Only `bool` is a condition.

## Closures

`(fn ((name Type) ...) body ...)` creates an anonymous function. Parameters are always annotated; the return type is inferred from the body, whose final expression is the value. An explicit return annotation `(fn ((name Type) ...) -> Type body ...)` is available for the cases inference cannot reach: the `->` atom can never be a value identifier, so the marker is unambiguous in every program. The annotation seeds the body's expected type — `(fn ((y i64)) -> (Result i64 string) (Ok y))` solves the constructor's type parameters from the annotation instead of hitting the local-inference wall — and acts as a directional coercion boundary exactly like a defn return type: mismatches are frontend `LST3004` errors, borrowed strings coerce into owned positions, and integer literals default in the annotation's direction. The annotation composes with `move` (which still leads the form) and may itself be a closure type for currying. Closures capture their lexical environment and follow ordinary Rust ownership: captures borrow by default, so a closure that outlives its creation scope must be written `(fn move ((name Type) ...) body ...)` to capture by move. When rustc reports a capture lifetime escape, the diagnostic suggests the `move` form.

Closure types are written `(fn (T ...) R)` and appear as parameter and return types:

```lisp
(defn apply-twice ((f (fn (i64) i64)) (x i64)) i64
  (f (f x)))

(defn make-adder ((k i64)) (fn (i64) i64)
  (fn move ((n i64)) (+ n k)))
```

Function-typed values are callable wherever they appear in callee position — through let-bound variables, parameters, top-level `defn` names (and imported `pub` `module/name` functions, including generic `defn`s whose type parameters infer from expected `fn` type context), or inline literals — and closure arguments unify structurally with parameter types. Higher-order `defn`s with direct `impl Fn` parameter/return types cannot be used as bare values (`LST3001`), and `fn-value` references participate in `inspect` and graph-aware `rename`. Type parameters flow through closure signatures, so the classic higher-order functions are definable in the language:

```lisp
(defn map (T U) ((f (fn (T) U)) (xs (vec T))) (vec U)
  (let ((mut out (vec U) (vector U)))
    (for ((x T) xs)
      (push! out (f x)))
    out))
```

### Closure storage and representation

Closure types may nest freely: in struct fields, enum variants, vector elements, closure parameters, and closure return types. The representation is positional, mirroring what Rust accepts:

- defn parameter and return positions emit `impl Fn`, keeping borrow-capturing closures zero-cost at call boundaries
- every other position — storage, closure parameters and returns, vector elements — is boxed `Box<dyn Fn>`, and the compiler inserts boxing coercions where unboxed values flow into boxed positions

Borrowing closure signatures receive Rust higher-ranked lifetimes. For example, `(fn (str str) str)` emits a `for<'a>`-style callable whose output borrow is tied conservatively to its visible input borrows; `(fn () str)` is static because no input can supply a borrow. This is part of the erased-lifetime model rather than user-visible lifetime syntax. When such closures are boxed, emission uses small generic coercion helpers because rustc often cannot infer higher-ranked closure signatures through a direct `Box::new` cast. Consequently, a closure cannot return a borrow captured from its environment — only one derived from its own call inputs, or a `'static` literal. No erased-lifetime signature can express capture-tied returns, so rustc rejects the shape.

The boxing is mostly invisible: constructing with a closure literal just writes the literal, values move out of storage through field access and match bindings, and shared references to stored closures are callable directly. Because boxed closures are trait objects, they are neither `Clone` nor `Debug` nor `PartialEq`; structs and enums storing closures derive nothing.

```lisp
(defstruct Handler
  (callback (fn (i64) i64)))

(defenum Action
  (Noop)
  (Transform (fn (i64) i64)))

(defn apply-action ((a Action) (x i64)) i64
  (match a
    ((Noop) x)
    ((Transform f) (f x))))
```

Branching joins unify representation automatically: `if`/`match` arms of function type box every unboxed branch, since distinct closure literals never share a Rust type. Currying works through boxed returns: `(fn ((x i64)) (fn move ((y i64)) (+ x y)))` is a closure returning a closure.

Closure limits, enforced as frontend `LST2031`/`LST3012` diagnostics or rustc remapping:

- defn *parameters* of function type may enter storage directly: the checker marks any parameter that flows into a boxed position (including through `let` aliases and forwarding calls to other functions that store it), and emission adds `+ 'static` to that parameter's `impl Fn` bound. Non-storing parameters keep bare `impl Fn`, so borrow-capturing closures remain zero-cost. Trait impl methods still refuse storing function parameters (`LST2031`) unless declared with the explicit `static` marker
- stored closures must satisfy the boxed `'static` object lifetime: captures must move or be owned. rustc reports escapes with a suggestion to write `(fn move ...)`
- `return` and `try` require an explicit `-> ReturnType` annotation on the closure (unannotated closures still reject early return with `LST3012`)
- a function-typed local variable shadows a same-named function in callee position; non-function variables do not

## Iteration

`for` iterates vectors with Rust ownership semantics:

```lisp
(for ((x i64) xs)
  (println x))

(for ((x (ref i64)) (ref xs))
  (println (deref x)))

(for ((x (mutref i64)) (mutref xs))
  (set! (deref x) (+ (deref x) 1)))
```

An owned `(vec T)` is consumed and yields `T`. A shared vector reference yields `(ref T)`; a mutable vector reference yields `(mutref T)`. Hashmaps yield prelude pairs — `(Pair K V)` owned, `(Pair (ref K) (ref V))` shared, `(Pair (ref K) (mutref V))` mutable — and hashsets yield elements like vectors, except that mutable set references are not iterable at all (see hash maps and sets). The binding type is explicit so ownership/cost is visible at the binding boundary. `(mut name Type)` makes the loop variable itself assignable; mutation through a mutable reference does not require that marker.

## Mutable places

`set!` accepts nested place expressions, not just variables:

```lisp
(set! (field counter count) 3)
(set! (at (field counter values) 0) 9)
(set! (deref value) 10)
```

The frontend rejects obvious immutable/shared-reference mutation and rustc remains the authority for aliasing. `push!` accepts the same vector places, so `(push! (field counter values) x)` is valid when access is mutable.

## Enums and matching

`defenum` defines a Rust-style enum, optionally generic or lifetime-parameterized. Variants are UpperCamelCase and may be unit variants, positional/tuple variants, or struct variants with named fields:

```lisp
(defenum Shape
  (Circle (radius f64))       ;; struct variant
  (Rect f64 f64)              ;; positional variant
  (Dot))                      ;; unit variant

(defn area ((s (ref Shape))) f64
  (match s
    ((Circle (radius r)) (* (pi) (* r r)))
    ((Rect w h) (* w h))
    ((Dot) 0.0)))
```

Mixing named and positional fields inside one variant is rejected (`LST2003`). Construction is explicit with `(make Shape (Circle (radius 2.0)))` / `(make Shape (Rect 3.0 4.0))`, or shorthand in call position as `(Circle (radius 2.0))` / `(Rect 3.0 4.0)`; generic arguments infer from payloads and expected-type context with the same local-inference boundaries as generic calls. Constructor sites participate in `inspect` and graph-aware rename.

`match` is an expression whose arms are `((pattern) body ...)`; an arm may add a boolean guard as `(pattern when guard body ...)`. Patterns are recursive and type-directed:

- bindings and `_` wildcards
- integer, char, string, and boolean literals (float literals are rejected; use a guard when floating-point tolerance semantics are intended)
- positional enum variants such as `(Some x)` and nested constructors
- struct-variant patterns such as `(Circle (radius r))`, `(Rect (w width) (h height))`, and `(Circle ..)` for ignored remaining fields
- struct patterns such as `(Point x y)`, `(Point (x 0) ..)`, and nested field patterns
- `(tuple pat ...)` and `(array pat ...)` destructuring
- exclusive/inclusive integer and char ranges `(range lo hi)` / `(range= lo hi)`
- `(or pattern pattern ...)`, where every alternative must bind the same names with the same types

Scrutinees may be owned or behind arbitrary `ref`/`mutref`/`rc` layers. Matching peels the layers type-directedly; if any layer is shared or `rc`, bindings are shared references, while an all-`mutref` chain can bind mutable references. Match bindings are immutable unless a mutable reference itself provides mutation through `deref`/`set!`.

Exhaustiveness is checked with a constructor matrix rather than textual arm counting. Bool patterns `true` and `false` are exhaustive together; irrefutable struct, tuple, and array patterns are exhaustive by shape; integers, chars, strings, ranges, and open constructor spaces require a catch-all. Guards never count toward coverage because they can fail at runtime. Missing coverage reports a concrete witness such as `false` or `(Single (None))`; non-exhaustive struct matches report `LST3029`. Duplicate bindings, malformed patterns, and unreachable arms after a catch-all are frontend errors. A repeated literal arm is accepted as redundant rather than an error — the first matching arm wins — but literal arms (including or-patterns made solely of literals, and `case` clauses on string scrutinees) whose literals are all already claimed by earlier unguarded arms emit warning `LST3503` with a `behavior-preserving` `remove-duplicate-match-arm` fix executable via `lust fix`; partially overlapping or-patterns and multi-datum clauses stay silent.

Examples:

```lisp
(match point
  ((Point (x 0) (y 0)) "origin")
  ((Point (x 0) ..) "y axis")
  ((Point x y) "inside"))

(match value
  ((range 0 9) "digit")
  ((range= 10 19) "teen")
  (_ "other"))

(match response
  ((Some (Ok x)) x)
  ((or (Some (Err _)) (None)) 0))
```

## Macros

Macros are template macros over s-expression data. `...` marks a repeated/rest parameter in the parameter list. In templates:

- `quasiquote` begins template construction
- `unquote` substitutes one expression
- `unquote-splicing` splices a list of expressions — either a rest parameter's tail, or the elements of a list value bound to a fixed parameter, which is the destructuring mechanism for structured arguments such as cond's `(test body)` clauses. Splicing a non-list fixed parameter is an error, since atoms have no elements

A defmacro may declare **multiple clauses** discriminated by arity, tried in definition order with the first match winning:

```lisp
(defmacro cond
  ((clause rest ...)
   (quasiquote
     (if (unquote-splicing clause)
       (cond (unquote-splicing rest)))))
  (()
   (quasiquote (panic "cond: no clause matched"))))
```

Arity discrimination is what makes recursive variadic macros terminate: the recursion expands one clause at a time until the invocation is empty enough to match the base clause. Macros may recurse through themselves and through each other; expansion depth is capped at 128 levels, mirroring rustc, so recursive expansions deeper than that hit the guard. The base clause above ends in `panic` — typed `Never`, unifying with any branch type — so a non-exhaustive cond fails loudly at runtime rather than joining as unit.

The single-clause form `(defmacro name (params) template)` is exactly the one-clause case of the same machinery. The prelude defines `when`, `unless`, and `cond` with this machinery, plus the type-independent `unwrap` and `expect` Result macros described above.

Expansion keeps **natural spans**: substituted argument copies point at the actual argument text in the invocation, and template skeleton nodes point at the defmacro body. Every expanded node carries a **provenance stack** recording the full chain of macros that produced it. Diagnostics expose `expansion` (innermost frame, for compatibility) and `expansionStack` (innermost to outermost) in JSON, and emit one `in expansion of macro 'name' invoked at ...` line per frame in human output.

Template macros are **hygienic** over lexical bindings: before `unquote`/`unquote-splicing` substitution, every template-introduced binder (`let`, `let*`, `letrec`, internal `define`, `for`, `fn`, and `match` pattern bindings) is alpha-renamed to a unique fresh identifier (`__hyg_<id>_<name>`). Caller arguments are never renamed, so nested expansions, recursive macros, and cross-module `pub` macros cannot accidentally capture caller variables or collide with each other (for example, `(let ((err string "ctx")) (expect res err))` works without capturing `err`).

Current limitations:

- `defmacro` templates are data substitution; use sandboxed `defproc` when compile-time computation is required
- recursive macro expansion is capped at 128 expansion levels, and recursive `defproc` evaluation additionally shares the 10,000-step sandbox budget

## Ownership semantics

Lust does not implement a separate borrow checker. It emits typed Rust and invokes `rustc`, which enforces:

- moves and use-after-move
- shared/mutable aliasing rules
- lifetimes needed by generated code
- drops and ownership of vectors/strings/structs

Unannotated reference fields in named struct/enum definitions remain rejected with `LST2017`; declare explicit lifetime parameters (see "Explicit lifetimes" above), for example `(defstruct (View 'a) (r (ref 'a i64)))`, to store borrowed references directly. References also remain valid in local variables, function parameters, iteration, and as arguments instantiating generic type parameters such as `(Box (ref i64))`. Function signatures use conservative implicit lifetimes when unannotated, and unannotated named-type `str` fields remain static string slices for backwards compatibility.

Costs are explicit:

- values are moved by default
- `(clone expr)` is the visible copying operation
- `(at xs i)` copies only `Copy` elements; use `at-ref` / `at-mut` for non-`Copy` elements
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
- `code`: stable Lust `LST....` code
- `backendCode`: original rustc error or lint code when applicable
- `message`
- `span` with byte and line/column coordinates
- `expected` / `actual`
- `help`
- `fixes`, each with `id`, `summary`, `safety`, optional `cost` (`zero`/`allocation`/`behavior-change`), and byte-based `edits`
- optional additive v12.0 fields: `relatedInformation`, `tags` (`unnecessary`/`deprecated`), `why` (`lust://diagnostics/<code>`), and `expansion` / `expansionStack` (macro provenance)

Top-level envelopes may also carry additive `etag` / `sessionId` concurrency tokens and `--max-bytes` / `--cursor` pagination metadata (`truncated`, `omittedCount`, `nextCursor`, `maxBytes`).

Code families:

| Family | Meaning |
| --- | --- |
| `LST0xxx` | I/O and toolchain errors |
| `LST1xxx` | lexing/parsing |
| `LST2xxx` | declarations, types, entrypoint |
| `LST3xxx` | expression/type semantics, including match correctness |
| `LST4xxx` | macro definition/expansion |
| `LST5xxx` | rustc backend diagnostics (`5001` error, `5501` warning, `5801` note) |
| `LST6xxx` | modules, projects, and canonical formatting |
| `LST7xxx` | repair orchestration |
| `LST8xxx` | patch transactions |

The JSON envelope `schemaVersion` (`1`), MCP protocol version (`2025-06-18`), required envelope fields (`schemaVersion`, `tool`, `command`, `ok`, `diagnostics`), and the diagnostic code registry (`DIAGNOSTIC_CODES` in `src/diagnostic.rs`, also served at `diagnosticRegistry` in `lust guide --json`) are **frozen** as of `v1.0.0`. Additive optional fields remain compatible within `schemaVersion: 1`; breaking changes require incrementing `SCHEMA_VERSION`. A unit test scans `src/` so every emitted `LSTxxxx` code is guaranteed to be registered.

The `lust` package version in `Cargo.toml` follows SemVer 2.0.0 (`MAJOR.MINOR.PATCH`) independently of `SCHEMA_VERSION` and `MCP_PROTOCOL_VERSION`: breaking language/CLI/code changes require a major bump, backwards-compatible additions a minor bump, and fixes/docs a patch bump. `scripts/generate_banner.lust` derives `assets/banner.svg`'s version pill dynamically from `Cargo.toml` and `ROADMAP.md` (currently `v16.0-dev`), validated by `./verify`.

## Repair semantics

`lust fix` distinguishes:

- `mechanical` — delimiter/balancing-style repairs intended for automation
- `behavior-preserving` — expected not to alter program behavior
- `manual-review` — syntactically exact after translation, but potentially meaningful semantically or expensive

By default rustc-derived fixes are conservatively labeled `manual-review` even if rustc says `MachineApplicable`, because ownership repairs can introduce allocation or copying costs.

Automatic mode applies only mechanical/behavior-preserving first-choice fixes. `--apply-reviewed` also applies first-choice manual-review fixes. `--fix-id ID` selects one exact published fix. Nested zero-length insertions at the same byte are merged in diagnostic order.

After edits are computed, `fix` verifies the repaired virtual source through the frontend and rustc. `verificationOk` means no error-level diagnostics remain; warnings may still exist.

Rust postfix suggestions are not inserted literally into Lisp source. In particular, rustc's `.clone()` insertion is translated into `(clone expr)` using source-map segments.

## Inspection

`lust inspect FILE --json` emits the resolved multi-file graph:

- definitions with stable intra-file ids such as `function/fib`, `function/fib/param/n`, and `function/main/local/x@123`
- references classified as `read`, `write`, `call`, type/member resolution, and macro/fn-value positions where applicable
- owner ids, target ids, inferred/static types, exact spans, signatures, inferred transitive `effects`, and advisory `ownershipHints`
- `nameSpan` on definitions: the exact identifier token, precise enough for graph-aware rename; call references likewise span exactly the callee symbol

Path-based `id`s are stable within one inspected file revision for `patch`/`rename`. Definitions also carry additive `contentHash` (SHA-256 hex of the definition source slice) and `persistentId` (`<kind>:<first-16-hex>`) fields; `persistentId` survives surrounding edits but changes when the definition text itself changes.

Full graphs are intentionally exact rather than small. For bounded agent context, additive filters slice the same schema: `--summary` (top-level signatures/effects/hints without raw references), `--no-refs`, `--kind`, `--file-filter`, `--symbol`, `--callers`, `--callees`, `--effects-only`, `--hints-only`, and `--max-items N` (with `totalDefinitions`, `totalReferences`, and `truncated` metadata).

## Patch transactions

`lust patch FILE [--ops PATCH.json|-] [--dry-run] [--require-clean] [--frontend-only] [--json]` applies a versioned JSON patch document atomically. With `--ops` omitted the document is read from stdin; `lust mcp` exposes the same engine as the `patch` tool. Graph-aware `rename` accepts either a path-based `id` or a content-hashed `persistentId` and covers functions (including `defextern`, multi-arity, default/rest, and `fn-value` sites), macros (`defmacro`/`defsyntax`/`defproc`, including `defsyntax` rule heads and `defproc` calls), `const`, `trait`, `impl-method`, `letrec` functions, parameters, locals, match/for bindings, structs, enums, type aliases (`deftype`), fields (including destructuring and shorthand pattern expansion such as `(Circle radius)` -> `(Circle (rad radius))`), variants, variant fields, trait methods, trait associated types (declaration, `impl` `(type ...)`, and `(assoc ...)` projections), and lifetime parameters (`struct/.../lifetime/...`, `enum/.../lifetime/...`, `function/.../lifetime/...`; rejects `'static`, `'_'`, and non-lifetime names with `LST8009`). Structural operations include `convert-to-ref` (owned parameter to shared borrow), `convert-to-typed-error` (rewrite a single-arity, multi-arity, or generic multi-arity `(Result T string)` `defn` to `(Result T ErrorType)` using `"mapper"` or `"variant"`, rewriting `try` — including 2-arg `(try expr mapper)` — `if-let`/`when-let`/`Err`/`make`/tail/return sites while skipping direct self-recursive tail calls, without crossing nested `fn`/`letrec`/`defgen` scopes; `"variant"` also rewrites bare caller `(Err bind)` match arms project-wide in the same transaction), `extract-function` (hoist an expression into a verified helper with symbol-graph/checked-AST parameter and return-type inference, `(mutref T)` promotion of mutated outer locals, and automatic forwarding of referenced enclosing explicit lifetimes and type parameters/bounds from generic single- or multi-arity `defn` forms), `extract-constant` (hoist a constant expression into `(defconst name Type expr)` with checked-AST/literal type inference, optional explicit `type`, and `LST8009` name validation), `apply-hint` (apply exact `ownershipHints` edits by `fixId`), `change-signature` (append typed parameters with defaults via `appendParams`, remove unreferenced parameters via `removeParams`, or permute parameters via `reorderParams`, updating every call site across the project; normalizes omitted trailing default args; optional `"arity": N` targets one clause of a multi-arity `defn` and rejects arity collisions with `LST8007`; one mode per op, `LST8010` otherwise), and `inline-function` (replace call sites with a let-bound body across the project and optionally remove the definition; supports default params, unambiguous multi-arity clauses, unbounded/bounded single- and multi-type-parameter generics, and explicit lifetimes; rejects recursive/ambiguous-multi-arity/rest/`main` and non-call references with `LST8007`).

`lust emit FILE --source-map OUT.json` and `lust build FILE --source-map OUT.json` emit a `schemaVersion: 1` source map linking every generated `.rs` segment (root and per-module) back to `.lust` files, lines, columns, and byte spans. `lust map-trace --map MAP.json [--trace FILE] [--json]` remaps Rust panic, DWARF, and PDB stack frames (`file.rs:LINE:COL` / `file.rs:LINE`) from a file or stdin back to `.lust:LINE:COL`.

`lust lsp` runs a Content-Length framed (64 MiB message cap, shared `lust::protocol` framing) Language Server Protocol server over stdio built directly on `compile_project_path_with_overlay`, `inspect_program`, `format_program_with_comments`, `effects`, `ownership`, `lexer`, and `patch_source` with zero external LSP dependencies. Capabilities: incremental ranged `textDocumentSync: 2` (`publishDiagnostics` on open/change/save/close), `hover`, `definition`, `references`, `documentSymbol`, `workspace/symbol`, `completion`, `signatureHelp`, `codeAction` (diagnostic/`LST3502` quickfixes plus exact `ownershipHints` `WorkspaceEdit`s) + `codeAction/resolve` (`resolveProvider: true`), `inlayHint` (inferred `effects` and ownership hints), `semanticTokens/full`, `documentFormatting`, and `prepareRename`/`rename` (returning multi-file `WorkspaceEdit`s verified by the graph patch engine).

`lust repl [--load FILE] [--json]` starts an interactive session compiling forms against a warm `.lust-cache` directory with persistent history (`LUST_REPL_HISTORY` / `$XDG_STATE_HOME/lust/repl_history` / `$HOME/.lust_history`, capped at 1000 lines). Top-level definitions (`defn`, `defstruct`, `defenum`, `deftrait`, `impl`, `defmacro`, `defextern`, `mod`, `deftest`) validate transactionally before joining the session (failures roll back without poisoning state); expressions infer their exact type, run natively, and print `=> value :: Type`. Meta-commands: `:load FILE` (skips `main`), `:type EXPR`, `:expand FORM`, `:rust EXPR`, `:effects [EXPR]`, `:hints`, `:doc NAME`, `:history`, `:defs`, `:clear`, `:help`, `:quit`. `--json` emits one `schemaVersion: 1` JSON object per line (`command: "repl"`).

`lust test [PATH] [--filter SUBSTR] [--seed N] [--no-doc] [--target TRIPLE] [--parallel|--jobs N] [--snapshot|--update-snapshots] [--bench] [--bench-iters N] [--json]` discovers and executes `(deftest name body ...)` suites and fenced ```` ```lust ```` doc-tests extracted from `;`/`;;` comments (skipping `target/` and hidden directories) with per-test `catch_unwind` isolation, optional parallel workers preserving file order (emitting `__LUST_PROGRESS__:<done>:<total>:<file>` lines on stderr when `LUST_TEST_PROGRESS=1`, forwarded by `lust mcp` as per-file `notifications/progress`), `__snapshots__/` stdout verification, release micro-benchmark timing (`suiteBestMs` and additive `bench` metadata), `LUST_TEST_RESULTS` JSONL reporting, and `schemaVersion: 1` summary output (`passed`, `failed`, `skipped`, `durationMs`, `tests`, `diagnostics`). Property-based testing helpers (`prop-check`, `prop-int`, `prop-bool`, `prop-string`) use a demand-emitted deterministic SplitMix64 PRNG seeded by `--seed` / `LUST_PROP_SEED` and panic with the failing trial and seed on counterexamples. `deftest` forms are type-checked during normal `lust check`/`lust build`, emit `#[allow(dead_code)]`, are reserved against macro shadowing (`LST4006`), and appear with `kind: "test"` in `inspect`.

`lust explain CODE [--json]` looks up any registered `LSTxxxx` diagnostic and 16 common remapped `rustc` ownership/borrow/lifetime/trait codes (`E0382`, `E0384`, `E0499`, `E0502`, `E0503`, `E0505`, `E0506`, `E0507`, `E0515`, `E0521`, `E0596`, `E0597`, `E0373`, `E0621`, `E0716`, `E0277`), returning cause, Lust-vocabulary repair advice, and a minimal `.lust` example. `src/backend.rs` additionally emits targeted sequencing help when `E0499` involves >=2 remapped `(mutref ...)` sites (including secondary labels) or when `E0502` mixes a `(ref ...)`/`(len ...)` read with a mutating borrow/update (`(mutref ...)`, `push!`, `set!`, `pop!`) in one expression. When any remapped backend diagnostic crosses a macro boundary (`expansion` / `expansionStack` non-empty), `apply_expansion_context` also appends `lust expand` guidance automatically. Unknown or unregistered codes fail with structured error JSON rather than guessing.

`lust doc [PATH] [-o DIR|FILE] [--json]` generates deterministic Markdown API documentation from checked definitions: public shape, signatures, inferred effects, and doc-comments, excluding compiler-prelude boilerplate. `scripts/build_docs_site.lust` consumes `lust doc --json` and `lust guide --section examples --json` to emit a self-contained, link-verified static HTML API docs and cookbook site. `examples/repo_index/` dogfoods `std/fs`, `std/io`, `std/json`, `std/csv`, `std/args`, `std/path`, `std/time`, and typed error enums as a multi-module human/JSON/CSV repository indexer CLI. `lust watch [PATH] [--test] [--interval-ms N] [--once] [--json]` polls `.lust`, `.wgsl`, and `lust.toml` inputs without external dependencies and reruns check or test on changes.

Documentation consistency is a `./verify` gate enforced by `scripts/snippet_check.lust` (pure Lust, `run-program`-driven): every ```` ```lust ```` fence in `.agents/skills/lust/SKILL.md`, every ```` ```lisp ````/```` ```lust ```` fence in `docs/*.md` (intentional fragments opt out by tagging their fence ```` ```lisp-no-check ````), and every `lust guide --section examples` cookbook entry must compile under `lust check`; snippets gated behind the wasm-bindgen browser target (`js` externs/exports failing native checks with `LST2050`) are retried inside a minimal scaffold with `--target wasm32-unknown-unknown --frontend-only` when the target is installed, or counted in `wasmSkipped` (still passing) when it is not. The skill's stdlib table must list every `std/*.lust` module with no stale rows, and its MCP tool-count claim must equal the live `lust guide --section mcp` registry.

`lust cache [status|stats|prune|clear|export|import] [BUNDLE] [--dir DIR] [--max-entries N] [--json]` inspects (including `incrementalDb` per-run/cumulative `.rlib` hit/miss, `hitRate`/`totalHitRate`, and `rlibCount`/`rlibBytes` stats), prunes (oldest-first across root entries and `rlibs/`), clears (`.ok`, `.bin`, `.rlib`, and stale `.tmp.*`), exports, or imports deterministic `LUSTCACHE1` offline cache bundles (root entries plus `rlibs/*.rlib`, sorted entries, per-entry SHA-256 integrity checks, unsafe-name/traversal rejection, atomic staging) in `LUST_CACHE_DIR` / `target/lust/.lust-cache` without touching unrelated files.

```json
{
  "schemaVersion": 1,
  "baseSha256": "optional hex digest of current content",
  "operations": [
    {"op": "replace", "span": {"startByte": 10, "endByte": 42}, "text": "(+ x 1)"},
    {"op": "insert", "atByte": 100, "text": "..."},
    {"op": "delete", "span": {"startByte": 5, "endByte": 9}},
    {"op": "insert-definition", "text": "(defn foo () unit pass)", "after": "function/main"},
    {"op": "replace-definition", "id": "function/foo", "text": "(defn foo () unit pass)"},
    {"op": "delete-definition", "id": "function/foo"},
    {"op": "rename", "id": "function/foo", "newName": "bar"},
    {"op": "convert-to-typed-error", "id": "function/load", "errorType": "IoError", "variant": "Failed"},
    {"op": "extract-constant", "span": {"startByte": 20, "endByte": 24}, "name": "max-retries", "type": "i64"},
    {"op": "apply-hint", "fixId": "prefix-unused-dead"},
    {"op": "change-signature", "id": "function/foo", "arity": 1, "appendParams": [{"name": "extra", "type": "i64", "default": "0"}]},
    {"op": "inline-function", "id": "function/foo", "removeDef": true}
  ]
}
```

Semantics:

- every byte span addresses the **original** document; operations never see each other's effects
- edits are lowered to byte edits, validated pairwise for overlap within each file, and applied atomically — a patch is all-or-nothing
- overlapping edits (including coincident inserts from two operations) are rejected with `LST8005`
- `baseSha256` is optimistic concurrency control: when present and the file's current digest differs, the patch is rejected with `LST8002`; chain transactions by feeding each response's `patchedSha256` into the next `baseSha256`
- the patched project is recompiled through the frontend and rustc (unless `--frontend-only`) with every patched file overlaid in memory, and the response carries the resulting diagnostics plus `verificationOk`
- writing is the default once operations apply; `--dry-run` validates and returns `patchedSource` without writing; `--require-clean` refuses to write when error diagnostics remain

Multi-file transactions:

- span/definition operations target the patched file; `rename` follows references wherever they live and rewrites **every file the symbol touches** in one transaction
- qualified references narrow to the symbol segment: rewriting `helper` in `(geometry/helper x)` replaces only the final segment, preserving the module prefix
- before writing, every target file is re-read and compared against the content resolution used; a file that changed underneath the patch refuses the whole transaction with `LST8013`
- writes roll back exactly: because resolution captures every file's original content, a write failure partway through restores already-written files byte-for-byte — a transaction lands whole or not at all
- responses carry `filesWritten` (paths), `patchedHashes` (per-file digests for chaining), and in `--dry-run` `patchedFiles` (per-file patched content) when more than one file is involved

Graph-aware operations:

- definition ids follow inspect's scheme: `function/<name>`, `struct/<Name>`, `enum/<Name>`, `macro/<name>`, resolved against the parsed surface syntax so they work even when the program does not type-check
- `insert-definition` adds blank-line separation automatically; position defaults to end of file, or use `before`/`after` with a definition id
- `delete-definition` consumes separation whitespace so the result stays conventionally formatted
- `rename` rewrites the definition token and every reference whose resolved inspect target is the id or `persistentId` — shadowing is respected because resolution is scope-aware. Renameable kinds: functions, macros (`defmacro`/`defsyntax`/`defproc`), consts, traits, impl methods, `letrec` functions, parameters, local/match/for bindings, structs, enums, type aliases (`deftype`), struct fields, enum variants, variant fields, trait methods, trait associated types, and lifetime parameters. New names are validated per kind: UpperCamelCase for types/variants/type aliases, value identifiers otherwise. Type-level rename is **type-directed** — field and variant references resolve against the receiver/scrutinee type, so two structs sharing a field name (or two enums sharing a variant name) rename independently, and shorthand struct/variant field patterns expand (`(Point x y)` -> `(Point (px x) y)`, `(Circle radius)` -> `(Circle (rad radius))`) so arm-body bindings keep compiling. Type references cover every position where type syntax appears: parameter/return/let/for annotations, struct fields, variant payloads, `make` type arguments, `as` casts, and `vector` element types, including inside macro arguments and user macro templates.
- rename is **self-verifying**: every rewrite target must slice exactly to the old symbol text. Expansion keeps natural spans, so references inside macro arguments rewrite the invocation and references inside user templates rewrite the defmacro; references inside *prelude* template expansions are retargeted to invocation spans and therefore fail the slice check, refusing the rename with `LST8008` rather than corrupting source
- rename requires a frontend-clean original (`LST8011` otherwise); definition operations require only a parse-clean original; raw span operations tolerate any content

Patch diagnostics use the `LST8xxx` range: `LST8001` malformed document, `LST8002` base hash mismatch, `LST8003` unknown operation, `LST8004` span out of bounds/inverted/mid-character, `LST8005` overlapping edits, `LST8006` unknown definition id, `LST8007` unrenameable definition kind, `LST8008` imprecise reference span, `LST8009` invalid replacement identifier, `LST8010` conflicting operation arguments, `LST8011` graph/definitions unavailable, `LST8013` write-time staleness or write failure.

## Rust interop

Lust interoperates bidirectionally with Rust crates with zero runtime glue:

### Calling Rust crates from Lust

Build the Rust crate to an `.rlib` (via `cargo build` or `rustc --crate-type lib`), declare it under `[extern]` in `lust.toml`, and bind functions with `defextern`:

```toml
[package]
name = "my-app"
entry = "main.lust"

[extern]
mymath = { rlib = "../mymath/target/release/libmymath.rlib" }
```

```lisp
(defextern my-add "mymath::add" ((a i64) (b i64)) i64)

(defn main () unit
  (println (my-add 20 22)))
```

`rustc` verifies the declared signature against the linked `.rlib` directly, and Lust's build cache hashes every extern artifact's SHA-256 so rebuilding a Rust dependency automatically invalidates cached builds.

### Exporting Lust libraries to Rust

Pass `--lib` to `lust build` or `lust emit`:

- `lust build mathlib.lust --lib` compiles a linkable `.rlib` (`target/lust/libmathlib.rlib`) with no `main` required, exporting `pub` Lust functions, structs, struct fields, enums, traits, and submodules as `pub` Rust items.
- `lust emit mathlib.lust --lib -o src/lib.rs` emits a standalone Rust crate root suitable for dropping directly into a Cargo package.

## Browser, WASM, WebGPU, and game platform

### Targets, conditional compilation, and embedded assets

`--target <triple>` is first-class across `lust check`, `emit`, `build`, and `test`; `[build].target` supplies a manifest default and CLI flags win. Browser artifacts use `wasm32-unknown-unknown`; target availability is detected through rustc/rustup and reported as `LST6022` with the exact `rustup target add` remedy. Cache keys include the target, edition, release mode, crate mode, crate graph, embedded assets, and extern inputs.

`(cfg pred form ...)` and `(cfg-if (pred form ...) ... (else form ...))` evaluate before module loading and inside expressions. Predicates include `wasm`, `native`, `target-arch`, `target-os`, `target-family`, `not`, `all`, and `any`. Inactive `(mod ...)` declarations do not load their files, so platform-specific dependencies and invalid embedded assets disappear completely on other targets.

`(include-str "path")` yields `str` and `(include-bytes "path")` yields `(vec u8)` at compile time. Paths are package/source-relative, reject parent traversal, and their canonical contents are hashed into the build cache key. `.wgsl` assets receive shader validation (below). `(repr C)` and `(repr transparent)` control Rust layout; `(derive Copy Pod Zeroable Default)` propagates validated extra derives. `(array T N)` lowers to `[T; N]` and supports literals, `array-repeat`, `array-len`, `array-get`, `array-set!`, `array-to-vec`, and `for` iteration. `size-of`, `align-of`, and safe `to-le-bytes` expose exact layout costs.

Bitwise and explicit-overflow integer primitives cover `bit-and`, `bit-or`, `bit-xor`, `bit-not`, `shl`, `shr` (shift count defaults to `u32`), `popcount`/`leading-zeros`/`trailing-zeros` (returning `u32`), `div-euclid`/`rem-euclid`, `wrapping-add`/`wrapping-sub`/`wrapping-mul`, `saturating-add`/`saturating-sub`/`saturating-mul`, and `checked-add`/`checked-sub`/`checked-mul` (returning `(Maybe T)` with expected-type propagation). Float constants and predicates cover `(inf)`, `(neg-inf)` (`f64` default, `f32` under float context), `is-nan?`, `is-finite?`, and `is-infinite?` (returning `bool`).

Collection, buffer, and UTF-8 helpers cover `(at-mut place idx)` returning `(mutref T)`, `(vec-with-capacity T cap)`, `(vec-clear! place)`, `(vec-truncate! place len)`, `(vec-insert! place idx val)`, `(vec-remove! place idx)`, `(vec-reverse! place)`, `(vec-contains? v val)` (matching `str` against `string` elements zero-cost without allocating), `(vec-extend! place other)` (explicit move), `(map-keys m)` / `(map-values m)` (explicitly cloning keys/values; generic parameters require `Clone`, `LST3034`), `(str-as-bytes s)` -> `(vec u8)`, `(from-utf8 bytes)` -> `(Result string string)` (zero-copy `String::from_utf8` on owned `(vec u8)`, borrowing `std::str::from_utf8` on references), and `(bytes-slice bytes lo [hi])` -> `(vec u8)` (explicit copy, coherent with `slice`).

Module-level constants `(defconst pub? name Type expr)` emit `SCREAMING_SNAKE_CASE` Rust `const` items (so lowercase parameters and locals shadow them cleanly without Rust `E0005` collisions); `rustc` enforces const evaluation. Type aliases `(deftype pub? Name target)` and `(deftype pub? (Name T ...) target)` expand transparently across declarations and expressions with cross-module `pub` visibility (`LST6008`), arity checks (`LST2021`/`LST2022`), prelude protection (`LST2045`), and cycle rejection (`LST2018`).

First-class tuples `(tuple A B ...)` (arity >= 2, `LST2002` otherwise) lower directly to Rust tuples `(A, B, ...)`. Construct with `(tuple e1 e2 ...)` (with element-wise expected-type propagation), project with `(tuple-get t idx)` (literal index bounds-checked), and destructure with `(tuple p1 p2 ...)` in `let`/`let*`/internal `define`/`for`. Struct construction supports update syntax `(make Struct (.. prev) (field val) ...)`, filling omitted fields from `prev` via Rust's `Struct { field: val, ..prev }` (duplicate bases report `LST3007`; `rustc` enforces move/`Copy` rules on remaining fields).

`match` supports scrutinees behind arbitrary `ref`/`mutref`/`rc` depth (with shared borrowing winning whenever any layer is shared or `rc`) and destructuring patterns for structs (`(Struct field (field pat) ..)`), tuples (`(tuple pat ...)`), fixed-size arrays (`(array pat ...)`), exclusive/inclusive integer and char ranges (`(range lo hi)` / `(range= lo hi)`), enum variants, literals, `or`-patterns, wildcards, and guards. Irrefutable struct/tuple/array patterns satisfy exhaustiveness directly; refutable struct matches without a catch-all report `LST3029`.

Bidirectional inference and error-handling extensions: comparisons propagate concrete operand types into shorthand variant constructors on either side (`(= opt (None))` and `(= (None) opt)`); closures accept unannotated parameter names `(fn (x y) ...)` when an expected `(fn ...)` type supplies matching arity; closures with explicit `-> ReturnType` annotations permit early `return` and `try` (unannotated closures still report `LST3012`); `(try expr map-err-fn)` converts `(Result T E)` errors into the enclosing function/closure error type; and `(with-context res msg)` wraps `Err(e)` into `(Result T string)` via `Display` (`LST3034` on unbounded generic errors).

Macro expressiveness: `defproc` bodies may invoke themselves recursively or call sibling `defproc` helpers while sharing the same 10,000-step cap and a 128-level call-depth cap (`LST4004`). `defsyntax` pattern variables accept optional fragment specifiers `x:ident` (symbols), `x:expr` (non-empty expressions), and `x:ty` (validated by `types::parse_type`), binding `x` in the template and rejecting unknown specifiers with `LST4001`.

`defgen` shares `defn`'s header parser, supporting optional lifetime parameters, generic type parameters, and trait bounds (lowered directly onto the emitted `LustGenN<...>` struct and `Iterator` impl). `defexport js` accepts numeric scalars, `bool`, `char`, `unit`, borrowed `str` parameters, owned `string`, and scalar `(vec T)` (rejecting borrowed `str` returns with `LST2050`); `defexport c` accepts numeric scalars, `bool`, `unit`, and concrete `(repr C)` / `(repr transparent)` structs (validated in a late pass after alias and layout resolution).

Enums support struct variants `(Variant (field Type) ...)` alongside unit and tuple variants (mixing named and positional fields inside one variant is rejected with `LST2003`). Construct via `(make Enum (Variant (field val) ...))` or shorthand `(Variant (field val) ...)` (with generic inference), match via `(Variant field (field pat) ..)` with full nested exhaustiveness checking (`LST3029`), and inspect/rename variant fields via `enum/Enum/variant/Variant/field/field`.

Local `letrec` bindings are first-class function values: referencing a `letrec` name in value position lowers to a closure wrapper forwarding to the inner `letrec` call (preserving captures and recursion). Inside `defgen` bodies whose element type is `(Result T E)` or `(Maybe T)`, `try` (and optional `map-err-fn` on `Result`) transitions the generator state machine to its done state before yielding `Some(Err(e))` or terminating with `None`; non-yielding nested `letrec` blocks also lower directly inside generator steps.

Trait expansion: `deftrait` supports supertraits `(super Trait1 Trait2 ...)` (resolved after registration, emitted as Rust trait bounds, and checked transitively for bounded generic calls), default associated types `(type Assoc DefaultType)` (automatically filled into `impl`s that omit them on stable Rust), and explicit `+ 'static` closure parameters `(cb (fn ...) static)` (lifting `LST2031` when storing trait-method closures). Inherent `(impl Type (method ...))` blocks emit `impl Type { ... }` and dispatch statically via `Type::method(...)`.

Nested bidirectional inference: `check_variant_shorthand` propagates expected enum type arguments into payload expressions (supporting nested shorthand such as `(Some (None))` and `(Some (Ok 42))`), and generic function calls run a 2-pass check that seeds substitutions from the expected return type and non-deferred arguments before checking bare-parameter closures and shorthand variant constructors (supporting calls such as `(apply-to 41 (fn (n) (+ n 1)))` and `(id-fn (None))`).

Trait objects and generic traits/impls: `(dyn Trait)` (behind `(ref (dyn Trait))` / `(mutref (dyn Trait))`) lowers to Rust `dyn Trait` with vtable dispatch through `Trait::method(...)` and implicit ref coercion in `let`, `return`, function results, and monomorphic call arguments when an impl is registered. `deftrait` accepts generic parameters `(deftrait (Name T (U Bound) ...) ...)`, and `impl` accepts optional type parameters, trait type arguments, and generic target types (`(impl (T ...) Trait|(Trait A...) for Type|(Type A...) ...)` and inherent `(impl (T ...) (Type T ...) ...)`).

`inspect --json` definitions carry additive `contentHash` (SHA-256 hex of the definition's source slice) and `persistentId` (`<kind>:<first-16-hex>`) fields alongside the existing path-based `id` used by `patch`/`rename`. Unfiltered budgeted `inspect` (`--max-bytes` / MCP `maxBytes`) runs `inspect::apply_inspection_budget` to avoid hashing or constructing JSON objects for trimmed items (byte-identical to `schema::apply_max_bytes`). `lust mcp` exposes **25** tools: the build/edit surface (`check` incl. `errorsOnly`, `inspect`, `expand`, `emit`, `build` incl. `separate`, `fix` incl. `hint`/`function`/`allHints`, `run`, `patch`, `fmt`, `test`, `new`, `cache`, `registry`, `map-trace`, `guide`, `doc`, `batch`) plus compact in-process queries (`symbol`, `references`, `callers`, `callees`, `explain`, `tree`, `outdated`, `audit`). Long-running or artifact-producing tools still isolate subprocess execution with dedicated stdin writer threads so stdout remains pure JSON-RPC and large stdin cannot deadlock.

Effect and capability tracking (`src/effects.rs`): the compiler infers transitive effects (`pure`, `io`, `fs`, `net`, `thread`, `gpu`) for every function via fixed-point call-graph propagation and surfaces them additively as `"effects": [...]` on `inspect --json` definitions. Functions may declare an optional `(effects pure | io fs net thread gpu ...)` clause immediately before the body; exceeding the declared boundary or naming an unknown effect reports `LST3044`.

Ownership hints (`src/ownership.rs`): `inspect --json` exposes additive `ownershipHints` recommending `(ref T)` for non-public owned parameters that are only borrowed or inspected, and flagging redundant `(clone expr)` on concrete `Copy` scalars. Redundant scalar clones also emit warning `LST3502` with a `behavior-preserving` `remove-redundant-clone` fix executable via `lust fix`.

Incremental fingerprint database (`src/db.rs`): content-addressed per-module and per-definition SHA-256 records persist atomically inside the cache directory (including additive `deps`, `reexport_digest`, `impl_digest`, and `cyclic_modules`). `diff` computes Tarjan SCC cycles and the full transitive reverse-dependency closure (`invalidated_dependents`) over changed/removed modules, re-export digests, and trait/inherent `impl` digests, and `preserve_rlibs` refuses stale `.rlib` reuse on invalidated or cyclic modules. Records are keyed per canonical project entry as `incremental-db-<hash>.json` so alternating projects do not overwrite each other; the latest snapshot is also mirrored to `incremental-db.json` for `lust cache status|stats --json` (`cyclicModules`, `hitRate`, `totalHitRate`). Local registries accept an optional `index.json` discovery catalog (built via `packages::build_registry_index`): `resolve_registry` enforces yank flags and SHA-256 integrity recorded in `index.json` (`LST6025`).

Cooperative concurrency (`std/concurrency.lust`): provides `CancelToken` (`cancel-token`, `clone-token`, `cancel!`, `cancelled?`, `check-cancelled` over `(arc-mut bool)`), `join-all!` (joins every handle in `(vec (thread T))` in order, returning the first panic message if any thread panicked), monotonic deadline helpers (`deadline-from-now`, `deadline-remaining`, `deadline-exceeded?`, `check-deadline`), `poll-until`, `join-timeout-ms`, and `select-first` built on the `thread-finished?` (`JoinHandle::is_finished`) builtin. Native-only threading functions and thread-spawning tests are gated under `(cfg native ...)` so `lust check std/concurrency.lust --target wasm32-unknown-unknown` succeeds cleanly. Across `std/*.lust`, typed error enums follow the uniform `<Mod>Error` + `<mod>-error-message` + inline `deftest` pattern: `IoError` (`std/io.lust`), `JsonError` (`std/json.lust`), `CsvError` (`std/csv.lust`), `FsError` (`std/fs.lust`), `ConcurrencyError` (`std/concurrency.lust`), `ArgError` (`std/args.lust`), and `PathError` (`std/path.lust`). `lust cache status|stats --json` includes additive `incrementalDb` module/definition counts and `hitRate`/`totalHitRate`.

WebGPU 3D/robustness (`host/lust-wgpu` + `std/wgpu.lust`): `request_device` registers `on_uncaptured_error` and `set_device_lost_callback` surfacing straight into `last_error()`. `destroy-device` drops the surface/target and calls `device.destroy()`. `create-pipeline-3d` configures `strip_index_format` (`0=None`, `1=Uint32`, `2=Uint16`), `cull_mode`, `front_face`, blend mode (`replace`/`alpha`/`additive`/`multiply`), depth format (`Depth32Float`/`Depth24Plus`), depth write/compare, and MSAA `sample_count` (`1` or `4`); `create-depth-texture`, `create-render-target-rgba8`, `create-storage-texture-rgba8`, `begin-target-frame` (multi-pass `LoadOp::Load` + optional depth attachment), `draw-indirect`, and `draw-indexed-indirect` extend the host without breaking existing 2D/compute signatures. `create-depth-stencil-texture` (`Depth24PlusStencil8` with `stencil_ops` enabled automatically in `begin-target-frame`), `create-texture-rgba8-mipmapped` (checked multi-level upload), `create-bind-group-layout` / `create-bind-group-explicit` / `destroy-bind-group-layout`, and the timestamp-query chain (`create-timestamp-query-set` / `write-timestamp` / `resolve-query-set` / `destroy-query-set` against a `TIMESTAMP_QUERY`-enabled device) complete the 3D/multi-pass WebGPU surface. `host/lust-wgpu::init_surface` accepts any `Into<wgpu::SurfaceTarget<'static>>` (such as `Arc<winit::window::Window>`), sharing the same `DeviceState`, pipelines, and `std/wgpu.lust` API across desktop and browser without forcing a windowing crate dependency on headless builds.

`backend::compile_cached_rlib` compiles standalone Rust library modules (leaf modules without `crate::`/`super::` references) into content-addressed `.rlib` artifacts under `<cache_dir>/rlibs/`, reusing cached artifacts on exact `(version, rustc, target, crate_name, source)` hash hits, recording per-run `rlibHits`/`rlibMisses` and cumulative `totalRlibHits`/`totalRlibMisses` in the per-project incremental DB, and reporting `rlibCount`/`rlibBytes` in `lust cache status --json` (`cache prune`/`clear` manage `<cache_dir>/rlibs/` alongside root cache entries; `LUSTCACHE1` bundles round-trip `rlibs/*.rlib` with traversal checks). `lust registry index DIR [-o PATH] [--json]` generates deterministic `index.json` catalogs atomically, `lust registry fetch URL_OR_PATH [-o PATH] [--json]` fetches static-HTTP/file catalogs with offline cache fallback under `<cache_dir>/registry-index-cache/`, and `packages::cache_verified_package` snapshots verified package directories under `<cache_dir>/packages/` with a `.verified` SHA-256 sentinel. `[workspace] members = [...]` manifests are supported by `lust tree`, `lust outdated`, and `lust audit`. Compile-time WGSL evaluation remains on external `.wgsl` validated by `naga` (`LST6027`) plus `std/wgsl.lust` rather than adding a redundant compiler-native WGSL translator.

`v5.0` additions: variadic chained comparisons (`=`, `<`, `<=`, `>`, `>=`) lower through single-evaluation ownership-safe temporaries (`!=` remains strictly binary via `LST3003`); `read-bytes` (`EFFECT_FS`, `LST6028` on browser) and `mono-time-ns` (`EFFECT_IO`) back pure-Lust tooling (`scripts/*.lust`); native `thread-scope` (`std::thread::scope` borrowing without `move`/`'static`, `LST6028` on browser), typed `mpsc`/`oneshot` channels in `std/concurrency.lust`, and cross-target zero-`unsafe` `async-select`/`async-timeout` extend concurrency; `src/effects.rs` propagates effects through trait/`dyn Trait`/default methods, `FnValue`, and `Print`/`Stream` operands; `src/ownership.rs` adds `mutref-param`, `unused-let`, `dead-defn`, and `redundant-lifetime` hints; `host/lust-wgpu` and `std/wgpu.lust` add explicit `pipeline_layout` handles, MSAA resolve-target passes, `frame_set_viewport`, `frame_set_scissor_rect`, `frame_set_stencil_reference`, `resolve_query_set` (`KIND_QUERY_RESOLVE = 5`), `write_texture_region`, and `copy_texture_to_texture`; `host/lust-game` adds `audio_set_voice_gain`, `request_fullscreen`, `exit_fullscreen`, `request_pointer_lock`, and `exit_pointer_lock`, paired with `fixed-alpha` and `InputRecorder` in `std/game.lust`; and `std/math.lust` completes the 3D helper set (`mat4-look-at`, `mat4-ortho`, `mat4-scale`, `mat4-from-quat`, `mat4-transpose`, `mat4-transform-vec4`, `mat4-inverse`, `quat-mul`, `quat-slerp`, `vec3-lerp`, `lerp-f32`, `clamp-f32`).

`v6.0` additions: context-efficient `inspect` slicing (`--summary`, `--symbol`, `--callers`, `--callees`, `--effects-only`, `--hints-only`, `--max-items`, and file/kind filters), filtered `guide --section`/`--lookup`, `lust explain` for registered Lust and remapped rustc codes, Lust-vocabulary ownership help appended to rustc backend diagnostics, exact `TextEdit`s/`fixId`s on actionable `ownershipHints` (including `dead-defn`) wired into LSP `codeAction`, compact in-process MCP graph/explain queries (then 23 tools; 24 as of `v9.0` with `doc`), workspace-aware `lust check`/`build`/`test --member`, directory/stdin formatting, `patch` `persistentId` targeting, macro (`defmacro`/`defsyntax`/`defproc`) and `deftype` alias rename, shorthand struct/variant-pattern rename expansion, `apply-hint` (with optional `"function"` disambiguation), `change-signature` (`appendParams`/`removeParams`/`reorderParams`), and `inline-function`, per-project incremental DB files, `.rlib` inclusion in offline cache bundles, `lust doc`, `lust watch`, live Chromium coverage for `examples/webgpu_3d/`, and `host/lust-game` + `std/game.lust` `StereoPannerNode`, async `Clipboard`, and persistent `ResizeObserver` APIs.

### Browser build and serve pipeline

`lust build --web [--prod] [--verify-budgets] [-o DIR]` implies `wasm32-unknown-unknown`, validates the wasm magic/version, and emits a self-contained bundle:

- `index.html` with `#lust-canvas`, `#lust-status`, and `[web].scripts` module tags
- ABI-aware `loader.js` (raw `lust_start` ABI or wasm-bindgen glue)
- `.wasm` (plus wasm-bindgen JS glue when needed)
- `<stem>.lustmap.json` generated by the same source-map engine as `lust map-trace` (omitted when `--prod` is set, emitting `LUST_MAP_URL = ""` so `loader.js` skips the fetch)
- `[web].scripts` and `[web].assets` copied under their package-relative paths

With `--prod`, `brotli`/`gzip` precompresses `.wasm` plus companion text assets (`index.html`, `loader.js`, and bindgen `{stem}.js`) to `.br`/`.gz` siblings when those compressors are installed, and switching between dev and `--prod` removes stale `.lustmap.json` or `.br`/`.gz` artifacts. With `--verify-budgets`, `[web].max_wasm_bytes` and `[web].max_wasm_br_bytes` ceilings are enforced (`LST6029`).

The bindgen pipeline runs in-process through `wasm-bindgen-cli-support` pinned to the matching `wasm-bindgen` crate version. `wasm-opt -Oz` is used when installed; its temporary output is atomically renamed only after success. Browser println/eprintln lower to console host imports and clocks lower to `performance.now()`; blocking filesystem/environment/process/thread/sleep builtins are rejected with `LST6028` and action-oriented help before backend compilation.

`lust new --webgpu` scaffolds a self-contained runnable triangle package by copying the current `std/wgpu.lust`, `std/game.lust`, and `host/lust-wgpu`/`host/lust-game` sources embedded in the compiler. It runs natively as a deterministic headless checksum oracle and in the browser as a resizing WebGPU canvas; the browser smoke verifies both the template shape and live boot (including a `--disable-unsafe-webgpu` WebGL2 fallback pass).

`lust daemon [--port N | --unix PATH] [--json]` runs a local warm workspace daemon bound strictly to loopback TCP (`127.0.0.1:<port>`) or an owner-only (`0o600`) Unix socket (refusing symlinks and non-loopback client addresses), serving concurrent clients on worker threads. It caches `CompileResult` and `Inspection` graphs keyed by canonical entry path with a `(size, mtime_ns)` metadata fast path before falling back to SHA-256 content fingerprints (`ping`, `stats`, `check` — with `file`/`startByte`/`endByte` diagnostic spans — `inspect`, `explain`, `doc`, `symbol`, `references`, `clear`, `shutdown`). CLI `check`/`inspect` (including `--symbol` queries), `lust mcp` (`check`/`inspect`/`symbol`/`references`/`doc`/`explain`), LSP `lust.explainDiagnostic`, and clean-on-disk LSP pull diagnostics (`textDocument/diagnostic`) and `publishDiagnostics` pushes (`didOpen`/`didChange`/`didSave` with editor content matching disk, frontend-only like the pull path) auto-discover `LUST_DAEMON_ADDR` or `unix:$XDG_RUNTIME_DIR/lust.sock` and fall back in-process when unset or unreachable. Daemon-routed responses carry the same content `etag` and definition/reference/entry payloads as the in-process path (verified by cross-process parity tests); the MCP layer additionally strips `ownershipHints` and `definitions` exactly as its in-process query tools do, and `inspect`-family responses report `daemonCache` hit/miss additively.

`lust run FILE [--release] [--dev] [--map-trace] [--json] [-- ARGS...]` executes the built binary; `--dev` (also on `lust build`, mutually exclusive with `--release`) suppresses a manifest `release = true` pin for fast iteration — `(cfg release)`/`(cfg debug)` follow the effective profile, dev codegen uses `opt-level 0` direct rustc emission or Cargo's dev profile (incremental-friendly, no fat LTO/codegen-unit-1 release tuning) — measured on a 3.4k-line WebGPU project as a ~2.8x warm edit-rebuild speedup (`884 ms` -> `319 ms` cargo-side); `--map-trace` writes `<stem>.lustmap.json` beside generated Rust and remaps panic/stack frames on stderr back to `.lust:LINE:COL`.

`lust serve [DIR] [--port N] [--tls-cert CERT.pem --tls-key KEY.pem]` is a zero-dependency-by-default loopback dev server (`--tls-cert`/`--tls-key` require rebuilding with `--features serve-tls`, backed by optional `rustls` + `rustls-pki-types` and emitting `https://...`) with `application/wasm`, `application/manifest+json` (`.webmanifest`), `Accept-Encoding` negotiation for `{file}.br`/`.gz` siblings (brotli preferred, `x-gzip` alias, `;q=0` exclusions, wildcard `*`, `Vary: Accept-Encoding` whenever any safe sibling exists, canonicalize-prefix symlink guard), encoding-specific `ETag` + `If-None-Match` (`W/`, comma lists, `*`) returning `304 Not Modified` (`Cache-Control: no-cache`), COOP/COEP/`nosniff` headers, percent-decoded canonical path-traversal rejection, bounded request-line/header reads and socket timeouts, `HEAD` support, and `/__lust_reload` Server-Sent Events. Reload scanning is recursive, symlink-cycle-safe, depth-capped, and covered by the browser smoke oracle.

Browser panic hooks use the bundle map to translate Rust panic locations into `.lust` coordinates and macro expansion stacks (`[lust panic] file.lust:line:col (macros: a > b)`), preserving that precise status instead of overwriting it with the trailing wasm `unreachable` trap.

### Expanded foreign function interface and futures

`defopaque` declares a foreign Rust type alias as a non-constructible opaque handle usable in extern signatures and local trait impls. `defextern` target specifiers are:

- `"crate::path"` — associated/free Rust function
- `(method "name")` — method call on the first receiver
- `(callback "crate::path")` — closure/callback entry point; function parameters are required to be `'static`-safe
- `(async "crate::path")` — a Rust future exposed as `(future T)`
- `(js "name")` — JavaScript global import on the wasm-bindgen browser ABI (accepts numeric scalars, `bool`, `char`, `unit`, borrowed `str` param-only, owned `string`, scalar `(vec T)`, zero-copy scalar `(ref (vec T))` / `(mutref (vec T))` param-only views lowered to `&[T]` / `&mut [T]`, and concrete flat `#[repr(C)]` structs with scalar/`bool` fields; borrowed `str` and slice returns fail with `LST2050` guidance)
- `(c "name")` — trusted C import restricted to concrete C-shaped scalar signatures (`i32`, `u32`, `f32`, `f64`, `bool`, `unit`)

Extern functions can be generic and can declare external Rust trait bounds (`(rust "std::marker::Copy")`, `(rust "bytemuck::Pod")`). `defexport js` emits a wasm-bindgen export; `defexport c` emits an `extern "C"` symbol. The checker validates ABI/target combinations and signature shapes up front, while rustc remains the final authority.

`defasync` functions return `(future T)`. `(await future)` works inside async functions; `(block-on future)` uses a safe no-dependency waker on native targets; `(spawn-local future)` schedules browser futures through `wasm-bindgen-futures::spawn_local`. Expected-type propagation flows through async generic returns, so annotations such as `(vec i64)` can direct `block-on`/`await` inference without temporaries. Browser callbacks are persistent `'static` closures registered once rather than leaked per animation frame.

### WGSL shader workflow

`(wgsl "...")` is a checked inline shader literal yielding `str`. Embedded files ending in `.wgsl` are validated when included. Both paths run naga parsing and semantic validation with strict capabilities and report `LST6027`: asset errors are attributed to the `.wgsl` file/span; literal errors are attributed to the literal call site with the naga detail preserved. Shader contents participate in cache invalidation, and inactive `cfg` branches are not validated.

`std/wgsl.lust` is an optional macro-library slice built from `defproc`/`defsyntax`. Its fragment builders assemble common `@fragment` shaders but still emit compile-time `(wgsl "...")` literals, so malformed generated WGSL fails the build. A full homoiconic WGSL translator is deliberately not part of v3: with the current macro expansion order it would either construct shader text at runtime (losing naga validation and precise spans) or require a richer compiler-native recursive compile-time evaluator. External `.wgsl` files are therefore the primary production shader path.

### `std/wgpu.lust` and `host/lust-wgpu`

`std/wgpu.lust` exposes explicit nonzero handle types for devices, shaders, buffers, pipelines, compute pipelines, textures, samplers, bind groups, frames, and compute passes (plus `write-buffer-slice` for partial uploads and native `readback-save-png` backed by zero-dependency RFC 2083 `encode_png_rgba8`). Handles are small `u32` wrappers with explicit teardown (`destroy-buffer`/`destroy-texture`/`destroy-sampler`/`destroy-shader`/`destroy-pipeline`/`destroy-compute-pipeline`/`destroy-bind-group`); destruction invalidates every copy of that host id deterministically and direct later use fails through `last-error`; buffer/texture teardown calls wgpu `destroy` rather than merely dropping host references. Construction failures panic with the host error while command failures return booleans for explicit policy. `Frame` and `ComputePass` are move-only tokens consumed by their end operations.

`host/lust-wgpu` implements the backend with `wgpu`: browser canvas/surface or headless/offscreen devices, WebGPU plus GL fallback configuration (requesting `wgpu::Limits::downlevel_webgl2_defaults()` on `Backend::Gl`, clamping surface dimensions to `device.limits().max_texture_dimension_2d`, setting `GlFenceBehavior::AutoFinish` on wasm so GL readbacks resolve deterministically, and exposing `surface_is_srgb` / shared `choose_surface_format` for gamma parity), explicit vertex/index/uniform/storage buffer creation/upload/readback and deterministic `destroy-*` resource teardown, wrap-safe nonzero handle allocation, RGBA8 texture upload, sampler creation with explicit address modes (`Repeat`/`ClampToEdge`/`MirrorRepeat`) and comparison samplers for shadow-map lookup, render/compute pipeline creation with generalized color target formats (surface/`rgba8`/`rgba8-srgb`/`rgba16float`, or none for depth-only pipelines), `rgba16float` render targets, depth-only frame passes, bind groups (layout kinds 6/7 for sampled depth textures and comparison samplers), indexed/instanced drawing, resize, and deterministic offscreen checksum readback. Typed buffer operations require `bytemuck::Pod`; GPU copies and readbacks are explicit, validate window bounds before allocating staging buffers or submitting GPU copies, and complete deterministically on native targets via `PollType::Wait` (handling disconnected map channels without spinning). Queue uploads additionally validate WebGPU's 4-byte-aligned offset/size contract up front rather than hiding read-modify-write copies or surfacing backend validation failures. Native headless initialization prefers high-performance adapters but retries fallback adapters for portable CI oracles. The browser smoke exercises both render and compute paths live under headless Chromium (plus a `--disable-unsafe-webgpu` WebGL2 fallback pass); with SwiftShader backing both ANGLE and Dawn/Vulkan it also validates that the visible game canvas reaches the compositor rather than regressing to the known blank-white headless-Linux failure mode.

### `std/game.lust` and `host/lust-game`

`std/game.lust` provides the browser game platform layer: persistent `requestAnimationFrame` loop registration, fixed-timestep accumulator helpers plus render interpolation (`fixed-alpha`), edge-aware keyboard input, mouse/pointer/multi-touch state, gamepad polling, deterministic `InputRecorder` helpers, canvas size/origin/CSS/DPR tracking (batched into one DOM layout read per `canvas-size` call), status/title control, fullscreen and pointer-lock requests/exits, Web Audio beep/decode/play/stop/per-voice-gain/per-voice-pan handles plus explicit decoded-buffer teardown (`destroy-audio`) and autoplay-policy resume on real input gestures, async `Clipboard` read/write (`clipboard-read-text`/`clipboard-write-text`), persistent `ResizeObserver` (`resize-observe`/`resize-take-changed?`/`resize-last-width`/`resize-last-height`/`resize-unobserve`), async byte `fetch`, and input-frame edge clearing. Host failures are explicit through `last-error` or wrapper panics — no hidden global game object or GC.

Profiler hooks are machine-first: `performance-mark` and `performance-measure` call the browser Performance API, `frame-stats-json` reports frame count, callback CPU milliseconds (last/average/worst), presentation intervals, and exact wasm linear-memory footprint/delta/peak, and `memory-stats-json` reports current linear-memory bytes/pages. Memory numbers measure allocation pressure and footprint growth; they are not fabricated live-allocation counts because Rust allocators may retain pages.

`examples/webgpu_game/` dogfoods the platform as a playable game with fixed-timestep simulation, keyboard/pointer/gamepad merging, procedural sprite texture/sampler, instanced custom WGSL rendering, decoded looping audio, bundled assets, resize/DPR handling, pause/restart input, and deterministic native/browser checksum oracles. `examples/webgpu_compute/` dogfoods storage-buffer compute dispatch and typed readback. `examples/webgpu_3d/` dogfoods explicit pipeline/bind-group layouts, depth, back-face culling, mipmaps, and 3D math plus a multi-pass HDR render pipeline — depth-only shadow-map pass from an orthographic sun with rotated poisson-disk PCF soft shadows through the hardware comparison sampler, 4x MSAA scene pass into `rgba16float` (resolved through `begin-target-frame-resolve`) with Blinn-Phong specular feeding genuine HDR glints and overbright emissive albedo, mip-chain bloom (bright-pass, energy-preserving downsample pyramid, in-shader additive upsamples), and an exposure-controlled ACES tonemapped composite with correct hardware/manual gamma handling — verified by a native shadow-on/shadow-off checksum-difference oracle printing per-pass GPU microsecond timings through the timestamp-query chain, plus a live Chromium smoke oracle. All are built in release mode with `lust build --web --locked` in the browser smoke.

## Hardened execution, paths, and reproducibility

- `run-program` executes directly without a shell and writes optional `stdin` on a dedicated thread so large stdin/stdout payloads (>64 KB) cannot deadlock; `BrokenPipe` when a child exits early is handled cleanly rather than surfacing as an error. `run-program-inherit` shares the direct-execution/no-shell boundary while leaving all three standard streams attached for interactive terminal programs.
- Manifest path hardening rejects unsafe `[package].name` values (empty, leading `.`, path separators, `..`) and absolute or parent-traversing `[package].entry` paths (`LST6020`).
- Code emission orders structs, enums, functions, traits, and impls deterministically (independent of `HashMap` iteration order), guaranteeing byte-identical generated Rust across runs.
- Build, generated-source, web-bundle, and check caches write atomically via `create_new` sibling temp files and replacing renames (`src/fsutil.rs`), sort module/extern inputs in the cache key, verify the SHA-256 digest of cached output binaries before skipping `rustc`, and honor `LUST_CACHE_DIR` when set.

## MCP server

`lust mcp` runs a Model Context Protocol server over the stdio binding: newline-delimited JSON-RPC 2.0, one message per line, no embedded newlines, nothing but protocol messages on stdout. Protocol version `2025-06-18`. EOF on stdin shuts the server down; the server is sequential.

Tools (**25** total): `check` (optional `target`, `frontendOnly`), `inspect` (full graph or compact filtered slices; includes `persistentId`, `contentHash`, `effects`, `ownershipHints`, and lazy `apply_inspection_budget` under `maxBytes`), `expand`, `emit` (optional `target`, `lib`), `build` (optional `target`, `output`, `release`, `dev`, `lib`, `web`, `locked`), `fix`, `run`, `patch` (requires array `operations`, optional `baseSha256`; includes `extract-constant` and `change-signature` `"arity"`), `fmt` (optional byte `range`, atomic write), `test` (optional `filter`, `target`, `parallel`, `jobs`, `snapshot`, `updateSnapshots`, `bench`, `benchIters`), `new`, `cache` (`status`/`stats`/`prune`/`clear`/`export`/`import`, optional `dir`/`maxEntries`, `destructiveHint: true`), `registry` (`index`/`fetch`, `dir`, optional `output`), `map-trace`, `guide` (optional `section`/`lookup`), compact query tools `symbol`, `references`, `callers`, `callees`, `explain`, `tree`, `outdated`, `audit`, `doc`, and `batch`. Every tool validates argument types strictly (`-32602` on wrong types, non-array `operations`, empty strings, or negative `maxEntries`/`jobs`/`benchIters`) and declares MCP `annotations` (`readOnlyHint`, `destructiveHint`) and `outputSchema`; the server also supports `resources/*`, `prompts/*`, `logging/setLevel`, `notifications/progress`, and `notifications/cancelled`. Symbol/reference/callgraph and explain queries run in-process rather than shelling back out to the CLI.

`run` and subprocess-backed tools share `run_command_with_stdin`: optional `stdin` is written on a dedicated thread (avoiding >64 KiB pipe deadlocks and ignoring only `BrokenPipe`), and when omitted `stdin` is bound to `Stdio::null()` so child processes can never consume or stall the MCP JSON-RPC transport.

Tool-level failures (compile errors, invalid patches, missing files) arrive as `isError: true` results carrying the frozen `schemaVersion: 1` envelope so calling agents can read diagnostics and self-correct. Malformed protocol requests return standard JSON-RPC error codes: `-32700` (parse error), `-32601` (method not found), `-32602` (invalid params, missing/empty `path`, unknown tool), `-32603` (internal execution error).

`run`/`build` artifacts are written under `target/lust` of the server's working directory, matching CLI behavior.

## Canonical formatting

The formatter emits one canonical parentheses-only layout for a file, a recursively discovered directory tree (`lust fmt DIR`, skipping hidden directories and `target/`), or standard input (`lust fmt --stdin` / `lust fmt -`). `--range START:END` formats only intersecting top-level forms while leaving surrounding bytes untouched. It understands special forms including `defn`, `defasync`, `defgen`, `defexport`, `(effects ...)` headers, `defstruct`, `defenum` (including `pub` header placement and multi-line struct variants), `deftype`, `defconst`, `deftrait`, `impl`, `defmacro`, `defsyntax`, `defproc`, `deftest`, `cfg`, `cfg-if`, `let`, `let*`, `letrec`, `define` function form, `if`, `while`, `for`, `do`, `unwind-protect`, `match`, `case`, and `quasiquote`. `fmt --write` writes atomically and preserves comments in every position:

- whole-line comments take their own line at the indentation of the position they precede
- trailing comments append to the line they follow, and force the next item onto a fresh line
- any list containing comments is multiline, because a flat line cannot hold them
- comments between header items of a special form keep the form's one-body-item-per-line layout instead of degrading to generic wrapping
- comments in the final gap before a closing delimiter push the delimiter onto its own line, since nothing may follow a comment on its line
- documented bindings keep the canonical `let` shape: `(let ((x i64 5)  ;; note` continues on following lines

Formatting is total: there is no position a comment can occupy that `fmt` rejects or drops.
