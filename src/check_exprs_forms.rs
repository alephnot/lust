use super::*;

impl Checker {
    pub(super) fn check_yield(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_gen_next(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
    pub(super) fn check_await(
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
    pub(super) fn check_spawn_local(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
    pub(super) fn check_block_on(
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

    pub(super) fn check_async_select(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "async-select", 2, args.len());
        }
        let mut first = self.check_expr(&args[0], env, None);
        let mut second = self.check_expr(&args[1], env, Some(&first.ty));
        default_inference(&mut first);
        default_inference(&mut second);
        let t1 = match first.ty.strip_lifetimes() {
            Type::Future(inner) => *inner,
            Type::Error => Type::Error,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3042",
                        format!("async-select expects (future T) operands, found {}", other),
                        Some(args[0].span),
                    )
                    .expected("(future T)")
                    .actual(other.to_string()),
                );
                Type::Error
            }
        };
        let t2 = match second.ty.strip_lifetimes() {
            Type::Future(inner) => *inner,
            Type::Error => Type::Error,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3042",
                        format!("async-select expects (future T) operands, found {}", other),
                        Some(args[1].span),
                    )
                    .expected("(future T)")
                    .actual(other.to_string()),
                );
                Type::Error
            }
        };
        let unified = match unify(&t1, &t2) {
            Some(ty) => ty,
            None => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "async-select futures must produce the same type",
                        Some(expression.span),
                    )
                    .expected(t1.to_string())
                    .actual(t2.to_string()),
                );
                Type::Error
            }
        };
        TypedExpr {
            kind: TypedExprKind::AsyncSelect {
                first: Box::new(first),
                second: Box::new(second),
            },
            ty: Type::Future(Box::new(default_type_inference(&unified))),
            span: expression.span,
        }
    }

    pub(super) fn check_async_timeout(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "async-timeout", 2, args.len());
        }
        let mut future = self.check_expr(&args[0], env, None);
        let mut timeout_ms = self.check_expr(&args[1], env, Some(&Type::I64));
        default_inference(&mut future);
        force_type(&mut timeout_ms, &Type::I64);
        default_inference(&mut timeout_ms);
        unify_or_report(
            &mut self.diagnostics,
            &timeout_ms.ty,
            &Type::I64,
            args[1].span,
            "async-timeout milliseconds",
        );
        let inner = match future.ty.strip_lifetimes() {
            Type::Future(inner) => *inner,
            Type::Error => Type::Error,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3042",
                        format!("async-timeout expects a (future T) value, found {}", other),
                        Some(args[0].span),
                    )
                    .expected("(future T)")
                    .actual(other.to_string()),
                );
                Type::Error
            }
        };
        TypedExpr {
            kind: TypedExprKind::AsyncTimeout {
                future: Box::new(future),
                timeout_ms: Box::new(timeout_ms),
            },
            ty: Type::Future(Box::new(result_type(
                default_type_inference(&inner),
                Type::String,
            ))),
            span: expression.span,
        }
    }

    /// `(wgsl "...")` — a checked WGSL string literal: naga validates the
    /// shader at compile time and the value emits as an ordinary `str`.
    pub(super) fn check_wgsl_literal(&mut self, expression: &Expr, args: &[Expr]) -> TypedExpr {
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

    pub(super) fn check_prop(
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
}
