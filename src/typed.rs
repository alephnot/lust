use crate::diagnostic::ExpansionContext;
use crate::source::Span;
use crate::target::BrowserAbi;
use crate::types::{Type, TypeNameRef};
use std::collections::HashMap;

/// Per-module macro-expansion provenance indices keyed by module path then
/// surface `(start, end)` span, built over each module's expanded forms.
/// Source-map segments consult it to attach an `expansionStack`.
pub type ExpansionIndices = HashMap<String, HashMap<(usize, usize), Vec<ExpansionContext>>>;

#[derive(Clone, Debug)]
pub struct ModuleInfo {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReexportKind {
    Function,
    Type,
    Trait,
}

#[derive(Clone, Debug)]
pub struct CheckedReexport {
    pub module: String,
    pub alias: String,
    pub target_module: String,
    pub target_name: String,
    pub kind: ReexportKind,
    pub public: bool,
}

#[derive(Clone, Debug)]
pub struct CheckedConst {
    pub name: String,
    pub module: String,
    pub public: bool,
    pub ty: Type,
    pub value: TypedExpr,
    pub span: Span,
    pub name_span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedTypeAlias {
    pub name: String,
    pub module: String,
    pub public: bool,
    pub type_params: Vec<String>,
    pub target: Type,
    pub span: Span,
    pub name_span: Span,
}

#[derive(Clone, Debug)]
pub struct MacroDefRecord {
    pub name: String,
    pub module: String,
    pub form: &'static str,
    pub public: bool,
    pub span: Span,
    pub name_span: Span,
}

#[derive(Clone, Debug)]
pub struct MacroRefRecord {
    pub target_name: String,
    pub target_module: String,
    pub span: Span,
    pub module: String,
}

#[derive(Clone, Debug)]
pub struct CheckedProgram {
    /// Name of the crate-root module; its definitions use bare keys.
    pub root_module: String,
    pub modules: Vec<ModuleInfo>,
    pub structs: Vec<CheckedStruct>,
    pub enums: Vec<CheckedEnum>,
    pub type_aliases: Vec<CheckedTypeAlias>,
    pub consts: Vec<CheckedConst>,
    pub functions: Vec<CheckedFunction>,
    pub traits: Vec<CheckedTrait>,
    pub impls: Vec<CheckedImpl>,
    pub reexports: Vec<CheckedReexport>,
    /// Macro definitions (`defmacro`/`defsyntax`/`defproc`) preserved for
    /// `inspect` and graph-aware `rename`.
    pub macro_defs: Vec<MacroDefRecord>,
    /// Macro reference sites (invocations, `defsyntax` rule heads, and
    /// `defproc` calls) preserved for `inspect` and graph-aware `rename`.
    pub macro_references: Vec<MacroRefRecord>,
    /// Every user-type name occurrence in type syntax, in no particular
    /// order; macro-duplicated annotations may repeat a span.
    pub type_references: Vec<TypeNameRef>,
    /// Every type-directed field/variant name occurrence in expressions.
    pub member_references: Vec<MemberReference>,
    /// Declared lifetime parameters on structs, enums, and functions.
    pub lifetime_defs: Vec<LifetimeDef>,
    /// Every occurrence of a declared lifetime parameter within its owner.
    pub lifetime_references: Vec<LifetimeRef>,
    /// Canonical paths of compile-time embedded assets (`include-str`,
    /// `include-bytes`), sorted and deduplicated for deterministic cache keys.
    pub embedded_assets: Vec<std::path::PathBuf>,
    /// Effective browser ABI the program was checked for; `Native` for
    /// ordinary compilation.
    pub browser_abi: BrowserAbi,
    /// Macro-expansion provenance per module path, for source-map
    /// `expansionStack` entries on emitted segments.
    pub expansion_indices: ExpansionIndices,
}

#[derive(Clone, Debug)]
pub struct LifetimeDef {
    pub name: String,
    pub owner_id: String,
    pub decl_span: Span,
    pub module: String,
}

#[derive(Clone, Debug)]
pub struct LifetimeRef {
    pub name: String,
    pub owner_id: String,
    pub span: Span,
    pub module: String,
}

/// A type-directed reference to a struct field or enum variant in expression
/// syntax: `(field x name)`, struct initializer labels, enum construction,
/// and variant patterns.
#[derive(Clone, Debug)]
pub struct MemberReference {
    pub kind: MemberReferenceKind,
    pub name: String,
    /// Base struct/enum name the member was resolved against.
    pub owner_type: String,
    pub span: Span,
    /// Simple name of the module whose source contains this occurrence.
    pub module: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberReferenceKind {
    Field,
    Variant,
}

#[derive(Clone, Debug)]
pub struct CheckedTypeParam {
    pub name: String,
    pub span: Span,
    /// Trait bounds declared on this parameter, in surface order.
    /// Empty means unconstrained.
    pub bounds: Vec<CheckedBound>,
}

#[derive(Clone, Debug)]
pub struct CheckedBound {
    pub name: String,
    pub span: Span,
    /// True for `(rust "crate::path::Trait")`: an exact Rust trait path used
    /// by FFI. External bounds are emitted but not interpreted as Lust
    /// capabilities; rustc remains the authority at monomorphization.
    pub external: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReprKind {
    C,
    Transparent,
}

#[derive(Clone, Debug)]
pub struct CheckedStruct {
    pub name: String,
    pub name_span: Span,
    /// Simple name of the defining module; the root module uses its file stem.
    pub module: String,
    pub public: bool,
    pub repr: Option<ReprKind>,
    pub extra_derives: Vec<String>,
    pub lifetimes: Vec<String>,
    pub type_params: Vec<CheckedTypeParam>,
    pub fields: Vec<CheckedField>,
    /// `Some(rust_path)` for `(defopaque Name "rust::Path")`: the name is an
    /// opaque alias to an externally-defined Rust type. Such entries have no
    /// fields, generics, derives, or constructors.
    pub opaque_path: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedField {
    pub name: String,
    pub ty: Type,
    pub span: Span,
    pub name_span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedEnum {
    pub name: String,
    pub name_span: Span,
    /// Simple name of the defining module; the root module uses its file stem.
    pub module: String,
    pub public: bool,
    pub repr: Option<ReprKind>,
    pub extra_derives: Vec<String>,
    pub lifetimes: Vec<String>,
    pub type_params: Vec<CheckedTypeParam>,
    pub variants: Vec<CheckedVariant>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedVariant {
    pub name: String,
    pub fields: Vec<CheckedVariantField>,
    pub span: Span,
    pub name_span: Span,
}

impl CheckedVariant {
    pub fn is_struct_variant(&self) -> bool {
        self.fields.iter().any(|field| field.name.is_some())
    }
}

#[derive(Clone, Debug)]
pub struct CheckedVariantField {
    pub name: Option<String>,
    pub name_span: Option<Span>,
    pub ty: Type,
    pub span: Span,
}

/// A user-defined trait: a named collection of method signatures whose
/// first parameter is the `Self` receiver. Methods are invoked with ordinary
/// function-call syntax and dispatch statically through the impl registry.
#[derive(Clone, Debug)]
pub struct CheckedTraitAssocType {
    pub name: String,
    pub default_type: Option<Type>,
    pub name_span: Span,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedImplAssocType {
    pub name: String,
    pub ty: Type,
    pub name_span: Span,
    pub type_span: Span,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedTrait {
    pub name: String,
    pub name_span: Span,
    /// Simple name of the defining module; the root module uses its file stem.
    pub module: String,
    pub public: bool,
    pub type_params: Vec<CheckedTypeParam>,
    pub supertraits: Vec<String>,
    pub assoc_types: Vec<CheckedTraitAssocType>,
    pub methods: Vec<CheckedTraitMethod>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedTraitMethod {
    pub name: String,
    pub params: Vec<CheckedParam>,
    pub return_type: Type,
    pub has_default: bool,
    pub default_body: Option<TypedExpr>,
    pub span: Span,
    pub name_span: Span,
}

/// An implementation of a trait for one concrete type. Method bodies are
/// checked as ordinary functions with `Self` substituted by the target type.
#[derive(Clone, Debug)]
pub struct CheckedImpl {
    pub trait_name: String,
    pub trait_args: Vec<Type>,
    pub type_name: String,
    pub type_params: Vec<CheckedTypeParam>,
    pub type_args: Vec<Type>,
    /// Simple name of the module the impl form appears in.
    pub module: String,
    pub assoc_types: Vec<CheckedImplAssocType>,
    pub methods: Vec<CheckedFunction>,
    pub span: Span,
}

/// How a `defextern` binding reaches its implementation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExternKind {
    /// Bare `"rust::path"` or `(callback "rust::path")`: a plain Rust call.
    /// Callback additionally marks function-typed parameters `static_fn`
    /// so closures passed in satisfy `'static` bounds.
    Rust,
    /// `(method "name")`: emit `(receiver).name(rest)` — the first declared
    /// parameter is the receiver.
    Method,
    /// `(async "rust::path")`: the Rust callee returns a future; the emitted
    /// wrapper is itself `async` and awaits it. The Lust signature returns
    /// `(future T)` like `defasync`.
    Async,
    /// `(js "name")`: a JS import available only on the Bindgen browser ABI.
    Js,
    /// `(c "name")`: a trusted C import restricted to the safe scalar ABI.
    C,
}

/// The resolved target of a `defextern` declaration.
#[derive(Clone, Debug)]
pub struct ExternSpec {
    pub kind: ExternKind,
    /// Rust path for Rust/Async, method identifier for Method, the JS
    /// `js_name` for Js, or the C link name for C.
    pub target: String,
}

/// The foreign ABI a `defexport` publishes through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportKind {
    /// `(defexport js name ...)` — `#[wasm_bindgen]` export, Bindgen only.
    Js,
    /// `(defexport c name ...)` — `#[no_mangle] extern "C"` export.
    C,
}

#[derive(Clone, Debug)]
pub struct CheckedFunction {
    pub name: String,
    pub name_span: Span,
    pub module: String,
    pub public: bool,
    pub lifetimes: Vec<String>,
    pub type_params: Vec<CheckedTypeParam>,
    pub params: Vec<CheckedParam>,
    pub return_type: Type,
    pub body: TypedExpr,
    /// When `Some`, this function is a `(defextern ...)` binding; `target`
    /// is the Rust path, method name, or JS/C link name per `kind`.
    pub extern_spec: Option<ExternSpec>,
    /// When `Some`, this function is a `(defexport ...)` published through a
    /// foreign ABI rather than called from Lust.
    pub export_kind: Option<ExportKind>,
    /// True for `(defasync ...)` and `(async ...)` externs: the emitted Rust
    /// function is `async fn` and callers see `(future T)`.
    pub async_fn: bool,
    /// When `Some`, this function is one arity clause `(base_name, arity)` of
    /// a multi-arity `defn`.
    pub overload_group: Option<(String, usize)>,
    /// True for synthesized forwarding wrappers emitted for optional/default
    /// `defn` parameters.
    pub overload_wrapper: bool,
    /// True for `(deftest name body ...)` test functions.
    pub is_test: bool,
    /// When `Some(elem_ty)`, this function is a `(defgen ...)` lowered to a
    /// zero-allocation stack-frame `Iterator<Item = elem_ty>` state machine.
    pub gen_elem_type: Option<Type>,
    /// Optional declared effect bitmask from `(effects pure | io fs net thread gpu ...)`.
    pub declared_effects: Option<u8>,
    /// Full enclosing `(defn ...)` span (differs from clause `span` on multi-arity clauses).
    pub defn_span: Span,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedParam {
    pub name: String,
    pub var_id: usize,
    pub ty: Type,
    pub span: Span,
    pub name_span: Span,
    pub type_span: Span,
    /// True when a function-typed `defn` parameter flows into boxed storage
    /// (directly or via forwarding to another function that stores it), so
    /// emission adds `+ 'static` to its `impl Fn` bound.
    pub static_fn: bool,
}

#[derive(Clone, Debug)]
pub struct TypedBinding {
    pub name: String,
    pub var_id: usize,
    pub mutable: bool,
    pub ty: Type,
    pub value: TypedExpr,
    pub span: Span,
    pub name_span: Span,
    pub type_span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMode {
    /// Captured `str`, shared `ref`, or scalar `Copy` primitive passed by value.
    ByValue,
    /// Captured immutable non-`Copy` value passed as `&T`.
    SharedRef,
    /// Captured value mutated inside the `letrec` passed as `&mut T`.
    MutRef,
    /// Captured immutable `(mutref T)` reborrowed as `&mut T`.
    ReborrowMut,
    /// Captured unboxed function/closure value passed as `&LustLrFnN`.
    FnRef,
}

#[derive(Clone, Debug)]
pub struct LetrecCapture {
    pub var_id: usize,
    pub name: String,
    pub ty: Type,
    pub mode: CaptureMode,
    /// Index of the synthetic generic type parameter when `mode == CaptureMode::FnRef`.
    pub fn_type_param: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct TypedLetrecBinding {
    pub name: String,
    pub name_span: Span,
    pub params: Vec<CheckedParam>,
    pub return_type: Type,
    pub return_type_span: Span,
    pub body: TypedExpr,
    /// Outer local variables captured by this binding (directly or transitively
    /// through calls to sibling bindings in the same `letrec`).
    pub captures: Vec<LetrecCapture>,
    /// Outer explicit lifetimes referenced by this binding's signature, captures,
    /// or body, re-declared on the emitted inner `fn`.
    pub outer_lifetimes: Vec<String>,
    /// Outer enclosing generic type parameters (with bounds) referenced by this
    /// binding's signature, captures, or body, re-declared on the emitted inner `fn`.
    pub outer_type_params: Vec<CheckedTypeParam>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TypedPatternBinding {
    pub name: String,
    pub var_id: usize,
    pub ty: Type,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TypedPattern {
    Variant {
        enum_name: String,
        variant: String,
        fields: Vec<TypedPattern>,
        named_fields: Vec<String>,
        rest: bool,
        span: Span,
    },
    Struct {
        struct_name: String,
        fields: Vec<(String, TypedPattern)>,
        rest: bool,
        span: Span,
    },
    Tuple {
        elements: Vec<TypedPattern>,
        span: Span,
    },
    Array {
        elements: Vec<TypedPattern>,
        span: Span,
    },
    Range {
        start: LiteralPatternValue,
        end: LiteralPatternValue,
        inclusive: bool,
        ty: Type,
        span: Span,
    },
    Binding(TypedPatternBinding),
    Wildcard {
        span: Span,
    },
    Literal {
        value: LiteralPatternValue,
        ty: Type,
        span: Span,
    },
    Or {
        patterns: Vec<TypedPattern>,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum LiteralPatternValue {
    Char(char),
    Integer(String),
    String(String),
    Bool(bool),
}

impl TypedPattern {
    pub fn span(&self) -> Span {
        match self {
            TypedPattern::Variant { span, .. }
            | TypedPattern::Struct { span, .. }
            | TypedPattern::Tuple { span, .. }
            | TypedPattern::Array { span, .. }
            | TypedPattern::Range { span, .. }
            | TypedPattern::Wildcard { span }
            | TypedPattern::Literal { span, .. }
            | TypedPattern::Or { span, .. } => *span,
            TypedPattern::Binding(binding) => binding.span,
        }
    }

    pub fn is_catch_all(&self) -> bool {
        match self {
            TypedPattern::Binding(_) | TypedPattern::Wildcard { .. } => true,
            TypedPattern::Struct { fields, .. } => fields.iter().all(|(_, p)| p.is_catch_all()),
            TypedPattern::Tuple { elements, .. } | TypedPattern::Array { elements, .. } => {
                elements.iter().all(TypedPattern::is_catch_all)
            }
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TypedMatchArm {
    pub pattern: TypedPattern,
    pub guard: Option<TypedExpr>,
    pub body: TypedExpr,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TypedExpr {
    pub kind: TypedExprKind,
    pub ty: Type,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

/// Standard-library operations surfaced as builtin forms. String
/// operations never consume their receiver (emission is method-call style,
/// which auto-borrows in Rust) and always return owned data, because the
/// language has no lifetimes to express borrowing results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathOp {
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Atan2,
    Pow,
    Exp,
    Log,
    Floor,
    Ceil,
    Round,
    Abs,
    Min,
    Max,
    Clamp,
    Lerp,
    ToRadians,
    ToDegrees,
    Pi,
    Tau,
    Inf,
    NegInf,
    IsNan,
    IsFinite,
    IsInfinite,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    Shl,
    Shr,
    Popcount,
    LeadingZeros,
    TrailingZeros,
    DivEuclid,
    RemEuclid,
    WrappingAdd,
    WrappingSub,
    WrappingMul,
    SaturatingAdd,
    SaturatingSub,
    SaturatingMul,
    CheckedAdd,
    CheckedSub,
    CheckedMul,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollOp {
    VecWithCapacity,
    VecClear,
    VecTruncate,
    VecInsert,
    VecRemove,
    VecReverse,
    VecContains,
    VecExtend,
    MapKeys,
    MapValues,
    StrAsBytes,
    FromUtf8,
    BytesSlice,
    WithContext,
}

impl CollOp {
    pub fn mutates_first_arg(self) -> bool {
        matches!(
            self,
            Self::VecClear
                | Self::VecTruncate
                | Self::VecInsert
                | Self::VecRemove
                | Self::VecReverse
                | Self::VecExtend
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinOp {
    /// `(lines s)` — split into lines, owned results.
    Lines,
    /// `(split s sep)` — split on a separator, owned results.
    Split,
    /// `(split-whitespace s)` — split on Unicode whitespace runs, skipping
    /// empty pieces — the tokenization primitive, mirroring
    /// str::split_whitespace exactly.
    SplitWhitespace,
    /// `(join parts sep)` — concatenate with a separator.
    Join,
    /// `(trim s)` — strip leading and trailing whitespace.
    Trim,
    /// `(replace s from to)` — replace all occurrences.
    Replace,
    /// `(contains s sub)` — substring test.
    Contains,
    /// `(starts-with s prefix)`.
    StartsWith,
    /// `(ends-with s suffix)`.
    EndsWith,
    /// `(slice s lo)` / `(slice s lo hi)` — character-indexed substring,
    /// borrowing: indices count Unicode scalar values, never bytes, so a
    /// slice can never split inside a multi-byte character. The result
    /// borrows the operand as str — the first borrowing builtin result.
    Slice,
    /// `(char-len s)` — character count, the coherent length unit for
    /// slice indices; `len` remains byte length, matching Rust exactly.
    CharLen,
    /// `(index-of haystack needle)` — character index of the first
    /// occurrence as (Maybe usize): Some at the hit, None when absent.
    /// Character units, coherent with slice — find-then-slice composes.
    IndexOf,
    /// `(uppercase s)`.
    Uppercase,
    /// `(lowercase s)`.
    Lowercase,
    /// `(zip a b)` — consume two vectors into one vector of prelude
    /// pairs, truncating at the shorter input exactly like Rust's zip.
    /// Consuming is the point: elements move, never clone.
    Zip,
    /// `(enumerate v)` — consume a vector into pairs of usize index and
    /// element, Rust-enumerate ordering (index first).
    Enumerate,
    /// `(run-program program args)` — spawn a process, capturing output:
    /// `(Result ProcessOutput string)`, where Ok carries exit status and
    /// both streams regardless of the exit code (a nonzero exit is a
    /// successful run), and Err is a spawn failure — program missing,
    /// permissions — mirroring std::process::Command::output exactly.
    RunProgram,
    /// `(run-program-inherit program args)` — spawn a process whose stdin,
    /// stdout, and stderr stay attached to this process's terminal streams,
    /// mirroring std::process::Command::status. The result is
    /// `(Result i64 string)`: Ok is the exit status (or -1 when terminated
    /// by a signal), Err is spawn failure. This is the terminal/TUI counterpart
    /// to run-program's capture-oriented API; both execute directly without a
    /// shell.
    RunProgramInherit,
    /// `(read-file path)` — `(Result string string)`; Ok is the file
    /// contents, Err carries path and OS error text.
    ReadFile,
    /// `(read-bytes path)` — `(Result (vec u8) string)`; Ok is the raw file
    /// bytes, Err carries path and OS error text.
    ReadBytes,
    /// `(read-dir path)` — `(Result (vec string) string)`; Ok is the
    /// sorted list of entry file names, Err carries path and OS error text.
    ReadDir,
    /// `(write-file path contents)` — `(Result unit string)` with path and
    /// OS error text on failure.
    WriteFile,
    /// `(file-exists? path)` — existence predicate; not a race-free
    /// substitute for handling read/write Results.
    FileExists,
    /// `(args)` — command-line arguments including the program name at
    /// index 0, mirroring Rust's env::args.
    Args,
    /// `(exit code)` — terminate the process.
    Exit,
    /// `(chars s)` — the character vector of a string; explicit because
    /// UTF-8 makes character access an operation, never an indexing.
    /// Mirrors str::chars collected into an owned vector.
    Chars,
    /// `(digit? c)` — char classification, mirroring char::is_ascii_digit.
    Digit,
    /// `(alphabetic? c)` — mirroring char::is_alphabetic.
    Alphabetic,
    /// `(whitespace? c)` — mirroring char::is_whitespace.
    Whitespace,
    /// `(parse-int s)` — `(Result i64 string)`; invalid input is an Err
    /// whose message names the input.
    ParseInt,
    /// `(int-parses? s)` — whether the string is a valid integer literal,
    /// for branching without inspecting the error value.
    IntParses,
    /// `(env-var name)` — `(Maybe string)`: Some with the owned value when
    /// the variable exists as valid Unicode, None when absent or
    /// non-Unicode. Always owned — process-global state cannot be borrowed.
    /// Mutation is deliberately absent: Rust 2024 marks env::set_var
    /// unsafe because process-global mutation is unsound with threads.
    EnvVar,
    /// `(unix-time-ms)` — wall-clock milliseconds since the unix epoch as
    /// i64; panics in the impossible case of a pre-epoch system clock
    /// rather than silently reporting wrong data.
    UnixTimeMs,
    /// `(mono-time-ms)` — monotonic milliseconds since an arbitrary
    /// process-fixed epoch. Meaningful only as differences: subtract two
    /// samples to measure elapsed time immune to wall-clock adjustments.
    MonoTimeMs,
    /// `(mono-time-ns)` — monotonic nanoseconds since an arbitrary
    /// process-fixed epoch. Meaningful only as differences.
    MonoTimeNs,
    /// `(sleep-ms n)` — sleep the current thread for n milliseconds.
    /// Negative durations clamp to zero rather than panicking, because the
    /// dominant dynamic input is remaining-time computation where negative
    /// means already-overdue — Go's time.Sleep semantics exactly.
    SleepMs,
    /// `(path-join base name)` — join path components with the platform
    /// separator, mirroring Path::join. Textual manipulation — no
    /// filesystem access, no existence requirement.
    PathJoin,
    /// `(path-parent path)` — `(Maybe string)`: the parent directory
    /// textually, None at the root or for non-Unicode components,
    /// mirroring Path::parent exactly.
    PathParent,
    /// `(path-file-name path)` — `(Maybe string)`: the final component,
    /// None for `..`-terminated and root paths or non-Unicode components.
    PathFileName,
    /// `(path-stem path)` — `(Maybe string)`: the file name without its
    /// extension; dotfiles are stems in themselves, mirroring
    /// Path::file_stem.
    PathStem,
    /// `(path-extension path)` — `(Maybe string)`: the extension without
    /// the dot; dotfiles have no extension, mirroring Path::extension.
    PathExtension,
    /// `(is-dir? path)` — directory predicate following symlinks, like
    /// Path::is_dir. Complements file-exists?, which is true for anything.
    IsDir,
    /// `(is-file? path)` — regular-file predicate following symlinks.
    IsFile,
    /// `(create-dir-all path)` — `(Result unit string)`; recursive like
    /// mkdir -p and succeeds when the directory already exists, mirroring
    /// fs::create_dir_all. No bang: filesystem effects never mutate an
    /// operand place, the write-file precedent.
    CreateDirAll,
    /// `(remove-file path)` — `(Result unit string)`, mirroring
    /// fs::remove_file: files and symlinks only, never directories.
    RemoveFile,
    /// `(open-reader path)` — `(Result reader string)`; a buffered reader
    /// over the file, move-only and closed by dropping (RAII).
    OpenReader,
    /// `(open-writer path)` — `(Result writer string)`; a buffered writer
    /// creating or truncating the file, mirroring File::create.
    OpenWriter,
    /// `(open-appender path)` — `(Result writer string)`; append mode,
    /// creating the file when missing — the shell `>>` shape.
    OpenAppender,
    /// `(stdin-reader)` — the process's standard input as a reader, the
    /// same opaque type as file readers because both are BufRead + Send.
    StdinReader,
}

#[derive(Clone, Debug)]
pub enum SExprTemplate {
    Sym(String),
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Char(char),
    List(Vec<SExprTemplateItem>),
}

#[derive(Clone, Debug)]
pub enum SExprTemplateItem {
    Item(SExprTemplate),
    Unquote(TypedExpr),
    Splice(TypedExpr),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SExprOp {
    Sym,
    Int,
    Float,
    Str,
    Bool,
    Char,
    List,
    ToString,
    Tag,
    Items,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropOp {
    Check,
    Int,
    Bool,
    String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PersistentOp {
    PListNew,
    PListCons,
    PListHead,
    PListTail,
    PListEmpty,
    PListLen,
    PListToVec,
    PVecNew,
    PVecPush,
    PVecPop,
    PVecGet,
    PVecSet,
    PVecLen,
    PVecEmpty,
    PVecToVec,
    PMapNew,
    PMapInsert,
    PMapRemove,
    PMapGet,
    PMapContains,
    PMapLen,
    PMapKeys,
    PMapEntries,
    PSetNew,
    PSetInsert,
    PSetRemove,
    PSetContains,
    PSetLen,
    PSetToVec,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumericTowerOp {
    BigIntFromInt,
    ParseBigInt,
    BigAdd,
    BigSub,
    BigMul,
    BigDiv,
    BigRem,
    BigNeg,
    BigAbs,
    BigPow,
    BigGcd,
    BigToI64,
    BigToString,
    RationalFromInts,
    RationalFromBigInts,
    RatNum,
    RatDen,
    RatAdd,
    RatSub,
    RatMul,
    RatDiv,
    RatNeg,
    RatAbs,
    RatToF64,
    RatToString,
    ComplexNew,
    CxRe,
    CxIm,
    CxAdd,
    CxSub,
    CxMul,
    CxDiv,
    CxNeg,
    CxConj,
    CxAbs,
    CxNorm,
    CxToString,
}

/// How a stream mutation form accesses its handle, for the shared
/// place-discipline checking of read-line!/write-string! and friends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamOp {
    /// `(read-line! reader)` — `(Result (Maybe string) string)`; Some line
    /// without the newline, None at end of input.
    ReadLine,
    /// `(read-rest! reader)` — `(Result string string)`; everything
    /// remaining, the streaming counterpart of read-file's slurp.
    ReadRest,
    /// `(write-string! writer s)` — `(Result unit string)`.
    WriteString,
    /// `(write-line! writer s)` — `(Result unit string)`; the string plus
    /// exactly one newline, like println's discipline.
    WriteLine,
    /// `(flush! writer)` — `(Result unit string)`; the error-checked flush,
    /// since dropping only flushes best-effort.
    Flush,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combinator {
    MapOk,
    MapError,
    MapSome,
    AndThen,
    OrElse,
    UnwrapOr,
    UnwrapOrElse,
    Ok,
    OkOr,
}

/// How a hash map lookup accesses the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapGetMode {
    /// `(map-get map key)` — copy the value out; copyable value types only.
    Copy,
    /// `(map-get-ref map key)` — shared borrow inside the `Maybe`.
    Ref,
    /// `(map-get-mut map key)` — mutable borrow inside the `Maybe`.
    Mut,
}

#[derive(Clone, Debug)]
pub enum TypedExprKind {
    Integer(String),
    Float(String),
    Bool(bool),
    /// A character literal.
    Char(char),
    String(String),
    Pass,
    Variable(String),
    Const(String),
    /// Built-in demand-emitted numeric tower operations (`bigint`, `rational`, `complex`).
    NumericTower {
        op: NumericTowerOp,
        args: Vec<TypedExpr>,
    },
    /// `(yield expr)` inside a `(defgen ...)` generator body.
    Yield(Box<TypedExpr>),
    /// `(gen-next! gen)` advancing a generator/iterator by one item.
    GenNext(Box<TypedExpr>),
    /// `(await future)` inside an `async fn` (`defasync` or `async` extern):
    /// polls the future to completion.
    Await(Box<TypedExpr>),
    /// `(spawn-local future)` on the Bindgen browser ABI: schedules the
    /// future on the JS event loop via `wasm_bindgen_futures::spawn_local`.
    SpawnLocal(Box<TypedExpr>),
    /// `(block-on future)` on native targets: parks the current thread until
    /// the future completes.
    BlockOn(Box<TypedExpr>),
    AsyncSelect {
        first: Box<TypedExpr>,
        second: Box<TypedExpr>,
    },
    AsyncTimeout {
        future: Box<TypedExpr>,
        timeout_ms: Box<TypedExpr>,
    },
    /// Structured condition/restart protocol layered over `Result`.
    WithRestarts {
        max_retries: Box<TypedExpr>,
        action: Box<TypedExpr>,
        handler: Box<TypedExpr>,
    },
    OrRecover {
        result: Box<TypedExpr>,
        handler: Box<TypedExpr>,
    },
    CondErr {
        kind: Box<TypedExpr>,
        message: Box<TypedExpr>,
    },
    /// Deterministic SplitMix64 property-based test helpers.
    Prop {
        op: PropOp,
        args: Vec<TypedExpr>,
    },
    /// Persistent immutable collection operations (`plist`, `pmap`, `pset`).
    Persistent {
        op: PersistentOp,
        args: Vec<TypedExpr>,
    },
    /// Value-level `(quote ...)` or `(quasiquote ...)` building a `sexpr`.
    SExprQuote(SExprTemplate),
    /// Constructors and accessors on runtime `sexpr` values.
    SExprOp {
        op: SExprOp,
        args: Vec<TypedExpr>,
    },
    /// `(dynamic-wind before thunk after)` — Scheme-style scoped guard using
    /// a zero-allocation stack RAII `Drop` helper.
    DynamicWind {
        before: Box<TypedExpr>,
        thunk: Box<TypedExpr>,
        after: Box<TypedExpr>,
    },
    /// `(unwind-protect body cleanup ...)` — runs `cleanup` unconditionally
    /// on normal return, `return`, `try`, `break`, `continue`, or panic unwind.
    UnwindProtect {
        body: Box<TypedExpr>,
        cleanup: Box<TypedExpr>,
    },
    /// A top-level `defn` (or `defextern`) referenced in value position.
    FnValue {
        function: String,
        type_args: Vec<Type>,
    },
    Do(Vec<TypedExpr>),
    Let {
        bindings: Vec<TypedBinding>,
        body: Box<TypedExpr>,
    },
    Letrec {
        letrec_id: usize,
        bindings: Vec<TypedLetrecBinding>,
        body: Box<TypedExpr>,
    },
    LetrecCall {
        letrec_id: usize,
        binding_index: usize,
        name: String,
        name_span: Span,
        args: Vec<TypedExpr>,
    },
    Assign {
        target: Box<TypedExpr>,
        value: Box<TypedExpr>,
    },
    If {
        condition: Box<TypedExpr>,
        then_branch: Box<TypedExpr>,
        else_branch: Box<TypedExpr>,
    },
    While {
        condition: Box<TypedExpr>,
        body: Box<TypedExpr>,
    },
    For {
        binding: String,
        binding_var_id: usize,
        mutable: bool,
        binding_type: Type,
        binding_span: Span,
        iterable: Box<TypedExpr>,
        body: Box<TypedExpr>,
    },
    Break,
    Continue,
    Return(Option<Box<TypedExpr>>),
    /// Builtin error propagation: unwraps Ok/Some or returns Err/None
    /// rebuilt at the enclosing function's own Result/Maybe instantiation.
    Try {
        operand: Box<TypedExpr>,
        is_maybe: bool,
        map_err: Option<Box<TypedExpr>>,
    },
    /// A Result/Maybe transformation combinator: the checker decomposes the
    /// operand types structurally and emission is a Rust match, so rustc
    /// performs every inference the deliberately-local frontend cannot.
    ResultCombinator {
        combinator: Combinator,
        is_maybe: bool,
        result: Box<TypedExpr>,
        operand: Option<Box<TypedExpr>>,
    },
    Call {
        function: String,
        name_span: Span,
        args: Vec<TypedExpr>,
        /// Canonical key of the trait when this call dispatches through one;
        /// emission writes `Trait::method(...)` instead of a bare path.
        through_trait: Option<String>,
    },
    Binary {
        op: BinaryOp,
        left: Box<TypedExpr>,
        right: Box<TypedExpr>,
    },
    UnaryMinus(Box<TypedExpr>),
    Not(Box<TypedExpr>),
    Vector {
        element_type: Type,
        elements: Vec<TypedExpr>,
    },
    Index {
        vector: Box<TypedExpr>,
        index: Box<TypedExpr>,
    },
    IndexRef {
        vector: Box<TypedExpr>,
        index: Box<TypedExpr>,
    },
    IndexMut {
        vector: Box<TypedExpr>,
        index: Box<TypedExpr>,
    },
    CollOp {
        op: CollOp,
        elem_type: Option<Type>,
        args: Vec<TypedExpr>,
    },
    Len(Box<TypedExpr>),
    Push {
        vector: Box<TypedExpr>,
        value: Box<TypedExpr>,
    },
    /// Remove and return the last element of a vector place; panics on
    /// empty, mirroring `at` out-of-bounds semantics.
    Pop {
        vector: Box<TypedExpr>,
    },
    /// A streaming I/O mutation on a reader or writer handle place. The
    /// handle is a place in the `push!` discipline — mutating the stream
    /// position or buffer is operand mutation, hence the bangs.
    Stream {
        op: StreamOp,
        handle: Box<TypedExpr>,
        /// The string operand of write-string!/write-line!, absent for the
        /// reader forms and flush!.
        operand: Option<Box<TypedExpr>>,
    },
    /// A standard-library operation with no user-level equivalent: string
    /// manipulation or file/process I/O. These operations cannot be
    /// user-defined functions because they are polymorphic over str,
    /// string, and references of either; checking validates arity and
    /// operand types per operation.
    Builtin {
        op: BuiltinOp,
        args: Vec<TypedExpr>,
    },
    /// A half-open integer range `[lo, hi)` — the numeric iteration value.
    /// Emission is the Rust range expression directly; `for` loops consume
    /// it because Rust ranges are iterators.
    Range {
        lo: Box<TypedExpr>,
        hi: Box<TypedExpr>,
    },
    /// Exchange two elements of a vector place in place. This is the only
    /// way to reorder non-copy elements — reading them out is refused
    /// because they cannot move out of the vector — and it mirrors
    /// Vec::swap exactly, including the index-coercion boundary.
    Swap {
        vector: Box<TypedExpr>,
        first: Box<TypedExpr>,
        second: Box<TypedExpr>,
    },
    /// `(cmp a b)` — three-way comparison of `Ord`-capable scalar operands,
    /// yielding the prelude `Ordering` enum. Operands inspect and never
    /// consume, mirroring the comparison operators; floats are rejected
    /// because they implement only `PartialOrd`, so NaN handling is never
    /// silently decided by the language.
    Cmp {
        left: Box<TypedExpr>,
        right: Box<TypedExpr>,
    },
    /// `(sort! vector-place)` — ascending in-place sort of `Ord`-capable
    /// elements, mirroring `Vec::sort` exactly: stable, O(n log n).
    Sort {
        vector: Box<TypedExpr>,
    },
    /// `(sort-by! vector-place comparator)` — stable in-place sort by a
    /// user comparator `(fn ((a (ref T)) (b (ref T))) Ordering)`. Emission
    /// wraps the comparator in a closure converting the prelude `Ordering`
    /// into `std::cmp::Ordering` — exactly one comparator call per
    /// comparison, so the cost model is honest.
    SortBy {
        vector: Box<TypedExpr>,
        comparator: Box<TypedExpr>,
    },
    /// Widen an integer expression to usize at an index boundary. Vector
    /// indexing is usize in Rust while the language's numeric default is
    /// i64; the conversion is mechanical, so indices of any integer type
    /// are accepted and coerced here rather than requiring ceremony.
    IndexCoerce {
        expr: Box<TypedExpr>,
    },
    /// Allocate an owned string from a borrowed one at type-driven
    /// boundaries: str joins into string positions with `.to_string()`.
    StringCoerce {
        expr: Box<TypedExpr>,
    },
    /// Borrow a string slice from a reference chain ending at String, or
    /// peel surface references around an existing str. This is the free
    /// reverse-direction boundary counterpart to StringCoerce; the owned
    /// value itself must already have been borrowed explicitly with ref.
    StrBorrowCoerce {
        expr: Box<TypedExpr>,
    },
    Make {
        struct_name: String,
        type_args: Vec<Type>,
        fields: Vec<(String, TypedExpr)>,
        base: Option<Box<TypedExpr>>,
    },
    TupleLiteral(Vec<TypedExpr>),
    TupleGet {
        tuple: Box<TypedExpr>,
        index: usize,
    },
    MakeEnum {
        enum_name: String,
        type_args: Vec<Type>,
        variant: String,
        named_fields: Vec<String>,
        args: Vec<TypedExpr>,
    },
    Match {
        scrutinee: Box<TypedExpr>,
        arms: Vec<TypedMatchArm>,
    },
    Field {
        base: Box<TypedExpr>,
        field: String,
    },
    Ref {
        mutable: bool,
        base: Box<TypedExpr>,
    },
    Deref(Box<TypedExpr>),
    Cast {
        base: Box<TypedExpr>,
        target: Type,
    },
    Clone(Box<TypedExpr>),
    /// Shared-ownership construction `(rc value)` — std::rc::Rc::new.
    RcNew(Box<TypedExpr>),
    RcMutNew(Box<TypedExpr>),
    RcMutSet {
        cell: Box<TypedExpr>,
        value: Box<TypedExpr>,
    },
    RcMutWith {
        cell: Box<TypedExpr>,
        callback: Box<TypedExpr>,
        mutable: bool,
    },
    /// `(arc value)` — move into thread-safe immutable shared ownership
    /// (`std::sync::Arc`).
    ArcNew(Box<TypedExpr>),
    /// `(arc-mut value)` — move into thread-safe interior-mutable shared
    /// ownership (`Arc<Mutex>`).
    ArcMutNew(Box<TypedExpr>),
    /// `(arc-set! cell value)` — replace the cell contents; the value
    /// evaluates before the lock is taken so self-referential replacement
    /// cannot deadlock.
    ArcMutSet {
        cell: Box<TypedExpr>,
        value: Box<TypedExpr>,
    },
    /// `(with-lock cell callback)` — scoped exclusive access through the
    /// mutex. Mutexes have no read/write split: access is always exclusive,
    /// so there is no shared counterpart. Reentrant locking on one thread
    /// deadlocks — unlike RefCell, which panics.
    ArcMutWith {
        cell: Box<TypedExpr>,
        callback: Box<TypedExpr>,
    },
    /// `(thread-spawn closure)` — spawn a thread running a zero-parameter closure,
    /// yielding its join handle. Send and 'static correctness stay with
    /// rustc, whose errors name the offending capture.
    ThreadSpawn(Box<TypedExpr>),
    ThreadScope(Vec<TypedExpr>),
    /// `(thread-join handle)` — consume the handle and block for the thread's
    /// result: `(Result T string)`, where the Err carries the panic payload
    /// text when the thread panicked.
    ThreadJoin(Box<TypedExpr>),
    ThreadFinished(Box<TypedExpr>),
    /// Empty hash map construction `(hashmap K V)` — the type arguments are
    /// part of the form, so no inference is needed.
    HashMapNew,
    /// Empty hash set construction `(hashset T)`.
    HashSetNew,
    /// `(map-insert! place key value)` — moves both key and value into the
    /// map, mirroring `HashMap::insert`.
    MapInsert {
        map: Box<TypedExpr>,
        key: Box<TypedExpr>,
        value: Box<TypedExpr>,
    },
    /// Key lookup. `Copy` mode (`map-get`) copies the value out and requires
    /// a copyable value type; `Ref`/`Mut` modes (`map-get-ref`/`map-get-mut`)
    /// borrow inside the returned `Maybe` without moving anything.
    MapGet {
        map: Box<TypedExpr>,
        key: Box<TypedExpr>,
        mode: MapGetMode,
    },
    /// `(map-remove! place key)` — removes and returns the owned value as a
    /// `Maybe`, mirroring `HashMap::remove`.
    MapRemove {
        map: Box<TypedExpr>,
        key: Box<TypedExpr>,
    },
    /// `(map-contains? map key)` / `(set-contains? set element)` — borrowed
    /// membership test, never consuming the key.
    MapContains {
        map: Box<TypedExpr>,
        key: Box<TypedExpr>,
    },
    /// `(set-insert! place element)` — moves the element into the set.
    SetInsert {
        set: Box<TypedExpr>,
        element: Box<TypedExpr>,
    },
    /// `(set-remove! place element)` — borrowed removal test, mirroring
    /// `HashSet::remove`'s bool.
    SetRemove {
        set: Box<TypedExpr>,
        element: Box<TypedExpr>,
    },
    ToString(Box<TypedExpr>),
    Format {
        template: String,
        args: Vec<TypedExpr>,
    },
    Print {
        newline: bool,
        /// stderr for eprint/eprintln; stdout otherwise.
        stderr: bool,
        expr: Box<TypedExpr>,
    },
    Assert(Box<TypedExpr>),
    Panic(Box<TypedExpr>),
    Sqrt(Box<TypedExpr>),
    /// Scalar math builtins and constants (`sin`, `cos`, `atan2`, `clamp`, `lerp`, `pi`, `tau`, ...).
    Math {
        op: MathOp,
        args: Vec<TypedExpr>,
    },
    /// Compile-time embedded UTF-8 file (`include-str "path"`) storing its canonical path.
    IncludeStr(String),
    /// Compile-time embedded raw bytes (`include-bytes "path"`) storing its canonical path.
    IncludeBytes(String),
    /// Fixed-size stack array literal `(array T e0 e1 ...)` -> `[e0, e1, ...]`.
    ArrayLiteral {
        element_type: Type,
        elements: Vec<TypedExpr>,
    },
    /// Fixed-size array repeat `(array-repeat T val N)` -> `[val; N]`.
    ArrayRepeat {
        element_type: Type,
        value: Box<TypedExpr>,
        len: usize,
    },
    /// `(array-len arr)` -> compile-time `Nusize`.
    ArrayLen(Box<TypedExpr>),
    /// `(array-get arr idx)` -> `arr[idx]`.
    ArrayGet {
        array: Box<TypedExpr>,
        index: Box<TypedExpr>,
    },
    /// `(array-set! place idx val)` -> `place[idx] = val;`.
    ArraySet {
        array: Box<TypedExpr>,
        index: Box<TypedExpr>,
        value: Box<TypedExpr>,
    },
    /// `(array-to-vec arr)` -> `arr.to_vec()`.
    ArrayToVec(Box<TypedExpr>),
    /// `(size-of T)` -> `std::mem::size_of::<T>()`.
    SizeOf(Type),
    /// `(align-of T)` -> `std::mem::align_of::<T>()`.
    AlignOf(Type),
    /// `(to-le-bytes x)` -> `x.to_le_bytes().to_vec()`.
    ToLeBytes(Box<TypedExpr>),
    /// A closure literal. Parameters are always annotated; the return type
    /// is inferred from the body. `move_capture` selects Rust's move capture
    /// mode, needed when the closure outlives its creation scope.
    Closure {
        move_capture: bool,
        params: Vec<CheckedParam>,
        body: Box<TypedExpr>,
    },
    /// A call through a closure-typed expression rather than a named
    /// function: a variable, a field access, or any other expression.
    ClosureCall {
        callee: Box<TypedExpr>,
        args: Vec<TypedExpr>,
    },
    /// A Box::new coercion moving an unboxed closure value into storage
    /// representation. Inserted by the checker where function-typed values
    /// flow into boxed positions.
    BoxClosure(Box<TypedExpr>),
}

impl TypedExpr {
    pub fn error(span: Span) -> Self {
        Self {
            kind: TypedExprKind::Pass,
            ty: Type::Error,
            span,
        }
    }
}
