use super::*;

impl Checker {
    pub(super) fn check_function(&mut self, signature: &FunctionSig) -> Option<CheckedFunction> {
        if signature.extern_spec.is_some() {
            return Some(CheckedFunction {
                name: signature.name.clone(),
                name_span: signature.name_span,
                module: signature.module.clone(),
                public: signature.public,
                lifetimes: signature.lifetimes.clone(),
                type_params: signature.type_params.clone(),
                params: signature.params.clone(),
                return_type: signature.return_type.clone(),
                body: TypedExpr {
                    kind: TypedExprKind::Pass,
                    ty: signature.return_type.clone(),
                    span: signature.span,
                },
                extern_spec: signature.extern_spec.clone(),
                export_kind: signature.export_kind,
                async_fn: signature.async_fn,
                overload_group: signature.overload_group.clone(),
                overload_wrapper: signature.overload_wrapper,
                is_test: signature.is_test,
                gen_elem_type: signature.gen_elem_type.clone(),
                declared_effects: signature.declared_effects,
                span: signature.span,
            });
        }
        let mut env = Env::default();
        env.push_scope();
        let mut params = signature.params.clone();
        for (index, param) in params.iter_mut().enumerate() {
            let var_id = self.alloc_var_id();
            param.var_id = var_id;
            env.insert(
                param.name.clone(),
                VarInfo {
                    var_id,
                    ty: param.ty.clone(),
                    mutable: false,
                    decl_name_span: None,
                    // defn parameters emit as impl Fn: unboxed, and tracked by
                    // parameter index so storing them adds `+ 'static`.
                    fn_boxed: false,
                    fn_generic_param: matches!(param.ty, Type::Fn { .. }).then_some(index),
                    local_fn: None,
                    fn_static: param.static_fn,
                },
            );
        }
        self.current_return = Some(signature.return_type.clone());
        self.current_fn_key = (!self.in_impl_method)
            .then(|| canonical_key(&self.root_module, &signature.module, &signature.name));
        self.stored_fn_params = vec![false; signature.params.len()];
        self.current_lifetimes = signature.lifetimes.clone();
        self.current_type_params = signature
            .type_params
            .iter()
            .map(|param| param.name.clone())
            .collect();
        self.current_type_bounds = signature
            .type_params
            .iter()
            .map(|param| {
                (
                    param.name.clone(),
                    param
                        .bounds
                        .iter()
                        .map(|bound| bound.name.clone())
                        .collect(),
                )
            })
            .collect();
        self.loop_depth = 0;
        let saved_async = std::mem::replace(&mut self.current_async, signature.async_fn);
        let expected_body_ty = if signature.gen_elem_type.is_some() {
            self.current_yield_type = signature.gen_elem_type.clone();
            self.current_return = Some(Type::Unit);
            Type::Unit
        } else {
            self.current_yield_type = None;
            signature.return_type.clone()
        };
        let mut body = self.check_sequence(
            &signature.body,
            &mut env,
            Some(&expected_body_ty),
            signature.span,
        );
        if !self.dyn_ref_matches(&body.ty, &expected_body_ty) {
            unify_or_report(
                &mut self.diagnostics,
                &body.ty,
                &expected_body_ty,
                body.span,
                if signature.gen_elem_type.is_some() {
                    "generator body"
                } else {
                    "function result"
                },
            );
            force_type(&mut body, &expected_body_ty);
        }
        default_inference(&mut body);
        self.current_return = None;
        self.current_yield_type = None;
        self.current_fn_key = None;
        self.current_async = saved_async;
        let stored_flags = std::mem::take(&mut self.stored_fn_params);
        self.current_lifetimes.clear();
        self.current_type_params.clear();
        self.current_type_bounds.clear();
        for (param, stored) in params.iter_mut().zip(stored_flags) {
            if stored {
                param.static_fn = true;
            }
        }
        Some(CheckedFunction {
            name: signature.name.clone(),
            name_span: signature.name_span,
            module: signature.module.clone(),
            public: signature.public,
            lifetimes: signature.lifetimes.clone(),
            type_params: signature.type_params.clone(),
            params,
            return_type: signature.return_type.clone(),
            body,
            extern_spec: signature.extern_spec.clone(),
            export_kind: signature.export_kind,
            async_fn: signature.async_fn,
            overload_group: signature.overload_group.clone(),
            overload_wrapper: signature.overload_wrapper,
            is_test: signature.is_test,
            gen_elem_type: signature.gen_elem_type.clone(),
            declared_effects: signature.declared_effects,
            span: signature.span,
        })
    }

    pub(super) fn check_sequence(
        &mut self,
        expressions: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
        fallback_span: Span,
    ) -> TypedExpr {
        if expressions.is_empty() {
            return TypedExpr {
                kind: TypedExprKind::Pass,
                ty: Type::Unit,
                span: fallback_span,
            };
        }
        let span = expressions
            .first()
            .map(|first| first.span)
            .unwrap_or(fallback_span)
            .join(
                expressions
                    .last()
                    .map(|last| last.span)
                    .unwrap_or(fallback_span),
            );
        let mut typed = Vec::new();
        let mut index = 0usize;
        while index < expressions.len() {
            if expressions[index].head_symbol() == Some("define") {
                let tail = self.check_internal_defines(&expressions[index..], env, expected);
                typed.push(tail);
                break;
            }
            let expression = &expressions[index];
            let is_last = index + 1 == expressions.len();
            let item = self.check_expr(expression, env, if is_last { expected } else { None });
            if !is_last && !matches!(item.ty, Type::Unit | Type::Never | Type::Error) {
                self.diagnostics.push(
                    Diagnostic::warning(
                        "LST3501",
                        format!("discarding a non-unit value of type {}", item.ty),
                        Some(item.span),
                    )
                    .help("bind it with let, return it, or make the side effect explicit"),
                );
            }
            typed.push(item);
            index += 1;
        }
        let ty = typed
            .last()
            .map(|last| last.ty.clone())
            .unwrap_or(Type::Unit);
        TypedExpr {
            kind: TypedExprKind::Do(typed),
            ty,
            span,
        }
    }

    /// Universal expression entry point. Besides dispatching, this wrapper
    /// backfills expansion provenance on diagnostics created while checking
    /// the expression subtree: the nearest enclosing macro-produced node wins,
    /// because expansion tagging runs post-order and never overwrites.
    pub(super) fn check_expr(
        &mut self,
        expression: &Expr,
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        let before = self.diagnostics.len();
        let result = self.check_expr_dispatch(expression, env, expected);
        if !expression.provenance.is_empty() {
            let stack: Vec<crate::diagnostic::ExpansionContext> = expression
                .provenance
                .iter()
                .rev()
                .map(|provenance| crate::diagnostic::ExpansionContext {
                    macro_name: provenance.macro_name.clone(),
                    invocation_span: provenance.invocation_span,
                })
                .collect();
            for diagnostic in &mut self.diagnostics[before..] {
                if diagnostic.expansion.is_none()
                    && let Some(innermost) = stack.first()
                {
                    diagnostic.expansion = Some(innermost.clone());
                    diagnostic.expansion_stack = stack.clone();
                } else if !diagnostic.expansion_stack.is_empty() {
                    for frame in &stack {
                        if !diagnostic.expansion_stack.contains(frame) {
                            diagnostic.expansion_stack.push(frame.clone());
                        }
                    }
                }
            }
        }
        result
    }

