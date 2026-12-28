use super::*;

impl Checker {
    pub(super) fn check_ref(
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

    pub(super) fn check_deref(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
    pub(super) fn check_rc(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_rc_mut(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_rc_set(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
    pub(super) fn check_arc(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_arc_mut(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
    pub(super) fn check_arc_set(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
    pub(super) fn check_arc_with(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
    pub(super) fn check_spawn(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_thread_scope(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        if args.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "thread-scope requires at least one zero-parameter thunk",
                Some(expression.span),
            ));
            return TypedExpr::error(expression.span);
        }
        let mut thunks = Vec::with_capacity(args.len());
        let mut elem_ty: Option<Type> = None;
        for arg in args {
            let mut closure = self.check_expr(arg, env, None);
            default_inference(&mut closure);
            let Type::Fn { params, ret } = closure.ty.strip_lifetimes() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "thread-scope expects zero-parameter (fn () T) thunks",
                        Some(arg.span),
                    )
                    .expected("(fn () T)")
                    .actual(closure.ty.to_string()),
                );
                return TypedExpr::error(expression.span);
            };
            if !params.is_empty() {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        format!(
                            "thread-scope thunk must take 0 parameters, found {}",
                            params.len()
                        ),
                        Some(arg.span),
                    )
                    .expected("(fn () T)"),
                );
                return TypedExpr::error(expression.span);
            }
            let ret_ty = default_type_inference(&ret);
            if let Some(prev) = &elem_ty {
                if let Some(u) = unify(prev, &ret_ty) {
                    elem_ty = Some(u);
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "thread-scope thunks must return the same type",
                            Some(arg.span),
                        )
                        .expected(prev.to_string())
                        .actual(ret_ty.to_string()),
                    );
                }
            } else {
                elem_ty = Some(ret_ty);
            }
            thunks.push(closure);
        }
        TypedExpr {
            kind: TypedExprKind::ThreadScope(thunks),
            ty: Type::Vec(Box::new(elem_ty.unwrap_or(Type::Unit))),
            span: expression.span,
        }
    }

    /// `(thread-join handle)` — block for the thread's result, consuming the
    /// handle: a thread's result can be claimed exactly once, which unique
    /// ownership expresses directly. The Err payload extracts the panic
    /// message when the thread panicked — process-visible debugging
    /// information, not a programmatic branching channel.
    pub(super) fn check_join(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_thread_finished(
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
    pub(super) fn check_stream_op(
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

    pub(super) fn check_rc_with(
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

    pub(super) fn check_clone(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_cast(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_format(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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
    /// Text-constructing results are owned; `slice` borrows without copying.
    pub(super) fn check_builtin(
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
            "read-bytes" => (ReadBytes, 1),
            "read-dir" => (ReadDir, 1),
            "run-program" => (RunProgram, 2),
            "run-program-inherit" => (RunProgramInherit, 2),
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
            "mono-time-ns" => (MonoTimeNs, 0),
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
            crate::typed::BuiltinOp::RunProgram | crate::typed::BuiltinOp::RunProgramInherit => {
                &[0]
            }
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
        if matches!(
            op,
            crate::typed::BuiltinOp::RunProgram | crate::typed::BuiltinOp::RunProgramInherit
        ) {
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
                        format!("{} expects a (vec string) of arguments", form),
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
            ReadBytes => result_type(Type::Vec(Box::new(Type::U8)), Type::String),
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
            crate::typed::BuiltinOp::RunProgramInherit => result_type(Type::I64, Type::String),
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
            UnixTimeMs | MonoTimeMs | MonoTimeNs => Type::I64,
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

    pub(super) fn check_print(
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

    pub(super) fn check_assert(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_panic(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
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

    pub(super) fn check_sqrt(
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

    pub(super) fn check_math(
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

    pub(super) fn check_include_asset(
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

    pub(super) fn expect_array_elem(&mut self, ty: &Type, form: &str, span: Span) -> Type {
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

    pub(super) fn coerce_usize_index(
        &mut self,
        expr: &Expr,
        env: &mut Env,
        label: &str,
    ) -> TypedExpr {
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

    pub(super) fn check_array_or_layout_op(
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
