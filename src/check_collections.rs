use super::*;

impl Checker {
    pub(super) fn check_vector(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_index(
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

    pub(super) fn check_len(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
    pub(super) fn check_index_operand(&mut self, arg: &Expr, env: &mut Env) -> TypedExpr {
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
    pub(super) fn check_range(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_swap(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
    pub(super) fn check_cmp(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
    pub(super) fn gate_ord(&mut self, ty: &Type, span: Span, context: &str) {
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
    pub(super) fn check_sort_place(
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
    pub(super) fn check_sort(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
    pub(super) fn check_sort_by(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn require_mutable_vec_place(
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

    pub(super) fn check_at_mut(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_coll_op(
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

    pub(super) fn check_pop(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_push(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_hashmap_new(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        _env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_hashset_new(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        _env: &mut Env,
    ) -> TypedExpr {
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
    pub(super) fn gate_hash_key(&mut self, key_type: &Type, span: Span) {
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
    pub(super) fn check_lookup_key(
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

    pub(super) fn check_map_insert(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_map_get(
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

    pub(super) fn check_map_remove(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_map_contains(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_set_insert(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_set_remove(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
}
