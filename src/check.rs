use crate::ast::{Expr, ExprKind};
use crate::diagnostic::{Diagnostic, Severity};
use crate::source::Span;
use crate::target::BrowserAbi;
use crate::typed::{
    BinaryOp, CaptureMode, CheckedEnum, CheckedField, CheckedFunction, CheckedImpl, CheckedParam,
    CheckedProgram, CheckedStruct, CheckedTrait, CheckedTraitMethod, CheckedTypeParam,
    CheckedVariant, CheckedVariantField, ExportKind, ExternKind, ExternSpec, LetrecCapture,
    LiteralPatternValue, MemberReference, MemberReferenceKind, TypedBinding, TypedExpr,
    TypedExprKind, TypedLetrecBinding, TypedMatchArm, TypedPattern, TypedPatternBinding,
};
use crate::types::{
    Type, TypeNameRef, is_type_name, is_value_ident, lifetime_names as collect_lifetime_names,
    parse_type_with_refs, qualify_type_params, substitute_type,
    type_param_names as collect_type_param_names, unify,
};
use std::collections::{HashMap, HashSet};

pub struct CheckOutput {
    pub program: CheckedProgram,
    pub diagnostics: Vec<Diagnostic>,
}

/// Target-aware checker inputs. `Default` is the native single-file behavior
/// every existing caller relies on.
#[derive(Clone, Copy, Debug, Default)]
pub struct CheckOptions {
    /// Browser ABI the program is compiled for; `Native` everywhere except
    /// browser wasm targets.
    pub browser_abi: BrowserAbi,
    /// Whether the merged `[crates]` graph provides `wasm-bindgen-futures`,
    /// required for `(spawn-local ...)` on the Bindgen ABI.
    pub wasm_bindgen_futures: bool,
}

pub fn check_program(expressions: &[Expr]) -> CheckOutput {
    check_program_with_options(expressions, CheckOptions::default())
}

pub fn check_program_with_options(expressions: &[Expr], options: CheckOptions) -> CheckOutput {
    Checker::new(options).check_program(expressions)
}

/// One module's expanded forms as checker input. The crate root must be at
/// index 0; its definitions keep bare keys while every other module's
/// definitions are keyed `module/name`.
pub struct ModuleInput<'a> {
    pub name: String,
    pub path: String,
    pub imports: Vec<String>,
    pub expressions: &'a [Expr],
}

