use super::*;

impl Checker {
    pub(super) fn resolve_signature_assoc_types(&mut self) {
        let trait_keys: Vec<String> = self.traits.keys().cloned().collect();
        for trait_key in trait_keys {
            let Some(trait_def) = self.traits.get(&trait_key).cloned() else {
                continue;
            };
            self.current_module = trait_def.module.clone();
            self.current_imports = self.module_imports(&trait_def.module);
            let saved_bounds = std::mem::replace(
                &mut self.current_type_bounds,
                HashMap::from([("Self".to_owned(), vec![trait_key.clone()])]),
            );
            let mut updated = trait_def;
            for method in &mut updated.methods {
                for param in &mut method.params {
                    param.ty = self.resolve_assoc_type(&param.ty, param.type_span);
                }
                method.return_type = self.resolve_assoc_type(&method.return_type, method.span);
            }
            self.current_type_bounds = saved_bounds;
            self.traits.insert(trait_key, updated);
        }

        let fn_keys: Vec<String> = self.functions.keys().cloned().collect();
        for fn_key in fn_keys {
            let Some(signature) = self.functions.get(&fn_key).cloned() else {
                continue;
            };
            self.current_module = signature.module.clone();
            self.current_imports = self.module_imports(&signature.module);
            let bounds_map: HashMap<String, Vec<String>> = signature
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
            let saved_bounds = std::mem::replace(&mut self.current_type_bounds, bounds_map);
            let mut updated = signature;
            for param in &mut updated.params {
                param.ty = self.resolve_assoc_type(&param.ty, param.type_span);
            }
            updated.return_type = self.resolve_assoc_type(&updated.return_type, updated.span);
            self.current_type_bounds = saved_bounds;
            self.functions.insert(fn_key, updated);
        }

        // Normalize associated type values inside impls using each entry's
        // own span so nested/missing projection diagnostics point accurately.
        let mut pending_spans: HashMap<(String, String, String), Span> = HashMap::new();
        for pending in &self.pending_impls {
            for assoc in &pending.assoc_types {
                pending_spans.insert(
                    (
                        pending.trait_key.clone(),
                        pending.type_key.clone(),
                        assoc.name.clone(),
                    ),
                    assoc.type_span,
                );
            }
        }
        let assoc_keys: Vec<(String, String, String)> =
            self.impl_assoc_types.keys().cloned().collect();
        for key in assoc_keys {
            if let Some(ty) = self.impl_assoc_types.get(&key).cloned() {
                let span = pending_spans.get(&key).copied().unwrap_or_default();
                let resolved = self.resolve_assoc_type(&ty, span);
                self.impl_assoc_types.insert(key, resolved);
            }
        }
        for pending in &mut self.pending_impls {
            for assoc in &mut pending.assoc_types {
                if let Some(resolved) = self.impl_assoc_types.get(&(
                    pending.trait_key.clone(),
                    pending.type_key.clone(),
                    assoc.name.clone(),
                )) {
                    assoc.ty = resolved.clone();
                }
            }
        }
    }

    pub(super) fn resolve_assoc_type(&mut self, ty: &Type, span: Span) -> Type {
        self.resolve_assoc_type_depth(ty, span, 0)
    }

