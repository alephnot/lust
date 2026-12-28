use super::*;

impl Checker {
    pub(super) fn check_string(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_not(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_logical(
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

    pub(super) fn check_arithmetic(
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

    pub(super) fn check_comparison(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        head: &str,
    ) -> TypedExpr {
        if args.len() < 2 {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                format!("{} requires at least two operands", head),
                Some(expression.span),
            ));
            return TypedExpr::error(expression.span);
        }
        if head == "!=" && args.len() > 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "!= requires exactly two operands",
                    Some(expression.span),
                )
                .help("combine pairwise != checks with `and` so inequality semantics stay unambiguous"),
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
        let mut typed_args: Vec<TypedExpr> = if args.len() == 2 {
            let (left, right) = if is_ctor_shorthand(&args[0]) && !is_ctor_shorthand(&args[1]) {
                let right = self.check_expr(&args[1], env, None);
                let hint = comparison_type(&right.ty);
                let hint = (!matches!(hint, Type::Error | Type::InferInt | Type::InferFloat))
                    .then_some(hint);
                let left = self.check_expr(&args[0], env, hint.as_ref());
                (left, right)
            } else {
                let left = self.check_expr(&args[0], env, None);
                let hint = comparison_type(&left.ty);
                let hint = (!matches!(hint, Type::Error | Type::InferInt | Type::InferFloat))
                    .then_some(hint);
                let right = self.check_expr(&args[1], env, hint.as_ref());
                (left, right)
            };
            vec![left, right]
        } else {
            let mut slots: Vec<Option<TypedExpr>> = vec![None; args.len()];
            let mut hint: Option<Type> = None;
            if let Some(first_non_ctor) = args.iter().position(|arg| !is_ctor_shorthand(arg)) {
                let first = self.check_expr(&args[first_non_ctor], env, None);
                let candidate = comparison_type(&first.ty);
                if !matches!(candidate, Type::Error | Type::InferInt | Type::InferFloat) {
                    hint = Some(candidate);
                }
                slots[first_non_ctor] = Some(first);
            }
            for (idx, arg) in args.iter().enumerate() {
                if slots[idx].is_none() {
                    let checked = self.check_expr(arg, env, hint.as_ref());
                    if hint.is_none() {
                        let candidate = comparison_type(&checked.ty);
                        if !matches!(candidate, Type::Error | Type::InferInt | Type::InferFloat) {
                            hint = Some(candidate);
                        }
                    }
                    slots[idx] = Some(checked);
                }
            }
            slots.into_iter().map(Option::unwrap).collect()
        };
        let mut unified = comparison_type(&typed_args[0].ty);
        for operand in &typed_args[1..] {
            unified = match unify(&unified, &comparison_type(&operand.ty)) {
                Some(ty) => ty,
                None => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!("comparison {} received incompatible types", head),
                            Some(operand.span),
                        )
                        .expected(unified.to_string())
                        .actual(operand.ty.to_string()),
                    );
                    Type::Error
                }
            };
        }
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
            for operand in &mut typed_args {
                force_type(operand, &unified);
            }
        }
        for operand in &mut typed_args {
            default_inference(operand);
        }
        let op = match head {
            "=" => BinaryOp::Eq,
            "!=" => BinaryOp::Ne,
            "<" => BinaryOp::Lt,
            "<=" => BinaryOp::Le,
            ">" => BinaryOp::Gt,
            ">=" => BinaryOp::Ge,
            _ => unreachable!(),
        };
        if typed_args.len() == 2 {
            let right = typed_args.pop().unwrap();
            let left = typed_args.pop().unwrap();
            return TypedExpr {
                kind: TypedExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                ty: Type::Bool,
                span: expression.span,
            };
        }
        let mut bindings = Vec::with_capacity(typed_args.len());
        let mut operands = Vec::with_capacity(typed_args.len());
        for operand in typed_args {
            let span = operand.span;
            let var_id = self.alloc_var_id();
            let name = format!("__lust_cmp_{}", var_id);
            let (bind_ty, bind_val, cmp_ref) = match operand.ty.strip_lifetimes() {
                Type::Ref {
                    mutable: true,
                    inner,
                } => {
                    let ref_ty = Type::Ref {
                        mutable: false,
                        inner,
                    };
                    let coerced = TypedExpr {
                        kind: TypedExprKind::Ref {
                            mutable: false,
                            base: Box::new(TypedExpr {
                                kind: TypedExprKind::Deref(Box::new(operand)),
                                ty: match ref_ty.clone() {
                                    Type::Ref { inner, .. } => *inner,
                                    other => other,
                                },
                                span,
                            }),
                        },
                        ty: ref_ty.clone(),
                        span,
                    };
                    let var = TypedExpr {
                        kind: TypedExprKind::Variable(name.clone()),
                        ty: ref_ty.clone(),
                        span,
                    };
                    (ref_ty, coerced, var)
                }
                Type::Ref { mutable: false, .. } => {
                    let ty = operand.ty.clone();
                    let var = TypedExpr {
                        kind: TypedExprKind::Variable(name.clone()),
                        ty: ty.clone(),
                        span,
                    };
                    (ty, operand, var)
                }
                _ => {
                    let ty = operand.ty.clone();
                    let var = TypedExpr {
                        kind: TypedExprKind::Variable(name.clone()),
                        ty: ty.clone(),
                        span,
                    };
                    let borrowed = TypedExpr {
                        kind: TypedExprKind::Ref {
                            mutable: false,
                            base: Box::new(var),
                        },
                        ty: Type::Ref {
                            mutable: false,
                            inner: Box::new(ty.clone()),
                        },
                        span,
                    };
                    (ty, operand, borrowed)
                }
            };
            bindings.push(crate::typed::TypedBinding {
                name,
                var_id,
                mutable: false,
                ty: bind_ty,
                value: bind_val,
                span,
                name_span: span,
                type_span: span,
            });
            operands.push(cmp_ref);
        }
        let mut chain = TypedExpr {
            kind: TypedExprKind::Binary {
                op,
                left: Box::new(operands[0].clone()),
                right: Box::new(operands[1].clone()),
            },
            ty: Type::Bool,
            span: expression.span,
        };
        for pair in operands.windows(2).skip(1) {
            let next = TypedExpr {
                kind: TypedExprKind::Binary {
                    op,
                    left: Box::new(pair[0].clone()),
                    right: Box::new(pair[1].clone()),
                },
                ty: Type::Bool,
                span: expression.span,
            };
            chain = TypedExpr {
                kind: TypedExprKind::Binary {
                    op: BinaryOp::And,
                    left: Box::new(chain),
                    right: Box::new(next),
                },
                ty: Type::Bool,
                span: expression.span,
            };
        }
        TypedExpr {
            kind: TypedExprKind::Let {
                bindings,
                body: Box::new(chain),
            },
            ty: Type::Bool,
            span: expression.span,
        }
    }
}