pub fn check_modules(modules: &[ModuleInput<'_>]) -> CheckOutput {
    check_modules_with_options(modules, CheckOptions::default())
}

pub fn check_modules_with_options(
    modules: &[ModuleInput<'_>],
    options: CheckOptions,
) -> CheckOutput {
    Checker::new(options).check_modules(modules)
}

/// Builtin traits Lust understands as bounds. Each gates concrete operations
/// in the language; rustc remains the authority on instantiation validity.
const KNOWN_TRAITS: &[&str] = &[
    "Clone",
    "Copy",
    "PartialEq",
    "Eq",
    "PartialOrd",
    "Ord",
    "Display",
    "Debug",
    "Hash",
];

fn is_known_trait(name: &str) -> bool {
    KNOWN_TRAITS.contains(&name)
}

/// Rust supertrait relationships among the known traits: the key implies
/// the values. Satisfaction is the transitive closure.
fn supertraits(name: &str) -> &'static [&'static str] {
    match name {
        "Copy" => &["Clone"],
        "Eq" => &["PartialEq"],
        "Ord" => &["PartialOrd", "Eq"],
        // Hash implies Eq in Lust's derivation world: every type that can
        // derive Hash also derives Eq, because the blockers (floats,
        // hashmaps, hashsets, RefCell interiors) block Eq too or are
        // stricter — never the reverse.
        "Hash" => &["Eq"],
        _ => &[],
    }
}

/// Whether a bounds list satisfies a capability, directly or through
/// supertraits: `Ord` satisfies `PartialOrd` and `PartialEq` requirements,
/// `Copy` satisfies `Clone`, and so on.
fn bounds_satisfy(bounds: &[String], capability: &str) -> bool {
    bounds.iter().any(|bound| {
        bound == capability || {
            let mut worklist = vec![bound.as_str()];
            let mut visited = HashSet::new();
            let mut found = false;
            while let Some(current) = worklist.pop() {
                if current == capability {
                    found = true;
                    break;
                }
                if visited.insert(current) {
                    worklist.extend(supertraits(current));
                }
            }
            found
        }
    })
}

/// Types the compiler injects before user code: one canonical definition
/// visible bare in every module, so fallible builtins have a shared type to
/// return and values cross module boundaries without conversion.
pub const PRELUDE_TYPE_NAMES: &[&str] = &[
    "Result",
    "ProcessOutput",
    "Pair",
    "Maybe",
    "Ordering",
    "Condition",
    "Restart",
];

/// The shared prelude `(Result ok err)` type as instantiated by fallible
/// builtins. Bare-keyed: one canonical identity in every module.
fn result_type(ok: Type, err: Type) -> Type {
    Type::Generic {
        name: "Result".to_owned(),
        args: vec![ok, err],
    }
}

/// Bare in the root module (so single-file programs are unchanged),
/// module-qualified elsewhere.
pub(crate) fn canonical_key(root: &str, module: &str, name: &str) -> String {
    if module == root {
        name.to_owned()
    } else {
        format!("{}/{}", module, name)
    }
}

/// Predicate shared by `defn`-family signatures for recognizing the optional
/// `(T ...)` type-parameter list that follows the function name: bare
/// UpperCamelCase/lifetime symbols or bounded `(T Trait...)` entries.
fn is_type_param_entry(entry: &Expr) -> bool {
    entry
        .as_symbol()
        .is_some_and(|s| is_type_name(s) || crate::types::is_lifetime_token(s))
        || entry.as_list().is_some_and(|entry_items| {
            !entry_items.is_empty() && entry_items[0].as_symbol().is_some_and(is_type_name)
        })
}

fn is_rust_ident(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && segment
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A `::`-separated Rust path for `defextern`/`defopaque`: plain
/// `ident(::ident)*` segments, `::<...>` generic arguments, and one leading
/// `<Type as Trait>` qualified form. Anything that could inject arbitrary
/// Rust syntax (parens, braces, quotes, semicolons, operators) is rejected.
fn valid_rust_path(path: &str) -> bool {
    if path.is_empty() || path.len() > 512 {
        return false;
    }
    if path.chars().any(|c| {
        matches!(
            c,
            '(' | ')'
                | '{'
                | '}'
                | '"'
                | '\''
                | ';'
                | '='
                | '!'
                | '?'
                | '@'
                | '#'
                | '$'
                | '%'
                | '^'
                | '*'
                | '/'
                | '\\'
                | '|'
                | '~'
                | '`'
        )
    }) {
        return false;
    }
    // Split on `::` only outside angle brackets so `<a::B as c::D>::m` stays
    // one qualified segment.
    let mut segments = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    let mut chars = path.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        match c {
            '<' => depth += 1,
            '>' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            ':' if depth == 0 => {
                if chars.peek().is_some_and(|(_, next)| *next == ':') {
                    chars.next();
                    segments.push(&path[start..index]);
                    start = index + 2;
                } else {
                    return false;
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return false;
    }
    segments.push(&path[start..]);
    segments.iter().all(|segment| {
        if segment.starts_with('<') {
            // `<...>` qualified segment (self type or turbofish arguments):
            // non-empty interior of path-ish characters only.
            segment.len() > 2
                && segment.ends_with('>')
                && segment[1..segment.len() - 1].chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(
                            c,
                            '_' | ':' | '<' | '>' | ',' | ' ' | '\'' | '&' | '[' | ']'
                        )
                })
        } else {
            is_rust_ident(segment)
        }
    })
}

/// C link names and JS `js_name` identifiers for the foreign ABIs: simple
/// identifiers, no paths or expressions.
fn valid_c_name(name: &str) -> bool {
    is_rust_ident(name)
}

fn valid_js_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

/// The scalar set permitted on foreign ABIs (JS/C imports and exports):
/// concrete non-generic i32/u32/f32/f64 and unit. `Type::Error` passes so
/// cascade diagnostics are not duplicated.
fn ffi_scalar_type(ty: &Type) -> bool {
    matches!(
        ty.strip_lifetimes(),
        Type::I32 | Type::U32 | Type::F32 | Type::F64 | Type::Unit | Type::Error
    )
}

fn is_numeric_export_scalar(ty: &Type) -> bool {
    matches!(
        ty.strip_lifetimes(),
        Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::Isize
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::Usize
            | Type::F32
            | Type::F64
    )
}

fn js_export_type_ok(ty: &Type, is_param: bool) -> bool {
    match ty.strip_lifetimes() {
        Type::Unit | Type::Bool | Type::Char | Type::String | Type::Error => true,
        Type::Str => is_param,
        Type::Vec(inner) => is_numeric_export_scalar(&inner),
        Type::Ref { inner, .. } if is_param => {
            matches!(inner.strip_lifetimes(), Type::Vec(elem) if is_numeric_export_scalar(&elem))
        }
        other => is_numeric_export_scalar(&other),
    }
}

fn c_export_scalar_ok(ty: &Type) -> bool {
    matches!(ty.strip_lifetimes(), Type::Unit | Type::Bool | Type::Error)
        || is_numeric_export_scalar(ty)
}

/// Rewrite user-type references inside a parsed type to canonical qualified
/// form: bare capitalized names refer to the current module's own types,
/// while already-qualified names pass through. Type parameters are
/// unaffected because qualification converts them to `Type::Param` first.
fn canonicalize_type(ty: &Type, root: &str, module: &str) -> Type {
    // Qualified references to the root module canonicalize to its bare keys.
    let canonical_name = |name: &str| -> String {
        match name.rsplit_once('/') {
            Some((qualifier, simple)) if qualifier == root => simple.to_owned(),
            Some(_) => name.to_owned(),
            // Prelude types share one canonical bare key across every module;
            // qualifying them per-module would fragment type identity.
            None if PRELUDE_TYPE_NAMES.contains(&name) => name.to_owned(),
            None if module == root => name.to_owned(),
            None => format!("{}/{}", module, name),
        }
    };
    match ty {
        Type::Struct(name) => Type::Struct(canonical_name(name)),
        Type::DynTrait(name) => Type::DynTrait(canonical_name(name)),
        Type::Vec(inner) => Type::Vec(Box::new(canonicalize_type(inner, root, module))),
        Type::Rc(inner) => Type::Rc(Box::new(canonicalize_type(inner, root, module))),
        Type::RcMut(inner) => Type::RcMut(Box::new(canonicalize_type(inner, root, module))),
        Type::Arc(inner) => Type::Arc(Box::new(canonicalize_type(inner, root, module))),
        Type::ArcMut(inner) => Type::ArcMut(Box::new(canonicalize_type(inner, root, module))),
        Type::Thread(inner) => Type::Thread(Box::new(canonicalize_type(inner, root, module))),
        Type::HashMap(key, value) => Type::HashMap(
            Box::new(canonicalize_type(key, root, module)),
            Box::new(canonicalize_type(value, root, module)),
        ),
        Type::HashSet(inner) => Type::HashSet(Box::new(canonicalize_type(inner, root, module))),
        Type::PList(inner) => Type::PList(Box::new(canonicalize_type(inner, root, module))),
        Type::PVec(inner) => Type::PVec(Box::new(canonicalize_type(inner, root, module))),
        Type::PSet(inner) => Type::PSet(Box::new(canonicalize_type(inner, root, module))),
        Type::Array(inner, len) => {
            Type::Array(Box::new(canonicalize_type(inner, root, module)), *len)
        }
        Type::Tuple(elems) => Type::Tuple(
            elems
                .iter()
                .map(|e| canonicalize_type(e, root, module))
                .collect(),
        ),
        Type::Iter(inner) => Type::Iter(Box::new(canonicalize_type(inner, root, module))),
        Type::Future(inner) => Type::Future(Box::new(canonicalize_type(inner, root, module))),
        Type::PMap(k, v) => Type::PMap(
            Box::new(canonicalize_type(k, root, module)),
            Box::new(canonicalize_type(v, root, module)),
        ),
        Type::Ref { mutable, inner } => Type::Ref {
            mutable: *mutable,
            inner: Box::new(canonicalize_type(inner, root, module)),
        },
        Type::Generic { name, args } => Type::Generic {
            name: canonical_name(name),
            args: args
                .iter()
                .map(|argument| canonicalize_type(argument, root, module))
                .collect(),
        },
        Type::Lifetime { lifetime, inner } => Type::Lifetime {
            lifetime: lifetime.clone(),
            inner: Box::new(canonicalize_type(inner, root, module)),
        },
        Type::LifetimeApp {
            name,
            lifetimes,
            args,
        } => Type::LifetimeApp {
            name: canonical_name(name),
            lifetimes: lifetimes.clone(),
            args: args
                .iter()
                .map(|argument| canonicalize_type(argument, root, module))
                .collect(),
        },
        Type::Assoc {
            base,
            trait_key,
            name,
        } => Type::Assoc {
            base: Box::new(canonicalize_type(base, root, module)),
            trait_key: trait_key.clone(),
            name: name.clone(),
        },
        Type::Fn { params, ret } => Type::Fn {
            params: params
                .iter()
                .map(|param| canonicalize_type(param, root, module))
                .collect(),
            ret: Box::new(canonicalize_type(ret, root, module)),
        },
        _ => ty.clone(),
    }
}

#[derive(Clone)]
struct FunctionSig {
    name: String,
    name_span: Span,
    module: String,
    public: bool,
    lifetimes: Vec<String>,
    type_params: Vec<CheckedTypeParam>,
    params: Vec<CheckedParam>,
    rest_elem_type: Option<Type>,
    return_type: Type,
    body: Vec<Expr>,
    /// `Some` for `(defextern ...)` bindings; `kind` selects Rust path,
    /// method, async-wrapper, JS import, or C import emission.
    extern_spec: Option<ExternSpec>,
    /// `Some` for `(defexport js|c ...)` published through a foreign ABI.
    export_kind: Option<ExportKind>,
    /// True for `(defasync ...)` and `(async ...)` externs: callers see
    /// `(future T)` while the body/wrapper produces `T`.
    async_fn: bool,
    overload_group: Option<(String, usize)>,
    overload_wrapper: bool,
    is_test: bool,
    gen_elem_type: Option<Type>,
    declared_effects: Option<u8>,
    /// Full enclosing `(defn ...)` span (differs from clause `span` on multi-arity clauses).
    defn_span: Span,
    span: Span,
}

impl FunctionSig {
    /// The result type observers see when calling this function:
    /// `(future T)` for `defasync`/`async` externs, `T` otherwise.
    fn call_return_type(&self) -> Type {
        if self.async_fn {
            Type::Future(Box::new(self.return_type.clone()))
        } else {
            self.return_type.clone()
        }
    }
}

#[derive(Clone)]
struct LocalFnInfo {
    letrec_id: usize,
    binding_index: usize,
    params: Vec<CheckedParam>,
    return_type: Type,
}

#[derive(Clone)]
struct VarInfo {
    var_id: usize,
    ty: Type,
    mutable: bool,
    /// Span of the binding name when introduced by a mutable-eligible `let`
    /// or `for` header, so immutable-mutation errors can offer a
    /// behavior-preserving `mut ` insertion fix.
    decl_name_span: Option<Span>,
    /// Whether a function-typed value is already in boxed storage
    /// representation. Determines where Box::new coercions must be inserted;
    /// irrelevant for non-function types.
    fn_boxed: bool,
    /// Tracks which enclosing `defn` parameter this binding aliases when
    /// it holds an unboxed `impl Fn` value. When such a binding flows into
    /// boxed storage, that parameter receives `+ 'static` (and call-graph
    /// propagation forwards the requirement to callers).
    fn_generic_param: Option<usize>,
    /// Populated when this lexical binding names a local `letrec` helper function.
    local_fn: Option<LocalFnInfo>,
    /// True when a trait-impl closure parameter carries an explicit `+ 'static` bound.
    fn_static: bool,
}

#[derive(Clone, Default)]
struct Env {
    scopes: Vec<HashMap<String, VarInfo>>,
}

impl Env {
    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn insert(&mut self, name: String, info: VarInfo) {
        if self.scopes.is_empty() {
            self.push_scope();
        }
        self.scopes
            .last_mut()
            .expect("scope exists")
            .insert(name, info);
    }

    fn lookup(&self, name: &str) -> Option<VarInfo> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    fn snapshot_outer_locals(&self) -> (HashMap<usize, (String, VarInfo)>, HashMap<String, usize>) {
        let mut by_id = HashMap::new();
        let mut by_name = HashMap::new();
        for scope in &self.scopes {
            for (name, info) in scope {
                if info.local_fn.is_some() {
                    by_name.remove(name);
                } else {
                    by_id.insert(info.var_id, (name.clone(), info.clone()));
                    by_name.insert(name.clone(), info.var_id);
                }
            }
        }
        (by_id, by_name)
    }
}

/// An impl form whose signatures validated during registration, awaiting
/// the body pass. Method forms are kept as syntax so bodies check with the
/// module context of the impl.
#[derive(Clone)]
struct PendingImpl {
    trait_key: String,
    trait_args: Vec<Type>,
    type_key: String,
    type_params: Vec<CheckedTypeParam>,
    type_args: Vec<Type>,
    module: String,
    assoc_types: Vec<crate::typed::CheckedImplAssocType>,
    method_exprs: Vec<Expr>,
    span: Span,
}

struct PendingReexport {
    module: String,
    imports: Vec<String>,
    target_module: String,
    target_name: String,
    alias: String,
    span: Span,
}

#[derive(Clone)]
struct PendingTraitDefault {
    trait_key: String,
    method_index: usize,
    module: String,
    body_exprs: Vec<Expr>,
    span: Span,
}

struct PendingConst {
    key: String,
    module: String,
    imports: Vec<String>,
    path: String,
    value_expr: Expr,
}

struct Checker {
    structs: HashMap<String, CheckedStruct>,
    enums: HashMap<String, CheckedEnum>,
    type_aliases: HashMap<String, crate::typed::CheckedTypeAlias>,
    consts: HashMap<String, crate::typed::CheckedConst>,
    pending_consts: Vec<PendingConst>,
    functions: HashMap<String, FunctionSig>,
    multi_arity_fns: HashMap<String, Vec<(usize, String)>>,
    multi_arity_public: HashMap<String, bool>,
    traits: HashMap<String, CheckedTrait>,
    /// Canonical method key (module/method) → (canonical trait key, method index).
    trait_methods: HashMap<String, (String, usize)>,
    /// (canonical trait key, canonical type key) pairs that have an impl.
    /// (canonical trait key, canonical type key, trait args, type args).
    impl_registry: HashSet<(String, String, Vec<Type>, Vec<Type>)>,
    /// (canonical trait key, canonical type key, assoc name) -> concrete type.
    impl_assoc_types: HashMap<(String, String, String), Type>,
    /// Parsed impl forms awaiting body checking, in module order.
    pending_impls: Vec<PendingImpl>,
    inherent_methods: HashMap<(String, String), FunctionSig>,
    /// Default trait method bodies awaiting body checking after registration.
    pending_trait_defaults: Vec<PendingTraitDefault>,
    /// Module re-exports (`(pub use mod/item [alias])`) awaiting resolution.
    pending_reexports: Vec<PendingReexport>,
    /// Resolved canonical re-export aliases (`alias_key -> target_key`).
    reexports: HashMap<String, String>,
    checked_reexports: Vec<crate::typed::CheckedReexport>,
    diagnostics: Vec<Diagnostic>,
    current_return: Option<Type>,
    current_yield_type: Option<Type>,
    current_fn_key: Option<String>,
    in_impl_method: bool,
    stored_fn_params: Vec<bool>,
    /// `(caller_key, caller_param, callee_key, callee_param)` edges for
    /// propagating `+ 'static` requirements across forwarding functions.
    fn_param_edges: Vec<(String, usize, String, usize)>,
    /// Nonzero inside closure bodies, where `return` is unsupported because
    /// the closure return type is inferred from the final expression.
    closure_depth: usize,
    current_lifetimes: Vec<String>,
    current_type_params: Vec<String>,
    /// Bounds of the in-scope type parameters, for capability checking.
    current_type_bounds: HashMap<String, Vec<String>>,
    next_letrec_id: usize,
    next_var_id: usize,
    letrec_captures: HashMap<(usize, usize), Vec<LetrecCapture>>,
    loop_depth: usize,
    type_references: Vec<TypeNameRef>,
    member_references: Vec<MemberReference>,
    lifetime_defs: Vec<crate::typed::LifetimeDef>,
    lifetime_references: Vec<crate::typed::LifetimeRef>,
    embedded_assets: Vec<std::path::PathBuf>,
    root_module: String,
    current_module: String,
    current_imports: Vec<String>,
    current_path: String,
    module_paths: HashMap<String, String>,
    module_imports: HashMap<String, Vec<String>>,
    multi_file: bool,
    /// Effective browser ABI; `Native` for ordinary compilation.
    browser_abi: BrowserAbi,
    /// Whether `[crates]` provides `wasm-bindgen-futures` (spawn-local).
    wasm_bindgen_futures: bool,
    /// True while checking the body of an `async fn` (`defasync` or an
    /// `(async ...)` extern wrapper context); cleared inside closures and
    /// letrec bindings, which are synchronous.
    current_async: bool,
}

impl Checker {
    fn new(options: CheckOptions) -> Self {
        Self {
            structs: HashMap::new(),
            enums: HashMap::new(),
            type_aliases: HashMap::new(),
            consts: HashMap::new(),
            pending_consts: Vec::new(),
            functions: HashMap::new(),
            multi_arity_fns: HashMap::new(),
            multi_arity_public: HashMap::new(),
            traits: HashMap::new(),
            trait_methods: HashMap::new(),
            impl_registry: HashSet::new(),
            impl_assoc_types: HashMap::new(),
            pending_impls: Vec::new(),
            inherent_methods: HashMap::new(),
            pending_trait_defaults: Vec::new(),
            pending_reexports: Vec::new(),
            reexports: HashMap::new(),
            checked_reexports: Vec::new(),
            diagnostics: Vec::new(),
            current_return: None,
            current_yield_type: None,
            current_fn_key: None,
            in_impl_method: false,
            stored_fn_params: Vec::new(),
            fn_param_edges: Vec::new(),
            closure_depth: 0,
            current_lifetimes: Vec::new(),
            current_type_params: Vec::new(),
            current_type_bounds: HashMap::new(),
            next_letrec_id: 0,
            next_var_id: 0,
            letrec_captures: HashMap::new(),
            loop_depth: 0,
            type_references: Vec::new(),
            member_references: Vec::new(),
            lifetime_defs: Vec::new(),
            lifetime_references: Vec::new(),
            embedded_assets: Vec::new(),
            root_module: String::new(),
            current_module: String::new(),
            current_imports: Vec::new(),
            current_path: String::new(),
            module_paths: HashMap::new(),
            module_imports: HashMap::new(),
            multi_file: false,
            browser_abi: options.browser_abi,
            wasm_bindgen_futures: options.wasm_bindgen_futures,
            current_async: false,
        }
    }

    fn alloc_var_id(&mut self) -> usize {
        let id = self.next_var_id;
        self.next_var_id += 1;
        id
    }

    /// Directly declared imports of a module, for deferred validation passes
    /// that run outside any current-module context.
    fn module_imports(&self, module: &str) -> Vec<String> {
        self.module_imports.get(module).cloned().unwrap_or_default()
    }

    /// Attribute a batch of diagnostics to the file of the owning module.
    /// Deferred validators iterate owners across modules, so per-owner
    /// stamping is the exact attribution boundary.
    fn stamp_batch(&self, module: &str, batch: &mut [Diagnostic]) {
        if !self.multi_file {
            return;
        }
        if let Some(path) = self.module_paths.get(module) {
            for diagnostic in batch.iter_mut() {
                if diagnostic.file.is_none() {
                    diagnostic.file = Some(path.clone());
                }
            }
        }
    }

    /// Stamp diagnostics emitted since `start` with the current module path.
    /// The checker processes modules strictly serially, so attribution by
    /// batch boundary is exact. Single-module compilation leaves `file`
    /// unset, preserving byte-compatible single-file output.
    fn stamp_file(&mut self, start: usize, multi_file: bool) {
        if !multi_file {
            return;
        }
        let path = self.current_path.clone();
        for diagnostic in &mut self.diagnostics[start..] {
            if diagnostic.file.is_none() {
                diagnostic.file = Some(path.clone());
            }
        }
    }

    /// Register the prelude types (currently just `Result`) as canonical
    /// bare-key definitions before any user code is registered. Parsing real
    /// source through the ordinary defenum path keeps validation honest;
    /// user redefinitions then collide naturally as duplicates in the root,
    /// while modules are rejected explicitly at their registration sites.
    fn inject_prelude_types(
        &mut self,
        root: &str,
        struct_order: &mut Vec<String>,
        enum_order: &mut Vec<String>,
        value_names: &mut HashSet<String>,
    ) {
        let prelude = r#"
(defenum (Result T E)
  (Ok T)
  (Err E))

(defstruct ProcessOutput
  (status i64)
  (stdout string)
  (stderr string))

(defstruct (Pair A B)
  (first A)
  (second B))

(defenum (Maybe T)
  (None)
  (Some T))

(defenum Ordering
  (Less)
  (Equal)
  (Greater))

(defstruct Condition
  (kind string)
  (message string))

(defenum (Restart T E)
  (Retry)
  (UseValue T)
  (Propagate E))
"#;
        let source = crate::source::SourceFile::new("<prelude>", prelude);
        let parsed = crate::parser::parse_source(&source);
        debug_assert!(
            parsed.diagnostics.is_empty(),
            "prelude types must parse: {:?}",
            parsed.diagnostics
        );
        let saved_module = self.current_module.clone();
        let saved_imports = self.current_imports.clone();
        self.current_module = root.to_owned();
        self.current_imports = Vec::new();
        for expression in &parsed.expressions {
            let before = self.diagnostics.len();
            if expression.head_symbol() == Some("defenum")
                && let Some(enum_def) = self.parse_enum(expression)
            {
                let key = enum_def.name.clone();
                debug_assert_eq!(key, canonical_key(root, root, &key));
                value_names.insert(key.clone());
                self.enums.insert(key.clone(), enum_def);
                enum_order.push(key);
            }
            if expression.head_symbol() == Some("defstruct")
                && let Some(struct_def) = self.parse_struct(expression)
            {
                let key = struct_def.name.clone();
                debug_assert_eq!(key, canonical_key(root, root, &key));
                value_names.insert(key.clone());
                self.structs.insert(key.clone(), struct_def);
                struct_order.push(key);
            }
            debug_assert_eq!(
                before,
                self.diagnostics.len(),
                "prelude types must be valid"
            );
        }
        self.current_module = saved_module;
        self.current_imports = saved_imports;
    }

    fn check_program(self, expressions: &[Expr]) -> CheckOutput {
        self.check_modules(&[ModuleInput {
            name: "main".to_owned(),
            path: String::new(),
            imports: Vec::new(),
            expressions,
        }])
    }

    fn check_modules(mut self, modules: &[ModuleInput<'_>]) -> CheckOutput {
        let multi_file = modules.len() > 1;
        self.multi_file = multi_file;
        self.root_module = modules
            .first()
            .map(|module| module.name.clone())
            .unwrap_or_else(|| "main".to_owned());
        for module in modules {
            self.module_paths
                .insert(module.name.clone(), module.path.clone());
            self.module_imports
                .insert(module.name.clone(), module.imports.clone());
        }
        let root = self.root_module.clone();
        let mut struct_order = Vec::new();
        let mut enum_order = Vec::new();
        let mut alias_order = Vec::new();
        let mut const_order = Vec::new();
        let mut function_order = Vec::new();
        let mut value_names = HashSet::new();

        self.inject_prelude_types(&root, &mut struct_order, &mut enum_order, &mut value_names);

        // Registration pass: signatures of every module are registered before
        // any body is checked, so definition order across modules is free.
        for module in modules {
            let batch = self.diagnostics.len();
            self.current_module = module.name.clone();
            self.current_imports = module.imports.clone();
            self.current_path = module.path.clone();
            self.current_type_params = Vec::new();
            for expression in module.expressions {
                match expression.head_symbol() {
                    Some("mod") | Some("defmacro") | Some("defsyntax") | Some("defproc") => {}
                    Some("pub") => self.parse_pub_use(expression, &module.name, &module.imports),
                    Some("deftrait") => {
                        if let Some((trait_def, defaults)) = self.parse_trait(expression) {
                            let key = canonical_key(&root, &module.name, &trait_def.name);
                            if !value_names.insert(key.clone()) {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2006",
                                    format!("duplicate top-level value/type name '{}'", key),
                                    Some(trait_def.span),
                                ));
                            }
                            if self.traits.insert(key.clone(), trait_def.clone()).is_some() {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2032",
                                    format!("duplicate trait '{}'", key),
                                    Some(trait_def.span),
                                ));
                            } else {
                                for (index, method) in trait_def.methods.iter().enumerate() {
                                    let method_key =
                                        canonical_key(&root, &module.name, &method.name);
                                    if !value_names.insert(method_key.clone()) {
                                        self.diagnostics.push(Diagnostic::error(
                                            "LST2006",
                                            format!(
                                                "duplicate top-level value/type name '{}'",
                                                method_key
                                            ),
                                            Some(method.name_span),
                                        ));
                                    }
                                    self.trait_methods.insert(method_key, (key.clone(), index));
                                }
                                self.pending_trait_defaults.extend(defaults);
                            }
                        }
                    }
                    Some("impl") => {
                        // Validated after registration completes, since impls
                        // reference traits and types in any order.
                    }
                    Some("defstruct") => {
                        if let Some(struct_def) = self.parse_struct(expression) {
                            let key = canonical_key(&root, &module.name, &struct_def.name);
                            if !struct_def.lifetimes.is_empty() {
                                self.record_item_lifetimes(
                                    expression,
                                    &format!("struct/{}", key),
                                    &module.name,
                                    &struct_def.lifetimes,
                                );
                            }
                            if !value_names.insert(key.clone()) {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2006",
                                    format!("duplicate top-level value/type name '{}'", key),
                                    Some(struct_def.span),
                                ));
                            }
                            if self
                                .structs
                                .insert(key.clone(), struct_def.clone())
                                .is_some()
                            {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2004",
                                    format!("duplicate struct '{}'", key),
                                    Some(struct_def.span),
                                ));
                            } else {
                                struct_order.push(key);
                            }
                        }
                    }
                    Some("defenum") => {
                        if let Some(enum_def) = self.parse_enum(expression) {
                            if PRELUDE_TYPE_NAMES.contains(&enum_def.name.as_str()) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "LST2045",
                                        format!(
                                            "'{}' is a prelude type and cannot be redefined",
                                            enum_def.name
                                        ),
                                        Some(enum_def.name_span),
                                    )
                                    .help("use the shared prelude definition; it is visible in every module without import"),
                                );
                                continue;
                            }
                            let key = canonical_key(&root, &module.name, &enum_def.name);
                            if !enum_def.lifetimes.is_empty() {
                                self.record_item_lifetimes(
                                    expression,
                                    &format!("enum/{}", key),
                                    &module.name,
                                    &enum_def.lifetimes,
                                );
                            }
                            if !value_names.insert(key.clone()) {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2006",
                                    format!("duplicate top-level value/type name '{}'", key),
                                    Some(enum_def.span),
                                ));
                            }
                            if self.enums.insert(key.clone(), enum_def.clone()).is_some() {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2015",
                                    format!("duplicate enum '{}'", key),
                                    Some(enum_def.span),
                                ));
                            } else {
                                enum_order.push(key);
                            }
                        }
                    }
                    Some("defn") => {
                        if let Some(clauses) = self.try_parse_multi_arity_defn(expression) {
                            let Some(first) = clauses.first() else {
                                continue;
                            };
                            let (base_name, _) = first
                                .overload_group
                                .clone()
                                .expect("multi-arity overload group");
                            let base_key = canonical_key(&root, &module.name, &base_name);
                            if !value_names.insert(base_key.clone()) {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2006",
                                    format!("duplicate top-level value/type name '{}'", base_key),
                                    Some(expression.span),
                                ));
                            }
                            if self.multi_arity_fns.contains_key(&base_key) {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2005",
                                    format!("duplicate function '{}'", base_key),
                                    Some(expression.span),
                                ));
                                continue;
                            }
                            let mut seen_arities = HashSet::new();
                            let mut overloads = Vec::new();
                            let public = first.public;
                            for clause in clauses {
                                let arity = clause.params.len();
                                if !seen_arities.insert(arity) {
                                    self.diagnostics.push(Diagnostic::error(
                                        "LST2005",
                                        format!(
                                            "duplicate arity {} in multi-arity defn '{}'",
                                            arity, base_name
                                        ),
                                        Some(clause.span),
                                    ));
                                    continue;
                                }
                                let key = canonical_key(&root, &module.name, &clause.name);
                                self.functions.insert(key.clone(), clause);
                                function_order.push(key.clone());
                                overloads.push((arity, key));
                            }
                            overloads.sort_by_key(|(arity, _)| *arity);
                            self.multi_arity_fns.insert(base_key.clone(), overloads);
                            self.multi_arity_public.insert(base_key, public);
                        } else if let Some((function, wrappers)) =
                            self.parse_defn_with_defaults(expression)
                        {
                            let base_name = function.name.clone();
                            let key = canonical_key(&root, &module.name, &base_name);
                            if !function.lifetimes.is_empty() {
                                self.record_item_lifetimes(
                                    expression,
                                    &format!("function/{}", key),
                                    &module.name,
                                    &function.lifetimes,
                                );
                            }
                            if !value_names.insert(key.clone()) {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2006",
                                    format!("duplicate top-level value/type name '{}'", key),
                                    Some(function.span),
                                ));
                            }
                            let has_wrappers = !wrappers.is_empty();
                            let public = function.public;
                            let fixed_count = function.params.len()
                                - usize::from(function.rest_elem_type.is_some());
                            if self
                                .functions
                                .insert(key.clone(), function.clone())
                                .is_some()
                            {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2005",
                                    format!("duplicate function '{}'", key),
                                    Some(function.span),
                                ));
                            } else {
                                function_order.push(key.clone());
                            }
                            if has_wrappers {
                                let mut overloads = Vec::with_capacity(wrappers.len() + 1);
                                for wrapper in wrappers {
                                    let w_arity = wrapper.params.len();
                                    let w_key = canonical_key(&root, &module.name, &wrapper.name);
                                    self.functions.insert(w_key.clone(), wrapper);
                                    function_order.push(w_key.clone());
                                    overloads.push((w_arity, w_key));
                                }
                                overloads.push((fixed_count, key.clone()));
                                overloads.sort_by_key(|(arity, _)| *arity);
                                self.multi_arity_fns.insert(key.clone(), overloads);
                                self.multi_arity_public.insert(key, public);
                            }
                        }
                    }
                    Some("deftest") => {
                        if let Some(test_sig) = self.parse_deftest(expression) {
                            let key = format!(
                                "test/{}",
                                canonical_key(&root, &module.name, &test_sig.name)
                            );
                            if self
                                .functions
                                .insert(key.clone(), test_sig.clone())
                                .is_some()
                            {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2005",
                                    format!("duplicate test '{}'", test_sig.name),
                                    Some(test_sig.name_span),
                                ));
                            } else {
                                function_order.push(key);
                            }
                        }
                    }
                    Some("defgen") => {
                        if let Some(sig) = self.parse_defgen(expression) {
                            let key = canonical_key(&root, &module.name, &sig.name);
                            if !sig.lifetimes.is_empty() {
                                self.record_item_lifetimes(
                                    expression,
                                    &format!("function/{}", key),
                                    &module.name,
                                    &sig.lifetimes,
                                );
                            }
                            if !value_names.insert(key.clone()) {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2005",
                                    format!("duplicate definition '{}'", sig.name),
                                    Some(sig.name_span),
                                ));
                            } else {
                                self.functions.insert(key.clone(), sig);
                                function_order.push(key);
                            }
                        }
                    }
                    Some("deftype") => {
                        if let Some(alias_def) = self.parse_deftype(expression) {
                            if PRELUDE_TYPE_NAMES.contains(&alias_def.name.as_str()) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "LST2045",
                                        format!(
                                            "'{}' is a prelude type and cannot be redefined",
                                            alias_def.name
                                        ),
                                        Some(alias_def.name_span),
                                    )
                                    .help("choose a different alias name"),
                                );
                                continue;
                            }
                            let key = canonical_key(&root, &module.name, &alias_def.name);
                            if !value_names.insert(key.clone()) {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2006",
                                    format!("duplicate top-level value/type name '{}'", key),
                                    Some(alias_def.span),
                                ));
                            } else {
                                self.type_aliases.insert(key.clone(), alias_def);
                                alias_order.push(key);
                            }
                        }
                    }
                    Some("defconst") => {
                        if let Some((const_def, value_expr)) = self.parse_defconst(expression) {
                            let key = canonical_key(&root, &module.name, &const_def.name);
                            if !value_names.insert(key.clone()) {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2006",
                                    format!("duplicate top-level value/type name '{}'", key),
                                    Some(const_def.span),
                                ));
                            } else {
                                self.consts.insert(key.clone(), const_def);
                                self.pending_consts.push(PendingConst {
                                    key: key.clone(),
                                    module: module.name.clone(),
                                    imports: module.imports.clone(),
                                    path: module.path.clone(),
                                    value_expr,
                                });
                                const_order.push(key);
                            }
                        }
                    }
                    Some("defopaque") => {
                        if let Some(struct_def) = self.parse_opaque(expression) {
                            let key = canonical_key(&root, &module.name, &struct_def.name);
                            if !value_names.insert(key.clone()) {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2006",
                                    format!("duplicate top-level value/type name '{}'", key),
                                    Some(struct_def.span),
                                ));
                            }
                            if self
                                .structs
                                .insert(key.clone(), struct_def.clone())
                                .is_some()
                            {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2004",
                                    format!("duplicate struct '{}'", key),
                                    Some(struct_def.span),
                                ));
                            } else {
                                struct_order.push(key);
                            }
                        }
                    }
                    Some("defextern") | Some("defasync") | Some("defexport") => {
                        let parsed = match expression.head_symbol() {
                            Some("defextern") => self.parse_extern_signature(expression),
                            Some("defasync") => self.parse_defasync(expression),
                            _ => self.parse_defexport(expression),
                        };
                        if let Some(function) = parsed {
                            let key = canonical_key(&root, &module.name, &function.name);
                            if !function.lifetimes.is_empty() {
                                self.record_item_lifetimes(
                                    expression,
                                    &format!("function/{}", key),
                                    &module.name,
                                    &function.lifetimes,
                                );
                            }
                            if !value_names.insert(key.clone()) {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2006",
                                    format!("duplicate top-level value/type name '{}'", key),
                                    Some(function.span),
                                ));
                            }
                            if self
                                .functions
                                .insert(key.clone(), function.clone())
                                .is_some()
                            {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2005",
                                    format!("duplicate function '{}'", key),
                                    Some(function.span),
                                ));
                            } else {
                                function_order.push(key);
                            }
                        }
                    }
                    Some(other) => {
                        let help = if other == "define" {
                            "use defn for top-level functions; define is only valid inside block sequences (defn, fn, let, let*, letrec, do, while, for, match, case)"
                        } else {
                            "defmacro forms are consumed during expansion; every runtime top-level form must define a type or function"
                        };
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2001",
                                format!("invalid top-level form '{}'", other),
                                Some(expression.span),
                            )
                            .expected("defstruct, defenum, defn, or mod after macro expansion")
                            .actual(other)
                            .help(help),
                        );
                    }
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2001",
                                "invalid top-level expression",
                                Some(expression.span),
                            )
                            .expected("(defstruct ...), (defenum ...), or (defn ...)"),
                        );
                    }
                }
            }
            self.stamp_file(batch, multi_file);
        }

        // Resolve cross-module `(pub use mod/item [alias])` re-exports before
        // layout checks and body checking so order never matters.
        self.resolve_reexports();
        self.resolve_type_aliases();
        self.validate_trait_supertraits();
        // Impl validation pass: traits and types are fully registered now,
        // so impls validate in any definition order.
        self.validate_layout_attrs();
        self.validate_defexport_signatures();
        for module in modules {
            let batch = self.diagnostics.len();
            self.current_module = module.name.clone();
            self.current_imports = module.imports.clone();
            self.current_path = module.path.clone();
            for expression in module.expressions {
                if expression.head_symbol() == Some("impl") {
                    self.validate_impl_form(expression);
                }
            }
            self.stamp_file(batch, multi_file);
        }

        self.validate_bound_names();
        self.resolve_signature_assoc_types();
        self.validate_type_parameter_shadowing();
        self.validate_struct_references();
        self.validate_sized_type_cycles();

        let mut checked_structs = Vec::new();
        for key in struct_order {
            if let Some(struct_def) = self.structs.get(&key) {
                checked_structs.push(struct_def.clone());
            }
        }

        let mut checked_enums = Vec::new();
        for key in enum_order {
            if let Some(enum_def) = self.enums.get(&key) {
                checked_enums.push(enum_def.clone());
            }
        }

        let mut checked_aliases = Vec::new();
        for key in alias_order {
            if let Some(alias_def) = self.type_aliases.get(&key) {
                checked_aliases.push(alias_def.clone());
            }
        }

        let pending_consts = std::mem::take(&mut self.pending_consts);
        for pending in pending_consts {
            let batch = self.diagnostics.len();
            self.current_module = pending.module;
            self.current_imports = pending.imports;
            self.current_path = pending.path;
            self.current_type_params.clear();
            self.current_type_bounds.clear();
            self.current_lifetimes.clear();
            self.current_return = None;
            self.current_yield_type = None;
            self.current_async = false;
            self.closure_depth = 0;
            self.loop_depth = 0;
            if let Some(expected_ty) = self.consts.get(&pending.key).map(|c| c.ty.clone()) {
                let mut empty_env = Env::default();
                let mut value =
                    self.check_expr(&pending.value_expr, &mut empty_env, Some(&expected_ty));
                unify_or_report(
                    &mut self.diagnostics,
                    &value.ty,
                    &expected_ty,
                    pending.value_expr.span,
                    "defconst initializer",
                );
                force_type(&mut value, &expected_ty);
                default_inference(&mut value);
                if let Some(entry) = self.consts.get_mut(&pending.key) {
                    entry.value = value;
                }
            }
            self.stamp_file(batch, multi_file);
        }
        let mut checked_consts = Vec::new();
        for key in const_order {
            if let Some(const_def) = self.consts.get(&key) {
                checked_consts.push(const_def.clone());
            }
        }

        // Body pass: per module so unqualified resolution and file
        // attribution are exact.
        let mut checked_functions = Vec::new();
        let mut checked_impls = Vec::new();
        for module in modules {
            self.current_module = module.name.clone();
            self.current_imports = module.imports.clone();
            self.current_path = module.path.clone();
            for key in &function_order {
                let owned_by_module = self
                    .functions
                    .get(key)
                    .is_some_and(|signature| signature.module == module.name);
                if !owned_by_module {
                    continue;
                }
                let batch = self.diagnostics.len();
                if let Some(signature) = self.functions.get(key).cloned()
                    && let Some(function) = self.check_function(&signature)
                {
                    checked_functions.push(function);
                }
                self.stamp_file(batch, multi_file);
            }
            let pending_defaults: Vec<usize> = self
                .pending_trait_defaults
                .iter()
                .enumerate()
                .filter(|(_, pending)| pending.module == module.name)
                .map(|(index, _)| index)
                .collect();
            for index in pending_defaults {
                let batch = self.diagnostics.len();
                self.check_trait_default_body(index);
                self.stamp_file(batch, multi_file);
            }
            let pending: Vec<usize> = self
                .pending_impls
                .iter()
                .enumerate()
                .filter(|(_, pending)| pending.module == module.name)
                .map(|(index, _)| index)
                .collect();
            for index in pending {
                let batch = self.diagnostics.len();
                if let Some(checked_impl) = self.check_impl_bodies(index) {
                    checked_impls.push(checked_impl);
                }
                self.stamp_file(batch, multi_file);
            }
        }

        self.propagate_static_fn_params(&root, &mut checked_functions);

        // Sort traits deterministically so emitted Rust and SHA-256 build
        // caches are reproducible across runs regardless of HashMap seeding.
        let mut sorted_traits: Vec<CheckedTrait> = self.traits.values().cloned().collect();
        sorted_traits.sort_by(|a, b| {
            (&a.module, a.span.start, &a.name).cmp(&(&b.module, b.span.start, &b.name))
        });

        let mut embedded_assets = std::mem::take(&mut self.embedded_assets);
        embedded_assets.sort();
        embedded_assets.dedup();
        let expansion_indices = modules
            .iter()
            .map(|module| {
                (
                    module.path.clone(),
                    crate::pipeline::expansion_context_index(module.expressions),
                )
            })
            .collect();
        let program = CheckedProgram {
            root_module: root.clone(),
            modules: modules
                .iter()
                .map(|module| crate::typed::ModuleInfo {
                    name: module.name.clone(),
                    path: module.path.clone(),
                })
                .collect(),
            type_references: std::mem::take(&mut self.type_references),
            member_references: std::mem::take(&mut self.member_references),
            lifetime_defs: std::mem::take(&mut self.lifetime_defs),
            lifetime_references: std::mem::take(&mut self.lifetime_references),
            embedded_assets,
            browser_abi: self.browser_abi,
            expansion_indices,
            structs: checked_structs,
            enums: checked_enums,
            type_aliases: checked_aliases,
            consts: checked_consts,
            functions: checked_functions,
            traits: sorted_traits,
            impls: checked_impls,
            reexports: std::mem::take(&mut self.checked_reexports),
            macro_defs: Vec::new(),
            macro_references: Vec::new(),
        };
        self.diagnostics
            .extend(crate::effects::check_declared_effects(&program));
        let (_, ownership_diags) = crate::ownership::analyze_ownership(&program);
        self.diagnostics.extend(ownership_diags);
        CheckOutput {
            program,
            diagnostics: self.diagnostics,
        }
    }

    fn parse_scoped_type(&mut self, expression: &Expr) -> Result<Type, Diagnostic> {
        let type_params = self.current_type_params.clone();
        let ref_start = self.type_references.len();
        let parsed = parse_type_with_refs(expression, &mut self.type_references)
            .map(|ty| qualify_type_params(&ty, &type_params));
        let root = self.root_module.clone();
        let module = self.current_module.clone();
        self.canonicalize_refs(ref_start, &type_params);
        let parsed = parsed.map(|ty| canonicalize_type(&ty, &root, &module));
        let mut reexported_ok = false;
        let parsed = parsed.map(|ty| {
            let rewritten = self.apply_reexports_to_type(&ty);
            if rewritten != ty {
                reexported_ok = self.check_reexport_type_imports(&ty, expression.span);
            }
            rewritten
        });
        let parsed = parsed.map(|ty| {
            let (expanded, alias_expanded) = self.expand_type_aliases_in(&ty, expression.span);
            if alias_expanded {
                reexported_ok = true;
            }
            expanded
        });
        let parsed = parsed.map(|ty| self.resolve_assoc_type(&ty, expression.span));
        if let Ok(ty) = &parsed
            && !reexported_ok
        {
            self.validate_type_use(ty, expression.span);
        }
        parsed
    }
}

