use serde_json::{Map, Value, json};

fn insert_str(map: &mut Map<String, Value>, key: &str, value: &str) {
    map.insert(key.to_owned(), Value::String(value.to_owned()));
}

fn insert_strs(map: &mut Map<String, Value>, key: &str, values: &[&str]) {
    map.insert(
        key.to_owned(),
        Value::Array(
            values
                .iter()
                .map(|s| Value::String((*s).to_owned()))
                .collect(),
        ),
    );
}

#[inline(never)]
fn guide_language() -> Value {
    let mut m = Map::new();
    insert_str(&mut m, "name", "Lust");
    insert_str(&mut m, "version", env!("CARGO_PKG_VERSION"));
    insert_str(&mut m, "fileExtension", ".lust");
    insert_str(&mut m, "status", "stable v1.0.0");
    Value::Object(m)
}

#[inline(never)]
fn guide_commands() -> Value {
    let mut m = Map::new();
    for (k, v) in [
        (
            "check",
            "parse, macro-expand, type-check, compile metadata through rustc/Cargo for native or wasm targets, and report normalized diagnostics (--errors-only omits warnings/notes); workspace roots check every member or one --member",
        ),
        (
            "expand",
            "print macro-expanded Lust source (accepts a file or package directory)",
        ),
        (
            "emit",
            "print or write generated Rust source (--lib exports pub items as pub Rust; --target selects ABI; --source-map emits .rs -> .lust mappings)",
        ),
        (
            "build",
            "build a native binary, wasm artifact, linkable Rust .rlib, Cargo crate graph, [workspace] member(s) (--member), --separate .rlib-linked root binary, or self-contained --web browser bundle (--prod omits .lustmap.json and precompresses .wasm + companion text assets to .br/.gz; --verify-budgets enforces [web].max_wasm_bytes / max_wasm_br_bytes; --locked enforces lust.lock)",
        ),
        (
            "run",
            "build and execute a native program (--map-trace automatically remaps Rust panic/stack frames on stderr to .lust:LINE:COL)",
        ),
        (
            "serve",
            "serve a directory or web bundle with application/wasm, application/manifest+json (.webmanifest), COOP/COEP headers, Accept-Encoding (.br/.gz with Vary and ;q=0/*), encoding-specific ETag / 304 Not Modified, optional --tls-cert/--tls-key (behind --features serve-tls), path hardening, and recursive live-reload SSE",
        ),
        (
            "new",
            "scaffold a binary, library, or self-contained runnable WebGPU triangle package",
        ),
        (
            "test",
            "run deftest suites, property tests, and fenced doc-tests (--member for [workspace], --parallel/--jobs N, --snapshot/--update-snapshots, --bench; LUST_TEST_PROGRESS=1 streams per-file progress on stderr for MCP notifications/progress) for native or wasm targets",
        ),
        (
            "repl",
            "incremental transactional compilation REPL with persistent history and :history/:effects/:hints/:expand/:type/:doc commands",
        ),
        (
            "cache",
            "status or stats (per-project incrementalDb hit/miss, hitRate/totalHitRate, cyclicModules, and .rlib stats), prune, clear, or export/import SHA-256-verified compiler cache bundles including rlibs/",
        ),
        (
            "registry",
            "build deterministic index.json catalogs (index) or fetch static-HTTP catalogs with offline cache fallback (fetch)",
        ),
        (
            "tree",
            "print resolved package or [workspace] dependency trees",
        ),
        (
            "outdated",
            "report registry dependencies with newer non-yanked versions",
        ),
        (
            "audit",
            "verify lust.lock integrity, yanked registry packages, and unpinned git HEAD deps",
        ),
        (
            "daemon",
            "run the shared local warm workspace daemon (concurrent loopback TCP --port N or owner-only Unix socket --unix PATH; auto-discovered via LUST_DAEMON_ADDR or $XDG_RUNTIME_DIR/lust.sock) with (size, mtime_ns) fast path before SHA-256 fingerprint checks; serves check (with spans), inspect, symbol, references, doc, and explain; wired into CLI check/inspect (incl. --symbol queries), MCP check/inspect/symbol/references/doc/explain, LSP pull diagnostics + clean-on-disk publishDiagnostics + lust.explainDiagnostic with transparent in-process fallback and deep shape parity (content etag included)",
        ),
        (
            "lsp",
            "run the cached stdio LSP server (incremental didChange, didChangeWatchedFiles, cached AST + LineIndex, completion, signatureHelp, codeAction + codeAction/resolve, codeLens, inlayHint, semanticTokens/full + range, workspace/symbol, hover, definition, typeDefinition, implementation, refs, documentHighlight, linkedEditingRange, documentLink, foldingRange, selectionRange, callHierarchy, rename, executeCommand, fmt)",
        ),
        (
            "map-trace",
            "remap Rust panic/DWARF/PDB frames through source maps to .lust positions",
        ),
        (
            "fmt",
            "check or rewrite canonical formatting for files, directory trees, or stdin (--range START:END formats intersecting top-level forms only)",
        ),
        (
            "fix",
            "apply mechanical fixes, selected --fix-id repairs, one-shot --hint ownership fixes, batch --all-hints safe repairs, or reviewed rustc translations, then verify the repaired source",
        ),
        (
            "inspect",
            "emit resolved definitions and references with source spans, types, owners, path ids, persistentId/contentHash, effects, and ownershipHints; use summary/symbol/callers/callees/effects/hints/max-items filters for bounded context",
        ),
        (
            "patch",
            "apply atomic multi-file byte/definition transactions, graph-aware rename by id or persistentId (incl. macros and deftype aliases), convert-to-ref, convert-to-typed-error, extract-function, extract-constant, apply-hint, change-signature (incl. optional \"arity\": N and default-param normalization), and inline-function (incl. default params and unambiguous multi-arity) with verificationOk/patchedSha256 chaining",
        ),
        (
            "explain",
            "explain registered LSTxxxx diagnostics and common remapped rustc ownership/trait codes with Lust-vocabulary causes, advice, and examples",
        ),
        (
            "doc",
            "generate deterministic Markdown API documentation from signatures, inferred effects, and doc-comments (scripts/build_docs_site.lust renders a linked static HTML + cookbook site from `lust doc --json` and `lust guide --section examples --json`)",
        ),
        (
            "watch",
            "poll .lust/.wgsl/lust.toml changes and re-run check or test (--once for CI-style single passes)",
        ),
        ("mcp", "run the 25-tool stdio Model Context Protocol server"),
        (
            "completions",
            "emit zero-dependency bash, zsh, or fish shell completion scripts",
        ),
        (
            "guide",
            "emit this versioned machine-readable language guide, optionally filtered with --section or --lookup",
        ),
    ] {
        insert_str(&mut m, k, v);
    }
    Value::Object(m)
}

#[inline(never)]
fn guide_agent_contract() -> Value {
    let mut m = Map::new();
    insert_strs(
        &mut m,
        "principles",
        &[
            "one canonical parentheses-only surface syntax; [ ] are accepted as input but formatted away",
            "stable machine-readable diagnostic codes",
            "explicit types at function and local binding boundaries",
            "no implicit numeric conversion and no hidden cloning",
            "macro expansion is inspectable with the expand command",
            "Rust performs final type, borrow, ownership, and optimization checking",
        ],
    );
    m.insert("commands".to_owned(), guide_commands());
    let mut env = Map::new();
    env.insert(
        "schemaVersion".to_owned(),
        json!(crate::diagnostic::SCHEMA_VERSION),
    );
    env.insert("frozen".to_owned(), Value::Bool(true));
    insert_strs(
        &mut env,
        "requiredFields",
        &["schemaVersion", "tool", "command", "ok", "diagnostics"],
    );
    insert_strs(
        &mut env,
        "diagnosticFields",
        &[
            "severity",
            "code",
            "message",
            "span",
            "expected",
            "actual",
            "help",
            "backendCode",
            "fixes",
            "expansion",
            "expansionStack",
        ],
    );
    m.insert("jsonEnvelope".to_owned(), Value::Object(env));
    Value::Object(m)
}

