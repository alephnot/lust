use super::*;

/// Collect every user-type application inside `ty` as (name, type-args),
/// recursing through composites so nested uses like `(vec (SortedVec T))`
/// validate too. Lifetime-carrying applications contribute their type
/// arguments exactly like lifetime-free ones.
fn collect_type_applications(
    ty: &crate::types::Type,
    out: &mut Vec<(String, Vec<crate::types::Type>)>,
) {
    use crate::types::Type;
    match ty {
        Type::Generic { name, args } => {
            out.push((name.clone(), args.clone()));
            for arg in args {
                collect_type_applications(arg, out);
            }
        }
        Type::LifetimeApp { name, args, .. } => {
            out.push((name.clone(), args.clone()));
            for arg in args {
                collect_type_applications(arg, out);
            }
        }
        Type::Vec(inner)
        | Type::Rc(inner)
        | Type::RcMut(inner)
        | Type::Arc(inner)
        | Type::ArcMut(inner)
        | Type::PList(inner)
        | Type::PVec(inner)
        | Type::HashSet(inner)
        | Type::PSet(inner)
        | Type::Array(inner, _)
        | Type::Thread(inner)
        | Type::Lifetime { inner, .. } => collect_type_applications(inner, out),
        Type::HashMap(key, value) | Type::PMap(key, value) => {
            collect_type_applications(key, out);
            collect_type_applications(value, out);
        }
        Type::Ref { inner, .. } => collect_type_applications(inner, out),
        Type::Fn { params, ret, .. } => {
            for param in params {
                collect_type_applications(param, out);
            }
            collect_type_applications(ret, out);
        }
        Type::Tuple(items) => {
            for item in items {
                collect_type_applications(item, out);
            }
        }
        _ => {}
    }
}

impl Checker {
    /// Canonicalize freshly recorded type-reference names in place. Names
    /// matching in-scope type parameters are left alone: they are not
    /// references to user-defined types.
    pub(super) fn record_item_lifetimes(
        &mut self,
        expression: &Expr,
        owner_id: &str,
        module: &str,
        declared: &[String],
    ) {
        let Some(items) = expression.as_list() else {
            return;
        };
        let is_defn = items.first().is_some_and(|e| e.is_symbol("defn"));
        let header_idx = usize::from(is_defn)
            + 1
            + usize::from(items.get(1).is_some_and(|e| e.is_symbol("pub")));
        let Some(header_items) = items.get(header_idx).and_then(Expr::as_list) else {
            return;
        };
        let mut decl_spans: HashMap<String, Span> = HashMap::new();
        for item in header_items {
            if let Some(sym) = item.as_symbol()
                && declared.iter().any(|d| d == sym)
                && !decl_spans.contains_key(sym)
            {
                decl_spans.insert(sym.to_owned(), item.span);
                self.lifetime_defs.push(crate::typed::LifetimeDef {
                    name: sym.to_owned(),
                    owner_id: owner_id.to_owned(),
                    decl_span: item.span,
                    module: module.to_owned(),
                });
            }
        }
        fn walk_lt(
            expr: &Expr,
            owner_id: &str,
            module: &str,
            decl_spans: &HashMap<String, Span>,
            out: &mut Vec<crate::typed::LifetimeRef>,
        ) {
            match &expr.kind {
                ExprKind::Symbol(sym) => {
                    if let Some(&decl_span) = decl_spans.get(sym)
                        && expr.span != decl_span
                    {
                        out.push(crate::typed::LifetimeRef {
                            name: sym.clone(),
                            owner_id: owner_id.to_owned(),
                            span: expr.span,
                            module: module.to_owned(),
                        });
                    }
                }
                ExprKind::List(items) => {
                    for item in items {
                        walk_lt(item, owner_id, module, decl_spans, out);
                    }
                }
                _ => {}
            }
        }
        for item in &items[1..] {
            walk_lt(
                item,
                owner_id,
                module,
                &decl_spans,
                &mut self.lifetime_references,
            );
        }
    }

    pub(super) fn canonicalize_refs(&mut self, start: usize, type_params: &[String]) {
        let root = self.root_module.clone();
        let module = self.current_module.clone();
        for reference in &mut self.type_references[start..] {
            reference.module = module.clone();
            if let Some(proj) = &mut reference.assoc_proj {
                if let Some(trait_name) = &mut proj.trait_name
                    && module != root
                    && !trait_name.contains('/')
                {
                    *trait_name = format!("{}/{}", module, trait_name);
                }
                if let Some(base_name) = &mut proj.base_name
                    && base_name != "Self"
                    && module != root
                    && !base_name.contains('/')
                    && !type_params.contains(base_name)
                {
                    *base_name = format!("{}/{}", module, base_name);
                }
                continue;
            }
            if module == root
                || reference.name.contains('/')
                || type_params.contains(&reference.name)
            {
                continue;
            }
            reference.name = format!("{}/{}", module, reference.name);
        }
    }

    pub(super) fn validate_type_use(&mut self, ty: &Type, span: Span) {
        let local_type_params: HashSet<String> = self.current_type_params.iter().cloned().collect();
        let mut diagnostics = Vec::new();
        validate_named_type_usage_in(
            ty,
            span,
            &self.structs,
            &self.enums,
            &local_type_params,
            &mut diagnostics,
            &self.current_module.clone(),
            &self.current_imports.clone(),
            &self.root_module.clone(),
        );
        self.diagnostics.extend(diagnostics);
        self.validate_instantiation_bounds(ty, span);
    }