fn default_sexpr_template(tmpl: &mut crate::typed::SExprTemplate) {
    if let crate::typed::SExprTemplate::List(items) = tmpl {
        for item in items {
            match item {
                crate::typed::SExprTemplateItem::Item(sub) => default_sexpr_template(sub),
                crate::typed::SExprTemplateItem::Unquote(e)
                | crate::typed::SExprTemplateItem::Splice(e) => default_inference(e),
            }
        }
    }
}

fn walk_sexpr_template_captures(
    tmpl: &crate::typed::SExprTemplate,
    local_scope: &HashSet<String>,
    ctx: &mut CaptureCtx<'_>,
) {
    if let crate::typed::SExprTemplate::List(items) = tmpl {
        for item in items {
            match item {
                crate::typed::SExprTemplateItem::Item(sub) => {
                    walk_sexpr_template_captures(sub, local_scope, ctx)
                }
                crate::typed::SExprTemplateItem::Unquote(e)
                | crate::typed::SExprTemplateItem::Splice(e) => {
                    walk_expr_captures(e, local_scope, ctx)
                }
            }
        }
    }
}

fn collect_sexpr_template_refs(
    tmpl: &crate::typed::SExprTemplate,
    type_params: &mut Vec<String>,
    lifetimes: &mut Vec<String>,
) {
    if let crate::typed::SExprTemplate::List(items) = tmpl {
        for item in items {
            match item {
                crate::typed::SExprTemplateItem::Item(sub) => {
                    collect_sexpr_template_refs(sub, type_params, lifetimes)
                }
                crate::typed::SExprTemplateItem::Unquote(e)
                | crate::typed::SExprTemplateItem::Splice(e) => {
                    collect_expr_type_and_lifetime_refs(e, type_params, lifetimes)
                }
            }
        }
    }
}

