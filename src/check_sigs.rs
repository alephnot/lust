use super::*;

impl Checker {
    pub(super) fn parse_defgen(&mut self, expression: &Expr) -> Option<FunctionSig> {
        let items = expression.as_list()?;
        if items.len() < 5 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed defgen", Some(expression.span))
                    .expected("(defgen pub? name [(T ...)] ((param Type) ...) ElemType body ...)"),
            );
            return None;
        }
        // Synthesize a `defn` header so generics, lifetimes, trait bounds,
        // `pub`, and parameter validation are shared with ordinary functions.
        let mut defn_items = Vec::with_capacity(items.len());
        defn_items.push(Expr::symbol("defn", items[0].span));
        defn_items.extend_from_slice(&items[1..]);
        let mut defn_expr = Expr::new(ExprKind::List(defn_items), expression.span);
        defn_expr.provenance = expression.provenance.clone();
        let (mut sig, wrappers) = self.parse_defn_with_defaults(&defn_expr)?;
        if !wrappers.is_empty() || sig.rest_elem_type.is_some() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "defgen does not support default or rest parameters",
                    Some(expression.span),
                )
                .help("declare one generator per arity"),
            );
        }
        let elem_ty = sig.return_type.clone();
        sig.gen_elem_type = Some(elem_ty.clone());
        sig.return_type = Type::Iter(Box::new(elem_ty));
        Some(sig)
    }

    pub(super) fn parse_deftest(&mut self, expression: &Expr) -> Option<FunctionSig> {
        let items = expression.as_list()?;
        if items.len() < 3 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed deftest", Some(expression.span))
                    .expected("(deftest name body ...)"),
            );
            return None;
        }
        let Some(name) = items[1].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "test name must be a symbol", Some(items[1].span))
                    .expected("a lowercase snake_case or kebab-case identifier"),
            );
            return None;
        };
        if !is_value_ident(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid test identifier '{}'", name),
                Some(items[1].span),
            ));
        }
        Some(FunctionSig {
            name,
            name_span: items[1].span,
            module: self.current_module.clone(),
            public: false,
            lifetimes: Vec::new(),
            type_params: Vec::new(),
            params: Vec::new(),
            rest_elem_type: None,
            return_type: Type::Unit,
            body: items[2..].to_vec(),
            extern_spec: None,
            export_kind: None,
            async_fn: false,
            overload_group: None,
            overload_wrapper: false,
            is_test: true,
            gen_elem_type: None,
            declared_effects: None,
            defn_span: expression.span,
            span: expression.span,
        })
    }

    pub(super) fn parse_function_signature(&mut self, expression: &Expr) -> Option<FunctionSig> {
        self.parse_defn_with_defaults(expression)
            .map(|(sig, _)| sig)
    }

    pub(super) fn parse_defn_with_defaults(
        &mut self,
        expression: &Expr,
    ) -> Option<(FunctionSig, Vec<FunctionSig>)> {
        let items = expression.as_list()?;
        let public = items.get(1).and_then(Expr::as_symbol) == Some("pub");
        let base = if public { 1 } else { 0 };
        // The type-parameter list follows the name. Entries are bare
        // UpperCamelCase symbols or bounded (T Trait...) forms; either way
        // the head is capitalized, which function parameters (lowercase
        // value identifiers) never are.
        let type_param_entry = |entry: &Expr| {
            entry
                .as_symbol()
                .is_some_and(|s| is_type_name(s) || crate::types::is_lifetime_token(s))
                || entry.as_list().is_some_and(|entry_items| {
                    !entry_items.is_empty() && entry_items[0].as_symbol().is_some_and(is_type_name)
                })
        };
        let has_type_params =
            items
                .get(2 + base)
                .and_then(Expr::as_list)
                .is_some_and(|parameters| {
                    !parameters.is_empty() && parameters.iter().all(type_param_entry)
                });
        let param_index = if has_type_params { 3 + base } else { 2 + base };
        let return_index = param_index + 1;
        let body_index = return_index + 1;
        if items.len() <= body_index {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed defn", Some(expression.span))
                    .expected("(defn name ((param Type) ...) ReturnType body ...) or (defn name (T ...) ((param Type) ...) ReturnType body ...)")
                    .help("even a parameterless function requires the empty parameter list: (defn main () unit ...)"),
            );
            return None;
        }
        let Some(name) = items[1 + base].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "function name must be a symbol",
                    items.get(1 + base).map(|item| item.span),
                )
                .expected("a lowercase snake-case or kebab-case identifier"),
            );
            return None;
        };
        if !is_value_ident(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid function identifier '{}'", name),
                Some(items[1 + base].span),
            ));
        }

        let (lifetimes, type_params) = if has_type_params {
            self.parse_function_type_params(&items[2 + base])
        } else {
            (Vec::new(), Vec::new())
        };
        let type_param_names = type_params
            .iter()
            .map(|param| param.name.clone())
            .collect::<Vec<_>>();

        let Some(param_items) = items[param_index].as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "function parameters must form a list",
                    Some(items[param_index].span),
                )
                .expected("((param Type) ...)"),
            );
            return None;
        };
        let mut params = Vec::new();
        let mut defaults: Vec<(usize, Expr)> = Vec::new();
        let mut rest_elem_type: Option<Type> = None;
        let mut saw_optional = false;
        let mut saw_rest = false;
        let mut seen = HashSet::new();
        for param_expr in param_items {
            let Some(parts) = param_expr.as_list() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "parameter must be a (name Type), (name Type default), or (& name (vec T)) list",
                    Some(param_expr.span),
                ));
                continue;
            };
            let is_rest = parts.first().is_some_and(|p| p.is_symbol("&"));
            if is_rest {
                if saw_rest {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2003",
                        "function may declare at most one rest parameter",
                        Some(param_expr.span),
                    ));
                    continue;
                }
                if parts.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2003",
                            "rest parameter must be (& name (vec T))",
                            Some(param_expr.span),
                        )
                        .expected("(& name (vec T))"),
                    );
                    continue;
                }
                let Some(param_name) = parts[1].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2003",
                        "rest parameter name must be a symbol",
                        Some(parts[1].span),
                    ));
                    continue;
                };
                if !is_value_ident(&param_name) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2008",
                        format!("invalid parameter identifier '{}'", param_name),
                        Some(parts[1].span),
                    ));
                }
                if !seen.insert(param_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2010",
                        format!("duplicate parameter '{}'", param_name),
                        Some(parts[1].span),
                    ));
                }
                let ref_start = self.type_references.len();
                match parse_type_with_refs(&parts[2], &mut self.type_references) {
                    Ok(ty) => {
                        self.canonicalize_refs(ref_start, &type_param_names);
                        let qualified = qualify_type_params(&ty, &type_param_names);
                        let root = self.root_module.clone();
                        let module = self.current_module.clone();
                        let canonical_ty = canonicalize_type(&qualified, &root, &module);
                        match &canonical_ty {
                            Type::Vec(elem) => rest_elem_type = Some(*elem.clone()),
                            _ => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "LST3004",
                                        format!(
                                            "rest parameter '{}' must have type (vec T), found {}",
                                            param_name, canonical_ty
                                        ),
                                        Some(parts[2].span),
                                    )
                                    .expected("(vec T)")
                                    .actual(canonical_ty.to_string()),
                                );
                            }
                        }
                        saw_rest = true;
                        params.push(CheckedParam {
                            name: param_name,
                            var_id: 0,
                            ty: canonical_ty,
                            span: param_expr.span,
                            name_span: parts[1].span,
                            type_span: parts[2].span,
                            static_fn: false,
                        });
                    }
                    Err(diagnostic) => self.diagnostics.push(diagnostic),
                }
                continue;
            }
            if saw_rest {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "rest parameter must be the last parameter",
                    Some(param_expr.span),
                ));
                continue;
            }
            if parts.len() != 2 && parts.len() != 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "parameter must be (name Type), (name Type default), or (& name (vec T))",
                        Some(param_expr.span),
                    )
                    .expected("(name Type), (name Type default), or (& name (vec T))"),
                );
                continue;
            }
            if parts.len() == 2 && saw_optional {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "required parameter cannot follow an optional parameter",
                    Some(param_expr.span),
                ));
            }
            let Some(param_name) = parts[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "parameter name must be a symbol",
                    Some(parts[0].span),
                ));
                continue;
            };
            if !is_value_ident(&param_name) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2008",
                    format!("invalid parameter identifier '{}'", param_name),
                    Some(parts[0].span),
                ));
            }
            if !seen.insert(param_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2010",
                    format!("duplicate parameter '{}'", param_name),
                    Some(parts[0].span),
                ));
            }
            let ref_start = self.type_references.len();
            match parse_type_with_refs(&parts[1], &mut self.type_references) {
                Ok(ty) => {
                    let param_index_in_fn = params.len();
                    if parts.len() == 3 {
                        saw_optional = true;
                        defaults.push((param_index_in_fn, parts[2].clone()));
                    }
                    params.push(CheckedParam {
                        name: param_name,
                        var_id: 0,
                        ty: {
                            self.canonicalize_refs(ref_start, &type_param_names);
                            let qualified = qualify_type_params(&ty, &type_param_names);
                            let root = self.root_module.clone();
                            let module = self.current_module.clone();
                            canonicalize_type(&qualified, &root, &module)
                        },
                        span: param_expr.span,
                        name_span: parts[0].span,
                        type_span: parts[1].span,
                        static_fn: false,
                    });
                }
                Err(diagnostic) => self.diagnostics.push(diagnostic),
            }
        }

        let ref_start = self.type_references.len();
        let return_type =
            match parse_type_with_refs(&items[return_index], &mut self.type_references) {
                Ok(ty) => {
                    self.canonicalize_refs(ref_start, &type_param_names);
                    let qualified = qualify_type_params(&ty, &type_param_names);
                    let root = self.root_module.clone();
                    let module = self.current_module.clone();
                    canonicalize_type(&qualified, &root, &module)
                }
                Err(diagnostic) => {
                    self.diagnostics.push(diagnostic);
                    Type::Error
                }
            };
        let mut signature_type_params = Vec::new();
        for param in &params {
            collect_type_param_names(&param.ty, &mut signature_type_params);
        }
        collect_type_param_names(&return_type, &mut signature_type_params);
        for parameter in &type_params {
            if !signature_type_params
                .iter()
                .any(|name| name == &parameter.name)
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2026",
                        format!(
                            "type parameter '{}' does not occur in the signature of function '{}'",
                            parameter.name, name
                        ),
                        Some(parameter.span),
                    )
                    .help("remove it or use it in a parameter/return type; unused function type parameters cannot be inferred at call sites"),
                );
            }
        }
        let fixed_count = params.len() - usize::from(rest_elem_type.is_some());
        let mut wrappers = Vec::new();
        if !defaults.is_empty() {
            let required_count = fixed_count.saturating_sub(defaults.len());
            for arity in required_count..fixed_count {
                let default_expr = defaults
                    .iter()
                    .find(|(idx, _)| *idx == arity)
                    .map(|(_, expr)| expr.clone());
                let Some(default_expr) = default_expr else {
                    continue;
                };
                let wrapper_params: Vec<CheckedParam> = params[..arity].to_vec();
                let next_name = if arity + 1 == fixed_count {
                    name.clone()
                } else {
                    format!("{}_arity_{}", name, arity + 1)
                };
                let mut call_items = Vec::with_capacity(arity + 2);
                call_items.push(Expr::symbol(next_name, items[1 + base].span));
                for param in &wrapper_params {
                    call_items.push(Expr::symbol(param.name.clone(), param.name_span));
                }
                call_items.push(default_expr.clone());
                let call_expr = Expr::new(ExprKind::List(call_items), default_expr.span);
                wrappers.push(FunctionSig {
                    name: format!("{}_arity_{}", name, arity),
                    name_span: items[1 + base].span,
                    module: self.current_module.clone(),
                    public,
                    lifetimes: lifetimes.clone(),
                    type_params: type_params.clone(),
                    params: wrapper_params,
                    rest_elem_type: None,
                    return_type: return_type.clone(),
                    body: vec![call_expr],
                    extern_spec: None,
                    export_kind: None,
                    async_fn: false,
                    overload_group: Some((name.clone(), arity)),
                    overload_wrapper: true,
                    is_test: false,
                    gen_elem_type: None,
                    declared_effects: None,
                    defn_span: expression.span,
                    span: default_expr.span,
                });
            }
        }
        let mut declared_effects: Option<u8> = None;
        let mut body_start = body_index;
        if let Some(clause) = items.get(body_index).and_then(Expr::as_list)
            && clause.first().and_then(Expr::as_symbol) == Some("effects")
        {
            let mut bits = crate::effects::EFFECT_PURE;
            for eff in &clause[1..] {
                if let Some(eff_name) = eff.as_symbol()
                    && let Some(flag) = crate::effects::parse_effect_name(eff_name)
                {
                    bits |= flag;
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3044",
                            "unknown effect in (effects ...) clause",
                            Some(eff.span),
                        )
                        .expected("pure, io, fs, net, thread, or gpu"),
                    );
                }
            }
            declared_effects = Some(bits);
            body_start = body_index + 1;
            if items.len() <= body_start {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "defn with (effects ...) requires a body expression",
                    Some(expression.span),
                ));
                return None;
            }
        }
        Some((
            FunctionSig {
                name,
                name_span: items[1 + base].span,
                module: self.current_module.clone(),
                public,
                lifetimes,
                type_params,
                params,
                rest_elem_type,
                return_type,
                body: items[body_start..].to_vec(),
                extern_spec: None,
                export_kind: None,
                async_fn: false,
                overload_group: None,
                overload_wrapper: false,
                is_test: false,
                gen_elem_type: None,
                declared_effects,
                defn_span: expression.span,
                span: expression.span,
            },
            wrappers,
        ))
    }

    pub(super) fn is_multi_arity_clause(expr: &Expr) -> bool {
        expr.as_list().is_some_and(|clause| {
            clause.len() >= 3
                && clause[0].as_list().is_some_and(|params| {
                    params.is_empty()
                        || params
                            .iter()
                            .all(|p| p.as_list().is_some_and(|pp| pp.len() == 2))
                })
        })
    }

    pub(super) fn try_parse_multi_arity_defn(
        &mut self,
        expression: &Expr,
    ) -> Option<Vec<FunctionSig>> {
        let items = expression.as_list()?;
        let public = items.get(1).and_then(Expr::as_symbol) == Some("pub");
        let base = usize::from(public);
        let has_type_params = items.len() >= 4 + base
            && items
                .get(2 + base)
                .and_then(Expr::as_list)
                .is_some_and(|parameters| {
                    !parameters.is_empty() && parameters.iter().all(is_type_param_entry)
                })
            && Self::is_multi_arity_clause(&items[3 + base]);
        let clause_start = if has_type_params { 3 + base } else { 2 + base };
        if items.len() <= clause_start || !Self::is_multi_arity_clause(&items[clause_start]) {
            return None;
        }
        let Some(base_name) = items[1 + base].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "function name must be a symbol",
                    Some(items[1 + base].span),
                )
                .expected("a lowercase snake-case or kebab-case identifier"),
            );
            return Some(Vec::new());
        };
        if !is_value_ident(&base_name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid function identifier '{}'", base_name),
                Some(items[1 + base].span),
            ));
        }
        let (lifetimes, type_params) = if has_type_params {
            self.parse_function_type_params(&items[2 + base])
        } else {
            (Vec::new(), Vec::new())
        };
        let type_param_names: Vec<String> = type_params.iter().map(|p| p.name.clone()).collect();
        let name_span = items[1 + base].span;
        let mut clauses = Vec::new();
        for clause_expr in &items[clause_start..] {
            let Some(clause_items) = clause_expr.as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "multi-arity defn clause must be (((param Type) ...) ReturnType body ...)",
                        Some(clause_expr.span),
                    )
                    .expected("(((param Type) ...) ReturnType body ...)"),
                );
                continue;
            };
            if clause_items.len() < 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "multi-arity defn clause requires parameters, return type, and body",
                        Some(clause_expr.span),
                    )
                    .expected("(((param Type) ...) ReturnType body ...)"),
                );
                continue;
            }
            let Some(param_items) = clause_items[0].as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "clause parameters must form a list",
                        Some(clause_items[0].span),
                    )
                    .expected("((param Type) ...)"),
                );
                continue;
            };
            let mut params = Vec::new();
            let mut seen = HashSet::new();
            for param_expr in param_items {
                let Some(parts) = param_expr.as_list() else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2003",
                        "parameter must be a (name Type) list",
                        Some(param_expr.span),
                    ));
                    continue;
                };
                if parts.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2003",
                            "parameter must contain exactly a name and a type",
                            Some(param_expr.span),
                        )
                        .expected("(name Type)"),
                    );
                    continue;
                }
                let Some(param_name) = parts[0].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2003",
                        "parameter name must be a symbol",
                        Some(parts[0].span),
                    ));
                    continue;
                };
                if !is_value_ident(&param_name) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2008",
                        format!("invalid parameter identifier '{}'", param_name),
                        Some(parts[0].span),
                    ));
                }
                if !seen.insert(param_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2010",
                        format!("duplicate parameter '{}'", param_name),
                        Some(parts[0].span),
                    ));
                }
                let ref_start = self.type_references.len();
                match parse_type_with_refs(&parts[1], &mut self.type_references) {
                    Ok(ty) => {
                        self.canonicalize_refs(ref_start, &type_param_names);
                        let root = self.root_module.clone();
                        let module = self.current_module.clone();
                        let ty = qualify_type_params(&ty, &type_param_names);
                        params.push(CheckedParam {
                            name: param_name,
                            var_id: 0,
                            ty: canonicalize_type(&ty, &root, &module),
                            span: param_expr.span,
                            name_span: parts[0].span,
                            type_span: parts[1].span,
                            static_fn: false,
                        });
                    }
                    Err(diagnostic) => self.diagnostics.push(diagnostic),
                }
            }
            let ref_start = self.type_references.len();
            let return_type =
                match parse_type_with_refs(&clause_items[1], &mut self.type_references) {
                    Ok(ty) => {
                        self.canonicalize_refs(ref_start, &type_param_names);
                        let root = self.root_module.clone();
                        let module = self.current_module.clone();
                        let ty = qualify_type_params(&ty, &type_param_names);
                        canonicalize_type(&ty, &root, &module)
                    }
                    Err(diagnostic) => {
                        self.diagnostics.push(diagnostic);
                        Type::Error
                    }
                };
            let arity = params.len();
            clauses.push(FunctionSig {
                name: format!("{}_arity_{}", base_name, arity),
                name_span,
                module: self.current_module.clone(),
                public,
                lifetimes: lifetimes.clone(),
                type_params: type_params.clone(),
                params,
                rest_elem_type: None,
                return_type,
                body: clause_items[2..].to_vec(),
                extern_spec: None,
                export_kind: None,
                async_fn: false,
                overload_group: Some((base_name.clone(), arity)),
                overload_wrapper: false,
                is_test: false,
                gen_elem_type: None,
                declared_effects: None,
                defn_span: expression.span,
                span: clause_expr.span,
            });
        }
        Some(clauses)
    }

    /// `(defextern [pub] name [(T ...)] target ((param Type) ...) ReturnType)`
    /// where `target` is `"rust::path"`, `(callback "rust::path")`,
    /// `(method "name")`, `(async "rust::path")`, `(js "name")`, or
    /// `(c "name")`. The declaration normalizes into a synthetic `defn`
    /// (same spans, `pass` body, no rest/default) so parameter, type
    /// parameter, and lifetime handling stays identical to `defn`.
    pub(super) fn parse_extern_signature(&mut self, expression: &Expr) -> Option<FunctionSig> {
        let items = expression.as_list()?;
        let public = items.get(1).and_then(Expr::as_symbol) == Some("pub");
        let name_index = 1 + usize::from(public);
        if items.len() < name_index + 4 {
            self.diagnostics.push(
                Diagnostic::error("LST2050", "malformed defextern", Some(expression.span))
                    .expected(
                        "(defextern pub? name \"rust::path\" ((param Type) ...) ReturnType) or (defextern pub? name (callback|method|async|js|c \"name\") ((param Type) ...) ReturnType)",
                    ),
            );
            return None;
        }
        let Some(name) = items
            .get(name_index)
            .and_then(Expr::as_symbol)
            .map(str::to_owned)
        else {
            self.diagnostics.push(Diagnostic::error(
                "LST2003",
                "defextern name must be a symbol",
                items.get(name_index).map(|item| item.span),
            ));
            return None;
        };
        if !is_value_ident(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid function identifier '{}'", name),
                Some(items[name_index].span),
            ));
        }
        let has_type_params = items
            .get(name_index + 1)
            .and_then(Expr::as_list)
            .is_some_and(|entries| !entries.is_empty() && entries.iter().all(is_type_param_entry));
        let target_index = name_index + 1 + usize::from(has_type_params);
        let params_index = target_index + 1;
        let return_index = target_index + 2;
        if items.len() != return_index + 1 {
            self.diagnostics.push(
                Diagnostic::error("LST2050", "malformed defextern", Some(expression.span))
                    .expected(
                        "(defextern pub? name [(T ...)] target ((param Type) ...) ReturnType)",
                    ),
            );
            return None;
        }
        let spec_expr = &items[target_index];
        let (kind, target, callback) = match &spec_expr.kind {
            ExprKind::String(path) => {
                if !valid_rust_path(path) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2050",
                            format!("invalid Rust path '{}' in defextern", path),
                            Some(spec_expr.span),
                        )
                        .expected("a '::'-separated Rust item path such as \"my_crate::add\""),
                    );
                    return None;
                }
                (ExternKind::Rust, path.clone(), false)
            }
            ExprKind::List(spec_items) if spec_items.len() == 2 => {
                let Some(tag) = spec_items[0].as_symbol() else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2050",
                            "defextern target specifier must start with callback, method, async, js, or c",
                            Some(spec_items[0].span),
                        )
                        .expected("(callback \"path\"), (method \"name\"), (async \"path\"), (js \"name\"), or (c \"name\")"),
                    );
                    return None;
                };
                let ExprKind::String(spec_name) = &spec_items[1].kind else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2050",
                        "defextern target specifier name must be a string literal",
                        Some(spec_items[1].span),
                    ));
                    return None;
                };
                match tag {
                    "callback" | "async" => {
                        if !valid_rust_path(spec_name) {
                            self.diagnostics.push(Diagnostic::error(
                                "LST2050",
                                format!("invalid Rust path '{}' in defextern", spec_name),
                                Some(spec_items[1].span),
                            ));
                            return None;
                        }
                        (
                            if tag == "callback" {
                                ExternKind::Rust
                            } else {
                                ExternKind::Async
                            },
                            spec_name.clone(),
                            tag == "callback",
                        )
                    }
                    "method" => {
                        if !is_rust_ident(spec_name) {
                            self.diagnostics.push(Diagnostic::error(
                                "LST2050",
                                format!("invalid method name '{}' in defextern", spec_name),
                                Some(spec_items[1].span),
                            ));
                            return None;
                        }
                        (ExternKind::Method, spec_name.clone(), false)
                    }
                    "js" => {
                        if !valid_js_name(spec_name) {
                            self.diagnostics.push(Diagnostic::error(
                                "LST2050",
                                format!("invalid JS name '{}' in defextern", spec_name),
                                Some(spec_items[1].span),
                            ));
                            return None;
                        }
                        (ExternKind::Js, spec_name.clone(), false)
                    }
                    "c" => {
                        if !valid_c_name(spec_name) {
                            self.diagnostics.push(Diagnostic::error(
                                "LST2050",
                                format!("invalid C name '{}' in defextern", spec_name),
                                Some(spec_items[1].span),
                            ));
                            return None;
                        }
                        (ExternKind::C, spec_name.clone(), false)
                    }
                    _ => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2050",
                                format!("unknown defextern target specifier '{}'", tag),
                                Some(spec_items[0].span),
                            )
                            .expected("callback, method, async, js, or c"),
                        );
                        return None;
                    }
                }
            }
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2050",
                        "defextern target must be a string Rust path or a (callback|method|async|js|c \"name\") specifier",
                        Some(spec_expr.span),
                    )
                    .expected("\"rust::path\" or (js \"name\") etc."),
                );
                return None;
            }
        };

        // Normalize into a synthetic defn so signature parsing is shared.
        let mut defn_items = Vec::with_capacity(items.len());
        defn_items.push(Expr::symbol("defn", items[0].span));
        if public {
            defn_items.push(Expr::symbol("pub", items[1].span));
        }
        defn_items.push(items[name_index].clone());
        if has_type_params {
            defn_items.push(items[name_index + 1].clone());
        }
        defn_items.push(items[params_index].clone());
        defn_items.push(items[return_index].clone());
        defn_items.push(Expr::symbol("pass", items[return_index].span));
        let mut defn_expr = Expr::new(ExprKind::List(defn_items), expression.span);
        defn_expr.provenance = expression.provenance.clone();
        let (mut signature, wrappers) = self.parse_defn_with_defaults(&defn_expr)?;
        if !wrappers.is_empty() || signature.rest_elem_type.is_some() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2050",
                    "defextern does not support default or rest parameters",
                    Some(expression.span),
                )
                .help("declare one defextern per arity instead"),
            );
        }
        if matches!(kind, ExternKind::Js | ExternKind::C) {
            if !signature.type_params.is_empty() || !signature.lifetimes.is_empty() {
                self.diagnostics.push(Diagnostic::error(
                    "LST2050",
                    "js/c externs must be concrete: no type or lifetime parameters",
                    Some(expression.span),
                ));
            }
            for param in &signature.params {
                // js imports share the defexport js ABI surface (wasm-bindgen
                // marshals bool/char/str/string/scalar vecs both directions);
                // c imports stay scalar plus bool (C `_Bool`).
                let ok = if kind == ExternKind::Js {
                    js_export_type_ok(&param.ty, true)
                        || matches!(param.ty.strip_lifetimes(), Type::Struct(_))
                } else {
                    ffi_scalar_type(&param.ty) || matches!(param.ty.strip_lifetimes(), Type::Bool)
                };
                if !ok {
                    let requirement = if kind == ExternKind::Js {
                        "must be a numeric scalar, bool, char, unit, str, string, scalar (vec T), scalar (ref|mutref (vec T)), or flat (repr C) struct"
                    } else {
                        "must be i32, u32, f32, f64, bool, or unit"
                    };
                    self.diagnostics.push(Diagnostic::error(
                        "LST2050",
                        format!(
                            "js/c extern parameter '{}' {}, found {}",
                            param.name, requirement, param.ty
                        ),
                        Some(param.type_span),
                    ));
                }
            }
            let ret_ok = if kind == ExternKind::Js {
                js_export_type_ok(&signature.return_type, false)
                    || matches!(signature.return_type.strip_lifetimes(), Type::Struct(_))
            } else {
                ffi_scalar_type(&signature.return_type)
                    || matches!(signature.return_type.strip_lifetimes(), Type::Bool)
            };
            if !ret_ok {
                let requirement = if kind == ExternKind::Js {
                    "must be a numeric scalar, bool, char, unit, string, scalar (vec T), or flat (repr C) struct"
                } else {
                    "must be i32, u32, f32, f64, bool, or unit"
                };
                let mut diag = Diagnostic::error(
                    "LST2050",
                    format!(
                        "js/c extern return type {}, found {}",
                        requirement, signature.return_type
                    ),
                    Some(items[return_index].span),
                );
                if kind == ExternKind::Js
                    && matches!(signature.return_type.strip_lifetimes(), Type::Str)
                {
                    diag = diag
                        .help("borrowed str cannot cross the js ABI; return owned string instead");
                }
                self.diagnostics.push(diag);
            }
            if kind == ExternKind::Js && self.browser_abi != BrowserAbi::Bindgen {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2050",
                        "js externs require the wasm-bindgen browser target",
                        Some(spec_expr.span),
                    )
                    .help("build with --web and a manifest that depends on wasm-bindgen"),
                );
            }
        }
        if kind == ExternKind::Method && signature.params.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "LST2050",
                "method extern requires a receiver parameter",
                Some(expression.span),
            ));
        }
        signature.extern_spec = Some(ExternSpec { kind, target });
        signature.async_fn = matches!(
            signature.extern_spec.as_ref().map(|s| &s.kind),
            Some(ExternKind::Async)
        );
        if callback {
            for param in &mut signature.params {
                if matches!(param.ty.strip_lifetimes(), Type::Fn { .. }) {
                    param.static_fn = true;
                }
            }
        }
        Some(signature)
    }

    /// `(defasync [pub] name [(T ...)] ((param Type) ...) ReturnType body ...)`.
    /// Normalizes into a `defn` signature; the body checks against
    /// `ReturnType` while callers observe `(future ReturnType)`.
    pub(super) fn parse_defasync(&mut self, expression: &Expr) -> Option<FunctionSig> {
        let items = expression.as_list()?;
        if items.len() < 5 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed defasync", Some(expression.span))
                    .expected("(defasync pub? name ((param Type) ...) ReturnType body ...)"),
            );
            return None;
        }
        let mut defn_items = Vec::with_capacity(items.len());
        defn_items.push(Expr::symbol("defn", items[0].span));
        defn_items.extend_from_slice(&items[1..]);
        let mut defn_expr = Expr::new(ExprKind::List(defn_items), expression.span);
        defn_expr.provenance = expression.provenance.clone();
        let (mut signature, wrappers) = self.parse_defn_with_defaults(&defn_expr)?;
        if !wrappers.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "defasync does not support default parameters",
                    Some(expression.span),
                )
                .help("declare one defasync per arity instead"),
            );
        }
        signature.async_fn = true;
        Some(signature)
    }

    /// `(defexport js|c name [(T ...)] ((param Type) ...) ReturnType body ...)`.
    /// Publishes the function through a foreign ABI in addition to normal
    /// Lust visibility; restricted to the concrete scalar set.
    pub(super) fn parse_defexport(&mut self, expression: &Expr) -> Option<FunctionSig> {
        let items = expression.as_list()?;
        let kind = match items.get(1).and_then(Expr::as_symbol) {
            Some("js") => ExportKind::Js,
            Some("c") => ExportKind::C,
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2050",
                        "defexport requires a js or c ABI",
                        items.get(1).map(|item| item.span).or(Some(expression.span)),
                    )
                    .expected("(defexport js name ...) or (defexport c name ...)"),
                );
                return None;
            }
        };
        let name_index = 2;
        if items.len() < name_index + 4 {
            self.diagnostics.push(
                Diagnostic::error("LST2050", "malformed defexport", Some(expression.span))
                    .expected("(defexport js|c name ((param Type) ...) ReturnType body ...)"),
            );
            return None;
        }
        let has_type_params = items
            .get(name_index + 1)
            .and_then(Expr::as_list)
            .is_some_and(|entries| !entries.is_empty() && entries.iter().all(is_type_param_entry));
        let params_index = name_index + 1 + usize::from(has_type_params);
        // Synthesize `(defn name [(T ...)] params ret body ...)`; the js/c
        // tag is consumed here so signature parsing stays shared.
        let mut defn_items = Vec::with_capacity(items.len());
        defn_items.push(Expr::symbol("defn", items[0].span));
        defn_items.push(items[name_index].clone());
        if has_type_params {
            defn_items.push(items[name_index + 1].clone());
        }
        defn_items.extend_from_slice(&items[params_index..]);
        let mut defn_expr = Expr::new(ExprKind::List(defn_items), expression.span);
        defn_expr.provenance = expression.provenance.clone();
        let (mut signature, wrappers) = self.parse_defn_with_defaults(&defn_expr)?;
        if !wrappers.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2050",
                    "defexport does not support default parameters",
                    Some(expression.span),
                )
                .help("declare one defexport per arity instead"),
            );
        }
        if !signature.type_params.is_empty() || !signature.lifetimes.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "LST2050",
                "defexport must be concrete: no type or lifetime parameters",
                Some(expression.span),
            ));
        }
        // Defer exact type validation to `validate_defexport_signatures` so
        // `deftype` aliases and `#[repr(C)]` structs declared later in the
        // module graph are already resolved.
        if kind == ExportKind::Js && self.browser_abi != BrowserAbi::Bindgen {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2050",
                    "js exports require the wasm-bindgen browser target",
                    Some(items[1].span),
                )
                .help("build with --web and a manifest that depends on wasm-bindgen"),
            );
        }
        signature.export_kind = Some(kind);
        signature.public = true;
        Some(signature)
    }

    pub(super) fn validate_defexport_signatures(&mut self) {
        struct ExportInfo {
            kind: ExportKind,
            params: Vec<(String, Type, Span)>,
            ret: Type,
            span: Span,
        }
        let exports: Vec<ExportInfo> = self
            .functions
            .values()
            .filter_map(|sig| {
                let kind = sig.export_kind.or_else(|| {
                    sig.extern_spec
                        .as_ref()
                        .filter(|s| s.kind == ExternKind::Js)
                        .map(|_| ExportKind::Js)
                })?;
                Some(ExportInfo {
                    kind,
                    params: sig
                        .params
                        .iter()
                        .map(|p| (p.name.clone(), p.ty.clone(), p.type_span))
                        .collect(),
                    ret: sig.return_type.clone(),
                    span: sig.span,
                })
            })
            .collect();
        for ExportInfo {
            kind,
            params,
            ret,
            span,
        } in exports
        {
            let is_c_repr_struct = |ty: &Type| match ty.strip_lifetimes() {
                Type::Struct(name) => self.structs.get(&name).is_some_and(|s| {
                    s.repr.is_some() && s.type_params.is_empty() && s.lifetimes.is_empty()
                }),
                _ => false,
            };
            let is_js_flat_struct = |ty: &Type| match ty.strip_lifetimes() {
                Type::Struct(name) => self.structs.get(&name).is_some_and(|s| {
                    s.repr.is_some()
                        && s.type_params.is_empty()
                        && s.lifetimes.is_empty()
                        && s.fields.iter().all(|f| {
                            is_numeric_export_scalar(&f.ty)
                                || matches!(f.ty.strip_lifetimes(), Type::Bool)
                        })
                }),
                _ => false,
            };
            match kind {
                ExportKind::Js => {
                    for (name, ty, pspan) in params {
                        if !js_export_type_ok(&ty, true) && !is_js_flat_struct(&ty) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "LST2050",
                                    format!(
                                        "js parameter '{}' must be a numeric scalar, bool, char, unit, str, string, scalar (vec T), scalar (ref|mutref (vec T)), or flat (repr C) struct, found {}",
                                        name, ty
                                    ),
                                    Some(pspan),
                                ),
                            );
                        }
                    }
                    if !js_export_type_ok(&ret, false) && !is_js_flat_struct(&ret) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2050",
                                format!(
                                    "js return type must be a numeric scalar, bool, char, unit, string, scalar (vec T), or flat (repr C) struct, found {}",
                                    ret
                                ),
                                Some(span),
                            )
                            .help("borrowed str cannot be returned from js boundaries; return owned string"),
                        );
                    }
                }
                ExportKind::C => {
                    for (name, ty, pspan) in params {
                        if !c_export_scalar_ok(&ty) && !is_c_repr_struct(&ty) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "LST2050",
                                    format!(
                                        "defexport c parameter '{}' must be a scalar, bool, unit, or concrete (repr C)/(repr transparent) struct, found {}",
                                        name, ty
                                    ),
                                    Some(pspan),
                                )
                                .help("extern \"C\" has no stable ABI for string/vec; use a (repr C) struct or defexport js"),
                            );
                        }
                    }
                    if !c_export_scalar_ok(&ret) && !is_c_repr_struct(&ret) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2050",
                                format!(
                                    "defexport c return type must be a scalar, bool, unit, or concrete (repr C)/(repr transparent) struct, found {}",
                                    ret
                                ),
                                Some(span),
                            )
                            .help("extern \"C\" has no stable ABI for string/vec; use a (repr C) struct or defexport js"),
                        );
                    }
                }
            }
        }
    }

    pub(super) fn parse_deftype(
        &mut self,
        expression: &Expr,
    ) -> Option<crate::typed::CheckedTypeAlias> {
        let items = expression.as_list()?;
        if items.len() < 3 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed deftype", Some(expression.span))
                    .expected("(deftype pub? Name target) or (deftype pub? (Name T ...) target)"),
            );
            return None;
        }
        let public = items[1].is_symbol("pub");
        let head_index = if public { 2 } else { 1 };
        if items.len() != head_index + 2 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed deftype", Some(expression.span))
                    .expected("(deftype pub? Name target) or (deftype pub? (Name T ...) target)"),
            );
            return None;
        }
        let (name, name_span, type_params) = if let Some(head_items) = items[head_index].as_list() {
            if head_items.len() < 2 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "parameterized deftype requires a name and at least one type parameter",
                        Some(items[head_index].span),
                    )
                    .expected("(deftype (Name T ...) target)"),
                );
                return None;
            }
            let Some(name) = head_items[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2007",
                    "deftype name must be a symbol",
                    Some(head_items[0].span),
                ));
                return None;
            };
            let mut params = Vec::new();
            let mut seen = HashSet::new();
            for p in &head_items[1..] {
                let Some(sym) = p.as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2019",
                        "deftype type parameter must be a symbol",
                        Some(p.span),
                    ));
                    continue;
                };
                if !is_type_name(&sym) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2019",
                        format!("invalid type parameter '{}'", sym),
                        Some(p.span),
                    ));
                    continue;
                }
                if !seen.insert(sym.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2020",
                        format!("duplicate type parameter '{}'", sym),
                        Some(p.span),
                    ));
                    continue;
                }
                params.push(sym);
            }
            (name, head_items[0].span, params)
        } else if let Some(name) = items[head_index].as_symbol().map(str::to_owned) {
            (name, items[head_index].span, Vec::new())
        } else {
            self.diagnostics.push(Diagnostic::error(
                "LST2007",
                "deftype name must be a symbol or (Name T ...)",
                Some(items[head_index].span),
            ));
            return None;
        };
        if !is_type_name(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2007",
                format!("type alias name '{}' must be UpperCamelCase", name),
                Some(name_span),
            ));
            return None;
        }
        let ref_start = self.type_references.len();
        let raw_target =
            match parse_type_with_refs(&items[head_index + 1], &mut self.type_references) {
                Ok(ty) => ty,
                Err(diag) => {
                    self.diagnostics.push(diag);
                    return None;
                }
            };
        self.canonicalize_refs(ref_start, &type_params);
        let target = canonicalize_type(
            &qualify_type_params(&raw_target, &type_params),
            &self.root_module,
            &self.current_module,
        );
        Some(crate::typed::CheckedTypeAlias {
            name,
            module: self.current_module.clone(),
            public,
            type_params,
            target,
            span: expression.span,
            name_span,
        })
    }

    pub(super) fn parse_defconst(
        &mut self,
        expression: &Expr,
    ) -> Option<(crate::typed::CheckedConst, Expr)> {
        let items = expression.as_list()?;
        if items.len() < 4 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed defconst", Some(expression.span))
                    .expected("(defconst pub? name Type expr)"),
            );
            return None;
        }
        let public = items[1].is_symbol("pub");
        let name_index = if public { 2 } else { 1 };
        if items.len() != name_index + 3 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed defconst", Some(expression.span))
                    .expected("(defconst pub? name Type expr)"),
            );
            return None;
        }
        let Some(name) = items[name_index].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                "defconst name must be a symbol",
                Some(items[name_index].span),
            ));
            return None;
        };
        if !is_value_ident(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid constant name '{}'", name),
                Some(items[name_index].span),
            ));
            return None;
        }
        let ref_start = self.type_references.len();
        let raw_ty = match parse_type_with_refs(&items[name_index + 1], &mut self.type_references) {
            Ok(ty) => ty,
            Err(diag) => {
                self.diagnostics.push(diag);
                return None;
            }
        };
        self.canonicalize_refs(ref_start, &[]);
        let ty = canonicalize_type(&raw_ty, &self.root_module, &self.current_module);
        let const_def = crate::typed::CheckedConst {
            name,
            module: self.current_module.clone(),
            public,
            ty,
            value: TypedExpr::error(items[name_index + 2].span),
            span: expression.span,
            name_span: items[name_index].span,
        };
        Some((const_def, items[name_index + 2].clone()))
    }

    pub(super) fn resolve_type_aliases(&mut self) {
        if self.type_aliases.is_empty() {
            return;
        }
        let keys: Vec<String> = {
            let mut k: Vec<String> = self.type_aliases.keys().cloned().collect();
            k.sort();
            k
        };
        for key in &keys {
            let (target, span) = {
                let alias = &self.type_aliases[key];
                (alias.target.clone(), alias.span)
            };
            let mut visiting = HashSet::new();
            visiting.insert(key.clone());
            let (expanded, _) = self.expand_alias_type_rec(&target, span, &mut visiting, false);
            if let Some(alias) = self.type_aliases.get_mut(key) {
                alias.target = expanded;
            }
        }
        let expand_quiet = |this: &mut Self, ty: &Type, span: Span| -> Type {
            let mut visiting = HashSet::new();
            this.expand_alias_type_rec(ty, span, &mut visiting, false).0
        };
        let struct_keys: Vec<String> = self.structs.keys().cloned().collect();
        for key in struct_keys {
            let fields: Vec<(usize, Type, Span)> = self.structs[&key]
                .fields
                .iter()
                .enumerate()
                .map(|(i, f)| (i, f.ty.clone(), f.name_span))
                .collect();
            let updates: Vec<(usize, Type)> = fields
                .into_iter()
                .map(|(i, ty, span)| (i, expand_quiet(self, &ty, span)))
                .collect();
            if let Some(s) = self.structs.get_mut(&key) {
                for (i, ty) in updates {
                    s.fields[i].ty = ty;
                }
            }
        }
        let enum_keys: Vec<String> = self.enums.keys().cloned().collect();
        for key in enum_keys {
            let fields: Vec<(usize, usize, Type, Span)> = self.enums[&key]
                .variants
                .iter()
                .enumerate()
                .flat_map(|(vi, v)| {
                    v.fields
                        .iter()
                        .enumerate()
                        .map(move |(fi, f)| (vi, fi, f.ty.clone(), f.span))
                })
                .collect();
            let updates: Vec<(usize, usize, Type)> = fields
                .into_iter()
                .map(|(vi, fi, ty, span)| (vi, fi, expand_quiet(self, &ty, span)))
                .collect();
            if let Some(e) = self.enums.get_mut(&key) {
                for (vi, fi, ty) in updates {
                    e.variants[vi].fields[fi].ty = ty;
                }
            }
        }
        let fn_keys: Vec<String> = self.functions.keys().cloned().collect();
        for key in fn_keys {
            let (params, ret, ret_span, gen_elem) = {
                let f = &self.functions[&key];
                (
                    f.params
                        .iter()
                        .map(|p| (p.ty.clone(), p.type_span))
                        .collect::<Vec<_>>(),
                    f.return_type.clone(),
                    f.span,
                    f.gen_elem_type.clone(),
                )
            };
            let new_params: Vec<Type> = params
                .into_iter()
                .map(|(ty, span)| expand_quiet(self, &ty, span))
                .collect();
            let new_ret = expand_quiet(self, &ret, ret_span);
            let new_gen = gen_elem.map(|ty| expand_quiet(self, &ty, ret_span));
            if let Some(f) = self.functions.get_mut(&key) {
                for (i, ty) in new_params.into_iter().enumerate() {
                    f.params[i].ty = ty;
                }
                f.return_type = new_ret;
                f.gen_elem_type = new_gen;
            }
        }
        let const_keys: Vec<String> = self.consts.keys().cloned().collect();
        for key in const_keys {
            let (ty, span) = {
                let c = &self.consts[&key];
                (c.ty.clone(), c.span)
            };
            let new_ty = expand_quiet(self, &ty, span);
            if let Some(c) = self.consts.get_mut(&key) {
                c.ty = new_ty;
            }
        }
    }

    pub(super) fn expand_type_aliases_in(&mut self, ty: &Type, span: Span) -> (Type, bool) {
        if self.type_aliases.is_empty() {
            return (ty.clone(), false);
        }
        let mut visiting = HashSet::new();
        self.expand_alias_type_rec(ty, span, &mut visiting, true)
    }

    pub(super) fn expand_alias_type_rec(
        &mut self,
        ty: &Type,
        span: Span,
        visiting: &mut HashSet<String>,
        check_visibility: bool,
    ) -> (Type, bool) {
        match ty {
            Type::Struct(name) => {
                if let Some(alias) = self.type_aliases.get(name).cloned() {
                    if check_visibility {
                        self.check_alias_visibility(&alias, name, span);
                    }
                    if !alias.type_params.is_empty() {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2022",
                            format!(
                                "generic type alias '{}' requires {} type argument(s)",
                                alias.name,
                                alias.type_params.len()
                            ),
                            Some(span),
                        ));
                        return (Type::Error, true);
                    }
                    if !visiting.insert(name.clone()) {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2018",
                            format!("cyclic type alias '{}'", alias.name),
                            Some(span),
                        ));
                        return (Type::Error, true);
                    }
                    let (expanded, _) =
                        self.expand_alias_type_rec(&alias.target, span, visiting, false);
                    visiting.remove(name);
                    return (expanded, true);
                }
                (ty.clone(), false)
            }
            Type::Generic { name, args } => {
                let mut changed = false;
                let expanded_args: Vec<Type> = args
                    .iter()
                    .map(|a| {
                        let (ea, c) =
                            self.expand_alias_type_rec(a, span, visiting, check_visibility);
                        changed |= c;
                        ea
                    })
                    .collect();
                if let Some(alias) = self.type_aliases.get(name).cloned() {
                    if check_visibility {
                        self.check_alias_visibility(&alias, name, span);
                    }
                    if expanded_args.len() != alias.type_params.len() {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2021",
                            format!(
                                "type alias '{}' expects {} type argument(s), found {}",
                                alias.name,
                                alias.type_params.len(),
                                expanded_args.len()
                            ),
                            Some(span),
                        ));
                        return (Type::Error, true);
                    }
                    if !visiting.insert(name.clone()) {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2018",
                            format!("cyclic type alias '{}'", alias.name),
                            Some(span),
                        ));
                        return (Type::Error, true);
                    }
                    let mut subs = HashMap::new();
                    for (param, arg) in alias.type_params.iter().zip(expanded_args.iter()) {
                        subs.insert(param.clone(), arg.clone());
                    }
                    let substituted = substitute_type(&alias.target, &subs);
                    let (expanded, _) =
                        self.expand_alias_type_rec(&substituted, span, visiting, false);
                    visiting.remove(name);
                    return (expanded, true);
                }
                (
                    Type::Generic {
                        name: name.clone(),
                        args: expanded_args,
                    },
                    changed,
                )
            }
            Type::Vec(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Vec(Box::new(i)), c)
            }
            Type::Array(inner, len) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Array(Box::new(i), *len), c)
            }
            Type::Tuple(elems) => {
                let mut changed = false;
                let ne = elems
                    .iter()
                    .map(|e| {
                        let (ee, c) =
                            self.expand_alias_type_rec(e, span, visiting, check_visibility);
                        changed |= c;
                        ee
                    })
                    .collect();
                (Type::Tuple(ne), changed)
            }
            Type::Rc(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Rc(Box::new(i)), c)
            }
            Type::RcMut(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::RcMut(Box::new(i)), c)
            }
            Type::Arc(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Arc(Box::new(i)), c)
            }
            Type::ArcMut(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::ArcMut(Box::new(i)), c)
            }
            Type::Thread(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Thread(Box::new(i)), c)
            }
            Type::HashSet(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::HashSet(Box::new(i)), c)
            }
            Type::PList(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::PList(Box::new(i)), c)
            }
            Type::PVec(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::PVec(Box::new(i)), c)
            }
            Type::PSet(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::PSet(Box::new(i)), c)
            }
            Type::Iter(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Iter(Box::new(i)), c)
            }
            Type::Future(inner) => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (Type::Future(Box::new(i)), c)
            }
            Type::HashMap(k, v) => {
                let (nk, c1) = self.expand_alias_type_rec(k, span, visiting, check_visibility);
                let (nv, c2) = self.expand_alias_type_rec(v, span, visiting, check_visibility);
                (Type::HashMap(Box::new(nk), Box::new(nv)), c1 || c2)
            }
            Type::PMap(k, v) => {
                let (nk, c1) = self.expand_alias_type_rec(k, span, visiting, check_visibility);
                let (nv, c2) = self.expand_alias_type_rec(v, span, visiting, check_visibility);
                (Type::PMap(Box::new(nk), Box::new(nv)), c1 || c2)
            }
            Type::Ref { mutable, inner } => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (
                    Type::Ref {
                        mutable: *mutable,
                        inner: Box::new(i),
                    },
                    c,
                )
            }
            Type::Lifetime { lifetime, inner } => {
                let (i, c) = self.expand_alias_type_rec(inner, span, visiting, check_visibility);
                (
                    Type::Lifetime {
                        lifetime: lifetime.clone(),
                        inner: Box::new(i),
                    },
                    c,
                )
            }
            Type::Fn { params, ret } => {
                let mut changed = false;
                let np: Vec<Type> = params
                    .iter()
                    .map(|p| {
                        let (ep, c) =
                            self.expand_alias_type_rec(p, span, visiting, check_visibility);
                        changed |= c;
                        ep
                    })
                    .collect();
                let (nr, c) = self.expand_alias_type_rec(ret, span, visiting, check_visibility);
                (
                    Type::Fn {
                        params: np,
                        ret: Box::new(nr),
                    },
                    changed || c,
                )
            }
            _ => (ty.clone(), false),
        }
    }

    pub(super) fn check_alias_visibility(
        &mut self,
        alias: &crate::typed::CheckedTypeAlias,
        key: &str,
        span: Span,
    ) {
        if alias.module == self.current_module || self.current_module.is_empty() {
            return;
        }
        if !self.current_imports.iter().any(|imp| imp == &alias.module) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST6007",
                    format!("module '{}' is not declared in this file", alias.module),
                    Some(span),
                )
                .help(format!(
                    "add (mod {}) at top level to reference '{}'",
                    alias.module, key
                )),
            );
        } else if !alias.public {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST6008",
                    format!(
                        "type alias '{}' is private to module '{}'",
                        key, alias.module
                    ),
                    Some(span),
                )
                .help("mark the alias pub: (deftype pub Name ...)"),
            );
        }
    }

    pub(super) fn try_resolve_const_value(&mut self, name: &str, span: Span) -> Option<TypedExpr> {
        let key = if let Some((module, simple)) = name.rsplit_once('/') {
            if !crate::types::is_module_name(module) || !is_value_ident(simple) {
                return None;
            }
            if module == self.current_module {
                canonical_key(&self.root_module, &self.current_module, simple)
            } else if self.current_imports.iter().any(|imp| imp == module) {
                canonical_key(&self.root_module, module, simple)
            } else {
                return None;
            }
        } else {
            canonical_key(&self.root_module, &self.current_module, name)
        };
        let const_def = self.consts.get(&key)?.clone();
        if const_def.module != self.current_module
            && !self.current_module.is_empty()
            && !const_def.public
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST6008",
                    format!(
                        "constant '{}' is private to module '{}'",
                        name, const_def.module
                    ),
                    Some(span),
                )
                .help("mark the constant pub: (defconst pub name Type expr)"),
            );
            return Some(TypedExpr::error(span));
        }
        Some(TypedExpr {
            kind: TypedExprKind::Const(key),
            ty: const_def.ty,
            span,
        })
    }

    /// `(defopaque [pub] Name "rust::path")` registers `Name` as an opaque
    /// alias for an externally-defined Rust type: no fields, generics,
    /// derives, or constructors — just a non-constructible `type` alias that
    /// still works in `impl` blocks and type positions.
    pub(super) fn parse_opaque(&mut self, expression: &Expr) -> Option<CheckedStruct> {
        let items = expression.as_list()?;
        let public = items.get(1).and_then(Expr::as_symbol) == Some("pub");
        let name_index = 1 + usize::from(public);
        if items.len() != name_index + 2 {
            self.diagnostics.push(
                Diagnostic::error("LST2003", "malformed defopaque", Some(expression.span))
                    .expected("(defopaque pub? Name \"rust::path\")"),
            );
            return None;
        }
        let Some(name) = items[name_index].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST2003",
                "defopaque name must be a symbol",
                Some(items[name_index].span),
            ));
            return None;
        };
        if !is_type_name(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST2008",
                format!("invalid type identifier '{}'", name),
                Some(items[name_index].span),
            ));
            return None;
        }
        let ExprKind::String(path) = &items[name_index + 1].kind else {
            self.diagnostics.push(Diagnostic::error(
                "LST2003",
                "defopaque target must be a string literal Rust path",
                Some(items[name_index + 1].span),
            ));
            return None;
        };
        if !valid_rust_path(path) {
            self.diagnostics.push(Diagnostic::error(
                "LST2050",
                format!("invalid Rust path '{}' in defopaque", path),
                Some(items[name_index + 1].span),
            ));
            return None;
        }
        Some(CheckedStruct {
            name,
            name_span: items[name_index].span,
            module: self.current_module.clone(),
            public,
            repr: None,
            extra_derives: Vec::new(),
            lifetimes: Vec::new(),
            type_params: Vec::new(),
            fields: Vec::new(),
            opaque_path: Some(path.clone()),
            span: expression.span,
        })
    }

    pub(super) fn validate_sized_type_cycles(&mut self) {
        let mut edges: HashMap<String, Vec<(String, Span)>> = HashMap::new();
        for struct_def in self.structs.values() {
            let owner_key = canonical_key(&self.root_module, &struct_def.module, &struct_def.name);
            for field in &struct_def.fields {
                if let Some((target, _)) = field.ty.named_parts() {
                    edges
                        .entry(owner_key.clone())
                        .or_default()
                        .push((target.to_owned(), field.span));
                }
            }
        }
        for enum_def in self.enums.values() {
            for variant in &enum_def.variants {
                for field in &variant.fields {
                    if let Some((target, _)) = field.ty.named_parts() {
                        edges
                            .entry(enum_def.name.clone())
                            .or_default()
                            .push((target.to_owned(), field.span));
                    }
                }
            }
        }

        let mut states = HashMap::new();
        let mut path = Vec::new();
        let mut nodes = edges.keys().cloned().collect::<Vec<_>>();
        nodes.sort();
        for node in nodes {
            if !states.contains_key(&node) {
                visit_type_node(&node, &edges, &mut states, &mut path, &mut self.diagnostics);
            }
        }
    }

    pub(super) fn validate_type_parameter_shadowing(&mut self) {
        let type_names: HashSet<String> = self
            .structs
            .keys()
            .chain(self.enums.keys())
            .cloned()
            .collect();
        let mut diagnostics = Vec::new();
        let validate_parameters =
            |owner: &str,
             owner_module: &str,
             parameters: &[CheckedTypeParam],
             diagnostics: &mut Vec<Diagnostic>| {
                for parameter in parameters {
                    let shadowed = canonical_key(&self.root_module, owner_module, &parameter.name);
                    if type_names.contains(&shadowed) {
                        diagnostics.push(
                        Diagnostic::error(
                            "LST2024",
                            format!(
                                "type parameter '{}' shadows a user-defined type",
                                parameter.name
                            ),
                            Some(parameter.span),
                        )
                        .actual(owner.to_owned())
                        .help("rename the type parameter; shadowing user-defined types is rejected to keep type applications unambiguous"),
                    );
                    }
                }
            };
        let mut owners = self
            .structs
            .values()
            .map(|definition| {
                (
                    definition.name.clone(),
                    definition.module.clone(),
                    definition.type_params.clone(),
                    definition.span.start,
                )
            })
            .chain(self.enums.values().map(|definition| {
                (
                    definition.name.clone(),
                    definition.module.clone(),
                    definition.type_params.clone(),
                    definition.span.start,
                )
            }))
            .chain(self.functions.values().map(|definition| {
                (
                    definition.name.clone(),
                    definition.module.clone(),
                    definition.type_params.clone(),
                    definition.span.start,
                )
            }))
            .collect::<Vec<_>>();
        owners.sort_by_key(|owner| owner.3);
        for (owner, owner_module, type_params, _) in owners {
            let mut batch = Vec::new();
            validate_parameters(&owner, &owner_module, &type_params, &mut batch);
            self.stamp_batch(&owner_module, &mut batch);
            diagnostics.extend(batch);
        }
        self.diagnostics.extend(diagnostics);
    }

    pub(super) fn validate_struct_references(&mut self) {
        let mut diagnostics = Vec::new();
        let mut struct_defs = self.structs.values().collect::<Vec<_>>();
        struct_defs.sort_by_key(|definition| definition.span.start);
        let mut enum_defs = self.enums.values().collect::<Vec<_>>();
        enum_defs.sort_by_key(|definition| definition.span.start);
        let mut function_defs = self.functions.values().collect::<Vec<_>>();
        function_defs.sort_by_key(|definition| definition.span.start);
        for struct_def in struct_defs {
            let local_type_params: HashSet<String> = struct_def
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .collect();
            let mut batch = Vec::new();
            for field in &struct_def.fields {
                validate_named_type_usage_in(
                    &field.ty,
                    field.span,
                    &self.structs,
                    &self.enums,
                    &local_type_params,
                    &mut batch,
                    &struct_def.module,
                    &self.module_imports(&struct_def.module),
                    &self.root_module.clone(),
                );
            }
            self.stamp_batch(&struct_def.module, &mut batch);
            diagnostics.extend(batch);
        }
        for enum_def in enum_defs {
            let local_type_params: HashSet<String> = enum_def
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .collect();
            let mut batch = Vec::new();
            for variant in &enum_def.variants {
                for field in &variant.fields {
                    validate_named_type_usage_in(
                        &field.ty,
                        field.span,
                        &self.structs,
                        &self.enums,
                        &local_type_params,
                        &mut batch,
                        &enum_def.module,
                        &self.module_imports(&enum_def.module),
                        &self.root_module.clone(),
                    );
                }
            }
            self.stamp_batch(&enum_def.module, &mut batch);
            diagnostics.extend(batch);
        }
        for function in function_defs {
            let local_type_params: HashSet<String> = function
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .collect();
            let mut batch = Vec::new();
            for param in &function.params {
                validate_named_type_usage_in(
                    &param.ty,
                    param.type_span,
                    &self.structs,
                    &self.enums,
                    &local_type_params,
                    &mut batch,
                    &function.module,
                    &self.module_imports(&function.module),
                    &self.root_module.clone(),
                );
            }
            validate_named_type_usage_in(
                &function.return_type,
                function.span,
                &self.structs,
                &self.enums,
                &local_type_params,
                &mut batch,
                &function.module,
                &self.module_imports(&function.module),
                &self.root_module.clone(),
            );
            self.stamp_batch(&function.module, &mut batch);
            diagnostics.extend(batch);
        }
        let mut trait_defs = self.traits.values().collect::<Vec<_>>();
        trait_defs.sort_by_key(|definition| definition.span.start);
        for trait_def in trait_defs {
            let mut local_type_params: HashSet<String> = ["Self".to_owned()].into_iter().collect();
            for tp in &trait_def.type_params {
                local_type_params.insert(tp.name.clone());
            }
            let mut batch = Vec::new();
            for method in &trait_def.methods {
                for param in &method.params {
                    validate_named_type_usage_in(
                        &param.ty,
                        param.type_span,
                        &self.structs,
                        &self.enums,
                        &local_type_params,
                        &mut batch,
                        &trait_def.module,
                        &self.module_imports(&trait_def.module),
                        &self.root_module.clone(),
                    );
                }
                validate_named_type_usage_in(
                    &method.return_type,
                    method.span,
                    &self.structs,
                    &self.enums,
                    &local_type_params,
                    &mut batch,
                    &trait_def.module,
                    &self.module_imports(&trait_def.module),
                    &self.root_module.clone(),
                );
            }
            self.stamp_batch(&trait_def.module, &mut batch);
            diagnostics.extend(batch);
        }
        for pending in &self.pending_impls {
            let local_type_params: HashSet<String> = HashSet::new();
            let mut batch = Vec::new();
            for assoc in &pending.assoc_types {
                validate_named_type_usage_in(
                    &assoc.ty,
                    assoc.type_span,
                    &self.structs,
                    &self.enums,
                    &local_type_params,
                    &mut batch,
                    &pending.module,
                    &self.module_imports(&pending.module),
                    &self.root_module.clone(),
                );
            }
            self.stamp_batch(&pending.module, &mut batch);
            diagnostics.extend(batch);
        }
        self.diagnostics.extend(diagnostics);
    }

    pub(super) fn propagate_static_fn_params(&self, root: &str, functions: &mut [CheckedFunction]) {
        if self.fn_param_edges.is_empty() {
            return;
        }
        let fn_indices: HashMap<String, usize> = functions
            .iter()
            .enumerate()
            .map(|(index, function)| (canonical_key(root, &function.module, &function.name), index))
            .collect();
        let mut changed = true;
        while changed {
            changed = false;
            for (caller_key, caller_param, callee_key, callee_param) in &self.fn_param_edges {
                let (Some(&caller_index), Some(&callee_index)) =
                    (fn_indices.get(caller_key), fn_indices.get(callee_key))
                else {
                    continue;
                };
                let callee_static = functions[callee_index]
                    .params
                    .get(*callee_param)
                    .is_some_and(|param| param.static_fn);
                if callee_static
                    && let Some(param) = functions[caller_index].params.get_mut(*caller_param)
                    && !param.static_fn
                {
                    param.static_fn = true;
                    changed = true;
                }
            }
        }
    }
}