#[inline(never)]
fn guide_grammar() -> Value {
    let mut m = Map::new();
    for (k, v) in [
        ("program", "topLevelForm*"),
        (
            "topLevelForm",
            "mod | defstruct | defenum | deftype | defconst | defn | defgen | defextern | defopaque | defasync | defexport | defmacro | defsyntax | defproc | deftrait | impl | cfg-gated forms",
        ),
        (
            "deftype",
            "(deftype pub? Name TargetType) or (deftype pub? (Name T ...) TargetType) — transparent type alias expanded across signatures, struct/enum fields, and expressions (cycles rejected with LST2018)",
        ),
        (
            "defconst",
            "(defconst pub? name Type expr) — module-level Rust const item; rustc enforces const evaluation",
        ),
        (
            "defextern",
            "(defextern pub? name [target-spec] ((param Type) ...) ReturnType) — bind an external implementation. target-spec is a bare \"crate::path\", or (callback \"path\") marking function params 'static, (method \"name\") emitting (receiver).name(rest), (async \"path\") wrapping an async Rust future, (js \"name\") importing a JS global on the wasm-bindgen browser ABI (numeric scalars, bool, char, unit, str param-only, string, scalar (vec T), zero-copy scalar (ref|mutref (vec T)) views lowered to &[T]/&mut [T], or flat scalar/bool (repr C) structs), or (c \"name\") declaring a trusted C import restricted to i32/u32/f32/f64/bool/unit",
        ),
        (
            "defopaque",
            "(defopaque pub? name \"crate::path\") — declare a foreign type as a non-constructible alias usable in signatures and impls of local traits; fields and generics are rejected",
        ),
        (
            "defasync",
            "(defasync pub? name [(T ...)] ((param Type) ...) ReturnType body ...) — an async function: callers observe (future ReturnType); use (await future) inside, (async-select f1 f2) and (async-timeout f ms) across native/wasm, (spawn-local future) on the wasm-bindgen browser ABI, or (block-on future) natively",
        ),
        (
            "defexport",
            "(defexport js|c name ((param Type) ...) ReturnType body ...) — publish a function through a foreign ABI: #[wasm_bindgen] export (numeric scalars, bool, char, unit, str params, string, scalar (vec T)) on the wasm-bindgen browser ABI, or #[no_mangle] extern \"C\" symbol (numeric scalars, bool, unit, concrete (repr C)/(repr transparent) structs)",
        ),
        (
            "defstruct",
            "(defstruct TypeName (field Type) ...) or (defstruct (TypeName T ...) (field Type) ...)",
        ),
        (
            "defenum",
            "(defenum TypeName (Variant Type...) ...) or struct variants (defenum TypeName (Variant (field Type) ...) ...) or generic (defenum (TypeName T ...) ...)",
        ),
        (
            "defn",
            "(defn name ((param Type) ...) ReturnType body ...), generic (defn name (T ...) ((param Type) ...) ReturnType body ...), optional/default (name Type default) and rest (& name (vec T)) params, or multi-arity (defn pub? name (((param Type) ...) ReturnType body ...) ...)",
        ),
        (
            "defgen",
            "(defgen pub? name [('a T ...)] ((param Type) ...) ElemType body ...) — zero-allocation lazy generator (with optional lifetimes/generics/bounds) lowered to a stack-frame Iterator<Item = ElemType> state machine; use (yield expr) inside, iterate with (for ...), or step with (gen-next! g)",
        ),
        (
            "defproc",
            "(defproc pub? name (param ...) body) — sandboxed step-capped procedural compile-time macro hook with sibling/recursive helper calls, sym/concat/gensym/list/cons/append/reverse/car/cdr/len/null?/if/let/quasiquote/error, and cross-module pub export (no I/O at compile time)",
        ),
        (
            "defsyntax",
            "(defsyntax pub? name (literal ...) ((name pattern ...) template) ...) — R7RS syntax-rules-style hygienic pattern macros with _, literal symbols/datums, optional fragment specifiers (x:ident, x:expr, x:ty), nested structural matching, ... ellipsis repetitions, recursion, and cross-module pub export",
        ),
        (
            "defmacro",
            "(defmacro name (param rest-param ...) (quasiquote template)) or multi-clause (defmacro name ((param ...) template) ((param rest ...) template) ...) — clauses discriminate by arity, first match wins, enabling recursive variadic macros with base cases. (defmacro pub name ...) exports the macro for module-qualified invocation from importing files; bare references to pub top-level items declared in the defining module are auto-qualified during cross-module expansion",
        ),
        (
            "mod",
            "(mod name) — loads name.lust beside this file; reference its pub definitions as name/item, including in type positions; pub macros are invocable as (name/macro args...) and expand at the use site",
        ),
        (
            "deftrait",
            "(deftrait pub? Name|(Name T ...) (super Super ...)? (type Assoc [Default])? (method ((receiver (ref Self)) (param Type static?) ...) ReturnType body?...) ...) — omit body for required methods, supply it for default methods; supports generic traits, supertraits, default associated types, (dyn Trait) trait objects, and static closure params",
        ),
        (
            "impl",
            "(impl [(T ...)] Name|(Name Arg...) for Type|(Type Arg...) (type Assoc ConcreteType)? (method ...) ...) or inherent (impl [(T ...)] Type|(Type Arg...) (method ...) ...)",
        ),
        ("expression", "literal | variable | (operator operand ...)"),
        ("pattern", "binding | _ | (Variant pattern ...)"),
    ] {
        insert_str(&mut m, k, v);
    }
    Value::Object(m)
}

#[inline(never)]
fn guide_type_constructors() -> Value {
    let mut m = Map::new();
    for (k, v) in [
        ("(vec T)", "owned Vec<T>"),
        ("(hashmap K V)", "owned std::collections::HashMap<K, V>"),
        ("(hashset T)", "owned std::collections::HashSet<T>"),
        ("(rc T)", "shared immutable Rc<T>"),
        ("(rc-mut T)", "shared interior-mutable Rc<RefCell<T>>"),
        ("(arc T)", "thread-safe shared immutable Arc<T>"),
        ("(arc-mut T)", "thread-safe shared mutable Arc<Mutex<T>>"),
        (
            "(thread T)",
            "move-only JoinHandle<T>; poll non-destructively with (thread-finished? (ref h))",
        ),
        (
            "(dyn Trait)",
            "dyn-compatible trait object (used behind (ref (dyn Trait)) / (mutref (dyn Trait)))",
        ),
        ("reader", "move-only buffered input stream"),
        ("writer", "move-only buffered output stream"),
        ("(ref T)", "shared reference &T"),
        ("(mutref T)", "mutable reference &mut T"),
        (
            "(array T N)",
            "fixed-size contiguous [T; N] for GPU/C layouts",
        ),
        (
            "(tuple A B ...)",
            "first-class heterogeneous tuple (A, B, ...) with arity >= 2; construct with (tuple a b ...), project with (tuple-get t 0), destructure with (tuple a b ...)",
        ),
        (
            "(iter T)",
            "zero-allocation Iterator<Item = T> returned by defgen",
        ),
        (
            "(future T)",
            "Rust future produced by defasync or async externs",
        ),
        (
            "(plist T)",
            "persistent immutable list with Rc structural sharing",
        ),
        ("(pvec T)", "persistent 32-way radix vector"),
        ("(pmap K V)", "persistent 32-way bitmap HAMT map"),
        ("(pset T)", "persistent immutable set"),
        (
            "(Name T ...)",
            "instantiated generic struct, enum, or foreign opaque alias type",
        ),
    ] {
        insert_str(&mut m, k, v);
    }
    Value::Object(m)
}

#[inline(never)]
fn guide_prelude_types() -> Value {
    let mut m = Map::new();
    for (k, v) in [
        (
            "Result",
            "(defenum (Result T E) (Ok T) (Err E)) is injected into every program; visible bare in every module with one shared type identity, and cannot be redefined",
        ),
        (
            "Maybe",
            "(defenum (Maybe T) (None) (Some T)) backs index-of/map-get/env-var and try-on-Maybe; same injection and visibility rules as Result",
        ),
        (
            "Pair",
            "(defstruct (Pair A B) (first A) (second B)) — the zip/enumerate and hashmap-iteration element type",
        ),
        (
            "ProcessOutput",
            "(defstruct ProcessOutput (status i64) (stdout string) (stderr string)) — the run-program result payload",
        ),
        (
            "Ordering",
            "(defenum Ordering (Less) (Equal) (Greater)) backs cmp/sort-by!; same injection and visibility rules as Result",
        ),
        (
            "Condition",
            "(defstruct Condition (kind string) (message string)) for structured condition/restart conventions",
        ),
        (
            "Restart",
            "(defenum (Restart T E) (Retry) (UseValue T) (Propagate E)) returned by with-restarts handlers",
        ),
    ] {
        insert_str(&mut m, k, v);
    }
    Value::Object(m)
}