fn default_type_inference(ty: &Type) -> Type {
    match ty {
        Type::InferInt => Type::I64,
        Type::InferFloat => Type::F64,
        Type::Vec(inner) => Type::Vec(Box::new(default_type_inference(inner))),
        Type::Rc(inner) => Type::Rc(Box::new(default_type_inference(inner))),
        Type::RcMut(inner) => Type::RcMut(Box::new(default_type_inference(inner))),
        Type::Arc(inner) => Type::Arc(Box::new(default_type_inference(inner))),
        Type::ArcMut(inner) => Type::ArcMut(Box::new(default_type_inference(inner))),
        Type::Thread(inner) => Type::Thread(Box::new(default_type_inference(inner))),
        Type::HashMap(key, value) => Type::HashMap(
            Box::new(default_type_inference(key)),
            Box::new(default_type_inference(value)),
        ),
        Type::HashSet(inner) => Type::HashSet(Box::new(default_type_inference(inner))),
        Type::PList(inner) => Type::PList(Box::new(default_type_inference(inner))),
        Type::PVec(inner) => Type::PVec(Box::new(default_type_inference(inner))),
        Type::PSet(inner) => Type::PSet(Box::new(default_type_inference(inner))),
        Type::Array(inner, len) => Type::Array(Box::new(default_type_inference(inner)), *len),
        Type::Tuple(elems) => Type::Tuple(elems.iter().map(default_type_inference).collect()),
        Type::Iter(inner) => Type::Iter(Box::new(default_type_inference(inner))),
        Type::Future(inner) => Type::Future(Box::new(default_type_inference(inner))),
        Type::PMap(k, v) => Type::PMap(
            Box::new(default_type_inference(k)),
            Box::new(default_type_inference(v)),
        ),
        Type::Ref { mutable, inner } => Type::Ref {
            mutable: *mutable,
            inner: Box::new(default_type_inference(inner)),
        },
        Type::Generic { name, args } => Type::Generic {
            name: name.clone(),
            args: args.iter().map(default_type_inference).collect(),
        },
        Type::Lifetime { lifetime, inner } => Type::Lifetime {
            lifetime: lifetime.clone(),
            inner: Box::new(default_type_inference(inner)),
        },
        Type::LifetimeApp {
            name,
            lifetimes,
            args,
        } => Type::LifetimeApp {
            name: name.clone(),
            lifetimes: lifetimes.clone(),
            args: args.iter().map(default_type_inference).collect(),
        },
        Type::Assoc {
            base,
            trait_key,
            name,
        } => Type::Assoc {
            base: Box::new(default_type_inference(base)),
            trait_key: trait_key.clone(),
            name: name.clone(),
        },
        _ => ty.clone(),
    }
}