    pub(super) fn resolve_assoc_type_depth(&mut self, ty: &Type, span: Span, depth: usize) -> Type {
        if depth > 16 {
            return ty.clone();
        }
        match ty {
            Type::Vec(inner) => Type::Vec(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::Rc(inner) => Type::Rc(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::RcMut(inner) => Type::RcMut(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::Arc(inner) => Type::Arc(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::ArcMut(inner) => Type::ArcMut(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::Thread(inner) => Type::Thread(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::HashMap(key, value) => Type::HashMap(
                Box::new(self.resolve_assoc_type_depth(key, span, depth + 1)),
                Box::new(self.resolve_assoc_type_depth(value, span, depth + 1)),
            ),
            Type::HashSet(inner) => Type::HashSet(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::PList(inner) => Type::PList(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::PVec(inner) => Type::PVec(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::Array(inner, len) => Type::Array(
                Box::new(self.resolve_assoc_type_depth(inner, span, depth + 1)),
                *len,
            ),
            Type::Tuple(elems) => Type::Tuple(
                elems
                    .iter()
                    .map(|e| self.resolve_assoc_type_depth(e, span, depth + 1))
                    .collect(),
            ),
            Type::PSet(inner) => Type::PSet(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::PMap(k, v) => Type::PMap(
                Box::new(self.resolve_assoc_type_depth(k, span, depth + 1)),
                Box::new(self.resolve_assoc_type_depth(v, span, depth + 1)),
            ),
            Type::Range(inner) => Type::Range(Box::new(self.resolve_assoc_type_depth(
                inner,
                span,
                depth + 1,
            ))),
            Type::Ref { mutable, inner } => Type::Ref {
                mutable: *mutable,
                inner: Box::new(self.resolve_assoc_type_depth(inner, span, depth + 1)),
            },
            Type::Generic { name, args } => Type::Generic {
                name: name.clone(),
                args: args
                    .iter()
                    .map(|arg| self.resolve_assoc_type_depth(arg, span, depth + 1))
                    .collect(),
            },
            Type::Fn { params, ret } => Type::Fn {
                params: params
                    .iter()
                    .map(|param| self.resolve_assoc_type_depth(param, span, depth + 1))
                    .collect(),
                ret: Box::new(self.resolve_assoc_type_depth(ret, span, depth + 1)),
            },
            Type::Assoc {
                base,
                trait_key,
                name,
            } => {
                let resolved_base = self.resolve_assoc_type_depth(base, span, depth + 1);
                let resolved_trait = trait_key
                    .as_deref()
                    .and_then(|tk| self.resolve_trait_key(tk).or_else(|| Some(tk.to_owned())));
                match &resolved_base {
                    Type::Param(param_name) => {
                        if let Some(tk) = resolved_trait {
                            let valid = self.traits.get(&tk).is_some_and(|td| {
                                td.assoc_types.iter().any(|assoc| assoc.name == *name)
                            });
                            if !valid {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2043",
                                    format!(
                                        "trait '{}' does not declare associated type '{}'",
                                        tk, name
                                    ),
                                    Some(span),
                                ));
                            }
                            return Type::Assoc {
                                base: Box::new(resolved_base),
                                trait_key: Some(tk),
                                name: name.clone(),
                            };
                        }
                        let candidates: Vec<String> = self
                            .current_type_bounds
                            .get(param_name)
                            .into_iter()
                            .flatten()
                            .filter(|bound| {
                                self.traits.get(bound.as_str()).is_some_and(|td| {
                                    td.assoc_types.iter().any(|assoc| assoc.name == *name)
                                })
                            })
                            .cloned()
                            .collect();
                        match candidates.as_slice() {
                            [single] => Type::Assoc {
                                base: Box::new(resolved_base),
                                trait_key: Some(single.clone()),
                                name: name.clone(),
                            },
                            [] => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "LST2043",
                                        format!(
                                            "type parameter '{}' has no trait bound declaring associated type '{}'",
                                            param_name, name
                                        ),
                                        Some(span),
                                    )
                                    .help("add the trait bound declaring the associated type to the type parameter"),
                                );
                                Type::Assoc {
                                    base: Box::new(resolved_base),
                                    trait_key: None,
                                    name: name.clone(),
                                }
                            }
                            many => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "LST2043",
                                        format!(
                                            "ambiguous associated type '{}' on type parameter '{}': declared by {}",
                                            name, param_name, many.join(", ")
                                        ),
                                        Some(span),
                                    )
                                    .help(format!(
                                        "disambiguate as (assoc {} Trait {})",
                                        param_name, name
                                    )),
                                );
                                Type::Assoc {
                                    base: Box::new(resolved_base),
                                    trait_key: None,
                                    name: name.clone(),
                                }
                            }
                        }
                    }
                    Type::Struct(type_key) | Type::Generic { name: type_key, .. } => {
                        if let Some(tk) = resolved_trait {
                            if let Some(concrete) = self
                                .impl_assoc_types
                                .get(&(tk.clone(), type_key.clone(), name.clone()))
                                .cloned()
                            {
                                return self.resolve_assoc_type_depth(&concrete, span, depth + 1);
                            }
                            self.diagnostics.push(Diagnostic::error(
                                "LST2042",
                                format!(
                                    "type '{}' does not define associated type '{}' for trait '{}'",
                                    type_key, name, tk
                                ),
                                Some(span),
                            ));
                            return Type::Error;
                        }
                        let matches: Vec<Type> = self
                            .impl_assoc_types
                            .iter()
                            .filter(|((_, tyk, an), _)| tyk == type_key && an == name)
                            .map(|(_, ty)| ty.clone())
                            .collect();
                        match matches.as_slice() {
                            [single] => self.resolve_assoc_type_depth(single, span, depth + 1),
                            [] => {
                                self.diagnostics.push(Diagnostic::error(
                                    "LST2042",
                                    format!(
                                        "type '{}' has no trait impl defining associated type '{}'",
                                        type_key, name
                                    ),
                                    Some(span),
                                ));
                                Type::Error
                            }
                            _ => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "LST2042",
                                        format!(
                                            "ambiguous associated type '{}' on type '{}'",
                                            name, type_key
                                        ),
                                        Some(span),
                                    )
                                    .help(format!(
                                        "disambiguate as (assoc {} Trait {})",
                                        type_key, name
                                    )),
                                );
                                Type::Error
                            }
                        }
                    }
                    _ => Type::Assoc {
                        base: Box::new(resolved_base),
                        trait_key: resolved_trait,
                        name: name.clone(),
                    },
                }
            }
            other => other.clone(),
        }
    }

    pub(super) fn normalize_assoc_type(&self, ty: &Type) -> Type {
        self.normalize_assoc_type_depth(ty, 0)
    }

    pub(super) fn normalize_assoc_type_depth(&self, ty: &Type, depth: usize) -> Type {
        if depth > 16 {
            return ty.clone();
        }
        match ty {
            Type::Vec(inner) => {
                Type::Vec(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Rc(inner) => {
                Type::Rc(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::RcMut(inner) => {
                Type::RcMut(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Arc(inner) => {
                Type::Arc(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::ArcMut(inner) => {
                Type::ArcMut(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Thread(inner) => {
                Type::Thread(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::HashMap(key, value) => Type::HashMap(
                Box::new(self.normalize_assoc_type_depth(key, depth + 1)),
                Box::new(self.normalize_assoc_type_depth(value, depth + 1)),
            ),
            Type::HashSet(inner) => {
                Type::HashSet(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::PList(inner) => {
                Type::PList(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::PVec(inner) => {
                Type::PVec(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Array(inner, len) => Type::Array(
                Box::new(self.normalize_assoc_type_depth(inner, depth + 1)),
                *len,
            ),
            Type::Tuple(elems) => Type::Tuple(
                elems
                    .iter()
                    .map(|e| self.normalize_assoc_type_depth(e, depth + 1))
                    .collect(),
            ),
            Type::PSet(inner) => {
                Type::PSet(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Iter(inner) => {
                Type::Iter(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Future(inner) => {
                Type::Future(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::PMap(k, v) => Type::PMap(
                Box::new(self.normalize_assoc_type_depth(k, depth + 1)),
                Box::new(self.normalize_assoc_type_depth(v, depth + 1)),
            ),
            Type::Range(inner) => {
                Type::Range(Box::new(self.normalize_assoc_type_depth(inner, depth + 1)))
            }
            Type::Ref { mutable, inner } => Type::Ref {
                mutable: *mutable,
                inner: Box::new(self.normalize_assoc_type_depth(inner, depth + 1)),
            },
            Type::Generic { name, args } => Type::Generic {
                name: name.clone(),
                args: args
                    .iter()
                    .map(|arg| self.normalize_assoc_type_depth(arg, depth + 1))
                    .collect(),
            },
            Type::Fn { params, ret } => Type::Fn {
                params: params
                    .iter()
                    .map(|param| self.normalize_assoc_type_depth(param, depth + 1))
                    .collect(),
                ret: Box::new(self.normalize_assoc_type_depth(ret, depth + 1)),
            },
            Type::Assoc {
                base,
                trait_key,
                name,
            } => {
                let norm_base = self.normalize_assoc_type_depth(base, depth + 1);
                if let Type::Struct(type_key) | Type::Generic { name: type_key, .. } = &norm_base {
                    if let Some(tk) = trait_key {
                        if let Some(concrete) =
                            self.impl_assoc_types
                                .get(&(tk.clone(), type_key.clone(), name.clone()))
                        {
                            return self.normalize_assoc_type_depth(concrete, depth + 1);
                        }
                    } else {
                        let matches: Vec<&Type> = self
                            .impl_assoc_types
                            .iter()
                            .filter(|((_, tyk, an), _)| tyk == type_key && an == name)
                            .map(|(_, ty)| ty)
                            .collect();
                        if let [single] = matches.as_slice() {
                            return self.normalize_assoc_type_depth(single, depth + 1);
                        }
                    }
                }
                Type::Assoc {
                    base: Box::new(norm_base),
                    trait_key: trait_key.clone(),
                    name: name.clone(),
                }
            }
            other => other.clone(),
        }
    }

    /// Late validation that every bound on every function signature names a
    /// real trait: builtin derivables or a registered user trait. Runs after
    /// registration so definition order is irrelevant.
    pub(super) fn validate_bound_names(&mut self) {
        let keys: Vec<String> = self.functions.keys().cloned().collect();
        let root = self.root_module.clone();
        let mut rewrites: Vec<(String, Vec<crate::typed::CheckedTypeParam>)> = Vec::new();
        for fn_key in keys {
            let Some(signature) = self.functions.get(&fn_key).cloned() else {
                continue;
            };
            self.current_module = signature.module.clone();
            let mut rewritten = signature.type_params.clone();
            let mut dirty = false;
            for (param_index, param) in signature.type_params.iter().enumerate() {
                for (bound_index, bound) in param.bounds.iter().enumerate() {
                    if bound.external || is_known_trait(&bound.name) {
                        continue;
                    }
                    let key = canonical_key(&root, &signature.module, &bound.name);
                    let resolved_key = if self.traits.contains_key(&key) {
                        Some(key)
                    } else if self.traits.contains_key(&bound.name) {
                        Some(bound.name.clone())
                    } else {
                        self.current_imports = self
                            .module_imports
                            .get(&signature.module)
                            .cloned()
                            .unwrap_or_default();
                        let mut found = None;
                        if !bound.name.contains('/') {
                            for import in &self.current_imports {
                                let imported = format!("{}/{}", import, bound.name);
                                if self.traits.contains_key(&imported) {
                                    found = Some(imported);
                                    break;
                                }
                            }
                        }
                        found
                    };
                    match resolved_key {
                        Some(resolved) => {
                            rewritten[param_index].bounds[bound_index].name = resolved;
                            dirty = true;
                        }
                        None => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "LST2027",
                                    format!("unknown trait bound '{}'", bound.name),
                                    Some(bound.span),
                                )
                                .help(format!(
                                    "builtin bounds: {}; user traits must be defined with deftrait",
                                    KNOWN_TRAITS.join(", ")
                                )),
                            );
                        }
                    }
                }
            }
            if dirty {
                rewrites.push((fn_key.clone(), rewritten));
            }
        }
        for (key, type_params) in rewrites {
            if let Some(signature) = self.functions.get_mut(&key) {
                signature.type_params = type_params;
            }
        }
    }

    /// Resolve a trait name in the current module context, mirroring
    /// function resolution: unqualified names check the current module then
    /// imports then the root; qualified names are used as given.
    pub(super) fn resolve_trait_key(&self, name: &str) -> Option<String> {
        let root = &self.root_module;
        let module = &self.current_module;
        let candidate = canonical_key(root, module, name);
        if self.traits.contains_key(&candidate) {
            return Some(candidate);
        }
        if !name.contains('/') {
            let root_key = canonical_key(root, root, name);
            if self.traits.contains_key(&root_key) {
                return Some(root_key);
            }
            for import in &self.current_imports {
                let imported = format!("{}/{}", import, name);
                if self.traits.contains_key(&imported) {
                    return Some(imported);
                }
            }
        }
        if self.traits.contains_key(name) {
            return Some(name.to_owned());
        }
        None
    }

    pub(super) fn validate_trait_supertraits(&mut self) {
        let keys: Vec<String> = self.traits.keys().cloned().collect();
        let mut updates: Vec<(String, Vec<String>)> = Vec::new();
        for key in keys {
            let Some(td) = self.traits.get(&key).cloned() else {
                continue;
            };
            if td.supertraits.is_empty() {
                continue;
            }
            let saved_module = std::mem::replace(&mut self.current_module, td.module.clone());
            let saved_imports = std::mem::replace(
                &mut self.current_imports,
                self.module_imports
                    .get(&td.module)
                    .cloned()
                    .unwrap_or_default(),
            );
            let mut resolved = Vec::with_capacity(td.supertraits.len());
            for sup in &td.supertraits {
                if let Some(sup_key) = self.resolve_trait_key(sup) {
                    if sup_key == key {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2033",
                            format!("trait '{}' cannot be its own supertrait", td.name),
                            Some(td.span),
                        ));
                    } else {
                        resolved.push(sup_key);
                    }
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2036",
                        format!("unknown supertrait '{}' on trait '{}'", sup, td.name),
                        Some(td.span),
                    ));
                }
            }
            self.current_module = saved_module;
            self.current_imports = saved_imports;
            updates.push((key, resolved));
        }
        for (key, resolved) in updates {
            if let Some(td) = self.traits.get_mut(&key) {
                td.supertraits = resolved;
            }
        }
    }

    pub(super) fn has_trait_bound_or_super(&self, param_name: &str, trait_key: &str) -> bool {
        let Some(direct) = self.current_type_bounds.get(param_name) else {
            return false;
        };
        let simple = trait_key.rsplit('/').next().unwrap_or(trait_key);
        let mut stack: Vec<String> = direct.clone();
        let mut visited = HashSet::new();
        while let Some(bound) = stack.pop() {
            if !visited.insert(bound.clone()) {
                continue;
            }
            if bound == trait_key || bound == simple || bound.rsplit('/').next() == Some(simple) {
                return true;
            }
            if let Some(td) = self.traits.get(&bound) {
                stack.extend(td.supertraits.iter().cloned());
            } else if let Some(found) = self
                .traits
                .iter()
                .find(|(k, _)| k.rsplit('/').next() == Some(bound.as_str()))
            {
                stack.extend(found.1.supertraits.iter().cloned());
            }
        }
        false
    }

    pub(super) fn has_impl(&self, trait_key: &str, type_key: &str) -> bool {
        self.impl_registry
            .iter()
            .any(|(tk, tyk, _, _)| tk == trait_key && tyk == type_key)
    }

    pub(super) fn dyn_ref_matches(&self, actual: &Type, expected: &Type) -> bool {
        match (actual.strip_lifetimes(), expected.strip_lifetimes()) {
            (
                Type::Ref {
                    mutable: am,
                    inner: ai,
                },
                Type::Ref {
                    mutable: em,
                    inner: ei,
                },
            ) if !em || am => match ei.as_ref() {
                Type::DynTrait(trait_name) => {
                    let trait_key = self
                        .resolve_trait_key(trait_name)
                        .unwrap_or_else(|| trait_name.clone());
                    let concrete_key = match ai.as_ref() {
                        Type::Struct(k) => Some(k.as_str()),
                        Type::Generic { name, .. } => Some(name.as_str()),
                        _ => None,
                    };
                    concrete_key.is_some_and(|k| self.has_impl(&trait_key, k))
                }
                _ => false,
            },
            _ => false,
        }
    }

    pub(super) fn resolve_type_key_in_impl(&self, type_name: &str) -> Option<String> {
        let root = &self.root_module;
        let module = &self.current_module;
        let candidate = canonical_key(root, module, type_name);
        if self.structs.contains_key(&candidate) || self.enums.contains_key(&candidate) {
            return Some(candidate);
        }
        if !type_name.contains('/') {
            let root_key = canonical_key(root, root, type_name);
            if self.structs.contains_key(&root_key) || self.enums.contains_key(&root_key) {
                return Some(root_key);
            }
            for import in &self.current_imports {
                let imported = format!("{}/{}", import, type_name);
                if self.structs.contains_key(&imported) || self.enums.contains_key(&imported) {
                    return Some(imported);
                }
            }
        }
        if self.structs.contains_key(type_name) || self.enums.contains_key(type_name) {
            return Some(type_name.to_owned());
        }
        None
    }

    pub(super) fn parse_impl_type_head(
        &mut self,
        expr: &Expr,
        type_param_names: &[String],
    ) -> Option<(String, Vec<Type>)> {
        if let Some(name) = expr.as_symbol() {
            let key = self.resolve_type_key_in_impl(name)?;
            return Some((key, Vec::new()));
        }
        let items = expr.as_list()?;
        let head = items.first()?.as_symbol()?;
        let key = self.resolve_type_key_in_impl(head)?;
        let mut args = Vec::with_capacity(items.len() - 1);
        for arg_expr in &items[1..] {
            let ref_start = self.type_references.len();
            match parse_type_with_refs(arg_expr, &mut self.type_references) {
                Ok(ty) => {
                    self.canonicalize_refs(ref_start, type_param_names);
                    let qualified = qualify_type_params(&ty, type_param_names);
                    args.push(canonicalize_type(
                        &qualified,
                        &self.root_module,
                        &self.current_module,
                    ));
                }
                Err(diag) => {
                    self.diagnostics.push(diag);
                    args.push(Type::Error);
                }
            }
        }
        Some((key, args))
    }

    /// Validate an `(impl [(T ...)] Trait|(Trait A...) for Type|(Type A...) ...)`
    /// or inherent `(impl [(T ...)] Type|(Type A...) ...)` form after registration.
    pub(super) fn validate_impl_form(&mut self, expression: &Expr) {
        let Some(items) = expression.as_list() else {
            return;
        };
        let malformed = |checker: &mut Self| {
            checker.diagnostics.push(
                Diagnostic::error("LST2035", "malformed impl", Some(expression.span))
                    .expected("(impl [(T ...)] TraitName for TypeName (method ...) ...) or (impl [(T ...)] TypeName (method ...) ...)")
            );
        };
        if items.len() < 3 {
            malformed(self);
            return;
        }
        // Detect optional leading type-parameter list `(T (U Bound) ...)`:
        // it is a list whose elements are all bare symbols or 2-item `(T Bound)`
        // lists, and it precedes either `Trait for Type` or `Type (method ...)`.
        let looks_like_type_params = |expr: &Expr| -> bool {
            let Some(list) = expr.as_list() else {
                return false;
            };
            !list.is_empty()
                && list.iter().all(|e| {
                    is_type_param_entry(e) && e.as_symbol().is_some_and(is_type_name)
                        || e.as_list().is_some_and(|p| {
                            p.len() == 2
                                && p[0].as_symbol().is_some_and(is_type_name)
                                && p[1].as_symbol().is_some()
                        })
                })
        };
        let mut cursor = 1usize;
        let impl_type_params = if items.len() >= 4
            && items[1].as_list().is_some()
            && looks_like_type_params(&items[1])
            && (items.get(3).is_some_and(|e| e.is_symbol("for"))
                || items
                    .get(2)
                    .and_then(Expr::as_symbol)
                    .is_some_and(|s| self.resolve_type_key_in_impl(s).is_some())
                || items
                    .get(2)
                    .and_then(Expr::as_list)
                    .and_then(|l| l.first())
                    .and_then(Expr::as_symbol)
                    .is_some_and(|s| self.resolve_type_key_in_impl(s).is_some()))
        {
            cursor = 2;
            self.parse_function_type_params(&items[1]).1
        } else {
            Vec::new()
        };
        let type_param_names: Vec<String> =
            impl_type_params.iter().map(|p| p.name.clone()).collect();
        let is_inherent = items.get(cursor + 1).and_then(Expr::as_symbol) != Some("for");
        let (trait_name, trait_key, trait_args, type_expr_index, body_start) = if is_inherent {
            (String::new(), String::new(), Vec::new(), cursor, cursor + 1)
        } else {
            if items.len() <= cursor + 2 {
                malformed(self);
                return;
            }
            let trait_expr = &items[cursor];
            let (raw_trait_name, trait_arg_exprs): (String, &[Expr]) =
                if let Some(sym) = trait_expr.as_symbol() {
                    (sym.to_owned(), &[])
                } else if let Some(list) = trait_expr.as_list()
                    && let Some(sym) = list.first().and_then(Expr::as_symbol)
                {
                    (sym.to_owned(), &list[1..])
                } else {
                    malformed(self);
                    return;
                };
            let Some(trait_key) = self.resolve_trait_key(&raw_trait_name) else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2036",
                        format!("unknown trait '{}'", raw_trait_name),
                        Some(trait_expr.span),
                    )
                    .help("traits must be defined with deftrait before they can be implemented"),
                );
                return;
            };
            let mut trait_args = Vec::with_capacity(trait_arg_exprs.len());
            for arg_expr in trait_arg_exprs {
                let ref_start = self.type_references.len();
                match parse_type_with_refs(arg_expr, &mut self.type_references) {
                    Ok(ty) => {
                        self.canonicalize_refs(ref_start, &type_param_names);
                        let qualified = qualify_type_params(&ty, &type_param_names);
                        trait_args.push(canonicalize_type(
                            &qualified,
                            &self.root_module,
                            &self.current_module,
                        ));
                    }
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        trait_args.push(Type::Error);
                    }
                }
            }
            (
                raw_trait_name,
                trait_key,
                trait_args,
                cursor + 2,
                cursor + 3,
            )
        };
        let Some((type_key, type_args)) =
            self.parse_impl_type_head(&items[type_expr_index], &type_param_names)
        else {
            self.diagnostics.push(Diagnostic::error(
                "LST2036",
                "unknown or malformed implementing type in impl",
                Some(items[type_expr_index].span),
            ));
            return;
        };
        let type_name = type_key.rsplit('/').next().unwrap_or(&type_key).to_owned();
        let root = self.root_module.clone();
        let module = self.current_module.clone();
        if !is_inherent {
            let pair = (
                trait_key.clone(),
                type_key.clone(),
                trait_args.clone(),
                type_args.clone(),
            );
            if !self.impl_registry.insert(pair) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2038",
                        format!(
                            "duplicate impl of trait '{}' for type '{}'",
                            trait_name, type_name
                        ),
                        Some(expression.span),
                    )
                    .help("each trait instantiation may be implemented at most once per type instantiation"),
                );
                return;
            }
        }
        let mut assoc_types = Vec::new();
        let mut seen_assoc = HashSet::new();
        let mut method_exprs = Vec::new();
        let trait_def = if is_inherent {
            None
        } else {
            self.traits.get(&trait_key).cloned()
        };
        let type_simple = type_key.rsplit('/').next().unwrap_or(&type_key).to_owned();
        for item in &items[body_start..] {
            if item
                .as_list()
                .and_then(|list| list.first())
                .and_then(Expr::as_symbol)
                == Some("type")
            {
                let parts = item.as_list().expect("list checked");
                if parts.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2035",
                            "impl associated type must be (type Name Type)",
                            Some(item.span),
                        )
                        .expected("(type AssocName ConcreteType)"),
                    );
                    continue;
                }
                let Some(assoc_name) = parts[1].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2035",
                        "associated type name must be a symbol",
                        Some(parts[1].span),
                    ));
                    continue;
                };
                let declared_assoc = trait_def
                    .as_ref()
                    .is_some_and(|td| td.assoc_types.iter().any(|assoc| assoc.name == assoc_name));
                if !declared_assoc {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2040",
                            format!(
                                "associated type '{}' is not declared in trait '{}'",
                                assoc_name, trait_name
                            ),
                            Some(parts[1].span),
                        )
                        .help("impls may only define associated types their trait declares"),
                    );
                    continue;
                }
                if !seen_assoc.insert(assoc_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2040",
                        format!("duplicate associated type '{}' in impl", assoc_name),
                        Some(parts[1].span),
                    ));
                    continue;
                }
                let substituted_ty_expr = substitute_self_expr(&parts[2], &type_simple);
                let ref_start = self.type_references.len();
                match parse_type_with_refs(&substituted_ty_expr, &mut self.type_references) {
                    Ok(ty) => {
                        self.canonicalize_refs(ref_start, &[]);
                        let canonical = canonicalize_type(&ty, &root, &module);
                        self.impl_assoc_types.insert(
                            (trait_key.clone(), type_key.clone(), assoc_name.clone()),
                            canonical.clone(),
                        );
                        assoc_types.push(crate::typed::CheckedImplAssocType {
                            name: assoc_name,
                            ty: canonical,
                            name_span: parts[1].span,
                            type_span: parts[2].span,
                            span: item.span,
                        });
                    }
                    Err(diagnostic) => {
                        self.diagnostics.push(diagnostic);
                    }
                }
            } else {
                method_exprs.push(item.clone());
            }
        }
        if let Some(td) = &trait_def {
            for declared_assoc in &td.assoc_types {
                if !seen_assoc.contains(&declared_assoc.name) {
                    if let Some(default_ty) = &declared_assoc.default_type {
                        let resolved_default =
                            substitute_self(default_ty, &Type::Struct(type_key.clone()));
                        self.impl_assoc_types.insert(
                            (
                                trait_key.clone(),
                                type_key.clone(),
                                declared_assoc.name.clone(),
                            ),
                            resolved_default.clone(),
                        );
                        assoc_types.push(crate::typed::CheckedImplAssocType {
                            name: declared_assoc.name.clone(),
                            ty: resolved_default,
                            name_span: declared_assoc.name_span,
                            type_span: declared_assoc.span,
                            span: declared_assoc.span,
                        });
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2039",
                                format!(
                                    "impl of trait '{}' for type '{}' is missing associated type '{}'",
                                    td.name, type_key, declared_assoc.name
                                ),
                                Some(expression.span),
                            )
                            .help("define it with (type Name ConcreteType)"),
                        );
                    }
                }
            }
        }
        if is_inherent {
            for method_expr in &method_exprs {
                if let Some(method_items) = method_expr.as_list()
                    && method_items.len() >= 4
                    && let Some(method_name) = method_items[0].as_symbol().map(str::to_owned)
                {
                    let substituted_form = substitute_self_expr(method_expr, &type_simple);
                    let substituted_items = substituted_form.as_list().expect("list preserved");
                    let mut defn_items = vec![
                        Expr::symbol("defn", method_expr.span),
                        Expr::symbol(&method_name, method_items[0].span),
                        substituted_items[1].clone(),
                        substituted_items[2].clone(),
                    ];
                    defn_items.extend(substituted_items[3..].iter().cloned());
                    let defn_expr =
                        Expr::new(crate::ast::ExprKind::List(defn_items), method_expr.span);
                    if let Some(sig) = self.parse_function_signature(&defn_expr)
                        && self
                            .inherent_methods
                            .insert((type_key.clone(), method_name.clone()), sig)
                            .is_some()
                    {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2040",
                            format!(
                                "duplicate inherent method '{}' on type '{}'",
                                method_name, type_simple
                            ),
                            Some(method_items[0].span),
                        ));
                    }
                }
            }
        }
        self.pending_impls.push(PendingImpl {
            trait_key,
            trait_args,
            type_key,
            type_params: impl_type_params,
            type_args,
            module: self.current_module.clone(),
            assoc_types,
            method_exprs,
            span: expression.span,
        });
    }

    /// Check the method bodies of one pending impl: parse each method as a
    /// function-shaped form, validate its signature against the trait after
    /// substituting `Self` with the implementing type, then run the ordinary
    /// function-body checker. Returns the checked impl for emission.
    pub(super) fn check_impl_bodies(&mut self, index: usize) -> Option<CheckedImpl> {
        let pending = self.pending_impls.get(index)?.clone();
        let (trait_key, type_key, module, span) = (
            pending.trait_key.clone(),
            pending.type_key.clone(),
            pending.module.clone(),
            pending.span,
        );
        let method_exprs = pending.method_exprs.clone();
        let type_simple = type_key.rsplit('/').next().unwrap_or(&type_key).to_owned();
        let saved_type_params = std::mem::replace(
            &mut self.current_type_params,
            pending.type_params.iter().map(|p| p.name.clone()).collect(),
        );
        let saved_type_bounds = std::mem::replace(
            &mut self.current_type_bounds,
            pending
                .type_params
                .iter()
                .map(|p| {
                    (
                        p.name.clone(),
                        p.bounds.iter().map(|b| b.name.clone()).collect(),
                    )
                })
                .collect(),
        );
        if trait_key.is_empty() {
            let mut methods = Vec::new();
            for method_expr in &method_exprs {
                let Some(method_items) = method_expr.as_list() else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2035",
                        "impl method must be a (name ((param Type) ...) ReturnType body ...) list",
                        Some(method_expr.span),
                    ));
                    continue;
                };
                if method_items.len() < 4 {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2035",
                        "impl method must contain a name, parameter list, return type, and body",
                        Some(method_expr.span),
                    ));
                    continue;
                }
                let Some(method_name) = method_items[0].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2035",
                        "impl method name must be a symbol",
                        Some(method_items[0].span),
                    ));
                    continue;
                };
                let substituted_form = substitute_self_expr(method_expr, &type_simple);
                let substituted_items = substituted_form.as_list().expect("list preserved");
                let mut defn_items = vec![
                    Expr::symbol("defn", method_expr.span),
                    Expr::symbol(&method_name, method_items[0].span),
                    substituted_items[1].clone(),
                    substituted_items[2].clone(),
                ];
                defn_items.extend(substituted_items[3..].iter().cloned());
                let defn_expr = Expr::new(crate::ast::ExprKind::List(defn_items), method_expr.span);
                let Some(signature) = self.parse_function_signature(&defn_expr) else {
                    continue;
                };
                if let Some(checked) = self.check_function(&signature) {
                    methods.push(checked);
                }
            }
            self.current_type_params = saved_type_params;
            self.current_type_bounds = saved_type_bounds;
            return Some(CheckedImpl {
                trait_name: String::new(),
                trait_args: Vec::new(),
                type_name: type_key,
                type_params: pending.type_params,
                type_args: pending.type_args,
                module,
                assoc_types: Vec::new(),
                methods,
                span,
            });
        }
        let Some(trait_def) = self.traits.get(&trait_key).cloned() else {
            self.current_type_params = saved_type_params;
            self.current_type_bounds = saved_type_bounds;
            return None;
        };
        let concrete = if pending.type_args.is_empty() {
            Type::Struct(type_key.clone())
        } else {
            Type::Generic {
                name: type_key.clone(),
                args: pending.type_args.clone(),
            }
        };
        let trait_subst: HashMap<String, Type> = trait_def
            .type_params
            .iter()
            .zip(pending.trait_args.iter())
            .map(|(tp, arg)| (tp.name.clone(), arg.clone()))
            .collect();
        let type_to_expr = |ty: &Type, sp: Span| -> Expr {
            fn go(ty: &Type, sp: Span) -> Expr {
                match ty {
                    Type::Generic { name, args } => {
                        let simple = name.rsplit('/').next().unwrap_or(name);
                        let mut list = vec![Expr::symbol(simple, sp)];
                        for a in args {
                            list.push(go(a, sp));
                        }
                        Expr::new(crate::ast::ExprKind::List(list), sp)
                    }
                    Type::Struct(name) => {
                        let simple = name.rsplit('/').next().unwrap_or(name);
                        Expr::symbol(simple, sp)
                    }
                    Type::Param(name) => Expr::symbol(name, sp),
                    other => Expr::symbol(other.language_name(), sp),
                }
            }
            go(ty, sp)
        };
        let self_ty_expr = type_to_expr(&concrete, span);
        fn subst_self_expr_node(expr: &Expr, replacement: &Expr) -> Expr {
            match &expr.kind {
                crate::ast::ExprKind::Symbol(sym) if sym == "Self" => {
                    let mut cloned = replacement.clone();
                    cloned.span = expr.span;
                    cloned
                }
                crate::ast::ExprKind::List(items) => {
                    let mut out = Expr::new(
                        crate::ast::ExprKind::List(
                            items
                                .iter()
                                .map(|item| subst_self_expr_node(item, replacement))
                                .collect(),
                        ),
                        expr.span,
                    );
                    out.provenance = expr.provenance.clone();
                    out
                }
                _ => expr.clone(),
            }
        }
        let mut methods = Vec::new();
        let mut covered: HashSet<String> = HashSet::new();
        for method_expr in &method_exprs {
            let Some(method_items) = method_expr.as_list() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2035",
                    "impl method must be a (name ((param Type) ...) ReturnType body ...) list",
                    Some(method_expr.span),
                ));
                continue;
            };
            if method_items.len() < 4 {
                self.diagnostics.push(Diagnostic::error(
                    "LST2035",
                    "impl method must contain a name, parameter list, return type, and body",
                    Some(method_expr.span),
                ));
                continue;
            }
            let Some(method_name) = method_items[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2035",
                    "impl method name must be a symbol",
                    Some(method_items[0].span),
                ));
                continue;
            };
            let Some(trait_index) = trait_def
                .methods
                .iter()
                .position(|method| method.name == method_name)
            else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2040",
                        format!(
                            "method '{}' is not declared in trait '{}'",
                            method_name, trait_def.name
                        ),
                        Some(method_items[0].span),
                    )
                    .help("impls may only implement methods their trait declares"),
                );
                continue;
            };
            let declared = &trait_def.methods[trait_index];
            if !covered.insert(method_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2040",
                    format!("duplicate implementation of method '{}'", method_name),
                    Some(method_items[0].span),
                ));
                continue;
            }
            // Build a synthetic defn-shaped expression so the ordinary
            // signature parser and body checker apply unchanged. `Self`
            // names the implementing type inside impl methods, as in Rust;
            // substitute it at the syntax level — value identifiers are
            // lowercase, so a bare Self symbol is unambiguously the type.
            let substituted_form = subst_self_expr_node(method_expr, &self_ty_expr);
            let substituted_items = substituted_form.as_list().expect("list preserved");
            let mut defn_items = vec![
                Expr::symbol("defn", method_expr.span),
                Expr::symbol(&method_name, method_items[0].span),
                substituted_items[1].clone(),
                substituted_items[2].clone(),
            ];
            defn_items.extend(substituted_items[3..].iter().cloned());
            let defn_expr = Expr::new(crate::ast::ExprKind::List(defn_items), method_expr.span);
            let Some(mut signature) = self.parse_function_signature(&defn_expr) else {
                continue;
            };
            // Qualify impl-level generic type parameters inside parsed method
            // signatures (parse_function_signature sees only method-local params).
            let impl_tp_names: Vec<String> =
                pending.type_params.iter().map(|p| p.name.clone()).collect();
            if !impl_tp_names.is_empty() {
                let reparse_ty = |ty: &Type| -> Type {
                    fn dequal(ty: &Type, names: &[String]) -> Type {
                        match ty {
                            Type::Struct(name) => {
                                let simple = name.rsplit('/').next().unwrap_or(name);
                                if names.iter().any(|n| n == simple) {
                                    Type::Param(simple.to_owned())
                                } else {
                                    ty.clone()
                                }
                            }
                            Type::Generic { name, args } => Type::Generic {
                                name: name.clone(),
                                args: args.iter().map(|a| dequal(a, names)).collect(),
                            },
                            Type::Ref { mutable, inner } => Type::Ref {
                                mutable: *mutable,
                                inner: Box::new(dequal(inner, names)),
                            },
                            Type::Vec(inner) => Type::Vec(Box::new(dequal(inner, names))),
                            _ => ty.clone(),
                        }
                    }
                    dequal(ty, &impl_tp_names)
                };
                for param in &mut signature.params {
                    param.ty = reparse_ty(&param.ty);
                }
                signature.return_type = reparse_ty(&signature.return_type);
            }
            // Normalize associated type projections on both sides so impls may
            // write either the concrete type or (assoc Self Item).
            for param in &mut signature.params {
                param.ty = self.normalize_assoc_type(&param.ty);
            }
            signature.return_type = self.normalize_assoc_type(&signature.return_type);
            // Validate agreement with the trait signature after substitution.
            let expected_params: Vec<Type> = declared
                .params
                .iter()
                .map(|param| {
                    let sub_trait = substitute_type(&param.ty, &trait_subst);
                    self.normalize_assoc_type(&substitute_self(&sub_trait, &concrete))
                })
                .collect();
            let actual_params: Vec<Type> = signature
                .params
                .iter()
                .map(|param| param.ty.clone())
                .collect();
            let expected_return = self.normalize_assoc_type(&substitute_self(
                &substitute_type(&declared.return_type, &trait_subst),
                &concrete,
            ));
            if actual_params != expected_params || signature.return_type != expected_return {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2041",
                        format!(
                            "impl method '{}' does not match its trait signature",
                            method_name
                        ),
                        Some(method_expr.span),
                    )
                    .expected(format!(
                        "({}) -> {}",
                        expected_params
                            .iter()
                            .map(|ty| ty.to_string())
                            .collect::<Vec<_>>()
                            .join(", "),
                        expected_return
                    ))
                    .help("with Self substituted by the implementing type, the impl signature must match the trait exactly"),
                );
                continue;
            }
            // Propagate explicit `+ 'static` closure parameter bounds from the
            // trait declaration onto the impl method signature.
            for (p, decl_p) in signature.params.iter_mut().zip(declared.params.iter()) {
                if decl_p.static_fn {
                    p.static_fn = true;
                }
            }
            self.in_impl_method = true;
            let checked = self.check_function(&signature);
            self.in_impl_method = false;
            if let Some(checked) = checked {
                methods.push(checked);
            }
        }
        for declared in &trait_def.methods {
            if !declared.has_default && !covered.contains(&declared.name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2039",
                        format!(
                            "impl of trait '{}' for type '{}' is missing method '{}'",
                            trait_def.name, type_key, declared.name
                        ),
                        Some(span),
                    )
                    .help("every required trait method must be implemented"),
                );
            }
        }
        self.current_type_params = saved_type_params;
        self.current_type_bounds = saved_type_bounds;
        Some(CheckedImpl {
            trait_name: trait_key,
            trait_args: pending.trait_args,
            type_name: type_key,
            type_params: pending.type_params,
            type_args: pending.type_args,
            module,
            assoc_types: pending.assoc_types,
            methods,
            span,
        })
    }

    pub(super) fn check_trait_default_body(&mut self, index: usize) {
        let pending = self.pending_trait_defaults[index].clone();
        let Some(trait_def) = self.traits.get(&pending.trait_key) else {
            return;
        };
        let Some(method) = trait_def.methods.get(pending.method_index).cloned() else {
            return;
        };
        let mut env = Env::default();
        env.push_scope();
        for param in &method.params {
            let var_id = self.alloc_var_id();
            env.insert(
                param.name.clone(),
                VarInfo {
                    var_id,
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
        let saved_return = self.current_return.replace(method.return_type.clone());
        let saved_fn_key = self.current_fn_key.take();
        let saved_impl_flag = std::mem::replace(&mut self.in_impl_method, true);
        let saved_stored = std::mem::take(&mut self.stored_fn_params);
        let saved_params =
            std::mem::replace(&mut self.current_type_params, vec!["Self".to_owned()]);
        let saved_bounds = std::mem::replace(
            &mut self.current_type_bounds,
            HashMap::from([("Self".to_owned(), vec![pending.trait_key.clone()])]),
        );
        let saved_loop = std::mem::replace(&mut self.loop_depth, 0);

        let mut body = self.check_sequence(
            &pending.body_exprs,
            &mut env,
            Some(&method.return_type),
            pending.span,
        );
        unify_or_report(
            &mut self.diagnostics,
            &body.ty,
            &method.return_type,
            body.span,
            "default trait method result",
        );
        force_type(&mut body, &method.return_type);
        default_inference(&mut body);

        self.current_return = saved_return;
        self.current_fn_key = saved_fn_key;
        self.in_impl_method = saved_impl_flag;
        self.stored_fn_params = saved_stored;
        self.current_type_params = saved_params;
        self.current_type_bounds = saved_bounds;
        self.loop_depth = saved_loop;

        if let Some(trait_def) = self.traits.get_mut(&pending.trait_key)
            && let Some(target) = trait_def.methods.get_mut(pending.method_index)
        {
            target.default_body = Some(body);
        }
    }

    /// Parse `(deftrait pub? Name|(Name T ...) items ...)`.
    /// `Self` plus the declared trait type parameters are in scope; every
    /// method must take a `Self` receiver as its first parameter.
    pub(super) fn parse_trait(
        &mut self,
        expression: &Expr,
    ) -> Option<(CheckedTrait, Vec<PendingTraitDefault>)> {
        let items = expression.as_list()?;
        let public = items.get(1).and_then(Expr::as_symbol) == Some("pub");
        let base = if public { 1 } else { 0 };
        if items.len() < 3 + base {
            self.diagnostics.push(
                Diagnostic::error("LST2033", "malformed deftrait", Some(expression.span))
                    .expected(
                        "(deftrait pub? Name|(Name T ...) (super ...)? (type Assoc [Default])? (method ((param Type) ...) ReturnType [body ...]) ...)",
                    )
                    .help("a trait requires at least one method declaration"),
            );
            return None;
        }
        let (name, name_span, trait_type_params) = if let Some(sym) = items[1 + base].as_symbol() {
            (sym.to_owned(), items[1 + base].span, Vec::new())
        } else if let Some(list) = items[1 + base].as_list()
            && !list.is_empty()
            && let Some(sym) = list[0].as_symbol()
        {
            let mut tps = Vec::new();
            for tp_expr in &list[1..] {
                if let Some(tp_name) = tp_expr.as_symbol() {
                    tps.push(CheckedTypeParam {
                        name: tp_name.to_owned(),
                        bounds: Vec::new(),
                        span: tp_expr.span,
                    });
                } else if let Some(parts) = tp_expr.as_list()
                    && parts.len() == 2
                    && let Some(tp_name) = parts[0].as_symbol()
                    && let Some(bound_name) = parts[1].as_symbol()
                {
                    tps.push(CheckedTypeParam {
                        name: tp_name.to_owned(),
                        bounds: vec![crate::typed::CheckedBound {
                            name: bound_name.to_owned(),
                            span: parts[1].span,
                            external: false,
                        }],
                        span: tp_expr.span,
                    });
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2033",
                        "malformed trait type parameter",
                        Some(tp_expr.span),
                    ));
                }
            }
            (sym.to_owned(), list[0].span, tps)
        } else {
            self.diagnostics.push(Diagnostic::error(
                "LST2033",
                "trait name must be a symbol or (Name T ...)",
                items.get(1 + base).map(|item| item.span),
            ));
            return None;
        };
        if !is_type_name(&name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2033",
                    format!("invalid trait name '{}'", name),
                    Some(name_span),
                )
                .help("use ASCII UpperCamelCase, as for struct and enum names"),
            );
            return None;
        }
        let mut supertraits = Vec::new();
        let mut assoc_types = Vec::new();
        let mut seen_assoc = HashSet::new();
        let mut methods = Vec::new();
        let mut defaults = Vec::new();
        let mut seen_methods = HashSet::new();
        let mut scope_params = vec!["Self".to_owned()];
        scope_params.extend(trait_type_params.iter().map(|tp| tp.name.clone()));
        let saved_params = std::mem::replace(&mut self.current_type_params, scope_params);
        for method_expr in &items[2 + base..] {
            let Some(method_items) = method_expr.as_list() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    "trait item must be (super ...), (type Name [Default]), or (name ((param Type) ...) ReturnType [body ...])",
                    Some(method_expr.span),
                ));
                continue;
            };
            if method_items.first().and_then(Expr::as_symbol) == Some("super") {
                for sup in &method_items[1..] {
                    if let Some(sup_name) = sup.as_symbol() {
                        supertraits.push(sup_name.to_owned());
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2033",
                            "supertrait name must be a symbol",
                            Some(sup.span),
                        ));
                    }
                }
                continue;
            }
            if method_items.first().and_then(Expr::as_symbol) == Some("type") {
                if method_items.len() != 2 && method_items.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2033",
                            "trait associated type must be (type Name) or (type Name DefaultType)",
                            Some(method_expr.span),
                        )
                        .expected("(type AssocName [DefaultType])"),
                    );
                    continue;
                }
                let Some(assoc_name) = method_items[1].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2033",
                        "associated type name must be a symbol",
                        Some(method_items[1].span),
                    ));
                    continue;
                };
                if !is_type_name(&assoc_name) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2033",
                            format!("invalid associated type name '{}'", assoc_name),
                            Some(method_items[1].span),
                        )
                        .help("use ASCII UpperCamelCase, as for struct and enum names"),
                    );
                    continue;
                }
                if !seen_assoc.insert(assoc_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2033",
                        format!(
                            "duplicate associated type '{}' in trait '{}'",
                            assoc_name, name
                        ),
                        Some(method_items[1].span),
                    ));
                    continue;
                }
                let default_type = if let Some(def_expr) = method_items.get(2) {
                    let ref_start = self.type_references.len();
                    match parse_type_with_refs(def_expr, &mut self.type_references) {
                        Ok(ty) => {
                            let scope = self.current_type_params.clone();
                            self.canonicalize_refs(ref_start, &scope);
                            let qualified = qualify_type_params(&ty, &scope);
                            Some(canonicalize_type(
                                &qualified,
                                &self.root_module,
                                &self.current_module,
                            ))
                        }
                        Err(diag) => {
                            self.diagnostics.push(diag);
                            None
                        }
                    }
                } else {
                    None
                };
                assoc_types.push(crate::typed::CheckedTraitAssocType {
                    name: assoc_name,
                    default_type,
                    name_span: method_items[1].span,
                    span: method_expr.span,
                });
                continue;
            }
            if method_items.len() < 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2033",
                        "trait method requires a name, parameter list, and return type",
                        Some(method_expr.span),
                    )
                    .expected("(method-name ((param Type) ...) ReturnType [body ...])")
                    .help(
                        "omit the body for a required method, or supply one for a default method",
                    ),
                );
                continue;
            }
            let Some(method_name) = method_items[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    "trait method name must be a symbol",
                    Some(method_items[0].span),
                ));
                continue;
            };
            if !is_value_ident(&method_name) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    format!("invalid trait method name '{}'", method_name),
                    Some(method_items[0].span),
                ));
            }
            if !seen_methods.insert(method_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    format!("duplicate method '{}' in trait '{}'", method_name, name),
                    Some(method_items[0].span),
                ));
                continue;
            }
            let params = self.parse_trait_method_params(&method_items[1], &name);
            let ref_start = self.type_references.len();
            let return_type =
                match parse_type_with_refs(&method_items[2], &mut self.type_references) {
                    Ok(ty) => {
                        let scope = self.current_type_params.clone();
                        self.canonicalize_refs(ref_start, &scope);
                        let qualified = qualify_type_params(&ty, &scope);
                        let root = self.root_module.clone();
                        let module = self.current_module.clone();
                        Some(canonicalize_type(&qualified, &root, &module))
                    }
                    Err(diagnostic) => {
                        self.diagnostics.push(diagnostic);
                        None
                    }
                };
            if let (Some(params), Some(return_type)) = (params, return_type) {
                let has_default = method_items.len() >= 4;
                let method_index = methods.len();
                methods.push(CheckedTraitMethod {
                    name: method_name,
                    name_span: method_items[0].span,
                    params,
                    return_type,
                    has_default,
                    default_body: None,
                    span: method_expr.span,
                });
                if has_default {
                    let trait_key = canonical_key(&self.root_module, &self.current_module, &name);
                    defaults.push(PendingTraitDefault {
                        trait_key,
                        method_index,
                        module: self.current_module.clone(),
                        body_exprs: method_items[3..].to_vec(),
                        span: method_expr.span,
                    });
                }
            }
        }
        self.current_type_params = saved_params;
        if methods.is_empty() && assoc_types.is_empty() {
            return None;
        }
        Some((
            CheckedTrait {
                name,
                name_span,
                module: self.current_module.clone(),
                public,
                type_params: trait_type_params,
                supertraits,
                assoc_types,
                methods,
                span: expression.span,
            },
            defaults,
        ))
    }

    /// Parse a trait method parameter list with `Self` in scope, enforcing
    /// the receiver rule: at least one parameter, the first of type exactly
    /// `Self`, `(ref Self)`, or `(mutref Self)`.
    pub(super) fn parse_trait_method_params(
        &mut self,
        expression: &Expr,
        trait_name: &str,
    ) -> Option<Vec<CheckedParam>> {
        let Some(param_items) = expression.as_list() else {
            self.diagnostics.push(Diagnostic::error(
                "LST2033",
                "trait method parameters must form a list",
                Some(expression.span),
            ));
            return None;
        };
        if param_items.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2034",
                    format!("trait method in '{}' requires a receiver parameter", trait_name),
                    Some(expression.span),
                )
                .help("the first parameter of every trait method must have type Self, (ref Self), or (mutref Self); trait methods dispatch on their receiver"),
            );
            return None;
        }
        let mut params = Vec::new();
        let mut seen = HashSet::new();
        for param_expr in param_items {
            let Some(parts) = param_expr.as_list() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    "parameter must be a (name Type) list",
                    Some(param_expr.span),
                ));
                continue;
            };
            let is_static = parts.len() == 3 && parts[2].is_symbol("static");
            if parts.len() != 2 && !is_static {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    "parameter must contain a name and a type (optionally followed by static)",
                    Some(param_expr.span),
                ));
                continue;
            }
            let Some(param_name) = parts[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2033",
                    "parameter name must be a symbol",
                    Some(parts[0].span),
                ));
                continue;
            };
            if !seen.insert(param_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2009",
                    format!("duplicate parameter '{}'", param_name),
                    Some(parts[0].span),
                ));
                continue;
            }
            let ref_start = self.type_references.len();
            match parse_type_with_refs(&parts[1], &mut self.type_references) {
                Ok(ty) => {
                    let scope = self.current_type_params.clone();
                    self.canonicalize_refs(ref_start, &scope);
                    let qualified = qualify_type_params(&ty, &scope);
                    let root = self.root_module.clone();
                    let module = self.current_module.clone();
                    params.push(CheckedParam {
                        name: param_name,
                        var_id: 0,
                        name_span: parts[0].span,
                        type_span: parts[1].span,
                        ty: canonicalize_type(&qualified, &root, &module),
                        span: param_expr.span,
                        static_fn: is_static,
                    });
                }
                Err(diagnostic) => self.diagnostics.push(diagnostic),
            }
        }
        if let Some(first) = params.first() {
            let receiver_ok = match &first.ty {
                Type::Param(name) => name == "Self",
                Type::Ref { inner, .. } => {
                    matches!(inner.as_ref(), Type::Param(name) if name == "Self")
                }
                _ => false,
            };
            if !receiver_ok {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2034",
                        format!(
                            "first parameter of a trait method must be the receiver, of type Self, (ref Self), or (mutref Self); found {}",
                            first.ty
                        ),
                        Some(first.span),
                    )
                    .help("trait methods dispatch statically on their first parameter's type"),
                );
            }
        }
        if params.len() == param_items.len() {
            Some(params)
        } else {
            None
        }
    }
}