#[inline(never)]
fn guide_types() -> Value {
    let mut m = Map::new();
    insert_strs(
        &mut m,
        "primitives",
        &[
            "unit", "bool", "char", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32",
            "u64", "u128", "usize", "f32", "f64", "never", "bigint", "rational", "complex",
            "sexpr",
        ],
    );
    insert_str(
        &mut m,
        "lifetimes",
        "explicit lifetime parameters ('a, 'src; 'static and '_ are built in) may precede type parameters on defstruct/defenum/defn: (defstruct (View 'a) (text (str 'a)) (count (ref 'a i64))), (defstruct (Slice 'a T) (item (ref 'a T))), (defn pick ('a) ((a (str 'a)) (b (str 'a))) (str 'a) ...). Annotate borrows as (str 'a)/(ref 'a T)/(mutref 'a T) and apply types as (View 'a)/(View '_)/(View 'static)/(Slice 'a i64). Unannotated reference fields stay rejected with LST2017; undeclared/missing lifetimes report LST2046; rustc enforces outlives and E0515 escaping borrows. Unannotated str/ref/mutref keep erased implicit lifetimes. Char literals ('a') and lifetime tokens ('a) coexist lexically",
    );
    let mut str_types = Map::new();
    insert_str(
        &mut str_types,
        "str",
        "borrowed string slice; literals are static, omitted lifetimes are inferred conservatively and enforced by rustc (annotate (str 'a) for explicit lifetimes)",
    );
    insert_str(&mut str_types, "string", "owned Rust String");
    insert_str(
        &mut str_types,
        "coercion",
        "str coerces into string positions automatically with a mechanical allocation; references ending at string coerce freely into str, but owned string never coerces or moves implicitly — write (ref owned). References around str also peel mechanically. Function returns of str use conservative implicit lifetime tying when omitted; named-type str fields without an explicit lifetime parameter are static-only",
    );
    m.insert("stringTypes".to_owned(), Value::Object(str_types));
    for (k, v) in [
        (
            "resultCombinators",
            "(map-ok r f), (map-error r f), (and-then r f), (or-else r f), (unwrap-or r fallback), (unwrap-or-else r f), (map-some m f), (ok r), (ok-or m err) — Result/Maybe transformation and conversion without mirror matches (which local constructor inference cannot type). compiler forms: structural decomposition in the checker, rustc infers the emitted match. operands evaluate once, eagerly; error types must match exactly — convert with map-error at boundaries",
        ),
        (
            "rc",
            "(rc value) moves into shared ownership (std::rc::Rc) — immutable sharing only: contents read-only, cycles unconstructable. clone is the refcount bump. valid directly in named-type fields; recursion through rc is finite-sized (linked structures). field access and match read through it transparently; match bindings are borrows like through a shared reference",
        ),
        (
            "rcMut",
            "(rc-mut value) moves into single-threaded interior-mutable shared ownership (std::rc::Rc<std::cell::RefCell<T>>). clone aliases the same cell. Access via scoped closures (with-ref cell (fn ((x (ref T))) ...)), (with-mut cell (fn ((x (mutref T))) ...)), or (rc-set! cell value) (which evaluates value before borrow_mut). Conflicting active borrows panic at runtime via RefCell",
        ),
        (
            "threads",
            "(arc T) / (arc-mut T) / (thread T) are Arc<T>, Arc<Mutex<T>>, and JoinHandle<T>. (thread-spawn (fn move () body)) runs a zero-parameter closure on a new thread; (thread-scope (fn () body) ...) runs borrowed non-'static thunks via std::thread::scope (LST6028 on browser); (thread-join handle) consumes it for (Result T string), Err carrying panic payload strings. Handles are move-only — no clone, use-after-move is rustc E0382 — and discarding one detaches (the non-unit discard warning makes detaching deliberate). with-lock / arc-set! mirror with-mut / rc-set! scoped access; locking again inside a callback deadlocks (mutexes are not reentrant). Poisoning propagates: a panic mid-mutation panics the next accessor rather than reading inconsistent state. rustc is the Send/'static authority: capturing rc/rc-mut fails with the Send violation naming the capture, non-move borrows of locals fail pointing at move. Derives follow the impls: arc-mut fields drop PartialEq/Eq/Hash (Mutex implements none), thread fields drop everything (JoinHandle is not Clone), immutable arc delegates all. Unpinned literals default inside thread bodies like rc — narrower payloads use (fn move () -> u8 ...)",
        ),
        (
            "streamingIo",
            "reader/writer are opaque move-only buffered stream handles (Box<dyn BufRead/Write + Send>). (open-reader path) / (open-writer path) / (open-appender path) return (Result reader/writer string); (stdin-reader) shares the reader type so pipe filters compose. (read-line! r) gives (Result (Maybe string) string) — None at EOF, newlines stripped like std Lines, invalid UTF-8 an honest Err; (read-rest! r) slurps the remainder; (write-string! w s)/(write-line! w s)/(flush! w) return (Result unit string) — flush! is the error-checked path since drop flushes best-effort. Bang forms mutate the handle in push! place discipline (mutable place or mutref param). Handles close by dropping — no close form exists because nothing leaks. eprint/eprintln write stderr. Handles derive nothing and are Send, so worker threads can own them",
        ),
        (
            "hashMaps",
            "(hashmap K V) / (hashset T) construct empty tables. (map-insert! place key value) moves both in; (map-get m k) copies Copy values into (Maybe V) — non-copy values use (map-get-ref m k) / (map-get-mut m k) returning Maybe of (ref V) / (mutref V) and clone explicitly; (map-remove! place k) returns the owned (Maybe V); (map-contains? m k), (set-insert!/(set-remove! bool)/(set-contains?/len round out. Lookup keys are only ever borrowed — str operands search string-keyed tables zero-cost (Rust Borrow lookup), never allocating throwaway keys. Keys need Eq + Hash: generated types derive both exactly when contents admit them (floats block both; hashmaps/hashsets/rc-mut interiors block Hash only); generic keys declare a Hash bound. Iteration consumes or borrows like vectors: maps yield (Pair K V) / (Pair (ref K) (ref V)) / (Pair (ref K) (mutref V)) — keys are always shared since key mutation would corrupt the table — sets yield T/(ref T) and mutable set references are not iterable at all. Iteration order is nondeterministic; aggregate order-insitively or collect-then-sort",
        ),
    ] {
        insert_str(&mut m, k, v);
    }
    m.insert("constructors".to_owned(), guide_type_constructors());
    m.insert("preludeTypes".to_owned(), guide_prelude_types());
    insert_str(
        &mut m,
        "inference",
        "integer literals default to i64 and float literals to f64 only when no surrounding type constrains them; generic call type arguments are inferred locally from arguments and expected result context",
    );
    insert_str(
        &mut m,
        "functions",
        "(fn (T ...) R) is a closure type, valid in every position. Bare defn (and imported pub module/fn) names work directly as function values — zero-overhead Rust fn items in impl Fn/combinator/sort-by! positions and automatically boxed in storage, with expected-type generic instantiation and fn-value graph rename (higher-order defns with direct impl Fn params/returns stay LST3001). defn parameters/returns emit impl Fn (borrow-friendly); storage positions (struct/enum fields, vector elements) and closure parameters/returns are boxed Box<dyn Fn> with automatic coercion. Borrowing closure signatures use conservative higher-ranked lifetimes internally. Stored closures must have 'static captures — write (fn move ...). defn parameters of function type that flow into storage (directly or via forwarding calls) automatically receive + 'static on their impl Fn bound; trait impl methods still reject storing them with LST2031. A closure cannot return a borrow captured from its environment — only one tied to its own call inputs, or a static literal",
    );
    Value::Object(m)
}

#[inline(never)]
fn guide_generics() -> Value {
    let mut m = Map::new();
    insert_str(
        &mut m,
        "typeDefinition",
        "(defstruct (Pair2 A B) (first A) (second B)); enum syntax is analogous",
    );
    insert_str(
        &mut m,
        "functionDefinition",
        "(defn identity (T) ((x T)) T x)",
    );
    insert_str(
        &mut m,
        "instantiation",
        "write concrete applications such as (Pair2 i64 str) in annotations and make forms",
    );
    insert_str(
        &mut m,
        "inference",
        "call type arguments are inferred structurally through 2-pass local bidirectional inference (seeding from expected return context and non-deferred arguments before bare-parameter closures and variant shorthands); nested generic numeric calls may occasionally need an intermediate annotation or cast",
    );
    let mut bounds = Map::new();
    insert_str(
        &mut bounds,
        "syntax",
        "(defn same ((T PartialEq)) ((x T) (y T)) bool (= x y)); multiple bounds share one entry: ((T Clone PartialEq))",
    );
    insert_strs(
        &mut bounds,
        "supported",
        &[
            "Clone",
            "Copy",
            "PartialEq",
            "Eq",
            "PartialOrd",
            "Ord",
            "Display",
            "Debug",
            "Hash",
        ],
    );
    insert_str(
        &mut bounds,
        "implication",
        "Copy implies Clone; Eq implies PartialEq; Ord implies PartialOrd and PartialEq; Hash implies Eq (emission expands Hash into Hash + Eq since Rust's Hash does not)",
    );
    let mut reqs = Map::new();
    for (k, v) in [
        ("clone", "Clone"),
        ("equality = / !=", "PartialEq"),
        ("ordering < <= > >=", "PartialOrd"),
        ("at implicit element copy", "Copy"),
        ("println/print/panic", "Debug"),
        ("string conversion", "Display"),
        ("hashmap/hashset key operations", "Hash"),
    ] {
        insert_str(&mut reqs, k, v);
    }
    bounds.insert("requirements".to_owned(), Value::Object(reqs));
    insert_str(
        &mut bounds,
        "propagation",
        "capabilities propagate through (vec T), references, and instantiated user types the way derived Rust implementations do; callers passing their own type parameters into bounded generics must declare at least the callee's bounds",
    );
    insert_str(
        &mut bounds,
        "dataTypes",
        "struct/enum type parameters accept the same (Name Trait ...) bounds as functions; parametric instantiation is validated in the frontend (LST3045) across signatures, fields, impl targets, and annotations, while concrete instantiation stays with rustc",
    );
    insert_str(
        &mut bounds,
        "userTraits",
        "user-defined traits (see the traits block) are valid bounds; they do not propagate structurally through vec or user types",
    );
    m.insert("traitBounds".to_owned(), Value::Object(bounds));
    insert_strs(
        &mut m,
        "limitations",
        &[
            "higher-kinded type parameters and variance controls are not supported",
            "struct/enum type parameters must be used by a field/variant; function type parameters must occur in the signature",
            "operations on type parameters require the declared bounds listed in traitBounds",
        ],
    );
    Value::Object(m)
}

#[inline(never)]
fn guide_traits() -> Value {
    let mut m = Map::new();
    for (k, v) in [
        (
            "define",
            "(deftrait pub? Name|(Name T ...) (super Super ...)? (type AssocName [Default])? (method ((receiver (ref Self)) (param Type static?) ...) ReturnType [body ...]) ...); omit body for required methods, supply it for default methods",
        ),
        (
            "associatedTypes",
            "(type AssocName [Default]) declares an associated type (with optional default); (type AssocName ConcreteType) defines it in impl; project with (assoc T AssocName) or (assoc T Trait AssocName) when disambiguating across bounds",
        ),
        (
            "implement",
            "(impl [(T ...)] Name|(Name Arg...) for Type|(Type Arg...) (type AssocName Type) ... (method ...) ...) or inherent (impl [(T ...)] Type|(Type Arg...) (method ...) ...); signatures must match with Self and associated types substituted",
        ),
        (
            "receiver",
            "every method's first parameter must be exactly Self, (ref Self), or (mutref Self); dispatch is static for concrete/generic bounds and dynamic through (ref (dyn Trait)) / (mutref (dyn Trait))",
        ),
        (
            "invocation",
            "ordinary function-call syntax with explicit receivers: (area (ref shape)), (increment (mutref tally))",
        ),
        (
            "bounds",
            "user trait names (and supertraits transitively) are valid type-parameter bounds, optionally module-qualified: ((T Measurable)) or ((T geometry/Measurable)); user trait bounds do not propagate structurally",
        ),
        (
            "visibility",
            "pub traits cross modules like functions; private traits are module-local; impls may live in any module that sees both trait and type",
        ),
        (
            "rename",
            "trait/Name/method/method-name and impl-method renames rewrite declarations, impls, and call sites transactionally",
        ),
        (
            "limitations",
            "the receiver is the only dispatch input; trait method values (Trait/method or bare method) require an expected (fn ...) type annotation",
        ),
    ] {
        insert_str(&mut m, k, v);
    }
    Value::Object(m)
}