fn contains_type_param(ty: &Type) -> bool {
    let mut names = Vec::new();
    collect_type_param_names(ty, &mut names);
    !names.is_empty()
}

/// The callable signature of a type: function types directly, and shared
/// references to them through Rust's blanket Fn impls. This is the read
/// path for closures held in vectors, structs, and enum variants.
fn callable_type(ty: &Type) -> Option<(Vec<Type>, Box<Type>)> {
    let function = match ty.strip_lifetimes() {
        Type::Fn { params, ret } => Type::Fn { params, ret },
        Type::Ref {
            mutable: false,
            inner,
        } if matches!(*inner, Type::Fn { .. }) => *inner,
        _ => return None,
    };
    let Type::Fn { params, ret } = function else {
        return None;
    };
    Some((params, ret))
}

/// Whether a function-typed value is already in boxed storage
/// representation. Representation rules: closure literals and defn
/// parameter/return boundaries are unboxed (impl Fn); everything stored —
/// fields, vector elements, enum variants, closure parameters — is boxed.
/// Values produced by calling closures are boxed because closure return
/// types emit as Box<dyn Fn>.
fn fn_value_is_boxed(expression: &TypedExpr, env: &Env) -> bool {
    if !matches!(expression.ty, Type::Fn { .. }) {
        return false;
    }
    match &expression.kind {
        TypedExprKind::Closure { .. } => false,
        TypedExprKind::Variable(name) => env.lookup(name).is_some_and(|info| info.fn_boxed),
        TypedExprKind::Field { .. } | TypedExprKind::Index { .. } => true,
        TypedExprKind::ClosureCall { .. } => true,
        TypedExprKind::Call { .. } => false,
        TypedExprKind::If {
            then_branch,
            else_branch,
            ..
        } => fn_value_is_boxed(then_branch, env) && fn_value_is_boxed(else_branch, env),
        TypedExprKind::Match { arms, .. } => {
            !arms.is_empty() && arms.iter().all(|arm| fn_value_is_boxed(&arm.body, env))
        }
        TypedExprKind::Do(items) => items
            .last()
            .is_some_and(|last| fn_value_is_boxed(last, env)),
        TypedExprKind::Let { body, .. } | TypedExprKind::Letrec { body, .. } => {
            fn_value_is_boxed(body, env)
        }
        TypedExprKind::LetrecCall { .. } => false,
        _ => false,
    }
}

#[path = "check_analysis.rs"]
mod check_analysis;
#[path = "check_builtins.rs"]
mod check_builtins;
#[path = "check_builtins_ops.rs"]
mod check_builtins_ops;
#[path = "check_calls.rs"]
mod check_calls;
#[path = "check_captures.rs"]
mod check_captures;
#[path = "check_collections.rs"]
mod check_collections;
#[path = "check_control.rs"]
mod check_control;
#[path = "check_decls.rs"]
mod check_decls;
#[path = "check_exprs.rs"]
mod check_exprs;
#[path = "check_exprs_forms.rs"]
mod check_exprs_forms;
#[path = "check_forms.rs"]
mod check_forms;
#[path = "check_patterns.rs"]
mod check_patterns;
#[path = "check_sigs.rs"]
mod check_sigs;
#[path = "check_traits.rs"]
mod check_traits;
use self::check_analysis::*;
use self::check_captures::*;
pub use self::check_captures::{rust_type_ident, rust_value_ident};

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
