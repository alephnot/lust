use crate::source::Span;
use crate::types::Type;

#[derive(Clone, Debug)]
pub struct CheckedProgram {
    pub structs: Vec<CheckedStruct>,
    pub enums: Vec<CheckedEnum>,
    pub functions: Vec<CheckedFunction>,
}

#[derive(Clone, Debug)]
pub struct CheckedTypeParam {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedStruct {
    pub name: String,
    pub type_params: Vec<CheckedTypeParam>,
    pub fields: Vec<CheckedField>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedField {
    pub name: String,
    pub ty: Type,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedEnum {
    pub name: String,
    pub type_params: Vec<CheckedTypeParam>,
    pub variants: Vec<CheckedVariant>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedVariant {
    pub name: String,
    pub fields: Vec<CheckedVariantField>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedVariantField {
    pub ty: Type,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedFunction {
    pub name: String,
    pub name_span: Span,
    pub type_params: Vec<CheckedTypeParam>,
    pub params: Vec<CheckedParam>,
    pub return_type: Type,
    pub body: TypedExpr,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckedParam {
    pub name: String,
    pub ty: Type,
    pub span: Span,
    pub name_span: Span,
    pub type_span: Span,
}

#[derive(Clone, Debug)]
pub struct TypedBinding {
    pub name: String,
    pub mutable: bool,
    pub ty: Type,
    pub value: TypedExpr,
    pub span: Span,
    pub name_span: Span,
    pub type_span: Span,
}

#[derive(Clone, Debug)]
pub struct TypedPatternBinding {
    pub name: String,
    pub ty: Type,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TypedPattern {
    Variant {
        enum_name: String,
        variant: String,
        fields: Vec<TypedPattern>,
        span: Span,
    },
    Binding(TypedPatternBinding),
    Wildcard {
        span: Span,
    },
}

impl TypedPattern {
    pub fn span(&self) -> Span {
        match self {
            TypedPattern::Variant { span, .. } | TypedPattern::Wildcard { span } => *span,
            TypedPattern::Binding(binding) => binding.span,
        }
    }

    pub fn is_catch_all(&self) -> bool {
        matches!(
            self,
            TypedPattern::Binding(_) | TypedPattern::Wildcard { .. }
        )
    }
}

#[derive(Clone, Debug)]
pub struct TypedMatchArm {
    pub pattern: TypedPattern,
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

#[derive(Clone, Debug)]
pub enum TypedExprKind {
    Integer(String),
    Float(String),
    Bool(bool),
    String(String),
    Pass,
    Variable(String),
    Do(Vec<TypedExpr>),
    Let {
        bindings: Vec<TypedBinding>,
        body: Box<TypedExpr>,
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
        mutable: bool,
        binding_type: Type,
        binding_span: Span,
        iterable: Box<TypedExpr>,
        body: Box<TypedExpr>,
    },
    Break,
    Continue,
    Return(Option<Box<TypedExpr>>),
    Call {
        function: String,
        name_span: Span,
        args: Vec<TypedExpr>,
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
    Len(Box<TypedExpr>),
    Push {
        vector: Box<TypedExpr>,
        value: Box<TypedExpr>,
    },
    Make {
        struct_name: String,
        type_args: Vec<Type>,
        fields: Vec<(String, TypedExpr)>,
    },
    MakeEnum {
        enum_name: String,
        type_args: Vec<Type>,
        variant: String,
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
    ToString(Box<TypedExpr>),
    Format {
        template: String,
        args: Vec<TypedExpr>,
    },
    Print {
        newline: bool,
        expr: Box<TypedExpr>,
    },
    Assert(Box<TypedExpr>),
    Panic(Box<TypedExpr>),
    Sqrt(Box<TypedExpr>),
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