#[inline(never)]
fn guide_forms() -> Value {
    let mut m = Map::new();
    for (k, v) in [
        (
            "do",
            "(do expr ...) evaluates in order and returns the final expression",
        ),
        (
            "dynamic-wind",
            "(dynamic-wind before-thunk body-thunk after-thunk); runs before, arms zero-allocation stack Drop guard for after, runs body-thunk, and guarantees after runs on exit or panic unwind",
        ),
        (
            "unwind-protect",
            "(unwind-protect body cleanup ...); runs cleanup unconditionally on normal exit, return, try, break, continue, or panic unwind via the same stack Drop guard",
        ),
        (
            "let",
            "(let ((name Type init) (mut name Type init) ...) body ...); bindings are sequential (let* is an alias) and support irrefutable destructuring patterns (pair a b) and (Struct field (mut f) (f pat) _) including nested patterns",
        ),
        (
            "let*",
            "sequential-binding alias of let; prefer let* when highlighting dependent bindings such as (let* ((a i64 1) (b i64 (+ a 1))) b)",
        ),
        (
            "cond",
            "prelude macro: (cond (test1 body1) (test2 body2) (true fallback)); expands to nested if — use (true ...) as the catch-all (no Scheme else keyword); panics if no clause matches",
        ),
        (
            "if-let",
            "prelude macro: (if-let pattern expr then-expr else-expr); matches expr against pattern (e.g. (Some v), (Ok x)) and evaluates then-expr with bindings or else-expr otherwise",
        ),
        (
            "when-let",
            "prelude macro: (when-let pattern expr body ...); matches expr against pattern and evaluates body ... with bindings, or pass otherwise",
        ),
        (
            "define",
            "(define name Type init), (define mut name Type init), or (define (name (param Type) ...) ReturnType body ...); valid inside block sequences and must precede at least one expression; consecutive value defines lower to let and consecutive function defines lower to letrec (with mutual recursion and TCO)",
        ),
        (
            "case",
            "(case expr ((datum ...) body ...) ... (else body ...)); shorthand over literal match for integer/str/string/(ref string)/char/bool datums (string/(ref string) scrutinees evaluate once and compare with =)",
        ),
        (
            "letrec",
            "(letrec ((name ((param Type) ...) ReturnType body ...) ...) body ...); local recursive and mutually-recursive helper functions lowered to zero-allocation Rust inner fn items with explicit capture forwarding (keyed by binding id so shadowing stays exact), proper tail-call lowering (loop/continue and enum state-machine dispatchers for mutual SCCs), per-binding return/try boundaries, hygienic macro support, formatting, inspect (letrec-function), and graph rename",
        ),
        (
            "set!",
            "(set! place expr); place may be a mutable variable, (field place name), (at place index), or (deref mutable-reference)",
        ),
        (
            "if",
            "(if condition then-expr else-expr); both branches required",
        ),
        ("while", "(while condition body ...)"),
        (
            "for",
            "(for ((name Type) iterable) body ...); owned vectors yield T, (ref vec) yields (ref T), (mutref vec) yields (mutref T), persistent (plist/pvec/pset T) yield T, (pmap K V) yields (Pair K V), and user types implementing trait Iterable (method iter returning a vec/iter/collection) iterate via Iterable::iter; use (mut name Type) for an assignable loop variable",
        ),
        (
            "range",
            "(range lo hi) is the numeric iterable: half-open [lo, hi), empty when lo >= hi, negative bounds count upward; bounds unify to one integer type — (range 0 (len xs)) counts in usize so loop variables index directly. Valid as a for iterable; cannot be named in type annotations",
        ),
        ("return", "(return expr) or (return)"),
        (
            "try",
            "(try expr [map-err-fn]) unwraps Ok/Some or returns Err/None early from the enclosing Result/Maybe-returning function or -> ReturnType-annotated closure; optional map-err-fn converts Result error types; (with-context res msg) wraps Err(e) into (Result T string) via Display",
        ),
        ("vector", "(vector Type element ...)"),
        (
            "at",
            "(at vector index); any integer index type widens to usize mechanically; reading requires copy element types, but at is a valid mutable assignment place for any element type",
        ),
        ("at-ref", "(at-ref vector index) returns (ref T)"),
        (
            "at-mut",
            "(at-mut mutable-vector-place index) returns (mutref T)",
        ),
        ("push!", "(push! mutable-vector-place value)"),
        (
            "pop!",
            "(pop! mutable-vector-place) removes and returns the last element; panics on empty",
        ),
        (
            "swap!",
            "(swap! mutable-vector-place index index) exchanges two elements in place; the only way to reorder non-copy elements",
        ),
        (
            "cmp",
            "(cmp a b) three-way comparison of totally ordered operands into the prelude Ordering enum; inspects without consuming, peeling one reference layer per side; floats refused (PartialOrd only), type parameters need an Ord bound",
        ),
        (
            "sort!",
            "(sort! mutable-vector-place) ascending stable sort mirroring Vec::sort; floats refused in the frontend, generic elements need an Ord bound, user types do not derive Ord — ordering user types is explicit through sort-by!",
        ),
        (
            "sort-by!",
            "(sort-by! mutable-vector-place comparator) stable sort by a closure (fn ((a (ref T)) (b (ref T))) Ordering); exactly one comparator call per comparison; floats sort through explicit if-chain comparators so NaN policy is deliberate",
        ),
        (
            "make",
            "(make Type (field value) ...) for structs; (make Enum (Variant value...)) for enums, or the shorthand (Variant value ...) directly — type arguments infer from payloads plus expected-type context like generic calls; unqualified resolution sees the current module's enums plus prelude Result, ambiguity across several visible enums errors unless the expected type names one, unsolved parameters error pointing at make (LST3039), and constructor sites participate in graph rename",
        ),
        (
            "match",
            "(match value-or-ref ((pattern) body...) ...); patterns are recursive: bindings, _, integer/char/string/bool literals, (range lo hi)/(range= lo hi), (tuple pat ...), (array pat ...), (Struct field (field pat) ..), (or pattern ...), and (Variant nested...). Matches peel arbitrary ref/mutref/rc depth. Arms may guard: (pattern when bool-expr body...). bool pairs and irrefutable struct/tuple/array patterns are exhaustive; integer/char/str/range matches need a catch-all; guards never count toward coverage",
        ),
        ("field", "(field struct-or-ref field-name)"),
        (
            "fn",
            "(fn ((name Type) ...) body ...) creates a closure capturing lexically; use (fn move ...) when it outlives its creation scope; parameters require annotations and the return type is inferred from the final body expression unless annotated as (fn ((name Type) ...) -> Type body ...), which seeds constructor inference in the body",
        ),
        (
            "closureCall",
            "(f arg ...) calls any expression of (fn ...) type in callee position — variables, parameters, or inline literals",
        ),
        ("ref", "(ref expr)"),
        ("mutref", "(mutref expr)"),
        ("deref", "(deref ref-expr)"),
        (
            "clone",
            "(clone expr); explicit because allocation/copying is never hidden",
        ),
        ("as", "(as numeric-expr numeric-type)"),
        (
            "fmt",
            "(fmt \"literal {} template\" arg ...) returns string",
        ),
        ("print", "(print expr)"),
        ("println", "(println expr)"),
        ("eprint", "(eprint expr) — stderr"),
        ("eprintln", "(eprintln expr) — stderr"),
        (
            "len",
            "(len collection) — vector/hashmap/hashset element count or string byte length (never characters — use char-len)",
        ),
        ("assert", "(assert bool-expr)"),
        ("panic", "(panic display-expr)"),
    ] {
        insert_str(&mut m, k, v);
    }
    insert_strs(
        &mut m,
        "collectionsAndBytes",
        &[
            "(vec-with-capacity T cap)",
            "(vec-clear! place)",
            "(vec-truncate! place len)",
            "(vec-insert! place idx val)",
            "(vec-remove! place idx) -> T",
            "(vec-reverse! place)",
            "(vec-contains? v val) -> bool",
            "(vec-extend! place other-vec)",
            "(map-keys m) -> (vec K)",
            "(map-values m) -> (vec V)",
            "(str-as-bytes s) -> (vec u8)",
            "(from-utf8 bytes) -> (Result string string)",
            "(bytes-slice bytes lo [hi]) -> (vec u8)",
        ],
    );
    insert_strs(&mut m, "arithmetic", &["+", "-", "*", "/", "%"]);
    insert_strs(
        &mut m,
        "comparison",
        &[
            "=",
            "!=",
            "<",
            "<=",
            ">",
            ">=",
            "(= / < / <= / > / >= accept 3+ operands with single-eval chaining; != is binary)",
        ],
    );
    insert_strs(
        &mut m,
        "concurrency",
        &[
            "(thread-spawn (fn move () body))",
            "(thread-scope (fn () body) ...)",
            "(thread-join handle)",
            "(thread-finished? (ref handle))",
            "(async-select f1 f2)",
            "(async-timeout f ms)",
        ],
    );
    insert_strs(&mut m, "boolean", &["and", "or", "not"]);
    insert_strs(
        &mut m,
        "numeric",
        &[
            "sqrt",
            "sin",
            "cos",
            "tan",
            "asin",
            "acos",
            "atan",
            "atan2",
            "pow",
            "exp",
            "log",
            "floor",
            "ceil",
            "round",
            "abs",
            "min",
            "max",
            "clamp",
            "clamp01 (std/math)",
            "clamp01-f32 (std/math)",
            "fract (std/math)",
            "fract-f32 (std/math)",
            "lerp",
            "lerp-f32 (std/math)",
            "to-radians",
            "to-degrees",
            "(pi)",
            "(tau)",
            "(inf)",
            "(neg-inf)",
            "is-nan?",
            "is-finite?",
            "is-infinite?",
            "bit-and",
            "bit-or",
            "bit-xor",
            "bit-not",
            "shl",
            "shr",
            "popcount",
            "leading-zeros",
            "trailing-zeros",
            "div-euclid",
            "rem-euclid",
            "wrapping-add",
            "wrapping-sub",
            "wrapping-mul",
            "saturating-add",
            "saturating-sub",
            "saturating-mul",
            "checked-add",
            "checked-sub",
            "checked-mul",
            "to-le-bytes",
        ],
    );
    let mut tower = Map::new();
    insert_str(
        &mut tower,
        "status",
        "built-in with zero flags or imports (demand-emitted: zero runtime code when unused; explicit constructors/ops, no implicit promotion)",
    );
    insert_str(
        &mut tower,
        "bigint",
        "(bigint n), (parse-bigint s) -> (Result bigint string), (big-to-i64 a) -> (Result i64 string), (big-to-string a); non-consuming ops: big-add, big-sub, big-mul, big-div, big-rem, big-neg, big-abs, big-pow, big-gcd; supports =, !=, <, <=, >, >=, cmp, sort!, hashmap/hashset keys",
    );
    insert_str(
        &mut tower,
        "rational",
        "(rational a b) (both ints or both bigints), (rat-num r), (rat-den r), (rat-to-f64 r), (rat-to-string r); non-consuming ops: rat-add, rat-sub, rat-mul, rat-div, rat-neg, rat-abs; exact cross-multiplied =, <, cmp, sort!, hashmap/hashset keys",
    );
    insert_str(
        &mut tower,
        "complex",
        "(complex re im) (f64, f64; Copy, unordered — </cmp/hashset refused), cx-re, cx-im, cx-add, cx-sub, cx-mul, cx-div (Smith's algorithm), cx-neg, cx-conj, cx-abs, cx-norm, cx-to-string",
    );
    m.insert("numericTower".to_owned(), Value::Object(tower));
    insert_strs(
        &mut m,
        "layoutAndAssets",
        &[
            "(array T N) type & (array T e...) literal",
            "(array-repeat T val N)",
            "(array-len a)",
            "(array-get a i)",
            "(array-set! place i v)",
            "(array-to-vec a)",
            "(repr C|transparent)",
            "(derive Copy|Pod|Zeroable|Default)",
            "(size-of T)",
            "(align-of T)",
            "(include-str \"path\")",
            "(include-bytes \"path\")",
            "(cfg pred form...)",
            "(cfg-if (pred form...)... (else form...))",
            "(pub use mod/item [alias])",
        ],
    );
    m.insert("strings".to_owned(), guide_forms_strings());
    m.insert("io".to_owned(), guide_forms_io());
    Value::Object(m)
}

