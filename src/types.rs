use crate::ast::{Expr, ExprKind};
use crate::diagnostic::Diagnostic;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Type {
    Unit,
    Bool,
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
    Ref {
        mutable: bool,
        inner: Box<Type>,
    },
    Struct(String),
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
            Type::Unit | Type::Bool | Type::Str => true,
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
            Type::Ref { mutable, .. } => !mutable,
            _ => false,
        }
    }

    pub fn is_display(&self) -> bool {
        match self {
            Type::Unit | Type::Vec(_) | Type::Struct(_) | Type::Never | Type::Error => false,
            Type::Ref { inner, .. } => inner.is_display(),
            _ => true,
        }
    }

    pub fn rust_name(&self) -> String {
        match self {
            Type::Unit => "()".to_owned(),
            Type::Bool => "bool".to_owned(),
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
            Type::Ref { mutable, inner } => {
                if *mutable {
                    format!("&mut {}", inner.rust_name())
                } else {
                    format!("&{}", inner.rust_name())
                }
            }
            Type::Struct(name) => crate::ident::rust_type_ident(name),
            Type::Never => "!".to_owned(),
            Type::InferInt => "i64".to_owned(),
            Type::InferFloat => "f64".to_owned(),
            Type::Error => "()".to_owned(),
        }
    }

    pub fn language_name(&self) -> String {
        match self {
            Type::Unit => "unit".to_owned(),
            Type::Bool => "bool".to_owned(),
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
            Type::Ref { mutable, inner } => {
                if *mutable {
                    format!("(mutref {})", inner.language_name())
                } else {
                    format!("(ref {})", inner.language_name())
                }
            }
            Type::Struct(name) => name.clone(),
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
        _ => None,
    }
}

pub fn parse_type(expr: &Expr) -> Result<Type, Diagnostic> {
    match &expr.kind {
        ExprKind::Symbol(name) => match name.as_str() {
            "unit" => Ok(Type::Unit),
            "bool" => Ok(Type::Bool),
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
            _ if is_type_name(name) => Ok(Type::Struct(name.clone())),
            _ => Err(Diagnostic::error(
                "PTH2002",
                format!("unknown type '{}'", name),
                Some(expr.span),
            )
            .expected("a primitive type, (vec T), (ref T), (mutref T), or a defined struct")
            .actual(name.clone())),
        },
        ExprKind::List(items) => {
            let Some(head) = items.first().and_then(Expr::as_symbol) else {
                return Err(invalid_type(expr));
            };
            if items.len() != 2 {
                return Err(invalid_type(expr));
            }
            let inner = parse_type(&items[1])?;
            match head {
                "vec" => Ok(Type::Vec(Box::new(inner))),
                "ref" => Ok(Type::Ref {
                    mutable: false,
                    inner: Box::new(inner),
                }),
                "mutref" => Ok(Type::Ref {
                    mutable: true,
                    inner: Box::new(inner),
                }),
                _ => Err(invalid_type(expr)),
            }
        }
        _ => Err(invalid_type(expr)),
    }
}

fn invalid_type(expr: &Expr) -> Diagnostic {
    Diagnostic::error("PTH2002", "invalid type form", Some(expr.span))
        .expected("a primitive type, struct name, (vec T), (ref T), or (mutref T)")
        .actual(expr.flat())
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
