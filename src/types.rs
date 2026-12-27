use crate::ast::{Expr, ExprKind};
use crate::diagnostic::Diagnostic;
use crate::source::Span;
use std::collections::HashMap;
use std::fmt;

#[derive(Clone, Debug)]
pub struct AssocProjHint {
    pub base_name: Option<String>,
    pub trait_name: Option<String>,
}

/// A user-type name occurrence inside surface type syntax, with the exact
/// span of the name token. Collected during parsing so the inspect graph and
/// graph-aware rename can rewrite type annotations precisely.
#[derive(Clone, Debug)]
pub struct TypeNameRef {
    pub name: String,
    pub span: Span,
    /// Simple name of the module whose source contains this occurrence.
    pub module: String,
    /// When `Some`, this occurrence is the associated-type projection member
    /// name inside `(assoc base Item)` or `(assoc base Trait Item)`.
    pub assoc_proj: Option<AssocProjHint>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RustLifetimeMode {
    Elided,
    Unified(String),
    Static,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Type {
    Unit,
    Bool,
    /// A Unicode scalar value, mirroring Rust's char: copy, ordered,
    /// displayable. Strings are UTF-8 byte sequences, so character access
    /// is always explicit — never indexing, which Rust refuses.
    Char,
    I8,
    I16,
    I32,
    I64,
    I128,
    Isize,
    U8,
    U16,
    U32,
    U64,
    U128,
    Usize,
    F32,
    F64,
    /// Built-in demand-emitted arbitrary-precision signed integer (`crate::LustBigInt`).
    BigInt,
    /// Built-in demand-emitted exact normalized fraction backed by `LustBigInt`.
    Rational,
    /// Built-in demand-emitted Cartesian complex number over `f64` (`Copy`, unordered).
    Complex,
    /// Built-in demand-emitted runtime s-expression value (`crate::LustSExpr`) for `quote` and
    /// value-level `quasiquote`.
    SExpr,
    /// A borrowed string slice. When no explicit lifetime is written,
    /// lifetimes are inferred conservatively and enforced by rustc; string
    /// literals remain zero-copy because &'static str coerces into any
    /// shorter borrow.
    Str,
    /// An owned Rust String.
    String,
    Vec(Box<Type>),
    /// Shared immutable ownership (`std::rc::Rc<T>`): clone is a refcount
    /// bump and contents are read-only. Single-threaded.
    Rc(Box<Type>),
    /// Shared interior-mutable ownership (`std::rc::Rc<std::cell::RefCell<T>>`).
    /// Single-threaded; borrows are scoped through `with-ref`/`with-mut` and
    /// checked dynamically by `RefCell`.
    RcMut(Box<Type>),
    /// Thread-safe shared immutable ownership (`std::sync::Arc<T>`): clone
    /// is a refcount bump and contents are read-only. `Send` when the
    /// contents are, enforced by rustc on the generated Rust.
    Arc(Box<Type>),
    /// Thread-safe interior-mutable shared ownership
    /// (`std::sync::Arc<std::sync::Mutex<T>>`). Access is scoped through
    /// `with-lock`, poisoning propagates as panics, and reentrant locking
    /// on one thread deadlocks rather than panicking — unlike `rc-mut`.
    ArcMut(Box<Type>),
    /// A thread join handle (`std::thread::JoinHandle<T>`). Unique
    /// ownership — never Clone — because joining consumes the handle and
    /// a thread's result can be claimed exactly once.
    Thread(Box<Type>),
    /// A buffered input stream (`Box<dyn std::io::BufRead + Send>`) —
    /// files and stdin compose in one move-only opaque type because both
    /// satisfy the same trait object, and `Send` keeps readers mobile
    /// across threads.
    Reader,
    /// A buffered output stream (`Box<dyn std::io::Write + Send>`). Like
    /// readers, move-only and opaque; dropping flushes best-effort, so
    /// `flush!` is the error-checked path.
    Writer,
    /// A hash map (`std::collections::HashMap<K, V>`). Keys must satisfy
    /// `Eq + Hash` in the emitted Rust — floats never can, and user types
    /// derive both only when their contents admit them.
    HashMap(Box<Type>, Box<Type>),
    /// A hash set (`std::collections::HashSet<T>`), the element-only
    /// counterpart of a hash map.
    HashSet(Box<Type>),
    /// Persistent immutable cons list (`crate::LustPList<T>`).
    PList(Box<Type>),
    /// Persistent immutable 32-way radix trie vector (`crate::LustPVec<T>`).
    PVec(Box<Type>),
    /// Persistent immutable 32-way HAMT map (`crate::LustPMap<K, V>`).
    PMap(Box<Type>, Box<Type>),
    /// Persistent immutable set (`crate::LustPSet<T>`).
    PSet(Box<Type>),
    /// Fixed-size stack array (`[T; N]`) for zero-copy GPU vertex/uniform layout.
    Array(Box<Type>, usize),
    /// First-class heterogeneous tuple (`(A, B, ...)`), arity >= 2.
    Tuple(Vec<Type>),
    /// A half-open integer range `[lo, hi)` — the numeric iteration value.
    /// The type is internal-only: range values appear as `for`
    /// iterables but cannot be named in surface type annotations, since
    /// storage and passage patterns beyond iteration are unexplored.
    Range(Box<Type>),
    /// A lazy zero-allocation generator/iterator (`impl Iterator<Item = T>`).
    Iter(Box<Type>),
    /// A pending computation (`impl Future<Output = T>`), produced by
    /// `defasync` functions and consumed by `await`. Never iterable.
    Future(Box<Type>),
    Ref {
        mutable: bool,
        inner: Box<Type>,
    },
    /// A monomorphic user-defined struct or enum.
    Struct(String),
    DynTrait(String),
    /// An instantiated user-defined generic struct or enum.
    Generic {
        name: String,
        args: Vec<Type>,
    },
    /// A type parameter scoped to the current generic definition or function.
    Param(String),
    /// A borrowed type (`str`, `(ref T)`, or `(mutref T)`) annotated with an
    /// explicit lifetime (`'a`, `'static`, or `'_`).
    Lifetime {
        lifetime: String,
        inner: Box<Type>,
    },
    /// A struct or enum application carrying explicit lifetime arguments
    /// (e.g. `(View 'a)` or `(Slice 'a i64)`).
    LifetimeApp {
        name: String,
        lifetimes: Vec<String>,
        args: Vec<Type>,
    },
    /// An associated type projection `(assoc Base Item)` (or
    /// `(assoc Base Trait Item)`). `trait_key` is populated during checking
    /// once the defining trait is resolved from bounds or impls.
    Assoc {
        base: Box<Type>,
        trait_key: Option<String>,
        name: String,
    },
    /// A closure type. Emitted as `impl Fn` in the positions where it may
    /// appear, so nested use is restricted by the checker.
    Fn {
        params: Vec<Type>,
        ret: Box<Type>,
    },
    Never,
    InferInt,
    InferFloat,
    Error,
}

impl Type {
    pub fn is_integer(&self) -> bool {
        matches!(
            self,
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
        )
    }

    pub fn is_float(&self) -> bool {
        matches!(self, Type::F32 | Type::F64)
    }

    pub fn is_numeric(&self) -> bool {
        self.is_integer() || self.is_float()
    }

    pub fn is_infer_numeric(&self) -> bool {
        matches!(self, Type::InferInt | Type::InferFloat)
    }

    pub fn is_copy(&self) -> bool {
        match self {
            Type::Unit | Type::Bool | Type::Char | Type::Str => true,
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
            Type::Range(_) => true,
            Type::Array(inner, _) => inner.is_copy(),
            Type::Tuple(elems) => elems.iter().all(Type::is_copy),
            Type::Ref { mutable, .. } => !mutable,
            Type::Lifetime { inner, .. } => inner.is_copy(),
            _ => false,
        }
    }

    pub fn is_display(&self) -> bool {
        match self {
            Type::Unit
            | Type::Vec(_)
            | Type::RcMut(_)
            | Type::ArcMut(_)
            | Type::Thread(_)
            | Type::HashMap(..)
            | Type::HashSet(_)
            | Type::PList(_)
            | Type::PVec(_)
            | Type::PMap(..)
            | Type::PSet(_)
            | Type::Array(..)
            | Type::Tuple(..)
            | Type::Range(_)
            | Type::Iter(_)
            | Type::Future(_)
            | Type::Struct(_)
            | Type::DynTrait(_)
            | Type::Generic { .. }
            | Type::LifetimeApp { .. }
            | Type::Param(_)
            | Type::Assoc { .. }
            | Type::Fn { .. }
            | Type::Never
            | Type::Error => false,
            Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => inner.is_display(),
            _ => true,
        }
    }

    pub fn named_parts(&self) -> Option<(&str, &[Type])> {
        match self {
            Type::Struct(name) => Some((name, &[])),
            Type::Generic { name, args } | Type::LifetimeApp { name, args, .. } => {
                Some((name, args))
            }
            _ => None,
        }
    }

    /// Return this type with explicit lifetime wrappers erased, for shape
    /// unification and frontend boundary checks. Rust remains the lifetime
    /// authority on the emitted code.
    pub fn strip_lifetimes(&self) -> Type {
        match self {
            Type::Lifetime { inner, .. } => inner.strip_lifetimes(),
            Type::LifetimeApp { name, args, .. } if args.is_empty() => Type::Struct(name.clone()),
            Type::LifetimeApp { name, args, .. } => Type::Generic {
                name: name.clone(),
                args: args.iter().map(Type::strip_lifetimes).collect(),
            },
            Type::Vec(inner) => Type::Vec(Box::new(inner.strip_lifetimes())),
            Type::Rc(inner) => Type::Rc(Box::new(inner.strip_lifetimes())),
            Type::RcMut(inner) => Type::RcMut(Box::new(inner.strip_lifetimes())),
            Type::Arc(inner) => Type::Arc(Box::new(inner.strip_lifetimes())),
            Type::ArcMut(inner) => Type::ArcMut(Box::new(inner.strip_lifetimes())),
            Type::Thread(inner) => Type::Thread(Box::new(inner.strip_lifetimes())),
            Type::HashMap(k, v) => {
                Type::HashMap(Box::new(k.strip_lifetimes()), Box::new(v.strip_lifetimes()))
            }
            Type::HashSet(inner) => Type::HashSet(Box::new(inner.strip_lifetimes())),
            Type::PList(inner) => Type::PList(Box::new(inner.strip_lifetimes())),
            Type::PVec(inner) => Type::PVec(Box::new(inner.strip_lifetimes())),
            Type::PMap(k, v) => {
                Type::PMap(Box::new(k.strip_lifetimes()), Box::new(v.strip_lifetimes()))
            }
            Type::PSet(inner) => Type::PSet(Box::new(inner.strip_lifetimes())),
            Type::Array(inner, len) => Type::Array(Box::new(inner.strip_lifetimes()), *len),
            Type::Tuple(elems) => Type::Tuple(elems.iter().map(Type::strip_lifetimes).collect()),
            Type::Range(inner) => Type::Range(Box::new(inner.strip_lifetimes())),
            Type::Iter(inner) => Type::Iter(Box::new(inner.strip_lifetimes())),
            Type::Future(inner) => Type::Future(Box::new(inner.strip_lifetimes())),
            Type::Ref { mutable, inner } => Type::Ref {
                mutable: *mutable,
                inner: Box::new(inner.strip_lifetimes()),
            },
            Type::Generic { name, args } => Type::Generic {
                name: name.clone(),
                args: args.iter().map(Type::strip_lifetimes).collect(),
            },
            Type::Assoc {
                base,
                trait_key,
                name,
            } => Type::Assoc {
                base: Box::new(base.strip_lifetimes()),
                trait_key: trait_key.clone(),
                name: name.clone(),
            },
            Type::Fn { params, ret } => Type::Fn {
                params: params.iter().map(Type::strip_lifetimes).collect(),
                ret: Box::new(ret.strip_lifetimes()),
            },
            other => other.clone(),
        }
    }

    pub fn rust_name(&self) -> String {
        self.rust_name_with_lifetime(RustLifetimeMode::Elided)
    }

    /// Render the type for a position whose lifetimes participate in a
    /// function signature. `Unified` ties every syntactically visible borrow
    /// to the synthetic lifetime a function emits; `Static` is the
    /// conservative return mode when no input could provide a borrow.
    pub fn rust_name_with_lifetime(&self, lifetime: RustLifetimeMode) -> String {
        self.rust_name_at_lifetime_depth(lifetime, 0)
    }

    fn rust_name_at_lifetime_depth(&self, lifetime: RustLifetimeMode, depth: usize) -> String {
        match self {
            Type::Unit => "()".to_owned(),
            Type::Bool => "bool".to_owned(),
            Type::Char => "char".to_owned(),
            Type::I8 => "i8".to_owned(),
            Type::I16 => "i16".to_owned(),
            Type::I32 => "i32".to_owned(),
            Type::I64 => "i64".to_owned(),
            Type::I128 => "i128".to_owned(),
            Type::Isize => "isize".to_owned(),
            Type::U8 => "u8".to_owned(),
            Type::U16 => "u16".to_owned(),
            Type::U32 => "u32".to_owned(),
            Type::U64 => "u64".to_owned(),
            Type::U128 => "u128".to_owned(),
            Type::Usize => "usize".to_owned(),
            Type::F32 => "f32".to_owned(),
            Type::F64 => "f64".to_owned(),
            Type::Str => match lifetime {
                RustLifetimeMode::Elided => "&str".to_owned(),
                RustLifetimeMode::Unified(name) => format!("&{} str", name),
                RustLifetimeMode::Static => "&'static str".to_owned(),
            },
            Type::String => "String".to_owned(),
            Type::Vec(inner) => format!(
                "Vec<{}>",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::Rc(inner) => format!(
                "std::rc::Rc<{}>",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::RcMut(inner) => format!(
                "std::rc::Rc<std::cell::RefCell<{}>>",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::Arc(inner) => format!(
                "std::sync::Arc<{}>",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::ArcMut(inner) => format!(
                "std::sync::Arc<std::sync::Mutex<{}>>",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::Thread(inner) => format!(
                "std::thread::JoinHandle<{}>",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::Reader => "Box<dyn std::io::BufRead + Send>".to_owned(),
            Type::BigInt => "crate::LustBigInt".to_owned(),
            Type::Rational => "crate::LustRational".to_owned(),
            Type::Complex => "crate::LustComplex".to_owned(),
            Type::SExpr => "crate::LustSExpr".to_owned(),
            Type::Writer => "Box<dyn std::io::Write + Send>".to_owned(),
            Type::HashMap(key, value) => format!(
                "std::collections::HashMap<{}, {}>",
                key.rust_name_at_lifetime_depth(lifetime.clone(), depth),
                value.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::HashSet(inner) => format!(
                "std::collections::HashSet<{}>",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::PList(inner) => format!(
                "crate::LustPList<{}>",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::PVec(inner) => format!(
                "crate::LustPVec<{}>",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::PMap(k, v) => format!(
                "crate::LustPMap<{}, {}>",
                k.rust_name_at_lifetime_depth(lifetime.clone(), depth),
                v.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::PSet(inner) => format!(
                "crate::LustPSet<{}>",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::Array(inner, len) => format!(
                "[{}; {}]",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth),
                len
            ),
            Type::Tuple(elems) => format!(
                "({})",
                elems
                    .iter()
                    .map(|e| e.rust_name_at_lifetime_depth(lifetime.clone(), depth))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Type::Range(inner) => format!(
                "std::ops::Range<{}>",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::Iter(inner) => format!(
                "impl std::iter::Iterator<Item = {}>",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::Future(inner) => format!(
                "impl std::future::Future<Output = {}>",
                inner.rust_name_at_lifetime_depth(lifetime.clone(), depth)
            ),
            Type::Ref { mutable, inner } => {
                let inner_name = inner.rust_name_at_lifetime_depth(lifetime.clone(), depth);
                match (lifetime, mutable) {
                    (RustLifetimeMode::Elided, true) => format!("&mut {}", inner_name),
                    (RustLifetimeMode::Elided, false) => format!("&{}", inner_name),
                    (RustLifetimeMode::Unified(name), true) => {
                        format!("&{} mut {}", name, inner_name)
                    }
                    (RustLifetimeMode::Unified(name), false) => format!("&{} {}", name, inner_name),
                    (RustLifetimeMode::Static, true) => format!("&'static mut {}", inner_name),
                    (RustLifetimeMode::Static, false) => format!("&'static {}", inner_name),
                }
            }
            Type::Struct(name) => crate::ident::rust_type_path(name),
            Type::DynTrait(name) => format!("dyn {}", crate::ident::rust_type_path(name)),
            Type::Generic { name, args } => format!(
                "{}<{}>",
                crate::ident::rust_type_path(name),
                args.iter()
                    .map(|arg| arg.rust_name_at_lifetime_depth(lifetime.clone(), depth))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Type::Param(name) if name == "Self" => "Self".to_owned(),
            Type::Param(name) => crate::ident::rust_type_ident(name),
            Type::Lifetime { lifetime, inner } => {
                let lt = rust_lifetime_ident(lifetime);
                match inner.as_ref() {
                    Type::Str => format!("&{} str", lt),
                    Type::Ref {
                        mutable: true,
                        inner: ref_inner,
                    } => format!(
                        "&{} mut {}",
                        lt,
                        ref_inner.rust_name_at_lifetime_depth(lifetime_mode_clone(lifetime), depth)
                    ),
                    Type::Ref {
                        mutable: false,
                        inner: ref_inner,
                    } => format!(
                        "&{} {}",
                        lt,
                        ref_inner.rust_name_at_lifetime_depth(lifetime_mode_clone(lifetime), depth)
                    ),
                    other => {
                        other.rust_name_at_lifetime_depth(lifetime_mode_clone(lifetime), depth)
                    }
                }
            }
            Type::LifetimeApp {
                name,
                lifetimes,
                args,
            } => {
                let mut rendered = Vec::with_capacity(lifetimes.len() + args.len());
                rendered.extend(lifetimes.iter().map(|lt| rust_lifetime_ident(lt)));
                rendered.extend(
                    args.iter()
                        .map(|arg| arg.rust_name_at_lifetime_depth(lifetime.clone(), depth)),
                );
                format!(
                    "{}<{}>",
                    crate::ident::rust_type_path(name),
                    rendered.join(", ")
                )
            }
            Type::Assoc {
                base,
                trait_key,
                name,
            } => {
                let base_rust = base.rust_name_at_lifetime_depth(lifetime, depth);
                let assoc_rust = crate::ident::rust_type_ident(name);
                if let Some(trait_key) = trait_key {
                    format!(
                        "<{} as {}>::{}",
                        base_rust,
                        crate::ident::rust_type_path(trait_key),
                        assoc_rust
                    )
                } else {
                    format!("{}::{}", base_rust, assoc_rust)
                }
            }
            // Storage representation: boxed trait object. Function parameter
            // and return positions on defns emit `impl Fn` instead — those
            // are the only positions where Rust accepts it, and they keep
            // borrow-capturing closures zero-cost at call boundaries.
            Type::Fn { params, ret } => render_fn_type(params, ret, depth, "Box<dyn "),
            Type::Never => "!".to_owned(),
            Type::InferInt => "i64".to_owned(),
            Type::InferFloat => "f64".to_owned(),
            Type::Error => "()".to_owned(),
        }
    }

    /// The `impl Fn` rendering valid in defn parameter and return position.
    /// Unlike the boxed form it needs no allocation and places no 'static
    /// requirement on captures, so borrow-capturing closures pass freely.
    pub fn rust_impl_fn_name(&self) -> String {
        self.rust_impl_fn_name_with_lifetime(RustLifetimeMode::Elided)
    }

    /// The `impl Fn` rendering valid in defn parameter and return position,
    /// using the same lifetime mode as the enclosing signature.
    pub fn rust_impl_fn_name_with_lifetime(&self, lifetime: RustLifetimeMode) -> String {
        self.rust_impl_fn_name_at_lifetime_depth(lifetime, 0)
    }

    fn rust_impl_fn_name_at_lifetime_depth(
        &self,
        lifetime: RustLifetimeMode,
        depth: usize,
    ) -> String {
        match self {
            Type::Fn { params, ret } => render_fn_type(params, ret, depth, "impl "),
            _ => self.rust_name_at_lifetime_depth(lifetime, depth),
        }
    }

    /// Render the bare callable trait reference for a closure type, suitable
    /// for a where-clause bound. Unlike rust_name this omits the Box<dyn ...>
    /// storage wrapper.
    pub fn rust_fn_trait_name(&self) -> String {
        match self {
            Type::Fn { params, ret } => render_fn_type(params, ret, 0, ""),
            _ => unreachable!("rust_fn_trait_name requires a closure type"),
        }
    }

    /// Whether the type syntactically contains a lifetime-carrying borrow.
    /// When surface lifetimes are omitted, this is an emission/test
    /// predicate rather than a precise ownership proof; rustc remains the
    /// authority for whether a particular use is valid.
    pub fn contains_borrow(&self) -> bool {
        match self {
            Type::Str | Type::Ref { .. } => true,
            Type::Vec(inner)
            | Type::Range(inner)
            | Type::Rc(inner)
            | Type::RcMut(inner)
            | Type::Arc(inner)
            | Type::ArcMut(inner)
            | Type::Thread(inner) => inner.contains_borrow(),
            Type::HashSet(inner) => inner.contains_borrow(),
            Type::PList(inner)
            | Type::PVec(inner)
            | Type::PSet(inner)
            | Type::Array(inner, _)
            | Type::Iter(inner)
            | Type::Future(inner) => inner.contains_borrow(),
            Type::PMap(k, v) => k.contains_borrow() || v.contains_borrow(),
            Type::Tuple(elems) => elems.iter().any(Type::contains_borrow),
            Type::HashMap(key, value) => key.contains_borrow() || value.contains_borrow(),
            Type::Generic { args, .. } => args.iter().any(Type::contains_borrow),
            Type::Lifetime { lifetime, inner } => lifetime != "'static" && inner.contains_borrow(),
            Type::LifetimeApp {
                lifetimes, args, ..
            } => {
                lifetimes.iter().any(|lt| lt != "'static") || args.iter().any(Type::contains_borrow)
            }
            Type::Assoc { base, .. } => base.contains_borrow(),
            // A closure type's own parameter/return borrows belong to the
            // closure's calling convention, not to the outer value that
            // carries the closure. render_fn_type gives those inner borrows
            // their own elided, static, or higher-ranked lifetimes.
            Type::Fn { .. } => false,
            _ => false,
        }
    }

    pub fn language_name(&self) -> String {
        match self {
            Type::Unit => "unit".to_owned(),
            Type::Bool => "bool".to_owned(),
            Type::Char => "char".to_owned(),
            Type::I8 => "i8".to_owned(),
            Type::I16 => "i16".to_owned(),
            Type::I32 => "i32".to_owned(),
            Type::I64 => "i64".to_owned(),
            Type::I128 => "i128".to_owned(),
            Type::Isize => "isize".to_owned(),
            Type::U8 => "u8".to_owned(),
            Type::U16 => "u16".to_owned(),
            Type::U32 => "u32".to_owned(),
            Type::U64 => "u64".to_owned(),
            Type::U128 => "u128".to_owned(),
            Type::Usize => "usize".to_owned(),
            Type::F32 => "f32".to_owned(),
            Type::F64 => "f64".to_owned(),
            Type::Str => "str".to_owned(),
            Type::String => "string".to_owned(),
            Type::Vec(inner) => format!("(vec {})", inner.language_name()),
            Type::Rc(inner) => format!("(rc {})", inner.language_name()),
            Type::RcMut(inner) => format!("(rc-mut {})", inner.language_name()),
            Type::Arc(inner) => format!("(arc {})", inner.language_name()),
            Type::ArcMut(inner) => format!("(arc-mut {})", inner.language_name()),
            Type::Thread(inner) => format!("(thread {})", inner.language_name()),
            Type::Reader => "reader".to_owned(),
            Type::BigInt => "bigint".to_owned(),
            Type::Rational => "rational".to_owned(),
            Type::Complex => "complex".to_owned(),
            Type::SExpr => "sexpr".to_owned(),
            Type::Writer => "writer".to_owned(),
            Type::HashMap(key, value) => format!(
                "(hashmap {} {})",
                key.language_name(),
                value.language_name()
            ),
            Type::HashSet(inner) => format!("(hashset {})", inner.language_name()),
            Type::PList(inner) => format!("(plist {})", inner.language_name()),
            Type::PVec(inner) => format!("(pvec {})", inner.language_name()),
            Type::PMap(k, v) => format!("(pmap {} {})", k.language_name(), v.language_name()),
            Type::PSet(inner) => format!("(pset {})", inner.language_name()),
            Type::Array(inner, len) => format!("(array {} {})", inner.language_name(), len),
            Type::Tuple(elems) => format!(
                "(tuple {})",
                elems
                    .iter()
                    .map(Type::language_name)
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            Type::Range(inner) => format!("(range {})", inner.language_name()),
            Type::Iter(inner) => format!("(iter {})", inner.language_name()),
            Type::Future(inner) => format!("(future {})", inner.language_name()),
            Type::Ref { mutable, inner } => {
                if *mutable {
                    format!("(mutref {})", inner.language_name())
                } else {
                    format!("(ref {})", inner.language_name())
                }
            }
            Type::Struct(name) => name.clone(),
            Type::DynTrait(name) => format!("(dyn {})", name),
            Type::Generic { name, args } => format!(
                "({} {})",
                name,
                args.iter()
                    .map(Type::language_name)
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            Type::Param(name) => name.clone(),
            Type::Lifetime { lifetime, inner } => match inner.as_ref() {
                Type::Str => format!("(str {})", lifetime),
                Type::Ref {
                    mutable: false,
                    inner: ref_inner,
                } => format!("(ref {} {})", lifetime, ref_inner.language_name()),
                Type::Ref {
                    mutable: true,
                    inner: ref_inner,
                } => format!("(mutref {} {})", lifetime, ref_inner.language_name()),
                other => other.language_name(),
            },
            Type::LifetimeApp {
                name,
                lifetimes,
                args,
            } => {
                let mut parts = Vec::with_capacity(lifetimes.len() + args.len());
                parts.extend(lifetimes.iter().cloned());
                parts.extend(args.iter().map(Type::language_name));
                format!("({} {})", name, parts.join(" "))
            }
            Type::Assoc {
                base,
                trait_key: Some(trait_key),
                name,
            } => format!("(assoc {} {} {})", base.language_name(), trait_key, name),
            Type::Assoc {
                base,
                trait_key: None,
                name,
            } => format!("(assoc {} {})", base.language_name(), name),
            Type::Fn { params, ret } => format!(
                "(fn ({}) {})",
                params
                    .iter()
                    .map(Type::language_name)
                    .collect::<Vec<_>>()
                    .join(" "),
                ret.language_name()
            ),
            Type::Never => "never".to_owned(),
            Type::InferInt => "<infer-int>".to_owned(),
            Type::InferFloat => "<infer-float>".to_owned(),
            Type::Error => "<error>".to_owned(),
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.language_name())
    }
}

fn fn_type_lifetime_mode(params: &[Type], ret: &Type, depth: usize) -> RustLifetimeMode {
    if !ret.contains_borrow() {
        RustLifetimeMode::Elided
    } else if params.iter().any(Type::contains_borrow) {
        let name = if depth == 0 {
            "'__lustfn".to_owned()
        } else {
            format!("'__lustfn{}", depth)
        };
        RustLifetimeMode::Unified(name)
    } else {
        RustLifetimeMode::Static
    }
}

/// Render a closure type. Borrowing closure inputs/outputs use a local
/// higher-ranked lifetime rather than the enclosing function's lifetime:
/// `impl Fn(&str) -> &str` means "for any input borrow", not "borrowed from
/// the outer function's caller". Depth-numbered names avoid lifetime
/// shadowing in curried/nested closure types.
fn render_fn_type(params: &[Type], ret: &Type, depth: usize, prefix: &str) -> String {
    let mode = fn_type_lifetime_mode(params, ret, depth);
    let quantifier = match &mode {
        RustLifetimeMode::Unified(name) => format!("for<{}> ", name),
        RustLifetimeMode::Elided | RustLifetimeMode::Static => String::new(),
    };
    let rendered_params = params
        .iter()
        .map(|param| param.rust_name_at_lifetime_depth(mode.clone(), depth + 1))
        .collect::<Vec<_>>()
        .join(", ");
    let rendered_ret = ret.rust_name_at_lifetime_depth(mode, depth + 1);
    let suffix = format!("Fn({}) -> {}", rendered_params, rendered_ret);
    match prefix {
        "impl " => format!("impl {}{}", quantifier, suffix),
        "Box<dyn " => format!("Box<dyn {}{}>", quantifier, suffix),
        "" => format!("{}{}", quantifier, suffix),
        _ => unreachable!("unknown fn rendering prefix"),
    }
}

/// Peel outer surface references and return the terminal type. Type::Str is
/// already a borrowed slice rather than a Type::Ref layer, so it remains
/// terminal here.
fn reference_terminal(ty: &Type) -> &Type {
    match ty {
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => reference_terminal(inner),
        other => other,
    }
}

/// Whether a type is a surface reference chain ending at owned string.
pub fn reference_to_string(ty: &Type) -> bool {
    matches!(ty.strip_lifetimes(), Type::Ref { .. })
        && matches!(reference_terminal(ty), Type::String)
}

/// Whether a type is a surface reference chain ending at a string slice.
pub fn reference_to_str(ty: &Type) -> bool {
    matches!(ty.strip_lifetimes(), Type::Ref { .. }) && matches!(reference_terminal(ty), Type::Str)
}

/// Count the surface reference layers around a value. Type::Str itself is
/// not counted: it is already the slice type those layers may dereference to.
pub fn surface_reference_depth(ty: &Type) -> usize {
    match ty {
        Type::Ref { inner, .. } => 1 + surface_reference_depth(inner),
        Type::Lifetime { inner, .. } => surface_reference_depth(inner),
        _ => 0,
    }
}

pub fn unify(left: &Type, right: &Type) -> Option<Type> {
    if left == right {
        return Some(left.clone());
    }
    match (left, right) {
        (Type::Error, other) | (other, Type::Error) => Some(other.clone()),
        (Type::Never, other) | (other, Type::Never) => Some(other.clone()),
        (Type::InferInt, other) if other.is_integer() => Some(other.clone()),
        (other, Type::InferInt) if other.is_integer() => Some(other.clone()),
        (Type::InferFloat, other) if other.is_float() => Some(other.clone()),
        (other, Type::InferFloat) if other.is_float() => Some(other.clone()),
        (Type::InferInt, Type::InferInt) => Some(Type::InferInt),
        (Type::InferFloat, Type::InferFloat) => Some(Type::InferFloat),
        // Owned string is the join of borrowed and owned strings: the
        // borrowed side coerces with a mechanical allocation, mirroring how
        // Rust's own String/&str boundary resolves at owned positions.
        (Type::Str, Type::String) | (Type::String, Type::Str) => Some(Type::String),
        // A reference to an owned string dereferences into a string slice,
        // exactly as &String coerces to &str in Rust. References to str peel
        // one mechanical layer as well. The owned value itself is not part of
        // this coercion: callers write (ref value) explicitly, keeping the
        // borrow visible rather than silently moving or borrowing it.
        (Type::Str, other) | (other, Type::Str)
            if reference_to_string(other) || reference_to_str(other) =>
        {
            Some(Type::Str)
        }
        // A mutable reference joins into the shared-reference expectation:
        // rustc reborrows &mut as & automatically and the source stays
        // usable, so this coercion is total and free. The reverse direction
        // is correctly absent — shared references never widen to mutable.
        (
            Type::Ref {
                mutable: true,
                inner: mutable_inner,
            },
            Type::Ref {
                mutable: false,
                inner: shared_inner,
            },
        ) if mutable_inner == shared_inner => Some(Type::Ref {
            mutable: false,
            inner: shared_inner.clone(),
        }),
        (
            Type::Fn {
                params: left_params,
                ret: left_ret,
            },
            Type::Fn {
                params: right_params,
                ret: right_ret,
            },
        ) if left_params.len() == right_params.len() => {
            let mut params = Vec::new();
            for (left_param, right_param) in left_params.iter().zip(right_params) {
                params.push(unify(left_param, right_param)?);
            }
            Some(Type::Fn {
                params,
                ret: Box::new(unify(left_ret, right_ret)?),
            })
        }
        // Composite containers join structurally through the strict inner
        // rule: inference atoms (never, error, infer-int/float) resolve,
        // but the value-level coercions above do not apply inside a
        // container — Vec<String> is not a supertype of Vec<&str>, so
        // widening there would miscompile.
        _ => unify_strict_composite(left, right),
    }
}

/// Strict structural join used inside composite containers: inference atoms
/// (never, error, infer-int/float) and lifetime wrappers resolve, but
/// value-level coercions like str-to-string do not — container element types
/// are invariant in Rust, so a coercion valid at the top level is unsound
/// one level down.
pub fn unify_strict(left: &Type, right: &Type) -> Option<Type> {
    if left == right {
        return Some(left.clone());
    }
    match (left, right) {
        (Type::Error, other) | (other, Type::Error) => Some(other.clone()),
        (Type::Never, other) | (other, Type::Never) => Some(other.clone()),
        (Type::InferInt, other) if other.is_integer() => Some(other.clone()),
        (other, Type::InferInt) if other.is_integer() => Some(other.clone()),
        (Type::InferFloat, other) if other.is_float() => Some(other.clone()),
        (other, Type::InferFloat) if other.is_float() => Some(other.clone()),
        (Type::InferInt, Type::InferInt) => Some(Type::InferInt),
        (Type::InferFloat, Type::InferFloat) => Some(Type::InferFloat),
        (Type::Lifetime { inner, .. }, other) => unify_strict(inner, other),
        (other, Type::Lifetime { lifetime, inner }) => {
            let joined = unify_strict(other, inner)?;
            Some(Type::Lifetime {
                lifetime: lifetime.clone(),
                inner: Box::new(joined),
            })
        }
        (
            Type::LifetimeApp {
                name: left_name,
                args: left_args,
                ..
            },
            Type::LifetimeApp {
                name: right_name,
                lifetimes: right_lifetimes,
                args: right_args,
            },
        ) if left_name == right_name && left_args.len() == right_args.len() => {
            let mut args = Vec::new();
            for (left_arg, right_arg) in left_args.iter().zip(right_args) {
                args.push(unify_strict(left_arg, right_arg)?);
            }
            Some(Type::LifetimeApp {
                name: right_name.clone(),
                lifetimes: right_lifetimes.clone(),
                args,
            })
        }
        (left, right) => unify_strict_composite(left, right),
    }
}

fn unify_strict_composite(left: &Type, right: &Type) -> Option<Type> {
    match (left, right) {
        (Type::Vec(left_inner), Type::Vec(right_inner)) => {
            Some(Type::Vec(Box::new(unify_strict(left_inner, right_inner)?)))
        }
        (Type::Rc(left_inner), Type::Rc(right_inner)) => {
            Some(Type::Rc(Box::new(unify_strict(left_inner, right_inner)?)))
        }
        (Type::RcMut(left_inner), Type::RcMut(right_inner)) => Some(Type::RcMut(Box::new(
            unify_strict(left_inner, right_inner)?,
        ))),
        (Type::Arc(left_inner), Type::Arc(right_inner)) => {
            Some(Type::Arc(Box::new(unify_strict(left_inner, right_inner)?)))
        }
        (Type::ArcMut(left_inner), Type::ArcMut(right_inner)) => Some(Type::ArcMut(Box::new(
            unify_strict(left_inner, right_inner)?,
        ))),
        (Type::Thread(left_inner), Type::Thread(right_inner)) => Some(Type::Thread(Box::new(
            unify_strict(left_inner, right_inner)?,
        ))),
        (Type::HashSet(left_inner), Type::HashSet(right_inner)) => Some(Type::HashSet(Box::new(
            unify_strict(left_inner, right_inner)?,
        ))),
        (Type::PList(left_inner), Type::PList(right_inner)) => Some(Type::PList(Box::new(
            unify_strict(left_inner, right_inner)?,
        ))),
        (Type::PVec(left_inner), Type::PVec(right_inner)) => {
            Some(Type::PVec(Box::new(unify_strict(left_inner, right_inner)?)))
        }
        (Type::PSet(left_inner), Type::PSet(right_inner)) => {
            Some(Type::PSet(Box::new(unify_strict(left_inner, right_inner)?)))
        }
        (Type::Array(left_inner, left_len), Type::Array(right_inner, right_len))
            if left_len == right_len =>
        {
            Some(Type::Array(
                Box::new(unify_strict(left_inner, right_inner)?),
                *left_len,
            ))
        }
        (Type::Tuple(left), Type::Tuple(right)) if left.len() == right.len() => {
            let mut out = Vec::with_capacity(left.len());
            for (l, r) in left.iter().zip(right.iter()) {
                out.push(unify_strict(l, r)?);
            }
            Some(Type::Tuple(out))
        }
        (Type::PMap(lk, lv), Type::PMap(rk, rv)) => Some(Type::PMap(
            Box::new(unify_strict(lk, rk)?),
            Box::new(unify_strict(lv, rv)?),
        )),
        (Type::Range(left_inner), Type::Range(right_inner)) => Some(Type::Range(Box::new(
            unify_strict(left_inner, right_inner)?,
        ))),
        (Type::Iter(left_inner), Type::Iter(right_inner)) => {
            Some(Type::Iter(Box::new(unify_strict(left_inner, right_inner)?)))
        }
        (Type::Future(left_inner), Type::Future(right_inner)) => Some(Type::Future(Box::new(
            unify_strict(left_inner, right_inner)?,
        ))),
        (Type::HashMap(left_key, left_value), Type::HashMap(right_key, right_value)) => {
            Some(Type::HashMap(
                Box::new(unify_strict(left_key, right_key)?),
                Box::new(unify_strict(left_value, right_value)?),
            ))
        }
        (
            Type::Generic {
                name: left_name,
                args: left_args,
            },
            Type::Generic {
                name: right_name,
                args: right_args,
            },
        ) if left_name == right_name && left_args.len() == right_args.len() => {
            let mut args = Vec::new();
            for (left_arg, right_arg) in left_args.iter().zip(right_args) {
                args.push(unify_strict(left_arg, right_arg)?);
            }
            Some(Type::Generic {
                name: left_name.clone(),
                args,
            })
        }
        (
            Type::Fn {
                params: left_params,
                ret: left_ret,
            },
            Type::Fn {
                params: right_params,
                ret: right_ret,
            },
        ) if left_params.len() == right_params.len() => {
            let mut params = Vec::new();
            for (left_param, right_param) in left_params.iter().zip(right_params) {
                params.push(unify_strict(left_param, right_param)?);
            }
            Some(Type::Fn {
                params,
                ret: Box::new(unify_strict(left_ret, right_ret)?),
            })
        }
        (
            Type::Assoc {
                base: left_base,
                trait_key: left_trait,
                name: left_name,
            },
            Type::Assoc {
                base: right_base,
                trait_key: right_trait,
                name: right_name,
            },
        ) if left_trait == right_trait && left_name == right_name => Some(Type::Assoc {
            base: Box::new(unify_strict(left_base, right_base)?),
            trait_key: left_trait.clone(),
            name: left_name.clone(),
        }),
        _ => None,
    }
}

pub fn parse_type(expr: &Expr) -> Result<Type, Diagnostic> {
    let mut refs = Vec::new();
    parse_type_with_refs(expr, &mut refs)
}

/// Parse surface type syntax, recording every capitalized type-name token
/// (user types and type parameters alike — classification happens later
/// against the program's struct/enum registries).
pub fn parse_type_with_refs(expr: &Expr, refs: &mut Vec<TypeNameRef>) -> Result<Type, Diagnostic> {
    match &expr.kind {
        ExprKind::Symbol(name) => match name.as_str() {
            "unit" => Ok(Type::Unit),
            "bool" => Ok(Type::Bool),
            "char" => Ok(Type::Char),
            "i8" => Ok(Type::I8),
            "i16" => Ok(Type::I16),
            "i32" => Ok(Type::I32),
            "i64" => Ok(Type::I64),
            "i128" => Ok(Type::I128),
            "isize" => Ok(Type::Isize),
            "u8" => Ok(Type::U8),
            "u16" => Ok(Type::U16),
            "u32" => Ok(Type::U32),
            "u64" => Ok(Type::U64),
            "u128" => Ok(Type::U128),
            "usize" => Ok(Type::Usize),
            "f32" => Ok(Type::F32),
            "f64" => Ok(Type::F64),
            "str" => Ok(Type::Str),
            "string" => Ok(Type::String),
            "never" => Ok(Type::Never),
            "reader" => Ok(Type::Reader),
            "bigint" => Ok(Type::BigInt),
            "rational" => Ok(Type::Rational),
            "complex" => Ok(Type::Complex),
            "sexpr" => Ok(Type::SExpr),
            "writer" => Ok(Type::Writer),
            _ if is_type_reference_name(name) => {
                refs.push(TypeNameRef {
                    name: name.clone(),
                    span: expr.span,
                    module: String::new(),
                    assoc_proj: None,
                });
                Ok(Type::Struct(name.clone()))
            }
            _ => Err(Diagnostic::error(
                "LST2002",
                format!("unknown type '{}'", name),
                Some(expr.span),
            )
            .expected("a primitive type, type constructor application, (vec T), (ref T), (mutref T), or a defined struct/enum type")
            .actual(name.clone())),
        },
        ExprKind::List(items) => {
            let Some(head) = items.first().and_then(Expr::as_symbol) else {
                return Err(invalid_type(expr));
            };
            if head == "fn" {
                if items.len() != 3 {
                    return Err(invalid_type(expr));
                }
                let Some(param_items) = items[1].as_list() else {
                    return Err(invalid_type(expr));
                };
                let mut params = Vec::new();
                for param in param_items {
                    params.push(parse_type_with_refs(param, refs)?);
                }
                let ret = parse_type_with_refs(&items[2], refs)?;
                return Ok(Type::Fn {
                    params,
                    ret: Box::new(ret),
                });
            }
            if head == "str" && items.len() == 2 {
                let Some(lt) = items[1].as_symbol().filter(|s| is_lifetime_token(s)) else {
                    return Err(invalid_type(expr));
                };
                return Ok(Type::Lifetime {
                    lifetime: lt.to_owned(),
                    inner: Box::new(Type::Str),
                });
            }
            if matches!(head, "ref" | "mutref")
                && items.len() == 3
                && let Some(lt) = items[1].as_symbol().filter(|s| is_lifetime_token(s))
            {
                let inner = parse_type_with_refs(&items[2], refs)?;
                return Ok(Type::Lifetime {
                    lifetime: lt.to_owned(),
                    inner: Box::new(Type::Ref {
                        mutable: head == "mutref",
                        inner: Box::new(inner),
                    }),
                });
            }
            if matches!(
                head,
                "vec" | "ref" | "mutref" | "rc" | "rc-mut" | "hashset" | "plist" | "pvec"
                | "pset" | "iter" | "future" | "arc" | "arc-mut"
                    | "thread"
            ) {
                if items.len() != 2 {
                    return Err(invalid_type(expr));
                }
                let inner = parse_type_with_refs(&items[1], refs)?;
                return match head {
                    "vec" => Ok(Type::Vec(Box::new(inner))),
                    "rc" => Ok(Type::Rc(Box::new(inner))),
                    "rc-mut" => Ok(Type::RcMut(Box::new(inner))),
                    "arc" => Ok(Type::Arc(Box::new(inner))),
                    "arc-mut" => Ok(Type::ArcMut(Box::new(inner))),
                    "thread" => Ok(Type::Thread(Box::new(inner))),
                    "hashset" => Ok(Type::HashSet(Box::new(inner))),
                    "plist" => Ok(Type::PList(Box::new(inner))),
                    "pvec" => Ok(Type::PVec(Box::new(inner))),
                    "pset" => Ok(Type::PSet(Box::new(inner))),
                    "iter" => Ok(Type::Iter(Box::new(inner))),
                    "future" => Ok(Type::Future(Box::new(inner))),
                    "ref" => Ok(Type::Ref {
                        mutable: false,
                        inner: Box::new(inner),
                    }),
                    "mutref" => Ok(Type::Ref {
                        mutable: true,
                        inner: Box::new(inner),
                    }),
                    _ => unreachable!(),
                };
            }
            if head == "dyn" {
                if items.len() != 2 {
                    return Err(invalid_type(expr));
                }
                let Some(trait_name) = items[1].as_symbol() else {
                    return Err(invalid_type(expr));
                };
                if !is_type_name(trait_name) {
                    return Err(invalid_type(expr));
                }
                refs.push(TypeNameRef {
                    name: trait_name.to_owned(),
                    span: items[1].span,
                    module: String::new(),
                    assoc_proj: None,
                });
                return Ok(Type::DynTrait(trait_name.to_owned()));
            }
            if head == "array" {
                if items.len() != 3 {
                    return Err(invalid_type(expr));
                }
                let inner = parse_type_with_refs(&items[1], refs)?;
                let len = match &items[2].kind {
                    ExprKind::Integer(raw) => raw.replace('_', "").parse::<usize>().ok(),
                    _ => None,
                }
                .ok_or_else(|| {
                    Diagnostic::error(
                        "LST2048",
                        "fixed-size array length must be a non-negative integer literal",
                        Some(items[2].span),
                    )
                    .expected("(array T N)")
                })?;
                return Ok(Type::Array(Box::new(inner), len));
            }
            if head == "tuple" {
                if items.len() < 3 {
                    return Err(Diagnostic::error(
                        "LST2002",
                        "tuple type requires at least two element types",
                        Some(expr.span),
                    )
                    .expected("(tuple A B ...)"));
                }
                let mut elems = Vec::with_capacity(items.len() - 1);
                for item in &items[1..] {
                    elems.push(parse_type_with_refs(item, refs)?);
                }
                return Ok(Type::Tuple(elems));
            }
            if head == "pmap" {
                if items.len() != 3 {
                    return Err(invalid_type(expr));
                }
                let key = parse_type_with_refs(&items[1], refs)?;
                let value = parse_type_with_refs(&items[2], refs)?;
                return Ok(Type::PMap(Box::new(key), Box::new(value)));
            }
            if head == "hashmap" {
                if items.len() != 3 {
                    return Err(invalid_type(expr));
                }
                let key = parse_type_with_refs(&items[1], refs)?;
                let value = parse_type_with_refs(&items[2], refs)?;
                return Ok(Type::HashMap(Box::new(key), Box::new(value)));
            }
            if head == "assoc" {
                let base_name_hint = |ty: &Type| match ty {
                    Type::Param(p) => Some(p.clone()),
                    Type::Struct(s) | Type::Generic { name: s, .. } => Some(s.clone()),
                    _ => None,
                };
                if items.len() == 3 {
                    let base = parse_type_with_refs(&items[1], refs)?;
                    let Some(assoc_name) = items[2].as_symbol() else {
                        return Err(invalid_type(expr));
                    };
                    if !is_type_name(assoc_name) {
                        return Err(invalid_type(expr));
                    }
                    refs.push(TypeNameRef {
                        name: assoc_name.to_owned(),
                        span: items[2].span,
                        module: String::new(),
                        assoc_proj: Some(AssocProjHint {
                            base_name: base_name_hint(&base),
                            trait_name: None,
                        }),
                    });
                    return Ok(Type::Assoc {
                        base: Box::new(base),
                        trait_key: None,
                        name: assoc_name.to_owned(),
                    });
                }
                if items.len() == 4 {
                    let base = parse_type_with_refs(&items[1], refs)?;
                    let Some(trait_name) = items[2].as_symbol() else {
                        return Err(invalid_type(expr));
                    };
                    let Some(assoc_name) = items[3].as_symbol() else {
                        return Err(invalid_type(expr));
                    };
                    if !is_type_reference_name(trait_name) || !is_type_name(assoc_name) {
                        return Err(invalid_type(expr));
                    }
                    refs.push(TypeNameRef {
                        name: assoc_name.to_owned(),
                        span: items[3].span,
                        module: String::new(),
                        assoc_proj: Some(AssocProjHint {
                            base_name: base_name_hint(&base),
                            trait_name: Some(trait_name.to_owned()),
                        }),
                    });
                    return Ok(Type::Assoc {
                        base: Box::new(base),
                        trait_key: Some(trait_name.to_owned()),
                        name: assoc_name.to_owned(),
                    });
                }
                return Err(invalid_type(expr));
            }
            if is_type_reference_name(head) && items.len() >= 2 {
                refs.push(TypeNameRef {
                    name: head.to_owned(),
                    span: items[0].span,
                    module: String::new(),
                    assoc_proj: None,
                });
                let mut lifetimes = Vec::new();
                let mut index = 1;
                while index < items.len()
                    && let Some(lt) = items[index].as_symbol().filter(|s| is_lifetime_token(s))
                {
                    lifetimes.push(lt.to_owned());
                    index += 1;
                }
                let mut args = Vec::new();
                for argument in &items[index..] {
                    args.push(parse_type_with_refs(argument, refs)?);
                }
                if !lifetimes.is_empty() {
                    return Ok(Type::LifetimeApp {
                        name: head.to_owned(),
                        lifetimes,
                        args,
                    });
                }
                return Ok(Type::Generic {
                    name: head.to_owned(),
                    args,
                });
            }
            Err(invalid_type(expr))
        }
        _ => Err(invalid_type(expr)),
    }
}

pub fn qualify_type_params(ty: &Type, type_params: &[String]) -> Type {
    match ty {
        Type::Struct(name) if type_params.iter().any(|param| param == name) => {
            Type::Param(name.clone())
        }
        Type::Vec(inner) => Type::Vec(Box::new(qualify_type_params(inner, type_params))),
        Type::Rc(inner) => Type::Rc(Box::new(qualify_type_params(inner, type_params))),
        Type::RcMut(inner) => Type::RcMut(Box::new(qualify_type_params(inner, type_params))),
        Type::Arc(inner) => Type::Arc(Box::new(qualify_type_params(inner, type_params))),
        Type::ArcMut(inner) => Type::ArcMut(Box::new(qualify_type_params(inner, type_params))),
        Type::Thread(inner) => Type::Thread(Box::new(qualify_type_params(inner, type_params))),
        Type::HashMap(key, value) => Type::HashMap(
            Box::new(qualify_type_params(key, type_params)),
            Box::new(qualify_type_params(value, type_params)),
        ),
        Type::HashSet(inner) => Type::HashSet(Box::new(qualify_type_params(inner, type_params))),
        Type::PList(inner) => Type::PList(Box::new(qualify_type_params(inner, type_params))),
        Type::PVec(inner) => Type::PVec(Box::new(qualify_type_params(inner, type_params))),
        Type::PSet(inner) => Type::PSet(Box::new(qualify_type_params(inner, type_params))),
        Type::Array(inner, len) => {
            Type::Array(Box::new(qualify_type_params(inner, type_params)), *len)
        }
        Type::Tuple(elems) => Type::Tuple(
            elems
                .iter()
                .map(|e| qualify_type_params(e, type_params))
                .collect(),
        ),
        Type::Iter(inner) => Type::Iter(Box::new(qualify_type_params(inner, type_params))),
        Type::Future(inner) => Type::Future(Box::new(qualify_type_params(inner, type_params))),
        Type::PMap(k, v) => Type::PMap(
            Box::new(qualify_type_params(k, type_params)),
            Box::new(qualify_type_params(v, type_params)),
        ),
        Type::Ref { mutable, inner } => Type::Ref {
            mutable: *mutable,
            inner: Box::new(qualify_type_params(inner, type_params)),
        },
        Type::Generic { name, args } => Type::Generic {
            name: name.clone(),
            args: args
                .iter()
                .map(|argument| qualify_type_params(argument, type_params))
                .collect(),
        },
        Type::Lifetime { lifetime, inner } => Type::Lifetime {
            lifetime: lifetime.clone(),
            inner: Box::new(qualify_type_params(inner, type_params)),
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
                .map(|argument| qualify_type_params(argument, type_params))
                .collect(),
        },
        Type::Assoc {
            base,
            trait_key,
            name,
        } => Type::Assoc {
            base: Box::new(qualify_type_params(base, type_params)),
            trait_key: trait_key.clone(),
            name: name.clone(),
        },
        Type::Fn { params, ret } => Type::Fn {
            params: params
                .iter()
                .map(|param| qualify_type_params(param, type_params))
                .collect(),
            ret: Box::new(qualify_type_params(ret, type_params)),
        },
        _ => ty.clone(),
    }
}

pub fn substitute_type(ty: &Type, substitutions: &HashMap<String, Type>) -> Type {
    match ty {
        Type::Param(name) => substitutions
            .get(name)
            .cloned()
            .unwrap_or_else(|| ty.clone()),
        Type::Vec(inner) => Type::Vec(Box::new(substitute_type(inner, substitutions))),
        Type::Rc(inner) => Type::Rc(Box::new(substitute_type(inner, substitutions))),
        Type::RcMut(inner) => Type::RcMut(Box::new(substitute_type(inner, substitutions))),
        Type::Arc(inner) => Type::Arc(Box::new(substitute_type(inner, substitutions))),
        Type::ArcMut(inner) => Type::ArcMut(Box::new(substitute_type(inner, substitutions))),
        Type::Thread(inner) => Type::Thread(Box::new(substitute_type(inner, substitutions))),
        Type::HashMap(key, value) => Type::HashMap(
            Box::new(substitute_type(key, substitutions)),
            Box::new(substitute_type(value, substitutions)),
        ),
        Type::HashSet(inner) => Type::HashSet(Box::new(substitute_type(inner, substitutions))),
        Type::PList(inner) => Type::PList(Box::new(substitute_type(inner, substitutions))),
        Type::PVec(inner) => Type::PVec(Box::new(substitute_type(inner, substitutions))),
        Type::PSet(inner) => Type::PSet(Box::new(substitute_type(inner, substitutions))),
        Type::Array(inner, len) => {
            Type::Array(Box::new(substitute_type(inner, substitutions)), *len)
        }
        Type::Tuple(elems) => Type::Tuple(
            elems
                .iter()
                .map(|e| substitute_type(e, substitutions))
                .collect(),
        ),
        Type::Iter(inner) => Type::Iter(Box::new(substitute_type(inner, substitutions))),
        Type::Future(inner) => Type::Future(Box::new(substitute_type(inner, substitutions))),
        Type::PMap(k, v) => Type::PMap(
            Box::new(substitute_type(k, substitutions)),
            Box::new(substitute_type(v, substitutions)),
        ),
        Type::Ref { mutable, inner } => Type::Ref {
            mutable: *mutable,
            inner: Box::new(substitute_type(inner, substitutions)),
        },
        Type::Generic { name, args } => Type::Generic {
            name: name.clone(),
            args: args
                .iter()
                .map(|argument| substitute_type(argument, substitutions))
                .collect(),
        },
        Type::Lifetime { lifetime, inner } => Type::Lifetime {
            lifetime: lifetime.clone(),
            inner: Box::new(substitute_type(inner, substitutions)),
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
                .map(|argument| substitute_type(argument, substitutions))
                .collect(),
        },
        Type::Assoc {
            base,
            trait_key,
            name,
        } => Type::Assoc {
            base: Box::new(substitute_type(base, substitutions)),
            trait_key: trait_key.clone(),
            name: name.clone(),
        },
        Type::Fn { params, ret } => Type::Fn {
            params: params
                .iter()
                .map(|param| substitute_type(param, substitutions))
                .collect(),
            ret: Box::new(substitute_type(ret, substitutions)),
        },
        _ => ty.clone(),
    }
}

pub fn lifetime_names(ty: &Type, output: &mut Vec<String>) {
    match ty {
        Type::Lifetime { lifetime, inner } => {
            if lifetime != "'static"
                && lifetime != "'_"
                && !output.iter().any(|existing| existing == lifetime)
            {
                output.push(lifetime.clone());
            }
            lifetime_names(inner, output);
        }
        Type::LifetimeApp {
            lifetimes, args, ..
        } => {
            for lifetime in lifetimes {
                if lifetime != "'static"
                    && lifetime != "'_"
                    && !output.iter().any(|existing| existing == lifetime)
                {
                    output.push(lifetime.clone());
                }
            }
            for argument in args {
                lifetime_names(argument, output);
            }
        }
        Type::Vec(inner)
        | Type::Range(inner)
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
        | Type::Iter(inner)
        | Type::Future(inner) => lifetime_names(inner, output),
        Type::PMap(k, v) => {
            lifetime_names(k, output);
            lifetime_names(v, output);
        }
        Type::Tuple(elems) => {
            for e in elems {
                lifetime_names(e, output);
            }
        }
        Type::HashMap(key, value) => {
            lifetime_names(key, output);
            lifetime_names(value, output);
        }
        Type::Ref { inner, .. } => lifetime_names(inner, output),
        Type::Generic { args, .. } => {
            for argument in args {
                lifetime_names(argument, output);
            }
        }
        Type::Assoc { base, .. } => lifetime_names(base, output),
        Type::Fn { params, ret } => {
            for param in params {
                lifetime_names(param, output);
            }
            lifetime_names(ret, output);
        }
        _ => {}
    }
}

pub fn type_param_names(ty: &Type, output: &mut Vec<String>) {
    match ty {
        Type::Param(name) => {
            if !output.iter().any(|existing| existing == name) {
                output.push(name.clone());
            }
        }
        Type::Vec(inner) => type_param_names(inner, output),
        Type::Rc(inner) => type_param_names(inner, output),
        Type::RcMut(inner) => type_param_names(inner, output),
        Type::Arc(inner) => type_param_names(inner, output),
        Type::ArcMut(inner) => type_param_names(inner, output),
        Type::Thread(inner) => type_param_names(inner, output),
        Type::HashMap(key, value) => {
            type_param_names(key, output);
            type_param_names(value, output);
        }
        Type::HashSet(inner)
        | Type::PList(inner)
        | Type::PVec(inner)
        | Type::PSet(inner)
        | Type::Array(inner, _)
        | Type::Iter(inner)
        | Type::Future(inner) => type_param_names(inner, output),
        Type::PMap(k, v) => {
            type_param_names(k, output);
            type_param_names(v, output);
        }
        Type::Tuple(elems) => {
            for e in elems {
                type_param_names(e, output);
            }
        }
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => type_param_names(inner, output),
        Type::Generic { args, .. } | Type::LifetimeApp { args, .. } => {
            for argument in args {
                type_param_names(argument, output);
            }
        }
        Type::Assoc { base, .. } => type_param_names(base, output),
        Type::Fn { params, ret } => {
            for param in params {
                type_param_names(param, output);
            }
            type_param_names(ret, output);
        }
        _ => {}
    }
}

fn invalid_type(expr: &Expr) -> Diagnostic {
    Diagnostic::error("LST2002", "invalid type form", Some(expr.span))
        .expected(
            "a primitive type, struct/enum name, (Name Type...), (vec T), (ref T), or (mutref T)",
        )
        .actual(expr.flat())
}

/// Split a possibly module-qualified name into `(module, simple)`, allowing
/// subdirectory module paths such as `foo/bar/name` -> `(Some("foo/bar"), "name")`.
pub fn split_qualified(name: &str) -> Option<(Option<&str>, &str)> {
    match name.rsplit_once('/') {
        None => (!name.is_empty()).then_some((None, name)),
        Some((module, simple)) if is_module_name(module) && !simple.is_empty() => {
            Some((Some(module), simple))
        }
        _ => None,
    }
}

/// Whether a name is a valid module path: one or more value-identifier segments
/// separated by `/`. Rejects empty segments, `.`, `..`, and leading/trailing `/`.
pub fn is_module_name(name: &str) -> bool {
    !name.is_empty() && name.split('/').all(is_value_ident)
}

/// Whether a name is a valid type reference: either a bare UpperCamelCase
/// name or `module/UpperCamelCase` (including subdirectory modules).
pub fn is_type_reference_name(name: &str) -> bool {
    match split_qualified(name) {
        Some((None, simple)) => is_type_name(simple),
        Some((Some(module), simple)) => is_module_name(module) && is_type_name(simple),
        None => false,
    }
}

pub fn is_lifetime_token(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('\'') else {
        return false;
    };
    let mut chars = rest.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn rust_lifetime_ident(name: &str) -> String {
    let rest = name.strip_prefix('\'').unwrap_or(name);
    let sanitized: String = rest
        .chars()
        .map(|c| if c == '-' { '_' } else { c })
        .collect();
    format!("'{}", sanitized)
}

fn lifetime_mode_clone(lt: &str) -> RustLifetimeMode {
    if lt == "'static" {
        RustLifetimeMode::Static
    } else {
        RustLifetimeMode::Unified(rust_lifetime_ident(lt))
    }
}

pub fn collect_lifetime_names(ty: &Type, output: &mut Vec<String>) {
    match ty {
        Type::Lifetime { lifetime, inner } => {
            if !output.iter().any(|existing| existing == lifetime) {
                output.push(lifetime.clone());
            }
            collect_lifetime_names(inner, output);
        }
        Type::LifetimeApp {
            lifetimes, args, ..
        } => {
            for lt in lifetimes {
                if !output.iter().any(|existing| existing == lt) {
                    output.push(lt.clone());
                }
            }
            for arg in args {
                collect_lifetime_names(arg, output);
            }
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
        | Type::Range(inner)
        | Type::Iter(inner)
        | Type::Future(inner)
        | Type::Ref { inner, .. } => collect_lifetime_names(inner, output),
        Type::HashMap(k, v) | Type::PMap(k, v) => {
            collect_lifetime_names(k, output);
            collect_lifetime_names(v, output);
        }
        Type::Tuple(elems) => {
            for e in elems {
                collect_lifetime_names(e, output);
            }
        }
        Type::Generic { args, .. } => {
            for arg in args {
                collect_lifetime_names(arg, output);
            }
        }
        Type::Assoc { base, .. } => collect_lifetime_names(base, output),
        Type::Fn { params, ret } => {
            for param in params {
                collect_lifetime_names(param, output);
            }
            collect_lifetime_names(ret, output);
        }
        _ => {}
    }
}

/// Whether a type is a valid lifetime parameter name in a declaration (not
/// `'static` or `'_`).
pub fn is_decl_lifetime_name(name: &str) -> bool {
    is_lifetime_token(name) && name != "'static" && name != "'_"
}

pub fn is_type_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_uppercase()
        && chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

pub fn is_value_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '?' | '!')
        })
}