#[inline(never)]
fn guide_forms_strings() -> Value {
    let mut m = Map::new();
    insert_strs(
        &mut m,
        "ops",
        &[
            "(lines s)",
            "(split s sep)",
            "(split-whitespace s)",
            "(join parts sep)",
            "(trim s)",
            "(replace s from to)",
            "(contains s sub)",
            "(starts-with s prefix)",
            "(ends-with s suffix)",
            "(uppercase s)",
            "(lowercase s)",
            "(slice s lo [hi]) -> str: character-indexed substring, borrows the operand; indices count Unicode scalars so slices never split multi-byte characters; panics with range+length when out of bounds",
            "(char-len s) -> usize: character count, the coherent unit for slice indices; len stays byte length",
            "(index-of haystack needle) -> (Maybe usize): character index of first occurrence in a string or element index in a vector (never consuming), None when absent; prelude (Maybe T) enum with None/Some variants",
            "(parse-int s) -> (Result i64 string)",
            "(zip a b) -> (vec (Pair A B)): consume two vectors into prelude pairs, truncating at the shorter input — elements move, never clone",
            "(enumerate v) -> (vec (Pair usize T)): consume a vector into index/element pairs, Rust ordering",
            "prelude (Pair A B) struct with first/second fields",
            "(run-program program (vec string args) [stdin]) -> (Result ProcessOutput string): spawn capturing stdout/stderr/status with optional piped stdin — nonzero exit is a successful run (read .status), Err is spawn failure; prelude struct ProcessOutput has status/stdout/stderr i64+string fields",
            "(run-program-inherit program (vec string args)) -> (Result i64 string): spawn with stdin/stdout/stderr inherited from the current process for interactive terminal programs; Ok is the exit status, Err is spawn failure; direct execution without a shell",
            "(int-parses? s)",
            "(chars s)",
            "(digit? c)",
            "(alphabetic? c)",
            "(whitespace? c)",
            "char literals: 'a' with escapes \\n \\t \\r \\0 \\\\ \\'",
            "(push! string-place c) appends a char, mirroring String::push",
        ],
    );
    insert_str(
        &mut m,
        "contract",
        "operands accept str, string, or references of either and are never consumed; results that construct text are owned, while user functions can inspect through str without consuming",
    );
    Value::Object(m)
}

#[inline(never)]
fn guide_forms_io() -> Value {
    let mut m = Map::new();
    insert_strs(
        &mut m,
        "ops",
        &[
            "(read-file path) -> (Result string string)",
            "(read-bytes path) -> (Result (vec u8) string)",
            "(read-dir path) -> (Result (vec string) string), sorted entry names",
            "(write-file path contents) -> (Result unit string)",
            "(create-dir-all path) -> (Result unit string), recursive mkdir -p succeeding when present",
            "(remove-file path) -> (Result unit string), files/symlinks only",
            "(file-exists? path) -> bool",
            "(is-dir? path)/(is-file? path) -> bool, kind predicates",
            "(args) -> (vec string), program name at index 0",
            "(exit integer-code)",
        ],
    );
    insert_str(
        &mut m,
        "paths",
        "(path-join base name) -> string; (path-parent/(path-file-name/(path-stem/(path-extension path) -> (Maybe string) — textual std::path mirroring, None at root/dotfile/non-Unicode edges; never touches the filesystem",
    );
    insert_str(
        &mut m,
        "envTime",
        "(env-var name) -> (Maybe string), owned, None absent or non-Unicode — no mutation form by design (env::set_var is unsafe in Rust 2024); (unix-time-ms) -> i64 wall clock; (mono-time-ms) -> i64 monotonic ms and (mono-time-ns) -> i64 monotonic ns, meaningful only as differences; (sleep-ms n) clamps negative to zero — remaining-time arithmetic semantics",
    );
    insert_str(
        &mut m,
        "streaming",
        "(open-reader path)/(open-writer path)/(open-appender path) -> (Result reader/writer string); (stdin-reader) -> reader; (read-line! r) -> (Result (Maybe string) string), (read-rest! r) -> (Result string string), (write-string! w s)/(write-line! w s)/(flush! w) -> (Result unit string) — see types.streamingIo for the full contract",
    );
    insert_str(
        &mut m,
        "contract",
        "I/O failure is an Err value whose owned string carries the operation, path, and OS error; file-exists? is a predicate, not a race-free substitute for handling the Result",
    );
    insert_str(
        &mut m,
        "forwarding",
        "lust run file.lust -- arg ... forwards trailing arguments to the program",
    );
    Value::Object(m)
}

#[inline(never)]
fn guide_macros() -> Value {
    let mut m = Map::new();
    insert_str(
        &mut m,
        "kind",
        "template, syntax-rules pattern, and sandboxed procedural macros over homoiconic s-expressions",
    );
    insert_strs(
        &mut m,
        "prelude",
        &[
            "when",
            "unless",
            "cond (multi-clause: arity-discriminated recursive expansion; non-exhaustive input panics)",
            "unwrap (panic with the Err content)",
            "expect (panic with context plus the Err content)",
        ],
    );
    insert_str(
        &mut m,
        "example",
        "(defmacro whenever (condition body ...) (quasiquote (if (unquote condition) (do (unquote-splicing body)) pass)))",
    );
    insert_strs(
        &mut m,
        "limitations",
        &[
            "recursive macro expansion is capped at 128 expansion levels",
            "defproc evaluation is sandboxed and step-capped at 10000 steps with no compile-time filesystem/network/process access",
            "defsyntax templates remain pattern-directed rather than arbitrary compile-time programs (use defproc for computation)",
        ],
    );
    insert_str(
        &mut m,
        "hygiene",
        "template-introduced let/let*/letrec/define/for/fn/match bindings are alpha-renamed to fresh identifiers before unquote substitution, preventing accidental capture across nested, recursive, and cross-module expansions",
    );
    insert_str(
        &mut m,
        "provenance",
        "expansion keeps natural spans and records a full provenance stack: diagnostics expose expansion (innermost frame) and expansionStack (innermost to outermost) in JSON and one note line per frame in human output",
    );
    Value::Object(m)
}

#[inline(never)]
fn guide_ownership() -> Value {
    let mut m = Map::new();
    insert_str(
        &mut m,
        "model",
        "Rust ownership, moves, borrowing, lifetimes, and drops are enforced by rustc on generated Rust",
    );
    insert_str(
        &mut m,
        "visibleCosts",
        "clone is explicit; vector at requires copy data; use (clone (at-ref xs i)) for intentional copies",
    );
    insert_str(
        &mut m,
        "currentLimitation",
        "rustc remains the ownership/borrow authority (src/ownership.rs emits advisory borrow-param/mutref-param/unused-let/dead-defn/redundant-lifetime hints and LST3502 redundant-clone fixes; E0499 adds multi-(mutref ...) sequencing help and E0502 flags overlapping (ref ...)/(len ...) reads with mutable updates; LST1001 points at the innermost unclosed list and LST1002 points at the mismatched opener); unannotated reference fields in named structs/enums are rejected with LST2017 (add an explicit lifetime parameter such as (defstruct (View 'a) (r (ref 'a T)))), unannotated str fields are static-only, and direct infinitely sized type recursion is rejected",
    );
    Value::Object(m)
}

