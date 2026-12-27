use super::*;

impl Checker {
    /// Resolve a possibly-qualified function reference to its canonical
    /// registry key, enforcing the module rules: qualified references need a
    /// direct `(mod ...)` declaration in the current file and a public target;
    /// unqualified references resolve only within the current module.
    pub(super) fn resolve_function_name(&mut self, name: &str, span: Span) -> Option<String> {
        if let Some((module, simple)) = name.rsplit_once('/') {
            if !crate::types::is_module_name(module) || !is_value_ident(simple) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST6006",
                        format!("malformed qualified reference '{}'", name),
                        Some(span),
                    )
                    .expected("module/name with valid identifier segments"),
                );
                return None;
            }
            if module == self.current_module {
                // Self-qualification is legal and means the same as the bare name.
                return Some(canonical_key(
                    &self.root_module,
                    &self.current_module,
                    simple,
                ));
            }
            if !self.current_imports.iter().any(|import| import == module) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST6007",
                        format!("module '{}' is not declared in this file", module),
                        Some(span),
                    )
                    .help(format!("add (mod {}) at top level to reference it", module)),
                );
                return None;
            }
            let key = self.resolve_reexport(&canonical_key(&self.root_module, module, simple));
            let is_private = self.functions.get(&key).is_some_and(|sig| !sig.public)
                || self
                    .multi_arity_public
                    .get(&key)
                    .is_some_and(|public| !public);
            if is_private {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST6008",
                        format!("function '{}' is private to module '{}'", name, module),
                        Some(span),
                    )
                    .help("mark the definition pub: (defn pub name ...)"),
                );
                return None;
            }
            return Some(key);
        }
        Some(canonical_key(&self.root_module, &self.current_module, name))
    }

    pub(super) fn try_resolve_fn_value(
        &mut self,
        name: &str,
        span: Span,
        expected: Option<&Type>,
    ) -> Option<TypedExpr> {
        let canonical = if let Some((module, simple)) = name.rsplit_once('/') {
            if !crate::types::is_module_name(module) || !is_value_ident(simple) {
                return None;
            }
            if module == self.current_module {
                canonical_key(&self.root_module, &self.current_module, simple)
            } else if self.current_imports.iter().any(|import| import == module) {
                let key = self.resolve_reexport(&canonical_key(&self.root_module, module, simple));
                let is_private = self.functions.get(&key).is_some_and(|sig| !sig.public)
                    || self
                        .multi_arity_public
                        .get(&key)
                        .is_some_and(|public| !public);
                if is_private {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST6008",
                            format!("function '{}' is private to module '{}'", name, module),
                            Some(span),
                        )
                        .help("mark the definition pub: (defn pub name ...)"),
                    );
                    return Some(TypedExpr::error(span));
                }
                key
            } else {
                return None;
            }
        } else {
            canonical_key(&self.root_module, &self.current_module, name)
        };
        let canonical = if let Some(overloads) = self.multi_arity_fns.get(&canonical).cloned() {
            let wanted_arity = match expected.map(Type::strip_lifetimes) {
                Some(Type::Fn { params, .. }) => Some(params.len()),
                _ => None,
            };
            if let Some(arity) = wanted_arity
                && self
                    .functions
                    .get(&canonical)
                    .is_some_and(|sig| sig.rest_elem_type.is_some() && arity == sig.params.len())
            {
                canonical
            } else if let Some(arity) = wanted_arity
                && let Some((_, clause_key)) = overloads.iter().find(|(a, _)| *a == arity)
            {
                clause_key.clone()
            } else {
                let arities = overloads
                    .iter()
                    .map(|(a, _)| a.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        match wanted_arity {
                            Some(arity) => format!(
                                "multi-arity function '{}' has no clause for {} argument(s) (available arities: {})",
                                name, arity, arities
                            ),
                            None => format!(
                                "cannot select arity for multi-arity function '{}' in value position (available arities: {})",
                                name, arities
                            ),
                        },
                        Some(span),
                    )
                    .help(format!(
                        "add a function type annotation or wrap '{}' in (fn ...)",
                        name
                    )),
                );
                return Some(TypedExpr::error(span));
            }
        } else {
            canonical
        };
        let signature = self.functions.get(&canonical)?.clone();
        if signature
            .params
            .iter()
            .any(|p| matches!(p.ty.strip_lifetimes(), Type::Fn { .. }))
            || matches!(signature.return_type.strip_lifetimes(), Type::Fn { .. })
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3001",
                    format!(
                        "higher-order function '{}' cannot be used as a bare value",
                        name
                    ),
                    Some(span),
                )
                .help(format!("wrap it in (fn ... ({} ...))", name)),
            );
            return Some(TypedExpr::error(span));
        }

        let raw_fn_ty = Type::Fn {
            params: signature.params.iter().map(|p| p.ty.clone()).collect(),
            ret: Box::new(signature.call_return_type()),
        };

        if signature.type_params.is_empty() {
            return Some(TypedExpr {
                kind: TypedExprKind::FnValue {
                    function: canonical,
                    type_args: Vec::new(),
                },
                ty: raw_fn_ty,
                span,
            });
        }

        let mut substitutions = HashMap::new();
        if let Some(expected_ty) = expected {
            let before = substitutions.clone();
            if !infer_type_arguments(&raw_fn_ty, expected_ty, &mut substitutions) {
                substitutions = before;
            }
        }
        for sub in substitutions.values_mut() {
            *sub = default_type_inference(sub);
        }
        let mut type_args = Vec::with_capacity(signature.type_params.len());
        let mut missing = false;
        for type_param in &signature.type_params {
            if let Some(ty) = substitutions.get(&type_param.name) {
                type_args.push(ty.clone());
            } else {
                missing = true;
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3032",
                        format!(
                            "cannot infer type parameter '{}' for function '{}' in value position",
                            type_param.name, name
                        ),
                        Some(span),
                    )
                    .help(format!(
                        "add a function type annotation or wrap '{}' in (fn ...)",
                        name
                    )),
                );
                substitutions.insert(type_param.name.clone(), Type::Error);
                type_args.push(Type::Error);
            }
        }
        if missing {
            return Some(TypedExpr::error(span));
        }
        for type_param in &signature.type_params {
            if type_param.bounds.is_empty() {
                continue;
            }
            let Some(instantiated) = substitutions.get(&type_param.name) else {
                continue;
            };
            if matches!(instantiated, Type::Error) || !contains_type_param(instantiated) {
                continue;
            }
            for bound in &type_param.bounds {
                if bound.external {
                    continue;
                }
                if !self.capability_satisfied(instantiated, &bound.name) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3034",
                            format!(
                                "type parameter in {} does not satisfy the {} bound required by '{}'",
                                instantiated, bound.name, name
                            ),
                            Some(span),
                        )
                        .help(format!(
                            "declare the bound on the enclosing function: (defn name ((T {})) ...)",
                            bound.name
                        )),
                    );
                }
            }
        }
        let fn_ty = self.normalize_assoc_type(&substitute_type(&raw_fn_ty, &substitutions));
        Some(TypedExpr {
            kind: TypedExprKind::FnValue {
                function: canonical,
                type_args,
            },
            ty: fn_ty,
            span,
        })
    }

    pub(super) fn trait_witness_key(witness: &Type) -> Option<&str> {
        match witness {
            Type::Struct(key) | Type::Generic { name: key, .. } | Type::DynTrait(key) => {
                Some(key.as_str())
            }
            _ => None,
        }
    }

    pub(super) fn trait_receiver_matches(&self, witness: &Type, trait_key: &str) -> bool {
        match witness {
            Type::DynTrait(dyn_key) => {
                let dyn_resolved = self
                    .resolve_trait_key(dyn_key)
                    .unwrap_or_else(|| dyn_key.clone());
                let simple = trait_key.rsplit('/').next().unwrap_or(trait_key);
                if dyn_resolved == trait_key {
                    return true;
                }
                let mut stack = self
                    .traits
                    .get(&dyn_resolved)
                    .map(|td| td.supertraits.clone())
                    .unwrap_or_default();
                while let Some(sup) = stack.pop() {
                    if sup == trait_key || sup.rsplit('/').next() == Some(simple) {
                        return true;
                    }
                    if let Some(td) = self.traits.get(&sup) {
                        stack.extend(td.supertraits.iter().cloned());
                    }
                }
                false
            }
            Type::Param(param_name) => self.has_trait_bound_or_super(param_name, trait_key),
            Type::Struct(key) | Type::Generic { name: key, .. } => self.has_impl(trait_key, key),
            _ => false,
        }
    }

    pub(super) fn trait_impl_substitutions(
        &self,
        trait_def: &CheckedTrait,
        trait_key: &str,
        witness_key: Option<&str>,
    ) -> HashMap<String, Type> {
        let mut trait_subst = HashMap::new();
        if !trait_def.type_params.is_empty()
            && let Some(key) = witness_key
            && let Some((_, _, targs, _)) = self
                .impl_registry
                .iter()
                .find(|(tk, tyk, _, _)| tk == trait_key && tyk == key)
        {
            for (tp, arg) in trait_def.type_params.iter().zip(targs.iter()) {
                trait_subst.insert(tp.name.clone(), arg.clone());
            }
        }
        trait_subst
    }

    pub(super) fn try_resolve_trait_method_value(
        &mut self,
        name: &str,
        span: Span,
        expected: Option<&Type>,
    ) -> Option<TypedExpr> {
        let (method_key, trait_key, method_index) =
            self.resolve_trait_method(name).or_else(|| {
                let (trait_part, method_part) = name.rsplit_once('/')?;
                let trait_key = self.resolve_trait_key(trait_part)?;
                let trait_def = self.traits.get(&trait_key)?;
                let idx = trait_def
                    .methods
                    .iter()
                    .position(|m| m.name == method_part)?;
                let method_key = if trait_def.module == self.root_module {
                    method_part.to_owned()
                } else {
                    format!("{}/{}", trait_def.module, method_part)
                };
                Some((method_key, trait_key, idx))
            })?;
        if !self.trait_method_visible(&trait_key) {
            return None;
        }
        let trait_def = self.traits.get(&trait_key)?.clone();
        let declared = trait_def.methods[method_index].clone();
        let Some(Type::Fn {
            params: exp_params,
            ret: exp_ret,
        }) = expected
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3032",
                    format!(
                        "trait method '{}' in value position requires an expected function type",
                        name
                    ),
                    Some(span),
                )
                .help(format!(
                    "annotate the binding as (fn ...) or wrap '{}' in (fn ...)",
                    name
                )),
            );
            return Some(TypedExpr::error(span));
        };
        if exp_params.is_empty() || exp_params.len() != declared.params.len() {
            return None;
        }
        let mut witness = exp_params[0].clone();
        while let Type::Ref { inner, .. } = witness.clone() {
            witness = *inner;
        }
        if !self.trait_receiver_matches(&witness, &trait_key) {
            return None;
        }
        let trait_subst = self.trait_impl_substitutions(
            &trait_def,
            &trait_key,
            Self::trait_witness_key(&witness),
        );
        let substituted: Vec<Type> = declared
            .params
            .iter()
            .map(|param| {
                let st = substitute_type(&param.ty, &trait_subst);
                self.normalize_assoc_type(&substitute_self(&st, &witness))
            })
            .collect();
        let ret_ty = self.normalize_assoc_type(&substitute_self(
            &substitute_type(&declared.return_type, &trait_subst),
            &witness,
        ));
        for (got, want) in exp_params.iter().zip(substituted.iter()) {
            unify_or_report(
                &mut self.diagnostics,
                got,
                want,
                span,
                "trait method value parameter",
            );
        }
        unify_or_report(
            &mut self.diagnostics,
            &ret_ty,
            exp_ret,
            span,
            "trait method value return",
        );
        let synth_params: Vec<CheckedParam> = substituted
            .iter()
            .enumerate()
            .map(|(i, ty)| CheckedParam {
                name: format!("__lust_tm_arg{}", i),
                var_id: self.alloc_var_id(),
                ty: ty.clone(),
                span,
                name_span: span,
                type_span: span,
                static_fn: false,
            })
            .collect();
        let call_args: Vec<TypedExpr> = synth_params
            .iter()
            .map(|p| TypedExpr {
                kind: TypedExprKind::Variable(p.name.clone()),
                ty: p.ty.clone(),
                span,
            })
            .collect();
        let body = TypedExpr {
            kind: TypedExprKind::Call {
                function: method_key,
                name_span: span,
                args: call_args,
                through_trait: Some(trait_key),
            },
            ty: ret_ty.clone(),
            span,
        };
        Some(TypedExpr {
            kind: TypedExprKind::Closure {
                move_capture: false,
                params: synth_params,
                body: Box::new(body),
            },
            ty: Type::Fn {
                params: substituted,
                ret: Box::new(ret_ty),
            },
            span,
        })
    }

    /// Resolve a trait method name in the current module context using the
    /// same module discipline as function resolution. Returns the canonical
    /// method key plus its trait key and method index.
    pub(super) fn resolve_trait_method(&self, name: &str) -> Option<(String, String, usize)> {
        let root = &self.root_module;
        let module = &self.current_module;
        let simple = name.rsplit('/').next().unwrap_or(name);
        let candidates: Vec<String> = if name.contains('/') {
            vec![canonical_key(root, module, simple)]
        } else {
            let mut found = vec![canonical_key(root, module, name)];
            found.push(canonical_key(root, root, name));
            for import in &self.current_imports {
                found.push(format!("{}/{}", import, name));
            }
            found
        };
        for candidate in candidates {
            if let Some((trait_key, index)) = self.trait_methods.get(&candidate) {
                return Some((candidate, trait_key.clone(), *index));
            }
        }
        if let Some((trait_key, index)) = self.trait_methods.get(name) {
            return Some((name.to_owned(), trait_key.clone(), *index));
        }
        None
    }

    /// Whether a trait method resolved from another module is visible here:
    /// traits follow the same privacy discipline as functions.
    pub(super) fn trait_method_visible(&self, trait_key: &str) -> bool {
        self.traits
            .get(trait_key)
            .is_some_and(|trait_def| trait_def.public || trait_def.module == self.current_module)
    }

    /// Check a call to a trait method. Dispatch is static: the first
    /// argument's type (the receiver, with references peeled) determines the
    /// impl. Concrete types require a registered impl; type parameters
    /// require the trait among their bounds.
    pub(super) fn check_trait_method_call(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        method: &(String, String, usize),
        name_span: Span,
    ) -> TypedExpr {
        let (method_key, trait_key, method_index) = method;
        let Some(trait_def) = self.traits.get(trait_key).cloned() else {
            return TypedExpr::error(expression.span);
        };
        let declared = trait_def.methods[*method_index].clone();
        if args.len() != declared.params.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "trait method '{}' expects {} arguments but received {}",
                        declared.name,
                        declared.params.len(),
                        args.len()
                    ),
                    Some(expression.span),
                )
                .expected(declared.params.len().to_string())
                .actual(args.len().to_string()),
            );
            return TypedExpr::error(expression.span);
        }
        let mut typed_args = Vec::new();
        for argument in args {
            let mut typed = self.check_expr(argument, env, None);
            default_inference(&mut typed);
            typed_args.push(typed);
        }
        let Some(receiver) = typed_args.first() else {
            return TypedExpr::error(expression.span);
        };
        // The witness type: the receiver with leading references peeled.
        let mut witness = receiver.ty.clone();
        while let Type::Ref { inner, .. } = witness.clone() {
            witness = *inner;
        }
        let witness_key = match &witness {
            Type::Struct(key) => Some(key.clone()),
            Type::Generic { name, .. } => Some(name.clone()),
            Type::DynTrait(key) => Some(key.clone()),
            Type::Param(_) => None,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2042",
                        format!(
                            "trait method '{}' requires a user-defined type, dyn trait, or type parameter receiver; found {}",
                            declared.name, other
                        ),
                        Some(args[0].span),
                    )
                    .help("traits are implemented for structs and enums"),
                );
                return TypedExpr::error(expression.span);
            }
        };
        // Resolve trait type-parameter substitution when the impl supplies concrete trait args.
        let mut trait_subst: HashMap<String, Type> = HashMap::new();
        if let Some(trait_def) = self.traits.get(trait_key)
            && !trait_def.type_params.is_empty()
            && let Some(key) = &witness_key
            && let Some((_, _, targs, _)) = self
                .impl_registry
                .iter()
                .find(|(tk, tyk, _, _)| tk == trait_key && tyk == key)
        {
            for (tp, arg) in trait_def.type_params.iter().zip(targs.iter()) {
                trait_subst.insert(tp.name.clone(), arg.clone());
            }
        }
        let substituted: Vec<Type> = declared
            .params
            .iter()
            .map(|param| {
                let st = substitute_type(&param.ty, &trait_subst);
                self.normalize_assoc_type(&substitute_self(&st, &witness))
            })
            .collect();
        match &witness {
            Type::DynTrait(dyn_key) => {
                let dyn_resolved = self
                    .resolve_trait_key(dyn_key)
                    .unwrap_or_else(|| dyn_key.clone());
                let simple = trait_key.rsplit('/').next().unwrap_or(trait_key);
                let mut ok = dyn_resolved == *trait_key;
                if !ok {
                    let mut stack = self
                        .traits
                        .get(&dyn_resolved)
                        .map(|td| td.supertraits.clone())
                        .unwrap_or_default();
                    while let Some(sup) = stack.pop() {
                        if sup == *trait_key || sup.rsplit('/').next() == Some(simple) {
                            ok = true;
                            break;
                        }
                        if let Some(td) = self.traits.get(&sup) {
                            stack.extend(td.supertraits.iter().cloned());
                        }
                    }
                }
                if !ok {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2042",
                        format!(
                            "dyn trait '{}' does not satisfy trait '{}'",
                            dyn_key, simple
                        ),
                        Some(args[0].span),
                    ));
                    return TypedExpr::error(expression.span);
                }
            }
            Type::Param(param_name) => {
                let simple = trait_key.rsplit('/').next().unwrap_or(trait_key);
                let has_bound = self.has_trait_bound_or_super(param_name, trait_key);
                if !has_bound {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2043",
                            format!(
                                "type parameter '{}' does not implement trait '{}'",
                                param_name, simple
                            ),
                            Some(args[0].span),
                        )
                        .help(format!(
                            "add the bound to the function's type parameter: (({} {}) ...)",
                            param_name, simple
                        )),
                    );
                    return TypedExpr::error(expression.span);
                }
            }
            _ => {
                let key = witness_key.expect("concrete witness");
                if !self.has_impl(trait_key, &key) {
                    let simple = trait_key.rsplit('/').next().unwrap_or(trait_key);
                    let type_simple = key.rsplit('/').next().unwrap_or(&key);
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2042",
                            format!(
                                "type '{}' does not implement trait '{}'",
                                type_simple, simple
                            ),
                            Some(args[0].span),
                        )
                        .help(format!(
                            "write (impl {} for {} ...) with every trait method",
                            simple, type_simple
                        )),
                    );
                    return TypedExpr::error(expression.span);
                }
            }
        }
        for (index, typed) in typed_args.iter_mut().enumerate() {
            let expected = &substituted[index];
            unify_or_report(
                &mut self.diagnostics,
                &typed.ty,
                expected,
                args[index].span,
                "trait method argument",
            );
            force_type(typed, expected);
        }
        TypedExpr {
            kind: TypedExprKind::Call {
                function: method_key.to_owned(),
                name_span,
                args: typed_args,
                through_trait: Some(trait_key.to_owned()),
            },
            ty: self.normalize_assoc_type(&substitute_self(
                &substitute_type(&declared.return_type, &trait_subst),
                &witness,
            )),
            span: expression.span,
        }
    }

    pub(super) fn check_call(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        name: &str,
        name_span: Span,
        expected: Option<&Type>,
    ) -> TypedExpr {
        let Some(canonical) = self.resolve_function_name(name, expression.span) else {
            return TypedExpr::error(expression.span);
        };
        let canonical = if let Some(overloads) = self.multi_arity_fns.get(&canonical).cloned() {
            if let Some((_, clause_key)) = overloads.iter().find(|(arity, _)| *arity == args.len())
            {
                clause_key.clone()
            } else if self
                .functions
                .get(&canonical)
                .is_some_and(|sig| sig.rest_elem_type.is_some())
                && args.len() > overloads.last().map(|(a, _)| *a).unwrap_or(0)
            {
                canonical
            } else {
                let min_arity = overloads.first().map(|(a, _)| *a).unwrap_or(0);
                let has_rest = self
                    .functions
                    .get(&canonical)
                    .is_some_and(|sig| sig.rest_elem_type.is_some());
                let expected_desc = if has_rest {
                    format!("at least {}", min_arity)
                } else {
                    format!(
                        "one of [{}]",
                        overloads
                            .iter()
                            .map(|(a, _)| a.to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        format!(
                            "function '{}' expects {} arguments but received {}",
                            name,
                            expected_desc,
                            args.len()
                        ),
                        Some(expression.span),
                    )
                    .expected(expected_desc)
                    .actual(args.len().to_string()),
                );
                return TypedExpr::error(expression.span);
            }
        } else {
            canonical
        };
        let Some(signature) = self.functions.get(&canonical).cloned() else {
            // Names that are not functions may be trait methods; dispatch is
            // resolved statically from the receiver type.
            if env.lookup(name).is_none()
                && let Some((method_key, trait_key, method_index)) = self.resolve_trait_method(name)
            {
                if !self.trait_method_visible(&trait_key) {
                    if let Some(trait_def) = self.traits.get(&trait_key).cloned() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2044",
                                format!(
                                    "trait '{}' is private to module '{}'",
                                    trait_def.name, trait_def.module
                                ),
                                Some(name_span),
                            )
                            .help("mark the trait definition pub: (deftrait pub Name ...)"),
                        );
                    }
                    return TypedExpr::error(expression.span);
                }
                return self.check_trait_method_call(
                    expression,
                    args,
                    env,
                    &(method_key, trait_key, method_index),
                    name_span,
                );
            }
            if env.lookup(name).is_none()
                && !args.is_empty()
                && self.inherent_methods.keys().any(|(_, m)| m == name)
            {
                let mut typed_args = Vec::with_capacity(args.len());
                for arg in args {
                    let mut typed = self.check_expr(arg, env, None);
                    default_inference(&mut typed);
                    typed_args.push(typed);
                }
                let mut witness = typed_args[0].ty.clone();
                while let Type::Ref { inner, .. } = witness.clone() {
                    witness = *inner;
                }
                let recv_key = match &witness {
                    Type::Struct(key) => Some(key.clone()),
                    Type::Generic { name: g, .. } => Some(g.clone()),
                    _ => None,
                };
                if let Some(recv_key) = recv_key
                    && let Some(method_sig) = self
                        .inherent_methods
                        .get(&(recv_key.clone(), name.to_owned()))
                        .cloned()
                {
                    if typed_args.len() != method_sig.params.len() {
                        return self.arity_error(
                            expression,
                            name,
                            method_sig.params.len(),
                            typed_args.len(),
                        );
                    }
                    for (idx, typed) in typed_args.iter_mut().enumerate() {
                        let exp_ty = &method_sig.params[idx].ty;
                        unify_or_report(
                            &mut self.diagnostics,
                            &typed.ty,
                            exp_ty,
                            args[idx].span,
                            "method argument",
                        );
                        force_type(typed, exp_ty);
                    }
                    return TypedExpr {
                        kind: TypedExprKind::Call {
                            function: name.to_owned(),
                            name_span,
                            args: typed_args,
                            through_trait: Some(recv_key),
                        },
                        ty: method_sig.return_type,
                        span: expression.span,
                    };
                }
            }
            if let Some(info) = env.lookup(name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3010",
                        format!(
                            "cannot call variable '{}' of type {} as a function",
                            name, info.ty
                        ),
                        Some(name_span),
                    )
                    .help("only closure values of (fn ...) type are callable"),
                );
            // Result combinators resolve in the fallback chain, after every
            // user-defined meaning of the name: a user function or closure
            // variable named unwrap-or wins, exactly like constructor
            // shorthand yields to real functions. The compiler forms exist
            // for programs that never claim the names.
            } else if matches!(
                name,
                "map-ok"
                    | "map-error"
                    | "map-some"
                    | "and-then"
                    | "or-else"
                    | "unwrap-or"
                    | "unwrap-or-else"
                    | "ok"
                    | "ok-or"
            ) {
                return self.check_result_combinator(expression, args, env, expected);
            } else if let Some(constructed) =
                self.check_variant_shorthand(expression, args, env, name, name_span, expected)
            {
                return constructed;
            } else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3002",
                        format!("unknown function or builtin '{}'", name),
                        Some(expression.span),
                    )
                    .help("functions must be defined with defn before use"),
                );
            }
            return TypedExpr::error(expression.span);
        };
        let rest_elem_type = signature.rest_elem_type.clone();
        let fixed_count = signature.params.len() - usize::from(rest_elem_type.is_some());
        if rest_elem_type.is_some() {
            if args.len() < fixed_count {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        format!(
                            "function '{}' expects at least {} arguments but received {}",
                            name,
                            fixed_count,
                            args.len()
                        ),
                        Some(expression.span),
                    )
                    .expected(format!("at least {}", fixed_count))
                    .actual(args.len().to_string()),
                );
            }
        } else if args.len() != signature.params.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "function '{}' expects {} arguments but received {}",
                        name,
                        signature.params.len(),
                        args.len()
                    ),
                    Some(expression.span),
                )
                .expected(signature.params.len().to_string())
                .actual(args.len().to_string()),
            );
        }

        if signature.type_params.is_empty() {
            let mut typed_args = Vec::new();
            for (index, argument) in args.iter().take(fixed_count).enumerate() {
                if let Some(param) = signature.params.get(index) {
                    let mut typed = self.check_expr(argument, env, Some(&param.ty));
                    if !self.dyn_ref_matches(&typed.ty, &param.ty) {
                        unify_or_report(
                            &mut self.diagnostics,
                            &typed.ty,
                            &param.ty,
                            argument.span,
                            "function argument",
                        );
                        force_type(&mut typed, &param.ty);
                    }
                    default_inference(&mut typed);
                    if let TypedExprKind::Variable(var_name) = &typed.kind
                        && let Some(caller_param) =
                            env.lookup(var_name).and_then(|info| info.fn_generic_param)
                        && let Some(caller_key) = &self.current_fn_key
                    {
                        self.fn_param_edges.push((
                            caller_key.clone(),
                            caller_param,
                            canonical.clone(),
                            index,
                        ));
                    }
                    typed_args.push(typed);
                } else {
                    let mut typed = self.check_expr(argument, env, None);
                    default_inference(&mut typed);
                    typed_args.push(typed);
                }
            }
            if let Some(elem_ty) = &rest_elem_type {
                let mut elements = Vec::new();
                for argument in args.iter().skip(fixed_count) {
                    let mut typed = self.check_expr(argument, env, Some(elem_ty));
                    unify_or_report(
                        &mut self.diagnostics,
                        &typed.ty,
                        elem_ty,
                        argument.span,
                        "rest argument",
                    );
                    force_type(&mut typed, elem_ty);
                    default_inference(&mut typed);
                    box_coerce(
                        &mut typed,
                        env,
                        &mut self.stored_fn_params,
                        self.in_impl_method,
                        &mut self.diagnostics,
                    );
                    elements.push(typed);
                }
                let rest_span = args
                    .get(fixed_count)
                    .map(|first| first.span.join(args.last().unwrap().span))
                    .unwrap_or(expression.span);
                typed_args.push(TypedExpr {
                    kind: TypedExprKind::Vector {
                        element_type: elem_ty.clone(),
                        elements,
                    },
                    ty: Type::Vec(Box::new(elem_ty.clone())),
                    span: rest_span,
                });
            }
            return TypedExpr {
                kind: TypedExprKind::Call {
                    function: canonical.clone(),
                    name_span,
                    args: typed_args,
                    through_trait: None,
                },
                ty: signature.call_return_type(),
                span: expression.span,
            };
        }

        let mut prelim_subs = HashMap::new();
        if let Some(expected_type) = expected {
            let before = prelim_subs.clone();
            if !infer_type_arguments(
                &signature.call_return_type(),
                expected_type,
                &mut prelim_subs,
            ) {
                prelim_subs = before;
            }
        }
        let is_deferred_arg = |expr: &Expr| -> bool {
            let Some(items) = expr.as_list() else {
                return false;
            };
            let Some(head) = items.first().and_then(Expr::as_symbol) else {
                return false;
            };
            if is_type_name(head) {
                return true;
            }
            if head == "fn" {
                let params_idx = if items.get(1).is_some_and(|e| e.is_symbol("move")) {
                    2
                } else {
                    1
                };
                if let Some(params) = items.get(params_idx).and_then(Expr::as_list) {
                    return params.iter().any(|p| p.as_symbol().is_some());
                }
            }
            false
        };
        let mut typed_slots: Vec<Option<TypedExpr>> = vec![None; args.len()];
        let mut deferred_indices = Vec::new();
        for (index, argument) in args.iter().enumerate() {
            if is_deferred_arg(argument) {
                deferred_indices.push(index);
                continue;
            }
            let param_ty_opt = if index < fixed_count {
                signature.params.get(index).map(|p| &p.ty)
            } else {
                rest_elem_type.as_ref()
            };
            let hint = param_ty_opt.and_then(|param_ty| {
                let sub = substitute_type(param_ty, &prelim_subs);
                (!contains_type_param(&sub) && !matches!(sub, Type::Error)).then_some(sub)
            });
            let typed = self.check_expr(argument, env, hint.as_ref());
            if let Some(param_ty) = param_ty_opt {
                let before = prelim_subs.clone();
                if !infer_type_arguments(param_ty, &typed.ty, &mut prelim_subs) {
                    prelim_subs = before;
                }
            }
            typed_slots[index] = Some(typed);
        }
        for index in deferred_indices {
            let param_ty_opt = if index < fixed_count {
                signature.params.get(index).map(|p| &p.ty)
            } else {
                rest_elem_type.as_ref()
            };
            let hint = param_ty_opt.map(|param_ty| substitute_type(param_ty, &prelim_subs));
            let typed = self.check_expr(&args[index], env, hint.as_ref());
            if let Some(param_ty) = param_ty_opt {
                let before = prelim_subs.clone();
                if !infer_type_arguments(param_ty, &typed.ty, &mut prelim_subs) {
                    prelim_subs = before;
                }
            }
            typed_slots[index] = Some(typed);
        }
        let mut typed_args: Vec<TypedExpr> = typed_slots.into_iter().flatten().collect();

        let mut substitutions = HashMap::new();
        let mut inference_failed = false;
        let mut failed_argument_indices = HashSet::new();
        for (index, typed) in typed_args.iter().enumerate() {
            let before_inference = substitutions.clone();
            let param_ty_opt = if index < fixed_count {
                signature.params.get(index).map(|p| &p.ty)
            } else {
                rest_elem_type.as_ref()
            };
            if let Some(param_ty) = param_ty_opt
                && !infer_type_arguments(param_ty, &typed.ty, &mut substitutions)
            {
                substitutions = before_inference;
                inference_failed = true;
                failed_argument_indices.insert(index);
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3033",
                        format!(
                            "cannot use argument of type {} as generic parameter type {}",
                            typed.ty, param_ty
                        ),
                        Some(args[index].span),
                    )
                    .expected(param_ty.to_string())
                    .actual(typed.ty.to_string())
                    .help("all occurrences of a function type parameter must infer the same type"),
                );
            }
        }
        if let Some(expected_type) = expected {
            let before_inference = substitutions.clone();
            if !infer_type_arguments(
                &signature.call_return_type(),
                expected_type,
                &mut substitutions,
            ) {
                substitutions = before_inference;
            }
        }
        for substitution in substitutions.values_mut() {
            *substitution = default_type_inference(substitution);
        }

        for type_param in &signature.type_params {
            if substitutions.contains_key(&type_param.name) {
                continue;
            }
            if !inference_failed {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3032",
                        format!(
                            "cannot infer type parameter '{}' for function '{}'",
                            type_param.name, name
                        ),
                        Some(expression.span),
                    )
                    .help("type parameters that occur only in the return type require an expected typed context"),
                );
            }
            substitutions.insert(type_param.name.clone(), Type::Error);
        }

        // Validate declared trait bounds at the instantiation site. When a
        // caller passes its own type parameters into a bounded generic, the
        // caller must carry at least the callee's bounds — the same rule as
        // Rust's. Concrete instantiation defers to rustc, since generated
        // data types derive the supported traits.
        for type_param in &signature.type_params {
            if type_param.bounds.is_empty() {
                continue;
            }
            let Some(instantiated) = substitutions.get(&type_param.name) else {
                continue;
            };
            if matches!(instantiated, Type::Error) || !contains_type_param(instantiated) {
                continue;
            }
            for bound in &type_param.bounds {
                if bound.external {
                    continue;
                }
                if !self.capability_satisfied(instantiated, &bound.name) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3034",
                            format!(
                                "type parameter in {} does not satisfy the {} bound required by '{}'",
                                instantiated, bound.name, name
                            ),
                            Some(expression.span),
                        )
                        .help(format!(
                            "declare the bound on the enclosing function: (defn name ((T {})) ...)",
                            bound.name
                        )),
                    );
                }
            }
        }

        for (index, typed) in typed_args.iter_mut().enumerate() {
            if failed_argument_indices.contains(&index) {
                continue;
            }
            let param_ty_opt = if index < fixed_count {
                signature.params.get(index).map(|p| &p.ty)
            } else {
                rest_elem_type.as_ref()
            };
            if let Some(param_ty) = param_ty_opt {
                let expected_type =
                    self.normalize_assoc_type(&substitute_type(param_ty, &substitutions));
                unify_or_report(
                    &mut self.diagnostics,
                    &typed.ty,
                    &expected_type,
                    args[index].span,
                    if index < fixed_count {
                        "function argument"
                    } else {
                        "rest argument"
                    },
                );
                force_type(typed, &expected_type);
                default_inference(typed);
                if index >= fixed_count {
                    box_coerce(
                        typed,
                        env,
                        &mut self.stored_fn_params,
                        self.in_impl_method,
                        &mut self.diagnostics,
                    );
                } else if let TypedExprKind::Variable(var_name) = &typed.kind
                    && let Some(caller_param) =
                        env.lookup(var_name).and_then(|info| info.fn_generic_param)
                    && let Some(caller_key) = &self.current_fn_key
                {
                    self.fn_param_edges.push((
                        caller_key.clone(),
                        caller_param,
                        canonical.clone(),
                        index,
                    ));
                }
            }
        }
        let final_args = if let Some(elem_ty) = &rest_elem_type {
            let mut fixed_args: Vec<TypedExpr> = typed_args
                .drain(..fixed_count.min(typed_args.len()))
                .collect();
            let resolved_elem =
                self.normalize_assoc_type(&substitute_type(elem_ty, &substitutions));
            let rest_span = args
                .get(fixed_count)
                .map(|first| first.span.join(args.last().unwrap().span))
                .unwrap_or(expression.span);
            fixed_args.push(TypedExpr {
                kind: TypedExprKind::Vector {
                    element_type: resolved_elem.clone(),
                    elements: typed_args,
                },
                ty: Type::Vec(Box::new(resolved_elem)),
                span: rest_span,
            });
            fixed_args
        } else {
            typed_args
        };

        TypedExpr {
            kind: TypedExprKind::Call {
                function: canonical.clone(),
                name_span,
                args: final_args,
                through_trait: None,
            },
            ty: self.normalize_assoc_type(&substitute_type(
                &signature.call_return_type(),
                &substitutions,
            )),
            span: expression.span,
        }
    }

    pub(super) fn require_bool(&mut self, expression: &mut TypedExpr) {
        unify_or_report(
            &mut self.diagnostics,
            &expression.ty,
            &Type::Bool,
            expression.span,
            "condition",
        );
        force_type(expression, &Type::Bool);
    }

    pub(super) fn arity_error(
        &mut self,
        expression: &Expr,
        form: &str,
        expected: usize,
        actual: usize,
    ) -> TypedExpr {
        self.diagnostics.push(
            Diagnostic::error(
                "LST3003",
                format!(
                    "{} expects {} argument(s) but received {}",
                    form, expected, actual
                ),
                Some(expression.span),
            )
            .expected(expected.to_string())
            .actual(actual.to_string()),
        );
        TypedExpr::error(expression.span)
    }
}