    /// Frontend gate for bounded data-type instantiation: when a type
    /// application `(SortedVec T)` mentions type parameters, the arguments
    /// must satisfy the bounds the struct/enum declares — exactly the
    /// function-call rule of LST3034, applied to data types. Concrete
    /// arguments skip the gate: rustc remains the instantiation authority
    /// for them, as with hash keys and ordering.
    pub(super) fn validate_instantiation_bounds(&mut self, ty: &Type, span: Span) {
        // Collect applications first — capability queries only read self,
        // but recursion borrows the definition tables immutably throughout.
        let mut applications = Vec::new();
        collect_type_applications(ty, &mut applications);
        for (name, args) in applications {
            let params = self
                .structs
                .get(&name)
                .map(|definition| &definition.type_params)
                .or_else(|| {
                    self.enums
                        .get(&name)
                        .map(|definition| &definition.type_params)
                });
            let Some(params) = params else { continue };
            for (param, arg) in params.iter().zip(args.iter()) {
                if param.bounds.is_empty() || !contains_type_param(arg) {
                    continue;
                }
                for bound in &param.bounds {
                    if bound.external {
                        // External Rust trait paths have no lattice presence;
                        // rustc enforces them in the emitted code.
                        continue;
                    }
                    let simple = bound.name.rsplit('/').next().unwrap_or(&bound.name);
                    if !self.capability_satisfied(arg, simple) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3045",
                                format!(
                                    "type argument {} does not satisfy the {} bound required by {} in {}",
                                    arg, bound.name, name, ty
                                ),
                                Some(span),
                            )
                            .help(format!(
                                "declare the bound on the enclosing definition's type parameter: ((T {}) ...) — stronger traits imply weaker ones the way Rust does",
                                bound.name
                            )),
                        );
                    }
                }
            }
        }
    }

    /// Whether operations requiring `capability` (a trait name) are valid on
    /// `ty` in the current scope. Concrete types defer to rustc; type
    /// parameters require the bound structurally, propagating through
    /// composite types the way Rust's derived implementations do. Shared
    /// references are always Clone/Copy regardless of their target.
    pub(super) fn capability_satisfied(&self, ty: &Type, capability: &str) -> bool {
        match ty {
            Type::Lifetime { inner, .. } => self.capability_satisfied(inner, capability),
            Type::LifetimeApp { args, .. } => args
                .iter()
                .all(|argument| self.capability_satisfied(argument, capability)),
            Type::Param(name) => self
                .current_type_bounds
                .get(name)
                .is_some_and(|bounds| bounds_satisfy(bounds, capability)),
            Type::Vec(inner) => self.capability_satisfied(inner, capability),
            Type::Rc(inner) => {
                if capability == "Clone" {
                    true
                } else if capability == "Copy" {
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::RcMut(inner) => {
                if capability == "Clone" {
                    true
                } else if matches!(capability, "Copy" | "Display" | "Hash") {
                    // RefCell never implements Hash: interior mutability
                    // would let a key's hash change after insertion.
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::Arc(inner) => {
                if capability == "Clone" {
                    true
                } else if capability == "Copy" {
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::ArcMut(inner) => {
                if capability == "Clone" {
                    // Arc clones regardless of the inner type.
                    true
                } else if matches!(
                    capability,
                    "Copy" | "Display" | "Hash" | "PartialEq" | "Eq" | "PartialOrd" | "Ord"
                ) {
                    // std::sync::Mutex implements no equality, ordering, or
                    // hashing at all — comparing or hashing mutable cells is
                    // semantically meaningless, so the impls do not exist.
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::Thread(_) => {
                // JoinHandle is unique ownership — never Clone or Copy —
                // because joining consumes the handle and a thread's result
                // can be claimed exactly once. No ordering, equality,
                // hashing, or Display exists for handles at all; Debug is
                // the one trait it does implement.
                !matches!(
                    capability,
                    "Clone"
                        | "Copy"
                        | "PartialEq"
                        | "Eq"
                        | "PartialOrd"
                        | "Ord"
                        | "Hash"
                        | "Display"
                )
            }
            Type::BigInt | Type::Rational => matches!(
                capability,
                "Clone" | "PartialEq" | "Eq" | "PartialOrd" | "Ord" | "Hash" | "Display" | "Debug"
            ),
            Type::Complex => matches!(
                capability,
                "Clone" | "Copy" | "PartialEq" | "Display" | "Debug"
            ),
            Type::SExpr => matches!(capability, "Clone" | "PartialEq" | "Display" | "Debug"),
            Type::Reader | Type::Writer => {
                // Stream handles are opaque move-only resources inside trait
                // objects — no capability reaches through the erasure.
                false
            }
            Type::HashMap(key, value) => {
                if matches!(capability, "Copy" | "Display" | "Hash") {
                    // HashMap itself never implements Hash — iteration order
                    // is nondeterministic, so hashing one would be unstable.
                    false
                } else {
                    self.capability_satisfied(key, capability)
                        && self.capability_satisfied(value, capability)
                }
            }
            Type::HashSet(inner) => {
                if matches!(capability, "Copy" | "Display" | "Hash") {
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::PList(inner) | Type::PVec(inner) => {
                if matches!(capability, "Copy" | "Display") {
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::Array(inner, _) => {
                if capability == "Display" {
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::PMap(k, v) => {
                if matches!(
                    capability,
                    "Copy" | "Display" | "Hash" | "PartialOrd" | "Ord"
                ) {
                    false
                } else {
                    self.capability_satisfied(k, capability)
                        && self.capability_satisfied(v, capability)
                }
            }
            Type::PSet(inner) => {
                if matches!(
                    capability,
                    "Copy" | "Display" | "Hash" | "PartialOrd" | "Ord"
                ) {
                    false
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::Ref { mutable, inner } => {
                if !mutable && (capability == "Clone" || capability == "Copy") {
                    true
                } else {
                    self.capability_satisfied(inner, capability)
                }
            }
            Type::Struct(_) => true,
            Type::Generic { args, .. } => args
                .iter()
                .all(|argument| self.capability_satisfied(argument, capability)),
            _ => true,
        }
    }

    /// Whether a type mentions any type parameter, for capability gating.
    /// The gates only fire when params are involved; concrete instantiation
    /// checking stays with rustc.
    pub(super) fn validate_type_param(
        &mut self,
        name: &str,
        span: Span,
        seen: &mut HashSet<String>,
    ) -> bool {
        if !is_type_name(name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2019",
                    format!("invalid type parameter '{}'", name),
                    Some(span),
                )
                .help("use ASCII UpperCamelCase names such as T, K, V, or Element"),
            );
            return false;
        }
        if !seen.insert(name.to_owned()) {
            self.diagnostics.push(Diagnostic::error(
                "LST2020",
                format!("duplicate type parameter '{}'", name),
                Some(span),
            ));
            return false;
        }
        true
    }

    pub(super) fn parse_type_definition_name(
        &mut self,
        expression: &Expr,
        kind: &str,
    ) -> Option<(String, Span, Vec<String>, Vec<CheckedTypeParam>)> {
        if let Some(name) = expression.as_symbol() {
            return Some((name.to_owned(), expression.span, Vec::new(), Vec::new()));
        }
        let items = expression.as_list()?;
        if items.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "LST2003",
                format!("{} name/type-parameter form must not be empty", kind),
                Some(expression.span),
            ));
            return None;
        }
        let Some(name) = items[0].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST2003",
                format!("{} name must be a symbol", kind),
                Some(items[0].span),
            ));
            return None;
        };
        if items.len() == 1 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "parenthesized generic type-name form requires at least one lifetime or type parameter",
                    Some(expression.span),
                )
                .help("write the bare type name for a non-generic definition"),
            );
            return None;
        }
        let mut seen = HashSet::new();
        let mut seen_lifetimes = HashSet::new();
        let mut lifetimes = Vec::new();
        let mut type_params = Vec::new();
        for parameter in &items[1..] {
            if let Some(lt) = parameter
                .as_symbol()
                .filter(|s| crate::types::is_lifetime_token(s))
            {
                if !type_params.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2046",
                            format!("lifetime parameter '{}' must precede type parameters", lt),
                            Some(parameter.span),
                        )
                        .help("write (Name 'a T) instead of (Name T 'a)"),
                    );
                    continue;
                }
                if !crate::types::is_decl_lifetime_name(lt) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2046",
                            format!("invalid lifetime parameter name '{}'", lt),
                            Some(parameter.span),
                        )
                        .help("use names like 'a, 'b, or 'src ('static and '_ cannot be declared)"),
                    );
                    continue;
                }
                if !seen_lifetimes.insert(lt.to_owned()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2020",
                        format!("duplicate lifetime parameter '{}'", lt),
                        Some(parameter.span),
                    ));
                    continue;
                }
                lifetimes.push(lt.to_owned());
                continue;
            }
            // Entries are bare `T` or bounded `(T Trait ...)` forms, exactly
            // as on function type parameters: the emitted Rust carries the
            // bounds on the struct/enum generics, so rustc enforces them at
            // every instantiation and impl site.
            let (param_name, name_span, bound_exprs) = if let Some(name) = parameter.as_symbol() {
                (name.to_owned(), parameter.span, &[][..])
            } else if let Some(items) = parameter.as_list() {
                if items.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2019",
                        "type parameter bound form must not be empty",
                        Some(parameter.span),
                    ));
                    continue;
                }
                let Some(name) = items[0].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2019",
                            "type parameter bound form must start with the parameter name",
                            Some(items[0].span),
                        )
                        .expected("(T Clone PartialEq)"),
                    );
                    continue;
                };
                (name, items[0].span, &items[1..])
            } else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2019",
                    "type parameter must be a symbol or (Name Trait...) form",
                    Some(parameter.span),
                ));
                continue;
            };
            self.validate_type_param(&param_name, name_span, &mut seen);
            let bounds = self.parse_param_bounds(bound_exprs);
            type_params.push(CheckedTypeParam {
                name: param_name,
                span: name_span,
                bounds,
            });
        }
        Some((name, items[0].span, lifetimes, type_params))
    }

    pub(super) fn validate_data_field_lifetimes(
        &mut self,
        ty: &Type,
        declared: &[String],
        span: Span,
        kind: &str,
    ) {
        fn walk(
            checker: &mut Checker,
            ty: &Type,
            declared: &[String],
            in_explicit_lifetime: bool,
            span: Span,
            kind: &str,
        ) {
            match ty {
                Type::Lifetime { lifetime, inner } => {
                    if lifetime != "'static" && !declared.iter().any(|d| d == lifetime) {
                        checker.diagnostics.push(
                            Diagnostic::error(
                                "LST2046",
                                format!("undeclared lifetime '{}' in {} field", lifetime, kind),
                                Some(span),
                            )
                            .help(format!(
                                "declare it on the type header, e.g. (Name {})",
                                lifetime
                            )),
                        );
                    }
                    walk(checker, inner, declared, true, span, kind);
                }
                Type::LifetimeApp {
                    lifetimes, args, ..
                } => {
                    for lifetime in lifetimes {
                        if lifetime != "'static" && !declared.iter().any(|d| d == lifetime) {
                            checker.diagnostics.push(
                                Diagnostic::error(
                                    "LST2046",
                                    format!("undeclared lifetime '{}' in {} field", lifetime, kind),
                                    Some(span),
                                )
                                .help(format!(
                                    "declare it on the type header, e.g. (Name {})",
                                    lifetime
                                )),
                            );
                        }
                    }
                    for arg in args {
                        walk(checker, arg, declared, false, span, kind);
                    }
                }
                Type::Ref { inner, .. } => {
                    if !in_explicit_lifetime {
                        checker.diagnostics.push(
                            Diagnostic::error(
                                "LST2017",
                                format!("{} fields cannot store unannotated references", kind),
                                Some(span),
                            )
                            .help("declare a lifetime parameter on the type and annotate the reference, e.g. (defstruct (View 'a) (value (ref 'a i64)))"),
                        );
                    }
                    walk(checker, inner, declared, false, span, kind);
                }
                Type::Vec(inner)
                | Type::Rc(inner)
                | Type::RcMut(inner)
                | Type::Arc(inner)
                | Type::ArcMut(inner)
                | Type::Thread(inner)
                | Type::HashSet(inner)
                | Type::PList(inner)
                | Type::PVec(inner)
                | Type::PSet(inner)
                | Type::Array(inner, _)
                | Type::Range(inner) => walk(checker, inner, declared, false, span, kind),
                Type::HashMap(k, v) => {
                    walk(checker, k, declared, false, span, kind);
                    walk(checker, v, declared, false, span, kind);
                }
                Type::Generic { args, .. } => {
                    for arg in args {
                        walk(checker, arg, declared, false, span, kind);
                    }
                }
                Type::Assoc { base, .. } => walk(checker, base, declared, false, span, kind),
                _ => {}
            }
        }
        walk(self, ty, declared, false, span, kind);
    }

    pub(super) fn parse_function_type_params(
        &mut self,
        expression: &Expr,
    ) -> (Vec<String>, Vec<CheckedTypeParam>) {
        let mut lifetimes = Vec::new();
        let mut seen_lifetimes = HashSet::new();
        let mut type_params = Vec::new();
        let mut seen = HashSet::new();
        for parameter in expression.as_list().unwrap_or(&[]) {
            if let Some(lt) = parameter
                .as_symbol()
                .filter(|s| crate::types::is_lifetime_token(s))
            {
                if !type_params.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2046",
                            format!("lifetime parameter '{}' must precede type parameters", lt),
                            Some(parameter.span),
                        )
                        .help("write ('a T) instead of (T 'a)"),
                    );
                    continue;
                }
                if !crate::types::is_decl_lifetime_name(lt) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2046",
                            format!("invalid lifetime parameter name '{}'", lt),
                            Some(parameter.span),
                        )
                        .help("use names like 'a, 'b, or 'src ('static and '_ cannot be declared)"),
                    );
                    continue;
                }
                if !seen_lifetimes.insert(lt.to_owned()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2020",
                        format!("duplicate lifetime parameter '{}'", lt),
                        Some(parameter.span),
                    ));
                    continue;
                }
                lifetimes.push(lt.to_owned());
                continue;
            }
            // Entries are bare `T` or bounded `(T Trait ...)` forms.
            let (name, name_span, bound_exprs) = if let Some(name) = parameter.as_symbol() {
                (name.to_owned(), parameter.span, &[][..])
            } else if let Some(items) = parameter.as_list() {
                if items.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2019",
                        "type parameter bound form must not be empty",
                        Some(parameter.span),
                    ));
                    continue;
                }
                let Some(name) = items[0].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2019",
                            "type parameter bound form must start with the parameter name",
                            Some(items[0].span),
                        )
                        .expected("(T Clone PartialEq)"),
                    );
                    continue;
                };
                (name, items[0].span, &items[1..])
            } else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2019",
                    "type parameter must be a symbol or (Name Trait...) form",
                    Some(parameter.span),
                ));
                continue;
            };
            self.validate_type_param(&name, name_span, &mut seen);
            let bounds = self.parse_param_bounds(bound_exprs);
            type_params.push(CheckedTypeParam {
                name,
                span: name_span,
                bounds,
            });
        }
        (lifetimes, type_params)
    }

    /// Validate `(T Trait ...)` bound entries shared by function and data
    /// type parameters: symbols or `(rust "crate::Trait")`, UpperCamelCase
    /// optionally module-qualified, deduplicated per parameter.
    pub(super) fn parse_param_bounds(
        &mut self,
        bound_exprs: &[Expr],
    ) -> Vec<crate::typed::CheckedBound> {
        let mut bounds = Vec::new();
        let mut seen_bounds = HashSet::new();
        for bound_expr in bound_exprs {
            let mut external = false;
            let Some(bound_name) = (if let Some(items) = bound_expr.as_list()
                && items.len() == 2
                && items[0].as_symbol() == Some("rust")
            {
                let ExprKind::String(path) = &items[1].kind else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST2027",
                        "rust trait bound path must be a string literal",
                        Some(items[1].span),
                    ));
                    continue;
                };
                if !valid_rust_path(path) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2027",
                            format!("invalid Rust trait path '{}' in bound", path),
                            Some(items[1].span),
                        )
                        .expected("a '::'-separated Rust trait path such as \"bytemuck::Pod\""),
                    );
                    continue;
                }
                external = true;
                Some(path.clone())
            } else {
                bound_expr.as_symbol().map(str::to_owned)
            }) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2027",
                    "trait bound must be a symbol or (rust \"crate::Trait\")",
                    Some(bound_expr.span),
                ));
                continue;
            };
            let bound_shape_ok = if external {
                true
            } else if let Some((module, simple)) = bound_name.rsplit_once('/') {
                crate::types::is_module_name(module) && is_type_name(simple)
            } else {
                is_type_name(&bound_name)
            };
            if !bound_shape_ok {
                self.diagnostics.push(
                        Diagnostic::error(
                            "LST2027",
                            format!("invalid trait bound name '{}'", bound_name),
                            Some(bound_expr.span),
                        )
                        .help("trait bounds are UpperCamelCase names, optionally module-qualified; user-defined traits must be declared with deftrait"),
                    );
                continue;
            }
            if !seen_bounds.insert(bound_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2027",
                    format!("duplicate trait bound '{}'", bound_name),
                    Some(bound_expr.span),
                ));
                continue;
            }
            bounds.push(crate::typed::CheckedBound {
                name: bound_name,
                span: bound_expr.span,
                external,
            });
        }
        bounds
    }

    pub(super) fn parse_pub_use(&mut self, expression: &Expr, module: &str, imports: &[String]) {
        let Some(items) = expression.as_list() else {
            return;
        };
        if items.len() < 3 || items.len() > 4 || items[1].as_symbol() != Some("use") {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST6026",
                    "malformed re-export declaration",
                    Some(expression.span),
                )
                .expected("(pub use mod/item) or (pub use mod/item alias)"),
            );
            return;
        }
        let Some(target) = items[2].as_symbol() else {
            self.diagnostics.push(Diagnostic::error(
                "LST6026",
                "re-export target must be a module-qualified symbol (mod/item)",
                Some(items[2].span),
            ));
            return;
        };
        let Some((target_module, target_name)) = target.rsplit_once('/') else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST6026",
                    format!(
                        "re-export target '{}' must be module-qualified (mod/item)",
                        target
                    ),
                    Some(items[2].span),
                )
                .expected("(pub use mod/item)"),
            );
            return;
        };
        if !crate::types::is_module_name(target_module) {
            self.diagnostics.push(Diagnostic::error(
                "LST6026",
                format!("invalid module name '{}' in re-export", target_module),
                Some(items[2].span),
            ));
            return;
        }
        let alias = if items.len() == 4 {
            match items[3].as_symbol() {
                Some(a) if is_value_ident(a) || is_type_name(a) => a.to_owned(),
                _ => {
                    self.diagnostics.push(Diagnostic::error(
                        "LST6026",
                        "re-export alias must be a valid identifier",
                        Some(items[3].span),
                    ));
                    return;
                }
            }
        } else {
            target_name.to_owned()
        };
        self.pending_reexports.push(PendingReexport {
            module: module.to_owned(),
            imports: imports.to_vec(),
            target_module: target_module.to_owned(),
            target_name: target_name.to_owned(),
            alias,
            span: expression.span,
        });
    }

    pub(super) fn resolve_reexport(&self, key: &str) -> String {
        let mut current = key.to_owned();
        for _ in 0..16 {
            let Some(next) = self.reexports.get(&current) else {
                break;
            };
            if next == &current {
                break;
            }
            current = next.clone();
        }
        current
    }

    pub(super) fn check_reexport_type_imports(&mut self, ty: &Type, span: Span) -> bool {
        let mut ok = true;
        let mut check_name = |name: &str| {
            if let Some((module, _)) = name.rsplit_once('/')
                && module != self.current_module
                && !self.current_module.is_empty()
                && !self.current_imports.iter().any(|imp| imp == module)
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST6007",
                        format!("module '{}' is not declared in this file", module),
                        Some(span),
                    )
                    .help(format!("add (mod {}) at top level to reference it", module)),
                );
                ok = false;
            }
        };
        let mut stack = vec![ty];
        while let Some(cur) = stack.pop() {
            match cur {
                Type::Struct(name) => check_name(name),
                Type::Generic { name, args } | Type::LifetimeApp { name, args, .. } => {
                    check_name(name);
                    stack.extend(args.iter());
                }
                Type::Vec(inner)
                | Type::Array(inner, _)
                | Type::Rc(inner)
                | Type::RcMut(inner)
                | Type::Arc(inner)
                | Type::ArcMut(inner)
                | Type::Thread(inner)
                | Type::HashSet(inner)
                | Type::PList(inner)
                | Type::PVec(inner)
                | Type::PSet(inner)
                | Type::Iter(inner)
                | Type::Future(inner)
                | Type::Ref { inner, .. }
                | Type::Lifetime { inner, .. } => stack.push(inner),
                Type::HashMap(k, v) | Type::PMap(k, v) => {
                    stack.push(k);
                    stack.push(v);
                }
                Type::Fn { params, ret } => {
                    stack.extend(params.iter());
                    stack.push(ret);
                }
                _ => {}
            }
        }
        ok
    }

    pub(super) fn apply_reexports_to_type(&self, ty: &Type) -> Type {
        if self.reexports.is_empty() {
            return ty.clone();
        }
        match ty {
            Type::Struct(name) => Type::Struct(self.resolve_reexport(name)),
            Type::Generic { name, args } => Type::Generic {
                name: self.resolve_reexport(name),
                args: args
                    .iter()
                    .map(|a| self.apply_reexports_to_type(a))
                    .collect(),
            },
            Type::LifetimeApp {
                name,
                lifetimes,
                args,
            } => Type::LifetimeApp {
                name: self.resolve_reexport(name),
                lifetimes: lifetimes.clone(),
                args: args
                    .iter()
                    .map(|a| self.apply_reexports_to_type(a))
                    .collect(),
            },
            Type::Vec(inner) => Type::Vec(Box::new(self.apply_reexports_to_type(inner))),
            Type::Array(inner, len) => {
                Type::Array(Box::new(self.apply_reexports_to_type(inner)), *len)
            }
            Type::Tuple(elems) => Type::Tuple(
                elems
                    .iter()
                    .map(|e| self.apply_reexports_to_type(e))
                    .collect(),
            ),
            Type::Rc(inner) => Type::Rc(Box::new(self.apply_reexports_to_type(inner))),
            Type::RcMut(inner) => Type::RcMut(Box::new(self.apply_reexports_to_type(inner))),
            Type::Arc(inner) => Type::Arc(Box::new(self.apply_reexports_to_type(inner))),
            Type::ArcMut(inner) => Type::ArcMut(Box::new(self.apply_reexports_to_type(inner))),
            Type::Thread(inner) => Type::Thread(Box::new(self.apply_reexports_to_type(inner))),
            Type::HashSet(inner) => Type::HashSet(Box::new(self.apply_reexports_to_type(inner))),
            Type::PList(inner) => Type::PList(Box::new(self.apply_reexports_to_type(inner))),
            Type::PVec(inner) => Type::PVec(Box::new(self.apply_reexports_to_type(inner))),
            Type::PSet(inner) => Type::PSet(Box::new(self.apply_reexports_to_type(inner))),
            Type::Iter(inner) => Type::Iter(Box::new(self.apply_reexports_to_type(inner))),
            Type::Future(inner) => Type::Future(Box::new(self.apply_reexports_to_type(inner))),
            Type::HashMap(k, v) => Type::HashMap(
                Box::new(self.apply_reexports_to_type(k)),
                Box::new(self.apply_reexports_to_type(v)),
            ),
            Type::PMap(k, v) => Type::PMap(
                Box::new(self.apply_reexports_to_type(k)),
                Box::new(self.apply_reexports_to_type(v)),
            ),
            Type::Ref { mutable, inner } => Type::Ref {
                mutable: *mutable,
                inner: Box::new(self.apply_reexports_to_type(inner)),
            },
            Type::Lifetime { lifetime, inner } => Type::Lifetime {
                lifetime: lifetime.clone(),
                inner: Box::new(self.apply_reexports_to_type(inner)),
            },
            Type::Fn { params, ret } => Type::Fn {
                params: params
                    .iter()
                    .map(|p| self.apply_reexports_to_type(p))
                    .collect(),
                ret: Box::new(self.apply_reexports_to_type(ret)),
            },
            _ => ty.clone(),
        }
    }

    pub(super) fn resolve_reexports(&mut self) {
        let pending = std::mem::take(&mut self.pending_reexports);
        if pending.is_empty() {
            return;
        }
        let root = self.root_module.clone();
        // First pass: register raw edges so transitive chains resolve order-free.
        for item in &pending {
            if !item.imports.iter().any(|m| m == &item.target_module)
                && item.target_module != item.module
            {
                let mut diag = Diagnostic::error(
                    "LST6007",
                    format!(
                        "module '{}' is not declared in this file",
                        item.target_module
                    ),
                    Some(item.span),
                )
                .help(format!(
                    "add (mod {}) at top level before re-exporting from it",
                    item.target_module
                ));
                if let Some(p) = self.module_paths.get(&item.module) {
                    diag.file = Some(p.clone());
                }
                self.diagnostics.push(diag);
                continue;
            }
            let alias_key = canonical_key(&root, &item.module, &item.alias);
            let target_key = canonical_key(&root, &item.target_module, &item.target_name);
            self.reexports.insert(alias_key, target_key);
        }
        // Second pass: validate resolved targets and visibility, and record rust `pub use`.
        for item in pending {
            let alias_key = canonical_key(&root, &item.module, &item.alias);
            if !self.reexports.contains_key(&alias_key) {
                continue;
            }
            let raw_target = canonical_key(&root, &item.target_module, &item.target_name);
            let resolved = self.resolve_reexport(&raw_target);
            let (kind, public, target_module, target_name) =
                if let Some(sig) = self.functions.get(&resolved) {
                    (
                        crate::typed::ReexportKind::Function,
                        sig.public,
                        sig.module.clone(),
                        sig.name.clone(),
                    )
                } else if let Some(s) = self.structs.get(&resolved) {
                    (
                        crate::typed::ReexportKind::Type,
                        s.public,
                        s.module.clone(),
                        s.name.clone(),
                    )
                } else if let Some(e) = self.enums.get(&resolved) {
                    (
                        crate::typed::ReexportKind::Type,
                        e.public,
                        e.module.clone(),
                        e.name.clone(),
                    )
                } else if let Some(t) = self.traits.get(&resolved) {
                    (
                        crate::typed::ReexportKind::Trait,
                        t.public,
                        t.module.clone(),
                        t.name.clone(),
                    )
                } else {
                    let mut diag = Diagnostic::error(
                        "LST6026",
                        format!(
                            "cannot re-export unknown item '{}/{}'",
                            item.target_module, item.target_name
                        ),
                        Some(item.span),
                    );
                    if let Some(p) = self.module_paths.get(&item.module) {
                        diag.file = Some(p.clone());
                    }
                    self.diagnostics.push(diag);
                    self.reexports.remove(&alias_key);
                    continue;
                };
            if !public {
                let mut diag = Diagnostic::error(
                    "LST6008",
                    format!(
                        "cannot re-export private item '{}/{}'",
                        item.target_module, item.target_name
                    ),
                    Some(item.span),
                )
                .help("mark the item pub before re-exporting it");
                if let Some(p) = self.module_paths.get(&item.module) {
                    diag.file = Some(p.clone());
                }
                self.diagnostics.push(diag);
                self.reexports.remove(&alias_key);
                continue;
            }
            self.reexports.insert(alias_key, resolved);
            self.checked_reexports.push(crate::typed::CheckedReexport {
                module: item.module,
                alias: item.alias,
                target_module,
                target_name,
                kind,
                public: true,
            });
        }
    }

    pub(super) fn type_is_copy(&self, ty: &Type) -> bool {
        if ty.is_copy() {
            return true;
        }
        match ty {
            Type::Array(inner, _) => self.type_is_copy(inner),
            Type::Tuple(elems) => elems.iter().all(|e| self.type_is_copy(e)),
            Type::Struct(_) | Type::Generic { .. } | Type::LifetimeApp { .. } => {
                let stripped = ty.strip_lifetimes();
                let Some((name, args)) = stripped.named_parts() else {
                    return false;
                };
                let derives_copy =
                    self.structs
                        .get(name)
                        .is_some_and(|s| s.extra_derives.iter().any(|d| d == "Copy" || d == "Pod"))
                        || self.enums.get(name).is_some_and(|e| {
                            e.extra_derives.iter().any(|d| d == "Copy" || d == "Pod")
                        });
                derives_copy && args.iter().all(|arg| self.type_is_copy(arg))
            }
            _ => false,
        }
    }

    pub(super) fn parse_layout_attrs(
        &mut self,
        items: &[Expr],
        start: usize,
    ) -> (usize, Option<crate::typed::ReprKind>, Vec<String>) {
        let mut idx = start;
        let mut repr = None;
        let mut extra_derives = Vec::new();
        while idx < items.len() {
            let Some(parts) = items[idx].as_list() else {
                break;
            };
            let Some(head) = parts.first().and_then(Expr::as_symbol) else {
                break;
            };
            match head {
                "repr" => {
                    if parts.len() != 2 {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST2047",
                                "repr expects a single layout mode: (repr C) or (repr transparent)",
                                Some(items[idx].span),
                            )
                            .expected("(repr C) or (repr transparent)"),
                        );
                    } else {
                        match parts[1].as_symbol() {
                            Some("C") => repr = Some(crate::typed::ReprKind::C),
                            Some("transparent") => repr = Some(crate::typed::ReprKind::Transparent),
                            _ => self.diagnostics.push(
                                Diagnostic::error(
                                    "LST2047",
                                    "unsupported repr mode (expected 'C' or 'transparent')",
                                    Some(parts[1].span),
                                )
                                .expected("C or transparent"),
                            ),
                        }
                    }
                    idx += 1;
                }
                "derive" => {
                    if parts.len() < 2 {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2047",
                            "derive requires at least one trait name",
                            Some(items[idx].span),
                        ));
                    } else {
                        for item in &parts[1..] {
                            match item.as_symbol() {
                                Some(name @ ("Copy" | "Pod" | "Zeroable" | "Default")) => {
                                    if !extra_derives.iter().any(|d| d == name) {
                                        extra_derives.push(name.to_owned());
                                    }
                                }
                                _ => self.diagnostics.push(Diagnostic::error(
                                    "LST2047",
                                    "unsupported derive (expected Copy, Pod, Zeroable, or Default)",
                                    Some(item.span),
                                )),
                            }
                        }
                    }
                    idx += 1;
                }
                _ => break,
            }
        }
        (idx, repr, extra_derives)
    }

    pub(super) fn is_plain_data_type(
        &self,
        ty: &Type,
        allow_bool_char: bool,
        depth: usize,
    ) -> bool {
        if depth > 16 {
            return false;
        }
        match ty {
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
            | Type::F32
            | Type::F64 => true,
            Type::Bool | Type::Char => allow_bool_char,
            Type::Array(inner, _) => self.is_plain_data_type(inner, allow_bool_char, depth + 1),
            Type::Tuple(elems) => elems
                .iter()
                .all(|e| self.is_plain_data_type(e, allow_bool_char, depth + 1)),
            Type::Struct(name) => self.structs.get(name).is_some_and(|s| {
                s.repr.is_some()
                    && s.fields
                        .iter()
                        .all(|f| self.is_plain_data_type(&f.ty, allow_bool_char, depth + 1))
            }),
            _ => false,
        }
    }

    pub(super) fn validate_layout_attrs(&mut self) {
        let struct_keys: Vec<String> = self.structs.keys().cloned().collect();
        for key in struct_keys {
            let s = self.structs[&key].clone();
            if s.repr == Some(crate::typed::ReprKind::Transparent) && s.fields.len() != 1 {
                self.diagnostics.push(Diagnostic::error(
                    "LST2047",
                    format!(
                        "repr(transparent) struct '{}' must have exactly 1 field (found {})",
                        s.name,
                        s.fields.len()
                    ),
                    Some(s.span),
                ));
            }
            let has_pod = s.extra_derives.iter().any(|d| d == "Pod");
            let has_zero = s.extra_derives.iter().any(|d| d == "Zeroable");
            if has_pod || has_zero {
                if s.repr.is_none() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST2047",
                            format!(
                                "struct '{}' deriving Pod/Zeroable must declare (repr C) or (repr transparent)",
                                s.name
                            ),
                            Some(s.span),
                        )
                        .help("add (repr C) immediately after the struct name"),
                    );
                }
                let allow_bool_char = !has_pod;
                for field in &s.fields {
                    if !self.is_plain_data_type(&field.ty, allow_bool_char, 0) {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2047",
                            format!(
                                "field '{}' of type '{}' in struct '{}' is not valid for {}",
                                field.name,
                                field.ty,
                                s.name,
                                if has_pod { "Pod" } else { "Zeroable" }
                            ),
                            Some(field.span),
                        ));
                    }
                }
            }
        }
        let enum_keys: Vec<String> = self.enums.keys().cloned().collect();
        for key in enum_keys {
            let e = self.enums[&key].clone();
            if e.repr == Some(crate::typed::ReprKind::Transparent)
                && (e.variants.len() != 1 || e.variants[0].fields.len() != 1)
            {
                self.diagnostics.push(Diagnostic::error(
                    "LST2047",
                    format!(
                        "repr(transparent) enum '{}' must have exactly 1 single-field variant",
                        e.name
                    ),
                    Some(e.span),
                ));
            }
            if e.extra_derives
                .iter()
                .any(|d| d == "Pod" || d == "Zeroable")
            {
                self.diagnostics.push(Diagnostic::error(
                    "LST2047",
                    format!(
                        "enum '{}' cannot derive Pod/Zeroable directly; use a (repr C) struct for GPU buffers",
                        e.name
                    ),
                    Some(e.span),
                ));
            }
        }
    }

    pub(super) fn parse_struct(&mut self, expression: &Expr) -> Option<CheckedStruct> {
        let items = expression.as_list()?;
        if items.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "defstruct requires a name",
                    Some(expression.span),
                )
                .expected("(defstruct Name (field Type) ...)"),
            );
            return None;
        }
        let public = items[1].as_symbol() == Some("pub");
        let name_index = if public { 2 } else { 1 };
        if items.len() <= name_index {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "defstruct pub requires a name",
                    Some(expression.span),
                )
                .expected("(defstruct pub Name (field Type) ...)"),
            );
            return None;
        }
        let Some((name, name_span, lifetimes, type_params)) =
            self.parse_type_definition_name(&items[name_index], "struct")
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "struct name must be a symbol or (Name TypeParam...) form",
                    Some(items[1].span),
                )
                .expected("an UpperCamelCase struct name"),
            );
            return None;
        };
        let type_param_names = type_params
            .iter()
            .map(|param| param.name.clone())
            .collect::<Vec<_>>();
        if !is_type_name(&name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2007",
                    format!("struct name '{}' is not UpperCamelCase", name),
                    Some(items[1].span),
                )
                .help("use ASCII UpperCamelCase for types so generated Rust remains idiomatic and predictable"),
            );
        }

        let (fields_start, repr, extra_derives) = self.parse_layout_attrs(items, name_index + 1);
        let mut fields = Vec::new();
        let mut seen = HashSet::new();
        for field_expr in &items[fields_start..] {
            let Some(field_items) = field_expr.as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "struct field must be a (name Type) list",
                        Some(field_expr.span),
                    )
                    .expected("(field-name Type)"),
                );
                continue;
            };
            if field_items.len() != 2 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "struct field must contain exactly a name and a type",
                        Some(field_expr.span),
                    )
                    .expected("(field-name Type)")
                    .actual(format!("{} items", field_items.len())),
                );
                continue;
            }
            let Some(field_name) = field_items[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "struct field name must be a symbol",
                    Some(field_items[0].span),
                ));
                continue;
            };
            if !is_value_ident(&field_name) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2008",
                    format!("invalid field identifier '{}'", field_name),
                    Some(field_items[0].span),
                ));
            }
            if !seen.insert(field_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2009",
                    format!("duplicate field '{}'", field_name),
                    Some(field_items[0].span),
                ));
            }
            let ref_start = self.type_references.len();
            match parse_type_with_refs(&field_items[1], &mut self.type_references) {
                Ok(ty) => {
                    let ty = qualify_type_params(&ty, &type_param_names);
                    self.canonicalize_refs(ref_start, &type_param_names);
                    let root = self.root_module.clone();
                    let module = self.current_module.clone();
                    let ty = canonicalize_type(&ty, &root, &module);
                    self.validate_data_field_lifetimes(
                        &ty,
                        &lifetimes,
                        field_items[1].span,
                        "struct",
                    );

                    fields.push(CheckedField {
                        name: field_name,
                        ty,
                        span: field_expr.span,
                        name_span: field_items[0].span,
                    });
                }
                Err(diagnostic) => self.diagnostics.push(diagnostic),
            }
        }

        // Validate field types against bounded data-type instantiations with
        // the struct's own declared bounds as the capability context.
        let decl_bounds: HashMap<String, Vec<String>> = type_params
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
        let saved_bounds = std::mem::replace(&mut self.current_type_bounds, decl_bounds);
        for field in &fields {
            self.validate_instantiation_bounds(&field.ty, field.span);
        }
        self.current_type_bounds = saved_bounds;

        let mut used_type_params = Vec::new();
        for field in &fields {
            collect_type_param_names(&field.ty, &mut used_type_params);
        }
        for parameter in &type_params {
            if !used_type_params.iter().any(|name| name == &parameter.name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2023",
                        format!(
                            "type parameter '{}' is not used in struct '{}'",
                            parameter.name, name
                        ),
                        Some(parameter.span),
                    )
                    .help("remove the parameter or use it in at least one field; Rust rejects unused type parameters on structs"),
                );
            }
        }

        let mut used_lifetimes = Vec::new();
        for field in &fields {
            crate::types::collect_lifetime_names(&field.ty, &mut used_lifetimes);
        }
        for lt in &lifetimes {
            if !used_lifetimes.iter().any(|used| used == lt) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2023",
                        format!("lifetime parameter '{}' is not used in struct '{}'", lt, name),
                        Some(name_span),
                    )
                    .help("remove the lifetime parameter or use it in at least one field; Rust rejects unused lifetime parameters on structs"),
                );
            }
        }

        Some(CheckedStruct {
            name,
            name_span,
            module: self.current_module.clone(),
            public,
            repr,
            extra_derives,
            lifetimes,
            type_params,
            fields,
            opaque_path: None,
            span: expression.span,
        })
    }

    pub(super) fn parse_enum(&mut self, expression: &Expr) -> Option<CheckedEnum> {
        let items = expression.as_list()?;
        if items.len() < 3 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "defenum requires a name and at least one variant",
                    Some(expression.span),
                )
                .expected("(defenum Name (Variant Type...) ...)"),
            );
            return None;
        }
        let public = items[1].as_symbol() == Some("pub");
        let name_index = if public { 2 } else { 1 };
        if items.len() <= name_index {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "defenum pub requires a name",
                    Some(expression.span),
                )
                .expected("(defenum pub Name (Variant Type...) ...)"),
            );
            return None;
        }
        let Some((name, name_span, lifetimes, type_params)) =
            self.parse_type_definition_name(&items[name_index], "enum")
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2003",
                    "enum name must be a symbol or (Name TypeParam...) form",
                    Some(items[1].span),
                )
                .expected("an UpperCamelCase enum name"),
            );
            return None;
        };
        let type_param_names = type_params
            .iter()
            .map(|param| param.name.clone())
            .collect::<Vec<_>>();
        if !is_type_name(&name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2007",
                    format!("enum name '{}' is not UpperCamelCase", name),
                    Some(items[1].span),
                )
                .help("use ASCII UpperCamelCase for types so generated Rust remains idiomatic and predictable"),
            );
        }

        let (variants_start, repr, extra_derives) = self.parse_layout_attrs(items, name_index + 1);
        let mut variants = Vec::new();
        let mut seen = HashSet::new();
        for variant_expr in &items[variants_start..] {
            let Some(variant_items) = variant_expr.as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2003",
                        "enum variant must be a (Variant Type...) list",
                        Some(variant_expr.span),
                    )
                    .expected("(Variant Type...)"),
                );
                continue;
            };
            if variant_items.is_empty() {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "enum variant must not be empty",
                    Some(variant_expr.span),
                ));
                continue;
            }
            let Some(variant_name) = variant_items[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    "enum variant name must be a symbol",
                    Some(variant_items[0].span),
                ));
                continue;
            };
            if !is_type_name(&variant_name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2007",
                        format!("enum variant '{}' is not UpperCamelCase", variant_name),
                        Some(variant_items[0].span),
                    )
                    .help("use ASCII UpperCamelCase for variants because they become Rust enum variants"),
                );
            }
            if !seen.insert(variant_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2016",
                    format!("duplicate variant '{}'", variant_name),
                    Some(variant_items[0].span),
                ));
            }
            let mut fields = Vec::new();
            let mut saw_named = false;
            let mut saw_positional = false;
            let mut seen_field_names = HashSet::new();
            let is_type_head = |sym: &str| {
                matches!(
                    sym,
                    "vec"
                        | "ref"
                        | "mutref"
                        | "rc"
                        | "rc-mut"
                        | "arc"
                        | "arc-mut"
                        | "thread"
                        | "str"
                        | "fn"
                        | "hashmap"
                        | "hashset"
                        | "plist"
                        | "pvec"
                        | "pmap"
                        | "pset"
                        | "array"
                        | "tuple"
                        | "iter"
                        | "future"
                        | "assoc"
                )
            };
            for field_expr in &variant_items[1..] {
                if let Some(parts) = field_expr.as_list()
                    && parts.len() == 2
                    && let Some(field_name) = parts[0].as_symbol()
                    && is_value_ident(field_name)
                    && field_name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
                    && !is_type_head(field_name)
                {
                    saw_named = true;
                    if !seen_field_names.insert(field_name.to_owned()) {
                        self.diagnostics.push(Diagnostic::error(
                            "LST2009",
                            format!(
                                "duplicate field '{}' in variant '{}'",
                                field_name, variant_name
                            ),
                            Some(parts[0].span),
                        ));
                    }
                    let ref_start = self.type_references.len();
                    match parse_type_with_refs(&parts[1], &mut self.type_references) {
                        Ok(ty) => {
                            let ty = qualify_type_params(&ty, &type_param_names);
                            self.canonicalize_refs(ref_start, &type_param_names);
                            let root = self.root_module.clone();
                            let module = self.current_module.clone();
                            let ty = canonicalize_type(&ty, &root, &module);
                            self.validate_data_field_lifetimes(
                                &ty,
                                &lifetimes,
                                parts[1].span,
                                "enum variant",
                            );
                            fields.push(CheckedVariantField {
                                name: Some(field_name.to_owned()),
                                name_span: Some(parts[0].span),
                                ty,
                                span: field_expr.span,
                            });
                        }
                        Err(diagnostic) => self.diagnostics.push(diagnostic),
                    }
                    continue;
                }
                saw_positional = true;
                let ref_start = self.type_references.len();
                match parse_type_with_refs(field_expr, &mut self.type_references) {
                    Ok(ty) => {
                        let ty = qualify_type_params(&ty, &type_param_names);
                        self.canonicalize_refs(ref_start, &type_param_names);
                        let root = self.root_module.clone();
                        let module = self.current_module.clone();
                        let ty = canonicalize_type(&ty, &root, &module);
                        self.validate_data_field_lifetimes(
                            &ty,
                            &lifetimes,
                            field_expr.span,
                            "enum variant",
                        );
                        fields.push(CheckedVariantField {
                            name: None,
                            name_span: None,
                            ty,
                            span: field_expr.span,
                        });
                    }
                    Err(diagnostic) => self.diagnostics.push(diagnostic),
                }
            }
            if saw_named && saw_positional {
                self.diagnostics.push(Diagnostic::error(
                    "LST2003",
                    format!(
                        "variant '{}' cannot mix named (field Type) and positional fields",
                        variant_name
                    ),
                    Some(variant_expr.span),
                ));
            }
            variants.push(CheckedVariant {
                name: variant_name,
                fields,
                span: variant_expr.span,
                name_span: variant_items[0].span,
            });
        }

        // Same instantiation gate as structs, with the enum's own declared
        // bounds as the capability context.
        let decl_bounds: HashMap<String, Vec<String>> = type_params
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
        let saved_bounds = std::mem::replace(&mut self.current_type_bounds, decl_bounds);
        for variant in &variants {
            for field in &variant.fields {
                self.validate_instantiation_bounds(&field.ty, variant.span);
            }
        }
        self.current_type_bounds = saved_bounds;

        let mut used_type_params = Vec::new();
        for variant in &variants {
            for field in &variant.fields {
                collect_type_param_names(&field.ty, &mut used_type_params);
            }
        }
        for parameter in &type_params {
            if !used_type_params.iter().any(|name| name == &parameter.name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2023",
                        format!(
                            "type parameter '{}' is not used in enum '{}'",
                            parameter.name, name
                        ),
                        Some(parameter.span),
                    )
                    .help("remove the parameter or use it in at least one variant field; Rust rejects unused type parameters on enums"),
                );
            }
        }

        let mut used_lifetimes = Vec::new();
        for variant in &variants {
            for field in &variant.fields {
                crate::types::collect_lifetime_names(&field.ty, &mut used_lifetimes);
            }
        }
        for lt in &lifetimes {
            if !used_lifetimes.iter().any(|used| used == lt) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST2023",
                        format!("lifetime parameter '{}' is not used in enum '{}'", lt, name),
                        Some(name_span),
                    )
                    .help("remove the lifetime parameter or use it in at least one variant field; Rust rejects unused lifetime parameters on enums"),
                );
            }
        }

        Some(CheckedEnum {
            name,
            name_span,
            module: self.current_module.clone(),
            public,
            repr,
            extra_derives,
            lifetimes,
            type_params,
            variants,
            span: expression.span,
        })
    }
}