#[inline(never)]
fn guide_patching() -> Value {
    let mut m = Map::new();
    let mut doc = Map::new();
    doc.insert("schemaVersion".to_owned(), json!(1));
    insert_str(
        &mut doc,
        "baseSha256",
        "optional hex digest of the current file content for optimistic concurrency",
    );
    insert_str(
        &mut doc,
        "operations",
        "array applied atomically; every span addresses the ORIGINAL document",
    );
    m.insert("document".to_owned(), Value::Object(doc));
    let mut ops = Map::new();
    for (k, v) in [
        (
            "replace",
            "{\"op\": \"replace\", \"span\": {\"startByte\": 0, \"endByte\": 5}, \"text\": \"...\"}",
        ),
        (
            "insert",
            "{\"op\": \"insert\", \"atByte\": 10, \"text\": \"...\"}",
        ),
        (
            "delete",
            "{\"op\": \"delete\", \"span\": {\"startByte\": 0, \"endByte\": 5}}",
        ),
        (
            "insert-definition",
            "{\"op\": \"insert-definition\", \"text\": \"(defn ...)\", \"after\": \"function/name\"}; before/after optional, defaults to end of file; blank-line separation is added automatically",
        ),
        (
            "replace-definition",
            "{\"op\": \"replace-definition\", \"id\": \"function/name\", \"text\": \"(defn ...)\"}; exact replacement of the top-level form",
        ),
        (
            "delete-definition",
            "{\"op\": \"delete-definition\", \"id\": \"function/name\"}; consumes separation whitespace cleanly",
        ),
        (
            "rename",
            "{\"op\": \"rename\", \"id\": \"function/name\", \"newName\": \"other\"}; the id may be a path id or persistentId. Graph-aware: rewrites the definition token plus every reference whose inspect target is the id, with correct shadowing semantics; cross-file references rewrite in their own files as one rolled-back transaction",
        ),
        (
            "convert-to-ref",
            "{\"op\": \"convert-to-ref\", \"id\": \"function/name\", \"param\": \"s\"}; rewrites an owned parameter annotation (s T) into (s (ref T))",
        ),
        (
            "convert-to-typed-error",
            "{\"op\": \"convert-to-typed-error\", \"id\": \"function/name\", \"errorType\": \"AppError\", \"variant\": \"Failed\"} | \"mapper\": \"wrap\"; converts single-arity, multi-arity, or generic multi-arity (Result T string) defn forms to (Result T ErrorType), rewriting (try ...), (if-let ...), (when-let ...), (Err ...), (make (Result T string) ...), and tail/returned Result expressions (skipping direct self-recursive calls) without crossing nested fn/letrec/defgen scopes; \"variant\" also rewrites bare caller (Err bind) match arms to (Err (Variant bind)) across the project in the same transaction",
        ),
        (
            "extract-function",
            "{\"op\": \"extract-function\", \"span\": {\"startByte\": 0, \"endByte\": 12}, \"name\": \"helper\"}; params and returnType are optional (inferred from the symbol graph and checked AST; mutated outer locals are automatically promoted to (mutref T) with (deref ...) rewrites; referenced lifetimes and type parameters/bounds from an enclosing generic single- or multi-arity defn are forwarded automatically). Explicit \"params\"/\"returnType\" overrides remain valid; hoists above the enclosing top-level form and replaces the site with a call",
        ),
        (
            "extract-constant",
            "{\"op\": \"extract-constant\", \"span\": {\"startByte\": 0, \"endByte\": 4}, \"name\": \"max-retries\", \"type\": \"i64\"}; \"type\" is optional (inferred from the checked AST or literal fallback); hoists (defconst name Type expr) above the enclosing top-level form and replaces the span with name (names validated via is_value_ident, LST8009)",
        ),
        (
            "apply-hint",
            "{\"op\": \"apply-hint\", \"fixId\": \"prefix-unused-dead\", \"function\": \"function/main\"}; applies an ownershipHints TextEdit atomically (\"function\" disambiguates duplicate fixIds)",
        ),
        (
            "change-signature",
            "{\"op\": \"change-signature\", \"id\": \"function/name\", \"arity\": 2, \"appendParams\": [{\"name\": \"extra\", \"type\": \"i64\", \"default\": \"0\"}]} | \"removeParams\": [\"old\"] | \"reorderParams\": [\"b\", \"a\"]; updates parameter list and call sites across the project atomically (one mode per op; normalizes omitted trailing default args; optional \"arity\" targets one clause of a multi-arity defn and rejects collisions with LST8007)",
        ),
        (
            "inline-function",
            "{\"op\": \"inline-function\", \"id\": \"function/name\", \"removeDef\": true}; replaces call sites with a let-bound body across the project and optionally removes the definition (supports default params, unambiguous multi-arity clauses, unbounded/bounded single- and multi-type-parameter generics, and explicit lifetimes; rejects recursive/ambiguous-multi-arity/rest/main and non-call refs with LST8007)",
        ),
    ] {
        insert_str(&mut ops, k, v);
    }
    m.insert("operations".to_owned(), Value::Object(ops));
    insert_strs(
        &mut m,
        "rules",
        &[
            "spans are UTF-8 byte offsets into the original file; overlapping edits are rejected atomically",
            "rename supports functions, macros (defmacro/defsyntax/defproc), consts, traits, impl methods, letrec functions, parameters, local/match/for bindings, structs, enums, type aliases (deftype), struct fields, enum variants, variant fields, trait methods, trait associated types, and lifetimes; member resolution is type-directed so same-named members of different types rename independently, and shorthand struct/variant patterns expand automatically (e.g. (Circle radius) -> (Circle (rad radius)))",
            "type references cover parameter/return/let/for annotations, struct fields, variant payloads, make type arguments, as casts, and vector element types",
            "new names are validated per kind: UpperCamelCase for types/variants, value identifiers otherwise",
            "rename is refused when any reference span does not slice exactly to the symbol (rare since expansion keeps natural spans; prelude-template references cannot occur in practice)",
            "definition ids come from inspect: function/<name>, struct/<Name>, enum/<Name>, macro/<name>, trait/<Name>, trait/<Name>/method/<method-name>, trait/<Name>/assoc/<AssocName>; persistentId is a content-hashed alternative stable across surrounding edits but not across edits to the definition text itself",
            "the patched source is recompiled; read diagnostics and verificationOk in the response",
            "chain transactions by passing patchedSha256 as the next baseSha256",
        ],
    );
    let mut resp = Map::new();
    for (k, v) in [
        (
            "ok",
            "operations applied and the file written when requested",
        ),
        (
            "verificationOk",
            "no error diagnostics in the patched source",
        ),
        (
            "resolvedEdits",
            "exact byte edits that were applied, per operation",
        ),
        (
            "patchedSha256",
            "hash of the new content; use for chained baseSha256",
        ),
        ("patchedSource", "only in dryRun responses"),
    ] {
        insert_str(&mut resp, k, v);
    }
    m.insert("response".to_owned(), Value::Object(resp));
    Value::Object(m)
}

#[inline(never)]
fn guide_mcp() -> Value {
    let mut m = Map::new();
    insert_str(&mut m, "command", "lust mcp");
    insert_str(
        &mut m,
        "transport",
        "newline-delimited JSON-RPC 2.0 over stdio (MCP stdio binding); one message per line, no embedded newlines",
    );
    insert_str(
        &mut m,
        "protocolVersion",
        crate::diagnostic::MCP_PROTOCOL_VERSION,
    );
    m.insert("frozen".to_owned(), Value::Bool(true));
    insert_strs(
        &mut m,
        "tools",
        &[
            "check",
            "inspect",
            "expand",
            "emit",
            "build",
            "fix",
            "run",
            "patch",
            "fmt",
            "test",
            "new",
            "cache",
            "registry",
            "map-trace",
            "guide",
            "symbol",
            "references",
            "callers",
            "callees",
            "explain",
            "tree",
            "outdated",
            "audit",
            "doc",
            "batch",
        ],
    );
    insert_strs(
        &mut m,
        "notes",
        &[
            "every tool returns the frozen schemaVersion=1 envelope in both text content and structuredContent (guide returns {ok, guide})",
            "tool failures (compile errors, missing files, invalid patches) arrive as isError results with diagnostics so agents can self-correct; malformed requests use JSON-RPC codes -32700/-32601/-32602/-32603/-32800",
            "check skips entrypoint validation to match CLI lust check; expand uses the project loader for cross-module pub macros",
            "run accepts optional args and stdin (never inheriting the MCP transport's own stdin)",
            "every tool advertises Draft 2020-12 outputSchema and readOnlyHint/destructiveHint/idempotentHint/openWorldHint annotations",
            "supports resources/list, resources/templates/list, resources/read (lust://guide/*, lust://diagnostics/*, lust://project/*, lust://file/*), prompts/list, prompts/get, logging/setLevel, notifications/progress, notifications/cancelled, and transactional batch calls",
            "the patch tool takes operations and baseSha256 directly as arguments",
            "the server is sequential; stdin EOF shuts it down",
        ],
    );
    Value::Object(m)
}

