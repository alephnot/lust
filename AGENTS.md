# Agent notes for the Parenthium repository

## Fast verification tiers

Use the narrowest tier first; `./verify` is the full local gate:

1. `cargo check` — fast compile validation
2. `cargo test --lib` — parser/expander/checker/codegen unit tests
3. `cargo test --test end_to_end` — CLI, JSON, macro, ownership-remap, and repair tests
4. `python3 bench/run.py` — benchmark suite (runtime parity vs handwritten Rust, compile-latency scaling); measures, never gates. `bench/kernels/*.pth` compile in `./verify` so they cannot bitrot
4. `cargo clippy --all-targets -- -D warnings` — lint gate (currently clean)
5. `cargo test` — full suite

Example matrix when language semantics change:

```sh
for f in examples/*.pth; do cargo run --quiet -- check "$f" >/dev/null || exit 1; done
```

## Invariants that matter

- Do not weaken explicit type annotations, explicit `clone`, or the no-implicit-numeric-conversion rules without an explicit design decision.
- rustc is the ownership/borrow authority. Do not implement ad hoc ownership guessing in the frontend; frontend mutability checks are only early place-shape validation.
- Never expose raw generated-Rust text edits as Parenthium fixes without translating them into valid `.pth` surface syntax.
- Source spans are part of the compiler contract. When adding typed AST nodes or codegen forms, preserve fine-grained spans for names, types, and expressions.
- Backend fixes remain `manual-review` by default even when rustc says they are machine-applicable; ownership repairs can have real cost.
- `schemaVersion` changes require a compatibility decision. Consumers may rely on additive unknown-field tolerance.
- `fmt --write` must not silently delete comments; inside-form comments are preserved positionally — whole-line comments take their own line, trailing comments append to the line they follow
- Generated Rust in `target/pth` is an artifact; edit `.pth` sources or `src/codegen.rs`, never the generated output.
- String builtin operands must never be consumed: emission is method-call style precisely because Rust auto-borrows receivers, and non-receiver operands emit borrowed when owned. Results are always owned — no lifetimes exist to express borrowing.
- Comparison operators peel one reference layer per side because they inspect rather than consume; emission dereferences reference operands back to homogeneous places.

## Useful machine surfaces

- `pth guide --json` — machine-readable implemented grammar and roadmap
- `pth check FILE --json` — normalized frontend/backend diagnostics
- `pth inspect FILE --json` — resolved definitions/references
- `pth expand FILE` — macro-expanded source
- `pth fix FILE --dry-run --json` — repair preview and verification result

## Current implementation risks

- macro provenance is single-slot and expansion is unhygienic; prelude template pieces are retargeted to invocation spans because synthetic `<prelude>` coordinates are meaningless in user files
- the formatter is total over comment positions; the one structural degradation is that comments between a special form's header items drop that form to generic layout
- modules exist (single-directory, whole-program, circular imports tolerated) but macros are file-local and separate compilation is absent; user-defined traits and explicit lifetimes are absent; closures exist as annotated (fn ...) literals valid everywhere — defn boundaries emit impl Fn, storage positions box automatically (Box<dyn Fn>), and closure-taking closures/currying work; defn parameters of function type cannot enter storage; generics support type parameters on structs/enums/functions with local inference and trait bounds on function type parameters (Clone/Copy/PartialEq/Eq/PartialOrd/Ord/Display/Debug), but no user-defined traits or higher-kinded parameters
- named struct/enum definitions intentionally reject direct reference-typed fields with `PTH2017` until lifetimes exist; references can instantiate generic type arguments when rustc can track them
- direct nominal type recursion is rejected with `PTH2018`; recursion must cross vector indirection in v0
- `src/main.rs` contains most CLI orchestration and is due for modularization as the protocol grows; `src/mcp_server.rs` is a bin-crate module sharing its helpers, and the patch engine itself lives in the library at `src/patch.rs`
- graph-aware rename verifies every rewrite target slices exactly to the old symbol; expansion keeps natural spans so rename works inside macro arguments (rewrites invocations) and user templates (rewrites the defmacro), with `PTH8008` as the residual safety net
- type-level rename is type-directed: the checker records member references (fields/variants at access/construction/pattern/place sites) in a side table at resolution time, and type-name occurrences via the parse_type_with_refs collector; inspect classifies them against the struct/enum registries and derives owners by span containment
- patch operations all address original-document byte coordinates and apply atomically; see SPEC.md "Patch transactions" before touching `src/patch.rs`
- user-defined traits: `deftrait` methods are signature-only with a mandatory `Self`/`(ref Self)`/`(mutref Self)` receiver; impl method bodies check as ordinary functions after AST-level substitution of `Self` for the implementing type (value idents are lowercase, so bare Self symbols are unambiguous). Dispatch is static — the receiver type with refs peeled selects the impl; emission is uniform `Trait::method(args)`. Trait method types parse leniently during registration (like struct fields) and validate in the late pass — eager validation breaks order-free registration. Type existence validation belongs in late passes, never in registration-time parsing
- patch transactions are multi-file: rename distributes edits across the project (edits carry a `file` key), verification overlays every patched file, writes re-verify freshness per file (`PTH8013`) and roll back exactly on failure. Qualified references narrow to the final segment before rewriting
- modules: `(mod name)` loads `name.pth` beside the declaring file. Inside the checker, type/function registry keys are canonical (`module/name`; bare for the root module) while `Checked*` nodes keep simple names plus a `module` field. `check` compiles entrypoint-less code as a library crate (`--crate-type lib`, dead-code suppressed because a library is a partial crate by construction) and never requires main; `build`/`run` validate a root-module main. Diagnostics carry an optional `file` field for per-file attribution; rendering resolves through `CompileResult.files`. Module files compile standalone as libraries, which is also how `pth fix` can repair them
