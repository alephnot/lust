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

/// Canonical registry key for a definition: root-module definitions stay
/// The traits v0 understands as bounds. Each gates concrete operations in
/// the language; rustc remains the authority on instantiation validity.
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
fn canonical_key(root: &str, module: &str, name: &str) -> String {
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

#[derive(Default)]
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

    /// Canonicalize freshly recorded type-reference names in place. Names
    /// matching in-scope type parameters are left alone: they are not
    /// references to user-defined types.
    fn record_item_lifetimes(
        &mut self,
        expression: &Expr,
        owner_id: &str,
        module: &str,
        declared: &[String],
    ) {
        let Some(items) = expression.as_list() else {
            return;
        };
        let is_defn = items.first().is_some_and(|e| e.is_symbol("defn"));
        let header_idx = usize::from(is_defn)
            + 1
            + usize::from(items.get(1).is_some_and(|e| e.is_symbol("pub")));
        let Some(header_items) = items.get(header_idx).and_then(Expr::as_list) else {
            return;
        };
        let mut decl_spans: HashMap<String, Span> = HashMap::new();
        for item in header_items {
            if let Some(sym) = item.as_symbol()
                && declared.iter().any(|d| d == sym)
                && !decl_spans.contains_key(sym)
            {
                decl_spans.insert(sym.to_owned(), item.span);
                self.lifetime_defs.push(crate::typed::LifetimeDef {
                    name: sym.to_owned(),
                    owner_id: owner_id.to_owned(),
                    decl_span: item.span,
                    module: module.to_owned(),
                });
            }
        }
        fn walk_lt(
            expr: &Expr,
            owner_id: &str,
            module: &str,
            decl_spans: &HashMap<String, Span>,
            out: &mut Vec<crate::typed::LifetimeRef>,
        ) {
            match &expr.kind {
                ExprKind::Symbol(sym) => {
                    if let Some(&decl_span) = decl_spans.get(sym)
                        && expr.span != decl_span
                    {
                        out.push(crate::typed::LifetimeRef {
                            name: sym.clone(),
                            owner_id: owner_id.to_owned(),
                            span: expr.span,
                            module: module.to_owned(),
                        });
                    }
                }
                ExprKind::List(items) => {
                    for item in items {
                        walk_lt(item, owner_id, module, decl_spans, out);
                    }
                }
                _ => {}
            }
        }
        for item in &items[1..] {
            walk_lt(
                item,
                owner_id,
                module,
                &decl_spans,
                &mut self.lifetime_references,
            );
        }
    }

    fn canonicalize_refs(&mut self, start: usize, type_params: &[String]) {
        let root = self.root_module.clone();
        let module = self.current_module.clone();
        for reference in &mut self.type_references[start..] {
            reference.module = module.clone();
            if let Some(proj) = &mut reference.assoc_proj {
                if let Some(trait_name) = &mut proj.trait_name
                    && module != root
                    && !trait_name.contains('/')
                {
                    *trait_name = format!("{}/{}", module, trait_name);
                }
                if let Some(base_name) = &mut proj.base_name
                    && base_name != "Self"
                    && module != root
                    && !base_name.contains('/')
                    && !type_params.contains(base_name)
                {
                    *base_name = format!("{}/{}", module, base_name);
                }
                continue;
            }
            if module == root
                || reference.name.contains('/')
                || type_params.contains(&reference.name)
            {
                continue;
            }
            reference.name = format!("{}/{}", module, reference.name);
        }
    }

    fn validate_type_use(&mut self, ty: &Type, span: Span) {
        let local_type_params: HashSet<String> = self.current_type_params.iter().cloned().collect();
        let mut diagnostics = Vec::new();
        validate_named_type_usage_in(
            ty,
            span,
            &self.structs,
            &self.enums,
            &local_type_params,
            &mut diagnostics,
            &self.current_module.clone(),
            &self.current_imports.clone(),
            &self.root_module.clone(),
        );
        self.diagnostics.extend(diagnostics);
    }

    /// Whether operations requiring `capability` (a trait name) are valid on
    /// `ty` in the current scope. Concrete types defer to rustc; type
    /// parameters require the bound structurally, propagating through
    /// composite types the way Rust's derived implementations do. Shared
    /// references are always Clone/Copy regardless of their target.
    fn capability_satisfied(&self, ty: &Type, capability: &str) -> bool {
        match ty {
            Type::Lifetime { inner, .. } => self.capability_satisfied(inner, capability),
            Type::LifetimeApp { args, .. } => args
                .iter()
                .all(|argument| self.capability_satisfied(argument, capability)),
            Type::Param(name) => self
                .current_type_bounds
                .get(name)
                .is_some_and(|bounds| bounds_satisfy(bounds, capability)),
            Type::Vec(inner) => self.capability_satisfied(inner, capability),
            Type::Rc(inner) => {
                if capability == "Clone" {
                    true
                } else if capability == "Copy" {
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::RcMut(inner) => {
                if capability == "Clone" {
                    true
                } else if matches!(capability, "Copy" | "Display" | "Hash") {
                    // RefCell never implements Hash: interior mutability
                    // would let a key's hash change after insertion.
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::Arc(inner) => {
                if capability == "Clone" {
                    true
                } else if capability == "Copy" {
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::ArcMut(inner) => {
                if capability == "Clone" {
                    // Arc clones regardless of the inner type.
                    true
                } else if matches!(
                    capability,
                    "Copy" | "Display" | "Hash" | "PartialEq" | "Eq" | "PartialOrd" | "Ord"
                ) {
                    // std::sync::Mutex implements no equality, ordering, or
                    // hashing at all — comparing or hashing mutable cells is
                    // semantically meaningless, so the impls do not exist.
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::Thread(_) => {
                // JoinHandle is unique ownership — never Clone or Copy —
                // because joining consumes the handle and a thread's result
                // can be claimed exactly once. No ordering, equality,
                // hashing, or Display exists for handles at all; Debug is
                // the one trait it does implement.
                !matches!(
                    capability,
                    "Clone"
                        | "Copy"
                        | "PartialEq"
                        | "Eq"
                        | "PartialOrd"
                        | "Ord"
                        | "Hash"
                        | "Display"
                )
            }
            Type::BigInt | Type::Rational => matches!(
                capability,
                "Clone" | "PartialEq" | "Eq" | "PartialOrd" | "Ord" | "Hash" | "Display" | "Debug"
            ),
            Type::Complex => matches!(
                capability,
                "Clone" | "Copy" | "PartialEq" | "Display" | "Debug"
            ),
            Type::SExpr => matches!(capability, "Clone" | "PartialEq" | "Display" | "Debug"),
            Type::Reader | Type::Writer => {
                // Stream handles are opaque move-only resources inside trait
                // objects — no capability reaches through the erasure.
                false
            }
            Type::HashMap(key, value) => {
                if matches!(capability, "Copy" | "Display" | "Hash") {
                    // HashMap itself never implements Hash — iteration order
                    // is nondeterministic, so hashing one would be unstable.
                    false
                } else {
                    self.capability_satisfied(key, capability)
                        && self.capability_satisfied(value, capability)
                }
            }
            Type::HashSet(inner) => {
                if matches!(capability, "Copy" | "Display" | "Hash") {
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::PList(inner) | Type::PVec(inner) => {
                if matches!(capability, "Copy" | "Display") {
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::Array(inner, _) => {
                if capability == "Display" {
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::PMap(k, v) => {
                if matches!(
                    capability,
                    "Copy" | "Display" | "Hash" | "PartialOrd" | "Ord"
                ) {
                    false
                } else {
                    self.capability_satisfied(k, capability)
                        && self.capability_satisfied(v, capability)
                }
            }
            Type::PSet(inner) => {
                if matches!(
                    capability,
                    "Copy" | "Display" | "Hash" | "PartialOrd" | "Ord"
                ) {
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::Ref { mutable, inner } => {
                if !mutable && (capability == "Clone" || capability == "Copy") {
                    true
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::Struct(_) => true,
            Type::Generic { args, .. } => args
                .iter()
                .all(|argument| self.capability_satisfied(argument, capability)),
            _ => true,
        }
    }

    /// Whether a type mentions any type parameter, for capability gating.
    /// The gates only fire when params are involved; concrete instantiation
    /// checking stays with rustc.
    fn validate_type_param(&mut self, name: &str, span: Span, seen: &mut HashSet<String>) -> bool {
        if !is_type_name(name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2019",
                    format!("invalid type parameter '{}'", name),
                    Some(span),
                )
                .help("use ASCII UpperCamelCase names such as T, K, V, or Element"),
            );
            return false;
        }
        if !seen.insert(name.to_owned()) {
            self.diagnostics.push(Diagnostic::error(
                "LST2020",
                format!("duplicate type parameter '{}'", name),
                Some(span),
            ));
            return false;
        }
        true
    }

    fn parse_type_definition_name(
        &mut self,
        expression: &Expr,
        kind: &str,
    ) -> Option<(String, Span, Vec<String>, Vec<CheckedTypeParam>)> {
        if let Some(name) = expression.as_symbol() {
            return Some((name.to_owned(), expression.span, Vec::new(), Vec::new()));
        }
        let items = expression.as_list()?;
        if items.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "LST2003",
                format!("{} name/type-parameter form must not be empty", kind),
                Some(expression.span),
            ));
            return None;
        }
        let Some(name) = items[0].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST2003",
                format!("{} name must be a symbol", kind),
                Some(items[0].span),
            ));
            return None;
        };
        if items.len() == 1 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "parenthesized generic type-name form requires at least one lifetime or type parameter",
                    Some(expression.span),
                )
                .help("write the bare type name for a non-generic definition"),
            );
            return None;
        }
        let mut seen = HashSet::new();
        let mut seen_lifetimes = HashSet::new();
        let mut lifetimes = Vec::new();
        let mut type_params = Vec::new();
        for parameter in &items[1..] {
            if let Some(lt) = parameter
                .as_symbol()
                .filter(|s| crate::types::is_lifetime_token(s))
            {
                if !type_params.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2046",
                            format!("lifetime parameter '{}' must precede type parameters", lt),
                            Some(parameter.span),
                        )
                        .help("write (Name 'a T) instead of (Name T 'a)"),
                    );
                    continue;
                }
                if !crate::types::is_decl_lifetime_name(lt) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2046",
                            format!("invalid lifetime parameter name '{}'", lt),
                            Some(parameter.span),
                        )
                        .help("use names like 'a, 'b, or 'src ('static and '_ cannot be declared)"),
                    );
                    continue;
                }
                if !seen_lifetimes.insert(lt.to_owned()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2020",
                        format!("duplicate lifetime parameter '{}'", lt),
                        Some(parameter.span),
                    ));
                    continue;
                }
                lifetimes.push(lt.to_owned());
                continue;
            }
            if parameter.as_list().is_some() {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2028",
                        "trait bounds belong on function type parameters, not data types",
                        Some(parameter.span),
                    )
                    .help("Rust discourages bounds on data types because they infect every use; derived trait implementations already require the bound at instantiation"),
                );
                continue;
            }
            let Some(param_name) = parameter.as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2019",
                    "type parameter must be a symbol",
                    Some(parameter.span),
                ));
                continue;
            };
            self.validate_type_param(&param_name, parameter.span, &mut seen);
            type_params.push(CheckedTypeParam {
                name: param_name,
                span: parameter.span,
                bounds: Vec::new(),
            });
        }
        Some((name, items[0].span, lifetimes, type_params))
    }

    fn validate_data_field_lifetimes(
        &mut self,
        ty: &Type,
        declared: &[String],
        span: Span,
        kind: &str,
    ) {
        fn walk(
            checker: &mut Checker,
            ty: &Type,
            declared: &[String],
            in_explicit_lifetime: bool,
            span: Span,
            kind: &str,
        ) {
            match ty {
                Type::Lifetime { lifetime, inner } => {
                    if lifetime != "'static" && !declared.iter().any(|d| d == lifetime) {
                        checker.diagnostics.push(
                            Diagnostic::error(
                                "LST2046",
                                format!("undeclared lifetime '{}' in {} field", lifetime, kind),
                                Some(span),
                            )
                            .help(format!(
                                "declare it on the type header, e.g. (Name {})",
                                lifetime
                            )),
                        );
                    }
                    walk(checker, inner, declared, true, span, kind);
                }
                Type::LifetimeApp {
                    lifetimes, args, ..
                } => {
                    for lifetime in lifetimes {
                        if lifetime != "'static" && !declared.iter().any(|d| d == lifetime) {
                            checker.diagnostics.push(
                                Diagnostic::error(
                                    "LST2046",
                                    format!("undeclared lifetime '{}' in {} field", lifetime, kind),
                                    Some(span),
                                )
                                .help(format!(
                                    "declare it on the type header, e.g. (Name {})",
                                    lifetime
                                )),
                            );
                        }
                    }
                    for arg in args {
                        walk(checker, arg, declared, false, span, kind);
                    }
                }
                Type::Ref { inner, .. } => {
                    if !in_explicit_lifetime {
                        checker.diagnostics.push(
                            Diagnostic::error(
                                "LST2017",
                                format!("{} fields cannot store unannotated references", kind),
                                Some(span),
                            )
                            .help("declare a lifetime parameter on the type and annotate the reference, e.g. (defstruct (View 'a) (value (ref 'a i64)))"),
                        );
                    }
                    walk(checker, inner, declared, false, span, kind);
                }
                Type::Vec(inner)
                | Type::Rc(inner)
                | Type::RcMut(inner)
                | Type::Arc(inner)
                | Type::ArcMut(inner)
                | Type::Thread(inner)
                | Type::HashSet(inner)
                | Type::PList(inner)
                | Type::PVec(inner)
                | Type::PSet(inner)
                | Type::Array(inner, _)
                | Type::Range(inner) => walk(checker, inner, declared, false, span, kind),
                Type::HashMap(k, v) => {
                    walk(checker, k, declared, false, span, kind);
                    walk(checker, v, declared, false, span, kind);
                }
                Type::Generic { args, .. } => {
                    for arg in args {
                        walk(checker, arg, declared, false, span, kind);
                    }
                }
                Type::Assoc { base, .. } => walk(checker, base, declared, false, span, kind),
                _ => {}
            }
        }
        walk(self, ty, declared, false, span, kind);
    }

    fn parse_function_type_params(
        &mut self,
        expression: &Expr,
    ) -> (Vec<String>, Vec<CheckedTypeParam>) {
        let mut lifetimes = Vec::new();
        let mut seen_lifetimes = HashSet::new();
        let mut type_params = Vec::new();
        let mut seen = HashSet::new();
        for parameter in expression.as_list().unwrap_or(&[]) {
            if let Some(lt) = parameter
                .as_symbol()
                .filter(|s| crate::types::is_lifetime_token(s))
            {
                if !type_params.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2046",
                            format!("lifetime parameter '{}' must precede type parameters", lt),
                            Some(parameter.span),
                        )
                        .help("write ('a T) instead of (T 'a)"),
                    );
                    continue;
                }
                if !crate::types::is_decl_lifetime_name(lt) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2046",
                            format!("invalid lifetime parameter name '{}'", lt),
                            Some(parameter.span),
                        )
                        .help("use names like 'a, 'b, or 'src ('static and '_ cannot be declared)"),
                    );
                    continue;
                }
                if !seen_lifetimes.insert(lt.to_owned()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2020",
                        format!("duplicate lifetime parameter '{}'", lt),
                        Some(parameter.span),
                    ));
                    continue;
                }
                lifetimes.push(lt.to_owned());
                continue;
            }
            // Entries are bare `T` or bounded `(T Trait ...)` forms.
            let (name, name_span, bound_exprs) = if let Some(name) = parameter.as_symbol() {
                (name.to_owned(), parameter.span, &[][..])
            } else if let Some(items) = parameter.as_list() {
                if items.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2019",
                        "type parameter bound form must not be empty",
                        Some(parameter.span),
                    ));
                    continue;
                }
                let Some(name) = items[0].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2019",
                            "type parameter bound form must start with the parameter name",
                            Some(items[0].span),
                        )
                        .expected("(T Clone PartialEq)"),
                    );
                    continue;
                };
                (name, items[0].span, &items[1..])
            } else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2019",
                    "type parameter must be a symbol or (Name Trait...) form",
                    Some(parameter.span),
                ));
                continue;
            };
            self.validate_type_param(&name, name_span, &mut seen);
            let mut bounds = Vec::new();
            let mut seen_bounds = HashSet::new();
            for bound_expr in bound_exprs {
                let mut external = false;
                let Some(bound_name) = (if let Some(items) = bound_expr.as_list()
                    && items.len() == 2
                    && items[0].as_symbol() == Some("rust")
                {
                    let ExprKind::String(path) = &items[1].kind else {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2027",
                            "rust trait bound path must be a string literal",
                            Some(items[1].span),
                        ));
                        continue;
                    };
                    if !valid_rust_path(path) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2027",
                                format!("invalid Rust trait path '{}' in bound", path),
                                Some(items[1].span),
                            )
                            .expected("a '::'-separated Rust trait path such as \"bytemuck::Pod\""),
                        );
                        continue;
                    }
                    external = true;
                    Some(path.clone())
                } else {
                    bound_expr.as_symbol().map(str::to_owned)
                }) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2027",
                        "trait bound must be a symbol or (rust \"crate::Trait\")",
                        Some(bound_expr.span),
                    ));
                    continue;
                };
                let bound_shape_ok = if external {
                    true
                } else if let Some((module, simple)) = bound_name.rsplit_once('/') {
                    crate::types::is_module_name(module) && is_type_name(simple)
                } else {
                    is_type_name(&bound_name)
                };
                if !bound_shape_ok {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2027",
                            format!("invalid trait bound name '{}'", bound_name),
                            Some(bound_expr.span),
                        )
                        .help("trait bounds are UpperCamelCase names, optionally module-qualified; user-defined traits must be declared with deftrait"),
                    );
                    continue;
                }
                if !seen_bounds.insert(bound_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2027",
                        format!("duplicate trait bound '{}'", bound_name),
                        Some(bound_expr.span),
                    ));
                    continue;
                }
                bounds.push(crate::typed::CheckedBound {
                    name: bound_name,
                    span: bound_expr.span,
                    external,
                });
            }
            type_params.push(CheckedTypeParam {
                name,
                span: name_span,
                bounds,
            });
        }
        (lifetimes, type_params)
    }

    fn parse_pub_use(&mut self, expression: &Expr, module: &str, imports: &[String]) {
        let Some(items) = expression.as_list() else {
            return;
        };
        if items.len() < 3 || items.len() > 4 || items[1].as_symbol() != Some("use") {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST6026",
                    "malformed re-export declaration",
                    Some(expression.span),
                )
                .expected("(pub use mod/item) or (pub use mod/item alias)"),
            );
            return;
        }
        let Some(target) = items[2].as_symbol() else {
            self.diagnostics.push(Diagnostic::error(
                "LST6026",
                "re-export target must be a module-qualified symbol (mod/item)",
                Some(items[2].span),
            ));
            return;
        };
        let Some((target_module, target_name)) = target.rsplit_once('/') else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST6026",
                    format!(
                        "re-export target '{}' must be module-qualified (mod/item)",
                        target
                    ),
                    Some(items[2].span),
                )
                .expected("(pub use mod/item)"),
            );
            return;
        };
        if !crate::types::is_module_name(target_module) {
            self.diagnostics.push(Diagnostic::error(
                "LST6026",
                format!("invalid module name '{}' in re-export", target_module),
                Some(items[2].span),
            ));
            return;
        }
        let alias = if items.len() == 4 {
            match items[3].as_symbol() {
                Some(a) if is_value_ident(a) || is_type_name(a) => a.to_owned(),
                _ => {
                    self.diagnostics.push(Diagnostic::error(
                        "LST6026",
                        "re-export alias must be a valid identifier",
                        Some(items[3].span),
                    ));
                    return;
                }
            }
        } else {
            target_name.to_owned()
        };
        self.pending_reexports.push(PendingReexport {
            module: module.to_owned(),
            imports: imports.to_vec(),
            target_module: target_module.to_owned(),
            target_name: target_name.to_owned(),
            alias,
            span: expression.span,
        });
    }

    fn resolve_reexport(&self, key: &str) -> String {
        let mut current = key.to_owned();
        for _ in 0..16 {
            let Some(next) = self.reexports.get(&current) else {
                break;
            };
            if next == &current {
                break;
            }
            current = next.clone();
        }
        current
    }

    fn check_reexport_type_imports(&mut self, ty: &Type, span: Span) -> bool {
        let mut ok = true;
        let mut check_name = |name: &str| {
            if let Some((module, _)) = name.rsplit_once('/')
                && module != self.current_module
                && !self.current_module.is_empty()
                && !self.current_imports.iter().any(|imp| imp == module)
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST6007",
                        format!("module '{}' is not declared in this file", module),
                        Some(span),
                    )
                    .help(format!("add (mod {}) at top level to reference it", module)),
                );
                ok = false;
            }
        };
        let mut stack = vec![ty];
        while let Some(cur) = stack.pop() {
            match cur {
                Type::Struct(name) => check_name(name),
                Type::Generic { name, args } | Type::LifetimeApp { name, args, .. } => {
                    check_name(name);
                    stack.extend(args.iter());
                }
                Type::Vec(inner)
                | Type::Array(inner, _)
                | Type::Rc(inner)
                | Type::RcMut(inner)
                | Type::Arc(inner)
                | Type::ArcMut(inner)
                | Type::Thread(inner)
                | Type::HashSet(inner)
                | Type::PList(inner)
                | Type::PVec(inner)
                | Type::PSet(inner)
                | Type::Iter(inner)
                | Type::Future(inner)
                | Type::Ref { inner, .. }
                | Type::Lifetime { inner, .. } => stack.push(inner),
                Type::HashMap(k, v) | Type::PMap(k, v) => {
                    stack.push(k);
                    stack.push(v);
                }
                Type::Fn { params, ret } => {
                    stack.extend(params.iter());
                    stack.push(ret);
                }
                _ => {}
            }
        }
        ok
    }

    fn apply_reexports_to_type(&self, ty: &Type) -> Type {
        if self.reexports.is_empty() {
            return ty.clone();
        }
        match ty {
            Type::Struct(name) => Type::Struct(self.resolve_reexport(name)),
            Type::Generic { name, args } => Type::Generic {
                name: self.resolve_reexport(name),
                args: args
                    .iter()
                    .map(|a| self.apply_reexports_to_type(a))
                    .collect(),
            },
            Type::LifetimeApp {
                name,
                lifetimes,
                args,
            } => Type::LifetimeApp {
                name: self.resolve_reexport(name),
                lifetimes: lifetimes.clone(),
                args: args
                    .iter()
                    .map(|a| self.apply_reexports_to_type(a))
                    .collect(),
            },
            Type::Vec(inner) => Type::Vec(Box::new(self.apply_reexports_to_type(inner))),
            Type::Array(inner, len) => {
                Type::Array(Box::new(self.apply_reexports_to_type(inner)), *len)
            }
            Type::Tuple(elems) => Type::Tuple(
                elems
                    .iter()
                    .map(|e| self.apply_reexports_to_type(e))
                    .collect(),
            ),
            Type::Rc(inner) => Type::Rc(Box::new(self.apply_reexports_to_type(inner))),
            Type::RcMut(inner) => Type::RcMut(Box::new(self.apply_reexports_to_type(inner))),
            Type::Arc(inner) => Type::Arc(Box::new(self.apply_reexports_to_type(inner))),
            Type::ArcMut(inner) => Type::ArcMut(Box::new(self.apply_reexports_to_type(inner))),
            Type::Thread(inner) => Type::Thread(Box::new(self.apply_reexports_to_type(inner))),
            Type::HashSet(inner) => Type::HashSet(Box::new(self.apply_reexports_to_type(inner))),
            Type::PList(inner) => Type::PList(Box::new(self.apply_reexports_to_type(inner))),
            Type::PVec(inner) => Type::PVec(Box::new(self.apply_reexports_to_type(inner))),
            Type::PSet(inner) => Type::PSet(Box::new(self.apply_reexports_to_type(inner))),
            Type::Iter(inner) => Type::Iter(Box::new(self.apply_reexports_to_type(inner))),
            Type::Future(inner) => Type::Future(Box::new(self.apply_reexports_to_type(inner))),
            Type::HashMap(k, v) => Type::HashMap(
                Box::new(self.apply_reexports_to_type(k)),
                Box::new(self.apply_reexports_to_type(v)),
            ),
            Type::PMap(k, v) => Type::PMap(
                Box::new(self.apply_reexports_to_type(k)),
                Box::new(self.apply_reexports_to_type(v)),
            ),
            Type::Ref { mutable, inner } => Type::Ref {
                mutable: *mutable,
                inner: Box::new(self.apply_reexports_to_type(inner)),
            },
            Type::Lifetime { lifetime, inner } => Type::Lifetime {
                lifetime: lifetime.clone(),
                inner: Box::new(self.apply_reexports_to_type(inner)),
            },
            Type::Fn { params, ret } => Type::Fn {
                params: params
                    .iter()
                    .map(|p| self.apply_reexports_to_type(p))
                    .collect(),
                ret: Box::new(self.apply_reexports_to_type(ret)),
            },
            _ => ty.clone(),
        }
    }

    fn resolve_reexports(&mut self) {
        let pending = std::mem::take(&mut self.pending_reexports);
        if pending.is_empty() {
            return;
        }
        let root = self.root_module.clone();
        // First pass: register raw edges so transitive chains resolve order-free.
        for item in &pending {
            if !item.imports.iter().any(|m| m == &item.target_module)
                && item.target_module != item.module
            {
                let mut diag = Diagnostic::error(
                    "LST6007",
                    format!(
                        "module '{}' is not declared in this file",
                        item.target_module
                    ),
                    Some(item.span),
                )
                .help(format!(
                    "add (mod {}) at top level before re-exporting from it",
                    item.target_module
                ));
                if let Some(p) = self.module_paths.get(&item.module) {
                    diag.file = Some(p.clone());
                }
                self.diagnostics.push(diag);
                continue;
            }
            let alias_key = canonical_key(&root, &item.module, &item.alias);
            let target_key = canonical_key(&root, &item.target_module, &item.target_name);
            self.reexports.insert(alias_key, target_key);
        }
        // Second pass: validate resolved targets and visibility, and record rust `pub use`.
        for item in pending {
            let alias_key = canonical_key(&root, &item.module, &item.alias);
            if !self.reexports.contains_key(&alias_key) {
                continue;
            }
            let raw_target = canonical_key(&root, &item.target_module, &item.target_name);
            let resolved = self.resolve_reexport(&raw_target);
            let (kind, public, target_module, target_name) =
                if let Some(sig) = self.functions.get(&resolved) {
                    (
                        crate::typed::ReexportKind::Function,
                        sig.public,
                        sig.module.clone(),
                        sig.name.clone(),
                    )
                } else if let Some(s) = self.structs.get(&resolved) {
                    (
                        crate::typed::ReexportKind::Type,
                        s.public,
                        s.module.clone(),
                        s.name.clone(),
                    )
                } else if let Some(e) = self.enums.get(&resolved) {
                    (
                        crate::typed::ReexportKind::Type,
                        e.public,
                        e.module.clone(),
                        e.name.clone(),
                    )
                } else if let Some(t) = self.traits.get(&resolved) {
                    (
                        crate::typed::ReexportKind::Trait,
                        t.public,
                        t.module.clone(),
                        t.name.clone(),
                    )
                } else {
                    let mut diag = Diagnostic::error(
                        "LST6026",
                        format!(
                            "cannot re-export unknown item '{}/{}'",
                            item.target_module, item.target_name
                        ),
                        Some(item.span),
                    );
                    if let Some(p) = self.module_paths.get(&item.module) {
                        diag.file = Some(p.clone());
                    }
                    self.diagnostics.push(diag);
                    self.reexports.remove(&alias_key);
                    continue;
                };
            if !public {
                let mut diag = Diagnostic::error(
                    "LST6008",
                    format!(
                        "cannot re-export private item '{}/{}'",
                        item.target_module, item.target_name
                    ),
                    Some(item.span),
                )
                .help("mark the item pub before re-exporting it");
                if let Some(p) = self.module_paths.get(&item.module) {
                    diag.file = Some(p.clone());
                }
                self.diagnostics.push(diag);
                self.reexports.remove(&alias_key);
                continue;
            }
            self.reexports.insert(alias_key, resolved);
            self.checked_reexports.push(crate::typed::CheckedReexport {
                module: item.module,
                alias: item.alias,
                target_module,
                target_name,
                kind,
                public: true,
            });
        }
    }

    fn type_is_copy(&self, ty: &Type) -> bool {
        if ty.is_copy() {
            return true;
        }
        match ty {
            Type::Array(inner, _) => self.type_is_copy(inner),
            Type::Tuple(elems) => elems.iter().all(|e| self.type_is_copy(e)),
            Type::Struct(_) | Type::Generic { .. } | Type::LifetimeApp { .. } => {
                let stripped = ty.strip_lifetimes();
                let Some((name, args)) = stripped.named_parts() else {
                    return false;
                };
                let derives_copy =
                    self.structs
                        .get(name)
                        .is_some_and(|s| s.extra_derives.iter().any(|d| d == "Copy" || d == "Pod"))
                        || self.enums.get(name).is_some_and(|e| {
                            e.extra_derives.iter().any(|d| d == "Copy" || d == "Pod")
                        });
                derives_copy && args.iter().all(|arg| self.type_is_copy(arg))
            }
            _ => false,
        }
    }

    fn parse_layout_attrs(
        &mut self,
        items: &[Expr],
        start: usize,
    ) -> (usize, Option<crate::typed::ReprKind>, Vec<String>) {
        let mut idx = start;
        let mut repr = None;
        let mut extra_derives = Vec::new();
        while idx < items.len() {
            let Some(parts) = items[idx].as_list() else {
                break;
            };
            let Some(head) = parts.first().and_then(Expr::as_symbol) else {
                break;
            };
            match head {
                "repr" => {
                    if parts.len() != 2 {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2047",
                                "repr expects a single layout mode: (repr C) or (repr transparent)",
                                Some(items[idx].span),
                            )
                            .expected("(repr C) or (repr transparent)"),
                        );
                    } else {
                        match parts[1].as_symbol() {
                            Some("C") => repr = Some(crate::typed::ReprKind::C),
                            Some("transparent") => repr = Some(crate::typed::ReprKind::Transparent),
                            _ => self.diagnostics.push(
                                Diagnostic::error(
                                    "LST2047",
                                    "unsupported repr mode (expected 'C' or 'transparent')",
                                    Some(parts[1].span),
                                )
                                .expected("C or transparent"),
                            ),
                        }
                    }
                    idx += 1;
                }
                "derive" => {
                    if parts.len() < 2 {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2047",
                            "derive requires at least one trait name",
                            Some(items[idx].span),
                        ));
                    } else {
                        for item in &parts[1..] {
                            match item.as_symbol() {
                                Some(name @ ("Copy" | "Pod" | "Zeroable" | "Default")) => {
                                    if !extra_derives.iter().any(|d| d == name) {
                                        extra_derives.push(name.to_owned());
                                    }
                                }
                                _ => self.diagnostics.push(Diagnostic::error(
                                    "LST2047",
                                    "unsupported derive (expected Copy, Pod, Zeroable, or Default)",
                                    Some(item.span),
                                )),
                            }
                        }
                    }
                    idx += 1;
                }
                _ => break,
            }
        }
        (idx, repr, extra_derives)
    }

    fn is_plain_data_type(&self, ty: &Type, allow_bool_char: bool, depth: usize) -> bool {
        if depth > 16 {
            return false;
        }
        match ty {
            Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::I128
            | Type::Isize
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::U128
            | Type::Usize
            | Type::F32
            | Type::F64 => true,
            Type::Bool | Type::Char => allow_bool_char,
            Type::Array(inner, _) => self.is_plain_data_type(inner, allow_bool_char, depth + 1),
            Type::Tuple(elems) => elems
                .iter()
                .all(|e| self.is_plain_data_type(e, allow_bool_char, depth + 1)),
            Type::Struct(name) => self.structs.get(name).is_some_and(|s| {
                s.repr.is_some()
                    && s.fields
                        .iter()
                        .all(|f| self.is_plain_data_type(&f.ty, allow_bool_char, depth + 1))
            }),
            _ => false,
        }
    }

    fn validate_layout_attrs(&mut self) {
        let struct_keys: Vec<String> = self.structs.keys().cloned().collect();
        for key in struct_keys {
            let s = self.structs[&key].clone();
            if s.repr == Some(crate::typed::ReprKind::Transparent) && s.fields.len() != 1 {
                self.diagnostics.push(Diagnostic::error(
                    "LST2047",
                    format!(
                        "repr(transparent) struct '{}' must have exactly 1 field (found {})",
                        s.name,
                        s.fields.len()
                    ),
                    Some(s.span),
                ));
            }
            let has_pod = s.extra_derives.iter().any(|d| d == "Pod");
            let has_zero = s.extra_derives.iter().any(|d| d == "Zeroable");
            if has_pod || has_zero {
                if s.repr.is_none() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2047",
                            format!(
                                "struct '{}' deriving Pod/Zeroable must declare (repr C) or (repr transparent)",
                                s.name
                            ),
                            Some(s.span),
                        )
                        .help("add (repr C) immediately after the struct name"),
                    );
                }
                let allow_bool_char = !has_pod;
                for field in &s.fields {
                    if !self.is_plain_data_type(&field.ty, allow_bool_char, 0) {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2047",
                            format!(
                                "field '{}' of type '{}' in struct '{}' is not valid for {}",
                                field.name,
                                field.ty,
                                s.name,
                                if has_pod { "Pod" } else { "Zeroable" }
                            ),
                            Some(field.span),
                        ));
                    }
                }
            }
        }
        let enum_keys: Vec<String> = self.enums.keys().cloned().collect();
        for key in enum_keys {
            let e = self.enums[&key].clone();
            if e.repr == Some(crate::typed::ReprKind::Transparent)
                && (e.variants.len() != 1 || e.variants[0].fields.len() != 1)
            {
                self.diagnostics.push(Diagnostic::error(
                    "LST2047",
                    format!(
                        "repr(transparent) enum '{}' must have exactly 1 single-field variant",
                        e.name
                    ),
                    Some(e.span),
                ));
            }
            if e.extra_derives
                .iter()
                .any(|d| d == "Pod" || d == "Zeroable")
            {
                self.diagnostics.push(Diagnostic::error(
                    "LST2047",
                    format!(
                        "enum '{}' cannot derive Pod/Zeroable directly; use a (repr C) struct for GPU buffers",
                        e.name
                    ),
                    Some(e.span),
                ));
            }
        }
    }

    fn parse_struct(&mut self, expression: &Expr) -> Option<CheckedStruct> {
        let items = expression.as_list()?;
        if items.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "defstruct requires a name",
                    Some(expression.span),
                )
                .expected("(defstruct Name (field Type) ...)"),
            );
            return None;
        }
        let public = items[1].as_symbol() == Some("pub");
        let name_index = if public { 2 } else { 1 };
        if items.len() <= name_index {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "defstruct pub requires a name",
                    Some(expression.span),
                )
                .expected("(defstruct pub Name (field Type) ...)"),
            );
            return None;
        }
        let Some((name, name_span, lifetimes, type_params)) =
            self.parse_type_definition_name(&items[name_index], "struct")
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "struct name must be a symbol or (Name TypeParam...) form",
                    Some(items[1].span),
                )
                .expected("an UpperCamelCase struct name"),
            );
            return None;
        };
        let type_param_names = type_params
            .iter()
            .map(|param| param.name.clone())
            .collect::<Vec<_>>();
        if !is_type_name(&name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2007",
                    format!("struct name '{}' is not UpperCamelCase", name),
                    Some(items[1].span),
                )
                .help("use ASCII UpperCamelCase for types so generated Rust remains idiomatic and predictable"),
            );
        }

        let (fields_start, repr, extra_derives) = self.parse_layout_attrs(items, name_index + 1);
        let mut fields = Vec::new();
        let mut seen = HashSet::new();
        for field_expr in &items[fields_start..] {
            let Some(field_items) = field_expr.as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "struct field must be a (name Type) list",
                        Some(field_expr.span),
                    )
                    .expected("(field-name Type)"),
                );
                continue;
            };
            if field_items.len() != 2 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "struct field must contain exactly a name and a type",
                        Some(field_expr.span),
                    )
                    .expected("(field-name Type)")
                    .actual(format!("{} items", field_items.len())),
                );
                continue;
            }
            let Some(field_name) = field_items[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "struct field name must be a symbol",
                    Some(field_items[0].span),
                ));
                continue;
            };
            if !is_value_ident(&field_name) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2008",
                    format!("invalid field identifier '{}'", field_name),
                    Some(field_items[0].span),
                ));
            }
            if !seen.insert(field_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2009",
                    format!("duplicate field '{}'", field_name),
                    Some(field_items[0].span),
                ));
            }
            let ref_start = self.type_references.len();
            match parse_type_with_refs(&field_items[1], &mut self.type_references) {
                Ok(ty) => {
                    let ty = qualify_type_params(&ty, &type_param_names);
                    self.canonicalize_refs(ref_start, &type_param_names);
                    let root = self.root_module.clone();
                    let module = self.current_module.clone();
                    let ty = canonicalize_type(&ty, &root, &module);
                    self.validate_data_field_lifetimes(
                        &ty,
                        &lifetimes,
                        field_items[1].span,
                        "struct",
                    );

                    fields.push(CheckedField {
                        name: field_name,
                        ty,
                        span: field_expr.span,
                        name_span: field_items[0].span,
                    });
                }
                Err(diagnostic) => self.diagnostics.push(diagnostic),
            }
        }

        let mut used_type_params = Vec::new();
        for field in &fields {
            collect_type_param_names(&field.ty, &mut used_type_params);
        }
        for parameter in &type_params {
            if !used_type_params.iter().any(|name| name == &parameter.name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2023",
                        format!(
                            "type parameter '{}' is not used in struct '{}'",
                            parameter.name, name
                        ),
                        Some(parameter.span),
                    )
                    .help("remove the parameter or use it in at least one field; Rust rejects unused type parameters on structs"),
                );
            }
        }

        let mut used_lifetimes = Vec::new();
        for field in &fields {
            crate::types::collect_lifetime_names(&field.ty, &mut used_lifetimes);
        }
        for lt in &lifetimes {
            if !used_lifetimes.iter().any(|used| used == lt) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2023",
                        format!("lifetime parameter '{}' is not used in struct '{}'", lt, name),
                        Some(name_span),
                    )
                    .help("remove the lifetime parameter or use it in at least one field; Rust rejects unused lifetime parameters on structs"),
                );
            }
        }

        Some(CheckedStruct {
            name,
            name_span,
            module: self.current_module.clone(),
            public,
            repr,
            extra_derives,
            lifetimes,
            type_params,
            fields,
            opaque_path: None,
            span: expression.span,
        })
    }

    fn parse_enum(&mut self, expression: &Expr) -> Option<CheckedEnum> {
        let items = expression.as_list()?;
        if items.len() < 3 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "defenum requires a name and at least one variant",
                    Some(expression.span),
                )
                .expected("(defenum Name (Variant Type...) ...)"),
            );
            return None;
        }
        let public = items[1].as_symbol() == Some("pub");
        let name_index = if public { 2 } else { 1 };
        if items.len() <= name_index {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "defenum pub requires a name",
                    Some(expression.span),
                )
                .expected("(defenum pub Name (Variant Type...) ...)"),
            );
            return None;
        }
        let Some((name, name_span, lifetimes, type_params)) =
            self.parse_type_definition_name(&items[name_index], "enum")
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "enum name must be a symbol or (Name TypeParam...) form",
                    Some(items[1].span),
                )
                .expected("an UpperCamelCase enum name"),
            );
            return None;
        };
        let type_param_names = type_params
            .iter()
            .map(|param| param.name.clone())
            .collect::<Vec<_>>();
        if !is_type_name(&name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2007",
                    format!("enum name '{}' is not UpperCamelCase", name),
                    Some(items[1].span),
                )
                .help("use ASCII UpperCamelCase for types so generated Rust remains idiomatic and predictable"),
            );
        }

        let (variants_start, repr, extra_derives) = self.parse_layout_attrs(items, name_index + 1);
        let mut variants = Vec::new();
        let mut seen = HashSet::new();
        for variant_expr in &items[variants_start..] {
            let Some(variant_items) = variant_expr.as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "enum variant must be a (Variant Type...) list",
                        Some(variant_expr.span),
                    )
                    .expected("(Variant Type...)"),
                );
                continue;
            };
            if variant_items.is_empty() {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "enum variant must not be empty",
                    Some(variant_expr.span),
                ));
                continue;
            }
            let Some(variant_name) = variant_items[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "enum variant name must be a symbol",
                    Some(variant_items[0].span),
                ));
                continue;
            };
            if !is_type_name(&variant_name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2007",
                        format!("enum variant '{}' is not UpperCamelCase", variant_name),
                        Some(variant_items[0].span),
                    )
                    .help("use ASCII UpperCamelCase for variants because they become Rust enum variants"),
                );
            }
            if !seen.insert(variant_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2016",
                    format!("duplicate variant '{}'", variant_name),
                    Some(variant_items[0].span),
                ));
            }
            let mut fields = Vec::new();
            let mut saw_named = false;
            let mut saw_positional = false;
            let mut seen_field_names = HashSet::new();
            let is_type_head = |sym: &str| {
                matches!(
                    sym,
                    "vec"
                        | "ref"
                        | "mutref"
                        | "rc"
                        | "rc-mut"
                        | "arc"
                        | "arc-mut"
                        | "thread"
                        | "str"
                        | "fn"
                        | "hashmap"
                        | "hashset"
                        | "plist"
                        | "pvec"
                        | "pmap"
                        | "pset"
                        | "array"
                        | "tuple"
                        | "iter"
                        | "future"
                        | "assoc"
                )
            };
            for field_expr in &variant_items[1..] {
                if let Some(parts) = field_expr.as_list()
                    && parts.len() == 2
                    && let Some(field_name) = parts[0].as_symbol()
                    && is_value_ident(field_name)
                    && field_name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
                    && !is_type_head(field_name)
                {
                    saw_named = true;
                    if !seen_field_names.insert(field_name.to_owned()) {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2009",
                            format!(
                                "duplicate field '{}' in variant '{}'",
                                field_name, variant_name
                            ),
                            Some(parts[0].span),
                        ));
                    }
                    let ref_start = self.type_references.len();
                    match parse_type_with_refs(&parts[1], &mut self.type_references) {
                        Ok(ty) => {
                            let ty = qualify_type_params(&ty, &type_param_names);
                            self.canonicalize_refs(ref_start, &type_param_names);
                            self.validate_data_field_lifetimes(
                                &ty,
                                &lifetimes,
                                parts[1].span,
                                "enum variant",
                            );
                            fields.push(CheckedVariantField {
                                name: Some(field_name.to_owned()),
                                name_span: Some(parts[0].span),
                                ty,
                                span: field_expr.span,
                            });
                        }
                        Err(diagnostic) => self.diagnostics.push(diagnostic),
                    }
                    continue;
                }
                saw_positional = true;
                let ref_start = self.type_references.len();
                match parse_type_with_refs(field_expr, &mut self.type_references) {
                    Ok(ty) => {
                        let ty = qualify_type_params(&ty, &type_param_names);
                        self.canonicalize_refs(ref_start, &type_param_names);
                        self.validate_data_field_lifetimes(
                            &ty,
                            &lifetimes,
                            field_expr.span,
                            "enum variant",
                        );
                        fields.push(CheckedVariantField {
                            name: None,
                            name_span: None,
                            ty,
                            span: field_expr.span,
                        });
                    }
                    Err(diagnostic) => self.diagnostics.push(diagnostic),
                }
            }
            if saw_named && saw_positional {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    format!(
                        "variant '{}' cannot mix named (field Type) and positional fields",
                        variant_name
                    ),
                    Some(variant_expr.span),
                ));
            }
            variants.push(CheckedVariant {
                name: variant_name,
                fields,
                span: variant_expr.span,
                name_span: variant_items[0].span,
            });
        }

        let mut used_type_params = Vec::new();
        for variant in &variants {
            for field in &variant.fields {
                collect_type_param_names(&field.ty, &mut used_type_params);
            }
        }
        for parameter in &type_params {
            if !used_type_params.iter().any(|name| name == &parameter.name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2023",
                        format!(
                            "type parameter '{}' is not used in enum '{}'",
                            parameter.name, name
                        ),
                        Some(parameter.span),
                    )
                    .help("remove the parameter or use it in at least one variant field; Rust rejects unused type parameters on enums"),
                );
            }
        }

        let mut used_lifetimes = Vec::new();
        for variant in &variants {
            for field in &variant.fields {
                crate::types::collect_lifetime_names(&field.ty, &mut used_lifetimes);
            }
        }
        for lt in &lifetimes {
            if !used_lifetimes.iter().any(|used| used == lt) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2023",
                        format!("lifetime parameter '{}' is not used in enum '{}'", lt, name),
                        Some(name_span),
                    )
                    .help("remove the lifetime parameter or use it in at least one variant field; Rust rejects unused lifetime parameters on enums"),
                );
            }
        }

        Some(CheckedEnum {
            name,
            name_span,
            module: self.current_module.clone(),
            public,
            repr,
            extra_derives,
            lifetimes,
            type_params,
            variants,
            span: expression.span,
        })
    }

    fn resolve_signature_assoc_types(&mut self) {
        let trait_keys: Vec<String> = self.traits.keys().cloned().collect();
        for trait_key in trait_keys {
            let Some(trait_def) = self.traits.get(&trait_key).cloned() else {
                continue;
            };
            self.current_module = trait_def.module.clone();
            self.current_imports = self.module_imports(&trait_def.module);
            let saved_bounds = std::mem::replace(
                &mut self.current_type_bounds,
                HashMap::from([("Self".to_owned(), vec![trait_key.clone()])]),
            );
            let mut updated = trait_def;
            for method in &mut updated.methods {
                for param in &mut method.params {
                    param.ty = self.resolve_assoc_type(&param.ty, param.type_span);
                }
                method.return_type = self.resolve_assoc_type(&method.return_type, method.span);
            }
            self.current_type_bounds = saved_bounds;
            self.traits.insert(trait_key, updated);
        }

        let fn_keys: Vec<String> = self.functions.keys().cloned().collect();
        for fn_key in fn_keys {
            let Some(signature) = self.functions.get(&fn_key).cloned() else {
                continue;
            };
            self.current_module = signature.module.clone();
            self.current_imports = self.module_imports(&signature.module);
            let bounds_map: HashMap<String, Vec<String>> = signature
                .type_params
                .iter()
                .map(|param| {
                    (
                        param.name.clone(),
                        param
                            .bounds
                            .iter()
                            .map(|bound| bound.name.clone())
                            .collect(),
                    )
                })
                .collect();
            let saved_bounds = std::mem::replace(&mut self.current_type_bounds, bounds_map);
            let mut updated = signature;
            for param in &mut updated.params {
                param.ty = self.resolve_assoc_type(&param.ty, param.type_span);
            }
            updated.return_type = self.resolve_assoc_type(&updated.return_type, updated.span);
            self.current_type_bounds = saved_bounds;
            self.functions.insert(fn_key, updated);
        }

        // Normalize associated type values inside impls using each entry's
        // own span so nested/missing projection diagnostics point accurately.
        let mut pending_spans: HashMap<(String, String, String), Span> = HashMap::new();
        for pending in &self.pending_impls {
            for assoc in &pending.assoc_types {
                pending_spans.insert(
                    (
                        pending.trait_key.clone(),
                        pending.type_key.clone(),
                        assoc.name.clone(),
                    ),
                    assoc.type_span,
                );
            }
        }
        let assoc_keys: Vec<(String, String, String)> =
            self.impl_assoc_types.keys().cloned().collect();
        for key in assoc_keys {
            if let Some(ty) = self.impl_assoc_types.get(&key).cloned() {
                let span = pending_spans.get(&key).copied().unwrap_or_default();
                let resolved = self.resolve_assoc_type(&ty, span);
                self.impl_assoc_types.insert(key, resolved);
            }
        }
        for pending in &mut self.pending_impls {
            for assoc in &mut pending.assoc_types {
                if let Some(resolved) = self.impl_assoc_types.get(&(
                    pending.trait_key.clone(),
                    pending.type_key.clone(),
                    assoc.name.clone(),
                )) {
                    assoc.ty = resolved.clone();
                }
            }
        }
    }

    fn resolve_assoc_type(&mut self, ty: &Type, span: Span) -> Type {
        self.resolve_assoc_type_depth(ty, span, 0)
    }

    fn resolve_assoc_type_depth(&mut self, ty: &Type, span: Span, depth: usize) -> Type {
        if depth > 16 {
            return ty.clone();
        }
        match ty {
            Type::Vec(inner) => Type::Vec(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::Rc(inner) => Type::Rc(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::RcMut(inner) => Type::RcMut(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::Arc(inner) => Type::Arc(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::ArcMut(inner) => Type::ArcMut(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::Thread(inner) => Type::Thread(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::HashMap(key, value) => Type::HashMap(
                Box::new(self.resolve_assoc_type_depth(key, span, depth + 1)),
                Box::new(self.resolve_assoc_type_depth(value, span, depth + 1)),
            ),
            Type::HashSet(inner) => Type::HashSet(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::PList(inner) => Type::PList(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::PVec(inner) => Type::PVec(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::Array(inner, len) => Type::Array(
                Box::new(self.resolve_assoc_type_depth(inner, span, depth + 1)),
                *len,
            ),
            Type::Tuple(elems) => Type::Tuple(
                elems
                    .iter()
                    .map(|e| self.resolve_assoc_type_depth(e, span, depth + 1))
                    .collect(),
            ),
            Type::PSet(inner) => Type::PSet(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::PMap(k, v) => Type::PMap(
                Box::new(self.resolve_assoc_type_depth(k, span, depth + 1)),
                Box::new(self.resolve_assoc_type_depth(v, span, depth + 1)),
            ),
            Type::Range(inner) => Type::Range(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::Ref { mutable, inner } => Type::Ref {
                mutable: *mutable,
                inner: Box::new(self.resolve_assoc_type_depth(inner, span, depth + 1)),
            },
            Type::Generic { name, args } => Type::Generic {
                name: name.clone(),
                args: args
                    .iter()
                    .map(|arg| self.resolve_assoc_type_depth(arg, span, depth + 1))
                    .collect(),
            },
            Type::Fn { params, ret } => Type::Fn {
                params: params
                    .iter()
                    .map(|param| self.resolve_assoc_type_depth(param, span, depth + 1))
                    .collect(),
                ret: Box::new(self.resolve_assoc_type_depth(ret, span, depth + 1)),
            },
            Type::Assoc {
                base,
                trait_key,
                name,
            } => {
                let resolved_base = self.resolve_assoc_type_depth(base, span, depth + 1);
                let resolved_trait = trait_key
                    .as_deref()
                    .and_then(|tk| self.resolve_trait_key(tk).or_else(|| Some(tk.to_owned())));
                match &resolved_base {
                    Type::Param(param_name) => {
                        if let Some(tk) = resolved_trait {
                            let valid = self.traits.get(&tk).is_some_and(|td| {
                                td.assoc_types.iter().any(|assoc| assoc.name == *name)
                            });
                            if !valid {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2043",
                                    format!(
                                        "trait '{}' does not declare associated type '{}'",
                                        tk, name
                                    ),
                                    Some(span),
                                ));
                            }
                            return Type::Assoc {
                                base: Box::new(resolved_base),
                                trait_key: Some(tk),
                                name: name.clone(),
                            };
                        }
                        let candidates: Vec<String> = self
                            .current_type_bounds
                            .get(param_name)
                            .into_iter()
                            .flatten()
                            .filter(|bound| {
                                self.traits.get(bound.as_str()).is_some_and(|td| {
                                    td.assoc_types.iter().any(|assoc| assoc.name == *name)
                                })
                            })
                            .cloned()
                            .collect();
                        match candidates.as_slice() {
                            [single] => Type::Assoc {
                                base: Box::new(resolved_base),
                                trait_key: Some(single.clone()),
                                name: name.clone(),
                            },
                            [] => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "LST2043",
                                        format!(
                                            "type parameter '{}' has no trait bound declaring associated type '{}'",
                                            param_name, name
                                        ),
                                        Some(span),
                                    )
                                    .help("add the trait bound declaring the associated type to the type parameter"),
                                );
                                Type::Assoc {
                                    base: Box::new(resolved_base),
                                    trait_key: None,
                                    name: name.clone(),
                                }
                            }
                            many => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "LST2043",
                                        format!(
                                            "ambiguous associated type '{}' on type parameter '{}': declared by {}",
                                            name, param_name, many.join(", ")
                                        ),
                                        Some(span),
                                    )
                                    .help(format!(
                                        "disambiguate as (assoc {} Trait {})",
                                        param_name, name
                                    )),
                                );
                                Type::Assoc {
                                    base: Box::new(resolved_base),
                                    trait_key: None,
                                    name: name.clone(),
                                }
                            }
                        }
                    }
                    Type::Struct(type_key) | Type::Generic { name: type_key, .. } => {
                        if let Some(tk) = resolved_trait {
                            if let Some(concrete) = self
                                .impl_assoc_types
                                .get(&(tk.clone(), type_key.clone(), name.clone()))
                                .cloned()
                            {
                                return self.resolve_assoc_type_depth(&concrete, span, depth + 1);
                            }
                            self.diagnostics.push(Diagnostic::error(
                                "LST2042",
                                format!(
                                    "type '{}' does not define associated type '{}' for trait '{}'",
                                    type_key, name, tk
                                ),
                                Some(span),
                            ));
                            return Type::Error;
                        }
                        let matches: Vec<Type> = self
                            .impl_assoc_types
                            .iter()
                            .filter(|((_, tyk, an), _)| tyk == type_key && an == name)
                            .map(|(_, ty)| ty.clone())
                            .collect();
                        match matches.as_slice() {
                            [single] => self.resolve_assoc_type_depth(single, span, depth + 1),
                            [] => {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2042",
                                    format!(
                                        "type '{}' has no trait impl defining associated type '{}'",
                                        type_key, name
                                    ),
                                    Some(span),
                                ));
                                Type::Error
                            }
                            _ => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "LST2042",
                                        format!(
                                            "ambiguous associated type '{}' on type '{}'",
                                            name, type_key
                                        ),
                                        Some(span),
                                    )
                                    .help(format!(
                                        "disambiguate as (assoc {} Trait {})",
                                        type_key, name
                                    )),
                                );
                                Type::Error
                            }
                        }
                    }
                    _ => Type::Assoc {
                        base: Box::new(resolved_base),
                        trait_key: resolved_trait,
                        name: name.clone(),
                    },
                }
            }
            other => other.clone(),
        }
    }

    fn normalize_assoc_type(&self, ty: &Type) -> Type {
        self.normalize_assoc_type_depth(ty, 0)
    }

    fn normalize_assoc_type_depth(&self, ty: &Type, depth: usize) -> Type {
        if depth > 16 {
            return ty.clone();
        }
        match ty {
            Type::Vec(inner) => {
                Type::Vec(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Rc(inner) => {
                Type::Rc(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::RcMut(inner) => {
                Type::RcMut(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Arc(inner) => {
                Type::Arc(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::ArcMut(inner) => {
                Type::ArcMut(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Thread(inner) => {
                Type::Thread(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::HashMap(key, value) => Type::HashMap(
                Box::new(self.normalize_assoc_type_depth(key, depth + 1)),
                Box::new(self.normalize_assoc_type_depth(value, depth + 1)),
            ),
            Type::HashSet(inner) => {
                Type::HashSet(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::PList(inner) => {
                Type::PList(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::PVec(inner) => {
                Type::PVec(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Array(inner, len) => Type::Array(
                Box::new(self.normalize_assoc_type_depth(inner, depth + 1)),
                *len,
            ),
            Type::Tuple(elems) => Type::Tuple(
                elems
                    .iter()
                    .map(|e| self.normalize_assoc_type_depth(e, depth + 1))
                    .collect(),
            ),
            Type::PSet(inner) => {
                Type::PSet(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Iter(inner) => {
                Type::Iter(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Future(inner) => {
                Type::Future(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::PMap(k, v) => Type::PMap(
                Box::new(self.normalize_assoc_type_depth(k, depth + 1)),
                Box::new(self.normalize_assoc_type_depth(v, depth + 1)),
            ),
            Type::Range(inner) => {
                Type::Range(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Ref { mutable, inner } => Type::Ref {
                mutable: *mutable,
                inner: Box::new(self.normalize_assoc_type_depth(inner, depth + 1)),
            },
            Type::Generic { name, args } => Type::Generic {
                name: name.clone(),
                args: args
                    .iter()
                    .map(|arg| self.normalize_assoc_type_depth(arg, depth + 1))
                    .collect(),
            },
            Type::Fn { params, ret } => Type::Fn {
                params: params
                    .iter()
                    .map(|param| self.normalize_assoc_type_depth(param, depth + 1))
                    .collect(),
                ret: Box::new(self.normalize_assoc_type_depth(ret, depth + 1)),
            },
            Type::Assoc {
                base,
                trait_key,
                name,
            } => {
                let norm_base = self.normalize_assoc_type_depth(base, depth + 1);
                if let Type::Struct(type_key) | Type::Generic { name: type_key, .. } = &norm_base {
                    if let Some(tk) = trait_key {
                        if let Some(concrete) =
                            self.impl_assoc_types
                                .get(&(tk.clone(), type_key.clone(), name.clone()))
                        {
                            return self.normalize_assoc_type_depth(concrete, depth + 1);
                        }
                    } else {
                        let matches: Vec<&Type> = self
                            .impl_assoc_types
                            .iter()
                            .filter(|((_, tyk, an), _)| tyk == type_key && an == name)
                            .map(|(_, ty)| ty)
                            .collect();
                        if let [single] = matches.as_slice() {
                            return self.normalize_assoc_type_depth(single, depth + 1);
                        }
                    }
                }
                Type::Assoc {
                    base: Box::new(norm_base),
                    trait_key: trait_key.clone(),
                    name: name.clone(),
                }
            }
            other => other.clone(),
        }
    }

    /// Late validation that every bound on every function signature names a
    /// real trait: builtin derivables or a registered user trait. Runs after
    /// registration so definition order is irrelevant.
    fn validate_bound_names(&mut self) {
        let keys: Vec<String> = self.functions.keys().cloned().collect();
        let root = self.root_module.clone();
        let mut rewrites: Vec<(String, Vec<crate::typed::CheckedTypeParam>)> = Vec::new();
        for fn_key in keys {
            let Some(signature) = self.functions.get(&fn_key).cloned() else {
                continue;
            };
            self.current_module = signature.module.clone();
            let mut rewritten = signature.type_params.clone();
            let mut dirty = false;
            for (param_index, param) in signature.type_params.iter().enumerate() {
                for (bound_index, bound) in param.bounds.iter().enumerate() {
                    if bound.external || is_known_trait(&bound.name) {
                        continue;
                    }
                    let key = canonical_key(&root, &signature.module, &bound.name);
                    let resolved_key = if self.traits.contains_key(&key) {
                        Some(key)
                    } else if self.traits.contains_key(&bound.name) {
                        Some(bound.name.clone())
                    } else {
                        self.current_imports = self
                            .module_imports
                            .get(&signature.module)
                            .cloned()
                            .unwrap_or_default();
                        let mut found = None;
                        if !bound.name.contains('/') {
                            for import in &self.current_imports {
                                let imported = format!("{}/{}", import, bound.name);
                                if self.traits.contains_key(&imported) {
                                    found = Some(imported);
                                    break;
                                }
                            }
                        }
                        found
                    };
                    match resolved_key {
                        Some(resolved) => {
                            rewritten[param_index].bounds[bound_index].name = resolved;
                            dirty = true;
                        }
                        None => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "LST2027",
                                    format!("unknown trait bound '{}'", bound.name),
                                    Some(bound.span),
                                )
                                .help(format!(
                                    "builtin bounds: {}; user traits must be defined with deftrait",
                                    KNOWN_TRAITS.join(", ")
                                )),
                            );
                        }
                    }
                }
            }
            if dirty {
                rewrites.push((fn_key.clone(), rewritten));
            }
        }
        for (key, type_params) in rewrites {
            if let Some(signature) = self.functions.get_mut(&key) {
                signature.type_params = type_params;
            }
        }
    }

    /// Resolve a trait name in the current module context, mirroring
    /// function resolution: unqualified names check the current module then
    /// imports then the root; qualified names are used as given.
    fn resolve_trait_key(&self, name: &str) -> Option<String> {
        let root = &self.root_module;
        let module = &self.current_module;
        let candidate = canonical_key(root, module, name);
        if self.traits.contains_key(&candidate) {
            return Some(candidate);
        }
        if !name.contains('/') {
            let root_key = canonical_key(root, root, name);
            if self.traits.contains_key(&root_key) {
                return Some(root_key);
            }
            for import in &self.current_imports {
                let imported = format!("{}/{}", import, name);
                if self.traits.contains_key(&imported) {
                    return Some(imported);
                }
            }
        }
        if self.traits.contains_key(name) {
            return Some(name.to_owned());
        }
        None
    }

    fn validate_trait_supertraits(&mut self) {
        let keys: Vec<String> = self.traits.keys().cloned().collect();
        let mut updates: Vec<(String, Vec<String>)> = Vec::new();
        for key in keys {
            let Some(td) = self.traits.get(&key).cloned() else {
                continue;
            };
            if td.supertraits.is_empty() {
                continue;
            }
            let saved_module = std::mem::replace(&mut self.current_module, td.module.clone());
            let saved_imports = std::mem::replace(
                &mut self.current_imports,
                self.module_imports
                    .get(&td.module)
                    .cloned()
                    .unwrap_or_default(),
            );
            let mut resolved = Vec::with_capacity(td.supertraits.len());
            for sup in &td.supertraits {
                if let Some(sup_key) = self.resolve_trait_key(sup) {
                    if sup_key == key {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2033",
                            format!("trait '{}' cannot be its own supertrait", td.name),
                            Some(td.span),
                        ));
                    } else {
                        resolved.push(sup_key);
                    }
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2036",
                        format!("unknown supertrait '{}' on trait '{}'", sup, td.name),
                        Some(td.span),
                    ));
                }
            }
            self.current_module = saved_module;
            self.current_imports = saved_imports;
            updates.push((key, resolved));
        }
        for (key, resolved) in updates {
            if let Some(td) = self.traits.get_mut(&key) {
                td.supertraits = resolved;
            }
        }
    }

    fn has_trait_bound_or_super(&self, param_name: &str, trait_key: &str) -> bool {
        let Some(direct) = self.current_type_bounds.get(param_name) else {
            return false;
        };
        let simple = trait_key.rsplit('/').next().unwrap_or(trait_key);
        let mut stack: Vec<String> = direct.clone();
        let mut visited = HashSet::new();
        while let Some(bound) = stack.pop() {
            if !visited.insert(bound.clone()) {
                continue;
            }
            if bound == trait_key || bound == simple || bound.rsplit('/').next() == Some(simple) {
                return true;
            }
            if let Some(td) = self.traits.get(&bound) {
                stack.extend(td.supertraits.iter().cloned());
            } else if let Some(found) = self
                .traits
                .iter()
                .find(|(k, _)| k.rsplit('/').next() == Some(bound.as_str()))
            {
                stack.extend(found.1.supertraits.iter().cloned());
            }
        }
        false
    }

    fn has_impl(&self, trait_key: &str, type_key: &str) -> bool {
        self.impl_registry
            .iter()
            .any(|(tk, tyk, _, _)| tk == trait_key && tyk == type_key)
    }

    fn dyn_ref_matches(&self, actual: &Type, expected: &Type) -> bool {
        match (actual.strip_lifetimes(), expected.strip_lifetimes()) {
            (
                Type::Ref {
                    mutable: am,
                    inner: ai,
                },
                Type::Ref {
                    mutable: em,
                    inner: ei,
                },
            ) if !em || am => match ei.as_ref() {
                Type::DynTrait(trait_name) => {
                    let trait_key = self
                        .resolve_trait_key(trait_name)
                        .unwrap_or_else(|| trait_name.clone());
                    let concrete_key = match ai.as_ref() {
                        Type::Struct(k) => Some(k.as_str()),
                        Type::Generic { name, .. } => Some(name.as_str()),
                        _ => None,
                    };
                    concrete_key.is_some_and(|k| self.has_impl(&trait_key, k))
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn resolve_type_key_in_impl(&self, type_name: &str) -> Option<String> {
        let root = &self.root_module;
        let module = &self.current_module;
        let candidate = canonical_key(root, module, type_name);
        if self.structs.contains_key(&candidate) || self.enums.contains_key(&candidate) {
            return Some(candidate);
        }
        if !type_name.contains('/') {
            let root_key = canonical_key(root, root, type_name);
            if self.structs.contains_key(&root_key) || self.enums.contains_key(&root_key) {
                return Some(root_key);
            }
            for import in &self.current_imports {
                let imported = format!("{}/{}", import, type_name);
                if self.structs.contains_key(&imported) || self.enums.contains_key(&imported) {
                    return Some(imported);
                }
            }
        }
        if self.structs.contains_key(type_name) || self.enums.contains_key(type_name) {
            return Some(type_name.to_owned());
        }
        None
    }

    fn parse_impl_type_head(
        &mut self,
        expr: &Expr,
        type_param_names: &[String],
    ) -> Option<(String, Vec<Type>)> {
        if let Some(name) = expr.as_symbol() {
            let key = self.resolve_type_key_in_impl(name)?;
            return Some((key, Vec::new()));
        }
        let items = expr.as_list()?;
        let head = items.first()?.as_symbol()?;
        let key = self.resolve_type_key_in_impl(head)?;
        let mut args = Vec::with_capacity(items.len() - 1);
        for arg_expr in &items[1..] {
            let ref_start = self.type_references.len();
            match parse_type_with_refs(arg_expr, &mut self.type_references) {
                Ok(ty) => {
                    self.canonicalize_refs(ref_start, type_param_names);
                    let qualified = qualify_type_params(&ty, type_param_names);
                    args.push(canonicalize_type(
                        &qualified,
                        &self.root_module,
                        &self.current_module,
                    ));
                }
                Err(diag) => {
                    self.diagnostics.push(diag);
                    args.push(Type::Error);
                }
            }
        }
        Some((key, args))
    }

    /// Validate an `(impl [(T ...)] Trait|(Trait A...) for Type|(Type A...) ...)`
    /// or inherent `(impl [(T ...)] Type|(Type A...) ...)` form after registration.
    fn validate_impl_form(&mut self, expression: &Expr) {
        let Some(items) = expression.as_list() else {
            return;
        };
        let malformed = |checker: &mut Self| {
            checker.diagnostics.push(
                Diagnostic::error("LST2035", "malformed impl", Some(expression.span))
                    .expected("(impl [(T ...)] TraitName for TypeName (method ...) ...) or (impl [(T ...)] TypeName (method ...) ...)")
            );
        };
        if items.len() < 3 {
            malformed(self);
            return;
        }
        // Detect optional leading type-parameter list `(T (U Bound) ...)`:
        // it is a list whose elements are all bare symbols or 2-item `(T Bound)`
        // lists, and it precedes either `Trait for Type` or `Type (method ...)`.
        let looks_like_type_params = |expr: &Expr| -> bool {
            let Some(list) = expr.as_list() else {
                return false;
            };
            !list.is_empty()
                && list.iter().all(|e| {
                    is_type_param_entry(e) && e.as_symbol().is_some_and(is_type_name)
                        || e.as_list().is_some_and(|p| {
                            p.len() == 2
                                && p[0].as_symbol().is_some_and(is_type_name)
                                && p[1].as_symbol().is_some()
                        })
                })
        };
        let mut cursor = 1usize;
        let impl_type_params = if items.len() >= 4
            && items[1].as_list().is_some()
            && looks_like_type_params(&items[1])
            && (items.get(3).is_some_and(|e| e.is_symbol("for"))
                || items
                    .get(2)
                    .and_then(Expr::as_symbol)
                    .is_some_and(|s| self.resolve_type_key_in_impl(s).is_some())
                || items
                    .get(2)
                    .and_then(Expr::as_list)
                    .and_then(|l| l.first())
                    .and_then(Expr::as_symbol)
                    .is_some_and(|s| self.resolve_type_key_in_impl(s).is_some()))
        {
            cursor = 2;
            self.parse_function_type_params(&items[1]).1
        } else {
            Vec::new()
        };
        let type_param_names: Vec<String> =
            impl_type_params.iter().map(|p| p.name.clone()).collect();
        let is_inherent = items.get(cursor + 1).and_then(Expr::as_symbol) != Some("for");
        let (trait_name, trait_key, trait_args, type_expr_index, body_start) = if is_inherent {
            (String::new(), String::new(), Vec::new(), cursor, cursor + 1)
        } else {
            if items.len() <= cursor + 2 {
                malformed(self);
                return;
            }
            let trait_expr = &items[cursor];
            let (raw_trait_name, trait_arg_exprs): (String, &[Expr]) =
                if let Some(sym) = trait_expr.as_symbol() {
                    (sym.to_owned(), &[])
                } else if let Some(list) = trait_expr.as_list()
                    && let Some(sym) = list.first().and_then(Expr::as_symbol)
                {
                    (sym.to_owned(), &list[1..])
                } else {
                    malformed(self);
                    return;
                };
            let Some(trait_key) = self.resolve_trait_key(&raw_trait_name) else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2036",
                        format!("unknown trait '{}'", raw_trait_name),
                        Some(trait_expr.span),
                    )
                    .help("traits must be defined with deftrait before they can be implemented"),
                );
                return;
            };
            let mut trait_args = Vec::with_capacity(trait_arg_exprs.len());
            for arg_expr in trait_arg_exprs {
                let ref_start = self.type_references.len();
                match parse_type_with_refs(arg_expr, &mut self.type_references) {
                    Ok(ty) => {
                        self.canonicalize_refs(ref_start, &type_param_names);
                        let qualified = qualify_type_params(&ty, &type_param_names);
                        trait_args.push(canonicalize_type(
                            &qualified,
                            &self.root_module,
                            &self.current_module,
                        ));
                    }
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        trait_args.push(Type::Error);
                    }
                }
            }
            (
                raw_trait_name,
                trait_key,
                trait_args,
                cursor + 2,
                cursor + 3,
            )
        };
        let Some((type_key, type_args)) =
            self.parse_impl_type_head(&items[type_expr_index], &type_param_names)
        else {
            self.diagnostics.push(Diagnostic::error(
                "LST2036",
                "unknown or malformed implementing type in impl",
                Some(items[type_expr_index].span),
            ));
            return;
        };
        let type_name = type_key.rsplit('/').next().unwrap_or(&type_key).to_owned();
        let root = self.root_module.clone();
        let module = self.current_module.clone();
        if !is_inherent {
            let pair = (
                trait_key.clone(),
                type_key.clone(),
                trait_args.clone(),
                type_args.clone(),
            );
            if !self.impl_registry.insert(pair) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2038",
                        format!(
                            "duplicate impl of trait '{}' for type '{}'",
                            trait_name, type_name
                        ),
                        Some(expression.span),
                    )
                    .help("each trait instantiation may be implemented at most once per type instantiation"),
                );
                return;
            }
        }
        let mut assoc_types = Vec::new();
        let mut seen_assoc = HashSet::new();
        let mut method_exprs = Vec::new();
        let trait_def = if is_inherent {
            None
        } else {
            self.traits.get(&trait_key).cloned()
        };
        let type_simple = type_key.rsplit('/').next().unwrap_or(&type_key).to_owned();
        for item in &items[body_start..] {
            if item
                .as_list()
                .and_then(|list| list.first())
                .and_then(Expr::as_symbol)
                == Some("type")
            {
                let parts = item.as_list().expect("list checked");
                if parts.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2035",
                            "impl associated type must be (type Name Type)",
                            Some(item.span),
                        )
                        .expected("(type AssocName ConcreteType)"),
                    );
                    continue;
                }
                let Some(assoc_name) = parts[1].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2035",
                        "associated type name must be a symbol",
                        Some(parts[1].span),
                    ));
                    continue;
                };
                let declared_assoc = trait_def
                    .as_ref()
                    .is_some_and(|td| td.assoc_types.iter().any(|assoc| assoc.name == assoc_name));
                if !declared_assoc {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2040",
                            format!(
                                "associated type '{}' is not declared in trait '{}'",
                                assoc_name, trait_name
                            ),
                            Some(parts[1].span),
                        )
                        .help("impls may only define associated types their trait declares"),
                    );
                    continue;
                }
                if !seen_assoc.insert(assoc_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2040",
                        format!("duplicate associated type '{}' in impl", assoc_name),
                        Some(parts[1].span),
                    ));
                    continue;
                }
                let substituted_ty_expr = substitute_self_expr(&parts[2], &type_simple);
                let ref_start = self.type_references.len();
                match parse_type_with_refs(&substituted_ty_expr, &mut self.type_references) {
                    Ok(ty) => {
                        self.canonicalize_refs(ref_start, &[]);
                        let canonical = canonicalize_type(&ty, &root, &module);
                        self.impl_assoc_types.insert(
                            (trait_key.clone(), type_key.clone(), assoc_name.clone()),
                            canonical.clone(),
                        );
                        assoc_types.push(crate::typed::CheckedImplAssocType {
                            name: assoc_name,
                            ty: canonical,
                            name_span: parts[1].span,
                            type_span: parts[2].span,
                            span: item.span,
                        });
                    }
                    Err(diagnostic) => {
                        self.diagnostics.push(diagnostic);
                    }
                }
            } else {
                method_exprs.push(item.clone());
            }
        }
        if let Some(td) = &trait_def {
            for declared_assoc in &td.assoc_types {
                if !seen_assoc.contains(&declared_assoc.name) {
                    if let Some(default_ty) = &declared_assoc.default_type {
                        let resolved_default =
                            substitute_self(default_ty, &Type::Struct(type_key.clone()));
                        self.impl_assoc_types.insert(
                            (
                                trait_key.clone(),
                                type_key.clone(),
                                declared_assoc.name.clone(),
                            ),
                            resolved_default.clone(),
                        );
                        assoc_types.push(crate::typed::CheckedImplAssocType {
                            name: declared_assoc.name.clone(),
                            ty: resolved_default,
                            name_span: declared_assoc.name_span,
                            type_span: declared_assoc.span,
                            span: declared_assoc.span,
                        });
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2039",
                                format!(
                                    "impl of trait '{}' for type '{}' is missing associated type '{}'",
                                    td.name, type_key, declared_assoc.name
                                ),
                                Some(expression.span),
                            )
                            .help("define it with (type Name ConcreteType)"),
                        );
                    }
                }
            }
        }
        if is_inherent {
            for method_expr in &method_exprs {
                if let Some(method_items) = method_expr.as_list()
                    && method_items.len() >= 4
                    && let Some(method_name) = method_items[0].as_symbol().map(str::to_owned)
                {
                    let substituted_form = substitute_self_expr(method_expr, &type_simple);
                    let substituted_items = substituted_form.as_list().expect("list preserved");
                    let mut defn_items = vec![
                        Expr::symbol("defn", method_expr.span),
                        Expr::symbol(&method_name, method_items[0].span),
                        substituted_items[1].clone(),
                        substituted_items[2].clone(),
                    ];
                    defn_items.extend(substituted_items[3..].iter().cloned());
                    let defn_expr =
                        Expr::new(crate::ast::ExprKind::List(defn_items), method_expr.span);
                    if let Some(sig) = self.parse_function_signature(&defn_expr)
                        && self
                            .inherent_methods
                            .insert((type_key.clone(), method_name.clone()), sig)
                            .is_some()
                    {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2040",
                            format!(
                                "duplicate inherent method '{}' on type '{}'",
                                method_name, type_simple
                            ),
                            Some(method_items[0].span),
                        ));
                    }
                }
            }
        }
        self.pending_impls.push(PendingImpl {
            trait_key,
            trait_args,
            type_key,
            type_params: impl_type_params,
            type_args,
            module: self.current_module.clone(),
            assoc_types,
            method_exprs,
            span: expression.span,
        });
    }

    /// Check the method bodies of one pending impl: parse each method as a
    /// function-shaped form, validate its signature against the trait after
    /// substituting `Self` with the implementing type, then run the ordinary
    /// function-body checker. Returns the checked impl for emission.
    fn check_impl_bodies(&mut self, index: usize) -> Option<CheckedImpl> {
        let pending = self.pending_impls.get(index)?.clone();
        let (trait_key, type_key, module, span) = (
            pending.trait_key.clone(),
            pending.type_key.clone(),
            pending.module.clone(),
            pending.span,
        );
        let method_exprs = pending.method_exprs.clone();
        let type_simple = type_key.rsplit('/').next().unwrap_or(&type_key).to_owned();
        let saved_type_params = std::mem::replace(
            &mut self.current_type_params,
            pending.type_params.iter().map(|p| p.name.clone()).collect(),
        );
        let saved_type_bounds = std::mem::replace(
            &mut self.current_type_bounds,
            pending
                .type_params
                .iter()
                .map(|p| {
                    (
                        p.name.clone(),
                        p.bounds.iter().map(|b| b.name.clone()).collect(),
                    )
                })
                .collect(),
        );
        if trait_key.is_empty() {
            let mut methods = Vec::new();
            for method_expr in &method_exprs {
                let Some(method_items) = method_expr.as_list() else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2035",
                        "impl method must be a (name ((param Type) ...) ReturnType body ...) list",
                        Some(method_expr.span),
                    ));
                    continue;
                };
                if method_items.len() < 4 {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2035",
                        "impl method must contain a name, parameter list, return type, and body",
                        Some(method_expr.span),
                    ));
                    continue;
                }
                let Some(method_name) = method_items[0].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2035",
                        "impl method name must be a symbol",
                        Some(method_items[0].span),
                    ));
                    continue;
                };
                let substituted_form = substitute_self_expr(method_expr, &type_simple);
                let substituted_items = substituted_form.as_list().expect("list preserved");
                let mut defn_items = vec![
                    Expr::symbol("defn", method_expr.span),
                    Expr::symbol(&method_name, method_items[0].span),
                    substituted_items[1].clone(),
                    substituted_items[2].clone(),
                ];
                defn_items.extend(substituted_items[3..].iter().cloned());
                let defn_expr = Expr::new(crate::ast::ExprKind::List(defn_items), method_expr.span);
                let Some(signature) = self.parse_function_signature(&defn_expr) else {
                    continue;
                };
                if let Some(checked) = self.check_function(&signature) {
                    methods.push(checked);
                }
            }
            self.current_type_params = saved_type_params;
            self.current_type_bounds = saved_type_bounds;
            return Some(CheckedImpl {
                trait_name: String::new(),
                trait_args: Vec::new(),
                type_name: type_key,
                type_params: pending.type_params,
                type_args: pending.type_args,
                module,
                assoc_types: Vec::new(),
                methods,
                span,
            });
        }
        let Some(trait_def) = self.traits.get(&trait_key).cloned() else {
            self.current_type_params = saved_type_params;
            self.current_type_bounds = saved_type_bounds;
            return None;
        };
        let concrete = if pending.type_args.is_empty() {
            Type::Struct(type_key.clone())
        } else {
            Type::Generic {
                name: type_key.clone(),
                args: pending.type_args.clone(),
            }
        };
        let trait_subst: HashMap<String, Type> = trait_def
            .type_params
            .iter()
            .zip(pending.trait_args.iter())
            .map(|(tp, arg)| (tp.name.clone(), arg.clone()))
            .collect();
        let type_to_expr = |ty: &Type, sp: Span| -> Expr {
            fn go(ty: &Type, sp: Span) -> Expr {
                match ty {
                    Type::Generic { name, args } => {
                        let simple = name.rsplit('/').next().unwrap_or(name);
                        let mut list = vec![Expr::symbol(simple, sp)];
                        for a in args {
                            list.push(go(a, sp));
                        }
                        Expr::new(crate::ast::ExprKind::List(list), sp)
                    }
                    Type::Struct(name) => {
                        let simple = name.rsplit('/').next().unwrap_or(name);
                        Expr::symbol(simple, sp)
                    }
                    Type::Param(name) => Expr::symbol(name, sp),
                    other => Expr::symbol(other.language_name(), sp),
                }
            }
            go(ty, sp)
        };
        let self_ty_expr = type_to_expr(&concrete, span);
        fn subst_self_expr_node(expr: &Expr, replacement: &Expr) -> Expr {
            match &expr.kind {
                crate::ast::ExprKind::Symbol(sym) if sym == "Self" => {
                    let mut cloned = replacement.clone();
                    cloned.span = expr.span;
                    cloned
                }
                crate::ast::ExprKind::List(items) => {
                    let mut out = Expr::new(
                        crate::ast::ExprKind::List(
                            items
                                .iter()
                                .map(|item| subst_self_expr_node(item, replacement))
                                .collect(),
                        ),
                        expr.span,
                    );
                    out.provenance = expr.provenance.clone();
                    out
                }
                _ => expr.clone(),
            }
        }
        let mut methods = Vec::new();
        let mut covered: HashSet<String> = HashSet::new();
        for method_expr in &method_exprs {
            let Some(method_items) = method_expr.as_list() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2035",
                    "impl method must be a (name ((param Type) ...) ReturnType body ...) list",
                    Some(method_expr.span),
                ));
                continue;
            };
            if method_items.len() < 4 {
                self.diagnostics.push(Diagnostic::error(
                    "LST2035",
                    "impl method must contain a name, parameter list, return type, and body",
                    Some(method_expr.span),
                ));
                continue;
            }
            let Some(method_name) = method_items[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2035",
                    "impl method name must be a symbol",
                    Some(method_items[0].span),
                ));
                continue;
            };
            let Some(trait_index) = trait_def
                .methods
                .iter()
                .position(|method| method.name == method_name)
            else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2040",
                        format!(
                            "method '{}' is not declared in trait '{}'",
                            method_name, trait_def.name
                        ),
                        Some(method_items[0].span),
                    )
                    .help("impls may only implement methods their trait declares"),
                );
                continue;
            };
            let declared = &trait_def.methods[trait_index];
            if !covered.insert(method_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2040",
                    format!("duplicate implementation of method '{}'", method_name),
                    Some(method_items[0].span),
                ));
                continue;
            }
            // Build a synthetic defn-shaped expression so the ordinary
            // signature parser and body checker apply unchanged. `Self`
            // names the implementing type inside impl methods, as in Rust;
            // substitute it at the syntax level — value identifiers are
            // lowercase, so a bare Self symbol is unambiguously the type.
            let substituted_form = subst_self_expr_node(method_expr, &self_ty_expr);
            let substituted_items = substituted_form.as_list().expect("list preserved");
            let mut defn_items = vec![
                Expr::symbol("defn", method_expr.span),
                Expr::symbol(&method_name, method_items[0].span),
                substituted_items[1].clone(),
                substituted_items[2].clone(),
            ];
            defn_items.extend(substituted_items[3..].iter().cloned());
            let defn_expr = Expr::new(crate::ast::ExprKind::List(defn_items), method_expr.span);
            let Some(mut signature) = self.parse_function_signature(&defn_expr) else {
                continue;
            };
            // Qualify impl-level generic type parameters inside parsed method
            // signatures (parse_function_signature sees only method-local params).
            let impl_tp_names: Vec<String> =
                pending.type_params.iter().map(|p| p.name.clone()).collect();
            if !impl_tp_names.is_empty() {
                let reparse_ty = |ty: &Type| -> Type {
                    fn dequal(ty: &Type, names: &[String]) -> Type {
                        match ty {
                            Type::Struct(name) => {
                                let simple = name.rsplit('/').next().unwrap_or(name);
                                if names.iter().any(|n| n == simple) {
                                    Type::Param(simple.to_owned())
                                } else {
                                    ty.clone()
                                }
                            }
                            Type::Generic { name, args } => Type::Generic {
                                name: name.clone(),
                                args: args.iter().map(|a| dequal(a, names)).collect(),
                            },
                            Type::Ref { mutable, inner } => Type::Ref {
                                mutable: *mutable,
                                inner: Box::new(dequal(inner, names)),
                            },
                            Type::Vec(inner) => Type::Vec(Box::new(dequal(inner, names))),
                            _ => ty.clone(),
                        }
                    }
                    dequal(ty, &impl_tp_names)
                };
                for param in &mut signature.params {
                    param.ty = reparse_ty(&param.ty);
                }
                signature.return_type = reparse_ty(&signature.return_type);
            }
            // Normalize associated type projections on both sides so impls may
            // write either the concrete type or (assoc Self Item).
            for param in &mut signature.params {
                param.ty = self.normalize_assoc_type(&param.ty);
            }
            signature.return_type = self.normalize_assoc_type(&signature.return_type);
            // Validate agreement with the trait signature after substitution.
            let expected_params: Vec<Type> = declared
                .params
                .iter()
                .map(|param| {
                    let sub_trait = substitute_type(&param.ty, &trait_subst);
                    self.normalize_assoc_type(&substitute_self(&sub_trait, &concrete))
                })
                .collect();
            let actual_params: Vec<Type> = signature
                .params
                .iter()
                .map(|param| param.ty.clone())
                .collect();
            let expected_return = self.normalize_assoc_type(&substitute_self(
                &substitute_type(&declared.return_type, &trait_subst),
                &concrete,
            ));
            if actual_params != expected_params || signature.return_type != expected_return {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2041",
                        format!(
                            "impl method '{}' does not match its trait signature",
                            method_name
                        ),
                        Some(method_expr.span),
                    )
                    .expected(format!(
                        "({}) -> {}",
                        expected_params
                            .iter()
                            .map(|ty| ty.to_string())
                            .collect::<Vec<_>>()
                            .join(", "),
                        expected_return
                    ))
                    .help("with Self substituted by the implementing type, the impl signature must match the trait exactly"),
                );
                continue;
            }
            // Propagate explicit `+ 'static` closure parameter bounds from the
            // trait declaration onto the impl method signature.
            for (p, decl_p) in signature.params.iter_mut().zip(declared.params.iter()) {
                if decl_p.static_fn {
                    p.static_fn = true;
                }
            }
            self.in_impl_method = true;
            let checked = self.check_function(&signature);
            self.in_impl_method = false;
            if let Some(checked) = checked {
                methods.push(checked);
            }
        }
        for declared in &trait_def.methods {
            if !declared.has_default && !covered.contains(&declared.name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2039",
                        format!(
                            "impl of trait '{}' for type '{}' is missing method '{}'",
                            trait_def.name, type_key, declared.name
                        ),
                        Some(span),
                    )
                    .help("every required trait method must be implemented"),
                );
            }
        }
        self.current_type_params = saved_type_params;
        self.current_type_bounds = saved_type_bounds;
        Some(CheckedImpl {
            trait_name: trait_key,
            trait_args: pending.trait_args,
            type_name: type_key,
            type_params: pending.type_params,
            type_args: pending.type_args,
            module,
            assoc_types: pending.assoc_types,
            methods,
            span,
        })
    }

    fn check_trait_default_body(&mut self, index: usize) {
        let pending = self.pending_trait_defaults[index].clone();
        let Some(trait_def) = self.traits.get(&pending.trait_key) else {
            return;
        };
        let Some(method) = trait_def.methods.get(pending.method_index).cloned() else {
            return;
        };
        let mut env = Env::default();
        env.push_scope();
        for param in &method.params {
            let var_id = self.alloc_var_id();
            env.insert(
                param.name.clone(),
                VarInfo {
                    var_id,
                    ty: param.ty.clone(),
                    mutable: false,
                    decl_name_span: None,
                    fn_boxed: false,
                    fn_generic_param: None,
                    local_fn: None,
                    fn_static: false,
                },
            );
        }
        let saved_return = self.current_return.replace(method.return_type.clone());
        let saved_fn_key = self.current_fn_key.take();
        let saved_impl_flag = std::mem::replace(&mut self.in_impl_method, true);
        let saved_stored = std::mem::take(&mut self.stored_fn_params);
        let saved_params =
            std::mem::replace(&mut self.current_type_params, vec!["Self".to_owned()]);
        let saved_bounds = std::mem::replace(
            &mut self.current_type_bounds,
            HashMap::from([("Self".to_owned(), vec![pending.trait_key.clone()])]),
        );
        let saved_loop = std::mem::replace(&mut self.loop_depth, 0);

        let mut body = self.check_sequence(
            &pending.body_exprs,
            &mut env,
            Some(&method.return_type),
            pending.span,
        );
        unify_or_report(
            &mut self.diagnostics,
            &body.ty,
            &method.return_type,
            body.span,
            "default trait method result",
        );
        force_type(&mut body, &method.return_type);
        default_inference(&mut body);

        self.current_return = saved_return;
        self.current_fn_key = saved_fn_key;
        self.in_impl_method = saved_impl_flag;
        self.stored_fn_params = saved_stored;
        self.current_type_params = saved_params;
        self.current_type_bounds = saved_bounds;
        self.loop_depth = saved_loop;

        if let Some(trait_def) = self.traits.get_mut(&pending.trait_key)
            && let Some(target) = trait_def.methods.get_mut(pending.method_index)
        {
            target.default_body = Some(body);
        }
    }

    /// Parse `(deftrait Name (method ((param Type) ...) ReturnType [body ...]) ...)`.
    /// `Self` is the only type parameter in scope; every method must take a
    /// `Self` receiver as its first parameter.
    fn parse_trait(
        &mut self,
        expression: &Expr,
    ) -> Option<(CheckedTrait, Vec<PendingTraitDefault>)> {
        let items = expression.as_list()?;
        let public = items.get(1).and_then(Expr::as_symbol) == Some("pub");
        let base = if public { 1 } else { 0 };
        if items.len() < 3 + base {
            self.diagnostics.push(
                Diagnostic::error("LST2033", "malformed deftrait", Some(expression.span))
                    .expected(
                        "(deftrait Name (method ((param Type) ...) ReturnType [body ...]) ...)",
                    )
                    .help("a trait requires at least one method declaration"),
            );
            return None;
        }
        let (name, name_span, trait_type_params) = if let Some(sym) = items[1 + base].as_symbol() {
            (sym.to_owned(), items[1 + base].span, Vec::new())
        } else if let Some(list) = items[1 + base].as_list()
            && !list.is_empty()
            && let Some(sym) = list[0].as_symbol()
        {
            let mut tps = Vec::new();
            for tp_expr in &list[1..] {
                if let Some(tp_name) = tp_expr.as_symbol() {
                    tps.push(CheckedTypeParam {
                        name: tp_name.to_owned(),
                        bounds: Vec::new(),
                        span: tp_expr.span,
                    });
                } else if let Some(parts) = tp_expr.as_list()
                    && parts.len() == 2
                    && let Some(tp_name) = parts[0].as_symbol()
                    && let Some(bound_name) = parts[1].as_symbol()
                {
                    tps.push(CheckedTypeParam {
                        name: tp_name.to_owned(),
                        bounds: vec![crate::typed::CheckedBound {
                            name: bound_name.to_owned(),
                            span: parts[1].span,
                            external: false,
                        }],
                        span: tp_expr.span,
                    });
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2033",
                        "malformed trait type parameter",
                        Some(tp_expr.span),
                    ));
                }
            }
            (sym.to_owned(), list[0].span, tps)
        } else {
            self.diagnostics.push(Diagnostic::error(
                "LST2033",
                "trait name must be a symbol or (Name T ...)",
                items.get(1 + base).map(|item| item.span),
            ));
            return None;
        };
        if !is_type_name(&name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2033",
                    format!("invalid trait name '{}'", name),
                    Some(name_span),
                )
                .help("use ASCII UpperCamelCase, as for struct and enum names"),
            );
            return None;
        }
        let mut supertraits = Vec::new();
        let mut assoc_types = Vec::new();
        let mut seen_assoc = HashSet::new();
        let mut methods = Vec::new();
        let mut defaults = Vec::new();
        let mut seen_methods = HashSet::new();
        let mut scope_params = vec!["Self".to_owned()];
        scope_params.extend(trait_type_params.iter().map(|tp| tp.name.clone()));
        let saved_params = std::mem::replace(&mut self.current_type_params, scope_params);
        for method_expr in &items[2 + base..] {
            let Some(method_items) = method_expr.as_list() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    "trait item must be (super ...), (type Name [Default]), or (name ((param Type) ...) ReturnType [body ...])",
                    Some(method_expr.span),
                ));
                continue;
            };
            if method_items.first().and_then(Expr::as_symbol) == Some("super") {
                for sup in &method_items[1..] {
                    if let Some(sup_name) = sup.as_symbol() {
                        supertraits.push(sup_name.to_owned());
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2033",
                            "supertrait name must be a symbol",
                            Some(sup.span),
                        ));
                    }
                }
                continue;
            }
            if method_items.first().and_then(Expr::as_symbol) == Some("type") {
                if method_items.len() != 2 && method_items.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2033",
                            "trait associated type must be (type Name) or (type Name DefaultType)",
                            Some(method_expr.span),
                        )
                        .expected("(type AssocName [DefaultType])"),
                    );
                    continue;
                }
                let Some(assoc_name) = method_items[1].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2033",
                        "associated type name must be a symbol",
                        Some(method_items[1].span),
                    ));
                    continue;
                };
                if !is_type_name(&assoc_name) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2033",
                            format!("invalid associated type name '{}'", assoc_name),
                            Some(method_items[1].span),
                        )
                        .help("use ASCII UpperCamelCase, as for struct and enum names"),
                    );
                    continue;
                }
                if !seen_assoc.insert(assoc_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2033",
                        format!(
                            "duplicate associated type '{}' in trait '{}'",
                            assoc_name, name
                        ),
                        Some(method_items[1].span),
                    ));
                    continue;
                }
                let default_type = if let Some(def_expr) = method_items.get(2) {
                    let ref_start = self.type_references.len();
                    match parse_type_with_refs(def_expr, &mut self.type_references) {
                        Ok(ty) => {
                            let scope = self.current_type_params.clone();
                            self.canonicalize_refs(ref_start, &scope);
                            let qualified = qualify_type_params(&ty, &scope);
                            Some(canonicalize_type(
                                &qualified,
                                &self.root_module,
                                &self.current_module,
                            ))
                        }
                        Err(diag) => {
                            self.diagnostics.push(diag);
                            None
                        }
                    }
                } else {
                    None
                };
                assoc_types.push(crate::typed::CheckedTraitAssocType {
                    name: assoc_name,
                    default_type,
                    name_span: method_items[1].span,
                    span: method_expr.span,
                });
                continue;
            }
            if method_items.len() < 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2033",
                        "trait method requires a name, parameter list, and return type",
                        Some(method_expr.span),
                    )
                    .expected("(method-name ((param Type) ...) ReturnType [body ...])")
                    .help(
                        "omit the body for a required method, or supply one for a default method",
                    ),
                );
                continue;
            }
            let Some(method_name) = method_items[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    "trait method name must be a symbol",
                    Some(method_items[0].span),
                ));
                continue;
            };
            if !is_value_ident(&method_name) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    format!("invalid trait method name '{}'", method_name),
                    Some(method_items[0].span),
                ));
            }
            if !seen_methods.insert(method_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    format!("duplicate method '{}' in trait '{}'", method_name, name),
                    Some(method_items[0].span),
                ));
                continue;
            }
            let params = self.parse_trait_method_params(&method_items[1], &name);
            let ref_start = self.type_references.len();
            let return_type =
                match parse_type_with_refs(&method_items[2], &mut self.type_references) {
                    Ok(ty) => {
                        let scope = self.current_type_params.clone();
                        self.canonicalize_refs(ref_start, &scope);
                        let qualified = qualify_type_params(&ty, &scope);
                        let root = self.root_module.clone();
                        let module = self.current_module.clone();
                        Some(canonicalize_type(&qualified, &root, &module))
                    }
                    Err(diagnostic) => {
                        self.diagnostics.push(diagnostic);
                        None
                    }
                };
            if let (Some(params), Some(return_type)) = (params, return_type) {
                let has_default = method_items.len() >= 4;
                let method_index = methods.len();
                methods.push(CheckedTraitMethod {
                    name: method_name,
                    name_span: method_items[0].span,
                    params,
                    return_type,
                    has_default,
                    default_body: None,
                    span: method_expr.span,
                });
                if has_default {
                    let trait_key = canonical_key(&self.root_module, &self.current_module, &name);
                    defaults.push(PendingTraitDefault {
                        trait_key,
                        method_index,
                        module: self.current_module.clone(),
                        body_exprs: method_items[3..].to_vec(),
                        span: method_expr.span,
                    });
                }
            }
        }
        self.current_type_params = saved_params;
        if methods.is_empty() && assoc_types.is_empty() {
            return None;
        }
        Some((
            CheckedTrait {
                name,
                name_span,
                module: self.current_module.clone(),
                public,
                type_params: trait_type_params,
                supertraits,
                assoc_types,
                methods,
                span: expression.span,
            },
            defaults,
        ))
    }

    /// Parse a trait method parameter list with `Self` in scope, enforcing
    /// the receiver rule: at least one parameter, the first of type exactly
    /// `Self`, `(ref Self)`, or `(mutref Self)`.
    fn parse_trait_method_params(
        &mut self,
        expression: &Expr,
        trait_name: &str,
    ) -> Option<Vec<CheckedParam>> {
        let Some(param_items) = expression.as_list() else {
            self.diagnostics.push(Diagnostic::error(
                "LST2033",
                "trait method parameters must form a list",
                Some(expression.span),
            ));
            return None;
        };
        if param_items.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2034",
                    format!("trait method in '{}' requires a receiver parameter", trait_name),
                    Some(expression.span),
                )
                .help("the first parameter of every trait method must have type Self, (ref Self), or (mutref Self); trait methods dispatch on their receiver"),
            );
            return None;
        }
        let mut params = Vec::new();
        let mut seen = HashSet::new();
        for param_expr in param_items {
            let Some(parts) = param_expr.as_list() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    "parameter must be a (name Type) list",
                    Some(param_expr.span),
                ));
                continue;
            };
            let is_static = parts.len() == 3 && parts[2].is_symbol("static");
            if parts.len() != 2 && !is_static {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    "parameter must contain a name and a type (optionally followed by static)",
                    Some(param_expr.span),
                ));
                continue;
            }
            let Some(param_name) = parts[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    "parameter name must be a symbol",
                    Some(parts[0].span),
                ));
                continue;
            };
            if !seen.insert(param_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2009",
                    format!("duplicate parameter '{}'", param_name),
                    Some(parts[0].span),
                ));
                continue;
            }
            let ref_start = self.type_references.len();
            match parse_type_with_refs(&parts[1], &mut self.type_references) {
                Ok(ty) => {
                    let scope = self.current_type_params.clone();
                    self.canonicalize_refs(ref_start, &scope);
                    let qualified = qualify_type_params(&ty, &scope);
                    let root = self.root_module.clone();
                    let module = self.current_module.clone();
                    params.push(CheckedParam {
                        name: param_name,
                        var_id: 0,
                        name_span: parts[0].span,
                        type_span: parts[1].span,
                        ty: canonicalize_type(&qualified, &root, &module),
                        span: param_expr.span,
                        static_fn: is_static,
                    });
                }
                Err(diagnostic) => self.diagnostics.push(diagnostic),
            }
        }
        if let Some(first) = params.first() {
            let receiver_ok = match &first.ty {
                Type::Param(name) => name == "Self",
                Type::Ref { inner, .. } => {
                    matches!(inner.as_ref(), Type::Param(name) if name == "Self")
                }
                _ => false,
            };
            if !receiver_ok {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2034",
                        format!(
                            "first parameter of a trait method must be the receiver, of type Self, (ref Self), or (mutref Self); found {}",
                            first.ty
                        ),
                        Some(first.span),
                    )
                    .help("trait methods dispatch statically on their first parameter's type"),
                );
            }
        }
        if params.len() == param_items.len() {
            Some(params)
        } else {
            None
        }
    }

    fn parse_defgen(&mut self, expression: &Expr) -> Option<FunctionSig> {
        let items = expression.as_list()?;
        if items.len() < 5 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed defgen", Some(expression.span))
                    .expected("(defgen pub? name [(T ...)] ((param Type) ...) ElemType body ...)"),
            );
            return None;
        }
        // Synthesize a `defn` header so generics, lifetimes, trait bounds,
        // `pub`, and parameter validation are shared with ordinary functions.
        let mut defn_items = Vec::with_capacity(items.len());
        defn_items.push(Expr::symbol("defn", items[0].span));
        defn_items.extend_from_slice(&items[1..]);
        let mut defn_expr = Expr::new(ExprKind::List(defn_items), expression.span);
        defn_expr.provenance = expression.provenance.clone();
        let (mut sig, wrappers) = self.parse_defn_with_defaults(&defn_expr)?;
        if !wrappers.is_empty() || sig.rest_elem_type.is_some() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "defgen does not support default or rest parameters",
                    Some(expression.span),
                )
                .help("declare one generator per arity"),
            );
        }
        let elem_ty = sig.return_type.clone();
        sig.gen_elem_type = Some(elem_ty.clone());
        sig.return_type = Type::Iter(Box::new(elem_ty));
        Some(sig)
    }

    fn parse_deftest(&mut self, expression: &Expr) -> Option<FunctionSig> {
        let items = expression.as_list()?;
        if items.len() < 3 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed deftest", Some(expression.span))
                    .expected("(deftest name body ...)"),
            );
            return None;
        }
        let Some(name) = items[1].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "test name must be a symbol", Some(items[1].span))
                    .expected("a lowercase snake_case or kebab-case identifier"),
            );
            return None;
        };
        if !is_value_ident(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid test identifier '{}'", name),
                Some(items[1].span),
            ));
        }
        Some(FunctionSig {
            name,
            name_span: items[1].span,
            module: self.current_module.clone(),
            public: false,
            lifetimes: Vec::new(),
            type_params: Vec::new(),
            params: Vec::new(),
            rest_elem_type: None,
            return_type: Type::Unit,
            body: items[2..].to_vec(),
            extern_spec: None,
            export_kind: None,
            async_fn: false,
            overload_group: None,
            overload_wrapper: false,
            is_test: true,
            gen_elem_type: None,
            declared_effects: None,
            span: expression.span,
        })
    }

    fn parse_function_signature(&mut self, expression: &Expr) -> Option<FunctionSig> {
        self.parse_defn_with_defaults(expression)
            .map(|(sig, _)| sig)
    }

    fn parse_defn_with_defaults(
        &mut self,
        expression: &Expr,
    ) -> Option<(FunctionSig, Vec<FunctionSig>)> {
        let items = expression.as_list()?;
        let public = items.get(1).and_then(Expr::as_symbol) == Some("pub");
        let base = if public { 1 } else { 0 };
        // The type-parameter list follows the name. Entries are bare
        // UpperCamelCase symbols or bounded (T Trait...) forms; either way
        // the head is capitalized, which function parameters (lowercase
        // value identifiers) never are.
        let type_param_entry = |entry: &Expr| {
            entry
                .as_symbol()
                .is_some_and(|s| is_type_name(s) || crate::types::is_lifetime_token(s))
                || entry.as_list().is_some_and(|entry_items| {
                    !entry_items.is_empty() && entry_items[0].as_symbol().is_some_and(is_type_name)
                })
        };
        let has_type_params =
            items
                .get(2 + base)
                .and_then(Expr::as_list)
                .is_some_and(|parameters| {
                    !parameters.is_empty() && parameters.iter().all(type_param_entry)
                });
        let param_index = if has_type_params { 3 + base } else { 2 + base };
        let return_index = param_index + 1;
        let body_index = return_index + 1;
        if items.len() <= body_index {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed defn", Some(expression.span))
                    .expected("(defn name ((param Type) ...) ReturnType body ...) or (defn name (T ...) ((param Type) ...) ReturnType body ...)")
                    .help("even a parameterless function requires the empty parameter list: (defn main () unit ...)"),
            );
            return None;
        }
        let Some(name) = items[1 + base].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "function name must be a symbol",
                    items.get(1 + base).map(|item| item.span),
                )
                .expected("a lowercase snake-case or kebab-case identifier"),
            );
            return None;
        };
        if !is_value_ident(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid function identifier '{}'", name),
                Some(items[1 + base].span),
            ));
        }

        let (lifetimes, type_params) = if has_type_params {
            self.parse_function_type_params(&items[2 + base])
        } else {
            (Vec::new(), Vec::new())
        };
        let type_param_names = type_params
            .iter()
            .map(|param| param.name.clone())
            .collect::<Vec<_>>();

        let Some(param_items) = items[param_index].as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "function parameters must form a list",
                    Some(items[param_index].span),
                )
                .expected("((param Type) ...)"),
            );
            return None;
        };
        let mut params = Vec::new();
        let mut defaults: Vec<(usize, Expr)> = Vec::new();
        let mut rest_elem_type: Option<Type> = None;
        let mut saw_optional = false;
        let mut saw_rest = false;
        let mut seen = HashSet::new();
        for param_expr in param_items {
            let Some(parts) = param_expr.as_list() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "parameter must be a (name Type), (name Type default), or (& name (vec T)) list",
                    Some(param_expr.span),
                ));
                continue;
            };
            let is_rest = parts.first().is_some_and(|p| p.is_symbol("&"));
            if is_rest {
                if saw_rest {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2003",
                        "function may declare at most one rest parameter",
                        Some(param_expr.span),
                    ));
                    continue;
                }
                if parts.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2003",
                            "rest parameter must be (& name (vec T))",
                            Some(param_expr.span),
                        )
                        .expected("(& name (vec T))"),
                    );
                    continue;
                }
                let Some(param_name) = parts[1].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2003",
                        "rest parameter name must be a symbol",
                        Some(parts[1].span),
                    ));
                    continue;
                };
                if !is_value_ident(&param_name) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2008",
                        format!("invalid parameter identifier '{}'", param_name),
                        Some(parts[1].span),
                    ));
                }
                if !seen.insert(param_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2010",
                        format!("duplicate parameter '{}'", param_name),
                        Some(parts[1].span),
                    ));
                }
                let ref_start = self.type_references.len();
                match parse_type_with_refs(&parts[2], &mut self.type_references) {
                    Ok(ty) => {
                        self.canonicalize_refs(ref_start, &type_param_names);
                        let qualified = qualify_type_params(&ty, &type_param_names);
                        let root = self.root_module.clone();
                        let module = self.current_module.clone();
                        let canonical_ty = canonicalize_type(&qualified, &root, &module);
                        match &canonical_ty {
                            Type::Vec(elem) => rest_elem_type = Some(*elem.clone()),
                            _ => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "LST3004",
                                        format!(
                                            "rest parameter '{}' must have type (vec T), found {}",
                                            param_name, canonical_ty
                                        ),
                                        Some(parts[2].span),
                                    )
                                    .expected("(vec T)")
                                    .actual(canonical_ty.to_string()),
                                );
                            }
                        }
                        saw_rest = true;
                        params.push(CheckedParam {
                            name: param_name,
                            var_id: 0,
                            ty: canonical_ty,
                            span: param_expr.span,
                            name_span: parts[1].span,
                            type_span: parts[2].span,
                            static_fn: false,
                        });
                    }
                    Err(diagnostic) => self.diagnostics.push(diagnostic),
                }
                continue;
            }
            if saw_rest {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "rest parameter must be the last parameter",
                    Some(param_expr.span),
                ));
                continue;
            }
            if parts.len() != 2 && parts.len() != 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "parameter must be (name Type), (name Type default), or (& name (vec T))",
                        Some(param_expr.span),
                    )
                    .expected("(name Type), (name Type default), or (& name (vec T))"),
                );
                continue;
            }
            if parts.len() == 2 && saw_optional {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "required parameter cannot follow an optional parameter",
                    Some(param_expr.span),
                ));
            }
            let Some(param_name) = parts[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "parameter name must be a symbol",
                    Some(parts[0].span),
                ));
                continue;
            };
            if !is_value_ident(&param_name) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2008",
                    format!("invalid parameter identifier '{}'", param_name),
                    Some(parts[0].span),
                ));
            }
            if !seen.insert(param_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2010",
                    format!("duplicate parameter '{}'", param_name),
                    Some(parts[0].span),
                ));
            }
            let ref_start = self.type_references.len();
            match parse_type_with_refs(&parts[1], &mut self.type_references) {
                Ok(ty) => {
                    let param_index_in_fn = params.len();
                    if parts.len() == 3 {
                        saw_optional = true;
                        defaults.push((param_index_in_fn, parts[2].clone()));
                    }
                    params.push(CheckedParam {
                        name: param_name,
                        var_id: 0,
                        ty: {
                            self.canonicalize_refs(ref_start, &type_param_names);
                            let qualified = qualify_type_params(&ty, &type_param_names);
                            let root = self.root_module.clone();
                            let module = self.current_module.clone();
                            canonicalize_type(&qualified, &root, &module)
                        },
                        span: param_expr.span,
                        name_span: parts[0].span,
                        type_span: parts[1].span,
                        static_fn: false,
                    });
                }
                Err(diagnostic) => self.diagnostics.push(diagnostic),
            }
        }

        let ref_start = self.type_references.len();
        let return_type =
            match parse_type_with_refs(&items[return_index], &mut self.type_references) {
                Ok(ty) => {
                    self.canonicalize_refs(ref_start, &type_param_names);
                    let qualified = qualify_type_params(&ty, &type_param_names);
                    let root = self.root_module.clone();
                    let module = self.current_module.clone();
                    canonicalize_type(&qualified, &root, &module)
                }
                Err(diagnostic) => {
                    self.diagnostics.push(diagnostic);
                    Type::Error
                }
            };
        let mut signature_type_params = Vec::new();
        for param in &params {
            collect_type_param_names(&param.ty, &mut signature_type_params);
        }
        collect_type_param_names(&return_type, &mut signature_type_params);
        for parameter in &type_params {
            if !signature_type_params
                .iter()
                .any(|name| name == &parameter.name)
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2026",
                        format!(
                            "type parameter '{}' does not occur in the signature of function '{}'",
                            parameter.name, name
                        ),
                        Some(parameter.span),
                    )
                    .help("remove it or use it in a parameter/return type; unused function type parameters cannot be inferred at call sites"),
                );
            }
        }
        let fixed_count = params.len() - usize::from(rest_elem_type.is_some());
        let mut wrappers = Vec::new();
        if !defaults.is_empty() {
            let required_count = fixed_count.saturating_sub(defaults.len());
            for arity in required_count..fixed_count {
                let default_expr = defaults
                    .iter()
                    .find(|(idx, _)| *idx == arity)
                    .map(|(_, expr)| expr.clone());
                let Some(default_expr) = default_expr else {
                    continue;
                };
                let wrapper_params: Vec<CheckedParam> = params[..arity].to_vec();
                let next_name = if arity + 1 == fixed_count {
                    name.clone()
                } else {
                    format!("{}_arity_{}", name, arity + 1)
                };
                let mut call_items = Vec::with_capacity(arity + 2);
                call_items.push(Expr::symbol(next_name, items[1 + base].span));
                for param in &wrapper_params {
                    call_items.push(Expr::symbol(param.name.clone(), param.name_span));
                }
                call_items.push(default_expr.clone());
                let call_expr = Expr::new(ExprKind::List(call_items), default_expr.span);
                wrappers.push(FunctionSig {
                    name: format!("{}_arity_{}", name, arity),
                    name_span: items[1 + base].span,
                    module: self.current_module.clone(),
                    public,
                    lifetimes: lifetimes.clone(),
                    type_params: type_params.clone(),
                    params: wrapper_params,
                    rest_elem_type: None,
                    return_type: return_type.clone(),
                    body: vec![call_expr],
                    extern_spec: None,
                    export_kind: None,
                    async_fn: false,
                    overload_group: Some((name.clone(), arity)),
                    overload_wrapper: true,
                    is_test: false,
                    gen_elem_type: None,
                    declared_effects: None,
                    span: default_expr.span,
                });
            }
        }
        let mut declared_effects: Option<u8> = None;
        let mut body_start = body_index;
        if let Some(clause) = items.get(body_index).and_then(Expr::as_list)
            && clause.first().and_then(Expr::as_symbol) == Some("effects")
        {
            let mut bits = crate::effects::EFFECT_PURE;
            for eff in &clause[1..] {
                if let Some(eff_name) = eff.as_symbol()
                    && let Some(flag) = crate::effects::parse_effect_name(eff_name)
                {
                    bits |= flag;
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3044",
                            "unknown effect in (effects ...) clause",
                            Some(eff.span),
                        )
                        .expected("pure, io, fs, net, thread, or gpu"),
                    );
                }
            }
            declared_effects = Some(bits);
            body_start = body_index + 1;
            if items.len() <= body_start {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "defn with (effects ...) requires a body expression",
                    Some(expression.span),
                ));
                return None;
            }
        }
        Some((
            FunctionSig {
                name,
                name_span: items[1 + base].span,
                module: self.current_module.clone(),
                public,
                lifetimes,
                type_params,
                params,
                rest_elem_type,
                return_type,
                body: items[body_start..].to_vec(),
                extern_spec: None,
                export_kind: None,
                async_fn: false,
                overload_group: None,
                overload_wrapper: false,
                is_test: false,
                gen_elem_type: None,
                declared_effects,
                span: expression.span,
            },
            wrappers,
        ))
    }

    fn is_multi_arity_clause(expr: &Expr) -> bool {
        expr.as_list().is_some_and(|clause| {
            clause.len() >= 3
                && clause[0].as_list().is_some_and(|params| {
                    params.is_empty()
                        || params
                            .iter()
                            .all(|p| p.as_list().is_some_and(|pp| pp.len() == 2))
                })
        })
    }

    fn try_parse_multi_arity_defn(&mut self, expression: &Expr) -> Option<Vec<FunctionSig>> {
        let items = expression.as_list()?;
        let public = items.get(1).and_then(Expr::as_symbol) == Some("pub");
        let base = usize::from(public);
        if items.len() < 3 + base || !Self::is_multi_arity_clause(&items[2 + base]) {
            return None;
        }
        let Some(base_name) = items[1 + base].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "function name must be a symbol",
                    Some(items[1 + base].span),
                )
                .expected("a lowercase snake-case or kebab-case identifier"),
            );
            return Some(Vec::new());
        };
        if !is_value_ident(&base_name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid function identifier '{}'", base_name),
                Some(items[1 + base].span),
            ));
        }
        let name_span = items[1 + base].span;
        let mut clauses = Vec::new();
        for clause_expr in &items[2 + base..] {
            let Some(clause_items) = clause_expr.as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "multi-arity defn clause must be (((param Type) ...) ReturnType body ...)",
                        Some(clause_expr.span),
                    )
                    .expected("(((param Type) ...) ReturnType body ...)"),
                );
                continue;
            };
            if clause_items.len() < 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "multi-arity defn clause requires parameters, return type, and body",
                        Some(clause_expr.span),
                    )
                    .expected("(((param Type) ...) ReturnType body ...)"),
                );
                continue;
            }
            let Some(param_items) = clause_items[0].as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "clause parameters must form a list",
                        Some(clause_items[0].span),
                    )
                    .expected("((param Type) ...)"),
                );
                continue;
            };
            let mut params = Vec::new();
            let mut seen = HashSet::new();
            for param_expr in param_items {
                let Some(parts) = param_expr.as_list() else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2003",
                        "parameter must be a (name Type) list",
                        Some(param_expr.span),
                    ));
                    continue;
                };
                if parts.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2003",
                            "parameter must contain exactly a name and a type",
                            Some(param_expr.span),
                        )
                        .expected("(name Type)"),
                    );
                    continue;
                }
                let Some(param_name) = parts[0].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2003",
                        "parameter name must be a symbol",
                        Some(parts[0].span),
                    ));
                    continue;
                };
                if !is_value_ident(&param_name) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2008",
                        format!("invalid parameter identifier '{}'", param_name),
                        Some(parts[0].span),
                    ));
                }
                if !seen.insert(param_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2010",
                        format!("duplicate parameter '{}'", param_name),
                        Some(parts[0].span),
                    ));
                }
                let ref_start = self.type_references.len();
                match parse_type_with_refs(&parts[1], &mut self.type_references) {
                    Ok(ty) => {
                        self.canonicalize_refs(ref_start, &[]);
                        let root = self.root_module.clone();
                        let module = self.current_module.clone();
                        params.push(CheckedParam {
                            name: param_name,
                            var_id: 0,
                            ty: canonicalize_type(&ty, &root, &module),
                            span: param_expr.span,
                            name_span: parts[0].span,
                            type_span: parts[1].span,
                            static_fn: false,
                        });
                    }
                    Err(diagnostic) => self.diagnostics.push(diagnostic),
                }
            }
            let ref_start = self.type_references.len();
            let return_type =
                match parse_type_with_refs(&clause_items[1], &mut self.type_references) {
                    Ok(ty) => {
                        self.canonicalize_refs(ref_start, &[]);
                        let root = self.root_module.clone();
                        let module = self.current_module.clone();
                        canonicalize_type(&ty, &root, &module)
                    }
                    Err(diagnostic) => {
                        self.diagnostics.push(diagnostic);
                        Type::Error
                    }
                };
            let arity = params.len();
            clauses.push(FunctionSig {
                name: format!("{}_arity_{}", base_name, arity),
                name_span,
                module: self.current_module.clone(),
                public,
                lifetimes: Vec::new(),
                type_params: Vec::new(),
                params,
                rest_elem_type: None,
                return_type,
                body: clause_items[2..].to_vec(),
                extern_spec: None,
                export_kind: None,
                async_fn: false,
                overload_group: Some((base_name.clone(), arity)),
                overload_wrapper: false,
                is_test: false,
                gen_elem_type: None,
                declared_effects: None,
                span: clause_expr.span,
            });
        }
        Some(clauses)
    }

    /// `(defextern [pub] name [(T ...)] target ((param Type) ...) ReturnType)`
    /// where `target` is `"rust::path"`, `(callback "rust::path")`,
    /// `(method "name")`, `(async "rust::path")`, `(js "name")`, or
    /// `(c "name")`. The declaration normalizes into a synthetic `defn`
    /// (same spans, `pass` body, no rest/default) so parameter, type
    /// parameter, and lifetime handling stays identical to `defn`.
    fn parse_extern_signature(&mut self, expression: &Expr) -> Option<FunctionSig> {
        let items = expression.as_list()?;
        let public = items.get(1).and_then(Expr::as_symbol) == Some("pub");
        let name_index = 1 + usize::from(public);
        if items.len() < name_index + 4 {
            self.diagnostics.push(
                Diagnostic::error("LST2050", "malformed defextern", Some(expression.span))
                    .expected(
                        "(defextern pub? name \"rust::path\" ((param Type) ...) ReturnType) or (defextern pub? name (callback|method|async|js|c \"name\") ((param Type) ...) ReturnType)",
                    ),
            );
            return None;
        }
        let Some(name) = items
            .get(name_index)
            .and_then(Expr::as_symbol)
            .map(str::to_owned)
        else {
            self.diagnostics.push(Diagnostic::error(
                "LST2003",
                "defextern name must be a symbol",
                items.get(name_index).map(|item| item.span),
            ));
            return None;
        };
        if !is_value_ident(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid function identifier '{}'", name),
                Some(items[name_index].span),
            ));
        }
        let has_type_params = items
            .get(name_index + 1)
            .and_then(Expr::as_list)
            .is_some_and(|entries| !entries.is_empty() && entries.iter().all(is_type_param_entry));
        let target_index = name_index + 1 + usize::from(has_type_params);
        let params_index = target_index + 1;
        let return_index = target_index + 2;
        if items.len() != return_index + 1 {
            self.diagnostics.push(
                Diagnostic::error("LST2050", "malformed defextern", Some(expression.span))
                    .expected(
                        "(defextern pub? name [(T ...)] target ((param Type) ...) ReturnType)",
                    ),
            );
            return None;
        }
        let spec_expr = &items[target_index];
        let (kind, target, callback) = match &spec_expr.kind {
            ExprKind::String(path) => {
                if !valid_rust_path(path) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2050",
                            format!("invalid Rust path '{}' in defextern", path),
                            Some(spec_expr.span),
                        )
                        .expected("a '::'-separated Rust item path such as \"my_crate::add\""),
                    );
                    return None;
                }
                (ExternKind::Rust, path.clone(), false)
            }
            ExprKind::List(spec_items) if spec_items.len() == 2 => {
                let Some(tag) = spec_items[0].as_symbol() else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2050",
                            "defextern target specifier must start with callback, method, async, js, or c",
                            Some(spec_items[0].span),
                        )
                        .expected("(callback \"path\"), (method \"name\"), (async \"path\"), (js \"name\"), or (c \"name\")"),
                    );
                    return None;
                };
                let ExprKind::String(spec_name) = &spec_items[1].kind else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2050",
                        "defextern target specifier name must be a string literal",
                        Some(spec_items[1].span),
                    ));
                    return None;
                };
                match tag {
                    "callback" | "async" => {
                        if !valid_rust_path(spec_name) {
                            self.diagnostics.push(Diagnostic::error(
                                "LST2050",
                                format!("invalid Rust path '{}' in defextern", spec_name),
                                Some(spec_items[1].span),
                            ));
                            return None;
                        }
                        (
                            if tag == "callback" {
                                ExternKind::Rust
                            } else {
                                ExternKind::Async
                            },
                            spec_name.clone(),
                            tag == "callback",
                        )
                    }
                    "method" => {
                        if !is_rust_ident(spec_name) {
                            self.diagnostics.push(Diagnostic::error(
                                "LST2050",
                                format!("invalid method name '{}' in defextern", spec_name),
                                Some(spec_items[1].span),
                            ));
                            return None;
                        }
                        (ExternKind::Method, spec_name.clone(), false)
                    }
                    "js" => {
                        if !valid_js_name(spec_name) {
                            self.diagnostics.push(Diagnostic::error(
                                "LST2050",
                                format!("invalid JS name '{}' in defextern", spec_name),
                                Some(spec_items[1].span),
                            ));
                            return None;
                        }
                        (ExternKind::Js, spec_name.clone(), false)
                    }
                    "c" => {
                        if !valid_c_name(spec_name) {
                            self.diagnostics.push(Diagnostic::error(
                                "LST2050",
                                format!("invalid C name '{}' in defextern", spec_name),
                                Some(spec_items[1].span),
                            ));
                            return None;
                        }
                        (ExternKind::C, spec_name.clone(), false)
                    }
                    _ => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2050",
                                format!("unknown defextern target specifier '{}'", tag),
                                Some(spec_items[0].span),
                            )
                            .expected("callback, method, async, js, or c"),
                        );
                        return None;
                    }
                }
            }
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2050",
                        "defextern target must be a string Rust path or a (callback|method|async|js|c \"name\") specifier",
                        Some(spec_expr.span),
                    )
                    .expected("\"rust::path\" or (js \"name\") etc."),
                );
                return None;
            }
        };

        // Normalize into a synthetic defn so signature parsing is shared.
        let mut defn_items = Vec::with_capacity(items.len());
        defn_items.push(Expr::symbol("defn", items[0].span));
        if public {
            defn_items.push(Expr::symbol("pub", items[1].span));
        }
        defn_items.push(items[name_index].clone());
        if has_type_params {
            defn_items.push(items[name_index + 1].clone());
        }
        defn_items.push(items[params_index].clone());
        defn_items.push(items[return_index].clone());
        defn_items.push(Expr::symbol("pass", items[return_index].span));
        let mut defn_expr = Expr::new(ExprKind::List(defn_items), expression.span);
        defn_expr.provenance = expression.provenance.clone();
        let (mut signature, wrappers) = self.parse_defn_with_defaults(&defn_expr)?;
        if !wrappers.is_empty() || signature.rest_elem_type.is_some() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2050",
                    "defextern does not support default or rest parameters",
                    Some(expression.span),
                )
                .help("declare one defextern per arity instead"),
            );
        }
        if matches!(kind, ExternKind::Js | ExternKind::C) {
            if !signature.type_params.is_empty() || !signature.lifetimes.is_empty() {
                self.diagnostics.push(Diagnostic::error(
                    "LST2050",
                    "js/c externs must be concrete: no type or lifetime parameters",
                    Some(expression.span),
                ));
            }
            for param in &signature.params {
                if !ffi_scalar_type(&param.ty) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2050",
                        format!(
                            "js/c extern parameter '{}' must be i32, u32, f32, f64, or unit, found {}",
                            param.name, param.ty
                        ),
                        Some(param.type_span),
                    ));
                }
            }
            if !ffi_scalar_type(&signature.return_type) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2050",
                    format!(
                        "js/c extern return type must be i32, u32, f32, f64, or unit, found {}",
                        signature.return_type
                    ),
                    Some(items[return_index].span),
                ));
            }
            if kind == ExternKind::Js && self.browser_abi != BrowserAbi::Bindgen {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2050",
                        "js externs require the wasm-bindgen browser target",
                        Some(spec_expr.span),
                    )
                    .help("build with --web and a manifest that depends on wasm-bindgen"),
                );
            }
        }
        if kind == ExternKind::Method && signature.params.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "LST2050",
                "method extern requires a receiver parameter",
                Some(expression.span),
            ));
        }
        signature.extern_spec = Some(ExternSpec { kind, target });
        signature.async_fn = matches!(
            signature.extern_spec.as_ref().map(|s| &s.kind),
            Some(ExternKind::Async)
        );
        if callback {
            for param in &mut signature.params {
                if matches!(param.ty.strip_lifetimes(), Type::Fn { .. }) {
                    param.static_fn = true;
                }
            }
        }
        Some(signature)
    }

    /// `(defasync [pub] name [(T ...)] ((param Type) ...) ReturnType body ...)`.
    /// Normalizes into a `defn` signature; the body checks against
    /// `ReturnType` while callers observe `(future ReturnType)`.
    fn parse_defasync(&mut self, expression: &Expr) -> Option<FunctionSig> {
        let items = expression.as_list()?;
        if items.len() < 5 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed defasync", Some(expression.span))
                    .expected("(defasync pub? name ((param Type) ...) ReturnType body ...)"),
            );
            return None;
        }
        let mut defn_items = Vec::with_capacity(items.len());
        defn_items.push(Expr::symbol("defn", items[0].span));
        defn_items.extend_from_slice(&items[1..]);
        let mut defn_expr = Expr::new(ExprKind::List(defn_items), expression.span);
        defn_expr.provenance = expression.provenance.clone();
        let (mut signature, wrappers) = self.parse_defn_with_defaults(&defn_expr)?;
        if !wrappers.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "defasync does not support default parameters",
                    Some(expression.span),
                )
                .help("declare one defasync per arity instead"),
            );
        }
        signature.async_fn = true;
        Some(signature)
    }

    /// `(defexport js|c name [(T ...)] ((param Type) ...) ReturnType body ...)`.
    /// Publishes the function through a foreign ABI in addition to normal
    /// Lust visibility; restricted to the concrete scalar set.
    fn parse_defexport(&mut self, expression: &Expr) -> Option<FunctionSig> {
        let items = expression.as_list()?;
        let kind = match items.get(1).and_then(Expr::as_symbol) {
            Some("js") => ExportKind::Js,
            Some("c") => ExportKind::C,
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2050",
                        "defexport requires a js or c ABI",
                        items.get(1).map(|item| item.span).or(Some(expression.span)),
                    )
                    .expected("(defexport js name ...) or (defexport c name ...)"),
                );
                return None;
            }
        };
        let name_index = 2;
        if items.len() < name_index + 4 {
            self.diagnostics.push(
                Diagnostic::error("LST2050", "malformed defexport", Some(expression.span))
                    .expected("(defexport js|c name ((param Type) ...) ReturnType body ...)"),
            );
            return None;
        }
        let has_type_params = items
            .get(name_index + 1)
            .and_then(Expr::as_list)
            .is_some_and(|entries| !entries.is_empty() && entries.iter().all(is_type_param_entry));
        let params_index = name_index + 1 + usize::from(has_type_params);
        // Synthesize `(defn name [(T ...)] params ret body ...)`; the js/c
        // tag is consumed here so signature parsing stays shared.
        let mut defn_items = Vec::with_capacity(items.len());
        defn_items.push(Expr::symbol("defn", items[0].span));
        defn_items.push(items[name_index].clone());
        if has_type_params {
            defn_items.push(items[name_index + 1].clone());
        }
        defn_items.extend_from_slice(&items[params_index..]);
        let mut defn_expr = Expr::new(ExprKind::List(defn_items), expression.span);
        defn_expr.provenance = expression.provenance.clone();
        let (mut signature, wrappers) = self.parse_defn_with_defaults(&defn_expr)?;
        if !wrappers.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2050",
                    "defexport does not support default parameters",
                    Some(expression.span),
                )
                .help("declare one defexport per arity instead"),
            );
        }
        if !signature.type_params.is_empty() || !signature.lifetimes.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "LST2050",
                "defexport must be concrete: no type or lifetime parameters",
                Some(expression.span),
            ));
        }
        // Defer exact type validation to `validate_defexport_signatures` so
        // `deftype` aliases and `#[repr(C)]` structs declared later in the
        // module graph are already resolved.
        if kind == ExportKind::Js && self.browser_abi != BrowserAbi::Bindgen {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2050",
                    "js exports require the wasm-bindgen browser target",
                    Some(items[1].span),
                )
                .help("build with --web and a manifest that depends on wasm-bindgen"),
            );
        }
        signature.export_kind = Some(kind);
        signature.public = true;
        Some(signature)
    }

    fn validate_defexport_signatures(&mut self) {
        struct ExportInfo {
            kind: ExportKind,
            params: Vec<(String, Type, Span)>,
            ret: Type,
            span: Span,
        }
        let exports: Vec<ExportInfo> = self
            .functions
            .values()
            .filter_map(|sig| {
                sig.export_kind.map(|kind| ExportInfo {
                    kind,
                    params: sig
                        .params
                        .iter()
                        .map(|p| (p.name.clone(), p.ty.clone(), p.type_span))
                        .collect(),
                    ret: sig.return_type.clone(),
                    span: sig.span,
                })
            })
            .collect();
        for ExportInfo {
            kind,
            params,
            ret,
            span,
        } in exports
        {
            let is_c_repr_struct = |ty: &Type| match ty.strip_lifetimes() {
                Type::Struct(name) => self.structs.get(&name).is_some_and(|s| {
                    s.repr.is_some() && s.type_params.is_empty() && s.lifetimes.is_empty()
                }),
                _ => false,
            };
            match kind {
                ExportKind::Js => {
                    for (name, ty, pspan) in params {
                        if !js_export_type_ok(&ty, true) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "LST2050",
                                    format!(
                                        "defexport js parameter '{}' must be a numeric scalar, bool, char, unit, str, string, or scalar (vec T), found {}",
                                        name, ty
                                    ),
                                    Some(pspan),
                                ),
                            );
                        }
                    }
                    if !js_export_type_ok(&ret, false) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2050",
                                format!(
                                    "defexport js return type must be a numeric scalar, bool, char, unit, string, or scalar (vec T), found {}",
                                    ret
                                ),
                                Some(span),
                            )
                            .help("borrowed str cannot be returned from js exports; return owned string"),
                        );
                    }
                }
                ExportKind::C => {
                    for (name, ty, pspan) in params {
                        if !c_export_scalar_ok(&ty) && !is_c_repr_struct(&ty) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "LST2050",
                                    format!(
                                        "defexport c parameter '{}' must be a scalar, bool, unit, or concrete (repr C)/(repr transparent) struct, found {}",
                                        name, ty
                                    ),
                                    Some(pspan),
                                )
                                .help("extern \"C\" has no stable ABI for string/vec; use a (repr C) struct or defexport js"),
                            );
                        }
                    }
                    if !c_export_scalar_ok(&ret) && !is_c_repr_struct(&ret) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2050",
                                format!(
                                    "defexport c return type must be a scalar, bool, unit, or concrete (repr C)/(repr transparent) struct, found {}",
                                    ret
                                ),
                                Some(span),
                            )
                            .help("extern \"C\" has no stable ABI for string/vec; use a (repr C) struct or defexport js"),
                        );
                    }
                }
            }
        }
    }

    fn parse_deftype(&mut self, expression: &Expr) -> Option<crate::typed::CheckedTypeAlias> {
        let items = expression.as_list()?;
        if items.len() < 3 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed deftype", Some(expression.span))
                    .expected("(deftype pub? Name target) or (deftype pub? (Name T ...) target)"),
            );
            return None;
        }
        let public = items[1].is_symbol("pub");
        let head_index = if public { 2 } else { 1 };
        if items.len() != head_index + 2 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed deftype", Some(expression.span))
                    .expected("(deftype pub? Name target) or (deftype pub? (Name T ...) target)"),
            );
            return None;
        }
        let (name, name_span, type_params) = if let Some(head_items) = items[head_index].as_list() {
            if head_items.len() < 2 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "parameterized deftype requires a name and at least one type parameter",
                        Some(items[head_index].span),
                    )
                    .expected("(deftype (Name T ...) target)"),
                );
                return None;
            }
            let Some(name) = head_items[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2007",
                    "deftype name must be a symbol",
                    Some(head_items[0].span),
                ));
                return None;
            };
            let mut params = Vec::new();
            let mut seen = HashSet::new();
            for p in &head_items[1..] {
                let Some(sym) = p.as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2019",
                        "deftype type parameter must be a symbol",
                        Some(p.span),
                    ));
                    continue;
                };
                if !is_type_name(&sym) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2019",
                        format!("invalid type parameter '{}'", sym),
                        Some(p.span),
                    ));
                    continue;
                }
                if !seen.insert(sym.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2020",
                        format!("duplicate type parameter '{}'", sym),
                        Some(p.span),
                    ));
                    continue;
                }
                params.push(sym);
            }
            (name, head_items[0].span, params)
        } else if let Some(name) = items[head_index].as_symbol().map(str::to_owned) {
            (name, items[head_index].span, Vec::new())
        } else {
            self.diagnostics.push(Diagnostic::error(
                "LST2007",
                "deftype name must be a symbol or (Name T ...)",
                Some(items[head_index].span),
            ));
            return None;
        };
        if !is_type_name(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2007",
                format!("type alias name '{}' must be UpperCamelCase", name),
                Some(name_span),
            ));
            return None;
        }
        let ref_start = self.type_references.len();
        let raw_target =
            match parse_type_with_refs(&items[head_index + 1], &mut self.type_references) {
                Ok(ty) => ty,
                Err(diag) => {
                    self.diagnostics.push(diag);
                    return None;
                }
            };
        self.canonicalize_refs(ref_start, &type_params);
        let target = canonicalize_type(
            &qualify_type_params(&raw_target, &type_params),
            &self.root_module,
            &self.current_module,
        );
        Some(crate::typed::CheckedTypeAlias {
            name,
            module: self.current_module.clone(),
            public,
            type_params,
            target,
            span: expression.span,
            name_span,
        })
    }

    fn parse_defconst(&mut self, expression: &Expr) -> Option<(crate::typed::CheckedConst, Expr)> {
        let items = expression.as_list()?;
        if items.len() < 4 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed defconst", Some(expression.span))
                    .expected("(defconst pub? name Type expr)"),
            );
            return None;
        }
        let public = items[1].is_symbol("pub");
        let name_index = if public { 2 } else { 1 };
        if items.len() != name_index + 3 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed defconst", Some(expression.span))
                    .expected("(defconst pub? name Type expr)"),
            );
            return None;
        }
        let Some(name) = items[name_index].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                "defconst name must be a symbol",
                Some(items[name_index].span),
            ));
            return None;
        };
        if !is_value_ident(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid constant name '{}'", name),
                Some(items[name_index].span),
            ));
            return None;
        }
        let ref_start = self.type_references.len();
        let raw_ty = match parse_type_with_refs(&items[name_index + 1], &mut self.type_references) {
            Ok(ty) => ty,
            Err(diag) => {
                self.diagnostics.push(diag);
                return None;
            }
        };
        self.canonicalize_refs(ref_start, &[]);
        let ty = canonicalize_type(&raw_ty, &self.root_module, &self.current_module);
        let const_def = crate::typed::CheckedConst {
            name,
            module: self.current_module.clone(),
            public,
            ty,
            value: TypedExpr::error(items[name_index + 2].span),
            span: expression.span,
            name_span: items[name_index].span,
        };
        Some((const_def, items[name_index + 2].clone()))
    }

    fn resolve_type_aliases(&mut self) {
        if self.type_aliases.is_empty() {
            return;
        }
        let keys: Vec<String> = {
            let mut k: Vec<String> = self.type_aliases.keys().cloned().collect();
            k.sort();
            k
        };
        for key in &keys {
            let (target, span) = {
                let alias = &self.type_aliases[key];
                (alias.target.clone(), alias.span)
            };
            let mut visiting = HashSet::new();
            visiting.insert(key.clone());
            let (expanded, _) = self.expand_alias_type_rec(&target, span, &mut visiting, false);
            if let Some(alias) = self.type_aliases.get_mut(key) {
                alias.target = expanded;
            }
        }
        let expand_quiet = |this: &mut Self, ty: &Type, span: Span| -> Type {
            let mut visiting = HashSet::new();
            this.expand_alias_type_rec(ty, span, &mut visiting, false).0
        };
        let struct_keys: Vec<String> = self.structs.keys().cloned().collect();
        for key in struct_keys {
            let fields: Vec<(usize, Type, Span)> = self.structs[&key]
                .fields
                .iter()
                .enumerate()
                .map(|(i, f)| (i, f.ty.clone(), f.name_span))
                .collect();
            let updates: Vec<(usize, Type)> = fields
                .into_iter()
                .map(|(i, ty, span)| (i, expand_quiet(self, &ty, span)))
                .collect();
            if let Some(s) = self.structs.get_mut(&key) {
                for (i, ty) in updates {
                    s.fields[i].ty = ty;
                }
            }
        }
        let enum_keys: Vec<String> = self.enums.keys().cloned().collect();
        for key in enum_keys {
            let fields: Vec<(usize, usize, Type, Span)> = self.enums[&key]
                .variants
                .iter()
                .enumerate()
                .flat_map(|(vi, v)| {
                    v.fields
                        .iter()
                        .enumerate()
                        .map(move |(fi, f)| (vi, fi, f.ty.clone(), f.span))
                })
                .collect();
            let updates: Vec<(usize, usize, Type)> = fields
                .into_iter()
                .map(|(vi, fi, ty, span)| (vi, fi, expand_quiet(self, &ty, span)))
                .collect();
            if let Some(e) = self.enums.get_mut(&key) {
                for (vi, fi, ty) in updates {
                    e.variants[vi].fields[fi].ty = ty;
                }
            }
        }
        let fn_keys: Vec<String> = self.functions.keys().cloned().collect();
        for key in fn_keys {
            let (params, ret, ret_span, gen_elem) = {
                let f = &self.functions[&key];
                (
                    f.params
                        .iter()
                        .map(|p| (p.ty.clone(), p.type_span))
                        .collect::<Vec<_>>(),
                    f.return_type.clone(),
                    f.span,
                    f.gen_elem_type.clone(),
                )
            };
            let new_params: Vec<Type> = params
                .into_iter()
                .map(|(ty, span)| expand_quiet(self, &ty, span))
                .collect();
            let new_ret = expand_quiet(self, &ret, ret_span);
            let new_gen = gen_elem.map(|ty| expand_quiet(self, &ty, ret_span));
            if let Some(f) = self.functions.get_mut(&key) {
                for (i, ty) in new_params.into_iter().enumerate() {
                    f.params[i].ty = ty;
                }
                f.return_type = new_ret;
                f.gen_elem_type = new_gen;
            }
        }
        let const_keys: Vec<String> = self.consts.keys().cloned().collect();
        for key in const_keys {
            let (ty, span) = {
                let c = &self.consts[&key];
                (c.ty.clone(), c.span)
            };
            let new_ty = expand_quiet(self, &ty, span);
            if let Some(c) = self.consts.get_mut(&key) {
                c.ty = new_ty;
            }
        }
    }

    fn expand_type_aliases_in(&mut self, ty: &Type, span: Span) -> (Type, bool) {
        if self.type_aliases.is_empty() {
            return (ty.clone(), false);
        }
        let mut visiting = HashSet::new();
        self.expand_alias_type_rec(ty, span, &mut visiting, true)
    }

    fn expand_alias_type_rec(
        &mut self,
        ty: &Type,
        span: Span,
        visiting: &mut HashSet<String>,
        check_visibility: bool,
    ) -> (Type, bool) {
        match ty {
            Type::Struct(name) => {
                if let Some(alias) = self.type_aliases.get(name).cloned() {
                    if check_visibility {
                        self.check_alias_visibility(&alias, name, span);
                    }
                    if !alias.type_params.is_empty() {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2022",
                            format!(
                                "generic type alias '{}' requires {} type argument(s)",
                                alias.name,
                                alias.type_params.len()
                            ),
                            Some(span),
                        ));
                        return (Type::Error, true);
                    }
                    if !visiting.insert(name.clone()) {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2018",
                            format!("cyclic type alias '{}'", alias.name),
                            Some(span),
                        ));
                        return (Type::Error, true);
                    }
                    let (expanded, _) =
                        self.expand_alias_type_rec(&alias.target, span, visiting, false);
                    visiting.remove(name);
                    return (expanded, true);
                }
                (ty.clone(), false)
            }
            Type::Generic { name, args } => {
                let mut changed = false;
                let expanded_args: Vec<Type> = args
                    .iter()
                    .map(|a| {
                        let (ea, c) =
                            self.expand_alias_type_rec(a, span, visiting, check_visibility);
                        changed |= c;
                        ea
                    })
                    .collect();
                if let Some(alias) = self.type_aliases.get(name).cloned() {
                    if check_visibility {
                        self.check_alias_visibility(&alias, name, span);
                    }
                    if expanded_args.len() != alias.type_params.len() {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2021",
                            format!(
                                "type alias '{}' expects {} type argument(s), found {}",
                                alias.name,
                                alias.type_params.len(),
                                expanded_args.len()
                            ),
                            Some(span),
                        ));
                        return (Type::Error, true);
                    }
                    if !visiting.insert(name.clone()) {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2018",
                            format!("cyclic type alias '{}'", alias.name),
                            Some(span),
                        ));
                        return (Type::Error, true);
                    }
                    let mut subs = HashMap::new();
                    for (param, arg) in alias.type_params.iter().zip(expanded_args.iter()) {
                        subs.insert(param.clone(), arg.clone());
                    }
                    let substituted = substitute_type(&alias.target, &subs);
                    let (expanded, _) =
                        self.expand_alias_type_rec(&substituted, span, visiting, false);
                    visiting.remove(name);
                    return (expanded, true);
                }
                (
                    Type::Generic {
                        name: name.clone(),
                        args: expanded_args,
                    },
                    changed,
                )
            }
            Type::Vec(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Vec(Box::new(i)), c)
            }
            Type::Array(inner, len) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Array(Box::new(i), *len), c)
            }
            Type::Tuple(elems) => {
                let mut changed = false;
                let ne = elems
                    .iter()
                    .map(|e| {
                        let (ee, c) =
                            self.expand_alias_type_rec(e, span, visiting, check_visibility);
                        changed |= c;
                        ee
                    })
                    .collect();
                (Type::Tuple(ne), changed)
            }
            Type::Rc(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Rc(Box::new(i)), c)
            }
            Type::RcMut(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::RcMut(Box::new(i)), c)
            }
            Type::Arc(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Arc(Box::new(i)), c)
            }
            Type::ArcMut(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::ArcMut(Box::new(i)), c)
            }
            Type::Thread(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Thread(Box::new(i)), c)
            }
            Type::HashSet(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::HashSet(Box::new(i)), c)
            }
            Type::PList(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::PList(Box::new(i)), c)
            }
            Type::PVec(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::PVec(Box::new(i)), c)
            }
            Type::PSet(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::PSet(Box::new(i)), c)
            }
            Type::Iter(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Iter(Box::new(i)), c)
            }
            Type::Future(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Future(Box::new(i)), c)
            }
            Type::HashMap(k, v) => {
                let (nk, c1) = self.expand_alias_type_rec(k, span, visiting, check_visibility);
                let (nv, c2) = self.expand_alias_type_rec(v, span, visiting, check_visibility);
                (Type::HashMap(Box::new(nk), Box::new(nv)), c1 || c2)
            }
            Type::PMap(k, v) => {
                let (nk, c1) = self.expand_alias_type_rec(k, span, visiting, check_visibility);
                let (nv, c2) = self.expand_alias_type_rec(v, span, visiting, check_visibility);
                (Type::PMap(Box::new(nk), Box::new(nv)), c1 || c2)
            }
            Type::Ref { mutable, inner } => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (
                    Type::Ref {
                        mutable: *mutable,
                        inner: Box::new(i),
                    },
                    c,
                )
            }
            Type::Lifetime { lifetime, inner } => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (
                    Type::Lifetime {
                        lifetime: lifetime.clone(),
                        inner: Box::new(i),
                    },
                    c,
                )
            }
            Type::Fn { params, ret } => {
                let mut changed = false;
                let np: Vec<Type> = params
                    .iter()
                    .map(|p| {
                        let (ep, c) =
                            self.expand_alias_type_rec(p, span, visiting, check_visibility);
                        changed |= c;
                        ep
                    })
                    .collect();
                let (nr, c) = self.expand_alias_type_rec(ret, span, visiting, check_visibility);
                (
                    Type::Fn {
                        params: np,
                        ret: Box::new(nr),
                    },
                    changed || c,
                )
            }
            _ => (ty.clone(), false),
        }
    }

    fn check_alias_visibility(
        &mut self,
        alias: &crate::typed::CheckedTypeAlias,
        key: &str,
        span: Span,
    ) {
        if alias.module == self.current_module || self.current_module.is_empty() {
            return;
        }
        if !self.current_imports.iter().any(|imp| imp == &alias.module) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST6007",
                    format!("module '{}' is not declared in this file", alias.module),
                    Some(span),
                )
                .help(format!(
                    "add (mod {}) at top level to reference '{}'",
                    alias.module, key
                )),
            );
        } else if !alias.public {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST6008",
                    format!(
                        "type alias '{}' is private to module '{}'",
                        key, alias.module
                    ),
                    Some(span),
                )
                .help("mark the alias pub: (deftype pub Name ...)"),
            );
        }
    }

    fn try_resolve_const_value(&mut self, name: &str, span: Span) -> Option<TypedExpr> {
        let key = if let Some((module, simple)) = name.rsplit_once('/') {
            if !crate::types::is_module_name(module) || !is_value_ident(simple) {
                return None;
            }
            if module == self.current_module {
                canonical_key(&self.root_module, &self.current_module, simple)
            } else if self.current_imports.iter().any(|imp| imp == module) {
                canonical_key(&self.root_module, module, simple)
            } else {
                return None;
            }
        } else {
            canonical_key(&self.root_module, &self.current_module, name)
        };
        let const_def = self.consts.get(&key)?.clone();
        if const_def.module != self.current_module
            && !self.current_module.is_empty()
            && !const_def.public
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST6008",
                    format!(
                        "constant '{}' is private to module '{}'",
                        name, const_def.module
                    ),
                    Some(span),
                )
                .help("mark the constant pub: (defconst pub name Type expr)"),
            );
            return Some(TypedExpr::error(span));
        }
        Some(TypedExpr {
            kind: TypedExprKind::Const(key),
            ty: const_def.ty,
            span,
        })
    }

    /// `(defopaque [pub] Name "rust::path")` registers `Name` as an opaque
    /// alias for an externally-defined Rust type: no fields, generics,
    /// derives, or constructors — just a non-constructible `type` alias that
    /// still works in `impl` blocks and type positions.
    fn parse_opaque(&mut self, expression: &Expr) -> Option<CheckedStruct> {
        let items = expression.as_list()?;
        let public = items.get(1).and_then(Expr::as_symbol) == Some("pub");
        let name_index = 1 + usize::from(public);
        if items.len() != name_index + 2 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed defopaque", Some(expression.span))
                    .expected("(defopaque pub? Name \"rust::path\")"),
            );
            return None;
        }
        let Some(name) = items[name_index].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST2003",
                "defopaque name must be a symbol",
                Some(items[name_index].span),
            ));
            return None;
        };
        if !is_type_name(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid type identifier '{}'", name),
                Some(items[name_index].span),
            ));
            return None;
        }
        let ExprKind::String(path) = &items[name_index + 1].kind else {
            self.diagnostics.push(Diagnostic::error(
                "LST2003",
                "defopaque target must be a string literal Rust path",
                Some(items[name_index + 1].span),
            ));
            return None;
        };
        if !valid_rust_path(path) {
            self.diagnostics.push(Diagnostic::error(
                "LST2050",
                format!("invalid Rust path '{}' in defopaque", path),
                Some(items[name_index + 1].span),
            ));
            return None;
        }
        Some(CheckedStruct {
            name,
            name_span: items[name_index].span,
            module: self.current_module.clone(),
            public,
            repr: None,
            extra_derives: Vec::new(),
            lifetimes: Vec::new(),
            type_params: Vec::new(),
            fields: Vec::new(),
            opaque_path: Some(path.clone()),
            span: expression.span,
        })
    }

    fn validate_sized_type_cycles(&mut self) {
        let mut edges: HashMap<String, Vec<(String, Span)>> = HashMap::new();
        for struct_def in self.structs.values() {
            let owner_key = canonical_key(&self.root_module, &struct_def.module, &struct_def.name);
            for field in &struct_def.fields {
                if let Some((target, _)) = field.ty.named_parts() {
                    edges
                        .entry(owner_key.clone())
                        .or_default()
                        .push((target.to_owned(), field.span));
                }
            }
        }
        for enum_def in self.enums.values() {
            for variant in &enum_def.variants {
                for field in &variant.fields {
                    if let Some((target, _)) = field.ty.named_parts() {
                        edges
                            .entry(enum_def.name.clone())
                            .or_default()
                            .push((target.to_owned(), field.span));
                    }
                }
            }
        }

        let mut states = HashMap::new();
        let mut path = Vec::new();
        let mut nodes = edges.keys().cloned().collect::<Vec<_>>();
        nodes.sort();
        for node in nodes {
            if !states.contains_key(&node) {
                visit_type_node(&node, &edges, &mut states, &mut path, &mut self.diagnostics);
            }
        }
    }

    fn validate_type_parameter_shadowing(&mut self) {
        let type_names: HashSet<String> = self
            .structs
            .keys()
            .chain(self.enums.keys())
            .cloned()
            .collect();
        let mut diagnostics = Vec::new();
        let validate_parameters =
            |owner: &str,
             owner_module: &str,
             parameters: &[CheckedTypeParam],
             diagnostics: &mut Vec<Diagnostic>| {
                for parameter in parameters {
                    let shadowed = canonical_key(&self.root_module, owner_module, &parameter.name);
                    if type_names.contains(&shadowed) {
                        diagnostics.push(
                        Diagnostic::error(
                            "LST2024",
                            format!(
                                "type parameter '{}' shadows a user-defined type",
                                parameter.name
                            ),
                            Some(parameter.span),
                        )
                        .actual(owner.to_owned())
                        .help("rename the type parameter; shadowing user-defined types is rejected in v0 to keep type applications unambiguous"),
                    );
                    }
                }
            };
        let mut owners = self
            .structs
            .values()
            .map(|definition| {
                (
                    definition.name.clone(),
                    definition.module.clone(),
                    definition.type_params.clone(),
                    definition.span.start,
                )
            })
            .chain(self.enums.values().map(|definition| {
                (
                    definition.name.clone(),
                    definition.module.clone(),
                    definition.type_params.clone(),
                    definition.span.start,
                )
            }))
            .chain(self.functions.values().map(|definition| {
                (
                    definition.name.clone(),
                    definition.module.clone(),
                    definition.type_params.clone(),
                    definition.span.start,
                )
            }))
            .collect::<Vec<_>>();
        owners.sort_by_key(|owner| owner.3);
        for (owner, owner_module, type_params, _) in owners {
            let mut batch = Vec::new();
            validate_parameters(&owner, &owner_module, &type_params, &mut batch);
            self.stamp_batch(&owner_module, &mut batch);
            diagnostics.extend(batch);
        }
        self.diagnostics.extend(diagnostics);
    }

    fn validate_struct_references(&mut self) {
        let mut diagnostics = Vec::new();
        let mut struct_defs = self.structs.values().collect::<Vec<_>>();
        struct_defs.sort_by_key(|definition| definition.span.start);
        let mut enum_defs = self.enums.values().collect::<Vec<_>>();
        enum_defs.sort_by_key(|definition| definition.span.start);
        let mut function_defs = self.functions.values().collect::<Vec<_>>();
        function_defs.sort_by_key(|definition| definition.span.start);
        for struct_def in struct_defs {
            let local_type_params: HashSet<String> = struct_def
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .collect();
            let mut batch = Vec::new();
            for field in &struct_def.fields {
                validate_named_type_usage_in(
                    &field.ty,
                    field.span,
                    &self.structs,
                    &self.enums,
                    &local_type_params,
                    &mut batch,
                    &struct_def.module,
                    &self.module_imports(&struct_def.module),
                    &self.root_module.clone(),
                );
            }
            self.stamp_batch(&struct_def.module, &mut batch);
            diagnostics.extend(batch);
        }
        for enum_def in enum_defs {
            let local_type_params: HashSet<String> = enum_def
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .collect();
            let mut batch = Vec::new();
            for variant in &enum_def.variants {
                for field in &variant.fields {
                    validate_named_type_usage_in(
                        &field.ty,
                        field.span,
                        &self.structs,
                        &self.enums,
                        &local_type_params,
                        &mut batch,
                        &enum_def.module,
                        &self.module_imports(&enum_def.module),
                        &self.root_module.clone(),
                    );
                }
            }
            self.stamp_batch(&enum_def.module, &mut batch);
            diagnostics.extend(batch);
        }
        for function in function_defs {
            let local_type_params: HashSet<String> = function
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .collect();
            let mut batch = Vec::new();
            for param in &function.params {
                validate_named_type_usage_in(
                    &param.ty,
                    param.type_span,
                    &self.structs,
                    &self.enums,
                    &local_type_params,
                    &mut batch,
                    &function.module,
                    &self.module_imports(&function.module),
                    &self.root_module.clone(),
                );
            }
            validate_named_type_usage_in(
                &function.return_type,
                function.span,
                &self.structs,
                &self.enums,
                &local_type_params,
                &mut batch,
                &function.module,
                &self.module_imports(&function.module),
                &self.root_module.clone(),
            );
            self.stamp_batch(&function.module, &mut batch);
            diagnostics.extend(batch);
        }
        let mut trait_defs = self.traits.values().collect::<Vec<_>>();
        trait_defs.sort_by_key(|definition| definition.span.start);
        for trait_def in trait_defs {
            let mut local_type_params: HashSet<String> = ["Self".to_owned()].into_iter().collect();
            for tp in &trait_def.type_params {
                local_type_params.insert(tp.name.clone());
            }
            let mut batch = Vec::new();
            for method in &trait_def.methods {
                for param in &method.params {
                    validate_named_type_usage_in(
                        &param.ty,
                        param.type_span,
                        &self.structs,
                        &self.enums,
                        &local_type_params,
                        &mut batch,
                        &trait_def.module,
                        &self.module_imports(&trait_def.module),
                        &self.root_module.clone(),
                    );
                }
                validate_named_type_usage_in(
                    &method.return_type,
                    method.span,
                    &self.structs,
                    &self.enums,
                    &local_type_params,
                    &mut batch,
                    &trait_def.module,
                    &self.module_imports(&trait_def.module),
                    &self.root_module.clone(),
                );
            }
            self.stamp_batch(&trait_def.module, &mut batch);
            diagnostics.extend(batch);
        }
        for pending in &self.pending_impls {
            let local_type_params: HashSet<String> = HashSet::new();
            let mut batch = Vec::new();
            for assoc in &pending.assoc_types {
                validate_named_type_usage_in(
                    &assoc.ty,
                    assoc.type_span,
                    &self.structs,
                    &self.enums,
                    &local_type_params,
                    &mut batch,
                    &pending.module,
                    &self.module_imports(&pending.module),
                    &self.root_module.clone(),
                );
            }
            self.stamp_batch(&pending.module, &mut batch);
            diagnostics.extend(batch);
        }
        self.diagnostics.extend(diagnostics);
    }

    fn propagate_static_fn_params(&self, root: &str, functions: &mut [CheckedFunction]) {
        if self.fn_param_edges.is_empty() {
            return;
        }
        let fn_indices: HashMap<String, usize> = functions
            .iter()
            .enumerate()
            .map(|(index, function)| (canonical_key(root, &function.module, &function.name), index))
            .collect();
        let mut changed = true;
        while changed {
            changed = false;
            for (caller_key, caller_param, callee_key, callee_param) in &self.fn_param_edges {
                let (Some(&caller_index), Some(&callee_index)) =
                    (fn_indices.get(caller_key), fn_indices.get(callee_key))
                else {
                    continue;
                };
                let callee_static = functions[callee_index]
                    .params
                    .get(*callee_param)
                    .is_some_and(|param| param.static_fn);
                if callee_static
                    && let Some(param) = functions[caller_index].params.get_mut(*caller_param)
                    && !param.static_fn
                {
                    param.static_fn = true;
                    changed = true;
                }
            }
        }
    }

    fn check_function(&mut self, signature: &FunctionSig) -> Option<CheckedFunction> {
        if signature.extern_spec.is_some() {
            return Some(CheckedFunction {
                name: signature.name.clone(),
                name_span: signature.name_span,
                module: signature.module.clone(),
                public: signature.public,
                lifetimes: signature.lifetimes.clone(),
                type_params: signature.type_params.clone(),
                params: signature.params.clone(),
                return_type: signature.return_type.clone(),
                body: TypedExpr {
                    kind: TypedExprKind::Pass,
                    ty: signature.return_type.clone(),
                    span: signature.span,
                },
                extern_spec: signature.extern_spec.clone(),
                export_kind: signature.export_kind,
                async_fn: signature.async_fn,
                overload_group: signature.overload_group.clone(),
                overload_wrapper: signature.overload_wrapper,
                is_test: signature.is_test,
                gen_elem_type: signature.gen_elem_type.clone(),
                declared_effects: signature.declared_effects,
                span: signature.span,
            });
        }
        let mut env = Env::default();
        env.push_scope();
        let mut params = signature.params.clone();
        for (index, param) in params.iter_mut().enumerate() {
            let var_id = self.alloc_var_id();
            param.var_id = var_id;
            env.insert(
                param.name.clone(),
                VarInfo {
                    var_id,
                    ty: param.ty.clone(),
                    mutable: false,
                    decl_name_span: None,
                    // defn parameters emit as impl Fn: unboxed, and tracked by
                    // parameter index so storing them adds `+ 'static`.
                    fn_boxed: false,
                    fn_generic_param: matches!(param.ty, Type::Fn { .. }).then_some(index),
                    local_fn: None,
                    fn_static: param.static_fn,
                },
            );
        }
        self.current_return = Some(signature.return_type.clone());
        self.current_fn_key = (!self.in_impl_method)
            .then(|| canonical_key(&self.root_module, &signature.module, &signature.name));
        self.stored_fn_params = vec![false; signature.params.len()];
        self.current_lifetimes = signature.lifetimes.clone();
        self.current_type_params = signature
            .type_params
            .iter()
            .map(|param| param.name.clone())
            .collect();
        self.current_type_bounds = signature
            .type_params
            .iter()
            .map(|param| {
                (
                    param.name.clone(),
                    param
                        .bounds
                        .iter()
                        .map(|bound| bound.name.clone())
                        .collect(),
                )
            })
            .collect();
        self.loop_depth = 0;
        let saved_async = std::mem::replace(&mut self.current_async, signature.async_fn);
        let expected_body_ty = if signature.gen_elem_type.is_some() {
            self.current_yield_type = signature.gen_elem_type.clone();
            self.current_return = Some(Type::Unit);
            Type::Unit
        } else {
            self.current_yield_type = None;
            signature.return_type.clone()
        };
        let mut body = self.check_sequence(
            &signature.body,
            &mut env,
            Some(&expected_body_ty),
            signature.span,
        );
        if !self.dyn_ref_matches(&body.ty, &expected_body_ty) {
            unify_or_report(
                &mut self.diagnostics,
                &body.ty,
                &expected_body_ty,
                body.span,
                if signature.gen_elem_type.is_some() {
                    "generator body"
                } else {
                    "function result"
                },
            );
            force_type(&mut body, &expected_body_ty);
        }
        default_inference(&mut body);
        self.current_return = None;
        self.current_yield_type = None;
        self.current_fn_key = None;
        self.current_async = saved_async;
        let stored_flags = std::mem::take(&mut self.stored_fn_params);
        self.current_lifetimes.clear();
        self.current_type_params.clear();
        self.current_type_bounds.clear();
        for (param, stored) in params.iter_mut().zip(stored_flags) {
            if stored {
                param.static_fn = true;
            }
        }
        Some(CheckedFunction {
            name: signature.name.clone(),
            name_span: signature.name_span,
            module: signature.module.clone(),
            public: signature.public,
            lifetimes: signature.lifetimes.clone(),
            type_params: signature.type_params.clone(),
            params,
            return_type: signature.return_type.clone(),
            body,
            extern_spec: signature.extern_spec.clone(),
            export_kind: signature.export_kind,
            async_fn: signature.async_fn,
            overload_group: signature.overload_group.clone(),
            overload_wrapper: signature.overload_wrapper,
            is_test: signature.is_test,
            gen_elem_type: signature.gen_elem_type.clone(),
            declared_effects: signature.declared_effects,
            span: signature.span,
        })
    }

    fn check_sequence(
        &mut self,
        expressions: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
        fallback_span: Span,
    ) -> TypedExpr {
        if expressions.is_empty() {
            return TypedExpr {
                kind: TypedExprKind::Pass,
                ty: Type::Unit,
                span: fallback_span,
            };
        }
        let span = expressions
            .first()
            .map(|first| first.span)
            .unwrap_or(fallback_span)
            .join(
                expressions
                    .last()
                    .map(|last| last.span)
                    .unwrap_or(fallback_span),
            );
        let mut typed = Vec::new();
        let mut index = 0usize;
        while index < expressions.len() {
            if expressions[index].head_symbol() == Some("define") {
                let tail = self.check_internal_defines(&expressions[index..], env, expected);
                typed.push(tail);
                break;
            }
            let expression = &expressions[index];
            let is_last = index + 1 == expressions.len();
            let item = self.check_expr(expression, env, if is_last { expected } else { None });
            if !is_last && !matches!(item.ty, Type::Unit | Type::Never | Type::Error) {
                self.diagnostics.push(
                    Diagnostic::warning(
                        "LST3501",
                        format!("discarding a non-unit value of type {}", item.ty),
                        Some(item.span),
                    )
                    .help("bind it with let, return it, or make the side effect explicit"),
                );
            }
            typed.push(item);
            index += 1;
        }
        let ty = typed
            .last()
            .map(|last| last.ty.clone())
            .unwrap_or(Type::Unit);
        TypedExpr {
            kind: TypedExprKind::Do(typed),
            ty,
            span,
        }
    }

    /// Universal expression entry point. Besides dispatching, this wrapper
    /// backfills expansion provenance on diagnostics created while checking
    /// the expression subtree: the nearest enclosing macro-produced node wins,
    /// because expansion tagging runs post-order and never overwrites.
    fn check_expr(
        &mut self,
        expression: &Expr,
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        let before = self.diagnostics.len();
        let result = self.check_expr_dispatch(expression, env, expected);
        if !expression.provenance.is_empty() {
            let stack: Vec<crate::diagnostic::ExpansionContext> = expression
                .provenance
                .iter()
                .rev()
                .map(|provenance| crate::diagnostic::ExpansionContext {
                    macro_name: provenance.macro_name.clone(),
                    invocation_span: provenance.invocation_span,
                })
                .collect();
            for diagnostic in &mut self.diagnostics[before..] {
                if diagnostic.expansion.is_none()
                    && let Some(innermost) = stack.first()
                {
                    diagnostic.expansion = Some(innermost.clone());
                    diagnostic.expansion_stack = stack.clone();
                } else if !diagnostic.expansion_stack.is_empty() {
                    for frame in &stack {
                        if !diagnostic.expansion_stack.contains(frame) {
                            diagnostic.expansion_stack.push(frame.clone());
                        }
                    }
                }
            }
        }
        result
    }

    fn check_expr_dispatch(
        &mut self,
        expression: &Expr,
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        match &expression.kind {
            ExprKind::Integer(value) => {
                let ty = expected
                    .filter(|ty| ty.is_integer())
                    .cloned()
                    .unwrap_or(Type::InferInt);
                TypedExpr {
                    kind: TypedExprKind::Integer(value.clone()),
                    ty,
                    span: expression.span,
                }
            }
            ExprKind::Float(value) => {
                let ty = expected
                    .filter(|ty| ty.is_float())
                    .cloned()
                    .unwrap_or(Type::InferFloat);
                TypedExpr {
                    kind: TypedExprKind::Float(value.clone()),
                    ty,
                    span: expression.span,
                }
            }
            ExprKind::Bool(value) => TypedExpr {
                kind: TypedExprKind::Bool(*value),
                ty: Type::Bool,
                span: expression.span,
            },
            ExprKind::String(value) => TypedExpr {
                kind: TypedExprKind::String(value.clone()),
                ty: Type::Str,
                span: expression.span,
            },
            ExprKind::Char(value) => TypedExpr {
                kind: TypedExprKind::Char(*value),
                ty: Type::Char,
                span: expression.span,
            },
            ExprKind::Symbol(name) => {
                if name == "pass" {
                    return TypedExpr {
                        kind: TypedExprKind::Pass,
                        ty: Type::Unit,
                        span: expression.span,
                    };
                }
                if let Some(info) = env.lookup(name) {
                    if let Some(local_fn) = info.local_fn {
                        let synth_params: Vec<CheckedParam> = local_fn
                            .params
                            .iter()
                            .enumerate()
                            .map(|(i, p)| CheckedParam {
                                name: format!("__lust_lr_arg{}", i),
                                var_id: self.alloc_var_id(),
                                ty: p.ty.clone(),
                                span: expression.span,
                                name_span: expression.span,
                                type_span: expression.span,
                                static_fn: p.static_fn,
                            })
                            .collect();
                        let call_args: Vec<TypedExpr> = synth_params
                            .iter()
                            .map(|p| TypedExpr {
                                kind: TypedExprKind::Variable(p.name.clone()),
                                ty: p.ty.clone(),
                                span: expression.span,
                            })
                            .collect();
                        let body = TypedExpr {
                            kind: TypedExprKind::LetrecCall {
                                letrec_id: local_fn.letrec_id,
                                binding_index: local_fn.binding_index,
                                name: name.clone(),
                                name_span: expression.span,
                                args: call_args,
                            },
                            ty: local_fn.return_type.clone(),
                            span: expression.span,
                        };
                        return TypedExpr {
                            kind: TypedExprKind::Closure {
                                move_capture: false,
                                params: synth_params,
                                body: Box::new(body),
                            },
                            ty: Type::Fn {
                                params: local_fn.params.iter().map(|p| p.ty.clone()).collect(),
                                ret: Box::new(local_fn.return_type.clone()),
                            },
                            span: expression.span,
                        };
                    }
                    return TypedExpr {
                        kind: TypedExprKind::Variable(name.clone()),
                        ty: info.ty,
                        span: expression.span,
                    };
                }
                if let Some(const_value) = self.try_resolve_const_value(name, expression.span) {
                    return const_value;
                }
                if let Some(fn_value) = self.try_resolve_fn_value(name, expression.span, expected) {
                    return fn_value;
                }
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3001",
                        format!("unknown variable '{}'", name),
                        Some(expression.span),
                    )
                    .expected("a visible local, parameter, function, or pass")
                    .actual(name.clone()),
                );
                TypedExpr::error(expression.span)
            }
            ExprKind::List(items) => self.check_list(expression, items, env, expected),
        }
    }

    fn check_list(
        &mut self,
        expression: &Expr,
        items: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if items.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3009",
                    "empty list is not a value",
                    Some(expression.span),
                )
                .help("use pass for the unit value")
                .fix(crate::diagnostic::fix(
                    "empty-list-to-pass",
                    "replace empty list with pass",
                    crate::diagnostic::FixSafety::Mechanical,
                    vec![crate::diagnostic::TextEdit {
                        start: expression.span.start,
                        end: expression.span.end,
                        replacement: "pass".to_owned(),
                    }],
                )),
            );
            return TypedExpr::error(expression.span);
        }
        let args = &items[1..];
        // A non-symbol callee position is a generalized call: the head is
        // checked as an expression and must have function type. This covers
        // immediately invoked closures and calls through field access.
        let Some(head) = items[0].as_symbol() else {
            let callee = self.check_expr(&items[0], env, None);
            return self.check_closure_call(expression, callee, args, env);
        };
        // Browser targets cannot perform blocking host I/O or OS process
        // operations; the matching builtins are rejected before dispatch.
        // String/path manipulation stays available.
        if self.browser_abi.is_browser()
            && matches!(
                head,
                "env-var"
                    | "args"
                    | "exit"
                    | "read-file"
                    | "read-dir"
                    | "write-file"
                    | "file-exists?"
                    | "is-dir?"
                    | "is-file?"
                    | "create-dir-all"
                    | "remove-file"
                    | "open-reader"
                    | "open-writer"
                    | "open-appender"
                    | "stdin-reader"
                    | "read-line!"
                    | "read-rest!"
                    | "write-string!"
                    | "write-line!"
                    | "flush!"
                    | "run-program"
                    | "sleep-ms"
                    | "thread-spawn"
                    | "thread-join"
                    | "thread-finished?"
            )
        {
            let browser_help = match head {
                "read-file" | "read-dir" | "write-file" | "file-exists?" | "is-dir?"
                | "is-file?" | "create-dir-all" | "remove-file" => {
                    "use include-str/include-bytes for static assets, game/fetch-bytes for async browser assets, or (cfg native ...) for filesystem access"
                }
                "open-reader" | "open-writer" | "open-appender" | "stdin-reader" | "read-line!"
                | "read-rest!" | "write-string!" | "write-line!" | "flush!" => {
                    "browser streams are asynchronous APIs; use game/fetch-bytes or (cfg native ...) for stream I/O"
                }
                "env-var" | "args" => {
                    "browser configuration must be explicit: pass values through generated code, fetch a config asset, or use (cfg native ...)"
                }
                "run-program" | "exit" | "sleep-ms" | "thread-spawn" | "thread-join" => {
                    "browser code is event-driven; use async/await, spawn-local, or (cfg native ...) for process/thread control"
                }
                _ => "use (cfg native ...) or browser adapters for host I/O",
            };
            self.diagnostics.push(
                Diagnostic::error(
                    "LST6028",
                    format!(
                        "'{}' is unavailable on the browser compilation target",
                        head
                    ),
                    Some(items[0].span),
                )
                .help(browser_help),
            );
            return TypedExpr::error(expression.span);
        }
        match head {
            "do" => self.check_sequence(args, env, expected, expression.span),
            "let" | "let*" => self.check_let(expression, args, env, expected),
            "letrec" => self.check_letrec(expression, args, env, expected),
            "dynamic-wind" => self.check_dynamic_wind(expression, args, env, expected),
            "unwind-protect" => self.check_unwind_protect(expression, args, env, expected),
            "bigint" | "parse-bigint" | "big-add" | "big-sub" | "big-mul" | "big-div"
            | "big-rem" | "big-neg" | "big-abs" | "big-pow" | "big-gcd" | "big-to-i64"
            | "big-to-string" | "rational" | "rat-num" | "rat-den" | "rat-add" | "rat-sub"
            | "rat-mul" | "rat-div" | "rat-neg" | "rat-abs" | "rat-to-f64" | "rat-to-string"
            | "complex" | "cx-re" | "cx-im" | "cx-add" | "cx-sub" | "cx-mul" | "cx-div"
            | "cx-neg" | "cx-conj" | "cx-abs" | "cx-norm" | "cx-to-string" => {
                self.check_numeric_tower(expression, head, args, env)
            }
            "case" => self.check_case(expression, args, env, expected),
            "define" => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "define is only valid as a statement inside a block sequence",
                        Some(expression.span),
                    )
                    .expected(
                        "(define name Type init), (define mut name Type init), or (define (name (param Type) ...) ReturnType body ...)",
                    ),
                );
                TypedExpr::error(expression.span)
            }
            "set!" => self.check_assign(expression, args, env),
            "if" => self.check_if(expression, args, env, expected),
            "while" => self.check_while(expression, args, env),
            "for" => self.check_for(expression, args, env),
            "break" => self.check_loop_control(expression, args, true),
            "continue" => self.check_loop_control(expression, args, false),
            "return" => self.check_return(expression, args, env),
            "try" => self.check_try(expression, args, env),
            "vector" => self.check_vector(expression, args, env),
            "at" => self.check_index(expression, args, env, false),
            "at-ref" => self.check_index(expression, args, env, true),
            "at-mut" => self.check_at_mut(expression, args, env),
            "vec-with-capacity" | "vec-clear!" | "vec-truncate!" | "vec-insert!"
            | "vec-remove!" | "vec-reverse!" | "vec-contains?" | "vec-extend!" | "map-keys"
            | "map-values" | "str-as-bytes" | "from-utf8" | "bytes-slice" | "with-context" => {
                self.check_coll_op(expression, head, args, env)
            }
            "len" => self.check_len(expression, args, env),
            "push!" => self.check_push(expression, args, env),
            "pop!" => self.check_pop(expression, args, env),
            "swap!" => self.check_swap(expression, args, env),
            "cmp" => self.check_cmp(expression, args, env),
            "sort!" => self.check_sort(expression, args, env),
            "sort-by!" => self.check_sort_by(expression, args, env),
            "range" => self.check_range(expression, args, env),
            "make" => self.check_make(expression, args, env),
            "match" => self.check_match(expression, args, env, expected),
            "field" => self.check_field(expression, args, env),
            "ref" => self.check_ref(expression, args, env, false),
            "mutref" => self.check_ref(expression, args, env, true),
            "deref" => self.check_deref(expression, args, env),
            "clone" => self.check_clone(expression, args, env),
            "rc" => self.check_rc(expression, args, env),
            "rc-mut" => self.check_rc_mut(expression, args, env),
            "rc-set!" => self.check_rc_set(expression, args, env),
            "with-ref" => self.check_rc_with(expression, args, env, false),
            "with-mut" => self.check_rc_with(expression, args, env, true),
            "arc" => self.check_arc(expression, args, env),
            "arc-mut" => self.check_arc_mut(expression, args, env),
            "arc-set!" => self.check_arc_set(expression, args, env),
            "with-lock" => self.check_arc_with(expression, args, env),
            "thread-spawn" => self.check_spawn(expression, args, env),
            "thread-join" => self.check_join(expression, args, env),
            "thread-finished?" => self.check_thread_finished(expression, args, env),
            "hashmap" => self.check_hashmap_new(expression, args, env),
            "hashset" => self.check_hashset_new(expression, args, env),
            "map-insert!" => self.check_map_insert(expression, args, env),
            "map-get" => self.check_map_get(expression, args, env, crate::typed::MapGetMode::Copy),
            "map-get-ref" => {
                self.check_map_get(expression, args, env, crate::typed::MapGetMode::Ref)
            }
            "map-get-mut" => {
                self.check_map_get(expression, args, env, crate::typed::MapGetMode::Mut)
            }
            "map-remove!" => self.check_map_remove(expression, args, env),
            "map-contains?" => self.check_map_contains(expression, args, env),
            "set-insert!" => self.check_set_insert(expression, args, env),
            "set-remove!" => self.check_set_remove(expression, args, env),
            "set-contains?" => self.check_map_contains(expression, args, env),
            "as" => self.check_cast(expression, args, env),
            "fmt" => self.check_format(expression, args, env),
            "print" => self.check_print(expression, args, env, false, false),
            "println" => self.check_print(expression, args, env, true, false),
            "eprint" => self.check_print(expression, args, env, false, true),
            "eprintln" => self.check_print(expression, args, env, true, true),
            "lines" | "split" | "split-whitespace" | "join" | "trim" | "replace" | "contains"
            | "slice" | "char-len" | "index-of" | "starts-with" | "ends-with" | "uppercase"
            | "lowercase" | "read-file" | "read-dir" | "run-program" | "zip" | "enumerate"
            | "write-file" | "file-exists?" | "args" | "exit" | "parse-int" | "int-parses?"
            | "chars" | "digit?" | "alphabetic?" | "whitespace?" | "env-var" | "unix-time-ms"
            | "mono-time-ms" | "sleep-ms" | "path-join" | "path-parent" | "path-file-name"
            | "path-stem" | "path-extension" | "is-dir?" | "is-file?" | "create-dir-all"
            | "remove-file" | "open-reader" | "open-writer" | "open-appender" | "stdin-reader" => {
                self.check_builtin(expression, head, args, env)
            }
            "read-line!" | "read-rest!" | "write-string!" | "write-line!" | "flush!" => {
                self.check_stream_op(expression, head, args, env)
            }
            "assert" => self.check_assert(expression, args, env),
            "panic" => self.check_panic(expression, args, env),
            "sqrt" => self.check_sqrt(expression, args, env, expected),
            "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "atan2" | "pow" | "exp" | "log"
            | "floor" | "ceil" | "round" | "abs" | "min" | "max" | "clamp" | "lerp"
            | "to-radians" | "to-degrees" | "pi" | "tau" | "inf" | "neg-inf" | "is-nan?"
            | "is-finite?" | "is-infinite?" | "bit-and" | "bit-or" | "bit-xor" | "bit-not"
            | "shl" | "shr" | "popcount" | "leading-zeros" | "trailing-zeros" | "div-euclid"
            | "rem-euclid" | "wrapping-add" | "wrapping-sub" | "wrapping-mul"
            | "saturating-add" | "saturating-sub" | "saturating-mul" | "checked-add"
            | "checked-sub" | "checked-mul" => {
                self.check_math(expression, head, args, env, expected)
            }
            "include-str" => self.check_include_asset(expression, args, false),
            "include-bytes" => self.check_include_asset(expression, args, true),
            "array" | "array-repeat" | "array-len" | "array-get" | "array-set!"
            | "array-to-vec" | "size-of" | "align-of" | "to-le-bytes" => {
                self.check_array_or_layout_op(expression, head, args, env)
            }
            "tuple" => self.check_tuple_literal(expression, args, env, expected),
            "tuple-get" => self.check_tuple_get(expression, args, env),
            "string" => self.check_string(expression, args, env),
            "not" => self.check_not(expression, args, env),
            "and" | "or" => self.check_logical(expression, args, env, head),
            "+" | "-" | "*" | "/" | "%" => {
                self.check_arithmetic(expression, args, env, head, expected)
            }
            "=" | "!=" | "<" | "<=" | ">" | ">=" => {
                self.check_comparison(expression, args, env, head)
            }
            "fn" => self.check_closure(expression, args, env, expected),
            "quote" => self.check_sexpr_quote(expression, args, env, false),
            "quasiquote" => self.check_sexpr_quote(expression, args, env, true),
            "unquote" | "unquote-splicing" => {
                self.diagnostics.push(Diagnostic::error(
                    "LST4005",
                    format!(
                        "{} is only valid inside a macro template or quasiquote",
                        head
                    ),
                    Some(expression.span),
                ));
                TypedExpr::error(expression.span)
            }
            "sexpr-sym" | "sexpr-int" | "sexpr-float" | "sexpr-str" | "sexpr-bool"
            | "sexpr-char" | "sexpr-list" | "sexpr-to-string" | "sexpr-tag" | "sexpr-items" => {
                self.check_sexpr_op(expression, head, args, env)
            }
            "plist" | "plist-cons" | "plist-head" | "plist-tail" | "plist-empty?" | "plist-len"
            | "plist-to-vec" | "pvec" | "pvec-push" | "pvec-pop" | "pvec-get" | "pvec-set"
            | "pvec-len" | "pvec-empty?" | "pvec-to-vec" | "pmap" | "pmap-insert"
            | "pmap-remove" | "pmap-get" | "pmap-contains?" | "pmap-len" | "pmap-keys"
            | "pmap-entries" | "pset" | "pset-insert" | "pset-remove" | "pset-contains?"
            | "pset-len" | "pset-to-vec" => self.check_persistent(expression, head, args, env),
            "prop-check" | "prop-int" | "prop-bool" | "prop-string" => {
                self.check_prop(expression, head, args, env)
            }
            "yield" => self.check_yield(expression, args, env),
            "gen-next!" => self.check_gen_next(expression, args, env),
            "await" => self.check_await(expression, args, env, expected),
            "spawn-local" => self.check_spawn_local(expression, args, env),
            "block-on" => self.check_block_on(expression, args, env, expected),
            "wgsl" => self.check_wgsl_literal(expression, args),
            "with-restarts" => self.check_with_restarts(expression, args, env, expected),
            "or-recover" => self.check_or_recover(expression, args, env, expected),
            "cond-err" => self.check_cond_err(expression, args, env),
            _ => {
                // Local letrec functions and callable local variables shadow
                // the top-level function namespace in callee position: lexical
                // scoping wins.
                if let Some(info) = env.lookup(head) {
                    if let Some(local_fn) = info.local_fn {
                        return self.check_letrec_call(
                            expression,
                            local_fn,
                            head,
                            items[0].span,
                            args,
                            env,
                        );
                    }
                    if callable_type(&info.ty).is_some() {
                        let callee = TypedExpr {
                            kind: TypedExprKind::Variable(head.to_owned()),
                            ty: info.ty,
                            span: items[0].span,
                        };
                        return self.check_closure_call(expression, callee, args, env);
                    }
                }
                self.check_call(expression, args, env, head, items[0].span, expected)
            }
        }
    }

    /// Check a closure literal: `(fn ((name Type) ...) body ...)` with an
    /// optional `move` marker selecting Rust's move capture mode. Captures
    /// resolve lexically through the environment and their ownership is
    /// enforced by rustc; the return type is inferred from the body.
    fn check_closure(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        let (move_capture, args) = if args.first().is_some_and(|arg| arg.is_symbol("move")) {
            (true, &args[1..])
        } else {
            (false, args)
        };
        if args.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "fn requires a parameter list and at least one body expression",
                    Some(expression.span),
                )
                .expected(
                    "(fn ((name Type) ...) body ...), (fn move ((name Type) ...) body ...), or (fn ((name Type) ...) -> Type body ...)",
                ),
            );
            return TypedExpr::error(expression.span);
        }
        let Some(param_exprs) = args[0].as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "closure parameters must form a list",
                    Some(args[0].span),
                )
                .expected("((name Type) ...)"),
            );
            return TypedExpr::error(expression.span);
        };
        let expected_param_tys = match expected.map(Type::strip_lifetimes) {
            Some(Type::Fn {
                params: exp_params, ..
            }) if exp_params.len() == param_exprs.len() => Some(exp_params),
            _ => None,
        };
        let mut params = Vec::new();
        let mut seen = HashSet::new();
        for (idx, param_expr) in param_exprs.iter().enumerate() {
            if let Some(name) = param_expr.as_symbol().map(str::to_owned)
                && let Some(ref exp_params) = expected_param_tys
            {
                if !is_value_ident(&name) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2008",
                        format!("invalid parameter identifier '{}'", name),
                        Some(param_expr.span),
                    ));
                }
                if !seen.insert(name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2009",
                        format!("duplicate parameter '{}'", name),
                        Some(param_expr.span),
                    ));
                }
                params.push(crate::typed::CheckedParam {
                    name,
                    var_id: self.alloc_var_id(),
                    ty: exp_params[idx].clone(),
                    span: param_expr.span,
                    name_span: param_expr.span,
                    type_span: param_expr.span,
                    static_fn: false,
                });
                continue;
            }
            let Some(parts) = param_expr.as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "closure parameter must be a (name Type) list",
                        Some(param_expr.span),
                    )
                    .help("add a type annotation, or pass the closure in an expected (fn ...) position"),
                );
                continue;
            };
            if parts.len() != 2 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "closure parameter must be a (name Type) list",
                        Some(param_expr.span),
                    )
                    .help("closure parameters always require type annotations in v0"),
                );
                continue;
            }
            let Some(name) = parts[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "closure parameter name must be a symbol",
                    Some(parts[0].span),
                ));
                continue;
            };
            if !is_value_ident(&name) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2008",
                    format!("invalid parameter identifier '{}'", name),
                    Some(parts[0].span),
                ));
            }
            if !seen.insert(name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2009",
                    format!("duplicate parameter '{}'", name),
                    Some(parts[0].span),
                ));
            }
            let ty = self.parse_scoped_type(&parts[1]).unwrap_or(Type::Error);
            params.push(crate::typed::CheckedParam {
                name,
                var_id: self.alloc_var_id(),
                ty,
                span: param_expr.span,
                name_span: parts[0].span,
                type_span: parts[1].span,
                static_fn: false,
            });
        }

        // Optional return annotation: `(fn ((x i64)) -> Type body ...)`. The
        // `->` atom can never be a value identifier (they must start with a
        // letter or underscore), so the marker is unambiguous in every
        // program. The annotation seeds the body's expected type, which is
        // what lets context-free constructors inside closure bodies infer:
        // `(fn ((y i64)) -> (Result i64 string) (Ok y))` solves E = string
        // from the annotation rather than hitting the local-inference wall.
        let mut body_args = &args[1..];
        let mut return_annotation = None;
        if body_args.first().is_some_and(|arg| arg.is_symbol("->")) {
            if body_args.len() < 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "fn return annotation requires a type and at least one body expression",
                        Some(body_args[0].span),
                    )
                    .expected("(fn ((name Type) ...) -> Type body ...)"),
                );
                return TypedExpr::error(expression.span);
            }
            match self.parse_scoped_type(&body_args[1]) {
                Ok(ty) => return_annotation = Some(ty),
                Err(mut diagnostic) => {
                    // A malformed annotation still consumes the type form:
                    // the body below it is unambiguous either way, and
                    // falling back to inference gives the best cascade.
                    diagnostic.message =
                        format!("invalid closure return annotation: {}", diagnostic.message);
                    self.diagnostics.push(diagnostic);
                    return_annotation = Some(Type::Error);
                }
            }
            body_args = &body_args[2..];
        }

        env.push_scope();
        for param in &params {
            env.insert(
                param.name.clone(),
                VarInfo {
                    var_id: param.var_id,
                    ty: param.ty.clone(),
                    mutable: false,
                    decl_name_span: None,
                    // closure parameters emit as Box<dyn Fn>: boxed storage
                    // representation, which is what makes closure-typed
                    // closure parameters valid Rust at all.
                    fn_boxed: matches!(param.ty, Type::Fn { .. }),
                    fn_generic_param: None,
                    local_fn: None,
                    fn_static: false,
                },
            );
        }
        let saved_closure_depth = self.closure_depth;
        let saved_return = self.current_return.clone();
        let saved_yield = self.current_yield_type.clone();
        let saved_loop_depth = self.loop_depth;
        if let Some(annotation) = &return_annotation {
            // An explicit `-> Type` annotation defines a complete Rust return
            // boundary, so early `return` and `try` are sound inside it.
            self.closure_depth = 0;
            self.current_return = Some(annotation.clone());
            self.current_yield_type = None;
            self.loop_depth = 0;
        } else {
            self.closure_depth += 1;
        }
        let saved_async = std::mem::replace(&mut self.current_async, false);
        let expected_ret = return_annotation.as_ref().or_else(|| {
            expected.and_then(|e| match e {
                Type::Fn { ret, .. }
                    if !contains_type_param(ret) && !matches!(ret.as_ref(), Type::Error) =>
                {
                    Some(ret.as_ref())
                }
                _ => None,
            })
        });
        let mut body = self.check_sequence(body_args, env, expected_ret, expression.span);
        if let Some(annotation) = &return_annotation {
            // The annotation is a directional coercion boundary exactly like
            // a defn return type: mismatches are frontend errors, and
            // force_type inserts the str-to-string/borrow coercion nodes
            // codegen relies on.
            unify_or_report(
                &mut self.diagnostics,
                &body.ty,
                annotation,
                body.span,
                "closure result",
            );
            force_type(&mut body, annotation);
        }
        // closure return types emit as Box<dyn Fn>: a body producing a
        // closure value must land in boxed representation.
        box_coerce(
            &mut body,
            env,
            &mut self.stored_fn_params,
            self.in_impl_method,
            &mut self.diagnostics,
        );
        self.closure_depth = saved_closure_depth;
        self.current_return = saved_return;
        self.current_yield_type = saved_yield;
        self.loop_depth = saved_loop_depth;
        self.current_async = saved_async;
        env.pop_scope();

        let ret = return_annotation.unwrap_or_else(|| body.ty.clone());
        let ty = Type::Fn {
            params: params.iter().map(|param| param.ty.clone()).collect(),
            ret: Box::new(ret),
        };
        TypedExpr {
            kind: TypedExprKind::Closure {
                move_capture,
                params,
                body: Box::new(body),
            },
            ty,
            span: expression.span,
        }
    }

    /// Check a call through a closure-typed expression. Mirrors the
    /// non-generic path of named calls: arguments unify against the
    /// function type's parameters structurally.
    fn check_closure_call(
        &mut self,
        expression: &Expr,
        mut callee: TypedExpr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        // Default numeric inference before diagnosing so error messages
        // name concrete types rather than inference placeholders.
        default_inference(&mut callee);
        // Shared references to closures are callable transparently:
        // &Box<dyn Fn> implements Fn through Rust's blanket impls, which is
        // the read path for closures stored in vectors and structs.
        let Some((params, ret)) = callable_type(&callee.ty) else {
            if !matches!(callee.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3010",
                        format!("cannot call value of type {} as a function", callee.ty),
                        Some(callee.span),
                    )
                    .help("only closure values and function types are callable"),
                );
            }
            return TypedExpr::error(expression.span);
        };
        if args.len() != params.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "closure expects {} arguments but received {}",
                        params.len(),
                        args.len()
                    ),
                    Some(expression.span),
                )
                .expected(params.len().to_string())
                .actual(args.len().to_string()),
            );
        }
        let mut typed_args = Vec::new();
        for (index, argument) in args.iter().enumerate() {
            if let Some(param_ty) = params.get(index) {
                let mut typed = self.check_expr(argument, env, Some(param_ty));
                unify_or_report(
                    &mut self.diagnostics,
                    &typed.ty,
                    param_ty,
                    argument.span,
                    "closure argument",
                );
                force_type(&mut typed, param_ty);
                default_inference(&mut typed);
                box_coerce(
                    &mut typed,
                    env,
                    &mut self.stored_fn_params,
                    self.in_impl_method,
                    &mut self.diagnostics,
                );
                typed_args.push(typed);
            } else {
                let mut typed = self.check_expr(argument, env, None);
                default_inference(&mut typed);
                typed_args.push(typed);
            }
        }
        TypedExpr {
            kind: TypedExprKind::ClosureCall {
                callee: Box::new(callee),
                args: typed_args,
            },
            ty: *ret,
            span: expression.span,
        }
    }

    fn check_let_binding_list(
        &mut self,
        binding_expr: &Expr,
        parts: &[Expr],
        env: &mut Env,
        form_name: &str,
        out: &mut Vec<TypedBinding>,
    ) {
        let (mutable, offset) = if parts.first().is_some_and(|part| part.is_symbol("mut")) {
            (true, 1)
        } else {
            (false, 0)
        };
        if parts.len() != offset + 3 {
            let expected_shape = match (form_name, mutable) {
                ("define", true) => "(define mut name Type init)",
                ("define", false) => "(define name Type init)",
                (_, true) => "(mut name Type init)",
                (_, false) => "(name Type init)",
            };
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!("malformed {} binding", form_name),
                    Some(binding_expr.span),
                )
                .expected(expected_shape),
            );
            return;
        }
        if !mutable && parts[offset].as_list().is_some() {
            let declared = match self.parse_scoped_type(&parts[offset + 1]) {
                Ok(ty) => ty,
                Err(diagnostic) => {
                    self.diagnostics.push(diagnostic);
                    Type::Error
                }
            };
            let mut value = self.check_expr(&parts[offset + 2], env, Some(&declared));
            if !self.dyn_ref_matches(&value.ty, &declared) {
                unify_or_report(
                    &mut self.diagnostics,
                    &value.ty,
                    &declared,
                    parts[offset + 2].span,
                    &format!("{} initializer", form_name),
                );
                force_type(&mut value, &declared);
            }
            default_inference(&mut value);
            let temp_var_id = self.alloc_var_id();
            let temp_name = format!("__lust_d_{}", temp_var_id);
            env.insert(
                temp_name.clone(),
                VarInfo {
                    var_id: temp_var_id,
                    ty: declared.clone(),
                    mutable: false,
                    decl_name_span: None,
                    fn_boxed: false,
                    fn_generic_param: None,
                    local_fn: None,
                    fn_static: false,
                },
            );
            out.push(TypedBinding {
                name: temp_name.clone(),
                var_id: temp_var_id,
                mutable: false,
                ty: declared.clone(),
                value,
                span: binding_expr.span,
                name_span: parts[offset].span,
                type_span: parts[offset + 1].span,
            });
            let mut seen = HashSet::new();
            let temp_expr = TypedExpr {
                kind: TypedExprKind::Variable(temp_name),
                ty: declared,
                span: parts[offset].span,
            };
            self.emit_destr_bindings(&parts[offset], temp_expr, env, &mut seen, out);
            return;
        }
        let Some(name) = parts[offset].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                format!("{} binding name must be a symbol", form_name),
                Some(parts[offset].span),
            ));
            return;
        };
        if !is_value_ident(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid binding identifier '{}'", name),
                Some(parts[offset].span),
            ));
        }
        let declared = match self.parse_scoped_type(&parts[offset + 1]) {
            Ok(ty) => ty,
            Err(diagnostic) => {
                self.diagnostics.push(diagnostic);
                Type::Error
            }
        };
        let mut value = self.check_expr(&parts[offset + 2], env, Some(&declared));
        if !self.dyn_ref_matches(&value.ty, &declared) {
            unify_or_report(
                &mut self.diagnostics,
                &value.ty,
                &declared,
                parts[offset + 2].span,
                &format!("{} initializer", form_name),
            );
            force_type(&mut value, &declared);
        }
        default_inference(&mut value);
        let fn_boxed = fn_value_is_boxed(&value, env);
        let fn_generic_param = if matches!(declared, Type::Fn { .. }) {
            match &value.kind {
                TypedExprKind::Variable(name) => {
                    env.lookup(name).and_then(|info| info.fn_generic_param)
                }
                _ => None,
            }
        } else {
            None
        };
        let var_id = self.alloc_var_id();
        env.insert(
            name.clone(),
            VarInfo {
                var_id,
                ty: declared.clone(),
                mutable,
                decl_name_span: Some(parts[offset].span),
                fn_boxed,
                fn_generic_param,
                local_fn: None,
                fn_static: false,
            },
        );
        out.push(TypedBinding {
            name,
            var_id,
            mutable,
            ty: declared,
            value,
            span: binding_expr.span,
            name_span: parts[offset].span,
            type_span: parts[offset + 1].span,
        });
    }

    fn emit_destr_bindings(
        &mut self,
        pattern: &Expr,
        source_expr: TypedExpr,
        env: &mut Env,
        seen: &mut HashSet<String>,
        out: &mut Vec<TypedBinding>,
    ) {
        if let Some(sym) = pattern.as_symbol() {
            if sym == "_" {
                return;
            }
            if !is_value_ident(sym) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2008",
                    format!("invalid binding identifier '{}'", sym),
                    Some(pattern.span),
                ));
            }
            if !seen.insert(sym.to_owned()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2010",
                    format!("duplicate destructuring binding '{}'", sym),
                    Some(pattern.span),
                ));
                return;
            }
            let var_id = self.alloc_var_id();
            let ty = source_expr.ty.clone();
            let fn_boxed = fn_value_is_boxed(&source_expr, env);
            env.insert(
                sym.to_owned(),
                VarInfo {
                    var_id,
                    ty: ty.clone(),
                    mutable: false,
                    decl_name_span: Some(pattern.span),
                    fn_boxed,
                    fn_generic_param: None,
                    local_fn: None,
                    fn_static: false,
                },
            );
            out.push(TypedBinding {
                name: sym.to_owned(),
                var_id,
                mutable: false,
                ty,
                value: source_expr,
                span: pattern.span,
                name_span: pattern.span,
                type_span: pattern.span,
            });
            return;
        }
        let Some(items) = pattern.as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "destructuring pattern must be a binding, _, (mut name), (pair a b), or (Struct field ...)",
                    Some(pattern.span),
                )
                .expected("name | _ | (mut name) | (pair a b) | (Struct field ...)"),
            );
            return;
        };
        if items.is_empty() {
            self.diagnostics.push(
                Diagnostic::error("LST3003", "empty destructuring pattern", Some(pattern.span))
                    .expected("(pair a b) or (Struct field ...)"),
            );
            return;
        }
        let Some(head) = items[0].as_symbol() else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "destructuring pattern head must be a symbol",
                Some(items[0].span),
            ));
            return;
        };
        if head == "mut" {
            if items.len() != 2 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "malformed mut binding pattern",
                        Some(pattern.span),
                    )
                    .expected("(mut name)"),
                );
                return;
            }
            let Some(name) = items[1].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "mut binding name must be a symbol",
                    Some(items[1].span),
                ));
                return;
            };
            if !is_value_ident(&name) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2008",
                    format!("invalid binding identifier '{}'", name),
                    Some(items[1].span),
                ));
            }
            if !seen.insert(name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2010",
                    format!("duplicate destructuring binding '{}'", name),
                    Some(items[1].span),
                ));
                return;
            }
            let var_id = self.alloc_var_id();
            let ty = source_expr.ty.clone();
            let fn_boxed = fn_value_is_boxed(&source_expr, env);
            env.insert(
                name.clone(),
                VarInfo {
                    var_id,
                    ty: ty.clone(),
                    mutable: true,
                    decl_name_span: Some(items[1].span),
                    fn_boxed,
                    fn_generic_param: None,
                    local_fn: None,
                    fn_static: false,
                },
            );
            out.push(TypedBinding {
                name,
                var_id,
                mutable: true,
                ty,
                value: source_expr,
                span: pattern.span,
                name_span: items[1].span,
                type_span: pattern.span,
            });
            return;
        }
        if head == "pair" {
            if items.len() != 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "pair destructuring expects exactly two elements",
                        Some(pattern.span),
                    )
                    .expected("(pair first second)"),
                );
                return;
            }
            let base_ty = peel_read_indirections(&source_expr.ty);
            if !matches!(base_ty.named_parts(), Some(("Pair", _)))
                && !matches!(base_ty, Type::Error)
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!(
                            "pair destructuring requires a Pair value, found {}",
                            source_expr.ty
                        ),
                        Some(pattern.span),
                    )
                    .expected("(Pair A B)")
                    .actual(source_expr.ty.to_string()),
                );
                return;
            }
            let first_expr = self.check_field_from_base(
                source_expr.clone(),
                "first",
                items[1].span,
                items[1].span,
            );
            let second_expr =
                self.check_field_from_base(source_expr, "second", items[2].span, items[2].span);
            self.emit_destr_bindings(&items[1], first_expr, env, seen, out);
            self.emit_destr_bindings(&items[2], second_expr, env, seen, out);
            return;
        }
        if head == "tuple" {
            if items.len() < 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "tuple destructuring expects at least two elements",
                        Some(pattern.span),
                    )
                    .expected("(tuple a b ...)"),
                );
                return;
            }
            let base_ty = peel_read_indirections(&source_expr.ty);
            let Type::Tuple(elem_tys) = base_ty else {
                if !matches!(base_ty, Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!(
                                "tuple destructuring requires a tuple value, found {}",
                                source_expr.ty
                            ),
                            Some(pattern.span),
                        )
                        .actual(source_expr.ty.to_string()),
                    );
                }
                return;
            };
            if elem_tys.len() != items.len() - 1 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        format!(
                            "tuple destructuring has {} binding(s) for {}-element tuple",
                            items.len() - 1,
                            elem_tys.len()
                        ),
                        Some(pattern.span),
                    )
                    .expected(elem_tys.len().to_string())
                    .actual((items.len() - 1).to_string()),
                );
                return;
            }
            for (idx, (elem_pat, elem_ty)) in items[1..].iter().zip(elem_tys.iter()).enumerate() {
                let elem_expr = TypedExpr {
                    kind: TypedExprKind::TupleGet {
                        tuple: Box::new(source_expr.clone()),
                        index: idx,
                    },
                    ty: elem_ty.clone(),
                    span: elem_pat.span,
                };
                self.emit_destr_bindings(elem_pat, elem_expr, env, seen, out);
            }
            return;
        }

        let base_ty = peel_read_indirections(&source_expr.ty);
        let expected_key = canonical_key(&self.root_module, &self.current_module, head);
        let resolved_struct = match base_ty.named_parts() {
            Some((name, _)) => {
                let simple = name.rsplit('/').next().unwrap_or(name);
                if name == head || name == expected_key || simple == head {
                    Some(name.to_owned())
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!(
                                "struct destructuring pattern '{}' does not match type {}",
                                head, source_expr.ty
                            ),
                            Some(items[0].span),
                        )
                        .expected(name)
                        .actual(head),
                    );
                    None
                }
            }
            None if matches!(base_ty, Type::Error) => None,
            None => {
                self.diagnostics.push(Diagnostic::error(
                    "LST3004",
                    format!(
                        "struct destructuring '{}' requires a struct value or reference, found {}",
                        head, source_expr.ty
                    ),
                    Some(pattern.span),
                ));
                None
            }
        };
        let Some(resolved_name) = resolved_struct else {
            return;
        };
        if self
            .structs
            .get(&resolved_name)
            .is_some_and(|struct_def| struct_def.opaque_path.is_some())
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2050",
                    format!(
                        "'{}' is an opaque type and cannot be destructured",
                        resolved_name
                    ),
                    Some(pattern.span),
                )
                .help("opaque types are defined externally; inspect them through functions"),
            );
            return;
        }
        for spec in &items[1..] {
            if let Some(field_name) = spec.as_symbol() {
                let field_expr = self.check_field_from_base(
                    source_expr.clone(),
                    field_name,
                    spec.span,
                    spec.span,
                );
                self.emit_destr_bindings(spec, field_expr, env, seen, out);
            } else if let Some(spec_items) = spec.as_list() {
                if spec_items.len() == 2 && spec_items[0].is_symbol("mut") {
                    let Some(field_name) = spec_items[1].as_symbol() else {
                        self.diagnostics.push(Diagnostic::error(
                            "LST3003",
                            "mut field binding name must be a symbol",
                            Some(spec_items[1].span),
                        ));
                        continue;
                    };
                    let field_expr = self.check_field_from_base(
                        source_expr.clone(),
                        field_name,
                        spec_items[1].span,
                        spec.span,
                    );
                    self.emit_destr_bindings(spec, field_expr, env, seen, out);
                } else if spec_items.len() == 2 {
                    let Some(field_name) = spec_items[0].as_symbol() else {
                        self.diagnostics.push(Diagnostic::error(
                            "LST3003",
                            "struct destructuring field name must be a symbol",
                            Some(spec_items[0].span),
                        ));
                        continue;
                    };
                    let field_expr = self.check_field_from_base(
                        source_expr.clone(),
                        field_name,
                        spec_items[0].span,
                        spec.span,
                    );
                    self.emit_destr_bindings(&spec_items[1], field_expr, env, seen, out);
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3003",
                            "malformed struct destructuring field",
                            Some(spec.span),
                        )
                        .expected("field | (mut field) | (field pattern)"),
                    );
                }
            } else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "malformed struct destructuring field",
                        Some(spec.span),
                    )
                    .expected("field | (mut field) | (field pattern)"),
                );
            }
        }
    }

    fn is_fn_define(expr: &Expr) -> bool {
        expr.as_list().is_some_and(|items| {
            items.len() >= 2
                && items[0].is_symbol("define")
                && items[1].as_list().is_some_and(|header| {
                    header
                        .first()
                        .and_then(Expr::as_symbol)
                        .is_some_and(|head| {
                            head != "pair"
                                && !crate::types::is_type_reference_name(head)
                                && header[1..]
                                    .iter()
                                    .all(|p| p.as_list().is_some_and(|pp| pp.len() == 2))
                        })
                })
        })
    }

    fn check_internal_defines(
        &mut self,
        expressions: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        let group_start = expressions[0].span;
        if Self::is_fn_define(&expressions[0]) {
            let mut run_end = 0usize;
            while run_end < expressions.len() && Self::is_fn_define(&expressions[run_end]) {
                run_end += 1;
            }
            let mut converted = Vec::new();
            for expr in &expressions[..run_end] {
                let items = expr.as_list().expect("define list");
                if items.len() < 4 {
                    self.diagnostics.push(
                        Diagnostic::error("LST3003", "malformed define function", Some(expr.span))
                            .expected("(define (name (param Type) ...) ReturnType body ...)"),
                    );
                    continue;
                }
                let header = items[1].as_list().expect("define fn header");
                let Some(name) = header.first() else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3003",
                            "define function header must start with a function name",
                            Some(items[1].span),
                        )
                        .expected("(name (param Type) ...)"),
                    );
                    continue;
                };
                let mut params_expr =
                    Expr::new(ExprKind::List(header[1..].to_vec()), items[1].span);
                params_expr.provenance = items[1].provenance.clone();
                let mut binding_items = vec![name.clone(), params_expr, items[2].clone()];
                binding_items.extend_from_slice(&items[3..]);
                let mut binding = Expr::new(ExprKind::List(binding_items), expr.span);
                binding.provenance = expr.provenance.clone();
                converted.push(binding);
            }
            if run_end == expressions.len() {
                let end_span = expressions[run_end - 1].span;
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "define must be followed by at least one expression in the same block",
                    Some(group_start.join(end_span)),
                ));
                return TypedExpr::error(group_start.join(end_span));
            }
            let rest = &expressions[run_end..];
            let full_span = group_start.join(rest.last().map(|e| e.span).unwrap_or(group_start));
            let bindings_span = group_start.join(expressions[run_end - 1].span);
            let mut letrec_args = vec![Expr::new(ExprKind::List(converted), bindings_span)];
            letrec_args.extend_from_slice(rest);
            let synthetic = Expr::new(ExprKind::List(Vec::new()), full_span);
            return self.check_letrec(&synthetic, &letrec_args, env, expected);
        }

        let mut run_end = 0usize;
        while run_end < expressions.len()
            && expressions[run_end].head_symbol() == Some("define")
            && !Self::is_fn_define(&expressions[run_end])
        {
            run_end += 1;
        }
        env.push_scope();
        let mut bindings = Vec::new();
        for expr in &expressions[..run_end] {
            let items = expr.as_list().expect("define list");
            self.check_let_binding_list(expr, &items[1..], env, "define", &mut bindings);
        }
        if run_end == expressions.len() {
            let end_span = expressions[run_end - 1].span;
            env.pop_scope();
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "define must be followed by at least one expression in the same block",
                Some(group_start.join(end_span)),
            ));
            return TypedExpr::error(group_start.join(end_span));
        }
        let rest = &expressions[run_end..];
        let full_span = group_start.join(rest.last().map(|e| e.span).unwrap_or(group_start));
        let body = self.check_sequence(rest, env, expected, full_span);
        env.pop_scope();
        let ty = body.ty.clone();
        TypedExpr {
            kind: TypedExprKind::Let {
                bindings,
                body: Box::new(body),
            },
            ty,
            span: full_span,
        }
    }

    fn check_with_restarts(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() != 3 {
            return self.arity_error(expression, "with-restarts", 3, args.len());
        }
        let mut max_retries = self.check_expr(&args[0], env, Some(&Type::I64));
        if !(max_retries.ty.strip_lifetimes().is_integer()
            || matches!(max_retries.ty, Type::InferInt | Type::Error))
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    format!(
                        "with-restarts max-retries must be an integer, found {}",
                        max_retries.ty
                    ),
                    Some(args[0].span),
                )
                .expected("i64"),
            );
        }
        default_inference(&mut max_retries);
        let action_expected = expected.map(|ret| Type::Fn {
            params: vec![Type::I64],
            ret: Box::new(ret.clone()),
        });
        let action = self.check_expr(&args[1], env, action_expected.as_ref());
        let (ok_ty, err_ty) = match callable_type(&action.ty) {
            Some((params, ret)) => {
                if params.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3003",
                            format!(
                                "with-restarts action must take 1 attempt parameter (i64), found {}",
                                params.len()
                            ),
                            Some(args[1].span),
                        )
                        .expected("(fn (i64) (Result T E))"),
                    );
                } else {
                    unify_or_report(
                        &mut self.diagnostics,
                        &params[0],
                        &Type::I64,
                        args[1].span,
                        "with-restarts attempt parameter",
                    );
                }
                match ret.named_parts() {
                    Some(("Result", targs)) if targs.len() == 2 => {
                        (targs[0].clone(), targs[1].clone())
                    }
                    _ => {
                        if !matches!(*ret, Type::Error) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "LST3040",
                                    format!(
                                        "with-restarts action must return (Result T E), found {}",
                                        ret
                                    ),
                                    Some(args[1].span),
                                )
                                .expected("(Result T E)"),
                            );
                        }
                        (Type::Error, Type::Error)
                    }
                }
            }
            None => {
                if !matches!(action.ty, Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3041",
                            format!(
                                "with-restarts action must be (fn (i64) (Result T E)), found {}",
                                action.ty
                            ),
                            Some(args[1].span),
                        )
                        .expected("(fn (i64) (Result T E))"),
                    );
                }
                (Type::Error, Type::Error)
            }
        };
        let restart_ty = Type::Generic {
            name: "Restart".to_owned(),
            args: vec![ok_ty.clone(), err_ty.clone()],
        };
        let handler_expected = Type::Fn {
            params: vec![
                Type::Ref {
                    mutable: false,
                    inner: Box::new(err_ty.clone()),
                },
                Type::I64,
            ],
            ret: Box::new(restart_ty),
        };
        let handler = self.check_expr(&args[2], env, Some(&handler_expected));
        if !matches!(ok_ty, Type::Error) && !matches!(err_ty, Type::Error) {
            unify_or_report(
                &mut self.diagnostics,
                &handler.ty,
                &handler_expected,
                args[2].span,
                "with-restarts handler",
            );
        }
        TypedExpr {
            kind: TypedExprKind::WithRestarts {
                max_retries: Box::new(max_retries),
                action: Box::new(action),
                handler: Box::new(handler),
            },
            ty: Type::Generic {
                name: "Result".to_owned(),
                args: vec![ok_ty, err_ty],
            },
            span: expression.span,
        }
    }

    fn check_or_recover(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "or-recover", 2, args.len());
        }
        let result = self.check_expr(&args[0], env, expected);
        let (ok_ty, err_ty) = match result.ty.named_parts() {
            Some(("Result", targs)) if targs.len() == 2 => (targs[0].clone(), targs[1].clone()),
            _ => {
                if !matches!(result.ty, Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3040",
                            format!("or-recover expects a (Result T E), found {}", result.ty),
                            Some(args[0].span),
                        )
                        .expected("(Result T E)"),
                    );
                }
                (Type::Error, Type::Error)
            }
        };
        let res_ty = Type::Generic {
            name: "Result".to_owned(),
            args: vec![ok_ty.clone(), err_ty.clone()],
        };
        let handler_expected = Type::Fn {
            params: vec![err_ty.clone()],
            ret: Box::new(res_ty.clone()),
        };
        let handler = self.check_expr(&args[1], env, Some(&handler_expected));
        if !matches!(ok_ty, Type::Error) && !matches!(err_ty, Type::Error) {
            unify_or_report(
                &mut self.diagnostics,
                &handler.ty,
                &handler_expected,
                args[1].span,
                "or-recover handler",
            );
        }
        TypedExpr {
            kind: TypedExprKind::OrRecover {
                result: Box::new(result),
                handler: Box::new(handler),
            },
            ty: res_ty,
            span: expression.span,
        }
    }

    fn check_cond_err(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "cond-err", 2, args.len());
        }
        let is_str_like = |ty: &Type| {
            let s = ty.strip_lifetimes();
            matches!(s, Type::Str | Type::String | Type::Error)
                || matches!(&s, Type::Ref { inner, .. } if matches!(inner.as_ref(), Type::Str | Type::String))
        };
        let kind = self.check_expr(&args[0], env, Some(&Type::Str));
        if !is_str_like(&kind.ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    format!("cond-err kind expects str or string, found {}", kind.ty),
                    Some(args[0].span),
                )
                .expected("str"),
            );
        }
        let message = self.check_expr(&args[1], env, Some(&Type::Str));
        if !is_str_like(&message.ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    format!(
                        "cond-err message expects str or string, found {}",
                        message.ty
                    ),
                    Some(args[1].span),
                )
                .expected("str"),
            );
        }
        TypedExpr {
            kind: TypedExprKind::CondErr {
                kind: Box::new(kind),
                message: Box::new(message),
            },
            ty: Type::Struct("Condition".to_owned()),
            span: expression.span,
        }
    }

    fn check_yield(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "yield", 1, args.len());
        }
        let Some(elem_ty) = self.current_yield_type.clone() else {
            self.diagnostics.push(Diagnostic::error(
                "LST3018",
                "yield is only valid inside a defgen generator body",
                Some(expression.span),
            ));
            return TypedExpr::error(expression.span);
        };
        let mut val = self.check_expr(&args[0], env, Some(&elem_ty));
        unify_or_report(
            &mut self.diagnostics,
            &val.ty,
            &elem_ty,
            args[0].span,
            "yield value",
        );
        force_type(&mut val, &elem_ty);
        default_inference(&mut val);
        TypedExpr {
            kind: TypedExprKind::Yield(Box::new(val)),
            ty: Type::Unit,
            span: expression.span,
        }
    }

    fn check_gen_next(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "gen-next!", 1, args.len());
        }
        let Some(place) = self.check_place(&args[0], env) else {
            return TypedExpr::error(expression.span);
        };
        let elem_ty = match peel_references(&place.ty) {
            Type::Iter(inner) => *inner,
            Type::Error => Type::Error,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!(
                            "gen-next! expects (iter T) or (mutref (iter T)), found {}",
                            other
                        ),
                        Some(args[0].span),
                    )
                    .expected("(iter T)")
                    .actual(other.to_string()),
                );
                Type::Error
            }
        };
        TypedExpr {
            kind: TypedExprKind::GenNext(Box::new(place)),
            ty: Type::Generic {
                name: "Maybe".to_owned(),
                args: vec![elem_ty],
            },
            span: expression.span,
        }
    }

    /// `(await future)` — only valid directly inside an `async fn` body
    /// (`defasync` or an `(async ...)` extern), never inside a synchronous
    /// closure or letrec binding.
    fn check_await(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "await", 1, args.len());
        }
        if !self.current_async {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3042",
                    "await is only valid inside an async function (defasync or an async defextern)",
                    Some(expression.span),
                )
                .help("wrap the call in defasync or use block-on/spawn-local at a sync boundary"),
            );
            return TypedExpr::error(expression.span);
        }
        let future_expected = expected.map(|ty| Type::Future(Box::new(ty.clone())));
        let mut future = self.check_expr(&args[0], env, future_expected.as_ref());
        default_inference(&mut future);
        let inner = match future.ty.strip_lifetimes() {
            Type::Future(inner) => *inner,
            Type::Error => Type::Error,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3042",
                        format!("await expects a (future T) value, found {}", other),
                        Some(args[0].span),
                    )
                    .expected("(future T)")
                    .actual(other.to_string()),
                );
                Type::Error
            }
        };
        TypedExpr {
            kind: TypedExprKind::Await(Box::new(future)),
            ty: inner,
            span: expression.span,
        }
    }

    /// `(spawn-local future)` — schedules a `(future unit)` on the JS event
    /// loop; only valid on the wasm-bindgen browser ABI with
    /// `wasm-bindgen-futures` in `[crates]`.
    fn check_spawn_local(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "spawn-local", 1, args.len());
        }
        if self.browser_abi != BrowserAbi::Bindgen {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3042",
                    "spawn-local is only valid on the wasm-bindgen browser target",
                    Some(expression.span),
                )
                .help("use block-on on native targets or build with --web and wasm-bindgen"),
            );
            return TypedExpr::error(expression.span);
        }
        if !self.wasm_bindgen_futures {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3042",
                    "spawn-local requires the wasm-bindgen-futures crate",
                    Some(expression.span),
                )
                .help("add wasm-bindgen-futures to [crates] in lust.toml"),
            );
            return TypedExpr::error(expression.span);
        }
        let expected_future = Type::Future(Box::new(Type::Unit));
        let mut future = self.check_expr(&args[0], env, Some(&expected_future));
        default_inference(&mut future);
        let unit = matches!(
            future.ty.strip_lifetimes(),
            Type::Future(ref inner) if matches!(inner.as_ref().strip_lifetimes(), Type::Unit | Type::Error)
        );
        if !unit {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3042",
                    format!(
                        "spawn-local requires a (future unit) value, found {}",
                        future.ty
                    ),
                    Some(args[0].span),
                )
                .expected("(future unit)")
                .actual(future.ty.to_string()),
            );
            return TypedExpr::error(expression.span);
        }
        TypedExpr {
            kind: TypedExprKind::SpawnLocal(Box::new(future)),
            ty: Type::Unit,
            span: expression.span,
        }
    }

    /// `(block-on future)` — parks the current thread until a `(future T)`
    /// completes; native targets only.
    fn check_block_on(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "block-on", 1, args.len());
        }
        if self.browser_abi.is_browser() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3042",
                    "block-on is unavailable on browser targets",
                    Some(expression.span),
                )
                .help("use spawn-local on the wasm-bindgen browser target"),
            );
            return TypedExpr::error(expression.span);
        }
        let future_expected = expected.map(|ty| Type::Future(Box::new(ty.clone())));
        let mut future = self.check_expr(&args[0], env, future_expected.as_ref());
        default_inference(&mut future);
        let inner = match future.ty.strip_lifetimes() {
            Type::Future(inner) => *inner,
            Type::Error => Type::Error,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3042",
                        format!("block-on expects a (future T) value, found {}", other),
                        Some(args[0].span),
                    )
                    .expected("(future T)")
                    .actual(other.to_string()),
                );
                Type::Error
            }
        };
        TypedExpr {
            kind: TypedExprKind::BlockOn(Box::new(future)),
            ty: inner,
            span: expression.span,
        }
    }

    /// `(wgsl "...")` — a checked WGSL string literal: naga validates the
    /// shader at compile time and the value emits as an ordinary `str`.
    fn check_wgsl_literal(&mut self, expression: &Expr, args: &[Expr]) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "wgsl", 1, args.len());
        }
        let arg = &args[0];
        let ExprKind::String(source) = &arg.kind else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "wgsl requires a string literal",
                    Some(arg.span),
                )
                .expected("(wgsl \"@fragment fn main() -> @location(0) vec4<f32> { return vec4(1.0); }\")"),
            );
            return TypedExpr::error(expression.span);
        };
        match crate::shader::validate(source) {
            Ok(()) => TypedExpr {
                kind: TypedExprKind::String(source.clone()),
                ty: Type::Str,
                span: expression.span,
            },
            Err(error) => {
                self.diagnostics
                    .push(crate::shader::literal_diagnostic(&error, arg.span, None));
                TypedExpr::error(expression.span)
            }
        }
    }

    fn check_prop(
        &mut self,
        expression: &Expr,
        head: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        use crate::typed::PropOp;
        let check_arity = |this: &mut Self, expected: usize| -> bool {
            if args.len() != expected {
                this.arity_error(expression, head, expected, args.len());
                false
            } else {
                true
            }
        };
        let is_str_like = |ty: &Type| {
            let s = ty.strip_lifetimes();
            matches!(s, Type::Str | Type::String | Type::Error)
                || matches!(&s, Type::Ref { inner, .. } if matches!(inner.as_ref(), Type::Str | Type::String))
        };
        let is_int = |ty: &Type| {
            let s = ty.strip_lifetimes();
            s.is_integer() || matches!(s, Type::InferInt | Type::Error)
        };
        let (op, typed_args, ty) = match head {
            "prop-check" => {
                if !check_arity(self, 3) {
                    return TypedExpr::error(expression.span);
                }
                let name = self.check_expr(&args[0], env, Some(&Type::Str));
                if !is_str_like(&name.ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("prop-check name expects str or string, found {}", name.ty),
                            Some(args[0].span),
                        )
                        .expected("str")
                        .actual(name.ty.to_string()),
                    );
                }
                let mut trials = self.check_expr(&args[1], env, Some(&Type::U64));
                if !is_int(&trials.ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("prop-check trials expects an integer, found {}", trials.ty),
                            Some(args[1].span),
                        )
                        .expected("integer")
                        .actual(trials.ty.to_string()),
                    );
                }
                default_inference(&mut trials);
                let pred_ty = Type::Fn {
                    params: vec![Type::U64],
                    ret: Box::new(Type::Bool),
                };
                let pred = self.check_expr(&args[2], env, Some(&pred_ty));
                unify_or_report(
                    &mut self.diagnostics,
                    &pred.ty,
                    &pred_ty,
                    args[2].span,
                    "prop-check predicate",
                );
                (PropOp::Check, vec![name, trials, pred], Type::Unit)
            }
            "prop-int" => {
                if !check_arity(self, 3) {
                    return TypedExpr::error(expression.span);
                }
                let mut seed = self.check_expr(&args[0], env, Some(&Type::U64));
                unify_or_report(
                    &mut self.diagnostics,
                    &seed.ty,
                    &Type::U64,
                    args[0].span,
                    "prop-int seed",
                );
                force_type(&mut seed, &Type::U64);
                default_inference(&mut seed);
                let mut lo = self.check_expr(&args[1], env, Some(&Type::I64));
                let mut hi = self.check_expr(&args[2], env, Some(&Type::I64));
                if !is_int(&lo.ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("prop-int lo expects an integer, found {}", lo.ty),
                            Some(args[1].span),
                        )
                        .expected("i64"),
                    );
                }
                if !is_int(&hi.ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("prop-int hi expects an integer, found {}", hi.ty),
                            Some(args[2].span),
                        )
                        .expected("i64"),
                    );
                }
                default_inference(&mut lo);
                default_inference(&mut hi);
                (PropOp::Int, vec![seed, lo, hi], Type::I64)
            }
            "prop-bool" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let mut seed = self.check_expr(&args[0], env, Some(&Type::U64));
                unify_or_report(
                    &mut self.diagnostics,
                    &seed.ty,
                    &Type::U64,
                    args[0].span,
                    "prop-bool seed",
                );
                force_type(&mut seed, &Type::U64);
                default_inference(&mut seed);
                (PropOp::Bool, vec![seed], Type::Bool)
            }
            "prop-string" => {
                if !check_arity(self, 2) {
                    return TypedExpr::error(expression.span);
                }
                let mut seed = self.check_expr(&args[0], env, Some(&Type::U64));
                unify_or_report(
                    &mut self.diagnostics,
                    &seed.ty,
                    &Type::U64,
                    args[0].span,
                    "prop-string seed",
                );
                force_type(&mut seed, &Type::U64);
                default_inference(&mut seed);
                let mut max_len = self.check_expr(&args[1], env, Some(&Type::Usize));
                if !is_int(&max_len.ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!(
                                "prop-string max-len expects an integer, found {}",
                                max_len.ty
                            ),
                            Some(args[1].span),
                        )
                        .expected("integer"),
                    );
                }
                default_inference(&mut max_len);
                (PropOp::String, vec![seed, max_len], Type::String)
            }
            _ => unreachable!(),
        };
        TypedExpr {
            kind: TypedExprKind::Prop {
                op,
                args: typed_args,
            },
            ty,
            span: expression.span,
        }
    }

    fn check_persistent(
        &mut self,
        expression: &Expr,
        head: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        use crate::typed::PersistentOp as P;
        let check_arity = |this: &mut Self, expected: usize| -> bool {
            if args.len() != expected {
                this.arity_error(expression, head, expected, args.len());
                false
            } else {
                true
            }
        };
        let maybe_ty = |inner: Type| Type::Generic {
            name: "Maybe".to_owned(),
            args: vec![inner],
        };
        let pair_ty = |a: Type, b: Type| Type::Generic {
            name: "Pair".to_owned(),
            args: vec![a, b],
        };
        let (op, typed_args, ty) = match head {
            "plist" => {
                if args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3003",
                            "plist requires an element type",
                            Some(expression.span),
                        )
                        .expected("(plist Type elem ...)"),
                    );
                    return TypedExpr::error(expression.span);
                }
                let elem_ty = match self.parse_scoped_type(&args[0]) {
                    Ok(t) => t,
                    Err(d) => {
                        self.diagnostics.push(d);
                        Type::Error
                    }
                };
                let mut elements = Vec::with_capacity(args.len() - 1);
                for arg in &args[1..] {
                    let mut t = self.check_expr(arg, env, Some(&elem_ty));
                    unify_or_report(
                        &mut self.diagnostics,
                        &t.ty,
                        &elem_ty,
                        arg.span,
                        "plist element",
                    );
                    force_type(&mut t, &elem_ty);
                    default_inference(&mut t);
                    elements.push(t);
                }
                (P::PListNew, elements, Type::PList(Box::new(elem_ty)))
            }
            "plist-cons" => {
                if !check_arity(self, 2) {
                    return TypedExpr::error(expression.span);
                }
                let tail = self.check_expr(&args[1], env, None);
                let elem_ty = match peel_references(&tail.ty) {
                    Type::PList(inner) => *inner,
                    Type::Error => Type::Error,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!(
                                    "plist-cons expects (plist T) as second argument, found {}",
                                    other
                                ),
                                Some(args[1].span),
                            )
                            .expected("(plist T)")
                            .actual(other.to_string()),
                        );
                        Type::Error
                    }
                };
                let mut item = self.check_expr(&args[0], env, Some(&elem_ty));
                unify_or_report(
                    &mut self.diagnostics,
                    &item.ty,
                    &elem_ty,
                    args[0].span,
                    "plist-cons element",
                );
                force_type(&mut item, &elem_ty);
                default_inference(&mut item);
                (
                    P::PListCons,
                    vec![item, tail],
                    Type::PList(Box::new(elem_ty)),
                )
            }
            "plist-head" | "plist-tail" | "plist-empty?" | "plist-len" | "plist-to-vec" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let list = self.check_expr(&args[0], env, None);
                let elem_ty = match peel_references(&list.ty) {
                    Type::PList(inner) => *inner,
                    Type::Error => Type::Error,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!("{} expects (plist T), found {}", head, other),
                                Some(args[0].span),
                            )
                            .expected("(plist T)")
                            .actual(other.to_string()),
                        );
                        Type::Error
                    }
                };
                let (op, ty) = match head {
                    "plist-head" => (P::PListHead, maybe_ty(elem_ty)),
                    "plist-tail" => (P::PListTail, maybe_ty(Type::PList(Box::new(elem_ty)))),
                    "plist-empty?" => (P::PListEmpty, Type::Bool),
                    "plist-len" => (P::PListLen, Type::Usize),
                    _ => (P::PListToVec, Type::Vec(Box::new(elem_ty))),
                };
                (op, vec![list], ty)
            }
            "pvec" => {
                if args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3003",
                            "pvec requires an element type",
                            Some(expression.span),
                        )
                        .expected("(pvec Type elem ...)"),
                    );
                    return TypedExpr::error(expression.span);
                }
                let elem_ty = match self.parse_scoped_type(&args[0]) {
                    Ok(t) => t,
                    Err(d) => {
                        self.diagnostics.push(d);
                        Type::Error
                    }
                };
                let mut elements = Vec::with_capacity(args.len() - 1);
                for arg in &args[1..] {
                    let mut t = self.check_expr(arg, env, Some(&elem_ty));
                    unify_or_report(
                        &mut self.diagnostics,
                        &t.ty,
                        &elem_ty,
                        arg.span,
                        "pvec element",
                    );
                    force_type(&mut t, &elem_ty);
                    default_inference(&mut t);
                    elements.push(t);
                }
                (P::PVecNew, elements, Type::PVec(Box::new(elem_ty)))
            }
            "pvec-push" => {
                if !check_arity(self, 2) {
                    return TypedExpr::error(expression.span);
                }
                let vec_expr = self.check_expr(&args[0], env, None);
                let elem_ty = match peel_references(&vec_expr.ty) {
                    Type::PVec(inner) => *inner,
                    Type::Error => Type::Error,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!("pvec-push expects (pvec T), found {}", other),
                                Some(args[0].span),
                            )
                            .expected("(pvec T)")
                            .actual(other.to_string()),
                        );
                        Type::Error
                    }
                };
                let mut item = self.check_expr(&args[1], env, Some(&elem_ty));
                unify_or_report(
                    &mut self.diagnostics,
                    &item.ty,
                    &elem_ty,
                    args[1].span,
                    "pvec-push element",
                );
                force_type(&mut item, &elem_ty);
                default_inference(&mut item);
                (
                    P::PVecPush,
                    vec![vec_expr, item],
                    Type::PVec(Box::new(elem_ty)),
                )
            }
            "pvec-get" => {
                if !check_arity(self, 2) {
                    return TypedExpr::error(expression.span);
                }
                let vec_expr = self.check_expr(&args[0], env, None);
                let elem_ty = match peel_references(&vec_expr.ty) {
                    Type::PVec(inner) => *inner,
                    Type::Error => Type::Error,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!("pvec-get expects (pvec T), found {}", other),
                                Some(args[0].span),
                            )
                            .expected("(pvec T)")
                            .actual(other.to_string()),
                        );
                        Type::Error
                    }
                };
                let mut idx = self.check_expr(&args[1], env, Some(&Type::Usize));
                if !(idx.ty.strip_lifetimes().is_integer()
                    || matches!(idx.ty, Type::InferInt | Type::Error))
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("pvec-get index must be an integer, found {}", idx.ty),
                            Some(args[1].span),
                        )
                        .expected("usize")
                        .actual(idx.ty.to_string()),
                    );
                }
                default_inference(&mut idx);
                (P::PVecGet, vec![vec_expr, idx], maybe_ty(elem_ty))
            }
            "pvec-set" => {
                if !check_arity(self, 3) {
                    return TypedExpr::error(expression.span);
                }
                let vec_expr = self.check_expr(&args[0], env, None);
                let elem_ty = match peel_references(&vec_expr.ty) {
                    Type::PVec(inner) => *inner,
                    Type::Error => Type::Error,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!("pvec-set expects (pvec T), found {}", other),
                                Some(args[0].span),
                            )
                            .expected("(pvec T)")
                            .actual(other.to_string()),
                        );
                        Type::Error
                    }
                };
                let mut idx = self.check_expr(&args[1], env, Some(&Type::Usize));
                if !(idx.ty.strip_lifetimes().is_integer()
                    || matches!(idx.ty, Type::InferInt | Type::Error))
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("pvec-set index must be an integer, found {}", idx.ty),
                            Some(args[1].span),
                        )
                        .expected("usize")
                        .actual(idx.ty.to_string()),
                    );
                }
                default_inference(&mut idx);
                let mut item = self.check_expr(&args[2], env, Some(&elem_ty));
                unify_or_report(
                    &mut self.diagnostics,
                    &item.ty,
                    &elem_ty,
                    args[2].span,
                    "pvec-set element",
                );
                force_type(&mut item, &elem_ty);
                default_inference(&mut item);
                (
                    P::PVecSet,
                    vec![vec_expr, idx, item],
                    Type::PVec(Box::new(elem_ty)),
                )
            }
            "pvec-pop" | "pvec-len" | "pvec-empty?" | "pvec-to-vec" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let vec_expr = self.check_expr(&args[0], env, None);
                let elem_ty = match peel_references(&vec_expr.ty) {
                    Type::PVec(inner) => *inner,
                    Type::Error => Type::Error,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!("{} expects (pvec T), found {}", head, other),
                                Some(args[0].span),
                            )
                            .expected("(pvec T)")
                            .actual(other.to_string()),
                        );
                        Type::Error
                    }
                };
                let (op, ty) = match head {
                    "pvec-pop" => (P::PVecPop, maybe_ty(Type::PVec(Box::new(elem_ty)))),
                    "pvec-len" => (P::PVecLen, Type::Usize),
                    "pvec-empty?" => (P::PVecEmpty, Type::Bool),
                    _ => (P::PVecToVec, Type::Vec(Box::new(elem_ty))),
                };
                (op, vec![vec_expr], ty)
            }
            "pmap" => {
                if !check_arity(self, 2) {
                    return TypedExpr::error(expression.span);
                }
                let k = match self.parse_scoped_type(&args[0]) {
                    Ok(t) => t,
                    Err(d) => {
                        self.diagnostics.push(d);
                        Type::Error
                    }
                };
                let v = match self.parse_scoped_type(&args[1]) {
                    Ok(t) => t,
                    Err(d) => {
                        self.diagnostics.push(d);
                        Type::Error
                    }
                };
                (P::PMapNew, Vec::new(), Type::PMap(Box::new(k), Box::new(v)))
            }
            "pmap-insert" => {
                if !check_arity(self, 3) {
                    return TypedExpr::error(expression.span);
                }
                let map = self.check_expr(&args[0], env, None);
                let (k_ty, v_ty) = match peel_references(&map.ty) {
                    Type::PMap(k, v) => (*k, *v),
                    Type::Error => (Type::Error, Type::Error),
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!("pmap-insert expects (pmap K V), found {}", other),
                                Some(args[0].span),
                            )
                            .expected("(pmap K V)")
                            .actual(other.to_string()),
                        );
                        (Type::Error, Type::Error)
                    }
                };
                let mut key = self.check_expr(&args[1], env, Some(&k_ty));
                unify_or_report(
                    &mut self.diagnostics,
                    &key.ty,
                    &k_ty,
                    args[1].span,
                    "pmap-insert key",
                );
                force_type(&mut key, &k_ty);
                default_inference(&mut key);
                let mut val = self.check_expr(&args[2], env, Some(&v_ty));
                unify_or_report(
                    &mut self.diagnostics,
                    &val.ty,
                    &v_ty,
                    args[2].span,
                    "pmap-insert value",
                );
                force_type(&mut val, &v_ty);
                default_inference(&mut val);
                (
                    P::PMapInsert,
                    vec![map, key, val],
                    Type::PMap(Box::new(k_ty), Box::new(v_ty)),
                )
            }
            "pmap-remove" | "pmap-get" | "pmap-contains?" => {
                if !check_arity(self, 2) {
                    return TypedExpr::error(expression.span);
                }
                let map = self.check_expr(&args[0], env, None);
                let (k_ty, v_ty) = match peel_references(&map.ty) {
                    Type::PMap(k, v) => (*k, *v),
                    Type::Error => (Type::Error, Type::Error),
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!("{} expects (pmap K V), found {}", head, other),
                                Some(args[0].span),
                            )
                            .expected("(pmap K V)")
                            .actual(other.to_string()),
                        );
                        (Type::Error, Type::Error)
                    }
                };
                let mut key = self.check_expr(&args[1], env, Some(&k_ty));
                unify_or_report(
                    &mut self.diagnostics,
                    &key.ty,
                    &k_ty,
                    args[1].span,
                    "pmap key",
                );
                force_type(&mut key, &k_ty);
                default_inference(&mut key);
                let (op, ty) = match head {
                    "pmap-remove" => (P::PMapRemove, Type::PMap(Box::new(k_ty), Box::new(v_ty))),
                    "pmap-get" => (P::PMapGet, maybe_ty(v_ty)),
                    _ => (P::PMapContains, Type::Bool),
                };
                (op, vec![map, key], ty)
            }
            "pmap-len" | "pmap-keys" | "pmap-entries" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let map = self.check_expr(&args[0], env, None);
                let (k_ty, v_ty) = match peel_references(&map.ty) {
                    Type::PMap(k, v) => (*k, *v),
                    Type::Error => (Type::Error, Type::Error),
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!("{} expects (pmap K V), found {}", head, other),
                                Some(args[0].span),
                            )
                            .expected("(pmap K V)")
                            .actual(other.to_string()),
                        );
                        (Type::Error, Type::Error)
                    }
                };
                let (op, ty) = match head {
                    "pmap-len" => (P::PMapLen, Type::Usize),
                    "pmap-keys" => (P::PMapKeys, Type::Vec(Box::new(k_ty))),
                    _ => (P::PMapEntries, Type::Vec(Box::new(pair_ty(k_ty, v_ty)))),
                };
                (op, vec![map], ty)
            }
            "pset" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let elem_ty = match self.parse_scoped_type(&args[0]) {
                    Ok(t) => t,
                    Err(d) => {
                        self.diagnostics.push(d);
                        Type::Error
                    }
                };
                (P::PSetNew, Vec::new(), Type::PSet(Box::new(elem_ty)))
            }
            "pset-insert" | "pset-remove" | "pset-contains?" => {
                if !check_arity(self, 2) {
                    return TypedExpr::error(expression.span);
                }
                let set = self.check_expr(&args[0], env, None);
                let elem_ty = match peel_references(&set.ty) {
                    Type::PSet(inner) => *inner,
                    Type::Error => Type::Error,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!("{} expects (pset T), found {}", head, other),
                                Some(args[0].span),
                            )
                            .expected("(pset T)")
                            .actual(other.to_string()),
                        );
                        Type::Error
                    }
                };
                let mut elem = self.check_expr(&args[1], env, Some(&elem_ty));
                unify_or_report(
                    &mut self.diagnostics,
                    &elem.ty,
                    &elem_ty,
                    args[1].span,
                    "pset element",
                );
                force_type(&mut elem, &elem_ty);
                default_inference(&mut elem);
                let (op, ty) = match head {
                    "pset-insert" => (P::PSetInsert, Type::PSet(Box::new(elem_ty))),
                    "pset-remove" => (P::PSetRemove, Type::PSet(Box::new(elem_ty))),
                    _ => (P::PSetContains, Type::Bool),
                };
                (op, vec![set, elem], ty)
            }
            "pset-len" | "pset-to-vec" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let set = self.check_expr(&args[0], env, None);
                let elem_ty = match peel_references(&set.ty) {
                    Type::PSet(inner) => *inner,
                    Type::Error => Type::Error,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!("{} expects (pset T), found {}", head, other),
                                Some(args[0].span),
                            )
                            .expected("(pset T)")
                            .actual(other.to_string()),
                        );
                        Type::Error
                    }
                };
                let (op, ty) = if head == "pset-len" {
                    (P::PSetLen, Type::Usize)
                } else {
                    (P::PSetToVec, Type::Vec(Box::new(elem_ty)))
                };
                (op, vec![set], ty)
            }
            _ => unreachable!(),
        };
        TypedExpr {
            kind: TypedExprKind::Persistent {
                op,
                args: typed_args,
            },
            ty,
            span: expression.span,
        }
    }

    fn check_sexpr_quote(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        is_quasi: bool,
    ) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(
                expression,
                if is_quasi { "quasiquote" } else { "quote" },
                1,
                args.len(),
            );
        }
        let template = self.build_sexpr_template(&args[0], env, is_quasi, usize::from(is_quasi));
        TypedExpr {
            kind: TypedExprKind::SExprQuote(template),
            ty: Type::SExpr,
            span: expression.span,
        }
    }

    fn build_sexpr_template(
        &mut self,
        expr: &Expr,
        env: &mut Env,
        is_quasi: bool,
        depth: usize,
    ) -> crate::typed::SExprTemplate {
        use crate::typed::{SExprTemplate as T, SExprTemplateItem as I};
        match &expr.kind {
            ExprKind::Symbol(s) => T::Sym(s.clone()),
            ExprKind::Integer(raw) => {
                let parsed = raw.replace('_', "").parse::<i64>().unwrap_or_else(|_| {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3004",
                        format!("quoted integer '{}' does not fit in i64", raw),
                        Some(expr.span),
                    ));
                    0
                });
                T::Int(parsed)
            }
            ExprKind::Float(raw) => {
                let parsed = raw.replace('_', "").parse::<f64>().unwrap_or(0.0);
                T::Float(parsed)
            }
            ExprKind::String(s) => T::Str(s.clone()),
            ExprKind::Bool(b) => T::Bool(*b),
            ExprKind::Char(c) => T::Char(*c),
            ExprKind::List(items) => {
                if is_quasi
                    && depth == 1
                    && items
                        .first()
                        .is_some_and(|h| h.is_symbol("unquote-splicing"))
                {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "unquote-splicing is only valid inside a quasiquote list",
                        Some(expr.span),
                    ));
                    return T::List(Vec::new());
                }
                if is_quasi
                    && depth == 1
                    && items.first().is_some_and(|h| h.is_symbol("unquote"))
                    && items.len() == 2
                {
                    let inner = self.check_expr(&items[1], env, Some(&Type::SExpr));
                    if !matches!(peel_references(&inner.ty), Type::SExpr | Type::Error) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!("unquote expects sexpr or (ref sexpr), found {}", inner.ty),
                                Some(items[1].span),
                            )
                            .expected("sexpr")
                            .actual(inner.ty.to_string())
                            .help(
                                "wrap values explicitly with sexpr-sym, sexpr-int, sexpr-str, etc.",
                            ),
                        );
                    }
                    return T::List(vec![I::Unquote(inner)]);
                }
                let next_depth = if is_quasi {
                    if items.first().is_some_and(|h| h.is_symbol("quasiquote")) {
                        depth + 1
                    } else if items
                        .first()
                        .is_some_and(|h| h.is_symbol("unquote") || h.is_symbol("unquote-splicing"))
                        && depth > 1
                    {
                        depth - 1
                    } else {
                        depth
                    }
                } else {
                    0
                };
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    if is_quasi
                        && next_depth == 1
                        && let Some(sub) = item.as_list()
                        && sub.len() == 2
                    {
                        if sub[0].is_symbol("unquote") {
                            let val = self.check_expr(&sub[1], env, Some(&Type::SExpr));
                            if !matches!(peel_references(&val.ty), Type::SExpr | Type::Error) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "LST3004",
                                        format!(
                                            "unquote expects sexpr or (ref sexpr), found {}",
                                            val.ty
                                        ),
                                        Some(sub[1].span),
                                    )
                                    .expected("sexpr")
                                    .actual(val.ty.to_string())
                                    .help("wrap values explicitly with sexpr-sym, sexpr-int, sexpr-str, etc."),
                                );
                            }
                            out.push(I::Unquote(val));
                            continue;
                        }
                        if sub[0].is_symbol("unquote-splicing") {
                            let expected_vec = Type::Vec(Box::new(Type::SExpr));
                            let val = self.check_expr(&sub[1], env, Some(&expected_vec));
                            let ok = matches!(
                                peel_references(&val.ty),
                                Type::Vec(inner) if matches!(inner.as_ref(), Type::SExpr | Type::Error)
                            ) || matches!(val.ty, Type::Error);
                            if !ok {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "LST3004",
                                        format!(
                                            "unquote-splicing expects (vec sexpr) or (ref (vec sexpr)), found {}",
                                            val.ty
                                        ),
                                        Some(sub[1].span),
                                    )
                                    .expected("(vec sexpr)")
                                    .actual(val.ty.to_string()),
                                );
                            }
                            out.push(I::Splice(val));
                            continue;
                        }
                    }
                    out.push(I::Item(
                        self.build_sexpr_template(item, env, is_quasi, next_depth),
                    ));
                }
                T::List(out)
            }
        }
    }

    fn check_sexpr_op(
        &mut self,
        expression: &Expr,
        head: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        use crate::typed::SExprOp;
        if args.len() != 1 {
            return self.arity_error(expression, head, 1, args.len());
        }
        let is_str_like = |ty: &Type| {
            let s = ty.strip_lifetimes();
            matches!(s, Type::Str | Type::String | Type::Error)
                || matches!(&s, Type::Ref { inner, .. } if matches!(inner.as_ref(), Type::Str | Type::String))
        };
        let (op, mut arg, ty) = match head {
            "sexpr-sym" | "sexpr-str" => {
                let a = self.check_expr(&args[0], env, Some(&Type::Str));
                if !is_str_like(&a.ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("{} expects str or string, found {}", head, a.ty),
                            Some(args[0].span),
                        )
                        .expected("str")
                        .actual(a.ty.to_string()),
                    );
                }
                let op = if head == "sexpr-sym" {
                    SExprOp::Sym
                } else {
                    SExprOp::Str
                };
                (op, a, Type::SExpr)
            }
            "sexpr-int" => {
                let mut a = self.check_expr(&args[0], env, Some(&Type::I64));
                unify_or_report(
                    &mut self.diagnostics,
                    &a.ty,
                    &Type::I64,
                    args[0].span,
                    "sexpr-int argument",
                );
                force_type(&mut a, &Type::I64);
                (SExprOp::Int, a, Type::SExpr)
            }
            "sexpr-float" => {
                let mut a = self.check_expr(&args[0], env, Some(&Type::F64));
                unify_or_report(
                    &mut self.diagnostics,
                    &a.ty,
                    &Type::F64,
                    args[0].span,
                    "sexpr-float argument",
                );
                force_type(&mut a, &Type::F64);
                (SExprOp::Float, a, Type::SExpr)
            }
            "sexpr-bool" => {
                let a = self.check_expr(&args[0], env, Some(&Type::Bool));
                unify_or_report(
                    &mut self.diagnostics,
                    &a.ty,
                    &Type::Bool,
                    args[0].span,
                    "sexpr-bool argument",
                );
                (SExprOp::Bool, a, Type::SExpr)
            }
            "sexpr-char" => {
                let a = self.check_expr(&args[0], env, Some(&Type::Char));
                unify_or_report(
                    &mut self.diagnostics,
                    &a.ty,
                    &Type::Char,
                    args[0].span,
                    "sexpr-char argument",
                );
                (SExprOp::Char, a, Type::SExpr)
            }
            "sexpr-list" => {
                let expected_vec = Type::Vec(Box::new(Type::SExpr));
                let a = self.check_expr(&args[0], env, Some(&expected_vec));
                unify_or_report(
                    &mut self.diagnostics,
                    &a.ty,
                    &expected_vec,
                    args[0].span,
                    "sexpr-list argument",
                );
                (SExprOp::List, a, Type::SExpr)
            }
            "sexpr-to-string" | "sexpr-tag" | "sexpr-items" => {
                let a = self.check_expr(&args[0], env, Some(&Type::SExpr));
                if !matches!(peel_references(&a.ty), Type::SExpr | Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("{} expects sexpr or (ref sexpr), found {}", head, a.ty),
                            Some(args[0].span),
                        )
                        .expected("sexpr")
                        .actual(a.ty.to_string()),
                    );
                }
                let (op, ty) = match head {
                    "sexpr-to-string" => (SExprOp::ToString, Type::String),
                    "sexpr-tag" => (SExprOp::Tag, Type::String),
                    _ => (
                        SExprOp::Items,
                        Type::Generic {
                            name: "Maybe".to_owned(),
                            args: vec![Type::Vec(Box::new(Type::SExpr))],
                        },
                    ),
                };
                (op, a, ty)
            }
            _ => unreachable!(),
        };
        default_inference(&mut arg);
        TypedExpr {
            kind: TypedExprKind::SExprOp {
                op,
                args: vec![arg],
            },
            ty,
            span: expression.span,
        }
    }

    fn check_numeric_tower(
        &mut self,
        expression: &Expr,
        head: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        use crate::typed::NumericTowerOp;
        let check_arity = |this: &mut Self, expected: usize| -> bool {
            if args.len() != expected {
                this.arity_error(expression, head, expected, args.len());
                false
            } else {
                true
            }
        };
        let is_int = |ty: &Type| {
            let s = ty.strip_lifetimes();
            s.is_integer() || matches!(s, Type::InferInt | Type::Error)
        };
        let is_str_like = |ty: &Type| {
            let s = ty.strip_lifetimes();
            matches!(s, Type::Str | Type::String | Type::Error)
                || matches!(&s, Type::Ref { inner, .. } if matches!(inner.as_ref(), Type::Str | Type::String))
        };
        let is_big_like = |ty: &Type| {
            let s = peel_references(ty);
            matches!(s, Type::BigInt | Type::Error)
        };
        let is_rat_like = |ty: &Type| {
            let s = peel_references(ty);
            matches!(s, Type::Rational | Type::Error)
        };
        let expect_f64 = |this: &mut Self, arg: &Expr, env: &mut Env| -> TypedExpr {
            let mut t = this.check_expr(arg, env, Some(&Type::F64));
            unify_or_report(
                &mut this.diagnostics,
                &t.ty,
                &Type::F64,
                arg.span,
                &format!("{} argument", head),
            );
            force_type(&mut t, &Type::F64);
            default_inference(&mut t);
            t
        };
        let expect_big = |this: &mut Self, arg: &Expr, env: &mut Env| -> TypedExpr {
            let t = this.check_expr(arg, env, Some(&Type::BigInt));
            if !is_big_like(&t.ty) {
                this.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("{} expects bigint or (ref bigint), found {}", head, t.ty),
                        Some(arg.span),
                    )
                    .expected("bigint")
                    .actual(t.ty.to_string()),
                );
            }
            t
        };
        let expect_rat = |this: &mut Self, arg: &Expr, env: &mut Env| -> TypedExpr {
            let t = this.check_expr(arg, env, Some(&Type::Rational));
            if !is_rat_like(&t.ty) {
                this.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!(
                            "{} expects rational or (ref rational), found {}",
                            head, t.ty
                        ),
                        Some(arg.span),
                    )
                    .expected("rational")
                    .actual(t.ty.to_string()),
                );
            }
            t
        };
        let expect_cx = |this: &mut Self, arg: &Expr, env: &mut Env| -> TypedExpr {
            let t = this.check_expr(arg, env, Some(&Type::Complex));
            let s = peel_references(&t.ty);
            if !matches!(s, Type::Complex | Type::Error) {
                this.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("{} expects complex, found {}", head, t.ty),
                        Some(arg.span),
                    )
                    .expected("complex")
                    .actual(t.ty.to_string()),
                );
            }
            t
        };
        let result_ty = |ok: Type| Type::Generic {
            name: "Result".to_owned(),
            args: vec![ok, Type::String],
        };
        let (op, typed_args, ty) = match head {
            "bigint" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let mut a = self.check_expr(&args[0], env, Some(&Type::I64));
                if !is_int(&a.ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("bigint expects an integer, found {}", a.ty),
                            Some(args[0].span),
                        )
                        .expected("integer")
                        .actual(a.ty.to_string()),
                    );
                }
                default_inference(&mut a);
                (NumericTowerOp::BigIntFromInt, vec![a], Type::BigInt)
            }
            "parse-bigint" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let a = self.check_expr(&args[0], env, Some(&Type::Str));
                if !is_str_like(&a.ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("parse-bigint expects str or string, found {}", a.ty),
                            Some(args[0].span),
                        )
                        .expected("str")
                        .actual(a.ty.to_string()),
                    );
                }
                (
                    NumericTowerOp::ParseBigInt,
                    vec![a],
                    result_ty(Type::BigInt),
                )
            }
            "big-add" | "big-sub" | "big-mul" | "big-div" | "big-rem" | "big-gcd" => {
                if !check_arity(self, 2) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_big(self, &args[0], env);
                let b = expect_big(self, &args[1], env);
                let op = match head {
                    "big-add" => NumericTowerOp::BigAdd,
                    "big-sub" => NumericTowerOp::BigSub,
                    "big-mul" => NumericTowerOp::BigMul,
                    "big-div" => NumericTowerOp::BigDiv,
                    "big-rem" => NumericTowerOp::BigRem,
                    _ => NumericTowerOp::BigGcd,
                };
                (op, vec![a, b], Type::BigInt)
            }
            "big-neg" | "big-abs" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_big(self, &args[0], env);
                let op = if head == "big-neg" {
                    NumericTowerOp::BigNeg
                } else {
                    NumericTowerOp::BigAbs
                };
                (op, vec![a], Type::BigInt)
            }
            "big-pow" => {
                if !check_arity(self, 2) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_big(self, &args[0], env);
                let mut e = self.check_expr(&args[1], env, Some(&Type::U64));
                if !is_int(&e.ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("big-pow exponent must be an integer, found {}", e.ty),
                            Some(args[1].span),
                        )
                        .expected("integer")
                        .actual(e.ty.to_string()),
                    );
                }
                default_inference(&mut e);
                (NumericTowerOp::BigPow, vec![a, e], Type::BigInt)
            }
            "big-to-i64" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_big(self, &args[0], env);
                (NumericTowerOp::BigToI64, vec![a], result_ty(Type::I64))
            }
            "big-to-string" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_big(self, &args[0], env);
                (NumericTowerOp::BigToString, vec![a], Type::String)
            }
            "rational" => {
                if !check_arity(self, 2) {
                    return TypedExpr::error(expression.span);
                }
                let mut a = self.check_expr(&args[0], env, None);
                let mut b = self.check_expr(&args[1], env, None);
                default_inference(&mut a);
                default_inference(&mut b);
                let a_big = matches!(peel_references(&a.ty), Type::BigInt);
                let b_big = matches!(peel_references(&b.ty), Type::BigInt);
                let a_int = a.ty.strip_lifetimes().is_integer();
                let b_int = b.ty.strip_lifetimes().is_integer();
                let op = if a_big && b_big {
                    NumericTowerOp::RationalFromBigInts
                } else if a_int && b_int {
                    NumericTowerOp::RationalFromInts
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!(
                                "rational requires either two integers or two bigints (no implicit mixed promotion), found {} and {}",
                                a.ty, b.ty
                            ),
                            Some(expression.span),
                        )
                        .expected("(bigint, bigint) or (int, int)"),
                    );
                    NumericTowerOp::RationalFromBigInts
                };
                (op, vec![a, b], Type::Rational)
            }
            "rat-num" | "rat-den" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_rat(self, &args[0], env);
                let op = if head == "rat-num" {
                    NumericTowerOp::RatNum
                } else {
                    NumericTowerOp::RatDen
                };
                (op, vec![a], Type::BigInt)
            }
            "rat-add" | "rat-sub" | "rat-mul" | "rat-div" => {
                if !check_arity(self, 2) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_rat(self, &args[0], env);
                let b = expect_rat(self, &args[1], env);
                let op = match head {
                    "rat-add" => NumericTowerOp::RatAdd,
                    "rat-sub" => NumericTowerOp::RatSub,
                    "rat-mul" => NumericTowerOp::RatMul,
                    _ => NumericTowerOp::RatDiv,
                };
                (op, vec![a, b], Type::Rational)
            }
            "rat-neg" | "rat-abs" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_rat(self, &args[0], env);
                let op = if head == "rat-neg" {
                    NumericTowerOp::RatNeg
                } else {
                    NumericTowerOp::RatAbs
                };
                (op, vec![a], Type::Rational)
            }
            "rat-to-f64" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_rat(self, &args[0], env);
                (NumericTowerOp::RatToF64, vec![a], Type::F64)
            }
            "rat-to-string" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_rat(self, &args[0], env);
                (NumericTowerOp::RatToString, vec![a], Type::String)
            }
            "complex" => {
                if !check_arity(self, 2) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_f64(self, &args[0], env);
                let b = expect_f64(self, &args[1], env);
                (NumericTowerOp::ComplexNew, vec![a, b], Type::Complex)
            }
            "cx-re" | "cx-im" | "cx-abs" | "cx-norm" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_cx(self, &args[0], env);
                let op = match head {
                    "cx-re" => NumericTowerOp::CxRe,
                    "cx-im" => NumericTowerOp::CxIm,
                    "cx-abs" => NumericTowerOp::CxAbs,
                    _ => NumericTowerOp::CxNorm,
                };
                (op, vec![a], Type::F64)
            }
            "cx-add" | "cx-sub" | "cx-mul" | "cx-div" => {
                if !check_arity(self, 2) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_cx(self, &args[0], env);
                let b = expect_cx(self, &args[1], env);
                let op = match head {
                    "cx-add" => NumericTowerOp::CxAdd,
                    "cx-sub" => NumericTowerOp::CxSub,
                    "cx-mul" => NumericTowerOp::CxMul,
                    _ => NumericTowerOp::CxDiv,
                };
                (op, vec![a, b], Type::Complex)
            }
            "cx-neg" | "cx-conj" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_cx(self, &args[0], env);
                let op = if head == "cx-neg" {
                    NumericTowerOp::CxNeg
                } else {
                    NumericTowerOp::CxConj
                };
                (op, vec![a], Type::Complex)
            }
            "cx-to-string" => {
                if !check_arity(self, 1) {
                    return TypedExpr::error(expression.span);
                }
                let a = expect_cx(self, &args[0], env);
                (NumericTowerOp::CxToString, vec![a], Type::String)
            }
            _ => unreachable!(),
        };
        TypedExpr {
            kind: TypedExprKind::NumericTower {
                op,
                args: typed_args,
            },
            ty,
            span: expression.span,
        }
    }

    fn check_dynamic_wind(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() != 3 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "dynamic-wind expects 3 argument(s) but received {}",
                        args.len()
                    ),
                    Some(expression.span),
                )
                .expected("(dynamic-wind before-thunk body-thunk after-thunk)"),
            );
            return TypedExpr::error(expression.span);
        }
        let unit_thunk = Type::Fn {
            params: Vec::new(),
            ret: Box::new(Type::Unit),
        };
        let before = self.check_expr(&args[0], env, Some(&unit_thunk));
        unify_or_report(
            &mut self.diagnostics,
            &before.ty,
            &unit_thunk,
            args[0].span,
            "dynamic-wind before thunk",
        );
        let expected_thunk = expected.map(|ret| Type::Fn {
            params: Vec::new(),
            ret: Box::new(ret.clone()),
        });
        let thunk = self.check_expr(&args[1], env, expected_thunk.as_ref());
        let result_ty = match callable_type(&thunk.ty) {
            Some((params, ret)) => {
                if !params.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3003",
                            format!(
                                "dynamic-wind body thunk must take 0 parameters, found {}",
                                params.len()
                            ),
                            Some(args[1].span),
                        )
                        .expected("(fn () T)"),
                    );
                }
                *ret
            }
            None => {
                if !matches!(thunk.ty, Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3041",
                            format!(
                                "dynamic-wind body thunk must be a function (fn () T), found {}",
                                thunk.ty
                            ),
                            Some(args[1].span),
                        )
                        .expected("(fn () T)"),
                    );
                }
                Type::Error
            }
        };
        let after = self.check_expr(&args[2], env, Some(&unit_thunk));
        unify_or_report(
            &mut self.diagnostics,
            &after.ty,
            &unit_thunk,
            args[2].span,
            "dynamic-wind after thunk",
        );
        TypedExpr {
            kind: TypedExprKind::DynamicWind {
                before: Box::new(before),
                thunk: Box::new(thunk),
                after: Box::new(after),
            },
            ty: result_ty,
            span: expression.span,
        }
    }

    fn check_unwind_protect(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "unwind-protect requires a body expression and at least one cleanup expression",
                    Some(expression.span),
                )
                .expected("(unwind-protect body cleanup ...)"),
            );
            return TypedExpr::error(expression.span);
        }
        let body = self.check_expr(&args[0], env, expected);
        let result_ty = body.ty.clone();
        let saved_return = self.current_return.take();
        let saved_loop = self.loop_depth;
        self.loop_depth = 0;
        let cleanup = self.check_sequence(&args[1..], env, Some(&Type::Unit), expression.span);
        self.current_return = saved_return;
        self.loop_depth = saved_loop;
        unify_or_report(
            &mut self.diagnostics,
            &cleanup.ty,
            &Type::Unit,
            cleanup.span,
            "unwind-protect cleanup",
        );
        TypedExpr {
            kind: TypedExprKind::UnwindProtect {
                body: Box::new(body),
                cleanup: Box::new(cleanup),
            },
            ty: result_ty,
            span: expression.span,
        }
    }

    fn check_case(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "case requires a scrutinee and at least one clause",
                    Some(expression.span),
                )
                .expected("(case expr ((datum ...) body ...) ... (else body ...))"),
            );
            return TypedExpr::error(expression.span);
        }
        let mut match_args = Vec::with_capacity(args.len());
        match_args.push(args[0].clone());
        for clause in &args[1..] {
            let Some(clause_items) = clause.as_list() else {
                self.diagnostics.push(
                    Diagnostic::error("LST3003", "case clause must be a list", Some(clause.span))
                        .expected("((datum ...) body ...) or (else body ...)"),
                );
                continue;
            };
            if clause_items.len() < 2 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "case clause requires datums and at least one body expression",
                        Some(clause.span),
                    )
                    .expected("((datum ...) body ...) or (else body ...)"),
                );
                continue;
            }
            let pattern = if clause_items[0].is_symbol("else") {
                Expr::symbol("_", clause_items[0].span)
            } else if let Some(datums) = clause_items[0].as_list() {
                if datums.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3003",
                            "case clause must list at least one literal datum or else",
                            Some(clause_items[0].span),
                        )
                        .expected("(datum ...) or else"),
                    );
                    continue;
                }
                let mut valid = Vec::with_capacity(datums.len());
                for datum in datums {
                    if matches!(
                        datum.kind,
                        ExprKind::Integer(_)
                            | ExprKind::String(_)
                            | ExprKind::Char(_)
                            | ExprKind::Bool(_)
                    ) {
                        valid.push(datum.clone());
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3031",
                                "case datums must be literals (integer, string, char, or bool)",
                                Some(datum.span),
                            )
                            .actual(datum.flat()),
                        );
                    }
                }
                if valid.is_empty() {
                    continue;
                }
                if valid.len() == 1 {
                    valid.pop().expect("len is 1")
                } else {
                    let mut or_items = Vec::with_capacity(valid.len() + 1);
                    or_items.push(Expr::symbol("or", clause_items[0].span));
                    or_items.extend(valid);
                    Expr::new(ExprKind::List(or_items), clause_items[0].span)
                }
            } else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "case clause key must be a list of literal datums or else",
                        Some(clause_items[0].span),
                    )
                    .expected("(datum ...) or else"),
                );
                continue;
            };
            let mut arm_items = Vec::with_capacity(clause_items.len());
            arm_items.push(pattern);
            arm_items.extend_from_slice(&clause_items[1..]);
            let mut arm = Expr::new(ExprKind::List(arm_items), clause.span);
            arm.provenance = clause.provenance.clone();
            match_args.push(arm);
        }
        if match_args.len() < 2 {
            return TypedExpr::error(expression.span);
        }
        self.check_match(expression, &match_args, env, expected)
    }

    fn check_let(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "let requires bindings and at least one body expression",
                    Some(expression.span),
                )
                .expected("(let ((name Type init) ...) body ...)"),
            );
            return TypedExpr::error(expression.span);
        }
        let Some(binding_exprs) = args[0].as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "let bindings must form a list",
                    Some(args[0].span),
                )
                .expected("((name Type init) ...)"),
            );
            return TypedExpr::error(expression.span);
        };
        env.push_scope();
        let mut bindings = Vec::new();
        for binding_expr in binding_exprs {
            let Some(parts) = binding_expr.as_list() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "let binding must be (name Type init) or (mut name Type init)",
                    Some(binding_expr.span),
                ));
                continue;
            };
            self.check_let_binding_list(binding_expr, parts, env, "let", &mut bindings);
        }
        let body = self.check_sequence(&args[1..], env, expected, expression.span);
        env.pop_scope();
        let ty = body.ty.clone();
        TypedExpr {
            kind: TypedExprKind::Let {
                bindings,
                body: Box::new(body),
            },
            ty,
            span: expression.span,
        }
    }

    fn check_letrec(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "letrec requires bindings and at least one body expression",
                    Some(expression.span),
                )
                .expected("(letrec ((name ((param Type) ...) ReturnType body ...) ...) body ...)"),
            );
            return TypedExpr::error(expression.span);
        }
        let Some(binding_exprs) = args[0].as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "letrec bindings must form a list",
                    Some(args[0].span),
                )
                .expected("((name ((param Type) ...) ReturnType body ...) ...)"),
            );
            return TypedExpr::error(expression.span);
        };

        struct PendingLetrec<'a> {
            name: String,
            name_span: Span,
            params: Vec<CheckedParam>,
            return_type: Type,
            return_type_span: Span,
            body_exprs: &'a [Expr],
            span: Span,
        }

        let letrec_id = self.next_letrec_id;
        self.next_letrec_id += 1;
        let (outer_locals_by_id, outer_locals_by_name) = env.snapshot_outer_locals();

        let mut pending = Vec::new();
        let mut seen_names = HashSet::new();
        for binding_expr in binding_exprs {
            let Some(parts) = binding_expr.as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "letrec binding must be (name ((param Type) ...) ReturnType body ...)",
                        Some(binding_expr.span),
                    )
                    .expected("(name ((param Type) ...) ReturnType body ...)"),
                );
                continue;
            };
            if parts.len() < 4 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "malformed letrec binding",
                        Some(binding_expr.span),
                    )
                    .expected("(name ((param Type) ...) ReturnType body ...)"),
                );
                continue;
            }
            let Some(name) = parts[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "letrec function name must be a symbol",
                    Some(parts[0].span),
                ));
                continue;
            };
            if !is_value_ident(&name) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2008",
                    format!("invalid function identifier '{}'", name),
                    Some(parts[0].span),
                ));
            }
            if !seen_names.insert(name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2005",
                    format!("duplicate letrec binding '{}'", name),
                    Some(parts[0].span),
                ));
                continue;
            }
            let Some(param_exprs) = parts[1].as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "letrec parameters must form a list",
                        Some(parts[1].span),
                    )
                    .expected("((param Type) ...)"),
                );
                continue;
            };
            let mut params = Vec::new();
            let mut seen_params = HashSet::new();
            for param_expr in param_exprs {
                let Some(param_parts) = param_expr.as_list() else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "letrec parameter must be a (name Type) list",
                        Some(param_expr.span),
                    ));
                    continue;
                };
                if param_parts.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3003",
                            "letrec parameter must be a (name Type) list",
                            Some(param_expr.span),
                        )
                        .expected("(name Type)"),
                    );
                    continue;
                }
                let Some(param_name) = param_parts[0].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "letrec parameter name must be a symbol",
                        Some(param_parts[0].span),
                    ));
                    continue;
                };
                if !is_value_ident(&param_name) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2008",
                        format!("invalid parameter identifier '{}'", param_name),
                        Some(param_parts[0].span),
                    ));
                }
                if !seen_params.insert(param_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2010",
                        format!("duplicate parameter '{}'", param_name),
                        Some(param_parts[0].span),
                    ));
                }
                let ty = match self.parse_scoped_type(&param_parts[1]) {
                    Ok(ty) => ty,
                    Err(diagnostic) => {
                        self.diagnostics.push(diagnostic);
                        Type::Error
                    }
                };
                params.push(CheckedParam {
                    name: param_name,
                    var_id: self.alloc_var_id(),
                    ty,
                    span: param_expr.span,
                    name_span: param_parts[0].span,
                    type_span: param_parts[1].span,
                    static_fn: false,
                });
            }
            let return_type = match self.parse_scoped_type(&parts[2]) {
                Ok(ty) => ty,
                Err(diagnostic) => {
                    self.diagnostics.push(diagnostic);
                    Type::Error
                }
            };
            pending.push(PendingLetrec {
                name,
                name_span: parts[0].span,
                params,
                return_type,
                return_type_span: parts[2].span,
                body_exprs: &parts[3..],
                span: binding_expr.span,
            });
        }

        // Register every binding before checking any body so self- and
        // mutual-recursion work regardless of declaration order.
        env.push_scope();
        for (binding_index, item) in pending.iter().enumerate() {
            env.insert(
                item.name.clone(),
                VarInfo {
                    var_id: 0,
                    ty: Type::Fn {
                        params: item.params.iter().map(|p| p.ty.clone()).collect(),
                        ret: Box::new(item.return_type.clone()),
                    },
                    mutable: false,
                    decl_name_span: None,
                    fn_boxed: false,
                    fn_generic_param: None,
                    local_fn: Some(LocalFnInfo {
                        letrec_id,
                        binding_index,
                        params: item.params.clone(),
                        return_type: item.return_type.clone(),
                    }),
                    fn_static: false,
                },
            );
        }

        let mut checked_bindings = Vec::with_capacity(pending.len());
        for item in &pending {
            env.push_scope();
            for param in &item.params {
                env.insert(
                    param.name.clone(),
                    VarInfo {
                        var_id: param.var_id,
                        ty: param.ty.clone(),
                        mutable: false,
                        decl_name_span: None,
                        fn_boxed: false,
                        fn_generic_param: None,
                        local_fn: None,
                        fn_static: false,
                    },
                );
            }
            let saved_return = self.current_return.replace(item.return_type.clone());
            let saved_yield = self.current_yield_type.take();
            let saved_fn_key = self.current_fn_key.take();
            let saved_stored = std::mem::take(&mut self.stored_fn_params);
            let saved_loop = std::mem::replace(&mut self.loop_depth, 0);
            let saved_closure = std::mem::replace(&mut self.closure_depth, 0);
            let saved_async = std::mem::replace(&mut self.current_async, false);

            let mut fn_body =
                self.check_sequence(item.body_exprs, env, Some(&item.return_type), item.span);
            unify_or_report(
                &mut self.diagnostics,
                &fn_body.ty,
                &item.return_type,
                fn_body.span,
                "letrec function result",
            );
            force_type(&mut fn_body, &item.return_type);
            default_inference(&mut fn_body);

            self.current_return = saved_return;
            self.current_yield_type = saved_yield;
            self.current_fn_key = saved_fn_key;
            self.stored_fn_params = saved_stored;
            self.loop_depth = saved_loop;
            self.closure_depth = saved_closure;
            self.current_async = saved_async;
            env.pop_scope();

            checked_bindings.push(TypedLetrecBinding {
                name: item.name.clone(),
                name_span: item.name_span,
                params: item.params.clone(),
                return_type: item.return_type.clone(),
                return_type_span: item.return_type_span,
                body: fn_body,
                captures: Vec::new(),
                outer_lifetimes: Vec::new(),
                outer_type_params: Vec::new(),
                span: item.span,
            });
        }

        // Compute per-binding capture sets keyed by unique binding id and close
        // them over direct sibling calls.
        let mut raw_captures: Vec<HashMap<usize, bool>> =
            vec![HashMap::new(); checked_bindings.len()];
        let mut sibling_deps: Vec<HashSet<usize>> = vec![HashSet::new(); checked_bindings.len()];
        for (index, binding) in checked_bindings.iter().enumerate() {
            let local_scope: HashSet<String> =
                binding.params.iter().map(|p| p.name.clone()).collect();
            let mut ctx = CaptureCtx {
                current_letrec_id: letrec_id,
                outer_locals_by_id: &outer_locals_by_id,
                outer_locals_by_name: &outer_locals_by_name,
                outer_letrec_captures: &self.letrec_captures,
                captures: &mut raw_captures[index],
                sibling_deps: &mut sibling_deps[index],
            };
            walk_expr_captures(&binding.body, &local_scope, &mut ctx);
        }
        loop {
            let mut changed = false;
            for index in 0..checked_bindings.len() {
                let deps: Vec<usize> = sibling_deps[index].iter().copied().collect();
                for dep in deps {
                    if dep == index {
                        continue;
                    }
                    let dep_entries: Vec<(usize, bool)> =
                        raw_captures[dep].iter().map(|(&k, &v)| (k, v)).collect();
                    for (var_id, mutated) in dep_entries {
                        let entry = raw_captures[index].entry(var_id).or_insert_with(|| {
                            changed = true;
                            false
                        });
                        if mutated && !*entry {
                            *entry = true;
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }

        for (index, binding) in checked_bindings.iter_mut().enumerate() {
            let mut entries: Vec<(String, usize)> = raw_captures[index]
                .keys()
                .filter_map(|var_id| {
                    outer_locals_by_id
                        .get(var_id)
                        .map(|(name, _)| (name.clone(), *var_id))
                })
                .collect();
            // Sort by (name, var_id) so that when multiple shadowed bindings
            // share a name, the innermost (highest var_id) comes last and wins
            // in codegen's name map.
            entries.sort();
            let mut next_fn_param = 0usize;
            for (name, var_id) in entries {
                let Some((_, var_info)) = outer_locals_by_id.get(&var_id) else {
                    continue;
                };
                let mutated = raw_captures[index].get(&var_id).copied().unwrap_or(false);
                let mode = determine_capture_mode(var_info, mutated);
                let fn_type_param = if mode == CaptureMode::FnRef {
                    let id = next_fn_param;
                    next_fn_param += 1;
                    Some(id)
                } else {
                    None
                };
                binding.captures.push(LetrecCapture {
                    var_id,
                    name,
                    ty: var_info.ty.clone(),
                    mode,
                    fn_type_param,
                });
            }

            let mut used_type_params = Vec::new();
            let mut used_lifetimes = Vec::new();
            for param in &binding.params {
                collect_type_param_names(&param.ty, &mut used_type_params);
                collect_lifetime_names(&param.ty, &mut used_lifetimes);
            }
            collect_type_param_names(&binding.return_type, &mut used_type_params);
            collect_lifetime_names(&binding.return_type, &mut used_lifetimes);
            for capture in &binding.captures {
                collect_type_param_names(&capture.ty, &mut used_type_params);
                collect_lifetime_names(&capture.ty, &mut used_lifetimes);
            }
            collect_expr_type_and_lifetime_refs(
                &binding.body,
                &mut used_type_params,
                &mut used_lifetimes,
            );

            binding.outer_lifetimes = self
                .current_lifetimes
                .iter()
                .filter(|lt| used_lifetimes.iter().any(|u| u == *lt))
                .cloned()
                .collect();
            binding.outer_type_params = self
                .current_type_params
                .iter()
                .filter(|param| *param != "Self" && used_type_params.iter().any(|u| u == *param))
                .map(|param| CheckedTypeParam {
                    name: param.clone(),
                    span: binding.span,
                    bounds: self
                        .current_type_bounds
                        .get(param)
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|name| crate::typed::CheckedBound {
                            name,
                            span: binding.span,
                            external: false,
                        })
                        .collect(),
                })
                .collect();

            self.letrec_captures
                .insert((letrec_id, index), binding.captures.clone());
        }

        let body = self.check_sequence(&args[1..], env, expected, expression.span);
        env.pop_scope();
        let ty = body.ty.clone();
        TypedExpr {
            kind: TypedExprKind::Letrec {
                letrec_id,
                bindings: checked_bindings,
                body: Box::new(body),
            },
            ty,
            span: expression.span,
        }
    }

    fn check_letrec_call(
        &mut self,
        expression: &Expr,
        local_fn: LocalFnInfo,
        name: &str,
        name_span: Span,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        if args.len() != local_fn.params.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "function '{}' expects {} arguments but received {}",
                        name,
                        local_fn.params.len(),
                        args.len()
                    ),
                    Some(expression.span),
                )
                .expected(local_fn.params.len().to_string())
                .actual(args.len().to_string()),
            );
        }
        let mut typed_args = Vec::new();
        for (index, argument) in args.iter().enumerate() {
            if let Some(param) = local_fn.params.get(index) {
                let mut typed = self.check_expr(argument, env, Some(&param.ty));
                unify_or_report(
                    &mut self.diagnostics,
                    &typed.ty,
                    &param.ty,
                    argument.span,
                    "letrec argument",
                );
                force_type(&mut typed, &param.ty);
                default_inference(&mut typed);
                typed_args.push(typed);
            } else {
                let mut typed = self.check_expr(argument, env, None);
                default_inference(&mut typed);
                typed_args.push(typed);
            }
        }
        TypedExpr {
            kind: TypedExprKind::LetrecCall {
                letrec_id: local_fn.letrec_id,
                binding_index: local_fn.binding_index,
                name: name.to_owned(),
                name_span,
                args: typed_args,
            },
            ty: local_fn.return_type,
            span: expression.span,
        }
    }

    fn check_assign(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "set!", 2, args.len());
        }
        let Some((target, target_type)) = self.check_assign_target(&args[0], env) else {
            return TypedExpr::error(expression.span);
        };
        let mut value = self.check_expr(&args[1], env, Some(&target_type));
        unify_or_report(
            &mut self.diagnostics,
            &value.ty,
            &target_type,
            args[1].span,
            "assignment",
        );
        force_type(&mut value, &target_type);
        default_inference(&mut value);
        box_coerce(
            &mut value,
            env,
            &mut self.stored_fn_params,
            self.in_impl_method,
            &mut self.diagnostics,
        );
        TypedExpr {
            kind: TypedExprKind::Assign {
                target: Box::new(target),
                value: Box::new(value),
            },
            ty: Type::Unit,
            span: expression.span,
        }
    }

    fn check_assign_target(
        &mut self,
        expression: &Expr,
        env: &mut Env,
    ) -> Option<(TypedExpr, Type)> {
        let target = self.check_place(expression, env)?;
        if !self.validate_mutable_place(&target, env) {
            return None;
        }
        let target_type = target.ty.clone();
        Some((target, target_type))
    }

    fn check_place(&mut self, expression: &Expr, env: &mut Env) -> Option<TypedExpr> {
        if let Some(name) = expression.as_symbol() {
            let Some(info) = env.lookup(name) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3001",
                    format!("unknown variable '{}'", name),
                    Some(expression.span),
                ));
                return None;
            };
            return Some(TypedExpr {
                kind: TypedExprKind::Variable(name.to_owned()),
                ty: info.ty,
                span: expression.span,
            });
        }

        let Some(items) = expression.as_list() else {
            self.unsupported_assign_target(expression);
            return None;
        };
        let Some(head) = items.first().and_then(Expr::as_symbol) else {
            self.unsupported_assign_target(expression);
            return None;
        };
        match head {
            "deref" => {
                if items.len() != 2 {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "deref assignment target requires exactly one reference",
                        Some(expression.span),
                    ));
                    return None;
                }
                let reference = self.check_expr(&items[1], env, None);
                let Type::Ref { inner, .. } = reference.ty.strip_lifetimes() else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "deref assignment requires a reference",
                            Some(items[1].span),
                        )
                        .actual(reference.ty.to_string()),
                    );
                    return None;
                };
                let target_type = *inner;
                Some(TypedExpr {
                    kind: TypedExprKind::Deref(Box::new(reference)),
                    ty: target_type,
                    span: expression.span,
                })
            }
            "field" => {
                if items.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3003",
                            "field assignment target requires a base and field name",
                            Some(expression.span),
                        )
                        .expected("(field base name)"),
                    );
                    return None;
                }
                let base = self.check_place_base(&items[1], env)?;
                let Some(field_name) = items[2].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "field name must be a symbol",
                        Some(items[2].span),
                    ));
                    return None;
                };
                let base_type = peel_references(&base.ty);
                let Some((struct_name, type_args)) = base_type
                    .named_parts()
                    .map(|(name, args)| (name.to_owned(), args.to_vec()))
                else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "field assignment requires a struct place or reference",
                            Some(items[1].span),
                        )
                        .actual(base.ty.to_string()),
                    );
                    return None;
                };
                let struct_def = self.structs.get(&struct_name).cloned()?;
                let substitutions = instantiate_type_arguments(&struct_def.type_params, &type_args);
                let Some(field) = struct_def
                    .fields
                    .iter()
                    .find(|field| field.name == field_name)
                else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3006",
                        format!("struct '{}' has no field '{}'", struct_name, field_name),
                        Some(items[2].span),
                    ));
                    return None;
                };
                self.member_references.push(MemberReference {
                    kind: MemberReferenceKind::Field,
                    name: field_name.clone(),
                    owner_type: struct_name.clone(),
                    span: items[2].span,
                    module: self.current_module.clone(),
                });
                Some(TypedExpr {
                    kind: TypedExprKind::Field {
                        base: Box::new(base),
                        field: field_name,
                    },
                    ty: substitute_type(&field.ty, &substitutions),
                    span: expression.span,
                })
            }
            "at" => {
                if items.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3003",
                            "vector assignment target requires a vector and index",
                            Some(expression.span),
                        )
                        .expected("(at vector index)"),
                    );
                    return None;
                }
                let vector = self.check_place_base(&items[1], env)?;
                let element_type = match vector_element_type(&vector.ty) {
                    Some(ty) => ty,
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                "vector assignment requires a vector place or reference",
                                Some(items[1].span),
                            )
                            .actual(vector.ty.to_string()),
                        );
                        return None;
                    }
                };
                let mut index = self.check_expr(&items[2], env, Some(&Type::Usize));
                unify_or_report(
                    &mut self.diagnostics,
                    &index.ty,
                    &Type::Usize,
                    items[2].span,
                    "vector index",
                );
                force_type(&mut index, &Type::Usize);
                default_inference(&mut index);
                Some(TypedExpr {
                    kind: TypedExprKind::Index {
                        vector: Box::new(vector),
                        index: Box::new(index),
                    },
                    ty: element_type,
                    span: expression.span,
                })
            }
            _ => {
                self.unsupported_assign_target(expression);
                None
            }
        }
    }

    fn check_place_base(&mut self, expression: &Expr, env: &mut Env) -> Option<TypedExpr> {
        if expression.as_symbol().is_some()
            || matches!(expression.head_symbol(), Some("deref" | "field" | "at"))
        {
            self.check_place(expression, env)
        } else {
            Some(self.check_expr(expression, env, None))
        }
    }

    fn validate_mutable_place(&mut self, target: &TypedExpr, env: &Env) -> bool {
        match &target.kind {
            TypedExprKind::Variable(name) => {
                let Some(info) = env.lookup(name) else {
                    return false;
                };
                if info.mutable {
                    true
                } else {
                    let mut diagnostic = Diagnostic::error(
                        "LST3005",
                        format!("cannot assign to immutable binding '{}'", name),
                        Some(target.span),
                    )
                    .help("declare it as (mut name Type init) if mutation is intentional");
                    if let Some(decl_span) = info.decl_name_span {
                        diagnostic = diagnostic.fix(crate::diagnostic::fix(
                            &format!("add-mut-{}", name),
                            &format!("mark binding '{}' as mut", name),
                            crate::diagnostic::FixSafety::BehaviorPreserving,
                            vec![crate::diagnostic::TextEdit {
                                start: decl_span.start,
                                end: decl_span.start,
                                replacement: "mut ".to_owned(),
                            }],
                        ));
                    }
                    self.diagnostics.push(diagnostic);
                    false
                }
            }
            TypedExprKind::Deref(reference) => match reference.ty.strip_lifetimes() {
                Type::Ref { mutable: true, .. } => true,
                Type::Ref { mutable: false, .. } => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3005",
                            "cannot assign through a shared reference",
                            Some(target.span),
                        )
                        .help("use mutref at the original call site when mutation is intentional"),
                    );
                    false
                }
                _ => false,
            },
            TypedExprKind::Field { base, .. } | TypedExprKind::Index { vector: base, .. } => {
                if let Type::Ref { mutable, .. } = base.ty.strip_lifetimes() {
                    if mutable {
                        return true;
                    }
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3005",
                            "cannot mutate through a shared reference",
                            Some(base.span),
                        )
                        .help("use mutref at the original call site when mutation is intentional"),
                    );
                    return false;
                }
                self.validate_mutable_place(base, env)
            }
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3024",
                        "unsupported assignment target",
                        Some(target.span),
                    )
                    .expected("a mutable variable, field/index place, or mutable dereference")
                    .help("assign through a mutable local or a mutable reference"),
                );
                false
            }
        }
    }

    fn unsupported_assign_target(&mut self, expression: &Expr) {
        self.diagnostics.push(
            Diagnostic::error(
                "LST3024",
                "unsupported assignment target",
                Some(expression.span),
            )
            .expected("a mutable variable, (field place name), (at place index), or (deref mutable-reference)"),
        );
    }

    fn check_if(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() != 3 {
            return self.arity_error(expression, "if", 3, args.len());
        }
        let mut condition = self.check_expr(&args[0], env, Some(&Type::Bool));
        self.require_bool(&mut condition);
        let mut then_branch = self.check_expr(&args[1], env, expected);
        let mut else_branch = self.check_expr(&args[2], env, expected);
        let unified = match unify(&then_branch.ty, &else_branch.ty) {
            Some(ty) => ty,
            None => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "if branches have incompatible types",
                        Some(expression.span),
                    )
                    .expected(then_branch.ty.to_string())
                    .actual(else_branch.ty.to_string())
                    .help(
                        "if is an expression in Lust, so both branches are required and must agree",
                    ),
                );
                Type::Error
            }
        };
        if unified.is_infer_numeric()
            && let Some(expected) = expected
            && unify(&unified, expected).is_some()
        {
            force_type(&mut then_branch, expected);
            force_type(&mut else_branch, expected);
            return TypedExpr {
                kind: TypedExprKind::If {
                    condition: Box::new(condition),
                    then_branch: Box::new(then_branch),
                    else_branch: Box::new(else_branch),
                },
                ty: expected.clone(),
                span: expression.span,
            };
        }
        if !unified.is_infer_numeric() {
            force_type(&mut then_branch, &unified);
            force_type(&mut else_branch, &unified);
        }
        // Rust closure types are identity-typed: two closure literals never
        // share a type, and neither matches a boxed value. Branches of
        // function type must therefore agree in representation, which means
        // boxing every unboxed branch.
        if matches!(unified, Type::Fn { .. }) {
            box_coerce(
                &mut then_branch,
                env,
                &mut self.stored_fn_params,
                self.in_impl_method,
                &mut self.diagnostics,
            );
            box_coerce(
                &mut else_branch,
                env,
                &mut self.stored_fn_params,
                self.in_impl_method,
                &mut self.diagnostics,
            );
        }
        TypedExpr {
            kind: TypedExprKind::If {
                condition: Box::new(condition),
                then_branch: Box::new(then_branch),
                else_branch: Box::new(else_branch),
            },
            ty: unified,
            span: expression.span,
        }
    }

    fn check_while(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "while requires a condition and at least one body expression",
                    Some(expression.span),
                )
                .expected("(while condition body ...)"),
            );
            return TypedExpr::error(expression.span);
        }
        let mut condition = self.check_expr(&args[0], env, Some(&Type::Bool));
        self.require_bool(&mut condition);
        env.push_scope();
        self.loop_depth += 1;
        let body = self.check_sequence(&args[1..], env, Some(&Type::Unit), expression.span);
        self.loop_depth -= 1;
        env.pop_scope();
        TypedExpr {
            kind: TypedExprKind::While {
                condition: Box::new(condition),
                body: Box::new(body),
            },
            ty: Type::Unit,
            span: expression.span,
        }
    }

    fn check_for(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "for requires an iteration spec and at least one body expression",
                    Some(expression.span),
                )
                .expected("(for ((name Type) iterable) body ...)"),
            );
            return TypedExpr::error(expression.span);
        }
        let Some(spec) = args[0].as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "for iteration spec must be a list",
                    Some(args[0].span),
                )
                .expected("((name Type) iterable) or ((mut name Type) iterable)"),
            );
            return TypedExpr::error(expression.span);
        };
        if spec.len() != 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "for iteration spec must contain a binding and iterable",
                    Some(args[0].span),
                )
                .expected("((name Type) iterable)"),
            );
            return TypedExpr::error(expression.span);
        }
        let Some(binding) = spec[0].as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "for binding must be (name Type)",
                    Some(spec[0].span),
                )
                .expected("(name Type) or (mut name Type)"),
            );
            return TypedExpr::error(expression.span);
        };
        let (mutable, offset) = if binding.first().is_some_and(|part| part.is_symbol("mut")) {
            (true, 1)
        } else {
            (false, 0)
        };
        if binding.len() != offset + 2 {
            self.diagnostics.push(
                Diagnostic::error("LST3003", "malformed for binding", Some(spec[0].span)).expected(
                    if mutable {
                        "(mut name Type)"
                    } else {
                        "(name Type)"
                    },
                ),
            );
            return TypedExpr::error(expression.span);
        }
        if !mutable && binding[offset].as_list().is_some() {
            let declared = match self.parse_scoped_type(&binding[offset + 1]) {
                Ok(ty) => ty,
                Err(diagnostic) => {
                    self.diagnostics.push(diagnostic);
                    Type::Error
                }
            };
            let iterable = self.check_expr(&spec[1], env, None);
            let Some(item_type) = iteration_item_type(&iterable.ty) else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3030",
                        "for requires a vector, hashmap, hashset, or range",
                        Some(spec[1].span),
                    )
                    .expected(
                        "(vec T), (hashmap K V), (hashset T), references to those, or (range lo hi)",
                    )
                    .actual(iterable.ty.to_string()),
                );
                return TypedExpr::error(expression.span);
            };
            unify_or_report(
                &mut self.diagnostics,
                &item_type,
                &declared,
                binding[offset + 1].span,
                "for binding",
            );
            env.push_scope();
            let binding_var_id = self.alloc_var_id();
            let temp_name = format!("__lust_d_{}", binding_var_id);
            env.insert(
                temp_name.clone(),
                VarInfo {
                    var_id: binding_var_id,
                    ty: declared.clone(),
                    mutable: false,
                    decl_name_span: None,
                    fn_boxed: matches!(declared, Type::Fn { .. }),
                    fn_generic_param: None,
                    local_fn: None,
                    fn_static: false,
                },
            );
            let mut destr_bindings = Vec::new();
            let mut seen = HashSet::new();
            let temp_expr = TypedExpr {
                kind: TypedExprKind::Variable(temp_name.clone()),
                ty: declared.clone(),
                span: binding[offset].span,
            };
            self.emit_destr_bindings(
                &binding[offset],
                temp_expr,
                env,
                &mut seen,
                &mut destr_bindings,
            );
            self.loop_depth += 1;
            let inner_body =
                self.check_sequence(&args[1..], env, Some(&Type::Unit), expression.span);
            self.loop_depth -= 1;
            env.pop_scope();
            let body = TypedExpr {
                kind: TypedExprKind::Let {
                    bindings: destr_bindings,
                    body: Box::new(inner_body),
                },
                ty: Type::Unit,
                span: expression.span,
            };
            return TypedExpr {
                kind: TypedExprKind::For {
                    binding: temp_name,
                    binding_var_id,
                    mutable: false,
                    binding_type: declared,
                    binding_span: binding[offset].span,
                    iterable: Box::new(iterable),
                    body: Box::new(body),
                },
                ty: Type::Unit,
                span: expression.span,
            };
        }
        let Some(name) = binding[offset].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "for binding name must be a symbol",
                Some(binding[offset].span),
            ));
            return TypedExpr::error(expression.span);
        };
        if !is_value_ident(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid binding identifier '{}'", name),
                Some(binding[offset].span),
            ));
        }
        let declared = match self.parse_scoped_type(&binding[offset + 1]) {
            Ok(ty) => ty,
            Err(diagnostic) => {
                self.diagnostics.push(diagnostic);
                Type::Error
            }
        };
        let iterable = self.check_expr(&spec[1], env, None);
        let Some(item_type) = iteration_item_type(&iterable.ty) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3030",
                    "for requires a vector, hashmap, hashset, or range",
                    Some(spec[1].span),
                )
                .expected(
                    "(vec T), (hashmap K V), (hashset T), references to those, or (range lo hi)",
                )
                .actual(iterable.ty.to_string()),
            );
            return TypedExpr::error(expression.span);
        };
        unify_or_report(
            &mut self.diagnostics,
            &item_type,
            &declared,
            binding[offset + 1].span,
            "for binding",
        );
        env.push_scope();
        let binding_var_id = self.alloc_var_id();
        env.insert(
            name.clone(),
            VarInfo {
                var_id: binding_var_id,
                ty: declared.clone(),
                mutable,
                decl_name_span: Some(binding[offset].span),
                // iterating a vector of closures yields boxed storage values
                fn_boxed: matches!(declared, Type::Fn { .. }),
                fn_generic_param: None,
                local_fn: None,
                fn_static: false,
            },
        );
        self.loop_depth += 1;
        let body = self.check_sequence(&args[1..], env, Some(&Type::Unit), expression.span);
        self.loop_depth -= 1;
        env.pop_scope();
        TypedExpr {
            kind: TypedExprKind::For {
                binding: name,
                binding_var_id,
                mutable,
                binding_type: declared,
                binding_span: binding[offset].span,
                iterable: Box::new(iterable),
                body: Box::new(body),
            },
            ty: Type::Unit,
            span: expression.span,
        }
    }

    fn check_loop_control(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        is_break: bool,
    ) -> TypedExpr {
        let name = if is_break { "break" } else { "continue" };
        if !args.is_empty() {
            return self.arity_error(expression, name, 0, args.len());
        }
        if self.loop_depth == 0 {
            self.diagnostics.push(Diagnostic::error(
                "LST3018",
                format!("{} used outside a loop", name),
                Some(expression.span),
            ));
        }
        TypedExpr {
            kind: if is_break {
                TypedExprKind::Break
            } else {
                TypedExprKind::Continue
            },
            ty: Type::Never,
            span: expression.span,
        }
    }

    fn check_return(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if self.closure_depth > 0 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3012",
                    "return is not supported inside unannotated closures",
                    Some(expression.span),
                )
                .help("add an explicit -> ReturnType annotation on the closure, or let the final expression be its return value"),
            );
        }
        if args.len() > 1 {
            return self.arity_error(expression, "return", 1, args.len());
        }
        let return_type = self.current_return.clone().unwrap_or(Type::Error);
        let value = if args.is_empty() {
            if return_type != Type::Unit {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "bare return in non-unit function",
                        Some(expression.span),
                    )
                    .expected(return_type.to_string())
                    .actual("unit"),
                );
            }
            None
        } else {
            let mut typed = self.check_expr(&args[0], env, Some(&return_type));
            if !self.dyn_ref_matches(&typed.ty, &return_type) {
                unify_or_report(
                    &mut self.diagnostics,
                    &typed.ty,
                    &return_type,
                    args[0].span,
                    "return value",
                );
                force_type(&mut typed, &return_type);
            }
            default_inference(&mut typed);
            Some(Box::new(typed))
        };
        TypedExpr {
            kind: TypedExprKind::Return(value),
            ty: Type::Never,
            span: expression.span,
        }
    }

    /// Builtin error propagation, the one piece of Result ergonomics that
    /// cannot be a macro: propagation must rebuild the Err variant at the
    /// enclosing function's own Result instantiation, and template macros
    /// have no access to type information. Mirrors what `?` is in Rust —
    /// compiler machinery, not library syntax.
    /// Result combinators, checked by structural decomposition: the result
    /// operand must be a `(Result T E)` and the transformation either a
    /// callable whose shapes unify positionally (map-ok, map-error,
    /// and-then, or-else, unwrap-or-else) or a plain fallback value
    /// (unwrap-or). No inference variables exist — every type is extracted
    /// concrete — and rustc rebuilds any residual inference on the emitted
    /// match, mirroring how `try` delegates to the backend.
    fn check_result_combinator(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        let head = expression.head_symbol().unwrap_or("");
        let combinator = match head {
            "map-ok" => crate::typed::Combinator::MapOk,
            "map-error" => crate::typed::Combinator::MapError,
            "map-some" => crate::typed::Combinator::MapSome,
            "and-then" => crate::typed::Combinator::AndThen,
            "or-else" => crate::typed::Combinator::OrElse,
            "unwrap-or" => crate::typed::Combinator::UnwrapOr,
            "unwrap-or-else" => crate::typed::Combinator::UnwrapOrElse,
            "ok" => crate::typed::Combinator::Ok,
            "ok-or" => crate::typed::Combinator::OkOr,
            _ => unreachable!(),
        };
        let expected_arity = if combinator == crate::typed::Combinator::Ok {
            1
        } else {
            2
        };
        if args.len() != expected_arity {
            return self.arity_error(expression, head, expected_arity, args.len());
        }
        let result = self.check_expr(&args[0], env, None);
        if combinator == crate::typed::Combinator::Ok {
            let result_parts = result.ty.named_parts().and_then(|(name, type_args)| {
                (name == "Result" && type_args.len() == 2).then(|| type_args[0].clone())
            });
            let Some(ok_ty) = result_parts else {
                if !matches!(result.ty, Type::Error) {
                    let help =
                        if result.ty.named_parts().is_some_and(|(name, type_args)| {
                            name == "Maybe" && type_args.len() == 1
                        }) {
                            "value is already a Maybe"
                        } else {
                            "ok converts the shared prelude (Result T E) type into (Maybe T)"
                        };
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3040",
                            format!("ok requires a Result value, found {}", result.ty),
                            Some(args[0].span),
                        )
                        .help(help),
                    );
                }
                return TypedExpr::error(expression.span);
            };
            return TypedExpr {
                kind: TypedExprKind::ResultCombinator {
                    combinator,
                    is_maybe: false,
                    result: Box::new(result),
                    operand: None,
                },
                ty: Type::Generic {
                    name: "Maybe".to_owned(),
                    args: vec![ok_ty],
                },
                span: expression.span,
            };
        }
        let operand_expected = match combinator {
            crate::typed::Combinator::UnwrapOr => {
                result.ty.named_parts().and_then(|(name, type_args)| {
                    if (name == "Maybe" && type_args.len() == 1)
                        || (name == "Result" && type_args.len() == 2)
                    {
                        Some(type_args[0].clone())
                    } else {
                        None
                    }
                })
            }
            crate::typed::Combinator::OkOr => expected.and_then(|ty| {
                ty.named_parts().and_then(|(name, type_args)| {
                    (name == "Result" && type_args.len() == 2).then(|| type_args[1].clone())
                })
            }),
            _ => None,
        };
        let mut operand = self.check_expr(&args[1], env, operand_expected.as_ref());
        if combinator == crate::typed::Combinator::OkOr
            && let Some(err_expected) = &operand_expected
            && unify(&operand.ty, err_expected).is_some_and(|joined| joined == *err_expected)
        {
            force_type(&mut operand, err_expected);
        }
        let maybe_inner = result.ty.named_parts().and_then(|(name, type_args)| {
            (name == "Maybe" && type_args.len() == 1).then(|| type_args[0].clone())
        });
        if let Some(some_ty) = maybe_inner {
            if matches!(
                combinator,
                crate::typed::Combinator::MapOk | crate::typed::Combinator::MapError
            ) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3040",
                        format!("{} requires a Result value, found {}", head, result.ty),
                        Some(args[0].span),
                    )
                    .help("for (Maybe T), use map-some"),
                );
                return TypedExpr::error(expression.span);
            }
            if combinator == crate::typed::Combinator::OkOr {
                let err_ty = operand.ty.clone();
                return TypedExpr {
                    kind: TypedExprKind::ResultCombinator {
                        combinator,
                        is_maybe: true,
                        result: Box::new(result),
                        operand: Some(Box::new(operand)),
                    },
                    ty: Type::Generic {
                        name: "Result".to_owned(),
                        args: vec![some_ty, err_ty],
                    },
                    span: expression.span,
                };
            }
            let maybe_named = |inner: Type| Type::Generic {
                name: "Maybe".to_owned(),
                args: vec![inner],
            };
            let mut callable = || -> Option<(Vec<Type>, Box<Type>)> {
                let extracted = callable_type(&operand.ty);
                if extracted.is_none() && !matches!(operand.ty, Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3041",
                            format!(
                                "{} expects a function as its second operand, found {}",
                                head, operand.ty
                            ),
                            Some(args[1].span),
                        )
                        .help("pass a closure literal like (fn ((x i64)) ...)"),
                    );
                }
                extracted
            };
            let ty = match combinator {
                crate::typed::Combinator::MapSome => {
                    let Some((params, ret)) = callable() else {
                        return TypedExpr::error(expression.span);
                    };
                    if params.len() != 1 {
                        self.combinator_arity_error(expression, head, &params);
                        return TypedExpr::error(expression.span);
                    }
                    unify_or_report(
                        &mut self.diagnostics,
                        &params[0],
                        &some_ty,
                        args[1].span,
                        "map-some function parameter",
                    );
                    maybe_named(*ret)
                }
                crate::typed::Combinator::AndThen => {
                    let Some((params, ret)) = callable() else {
                        return TypedExpr::error(expression.span);
                    };
                    if params.len() != 1 {
                        self.combinator_arity_error(expression, head, &params);
                        return TypedExpr::error(expression.span);
                    }
                    unify_or_report(
                        &mut self.diagnostics,
                        &params[0],
                        &some_ty,
                        args[1].span,
                        "and-then function parameter",
                    );
                    let Some(next_some) = ret.named_parts().and_then(|(name, type_args)| {
                        (name == "Maybe" && type_args.len() == 1).then(|| type_args[0].clone())
                    }) else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3042",
                                format!("and-then function must return a Maybe, found {}", ret),
                                Some(args[1].span),
                            )
                            .help("chain with (fn ((x T)) maybe-producing-expression)"),
                        );
                        return TypedExpr::error(expression.span);
                    };
                    maybe_named(next_some)
                }
                crate::typed::Combinator::OrElse => {
                    let Some((params, ret)) = callable() else {
                        return TypedExpr::error(expression.span);
                    };
                    if !params.is_empty() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3041",
                                format!(
                                    "or-else on Maybe expects a zero-parameter function, found {} parameters",
                                    params.len()
                                ),
                                Some(args[1].span),
                            )
                            .help("recover with (fn () maybe-producing-expression)"),
                        );
                        return TypedExpr::error(expression.span);
                    }
                    let Some(next_some) = ret.named_parts().and_then(|(name, type_args)| {
                        (name == "Maybe" && type_args.len() == 1).then(|| type_args[0].clone())
                    }) else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3042",
                                format!("or-else function must return a Maybe, found {}", ret),
                                Some(args[1].span),
                            )
                            .help("recover with (fn () maybe-producing-expression)"),
                        );
                        return TypedExpr::error(expression.span);
                    };
                    unify_or_report(
                        &mut self.diagnostics,
                        &next_some,
                        &some_ty,
                        args[1].span,
                        "or-else value type",
                    );
                    maybe_named(some_ty)
                }
                crate::typed::Combinator::UnwrapOr => {
                    unify_or_report(
                        &mut self.diagnostics,
                        &operand.ty,
                        &some_ty,
                        args[1].span,
                        "unwrap-or fallback",
                    );
                    some_ty
                }
                crate::typed::Combinator::UnwrapOrElse => {
                    let Some((params, ret)) = callable() else {
                        return TypedExpr::error(expression.span);
                    };
                    if !params.is_empty() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3041",
                                format!(
                                    "unwrap-or-else on Maybe expects a zero-parameter function, found {} parameters",
                                    params.len()
                                ),
                                Some(args[1].span),
                            )
                            .help("pass a thunk like (fn () ...)"),
                        );
                        return TypedExpr::error(expression.span);
                    }
                    unify_or_report(
                        &mut self.diagnostics,
                        &ret,
                        &some_ty,
                        args[1].span,
                        "unwrap-or-else return type",
                    );
                    some_ty
                }
                crate::typed::Combinator::MapOk
                | crate::typed::Combinator::MapError
                | crate::typed::Combinator::Ok
                | crate::typed::Combinator::OkOr => {
                    unreachable!()
                }
            };
            return TypedExpr {
                kind: TypedExprKind::ResultCombinator {
                    combinator,
                    is_maybe: true,
                    result: Box::new(result),
                    operand: Some(Box::new(operand)),
                },
                ty,
                span: expression.span,
            };
        }
        if combinator == crate::typed::Combinator::OkOr {
            if !matches!(result.ty, Type::Error) {
                let help = if result
                    .ty
                    .named_parts()
                    .is_some_and(|(name, type_args)| name == "Result" && type_args.len() == 2)
                {
                    "for (Result T E), use map-error or or-else"
                } else {
                    "ok-or converts the shared prelude (Maybe T) type into (Result T E)"
                };
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3040",
                        format!("ok-or requires a Maybe value, found {}", result.ty),
                        Some(args[0].span),
                    )
                    .help(help),
                );
            }
            return TypedExpr::error(expression.span);
        }
        let result_parts = result.ty.named_parts().and_then(|(name, type_args)| {
            (name == "Result" && type_args.len() == 2)
                .then(|| (type_args[0].clone(), type_args[1].clone()))
        });
        let Some((ok_ty, err_ty)) = result_parts else {
            if !matches!(result.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3040",
                        format!("{} requires a Result value, found {}", head, result.ty),
                        Some(args[0].span),
                    )
                    .help("combinators transform the shared prelude (Result T E) type"),
                );
            }
            return TypedExpr::error(expression.span);
        };
        let result_named = |inner: Type, error: Type| Type::Generic {
            name: "Result".to_owned(),
            args: vec![inner, error],
        };
        // Positional shape extraction for callable operands: one parameter
        // unifying with the value being transformed, return type becoming
        // (or constraining) the output shape.
        let mut callable = || -> Option<(Vec<Type>, Box<Type>)> {
            let extracted = callable_type(&operand.ty);
            if extracted.is_none() && !matches!(operand.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3041",
                        format!(
                            "{} expects a function as its second operand, found {}",
                            head, operand.ty
                        ),
                        Some(args[1].span),
                    )
                    .help("pass a closure literal like (fn ((x i64)) ...)"),
                );
            }
            extracted
        };
        let ty = match combinator {
            crate::typed::Combinator::MapSome
            | crate::typed::Combinator::Ok
            | crate::typed::Combinator::OkOr => unreachable!(),
            crate::typed::Combinator::MapOk => {
                let Some((params, ret)) = callable() else {
                    return TypedExpr::error(expression.span);
                };
                if params.len() != 1 {
                    self.combinator_arity_error(expression, head, &params);
                    return TypedExpr::error(expression.span);
                }
                unify_or_report(
                    &mut self.diagnostics,
                    &params[0],
                    &ok_ty,
                    args[1].span,
                    "map-ok function parameter",
                );
                result_named(*ret, err_ty)
            }
            crate::typed::Combinator::MapError => {
                let Some((params, ret)) = callable() else {
                    return TypedExpr::error(expression.span);
                };
                if params.len() != 1 {
                    self.combinator_arity_error(expression, head, &params);
                    return TypedExpr::error(expression.span);
                }
                unify_or_report(
                    &mut self.diagnostics,
                    &params[0],
                    &err_ty,
                    args[1].span,
                    "map-error function parameter",
                );
                result_named(ok_ty, *ret)
            }
            crate::typed::Combinator::AndThen => {
                let Some((params, ret)) = callable() else {
                    return TypedExpr::error(expression.span);
                };
                if params.len() != 1 {
                    self.combinator_arity_error(expression, head, &params);
                    return TypedExpr::error(expression.span);
                }
                unify_or_report(
                    &mut self.diagnostics,
                    &params[0],
                    &ok_ty,
                    args[1].span,
                    "and-then function parameter",
                );
                let Some((next_ok, next_err)) = ret.named_parts().and_then(|(name, type_args)| {
                    (name == "Result" && type_args.len() == 2)
                        .then(|| (type_args[0].clone(), type_args[1].clone()))
                }) else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3042",
                            format!("and-then function must return a Result, found {}", ret),
                            Some(args[1].span),
                        )
                        .help("chain with (fn ((x T)) result-producing-expression)"),
                    );
                    return TypedExpr::error(expression.span);
                };
                unify_or_report(
                    &mut self.diagnostics,
                    &next_err,
                    &err_ty,
                    args[1].span,
                    "and-then error type",
                );
                result_named(next_ok, err_ty)
            }
            crate::typed::Combinator::OrElse => {
                let Some((params, ret)) = callable() else {
                    return TypedExpr::error(expression.span);
                };
                if params.len() != 1 {
                    self.combinator_arity_error(expression, head, &params);
                    return TypedExpr::error(expression.span);
                }
                unify_or_report(
                    &mut self.diagnostics,
                    &params[0],
                    &err_ty,
                    args[1].span,
                    "or-else function parameter",
                );
                let Some((next_ok, next_err)) = ret.named_parts().and_then(|(name, type_args)| {
                    (name == "Result" && type_args.len() == 2)
                        .then(|| (type_args[0].clone(), type_args[1].clone()))
                }) else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3042",
                            format!("or-else function must return a Result, found {}", ret),
                            Some(args[1].span),
                        )
                        .help("recover with (fn ((e E)) result-producing-expression)"),
                    );
                    return TypedExpr::error(expression.span);
                };
                unify_or_report(
                    &mut self.diagnostics,
                    &next_ok,
                    &ok_ty,
                    args[1].span,
                    "or-else value type",
                );
                result_named(ok_ty, next_err)
            }
            crate::typed::Combinator::UnwrapOr => {
                unify_or_report(
                    &mut self.diagnostics,
                    &operand.ty,
                    &ok_ty,
                    args[1].span,
                    "unwrap-or fallback",
                );
                ok_ty.clone()
            }
            crate::typed::Combinator::UnwrapOrElse => {
                let Some((params, ret)) = callable() else {
                    return TypedExpr::error(expression.span);
                };
                if params.len() != 1 {
                    self.combinator_arity_error(expression, head, &params);
                    return TypedExpr::error(expression.span);
                }
                unify_or_report(
                    &mut self.diagnostics,
                    &params[0],
                    &err_ty,
                    args[1].span,
                    "unwrap-or-else function parameter",
                );
                unify_or_report(
                    &mut self.diagnostics,
                    &ret,
                    &ok_ty,
                    args[1].span,
                    "unwrap-or-else return type",
                );
                ok_ty.clone()
            }
        };
        TypedExpr {
            kind: TypedExprKind::ResultCombinator {
                combinator,
                is_maybe: false,
                result: Box::new(result),
                operand: Some(Box::new(operand)),
            },
            ty,
            span: expression.span,
        }
    }

    fn combinator_arity_error(&mut self, expression: &Expr, head: &str, params: &[Type]) {
        self.diagnostics.push(
            Diagnostic::error(
                "LST3041",
                format!(
                    "{} expects a single-parameter function, found {} parameters",
                    head,
                    params.len()
                ),
                Some(expression.span),
            )
            .help("combinator functions take exactly the value being transformed"),
        );
    }

    fn check_try(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 && args.len() != 2 {
            return self.arity_error(expression, "try", 1, args.len());
        }
        if self.closure_depth > 0 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3012",
                    "try is not supported inside unannotated closures",
                    Some(expression.span),
                )
                .help("add an explicit -> ReturnType annotation on the closure, or match the result inside it"),
            );
        }
        let operand = self.check_expr(&args[0], env, None);
        let (ok_ty, err_ty, is_maybe) = match &operand.ty {
            Type::Generic { name, args } if name == "Result" && args.len() == 2 => {
                (args[0].clone(), Some(args[1].clone()), false)
            }
            Type::Generic { name, args } if name == "Maybe" && args.len() == 1 => {
                (args[0].clone(), None, true)
            }
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3035",
                        "try requires a (Result ok err) or (Maybe T) operand",
                        Some(args[0].span),
                    )
                    .expected("(Result ok err) or (Maybe T)")
                    .actual(other.to_string()),
                );
                return TypedExpr::error(expression.span);
            }
        };
        let return_type = self
            .current_yield_type
            .clone()
            .or_else(|| self.current_return.clone())
            .unwrap_or(Type::Error);
        let mut map_err: Option<Box<TypedExpr>> = None;
        if is_maybe {
            if args.len() == 2 {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "try error mapper is only valid on (Result T E) operands",
                    Some(args[1].span),
                ));
            }
            match &return_type {
                Type::Generic { name, args } if name == "Maybe" && args.len() == 1 => {}
                other => {
                    let mut diagnostic = Diagnostic::error(
                        "LST3037",
                        "try on a (Maybe T) requires the enclosing function to return a (Maybe U)",
                        Some(expression.span),
                    )
                    .expected("(Maybe U) return type")
                    .actual(other.to_string());
                    if matches!(other, Type::Generic { name, args } if name == "Result" && args.len() == 2)
                    {
                        diagnostic = diagnostic
                            .help("use (ok-or expr err) to convert (Maybe T) to (Result T E)");
                    }
                    self.diagnostics.push(diagnostic);
                }
            }
        } else {
            let err_ty = err_ty.unwrap();
            match &return_type {
                Type::Generic {
                    name,
                    args: ret_args,
                } if name == "Result" && ret_args.len() == 2 => {
                    if let Some(map_expr) = args.get(1) {
                        let expected_fn = Type::Fn {
                            params: vec![err_ty],
                            ret: Box::new(ret_args[1].clone()),
                        };
                        let mut mapper = self.check_expr(map_expr, env, Some(&expected_fn));
                        unify_or_report(
                            &mut self.diagnostics,
                            &mapper.ty,
                            &expected_fn,
                            map_expr.span,
                            "try error mapper",
                        );
                        default_inference(&mut mapper);
                        map_err = Some(Box::new(mapper));
                    } else if ret_args[1] != err_ty {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3036",
                                "try error type does not match the function's error type",
                                Some(expression.span),
                            )
                            .expected(ret_args[1].to_string())
                            .actual(err_ty.to_string())
                            .help("pass an error mapper (try expr (fn ((e E)) ...)) or wrap with (with-context expr \"msg\")"),
                        );
                    }
                }
                other => {
                    let mut diagnostic = Diagnostic::error(
                        "LST3037",
                        "try requires the enclosing function to return a (Result ok err)",
                        Some(expression.span),
                    )
                    .expected("(Result ok err) return type")
                    .actual(other.to_string());
                    if matches!(other, Type::Generic { name, args } if name == "Maybe" && args.len() == 1)
                    {
                        diagnostic =
                            diagnostic.help("use (ok expr) to convert (Result T E) to (Maybe T)");
                    }
                    self.diagnostics.push(diagnostic);
                }
            }
        }
        TypedExpr {
            kind: TypedExprKind::Try {
                operand: Box::new(operand),
                is_maybe,
                map_err,
            },
            ty: ok_ty,
            span: expression.span,
        }
    }

    fn check_vector(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "vector requires an element type",
                    Some(expression.span),
                )
                .expected("(vector Type element ...)"),
            );
            return TypedExpr::error(expression.span);
        }
        let element_type = match self.parse_scoped_type(&args[0]) {
            Ok(ty) => ty,
            Err(diagnostic) => {
                self.diagnostics.push(diagnostic);
                Type::Error
            }
        };
        let mut elements = Vec::new();
        for element_expr in &args[1..] {
            let mut element = self.check_expr(element_expr, env, Some(&element_type));
            unify_or_report(
                &mut self.diagnostics,
                &element.ty,
                &element_type,
                element_expr.span,
                "vector element",
            );
            force_type(&mut element, &element_type);
            default_inference(&mut element);
            box_coerce(
                &mut element,
                env,
                &mut self.stored_fn_params,
                self.in_impl_method,
                &mut self.diagnostics,
            );
            elements.push(element);
        }
        TypedExpr {
            kind: TypedExprKind::Vector {
                element_type: element_type.clone(),
                elements,
            },
            ty: Type::Vec(Box::new(element_type)),
            span: expression.span,
        }
    }

    fn check_index(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        by_ref: bool,
    ) -> TypedExpr {
        let form = if by_ref { "at-ref" } else { "at" };
        if args.len() != 2 {
            return self.arity_error(expression, form, 2, args.len());
        }
        let vector = self.check_expr(&args[0], env, None);
        let element_type = match vector_element_type(&vector.ty) {
            Some(ty) => ty,
            None => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("{} requires a vector", form),
                        Some(args[0].span),
                    )
                    .expected("(vec T) or a reference to one")
                    .actual(vector.ty.to_string()),
                );
                Type::Error
            }
        };
        let mut index = self.check_expr(&args[1], env, Some(&Type::Usize));
        default_inference(&mut index);
        let integer_index = matches!(
            index.ty,
            Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::I128
                | Type::Isize
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
                | Type::U128
        );
        if integer_index {
            // Any concrete integer type indexes: the usize conversion is a
            // mechanical widening at the boundary, emitted as a cast rather
            // than demanded of the user at every indexed loop.
            index = TypedExpr {
                kind: TypedExprKind::IndexCoerce {
                    expr: Box::new(index),
                },
                ty: Type::Usize,
                span: args[1].span,
            };
        } else {
            unify_or_report(
                &mut self.diagnostics,
                &index.ty,
                &Type::Usize,
                args[1].span,
                "vector index",
            );
            force_type(&mut index, &Type::Usize);
            default_inference(&mut index);
        }
        // A Copy bound makes implicit element copies valid, the same as a
        // concrete copy type; otherwise copying stays explicit.
        let copy_capable = self.type_is_copy(&element_type)
            || (contains_type_param(&element_type)
                && self.capability_satisfied(&element_type, "Copy"));
        if !by_ref && !copy_capable {
            let diagnostic = Diagnostic::error(
                "LST3019",
                format!(
                    "at cannot move or copy non-copy element type {}",
                    element_type
                ),
                Some(expression.span),
            );
            let diagnostic = if contains_type_param(&element_type) {
                diagnostic.help("declare a Copy bound, or use (clone (at-ref xs index)) when copying is intentional")
            } else {
                diagnostic.help("use (clone (at-ref xs index)) when copying is intentional")
            };
            self.diagnostics.push(diagnostic);
        }
        let ty = if by_ref {
            Type::Ref {
                mutable: false,
                inner: Box::new(element_type),
            }
        } else {
            element_type
        };
        let kind = if by_ref {
            TypedExprKind::IndexRef {
                vector: Box::new(vector),
                index: Box::new(index),
            }
        } else {
            TypedExprKind::Index {
                vector: Box::new(vector),
                index: Box::new(index),
            }
        };
        TypedExpr {
            kind,
            ty,
            span: expression.span,
        }
    }

    fn check_len(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "len", 1, args.len());
        }
        let value = self.check_expr(&args[0], env, None);
        if !is_sequence_like(&value.ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    "len requires a vector or string",
                    Some(args[0].span),
                )
                .actual(value.ty.to_string()),
            );
        }
        TypedExpr {
            kind: TypedExprKind::Len(Box::new(value)),
            ty: Type::Usize,
            span: expression.span,
        }
    }

    /// Check an integer operand at an index position: any concrete integer
    /// type widens mechanically to usize, mirroring vector indexing.
    fn check_index_operand(&mut self, arg: &Expr, env: &mut Env) -> TypedExpr {
        let mut index = self.check_expr(arg, env, Some(&Type::Usize));
        default_inference(&mut index);
        let integer_index = matches!(
            index.ty,
            Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::I128
                | Type::Isize
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
                | Type::U128
        );
        if integer_index {
            return TypedExpr {
                kind: TypedExprKind::IndexCoerce {
                    expr: Box::new(index),
                },
                ty: Type::Usize,
                span: arg.span,
            };
        }
        unify_or_report(
            &mut self.diagnostics,
            &index.ty,
            &Type::Usize,
            arg.span,
            "vector index",
        );
        force_type(&mut index, &Type::Usize);
        default_inference(&mut index);
        index
    }

    /// Check `(range lo hi)`: both operands unify to one integer type, with
    /// inference converging the way arithmetic does — `(range 0 (len x))`
    /// types the literal 0 as usize through unification. The result is the
    /// half-open Rust range, empty when lo >= hi, matching Rust exactly.
    fn check_range(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "range", 2, args.len());
        }
        let mut lo = self.check_expr(&args[0], env, None);
        let mut hi = self.check_expr(&args[1], env, None);
        // Integer inference may stay undecided — it defaults to i64 later —
        // but float inference must not pass: Rust ranges iterate only over
        // Step types, which floats are not, and the user deserves a frontend
        // error rather than a trait-error leak from the backend.
        let unified = match unify(&lo.ty, &hi.ty) {
            Some(ty) if ty.is_integer() || ty == Type::InferInt => ty,
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "range requires integer bounds",
                        Some(expression.span),
                    )
                    .expected(format!("{} and {}", lo.ty, hi.ty))
                    .help("both bounds must be the same integer type; the loop variable then counts in that type"),
                );
                Type::Error
            }
        };
        if unified != Type::Error {
            force_type(&mut lo, &unified);
            force_type(&mut hi, &unified);
        }
        default_inference(&mut lo);
        default_inference(&mut hi);
        let item = if unified == Type::Error {
            Type::Error
        } else {
            unified.clone()
        };
        TypedExpr {
            kind: TypedExprKind::Range {
                lo: Box::new(lo),
                hi: Box::new(hi),
            },
            ty: Type::Range(Box::new(item)),
            span: expression.span,
        }
    }

    fn check_swap(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 3 {
            return self.arity_error(expression, "swap!", 3, args.len());
        }
        let Some(vector) = self.check_place(&args[0], env) else {
            return TypedExpr::error(expression.span);
        };
        if vector_element_type(&vector.ty).is_none() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    "swap! requires a vector place or reference",
                    Some(args[0].span),
                )
                .actual(vector.ty.to_string()),
            );
            return TypedExpr::error(expression.span);
        }
        let mutable_access = match &vector.ty {
            Type::Ref { mutable: true, .. } => true,
            Type::Ref { mutable: false, .. } => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3005",
                        "cannot swap through a shared vector reference",
                        Some(args[0].span),
                    )
                    .help("use mutref at the original call site when mutation is intentional"),
                );
                false
            }
            _ => self.validate_mutable_place(&vector, env),
        };
        if !mutable_access {
            return TypedExpr::error(expression.span);
        }
        let first = self.check_index_operand(&args[1], env);
        let second = self.check_index_operand(&args[2], env);
        TypedExpr {
            kind: TypedExprKind::Swap {
                vector: Box::new(vector),
                first: Box::new(first),
                second: Box::new(second),
            },
            ty: Type::Unit,
            span: expression.span,
        }
    }

    /// `(cmp a b)` — three-way comparison for `Ord`-capable operands,
    /// returning the prelude `Ordering` enum. Operands inspect and never
    /// consume: one reference layer peels per side exactly like the
    /// comparison operators. Floats are refused in the frontend because
    /// they implement only `PartialOrd` — NaN must never be silently
    /// ordered by the language. Everything else concrete stays with
    /// rustc, the instantiation authority.
    fn check_cmp(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "cmp", 2, args.len());
        }
        let left = self.check_expr(&args[0], env, None);
        let right = self.check_expr(&args[1], env, None);
        let peeled = |ty: &Type| match ty.strip_lifetimes() {
            Type::Ref { inner, .. } => inner.as_ref().clone(),
            other => other,
        };
        let unified = match unify(&peeled(&left.ty), &peeled(&right.ty)) {
            Some(ty) => ty,
            None => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "cmp received incompatible types",
                        Some(expression.span),
                    )
                    .expected(left.ty.to_string())
                    .actual(right.ty.to_string()),
                );
                Type::Error
            }
        };
        self.gate_ord(&unified, expression.span, "cmp");
        TypedExpr {
            kind: TypedExprKind::Cmp {
                left: Box::new(left),
                right: Box::new(right),
            },
            ty: Type::Struct("Ordering".to_owned()),
            span: expression.span,
        }
    }

    /// The shared `Ord` enforcement for `cmp` operands and `sort!`
    /// elements. Type parameters need an explicit Ord bound in the
    /// capability lattice; floats are refused because they are only
    /// partially ordered; every other concrete type defers to rustc.
    fn gate_ord(&mut self, ty: &Type, span: Span, context: &str) {
        if matches!(ty, Type::Error) {
            return;
        }
        if matches!(ty, Type::F32 | Type::F64 | Type::InferFloat | Type::Complex) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    if matches!(ty, Type::Complex) {
                        format!(
                            "{} requires totally ordered types; complex numbers are unordered",
                            context
                        )
                    } else {
                        format!(
                            "{} requires totally ordered types; floats are only partially ordered",
                            context
                        )
                    },
                    Some(span),
                )
                .help(
                    "write an explicit comparator with sort-by! so ordering is a deliberate choice",
                ),
            );
            return;
        }
        if contains_type_param(ty) && !self.capability_satisfied(ty, "Ord") {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3034",
                    format!(
                        "{} requires an Ord bound on the type parameter in {}",
                        context, ty
                    ),
                    Some(span),
                )
                .help("declare the bound on the function: (defn name ((T Ord)) ...)"),
            );
        }
    }

    /// Validate a mutable vector place shared by `sort!` and `sort-by!`:
    /// place shape, vector element extraction, and mutable access exactly
    /// as `swap!` validates them.
    fn check_sort_place(
        &mut self,
        args: &[Expr],
        env: &mut Env,
        name: &str,
    ) -> Option<(TypedExpr, Type)> {
        let vector = self.check_place(&args[0], env)?;
        let Some(element_type) = vector_element_type(&vector.ty) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    format!("{} requires a vector place or reference", name),
                    Some(args[0].span),
                )
                .actual(vector.ty.to_string()),
            );
            return None;
        };
        let mutable_access = match &vector.ty {
            Type::Ref { mutable: true, .. } => true,
            Type::Ref { mutable: false, .. } => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3005",
                        format!("cannot {} through a shared vector reference", name),
                        Some(args[0].span),
                    )
                    .help("use mutref at the original call site when mutation is intentional"),
                );
                false
            }
            _ => self.validate_mutable_place(&vector, env),
        };
        if !mutable_access {
            return None;
        }
        Some((vector, element_type))
    }

    /// `(sort! vector-place)` — ascending stable sort of `Ord`-capable
    /// elements, mirroring `Vec::sort` exactly.
    fn check_sort(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "sort!", 1, args.len());
        }
        let Some((vector, element_type)) = self.check_sort_place(args, env, "sort!") else {
            return TypedExpr::error(expression.span);
        };
        self.gate_ord(&element_type, args[0].span, "sort!");
        TypedExpr {
            kind: TypedExprKind::Sort {
                vector: Box::new(vector),
            },
            ty: Type::Unit,
            span: expression.span,
        }
    }

    /// `(sort-by! vector-place comparator)` — stable sort by a user
    /// comparator `(fn ((a (ref T)) (b (ref T))) Ordering)`. Element access
    /// is shared-only: mutation during a comparison would corrupt the
    /// ordering, and Rust's sort_by passes shared borrows for the same
    /// reason.
    fn check_sort_by(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "sort-by!", 2, args.len());
        }
        let Some((vector, element_type)) = self.check_sort_place(args, env, "sort-by!") else {
            return TypedExpr::error(expression.span);
        };
        let expected_cmp = Type::Fn {
            params: vec![
                Type::Ref {
                    mutable: false,
                    inner: Box::new(element_type.clone()),
                },
                Type::Ref {
                    mutable: false,
                    inner: Box::new(element_type.clone()),
                },
            ],
            ret: Box::new(Type::Struct("Ordering".to_owned())),
        };
        let comparator = self.check_expr(&args[1], env, Some(&expected_cmp));
        let Some((params, ret)) = callable_type(&comparator.ty) else {
            if !matches!(comparator.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3041",
                        format!(
                            "sort-by! expects a function as its second operand, found {}",
                            comparator.ty
                        ),
                        Some(args[1].span),
                    )
                    .help("pass a closure like (fn ((a (ref T)) (b (ref T))) (cmp ...))"),
                );
            }
            return TypedExpr::error(expression.span);
        };
        if params.len() != 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "sort-by! comparator must take exactly two parameters, found {}",
                        params.len()
                    ),
                    Some(args[1].span),
                )
                .expected("(fn ((a (ref T)) (b (ref T))) Ordering)"),
            );
            return TypedExpr::error(expression.span);
        }
        let shared_element = || Type::Ref {
            mutable: false,
            inner: Box::new(element_type.clone()),
        };
        for (index, param) in params.iter().enumerate() {
            unify_or_report(
                &mut self.diagnostics,
                param,
                &shared_element(),
                args[1].span,
                if index == 0 {
                    "sort-by! comparator first parameter"
                } else {
                    "sort-by! comparator second parameter"
                },
            );
        }
        unify_or_report(
            &mut self.diagnostics,
            &ret,
            &Type::Struct("Ordering".to_owned()),
            args[1].span,
            "sort-by! comparator return",
        );
        TypedExpr {
            kind: TypedExprKind::SortBy {
                vector: Box::new(vector),
                comparator: Box::new(comparator),
            },
            ty: Type::Unit,
            span: expression.span,
        }
    }

    fn require_mutable_vec_place(
        &mut self,
        form: &str,
        arg: &Expr,
        env: &mut Env,
    ) -> Option<(TypedExpr, Type)> {
        let vector = self.check_place(arg, env)?;
        let Some(element_type) = vector_element_type(&vector.ty) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    format!("{} requires a vector place or reference", form),
                    Some(arg.span),
                )
                .actual(vector.ty.to_string()),
            );
            return None;
        };
        let mutable_access = match &vector.ty {
            Type::Ref { mutable: true, .. } => true,
            Type::Ref { mutable: false, .. } => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3005",
                        format!("cannot {} through a shared vector reference", form),
                        Some(arg.span),
                    )
                    .help("use mutref at the original call site when mutation is intentional"),
                );
                false
            }
            _ => self.validate_mutable_place(&vector, env),
        };
        mutable_access.then_some((vector, element_type))
    }

    fn check_at_mut(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "at-mut", 2, args.len());
        }
        let Some((vector, element_type)) = self.require_mutable_vec_place("at-mut", &args[0], env)
        else {
            return TypedExpr::error(expression.span);
        };
        let index = self.check_index_operand(&args[1], env);
        TypedExpr {
            kind: TypedExprKind::IndexMut {
                vector: Box::new(vector),
                index: Box::new(index),
            },
            ty: Type::Ref {
                mutable: true,
                inner: Box::new(element_type),
            },
            span: expression.span,
        }
    }

    fn check_coll_op(
        &mut self,
        expression: &Expr,
        head: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        use crate::typed::CollOp::*;
        let make = |op, elem_type, args, ty| TypedExpr {
            kind: TypedExprKind::CollOp {
                op,
                elem_type,
                args,
            },
            ty,
            span: expression.span,
        };
        match head {
            "vec-with-capacity" => {
                if args.len() != 2 {
                    return self.arity_error(expression, head, 2, args.len());
                }
                let elem_ty = match self.parse_scoped_type(&args[0]) {
                    Ok(t) => t,
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        return TypedExpr::error(expression.span);
                    }
                };
                let cap = self.check_index_operand(&args[1], env);
                make(
                    VecWithCapacity,
                    Some(elem_ty.clone()),
                    vec![cap],
                    Type::Vec(Box::new(elem_ty)),
                )
            }
            "vec-clear!" => {
                if args.len() != 1 {
                    return self.arity_error(expression, head, 1, args.len());
                }
                let Some((vector, _)) = self.require_mutable_vec_place(head, &args[0], env) else {
                    return TypedExpr::error(expression.span);
                };
                make(VecClear, None, vec![vector], Type::Unit)
            }
            "vec-reverse!" => {
                if args.len() != 1 {
                    return self.arity_error(expression, head, 1, args.len());
                }
                let Some((vector, _)) = self.require_mutable_vec_place(head, &args[0], env) else {
                    return TypedExpr::error(expression.span);
                };
                make(VecReverse, None, vec![vector], Type::Unit)
            }
            "vec-truncate!" => {
                if args.len() != 2 {
                    return self.arity_error(expression, head, 2, args.len());
                }
                let Some((vector, _)) = self.require_mutable_vec_place(head, &args[0], env) else {
                    return TypedExpr::error(expression.span);
                };
                let new_len = self.check_index_operand(&args[1], env);
                make(VecTruncate, None, vec![vector, new_len], Type::Unit)
            }
            "vec-remove!" => {
                if args.len() != 2 {
                    return self.arity_error(expression, head, 2, args.len());
                }
                let Some((vector, element_type)) =
                    self.require_mutable_vec_place(head, &args[0], env)
                else {
                    return TypedExpr::error(expression.span);
                };
                let index = self.check_index_operand(&args[1], env);
                make(VecRemove, None, vec![vector, index], element_type)
            }
            "vec-insert!" => {
                if args.len() != 3 {
                    return self.arity_error(expression, head, 3, args.len());
                }
                let Some((vector, element_type)) =
                    self.require_mutable_vec_place(head, &args[0], env)
                else {
                    return TypedExpr::error(expression.span);
                };
                let index = self.check_index_operand(&args[1], env);
                let mut value = self.check_expr(&args[2], env, Some(&element_type));
                unify_or_report(
                    &mut self.diagnostics,
                    &value.ty,
                    &element_type,
                    args[2].span,
                    "inserted vector element",
                );
                force_type(&mut value, &element_type);
                default_inference(&mut value);
                box_coerce(
                    &mut value,
                    env,
                    &mut self.stored_fn_params,
                    self.in_impl_method,
                    &mut self.diagnostics,
                );
                make(VecInsert, None, vec![vector, index, value], Type::Unit)
            }
            "vec-extend!" => {
                if args.len() != 2 {
                    return self.arity_error(expression, head, 2, args.len());
                }
                let Some((vector, element_type)) =
                    self.require_mutable_vec_place(head, &args[0], env)
                else {
                    return TypedExpr::error(expression.span);
                };
                let expected_other = Type::Vec(Box::new(element_type));
                let mut other = self.check_expr(&args[1], env, Some(&expected_other));
                default_inference(&mut other);
                unify_or_report(
                    &mut self.diagnostics,
                    &other.ty,
                    &expected_other,
                    args[1].span,
                    "vec-extend! source",
                );
                make(VecExtend, None, vec![vector, other], Type::Unit)
            }
            "vec-contains?" => {
                if args.len() != 2 {
                    return self.arity_error(expression, head, 2, args.len());
                }
                let vector = self.check_expr(&args[0], env, None);
                let Some(element_type) = vector_element_type(&vector.ty) else {
                    if !matches!(vector.ty, Type::Error) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                "vec-contains? requires a vector",
                                Some(args[0].span),
                            )
                            .expected("(vec T) or a reference to one")
                            .actual(vector.ty.to_string()),
                        );
                    }
                    return TypedExpr::error(expression.span);
                };
                let hint = (!matches!(element_type, Type::String)).then_some(&element_type);
                let mut needle = self.check_expr(&args[1], env, hint);
                default_inference(&mut needle);
                let peeled = peel_references(&needle.ty);
                let str_match = matches!(element_type, Type::String) && matches!(peeled, Type::Str);
                if !str_match && !matches!(needle.ty, Type::Error) {
                    unify_or_report(
                        &mut self.diagnostics,
                        &peeled,
                        &element_type,
                        args[1].span,
                        "vec-contains? needle",
                    );
                }
                make(VecContains, None, vec![vector, needle], Type::Bool)
            }
            "map-keys" | "map-values" => {
                if args.len() != 1 {
                    return self.arity_error(expression, head, 1, args.len());
                }
                let map = self.check_expr(&args[0], env, None);
                let Some((key_ty, val_ty)) = hashmap_parts(&map.ty) else {
                    if !matches!(map.ty, Type::Error) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!("{} requires a hashmap", head),
                                Some(args[0].span),
                            )
                            .expected("(hashmap K V) or a reference to one")
                            .actual(map.ty.to_string()),
                        );
                    }
                    return TypedExpr::error(expression.span);
                };
                let (op, item_ty) = if head == "map-keys" {
                    (MapKeys, key_ty)
                } else {
                    (MapValues, val_ty)
                };
                if contains_type_param(&item_ty) && !self.capability_satisfied(&item_ty, "Clone") {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3034",
                            format!("{} requires a Clone bound on {}", head, item_ty),
                            Some(args[0].span),
                        )
                        .help("add a Clone bound to the type parameter"),
                    );
                }
                make(op, None, vec![map], Type::Vec(Box::new(item_ty)))
            }
            "str-as-bytes" => {
                if args.len() != 1 {
                    return self.arity_error(expression, head, 1, args.len());
                }
                let text = self.check_expr(&args[0], env, None);
                let peeled = peel_references(&text.ty);
                if !matches!(peeled, Type::Str | Type::String | Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "str-as-bytes requires a str or string",
                            Some(args[0].span),
                        )
                        .actual(text.ty.to_string()),
                    );
                }
                make(StrAsBytes, None, vec![text], Type::Vec(Box::new(Type::U8)))
            }
            "from-utf8" => {
                if args.len() != 1 {
                    return self.arity_error(expression, head, 1, args.len());
                }
                let bytes = self.check_expr(&args[0], env, None);
                let peeled = peel_references(&bytes.ty);
                let is_byte_vec =
                    matches!(peeled, Type::Vec(ref inner) if matches!(inner.as_ref(), Type::U8));
                if !is_byte_vec && !matches!(bytes.ty, Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "from-utf8 requires a (vec u8) or reference to one",
                            Some(args[0].span),
                        )
                        .actual(bytes.ty.to_string()),
                    );
                }
                make(
                    FromUtf8,
                    None,
                    vec![bytes],
                    result_type(Type::String, Type::String),
                )
            }
            "with-context" => {
                if args.len() != 2 {
                    return self.arity_error(expression, head, 2, args.len());
                }
                let res = self.check_expr(&args[0], env, None);
                let (ok_ty, err_ty) = match &res.ty {
                    Type::Generic { name, args: rargs } if name == "Result" && rargs.len() == 2 => {
                        (rargs[0].clone(), rargs[1].clone())
                    }
                    other => {
                        if !matches!(other, Type::Error) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "LST3040",
                                    "with-context requires a (Result T E) operand",
                                    Some(args[0].span),
                                )
                                .actual(other.to_string()),
                            );
                        }
                        return TypedExpr::error(expression.span);
                    }
                };
                if contains_type_param(&err_ty) && !self.capability_satisfied(&err_ty, "Display") {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3034",
                            format!("with-context requires Display on error type {}", err_ty),
                            Some(args[0].span),
                        )
                        .help("add a Display bound or convert the error explicitly with try/map-error"),
                    );
                }
                let msg = self.check_expr(&args[1], env, None);
                if !matches!(
                    peel_references(&msg.ty),
                    Type::Str | Type::String | Type::Error
                ) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "with-context message must be str or string",
                            Some(args[1].span),
                        )
                        .actual(msg.ty.to_string()),
                    );
                }
                make(
                    WithContext,
                    None,
                    vec![res, msg],
                    result_type(ok_ty, Type::String),
                )
            }
            "bytes-slice" => {
                if args.len() != 2 && args.len() != 3 {
                    return self.arity_error(expression, head, 2, args.len());
                }
                let bytes = self.check_expr(&args[0], env, None);
                let peeled = peel_references(&bytes.ty);
                let is_byte_vec =
                    matches!(peeled, Type::Vec(ref inner) if matches!(inner.as_ref(), Type::U8));
                if !is_byte_vec && !matches!(bytes.ty, Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "bytes-slice requires a (vec u8) or reference to one",
                            Some(args[0].span),
                        )
                        .actual(bytes.ty.to_string()),
                    );
                }
                let lo = self.check_index_operand(&args[1], env);
                let mut checked = vec![bytes, lo];
                if let Some(hi_expr) = args.get(2) {
                    checked.push(self.check_index_operand(hi_expr, env));
                }
                make(BytesSlice, None, checked, Type::Vec(Box::new(Type::U8)))
            }
            _ => unreachable!(),
        }
    }

    fn check_pop(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "pop!", 1, args.len());
        }
        let Some(vector) = self.check_place(&args[0], env) else {
            return TypedExpr::error(expression.span);
        };
        let Some(element_type) = vector_element_type(&vector.ty) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    "pop! requires a vector place or reference",
                    Some(args[0].span),
                )
                .actual(vector.ty.to_string()),
            );
            return TypedExpr::error(expression.span);
        };
        let mutable_access = match &vector.ty {
            Type::Ref { mutable: true, .. } => true,
            Type::Ref { mutable: false, .. } => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3005",
                        "cannot pop through a shared vector reference",
                        Some(args[0].span),
                    )
                    .help("use mutref at the original call site when mutation is intentional"),
                );
                false
            }
            _ => self.validate_mutable_place(&vector, env),
        };
        if !mutable_access {
            return TypedExpr::error(expression.span);
        }
        TypedExpr {
            kind: TypedExprKind::Pop {
                vector: Box::new(vector),
            },
            ty: element_type,
            span: expression.span,
        }
    }

    fn check_push(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "push!", 2, args.len());
        }
        let Some(vector) = self.check_place(&args[0], env) else {
            return TypedExpr::error(expression.span);
        };
        // String places push chars, mirroring String::push exactly — the
        // accumulation primitive for lexers, with no quadratic re-joining.
        // str places are immutable static slices and can never push.
        let stringy = match &vector.ty {
            Type::String => true,
            Type::Ref { inner, .. } => matches!(inner.as_ref(), Type::String),
            _ => false,
        };
        let element_type = if stringy {
            Type::Char
        } else {
            let Some(element_type) = vector_element_type(&vector.ty) else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "push! requires a vector or string place",
                        Some(args[0].span),
                    )
                    .actual(vector.ty.to_string()),
                );
                return TypedExpr::error(expression.span);
            };
            element_type
        };
        let mutable_access = match &vector.ty {
            Type::Ref { mutable: true, .. } => true,
            Type::Ref { mutable: false, .. } => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3005",
                        "cannot push through a shared reference",
                        Some(args[0].span),
                    )
                    .help("use mutref at the original call site when mutation is intentional"),
                );
                false
            }
            _ => self.validate_mutable_place(&vector, env),
        };
        if !mutable_access {
            return TypedExpr::error(expression.span);
        }
        let mut value = self.check_expr(&args[1], env, Some(&element_type));
        unify_or_report(
            &mut self.diagnostics,
            &value.ty,
            &element_type,
            args[1].span,
            "pushed value",
        );
        force_type(&mut value, &element_type);
        default_inference(&mut value);
        box_coerce(
            &mut value,
            env,
            &mut self.stored_fn_params,
            self.in_impl_method,
            &mut self.diagnostics,
        );
        TypedExpr {
            kind: TypedExprKind::Push {
                vector: Box::new(vector),
                value: Box::new(value),
            },
            ty: Type::Unit,
            span: expression.span,
        }
    }

    fn check_hashmap_new(&mut self, expression: &Expr, args: &[Expr], _env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "hashmap construction requires exactly a key and value type",
                    Some(expression.span),
                )
                .expected("(hashmap KeyType ValueType)"),
            );
            return TypedExpr::error(expression.span);
        }
        let key_type = match self.parse_scoped_type(&args[0]) {
            Ok(ty) => ty,
            Err(diagnostic) => {
                self.diagnostics.push(diagnostic);
                Type::Error
            }
        };
        let value_type = match self.parse_scoped_type(&args[1]) {
            Ok(ty) => ty,
            Err(diagnostic) => {
                self.diagnostics.push(diagnostic);
                Type::Error
            }
        };
        TypedExpr {
            kind: TypedExprKind::HashMapNew,
            ty: Type::HashMap(Box::new(key_type), Box::new(value_type)),
            span: expression.span,
        }
    }

    fn check_hashset_new(&mut self, expression: &Expr, args: &[Expr], _env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "hashset construction requires exactly an element type",
                    Some(expression.span),
                )
                .expected("(hashset ElementType)"),
            );
            return TypedExpr::error(expression.span);
        }
        let element_type = match self.parse_scoped_type(&args[0]) {
            Ok(ty) => ty,
            Err(diagnostic) => {
                self.diagnostics.push(diagnostic);
                Type::Error
            }
        };
        TypedExpr {
            kind: TypedExprKind::HashSetNew,
            ty: Type::HashSet(Box::new(element_type)),
            span: expression.span,
        }
    }

    /// Generic-key operations need `Eq + Hash` on the key in the emitted
    /// Rust; when the key mentions a type parameter the bound must be
    /// declared explicitly, exactly like Copy for implicit element copies.
    /// Concrete keys stay with rustc, the instantiation authority.
    fn gate_hash_key(&mut self, key_type: &Type, span: Span) {
        if contains_type_param(key_type) && !self.capability_satisfied(key_type, "Hash") {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3043",
                    format!("hash key type {} requires a Hash bound", key_type),
                    Some(span),
                )
                .help(
                    "declare a Hash bound on the type parameter: (defn f (K) (bounds (Hash)) ...)",
                ),
            );
        }
    }

    /// Check a lookup or removal key operand. Keys are only borrowed for the
    /// lookup — never consumed, never allocated: a `str` operand searches a
    /// `string`-keyed map zero-cost through Rust's Borrow-based lookup, and
    /// reference operands pass straight through. Anything else must unify
    /// with the stored key type exactly; coercion would allocate a throwaway
    /// key, which is precisely the cost lookup must not hide.
    fn check_lookup_key(
        &mut self,
        arg: &Expr,
        env: &mut Env,
        key_type: &Type,
        context: &str,
    ) -> TypedExpr {
        let mut key = self.check_expr(arg, env, Some(key_type));
        default_inference(&mut key);
        let peeled = peel_references(&key.ty);
        let zero_cost_str = matches!(key_type, Type::String) && matches!(peeled, Type::Str);
        let compatible =
            zero_cost_str || unify(&peeled, key_type).is_some_and(|joined| joined == *key_type);
        if !compatible && !matches!(key.ty, Type::Error) && !matches!(key_type, Type::Error) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    format!("type mismatch in {}", context),
                    Some(arg.span),
                )
                .expected(key_type.to_string())
                .actual(key.ty.to_string()),
            );
        }
        key
    }

    fn check_map_insert(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 3 {
            return self.arity_error(expression, "map-insert!", 3, args.len());
        }
        let Some(map) = self.check_place(&args[0], env) else {
            return TypedExpr::error(expression.span);
        };
        let Some((key_type, value_type)) = hashmap_parts(&map.ty) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    "map-insert! requires a hashmap place or reference",
                    Some(args[0].span),
                )
                .actual(map.ty.to_string()),
            );
            return TypedExpr::error(expression.span);
        };
        let mutable_access = match &map.ty {
            Type::Ref { mutable: true, .. } => true,
            Type::Ref { mutable: false, .. } => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3005",
                        "cannot insert through a shared reference",
                        Some(args[0].span),
                    )
                    .help("use mutref at the original call site when mutation is intentional"),
                );
                false
            }
            _ => self.validate_mutable_place(&map, env),
        };
        if !mutable_access {
            return TypedExpr::error(expression.span);
        }
        self.gate_hash_key(&key_type, args[0].span);
        // Keys and values move into the map, so insertion is a directional
        // coercion boundary exactly like push!: str keys allocate into owned
        // strings here — honestly, because the map stores them.
        let mut key = self.check_expr(&args[1], env, Some(&key_type));
        unify_or_report(
            &mut self.diagnostics,
            &key.ty,
            &key_type,
            args[1].span,
            "inserted key",
        );
        force_type(&mut key, &key_type);
        default_inference(&mut key);
        box_coerce(
            &mut key,
            env,
            &mut self.stored_fn_params,
            self.in_impl_method,
            &mut self.diagnostics,
        );
        let mut value = self.check_expr(&args[2], env, Some(&value_type));
        unify_or_report(
            &mut self.diagnostics,
            &value.ty,
            &value_type,
            args[2].span,
            "inserted value",
        );
        force_type(&mut value, &value_type);
        default_inference(&mut value);
        box_coerce(
            &mut value,
            env,
            &mut self.stored_fn_params,
            self.in_impl_method,
            &mut self.diagnostics,
        );
        TypedExpr {
            kind: TypedExprKind::MapInsert {
                map: Box::new(map),
                key: Box::new(key),
                value: Box::new(value),
            },
            ty: Type::Unit,
            span: expression.span,
        }
    }

    fn check_map_get(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        mode: crate::typed::MapGetMode,
    ) -> TypedExpr {
        use crate::typed::MapGetMode;
        let form = match mode {
            MapGetMode::Copy => "map-get",
            MapGetMode::Ref => "map-get-ref",
            MapGetMode::Mut => "map-get-mut",
        };
        if args.len() != 2 {
            return self.arity_error(expression, form, 2, args.len());
        }
        let map = self.check_expr(&args[0], env, None);
        let Some((key_type, value_type)) = hashmap_parts(&map.ty) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    format!("{} requires a hashmap", form),
                    Some(args[0].span),
                )
                .expected("(hashmap K V) or a reference to one")
                .actual(map.ty.to_string()),
            );
            return TypedExpr::error(expression.span);
        };
        if mode == MapGetMode::Mut {
            // Method-call emission auto-reborrows owned receivers, so rustc
            // remains the mutability authority for them; a shared reference
            // in the type, though, is a hard frontend refusal — no mutref
            // can ever be minted through it.
            let mut layer = &map.ty;
            loop {
                match layer {
                    Type::Ref {
                        mutable: true,
                        inner,
                    } => layer = inner,
                    Type::Ref { mutable: false, .. } => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3005",
                                "cannot mutably access values through a shared reference",
                                Some(args[0].span),
                            )
                            .help(
                                "use mutref at the original call site when mutation is intentional",
                            ),
                        );
                        break;
                    }
                    _ => break,
                }
            }
        }
        self.gate_hash_key(&key_type, args[0].span);
        let key = self.check_lookup_key(&args[1], env, &key_type, &format!("{} key", form));
        if mode == MapGetMode::Copy {
            let copy_capable = self.type_is_copy(&value_type)
                || (contains_type_param(&value_type)
                    && self.capability_satisfied(&value_type, "Copy"));
            if !copy_capable {
                let diagnostic = Diagnostic::error(
                    "LST3019",
                    format!(
                        "map-get cannot move or copy non-copy value type {}",
                        value_type
                    ),
                    Some(expression.span),
                );
                let diagnostic = if contains_type_param(&value_type) {
                    diagnostic.help("declare a Copy bound, or use map-get-ref and clone explicitly when copying is intentional")
                } else {
                    diagnostic
                        .help("use map-get-ref and clone explicitly when copying is intentional")
                };
                self.diagnostics.push(diagnostic);
            }
        }
        let payload = match mode {
            MapGetMode::Copy => value_type,
            MapGetMode::Ref => Type::Ref {
                mutable: false,
                inner: Box::new(value_type),
            },
            MapGetMode::Mut => Type::Ref {
                mutable: true,
                inner: Box::new(value_type),
            },
        };
        TypedExpr {
            kind: TypedExprKind::MapGet {
                map: Box::new(map),
                key: Box::new(key),
                mode,
            },
            ty: Type::Generic {
                name: "Maybe".to_owned(),
                args: vec![payload],
            },
            span: expression.span,
        }
    }

    fn check_map_remove(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "map-remove!", 2, args.len());
        }
        let Some(map) = self.check_place(&args[0], env) else {
            return TypedExpr::error(expression.span);
        };
        let Some((key_type, value_type)) = hashmap_parts(&map.ty) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    "map-remove! requires a hashmap place or reference",
                    Some(args[0].span),
                )
                .actual(map.ty.to_string()),
            );
            return TypedExpr::error(expression.span);
        };
        let mutable_access = match &map.ty {
            Type::Ref { mutable: true, .. } => true,
            Type::Ref { mutable: false, .. } => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3005",
                        "cannot remove through a shared reference",
                        Some(args[0].span),
                    )
                    .help("use mutref at the original call site when mutation is intentional"),
                );
                false
            }
            _ => self.validate_mutable_place(&map, env),
        };
        if !mutable_access {
            return TypedExpr::error(expression.span);
        }
        self.gate_hash_key(&key_type, args[0].span);
        let key = self.check_lookup_key(&args[1], env, &key_type, "map-remove! key");
        TypedExpr {
            kind: TypedExprKind::MapRemove {
                map: Box::new(map),
                key: Box::new(key),
            },
            ty: Type::Generic {
                name: "Maybe".to_owned(),
                args: vec![value_type],
            },
            span: expression.span,
        }
    }

    fn check_map_contains(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        let form = expression.head_symbol().unwrap_or("map-contains?");
        if args.len() != 2 {
            return self.arity_error(expression, form, 2, args.len());
        }
        let container = self.check_expr(&args[0], env, None);
        let key_type = if form == "set-contains?" {
            match hashset_element(&container.ty) {
                Some(element) => element,
                None => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "set-contains? requires a hashset",
                            Some(args[0].span),
                        )
                        .expected("(hashset T) or a reference to one")
                        .actual(container.ty.to_string()),
                    );
                    return TypedExpr::error(expression.span);
                }
            }
        } else {
            match hashmap_parts(&container.ty) {
                Some((key, _)) => key,
                None => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "map-contains? requires a hashmap",
                            Some(args[0].span),
                        )
                        .expected("(hashmap K V) or a reference to one")
                        .actual(container.ty.to_string()),
                    );
                    return TypedExpr::error(expression.span);
                }
            }
        };
        self.gate_hash_key(&key_type, args[0].span);
        let key = self.check_lookup_key(&args[1], env, &key_type, &format!("{} key", form));
        TypedExpr {
            kind: TypedExprKind::MapContains {
                map: Box::new(container),
                key: Box::new(key),
            },
            ty: Type::Bool,
            span: expression.span,
        }
    }

    fn check_set_insert(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "set-insert!", 2, args.len());
        }
        let Some(set) = self.check_place(&args[0], env) else {
            return TypedExpr::error(expression.span);
        };
        let Some(element_type) = hashset_element(&set.ty) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    "set-insert! requires a hashset place or reference",
                    Some(args[0].span),
                )
                .actual(set.ty.to_string()),
            );
            return TypedExpr::error(expression.span);
        };
        let mutable_access = match &set.ty {
            Type::Ref { mutable: true, .. } => true,
            Type::Ref { mutable: false, .. } => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3005",
                        "cannot insert through a shared reference",
                        Some(args[0].span),
                    )
                    .help("use mutref at the original call site when mutation is intentional"),
                );
                false
            }
            _ => self.validate_mutable_place(&set, env),
        };
        if !mutable_access {
            return TypedExpr::error(expression.span);
        }
        self.gate_hash_key(&element_type, args[0].span);
        let mut element = self.check_expr(&args[1], env, Some(&element_type));
        unify_or_report(
            &mut self.diagnostics,
            &element.ty,
            &element_type,
            args[1].span,
            "inserted element",
        );
        force_type(&mut element, &element_type);
        default_inference(&mut element);
        box_coerce(
            &mut element,
            env,
            &mut self.stored_fn_params,
            self.in_impl_method,
            &mut self.diagnostics,
        );
        TypedExpr {
            kind: TypedExprKind::SetInsert {
                set: Box::new(set),
                element: Box::new(element),
            },
            ty: Type::Unit,
            span: expression.span,
        }
    }

    fn check_set_remove(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "set-remove!", 2, args.len());
        }
        let Some(set) = self.check_place(&args[0], env) else {
            return TypedExpr::error(expression.span);
        };
        let Some(element_type) = hashset_element(&set.ty) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    "set-remove! requires a hashset place or reference",
                    Some(args[0].span),
                )
                .actual(set.ty.to_string()),
            );
            return TypedExpr::error(expression.span);
        };
        let mutable_access = match &set.ty {
            Type::Ref { mutable: true, .. } => true,
            Type::Ref { mutable: false, .. } => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3005",
                        "cannot remove through a shared reference",
                        Some(args[0].span),
                    )
                    .help("use mutref at the original call site when mutation is intentional"),
                );
                false
            }
            _ => self.validate_mutable_place(&set, env),
        };
        if !mutable_access {
            return TypedExpr::error(expression.span);
        }
        self.gate_hash_key(&element_type, args[0].span);
        let element = self.check_lookup_key(&args[1], env, &element_type, "set-remove! element");
        TypedExpr {
            kind: TypedExprKind::SetRemove {
                set: Box::new(set),
                element: Box::new(element),
            },
            ty: Type::Bool,
            span: expression.span,
        }
    }

    fn check_match(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "match requires a scrutinee and at least one arm",
                    Some(expression.span),
                )
                .expected("(match value ((Variant pattern...) body ...) ... (_ body ...))"),
            );
            return TypedExpr::error(expression.span);
        }
        let scrutinee = self.check_expr(&args[0], env, None);
        // Match operates on enum values (optionally behind one reference) or
        // on scalar values directly: bool, str, and the integer types.
        // Floats are matchable scrutinees because bindings, wildcards, and
        // guards work over them; only float *literal* patterns are refused,
        // at the pattern level.
        fn is_scalar_matchable(ty: &Type) -> bool {
            matches!(
                ty,
                Type::Bool
                    | Type::Str
                    | Type::Char
                    | Type::I8
                    | Type::I16
                    | Type::I32
                    | Type::I64
                    | Type::I128
                    | Type::Isize
                    | Type::U8
                    | Type::U16
                    | Type::U32
                    | Type::U64
                    | Type::U128
                    | Type::Usize
                    | Type::InferInt
                    | Type::F32
                    | Type::F64
                    | Type::InferFloat
            )
        }
        let mut cur_ty = scrutinee.ty.strip_lifetimes();
        let mut match_reference_mutability: Option<bool> = None;
        loop {
            match cur_ty {
                Type::Ref { mutable, inner } => {
                    match_reference_mutability = Some(match match_reference_mutability {
                        Some(prev) => prev && mutable,
                        None => mutable,
                    });
                    cur_ty = *inner;
                }
                Type::Rc(inner) => {
                    match_reference_mutability = Some(false);
                    cur_ty = *inner;
                }
                other => {
                    cur_ty = other;
                    break;
                }
            }
        }
        let scrutinee_pattern_type = match cur_ty {
            ty if ty.named_parts().is_some()
                || is_scalar_matchable(&ty)
                || matches!(ty, Type::Tuple(_) | Type::Array(_, _)) =>
            {
                ty
            }
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3025",
                        "match requires an enum, struct, tuple, array, or scalar value",
                        Some(args[0].span),
                    )
                    .actual(other.to_string())
                    .help("patterns match enum variants, structs, tuples, arrays, ranges, literals, bindings, and wildcards"),
                );
                return TypedExpr::error(expression.span);
            }
        };
        // Enum scrutinees resolve their definition for variant-directed
        // exhaustiveness reporting; structs, tuples, arrays, and scalars are
        // validated directly by their pattern checkers.
        let mut enum_def = None;
        if let Some((name, _)) = scrutinee_pattern_type
            .named_parts()
            .map(|(name, args)| (name.to_owned(), args.to_vec()))
        {
            if let Some(definition) = self.enums.get(&name).cloned() {
                enum_def = Some(definition);
            } else if !self.structs.contains_key(&name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3025",
                        format!("type '{}' cannot be matched", name),
                        Some(args[0].span),
                    )
                    .help("define the type with defenum or defstruct"),
                );
                return TypedExpr::error(expression.span);
            }
        }

        let mut arms = Vec::new();
        let mut saw_catchall = false;
        for arm_expr in &args[1..] {
            let Some(arm_items) = arm_expr.as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "match arm must be a (pattern body...) list",
                        Some(arm_expr.span),
                    )
                    .expected("((Variant pattern...) body ...) or (_ body ...)"),
                );
                continue;
            };
            if arm_items.len() < 2 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "match arm requires a pattern and at least one body expression",
                        Some(arm_expr.span),
                    )
                    .expected("((Variant pattern...) body ...)"),
                );
                continue;
            }
            if saw_catchall {
                self.diagnostics.push(Diagnostic::error(
                    "LST3028",
                    "match arm is unreachable because a catch-all arm already appeared",
                    Some(arm_expr.span),
                ));
            }

            env.push_scope();
            let mut binding_names = HashSet::new();
            let pattern = self.check_pattern(
                &arm_items[0],
                &scrutinee_pattern_type,
                match_reference_mutability,
                &mut binding_names,
                env,
            );
            // A bare `when` symbol directly after the pattern introduces a
            // guard. It can never be a valid body expression, because bare
            // symbols in body position would be unknown variables, so the
            // keyword interpretation is unambiguous.
            let (guard, body_items) =
                if arm_items.len() >= 3 && arm_items[1].as_symbol() == Some("when") {
                    let mut guard = self.check_expr(&arm_items[2], env, Some(&Type::Bool));
                    self.require_bool(&mut guard);
                    (Some(guard), &arm_items[3..])
                } else {
                    (None, &arm_items[1..])
                };
            if guard.is_some() && body_items.is_empty() {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "guarded match arm requires at least one body expression",
                        Some(arm_expr.span),
                    )
                    .expected("(pattern when guard body ...)"),
                );
            }
            // Only unguarded catch-alls end reachability: a guarded catch-all
            // may not fire, so later arms remain reachable.
            if guard.is_none() && pattern.as_ref().is_some_and(TypedPattern::is_catch_all) {
                saw_catchall = true;
            }
            let body = self.check_sequence(body_items, env, expected, arm_expr.span);
            env.pop_scope();
            if let Some(pattern) = pattern {
                arms.push(TypedMatchArm {
                    pattern,
                    guard,
                    body,
                    span: arm_expr.span,
                });
            }
        }

        let mut result_type: Option<Type> = None;
        for arm in &arms {
            result_type = Some(match result_type {
                None => arm.body.ty.clone(),
                Some(existing) => match unify(&existing, &arm.body.ty) {
                    Some(ty) => ty,
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                "match arms have incompatible types",
                                Some(arm.span),
                            )
                            .expected(existing.to_string())
                            .actual(arm.body.ty.to_string())
                            .help("match is an expression in Lust, so every arm must agree"),
                        );
                        Type::Error
                    }
                },
            });
        }
        let mut unified = result_type.unwrap_or(Type::Error);
        if unified.is_infer_numeric()
            && let Some(expected) = expected
            && unify(&unified, expected).is_some()
        {
            unified = expected.clone();
        }
        for arm in &mut arms {
            force_type(&mut arm.body, &unified);
        }
        // As with if branches, function-typed arms must share one runtime
        // representation: box every unboxed arm body.
        if matches!(unified, Type::Fn { .. }) {
            for arm in &mut arms {
                box_coerce(
                    &mut arm.body,
                    env,
                    &mut self.stored_fn_params,
                    self.in_impl_method,
                    &mut self.diagnostics,
                );
            }
        }

        let no_errors_so_far = !self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error);
        if no_errors_so_far && !patterns_are_exhaustive(&arms, &scrutinee_pattern_type, &self.enums)
        {
            let missing = enum_def
                .as_ref()
                .map(|definition| {
                    let represented = arms
                        .iter()
                        .flat_map(|arm| represented_variants(&arm.pattern))
                        .collect::<HashSet<_>>();
                    definition
                        .variants
                        .iter()
                        .filter(|variant| !represented.contains(&variant.name))
                        .map(|variant| variant.name.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let witness = missing_pattern_witness(&arms, &scrutinee_pattern_type, &self.enums);
            let mut message = if missing.is_empty() {
                "non-exhaustive match; nested patterns do not cover every value".to_owned()
            } else {
                format!(
                    "non-exhaustive match; missing variant(s): {}",
                    missing.join(", ")
                )
            };
            if let Some(witness) = witness {
                message.push_str(&format!("; for example, no arm covers {}", witness));
            }
            self.diagnostics.push(
                Diagnostic::error("LST3029", message, Some(expression.span)).help(
                    "cover every variant, complete nested coverage, or add a final (_ ...) arm",
                ),
            );
        }

        TypedExpr {
            kind: TypedExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            ty: unified,
            span: expression.span,
        }
    }

    fn check_pattern(
        &mut self,
        pattern_expr: &Expr,
        expected_type: &Type,
        reference_mutability: Option<bool>,
        binding_names: &mut HashSet<String>,
        env: &mut Env,
    ) -> Option<TypedPattern> {
        if let Some(name) = pattern_expr.as_symbol().map(str::to_owned) {
            if name == "_" {
                return Some(TypedPattern::Wildcard {
                    span: pattern_expr.span,
                });
            }
            if !is_value_ident(&name) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2008",
                    format!("invalid match binding identifier '{}'", name),
                    Some(pattern_expr.span),
                ));
            }
            if !binding_names.insert(name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2010",
                    format!("duplicate match binding '{}'", name),
                    Some(pattern_expr.span),
                ));
            }
            let ty = match reference_mutability {
                Some(mutable) if *expected_type != Type::Error => Type::Ref {
                    mutable,
                    inner: Box::new(expected_type.clone()),
                },
                _ => expected_type.clone(),
            };
            let var_id = self.alloc_var_id();
            env.insert(
                name.clone(),
                VarInfo {
                    var_id,
                    ty: ty.clone(),
                    mutable: false,
                    decl_name_span: None,
                    // variant fields live in storage representation
                    fn_boxed: matches!(ty, Type::Fn { .. }),
                    fn_generic_param: None,
                    local_fn: None,
                    fn_static: false,
                },
            );
            return Some(TypedPattern::Binding(TypedPatternBinding {
                name,
                var_id,
                ty,
                span: pattern_expr.span,
            }));
        }

        // Literal patterns: integers, strings, and booleans match by value.
        // Floats are refused honestly because their equality semantics
        // surprise in pattern position.
        match &pattern_expr.kind {
            crate::ast::ExprKind::Integer(literal) => {
                let valid = matches!(
                    expected_type,
                    Type::I8
                        | Type::I16
                        | Type::I32
                        | Type::I64
                        | Type::I128
                        | Type::Isize
                        | Type::U8
                        | Type::U16
                        | Type::U32
                        | Type::U64
                        | Type::U128
                        | Type::Usize
                        | Type::InferInt
                );
                if !valid && *expected_type != Type::Error {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "integer literal pattern does not match the scrutinee type",
                            Some(pattern_expr.span),
                        )
                        .expected(expected_type.to_string())
                        .actual("integer"),
                    );
                }
                return Some(TypedPattern::Literal {
                    value: LiteralPatternValue::Integer(literal.clone()),
                    ty: expected_type.clone(),
                    span: pattern_expr.span,
                });
            }
            crate::ast::ExprKind::String(literal) => {
                if *expected_type != Type::Str && *expected_type != Type::Error {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "string literal pattern does not match the scrutinee type",
                            Some(pattern_expr.span),
                        )
                        .expected(expected_type.to_string())
                        .actual("str"),
                    );
                }
                return Some(TypedPattern::Literal {
                    value: LiteralPatternValue::String(literal.clone()),
                    ty: Type::Str,
                    span: pattern_expr.span,
                });
            }
            crate::ast::ExprKind::Char(value) => {
                if *expected_type != Type::Char && *expected_type != Type::Error {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "char literal pattern does not match the scrutinee type",
                            Some(pattern_expr.span),
                        )
                        .expected(expected_type.to_string())
                        .actual("char"),
                    );
                }
                return Some(TypedPattern::Literal {
                    value: LiteralPatternValue::Char(*value),
                    ty: Type::Char,
                    span: pattern_expr.span,
                });
            }
            crate::ast::ExprKind::Bool(value) => {
                if *expected_type != Type::Bool && *expected_type != Type::Error {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "boolean literal pattern does not match the scrutinee type",
                            Some(pattern_expr.span),
                        )
                        .expected(expected_type.to_string())
                        .actual("bool"),
                    );
                }
                return Some(TypedPattern::Literal {
                    value: LiteralPatternValue::Bool(*value),
                    ty: Type::Bool,
                    span: pattern_expr.span,
                });
            }
            crate::ast::ExprKind::Float(_) => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3032",
                        "float literal patterns are not supported",
                        Some(pattern_expr.span),
                    )
                    .help("compare floats with explicit tolerance checks in a guard instead"),
                );
                return None;
            }
            _ => {}
        }

        let Some(items) = pattern_expr.as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3031",
                    "unsupported match pattern",
                    Some(pattern_expr.span),
                )
                .expected("a binding, _, literal, (or pattern ...), or (Variant pattern...)"),
            );
            return None;
        };
        if items.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "match pattern must not be empty",
                Some(pattern_expr.span),
            ));
            return None;
        }
        let Some(head_name) = items[0].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "match variant pattern must begin with a symbol",
                Some(items[0].span),
            ));
            return None;
        };

        // Or-patterns: alternatives are checked independently, and every
        // alternative must bind the same names so the arm body sees a
        // consistent environment regardless of which matched.
        if head_name == "or" {
            if items.len() < 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "or-patterns require at least two alternatives",
                        Some(pattern_expr.span),
                    )
                    .expected("(or pattern pattern ...)"),
                );
                return None;
            }
            let mut alternatives = Vec::new();
            let mut expected_bindings: Option<Vec<String>> = None;
            for alternative_expr in &items[1..] {
                let mut alternative_names = HashSet::new();
                let alternative = if expected_bindings.is_none() {
                    // The first alternative binds directly into the shared
                    // scope; later alternatives validate against it.
                    self.check_pattern(
                        alternative_expr,
                        expected_type,
                        reference_mutability,
                        &mut alternative_names,
                        env,
                    )
                } else {
                    env.push_scope();
                    let alternative = self.check_pattern(
                        alternative_expr,
                        expected_type,
                        reference_mutability,
                        &mut alternative_names,
                        env,
                    );
                    env.pop_scope();
                    alternative
                };
                let mut names = alternative_names.iter().cloned().collect::<Vec<_>>();
                names.sort();
                if let Some(expected) = &expected_bindings {
                    if names != *expected {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3033",
                                "or-pattern alternatives must bind the same names",
                                Some(alternative_expr.span),
                            )
                            .expected(expected.join(", "))
                            .actual(names.join(", ")),
                        );
                    }
                } else {
                    expected_bindings = Some(names);
                }
                binding_names.extend(alternative_names);
                if let Some(alternative) = alternative {
                    alternatives.push(alternative);
                } else {
                    alternatives.push(TypedPattern::Wildcard {
                        span: alternative_expr.span,
                    });
                }
            }
            return Some(TypedPattern::Or {
                patterns: alternatives,
                span: pattern_expr.span,
            });
        }

        // Range patterns: `(range lo hi)` (exclusive) or `(range= lo hi)`
        // (inclusive) over integer or char literals.
        if head_name == "range" || head_name == "range=" {
            let inclusive = head_name == "range=";
            if items.len() != 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        format!("{} pattern requires start and end literals", head_name),
                        Some(pattern_expr.span),
                    )
                    .expected(format!("({} lo hi)", head_name)),
                );
                return None;
            }
            let parse_bound = |expr: &Expr, expected_ty: &Type| -> Option<LiteralPatternValue> {
                match &expr.kind {
                    crate::ast::ExprKind::Integer(raw)
                        if expected_ty.is_integer()
                            || matches!(expected_ty, Type::InferInt | Type::Error) =>
                    {
                        Some(LiteralPatternValue::Integer(raw.clone()))
                    }
                    crate::ast::ExprKind::Char(ch)
                        if matches!(expected_ty, Type::Char | Type::Error) =>
                    {
                        Some(LiteralPatternValue::Char(*ch))
                    }
                    _ => None,
                }
            };
            let (Some(start), Some(end)) = (
                parse_bound(&items[1], expected_type),
                parse_bound(&items[2], expected_type),
            ) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3031",
                    format!(
                        "{} pattern bounds must be integer or char literals matching {}",
                        head_name, expected_type
                    ),
                    Some(pattern_expr.span),
                ));
                return None;
            };
            return Some(TypedPattern::Range {
                start,
                end,
                inclusive,
                ty: expected_type.clone(),
                span: pattern_expr.span,
            });
        }

        // Tuple patterns: `(tuple pat1 pat2 ...)`.
        if head_name == "tuple" {
            let Type::Tuple(elem_tys) = expected_type else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3031",
                        "tuple pattern requires a tuple-typed value",
                        Some(pattern_expr.span),
                    )
                    .actual(expected_type.to_string()),
                );
                return None;
            };
            if items.len() - 1 != elem_tys.len() {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    format!(
                        "tuple pattern expects {} element(s), received {}",
                        elem_tys.len(),
                        items.len() - 1
                    ),
                    Some(pattern_expr.span),
                ));
                return None;
            }
            let mut elements = Vec::with_capacity(elem_tys.len());
            for (elem_expr, elem_ty) in items[1..].iter().zip(elem_tys.iter()) {
                let pat = self
                    .check_pattern(elem_expr, elem_ty, reference_mutability, binding_names, env)
                    .unwrap_or(TypedPattern::Wildcard {
                        span: elem_expr.span,
                    });
                elements.push(pat);
            }
            return Some(TypedPattern::Tuple {
                elements,
                span: pattern_expr.span,
            });
        }

        // Fixed-size array patterns: `(array pat1 pat2 ...)`.
        if head_name == "array" {
            let Type::Array(elem_ty, arr_len) = expected_type else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3031",
                        "array pattern requires a fixed-size array value",
                        Some(pattern_expr.span),
                    )
                    .actual(expected_type.to_string()),
                );
                return None;
            };
            if items.len() - 1 != *arr_len {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    format!(
                        "array pattern expects {} element(s), received {}",
                        arr_len,
                        items.len() - 1
                    ),
                    Some(pattern_expr.span),
                ));
                return None;
            }
            let mut elements = Vec::with_capacity(*arr_len);
            for elem_expr in &items[1..] {
                let pat = self
                    .check_pattern(elem_expr, elem_ty, reference_mutability, binding_names, env)
                    .unwrap_or(TypedPattern::Wildcard {
                        span: elem_expr.span,
                    });
                elements.push(pat);
            }
            return Some(TypedPattern::Array {
                elements,
                span: pattern_expr.span,
            });
        }

        // Struct patterns: `(StructName field1 (field2 nested-pat) ..)`.
        if let Some((pattern_struct_name, pattern_type_args)) = expected_type
            .named_parts()
            .map(|(name, args)| (name.to_owned(), args.to_vec()))
            && let Some(struct_def) = self.structs.get(&pattern_struct_name).cloned()
        {
            let expected_key = canonical_key(&self.root_module, &self.current_module, &head_name);
            let resolved_head = self.resolve_reexport(&expected_key);
            if resolved_head != pattern_struct_name && head_name != struct_def.name {
                self.diagnostics.push(Diagnostic::error(
                    "LST3004",
                    format!(
                        "struct pattern '{}' does not match value of type '{}'",
                        head_name, pattern_struct_name
                    ),
                    Some(items[0].span),
                ));
                return None;
            }
            if struct_def.opaque_path.is_some() {
                self.diagnostics.push(Diagnostic::error(
                    "LST2050",
                    format!(
                        "'{}' is an opaque type and cannot be destructured",
                        pattern_struct_name
                    ),
                    Some(pattern_expr.span),
                ));
                return None;
            }
            let substitutions =
                instantiate_type_arguments(&struct_def.type_params, &pattern_type_args);
            let mut seen_fields = HashSet::new();
            let mut fields = Vec::new();
            let mut rest = false;
            for entry in &items[1..] {
                if entry.is_symbol("..") {
                    rest = true;
                    continue;
                }
                let (field_name, field_span, nested_expr) = if let Some(sym) = entry.as_symbol() {
                    (sym.to_owned(), entry.span, entry)
                } else if let Some(pair) = entry.as_list()
                    && pair.len() == 2
                    && let Some(sym) = pair[0].as_symbol()
                {
                    (sym.to_owned(), pair[0].span, &pair[1])
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct match field must be a field name, (field pattern), or ..",
                        Some(entry.span),
                    ));
                    continue;
                };
                if !seen_fields.insert(field_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3007",
                        format!("duplicate field '{}' in struct pattern", field_name),
                        Some(field_span),
                    ));
                    continue;
                }
                let Some(field_def) = struct_def.fields.iter().find(|f| f.name == field_name)
                else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3006",
                        format!(
                            "struct '{}' has no field '{}'",
                            pattern_struct_name, field_name
                        ),
                        Some(field_span),
                    ));
                    continue;
                };
                self.member_references.push(MemberReference {
                    kind: MemberReferenceKind::Field,
                    name: field_name.clone(),
                    owner_type: pattern_struct_name.clone(),
                    span: field_span,
                    module: self.current_module.clone(),
                });
                let field_ty = substitute_type(&field_def.ty, &substitutions);
                let pat = self
                    .check_pattern(
                        nested_expr,
                        &field_ty,
                        reference_mutability,
                        binding_names,
                        env,
                    )
                    .unwrap_or(TypedPattern::Wildcard {
                        span: nested_expr.span,
                    });
                fields.push((field_name, pat));
            }
            if !rest {
                for field_def in &struct_def.fields {
                    if !seen_fields.contains(&field_def.name) {
                        self.diagnostics.push(Diagnostic::error(
                            "LST3008",
                            format!(
                                "missing field '{}' in struct pattern (or add ..)",
                                field_def.name
                            ),
                            Some(pattern_expr.span),
                        ));
                    }
                }
            }
            return Some(TypedPattern::Struct {
                struct_name: pattern_struct_name,
                fields,
                rest,
                span: pattern_expr.span,
            });
        }

        let variant_name = head_name;
        let Some((pattern_enum_name, pattern_type_args)) = expected_type
            .named_parts()
            .map(|(name, args)| (name.to_owned(), args.to_vec()))
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3031",
                    "constructor patterns require an enum-typed value",
                    Some(pattern_expr.span),
                )
                .actual(expected_type.to_string()),
            );
            return None;
        };
        let Some(pattern_enum) = self.enums.get(&pattern_enum_name).cloned() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3031",
                    format!("type '{}' is not an enum", pattern_enum_name),
                    Some(pattern_expr.span),
                )
                .help("only enum constructors can appear in constructor patterns"),
            );
            return None;
        };
        let Some(variant) = pattern_enum
            .variants
            .iter()
            .find(|variant| variant.name == variant_name)
            .cloned()
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3026",
                    format!(
                        "enum '{}' has no variant '{}'",
                        pattern_enum_name, variant_name
                    ),
                    Some(items[0].span),
                )
                .help("variant names are UpperCamelCase and scoped by the type being matched"),
            );
            return None;
        };

        let substitutions =
            instantiate_type_arguments(&pattern_enum.type_params, &pattern_type_args);
        if variant.is_struct_variant() {
            let mut seen_fields = HashSet::new();
            let mut fields = Vec::new();
            let mut named_fields = Vec::new();
            let mut rest = false;
            for entry in &items[1..] {
                if entry.is_symbol("..") {
                    rest = true;
                    continue;
                }
                let (field_name, field_span, nested_expr) = if let Some(sym) = entry.as_symbol() {
                    (sym.to_owned(), entry.span, entry)
                } else if let Some(pair) = entry.as_list()
                    && pair.len() == 2
                    && let Some(sym) = pair[0].as_symbol()
                {
                    (sym.to_owned(), pair[0].span, &pair[1])
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant pattern field must be a field name, (field pattern), or ..",
                        Some(entry.span),
                    ));
                    continue;
                };
                if !seen_fields.insert(field_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3007",
                        format!(
                            "duplicate field '{}' in variant pattern '{}'",
                            field_name, variant_name
                        ),
                        Some(field_span),
                    ));
                    continue;
                }
                let Some(field_def) = variant
                    .fields
                    .iter()
                    .find(|f| f.name.as_deref() == Some(field_name.as_str()))
                else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3006",
                        format!("variant '{}' has no field '{}'", variant_name, field_name),
                        Some(field_span),
                    ));
                    continue;
                };
                self.member_references.push(MemberReference {
                    kind: MemberReferenceKind::Field,
                    name: field_name.clone(),
                    owner_type: format!("{}::{}", pattern_enum_name, variant_name),
                    span: field_span,
                    module: self.current_module.clone(),
                });
                let nested_type = substitute_type(&field_def.ty, &substitutions);
                let nested = self
                    .check_pattern(
                        nested_expr,
                        &nested_type,
                        reference_mutability,
                        binding_names,
                        env,
                    )
                    .unwrap_or(TypedPattern::Wildcard {
                        span: nested_expr.span,
                    });
                named_fields.push(field_name);
                fields.push(nested);
            }
            if !rest {
                for field_def in &variant.fields {
                    if let Some(fname) = &field_def.name
                        && !seen_fields.contains(fname)
                    {
                        self.diagnostics.push(Diagnostic::error(
                            "LST3008",
                            format!(
                                "missing field '{}' in variant pattern '{}' (or add ..)",
                                fname, variant_name
                            ),
                            Some(pattern_expr.span),
                        ));
                    }
                }
            }
            self.member_references.push(MemberReference {
                kind: MemberReferenceKind::Variant,
                name: variant_name.clone(),
                owner_type: pattern_enum_name.clone(),
                span: items[0].span,
                module: self.current_module.clone(),
            });
            return Some(TypedPattern::Variant {
                enum_name: pattern_enum_name,
                variant: variant_name,
                fields,
                named_fields,
                rest,
                span: pattern_expr.span,
            });
        }
        let pattern_count = items.len() - 1;
        if pattern_count != variant.fields.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "variant '{}' expects {} nested pattern(s) but received {}",
                        variant_name,
                        variant.fields.len(),
                        pattern_count
                    ),
                    Some(pattern_expr.span),
                )
                .expected(variant.fields.len().to_string())
                .actual(pattern_count.to_string()),
            );
        }

        let mut fields = Vec::new();
        for (field_index, nested_expr) in items[1..].iter().enumerate() {
            let nested_type = variant
                .fields
                .get(field_index)
                .map(|field| substitute_type(&field.ty, &substitutions))
                .unwrap_or(Type::Error);
            if let Some(nested) = self.check_pattern(
                nested_expr,
                &nested_type,
                reference_mutability,
                binding_names,
                env,
            ) {
                fields.push(nested);
            } else {
                fields.push(TypedPattern::Wildcard {
                    span: nested_expr.span,
                });
            }
        }
        self.member_references.push(MemberReference {
            kind: MemberReferenceKind::Variant,
            name: variant_name.clone(),
            owner_type: pattern_enum_name.clone(),
            span: items[0].span,
            module: self.current_module.clone(),
        });
        Some(TypedPattern::Variant {
            enum_name: pattern_enum_name.clone(),
            variant: variant_name,
            fields,
            named_fields: Vec::new(),
            rest: false,
            span: pattern_expr.span,
        })
    }

    fn check_tuple_literal(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "tuple requires at least two elements",
                    Some(expression.span),
                )
                .expected("(tuple a b ...)"),
            );
            return TypedExpr::error(expression.span);
        }
        let expected_elems = match expected.map(Type::strip_lifetimes) {
            Some(Type::Tuple(elems)) if elems.len() == args.len() => Some(elems),
            _ => None,
        };
        let mut checked = Vec::with_capacity(args.len());
        let mut elem_tys = Vec::with_capacity(args.len());
        for (i, arg) in args.iter().enumerate() {
            let hint = expected_elems.as_ref().map(|e| &e[i]);
            let mut value = self.check_expr(arg, env, hint);
            if let Some(target_ty) = hint {
                unify_or_report(
                    &mut self.diagnostics,
                    &value.ty,
                    target_ty,
                    arg.span,
                    "tuple element",
                );
                force_type(&mut value, target_ty);
            }
            default_inference(&mut value);
            elem_tys.push(value.ty.clone());
            checked.push(value);
        }
        TypedExpr {
            kind: TypedExprKind::TupleLiteral(checked),
            ty: Type::Tuple(elem_tys),
            span: expression.span,
        }
    }

    fn check_tuple_get(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "tuple-get", 2, args.len());
        }
        let tuple = self.check_expr(&args[0], env, None);
        let peeled = peel_references(&tuple.ty);
        let Type::Tuple(elems) = peeled else {
            if !matches!(tuple.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "tuple-get requires a tuple value or reference",
                        Some(args[0].span),
                    )
                    .actual(tuple.ty.to_string()),
                );
            }
            return TypedExpr::error(expression.span);
        };
        let idx = match &args[1].kind {
            ExprKind::Integer(raw) => raw.replace('_', "").parse::<usize>().ok(),
            _ => None,
        };
        let Some(index) = idx else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "tuple-get index must be a non-negative integer literal",
                Some(args[1].span),
            ));
            return TypedExpr::error(expression.span);
        };
        let Some(elem_ty) = elems.get(index).cloned() else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                format!(
                    "tuple index {} out of range for {}-element tuple",
                    index,
                    elems.len()
                ),
                Some(args[1].span),
            ));
            return TypedExpr::error(expression.span);
        };
        TypedExpr {
            kind: TypedExprKind::TupleGet {
                tuple: Box::new(tuple),
                index,
            },
            ty: elem_ty,
            span: expression.span,
        }
    }

    fn check_make(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "make requires a struct type and fields",
                    Some(expression.span),
                )
                .expected("(make Type [(.. base)] (field value) ...)"),
            );
            return TypedExpr::error(expression.span);
        }
        let struct_type = match self.parse_scoped_type(&args[0]) {
            Ok(ty) if ty.named_parts().is_some() => ty,
            Ok(other) => {
                self.diagnostics.push(
                    Diagnostic::error("LST3004", "make requires a struct type", Some(args[0].span))
                        .actual(other.to_string()),
                );
                return TypedExpr::error(expression.span);
            }
            Err(diagnostic) => {
                self.diagnostics.push(diagnostic);
                return TypedExpr::error(expression.span);
            }
        };
        let Some((struct_name, type_args)) = struct_type
            .named_parts()
            .map(|(name, args)| (name.to_owned(), args.to_vec()))
        else {
            return TypedExpr::error(expression.span);
        };
        if self.enums.contains_key(&struct_name) {
            return self.check_make_enum(expression, args, env, &struct_type);
        }
        let Some(struct_def) = self.structs.get(&struct_name).cloned() else {
            return TypedExpr::error(expression.span);
        };
        if struct_def.opaque_path.is_some() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2050",
                    format!(
                        "'{}' is an opaque type and cannot be constructed with make",
                        struct_name
                    ),
                    Some(expression.span),
                )
                .help("opaque types are defined externally; obtain values through functions"),
            );
            return TypedExpr::error(expression.span);
        }
        let substitutions = instantiate_type_arguments(&struct_def.type_params, &type_args);
        let expected_fields: HashMap<String, Type> = struct_def
            .fields
            .iter()
            .map(|field| {
                (
                    field.name.clone(),
                    substitute_type(&field.ty, &substitutions),
                )
            })
            .collect();
        let mut seen = HashSet::new();
        let mut fields = Vec::new();
        let mut base: Option<Box<TypedExpr>> = None;
        for field_init in &args[1..] {
            let Some(parts) = field_init.as_list() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "struct initializer field must be (name value) or (.. base)",
                    Some(field_init.span),
                ));
                continue;
            };
            if parts.len() != 2 {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "struct initializer field must contain exactly a name and value",
                    Some(field_init.span),
                ));
                continue;
            }
            let Some(field_name) = parts[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "struct initializer field name must be a symbol",
                    Some(parts[0].span),
                ));
                continue;
            };
            if field_name == ".." {
                if base.is_some() {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3007",
                        "duplicate struct update base (.. expr)",
                        Some(field_init.span),
                    ));
                    continue;
                }
                let mut base_expr = self.check_expr(&parts[1], env, Some(&struct_type));
                unify_or_report(
                    &mut self.diagnostics,
                    &base_expr.ty,
                    &struct_type,
                    parts[1].span,
                    "struct update base",
                );
                default_inference(&mut base_expr);
                base = Some(Box::new(base_expr));
                continue;
            }
            if !seen.insert(field_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST3007",
                    format!("duplicate initializer for field '{}'", field_name),
                    Some(parts[0].span),
                ));
            }
            let Some(field_type) = expected_fields.get(&field_name).cloned() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3006",
                    format!("struct '{}' has no field '{}'", struct_name, field_name),
                    Some(parts[0].span),
                ));
                continue;
            };
            self.member_references.push(MemberReference {
                kind: MemberReferenceKind::Field,
                name: field_name.clone(),
                owner_type: struct_name.clone(),
                span: parts[0].span,
                module: self.current_module.clone(),
            });
            let mut value = self.check_expr(&parts[1], env, Some(&field_type));
            unify_or_report(
                &mut self.diagnostics,
                &value.ty,
                &field_type,
                parts[1].span,
                "struct field",
            );
            force_type(&mut value, &field_type);
            default_inference(&mut value);
            box_coerce(
                &mut value,
                env,
                &mut self.stored_fn_params,
                self.in_impl_method,
                &mut self.diagnostics,
            );
            fields.push((field_name, value));
        }
        if base.is_none() {
            for required in expected_fields.keys() {
                if !seen.contains(required) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3008",
                        format!("missing initializer for field '{}'", required),
                        Some(expression.span),
                    ));
                }
            }
        }
        TypedExpr {
            kind: TypedExprKind::Make {
                struct_name: struct_name.clone(),
                type_args,
                fields,
                base,
            },
            ty: struct_type,
            span: expression.span,
        }
    }

    /// Variant constructor shorthand: `(Variant payload ...)` in callee
    /// position constructs the enum without a make form. Resolution mirrors
    /// unqualified type-name visibility — the current module's own enums
    /// plus bare-in-root (including the prelude Result) — and inference
    /// mirrors generic function calls: payloads are checked without an
    /// expected type, type parameters are solved structurally from payload
    /// types, remaining parameters are filled from the expected-type
    /// context, and anything still unsolved is an error pointing at make.
    /// Returns None when the head names no visible variant, so callers can
    /// fall through to their own resolution errors.
    fn check_variant_shorthand(
        &mut self,
        expression: &Expr,
        payload_exprs: &[Expr],
        env: &mut Env,
        variant_name: &str,
        name_span: Span,
        expected: Option<&Type>,
    ) -> Option<TypedExpr> {
        if !is_type_name(variant_name) {
            return None;
        }
        let current_module = self.current_module.clone();
        let root_module = self.root_module.clone();
        let visible = |key: &str| -> bool {
            match key.rsplit_once('/') {
                Some((module, _)) => module == current_module,
                None => {
                    PRELUDE_TYPE_NAMES.contains(&key)
                        || current_module.is_empty()
                        || current_module == root_module
                }
            }
        };
        let mut candidates: Vec<(String, crate::typed::CheckedEnum)> = self
            .enums
            .iter()
            .filter(|(key, _)| visible(key))
            .filter(|(_, enum_def)| {
                enum_def
                    .variants
                    .iter()
                    .any(|variant| variant.name == variant_name)
            })
            .map(|(key, enum_def)| (key.clone(), enum_def.clone()))
            .collect();
        candidates.sort_by(|left, right| left.0.cmp(&right.0));
        if candidates.is_empty() {
            // A variant that exists but is not visible unqualified — owned
            // by another module — deserves a precise error rather than the
            // generic unknown-function fallback the caller would produce.
            let hidden: Vec<String> = self
                .enums
                .iter()
                .filter(|(_, enum_def)| {
                    enum_def
                        .variants
                        .iter()
                        .any(|variant| variant.name == variant_name)
                })
                .map(|(key, _)| key.clone())
                .collect();
            if hidden.is_empty() {
                return None;
            }
            let qualified = hidden
                .iter()
                .map(|key| format!("(make {} ({} ...))", key, variant_name))
                .collect::<Vec<_>>()
                .join(" or ");
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3040",
                    format!(
                        "variant constructor '{}' is not visible unqualified here",
                        variant_name
                    ),
                    Some(name_span),
                )
                .help(format!(
                    "construct through the qualified type: {}",
                    qualified
                )),
            );
            return Some(TypedExpr::error(expression.span));
        }
        // When several visible enums carry the variant, an expected type
        // naming one of them disambiguates — exactly how a human reader
        // resolves the same constructor. Anything else is a honest error.
        let (enum_key, enum_def) = if candidates.len() == 1 {
            candidates.into_iter().next().unwrap()
        } else {
            let named = expected
                .and_then(|expected_type| expected_type.named_parts())
                .map(|(expected_name, _)| expected_name.to_owned());
            let matching: Vec<_> = candidates
                .iter()
                .filter(|(key, _)| Some(key.clone()) == named)
                .cloned()
                .collect();
            if matching.len() == 1 {
                matching.into_iter().next().unwrap()
            } else {
                let names = candidates
                    .iter()
                    .map(|(key, _)| key.rsplit('/').next().unwrap_or(key).to_owned())
                    .collect::<Vec<_>>()
                    .join(", ");
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3038",
                        format!(
                            "variant constructor '{}' is ambiguous across enums: {}",
                            variant_name, names
                        ),
                        Some(name_span),
                    )
                    .help("write the make form with an explicit enum type to disambiguate"),
                );
                return Some(TypedExpr::error(expression.span));
            }
        };
        let variant = enum_def
            .variants
            .iter()
            .find(|variant| variant.name == variant_name)
            .cloned()?;
        self.member_references.push(MemberReference {
            kind: MemberReferenceKind::Variant,
            name: variant_name.to_owned(),
            owner_type: enum_key.clone(),
            span: name_span,
            module: self.current_module.clone(),
        });
        if variant.is_struct_variant() {
            let mut seen = HashSet::new();
            let mut named_entries: Vec<(String, &Expr, TypedExpr, Option<Type>)> = Vec::new();
            for entry in payload_exprs {
                let Some(parts) = entry.as_list() else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant initializer must be (field value)",
                        Some(entry.span),
                    ));
                    continue;
                };
                if parts.len() != 2 {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant initializer must be (field value)",
                        Some(entry.span),
                    ));
                    continue;
                }
                let Some(field_name) = parts[0].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant field name must be a symbol",
                        Some(parts[0].span),
                    ));
                    continue;
                };
                if !seen.insert(field_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3007",
                        format!("duplicate initializer for field '{}'", field_name),
                        Some(parts[0].span),
                    ));
                    continue;
                }
                let field_ty = variant
                    .fields
                    .iter()
                    .find(|f| f.name.as_deref() == Some(field_name.as_str()))
                    .map(|f| f.ty.clone());
                if field_ty.is_none() {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3006",
                        format!("variant '{}' has no field '{}'", variant_name, field_name),
                        Some(parts[0].span),
                    ));
                    continue;
                }
                self.member_references.push(MemberReference {
                    kind: MemberReferenceKind::Field,
                    name: field_name.clone(),
                    owner_type: format!("{}::{}", enum_key, variant_name),
                    span: parts[0].span,
                    module: self.current_module.clone(),
                });
                let typed = self.check_expr(&parts[1], env, None);
                named_entries.push((field_name, &parts[1], typed, field_ty));
            }
            for f in &variant.fields {
                if let Some(fname) = &f.name
                    && !seen.contains(fname)
                {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3008",
                        format!("missing initializer for field '{}'", fname),
                        Some(expression.span),
                    ));
                }
            }
            let mut substitutions = HashMap::new();
            for (_, _, typed, field_ty) in &named_entries {
                if let Some(fty) = field_ty {
                    infer_type_arguments(fty, &typed.ty, &mut substitutions);
                }
            }
            let enum_pattern = if enum_def.type_params.is_empty() {
                Type::Struct(enum_key.clone())
            } else {
                Type::Generic {
                    name: enum_key.clone(),
                    args: enum_def
                        .type_params
                        .iter()
                        .map(|param| Type::Param(param.name.clone()))
                        .collect(),
                }
            };
            if let Some(expected_type) = expected {
                let before = substitutions.clone();
                if !infer_type_arguments(&enum_pattern, expected_type, &mut substitutions) {
                    substitutions = before;
                }
            }
            for substitution in substitutions.values_mut() {
                *substitution = default_type_inference(substitution);
            }
            let mut missing = Vec::new();
            let type_args: Vec<Type> = enum_def
                .type_params
                .iter()
                .map(|param| {
                    substitutions.get(&param.name).cloned().unwrap_or_else(|| {
                        missing.push(param.name.clone());
                        Type::Error
                    })
                })
                .collect();
            if !missing.is_empty() {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3039",
                        format!(
                            "cannot infer type parameter '{}' for variant constructor '{}'",
                            missing.join("', '"),
                            variant_name
                        ),
                        Some(expression.span),
                    )
                    .help("write (make (Enum Type ...) (Variant ...)) to specify type arguments explicitly"),
                );
            }
            let instantiated: HashMap<String, Type> = enum_def
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .zip(type_args.iter().cloned())
                .collect();
            let mut named_fields = Vec::new();
            let mut values = Vec::new();
            for (fname, val_expr, mut typed, field_ty) in named_entries {
                if let Some(fty) = field_ty {
                    let target = substitute_type(&fty, &instantiated);
                    unify_or_report(
                        &mut self.diagnostics,
                        &typed.ty,
                        &target,
                        val_expr.span,
                        "enum variant field",
                    );
                    force_type(&mut typed, &target);
                    default_inference(&mut typed);
                    box_coerce(
                        &mut typed,
                        env,
                        &mut self.stored_fn_params,
                        self.in_impl_method,
                        &mut self.diagnostics,
                    );
                } else {
                    default_inference(&mut typed);
                }
                named_fields.push(fname);
                values.push(typed);
            }
            let enum_type = if type_args.is_empty() {
                Type::Struct(enum_key.clone())
            } else {
                Type::Generic {
                    name: enum_key.clone(),
                    args: type_args.clone(),
                }
            };
            return Some(TypedExpr {
                kind: TypedExprKind::MakeEnum {
                    enum_name: enum_key,
                    type_args,
                    variant: variant_name.to_owned(),
                    named_fields,
                    args: values,
                },
                ty: enum_type,
                span: expression.span,
            });
        }
        if payload_exprs.len() != variant.fields.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "variant '{}' expects {} value(s) but received {}",
                        variant_name,
                        variant.fields.len(),
                        payload_exprs.len()
                    ),
                    Some(expression.span),
                )
                .expected(variant.fields.len().to_string())
                .actual(payload_exprs.len().to_string()),
            );
        }
        let enum_pattern = if enum_def.type_params.is_empty() {
            Type::Struct(enum_key.clone())
        } else {
            Type::Generic {
                name: enum_key.clone(),
                args: enum_def
                    .type_params
                    .iter()
                    .map(|param| Type::Param(param.name.clone()))
                    .collect(),
            }
        };
        let mut expected_subs = HashMap::new();
        if let Some(expected_type) = expected {
            let before = expected_subs.clone();
            if !infer_type_arguments(&enum_pattern, expected_type, &mut expected_subs) {
                expected_subs = before;
            }
        }
        let mut typed_payloads = Vec::new();
        for (index, payload) in payload_exprs.iter().enumerate() {
            let field_hint = variant.fields.get(index).and_then(|field| {
                let candidate = substitute_type(&field.ty, &expected_subs);
                (!contains_type_param(&candidate) && !matches!(candidate, Type::Error))
                    .then_some(candidate)
            });
            typed_payloads.push(self.check_expr(payload, env, field_hint.as_ref()));
        }
        let mut substitutions = HashMap::new();
        for (index, typed) in typed_payloads.iter().enumerate() {
            if let Some(field) = variant.fields.get(index) {
                infer_type_arguments(&field.ty, &typed.ty, &mut substitutions);
            }
        }
        // Unsolved parameters may still be pinned by the surrounding type
        // context: inferring the enum's own parameter pattern against the
        // expected type is the same backpropagation generic calls use.
        if let Some(expected_type) = expected {
            let before = substitutions.clone();
            if !infer_type_arguments(&enum_pattern, expected_type, &mut substitutions) {
                substitutions = before;
            }
        }
        for substitution in substitutions.values_mut() {
            *substitution = default_type_inference(substitution);
        }
        let mut missing = Vec::new();
        let type_args: Vec<Type> = enum_def
            .type_params
            .iter()
            .map(|param| {
                substitutions.get(&param.name).cloned().unwrap_or_else(|| {
                    missing.push(param.name.clone());
                    Type::Error
                })
            })
            .collect();
        if !missing.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3039",
                    format!(
                        "cannot infer type parameter '{}' for variant constructor '{}'",
                        missing.join("', '"),
                        variant_name
                    ),
                    Some(expression.span),
                )
                .help(
                    "write (make (Enum Type ...) (Variant ...)) to specify the type arguments explicitly",
                ),
            );
        }
        let instantiated: HashMap<String, Type> = enum_def
            .type_params
            .iter()
            .map(|param| param.name.clone())
            .zip(type_args.iter().cloned())
            .collect();
        let mut values = Vec::new();
        for (index, typed) in typed_payloads.iter_mut().enumerate() {
            if let Some(field) = variant.fields.get(index) {
                let field_type = substitute_type(&field.ty, &instantiated);
                unify_or_report(
                    &mut self.diagnostics,
                    &typed.ty,
                    &field_type,
                    payload_exprs[index].span,
                    "enum variant field",
                );
                force_type(typed, &field_type);
                default_inference(typed);
                box_coerce(
                    typed,
                    env,
                    &mut self.stored_fn_params,
                    self.in_impl_method,
                    &mut self.diagnostics,
                );
            } else {
                default_inference(typed);
            }
            values.push(std::mem::replace(typed, TypedExpr::error(expression.span)));
        }
        let enum_type = if type_args.is_empty() {
            Type::Struct(enum_key.clone())
        } else {
            Type::Generic {
                name: enum_key.clone(),
                args: type_args.clone(),
            }
        };
        Some(TypedExpr {
            kind: TypedExprKind::MakeEnum {
                enum_name: enum_key,
                type_args,
                variant: variant_name.to_owned(),
                named_fields: Vec::new(),
                args: values,
            },
            ty: enum_type,
            span: expression.span,
        })
    }

    fn check_make_enum(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        enum_type: &Type,
    ) -> TypedExpr {
        if args.len() != 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "enum construction requires exactly a type and one variant form",
                    Some(expression.span),
                )
                .expected("(make Enum (Variant value ...))"),
            );
            return TypedExpr::error(expression.span);
        }
        let Some((enum_name, type_args)) = enum_type
            .named_parts()
            .map(|(name, args)| (name.to_owned(), args.to_vec()))
        else {
            return TypedExpr::error(expression.span);
        };
        let Some(enum_def) = self.enums.get(&enum_name).cloned() else {
            return TypedExpr::error(expression.span);
        };
        let substitutions = instantiate_type_arguments(&enum_def.type_params, &type_args);
        let Some(constructor_items) = args[1].as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "enum constructor must be a (Variant value...) list",
                    Some(args[1].span),
                )
                .expected("(Variant value ...)"),
            );
            return TypedExpr::error(expression.span);
        };
        let Some(variant_name) = constructor_items
            .first()
            .and_then(Expr::as_symbol)
            .map(str::to_owned)
        else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "enum constructor must begin with a variant symbol",
                Some(args[1].span),
            ));
            return TypedExpr::error(expression.span);
        };
        let Some(variant) = enum_def
            .variants
            .iter()
            .find(|variant| variant.name == variant_name)
            .cloned()
        else {
            self.diagnostics.push(Diagnostic::error(
                "LST3026",
                format!("enum '{}' has no variant '{}'", enum_name, variant_name),
                Some(constructor_items[0].span),
            ));
            return TypedExpr::error(expression.span);
        };
        self.member_references.push(MemberReference {
            kind: MemberReferenceKind::Variant,
            name: variant_name.clone(),
            owner_type: enum_name.clone(),
            span: constructor_items[0].span,
            module: self.current_module.clone(),
        });
        if variant.is_struct_variant() {
            let mut seen = HashSet::new();
            let mut named_fields = Vec::new();
            let mut values = Vec::new();
            for entry in &constructor_items[1..] {
                let Some(parts) = entry.as_list() else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant initializer must be (field value)",
                        Some(entry.span),
                    ));
                    continue;
                };
                if parts.len() != 2 {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant initializer must be (field value)",
                        Some(entry.span),
                    ));
                    continue;
                }
                let Some(field_name) = parts[0].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant field name must be a symbol",
                        Some(parts[0].span),
                    ));
                    continue;
                };
                if !seen.insert(field_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3007",
                        format!("duplicate initializer for field '{}'", field_name),
                        Some(parts[0].span),
                    ));
                    continue;
                }
                let Some(field_def) = variant
                    .fields
                    .iter()
                    .find(|f| f.name.as_deref() == Some(field_name.as_str()))
                else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3006",
                        format!("variant '{}' has no field '{}'", variant_name, field_name),
                        Some(parts[0].span),
                    ));
                    continue;
                };
                self.member_references.push(MemberReference {
                    kind: MemberReferenceKind::Field,
                    name: field_name.clone(),
                    owner_type: format!("{}::{}", enum_name, variant_name),
                    span: parts[0].span,
                    module: self.current_module.clone(),
                });
                let field_type = substitute_type(&field_def.ty, &substitutions);
                let mut value = self.check_expr(&parts[1], env, Some(&field_type));
                unify_or_report(
                    &mut self.diagnostics,
                    &value.ty,
                    &field_type,
                    parts[1].span,
                    "enum variant field",
                );
                force_type(&mut value, &field_type);
                default_inference(&mut value);
                box_coerce(
                    &mut value,
                    env,
                    &mut self.stored_fn_params,
                    self.in_impl_method,
                    &mut self.diagnostics,
                );
                named_fields.push(field_name);
                values.push(value);
            }
            for f in &variant.fields {
                if let Some(fname) = &f.name
                    && !seen.contains(fname)
                {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3008",
                        format!("missing initializer for field '{}'", fname),
                        Some(args[1].span),
                    ));
                }
            }
            return TypedExpr {
                kind: TypedExprKind::MakeEnum {
                    enum_name,
                    type_args,
                    variant: variant_name,
                    named_fields,
                    args: values,
                },
                ty: enum_type.clone(),
                span: expression.span,
            };
        }
        let value_count = constructor_items.len() - 1;
        if value_count != variant.fields.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "variant '{}' expects {} value(s) but received {}",
                        variant_name,
                        variant.fields.len(),
                        value_count
                    ),
                    Some(args[1].span),
                )
                .expected(variant.fields.len().to_string())
                .actual(value_count.to_string()),
            );
        }
        let mut values = Vec::new();
        for (index, value_expr) in constructor_items[1..].iter().enumerate() {
            if let Some(field) = variant.fields.get(index) {
                let field_type = substitute_type(&field.ty, &substitutions);
                let mut value = self.check_expr(value_expr, env, Some(&field_type));
                unify_or_report(
                    &mut self.diagnostics,
                    &value.ty,
                    &field_type,
                    value_expr.span,
                    "enum variant field",
                );
                force_type(&mut value, &field_type);
                default_inference(&mut value);
                box_coerce(
                    &mut value,
                    env,
                    &mut self.stored_fn_params,
                    self.in_impl_method,
                    &mut self.diagnostics,
                );
                values.push(value);
            } else {
                let mut value = self.check_expr(value_expr, env, None);
                default_inference(&mut value);
                values.push(value);
            }
        }
        TypedExpr {
            kind: TypedExprKind::MakeEnum {
                enum_name,
                type_args,
                variant: variant_name,
                named_fields: Vec::new(),
                args: values,
            },
            ty: enum_type.clone(),
            span: expression.span,
        }
    }

    fn check_field(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "field", 2, args.len());
        }
        let base = self.check_expr(&args[0], env, None);
        let Some(field_name) = args[1].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "field name must be a symbol",
                Some(args[1].span),
            ));
            return TypedExpr::error(expression.span);
        };
        self.check_field_from_base(base, &field_name, args[1].span, expression.span)
    }

    fn check_field_from_base(
        &mut self,
        base: TypedExpr,
        field_name: &str,
        field_span: Span,
        full_span: Span,
    ) -> TypedExpr {
        // References and shared ownership both read through indirection at
        // field access: Rust autoderefs rc.field exactly like (&s).field,
        // so the type resolution peels both layers uniformly.
        let base_type = peel_read_indirections(&base.ty);
        let Some((struct_name, type_args)) = base_type
            .named_parts()
            .map(|(name, args)| (name.to_owned(), args.to_vec()))
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    "field access requires a struct value or reference",
                    Some(base.span),
                )
                .actual(base.ty.to_string()),
            );
            return TypedExpr::error(full_span);
        };
        let Some(struct_def) = self.structs.get(&struct_name).cloned() else {
            self.diagnostics.push(Diagnostic::error(
                "LST3006",
                format!("unknown struct '{}'", struct_name),
                Some(base.span),
            ));
            return TypedExpr::error(full_span);
        };
        let substitutions = instantiate_type_arguments(&struct_def.type_params, &type_args);
        let Some(field) = struct_def
            .fields
            .iter()
            .find(|field| field.name == field_name)
        else {
            self.diagnostics.push(Diagnostic::error(
                "LST3006",
                format!("struct '{}' has no field '{}'", struct_name, field_name),
                Some(field_span),
            ));
            return TypedExpr::error(full_span);
        };
        self.member_references.push(MemberReference {
            kind: MemberReferenceKind::Field,
            name: field_name.to_owned(),
            owner_type: struct_name,
            span: field_span,
            module: self.current_module.clone(),
        });
        TypedExpr {
            kind: TypedExprKind::Field {
                base: Box::new(base),
                field: field_name.to_owned(),
            },
            ty: substitute_type(&field.ty, &substitutions),
            span: full_span,
        }
    }

    fn check_ref(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        mutable: bool,
    ) -> TypedExpr {
        let form = if mutable { "mutref" } else { "ref" };
        if args.len() != 1 {
            return self.arity_error(expression, form, 1, args.len());
        }
        let base = self.check_expr(&args[0], env, None);
        let ty = Type::Ref {
            mutable,
            inner: Box::new(base.ty.clone()),
        };
        TypedExpr {
            kind: TypedExprKind::Ref {
                mutable,
                base: Box::new(base),
            },
            ty,
            span: expression.span,
        }
    }

    fn check_deref(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "deref", 1, args.len());
        }
        let base = self.check_expr(&args[0], env, None);
        let Type::Ref { inner, .. } = base.ty.strip_lifetimes() else {
            self.diagnostics.push(
                Diagnostic::error("LST3004", "deref requires a reference", Some(args[0].span))
                    .actual(base.ty.to_string()),
            );
            return TypedExpr::error(expression.span);
        };
        TypedExpr {
            kind: TypedExprKind::Deref(Box::new(base)),
            ty: *inner,
            span: expression.span,
        }
    }

    /// `(rc value)` — shared-ownership construction. The value moves into
    /// the allocation and becomes immutable thereafter; sharing happens by
    /// cloning the rc itself, which emission renders as an ordinary
    /// `.clone()` — on Rc that is already the refcount bump, so correct
    /// shallow semantics fall out of Rust rather than needing machinery.
    fn check_rc(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "rc", 1, args.len());
        }
        let mut base = self.check_expr(&args[0], env, None);
        default_inference(&mut base);
        box_coerce(
            &mut base,
            env,
            &mut self.stored_fn_params,
            self.in_impl_method,
            &mut self.diagnostics,
        );
        if matches!(base.ty, Type::Never | Type::Error) {
            self.diagnostics.push(Diagnostic::error(
                "LST3004",
                format!("type {} cannot be shared in rc", base.ty),
                Some(args[0].span),
            ));
        }
        let ty = Type::Rc(Box::new(base.ty.clone()));
        TypedExpr {
            kind: TypedExprKind::RcNew(Box::new(base)),
            ty,
            span: expression.span,
        }
    }

    fn check_rc_mut(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "rc-mut", 1, args.len());
        }
        let mut base = self.check_expr(&args[0], env, None);
        default_inference(&mut base);
        box_coerce(
            &mut base,
            env,
            &mut self.stored_fn_params,
            self.in_impl_method,
            &mut self.diagnostics,
        );
        if matches!(base.ty, Type::Never | Type::Error) {
            self.diagnostics.push(Diagnostic::error(
                "LST3004",
                format!("type {} cannot be shared in rc-mut", base.ty),
                Some(args[0].span),
            ));
        }
        let ty = Type::RcMut(Box::new(base.ty.clone()));
        TypedExpr {
            kind: TypedExprKind::RcMutNew(Box::new(base)),
            ty,
            span: expression.span,
        }
    }

    fn check_rc_set(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "rc-set!", 2, args.len());
        }
        let cell = self.check_expr(&args[0], env, None);
        let Some(inner_ty) = rc_mut_inner(&cell.ty) else {
            if !matches!(cell.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("rc-set! expects an (rc-mut T) cell, found {}", cell.ty),
                        Some(args[0].span),
                    )
                    .expected("(rc-mut T)")
                    .actual(cell.ty.to_string()),
                );
            }
            return TypedExpr::error(expression.span);
        };
        let mut value = self.check_expr(&args[1], env, Some(&inner_ty));
        unify_or_report(
            &mut self.diagnostics,
            &value.ty,
            &inner_ty,
            args[1].span,
            "rc-set! value",
        );
        force_type(&mut value, &inner_ty);
        default_inference(&mut value);
        box_coerce(
            &mut value,
            env,
            &mut self.stored_fn_params,
            self.in_impl_method,
            &mut self.diagnostics,
        );
        TypedExpr {
            kind: TypedExprKind::RcMutSet {
                cell: Box::new(cell),
                value: Box::new(value),
            },
            ty: Type::Unit,
            span: expression.span,
        }
    }

    /// `(arc value)` — thread-safe shared-ownership construction, mirroring
    /// `rc` exactly except the allocation is `std::sync::Arc`. Reading needs
    /// no scoped form: the contents are immutable, so deref-and-read is as
    /// transparent as it is for rc.
    fn check_arc(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "arc", 1, args.len());
        }
        let mut base = self.check_expr(&args[0], env, None);
        default_inference(&mut base);
        box_coerce(
            &mut base,
            env,
            &mut self.stored_fn_params,
            self.in_impl_method,
            &mut self.diagnostics,
        );
        if matches!(base.ty, Type::Never | Type::Error) {
            self.diagnostics.push(Diagnostic::error(
                "LST3004",
                format!("type {} cannot be shared in arc", base.ty),
                Some(args[0].span),
            ));
        }
        let ty = Type::Arc(Box::new(base.ty.clone()));
        TypedExpr {
            kind: TypedExprKind::ArcNew(Box::new(base)),
            ty,
            span: expression.span,
        }
    }

    fn check_arc_mut(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "arc-mut", 1, args.len());
        }
        let mut base = self.check_expr(&args[0], env, None);
        default_inference(&mut base);
        box_coerce(
            &mut base,
            env,
            &mut self.stored_fn_params,
            self.in_impl_method,
            &mut self.diagnostics,
        );
        if matches!(base.ty, Type::Never | Type::Error) {
            self.diagnostics.push(Diagnostic::error(
                "LST3004",
                format!("type {} cannot be shared in arc-mut", base.ty),
                Some(args[0].span),
            ));
        }
        let ty = Type::ArcMut(Box::new(base.ty.clone()));
        TypedExpr {
            kind: TypedExprKind::ArcMutNew(Box::new(base)),
            ty,
            span: expression.span,
        }
    }

    /// `(arc-set! cell value)` — whole-value replacement evaluating the
    /// value before locking, so the self-referential shape
    /// `(arc-set! c (with-lock c ...))` cannot deadlock: the read fully
    /// releases before the write begins.
    fn check_arc_set(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "arc-set!", 2, args.len());
        }
        let cell = self.check_expr(&args[0], env, None);
        let Some(inner_ty) = arc_mut_inner(&cell.ty) else {
            if !matches!(cell.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("arc-set! expects an (arc-mut T) cell, found {}", cell.ty),
                        Some(args[0].span),
                    )
                    .expected("(arc-mut T)")
                    .actual(cell.ty.to_string()),
                );
            }
            return TypedExpr::error(expression.span);
        };
        let mut value = self.check_expr(&args[1], env, Some(&inner_ty));
        unify_or_report(
            &mut self.diagnostics,
            &value.ty,
            &inner_ty,
            args[1].span,
            "arc-set! value",
        );
        force_type(&mut value, &inner_ty);
        default_inference(&mut value);
        box_coerce(
            &mut value,
            env,
            &mut self.stored_fn_params,
            self.in_impl_method,
            &mut self.diagnostics,
        );
        TypedExpr {
            kind: TypedExprKind::ArcMutSet {
                cell: Box::new(cell),
                value: Box::new(value),
            },
            ty: Type::Unit,
            span: expression.span,
        }
    }

    /// `(with-lock cell callback)` — scoped exclusive access. Rust mutexes
    /// have no read/write split: every access is exclusive, so there is no
    /// shared counterpart form. Poisoning propagates as a panic in the
    /// accessing thread — proceeding past a panic mid-mutation would read
    /// potentially inconsistent state silently.
    fn check_arc_with(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "with-lock", 2, args.len());
        }
        let cell = self.check_expr(&args[0], env, None);
        let Some(inner_ty) = arc_mut_inner(&cell.ty) else {
            if !matches!(cell.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("with-lock expects an (arc-mut T) cell, found {}", cell.ty),
                        Some(args[0].span),
                    )
                    .expected("(arc-mut T)")
                    .actual(cell.ty.to_string()),
                );
            }
            return TypedExpr::error(expression.span);
        };
        let callback = self.check_expr(&args[1], env, None);
        let Some((params, ret)) = callable_type(&callback.ty) else {
            if !matches!(callback.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3041",
                        format!(
                            "with-lock expects a function as its second operand, found {}",
                            callback.ty
                        ),
                        Some(args[1].span),
                    )
                    .help("pass a closure like (fn ((x (mutref T))) ...)"),
                );
            }
            return TypedExpr::error(expression.span);
        };
        if params.len() != 1 {
            self.combinator_arity_error(expression, "with-lock", &params);
            return TypedExpr::error(expression.span);
        }
        let expected_param = Type::Ref {
            mutable: true,
            inner: Box::new(inner_ty),
        };
        unify_or_report(
            &mut self.diagnostics,
            &params[0],
            &expected_param,
            args[1].span,
            "with-lock callback parameter",
        );
        TypedExpr {
            kind: TypedExprKind::ArcMutWith {
                cell: Box::new(cell),
                callback: Box::new(callback),
            },
            ty: *ret,
            span: expression.span,
        }
    }

    /// `(thread-spawn closure)` — spawn a thread running a zero-parameter closure.
    /// Send and 'static correctness stay with rustc: its errors name the
    /// exact capture that cannot cross the thread boundary, which is the
    /// honest guide toward arc/arc-mut.
    fn check_spawn(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "thread-spawn", 1, args.len());
        }
        let mut closure = self.check_expr(&args[0], env, None);
        // Unpinned literals inside thread bodies default exactly like they
        // do inside rc/vector constructors: inference is local, so a bare
        // (fn move () 1) is an i64 thread — pinning to narrower integer
        // types is what the closure return annotation (-> u8) is for.
        default_inference(&mut closure);
        let Some((params, ret)) = callable_type(&closure.ty) else {
            if !matches!(closure.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3041",
                        format!(
                            "thread-spawn expects a zero-parameter function, found {}",
                            closure.ty
                        ),
                        Some(args[0].span),
                    )
                    .help("pass a closure like (fn move () ...) — move capture is what makes the closure 'static"),
                );
            }
            return TypedExpr::error(expression.span);
        };
        if !params.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "thread-spawn expects a zero-parameter function, found {} parameter(s)",
                        params.len()
                    ),
                    Some(args[0].span),
                )
                .expected("(fn () T)"),
            );
            return TypedExpr::error(expression.span);
        }
        let ty = Type::Thread(Box::new(default_type_inference(&ret)));
        TypedExpr {
            kind: TypedExprKind::ThreadSpawn(Box::new(closure)),
            ty,
            span: expression.span,
        }
    }

    /// `(thread-join handle)` — block for the thread's result, consuming the
    /// handle: a thread's result can be claimed exactly once, which unique
    /// ownership expresses directly. The Err payload extracts the panic
    /// message when the thread panicked — process-visible debugging
    /// information, not a programmatic branching channel.
    fn check_join(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "thread-join", 1, args.len());
        }
        let handle = self.check_expr(&args[0], env, None);
        let result_ty = match &handle.ty {
            Type::Thread(inner) => (**inner).clone(),
            Type::Error => Type::Error,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("thread-join expects a (thread T) handle, found {}", other),
                        Some(args[0].span),
                    )
                    .help("thread-join consumes the handle — pass it by value, not behind a reference"),
                );
                Type::Error
            }
        };
        TypedExpr {
            kind: TypedExprKind::ThreadJoin(Box::new(handle)),
            ty: result_type(result_ty, Type::String),
            span: expression.span,
        }
    }

    fn check_thread_finished(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "thread-finished?", 1, args.len());
        }
        let handle = self.check_expr(&args[0], env, None);
        let ok = matches!(peel_references(&handle.ty), Type::Thread(_) | Type::Error);
        if !ok {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    format!(
                        "thread-finished? expects a (ref (thread T)) or (thread T), found {}",
                        handle.ty
                    ),
                    Some(args[0].span),
                )
                .help("pass (ref handle) so the handle is not consumed"),
            );
            return TypedExpr::error(expression.span);
        }
        TypedExpr {
            kind: TypedExprKind::ThreadFinished(Box::new(handle)),
            ty: Type::Bool,
            span: expression.span,
        }
    }

    /// `(read-line! rdr)` / `(read-rest! rdr)` / `(write-string! wtr s)` /
    /// `(write-line! wtr s)` / `(flush! wtr)` — streaming mutations in the
    /// `push!` place discipline: the handle is an operand place because
    /// advancing the stream position or filling the buffer is mutation.
    fn check_stream_op(
        &mut self,
        expression: &Expr,
        form: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        use crate::typed::StreamOp;
        let op = match form {
            "read-line!" => StreamOp::ReadLine,
            "read-rest!" => StreamOp::ReadRest,
            "write-string!" => StreamOp::WriteString,
            "write-line!" => StreamOp::WriteLine,
            "flush!" => StreamOp::Flush,
            _ => unreachable!("dispatch guarantees a stream form"),
        };
        let takes_string = matches!(op, StreamOp::WriteString | StreamOp::WriteLine);
        let arity = if takes_string { 2 } else { 1 };
        if args.len() != arity {
            return self.arity_error(expression, form, arity, args.len());
        }
        let Some(handle) = self.check_place(&args[0], env) else {
            return TypedExpr::error(expression.span);
        };
        let wants_reader = matches!(op, StreamOp::ReadLine | StreamOp::ReadRest);
        let expected_handle = if wants_reader { "reader" } else { "writer" };
        let handle_matches = |ty: &Type| {
            let base = match ty {
                Type::Ref { inner, .. } => inner.as_ref(),
                other => other,
            };
            if wants_reader {
                matches!(base, Type::Reader)
            } else {
                matches!(base, Type::Writer)
            }
        };
        if !matches!(handle.ty, Type::Error) && !handle_matches(&handle.ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    format!("{} requires a {} place", form, expected_handle),
                    Some(args[0].span),
                )
                .actual(handle.ty.to_string()),
            );
            return TypedExpr::error(expression.span);
        }
        let mutable_access = match &handle.ty {
            Type::Ref { mutable: true, .. } => true,
            Type::Ref { mutable: false, .. } => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3005",
                        format!(
                            "cannot mutate a stream through a shared reference in {}",
                            form
                        ),
                        Some(args[0].span),
                    )
                    .help("use mutref at the original call site when mutation is intentional"),
                );
                false
            }
            _ => self.validate_mutable_place(&handle, env),
        };
        if !mutable_access {
            return TypedExpr::error(expression.span);
        }
        let operand = if takes_string {
            let operand = self.check_expr(&args[1], env, None);
            let base = match &operand.ty {
                Type::Ref { inner, .. } => inner.as_ref(),
                other => other,
            };
            if !matches!(operand.ty, Type::Error) && !matches!(base, Type::Str | Type::String) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("{} requires a string operand", form),
                        Some(args[1].span),
                    )
                    .actual(operand.ty.to_string()),
                );
            }
            Some(Box::new(operand))
        } else {
            None
        };
        let ty = match op {
            StreamOp::ReadLine => result_type(
                Type::Generic {
                    name: "Maybe".to_owned(),
                    args: vec![Type::String],
                },
                Type::String,
            ),
            StreamOp::ReadRest => result_type(Type::String, Type::String),
            StreamOp::WriteString | StreamOp::WriteLine | StreamOp::Flush => {
                result_type(Type::Unit, Type::String)
            }
        };
        TypedExpr {
            kind: TypedExprKind::Stream {
                op,
                handle: Box::new(handle),
                operand,
            },
            ty,
            span: expression.span,
        }
    }

    fn check_rc_with(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        mutable: bool,
    ) -> TypedExpr {
        let name = if mutable { "with-mut" } else { "with-ref" };
        if args.len() != 2 {
            return self.arity_error(expression, name, 2, args.len());
        }
        let cell = self.check_expr(&args[0], env, None);
        let Some(inner_ty) = rc_mut_inner(&cell.ty) else {
            if !matches!(cell.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("{} expects an (rc-mut T) cell, found {}", name, cell.ty),
                        Some(args[0].span),
                    )
                    .expected("(rc-mut T)")
                    .actual(cell.ty.to_string()),
                );
            }
            return TypedExpr::error(expression.span);
        };
        let callback = self.check_expr(&args[1], env, None);
        let Some((params, ret)) = callable_type(&callback.ty) else {
            if !matches!(callback.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3041",
                        format!(
                            "{} expects a function as its second operand, found {}",
                            name, callback.ty
                        ),
                        Some(args[1].span),
                    )
                    .help(if mutable {
                        "pass a closure like (fn ((x (mutref T))) ...)"
                    } else {
                        "pass a closure like (fn ((x (ref T))) ...)"
                    }),
                );
            }
            return TypedExpr::error(expression.span);
        };
        if params.len() != 1 {
            self.combinator_arity_error(expression, name, &params);
            return TypedExpr::error(expression.span);
        }
        let expected_param = Type::Ref {
            mutable,
            inner: Box::new(inner_ty),
        };
        unify_or_report(
            &mut self.diagnostics,
            &params[0],
            &expected_param,
            args[1].span,
            if mutable {
                "with-mut callback parameter"
            } else {
                "with-ref callback parameter"
            },
        );
        TypedExpr {
            kind: TypedExprKind::RcMutWith {
                cell: Box::new(cell),
                callback: Box::new(callback),
                mutable,
            },
            ty: *ret,
            span: expression.span,
        }
    }

    fn check_clone(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "clone", 1, args.len());
        }
        let base = self.check_expr(&args[0], env, None);
        let ty = match &base.ty {
            Type::Ref { inner, .. } => (**inner).clone(),
            other => other.clone(),
        };
        if matches!(ty, Type::Never | Type::Error) {
            self.diagnostics.push(Diagnostic::error(
                "LST3004",
                format!("type {} cannot be cloned", ty),
                Some(args[0].span),
            ));
        } else if contains_type_param(&ty) && !self.capability_satisfied(&ty, "Clone") {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3034",
                    format!("clone requires a Clone bound on the type parameter in {}", ty),
                    Some(args[0].span),
                )
                .actual(ty.to_string())
                .help("declare the bound on the function: (defn name ((T Clone)) ...) — Copy implies Clone"),
            );
        }
        TypedExpr {
            kind: TypedExprKind::Clone(Box::new(base)),
            ty,
            span: expression.span,
        }
    }

    fn check_cast(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "as", 2, args.len());
        }
        let target = match self.parse_scoped_type(&args[1]) {
            Ok(ty) => ty,
            Err(diagnostic) => {
                self.diagnostics.push(diagnostic);
                Type::Error
            }
        };
        let mut base = self.check_expr(&args[0], env, Some(&target));
        if !base.ty.is_numeric() || !target.is_numeric() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3021",
                    "as currently supports only numeric-to-numeric casts",
                    Some(expression.span),
                )
                .expected("numeric source and target")
                .actual(format!("{} as {}", base.ty, target)),
            );
        }
        force_type(&mut base, &target);
        TypedExpr {
            kind: TypedExprKind::Cast {
                base: Box::new(base),
                target: target.clone(),
            },
            ty: target,
            span: expression.span,
        }
    }

    fn check_format(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "fmt requires a string literal template",
                    Some(expression.span),
                )
                .expected("(fmt \"template {}\" value ...)"),
            );
            return TypedExpr::error(expression.span);
        }
        let ExprKind::String(template) = &args[0].kind else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3022",
                    "fmt template must be a string literal",
                    Some(args[0].span),
                )
                .help(
                    "Rust format macros require a literal; construct dynamic text in another way",
                ),
            );
            return TypedExpr::error(expression.span);
        };
        let mut typed_args = Vec::new();
        for argument in &args[1..] {
            let mut typed = self.check_expr(argument, env, None);
            default_inference(&mut typed);
            typed_args.push(typed);
        }
        if let Err(message) = validate_format_template(template, typed_args.len()) {
            self.diagnostics
                .push(Diagnostic::error("LST3023", message, Some(args[0].span)));
        }
        TypedExpr {
            kind: TypedExprKind::Format {
                template: template.clone(),
                args: typed_args,
            },
            ty: Type::String,
            span: expression.span,
        }
    }

    /// Check a standard-library builtin form. All string operations accept
    /// str, string, or a reference of either — emission is method-call
    /// style, which auto-borrows in Rust, so receivers are never consumed.
    /// Text-constructing results are owned; the v0 stdlib does not expose
    /// substring-style borrowing results.
    fn check_builtin(
        &mut self,
        expression: &Expr,
        form: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        use crate::typed::BuiltinOp::*;
        let (op, arity): (crate::typed::BuiltinOp, usize) = match form {
            "lines" => (Lines, 1),
            "split" => (Split, 2),
            "split-whitespace" => (SplitWhitespace, 1),
            "join" => (Join, 2),
            "trim" => (Trim, 1),
            "replace" => (Replace, 3),
            "contains" => (Contains, 2),
            "starts-with" => (StartsWith, 2),
            "ends-with" => (EndsWith, 2),
            "uppercase" => (Uppercase, 1),
            "slice" => (Slice, 2), // variadic: hi optional — validated below
            "char-len" => (CharLen, 1),
            "index-of" => (IndexOf, 2),
            "lowercase" => (Lowercase, 1),
            "read-file" => (ReadFile, 1),
            "read-dir" => (ReadDir, 1),
            "run-program" => (RunProgram, 2),
            "zip" => (Zip, 2),
            "enumerate" => (Enumerate, 1),
            "write-file" => (WriteFile, 2),
            "file-exists?" => (FileExists, 1),
            "parse-int" => (ParseInt, 1),
            "chars" => (Chars, 1),
            "digit?" => (Digit, 1),
            "alphabetic?" => (Alphabetic, 1),
            "whitespace?" => (Whitespace, 1),
            "int-parses?" => (IntParses, 1),
            "args" => (Args, 0),
            "exit" => (Exit, 1),
            "env-var" => (EnvVar, 1),
            "unix-time-ms" => (UnixTimeMs, 0),
            "mono-time-ms" => (MonoTimeMs, 0),
            "sleep-ms" => (SleepMs, 1),
            "path-join" => (PathJoin, 2),
            "path-parent" => (PathParent, 1),
            "path-file-name" => (PathFileName, 1),
            "path-stem" => (PathStem, 1),
            "path-extension" => (PathExtension, 1),
            "is-dir?" => (IsDir, 1),
            "is-file?" => (IsFile, 1),
            "create-dir-all" => (CreateDirAll, 1),
            "remove-file" => (RemoveFile, 1),
            "open-reader" => (OpenReader, 1),
            "open-writer" => (OpenWriter, 1),
            "open-appender" => (OpenAppender, 1),
            "stdin-reader" => (StdinReader, 0),
            _ => unreachable!("dispatch guarantees a builtin form"),
        };
        // slice and run-program accept an optional 3rd argument:
        // (slice s lo [hi]) and (run-program program args [stdin])
        let arity_valid = if matches!(
            op,
            crate::typed::BuiltinOp::Slice | crate::typed::BuiltinOp::RunProgram
        ) {
            args.len() == 2 || args.len() == 3
        } else {
            args.len() == arity
        };
        if !arity_valid {
            return self.arity_error(expression, form, arity, args.len());
        }
        let stringish = |ty: &Type| {
            let base = peel_references(ty);
            matches!(base, Type::Str | Type::String)
        };
        let mut checked: Vec<TypedExpr> = Vec::new();
        for arg in args {
            checked.push(self.check_expr(arg, env, None));
        }
        for value in &mut checked {
            default_inference(value);
        }
        // Every operand except join's vector and exit's code is string-ish;
        // the classification predicates take chars instead.
        let string_positions: &[usize] = match op {
            Join => &[1],
            Exit | Digit | Alphabetic | Whitespace | SleepMs => &[],
            // slice's trailing operands are integer indices, not text
            crate::typed::BuiltinOp::Slice => &[0],
            crate::typed::BuiltinOp::RunProgram => &[0],
            crate::typed::BuiltinOp::Zip
            | crate::typed::BuiltinOp::Enumerate
            | crate::typed::BuiltinOp::IndexOf => &[],
            _ => &(0..arity).collect::<Vec<_>>(),
        };
        for &position in string_positions {
            if !stringish(&checked[position].ty) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("{} requires string operands", form),
                        Some(args[position].span),
                    )
                    .actual(checked[position].ty.to_string()),
                );
            }
        }
        if matches!(op, crate::typed::BuiltinOp::IndexOf) {
            let haystack_base = match &checked[0].ty {
                Type::Ref { inner, .. } => inner.as_ref(),
                other => other,
            };
            if let Type::Vec(elem) = haystack_base {
                let elem = (**elem).clone();
                let needle_base = match &checked[1].ty {
                    Type::Ref { inner, .. } => inner.as_ref().clone(),
                    other => other.clone(),
                };
                unify_or_report(
                    &mut self.diagnostics,
                    &needle_base,
                    &elem,
                    args[1].span,
                    "index-of needle",
                );
            } else {
                for position in 0..2 {
                    if !stringish(&checked[position].ty) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                format!("{} requires string operands", form),
                                Some(args[position].span),
                            )
                            .actual(checked[position].ty.to_string()),
                        );
                    }
                }
            }
        }
        if matches!(op, Digit | Alphabetic | Whitespace) {
            let operand = match &checked[0].ty {
                Type::Ref { inner, .. } => inner.as_ref().clone(),
                other => other.clone(),
            };
            if operand != Type::Char {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("{} requires a char operand", form),
                        Some(args[0].span),
                    )
                    .actual(checked[0].ty.to_string()),
                );
            }
        }
        // run-program's argument vector: owned strings, since the process
        // boundary is an execution handoff rather than a borrow
        if matches!(op, crate::typed::BuiltinOp::RunProgram) {
            if args.len() == 3 && !stringish(&checked[2].ty) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "run-program stdin requires a string operand",
                        Some(args[2].span),
                    )
                    .actual(checked[2].ty.to_string()),
                );
            }
            let args_ty = &checked[1].ty;
            let base = match args_ty {
                Type::Ref { inner, .. } => inner.as_ref(),
                other => other,
            };
            let is_string_vec = matches!(base, Type::Vec(inner) if matches!(**inner, Type::String));
            if !is_string_vec && !matches!(base, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "run-program expects a (vec string) of arguments",
                        Some(args[1].span),
                    )
                    .actual(args_ty.to_string()),
                );
            }
        }
        // zip/enumerate consume their operands: elements move out into the
        // result pairs without cloning, which is the entire reason they
        // exist. References are rejected — borrowing iteration is what
        // for-over-reference already does.
        if matches!(
            op,
            crate::typed::BuiltinOp::Zip | crate::typed::BuiltinOp::Enumerate
        ) {
            let operand_count = if matches!(op, crate::typed::BuiltinOp::Zip) {
                2
            } else {
                1
            };
            for position in 0..operand_count {
                let operand_ty = checked[position].ty.clone();
                let is_owned_vec = matches!(&operand_ty, Type::Vec(_));
                if !is_owned_vec && !matches!(operand_ty, Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("{} consumes owned vectors", form),
                            Some(args[position].span),
                        )
                        .actual(operand_ty.to_string())
                        .help("clone the vector explicitly if you need it afterwards — the cost stays visible"),
                    );
                }
            }
        }
        // slice indices follow the vector-indexing rule exactly: any
        // concrete integer type coerces mechanically to usize at emission,
        // literals infer usize from context. Indices count characters, a
        // semantic the type cannot express — it lives in the docs.
        if matches!(op, crate::typed::BuiltinOp::Slice) {
            for position in 1..args.len() {
                let mut index = self.check_expr(&args[position], env, Some(&Type::Usize));
                default_inference(&mut index);
                let integer_index = matches!(
                    index.ty,
                    Type::I8
                        | Type::I16
                        | Type::I32
                        | Type::I64
                        | Type::I128
                        | Type::Isize
                        | Type::U8
                        | Type::U16
                        | Type::U32
                        | Type::U64
                        | Type::U128
                        | Type::Usize
                );
                if integer_index {
                    index = TypedExpr {
                        kind: TypedExprKind::IndexCoerce {
                            expr: Box::new(index),
                        },
                        ty: Type::Usize,
                        span: args[position].span,
                    };
                } else {
                    unify_or_report(
                        &mut self.diagnostics,
                        &index.ty,
                        &Type::Usize,
                        args[position].span,
                        "slice index",
                    );
                }
                checked[position] = index;
            }
        }
        // sleep-ms takes any integer type, widening to u64 at emission
        // with negative values clamped to zero — remaining-time arithmetic
        // is the dominant input shape, so overdue means no-op rather than
        // panic.
        if matches!(op, SleepMs) {
            let operand = &checked[0];
            let integer = operand.ty.is_integer() || matches!(operand.ty, Type::InferInt);
            if !integer && !matches!(operand.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "sleep-ms requires an integer operand",
                        Some(args[0].span),
                    )
                    .actual(operand.ty.to_string()),
                );
            }
        }
        let ty = match op {
            Lines | Split | SplitWhitespace => Type::Vec(Box::new(Type::String)),
            Chars => Type::Vec(Box::new(Type::Char)),
            Join | Trim | Replace | Uppercase | Lowercase => Type::String,
            // slice is the first borrowing builtin result: str, with rustc
            // enforcing the lifetime on the generated code — no erased
            // lifetime needs to appear anywhere in the frontend.
            crate::typed::BuiltinOp::Slice => Type::Str,
            crate::typed::BuiltinOp::CharLen => Type::Usize,
            crate::typed::BuiltinOp::IndexOf => Type::Generic {
                name: "Maybe".to_owned(),
                args: vec![Type::Usize],
            },
            // Fallible operations return the shared prelude Result rather
            // than panicking; scripts recover the old ergonomics through
            // unwrap/expect, real programs handle or propagate with try.
            ReadFile => result_type(Type::String, Type::String),
            ReadDir => result_type(Type::Vec(Box::new(Type::String)), Type::String),
            crate::typed::BuiltinOp::Zip => {
                let element_types: Vec<Type> = checked
                    .iter()
                    .take(2)
                    .map(|operand| match &operand.ty {
                        Type::Vec(inner) => (**inner).clone(),
                        _ => Type::Error,
                    })
                    .collect();
                Type::Vec(Box::new(Type::Generic {
                    name: "Pair".to_owned(),
                    args: element_types,
                }))
            }
            crate::typed::BuiltinOp::Enumerate => {
                let element = match &checked[0].ty {
                    Type::Vec(inner) => (**inner).clone(),
                    _ => Type::Error,
                };
                Type::Vec(Box::new(Type::Generic {
                    name: "Pair".to_owned(),
                    args: vec![Type::Usize, element],
                }))
            }
            crate::typed::BuiltinOp::RunProgram => {
                result_type(Type::Struct("ProcessOutput".to_owned()), Type::String)
            }
            OpenReader => result_type(Type::Reader, Type::String),
            OpenWriter | OpenAppender => result_type(Type::Writer, Type::String),
            StdinReader => Type::Reader,
            Contains | StartsWith | EndsWith | FileExists | IntParses | Digit | Alphabetic
            | Whitespace => Type::Bool,
            ParseInt => result_type(Type::I64, Type::String),
            WriteFile => result_type(Type::Unit, Type::String),
            Exit => Type::Unit,
            Args => Type::Vec(Box::new(Type::String)),
            EnvVar | PathParent | PathFileName | PathStem | PathExtension => Type::Generic {
                name: "Maybe".to_owned(),
                args: vec![Type::String],
            },
            UnixTimeMs | MonoTimeMs => Type::I64,
            SleepMs => Type::Unit,
            PathJoin => Type::String,
            IsDir | IsFile => Type::Bool,
            CreateDirAll | RemoveFile => result_type(Type::Unit, Type::String),
        };
        if op == Join {
            let parts = &checked[0];
            let valid = match &parts.ty {
                Type::Vec(element) => {
                    matches!(element.as_ref(), Type::Str | Type::String)
                }
                Type::Ref { inner, .. } => match inner.as_ref() {
                    Type::Vec(element) => {
                        matches!(element.as_ref(), Type::Str | Type::String)
                    }
                    _ => false,
                },
                _ => false,
            };
            if !valid {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "join requires a vector of strings",
                        Some(args[0].span),
                    )
                    .actual(parts.ty.to_string()),
                );
            }
        }
        if op == Exit
            && !matches!(
                checked[0].ty,
                Type::I64
                    | Type::I32
                    | Type::I8
                    | Type::I16
                    | Type::I128
                    | Type::Isize
                    | Type::U8
                    | Type::U16
                    | Type::U32
                    | Type::U64
                    | Type::U128
                    | Type::Usize
            )
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    "exit requires an integer status code",
                    Some(args[0].span),
                )
                .actual(checked[0].ty.to_string()),
            );
        }
        TypedExpr {
            kind: TypedExprKind::Builtin { op, args: checked },
            ty,
            span: expression.span,
        }
    }

    fn check_print(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        newline: bool,
        stderr: bool,
    ) -> TypedExpr {
        let form = match (newline, stderr) {
            (true, true) => "eprintln",
            (false, true) => "eprint",
            (true, false) => "println",
            (false, false) => "print",
        };
        if args.len() != 1 {
            return self.arity_error(expression, form, 1, args.len());
        }
        let mut value = self.check_expr(&args[0], env, None);
        default_inference(&mut value);
        // Params print through the {:?} fallback (is_display is false for
        // type parameters), so printing requires a Debug bound.
        if contains_type_param(&value.ty) && !self.capability_satisfied(&value.ty, "Debug") {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3034",
                    format!(
                        "{} requires a Debug bound on the type parameter in {}",
                        form, value.ty
                    ),
                    Some(args[0].span),
                )
                .actual(value.ty.to_string())
                .help("declare the bound on the function: (defn name ((T Debug)) ...)"),
            );
        }
        TypedExpr {
            kind: TypedExprKind::Print {
                newline,
                stderr,
                expr: Box::new(value),
            },
            ty: Type::Unit,
            span: expression.span,
        }
    }

    fn check_assert(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "assert", 1, args.len());
        }
        let mut condition = self.check_expr(&args[0], env, Some(&Type::Bool));
        self.require_bool(&mut condition);
        TypedExpr {
            kind: TypedExprKind::Assert(Box::new(condition)),
            ty: Type::Unit,
            span: expression.span,
        }
    }

    fn check_panic(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "panic", 1, args.len());
        }
        let mut value = self.check_expr(&args[0], env, None);
        default_inference(&mut value);
        // panic prints through {:?} for parametric types, same as println.
        if contains_type_param(&value.ty) && !self.capability_satisfied(&value.ty, "Debug") {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3034",
                    format!(
                        "panic requires a Debug bound on the type parameter in {}",
                        value.ty
                    ),
                    Some(args[0].span),
                )
                .actual(value.ty.to_string())
                .help("declare the bound on the function: (defn name ((T Debug)) ...)"),
            );
        }
        TypedExpr {
            kind: TypedExprKind::Panic(Box::new(value)),
            ty: Type::Never,
            span: expression.span,
        }
    }

    fn check_sqrt(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "sqrt", 1, args.len());
        }
        let expected_float = expected.filter(|ty| ty.is_float()).cloned();
        let input_expected = expected_float.as_ref().or(Some(&Type::F64));
        let mut value = self.check_expr(&args[0], env, input_expected);
        if !value.ty.is_float() {
            if matches!(value.ty, Type::InferFloat) {
                force_type(&mut value, &expected_float.unwrap_or(Type::F64));
            } else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "sqrt requires a floating-point number",
                        Some(args[0].span),
                    )
                    .actual(value.ty.to_string()),
                );
            }
        }
        let ty = value.ty.clone();
        TypedExpr {
            kind: TypedExprKind::Sqrt(Box::new(value)),
            ty,
            span: expression.span,
        }
    }

    fn check_math(
        &mut self,
        expression: &Expr,
        head: &str,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        use crate::typed::MathOp::*;
        let (op, arity) = match head {
            "sin" => (Sin, 1),
            "cos" => (Cos, 1),
            "tan" => (Tan, 1),
            "asin" => (Asin, 1),
            "acos" => (Acos, 1),
            "atan" => (Atan, 1),
            "exp" => (Exp, 1),
            "log" => (Log, 1),
            "floor" => (Floor, 1),
            "ceil" => (Ceil, 1),
            "round" => (Round, 1),
            "abs" => (Abs, 1),
            "to-radians" => (ToRadians, 1),
            "to-degrees" => (ToDegrees, 1),
            "atan2" => (Atan2, 2),
            "pow" => (Pow, 2),
            "min" => (Min, 2),
            "max" => (Max, 2),
            "clamp" => (Clamp, 3),
            "lerp" => (Lerp, 3),
            "pi" => (Pi, 0),
            "tau" => (Tau, 0),
            "inf" => (Inf, 0),
            "neg-inf" => (NegInf, 0),
            "is-nan?" => (IsNan, 1),
            "is-finite?" => (IsFinite, 1),
            "is-infinite?" => (IsInfinite, 1),
            "bit-and" => (BitAnd, 2),
            "bit-or" => (BitOr, 2),
            "bit-xor" => (BitXor, 2),
            "bit-not" => (BitNot, 1),
            "shl" => (Shl, 2),
            "shr" => (Shr, 2),
            "popcount" => (Popcount, 1),
            "leading-zeros" => (LeadingZeros, 1),
            "trailing-zeros" => (TrailingZeros, 1),
            "div-euclid" => (DivEuclid, 2),
            "rem-euclid" => (RemEuclid, 2),
            "wrapping-add" => (WrappingAdd, 2),
            "wrapping-sub" => (WrappingSub, 2),
            "wrapping-mul" => (WrappingMul, 2),
            "saturating-add" => (SaturatingAdd, 2),
            "saturating-sub" => (SaturatingSub, 2),
            "saturating-mul" => (SaturatingMul, 2),
            "checked-add" => (CheckedAdd, 2),
            "checked-sub" => (CheckedSub, 2),
            "checked-mul" => (CheckedMul, 2),
            _ => unreachable!(),
        };
        if args.len() != arity {
            return self.arity_error(expression, head, arity, args.len());
        }
        if matches!(op, Pi | Tau | Inf | NegInf) {
            let ty = expected
                .filter(|t| t.is_float())
                .cloned()
                .unwrap_or(Type::F64);
            return TypedExpr {
                kind: TypedExprKind::Math {
                    op,
                    args: Vec::new(),
                },
                ty,
                span: expression.span,
            };
        }
        if matches!(op, IsNan | IsFinite | IsInfinite) {
            let mut val = self.check_expr(&args[0], env, Some(&Type::F64));
            if matches!(val.ty, Type::InferFloat) {
                force_type(&mut val, &Type::F64);
            }
            if !val.ty.is_float() && !matches!(val.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("{} requires a floating-point (f32 or f64) operand", head),
                        Some(args[0].span),
                    )
                    .actual(val.ty.to_string()),
                );
            }
            return TypedExpr {
                kind: TypedExprKind::Math {
                    op,
                    args: vec![val],
                },
                ty: Type::Bool,
                span: expression.span,
            };
        }
        if matches!(op, Shl | Shr) {
            let hint = expected.filter(|t| t.is_integer());
            let mut lhs = self.check_expr(&args[0], env, hint);
            if matches!(lhs.ty, Type::InferInt) {
                force_type(&mut lhs, hint.unwrap_or(&Type::I64));
            }
            if !lhs.ty.is_integer() && !matches!(lhs.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("{} requires an integer operand", head),
                        Some(args[0].span),
                    )
                    .actual(lhs.ty.to_string()),
                );
            }
            let mut rhs = self.check_expr(&args[1], env, Some(&Type::U32));
            if matches!(rhs.ty, Type::InferInt) {
                force_type(&mut rhs, &Type::U32);
            }
            if !rhs.ty.is_integer() && !matches!(rhs.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("{} shift count must be an integer", head),
                        Some(args[1].span),
                    )
                    .actual(rhs.ty.to_string()),
                );
            }
            let ty = lhs.ty.clone();
            return TypedExpr {
                kind: TypedExprKind::Math {
                    op,
                    args: vec![lhs, rhs],
                },
                ty,
                span: expression.span,
            };
        }
        if matches!(op, Popcount | LeadingZeros | TrailingZeros) {
            let mut val = self.check_expr(&args[0], env, None);
            if matches!(val.ty, Type::InferInt) {
                force_type(&mut val, &Type::I64);
            }
            if !val.ty.is_integer() && !matches!(val.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("{} requires an integer operand", head),
                        Some(args[0].span),
                    )
                    .actual(val.ty.to_string()),
                );
            }
            return TypedExpr {
                kind: TypedExprKind::Math {
                    op,
                    args: vec![val],
                },
                ty: Type::U32,
                span: expression.span,
            };
        }
        let int_only = matches!(
            op,
            BitAnd
                | BitOr
                | BitXor
                | BitNot
                | DivEuclid
                | RemEuclid
                | WrappingAdd
                | WrappingSub
                | WrappingMul
                | SaturatingAdd
                | SaturatingSub
                | SaturatingMul
                | CheckedAdd
                | CheckedSub
                | CheckedMul
        );
        let wraps_maybe = matches!(op, CheckedAdd | CheckedSub | CheckedMul);
        if int_only {
            let unwrapped_expected = if wraps_maybe {
                match expected {
                    Some(Type::Generic { name, args })
                        if name == "Maybe" && args.len() == 1 && args[0].is_integer() =>
                    {
                        Some(&args[0])
                    }
                    _ => None,
                }
            } else {
                expected.filter(|t| t.is_integer())
            };
            let mut checked = Vec::with_capacity(args.len());
            let mut common_ty = unwrapped_expected.cloned();
            for (i, arg) in args.iter().enumerate() {
                let mut val = self.check_expr(arg, env, common_ty.as_ref());
                if matches!(val.ty, Type::InferInt) {
                    force_type(&mut val, common_ty.as_ref().unwrap_or(&Type::I64));
                }
                if !val.ty.is_integer() && !matches!(val.ty, Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("{} requires an integer operand", head),
                            Some(arg.span),
                        )
                        .actual(val.ty.to_string()),
                    );
                }
                if i == 0 && !matches!(val.ty, Type::Error) {
                    common_ty = Some(val.ty.clone());
                } else if let Some(ref target_ty) = common_ty
                    && !matches!(val.ty, Type::Error)
                    && val.ty != *target_ty
                {
                    unify_or_report(&mut self.diagnostics, &val.ty, target_ty, arg.span, head);
                }
                checked.push(val);
            }
            let base_ty = common_ty.unwrap_or(Type::Error);
            let ty = if wraps_maybe && !matches!(base_ty, Type::Error) {
                Type::Generic {
                    name: "Maybe".to_owned(),
                    args: vec![base_ty],
                }
            } else {
                base_ty
            };
            return TypedExpr {
                kind: TypedExprKind::Math { op, args: checked },
                ty,
                span: expression.span,
            };
        }
        let allows_int = matches!(op, Min | Max | Clamp);
        let allows_signed_int = matches!(op, Abs);
        let expected_num = expected
            .filter(|t| {
                t.is_float()
                    || (allows_int && t.is_integer())
                    || (allows_signed_int && t.is_integer())
            })
            .cloned();
        let mut checked = Vec::with_capacity(args.len());
        let mut common_ty = expected_num.clone();
        for (i, arg) in args.iter().enumerate() {
            let hint = common_ty.as_ref().or(if !allows_int && !allows_signed_int {
                Some(&Type::F64)
            } else {
                None
            });
            let mut val = self.check_expr(arg, env, hint);
            let is_signed = matches!(
                val.ty,
                Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::I128 | Type::Isize
            );
            let ok = if val.ty.is_float()
                || (allows_int && val.ty.is_integer())
                || (allows_signed_int && is_signed)
            {
                true
            } else if matches!(val.ty, Type::InferFloat) {
                force_type(
                    &mut val,
                    common_ty
                        .as_ref()
                        .filter(|t| t.is_float())
                        .unwrap_or(&Type::F64),
                );
                true
            } else if (allows_int || allows_signed_int) && matches!(val.ty, Type::InferInt) {
                force_type(
                    &mut val,
                    common_ty
                        .as_ref()
                        .filter(|t| t.is_integer())
                        .unwrap_or(&Type::I64),
                );
                true
            } else {
                false
            };
            if !ok && !matches!(val.ty, Type::Error) {
                let want = if allows_int {
                    "numeric (integer or floating-point)"
                } else if allows_signed_int {
                    "signed integer or floating-point"
                } else {
                    "floating-point (f32 or f64)"
                };
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("{} requires a {} operand", head, want),
                        Some(arg.span),
                    )
                    .actual(val.ty.to_string()),
                );
            }
            if i == 0 && !matches!(val.ty, Type::Error) {
                common_ty = Some(val.ty.clone());
            } else if let Some(ref target_ty) = common_ty
                && !matches!(val.ty, Type::Error)
                && val.ty != *target_ty
            {
                unify_or_report(&mut self.diagnostics, &val.ty, target_ty, arg.span, head);
            }
            checked.push(val);
        }
        let ty = common_ty.unwrap_or(Type::Error);
        TypedExpr {
            kind: TypedExprKind::Math { op, args: checked },
            ty,
            span: expression.span,
        }
    }

    fn check_include_asset(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        as_bytes: bool,
    ) -> TypedExpr {
        let form = if as_bytes {
            "include-bytes"
        } else {
            "include-str"
        };
        if args.len() != 1 {
            return self.arity_error(expression, form, 1, args.len());
        }
        let crate::ast::ExprKind::String(raw_path) = &args[0].kind else {
            self.diagnostics.push(Diagnostic::error(
                "LST6024",
                format!("{} requires a string literal relative path", form),
                Some(args[0].span),
            ));
            return TypedExpr::error(expression.span);
        };
        if raw_path.is_empty() || raw_path.contains('\0') {
            self.diagnostics.push(Diagnostic::error(
                "LST6024",
                format!("invalid embedded asset path '{}'", raw_path),
                Some(args[0].span),
            ));
            return TypedExpr::error(expression.span);
        }
        let rel = std::path::Path::new(raw_path);
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST6024",
                    format!(
                        "embedded asset path '{}' must be relative without '..'",
                        raw_path
                    ),
                    Some(args[0].span),
                )
                .help("place shaders and assets inside the package directory"),
            );
            return TypedExpr::error(expression.span);
        }
        if self.current_path.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "LST6024",
                format!("{} requires a file-backed source module", form),
                Some(expression.span),
            ));
            return TypedExpr::error(expression.span);
        }
        let source_path = std::path::Path::new(&self.current_path);
        let base_dir = source_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let joined = base_dir.join(rel);
        let (Ok(canon_base), Ok(canon_asset)) = (base_dir.canonicalize(), joined.canonicalize())
        else {
            self.diagnostics.push(Diagnostic::error(
                "LST6024",
                format!(
                    "embedded asset '{}' not found (resolved from '{}')",
                    raw_path,
                    base_dir.display()
                ),
                Some(args[0].span),
            ));
            return TypedExpr::error(expression.span);
        };
        if !canon_asset.starts_with(&canon_base) {
            self.diagnostics.push(Diagnostic::error(
                "LST6024",
                format!("embedded asset '{}' escapes module directory", raw_path),
                Some(args[0].span),
            ));
            return TypedExpr::error(expression.span);
        }
        if !canon_asset.is_file() {
            self.diagnostics.push(Diagnostic::error(
                "LST6024",
                format!("embedded asset '{}' is not a regular file", raw_path),
                Some(args[0].span),
            ));
            return TypedExpr::error(expression.span);
        }
        if !as_bytes && std::fs::read_to_string(&canon_asset).is_err() {
            self.diagnostics.push(Diagnostic::error(
                "LST6024",
                format!("include-str asset '{}' is not valid UTF-8", raw_path),
                Some(args[0].span),
            ));
            return TypedExpr::error(expression.span);
        }
        let abs_str = canon_asset.display().to_string();
        self.embedded_assets.push(canon_asset);
        if as_bytes {
            TypedExpr {
                kind: TypedExprKind::IncludeBytes(abs_str),
                ty: Type::Vec(Box::new(Type::U8)),
                span: expression.span,
            }
        } else {
            TypedExpr {
                kind: TypedExprKind::IncludeStr(abs_str),
                ty: Type::Str,
                span: expression.span,
            }
        }
    }

    fn expect_array_elem(&mut self, ty: &Type, form: &str, span: Span) -> Type {
        match peel_references(ty) {
            Type::Array(inner, _) => (*inner).clone(),
            Type::Error => Type::Error,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("{} requires a fixed-size (array T N)", form),
                        Some(span),
                    )
                    .actual(other.to_string()),
                );
                Type::Error
            }
        }
    }

    fn coerce_usize_index(&mut self, expr: &Expr, env: &mut Env, label: &str) -> TypedExpr {
        let mut index = self.check_expr(expr, env, Some(&Type::Usize));
        default_inference(&mut index);
        if index.ty.is_integer() {
            TypedExpr {
                kind: TypedExprKind::IndexCoerce {
                    expr: Box::new(index),
                },
                ty: Type::Usize,
                span: expr.span,
            }
        } else {
            unify_or_report(
                &mut self.diagnostics,
                &index.ty,
                &Type::Usize,
                expr.span,
                label,
            );
            index
        }
    }

    fn check_array_or_layout_op(
        &mut self,
        expression: &Expr,
        head: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        match head {
            "array" => {
                if args.is_empty() {
                    return self.arity_error(expression, "array", 1, 0);
                }
                let elem_ty = match self.parse_scoped_type(&args[0]) {
                    Ok(t) => t,
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        return TypedExpr::error(expression.span);
                    }
                };
                let mut elements = Vec::with_capacity(args.len() - 1);
                for arg in &args[1..] {
                    let mut val = self.check_expr(arg, env, Some(&elem_ty));
                    default_inference(&mut val);
                    unify_or_report(
                        &mut self.diagnostics,
                        &val.ty,
                        &elem_ty,
                        arg.span,
                        "array element",
                    );
                    elements.push(val);
                }
                let len = elements.len();
                TypedExpr {
                    kind: TypedExprKind::ArrayLiteral {
                        element_type: elem_ty.clone(),
                        elements,
                    },
                    ty: Type::Array(Box::new(elem_ty), len),
                    span: expression.span,
                }
            }
            "array-repeat" => {
                if args.len() != 3 {
                    return self.arity_error(expression, "array-repeat", 3, args.len());
                }
                let elem_ty = match self.parse_scoped_type(&args[0]) {
                    Ok(t) => t,
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        return TypedExpr::error(expression.span);
                    }
                };
                let mut value = self.check_expr(&args[1], env, Some(&elem_ty));
                default_inference(&mut value);
                unify_or_report(
                    &mut self.diagnostics,
                    &value.ty,
                    &elem_ty,
                    args[1].span,
                    "array-repeat value",
                );
                if !self.type_is_copy(&elem_ty) && !matches!(elem_ty, Type::Error) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3019",
                        format!(
                            "array-repeat requires a Copy element type (found '{}')",
                            elem_ty
                        ),
                        Some(args[0].span),
                    ));
                }
                let Some(len) = (match &args[2].kind {
                    crate::ast::ExprKind::Integer(raw) => {
                        raw.replace('_', "").parse::<usize>().ok()
                    }
                    _ => None,
                }) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2048",
                        "array-repeat length must be a non-negative integer literal",
                        Some(args[2].span),
                    ));
                    return TypedExpr::error(expression.span);
                };
                TypedExpr {
                    kind: TypedExprKind::ArrayRepeat {
                        element_type: elem_ty.clone(),
                        value: Box::new(value),
                        len,
                    },
                    ty: Type::Array(Box::new(elem_ty), len),
                    span: expression.span,
                }
            }
            "array-len" | "array-to-vec" => {
                if args.len() != 1 {
                    return self.arity_error(expression, head, 1, args.len());
                }
                let arr = self.check_expr(&args[0], env, None);
                let elem_ty = self.expect_array_elem(&arr.ty, head, args[0].span);
                if head == "array-len" {
                    TypedExpr {
                        kind: TypedExprKind::ArrayLen(Box::new(arr)),
                        ty: Type::Usize,
                        span: expression.span,
                    }
                } else {
                    TypedExpr {
                        kind: TypedExprKind::ArrayToVec(Box::new(arr)),
                        ty: Type::Vec(Box::new(elem_ty)),
                        span: expression.span,
                    }
                }
            }
            "array-get" => {
                if args.len() != 2 {
                    return self.arity_error(expression, "array-get", 2, args.len());
                }
                let arr = self.check_expr(&args[0], env, None);
                let elem_ty = self.expect_array_elem(&arr.ty, "array-get", args[0].span);
                if !self.type_is_copy(&elem_ty) && !matches!(elem_ty, Type::Error) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3019",
                        format!("array-get copies element of non-Copy type '{}'", elem_ty),
                        Some(expression.span),
                    ));
                }
                let index = self.coerce_usize_index(&args[1], env, "array-get index");
                TypedExpr {
                    kind: TypedExprKind::ArrayGet {
                        array: Box::new(arr),
                        index: Box::new(index),
                    },
                    ty: elem_ty,
                    span: expression.span,
                }
            }
            "array-set!" => {
                if args.len() != 3 {
                    return self.arity_error(expression, "array-set!", 3, args.len());
                }
                let Some(place) = self.check_place(&args[0], env) else {
                    return TypedExpr::error(expression.span);
                };
                let elem_ty = self.expect_array_elem(&place.ty, "array-set!", args[0].span);
                let index = self.coerce_usize_index(&args[1], env, "array-set! index");
                let mut value = self.check_expr(&args[2], env, Some(&elem_ty));
                default_inference(&mut value);
                unify_or_report(
                    &mut self.diagnostics,
                    &value.ty,
                    &elem_ty,
                    args[2].span,
                    "array-set! value",
                );
                TypedExpr {
                    kind: TypedExprKind::ArraySet {
                        array: Box::new(place),
                        index: Box::new(index),
                        value: Box::new(value),
                    },
                    ty: Type::Unit,
                    span: expression.span,
                }
            }
            "size-of" | "align-of" => {
                if args.len() != 1 {
                    return self.arity_error(expression, head, 1, args.len());
                }
                let ty = match self.parse_scoped_type(&args[0]) {
                    Ok(t) => t,
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        return TypedExpr::error(expression.span);
                    }
                };
                let kind = if head == "size-of" {
                    TypedExprKind::SizeOf(ty)
                } else {
                    TypedExprKind::AlignOf(ty)
                };
                TypedExpr {
                    kind,
                    ty: Type::Usize,
                    span: expression.span,
                }
            }
            "to-le-bytes" => {
                if args.len() != 1 {
                    return self.arity_error(expression, "to-le-bytes", 1, args.len());
                }
                let mut val = self.check_expr(&args[0], env, None);
                default_inference(&mut val);
                if !val.ty.is_numeric() && !matches!(val.ty, Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "to-le-bytes requires a numeric scalar (integer or float)",
                            Some(args[0].span),
                        )
                        .actual(val.ty.to_string()),
                    );
                }
                TypedExpr {
                    kind: TypedExprKind::ToLeBytes(Box::new(val)),
                    ty: Type::Vec(Box::new(Type::U8)),
                    span: expression.span,
                }
            }
            _ => unreachable!(),
        }
    }

    fn check_string(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "string", 1, args.len());
        }
        let mut value = self.check_expr(&args[0], env, None);
        default_inference(&mut value);
        // A bare type parameter converts when a Display bound is declared
        // (.to_string() requires Display in Rust); composites do not.
        let display_capable =
            matches!(value.ty, Type::Param(_)) && self.capability_satisfied(&value.ty, "Display");
        if !value.ty.is_display() && !display_capable {
            let diagnostic = Diagnostic::error(
                "LST3004",
                format!("type {} cannot be converted with string", value.ty),
                Some(args[0].span),
            );
            let diagnostic = if contains_type_param(&value.ty) {
                diagnostic.help("declare the bound on the function: (defn name ((T Display)) ...)")
            } else {
                diagnostic.help(
                    "use fmt with a debug placeholder {:?} or implement display conversion later",
                )
            };
            self.diagnostics.push(diagnostic);
        }
        TypedExpr {
            kind: TypedExprKind::ToString(Box::new(value)),
            ty: Type::String,
            span: expression.span,
        }
    }

    fn check_not(&mut self, expression: &Expr, args: &[Expr], env: &mut Env) -> TypedExpr {
        if args.len() != 1 {
            return self.arity_error(expression, "not", 1, args.len());
        }
        let mut value = self.check_expr(&args[0], env, Some(&Type::Bool));
        self.require_bool(&mut value);
        TypedExpr {
            kind: TypedExprKind::Not(Box::new(value)),
            ty: Type::Bool,
            span: expression.span,
        }
    }

    fn check_logical(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        head: &str,
    ) -> TypedExpr {
        if args.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                format!("{} requires at least one operand", head),
                Some(expression.span),
            ));
            return TypedExpr::error(expression.span);
        }
        let op = if head == "and" {
            BinaryOp::And
        } else {
            BinaryOp::Or
        };
        let mut typed_args = Vec::new();
        for argument in args {
            let mut typed = self.check_expr(argument, env, Some(&Type::Bool));
            self.require_bool(&mut typed);
            typed_args.push(typed);
        }
        let mut result = typed_args.remove(0);
        for argument in typed_args {
            result = TypedExpr {
                kind: TypedExprKind::Binary {
                    op,
                    left: Box::new(result),
                    right: Box::new(argument),
                },
                ty: Type::Bool,
                span: expression.span,
            };
        }
        result
    }

    fn check_arithmetic(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        head: &str,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                format!("{} requires at least one operand", head),
                Some(expression.span),
            ));
            return TypedExpr::error(expression.span);
        }
        if head == "%" && args.len() != 2 {
            return self.arity_error(expression, "%", 2, args.len());
        }
        let mut typed_args: Vec<TypedExpr> = args
            .iter()
            .map(|arg| self.check_expr(arg, env, None))
            .collect();
        // Arithmetic is reference-transparent like comparison: operators
        // inspect rather than consume, and numeric operands are always copy
        // types, so dereferencing a reference operand is a copy, never a
        // move. One layer peels per side before unification; emission
        // dereferences reference operands back to places.
        let peeled = |ty: &Type| match ty.strip_lifetimes() {
            Type::Ref { inner, .. } => inner.as_ref().clone(),
            other => other,
        };
        let mut operand_type = peeled(&typed_args[0].ty);
        for argument in &typed_args[1..] {
            operand_type = match numeric_unify(&operand_type, &peeled(&argument.ty)) {
                Some(ty) => ty,
                None => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("operator {} received incompatible numeric types", head),
                            Some(argument.span),
                        )
                        .expected(operand_type.to_string())
                        .actual(argument.ty.to_string())
                        .help("Lust has no implicit numeric conversions; use as explicitly"),
                    );
                    Type::Error
                }
            };
        }
        if !operand_type.is_numeric()
            && !operand_type.is_infer_numeric()
            && operand_type != Type::Error
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    format!("operator {} requires numeric operands", head),
                    Some(expression.span),
                )
                .actual(operand_type.to_string()),
            );
            operand_type = Type::Error;
        }
        if operand_type.is_infer_numeric()
            && let Some(expected) = expected
            && expected.is_numeric()
            && numeric_unify(&operand_type, expected).is_some()
        {
            operand_type = expected.clone();
        }
        if operand_type.is_numeric() {
            for argument in &mut typed_args {
                force_type(argument, &operand_type);
                default_inference(argument);
            }
        }
        let first = typed_args.remove(0);
        if args.len() == 1 {
            if head == "-" {
                return TypedExpr {
                    kind: TypedExprKind::UnaryMinus(Box::new(first)),
                    ty: operand_type,
                    span: expression.span,
                };
            }
            return first;
        }
        let op = match head {
            "+" => BinaryOp::Add,
            "-" => BinaryOp::Sub,
            "*" => BinaryOp::Mul,
            "/" => BinaryOp::Div,
            "%" => BinaryOp::Rem,
            _ => unreachable!(),
        };
        let mut result = first;
        for argument in typed_args {
            result = TypedExpr {
                kind: TypedExprKind::Binary {
                    op,
                    left: Box::new(result),
                    right: Box::new(argument),
                },
                ty: operand_type.clone(),
                span: expression.span,
            };
        }
        result
    }

    fn check_comparison(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        head: &str,
    ) -> TypedExpr {
        if args.len() != 2 {
            self.diagnostics.push(
                Diagnostic::error("LST3003", format!("{} requires exactly two operands in v0", head), Some(expression.span))
                    .help("variadic chained comparisons are planned once temporaries preserve ownership semantics"),
            );
            return TypedExpr::error(expression.span);
        }
        let comparison_type = |ty: &Type| match ty.strip_lifetimes() {
            Type::Ref { inner, .. } => inner.as_ref().clone(),
            other => other,
        };
        let is_ctor_shorthand = |expr: &Expr| {
            expr.as_list()
                .and_then(|xs| xs.first())
                .and_then(Expr::as_symbol)
                .is_some_and(is_type_name)
        };
        let (mut left, mut right) = if is_ctor_shorthand(&args[0]) && !is_ctor_shorthand(&args[1]) {
            let right = self.check_expr(&args[1], env, None);
            let hint = comparison_type(&right.ty);
            let hint =
                (!matches!(hint, Type::Error | Type::InferInt | Type::InferFloat)).then_some(hint);
            let left = self.check_expr(&args[0], env, hint.as_ref());
            (left, right)
        } else {
            let left = self.check_expr(&args[0], env, None);
            let hint = comparison_type(&left.ty);
            let hint =
                (!matches!(hint, Type::Error | Type::InferInt | Type::InferFloat)).then_some(hint);
            let right = self.check_expr(&args[1], env, hint.as_ref());
            (left, right)
        };
        let unified = match unify(&comparison_type(&left.ty), &comparison_type(&right.ty)) {
            Some(ty) => ty,
            None => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!("comparison {} received incompatible types", head),
                        Some(expression.span),
                    )
                    .expected(left.ty.to_string())
                    .actual(right.ty.to_string()),
                );
                Type::Error
            }
        };
        let ordering = matches!(head, "<" | "<=" | ">" | ">=");
        // Ordering on type-parametric types is valid with a PartialOrd bound;
        // the numeric/string fast path is unchanged.
        let parametric_ordering = ordering
            && contains_type_param(&unified)
            && self.capability_satisfied(&unified, "PartialOrd");
        if ordering
            && !parametric_ordering
            && !unified.is_numeric()
            && !matches!(
                unified,
                Type::Str
                    | Type::String
                    | Type::Char
                    | Type::BigInt
                    | Type::Rational
                    | Type::InferInt
                    | Type::InferFloat
                    | Type::Error
            )
        {
            let (code, message, extra) = if contains_type_param(&unified) {
                (
                    "LST3034",
                    format!(
                        "ordering requires a PartialOrd bound on the type parameter in {}",
                        unified
                    ),
                    Some(
                        "declare the bound on the function: (defn name ((T PartialOrd)) ...) — Ord implies PartialOrd",
                    ),
                )
            } else {
                (
                    "LST3004",
                    format!(
                        "ordering comparison requires numbers or strings, got {}",
                        unified
                    ),
                    None,
                )
            };
            let mut diagnostic = Diagnostic::error(code, message, Some(expression.span));
            if let Some(help) = extra {
                diagnostic = diagnostic.help(help);
            }
            self.diagnostics.push(diagnostic);
        }
        if !ordering
            && contains_type_param(&unified)
            && !self.capability_satisfied(&unified, "PartialEq")
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3034",
                    format!(
                        "equality requires a PartialEq bound on the type parameter in {}",
                        unified
                    ),
                    Some(expression.span),
                )
                .actual(unified.to_string())
                .help("declare the bound on the function: (defn name ((T PartialEq)) ...) — Eq implies PartialEq"),
            );
        }
        if unified.is_numeric() || unified.is_infer_numeric() {
            force_type(&mut left, &unified);
            force_type(&mut right, &unified);
        }
        default_inference(&mut left);
        default_inference(&mut right);
        let op = match head {
            "=" => BinaryOp::Eq,
            "!=" => BinaryOp::Ne,
            "<" => BinaryOp::Lt,
            "<=" => BinaryOp::Le,
            ">" => BinaryOp::Gt,
            ">=" => BinaryOp::Ge,
            _ => unreachable!(),
        };
        TypedExpr {
            kind: TypedExprKind::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            },
            ty: Type::Bool,
            span: expression.span,
        }
    }

    /// Resolve a possibly-qualified function reference to its canonical
    /// registry key, enforcing the module rules: qualified references need a
    /// direct `(mod ...)` declaration in the current file and a public target;
    /// unqualified references resolve only within the current module.
    fn resolve_function_name(&mut self, name: &str, span: Span) -> Option<String> {
        if let Some((module, simple)) = name.rsplit_once('/') {
            if !crate::types::is_module_name(module) || !is_value_ident(simple) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST6006",
                        format!("malformed qualified reference '{}'", name),
                        Some(span),
                    )
                    .expected("module/name with valid identifier segments"),
                );
                return None;
            }
            if module == self.current_module {
                // Self-qualification is legal and means the same as the bare name.
                return Some(canonical_key(
                    &self.root_module,
                    &self.current_module,
                    simple,
                ));
            }
            if !self.current_imports.iter().any(|import| import == module) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST6007",
                        format!("module '{}' is not declared in this file", module),
                        Some(span),
                    )
                    .help(format!("add (mod {}) at top level to reference it", module)),
                );
                return None;
            }
            let key = self.resolve_reexport(&canonical_key(&self.root_module, module, simple));
            let is_private = self.functions.get(&key).is_some_and(|sig| !sig.public)
                || self
                    .multi_arity_public
                    .get(&key)
                    .is_some_and(|public| !public);
            if is_private {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST6008",
                        format!("function '{}' is private to module '{}'", name, module),
                        Some(span),
                    )
                    .help("mark the definition pub: (defn pub name ...)"),
                );
                return None;
            }
            return Some(key);
        }
        Some(canonical_key(&self.root_module, &self.current_module, name))
    }

    fn try_resolve_fn_value(
        &mut self,
        name: &str,
        span: Span,
        expected: Option<&Type>,
    ) -> Option<TypedExpr> {
        let canonical = if let Some((module, simple)) = name.rsplit_once('/') {
            if !crate::types::is_module_name(module) || !is_value_ident(simple) {
                return None;
            }
            if module == self.current_module {
                canonical_key(&self.root_module, &self.current_module, simple)
            } else if self.current_imports.iter().any(|import| import == module) {
                let key = self.resolve_reexport(&canonical_key(&self.root_module, module, simple));
                let is_private = self.functions.get(&key).is_some_and(|sig| !sig.public)
                    || self
                        .multi_arity_public
                        .get(&key)
                        .is_some_and(|public| !public);
                if is_private {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST6008",
                            format!("function '{}' is private to module '{}'", name, module),
                            Some(span),
                        )
                        .help("mark the definition pub: (defn pub name ...)"),
                    );
                    return Some(TypedExpr::error(span));
                }
                key
            } else {
                return None;
            }
        } else {
            canonical_key(&self.root_module, &self.current_module, name)
        };
        let canonical = if let Some(overloads) = self.multi_arity_fns.get(&canonical).cloned() {
            let wanted_arity = match expected.map(Type::strip_lifetimes) {
                Some(Type::Fn { params, .. }) => Some(params.len()),
                _ => None,
            };
            if let Some(arity) = wanted_arity
                && self
                    .functions
                    .get(&canonical)
                    .is_some_and(|sig| sig.rest_elem_type.is_some() && arity == sig.params.len())
            {
                canonical
            } else if let Some(arity) = wanted_arity
                && let Some((_, clause_key)) = overloads.iter().find(|(a, _)| *a == arity)
            {
                clause_key.clone()
            } else {
                let arities = overloads
                    .iter()
                    .map(|(a, _)| a.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        match wanted_arity {
                            Some(arity) => format!(
                                "multi-arity function '{}' has no clause for {} argument(s) (available arities: {})",
                                name, arity, arities
                            ),
                            None => format!(
                                "cannot select arity for multi-arity function '{}' in value position (available arities: {})",
                                name, arities
                            ),
                        },
                        Some(span),
                    )
                    .help(format!(
                        "add a function type annotation or wrap '{}' in (fn ...)",
                        name
                    )),
                );
                return Some(TypedExpr::error(span));
            }
        } else {
            canonical
        };
        let signature = self.functions.get(&canonical)?.clone();
        if signature
            .params
            .iter()
            .any(|p| matches!(p.ty.strip_lifetimes(), Type::Fn { .. }))
            || matches!(signature.return_type.strip_lifetimes(), Type::Fn { .. })
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3001",
                    format!(
                        "higher-order function '{}' cannot be used as a bare value",
                        name
                    ),
                    Some(span),
                )
                .help(format!("wrap it in (fn ... ({} ...))", name)),
            );
            return Some(TypedExpr::error(span));
        }

        let raw_fn_ty = Type::Fn {
            params: signature.params.iter().map(|p| p.ty.clone()).collect(),
            ret: Box::new(signature.call_return_type()),
        };

        if signature.type_params.is_empty() {
            return Some(TypedExpr {
                kind: TypedExprKind::FnValue {
                    function: canonical,
                    type_args: Vec::new(),
                },
                ty: raw_fn_ty,
                span,
            });
        }

        let mut substitutions = HashMap::new();
        if let Some(expected_ty) = expected {
            let before = substitutions.clone();
            if !infer_type_arguments(&raw_fn_ty, expected_ty, &mut substitutions) {
                substitutions = before;
            }
        }
        for sub in substitutions.values_mut() {
            *sub = default_type_inference(sub);
        }
        let mut type_args = Vec::with_capacity(signature.type_params.len());
        let mut missing = false;
        for type_param in &signature.type_params {
            if let Some(ty) = substitutions.get(&type_param.name) {
                type_args.push(ty.clone());
            } else {
                missing = true;
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3032",
                        format!(
                            "cannot infer type parameter '{}' for function '{}' in value position",
                            type_param.name, name
                        ),
                        Some(span),
                    )
                    .help(format!(
                        "add a function type annotation or wrap '{}' in (fn ...)",
                        name
                    )),
                );
                substitutions.insert(type_param.name.clone(), Type::Error);
                type_args.push(Type::Error);
            }
        }
        if missing {
            return Some(TypedExpr::error(span));
        }
        for type_param in &signature.type_params {
            if type_param.bounds.is_empty() {
                continue;
            }
            let Some(instantiated) = substitutions.get(&type_param.name) else {
                continue;
            };
            if matches!(instantiated, Type::Error) || !contains_type_param(instantiated) {
                continue;
            }
            for bound in &type_param.bounds {
                if bound.external {
                    continue;
                }
                if !self.capability_satisfied(instantiated, &bound.name) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3034",
                            format!(
                                "type parameter in {} does not satisfy the {} bound required by '{}'",
                                instantiated, bound.name, name
                            ),
                            Some(span),
                        )
                        .help(format!(
                            "declare the bound on the enclosing function: (defn name ((T {})) ...)",
                            bound.name
                        )),
                    );
                }
            }
        }
        let fn_ty = self.normalize_assoc_type(&substitute_type(&raw_fn_ty, &substitutions));
        Some(TypedExpr {
            kind: TypedExprKind::FnValue {
                function: canonical,
                type_args,
            },
            ty: fn_ty,
            span,
        })
    }

    /// Resolve a trait method name in the current module context using the
    /// same module discipline as function resolution. Returns the canonical
    /// method key plus its trait key and method index.
    fn resolve_trait_method(&self, name: &str) -> Option<(String, String, usize)> {
        let root = &self.root_module;
        let module = &self.current_module;
        let simple = name.rsplit('/').next().unwrap_or(name);
        let candidates: Vec<String> = if name.contains('/') {
            vec![canonical_key(root, module, simple)]
        } else {
            let mut found = vec![canonical_key(root, module, name)];
            found.push(canonical_key(root, root, name));
            for import in &self.current_imports {
                found.push(format!("{}/{}", import, name));
            }
            found
        };
        for candidate in candidates {
            if let Some((trait_key, index)) = self.trait_methods.get(&candidate) {
                return Some((candidate, trait_key.clone(), *index));
            }
        }
        if let Some((trait_key, index)) = self.trait_methods.get(name) {
            return Some((name.to_owned(), trait_key.clone(), *index));
        }
        None
    }

    /// Whether a trait method resolved from another module is visible here:
    /// traits follow the same privacy discipline as functions.
    fn trait_method_visible(&self, trait_key: &str) -> bool {
        self.traits
            .get(trait_key)
            .is_some_and(|trait_def| trait_def.public || trait_def.module == self.current_module)
    }

    /// Check a call to a trait method. Dispatch is static: the first
    /// argument's type (the receiver, with references peeled) determines the
    /// impl. Concrete types require a registered impl; type parameters
    /// require the trait among their bounds.
    fn check_trait_method_call(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        method: &(String, String, usize),
        name_span: Span,
    ) -> TypedExpr {
        let (method_key, trait_key, method_index) = method;
        let Some(trait_def) = self.traits.get(trait_key).cloned() else {
            return TypedExpr::error(expression.span);
        };
        let declared = trait_def.methods[*method_index].clone();
        if args.len() != declared.params.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "trait method '{}' expects {} arguments but received {}",
                        declared.name,
                        declared.params.len(),
                        args.len()
                    ),
                    Some(expression.span),
                )
                .expected(declared.params.len().to_string())
                .actual(args.len().to_string()),
            );
            return TypedExpr::error(expression.span);
        }
        let mut typed_args = Vec::new();
        for argument in args {
            let mut typed = self.check_expr(argument, env, None);
            default_inference(&mut typed);
            typed_args.push(typed);
        }
        let Some(receiver) = typed_args.first() else {
            return TypedExpr::error(expression.span);
        };
        // The witness type: the receiver with leading references peeled.
        let mut witness = receiver.ty.clone();
        while let Type::Ref { inner, .. } = witness.clone() {
            witness = *inner;
        }
        let witness_key = match &witness {
            Type::Struct(key) => Some(key.clone()),
            Type::Generic { name, .. } => Some(name.clone()),
            Type::DynTrait(key) => Some(key.clone()),
            Type::Param(_) => None,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2042",
                        format!(
                            "trait method '{}' requires a user-defined type, dyn trait, or type parameter receiver; found {}",
                            declared.name, other
                        ),
                        Some(args[0].span),
                    )
                    .help("traits are implemented for structs and enums"),
                );
                return TypedExpr::error(expression.span);
            }
        };
        // Resolve trait type-parameter substitution when the impl supplies concrete trait args.
        let mut trait_subst: HashMap<String, Type> = HashMap::new();
        if let Some(trait_def) = self.traits.get(trait_key)
            && !trait_def.type_params.is_empty()
            && let Some(key) = &witness_key
            && let Some((_, _, targs, _)) = self
                .impl_registry
                .iter()
                .find(|(tk, tyk, _, _)| tk == trait_key && tyk == key)
        {
            for (tp, arg) in trait_def.type_params.iter().zip(targs.iter()) {
                trait_subst.insert(tp.name.clone(), arg.clone());
            }
        }
        let substituted: Vec<Type> = declared
            .params
            .iter()
            .map(|param| {
                let st = substitute_type(&param.ty, &trait_subst);
                self.normalize_assoc_type(&substitute_self(&st, &witness))
            })
            .collect();
        match &witness {
            Type::DynTrait(dyn_key) => {
                let dyn_resolved = self
                    .resolve_trait_key(dyn_key)
                    .unwrap_or_else(|| dyn_key.clone());
                let simple = trait_key.rsplit('/').next().unwrap_or(trait_key);
                let mut ok = dyn_resolved == *trait_key;
                if !ok {
                    let mut stack = self
                        .traits
                        .get(&dyn_resolved)
                        .map(|td| td.supertraits.clone())
                        .unwrap_or_default();
                    while let Some(sup) = stack.pop() {
                        if sup == *trait_key || sup.rsplit('/').next() == Some(simple) {
                            ok = true;
                            break;
                        }
                        if let Some(td) = self.traits.get(&sup) {
                            stack.extend(td.supertraits.iter().cloned());
                        }
                    }
                }
                if !ok {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2042",
                        format!(
                            "dyn trait '{}' does not satisfy trait '{}'",
                            dyn_key, simple
                        ),
                        Some(args[0].span),
                    ));
                    return TypedExpr::error(expression.span);
                }
            }
            Type::Param(param_name) => {
                let simple = trait_key.rsplit('/').next().unwrap_or(trait_key);
                let has_bound = self.has_trait_bound_or_super(param_name, trait_key);
                if !has_bound {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2043",
                            format!(
                                "type parameter '{}' does not implement trait '{}'",
                                param_name, simple
                            ),
                            Some(args[0].span),
                        )
                        .help(format!(
                            "add the bound to the function's type parameter: (({} {}) ...)",
                            param_name, simple
                        )),
                    );
                    return TypedExpr::error(expression.span);
                }
            }
            _ => {
                let key = witness_key.expect("concrete witness");
                if !self.has_impl(trait_key, &key) {
                    let simple = trait_key.rsplit('/').next().unwrap_or(trait_key);
                    let type_simple = key.rsplit('/').next().unwrap_or(&key);
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2042",
                            format!(
                                "type '{}' does not implement trait '{}'",
                                type_simple, simple
                            ),
                            Some(args[0].span),
                        )
                        .help(format!(
                            "write (impl {} for {} ...) with every trait method",
                            simple, type_simple
                        )),
                    );
                    return TypedExpr::error(expression.span);
                }
            }
        }
        for (index, typed) in typed_args.iter_mut().enumerate() {
            let expected = &substituted[index];
            unify_or_report(
                &mut self.diagnostics,
                &typed.ty,
                expected,
                args[index].span,
                "trait method argument",
            );
            force_type(typed, expected);
        }
        TypedExpr {
            kind: TypedExprKind::Call {
                function: method_key.to_owned(),
                name_span,
                args: typed_args,
                through_trait: Some(trait_key.to_owned()),
            },
            ty: self.normalize_assoc_type(&substitute_self(
                &substitute_type(&declared.return_type, &trait_subst),
                &witness,
            )),
            span: expression.span,
        }
    }

    fn check_call(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        name: &str,
        name_span: Span,
        expected: Option<&Type>,
    ) -> TypedExpr {
        let Some(canonical) = self.resolve_function_name(name, expression.span) else {
            return TypedExpr::error(expression.span);
        };
        let canonical = if let Some(overloads) = self.multi_arity_fns.get(&canonical).cloned() {
            if let Some((_, clause_key)) = overloads.iter().find(|(arity, _)| *arity == args.len())
            {
                clause_key.clone()
            } else if self
                .functions
                .get(&canonical)
                .is_some_and(|sig| sig.rest_elem_type.is_some())
                && args.len() > overloads.last().map(|(a, _)| *a).unwrap_or(0)
            {
                canonical
            } else {
                let min_arity = overloads.first().map(|(a, _)| *a).unwrap_or(0);
                let has_rest = self
                    .functions
                    .get(&canonical)
                    .is_some_and(|sig| sig.rest_elem_type.is_some());
                let expected_desc = if has_rest {
                    format!("at least {}", min_arity)
                } else {
                    format!(
                        "one of [{}]",
                        overloads
                            .iter()
                            .map(|(a, _)| a.to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        format!(
                            "function '{}' expects {} arguments but received {}",
                            name,
                            expected_desc,
                            args.len()
                        ),
                        Some(expression.span),
                    )
                    .expected(expected_desc)
                    .actual(args.len().to_string()),
                );
                return TypedExpr::error(expression.span);
            }
        } else {
            canonical
        };
        let Some(signature) = self.functions.get(&canonical).cloned() else {
            // Names that are not functions may be trait methods; dispatch is
            // resolved statically from the receiver type.
            if env.lookup(name).is_none()
                && let Some((method_key, trait_key, method_index)) = self.resolve_trait_method(name)
            {
                if !self.trait_method_visible(&trait_key) {
                    if let Some(trait_def) = self.traits.get(&trait_key).cloned() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2044",
                                format!(
                                    "trait '{}' is private to module '{}'",
                                    trait_def.name, trait_def.module
                                ),
                                Some(name_span),
                            )
                            .help("mark the trait definition pub: (deftrait pub Name ...)"),
                        );
                    }
                    return TypedExpr::error(expression.span);
                }
                return self.check_trait_method_call(
                    expression,
                    args,
                    env,
                    &(method_key, trait_key, method_index),
                    name_span,
                );
            }
            if env.lookup(name).is_none()
                && !args.is_empty()
                && self.inherent_methods.keys().any(|(_, m)| m == name)
            {
                let mut typed_args = Vec::with_capacity(args.len());
                for arg in args {
                    let mut typed = self.check_expr(arg, env, None);
                    default_inference(&mut typed);
                    typed_args.push(typed);
                }
                let mut witness = typed_args[0].ty.clone();
                while let Type::Ref { inner, .. } = witness.clone() {
                    witness = *inner;
                }
                let recv_key = match &witness {
                    Type::Struct(key) => Some(key.clone()),
                    Type::Generic { name: g, .. } => Some(g.clone()),
                    _ => None,
                };
                if let Some(recv_key) = recv_key
                    && let Some(method_sig) = self
                        .inherent_methods
                        .get(&(recv_key.clone(), name.to_owned()))
                        .cloned()
                {
                    if typed_args.len() != method_sig.params.len() {
                        return self.arity_error(
                            expression,
                            name,
                            method_sig.params.len(),
                            typed_args.len(),
                        );
                    }
                    for (idx, typed) in typed_args.iter_mut().enumerate() {
                        let exp_ty = &method_sig.params[idx].ty;
                        unify_or_report(
                            &mut self.diagnostics,
                            &typed.ty,
                            exp_ty,
                            args[idx].span,
                            "method argument",
                        );
                        force_type(typed, exp_ty);
                    }
                    return TypedExpr {
                        kind: TypedExprKind::Call {
                            function: name.to_owned(),
                            name_span,
                            args: typed_args,
                            through_trait: Some(recv_key),
                        },
                        ty: method_sig.return_type,
                        span: expression.span,
                    };
                }
            }
            if let Some(info) = env.lookup(name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3010",
                        format!(
                            "cannot call variable '{}' of type {} as a function",
                            name, info.ty
                        ),
                        Some(name_span),
                    )
                    .help("only closure values of (fn ...) type are callable"),
                );
            // Result combinators resolve in the fallback chain, after every
            // user-defined meaning of the name: a user function or closure
            // variable named unwrap-or wins, exactly like constructor
            // shorthand yields to real functions. The compiler forms exist
            // for programs that never claim the names.
            } else if matches!(
                name,
                "map-ok"
                    | "map-error"
                    | "map-some"
                    | "and-then"
                    | "or-else"
                    | "unwrap-or"
                    | "unwrap-or-else"
                    | "ok"
                    | "ok-or"
            ) {
                return self.check_result_combinator(expression, args, env, expected);
            } else if let Some(constructed) =
                self.check_variant_shorthand(expression, args, env, name, name_span, expected)
            {
                return constructed;
            } else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3002",
                        format!("unknown function or builtin '{}'", name),
                        Some(expression.span),
                    )
                    .help("functions must be defined with defn before use"),
                );
            }
            return TypedExpr::error(expression.span);
        };
        let rest_elem_type = signature.rest_elem_type.clone();
        let fixed_count = signature.params.len() - usize::from(rest_elem_type.is_some());
        if rest_elem_type.is_some() {
            if args.len() < fixed_count {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        format!(
                            "function '{}' expects at least {} arguments but received {}",
                            name,
                            fixed_count,
                            args.len()
                        ),
                        Some(expression.span),
                    )
                    .expected(format!("at least {}", fixed_count))
                    .actual(args.len().to_string()),
                );
            }
        } else if args.len() != signature.params.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "function '{}' expects {} arguments but received {}",
                        name,
                        signature.params.len(),
                        args.len()
                    ),
                    Some(expression.span),
                )
                .expected(signature.params.len().to_string())
                .actual(args.len().to_string()),
            );
        }

        if signature.type_params.is_empty() {
            let mut typed_args = Vec::new();
            for (index, argument) in args.iter().take(fixed_count).enumerate() {
                if let Some(param) = signature.params.get(index) {
                    let mut typed = self.check_expr(argument, env, Some(&param.ty));
                    if !self.dyn_ref_matches(&typed.ty, &param.ty) {
                        unify_or_report(
                            &mut self.diagnostics,
                            &typed.ty,
                            &param.ty,
                            argument.span,
                            "function argument",
                        );
                        force_type(&mut typed, &param.ty);
                    }
                    default_inference(&mut typed);
                    if let TypedExprKind::Variable(var_name) = &typed.kind
                        && let Some(caller_param) =
                            env.lookup(var_name).and_then(|info| info.fn_generic_param)
                        && let Some(caller_key) = &self.current_fn_key
                    {
                        self.fn_param_edges.push((
                            caller_key.clone(),
                            caller_param,
                            canonical.clone(),
                            index,
                        ));
                    }
                    typed_args.push(typed);
                } else {
                    let mut typed = self.check_expr(argument, env, None);
                    default_inference(&mut typed);
                    typed_args.push(typed);
                }
            }
            if let Some(elem_ty) = &rest_elem_type {
                let mut elements = Vec::new();
                for argument in args.iter().skip(fixed_count) {
                    let mut typed = self.check_expr(argument, env, Some(elem_ty));
                    unify_or_report(
                        &mut self.diagnostics,
                        &typed.ty,
                        elem_ty,
                        argument.span,
                        "rest argument",
                    );
                    force_type(&mut typed, elem_ty);
                    default_inference(&mut typed);
                    box_coerce(
                        &mut typed,
                        env,
                        &mut self.stored_fn_params,
                        self.in_impl_method,
                        &mut self.diagnostics,
                    );
                    elements.push(typed);
                }
                let rest_span = args
                    .get(fixed_count)
                    .map(|first| first.span.join(args.last().unwrap().span))
                    .unwrap_or(expression.span);
                typed_args.push(TypedExpr {
                    kind: TypedExprKind::Vector {
                        element_type: elem_ty.clone(),
                        elements,
                    },
                    ty: Type::Vec(Box::new(elem_ty.clone())),
                    span: rest_span,
                });
            }
            return TypedExpr {
                kind: TypedExprKind::Call {
                    function: canonical.clone(),
                    name_span,
                    args: typed_args,
                    through_trait: None,
                },
                ty: signature.call_return_type(),
                span: expression.span,
            };
        }

        let mut prelim_subs = HashMap::new();
        if let Some(expected_type) = expected {
            let before = prelim_subs.clone();
            if !infer_type_arguments(
                &signature.call_return_type(),
                expected_type,
                &mut prelim_subs,
            ) {
                prelim_subs = before;
            }
        }
        let is_deferred_arg = |expr: &Expr| -> bool {
            let Some(items) = expr.as_list() else {
                return false;
            };
            let Some(head) = items.first().and_then(Expr::as_symbol) else {
                return false;
            };
            if is_type_name(head) {
                return true;
            }
            if head == "fn" {
                let params_idx = if items.get(1).is_some_and(|e| e.is_symbol("move")) {
                    2
                } else {
                    1
                };
                if let Some(params) = items.get(params_idx).and_then(Expr::as_list) {
                    return params.iter().any(|p| p.as_symbol().is_some());
                }
            }
            false
        };
        let mut typed_slots: Vec<Option<TypedExpr>> = vec![None; args.len()];
        let mut deferred_indices = Vec::new();
        for (index, argument) in args.iter().enumerate() {
            if is_deferred_arg(argument) {
                deferred_indices.push(index);
                continue;
            }
            let param_ty_opt = if index < fixed_count {
                signature.params.get(index).map(|p| &p.ty)
            } else {
                rest_elem_type.as_ref()
            };
            let hint = param_ty_opt.and_then(|param_ty| {
                let sub = substitute_type(param_ty, &prelim_subs);
                (!contains_type_param(&sub) && !matches!(sub, Type::Error)).then_some(sub)
            });
            let typed = self.check_expr(argument, env, hint.as_ref());
            if let Some(param_ty) = param_ty_opt {
                let before = prelim_subs.clone();
                if !infer_type_arguments(param_ty, &typed.ty, &mut prelim_subs) {
                    prelim_subs = before;
                }
            }
            typed_slots[index] = Some(typed);
        }
        for index in deferred_indices {
            let param_ty_opt = if index < fixed_count {
                signature.params.get(index).map(|p| &p.ty)
            } else {
                rest_elem_type.as_ref()
            };
            let hint = param_ty_opt.map(|param_ty| substitute_type(param_ty, &prelim_subs));
            let typed = self.check_expr(&args[index], env, hint.as_ref());
            if let Some(param_ty) = param_ty_opt {
                let before = prelim_subs.clone();
                if !infer_type_arguments(param_ty, &typed.ty, &mut prelim_subs) {
                    prelim_subs = before;
                }
            }
            typed_slots[index] = Some(typed);
        }
        let mut typed_args: Vec<TypedExpr> = typed_slots.into_iter().flatten().collect();

        let mut substitutions = HashMap::new();
        let mut inference_failed = false;
        let mut failed_argument_indices = HashSet::new();
        for (index, typed) in typed_args.iter().enumerate() {
            let before_inference = substitutions.clone();
            let param_ty_opt = if index < fixed_count {
                signature.params.get(index).map(|p| &p.ty)
            } else {
                rest_elem_type.as_ref()
            };
            if let Some(param_ty) = param_ty_opt
                && !infer_type_arguments(param_ty, &typed.ty, &mut substitutions)
            {
                substitutions = before_inference;
                inference_failed = true;
                failed_argument_indices.insert(index);
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3033",
                        format!(
                            "cannot use argument of type {} as generic parameter type {}",
                            typed.ty, param_ty
                        ),
                        Some(args[index].span),
                    )
                    .expected(param_ty.to_string())
                    .actual(typed.ty.to_string())
                    .help("all occurrences of a function type parameter must infer the same type"),
                );
            }
        }
        if let Some(expected_type) = expected {
            let before_inference = substitutions.clone();
            if !infer_type_arguments(
                &signature.call_return_type(),
                expected_type,
                &mut substitutions,
            ) {
                substitutions = before_inference;
            }
        }
        for substitution in substitutions.values_mut() {
            *substitution = default_type_inference(substitution);
        }

        for type_param in &signature.type_params {
            if substitutions.contains_key(&type_param.name) {
                continue;
            }
            if !inference_failed {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3032",
                        format!(
                            "cannot infer type parameter '{}' for function '{}'",
                            type_param.name, name
                        ),
                        Some(expression.span),
                    )
                    .help("type parameters that occur only in the return type require an expected typed context in v0"),
                );
            }
            substitutions.insert(type_param.name.clone(), Type::Error);
        }

        // Validate declared trait bounds at the instantiation site. When a
        // caller passes its own type parameters into a bounded generic, the
        // caller must carry at least the callee's bounds — the same rule as
        // Rust's. Concrete instantiation defers to rustc, since generated
        // data types derive the supported traits.
        for type_param in &signature.type_params {
            if type_param.bounds.is_empty() {
                continue;
            }
            let Some(instantiated) = substitutions.get(&type_param.name) else {
                continue;
            };
            if matches!(instantiated, Type::Error) || !contains_type_param(instantiated) {
                continue;
            }
            for bound in &type_param.bounds {
                if bound.external {
                    continue;
                }
                if !self.capability_satisfied(instantiated, &bound.name) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3034",
                            format!(
                                "type parameter in {} does not satisfy the {} bound required by '{}'",
                                instantiated, bound.name, name
                            ),
                            Some(expression.span),
                        )
                        .help(format!(
                            "declare the bound on the enclosing function: (defn name ((T {})) ...)",
                            bound.name
                        )),
                    );
                }
            }
        }

        for (index, typed) in typed_args.iter_mut().enumerate() {
            if failed_argument_indices.contains(&index) {
                continue;
            }
            let param_ty_opt = if index < fixed_count {
                signature.params.get(index).map(|p| &p.ty)
            } else {
                rest_elem_type.as_ref()
            };
            if let Some(param_ty) = param_ty_opt {
                let expected_type =
                    self.normalize_assoc_type(&substitute_type(param_ty, &substitutions));
                unify_or_report(
                    &mut self.diagnostics,
                    &typed.ty,
                    &expected_type,
                    args[index].span,
                    if index < fixed_count {
                        "function argument"
                    } else {
                        "rest argument"
                    },
                );
                force_type(typed, &expected_type);
                default_inference(typed);
                if index >= fixed_count {
                    box_coerce(
                        typed,
                        env,
                        &mut self.stored_fn_params,
                        self.in_impl_method,
                        &mut self.diagnostics,
                    );
                } else if let TypedExprKind::Variable(var_name) = &typed.kind
                    && let Some(caller_param) =
                        env.lookup(var_name).and_then(|info| info.fn_generic_param)
                    && let Some(caller_key) = &self.current_fn_key
                {
                    self.fn_param_edges.push((
                        caller_key.clone(),
                        caller_param,
                        canonical.clone(),
                        index,
                    ));
                }
            }
        }
        let final_args = if let Some(elem_ty) = &rest_elem_type {
            let mut fixed_args: Vec<TypedExpr> = typed_args
                .drain(..fixed_count.min(typed_args.len()))
                .collect();
            let resolved_elem =
                self.normalize_assoc_type(&substitute_type(elem_ty, &substitutions));
            let rest_span = args
                .get(fixed_count)
                .map(|first| first.span.join(args.last().unwrap().span))
                .unwrap_or(expression.span);
            fixed_args.push(TypedExpr {
                kind: TypedExprKind::Vector {
                    element_type: resolved_elem.clone(),
                    elements: typed_args,
                },
                ty: Type::Vec(Box::new(resolved_elem)),
                span: rest_span,
            });
            fixed_args
        } else {
            typed_args
        };

        TypedExpr {
            kind: TypedExprKind::Call {
                function: canonical.clone(),
                name_span,
                args: final_args,
                through_trait: None,
            },
            ty: self.normalize_assoc_type(&substitute_type(
                &signature.call_return_type(),
                &substitutions,
            )),
            span: expression.span,
        }
    }

    fn require_bool(&mut self, expression: &mut TypedExpr) {
        unify_or_report(
            &mut self.diagnostics,
            &expression.ty,
            &Type::Bool,
            expression.span,
            "condition",
        );
        force_type(expression, &Type::Bool);
    }

    fn arity_error(
        &mut self,
        expression: &Expr,
        form: &str,
        expected: usize,
        actual: usize,
    ) -> TypedExpr {
        self.diagnostics.push(
            Diagnostic::error(
                "LST3003",
                format!(
                    "{} expects {} argument(s) but received {}",
                    form, expected, actual
                ),
                Some(expression.span),
            )
            .expected(expected.to_string())
            .actual(actual.to_string()),
        );
        TypedExpr::error(expression.span)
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

/// Insert a Box::new coercion around a function-typed value when it is not
/// already boxed, recursing into tail positions of branches and sequences so
/// the conversion lands exactly on the producing expression. When a
/// function-typed `defn` parameter flows into storage, mark that parameter
/// so emission adds `+ 'static` to its `impl Fn` bound (impl methods still
/// report `LST2031` because their signatures must match the trait verbatim).
fn box_coerce(
    expression: &mut TypedExpr,
    env: &Env,
    stored_fn_params: &mut [bool],
    in_impl_method: bool,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if !matches!(expression.ty, Type::Fn { .. }) {
        return;
    }
    match &mut expression.kind {
        TypedExprKind::If {
            then_branch,
            else_branch,
            ..
        } => {
            box_coerce(
                then_branch,
                env,
                stored_fn_params,
                in_impl_method,
                diagnostics,
            );
            box_coerce(
                else_branch,
                env,
                stored_fn_params,
                in_impl_method,
                diagnostics,
            );
        }
        TypedExprKind::Match { arms, .. } => {
            for arm in arms {
                box_coerce(
                    &mut arm.body,
                    env,
                    stored_fn_params,
                    in_impl_method,
                    diagnostics,
                );
            }
        }
        TypedExprKind::Do(items) => {
            if let Some(last) = items.last_mut() {
                box_coerce(last, env, stored_fn_params, in_impl_method, diagnostics);
            }
        }
        TypedExprKind::Let { body, .. } | TypedExprKind::Letrec { body, .. } => {
            box_coerce(body, env, stored_fn_params, in_impl_method, diagnostics);
        }
        _ => {
            if fn_value_is_boxed(expression, env) {
                return;
            }
            if let TypedExprKind::Variable(name) = &expression.kind
                && let Some(info) = env.lookup(name)
                && let Some(param_index) = info.fn_generic_param
            {
                if in_impl_method && !info.fn_static {
                    diagnostics.push(
                        Diagnostic::error(
                            "LST2031",
                            format!(
                                "closure parameter '{}' cannot be stored inside a trait impl method",
                                name
                            ),
                            Some(expression.span),
                        )
                        .help("annotate the trait method parameter with static: (cb (fn ...) static)"),
                    );
                    return;
                }
                if let Some(flag) = stored_fn_params.get_mut(param_index) {
                    *flag = true;
                }
            }
            let inner = std::mem::replace(expression, TypedExpr::error(expression.span));
            let ty = inner.ty.clone();
            let span = inner.span;
            *expression = TypedExpr {
                kind: TypedExprKind::BoxClosure(Box::new(inner)),
                ty,
                span,
            };
        }
    }
}

/// Validate type usage with module context: cross-module references must name
/// a directly declared module and a public type. `referring_module` is the
/// canonical module of the reference site; empty means the single-file crate
/// root, where all references are local.
#[allow(clippy::too_many_arguments)]
fn validate_named_type_usage_in(
    ty: &Type,
    span: Span,
    structs: &HashMap<String, CheckedStruct>,
    enums: &HashMap<String, CheckedEnum>,
    local_type_params: &HashSet<String>,
    diagnostics: &mut Vec<Diagnostic>,
    referring_module: &str,
    referring_imports: &[String],
    root_module: &str,
) {
    // Cross-module access rules for one canonical named type. Bare canonical
    // names are root-module types: local inside the root itself, but anywhere
    // else they arise from explicit root-qualified syntax (`main/Token`) and
    // obey the same import/visibility rules as other qualified references.
    let check_access = |name: &str, diagnostics: &mut Vec<Diagnostic>| {
        let module = match name.rsplit_once('/') {
            Some((module, _)) => module,
            None => {
                // Prelude types are module-less: one canonical definition
                // visible bare in every module without any import.
                if PRELUDE_TYPE_NAMES.contains(&name)
                    || referring_module.is_empty()
                    || referring_module == root_module
                {
                    return;
                }
                root_module
            }
        };
        if module == referring_module || referring_module.is_empty() {
            return;
        }
        if !referring_imports.iter().any(|import| import == module) {
            diagnostics.push(
                Diagnostic::error(
                    "LST6007",
                    format!("module '{}' is not declared in this file", module),
                    Some(span),
                )
                .help(format!("add (mod {}) at top level to reference it", module)),
            );
            return;
        }
        let public = structs
            .get(name)
            .map(|definition| definition.public)
            .or_else(|| enums.get(name).map(|definition| definition.public));
        if public == Some(false) {
            diagnostics.push(
                Diagnostic::error(
                    "LST6008",
                    format!("type '{}' is private to module '{}'", name, module),
                    Some(span),
                )
                .help("mark the definition pub: (defstruct pub Name ...)"),
            );
        }
    };
    match ty {
        // Also check struct/enum usage without lifetime args when lifetimes exist.
        Type::Struct(name) => {
            let def_info = structs
                .get(name)
                .map(|definition| (definition.lifetimes.len(), definition.type_params.len()))
                .or_else(|| {
                    enums.get(name).map(|definition| {
                        (definition.lifetimes.len(), definition.type_params.len())
                    })
                });
            match def_info {
                Some((0, 0)) => check_access(name, diagnostics),
                Some((expected_lts, expected_tys)) => {
                    if expected_lts > 0 {
                        diagnostics.push(
                            Diagnostic::error(
                                "LST2046",
                                format!(
                                    "type '{}' requires {} lifetime argument(s)",
                                    name, expected_lts
                                ),
                                Some(span),
                            )
                            .expected(format!("({} 'a ...)", name))
                            .actual(name.clone()),
                        );
                    }
                    if expected_tys > 0 {
                        diagnostics.push(
                            Diagnostic::error(
                                "LST2022",
                                format!(
                                    "generic type '{}' requires {} type argument(s)",
                                    name, expected_tys
                                ),
                                Some(span),
                            )
                            .expected(format!("({} ...)", name))
                            .actual(name.clone()),
                        );
                    }
                }
                None => {
                    diagnostics.push(Diagnostic::error(
                        "LST2011",
                        format!("unknown user-defined type '{}'", name),
                        Some(span),
                    ));
                }
            }
        }
        Type::Generic { name, args } => {
            if local_type_params.contains(name) {
                diagnostics.push(
                    Diagnostic::error(
                        "LST2025",
                        format!(
                            "type parameter '{}' cannot be used as a type constructor",
                            name
                        ),
                        Some(span),
                    )
                    .help("higher-kinded type parameters are not supported in v0"),
                );
            } else {
                let arity = structs
                    .get(name)
                    .map(|definition| definition.type_params.len())
                    .or_else(|| {
                        enums
                            .get(name)
                            .map(|definition| definition.type_params.len())
                    });
                match arity {
                    Some(expected) if expected == args.len() => check_access(name, diagnostics),
                    Some(expected) => {
                        diagnostics.push(
                            Diagnostic::error(
                                "LST2021",
                                format!(
                                    "type '{}' expects {} type argument(s) but received {}",
                                    name,
                                    expected,
                                    args.len()
                                ),
                                Some(span),
                            )
                            .expected(expected.to_string())
                            .actual(args.len().to_string()),
                        );
                    }
                    None => {
                        diagnostics.push(Diagnostic::error(
                            "LST2011",
                            format!("unknown user-defined type '{}'", name),
                            Some(span),
                        ));
                    }
                }
            }
            for argument in args {
                validate_named_type_usage_in(
                    argument,
                    span,
                    structs,
                    enums,
                    local_type_params,
                    diagnostics,
                    referring_module,
                    referring_imports,
                    root_module,
                );
            }
        }
        Type::Fn { params, ret } => {
            for param in params {
                validate_named_type_usage_in(
                    param,
                    span,
                    structs,
                    enums,
                    local_type_params,
                    diagnostics,
                    referring_module,
                    referring_imports,
                    root_module,
                );
            }
            validate_named_type_usage_in(
                ret,
                span,
                structs,
                enums,
                local_type_params,
                diagnostics,
                referring_module,
                referring_imports,
                root_module,
            );
        }
        Type::Rc(inner) | Type::RcMut(inner) | Type::Arc(inner) | Type::ArcMut(inner) => {
            validate_named_type_usage_in(
                inner,
                span,
                structs,
                enums,
                local_type_params,
                diagnostics,
                referring_module,
                referring_imports,
                root_module,
            )
        }
        Type::Thread(inner) => validate_named_type_usage_in(
            inner,
            span,
            structs,
            enums,
            local_type_params,
            diagnostics,
            referring_module,
            referring_imports,
            root_module,
        ),
        Type::HashMap(key, value) => {
            validate_named_type_usage_in(
                key,
                span,
                structs,
                enums,
                local_type_params,
                diagnostics,
                referring_module,
                referring_imports,
                root_module,
            );
            validate_named_type_usage_in(
                value,
                span,
                structs,
                enums,
                local_type_params,
                diagnostics,
                referring_module,
                referring_imports,
                root_module,
            );
        }
        Type::HashSet(inner)
        | Type::PList(inner)
        | Type::PVec(inner)
        | Type::PSet(inner)
        | Type::Array(inner, _)
        | Type::Iter(inner)
        | Type::Future(inner) => validate_named_type_usage_in(
            inner,
            span,
            structs,
            enums,
            local_type_params,
            diagnostics,
            referring_module,
            referring_imports,
            root_module,
        ),
        Type::PMap(k, v) => {
            validate_named_type_usage_in(
                k,
                span,
                structs,
                enums,
                local_type_params,
                diagnostics,
                referring_module,
                referring_imports,
                root_module,
            );
            validate_named_type_usage_in(
                v,
                span,
                structs,
                enums,
                local_type_params,
                diagnostics,
                referring_module,
                referring_imports,
                root_module,
            );
        }
        Type::Vec(inner) => validate_named_type_usage_in(
            inner,
            span,
            structs,
            enums,
            local_type_params,
            diagnostics,
            referring_module,
            referring_imports,
            root_module,
        ),
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => validate_named_type_usage_in(
            inner,
            span,
            structs,
            enums,
            local_type_params,
            diagnostics,
            referring_module,
            referring_imports,
            root_module,
        ),
        Type::LifetimeApp {
            name,
            lifetimes,
            args,
        } => {
            let def_info = structs
                .get(name)
                .map(|d| (d.lifetimes.len(), d.type_params.len()))
                .or_else(|| {
                    enums
                        .get(name)
                        .map(|d| (d.lifetimes.len(), d.type_params.len()))
                });
            match def_info {
                Some((expected_lts, expected_tys)) => {
                    if expected_lts != lifetimes.len() {
                        diagnostics.push(
                            Diagnostic::error(
                                "LST2046",
                                format!(
                                    "type '{}' expects {} lifetime argument(s) but received {}",
                                    name,
                                    expected_lts,
                                    lifetimes.len()
                                ),
                                Some(span),
                            )
                            .expected(expected_lts.to_string())
                            .actual(lifetimes.len().to_string()),
                        );
                    }
                    if expected_tys != args.len() {
                        diagnostics.push(
                            Diagnostic::error(
                                "LST2021",
                                format!(
                                    "type '{}' expects {} type argument(s) but received {}",
                                    name,
                                    expected_tys,
                                    args.len()
                                ),
                                Some(span),
                            )
                            .expected(expected_tys.to_string())
                            .actual(args.len().to_string()),
                        );
                    }
                    if expected_lts == lifetimes.len() && expected_tys == args.len() {
                        check_access(name, diagnostics);
                    }
                }
                None => {
                    diagnostics.push(Diagnostic::error(
                        "LST2011",
                        format!("unknown user-defined type '{}'", name),
                        Some(span),
                    ));
                }
            }
            for argument in args {
                validate_named_type_usage_in(
                    argument,
                    span,
                    structs,
                    enums,
                    local_type_params,
                    diagnostics,
                    referring_module,
                    referring_imports,
                    root_module,
                );
            }
        }
        Type::Assoc { base, .. } => validate_named_type_usage_in(
            base,
            span,
            structs,
            enums,
            local_type_params,
            diagnostics,
            referring_module,
            referring_imports,
            root_module,
        ),
        _ => {}
    }
}

fn infer_type_arguments(
    parameter_type: &Type,
    actual_type: &Type,
    substitutions: &mut HashMap<String, Type>,
) -> bool {
    match parameter_type {
        Type::Param(name) => {
            if let Some(existing) = substitutions.get(name).cloned() {
                if let Some(unified) = unify(&existing, actual_type) {
                    substitutions.insert(name.clone(), unified);
                    true
                } else {
                    false
                }
            } else {
                substitutions.insert(name.clone(), actual_type.clone());
                true
            }
        }
        Type::Vec(parameter_inner) => match actual_type {
            Type::Vec(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Rc(parameter_inner) => match actual_type {
            Type::Rc(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::RcMut(parameter_inner) => match actual_type {
            Type::RcMut(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Arc(parameter_inner) => match actual_type {
            Type::Arc(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::ArcMut(parameter_inner) => match actual_type {
            Type::ArcMut(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Thread(parameter_inner) => match actual_type {
            Type::Thread(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::HashMap(parameter_key, parameter_value) => match actual_type {
            Type::HashMap(actual_key, actual_value) => {
                infer_type_arguments(parameter_key, actual_key, substitutions)
                    && infer_type_arguments(parameter_value, actual_value, substitutions)
            }
            _ => false,
        },
        Type::HashSet(parameter_inner) => match actual_type {
            Type::HashSet(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::PList(parameter_inner) => match actual_type {
            Type::PList(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::PVec(parameter_inner) => match actual_type {
            Type::PVec(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::PSet(parameter_inner) => match actual_type {
            Type::PSet(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Array(parameter_inner, param_len) => match actual_type {
            Type::Array(actual_inner, actual_len) if param_len == actual_len => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Tuple(param_elems) => match actual_type {
            Type::Tuple(actual_elems) if param_elems.len() == actual_elems.len() => param_elems
                .iter()
                .zip(actual_elems.iter())
                .all(|(p, a)| infer_type_arguments(p, a, substitutions)),
            _ => false,
        },
        Type::Range(parameter_inner) => match actual_type {
            Type::Range(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Iter(parameter_inner) => match actual_type {
            Type::Iter(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Future(parameter_inner) => match actual_type {
            Type::Future(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::PMap(pk, pv) => match actual_type {
            Type::PMap(ak, av) => {
                infer_type_arguments(pk, ak, substitutions)
                    && infer_type_arguments(pv, av, substitutions)
            }
            _ => false,
        },
        Type::Assoc { .. } => true,
        Type::Fn {
            params: parameter_params,
            ret: parameter_ret,
        } => match actual_type {
            Type::Fn {
                params: actual_params,
                ret: actual_ret,
            } if parameter_params.len() == actual_params.len() => {
                parameter_params
                    .iter()
                    .zip(actual_params)
                    .all(|(parameter, actual)| {
                        infer_type_arguments(parameter, actual, substitutions)
                    })
                    && infer_type_arguments(parameter_ret, actual_ret, substitutions)
            }
            _ => false,
        },
        Type::Ref {
            mutable: parameter_mutable,
            inner: parameter_inner,
        } => match actual_type.strip_lifetimes() {
            Type::Ref {
                mutable: actual_mutable,
                inner: actual_inner,
            } if *parameter_mutable == actual_mutable => {
                infer_type_arguments(parameter_inner, &actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Lifetime {
            inner: parameter_inner,
            ..
        } => infer_type_arguments(
            parameter_inner,
            &actual_type.strip_lifetimes(),
            substitutions,
        ),
        Type::LifetimeApp {
            name: parameter_name,
            args: parameter_args,
            ..
        } => match actual_type.named_parts() {
            Some((actual_name, actual_args))
                if parameter_name == actual_name && parameter_args.len() == actual_args.len() =>
            {
                parameter_args
                    .iter()
                    .zip(actual_args)
                    .all(|(parameter, actual)| {
                        infer_type_arguments(parameter, actual, substitutions)
                    })
            }
            _ => false,
        },
        Type::Generic {
            name: parameter_name,
            args: parameter_args,
        } => match actual_type {
            Type::Generic {
                name: actual_name,
                args: actual_args,
            } if parameter_name == actual_name && parameter_args.len() == actual_args.len() => {
                parameter_args
                    .iter()
                    .zip(actual_args)
                    .all(|(parameter, actual)| {
                        infer_type_arguments(parameter, actual, substitutions)
                    })
            }
            _ => false,
        },
        _ => unify(parameter_type, actual_type).is_some(),
    }
}

fn instantiate_type_arguments(
    type_params: &[CheckedTypeParam],
    type_args: &[Type],
) -> HashMap<String, Type> {
    type_params
        .iter()
        .enumerate()
        .map(|(index, param)| {
            (
                param.name.clone(),
                type_args.get(index).cloned().unwrap_or(Type::Error),
            )
        })
        .collect()
}

fn visit_type_node(
    node: &str,
    edges: &HashMap<String, Vec<(String, Span)>>,
    states: &mut HashMap<String, u8>,
    path: &mut Vec<String>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    states.insert(node.to_owned(), 1);
    path.push(node.to_owned());
    if let Some(outgoing) = edges.get(node) {
        for (target, span) in outgoing {
            match states.get(target).copied().unwrap_or(0) {
                0 => visit_type_node(target, edges, states, path, diagnostics),
                1 => {
                    if let Some(position) = path.iter().position(|item| item == target) {
                        let mut cycle = path[position..].to_vec();
                        cycle.push(target.clone());
                        diagnostics.push(
                            Diagnostic::error(
                                "LST2018",
                                "recursive type definition has infinite size",
                                Some(*span),
                            )
                            .actual(cycle.join(" -> "))
                            .help("use (vec T) or another form of indirection for recursive data; direct infinitely nested values are impossible"),
                        );
                    }
                }
                _ => {}
            }
        }
    }
    path.pop();
    states.insert(node.to_owned(), 2);
}

/// Rows for the exhaustiveness matrix. Guards make coverage conditional —
/// a guarded arm may not fire — so guarded rows do not count toward
/// exhaustiveness at all, matching Rust's treatment.
fn unguarded_rows(arms: &[TypedMatchArm]) -> Vec<Vec<TypedPattern>> {
    arms.iter()
        .filter(|arm| arm.guard.is_none())
        .map(|arm| vec![arm.pattern.clone()])
        .collect()
}

fn patterns_are_exhaustive(
    arms: &[TypedMatchArm],
    scrutinee_type: &Type,
    enums: &HashMap<String, CheckedEnum>,
) -> bool {
    pattern_matrix_exhaustive(
        unguarded_rows(arms),
        std::slice::from_ref(scrutinee_type),
        enums,
        0,
    )
}

fn missing_pattern_witness(
    arms: &[TypedMatchArm],
    scrutinee_type: &Type,
    enums: &HashMap<String, CheckedEnum>,
) -> Option<String> {
    missing_matrix_witness(
        unguarded_rows(arms),
        std::slice::from_ref(scrutinee_type),
        enums,
        0,
    )
    .and_then(|columns| columns.first().cloned())
}

/// Expand rows whose first column is an or-pattern into one row per
/// alternative. Or-patterns in deeper columns are exposed as specialization
/// brings them to the front, so this applies at every recursion step.
fn expand_or_rows(matrix: Vec<Vec<TypedPattern>>) -> Vec<Vec<TypedPattern>> {
    let mut expanded = Vec::new();
    for row in matrix {
        match row.first() {
            Some(TypedPattern::Or { patterns, .. }) => {
                for alternative in patterns {
                    let mut next = vec![alternative.clone()];
                    next.extend(row[1..].iter().cloned());
                    expanded.push(next);
                }
            }
            _ => expanded.push(row),
        }
    }
    expanded
}

/// Specialize matrix rows matching a boolean literal constructor. Catch-all
/// rows contribute their remainder with no added columns, since the
/// constructor is nullary.
fn specialize_bool_matrix(matrix: &[Vec<TypedPattern>], value: bool) -> Vec<Vec<TypedPattern>> {
    let mut specialized_matrix = Vec::new();
    for row in matrix {
        if row.is_empty() {
            continue;
        }
        let matches = match &row[0] {
            TypedPattern::Literal {
                value: LiteralPatternValue::Bool(literal),
                ..
            } => *literal == value,
            pattern if pattern.is_catch_all() => true,
            _ => false,
        };
        if matches {
            specialized_matrix.push(row[1..].to_vec());
        }
    }
    specialized_matrix
}

fn pattern_matrix_exhaustive(
    matrix: Vec<Vec<TypedPattern>>,
    types: &[Type],
    enums: &HashMap<String, CheckedEnum>,
    depth: usize,
) -> bool {
    if depth > 64 {
        return false;
    }
    if types.is_empty() {
        return !matrix.is_empty();
    }
    // Expansion precedes the catch-all shortcut: or-patterns of bindings
    // are themselves catch-all coverage once flattened.
    let matrix = expand_or_rows(matrix);
    if matrix
        .iter()
        .any(|row| row.len() == types.len() && row.iter().all(TypedPattern::is_catch_all))
    {
        return true;
    }
    let first_type = &types[0];
    if matches!(first_type, Type::Error) {
        return true;
    }
    if let Type::Tuple(elem_tys) = first_type {
        let mut specialized_matrix = Vec::new();
        for row in &matrix {
            if row.is_empty() {
                continue;
            }
            match &row[0] {
                TypedPattern::Tuple { elements, .. } if elements.len() == elem_tys.len() => {
                    let mut next = elements.clone();
                    next.extend(row[1..].iter().cloned());
                    specialized_matrix.push(next);
                }
                p if p.is_catch_all() => {
                    let mut next = vec![
                        TypedPattern::Wildcard {
                            span: Span::default(),
                        };
                        elem_tys.len()
                    ];
                    next.extend(row[1..].iter().cloned());
                    specialized_matrix.push(next);
                }
                _ => {}
            }
        }
        let mut specialized_types = elem_tys.clone();
        specialized_types.extend(types[1..].iter().cloned());
        return pattern_matrix_exhaustive(specialized_matrix, &specialized_types, enums, depth + 1);
    }
    if let Type::Array(elem_ty, arr_len) = first_type {
        let mut specialized_matrix = Vec::new();
        for row in &matrix {
            if row.is_empty() {
                continue;
            }
            match &row[0] {
                TypedPattern::Array { elements, .. } if elements.len() == *arr_len => {
                    let mut next = elements.clone();
                    next.extend(row[1..].iter().cloned());
                    specialized_matrix.push(next);
                }
                p if p.is_catch_all() => {
                    let mut next = vec![
                        TypedPattern::Wildcard {
                            span: Span::default(),
                        };
                        *arr_len
                    ];
                    next.extend(row[1..].iter().cloned());
                    specialized_matrix.push(next);
                }
                _ => {}
            }
        }
        let mut specialized_types = vec![(**elem_ty).clone(); *arr_len];
        specialized_types.extend(types[1..].iter().cloned());
        return pattern_matrix_exhaustive(specialized_matrix, &specialized_types, enums, depth + 1);
    }
    if matches!(first_type, Type::Bool) {
        // bool is a two-constructor type: both literal values must be
        // covered for the match to be exhaustive without a catch-all.
        for value in [true, false] {
            let specialized_matrix = specialize_bool_matrix(&matrix, value);
            if !pattern_matrix_exhaustive(specialized_matrix, &types[1..], enums, depth + 1) {
                return false;
            }
        }
        return true;
    }
    let Some((enum_name, type_args)) = first_type.named_parts() else {
        return false;
    };
    let Some(enum_def) = enums.get(enum_name) else {
        return false;
    };
    let substitutions = instantiate_type_arguments(&enum_def.type_params, type_args);

    for variant in &enum_def.variants {
        let specialized_matrix = specialize_pattern_matrix(&matrix, enum_name, variant);
        let mut specialized_types = variant
            .fields
            .iter()
            .map(|field| substitute_type(&field.ty, &substitutions))
            .collect::<Vec<_>>();
        specialized_types.extend(types[1..].iter().cloned());
        if !pattern_matrix_exhaustive(specialized_matrix, &specialized_types, enums, depth + 1) {
            return false;
        }
    }
    true
}

fn missing_matrix_witness(
    matrix: Vec<Vec<TypedPattern>>,
    types: &[Type],
    enums: &HashMap<String, CheckedEnum>,
    depth: usize,
) -> Option<Vec<String>> {
    if depth > 64 {
        return None;
    }
    if types.is_empty() {
        return if matrix.is_empty() {
            Some(Vec::new())
        } else {
            None
        };
    }
    let matrix = expand_or_rows(matrix);
    if matrix
        .iter()
        .any(|row| row.len() == types.len() && row.iter().all(TypedPattern::is_catch_all))
    {
        return None;
    }
    let first_type = &types[0];
    if matches!(first_type, Type::Error) {
        return None;
    }
    if matches!(first_type, Type::Bool) {
        for value in [true, false] {
            let specialized_matrix = specialize_bool_matrix(&matrix, value);
            if let Some(witness_columns) =
                missing_matrix_witness(specialized_matrix, &types[1..], enums, depth + 1)
            {
                let mut columns = vec![value.to_string()];
                columns.extend(witness_columns);
                return Some(columns);
            }
        }
        return None;
    }
    let Some((enum_name, type_args)) = first_type.named_parts() else {
        return Some(vec!["_".to_owned()]);
    };
    let enum_def = enums.get(enum_name)?;
    let substitutions = instantiate_type_arguments(&enum_def.type_params, type_args);

    for variant in &enum_def.variants {
        let specialized_matrix = specialize_pattern_matrix(&matrix, enum_name, variant);
        let mut specialized_types = variant
            .fields
            .iter()
            .map(|field| substitute_type(&field.ty, &substitutions))
            .collect::<Vec<_>>();
        specialized_types.extend(types[1..].iter().cloned());
        if let Some(witness_columns) =
            missing_matrix_witness(specialized_matrix, &specialized_types, enums, depth + 1)
        {
            let field_count = variant.fields.len();
            if witness_columns.len() < field_count {
                continue;
            }
            let rest_columns = witness_columns[field_count..].to_vec();
            let field_columns = &witness_columns[..field_count];
            let constructor = if field_columns.is_empty() {
                format!("({})", variant.name)
            } else {
                format!("({} {})", variant.name, field_columns.join(" "))
            };
            let mut result = vec![constructor];
            result.extend(rest_columns);
            return Some(result);
        }
    }
    None
}

/// Variant constructors appearing anywhere in a pattern, including inside
/// or-alternatives, for missing-variant reporting.
fn represented_variants(pattern: &TypedPattern) -> Vec<String> {
    match pattern {
        TypedPattern::Variant {
            variant, fields, ..
        } => {
            let mut names = vec![variant.clone()];
            for field in fields {
                names.extend(represented_variants(field));
            }
            names
        }
        TypedPattern::Or { patterns, .. } => {
            patterns.iter().flat_map(represented_variants).collect()
        }
        _ => Vec::new(),
    }
}

fn specialize_pattern_matrix(
    matrix: &[Vec<TypedPattern>],
    enum_name: &str,
    variant: &CheckedVariant,
) -> Vec<Vec<TypedPattern>> {
    let mut specialized_matrix = Vec::new();
    for row in matrix {
        if row.is_empty() {
            continue;
        }
        let specialized = match &row[0] {
            TypedPattern::Variant {
                enum_name: pattern_enum,
                variant: pattern_variant,
                fields,
                named_fields,
                rest,
                ..
            } if pattern_enum == enum_name && pattern_variant == &variant.name => {
                let mut next = if !named_fields.is_empty() || *rest {
                    variant
                        .fields
                        .iter()
                        .map(|vf| {
                            vf.name
                                .as_ref()
                                .and_then(|fname| {
                                    named_fields
                                        .iter()
                                        .position(|nf| nf == fname)
                                        .and_then(|idx| fields.get(idx).cloned())
                                })
                                .unwrap_or(TypedPattern::Wildcard {
                                    span: Span::default(),
                                })
                        })
                        .collect()
                } else {
                    fields.clone()
                };
                next.extend(row[1..].iter().cloned());
                Some(next)
            }
            pattern if pattern.is_catch_all() => {
                let mut next = vec![
                    TypedPattern::Wildcard {
                        span: Span::default(),
                    };
                    variant.fields.len()
                ];
                next.extend(row[1..].iter().cloned());
                Some(next)
            }
            _ => None,
        };
        if let Some(specialized) = specialized {
            specialized_matrix.push(specialized);
        }
    }
    specialized_matrix
}

fn numeric_unify(left: &Type, right: &Type) -> Option<Type> {
    let unified = unify(left, right)?;
    if unified.is_numeric() || unified.is_infer_numeric() || unified == Type::Error {
        Some(unified)
    } else {
        None
    }
}

fn unify_or_report(
    diagnostics: &mut Vec<Diagnostic>,
    actual: &Type,
    expected: &Type,
    span: Span,
    context: &str,
) -> bool {
    if matches!(actual, Type::Error) || matches!(expected, Type::Error) {
        return true;
    }
    // Unification is a join, but these call sites are directional coercion
    // boundaries. The join must land exactly on the expected type; otherwise
    // the symmetric rule would incorrectly accept the reverse direction of a
    // one-way coercion (for example owned string where str is expected).
    // Explicit lifetimes erase at shape boundaries; rustc enforces them on
    // the generated Rust.
    let actual_shape = actual.strip_lifetimes();
    let expected_shape = expected.strip_lifetimes();
    if unify(&actual_shape, &expected_shape).is_some_and(|joined| joined == expected_shape) {
        true
    } else {
        diagnostics.push(
            Diagnostic::error(
                "LST3004",
                format!("type mismatch in {}", context),
                Some(span),
            )
            .expected(expected.to_string())
            .actual(actual.to_string()),
        );
        false
    }
}

fn vector_element_type(ty: &Type) -> Option<Type> {
    match ty {
        Type::Vec(inner) => Some((**inner).clone()),
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => vector_element_type(inner),
        _ => None,
    }
}

/// Key and value types of a hashmap behind any reference layers. Method-call
/// emission auto-derefs receivers, so lookup and mutation forms alike can
/// peel uniformly; mutability validation happens separately at each form.
fn hashmap_parts(ty: &Type) -> Option<(Type, Type)> {
    match ty {
        Type::HashMap(key, value) => Some(((**key).clone(), (**value).clone())),
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => hashmap_parts(inner),
        _ => None,
    }
}

fn hashset_element(ty: &Type) -> Option<Type> {
    match ty {
        Type::HashSet(inner) => Some((**inner).clone()),
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => hashset_element(inner),
        _ => None,
    }
}

fn iteration_item_type(ty: &Type) -> Option<Type> {
    match ty {
        Type::Vec(inner) | Type::Array(inner, _) => Some((**inner).clone()),
        Type::Range(inner) | Type::Iter(inner) => Some((**inner).clone()),
        Type::HashMap(key, value) => Some(Type::Generic {
            name: "Pair".to_owned(),
            args: vec![(**key).clone(), (**value).clone()],
        }),
        Type::HashSet(inner) => Some((**inner).clone()),
        Type::Ref { mutable, inner } => match &**inner {
            Type::Vec(element) | Type::Array(element, _) => Some(Type::Ref {
                mutable: *mutable,
                inner: Box::new((**element).clone()),
            }),
            // Keys are always shared borrows — mutating a key in place
            // would corrupt the table's hashing invariants, so even
            // iter_mut yields &K. Values follow the iterable's mutability.
            Type::HashMap(key, value) => Some(Type::Generic {
                name: "Pair".to_owned(),
                args: vec![
                    Type::Ref {
                        mutable: false,
                        inner: Box::new((**key).clone()),
                    },
                    Type::Ref {
                        mutable: *mutable,
                        inner: Box::new((**value).clone()),
                    },
                ],
            }),
            // HashSet has no iter_mut in Rust for the same reason; a
            // mutable set reference is deliberately not iterable rather
            // than silently downgraded.
            Type::HashSet(element) if !mutable => Some(Type::Ref {
                mutable: false,
                inner: Box::new((**element).clone()),
            }),
            _ => None,
        },
        _ => None,
    }
}

fn is_sequence_like(ty: &Type) -> bool {
    match ty {
        Type::Vec(_)
        | Type::Array(..)
        | Type::Str
        | Type::String
        | Type::HashMap(..)
        | Type::HashSet(_) => true,
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => is_sequence_like(inner),
        _ => false,
    }
}

fn peel_references(ty: &Type) -> Type {
    match ty {
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => peel_references(inner),
        other => other.clone(),
    }
}

/// Peel every read-transparent indirection layer — references and shared
/// ownership alike. Read paths (field access) treat both uniformly because
/// Rust autoderef does; ownership-sensitive paths keep using peel_references,
/// which deliberately stops at rc since an rc is an owned value, not a borrow.
fn peel_read_indirections(ty: &Type) -> Type {
    match ty {
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => peel_read_indirections(inner),
        Type::Rc(inner) => peel_read_indirections(inner),
        Type::Arc(inner) => peel_read_indirections(inner),
        other => other.clone(),
    }
}

fn rc_mut_inner(ty: &Type) -> Option<Type> {
    match ty {
        Type::RcMut(inner) => Some((**inner).clone()),
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => rc_mut_inner(inner),
        _ => None,
    }
}

fn arc_mut_inner(ty: &Type) -> Option<Type> {
    match ty {
        Type::ArcMut(inner) => Some((**inner).clone()),
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => arc_mut_inner(inner),
        _ => None,
    }
}

/// Replace bare `Self` symbols with the implementing type's simple name
/// across an impl item syntax tree.
fn substitute_self_expr(expr: &Expr, type_simple: &str) -> Expr {
    match &expr.kind {
        crate::ast::ExprKind::Symbol(symbol) if symbol == "Self" => {
            Expr::symbol(type_simple, expr.span)
        }
        crate::ast::ExprKind::List(items) => Expr::new(
            crate::ast::ExprKind::List(
                items
                    .iter()
                    .map(|item| substitute_self_expr(item, type_simple))
                    .collect(),
            ),
            expr.span,
        ),
        _ => expr.clone(),
    }
}

/// Substitute the trait `Self` type parameter with a concrete type,
/// recursively through composite types.
fn substitute_self(ty: &Type, concrete: &Type) -> Type {
    match ty {
        Type::Param(name) if name == "Self" => concrete.clone(),
        Type::Vec(inner) => Type::Vec(Box::new(substitute_self(inner, concrete))),
        Type::Rc(inner) => Type::Rc(Box::new(substitute_self(inner, concrete))),
        Type::RcMut(inner) => Type::RcMut(Box::new(substitute_self(inner, concrete))),
        Type::Arc(inner) => Type::Arc(Box::new(substitute_self(inner, concrete))),
        Type::ArcMut(inner) => Type::ArcMut(Box::new(substitute_self(inner, concrete))),
        Type::Thread(inner) => Type::Thread(Box::new(substitute_self(inner, concrete))),
        Type::HashMap(key, value) => Type::HashMap(
            Box::new(substitute_self(key, concrete)),
            Box::new(substitute_self(value, concrete)),
        ),
        Type::HashSet(inner) => Type::HashSet(Box::new(substitute_self(inner, concrete))),
        Type::PList(inner) => Type::PList(Box::new(substitute_self(inner, concrete))),
        Type::PVec(inner) => Type::PVec(Box::new(substitute_self(inner, concrete))),
        Type::PSet(inner) => Type::PSet(Box::new(substitute_self(inner, concrete))),
        Type::Array(inner, len) => Type::Array(Box::new(substitute_self(inner, concrete)), *len),
        Type::Tuple(elems) => {
            Type::Tuple(elems.iter().map(|e| substitute_self(e, concrete)).collect())
        }
        Type::Iter(inner) => Type::Iter(Box::new(substitute_self(inner, concrete))),
        Type::Future(inner) => Type::Future(Box::new(substitute_self(inner, concrete))),
        Type::PMap(k, v) => Type::PMap(
            Box::new(substitute_self(k, concrete)),
            Box::new(substitute_self(v, concrete)),
        ),
        Type::Ref { mutable, inner } => Type::Ref {
            mutable: *mutable,
            inner: Box::new(substitute_self(inner, concrete)),
        },
        Type::Lifetime { lifetime, inner } => Type::Lifetime {
            lifetime: lifetime.clone(),
            inner: Box::new(substitute_self(inner, concrete)),
        },
        Type::LifetimeApp {
            name,
            lifetimes,
            args,
        } => Type::LifetimeApp {
            name: name.clone(),
            lifetimes: lifetimes.clone(),
            args: args
                .iter()
                .map(|arg| substitute_self(arg, concrete))
                .collect(),
        },
        Type::Generic { name, args } => Type::Generic {
            name: name.clone(),
            args: args
                .iter()
                .map(|arg| substitute_self(arg, concrete))
                .collect(),
        },
        Type::Assoc {
            base,
            trait_key,
            name,
        } => Type::Assoc {
            base: Box::new(substitute_self(base, concrete)),
            trait_key: trait_key.clone(),
            name: name.clone(),
        },
        Type::Fn { params, ret } => Type::Fn {
            params: params
                .iter()
                .map(|param| substitute_self(param, concrete))
                .collect(),
            ret: Box::new(substitute_self(ret, concrete)),
        },
        other => other.clone(),
    }
}

fn force_type(expression: &mut TypedExpr, target: &Type) {
    if matches!(expression.ty, Type::InferInt) && target.is_integer()
        || matches!(expression.ty, Type::InferFloat) && target.is_float()
    {
        expression.ty = target.clone();
    }
    // Composite types rewritten through the strict join carry no value-level
    // coercion: the only permitted differences are inference atoms (never,
    // infer-int/float) resolving to their pinned types. Emission positions
    // that render the outer type — thread payload annotations, container
    // instantiations — must see the joined type, not the local inference.
    if expression.ty != *target
        && crate::types::unify_strict(&expression.ty, target)
            .is_some_and(|joined| joined == *target)
    {
        expression.ty = target.clone();
    }
    // References to strings borrow into string-slice positions at every
    // type-driven boundary. This direction is free; the source borrow stays
    // explicit at the call site because the owned string itself does not
    // coerce. str-to-string below remains the allocating opposite direction.
    let target_shape = target.strip_lifetimes();
    let expr_shape = expression.ty.strip_lifetimes();
    if matches!(target_shape, Type::Str)
        && (crate::types::reference_to_string(&expression.ty)
            || crate::types::reference_to_str(&expression.ty))
    {
        let span = expression.span;
        let inner = std::mem::replace(expression, TypedExpr::error(span));
        expression.kind = TypedExprKind::StrBorrowCoerce {
            expr: Box::new(inner),
        };
        expression.ty = Type::Str;
        return;
    }
    // Borrowed strings coerce into owned positions at every type-driven
    // boundary; force_type is the funnel those boundaries already use.
    if matches!(expr_shape, Type::Str) && matches!(target_shape, Type::String) {
        let span = expression.span;
        let inner = std::mem::replace(expression, TypedExpr::error(span));
        expression.kind = TypedExprKind::StringCoerce {
            expr: Box::new(inner),
        };
        expression.ty = Type::String;
        return;
    }
    match &mut expression.kind {
        TypedExprKind::Binary { op, left, right } => {
            if matches!(
                op,
                BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem
            ) && target.is_numeric()
            {
                force_type(left, target);
                force_type(right, target);
            }
        }
        TypedExprKind::UnaryMinus(inner) | TypedExprKind::Sqrt(inner) => {
            if target.is_numeric() {
                force_type(inner, target);
            }
        }
        TypedExprKind::If {
            then_branch,
            else_branch,
            ..
        } => {
            force_type(then_branch, target);
            force_type(else_branch, target);
        }
        TypedExprKind::Do(items) => {
            if let Some(last) = items.last_mut() {
                force_type(last, target);
            }
        }
        TypedExprKind::Let { body, .. } | TypedExprKind::Letrec { body, .. } => {
            force_type(body, target)
        }
        TypedExprKind::Match { arms, .. } => {
            for arm in arms {
                force_type(&mut arm.body, target);
            }
        }
        TypedExprKind::Closure { body, .. } => {
            if let Type::Fn { ret, .. } = target {
                force_type(body, ret);
            }
        }
        _ => {}
    }
}

fn default_inference(expression: &mut TypedExpr) {
    if matches!(expression.ty, Type::InferInt) {
        expression.ty = Type::I64;
    } else if matches!(expression.ty, Type::InferFloat) {
        expression.ty = Type::F64;
    }
    match &mut expression.kind {
        TypedExprKind::Integer(_)
        | TypedExprKind::Float(_)
        | TypedExprKind::Bool(_)
        | TypedExprKind::Char(_)
        | TypedExprKind::String(_)
        | TypedExprKind::IncludeStr(_)
        | TypedExprKind::IncludeBytes(_)
        | TypedExprKind::SizeOf(_)
        | TypedExprKind::AlignOf(_)
        | TypedExprKind::Pass
        | TypedExprKind::Variable(_)
        | TypedExprKind::Const(_)
        | TypedExprKind::FnValue { .. }
        | TypedExprKind::Break
        | TypedExprKind::Continue => {}
        TypedExprKind::Yield(inner)
        | TypedExprKind::GenNext(inner)
        | TypedExprKind::Await(inner)
        | TypedExprKind::SpawnLocal(inner)
        | TypedExprKind::BlockOn(inner) => {
            default_inference(inner);
        }
        TypedExprKind::Math { args, .. } | TypedExprKind::CollOp { args, .. } => {
            for arg in args {
                default_inference(arg);
            }
        }
        TypedExprKind::ArrayLiteral { elements, .. } => {
            for elem in elements {
                default_inference(elem);
            }
        }
        TypedExprKind::ArrayRepeat { value, .. } => default_inference(value),
        TypedExprKind::ArrayLen(arr)
        | TypedExprKind::ArrayToVec(arr)
        | TypedExprKind::ToLeBytes(arr) => default_inference(arr),
        TypedExprKind::ArrayGet { array, index } => {
            default_inference(array);
            default_inference(index);
        }
        TypedExprKind::ArraySet {
            array,
            index,
            value,
        } => {
            default_inference(array);
            default_inference(index);
            default_inference(value);
        }
        TypedExprKind::WithRestarts {
            max_retries,
            action,
            handler,
        } => {
            default_inference(max_retries);
            default_inference(action);
            default_inference(handler);
        }
        TypedExprKind::OrRecover { result, handler } => {
            default_inference(result);
            default_inference(handler);
        }
        TypedExprKind::CondErr { kind, message } => {
            default_inference(kind);
            default_inference(message);
        }
        TypedExprKind::NumericTower { args, .. }
        | TypedExprKind::SExprOp { args, .. }
        | TypedExprKind::Persistent { args, .. }
        | TypedExprKind::Prop { args, .. } => {
            for arg in args {
                default_inference(arg);
            }
        }
        TypedExprKind::SExprQuote(tmpl) => default_sexpr_template(tmpl),
        TypedExprKind::DynamicWind {
            before,
            thunk,
            after,
        } => {
            default_inference(before);
            default_inference(thunk);
            default_inference(after);
        }
        TypedExprKind::UnwindProtect { body, cleanup } => {
            default_inference(body);
            default_inference(cleanup);
        }
        TypedExprKind::Do(items) => {
            for item in items {
                default_inference(item);
            }
        }
        TypedExprKind::Let { bindings, body } => {
            for binding in bindings {
                default_inference(&mut binding.value);
            }
            default_inference(body);
        }
        TypedExprKind::Letrec { bindings, body, .. } => {
            for binding in bindings {
                default_inference(&mut binding.body);
            }
            default_inference(body);
        }
        TypedExprKind::LetrecCall { args, .. } => {
            for argument in args {
                default_inference(argument);
            }
        }
        TypedExprKind::Assign { target, value } => {
            default_inference(target);
            default_inference(value);
        }
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            default_inference(condition);
            default_inference(then_branch);
            default_inference(else_branch);
        }
        TypedExprKind::While { condition, body } => {
            default_inference(condition);
            default_inference(body);
        }
        TypedExprKind::For { iterable, body, .. } => {
            default_inference(iterable);
            default_inference(body);
        }
        TypedExprKind::Return(value) => {
            if let Some(value) = value {
                default_inference(value);
            }
        }
        TypedExprKind::Try {
            operand, map_err, ..
        } => {
            default_inference(operand);
            if let Some(mapper) = map_err {
                default_inference(mapper);
            }
        }
        TypedExprKind::ResultCombinator {
            result, operand, ..
        } => {
            default_inference(result);
            if let Some(operand) = operand {
                default_inference(operand);
            }
        }
        TypedExprKind::Call { args, .. } => {
            for argument in args {
                default_inference(argument);
            }
        }
        TypedExprKind::Binary { left, right, .. } => {
            default_inference(left);
            default_inference(right);
        }
        TypedExprKind::UnaryMinus(inner)
        | TypedExprKind::Not(inner)
        | TypedExprKind::Len(inner)
        | TypedExprKind::Deref(inner)
        | TypedExprKind::Clone(inner)
        | TypedExprKind::ToString(inner)
        | TypedExprKind::Assert(inner)
        | TypedExprKind::Panic(inner)
        | TypedExprKind::Sqrt(inner) => default_inference(inner),
        TypedExprKind::Vector { elements, .. } => {
            for element in elements {
                default_inference(element);
            }
        }
        TypedExprKind::Index { vector, index }
        | TypedExprKind::IndexRef { vector, index }
        | TypedExprKind::IndexMut { vector, index } => {
            default_inference(vector);
            default_inference(index);
        }
        TypedExprKind::Pop { vector } => {
            default_inference(vector);
        }
        TypedExprKind::Builtin { args, .. } => {
            for argument in args {
                default_inference(argument);
            }
        }
        TypedExprKind::Swap {
            vector,
            first,
            second,
        } => {
            default_inference(vector);
            default_inference(first);
            default_inference(second);
        }
        TypedExprKind::Cmp { left, right } => {
            default_inference(left);
            default_inference(right);
        }
        TypedExprKind::Sort { vector } => {
            default_inference(vector);
        }
        TypedExprKind::SortBy { vector, comparator } => {
            default_inference(vector);
            default_inference(comparator);
        }
        TypedExprKind::ArcNew(inner) | TypedExprKind::ArcMutNew(inner) => {
            default_inference(inner);
        }
        TypedExprKind::ArcMutSet { cell, value } => {
            default_inference(cell);
            default_inference(value);
        }
        TypedExprKind::ArcMutWith { cell, callback } => {
            default_inference(cell);
            default_inference(callback);
        }
        TypedExprKind::ThreadSpawn(closure) => {
            default_inference(closure);
        }
        TypedExprKind::ThreadJoin(handle) | TypedExprKind::ThreadFinished(handle) => {
            default_inference(handle);
        }
        TypedExprKind::Stream {
            handle, operand, ..
        } => {
            default_inference(handle);
            if let Some(operand) = operand {
                default_inference(operand);
            }
        }
        TypedExprKind::Range { lo, hi } => {
            default_inference(lo);
            default_inference(hi);
        }
        TypedExprKind::IndexCoerce { expr } => {
            default_inference(expr);
        }
        TypedExprKind::StringCoerce { expr } | TypedExprKind::StrBorrowCoerce { expr } => {
            default_inference(expr);
        }
        TypedExprKind::RcNew(inner) | TypedExprKind::RcMutNew(inner) => {
            default_inference(inner);
        }
        TypedExprKind::RcMutSet { cell, value } => {
            default_inference(cell);
            default_inference(value);
        }
        TypedExprKind::RcMutWith { cell, callback, .. } => {
            default_inference(cell);
            default_inference(callback);
        }
        TypedExprKind::HashMapNew | TypedExprKind::HashSetNew => {}
        TypedExprKind::MapInsert { map, key, value } => {
            default_inference(map);
            default_inference(key);
            default_inference(value);
        }
        TypedExprKind::MapGet { map, key, .. }
        | TypedExprKind::MapRemove { map, key }
        | TypedExprKind::MapContains { map, key } => {
            default_inference(map);
            default_inference(key);
        }
        TypedExprKind::SetInsert { set, element } | TypedExprKind::SetRemove { set, element } => {
            default_inference(set);
            default_inference(element);
        }
        TypedExprKind::Push { vector, value } => {
            default_inference(vector);
            default_inference(value);
        }
        TypedExprKind::Make { fields, base, .. } => {
            for (_, value) in fields {
                default_inference(value);
            }
            if let Some(base) = base {
                default_inference(base);
            }
        }
        TypedExprKind::TupleLiteral(elements) => {
            for elem in elements {
                default_inference(elem);
            }
        }
        TypedExprKind::TupleGet { tuple, .. } => default_inference(tuple),
        TypedExprKind::MakeEnum { args, .. } => {
            for value in args {
                default_inference(value);
            }
        }
        TypedExprKind::Match { scrutinee, arms } => {
            default_inference(scrutinee);
            for arm in arms {
                default_inference(&mut arm.body);
            }
        }
        TypedExprKind::Field { base, .. } => default_inference(base),
        TypedExprKind::Ref { base, .. } => default_inference(base),
        TypedExprKind::Cast { base, .. } => default_inference(base),
        TypedExprKind::Format { args, .. } => {
            for argument in args {
                default_inference(argument);
            }
        }
        TypedExprKind::Print { expr, .. } => default_inference(expr),
        TypedExprKind::Closure { body, .. } => default_inference(body),
        TypedExprKind::BoxClosure(inner) => default_inference(inner),
        TypedExprKind::ClosureCall { callee, args } => {
            default_inference(callee);
            for argument in args {
                default_inference(argument);
            }
        }
    }
}

fn determine_capture_mode(var_info: &VarInfo, mutated: bool) -> CaptureMode {
    let stripped = var_info.ty.strip_lifetimes();
    if matches!(stripped, Type::Ref { mutable: true, .. }) && !var_info.mutable {
        return CaptureMode::ReborrowMut;
    }
    if mutated {
        return CaptureMode::MutRef;
    }
    if matches!(stripped, Type::Fn { .. }) && !var_info.fn_boxed {
        return CaptureMode::FnRef;
    }
    if matches!(
        stripped,
        Type::Bool
            | Type::Char
            | Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::I128
            | Type::Isize
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::U128
            | Type::Usize
            | Type::F32
            | Type::F64
            | Type::Unit
            | Type::Str
            | Type::Ref { mutable: false, .. }
    ) {
        CaptureMode::ByValue
    } else {
        CaptureMode::SharedRef
    }
}

struct CaptureCtx<'a> {
    current_letrec_id: usize,
    outer_locals_by_id: &'a HashMap<usize, (String, VarInfo)>,
    outer_locals_by_name: &'a HashMap<String, usize>,
    outer_letrec_captures: &'a HashMap<(usize, usize), Vec<LetrecCapture>>,
    captures: &'a mut HashMap<usize, bool>,
    sibling_deps: &'a mut HashSet<usize>,
}

fn record_capture(var_id: usize, mutated: bool, ctx: &mut CaptureCtx<'_>) {
    if !ctx.outer_locals_by_id.contains_key(&var_id) {
        return;
    }
    let entry = ctx.captures.entry(var_id).or_insert(false);
    if mutated {
        *entry = true;
    }
}

fn mark_place_mut(expr: &TypedExpr, local_scope: &HashSet<String>, ctx: &mut CaptureCtx<'_>) {
    match &expr.kind {
        TypedExprKind::Variable(name) => {
            if !local_scope.contains(name)
                && let Some(&var_id) = ctx.outer_locals_by_name.get(name)
            {
                record_capture(var_id, true, ctx);
            }
        }
        TypedExprKind::Field { base, .. } | TypedExprKind::Deref(base) => {
            mark_place_mut(base, local_scope, ctx);
        }
        TypedExprKind::Index { vector, index }
        | TypedExprKind::IndexRef { vector, index }
        | TypedExprKind::IndexMut { vector, index } => {
            mark_place_mut(vector, local_scope, ctx);
            walk_expr_captures(index, local_scope, ctx);
        }
        _ => walk_expr_captures(expr, local_scope, ctx),
    }
}

fn collect_pattern_binding_names(pattern: &TypedPattern, out: &mut Vec<String>) {
    match pattern {
        TypedPattern::Binding(binding) => out.push(binding.name.clone()),
        TypedPattern::Variant { fields, .. } => {
            for field in fields {
                collect_pattern_binding_names(field, out);
            }
        }
        TypedPattern::Struct { fields, .. } => {
            for (_, field) in fields {
                collect_pattern_binding_names(field, out);
            }
        }
        TypedPattern::Tuple { elements, .. } | TypedPattern::Array { elements, .. } => {
            for elem in elements {
                collect_pattern_binding_names(elem, out);
            }
        }
        TypedPattern::Range { .. } => {}
        TypedPattern::Or { patterns, .. } => {
            for alt in patterns {
                collect_pattern_binding_names(alt, out);
            }
        }
        TypedPattern::Wildcard { .. } | TypedPattern::Literal { .. } => {}
    }
}

fn walk_expr_captures(expr: &TypedExpr, local_scope: &HashSet<String>, ctx: &mut CaptureCtx<'_>) {
    match &expr.kind {
        TypedExprKind::Integer(_)
        | TypedExprKind::Float(_)
        | TypedExprKind::Bool(_)
        | TypedExprKind::Char(_)
        | TypedExprKind::String(_)
        | TypedExprKind::Pass
        | TypedExprKind::IncludeStr(_)
        | TypedExprKind::IncludeBytes(_)
        | TypedExprKind::SizeOf(_)
        | TypedExprKind::AlignOf(_)
        | TypedExprKind::Break
        | TypedExprKind::Continue
        | TypedExprKind::HashMapNew
        | TypedExprKind::HashSetNew
        | TypedExprKind::Const(_)
        | TypedExprKind::FnValue { .. } => {}
        TypedExprKind::Yield(inner)
        | TypedExprKind::GenNext(inner)
        | TypedExprKind::Await(inner)
        | TypedExprKind::SpawnLocal(inner)
        | TypedExprKind::BlockOn(inner) => {
            walk_expr_captures(inner, local_scope, ctx);
        }
        TypedExprKind::Math { args, .. } => {
            for arg in args {
                walk_expr_captures(arg, local_scope, ctx);
            }
        }
        TypedExprKind::CollOp { op, args, .. } => {
            if op.mutates_first_arg() && !args.is_empty() {
                mark_place_mut(&args[0], local_scope, ctx);
                for arg in &args[1..] {
                    walk_expr_captures(arg, local_scope, ctx);
                }
            } else {
                for arg in args {
                    walk_expr_captures(arg, local_scope, ctx);
                }
            }
        }
        TypedExprKind::ArrayLiteral { elements, .. } => {
            for elem in elements {
                walk_expr_captures(elem, local_scope, ctx);
            }
        }
        TypedExprKind::ArrayRepeat { value, .. } => {
            walk_expr_captures(value, local_scope, ctx);
        }
        TypedExprKind::ArrayLen(arr)
        | TypedExprKind::ArrayToVec(arr)
        | TypedExprKind::ToLeBytes(arr) => {
            walk_expr_captures(arr, local_scope, ctx);
        }
        TypedExprKind::ArrayGet { array, index } => {
            walk_expr_captures(array, local_scope, ctx);
            walk_expr_captures(index, local_scope, ctx);
        }
        TypedExprKind::ArraySet {
            array,
            index,
            value,
        } => {
            walk_expr_captures(array, local_scope, ctx);
            walk_expr_captures(index, local_scope, ctx);
            walk_expr_captures(value, local_scope, ctx);
        }
        TypedExprKind::WithRestarts {
            max_retries,
            action,
            handler,
        } => {
            walk_expr_captures(max_retries, local_scope, ctx);
            walk_expr_captures(action, local_scope, ctx);
            walk_expr_captures(handler, local_scope, ctx);
        }
        TypedExprKind::OrRecover { result, handler } => {
            walk_expr_captures(result, local_scope, ctx);
            walk_expr_captures(handler, local_scope, ctx);
        }
        TypedExprKind::CondErr { kind, message } => {
            walk_expr_captures(kind, local_scope, ctx);
            walk_expr_captures(message, local_scope, ctx);
        }
        TypedExprKind::NumericTower { args, .. }
        | TypedExprKind::SExprOp { args, .. }
        | TypedExprKind::Persistent { args, .. }
        | TypedExprKind::Prop { args, .. } => {
            for arg in args {
                walk_expr_captures(arg, local_scope, ctx);
            }
        }
        TypedExprKind::SExprQuote(tmpl) => walk_sexpr_template_captures(tmpl, local_scope, ctx),
        TypedExprKind::DynamicWind {
            before,
            thunk,
            after,
        } => {
            walk_expr_captures(before, local_scope, ctx);
            walk_expr_captures(thunk, local_scope, ctx);
            walk_expr_captures(after, local_scope, ctx);
        }
        TypedExprKind::UnwindProtect { body, cleanup } => {
            walk_expr_captures(body, local_scope, ctx);
            walk_expr_captures(cleanup, local_scope, ctx);
        }
        TypedExprKind::Variable(name) => {
            if !local_scope.contains(name)
                && let Some(&var_id) = ctx.outer_locals_by_name.get(name)
            {
                record_capture(var_id, false, ctx);
            }
        }
        TypedExprKind::Do(items) => {
            for item in items {
                walk_expr_captures(item, local_scope, ctx);
            }
        }
        TypedExprKind::Let { bindings, body } => {
            let mut inner = local_scope.clone();
            for binding in bindings {
                walk_expr_captures(&binding.value, &inner, ctx);
                inner.insert(binding.name.clone());
            }
            walk_expr_captures(body, &inner, ctx);
        }
        TypedExprKind::Letrec { bindings, body, .. } => {
            for binding in bindings {
                for cap in &binding.captures {
                    record_capture(cap.var_id, matches!(cap.mode, CaptureMode::MutRef), ctx);
                }
            }
            walk_expr_captures(body, local_scope, ctx);
        }
        TypedExprKind::LetrecCall {
            letrec_id,
            binding_index,
            args,
            ..
        } => {
            for arg in args {
                walk_expr_captures(arg, local_scope, ctx);
            }
            if *letrec_id == ctx.current_letrec_id {
                ctx.sibling_deps.insert(*binding_index);
            } else if let Some(outer_caps) =
                ctx.outer_letrec_captures.get(&(*letrec_id, *binding_index))
            {
                for cap in outer_caps {
                    record_capture(cap.var_id, matches!(cap.mode, CaptureMode::MutRef), ctx);
                }
            }
        }
        TypedExprKind::Assign { target, value } => {
            mark_place_mut(target, local_scope, ctx);
            walk_expr_captures(value, local_scope, ctx);
        }
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            walk_expr_captures(condition, local_scope, ctx);
            walk_expr_captures(then_branch, local_scope, ctx);
            walk_expr_captures(else_branch, local_scope, ctx);
        }
        TypedExprKind::While { condition, body } => {
            walk_expr_captures(condition, local_scope, ctx);
            walk_expr_captures(body, local_scope, ctx);
        }
        TypedExprKind::For {
            binding,
            iterable,
            body,
            ..
        } => {
            walk_expr_captures(iterable, local_scope, ctx);
            let mut inner = local_scope.clone();
            inner.insert(binding.clone());
            walk_expr_captures(body, &inner, ctx);
        }
        TypedExprKind::Return(value) => {
            if let Some(value) = value {
                walk_expr_captures(value, local_scope, ctx);
            }
        }
        TypedExprKind::Try {
            operand, map_err, ..
        } => {
            walk_expr_captures(operand, local_scope, ctx);
            if let Some(mapper) = map_err {
                walk_expr_captures(mapper, local_scope, ctx);
            }
        }
        TypedExprKind::ResultCombinator {
            result, operand, ..
        } => {
            walk_expr_captures(result, local_scope, ctx);
            if let Some(operand) = operand {
                walk_expr_captures(operand, local_scope, ctx);
            }
        }
        TypedExprKind::Call { args, .. }
        | TypedExprKind::Builtin { args, .. }
        | TypedExprKind::Format { args, .. }
        | TypedExprKind::MakeEnum { args, .. } => {
            for arg in args {
                walk_expr_captures(arg, local_scope, ctx);
            }
        }
        TypedExprKind::Binary { left, right, .. }
        | TypedExprKind::Index {
            vector: left,
            index: right,
        }
        | TypedExprKind::IndexRef {
            vector: left,
            index: right,
        }
        | TypedExprKind::IndexMut {
            vector: left,
            index: right,
        }
        | TypedExprKind::Cmp { left, right }
        | TypedExprKind::Range {
            lo: left,
            hi: right,
        }
        | TypedExprKind::RcMutSet {
            cell: left,
            value: right,
        }
        | TypedExprKind::RcMutWith {
            cell: left,
            callback: right,
            ..
        }
        | TypedExprKind::ArcMutSet {
            cell: left,
            value: right,
        }
        | TypedExprKind::ArcMutWith {
            cell: left,
            callback: right,
        } => {
            walk_expr_captures(left, local_scope, ctx);
            walk_expr_captures(right, local_scope, ctx);
        }
        TypedExprKind::UnaryMinus(inner)
        | TypedExprKind::Not(inner)
        | TypedExprKind::Len(inner)
        | TypedExprKind::Deref(inner)
        | TypedExprKind::Clone(inner)
        | TypedExprKind::ToString(inner)
        | TypedExprKind::Assert(inner)
        | TypedExprKind::Panic(inner)
        | TypedExprKind::Sqrt(inner)
        | TypedExprKind::IndexCoerce { expr: inner }
        | TypedExprKind::StringCoerce { expr: inner }
        | TypedExprKind::StrBorrowCoerce { expr: inner }
        | TypedExprKind::RcNew(inner)
        | TypedExprKind::RcMutNew(inner)
        | TypedExprKind::ArcNew(inner)
        | TypedExprKind::ArcMutNew(inner)
        | TypedExprKind::ThreadSpawn(inner)
        | TypedExprKind::ThreadJoin(inner)
        | TypedExprKind::ThreadFinished(inner)
        | TypedExprKind::Field { base: inner, .. }
        | TypedExprKind::Cast { base: inner, .. }
        | TypedExprKind::Print { expr: inner, .. }
        | TypedExprKind::BoxClosure(inner) => walk_expr_captures(inner, local_scope, ctx),
        TypedExprKind::Ref { mutable, base } => {
            if *mutable {
                mark_place_mut(base, local_scope, ctx);
            } else {
                walk_expr_captures(base, local_scope, ctx);
            }
        }
        TypedExprKind::Vector { elements, .. } => {
            for elem in elements {
                walk_expr_captures(elem, local_scope, ctx);
            }
        }
        TypedExprKind::Push { vector, value } => {
            mark_place_mut(vector, local_scope, ctx);
            walk_expr_captures(value, local_scope, ctx);
        }
        TypedExprKind::Pop { vector } | TypedExprKind::Sort { vector } => {
            mark_place_mut(vector, local_scope, ctx);
        }
        TypedExprKind::Swap {
            vector,
            first,
            second,
        } => {
            mark_place_mut(vector, local_scope, ctx);
            walk_expr_captures(first, local_scope, ctx);
            walk_expr_captures(second, local_scope, ctx);
        }
        TypedExprKind::SortBy { vector, comparator } => {
            mark_place_mut(vector, local_scope, ctx);
            walk_expr_captures(comparator, local_scope, ctx);
        }
        TypedExprKind::Stream {
            handle, operand, ..
        } => {
            mark_place_mut(handle, local_scope, ctx);
            if let Some(operand) = operand {
                walk_expr_captures(operand, local_scope, ctx);
            }
        }
        TypedExprKind::MapInsert { map, key, value } => {
            mark_place_mut(map, local_scope, ctx);
            walk_expr_captures(key, local_scope, ctx);
            walk_expr_captures(value, local_scope, ctx);
        }
        TypedExprKind::MapGet { mode, map, key } => {
            if matches!(mode, crate::typed::MapGetMode::Mut) {
                mark_place_mut(map, local_scope, ctx);
            } else {
                walk_expr_captures(map, local_scope, ctx);
            }
            walk_expr_captures(key, local_scope, ctx);
        }
        TypedExprKind::MapRemove { map, key } => {
            mark_place_mut(map, local_scope, ctx);
            walk_expr_captures(key, local_scope, ctx);
        }
        TypedExprKind::MapContains { map, key } => {
            walk_expr_captures(map, local_scope, ctx);
            walk_expr_captures(key, local_scope, ctx);
        }
        TypedExprKind::SetInsert { set, element } | TypedExprKind::SetRemove { set, element } => {
            mark_place_mut(set, local_scope, ctx);
            walk_expr_captures(element, local_scope, ctx);
        }
        TypedExprKind::Make { fields, base, .. } => {
            for (_, value) in fields {
                walk_expr_captures(value, local_scope, ctx);
            }
            if let Some(base) = base {
                walk_expr_captures(base, local_scope, ctx);
            }
        }
        TypedExprKind::TupleLiteral(elements) => {
            for elem in elements {
                walk_expr_captures(elem, local_scope, ctx);
            }
        }
        TypedExprKind::TupleGet { tuple, .. } => {
            walk_expr_captures(tuple, local_scope, ctx);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            walk_expr_captures(scrutinee, local_scope, ctx);
            for arm in arms {
                let mut inner = local_scope.clone();
                let mut names = Vec::new();
                collect_pattern_binding_names(&arm.pattern, &mut names);
                inner.extend(names);
                if let Some(guard) = &arm.guard {
                    walk_expr_captures(guard, &inner, ctx);
                }
                walk_expr_captures(&arm.body, &inner, ctx);
            }
        }
        TypedExprKind::Closure { params, body, .. } => {
            let mut inner = local_scope.clone();
            for param in params {
                inner.insert(param.name.clone());
            }
            walk_expr_captures(body, &inner, ctx);
        }
        TypedExprKind::ClosureCall { callee, args } => {
            walk_expr_captures(callee, local_scope, ctx);
            for arg in args {
                walk_expr_captures(arg, local_scope, ctx);
            }
        }
    }
}

fn collect_pattern_type_and_lifetime_refs(
    pattern: &TypedPattern,
    type_params: &mut Vec<String>,
    lifetimes: &mut Vec<String>,
) {
    match pattern {
        TypedPattern::Binding(binding) => {
            collect_type_param_names(&binding.ty, type_params);
            collect_lifetime_names(&binding.ty, lifetimes);
        }
        TypedPattern::Literal { ty, .. } => {
            collect_type_param_names(ty, type_params);
            collect_lifetime_names(ty, lifetimes);
        }
        TypedPattern::Variant { fields, .. } => {
            for field in fields {
                collect_pattern_type_and_lifetime_refs(field, type_params, lifetimes);
            }
        }
        TypedPattern::Struct { fields, .. } => {
            for (_, field) in fields {
                collect_pattern_type_and_lifetime_refs(field, type_params, lifetimes);
            }
        }
        TypedPattern::Tuple { elements, .. } | TypedPattern::Array { elements, .. } => {
            for elem in elements {
                collect_pattern_type_and_lifetime_refs(elem, type_params, lifetimes);
            }
        }
        TypedPattern::Range { ty, .. } => {
            collect_type_param_names(ty, type_params);
            collect_lifetime_names(ty, lifetimes);
        }
        TypedPattern::Or { patterns, .. } => {
            for alt in patterns {
                collect_pattern_type_and_lifetime_refs(alt, type_params, lifetimes);
            }
        }
        TypedPattern::Wildcard { .. } => {}
    }
}

fn collect_expr_type_and_lifetime_refs(
    expr: &TypedExpr,
    type_params: &mut Vec<String>,
    lifetimes: &mut Vec<String>,
) {
    collect_type_param_names(&expr.ty, type_params);
    collect_lifetime_names(&expr.ty, lifetimes);
    match &expr.kind {
        TypedExprKind::Integer(_)
        | TypedExprKind::Float(_)
        | TypedExprKind::Bool(_)
        | TypedExprKind::Char(_)
        | TypedExprKind::String(_)
        | TypedExprKind::Pass
        | TypedExprKind::Variable(_)
        | TypedExprKind::Const(_)
        | TypedExprKind::Break
        | TypedExprKind::Continue
        | TypedExprKind::HashMapNew
        | TypedExprKind::HashSetNew
        | TypedExprKind::IncludeStr(_)
        | TypedExprKind::IncludeBytes(_) => {}
        TypedExprKind::SizeOf(ty) | TypedExprKind::AlignOf(ty) => {
            collect_type_param_names(ty, type_params);
            collect_lifetime_names(ty, lifetimes);
        }
        TypedExprKind::ArrayLiteral {
            element_type,
            elements,
        } => {
            collect_type_param_names(element_type, type_params);
            collect_lifetime_names(element_type, lifetimes);
            for elem in elements {
                collect_expr_type_and_lifetime_refs(elem, type_params, lifetimes);
            }
        }
        TypedExprKind::ArrayRepeat {
            element_type,
            value,
            ..
        } => {
            collect_type_param_names(element_type, type_params);
            collect_lifetime_names(element_type, lifetimes);
            collect_expr_type_and_lifetime_refs(value, type_params, lifetimes);
        }
        TypedExprKind::ArrayLen(arr)
        | TypedExprKind::ArrayToVec(arr)
        | TypedExprKind::ToLeBytes(arr) => {
            collect_expr_type_and_lifetime_refs(arr, type_params, lifetimes);
        }
        TypedExprKind::ArrayGet { array, index } => {
            collect_expr_type_and_lifetime_refs(array, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(index, type_params, lifetimes);
        }
        TypedExprKind::ArraySet {
            array,
            index,
            value,
        } => {
            collect_expr_type_and_lifetime_refs(array, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(index, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(value, type_params, lifetimes);
        }
        TypedExprKind::FnValue { type_args, .. } => {
            for arg in type_args {
                collect_type_param_names(arg, type_params);
                collect_lifetime_names(arg, lifetimes);
            }
        }
        TypedExprKind::Yield(inner)
        | TypedExprKind::GenNext(inner)
        | TypedExprKind::Await(inner)
        | TypedExprKind::SpawnLocal(inner)
        | TypedExprKind::BlockOn(inner) => {
            collect_expr_type_and_lifetime_refs(inner, type_params, lifetimes);
        }
        TypedExprKind::Math { args, .. } => {
            for arg in args {
                collect_expr_type_and_lifetime_refs(arg, type_params, lifetimes);
            }
        }
        TypedExprKind::CollOp {
            elem_type, args, ..
        } => {
            if let Some(ty) = elem_type {
                collect_type_param_names(ty, type_params);
                collect_lifetime_names(ty, lifetimes);
            }
            for arg in args {
                collect_expr_type_and_lifetime_refs(arg, type_params, lifetimes);
            }
        }
        TypedExprKind::WithRestarts {
            max_retries,
            action,
            handler,
        } => {
            collect_expr_type_and_lifetime_refs(max_retries, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(action, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(handler, type_params, lifetimes);
        }
        TypedExprKind::OrRecover { result, handler } => {
            collect_expr_type_and_lifetime_refs(result, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(handler, type_params, lifetimes);
        }
        TypedExprKind::CondErr { kind, message } => {
            collect_expr_type_and_lifetime_refs(kind, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(message, type_params, lifetimes);
        }
        TypedExprKind::NumericTower { args, .. }
        | TypedExprKind::SExprOp { args, .. }
        | TypedExprKind::Persistent { args, .. }
        | TypedExprKind::Prop { args, .. } => {
            for arg in args {
                collect_expr_type_and_lifetime_refs(arg, type_params, lifetimes);
            }
        }
        TypedExprKind::SExprQuote(tmpl) => {
            collect_sexpr_template_refs(tmpl, type_params, lifetimes)
        }
        TypedExprKind::DynamicWind {
            before,
            thunk,
            after,
        } => {
            collect_expr_type_and_lifetime_refs(before, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(thunk, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(after, type_params, lifetimes);
        }
        TypedExprKind::UnwindProtect { body, cleanup } => {
            collect_expr_type_and_lifetime_refs(body, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(cleanup, type_params, lifetimes);
        }
        TypedExprKind::Do(items) => {
            for item in items {
                collect_expr_type_and_lifetime_refs(item, type_params, lifetimes);
            }
        }
        TypedExprKind::Let { bindings, body } => {
            for binding in bindings {
                collect_type_param_names(&binding.ty, type_params);
                collect_lifetime_names(&binding.ty, lifetimes);
                collect_expr_type_and_lifetime_refs(&binding.value, type_params, lifetimes);
            }
            collect_expr_type_and_lifetime_refs(body, type_params, lifetimes);
        }
        TypedExprKind::Letrec { bindings, body, .. } => {
            for binding in bindings {
                for param in &binding.params {
                    collect_type_param_names(&param.ty, type_params);
                    collect_lifetime_names(&param.ty, lifetimes);
                }
                collect_type_param_names(&binding.return_type, type_params);
                collect_lifetime_names(&binding.return_type, lifetimes);
                for cap in &binding.captures {
                    collect_type_param_names(&cap.ty, type_params);
                    collect_lifetime_names(&cap.ty, lifetimes);
                }
                collect_expr_type_and_lifetime_refs(&binding.body, type_params, lifetimes);
            }
            collect_expr_type_and_lifetime_refs(body, type_params, lifetimes);
        }
        TypedExprKind::LetrecCall { args, .. }
        | TypedExprKind::Call { args, .. }
        | TypedExprKind::Builtin { args, .. }
        | TypedExprKind::Format { args, .. } => {
            for arg in args {
                collect_expr_type_and_lifetime_refs(arg, type_params, lifetimes);
            }
        }
        TypedExprKind::MakeEnum {
            type_args, args, ..
        } => {
            for arg in type_args {
                collect_type_param_names(arg, type_params);
                collect_lifetime_names(arg, lifetimes);
            }
            for arg in args {
                collect_expr_type_and_lifetime_refs(arg, type_params, lifetimes);
            }
        }
        TypedExprKind::Make {
            type_args,
            fields,
            base,
            ..
        } => {
            for arg in type_args {
                collect_type_param_names(arg, type_params);
                collect_lifetime_names(arg, lifetimes);
            }
            for (_, value) in fields {
                collect_expr_type_and_lifetime_refs(value, type_params, lifetimes);
            }
            if let Some(base) = base {
                collect_expr_type_and_lifetime_refs(base, type_params, lifetimes);
            }
        }
        TypedExprKind::TupleLiteral(elements) => {
            for elem in elements {
                collect_expr_type_and_lifetime_refs(elem, type_params, lifetimes);
            }
        }
        TypedExprKind::TupleGet { tuple, .. } => {
            collect_expr_type_and_lifetime_refs(tuple, type_params, lifetimes);
        }
        TypedExprKind::Vector {
            element_type,
            elements,
        } => {
            collect_type_param_names(element_type, type_params);
            collect_lifetime_names(element_type, lifetimes);
            for elem in elements {
                collect_expr_type_and_lifetime_refs(elem, type_params, lifetimes);
            }
        }
        TypedExprKind::For {
            binding_type,
            iterable,
            body,
            ..
        } => {
            collect_type_param_names(binding_type, type_params);
            collect_lifetime_names(binding_type, lifetimes);
            collect_expr_type_and_lifetime_refs(iterable, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(body, type_params, lifetimes);
        }
        TypedExprKind::Cast { base, target } => {
            collect_type_param_names(target, type_params);
            collect_lifetime_names(target, lifetimes);
            collect_expr_type_and_lifetime_refs(base, type_params, lifetimes);
        }
        TypedExprKind::Assign {
            target: a,
            value: b,
        }
        | TypedExprKind::If {
            condition: a,
            then_branch: b,
            else_branch: _,
        }
        | TypedExprKind::While {
            condition: a,
            body: b,
        }
        | TypedExprKind::Binary {
            left: a, right: b, ..
        }
        | TypedExprKind::Index {
            vector: a,
            index: b,
        }
        | TypedExprKind::IndexRef {
            vector: a,
            index: b,
        }
        | TypedExprKind::IndexMut {
            vector: a,
            index: b,
        }
        | TypedExprKind::Cmp { left: a, right: b }
        | TypedExprKind::SortBy {
            vector: a,
            comparator: b,
        }
        | TypedExprKind::Range { lo: a, hi: b }
        | TypedExprKind::Push {
            vector: a,
            value: b,
        }
        | TypedExprKind::RcMutSet { cell: a, value: b }
        | TypedExprKind::RcMutWith {
            cell: a,
            callback: b,
            ..
        }
        | TypedExprKind::ArcMutSet { cell: a, value: b }
        | TypedExprKind::ArcMutWith {
            cell: a,
            callback: b,
        }
        | TypedExprKind::MapGet { map: a, key: b, .. }
        | TypedExprKind::MapRemove { map: a, key: b }
        | TypedExprKind::MapContains { map: a, key: b }
        | TypedExprKind::SetInsert { set: a, element: b }
        | TypedExprKind::SetRemove { set: a, element: b } => {
            collect_expr_type_and_lifetime_refs(a, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(b, type_params, lifetimes);
            if let TypedExprKind::If { else_branch, .. } = &expr.kind {
                collect_expr_type_and_lifetime_refs(else_branch, type_params, lifetimes);
            }
        }
        TypedExprKind::Swap {
            vector,
            first,
            second,
        }
        | TypedExprKind::MapInsert {
            map: vector,
            key: first,
            value: second,
        } => {
            collect_expr_type_and_lifetime_refs(vector, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(first, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(second, type_params, lifetimes);
        }
        TypedExprKind::Return(value) => {
            if let Some(value) = value {
                collect_expr_type_and_lifetime_refs(value, type_params, lifetimes);
            }
        }
        TypedExprKind::Try {
            operand, map_err, ..
        } => {
            collect_expr_type_and_lifetime_refs(operand, type_params, lifetimes);
            if let Some(mapper) = map_err {
                collect_expr_type_and_lifetime_refs(mapper, type_params, lifetimes);
            }
        }
        TypedExprKind::UnaryMinus(operand)
        | TypedExprKind::Not(operand)
        | TypedExprKind::Len(operand)
        | TypedExprKind::Pop { vector: operand }
        | TypedExprKind::Sort { vector: operand }
        | TypedExprKind::Deref(operand)
        | TypedExprKind::Clone(operand)
        | TypedExprKind::ToString(operand)
        | TypedExprKind::Assert(operand)
        | TypedExprKind::Panic(operand)
        | TypedExprKind::Sqrt(operand)
        | TypedExprKind::IndexCoerce { expr: operand }
        | TypedExprKind::StringCoerce { expr: operand }
        | TypedExprKind::StrBorrowCoerce { expr: operand }
        | TypedExprKind::RcNew(operand)
        | TypedExprKind::RcMutNew(operand)
        | TypedExprKind::ArcNew(operand)
        | TypedExprKind::ArcMutNew(operand)
        | TypedExprKind::ThreadSpawn(operand)
        | TypedExprKind::ThreadJoin(operand)
        | TypedExprKind::ThreadFinished(operand)
        | TypedExprKind::Field { base: operand, .. }
        | TypedExprKind::Ref { base: operand, .. }
        | TypedExprKind::Print { expr: operand, .. }
        | TypedExprKind::BoxClosure(operand) => {
            collect_expr_type_and_lifetime_refs(operand, type_params, lifetimes);
        }
        TypedExprKind::ResultCombinator {
            result, operand, ..
        } => {
            collect_expr_type_and_lifetime_refs(result, type_params, lifetimes);
            if let Some(operand) = operand {
                collect_expr_type_and_lifetime_refs(operand, type_params, lifetimes);
            }
        }
        TypedExprKind::Stream {
            handle, operand, ..
        } => {
            collect_expr_type_and_lifetime_refs(handle, type_params, lifetimes);
            if let Some(operand) = operand {
                collect_expr_type_and_lifetime_refs(operand, type_params, lifetimes);
            }
        }
        TypedExprKind::Match { scrutinee, arms } => {
            collect_expr_type_and_lifetime_refs(scrutinee, type_params, lifetimes);
            for arm in arms {
                collect_pattern_type_and_lifetime_refs(&arm.pattern, type_params, lifetimes);
                if let Some(guard) = &arm.guard {
                    collect_expr_type_and_lifetime_refs(guard, type_params, lifetimes);
                }
                collect_expr_type_and_lifetime_refs(&arm.body, type_params, lifetimes);
            }
        }
        TypedExprKind::Closure { params, body, .. } => {
            for param in params {
                collect_type_param_names(&param.ty, type_params);
                collect_lifetime_names(&param.ty, lifetimes);
            }
            collect_expr_type_and_lifetime_refs(body, type_params, lifetimes);
        }
        TypedExprKind::ClosureCall { callee, args } => {
            collect_expr_type_and_lifetime_refs(callee, type_params, lifetimes);
            for arg in args {
                collect_expr_type_and_lifetime_refs(arg, type_params, lifetimes);
            }
        }
    }
}

fn validate_format_template(template: &str, argument_count: usize) -> Result<(), String> {
    let mut implicit = 0usize;
    let mut chars = template.chars().peekable();
    while let Some(character) = chars.next() {
        if character != '{' {
            continue;
        }
        match chars.peek() {
            Some('{') => {
                chars.next();
            }
            Some('}') => {
                chars.next();
                implicit += 1;
            }
            Some(':') => {
                chars.next();
                implicit += 1;
            }
            Some(digit) if digit.is_ascii_digit() => {
                while chars
                    .peek()
                    .is_some_and(|character| character.is_ascii_digit() || *character == ':')
                {
                    chars.next();
                }
            }
            _ => {}
        }
    }
    if implicit != argument_count {
        return Err(format!(
            "format template expects approximately {} positional arguments but {} were supplied",
            implicit, argument_count
        ));
    }
    Ok(())
}

pub fn rust_value_ident(name: &str) -> String {
    crate::ident::rust_value_ident(name)
}

pub fn rust_type_ident(name: &str) -> String {
    crate::ident::rust_type_ident(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_source;
    use crate::source::SourceFile;

    fn check(source: &str) -> CheckOutput {
        let source = SourceFile::new("test.lust", source);
        let parsed = parse_source(&source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        check_program(&parsed.expressions)
    }

    #[test]
    fn checks_typed_function() {
        let output = check("(defn add ((x i64) (y i64)) i64 (+ x y))");
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        assert_eq!(output.program.functions.len(), 1);
    }

    #[test]
    fn reports_type_mismatch() {
        let output = check("(defn bad () i64 true)");
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3004")
        );
    }

    #[test]
    fn reports_immutable_assignment() {
        let output = check("(defn main () unit (let ((x i64 1)) (set! x 2)))");
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3005")
        );
    }

    #[test]
    fn checks_struct_and_field() {
        let output = check(
            "(defstruct Point (x f64) (y f64))
             (defn x-of ((p (ref Point))) f64 (field p x))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }
    #[test]
    fn checks_enum_construction_and_match() {
        let output = check(
            "(defenum (Opt T) (None) (Some T))
             (defn unwrap-or ((value (Opt i64)) (default i64)) i64
               (match value ((Some x) x) ((None) default)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }
    #[test]
    fn checks_nested_mutable_places() {
        let output = check(
            "(defstruct Counter (count i64) (values (vec i64)))
             (defn main () unit
               (let ((mut counter Counter (make Counter (count 0) (values (vector i64 1)))))
                 (set! (field counter count) 1)
                 (set! (at (field counter values) 0) 2)
                 (push! (field counter values) 3)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn rejects_immutable_nested_place_assignment() {
        let output = check(
            "(defstruct Counter (count i64))
             (defn main () unit
               (let ((counter Counter (make Counter (count 0))))
                 (set! (field counter count) 1)))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3005"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn checks_owned_borrowed_and_mutable_vector_iteration() {
        let output = check(
            "(defn main () unit
               (let ((mut xs (vec i64) (vector i64 1 2)))
                 (for ((x (mutref i64)) (mutref xs))
                   (set! (deref x) (+ (deref x) 1)))
                 (for ((x (ref i64)) (ref xs))
                   (println (deref x)))
                 (for ((x i64) (vector i64 3 4))
                   (println x))))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn rejects_wrong_for_binding_type() {
        let output = check(
            "(defn main () unit
               (for ((x f64) (vector i64 1))
                 (println x)))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3004"),
            "{:?}",
            output.diagnostics
        );
    }
    #[test]
    fn rejects_reference_storage_in_named_types() {
        let output = check(
            "(defstruct Holder (value (mutref i64)))
             (defenum Wrap (Borrowed (ref i64)))
             (defn main () unit pass)",
        );
        let count = output
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "LST2017")
            .count();
        assert_eq!(count, 2, "{:?}", output.diagnostics);
    }
    #[test]
    fn checks_match_through_shared_and_mutable_references() {
        let output = check(
            "(defenum (Opt T) (None) (Some T))
             (defn read-or ((value (ref (Opt i64)))) i64
               (match value ((Some x) (deref x)) ((None) 0)))
             (defn increment ((value (mutref (Opt i64)))) unit
               (match value ((Some x) (set! (deref x) (+ (deref x) 1))) ((None) pass)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn allows_nested_reference_matching() {
        let output = check(
            "(defenum (Opt T) (None) (Some T))
             (defn main () unit
               (let ((value (Opt i64) (make (Opt i64) (Some 1))))
                 (match (ref (ref value))
                   ((Some x) (println (deref x)))
                   ((None) pass))))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }
    #[test]
    fn checks_nested_patterns_with_complementary_coverage() {
        let output = check(
            "(defenum (Opt T) (None) (Some T))
             (defenum Response (Empty) (Single (Opt i64)) (Pair (Opt i64) (Opt i64)))
             (defn score ((response Response)) i64
               (match response
                 ((Empty) -1)
                 ((Single (Some x)) x)
                 ((Single (None)) 0)
                 ((Pair (Some x) (Some y)) (+ x y))
                 ((Pair _ _) 9)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn reports_incomplete_nested_pattern_coverage() {
        let output = check(
            "(defenum (Opt T) (None) (Some T))
             (defenum Response (Empty) (Single (Opt i64)))
             (defn score ((response Response)) i64
               (match response
                 ((Empty) -1)
                 ((Single (Some x)) x)))",
        );
        assert!(
            output.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == "LST3029"
                    && diagnostic.message.contains("nested patterns")
                    && diagnostic.message.contains("(Single (None))")
            }),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn nested_reference_match_bindings_are_references() {
        let output = check(
            "(defenum (Opt T) (None) (Some T))
             (defenum Response (Empty) (Single (Opt i64)))
             (defn increment ((response (mutref Response))) unit
               (match response
                 ((Single (Some x)) (set! (deref x) (+ (deref x) 1)))
                 ((Single (None)) pass)
                 ((Empty) pass)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn rejects_duplicate_nested_match_binding() {
        let output = check(
            "(defenum (Opt T) (None) (Some T))
             (defenum Response (Pair (Opt i64) (Opt i64)))
             (defn f ((response Response)) i64
               (match response
                 ((Pair (Some x) (Some x)) x)
                 ((Pair _ _) 0)))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2010"),
            "{:?}",
            output.diagnostics
        );
    }
    #[test]
    fn rejects_infinite_size_type_recursion_without_overflowing() {
        let output = check(
            "(defenum E (Node E) (Leaf))
             (defn f ((value E)) i64
               (match value
                 ((Leaf) 0)
                 ((Node (Leaf)) 1)))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2018"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn permits_recursive_data_behind_vector_indirection() {
        let output = check(
            "(defstruct Node (value i64) (children (vec Node)))
             (defn main () unit
               (let ((leaf Node (make Node (value 1) (children (vector Node)))))
                 (println (field leaf value))))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }
    #[test]
    fn permits_static_str_in_named_types() {
        let output = check(
            "(defstruct Label (text str))
             (defenum Note (Empty) (Text str))
             (defn main () unit
               (let ((label Label (make Label (text \"hello\"))))
                 (println (field label text))))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }
    #[test]
    fn borrowed_str_coercion_is_directional() {
        let accepted = check(
            "(defn use-text ((s str)) usize (len s))
             (defn main () unit
               (let ((owned string (string \"abc\")))
                 (println (use-text (ref owned)))))",
        );
        assert!(
            accepted.diagnostics.is_empty(),
            "{:?}",
            accepted.diagnostics
        );

        let rejected = check(
            "(defn use-text ((s str)) usize (len s))
             (defn main () unit
               (let ((owned string (string \"abc\")))
                 (println (use-text owned))))",
        );
        assert!(
            rejected
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3004"),
            "{:?}",
            rejected.diagnostics
        );
    }

    #[test]
    fn checks_generic_types_functions_and_nested_patterns() {
        let output = check(
            "(defstruct (Pair2 A B) (first A) (second B))
             (defenum (Opt T) (None) (Some T))
             (defenum (Wrapper T) (Wrapped (Opt T)) (Missing))
             (defn second-of (A B) ((pair (Pair2 A B))) B (field pair second))
             (defn unwrap-or (T) ((value (Opt T)) (default T)) T
               (match value ((Some x) x) ((None) default)))
             (defn read-wrapped ((wrapper (Wrapper i64)) (default i64)) i64
               (match wrapper
                 ((Wrapped (Some x)) x)
                 ((Wrapped (None)) default)
                 ((Missing) default)))
             (defn main () unit
               (println (second-of (make (Pair2 i64 str) (first 1) (second \"x\"))))
               (println (unwrap-or (make (Opt i64) (Some 2)) 0)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn infers_generic_type_arguments_from_values_and_expected_context() {
        let output = check(
            "(defn identity (T) ((x T)) T x)
             (defn return-only (T) ((x i64)) T (panic \"unreachable\"))
             (defn main () unit
               (let ((small u8 (identity 1)))
                 (println small))
               (let ((value i64 (return-only 2)))
                 (println value)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn rejects_conflicting_generic_inference() {
        let output = check(
            "(defn same (T) ((x T) (y T)) T x)
             (defn main () unit (println (same 1 true)))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3033"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn rejects_return_only_type_parameter_without_expected_context() {
        let output = check(
            "(defn return-only (T) ((x i64)) T (panic \"unreachable\"))
             (defn main () unit (return-only 2) pass)",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3032"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn validates_generic_type_arity_and_usage() {
        let output = check(
            "(defstruct (Box T) (value T))
             (defn missing ((x Box)) unit pass)
             (defn extra ((x (Box i64 i64))) unit pass)",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2022"),
            "{:?}",
            output.diagnostics
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2021"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn rejects_unused_type_parameters_on_named_types() {
        let output = check(
            "(defstruct (Box T) (value i64))
             (defenum (Opt T) (None) (Some i64))
             (defn main () unit pass)",
        );
        let count = output
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "LST2023")
            .count();
        assert_eq!(count, 2, "{:?}", output.diagnostics);
    }

    #[test]
    fn rejects_trait_dependent_operations_on_unbounded_type_parameters() {
        let output = check(
            "(defn same (T) ((x T) (y T)) bool (= x y))
             (defn copy (T) ((x T)) T (clone x))",
        );
        let count = output
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "LST3034")
            .count();
        assert_eq!(count, 2, "{:?}", output.diagnostics);
    }

    #[test]
    fn bounded_type_parameters_permit_trait_operations() {
        let output = check(
            "(defn same ((T PartialEq)) ((x T) (y T)) bool (= x y))
             (defn copy ((T Clone)) ((x T)) T (clone x))
             (defn ordered ((T PartialOrd)) ((x T) (y T)) bool (<= x y))
             (defn show ((T Debug)) ((x T)) unit (println x))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn supertrait_bounds_imply_weaker_capabilities() {
        let output = check(
            "(defn compare ((T Ord)) ((x T) (y T)) bool (and (<= x y) (= x y)))
             (defn duplicate ((T Copy)) ((x T)) T (clone x))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn capability_propagates_through_composite_types() {
        let output = check(
            "(defenum (Opt T)
               (None)
               (Some T))
             (defn copy-vec ((T Clone)) ((xs (vec T))) (vec T) (clone xs))
             (defn same-maybe ((T PartialEq Clone)) ((a (Opt T)) (b (Opt T))) bool
               (= (clone a) b))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn unbounded_composite_types_still_refuse_trait_operations() {
        let output = check("(defn copy-vec (T) ((xs (vec T))) (vec T) (clone xs))");
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3034"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn instantiation_validates_callee_bounds_against_caller_capabilities() {
        let negative = check(
            "(defn same ((T PartialEq)) ((x T) (y T)) bool (= x y))
             (defn outer (T) ((x T) (y T)) bool (same x y))",
        );
        assert!(
            negative
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3034"),
            "{:?}",
            negative.diagnostics
        );
        let positive = check(
            "(defn same ((T PartialEq)) ((x T) (y T)) bool (= x y))
             (defn outer ((T PartialEq)) ((x T) (y T)) bool (same x y))
             (defn outer-ord ((T Ord)) ((x T) (y T)) bool (same x y))",
        );
        assert!(
            positive.diagnostics.is_empty(),
            "{:?}",
            positive.diagnostics
        );
    }

    #[test]
    fn copy_bound_permits_implicit_element_copies() {
        let output = check(
            "(defn first-or ((T Copy)) ((xs (vec T)) (fallback T)) T
               (if (> (len xs) 0) (at xs 0) fallback))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        let negative = check(
            "(defn first-or ((T Clone)) ((xs (vec T)) (fallback T)) T
               (at xs 0))",
        );
        assert!(
            negative
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3019"),
            "{:?}",
            negative.diagnostics
        );
    }

    #[test]
    fn rejects_unknown_duplicate_and_malformed_trait_bounds() {
        let unknown = check("(defn f ((T Hashable)) ((x T)) T x)");
        assert!(
            unknown
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2027"),
            "{:?}",
            unknown.diagnostics
        );
        let duplicate = check("(defn f ((T Clone Clone)) ((x T)) T x)");
        assert!(
            duplicate
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("duplicate trait bound")),
            "{:?}",
            duplicate.diagnostics
        );
    }

    #[test]
    fn rejects_trait_bounds_on_data_type_parameters() {
        let output = check("(defstruct (Box (T Clone)) (value T))");
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2028"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn string_conversion_permitted_with_display_bound() {
        let output = check("(defn text ((T Display)) ((x T)) string (string x))");
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn checks_closure_literals_and_calls() {
        let output = check(
            "(defn apply ((f (fn (i64) i64)) (x i64)) i64 (f x))
             (defn main () unit
               (println (apply (fn ((n i64)) (+ n 1)) 5)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn closure_bodies_capture_lexically() {
        let output = check(
            "(defn main () unit
               (let ((offset i64 100))
                 (println ((fn ((n i64)) (+ n offset)) 5))))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn function_typed_variables_are_callable_in_callee_position() {
        let output = check(
            "(defn main () unit
               (let ((double (fn (i64) i64) (fn ((n i64)) (* n 2))))
                 (println (double 21))))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn generalized_callee_positions_accept_function_expressions() {
        let output = check("(defn main () unit (println ((fn ((x i64)) x) 5)))");
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn calling_non_function_variables_reports_the_type() {
        let output = check("(defn main () unit (let ((x i64 5)) (x 1)))");
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3010"
                    && diagnostic
                        .message
                        .contains("cannot call variable 'x' of type i64")),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn closure_argument_types_unify_structurally() {
        let output = check(
            "(defn apply ((f (fn (i64) i64)) (x i64)) i64 (f x))
             (defn main () unit
               (println (apply (fn ((s str)) 0) 5)))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3004"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn closures_infer_type_arguments_in_generic_calls() {
        let output = check(
            "(defn map (T U) ((f (fn (T) U)) (xs (vec T))) (vec U)
               (let ((mut out (vec U) (vector U)))
                 (for ((x T) xs)
                   (push! out (f x)))
                 out))
             (defn main () unit
               (println (map (fn ((n i64)) (* n n)) (vector i64 1 2 3))))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn return_inside_closures_is_refused() {
        let output = check("(defn main () unit ((fn ((x i64)) (return x)) 1))");
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3012"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn closure_types_are_accepted_in_storage_positions() {
        let output = check(
            "(defstruct Handler (callback (fn (i64) i64)))
             (defenum Action (Noop) (Transform (fn (i64) i64)))
             (defn main () unit
               (let ((h Handler (make Handler (callback (fn ((x i64)) x)))))
                 pass)
               (let ((ops (vec (fn (i64) i64)) (vector (fn (i64) i64) (fn ((x i64)) x))))
                 pass))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn closures_can_take_and_return_closures() {
        let output = check(
            "(defn main () unit
               (println ((fn ((f (fn (i64) i64)) (x i64)) (f x))
                 (fn ((n i64)) (+ n 1))
                 5)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        let curried = check(
            "(defn main () unit
               (println (((fn ((x i64)) (fn move ((y i64)) (+ x y))) 1) 2)))",
        );
        assert!(curried.diagnostics.is_empty(), "{:?}", curried.diagnostics);
    }

    #[test]
    fn closure_parameters_can_enter_storage_with_static_bound() {
        let output = check(
            "(defstruct Handler (callback (fn (i64) i64)))
             (defn wrap ((f (fn (i64) i64))) Handler
               (make Handler (callback f)))
             (defn forward ((g (fn (i64) i64))) Handler
               (wrap g))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        let wrap = output
            .program
            .functions
            .iter()
            .find(|f| f.name == "wrap")
            .unwrap();
        assert!(wrap.params[0].static_fn);
        let forward = output
            .program
            .functions
            .iter()
            .find(|f| f.name == "forward")
            .unwrap();
        assert!(forward.params[0].static_fn);
    }

    #[test]
    fn defn_return_types_accept_closures() {
        let output = check(
            "(defn make-adder ((k i64)) (fn (i64) i64)
               (fn move ((n i64)) (+ n k)))
             (defn main () unit
               (println ((make-adder 5) 10)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn branch_representation_unifies_through_boxing() {
        let output = check(
            "(defstruct Handler (callback (fn (i64) i64)))\n             (defn main () unit\n               (let ((h Handler (make Handler (callback (fn move ((x i64)) x)))))\n                 (let ((chosen (fn (i64) i64) (if true (field h callback) (fn move ((x i64)) (* x 2))))) pass)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn let_provenance_tracks_boxed_values_through_rebinding() {
        let output = check(
            "(defstruct Handler (callback (fn (i64) i64)))
             (defn main () unit
               (let ((h1 Handler (make Handler (callback (fn ((x i64)) x)))))
                 (let ((cb (fn (i64) i64) (field h1 callback)))
                   (let ((h2 Handler (make Handler (callback cb))))
                     pass))))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn call_results_enter_storage_directly() {
        let output = check(
            "(defstruct Handler (callback (fn (i64) i64)))
             (defn make-adder ((k i64)) (fn (i64) i64)
               (fn move ((n i64)) (+ n k)))
             (defn main () unit
               (let ((h Handler (make Handler (callback (make-adder 5)))))
                 pass))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn literal_patterns_type_check_against_scrutinee() {
        let output = check(
            "(defn f ((x i64)) str
               (match x
                 (0 \"zero\")
                 ((or 1 2 3) \"small\")
                 (_ \"other\")))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        let mismatched = check(
            "(defn f ((x i64)) str
               (match x
                 (\"zero\" \"z\")
                 (_ \"other\")))",
        );
        assert!(
            mismatched
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3004"),
            "{:?}",
            mismatched.diagnostics
        );
    }

    #[test]
    fn bool_literals_are_exhaustive_as_a_pair() {
        let output = check(
            "(defn f ((flag bool)) str
               (match flag
                 (true \"yes\")
                 (false \"no\")))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        let incomplete = check(
            "(defn f ((flag bool)) str
               (match flag
                 (true \"yes\")))",
        );
        assert!(
            incomplete
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3029"),
            "{:?}",
            incomplete.diagnostics
        );
    }

    #[test]
    fn or_patterns_require_consistent_bindings() {
        let inconsistent = check(
            "(defn f ((x i64)) str
               (match x
                 ((or 0 n) \"hit\")
                 (_ \"miss\")))",
        );
        assert!(
            inconsistent
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3033"),
            "{:?}",
            inconsistent.diagnostics
        );
    }

    #[test]
    fn guards_do_not_count_toward_exhaustiveness() {
        let output = check(
            "(defn f ((x i64)) str
               (match x
                 (n when (< n 0) \"negative\")
                 (_ \"other\")))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        // but a match relying on a guarded catch-all alone is non-exhaustive
        let incomplete = check(
            "(defn f ((x i64)) str
               (match x
                 (0 \"zero\")
                 (n when (< n 0) \"negative\")))",
        );
        assert!(
            incomplete
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3029"),
            "{:?}",
            incomplete.diagnostics
        );
    }

    #[test]
    fn guarded_catchalls_do_not_end_reachability() {
        let output = check(
            "(defn f ((x i64)) str
               (match x
                 (n when (< n 0) \"negative\")
                 (0 \"zero\")
                 (_ \"other\")))",
        );
        assert!(
            !output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3028"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn float_literal_patterns_are_refused() {
        let output = check(
            "(defn f ((x f64)) str
               (match x
                 (0.5 \"half\")
                 (_ \"other\")))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST3032"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn closure_types_display_in_surface_syntax() {
        let output = check("(defn apply ((f (fn (i64) i64)) (x i64)) i64 (f x))");
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        let ty = Type::Fn {
            params: vec![Type::I64],
            ret: Box::new(Type::I64),
        };
        assert_eq!(ty.to_string(), "(fn (i64) i64)");
    }

    #[test]
    fn substitutes_generic_types_in_mutable_field_places() {
        let output = check(
            "(defstruct (Box T) (value T))
             (defn bump ((box (mutref (Box i64)))) unit
               (set! (field box value) 9))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }
    #[test]
    fn rejects_function_type_parameters_absent_from_signature() {
        let output = check("(defn bad (T) ((x i64)) i64 x)");
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2026"),
            "{:?}",
            output.diagnostics
        );
    }
    #[test]
    fn permits_references_as_concrete_generic_type_arguments() {
        let output = check(
            "(defstruct (Box T) (value T))
             (defn read-box ((box (Box (ref i64)))) i64
               (deref (field box value)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }
    #[test]
    fn rejects_type_parameters_used_as_type_constructors() {
        let output = check("(defn bad (T) ((x (T i64))) unit pass)");
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2025"),
            "{:?}",
            output.diagnostics
        );
    }
    #[test]
    fn rejects_infinite_size_generic_type_recursion() {
        let output = check("(defenum (Tree T) (Node (Tree T)) (Leaf))");
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2018"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn user_trait_basic_dispatch_checks_cleanly() {
        let output = check(
            "(deftrait Show (show ((value (ref Self))) str))\
             (defstruct Point (x i64))\
             (impl Show for Point (show ((value (ref Point))) str \"pt\"))\
             (defn main () unit (println (show (ref (make Point (x 1))))))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn missing_impl_is_a_frontend_error() {
        let output = check(
            "(deftrait Show (show ((value (ref Self))) str))\
             (defstruct Point (x i64))\
             (defn main () unit (println (show (ref (make Point (x 1))))))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2042"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn generic_dispatch_requires_the_bound() {
        let output = check(
            "(deftrait Show (show ((value (ref Self))) str))\
             (defn print-all (T) ((xs (vec T))) unit (for ((x T) xs) (println (show (ref x)))))\
             (defn main () unit (println 1))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2043"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn generic_dispatch_with_bound_passes() {
        let output = check(
            "(deftrait Show (show ((value (ref Self))) str))\
             (defn print-all ((T Show)) ((xs (vec T))) unit (for ((x T) xs) (println (show (ref x)))))\
             (defn main () unit (println 1))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    }

    #[test]
    fn impl_signature_mismatch_is_rejected() {
        let output = check(
            "(deftrait Show (show ((value (ref Self))) str))\
             (defstruct Point (x i64))\
             (impl Show for Point (show ((value (ref Point))) i64 42))\
             (defn main () unit (println 1))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2041"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn missing_impl_method_is_rejected() {
        let output = check(
            "(deftrait M (a ((value (ref Self))) i64) (b ((value (ref Self))) i64))\
             (defstruct Point (x i64))\
             (impl M for Point (a ((value (ref Point))) i64 1))\
             (defn main () unit (println 1))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2039"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn duplicate_impl_is_rejected() {
        let output = check(
            "(deftrait Show (show ((value (ref Self))) str))\
             (defstruct Point (x i64))\
             (impl Show for Point (show ((value (ref Point))) str \"a\"))\
             (impl Show for Point (show ((value (ref Point))) str \"b\"))\
             (defn main () unit (println 1))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2038"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn trait_method_requires_self_receiver() {
        let output = check(
            "(deftrait Bad (method ((x i64)) i64))\
             (defn main () unit (println 1))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2034"),
            "{:?}",
            output.diagnostics
        );
    }

    #[test]
    fn undeclared_impl_method_is_rejected() {
        let output = check(
            "(deftrait Show (show ((value (ref Self))) str))\
             (defstruct Point (x i64))\
             (impl Show for Point (extra ((value (ref Point))) str \"x\"))\
             (defn main () unit (println 1))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST2040"),
            "{:?}",
            output.diagnostics
        );
    }
}