#[inline(never)]
fn guide_examples() -> Value {
    let mut m = Map::new();
    for (k, v) in [
        ("hello", "(defn main () unit\n  (println \"hello\"))"),
        (
            "fibonacci",
            "(defn fib ((n i64)) i64\n  (if (< n 2)\n    n\n    (+ (fib (- n 1)) (fib (- n 2)))))",
        ),
        (
            "enumMatch",
            "(defenum Color\n  (Red)\n  (Rgb i64 i64 i64))\n\n(defn red-channel ((c Color)) i64\n  (match c\n    ((Red) 255)\n    ((Rgb r g b) r)))",
        ),
        (
            "generics",
            "(defenum (Opt T)\n  (Empty)\n  (Full T))\n\n(defn unwrap-or (T) ((value (Opt T)) (default T)) T\n  (match value\n    ((Full x) x)\n    ((Empty) default)))",
        ),
        (
            "result",
            "(defn read-count ((path string)) (Result i64 string)\n  (let ((text string (try (read-file path))))\n    (make (Result i64 string) (Ok (try (parse-int (trim text)))))))",
        ),
        (
            "traitBounds",
            "(defn first-or ((T Copy)) ((xs (vec T)) (fallback T)) T\n  (if (> (len xs) 0)\n    (at xs 0)\n    fallback))",
        ),
        (
            "closures",
            "(defn map (T U) ((f (fn (T) U)) (xs (vec T))) (vec U)\n  (let ((mut out (vec U) (vector U)))\n    (for ((x T) xs)\n      (push! out (f x)))\n    out))",
        ),
        (
            "closureStorage",
            "(defstruct Handler\n  (callback (fn (i64) i64)))\n\n(defn main () unit\n  (println ((field (make Handler (callback (fn ((x i64)) (* x 2)))) callback) 21)))",
        ),
        (
            "condBranch",
            "(defn classify ((n i64)) str\n  (cond\n    ((< n 0) \"negative\")\n    ((= n 0) \"zero\")\n    (true \"positive\")))",
        ),
        (
            "letSequential",
            "(defn total ((base i64)) i64\n  (let* ((step i64 (* base 2))\n         (with-bonus i64 (+ step 10)))\n    with-bonus))",
        ),
        (
            "mathHelpers",
            "(defn blend01 ((a f64) (b f64) (t f64)) f64\n  (let ((u f64 (clamp t 0.0 1.0)))\n    (lerp a b u)))\n;; std/math.lust adds clamp01, clamp01-f32, fract, fract-f32, and lerp-f32",
        ),
        (
            "typedError",
            "(defenum AppError\n  (NotFound string)\n  (Failed string))\n\n(defn err-msg ((e (ref AppError))) string\n  (match e\n    ((NotFound msg) (clone (deref msg)))\n    ((Failed msg) (clone (deref msg)))))\n;; stdlib follows this pattern: IoError, JsonError, CsvError, FsError, ConcurrencyError, ArgError, PathError, HttpError",
        ),
        (
            "ifLetWhenLet",
            "(defn inc-or-zero ((x (Maybe i64))) i64\n  (if-let (Some v) x (+ v 1) 0))\n\n(defn log-ok ((r (Result string string))) unit\n  (when-let (Ok msg) r\n    (println msg)))",
        ),
        (
            "caseString",
            "(defn format-kind ((k string)) str\n  (case k\n    ((\"json\" \"js\") \"structured\")\n    ((\"csv\") \"tabular\")\n    (else \"plain\")))",
        ),
        (
            "genericMultiArity",
            "(defn pick (T)\n  (((x T)) T x)\n  (((x T) (y T)) T y))\n\n(defn main () unit\n  (println (pick 42))\n  (println (pick \"a\" \"b\")))",
        ),
        (
            "tryWithMapErr",
            "(defenum ReadErr\n  (Failed string))\n\n(defn load ((path str)) (Result string ReadErr)\n  (let ((text string (try (read-file path) (fn ((e string)) (Failed e)))))\n    (Ok text)))",
        ),
        (
            "jsZeroCopyView",
            "(defstruct pub Vec2\n  (repr C)\n  (x f32)\n  (y f32))\n\n(defextern upload-bytes (js \"uploadBytes\") ((buf (ref (vec u8)))) unit)\n(defexport js scale-vec2 ((p Vec2) (k f32)) Vec2\n  (make Vec2 (x (* (field p x) k)) (y (* (field p y) k))))\n;; Requires [crates] wasm-bindgen = \"=0.2.105\" and --target wasm32-unknown-unknown",
        ),
    ] {
        insert_str(&mut m, k, v);
    }
    Value::Object(m)
}

#[inline(never)]
fn guide_roadmap() -> Value {
    Value::Array(
        [
            "v2.0 Scheme nice-to-haves: all shipped (letrec, proper tail-call lowering, let*, case, internal define, first-class defn values, destructuring, multi-arity defn, optional/default/rest params, dynamic-wind/unwind-protect, numeric tower, lust repl, value-level quasiquote/sexpr, plist/pvec/pmap/pset, defsyntax syntax-rules, defgen/yield generators, condition/restart conventions, defproc procedural macros)",
            "v2.0 tooling: all shipped (header-comment special-form formatting, lust cache CLI + offline bundle export/import, assoc-type projection / defextern / lifetime rename, lust test runner + property-based/doc-test helpers, lust lsp server, --source-map + lust map-trace)",
            "v3.0 WebGPU browser games: all shipped and browser-verified (versioned packages + lust.lock, Cargo-backed [crates], conditional target compilation, wasm32-unknown-unknown + lust build --web / lust serve, expanded defextern + #[repr(C)] + (array T N) + async/await, f32 math & vector/matrix stdlib, naga-validated WGSL + std/wgsl.lust fragment builders, std/wgpu.lust, std/game.lust, examples/webgpu_game and examples/webgpu_compute, headless-Chromium render/compute/input/panic/reload/compositor oracles)",
            "v4.0 P0-P3: all shipped (bitwise/overflow/euclid/float ops, collections/at-mut/UTF-8, defconst/deftype, tuples/struct updates, rich match patterns & deep ref matching, bidirectional inference, generic/super/dyn traits & inherent impls, closure return/try & with-context, first-class letrec, generic/lifetime defgen + try/letrec, enum struct variants, richer defexport, recursive defproc & defsyntax fragments, effect inference & (effects ...) LST3044, ownership hints & LST3502 clone repair, std/concurrency.lust + thread-finished?, then-15-tool lust mcp & persistent inspect IDs, IncrementalDb + compile_cached_rlib, lust registry index + cache_verified_package, compiler submodule extraction, 3D/multi-pass WebGPU host + init_surface); hosted external registry servers remain out-of-repo infrastructure",
            "v5.0 P0-P3: all shipped (zero-Python pure-Lust verify/banner/bench/compositor tools, incremental .rlib hit/miss/prune stats, host/lust-wgpu pipeline layouts/MSAA resolve/viewport/scissor/stencil/query-resolve/texture-copy, std/math.lust 3D helpers, variadic chained comparisons, upgraded lust lsp with incremental sync/completion/signatureHelp/codeAction/inlayHint/semanticTokens/workspaceSymbol, expanded formatter + --range, higher-order effects & deeper ownership hints, thread-scope + mpsc/oneshot + async-select/async-timeout, REPL history/:effects/:hints/:doc, parallel/snapshot/--bench lust test, zero include! splits in src/, const/trait/impl-method rename + convert-to-ref + extract-function, [workspace] + registry fetch + tree/outdated/audit, 500-seed fuzzer & mutation tests, macOS/Windows CI matrix, bench --history, examples/webgpu_3d, examples/desktop_game, host/lust-game polish, CHANGELOG.md & docs/)",
            "v6.0 P0-P3: all shipped (sliced inspect, filtered guide, lust explain, Lust-vocabulary rustc ownership help, actionable ownershipHint edits incl. dead-defn, 23-tool MCP with in-process symbol/references/callers/callees/explain queries, workspace check/build/test --member, directory/stdin fmt, patch persistentId/apply-hint/change-signature/inline-function + macro/deftype rename + shorthand pattern expansion, per-project IncrementalDb keying, LUSTCACHE1 rlibs/ parity, lust doc, lust watch, canonical repo format sweep, live webgpu_3d Chromium smoke, and host/lust-game StereoPannerNode/Clipboard/ResizeObserver APIs)",
            "v7.0 P0-P3: all shipped (exhaustive effects/ownership walkers, actionable redundant-lifetime edits, per-revision LSP compile/inspect cache, pure #[path] submodule splits for check/codegen/patch/expand/lust-wgpu/end_to_end with zero include!, smart inferred extract-function, lust fix --hint, lust check --errors-only, lust completions, shared lust_prelude .rlib, LSP documentHighlight/foldingRange/selectionRange/callHierarchy/didChangeWatchedFiles, std/json.lust, webgpu_3d ResizeObserver dogfooding, and expanded effect/extract/Unicode line_col fuzzing)",
            "v8.0 P0-P3: all shipped (lust build --separate root .rlib linking, demand-emitted lust_runtime .rlib, acyclic sibling DAG caching with transitive invalidation, deduplicated std/json.lust + std/path.lust + std/args.lust with deftest coverage, cached-AST LSP + typeDefinition/implementation/linkedEditingRange/codeLens, Inspection::def_index, auto-(mutref) extract-function, lust fix --all-hints, sub-2.8k LOC src/ files, ./bench/run --ide telemetry, and full ResizeObserver cleanup in examples/webgpu_3d)",
            "v9.0 P0-P3: all shipped (lean strip_top_level_def_blocks separate_root.rs + --separate --lib/wasm32, 24-tool MCP with errorsOnly/separate/hint/allHints/doc, cached LSP LineIndex + semanticTokens/range/documentLink/executeCommand, generic single-param inline-function, inline deftests across all 7 pure-Lust std/*.lust modules, repo-wide sub-2.8k LOC .rs splits, --separate differential & Unicode LSP didChange fuzzing, orbit-camera-view + panning hook in examples/webgpu_3d, and warm-LSP telemetry in ./bench/run --ide)",
            "v10.0 P0-P3: all shipped (5/5 green Linux/macOS/Windows/MSRV-1.89/benchmark CI, boxed clap subcommands + small-stack guide_json, lavapipe headless Vulkan CI, structured codegen::EmitOptions, cross-module pub macro auto-qualification, persistent-collection & user-trait Iterable for iteration, first-class trait method values, multi-param generic inline-function, AST-based 0-param generic change-signature, JSON serializer + typed JsonError/IoError, std/io + std/time + std/collections with 21 deftests across 10 pure-Lust modules, zero-dep VS Code LSP extension + Neovim config + Windows release target + scripts/install.sh)",
            "v11.0 P0-P3: all shipped (generic std/collections helpers + prop-checks, std/csv + std/fs, inline game/wgpu deftests, bounded-generic/lifetime inline-function + AST-driven change-signature via parse_defn_header, type-directed bigint/rational/complex literals, check_captures.rs split, json j-arr/j-obj, interactive 7-cube instanced examples/webgpu_3d with orbit/audio-pan/clipboard JSON export, scripts/doc_check.lust pure-Lust link checker, deterministic --bench & for/Iterable/EmitOptions differential fuzzing, scripts/package_vsix.sh + .vsix release job, scripts/install.ps1 + 5 release targets, PR benchmark deltas + macOS queue resilience)",
            "v12.0 P0-P3: all shipped (Draft 2020-12 JSON Schemas via lust schema + schemas/*.schema.json, uniform --max-bytes/--cursor & MCP maxBytes/cursor slicing, additive Diagnostic relatedInformation/tags/why/fix.cost, 25-tool MCP with outputSchema/annotations/resources/prompts/logging/progress/cancelled/batch, LSP 3.17 pull diagnostics/cancel/rangeFormatting/refresh/codeAction.data/lust.explainDiagnostic/lust.previewPatch, lsp_extras.rs split, shared sessionId/etag bridge, IDE telemetry, cross-protocol parity & cancel fuzzing)",
            "v13.0 shipped (12/20; remaining items rolled into v14.0): WebGL2 downlevel limits + max_texture_dimension_2d clamp + AutoFinish + sRGB helper, diagnosable browser_smoke_test.sh + WebGL2 pass, aarch64 artifact check + >10% bench warnings, lust build --web --prod, lust serve .webmanifest + Accept-Encoding, multiline TOML [web] arrays, widened js/c extern ABI, std/math fract/clamp01, LST1001/E0499 hints, fuzz/ libFuzzer targets (+ 2 lexer UTF-8 fixes), inspect --max-bytes 71ms->42ms, typed FsError/ConcurrencyError/ArgError, default-param & multi-arity patch refactors, guide discoverability",
            "v14.0 shipped: wasm32 std/concurrency.lust parity, scheduled .github/workflows/fuzz.yml, multi-arity defn_span, inspect_budget/check_builtins_ops/check_exprs_forms/patch_multi_arity/patch_typed_error sub-2.4k splits, host/lust-http license+clippy+loopback test in verify, run-program-inherit, init-canvas-webgl/surface-is-srgb, __lust_apply1, write-buffer-slice + readback-save-png, zero-copy js typed-array views (&[T]/&mut [T]), local warm workspace daemon (lust daemon + LUST_DAEMON_ADDR), IncrementalDb re-export/trait-impl/cycle invalidation, companion text precompression + ETag/304 + [web] --verify-budgets, E0502/LST1002 hints, PathError, change-signature \"arity\": N, extract-constant, convert-to-typed-error, codeAction/resolve, streaming MCP test progress, lust cache stats, bench/results.json p50/p95 refresh, Homebrew/Scoop templates & release.yml rendering, scripts/build_docs_site.lust, examples/repo_index/, README/SPEC/CHANGELOG/guide sync",
            "v15.0 P0-P2 shipped (P3 Pages deployed; Open VSX/Marketplace & tap/bucket automation prepped): resilient release.yml, fuzz.yml 4/4 green, if-let/when-let prelude macros, owned string/(ref string) case, ./verify TMPDIR fallback, CLI/LSP daemon discovery + (mtime_ns,size) fast path + concurrent clients, lazy codeAction/resolve, 50-module incremental bench, lust run --map-trace, generic multi-arity defn, convert-to-typed-error caller arm rewrites, flat #[repr(C)] js struct marshaling, examples/http_demo, optional serve-tls feature, Pages workflow, 17 checked cookbook examples",
            "v16.0 P0-P2 shipped (P3 docs site shipped; Open VSX/Marketplace, tap/bucket & v15.0 tagging pending): wasm32 std/http.lust parity + HttpError + inline deftests, serve-tls HTTPS loopback test wired into CI, cli/mod.rs + lsp_server.rs submodule splits (1,522/1,549 LOC), bench/results.json incremental section + >10% regression warnings, daemon-routed LSP pull diagnostics + daemon doc/symbol/references endpoints, headless-Chromium flat #[repr(C)] struct + zero-copy typed-array round-trip smoke, 7 fuzz targets (+expand/check/patch), WebSocket echo + http_demo loopback probe in verify, cross-module macro expansionStack provenance, generic multi-arity convert-to-typed-error + 2-arg try composition fix, generic extract-function lifetime/type-param forwarding, scripts/drift_check.sh, docs/cookbook.md + search index, .agents/skills/lust/SKILL.md + scripts/snippet_check.lust compile-verify gate",
        ]
        .iter()
        .map(|s| Value::String((*s).to_owned()))
        .collect(),
    )
}

