use super::*;

impl Checker {
    pub(super) fn check_persistent(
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

    pub(super) fn check_sexpr_quote(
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

    pub(super) fn build_sexpr_template(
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

    pub(super) fn check_sexpr_op(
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

    pub(super) fn check_numeric_tower(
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

    pub(super) fn check_dynamic_wind(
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

    pub(super) fn check_unwind_protect(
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

    pub(super) fn check_case(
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
        let saved_env = (*env).clone();
        let saved_diags = self.diagnostics.len();
        let saved_members = self.member_references.len();
        let probe_scrut_ty = self.check_expr(&args[0], env, None).ty;
        *env = saved_env;
        self.diagnostics.truncate(saved_diags);
        self.member_references.truncate(saved_members);
        let is_owned_or_ref_string = matches!(probe_scrut_ty.strip_lifetimes(), Type::String)
            || matches!(
                probe_scrut_ty.strip_lifetimes(),
                Type::Ref { inner, .. } if matches!(inner.strip_lifetimes(), Type::String)
            );
        if is_owned_or_ref_string {
            return self.check_case_string(expression, args, &probe_scrut_ty, env, expected);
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

    fn check_case_string(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        scrut_ty: &Type,
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        let scrutinee_sym = format!("__lust_case_str_{}", args[0].span.start);
        let mut else_expr: Option<Expr> = None;
        let mut clauses: Vec<(Vec<Expr>, Expr)> = Vec::new();
        // String literals claimed by earlier clauses: case has no guards, so
        // a clause whose datums were all claimed before can never fire.
        let mut claimed_datums: Vec<String> = Vec::new();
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
            let body = if clause_items.len() == 2 {
                clause_items[1].clone()
            } else {
                let mut do_items = Vec::with_capacity(clause_items.len());
                do_items.push(Expr::symbol("do", clause.span));
                do_items.extend_from_slice(&clause_items[1..]);
                Expr::new(ExprKind::List(do_items), clause.span)
            };
            if clause_items[0].is_symbol("else") {
                else_expr = Some(body);
                continue;
            }
            let Some(datums) = clause_items[0].as_list() else {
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
            let mut valid = Vec::with_capacity(datums.len());
            for datum in datums {
                if matches!(datum.kind, ExprKind::String(_)) {
                    valid.push(datum.clone());
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3031",
                            "case datums on a string scrutinee must be string literals",
                            Some(datum.span),
                        )
                        .actual(datum.flat()),
                    );
                }
            }
            if !valid.is_empty() {
                let datum_texts: Vec<String> = valid
                    .iter()
                    .filter_map(|datum| match &datum.kind {
                        ExprKind::String(text) => Some(text.clone()),
                        _ => None,
                    })
                    .collect();
                if !datum_texts.is_empty()
                    && datum_texts.iter().all(|text| claimed_datums.contains(text))
                {
                    let edit = crate::diagnostic::TextEdit {
                        start: clause.span.start,
                        end: clause.span.end,
                        replacement: String::new(),
                    };
                    self.diagnostics.push(
                        Diagnostic::warning(
                            "LST3503",
                            format!(
                                "duplicate literal case clause: earlier clauses already cover {}",
                                datum_texts
                                    .iter()
                                    .map(|text| format!("\"{text}\""))
                                    .collect::<Vec<_>>()
                                    .join(", "),
                            ),
                            Some(clause.span),
                        )
                        .help("remove this clause; earlier clauses always match first")
                        .fix(crate::diagnostic::fix(
                            "remove-duplicate-match-arm",
                            "Remove the unreachable duplicate case clause",
                            crate::diagnostic::FixSafety::BehaviorPreserving,
                            vec![edit],
                        )),
                    );
                }
                for text in datum_texts {
                    if !claimed_datums.contains(&text) {
                        claimed_datums.push(text);
                    }
                }
                clauses.push((valid, body));
            }
        }
        let mut acc = else_expr.unwrap_or_else(|| {
            Expr::new(
                ExprKind::List(vec![
                    Expr::symbol("panic", expression.span),
                    Expr::new(
                        ExprKind::String("case: no clause matched".to_owned()),
                        expression.span,
                    ),
                ]),
                expression.span,
            )
        });
        for (datums, body) in clauses.into_iter().rev() {
            let cond = if datums.len() == 1 {
                Expr::new(
                    ExprKind::List(vec![
                        Expr::symbol("=", datums[0].span),
                        Expr::symbol(&scrutinee_sym, args[0].span),
                        datums[0].clone(),
                    ]),
                    datums[0].span,
                )
            } else {
                let mut or_items = Vec::with_capacity(datums.len() + 1);
                or_items.push(Expr::symbol("or", expression.span));
                for d in datums {
                    or_items.push(Expr::new(
                        ExprKind::List(vec![
                            Expr::symbol("=", d.span),
                            Expr::symbol(&scrutinee_sym, args[0].span),
                            d,
                        ]),
                        expression.span,
                    ));
                }
                Expr::new(ExprKind::List(or_items), expression.span)
            };
            acc = Expr::new(
                ExprKind::List(vec![Expr::symbol("if", expression.span), cond, body, acc]),
                expression.span,
            );
        }
        let ty_expr = match scrut_ty.strip_lifetimes() {
            Type::String => Expr::symbol("string", args[0].span),
            _ => Expr::new(
                ExprKind::List(vec![
                    Expr::symbol("ref", args[0].span),
                    Expr::symbol("string", args[0].span),
                ]),
                args[0].span,
            ),
        };
        let let_expr = Expr::new(
            ExprKind::List(vec![
                Expr::symbol("let", expression.span),
                Expr::new(
                    ExprKind::List(vec![Expr::new(
                        ExprKind::List(vec![
                            Expr::symbol(&scrutinee_sym, args[0].span),
                            ty_expr,
                            args[0].clone(),
                        ]),
                        args[0].span,
                    )]),
                    args[0].span,
                ),
                acc,
            ]),
            expression.span,
        );
        self.check_let(&let_expr, &let_expr.as_list().unwrap()[1..], env, expected)
    }

    pub(super) fn check_let(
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
}