    pub(super) fn check_expr_dispatch(
        &mut self,
        expression: &Expr,
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        match &expression.kind {
            ExprKind::Integer(value) => {
                if let Some(target) = expected.map(Type::strip_lifetimes) {
                    if matches!(target, Type::BigInt) && value.parse::<i64>().is_ok() {
                        return TypedExpr {
                            kind: TypedExprKind::NumericTower {
                                op: crate::typed::NumericTowerOp::BigIntFromInt,
                                args: vec![TypedExpr {
                                    kind: TypedExprKind::Integer(value.clone()),
                                    ty: Type::I64,
                                    span: expression.span,
                                }],
                            },
                            ty: Type::BigInt,
                            span: expression.span,
                        };
                    }
                    if matches!(target, Type::Rational) && value.parse::<i64>().is_ok() {
                        return TypedExpr {
                            kind: TypedExprKind::NumericTower {
                                op: crate::typed::NumericTowerOp::RationalFromInts,
                                args: vec![
                                    TypedExpr {
                                        kind: TypedExprKind::Integer(value.clone()),
                                        ty: Type::I64,
                                        span: expression.span,
                                    },
                                    TypedExpr {
                                        kind: TypedExprKind::Integer("1".to_owned()),
                                        ty: Type::I64,
                                        span: expression.span,
                                    },
                                ],
                            },
                            ty: Type::Rational,
                            span: expression.span,
                        };
                    }
                    if matches!(target, Type::Complex) {
                        return TypedExpr {
                            kind: TypedExprKind::NumericTower {
                                op: crate::typed::NumericTowerOp::ComplexNew,
                                args: vec![
                                    TypedExpr {
                                        kind: TypedExprKind::Float(format!("{value}.0")),
                                        ty: Type::F64,
                                        span: expression.span,
                                    },
                                    TypedExpr {
                                        kind: TypedExprKind::Float("0.0".to_owned()),
                                        ty: Type::F64,
                                        span: expression.span,
                                    },
                                ],
                            },
                            ty: Type::Complex,
                            span: expression.span,
                        };
                    }
                }
                let ty = expected
                    .filter(|ty| ty.is_integer())
                    .cloned()
                    .unwrap_or(Type::InferInt);
                TypedExpr {
                    kind: TypedExprKind::Integer(value.clone()),
                    ty,
                    span: expression.span,
                }
            }
            ExprKind::Float(value) => {
                if matches!(expected.map(Type::strip_lifetimes), Some(Type::Complex)) {
                    return TypedExpr {
                        kind: TypedExprKind::NumericTower {
                            op: crate::typed::NumericTowerOp::ComplexNew,
                            args: vec![
                                TypedExpr {
                                    kind: TypedExprKind::Float(value.clone()),
                                    ty: Type::F64,
                                    span: expression.span,
                                },
                                TypedExpr {
                                    kind: TypedExprKind::Float("0.0".to_owned()),
                                    ty: Type::F64,
                                    span: expression.span,
                                },
                            ],
                        },
                        ty: Type::Complex,
                        span: expression.span,
                    };
                }
                let ty = expected
                    .filter(|ty| ty.is_float())
                    .cloned()
                    .unwrap_or(Type::InferFloat);
                TypedExpr {
                    kind: TypedExprKind::Float(value.clone()),
                    ty,
                    span: expression.span,
                }
            }
            ExprKind::Bool(value) => TypedExpr {
                kind: TypedExprKind::Bool(*value),
                ty: Type::Bool,
                span: expression.span,
            },
            ExprKind::String(value) => TypedExpr {
                kind: TypedExprKind::String(value.clone()),
                ty: Type::Str,
                span: expression.span,
            },
            ExprKind::Char(value) => TypedExpr {
                kind: TypedExprKind::Char(*value),
                ty: Type::Char,
                span: expression.span,
            },
            ExprKind::Symbol(name) => {
                if name == "pass" {
                    return TypedExpr {
                        kind: TypedExprKind::Pass,
                        ty: Type::Unit,
                        span: expression.span,
                    };
                }
                if let Some(info) = env.lookup(name) {
                    if let Some(local_fn) = info.local_fn {
                        let synth_params: Vec<CheckedParam> = local_fn
                            .params
                            .iter()
                            .enumerate()
                            .map(|(i, p)| CheckedParam {
                                name: format!("__lust_lr_arg{}", i),
                                var_id: self.alloc_var_id(),
                                ty: p.ty.clone(),
                                span: expression.span,
                                name_span: expression.span,
                                type_span: expression.span,
                                static_fn: p.static_fn,
                            })
                            .collect();
                        let call_args: Vec<TypedExpr> = synth_params
                            .iter()
                            .map(|p| TypedExpr {
                                kind: TypedExprKind::Variable(p.name.clone()),
                                ty: p.ty.clone(),
                                span: expression.span,
                            })
                            .collect();
                        let body = TypedExpr {
                            kind: TypedExprKind::LetrecCall {
                                letrec_id: local_fn.letrec_id,
                                binding_index: local_fn.binding_index,
                                name: name.clone(),
                                name_span: expression.span,
                                args: call_args,
                            },
                            ty: local_fn.return_type.clone(),
                            span: expression.span,
                        };
                        return TypedExpr {
                            kind: TypedExprKind::Closure {
                                move_capture: false,
                                params: synth_params,
                                body: Box::new(body),
                            },
                            ty: Type::Fn {
                                params: local_fn.params.iter().map(|p| p.ty.clone()).collect(),
                                ret: Box::new(local_fn.return_type.clone()),
                            },
                            span: expression.span,
                        };
                    }
                    return TypedExpr {
                        kind: TypedExprKind::Variable(name.clone()),
                        ty: info.ty,
                        span: expression.span,
                    };
                }
                if let Some(const_value) = self.try_resolve_const_value(name, expression.span) {
                    return const_value;
                }
                if let Some(fn_value) = self.try_resolve_fn_value(name, expression.span, expected) {
                    return fn_value;
                }
                if let Some(trait_fn_value) =
                    self.try_resolve_trait_method_value(name, expression.span, expected)
                {
                    return trait_fn_value;
                }
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3001",
                        format!("unknown variable '{}'", name),
                        Some(expression.span),
                    )
                    .expected("a visible local, parameter, function, or pass")
                    .actual(name.clone()),
                );
                TypedExpr::error(expression.span)
            }
            ExprKind::List(items) => self.check_list(expression, items, env, expected),
        }
    }

    pub(super) fn check_list(
        &mut self,
        expression: &Expr,
        items: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if items.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3009",
                    "empty list is not a value",
                    Some(expression.span),
                )
                .help("use pass for the unit value")
                .fix(crate::diagnostic::fix(
                    "empty-list-to-pass",
                    "replace empty list with pass",
                    crate::diagnostic::FixSafety::Mechanical,
                    vec![crate::diagnostic::TextEdit {
                        start: expression.span.start,
                        end: expression.span.end,
                        replacement: "pass".to_owned(),
                    }],
                )),
            );
            return TypedExpr::error(expression.span);
        }
        let args = &items[1..];
        // A non-symbol callee position is a generalized call: the head is
        // checked as an expression and must have function type. This covers
        // immediately invoked closures and calls through field access.
        let Some(head) = items[0].as_symbol() else {
            let callee = self.check_expr(&items[0], env, None);
            return self.check_closure_call(expression, callee, args, env);
        };
        // Browser targets cannot perform blocking host I/O or OS process
        // operations; the matching builtins are rejected before dispatch.
        // String/path manipulation stays available.
        if self.browser_abi.is_browser()
            && matches!(
                head,
                "env-var"
                    | "args"
                    | "exit"
                    | "read-file"
                    | "read-bytes"
                    | "read-dir"
                    | "write-file"
                    | "file-exists?"
                    | "is-dir?"
                    | "is-file?"
                    | "create-dir-all"
                    | "remove-file"
                    | "open-reader"
                    | "open-writer"
                    | "open-appender"
                    | "stdin-reader"
                    | "read-line!"
                    | "read-rest!"
                    | "write-string!"
                    | "write-line!"
                    | "flush!"
                    | "run-program"
                    | "sleep-ms"
                    | "thread-spawn"
                    | "thread-scope"
                    | "thread-join"
                    | "thread-finished?"
            )
        {
            let browser_help = match head {
                "read-file" | "read-bytes" | "read-dir" | "write-file" | "file-exists?"
                | "is-dir?" | "is-file?" | "create-dir-all" | "remove-file" => {
                    "use include-str/include-bytes for static assets, game/fetch-bytes for async browser assets, or (cfg native ...) for filesystem access"
                }
                "open-reader" | "open-writer" | "open-appender" | "stdin-reader" | "read-line!"
                | "read-rest!" | "write-string!" | "write-line!" | "flush!" => {
                    "browser streams are asynchronous APIs; use game/fetch-bytes or (cfg native ...) for stream I/O"
                }
                "env-var" | "args" => {
                    "browser configuration must be explicit: pass values through generated code, fetch a config asset, or use (cfg native ...)"
                }
                "run-program" | "exit" | "sleep-ms" | "thread-spawn" | "thread-join" => {
                    "browser code is event-driven; use async/await, spawn-local, or (cfg native ...) for process/thread control"
                }
                _ => "use (cfg native ...) or browser adapters for host I/O",
            };
            self.diagnostics.push(
                Diagnostic::error(
                    "LST6028",
                    format!(
                        "'{}' is unavailable on the browser compilation target",
                        head
                    ),
                    Some(items[0].span),
                )
                .help(browser_help),
            );
            return TypedExpr::error(expression.span);
        }
        match head {
            "do" => self.check_sequence(args, env, expected, expression.span),
            "let" | "let*" => self.check_let(expression, args, env, expected),
            "letrec" => self.check_letrec(expression, args, env, expected),
            "dynamic-wind" => self.check_dynamic_wind(expression, args, env, expected),
            "unwind-protect" => self.check_unwind_protect(expression, args, env, expected),
            "bigint" | "parse-bigint" | "big-add" | "big-sub" | "big-mul" | "big-div"
            | "big-rem" | "big-neg" | "big-abs" | "big-pow" | "big-gcd" | "big-to-i64"
            | "big-to-string" | "rational" | "rat-num" | "rat-den" | "rat-add" | "rat-sub"
            | "rat-mul" | "rat-div" | "rat-neg" | "rat-abs" | "rat-to-f64" | "rat-to-string"
            | "complex" | "cx-re" | "cx-im" | "cx-add" | "cx-sub" | "cx-mul" | "cx-div"
            | "cx-neg" | "cx-conj" | "cx-abs" | "cx-norm" | "cx-to-string" => {
                self.check_numeric_tower(expression, head, args, env)
            }
            "case" => self.check_case(expression, args, env, expected),
            "define" => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "define is only valid as a statement inside a block sequence",
                        Some(expression.span),
                    )
                    .expected(
                        "(define name Type init), (define mut name Type init), or (define (name (param Type) ...) ReturnType body ...)",
                    ),
                );
                TypedExpr::error(expression.span)
            }
            "set!" => self.check_assign(expression, args, env),
            "if" => self.check_if(expression, args, env, expected),
            "while" => self.check_while(expression, args, env),
            "for" => self.check_for(expression, args, env),
            "break" => self.check_loop_control(expression, args, true),
            "continue" => self.check_loop_control(expression, args, false),
            "return" => self.check_return(expression, args, env),
            "try" => self.check_try(expression, args, env),
            "vector" => self.check_vector(expression, args, env),
            "at" => self.check_index(expression, args, env, false),
            "at-ref" => self.check_index(expression, args, env, true),
            "at-mut" => self.check_at_mut(expression, args, env),
            "vec-with-capacity" | "vec-clear!" | "vec-truncate!" | "vec-insert!"
            | "vec-remove!" | "vec-reverse!" | "vec-contains?" | "vec-extend!" | "map-keys"
            | "map-values" | "str-as-bytes" | "from-utf8" | "bytes-slice" | "with-context" => {
                self.check_coll_op(expression, head, args, env)
            }
            "len" => self.check_len(expression, args, env),
            "push!" => self.check_push(expression, args, env),
            "pop!" => self.check_pop(expression, args, env),
            "swap!" => self.check_swap(expression, args, env),
            "cmp" => self.check_cmp(expression, args, env),
            "sort!" => self.check_sort(expression, args, env),
            "sort-by!" => self.check_sort_by(expression, args, env),
            "range" => self.check_range(expression, args, env),
            "make" => self.check_make(expression, args, env),
            "match" => self.check_match(expression, args, env, expected),
            "field" => self.check_field(expression, args, env),
            "ref" => self.check_ref(expression, args, env, false),
            "mutref" => self.check_ref(expression, args, env, true),
            "deref" => self.check_deref(expression, args, env),
            "clone" => self.check_clone(expression, args, env),
            "rc" => self.check_rc(expression, args, env),
            "rc-mut" => self.check_rc_mut(expression, args, env),
            "rc-set!" => self.check_rc_set(expression, args, env),
            "with-ref" => self.check_rc_with(expression, args, env, false),
            "with-mut" => self.check_rc_with(expression, args, env, true),
            "arc" => self.check_arc(expression, args, env),
            "arc-mut" => self.check_arc_mut(expression, args, env),
            "arc-set!" => self.check_arc_set(expression, args, env),
            "with-lock" => self.check_arc_with(expression, args, env),
            "thread-spawn" => self.check_spawn(expression, args, env),
            "thread-scope" => self.check_thread_scope(expression, args, env),
            "thread-join" => self.check_join(expression, args, env),
            "thread-finished?" => self.check_thread_finished(expression, args, env),
            "hashmap" => self.check_hashmap_new(expression, args, env),
            "hashset" => self.check_hashset_new(expression, args, env),
            "map-insert!" => self.check_map_insert(expression, args, env),
            "map-get" => self.check_map_get(expression, args, env, crate::typed::MapGetMode::Copy),
            "map-get-ref" => {
                self.check_map_get(expression, args, env, crate::typed::MapGetMode::Ref)
            }
            "map-get-mut" => {
                self.check_map_get(expression, args, env, crate::typed::MapGetMode::Mut)
            }
            "map-remove!" => self.check_map_remove(expression, args, env),
            "map-contains?" => self.check_map_contains(expression, args, env),
            "set-insert!" => self.check_set_insert(expression, args, env),
            "set-remove!" => self.check_set_remove(expression, args, env),
            "set-contains?" => self.check_map_contains(expression, args, env),
            "as" => self.check_cast(expression, args, env),
            "fmt" => self.check_format(expression, args, env),
            "print" => self.check_print(expression, args, env, false, false),
            "println" => self.check_print(expression, args, env, true, false),
            "eprint" => self.check_print(expression, args, env, false, true),
            "eprintln" => self.check_print(expression, args, env, true, true),
            "lines" | "split" | "split-whitespace" | "join" | "trim" | "replace" | "contains"
            | "slice" | "char-len" | "index-of" | "starts-with" | "ends-with" | "uppercase"
            | "lowercase" | "read-file" | "read-bytes" | "read-dir" | "run-program" | "zip"
            | "enumerate" | "write-file" | "file-exists?" | "args" | "exit" | "parse-int"
            | "int-parses?" | "chars" | "digit?" | "alphabetic?" | "whitespace?" | "env-var"
            | "unix-time-ms" | "mono-time-ms" | "mono-time-ns" | "sleep-ms" | "path-join"
            | "path-parent" | "path-file-name" | "path-stem" | "path-extension" | "is-dir?"
            | "is-file?" | "create-dir-all" | "remove-file" | "open-reader" | "open-writer"
            | "open-appender" | "stdin-reader" => self.check_builtin(expression, head, args, env),
            "read-line!" | "read-rest!" | "write-string!" | "write-line!" | "flush!" => {
                self.check_stream_op(expression, head, args, env)
            }
            "assert" => self.check_assert(expression, args, env),
            "panic" => self.check_panic(expression, args, env),
            "sqrt" => self.check_sqrt(expression, args, env, expected),
            "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "atan2" | "pow" | "exp" | "log"
            | "floor" | "ceil" | "round" | "abs" | "min" | "max" | "clamp" | "lerp"
            | "to-radians" | "to-degrees" | "pi" | "tau" | "inf" | "neg-inf" | "is-nan?"
            | "is-finite?" | "is-infinite?" | "bit-and" | "bit-or" | "bit-xor" | "bit-not"
            | "shl" | "shr" | "popcount" | "leading-zeros" | "trailing-zeros" | "div-euclid"
            | "rem-euclid" | "wrapping-add" | "wrapping-sub" | "wrapping-mul"
            | "saturating-add" | "saturating-sub" | "saturating-mul" | "checked-add"
            | "checked-sub" | "checked-mul" => {
                self.check_math(expression, head, args, env, expected)
            }
            "include-str" => self.check_include_asset(expression, args, false),
            "include-bytes" => self.check_include_asset(expression, args, true),
            "array" | "array-repeat" | "array-len" | "array-get" | "array-set!"
            | "array-to-vec" | "size-of" | "align-of" | "to-le-bytes" => {
                self.check_array_or_layout_op(expression, head, args, env)
            }
            "tuple" => self.check_tuple_literal(expression, args, env, expected),
            "tuple-get" => self.check_tuple_get(expression, args, env),
            "string" => self.check_string(expression, args, env),
            "not" => self.check_not(expression, args, env),
            "and" | "or" => self.check_logical(expression, args, env, head),
            "+" | "-" | "*" | "/" | "%" => {
                self.check_arithmetic(expression, args, env, head, expected)
            }
            "=" | "!=" | "<" | "<=" | ">" | ">=" => {
                self.check_comparison(expression, args, env, head)
            }
            "fn" => self.check_closure(expression, args, env, expected),
            "quote" => self.check_sexpr_quote(expression, args, env, false),
            "quasiquote" => self.check_sexpr_quote(expression, args, env, true),
            "unquote" | "unquote-splicing" => {
                self.diagnostics.push(Diagnostic::error(
                    "LST4005",
                    format!(
                        "{} is only valid inside a macro template or quasiquote",
                        head
                    ),
                    Some(expression.span),
                ));
                TypedExpr::error(expression.span)
            }
            "sexpr-sym" | "sexpr-int" | "sexpr-float" | "sexpr-str" | "sexpr-bool"
            | "sexpr-char" | "sexpr-list" | "sexpr-to-string" | "sexpr-tag" | "sexpr-items" => {
                self.check_sexpr_op(expression, head, args, env)
            }
            "plist" | "plist-cons" | "plist-head" | "plist-tail" | "plist-empty?" | "plist-len"
            | "plist-to-vec" | "pvec" | "pvec-push" | "pvec-pop" | "pvec-get" | "pvec-set"
            | "pvec-len" | "pvec-empty?" | "pvec-to-vec" | "pmap" | "pmap-insert"
            | "pmap-remove" | "pmap-get" | "pmap-contains?" | "pmap-len" | "pmap-keys"
            | "pmap-entries" | "pset" | "pset-insert" | "pset-remove" | "pset-contains?"
            | "pset-len" | "pset-to-vec" => self.check_persistent(expression, head, args, env),
            "prop-check" | "prop-int" | "prop-bool" | "prop-string" => {
                self.check_prop(expression, head, args, env)
            }
            "yield" => self.check_yield(expression, args, env),
            "gen-next!" => self.check_gen_next(expression, args, env),
            "await" => self.check_await(expression, args, env, expected),
            "spawn-local" => self.check_spawn_local(expression, args, env),
            "block-on" => self.check_block_on(expression, args, env, expected),
            "async-select" => self.check_async_select(expression, args, env),
            "async-timeout" => self.check_async_timeout(expression, args, env),
            "wgsl" => self.check_wgsl_literal(expression, args),
            "with-restarts" => self.check_with_restarts(expression, args, env, expected),
            "or-recover" => self.check_or_recover(expression, args, env, expected),
            "cond-err" => self.check_cond_err(expression, args, env),
            _ => {
                // Local letrec functions and callable local variables shadow
                // the top-level function namespace in callee position: lexical
                // scoping wins.
                if let Some(info) = env.lookup(head) {
                    if let Some(local_fn) = info.local_fn {
                        return self.check_letrec_call(
                            expression,
                            local_fn,
                            head,
                            items[0].span,
                            args,
                            env,
                        );
                    }
                    if callable_type(&info.ty).is_some() {
                        let callee = TypedExpr {
                            kind: TypedExprKind::Variable(head.to_owned()),
                            ty: info.ty,
                            span: items[0].span,
                        };
                        return self.check_closure_call(expression, callee, args, env);
                    }
                }
                self.check_call(expression, args, env, head, items[0].span, expected)
            }
        }
    }

    /// Check a closure literal: `(fn ((name Type) ...) body ...)` with an
    /// optional `move` marker selecting Rust's move capture mode. Captures
    /// resolve lexically through the environment and their ownership is
    /// enforced by rustc; the return type is inferred from the body.
    pub(super) fn check_closure(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        let (move_capture, args) = if args.first().is_some_and(|arg| arg.is_symbol("move")) {
            (true, &args[1..])
        } else {
            (false, args)
        };
        if args.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "fn requires a parameter list and at least one body expression",
                    Some(expression.span),
                )
                .expected(
                    "(fn ((name Type) ...) body ...), (fn move ((name Type) ...) body ...), or (fn ((name Type) ...) -> Type body ...)",
                ),
            );
            return TypedExpr::error(expression.span);
        }
        let Some(param_exprs) = args[0].as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "closure parameters must form a list",
                    Some(args[0].span),
                )
                .expected("((name Type) ...)"),
            );
            return TypedExpr::error(expression.span);
        };
        let expected_param_tys = match expected.map(Type::strip_lifetimes) {
            Some(Type::Fn {
                params: exp_params, ..
            }) if exp_params.len() == param_exprs.len() => Some(exp_params),
            _ => None,
        };
        let mut params = Vec::new();
        let mut seen = HashSet::new();
        for (idx, param_expr) in param_exprs.iter().enumerate() {
            if let Some(name) = param_expr.as_symbol().map(str::to_owned)
                && let Some(ref exp_params) = expected_param_tys
            {
                if !is_value_ident(&name) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2008",
                        format!("invalid parameter identifier '{}'", name),
                        Some(param_expr.span),
                    ));
                }
                if !seen.insert(name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2009",
                        format!("duplicate parameter '{}'", name),
                        Some(param_expr.span),
                    ));
                }
                params.push(crate::typed::CheckedParam {
                    name,
                    var_id: self.alloc_var_id(),
                    ty: exp_params[idx].clone(),
                    span: param_expr.span,
                    name_span: param_expr.span,
                    type_span: param_expr.span,
                    static_fn: false,
                });
                continue;
            }
            let Some(parts) = param_expr.as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "closure parameter must be a (name Type) list",
                        Some(param_expr.span),
                    )
                    .help("add a type annotation, or pass the closure in an expected (fn ...) position"),
                );
                continue;
            };
            if parts.len() != 2 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "closure parameter must be a (name Type) list",
                        Some(param_expr.span),
                    )
                    .help("add explicit (name Type) annotations, or pass an unannotated closure in a context expecting a concrete (fn ...) type"),
                );
                continue;
            }
            let Some(name) = parts[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "closure parameter name must be a symbol",
                    Some(parts[0].span),
                ));
                continue;
            };
            if !is_value_ident(&name) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2008",
                    format!("invalid parameter identifier '{}'", name),
                    Some(parts[0].span),
                ));
            }
            if !seen.insert(name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2009",
                    format!("duplicate parameter '{}'", name),
                    Some(parts[0].span),
                ));
            }
            let ty = self.parse_scoped_type(&parts[1]).unwrap_or(Type::Error);
            params.push(crate::typed::CheckedParam {
                name,
                var_id: self.alloc_var_id(),
                ty,
                span: param_expr.span,
                name_span: parts[0].span,
                type_span: parts[1].span,
                static_fn: false,
            });
        }

        // Optional return annotation: `(fn ((x i64)) -> Type body ...)`. The
        // `->` atom can never be a value identifier (they must start with a
        // letter or underscore), so the marker is unambiguous in every
        // program. The annotation seeds the body's expected type, which is
        // what lets context-free constructors inside closure bodies infer:
        // `(fn ((y i64)) -> (Result i64 string) (Ok y))` solves E = string
        // from the annotation rather than hitting the local-inference wall.
        let mut body_args = &args[1..];
        let mut return_annotation = None;
        if body_args.first().is_some_and(|arg| arg.is_symbol("->")) {
            if body_args.len() < 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "fn return annotation requires a type and at least one body expression",
                        Some(body_args[0].span),
                    )
                    .expected("(fn ((name Type) ...) -> Type body ...)"),
                );
                return TypedExpr::error(expression.span);
            }
            match self.parse_scoped_type(&body_args[1]) {
                Ok(ty) => return_annotation = Some(ty),
                Err(mut diagnostic) => {
                    // A malformed annotation still consumes the type form:
                    // the body below it is unambiguous either way, and
                    // falling back to inference gives the best cascade.
                    diagnostic.message =
                        format!("invalid closure return annotation: {}", diagnostic.message);
                    self.diagnostics.push(diagnostic);
                    return_annotation = Some(Type::Error);
                }
            }
            body_args = &body_args[2..];
        }

        env.push_scope();
        for param in &params {
            env.insert(
                param.name.clone(),
                VarInfo {
                    var_id: param.var_id,
                    ty: param.ty.clone(),
                    mutable: false,
                    decl_name_span: None,
                    // closure parameters emit as Box<dyn Fn>: boxed storage
                    // representation, which is what makes closure-typed
                    // closure parameters valid Rust at all.
                    fn_boxed: matches!(param.ty, Type::Fn { .. }),
                    fn_generic_param: None,
                    local_fn: None,
                    fn_static: false,
                },
            );
        }
        let saved_closure_depth = self.closure_depth;
        let saved_return = self.current_return.clone();
        let saved_yield = self.current_yield_type.clone();
        let saved_loop_depth = self.loop_depth;
        if let Some(annotation) = &return_annotation {
            // An explicit `-> Type` annotation defines a complete Rust return
            // boundary, so early `return` and `try` are sound inside it.
            self.closure_depth = 0;
            self.current_return = Some(annotation.clone());
            self.current_yield_type = None;
            self.loop_depth = 0;
        } else {
            self.closure_depth += 1;
        }
        let saved_async = std::mem::replace(&mut self.current_async, false);
        let expected_ret = return_annotation.as_ref().or_else(|| {
            expected.and_then(|e| match e {
                Type::Fn { ret, .. }
                    if !contains_type_param(ret) && !matches!(ret.as_ref(), Type::Error) =>
                {
                    Some(ret.as_ref())
                }
                _ => None,
            })
        });
        let mut body = self.check_sequence(body_args, env, expected_ret, expression.span);
        if let Some(annotation) = &return_annotation {
            // The annotation is a directional coercion boundary exactly like
            // a defn return type: mismatches are frontend errors, and
            // force_type inserts the str-to-string/borrow coercion nodes
            // codegen relies on.
            unify_or_report(
                &mut self.diagnostics,
                &body.ty,
                annotation,
                body.span,
                "closure result",
            );
            force_type(&mut body, annotation);
        }
        // closure return types emit as Box<dyn Fn>: a body producing a
        // closure value must land in boxed representation.
        box_coerce(
            &mut body,
            env,
            &mut self.stored_fn_params,
            self.in_impl_method,
            &mut self.diagnostics,
        );
        self.closure_depth = saved_closure_depth;
        self.current_return = saved_return;
        self.current_yield_type = saved_yield;
        self.loop_depth = saved_loop_depth;
        self.current_async = saved_async;
        env.pop_scope();

        let ret = return_annotation.unwrap_or_else(|| body.ty.clone());
        let ty = Type::Fn {
            params: params.iter().map(|param| param.ty.clone()).collect(),
            ret: Box::new(ret),
        };
        TypedExpr {
            kind: TypedExprKind::Closure {
                move_capture,
                params,
                body: Box::new(body),
            },
            ty,
            span: expression.span,
        }
    }

    /// Check a call through a closure-typed expression. Mirrors the
    /// non-generic path of named calls: arguments unify against the
    /// function type's parameters structurally.
    pub(super) fn check_closure_call(
        &mut self,
        expression: &Expr,
        mut callee: TypedExpr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        // Default numeric inference before diagnosing so error messages
        // name concrete types rather than inference placeholders.
        default_inference(&mut callee);
        // Shared references to closures are callable transparently:
        // &Box<dyn Fn> implements Fn through Rust's blanket impls, which is
        // the read path for closures stored in vectors and structs.
        let Some((params, ret)) = callable_type(&callee.ty) else {
            if !matches!(callee.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3010",
                        format!("cannot call value of type {} as a function", callee.ty),
                        Some(callee.span),
                    )
                    .help("only closure values and function types are callable"),
                );
            }
            return TypedExpr::error(expression.span);
        };
        if args.len() != params.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "closure expects {} arguments but received {}",
                        params.len(),
                        args.len()
                    ),
                    Some(expression.span),
                )
                .expected(params.len().to_string())
                .actual(args.len().to_string()),
            );
        }
        let mut typed_args = Vec::new();
        for (index, argument) in args.iter().enumerate() {
            if let Some(param_ty) = params.get(index) {
                let mut typed = self.check_expr(argument, env, Some(param_ty));
                unify_or_report(
                    &mut self.diagnostics,
                    &typed.ty,
                    param_ty,
                    argument.span,
                    "closure argument",
                );
                force_type(&mut typed, param_ty);
                default_inference(&mut typed);
                box_coerce(
                    &mut typed,
                    env,
                    &mut self.stored_fn_params,
                    self.in_impl_method,
                    &mut self.diagnostics,
                );
                typed_args.push(typed);
            } else {
                let mut typed = self.check_expr(argument, env, None);
                default_inference(&mut typed);
                typed_args.push(typed);
            }
        }
        TypedExpr {
            kind: TypedExprKind::ClosureCall {
                callee: Box::new(callee),
                args: typed_args,
            },
            ty: *ret,
            span: expression.span,
        }
    }

    pub(super) fn check_let_binding_list(
        &mut self,
        binding_expr: &Expr,
        parts: &[Expr],
        env: &mut Env,
        form_name: &str,
        out: &mut Vec<TypedBinding>,
    ) {
        let (mutable, offset) = if parts.first().is_some_and(|part| part.is_symbol("mut")) {
            (true, 1)
        } else {
            (false, 0)
        };
        if parts.len() != offset + 3 {
            let expected_shape = match (form_name, mutable) {
                ("define", true) => "(define mut name Type init)",
                ("define", false) => "(define name Type init)",
                (_, true) => "(mut name Type init)",
                (_, false) => "(name Type init)",
            };
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!("malformed {} binding", form_name),
                    Some(binding_expr.span),
                )
                .expected(expected_shape),
            );
            return;
        }
        if !mutable && parts[offset].as_list().is_some() {
            let declared = match self.parse_scoped_type(&parts[offset + 1]) {
                Ok(ty) => ty,
                Err(diagnostic) => {
                    self.diagnostics.push(diagnostic);
                    Type::Error
                }
            };
            let mut value = self.check_expr(&parts[offset + 2], env, Some(&declared));
            if !self.dyn_ref_matches(&value.ty, &declared) {
                unify_or_report(
                    &mut self.diagnostics,
                    &value.ty,
                    &declared,
                    parts[offset + 2].span,
                    &format!("{} initializer", form_name),
                );
                force_type(&mut value, &declared);
            }
            default_inference(&mut value);
            let temp_var_id = self.alloc_var_id();
            let temp_name = format!("__lust_d_{}", temp_var_id);
            env.insert(
                temp_name.clone(),
                VarInfo {
                    var_id: temp_var_id,
                    ty: declared.clone(),
                    mutable: false,
                    decl_name_span: None,
                    fn_boxed: false,
                    fn_generic_param: None,
                    local_fn: None,
                    fn_static: false,
                },
            );
            out.push(TypedBinding {
                name: temp_name.clone(),
                var_id: temp_var_id,
                mutable: false,
                ty: declared.clone(),
                value,
                span: binding_expr.span,
                name_span: parts[offset].span,
                type_span: parts[offset + 1].span,
            });
            let mut seen = HashSet::new();
            let temp_expr = TypedExpr {
                kind: TypedExprKind::Variable(temp_name),
                ty: declared,
                span: parts[offset].span,
            };
            self.emit_destr_bindings(&parts[offset], temp_expr, env, &mut seen, out);
            return;
        }
        let Some(name) = parts[offset].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                format!("{} binding name must be a symbol", form_name),
                Some(parts[offset].span),
            ));
            return;
        };
        if !is_value_ident(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid binding identifier '{}'", name),
                Some(parts[offset].span),
            ));
        }
        let declared = match self.parse_scoped_type(&parts[offset + 1]) {
            Ok(ty) => ty,
            Err(diagnostic) => {
                self.diagnostics.push(diagnostic);
                Type::Error
            }
        };
        let mut value = self.check_expr(&parts[offset + 2], env, Some(&declared));
        if !self.dyn_ref_matches(&value.ty, &declared) {
            unify_or_report(
                &mut self.diagnostics,
                &value.ty,
                &declared,
                parts[offset + 2].span,
                &format!("{} initializer", form_name),
            );
            force_type(&mut value, &declared);
        }
        default_inference(&mut value);
        let fn_boxed = fn_value_is_boxed(&value, env);
        let fn_generic_param = if matches!(declared, Type::Fn { .. }) {
            match &value.kind {
                TypedExprKind::Variable(name) => {
                    env.lookup(name).and_then(|info| info.fn_generic_param)
                }
                _ => None,
            }
        } else {
            None
        };
        let var_id = self.alloc_var_id();
        env.insert(
            name.clone(),
            VarInfo {
                var_id,
                ty: declared.clone(),
                mutable,
                decl_name_span: Some(parts[offset].span),
                fn_boxed,
                fn_generic_param,
                local_fn: None,
                fn_static: false,
            },
        );
        out.push(TypedBinding {
            name,
            var_id,
            mutable,
            ty: declared,
            value,
            span: binding_expr.span,
            name_span: parts[offset].span,
            type_span: parts[offset + 1].span,
        });
    }

    pub(super) fn emit_destr_bindings(
        &mut self,
        pattern: &Expr,
        source_expr: TypedExpr,
        env: &mut Env,
        seen: &mut HashSet<String>,
        out: &mut Vec<TypedBinding>,
    ) {
        if let Some(sym) = pattern.as_symbol() {
            if sym == "_" {
                return;
            }
            if !is_value_ident(sym) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2008",
                    format!("invalid binding identifier '{}'", sym),
                    Some(pattern.span),
                ));
            }
            if !seen.insert(sym.to_owned()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2010",
                    format!("duplicate destructuring binding '{}'", sym),
                    Some(pattern.span),
                ));
                return;
            }
            let var_id = self.alloc_var_id();
            let ty = source_expr.ty.clone();
            let fn_boxed = fn_value_is_boxed(&source_expr, env);
            env.insert(
                sym.to_owned(),
                VarInfo {
                    var_id,
                    ty: ty.clone(),
                    mutable: false,
                    decl_name_span: Some(pattern.span),
                    fn_boxed,
                    fn_generic_param: None,
                    local_fn: None,
                    fn_static: false,
                },
            );
            out.push(TypedBinding {
                name: sym.to_owned(),
                var_id,
                mutable: false,
                ty,
                value: source_expr,
                span: pattern.span,
                name_span: pattern.span,
                type_span: pattern.span,
            });
            return;
        }
        let Some(items) = pattern.as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "destructuring pattern must be a binding, _, (mut name), (pair a b), or (Struct field ...)",
                    Some(pattern.span),
                )
                .expected("name | _ | (mut name) | (pair a b) | (Struct field ...)"),
            );
            return;
        };
        if items.is_empty() {
            self.diagnostics.push(
                Diagnostic::error("LST3003", "empty destructuring pattern", Some(pattern.span))
                    .expected("(pair a b) or (Struct field ...)"),
            );
            return;
        }
        let Some(head) = items[0].as_symbol() else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "destructuring pattern head must be a symbol",
                Some(items[0].span),
            ));
            return;
        };
        if head == "mut" {
            if items.len() != 2 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "malformed mut binding pattern",
                        Some(pattern.span),
                    )
                    .expected("(mut name)"),
                );
                return;
            }
            let Some(name) = items[1].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "mut binding name must be a symbol",
                    Some(items[1].span),
                ));
                return;
            };
            if !is_value_ident(&name) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2008",
                    format!("invalid binding identifier '{}'", name),
                    Some(items[1].span),
                ));
            }
            if !seen.insert(name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2010",
                    format!("duplicate destructuring binding '{}'", name),
                    Some(items[1].span),
                ));
                return;
            }
            let var_id = self.alloc_var_id();
            let ty = source_expr.ty.clone();
            let fn_boxed = fn_value_is_boxed(&source_expr, env);
            env.insert(
                name.clone(),
                VarInfo {
                    var_id,
                    ty: ty.clone(),
                    mutable: true,
                    decl_name_span: Some(items[1].span),
                    fn_boxed,
                    fn_generic_param: None,
                    local_fn: None,
                    fn_static: false,
                },
            );
            out.push(TypedBinding {
                name,
                var_id,
                mutable: true,
                ty,
                value: source_expr,
                span: pattern.span,
                name_span: items[1].span,
                type_span: pattern.span,
            });
            return;
        }
        if head == "pair" {
            if items.len() != 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "pair destructuring expects exactly two elements",
                        Some(pattern.span),
                    )
                    .expected("(pair first second)"),
                );
                return;
            }
            let base_ty = peel_read_indirections(&source_expr.ty);
            if !matches!(base_ty.named_parts(), Some(("Pair", _)))
                && !matches!(base_ty, Type::Error)
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        format!(
                            "pair destructuring requires a Pair value, found {}",
                            source_expr.ty
                        ),
                        Some(pattern.span),
                    )
                    .expected("(Pair A B)")
                    .actual(source_expr.ty.to_string()),
                );
                return;
            }
            let first_expr = self.check_field_from_base(
                source_expr.clone(),
                "first",
                items[1].span,
                items[1].span,
            );
            let second_expr =
                self.check_field_from_base(source_expr, "second", items[2].span, items[2].span);
            self.emit_destr_bindings(&items[1], first_expr, env, seen, out);
            self.emit_destr_bindings(&items[2], second_expr, env, seen, out);
            return;
        }
        if head == "tuple" {
            if items.len() < 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "tuple destructuring expects at least two elements",
                        Some(pattern.span),
                    )
                    .expected("(tuple a b ...)"),
                );
                return;
            }
            let base_ty = peel_read_indirections(&source_expr.ty);
            let Type::Tuple(elem_tys) = base_ty else {
                if !matches!(base_ty, Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!(
                                "tuple destructuring requires a tuple value, found {}",
                                source_expr.ty
                            ),
                            Some(pattern.span),
                        )
                        .actual(source_expr.ty.to_string()),
                    );
                }
                return;
            };
            if elem_tys.len() != items.len() - 1 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        format!(
                            "tuple destructuring has {} binding(s) for {}-element tuple",
                            items.len() - 1,
                            elem_tys.len()
                        ),
                        Some(pattern.span),
                    )
                    .expected(elem_tys.len().to_string())
                    .actual((items.len() - 1).to_string()),
                );
                return;
            }
            for (idx, (elem_pat, elem_ty)) in items[1..].iter().zip(elem_tys.iter()).enumerate() {
                let elem_expr = TypedExpr {
                    kind: TypedExprKind::TupleGet {
                        tuple: Box::new(source_expr.clone()),
                        index: idx,
                    },
                    ty: elem_ty.clone(),
                    span: elem_pat.span,
                };
                self.emit_destr_bindings(elem_pat, elem_expr, env, seen, out);
            }
            return;
        }

        let base_ty = peel_read_indirections(&source_expr.ty);
        let expected_key = canonical_key(&self.root_module, &self.current_module, head);
        let resolved_struct = match base_ty.named_parts() {
            Some((name, _)) => {
                let simple = name.rsplit('/').next().unwrap_or(name);
                if name == head || name == expected_key || simple == head {
                    Some(name.to_owned())
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            format!(
                                "struct destructuring pattern '{}' does not match type {}",
                                head, source_expr.ty
                            ),
                            Some(items[0].span),
                        )
                        .expected(name)
                        .actual(head),
                    );
                    None
                }
            }
            None if matches!(base_ty, Type::Error) => None,
            None => {
                self.diagnostics.push(Diagnostic::error(
                    "LST3004",
                    format!(
                        "struct destructuring '{}' requires a struct value or reference, found {}",
                        head, source_expr.ty
                    ),
                    Some(pattern.span),
                ));
                None
            }
        };
        let Some(resolved_name) = resolved_struct else {
            return;
        };
        if self
            .structs
            .get(&resolved_name)
            .is_some_and(|struct_def| struct_def.opaque_path.is_some())
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2050",
                    format!(
                        "'{}' is an opaque type and cannot be destructured",
                        resolved_name
                    ),
                    Some(pattern.span),
                )
                .help("opaque types are defined externally; inspect them through functions"),
            );
            return;
        }
        for spec in &items[1..] {
            if let Some(field_name) = spec.as_symbol() {
                let field_expr = self.check_field_from_base(
                    source_expr.clone(),
                    field_name,
                    spec.span,
                    spec.span,
                );
                self.emit_destr_bindings(spec, field_expr, env, seen, out);
            } else if let Some(spec_items) = spec.as_list() {
                if spec_items.len() == 2 && spec_items[0].is_symbol("mut") {
                    let Some(field_name) = spec_items[1].as_symbol() else {
                        self.diagnostics.push(Diagnostic::error(
                            "LST3003",
                            "mut field binding name must be a symbol",
                            Some(spec_items[1].span),
                        ));
                        continue;
                    };
                    let field_expr = self.check_field_from_base(
                        source_expr.clone(),
                        field_name,
                        spec_items[1].span,
                        spec.span,
                    );
                    self.emit_destr_bindings(spec, field_expr, env, seen, out);
                } else if spec_items.len() == 2 {
                    let Some(field_name) = spec_items[0].as_symbol() else {
                        self.diagnostics.push(Diagnostic::error(
                            "LST3003",
                            "struct destructuring field name must be a symbol",
                            Some(spec_items[0].span),
                        ));
                        continue;
                    };
                    let field_expr = self.check_field_from_base(
                        source_expr.clone(),
                        field_name,
                        spec_items[0].span,
                        spec.span,
                    );
                    self.emit_destr_bindings(&spec_items[1], field_expr, env, seen, out);
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3003",
                            "malformed struct destructuring field",
                            Some(spec.span),
                        )
                        .expected("field | (mut field) | (field pattern)"),
                    );
                }
            } else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "malformed struct destructuring field",
                        Some(spec.span),
                    )
                    .expected("field | (mut field) | (field pattern)"),
                );
            }
        }
    }

    pub(super) fn is_fn_define(expr: &Expr) -> bool {
        expr.as_list().is_some_and(|items| {
            items.len() >= 2
                && items[0].is_symbol("define")
                && items[1].as_list().is_some_and(|header| {
                    header
                        .first()
                        .and_then(Expr::as_symbol)
                        .is_some_and(|head| {
                            head != "pair"
                                && !crate::types::is_type_reference_name(head)
                                && header[1..]
                                    .iter()
                                    .all(|p| p.as_list().is_some_and(|pp| pp.len() == 2))
                        })
                })
        })
    }

    pub(super) fn check_internal_defines(
        &mut self,
        expressions: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        let group_start = expressions[0].span;
        if Self::is_fn_define(&expressions[0]) {
            let mut run_end = 0usize;
            while run_end < expressions.len() && Self::is_fn_define(&expressions[run_end]) {
                run_end += 1;
            }
            let mut converted = Vec::new();
            for expr in &expressions[..run_end] {
                let items = expr.as_list().expect("define list");
                if items.len() < 4 {
                    self.diagnostics.push(
                        Diagnostic::error("LST3003", "malformed define function", Some(expr.span))
                            .expected("(define (name (param Type) ...) ReturnType body ...)"),
                    );
                    continue;
                }
                let header = items[1].as_list().expect("define fn header");
                let Some(name) = header.first() else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3003",
                            "define function header must start with a function name",
                            Some(items[1].span),
                        )
                        .expected("(name (param Type) ...)"),
                    );
                    continue;
                };
                let mut params_expr =
                    Expr::new(ExprKind::List(header[1..].to_vec()), items[1].span);
                params_expr.provenance = items[1].provenance.clone();
                let mut binding_items = vec![name.clone(), params_expr, items[2].clone()];
                binding_items.extend_from_slice(&items[3..]);
                let mut binding = Expr::new(ExprKind::List(binding_items), expr.span);
                binding.provenance = expr.provenance.clone();
                converted.push(binding);
            }
            if run_end == expressions.len() {
                let end_span = expressions[run_end - 1].span;
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "define must be followed by at least one expression in the same block",
                    Some(group_start.join(end_span)),
                ));
                return TypedExpr::error(group_start.join(end_span));
            }
            let rest = &expressions[run_end..];
            let full_span = group_start.join(rest.last().map(|e| e.span).unwrap_or(group_start));
            let bindings_span = group_start.join(expressions[run_end - 1].span);
            let mut letrec_args = vec![Expr::new(ExprKind::List(converted), bindings_span)];
            letrec_args.extend_from_slice(rest);
            let synthetic = Expr::new(ExprKind::List(Vec::new()), full_span);
            return self.check_letrec(&synthetic, &letrec_args, env, expected);
        }

        let mut run_end = 0usize;
        while run_end < expressions.len()
            && expressions[run_end].head_symbol() == Some("define")
            && !Self::is_fn_define(&expressions[run_end])
        {
            run_end += 1;
        }
        env.push_scope();
        let mut bindings = Vec::new();
        for expr in &expressions[..run_end] {
            let items = expr.as_list().expect("define list");
            self.check_let_binding_list(expr, &items[1..], env, "define", &mut bindings);
        }
        if run_end == expressions.len() {
            let end_span = expressions[run_end - 1].span;
            env.pop_scope();
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "define must be followed by at least one expression in the same block",
                Some(group_start.join(end_span)),
            ));
            return TypedExpr::error(group_start.join(end_span));
        }
        let rest = &expressions[run_end..];
        let full_span = group_start.join(rest.last().map(|e| e.span).unwrap_or(group_start));
        let body = self.check_sequence(rest, env, expected, full_span);
        env.pop_scope();
        let ty = body.ty.clone();
        TypedExpr {
            kind: TypedExprKind::Let {
                bindings,
                body: Box::new(body),
            },
            ty,
            span: full_span,
        }
    }

    pub(super) fn check_with_restarts(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() != 3 {
            return self.arity_error(expression, "with-restarts", 3, args.len());
        }
        let mut max_retries = self.check_expr(&args[0], env, Some(&Type::I64));
        if !(max_retries.ty.strip_lifetimes().is_integer()
            || matches!(max_retries.ty, Type::InferInt | Type::Error))
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    format!(
                        "with-restarts max-retries must be an integer, found {}",
                        max_retries.ty
                    ),
                    Some(args[0].span),
                )
                .expected("i64"),
            );
        }
        default_inference(&mut max_retries);
        let action_expected = expected.map(|ret| Type::Fn {
            params: vec![Type::I64],
            ret: Box::new(ret.clone()),
        });
        let action = self.check_expr(&args[1], env, action_expected.as_ref());
        let (ok_ty, err_ty) = match callable_type(&action.ty) {
            Some((params, ret)) => {
                if params.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3003",
                            format!(
                                "with-restarts action must take 1 attempt parameter (i64), found {}",
                                params.len()
                            ),
                            Some(args[1].span),
                        )
                        .expected("(fn (i64) (Result T E))"),
                    );
                } else {
                    unify_or_report(
                        &mut self.diagnostics,
                        &params[0],
                        &Type::I64,
                        args[1].span,
                        "with-restarts attempt parameter",
                    );
                }
                match ret.named_parts() {
                    Some(("Result", targs)) if targs.len() == 2 => {
                        (targs[0].clone(), targs[1].clone())
                    }
                    _ => {
                        if !matches!(*ret, Type::Error) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "LST3040",
                                    format!(
                                        "with-restarts action must return (Result T E), found {}",
                                        ret
                                    ),
                                    Some(args[1].span),
                                )
                                .expected("(Result T E)"),
                            );
                        }
                        (Type::Error, Type::Error)
                    }
                }
            }
            None => {
                if !matches!(action.ty, Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3041",
                            format!(
                                "with-restarts action must be (fn (i64) (Result T E)), found {}",
                                action.ty
                            ),
                            Some(args[1].span),
                        )
                        .expected("(fn (i64) (Result T E))"),
                    );
                }
                (Type::Error, Type::Error)
            }
        };
        let restart_ty = Type::Generic {
            name: "Restart".to_owned(),
            args: vec![ok_ty.clone(), err_ty.clone()],
        };
        let handler_expected = Type::Fn {
            params: vec![
                Type::Ref {
                    mutable: false,
                    inner: Box::new(err_ty.clone()),
                },
                Type::I64,
            ],
            ret: Box::new(restart_ty),
        };
        let handler = self.check_expr(&args[2], env, Some(&handler_expected));
        if !matches!(ok_ty, Type::Error) && !matches!(err_ty, Type::Error) {
            unify_or_report(
                &mut self.diagnostics,
                &handler.ty,
                &handler_expected,
                args[2].span,
                "with-restarts handler",
            );
        }
        TypedExpr {
            kind: TypedExprKind::WithRestarts {
                max_retries: Box::new(max_retries),
                action: Box::new(action),
                handler: Box::new(handler),
            },
            ty: Type::Generic {
                name: "Result".to_owned(),
                args: vec![ok_ty, err_ty],
            },
            span: expression.span,
        }
    }

    pub(super) fn check_or_recover(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        expected: Option<&Type>,
    ) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "or-recover", 2, args.len());
        }
        let result = self.check_expr(&args[0], env, expected);
        let (ok_ty, err_ty) = match result.ty.named_parts() {
            Some(("Result", targs)) if targs.len() == 2 => (targs[0].clone(), targs[1].clone()),
            _ => {
                if !matches!(result.ty, Type::Error) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3040",
                            format!("or-recover expects a (Result T E), found {}", result.ty),
                            Some(args[0].span),
                        )
                        .expected("(Result T E)"),
                    );
                }
                (Type::Error, Type::Error)
            }
        };
        let res_ty = Type::Generic {
            name: "Result".to_owned(),
            args: vec![ok_ty.clone(), err_ty.clone()],
        };
        let handler_expected = Type::Fn {
            params: vec![err_ty.clone()],
            ret: Box::new(res_ty.clone()),
        };
        let handler = self.check_expr(&args[1], env, Some(&handler_expected));
        if !matches!(ok_ty, Type::Error) && !matches!(err_ty, Type::Error) {
            unify_or_report(
                &mut self.diagnostics,
                &handler.ty,
                &handler_expected,
                args[1].span,
                "or-recover handler",
            );
        }
        TypedExpr {
            kind: TypedExprKind::OrRecover {
                result: Box::new(result),
                handler: Box::new(handler),
            },
            ty: res_ty,
            span: expression.span,
        }
    }

    pub(super) fn check_cond_err(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "cond-err", 2, args.len());
        }
        let is_str_like = |ty: &Type| {
            let s = ty.strip_lifetimes();
            matches!(s, Type::Str | Type::String | Type::Error)
                || matches!(&s, Type::Ref { inner, .. } if matches!(inner.as_ref(), Type::Str | Type::String))
        };
        let kind = self.check_expr(&args[0], env, Some(&Type::Str));
        if !is_str_like(&kind.ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    format!("cond-err kind expects str or string, found {}", kind.ty),
                    Some(args[0].span),
                )
                .expected("str"),
            );
        }
        let message = self.check_expr(&args[1], env, Some(&Type::Str));
        if !is_str_like(&message.ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    format!(
                        "cond-err message expects str or string, found {}",
                        message.ty
                    ),
                    Some(args[1].span),
                )
                .expected("str"),
            );
        }
        TypedExpr {
            kind: TypedExprKind::CondErr {
                kind: Box::new(kind),
                message: Box::new(message),
            },
            ty: Type::Struct("Condition".to_owned()),
            span: expression.span,
        }
    }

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