#[inline(never)]
fn guide_diagnostic_registry() -> Value {
    let mut registry = Map::new();
    for (code, desc) in crate::diagnostic::DIAGNOSTIC_CODES {
        insert_str(&mut registry, code, desc);
    }
    Value::Object(registry)
}

pub fn guide_json() -> Value {
    let mut root = Map::new();
    root.insert(
        "schemaVersion".to_owned(),
        json!(crate::diagnostic::SCHEMA_VERSION),
    );
    root.insert("language".to_owned(), guide_language());
    root.insert("agentContract".to_owned(), guide_agent_contract());
    root.insert("grammar".to_owned(), guide_grammar());
    root.insert("types".to_owned(), guide_types());
    root.insert("generics".to_owned(), guide_generics());
    root.insert("traits".to_owned(), guide_traits());
    root.insert("forms".to_owned(), guide_forms());
    root.insert("operatorTransparency".to_owned(), Value::String("binary operators — comparison and arithmetic alike — peel one reference layer per side before unifying because operators inspect rather than consume; arithmetic operands are copy types so dereference is never a move".to_owned()));
    root.insert("mutrefCoercion".to_owned(), Value::String("a mutable reference unifies into shared-reference expectations — passing a mutref where (ref T) is expected is free and the source stays usable; the reverse is refused".to_owned()));
    root.insert("macros".to_owned(), guide_macros());
    root.insert("ownership".to_owned(), guide_ownership());
    root.insert("patching".to_owned(), guide_patching());
    root.insert("mcp".to_owned(), guide_mcp());
    root.insert("examples".to_owned(), guide_examples());
    root.insert("diagnosticRegistry".to_owned(), guide_diagnostic_registry());
    root.insert("roadmap".to_owned(), guide_roadmap());
    Value::Object(root)
}

pub fn guide_filtered(section: Option<&str>, lookup: Option<&str>) -> Result<Value, String> {
    let full = guide_json();
    if let Some(sec) = section {
        let Some(val) = full.get(sec) else {
            let valid: Vec<&str> = full
                .as_object()
                .map(|m| m.keys().map(String::as_str).collect())
                .unwrap_or_default();
            return Err(format!(
                "unknown guide section '{}'; expected one of: {}",
                sec,
                valid.join(", ")
            ));
        };
        return Ok(json!({
            "schemaVersion": crate::diagnostic::SCHEMA_VERSION,
            "section": sec,
            "data": val,
        }));
    }
    if let Some(term) = lookup {
        let needle = term.to_ascii_lowercase();
        let mut matches = Map::new();
        for sec in [
            "grammar",
            "forms",
            "types",
            "diagnosticRegistry",
            "patching",
        ] {
            let Some(map) = full.get(sec).and_then(Value::as_object) else {
                continue;
            };
            let mut sub = Map::new();
            for (k, v) in map {
                if k.to_ascii_lowercase().contains(&needle)
                    || v.to_string().to_ascii_lowercase().contains(&needle)
                {
                    sub.insert(k.clone(), v.clone());
                }
            }
            if !sub.is_empty() {
                matches.insert(sec.to_owned(), Value::Object(sub));
            }
        }
        return Ok(json!({
            "schemaVersion": crate::diagnostic::SCHEMA_VERSION,
            "lookup": term,
            "matches": matches,
        }));
    }
    Ok(full)
}

pub fn guide_human() -> String {
    format!(
        "lust❤️‍🔥 v{} — Rust-native agentic Lisp\n\
         \n\
         Core forms: defn, defgen, defextern, defopaque, defasync, defexport, defstruct, defenum, deftrait, impl, match, case, cond, if-let, when-let, defmacro, defsyntax, defproc, let, let*, letrec, define, if, while, for, vector, array, hashmap, hashset, make, field, ref, mutref, deref, clone, fmt.\n\
         Agent contract: frozen schemaVersion=1 JSON envelopes, MCP stdio (2025-06-18), canonical formatting, explicit types, hygienic macros, inspectable provenance stacks.\n\
         Run `lust guide --json` for the complete versioned machine-readable grammar and diagnostic registry.\n",
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
mod tests {
    use super::guide_json;

    #[test]
    fn guide_json_fits_within_small_thread_stack() {
        let handle = std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(guide_json)
            .expect("spawn guide stack test thread");
        let value = handle.join().expect("guide_json overflowed 512 KiB stack");
        assert_eq!(value["schemaVersion"], crate::diagnostic::SCHEMA_VERSION);
        assert_eq!(value["mcp"]["tools"].as_array().map(Vec::len), Some(25));
    }
}
