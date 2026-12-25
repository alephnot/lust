use crate::ast::{Expr, ExprKind};
use crate::diagnostic::Diagnostic;
use crate::source::Span;
use std::collections::HashMap;
use std::fmt;

/// A user-type name occurrence inside surface type syntax, with the exact
/// span of the name token. Collected during parsing so the inspect graph and
/// graph-aware rename can rewrite type annotations precisely.
#[derive(Clone, Debug)]
pub struct TypeNameRef {
    pub name: String,
    pub span: Span,
    /// Simple name of the module whose source contains this occurrence.
    pub module: String,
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
    /// A borrowed static string slice. Keeping this static in v0 avoids a
    /// user-facing lifetime system while still making string literals zero-copy.
    Str,
    /// An owned Rust String.
    String,
    Vec(Box<Type>),
    /// A half-open integer range `[lo, hi)` — the numeric iteration value.
    /// The type is internal-only in v0: range values appear as `for`
    /// iterables but cannot be named in surface type annotations, since
    /// storage and passage patterns beyond iteration are unexplored.
    Range(Box<Type>),
    Ref {
        mutable: bool,
        inner: Box<Type>,
    },
    /// A monomorphic user-defined struct or enum.
    Struct(String),
    /// An instantiated user-defined generic struct or enum.
    Generic {
        name: String,
        args: Vec<Type>,
    },
    /// A type parameter scoped to the current generic definition or function.
    Param(String),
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
            Type::Ref { mutable, .. } => !mutable,
            _ => false,
        }
    }

    pub fn is_display(&self) -> bool {
        match self {
            Type::Unit
            | Type::Vec(_)
            | Type::Range(_)
            | Type::Struct(_)
            | Type::Generic { .. }
            | Type::Param(_)
            | Type::Fn { .. }
            | Type::Never
            | Type::Error => false,
            Type::Ref { inner, .. } => inner.is_display(),
            _ => true,
        }
    }

    pub fn named_parts(&self) -> Option<(&str, &[Type])> {
        match self {
            Type::Struct(name) => Some((name, &[])),
            Type::Generic { name, args } => Some((name, args)),
            _ => None,
        }
    }

    pub fn rust_name(&self) -> String {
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
            Type::Str => "&'static str".to_owned(),
            Type::String => "String".to_owned(),
            Type::Vec(inner) => format!("Vec<{}>", inner.rust_name()),
            Type::Range(inner) => format!("std::ops::Range<{}>", inner.rust_name()),
            Type::Ref { mutable, inner } => {
                if *mutable {
                    format!("&mut {}", inner.rust_name())
                } else {
                    format!("&{}", inner.rust_name())
                }
            }
            Type::Struct(name) => crate::ident::rust_type_path(name),
            Type::Generic { name, args } => format!(
                "{}<{}>",
                crate::ident::rust_type_path(name),
                args.iter()
                    .map(Type::rust_name)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Type::Param(name) if name == "Self" => "Self".to_owned(),
            Type::Param(name) => crate::ident::rust_type_ident(name),
            // Storage representation: boxed trait object. Function parameter
            // and return positions on defns emit `impl Fn` instead — those
            // are the only positions where Rust accepts it, and they keep
            // borrow-capturing closures zero-cost at call boundaries.
            Type::Fn { params, ret } => format!(
                "Box<dyn Fn({}) -> {}>",
                params
                    .iter()
                    .map(Type::rust_name)
                    .collect::<Vec<_>>()
                    .join(", "),
                ret.rust_name()
            ),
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
        match self {
            Type::Fn { params, ret } => format!(
                "impl Fn({}) -> {}",
                params
                    .iter()
                    .map(Type::rust_name)
                    .collect::<Vec<_>>()
                    .join(", "),
                ret.rust_name()
            ),
            _ => self.rust_name(),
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
            Type::Range(inner) => format!("(range {})", inner.language_name()),
            Type::Ref { mutable, inner } => {
                if *mutable {
                    format!("(mutref {})", inner.language_name())
                } else {
                    format!("(ref {})", inner.language_name())
                }
            }
            Type::Struct(name) => name.clone(),
            Type::Generic { name, args } => format!(
                "({} {})",
                name,
                args.iter()
                    .map(Type::language_name)
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            Type::Param(name) => name.clone(),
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
            _ if is_type_reference_name(name) => {
                refs.push(TypeNameRef {
                    name: name.clone(),
                    span: expr.span,
                    module: String::new(),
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
            if matches!(head, "vec" | "ref" | "mutref") {
                if items.len() != 2 {
                    return Err(invalid_type(expr));
                }
                let inner = parse_type_with_refs(&items[1], refs)?;
                return match head {
                    "vec" => Ok(Type::Vec(Box::new(inner))),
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
            if is_type_reference_name(head) && items.len() >= 2 {
                refs.push(TypeNameRef {
                    name: head.to_owned(),
                    span: items[0].span,
                    module: String::new(),
                });
                let mut args = Vec::new();
                for argument in &items[1..] {
                    args.push(parse_type_with_refs(argument, refs)?);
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

pub fn type_param_names(ty: &Type, output: &mut Vec<String>) {
    match ty {
        Type::Param(name) => {
            if !output.iter().any(|existing| existing == name) {
                output.push(name.clone());
            }
        }
        Type::Vec(inner) => type_param_names(inner, output),
        Type::Ref { inner, .. } => type_param_names(inner, output),
        Type::Generic { args, .. } => {
            for argument in args {
                type_param_names(argument, output);
            }
        }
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

/// Split a possibly module-qualified name into (module, simple): at most one
/// slash is allowed in v0's flat module system.
pub fn split_qualified(name: &str) -> Option<(Option<&str>, &str)> {
    match name.split('/').collect::<Vec<_>>().as_slice() {
        [simple] => Some((None, *simple)),
        [module, simple] if !module.is_empty() && !simple.is_empty() => {
            Some((Some(*module), simple))
        }
        _ => None,
    }
}

/// Whether a name is a valid type reference: either a bare UpperCamelCase
/// name or `module/UpperCamelCase`.
pub fn is_type_reference_name(name: &str) -> bool {
    match split_qualified(name) {
        Some((None, simple)) => is_type_name(simple),
        Some((Some(module), simple)) => is_value_ident(module) && is_type_name(simple),
        None => false,
    }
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
