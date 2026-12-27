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

    pub(super) fn check_letrec(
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

    pub(super) fn check_letrec_call(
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

    pub(super) fn check_assign(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_assign_target(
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

    pub(super) fn check_place(&mut self, expression: &Expr, env: &mut Env) -> Option<TypedExpr> {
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

    pub(super) fn check_place_base(
        &mut self,
        expression: &Expr,
        env: &mut Env,
    ) -> Option<TypedExpr> {
        if expression.as_symbol().is_some()
            || matches!(expression.head_symbol(), Some("deref" | "field" | "at"))
        {
            self.check_place(expression, env)
        } else {
            Some(self.check_expr(expression, env, None))
        }
    }

    pub(super) fn validate_mutable_place(&mut self, target: &TypedExpr, env: &Env) -> bool {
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

    pub(super) fn unsupported_assign_target(&mut self, expression: &Expr) {
        self.diagnostics.push(
            Diagnostic::error(
                "LST3024",
                "unsupported assignment target",
                Some(expression.span),
            )
            .expected("a mutable variable, (field place name), (at place index), or (deref mutable-reference)")
            .help("use (array-set! place index value) for fixed-size arrays"),
        );
    }

    pub(super) fn check_if(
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

    pub(super) fn check_while(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_for(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_loop_control(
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

    pub(super) fn check_return(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
    pub(super) fn check_result_combinator(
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

    pub(super) fn combinator_arity_error(
        &mut self,
        expression: &Expr,
        head: &str,
        params: &[Type],
    ) {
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

    pub(super) fn check_try(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
}
