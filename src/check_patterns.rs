use super::*;

/// Literal members matched by a pattern: singletons for plain literals,
/// every literal member of an or-pattern, and empty for anything else
/// (bindings, variants, ranges — none of which this analysis tracks).
fn literal_pattern_set(pattern: &TypedPattern) -> Vec<LiteralPatternValue> {
    match pattern {
        TypedPattern::Literal { value, .. } => vec![value.clone()],
        TypedPattern::Or { patterns, .. } => {
            let mut values = Vec::new();
            for inner in patterns {
                match inner {
                    TypedPattern::Literal { value, .. } => values.push(value.clone()),
                    _ => return Vec::new(),
                }
            }
            values
        }
        _ => Vec::new(),
    }
}

fn literal_pattern_display(value: &LiteralPatternValue) -> String {
    match value {
        LiteralPatternValue::Char(ch) => format!("'{ch}'"),
        LiteralPatternValue::Integer(raw) => raw.clone(),
        LiteralPatternValue::String(text) => format!("\"{text}\""),
        LiteralPatternValue::Bool(flag) => flag.to_string(),
    }
}

impl Checker {
    pub(super) fn check_match(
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
                    "match requires a scrutinee and at least one arm",
                    Some(expression.span),
                )
                .expected("(match value ((Variant pattern...) body ...) ... (_ body ...))"),
            );
            return TypedExpr::error(expression.span);
        }
        let scrutinee = self.check_expr(&args[0], env, None);
        // Match operates on enum values (optionally behind one reference) or
        // on scalar values directly: bool, str, and the integer types.
        // Floats are matchable scrutinees because bindings, wildcards, and
        // guards work over them; only float *literal* patterns are refused,
        // at the pattern level.
        fn is_scalar_matchable(ty: &Type) -> bool {
            matches!(
                ty,
                Type::Bool
                    | Type::Str
                    | Type::Char
                    | Type::I8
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
                    | Type::InferInt
                    | Type::F32
                    | Type::F64
                    | Type::InferFloat
            )
        }
        let mut cur_ty = scrutinee.ty.strip_lifetimes();
        let mut match_reference_mutability: Option<bool> = None;
        loop {
            match cur_ty {
                Type::Ref { mutable, inner } => {
                    match_reference_mutability = Some(match match_reference_mutability {
                        Some(prev) => prev && mutable,
                        None => mutable,
                    });
                    cur_ty = *inner;
                }
                Type::Rc(inner) => {
                    match_reference_mutability = Some(false);
                    cur_ty = *inner;
                }
                other => {
                    cur_ty = other;
                    break;
                }
            }
        }
        let scrutinee_pattern_type = match cur_ty {
            ty if ty.named_parts().is_some()
                || is_scalar_matchable(&ty)
                || matches!(ty, Type::Tuple(_) | Type::Array(_, _)) =>
            {
                ty
            }
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3025",
                        "match requires an enum, struct, tuple, array, or scalar value",
                        Some(args[0].span),
                    )
                    .actual(other.to_string())
                    .help("patterns match enum variants, structs, tuples, arrays, ranges, literals, bindings, and wildcards"),
                );
                return TypedExpr::error(expression.span);
            }
        };
        // Enum scrutinees resolve their definition for variant-directed
        // exhaustiveness reporting; structs, tuples, arrays, and scalars are
        // validated directly by their pattern checkers.
        let mut enum_def = None;
        if let Some((name, _)) = scrutinee_pattern_type
            .named_parts()
            .map(|(name, args)| (name.to_owned(), args.to_vec()))
        {
            if let Some(definition) = self.enums.get(&name).cloned() {
                enum_def = Some(definition);
            } else if !self.structs.contains_key(&name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3025",
                        format!("type '{}' cannot be matched", name),
                        Some(args[0].span),
                    )
                    .help("define the type with defenum or defstruct"),
                );
                return TypedExpr::error(expression.span);
            }
        }

        let mut arms = Vec::new();
        let mut saw_catchall = false;
        // Literal values already claimed by unguarded arms: a later arm
        // whose literals are all claimed can never fire, because the
        // unguarded arms always win first. Guarded occurrences neither claim
        // nor are dead on their own — a guard may fail — but even a guarded
        // arm is dead once earlier unguarded arms own all of its literals.
        // Or-patterns contribute every literal member; partially-overlapping
        // or-patterns stay silent (a documented limitation — only fully
        // shadowed arms are reported).
        let mut claimed_literals: Vec<LiteralPatternValue> = Vec::new();
        for arm_expr in &args[1..] {
            let Some(arm_items) = arm_expr.as_list() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "match arm must be a (pattern body...) list",
                        Some(arm_expr.span),
                    )
                    .expected("((Variant pattern...) body ...) or (_ body ...)"),
                );
                continue;
            };
            if arm_items.len() < 2 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "match arm requires a pattern and at least one body expression",
                        Some(arm_expr.span),
                    )
                    .expected("((Variant pattern...) body ...)"),
                );
                continue;
            }
            if saw_catchall {
                self.diagnostics.push(Diagnostic::error(
                    "LST3028",
                    "match arm is unreachable because a catch-all arm already appeared",
                    Some(arm_expr.span),
                ));
            }

            env.push_scope();
            let mut binding_names = HashSet::new();
            let pattern = self.check_pattern(
                &arm_items[0],
                &scrutinee_pattern_type,
                match_reference_mutability,
                &mut binding_names,
                env,
            );
            // A bare `when` symbol directly after the pattern introduces a
            // guard. It can never be a valid body expression, because bare
            // symbols in body position would be unknown variables, so the
            // keyword interpretation is unambiguous.
            let (guard, body_items) =
                if arm_items.len() >= 3 && arm_items[1].as_symbol() == Some("when") {
                    let mut guard = self.check_expr(&arm_items[2], env, Some(&Type::Bool));
                    self.require_bool(&mut guard);
                    (Some(guard), &arm_items[3..])
                } else {
                    (None, &arm_items[1..])
                };
            if guard.is_some() && body_items.is_empty() {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "guarded match arm requires at least one body expression",
                        Some(arm_expr.span),
                    )
                    .expected("(pattern when guard body ...)"),
                );
            }
            // Only unguarded catch-alls end reachability: a guarded catch-all
            // may not fire, so later arms remain reachable.
            if guard.is_none() && pattern.as_ref().is_some_and(TypedPattern::is_catch_all) {
                saw_catchall = true;
            }
            let body = self.check_sequence(body_items, env, expected, arm_expr.span);
            env.pop_scope();
            if let Some(pattern) = pattern {
                let arm_literals = literal_pattern_set(&pattern);
                if !arm_literals.is_empty()
                    && arm_literals
                        .iter()
                        .all(|value| claimed_literals.contains(value))
                {
                    let edit = crate::diagnostic::TextEdit {
                        start: arm_expr.span.start,
                        end: arm_expr.span.end,
                        replacement: String::new(),
                    };
                    self.diagnostics.push(
                        Diagnostic::warning(
                            "LST3503",
                            format!(
                                "duplicate literal match arm: earlier unguarded arms already cover {}",
                                arm_literals
                                    .iter()
                                    .map(literal_pattern_display)
                                    .collect::<Vec<_>>()
                                    .join(", "),
                            ),
                            Some(arm_expr.span),
                        )
                        .help("remove this arm or narrow the earlier arm with a guard")
                        .fix(crate::diagnostic::fix(
                            "remove-duplicate-match-arm",
                            "Remove the unreachable duplicate match arm",
                            crate::diagnostic::FixSafety::BehaviorPreserving,
                            vec![edit],
                        )),
                    );
                } else if guard.is_none() {
                    for value in arm_literals {
                        if !claimed_literals.contains(&value) {
                            claimed_literals.push(value);
                        }
                    }
                }
                arms.push(TypedMatchArm {
                    pattern,
                    guard,
                    body,
                    span: arm_expr.span,
                });
            }
        }

        let mut result_type: Option<Type> = None;
        for arm in &arms {
            result_type = Some(match result_type {
                None => arm.body.ty.clone(),
                Some(existing) => match unify(&existing, &arm.body.ty) {
                    Some(ty) => ty,
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3004",
                                "match arms have incompatible types",
                                Some(arm.span),
                            )
                            .expected(existing.to_string())
                            .actual(arm.body.ty.to_string())
                            .help("match is an expression in Lust, so every arm must agree"),
                        );
                        Type::Error
                    }
                },
            });
        }
        let mut unified = result_type.unwrap_or(Type::Error);
        if unified.is_infer_numeric()
            && let Some(expected) = expected
            && unify(&unified, expected).is_some()
        {
            unified = expected.clone();
        }
        for arm in &mut arms {
            force_type(&mut arm.body, &unified);
        }
        // As with if branches, function-typed arms must share one runtime
        // representation: box every unboxed arm body.
        if matches!(unified, Type::Fn { .. }) {
            for arm in &mut arms {
                box_coerce(
                    &mut arm.body,
                    env,
                    &mut self.stored_fn_params,
                    self.in_impl_method,
                    &mut self.diagnostics,
                );
            }
        }

        let no_errors_so_far = !self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error);
        if no_errors_so_far && !patterns_are_exhaustive(&arms, &scrutinee_pattern_type, &self.enums)
        {
            let missing = enum_def
                .as_ref()
                .map(|definition| {
                    let represented = arms
                        .iter()
                        .flat_map(|arm| represented_variants(&arm.pattern))
                        .collect::<HashSet<_>>();
                    definition
                        .variants
                        .iter()
                        .filter(|variant| !represented.contains(&variant.name))
                        .map(|variant| variant.name.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let witness = missing_pattern_witness(&arms, &scrutinee_pattern_type, &self.enums);
            let mut message = if missing.is_empty() {
                "non-exhaustive match; nested patterns do not cover every value".to_owned()
            } else {
                format!(
                    "non-exhaustive match; missing variant(s): {}",
                    missing.join(", ")
                )
            };
            if let Some(witness) = witness {
                message.push_str(&format!("; for example, no arm covers {}", witness));
            }
            self.diagnostics.push(
                Diagnostic::error("LST3029", message, Some(expression.span)).help(
                    "cover every variant, complete nested coverage, or add a final (_ ...) arm",
                ),
            );
        }

        TypedExpr {
            kind: TypedExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            ty: unified,
            span: expression.span,
        }
    }

    pub(super) fn check_pattern(
        &mut self,
        pattern_expr: &Expr,
        expected_type: &Type,
        reference_mutability: Option<bool>,
        binding_names: &mut HashSet<String>,
        env: &mut Env,
    ) -> Option<TypedPattern> {
        if let Some(name) = pattern_expr.as_symbol().map(str::to_owned) {
            if name == "_" {
                return Some(TypedPattern::Wildcard {
                    span: pattern_expr.span,
                });
            }
            if !is_value_ident(&name) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2008",
                    format!("invalid match binding identifier '{}'", name),
                    Some(pattern_expr.span),
                ));
            }
            if !binding_names.insert(name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST2010",
                    format!("duplicate match binding '{}'", name),
                    Some(pattern_expr.span),
                ));
            }
            let ty = match reference_mutability {
                Some(mutable) if *expected_type != Type::Error => Type::Ref {
                    mutable,
                    inner: Box::new(expected_type.clone()),
                },
                _ => expected_type.clone(),
            };
            let var_id = self.alloc_var_id();
            env.insert(
                name.clone(),
                VarInfo {
                    var_id,
                    ty: ty.clone(),
                    mutable: false,
                    decl_name_span: None,
                    // variant fields live in storage representation
                    fn_boxed: matches!(ty, Type::Fn { .. }),
                    fn_generic_param: None,
                    local_fn: None,
                    fn_static: false,
                },
            );
            return Some(TypedPattern::Binding(TypedPatternBinding {
                name,
                var_id,
                ty,
                span: pattern_expr.span,
            }));
        }

        // Literal patterns: integers, strings, and booleans match by value.
        // Floats are refused honestly because their equality semantics
        // surprise in pattern position.
        match &pattern_expr.kind {
            crate::ast::ExprKind::Integer(literal) => {
                let valid = matches!(
                    expected_type,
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
                        | Type::InferInt
                );
                if !valid && *expected_type != Type::Error {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "integer literal pattern does not match the scrutinee type",
                            Some(pattern_expr.span),
                        )
                        .expected(expected_type.to_string())
                        .actual("integer"),
                    );
                }
                return Some(TypedPattern::Literal {
                    value: LiteralPatternValue::Integer(literal.clone()),
                    ty: expected_type.clone(),
                    span: pattern_expr.span,
                });
            }
            crate::ast::ExprKind::String(literal) => {
                if *expected_type != Type::Str && *expected_type != Type::Error {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "string literal pattern does not match the scrutinee type",
                            Some(pattern_expr.span),
                        )
                        .expected(expected_type.to_string())
                        .actual("str"),
                    );
                }
                return Some(TypedPattern::Literal {
                    value: LiteralPatternValue::String(literal.clone()),
                    ty: Type::Str,
                    span: pattern_expr.span,
                });
            }
            crate::ast::ExprKind::Char(value) => {
                if *expected_type != Type::Char && *expected_type != Type::Error {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "char literal pattern does not match the scrutinee type",
                            Some(pattern_expr.span),
                        )
                        .expected(expected_type.to_string())
                        .actual("char"),
                    );
                }
                return Some(TypedPattern::Literal {
                    value: LiteralPatternValue::Char(*value),
                    ty: Type::Char,
                    span: pattern_expr.span,
                });
            }
            crate::ast::ExprKind::Bool(value) => {
                if *expected_type != Type::Bool && *expected_type != Type::Error {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST3004",
                            "boolean literal pattern does not match the scrutinee type",
                            Some(pattern_expr.span),
                        )
                        .expected(expected_type.to_string())
                        .actual("bool"),
                    );
                }
                return Some(TypedPattern::Literal {
                    value: LiteralPatternValue::Bool(*value),
                    ty: Type::Bool,
                    span: pattern_expr.span,
                });
            }
            crate::ast::ExprKind::Float(_) => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3032",
                        "float literal patterns are not supported",
                        Some(pattern_expr.span),
                    )
                    .help("compare floats with explicit tolerance checks in a guard instead"),
                );
                return None;
            }
            _ => {}
        }

        let Some(items) = pattern_expr.as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3031",
                    "unsupported match pattern",
                    Some(pattern_expr.span),
                )
                .expected("a binding, _, literal, (or pattern ...), or (Variant pattern...)"),
            );
            return None;
        };
        if items.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "match pattern must not be empty",
                Some(pattern_expr.span),
            ));
            return None;
        }
        let Some(head_name) = items[0].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "match variant pattern must begin with a symbol",
                Some(items[0].span),
            ));
            return None;
        };

        // Or-patterns: alternatives are checked independently, and every
        // alternative must bind the same names so the arm body sees a
        // consistent environment regardless of which matched.
        if head_name == "or" {
            if items.len() < 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        "or-patterns require at least two alternatives",
                        Some(pattern_expr.span),
                    )
                    .expected("(or pattern pattern ...)"),
                );
                return None;
            }
            let mut alternatives = Vec::new();
            let mut expected_bindings: Option<Vec<String>> = None;
            for alternative_expr in &items[1..] {
                let mut alternative_names = HashSet::new();
                let alternative = if expected_bindings.is_none() {
                    // The first alternative binds directly into the shared
                    // scope; later alternatives validate against it.
                    self.check_pattern(
                        alternative_expr,
                        expected_type,
                        reference_mutability,
                        &mut alternative_names,
                        env,
                    )
                } else {
                    env.push_scope();
                    let alternative = self.check_pattern(
                        alternative_expr,
                        expected_type,
                        reference_mutability,
                        &mut alternative_names,
                        env,
                    );
                    env.pop_scope();
                    alternative
                };
                let mut names = alternative_names.iter().cloned().collect::<Vec<_>>();
                names.sort();
                if let Some(expected) = &expected_bindings {
                    if names != *expected {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "LST3033",
                                "or-pattern alternatives must bind the same names",
                                Some(alternative_expr.span),
                            )
                            .expected(expected.join(", "))
                            .actual(names.join(", ")),
                        );
                    }
                } else {
                    expected_bindings = Some(names);
                }
                binding_names.extend(alternative_names);
                if let Some(alternative) = alternative {
                    alternatives.push(alternative);
                } else {
                    alternatives.push(TypedPattern::Wildcard {
                        span: alternative_expr.span,
                    });
                }
            }
            return Some(TypedPattern::Or {
                patterns: alternatives,
                span: pattern_expr.span,
            });
        }

        // Range patterns: `(range lo hi)` (exclusive) or `(range= lo hi)`
        // (inclusive) over integer or char literals.
        if head_name == "range" || head_name == "range=" {
            let inclusive = head_name == "range=";
            if items.len() != 3 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3003",
                        format!("{} pattern requires start and end literals", head_name),
                        Some(pattern_expr.span),
                    )
                    .expected(format!("({} lo hi)", head_name)),
                );
                return None;
            }
            let parse_bound = |expr: &Expr, expected_ty: &Type| -> Option<LiteralPatternValue> {
                match &expr.kind {
                    crate::ast::ExprKind::Integer(raw)
                        if expected_ty.is_integer()
                            || matches!(expected_ty, Type::InferInt | Type::Error) =>
                    {
                        Some(LiteralPatternValue::Integer(raw.clone()))
                    }
                    crate::ast::ExprKind::Char(ch)
                        if matches!(expected_ty, Type::Char | Type::Error) =>
                    {
                        Some(LiteralPatternValue::Char(*ch))
                    }
                    _ => None,
                }
            };
            let (Some(start), Some(end)) = (
                parse_bound(&items[1], expected_type),
                parse_bound(&items[2], expected_type),
            ) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3031",
                    format!(
                        "{} pattern bounds must be integer or char literals matching {}",
                        head_name, expected_type
                    ),
                    Some(pattern_expr.span),
                ));
                return None;
            };
            return Some(TypedPattern::Range {
                start,
                end,
                inclusive,
                ty: expected_type.clone(),
                span: pattern_expr.span,
            });
        }

        // Tuple patterns: `(tuple pat1 pat2 ...)`.
        if head_name == "tuple" {
            let Type::Tuple(elem_tys) = expected_type else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3031",
                        "tuple pattern requires a tuple-typed value",
                        Some(pattern_expr.span),
                    )
                    .actual(expected_type.to_string()),
                );
                return None;
            };
            if items.len() - 1 != elem_tys.len() {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    format!(
                        "tuple pattern expects {} element(s), received {}",
                        elem_tys.len(),
                        items.len() - 1
                    ),
                    Some(pattern_expr.span),
                ));
                return None;
            }
            let mut elements = Vec::with_capacity(elem_tys.len());
            for (elem_expr, elem_ty) in items[1..].iter().zip(elem_tys.iter()) {
                let pat = self
                    .check_pattern(elem_expr, elem_ty, reference_mutability, binding_names, env)
                    .unwrap_or(TypedPattern::Wildcard {
                        span: elem_expr.span,
                    });
                elements.push(pat);
            }
            return Some(TypedPattern::Tuple {
                elements,
                span: pattern_expr.span,
            });
        }

        // Fixed-size array patterns: `(array pat1 pat2 ...)`.
        if head_name == "array" {
            let Type::Array(elem_ty, arr_len) = expected_type else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3031",
                        "array pattern requires a fixed-size array value",
                        Some(pattern_expr.span),
                    )
                    .actual(expected_type.to_string()),
                );
                return None;
            };
            if items.len() - 1 != *arr_len {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    format!(
                        "array pattern expects {} element(s), received {}",
                        arr_len,
                        items.len() - 1
                    ),
                    Some(pattern_expr.span),
                ));
                return None;
            }
            let mut elements = Vec::with_capacity(*arr_len);
            for elem_expr in &items[1..] {
                let pat = self
                    .check_pattern(elem_expr, elem_ty, reference_mutability, binding_names, env)
                    .unwrap_or(TypedPattern::Wildcard {
                        span: elem_expr.span,
                    });
                elements.push(pat);
            }
            return Some(TypedPattern::Array {
                elements,
                span: pattern_expr.span,
            });
        }

        // Struct patterns: `(StructName field1 (field2 nested-pat) ..)`.
        if let Some((pattern_struct_name, pattern_type_args)) = expected_type
            .named_parts()
            .map(|(name, args)| (name.to_owned(), args.to_vec()))
            && let Some(struct_def) = self.structs.get(&pattern_struct_name).cloned()
        {
            let expected_key = canonical_key(&self.root_module, &self.current_module, &head_name);
            let resolved_head = self.resolve_reexport(&expected_key);
            if resolved_head != pattern_struct_name && head_name != struct_def.name {
                self.diagnostics.push(Diagnostic::error(
                    "LST3004",
                    format!(
                        "struct pattern '{}' does not match value of type '{}'",
                        head_name, pattern_struct_name
                    ),
                    Some(items[0].span),
                ));
                return None;
            }
            if struct_def.opaque_path.is_some() {
                self.diagnostics.push(Diagnostic::error(
                    "LST2050",
                    format!(
                        "'{}' is an opaque type and cannot be destructured",
                        pattern_struct_name
                    ),
                    Some(pattern_expr.span),
                ));
                return None;
            }
            let substitutions =
                instantiate_type_arguments(&struct_def.type_params, &pattern_type_args);
            let mut seen_fields = HashSet::new();
            let mut fields = Vec::new();
            let mut rest = false;
            for entry in &items[1..] {
                if entry.is_symbol("..") {
                    rest = true;
                    continue;
                }
                let (field_name, field_span, nested_expr) = if let Some(sym) = entry.as_symbol() {
                    (sym.to_owned(), entry.span, entry)
                } else if let Some(pair) = entry.as_list()
                    && pair.len() == 2
                    && let Some(sym) = pair[0].as_symbol()
                {
                    (sym.to_owned(), pair[0].span, &pair[1])
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct match field must be a field name, (field pattern), or ..",
                        Some(entry.span),
                    ));
                    continue;
                };
                if !seen_fields.insert(field_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3007",
                        format!("duplicate field '{}' in struct pattern", field_name),
                        Some(field_span),
                    ));
                    continue;
                }
                let Some(field_def) = struct_def.fields.iter().find(|f| f.name == field_name)
                else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3006",
                        format!(
                            "struct '{}' has no field '{}'",
                            pattern_struct_name, field_name
                        ),
                        Some(field_span),
                    ));
                    continue;
                };
                self.member_references.push(MemberReference {
                    kind: MemberReferenceKind::Field,
                    name: field_name.clone(),
                    owner_type: pattern_struct_name.clone(),
                    span: field_span,
                    module: self.current_module.clone(),
                });
                let field_ty = substitute_type(&field_def.ty, &substitutions);
                let pat = self
                    .check_pattern(
                        nested_expr,
                        &field_ty,
                        reference_mutability,
                        binding_names,
                        env,
                    )
                    .unwrap_or(TypedPattern::Wildcard {
                        span: nested_expr.span,
                    });
                fields.push((field_name, pat));
            }
            if !rest {
                for field_def in &struct_def.fields {
                    if !seen_fields.contains(&field_def.name) {
                        self.diagnostics.push(Diagnostic::error(
                            "LST3008",
                            format!(
                                "missing field '{}' in struct pattern (or add ..)",
                                field_def.name
                            ),
                            Some(pattern_expr.span),
                        ));
                    }
                }
            }
            return Some(TypedPattern::Struct {
                struct_name: pattern_struct_name,
                fields,
                rest,
                span: pattern_expr.span,
            });
        }

        let variant_name = head_name;
        let Some((pattern_enum_name, pattern_type_args)) = expected_type
            .named_parts()
            .map(|(name, args)| (name.to_owned(), args.to_vec()))
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3031",
                    "constructor patterns require an enum-typed value",
                    Some(pattern_expr.span),
                )
                .actual(expected_type.to_string()),
            );
            return None;
        };
        let Some(pattern_enum) = self.enums.get(&pattern_enum_name).cloned() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3031",
                    format!("type '{}' is not an enum", pattern_enum_name),
                    Some(pattern_expr.span),
                )
                .help("only enum constructors can appear in constructor patterns"),
            );
            return None;
        };
        let Some(variant) = pattern_enum
            .variants
            .iter()
            .find(|variant| variant.name == variant_name)
            .cloned()
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3026",
                    format!(
                        "enum '{}' has no variant '{}'",
                        pattern_enum_name, variant_name
                    ),
                    Some(items[0].span),
                )
                .help("variant names are UpperCamelCase and scoped by the type being matched"),
            );
            return None;
        };

        let substitutions =
            instantiate_type_arguments(&pattern_enum.type_params, &pattern_type_args);
        if variant.is_struct_variant() {
            let mut seen_fields = HashSet::new();
            let mut fields = Vec::new();
            let mut named_fields = Vec::new();
            let mut rest = false;
            for entry in &items[1..] {
                if entry.is_symbol("..") {
                    rest = true;
                    continue;
                }
                let (field_name, field_span, nested_expr) = if let Some(sym) = entry.as_symbol() {
                    (sym.to_owned(), entry.span, entry)
                } else if let Some(pair) = entry.as_list()
                    && pair.len() == 2
                    && let Some(sym) = pair[0].as_symbol()
                {
                    (sym.to_owned(), pair[0].span, &pair[1])
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant pattern field must be a field name, (field pattern), or ..",
                        Some(entry.span),
                    ));
                    continue;
                };
                if !seen_fields.insert(field_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3007",
                        format!(
                            "duplicate field '{}' in variant pattern '{}'",
                            field_name, variant_name
                        ),
                        Some(field_span),
                    ));
                    continue;
                }
                let Some(field_def) = variant
                    .fields
                    .iter()
                    .find(|f| f.name.as_deref() == Some(field_name.as_str()))
                else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3006",
                        format!("variant '{}' has no field '{}'", variant_name, field_name),
                        Some(field_span),
                    ));
                    continue;
                };
                self.member_references.push(MemberReference {
                    kind: MemberReferenceKind::Field,
                    name: field_name.clone(),
                    owner_type: format!("{}::{}", pattern_enum_name, variant_name),
                    span: field_span,
                    module: self.current_module.clone(),
                });
                let nested_type = substitute_type(&field_def.ty, &substitutions);
                let nested = self
                    .check_pattern(
                        nested_expr,
                        &nested_type,
                        reference_mutability,
                        binding_names,
                        env,
                    )
                    .unwrap_or(TypedPattern::Wildcard {
                        span: nested_expr.span,
                    });
                named_fields.push(field_name);
                fields.push(nested);
            }
            if !rest {
                for field_def in &variant.fields {
                    if let Some(fname) = &field_def.name
                        && !seen_fields.contains(fname)
                    {
                        self.diagnostics.push(Diagnostic::error(
                            "LST3008",
                            format!(
                                "missing field '{}' in variant pattern '{}' (or add ..)",
                                fname, variant_name
                            ),
                            Some(pattern_expr.span),
                        ));
                    }
                }
            }
            self.member_references.push(MemberReference {
                kind: MemberReferenceKind::Variant,
                name: variant_name.clone(),
                owner_type: pattern_enum_name.clone(),
                span: items[0].span,
                module: self.current_module.clone(),
            });
            return Some(TypedPattern::Variant {
                enum_name: pattern_enum_name,
                variant: variant_name,
                fields,
                named_fields,
                rest,
                span: pattern_expr.span,
            });
        }
        let pattern_count = items.len() - 1;
        if pattern_count != variant.fields.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "variant '{}' expects {} nested pattern(s) but received {}",
                        variant_name,
                        variant.fields.len(),
                        pattern_count
                    ),
                    Some(pattern_expr.span),
                )
                .expected(variant.fields.len().to_string())
                .actual(pattern_count.to_string()),
            );
        }

        let mut fields = Vec::new();
        for (field_index, nested_expr) in items[1..].iter().enumerate() {
            let nested_type = variant
                .fields
                .get(field_index)
                .map(|field| substitute_type(&field.ty, &substitutions))
                .unwrap_or(Type::Error);
            if let Some(nested) = self.check_pattern(
                nested_expr,
                &nested_type,
                reference_mutability,
                binding_names,
                env,
            ) {
                fields.push(nested);
            } else {
                fields.push(TypedPattern::Wildcard {
                    span: nested_expr.span,
                });
            }
        }
        self.member_references.push(MemberReference {
            kind: MemberReferenceKind::Variant,
            name: variant_name.clone(),
            owner_type: pattern_enum_name.clone(),
            span: items[0].span,
            module: self.current_module.clone(),
        });
        Some(TypedPattern::Variant {
            enum_name: pattern_enum_name.clone(),
            variant: variant_name,
            fields,
            named_fields: Vec::new(),
            rest: false,
            span: pattern_expr.span,
        })
    }

    pub(super) fn check_tuple_literal(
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
                    "tuple requires at least two elements",
                    Some(expression.span),
                )
                .expected("(tuple a b ...)"),
            );
            return TypedExpr::error(expression.span);
        }
        let expected_elems = match expected.map(Type::strip_lifetimes) {
            Some(Type::Tuple(elems)) if elems.len() == args.len() => Some(elems),
            _ => None,
        };
        let mut checked = Vec::with_capacity(args.len());
        let mut elem_tys = Vec::with_capacity(args.len());
        for (i, arg) in args.iter().enumerate() {
            let hint = expected_elems.as_ref().map(|e| &e[i]);
            let mut value = self.check_expr(arg, env, hint);
            if let Some(target_ty) = hint {
                unify_or_report(
                    &mut self.diagnostics,
                    &value.ty,
                    target_ty,
                    arg.span,
                    "tuple element",
                );
                force_type(&mut value, target_ty);
            }
            default_inference(&mut value);
            elem_tys.push(value.ty.clone());
            checked.push(value);
        }
        TypedExpr {
            kind: TypedExprKind::TupleLiteral(checked),
            ty: Type::Tuple(elem_tys),
            span: expression.span,
        }
    }

    pub(super) fn check_tuple_get(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "tuple-get", 2, args.len());
        }
        let tuple = self.check_expr(&args[0], env, None);
        let peeled = peel_references(&tuple.ty);
        let Type::Tuple(elems) = peeled else {
            if !matches!(tuple.ty, Type::Error) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3004",
                        "tuple-get requires a tuple value or reference",
                        Some(args[0].span),
                    )
                    .actual(tuple.ty.to_string()),
                );
            }
            return TypedExpr::error(expression.span);
        };
        let idx = match &args[1].kind {
            ExprKind::Integer(raw) => raw.replace('_', "").parse::<usize>().ok(),
            _ => None,
        };
        let Some(index) = idx else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "tuple-get index must be a non-negative integer literal",
                Some(args[1].span),
            ));
            return TypedExpr::error(expression.span);
        };
        let Some(elem_ty) = elems.get(index).cloned() else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                format!(
                    "tuple index {} out of range for {}-element tuple",
                    index,
                    elems.len()
                ),
                Some(args[1].span),
            ));
            return TypedExpr::error(expression.span);
        };
        TypedExpr {
            kind: TypedExprKind::TupleGet {
                tuple: Box::new(tuple),
                index,
            },
            ty: elem_ty,
            span: expression.span,
        }
    }

    pub(super) fn check_make(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        if args.len() < 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "make requires a struct type and fields",
                    Some(expression.span),
                )
                .expected("(make Type [(.. base)] (field value) ...)"),
            );
            return TypedExpr::error(expression.span);
        }
        let struct_type = match self.parse_scoped_type(&args[0]) {
            Ok(ty) if ty.named_parts().is_some() => ty,
            Ok(other) => {
                self.diagnostics.push(
                    Diagnostic::error("LST3004", "make requires a struct type", Some(args[0].span))
                        .actual(other.to_string()),
                );
                return TypedExpr::error(expression.span);
            }
            Err(diagnostic) => {
                self.diagnostics.push(diagnostic);
                return TypedExpr::error(expression.span);
            }
        };
        let Some((struct_name, type_args)) = struct_type
            .named_parts()
            .map(|(name, args)| (name.to_owned(), args.to_vec()))
        else {
            return TypedExpr::error(expression.span);
        };
        if self.enums.contains_key(&struct_name) {
            return self.check_make_enum(expression, args, env, &struct_type);
        }
        let Some(struct_def) = self.structs.get(&struct_name).cloned() else {
            return TypedExpr::error(expression.span);
        };
        if struct_def.opaque_path.is_some() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST2050",
                    format!(
                        "'{}' is an opaque type and cannot be constructed with make",
                        struct_name
                    ),
                    Some(expression.span),
                )
                .help("opaque types are defined externally; obtain values through functions"),
            );
            return TypedExpr::error(expression.span);
        }
        let substitutions = instantiate_type_arguments(&struct_def.type_params, &type_args);
        let expected_fields: HashMap<String, Type> = struct_def
            .fields
            .iter()
            .map(|field| {
                (
                    field.name.clone(),
                    substitute_type(&field.ty, &substitutions),
                )
            })
            .collect();
        let mut seen = HashSet::new();
        let mut fields = Vec::new();
        let mut base: Option<Box<TypedExpr>> = None;
        for field_init in &args[1..] {
            let Some(parts) = field_init.as_list() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "struct initializer field must be (name value) or (.. base)",
                    Some(field_init.span),
                ));
                continue;
            };
            if parts.len() != 2 {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "struct initializer field must contain exactly a name and value",
                    Some(field_init.span),
                ));
                continue;
            }
            let Some(field_name) = parts[0].as_symbol().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3003",
                    "struct initializer field name must be a symbol",
                    Some(parts[0].span),
                ));
                continue;
            };
            if field_name == ".." {
                if base.is_some() {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3007",
                        "duplicate struct update base (.. expr)",
                        Some(field_init.span),
                    ));
                    continue;
                }
                let mut base_expr = self.check_expr(&parts[1], env, Some(&struct_type));
                unify_or_report(
                    &mut self.diagnostics,
                    &base_expr.ty,
                    &struct_type,
                    parts[1].span,
                    "struct update base",
                );
                default_inference(&mut base_expr);
                base = Some(Box::new(base_expr));
                continue;
            }
            if !seen.insert(field_name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    "LST3007",
                    format!("duplicate initializer for field '{}'", field_name),
                    Some(parts[0].span),
                ));
            }
            let Some(field_type) = expected_fields.get(&field_name).cloned() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST3006",
                    format!("struct '{}' has no field '{}'", struct_name, field_name),
                    Some(parts[0].span),
                ));
                continue;
            };
            self.member_references.push(MemberReference {
                kind: MemberReferenceKind::Field,
                name: field_name.clone(),
                owner_type: struct_name.clone(),
                span: parts[0].span,
                module: self.current_module.clone(),
            });
            let mut value = self.check_expr(&parts[1], env, Some(&field_type));
            unify_or_report(
                &mut self.diagnostics,
                &value.ty,
                &field_type,
                parts[1].span,
                "struct field",
            );
            force_type(&mut value, &field_type);
            default_inference(&mut value);
            box_coerce(
                &mut value,
                env,
                &mut self.stored_fn_params,
                self.in_impl_method,
                &mut self.diagnostics,
            );
            fields.push((field_name, value));
        }
        if base.is_none() {
            for required in expected_fields.keys() {
                if !seen.contains(required) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3008",
                        format!("missing initializer for field '{}'", required),
                        Some(expression.span),
                    ));
                }
            }
        }
        TypedExpr {
            kind: TypedExprKind::Make {
                struct_name: struct_name.clone(),
                type_args,
                fields,
                base,
            },
            ty: struct_type,
            span: expression.span,
        }
    }

    /// Variant constructor shorthand: `(Variant payload ...)` in callee
    /// position constructs the enum without a make form. Resolution mirrors
    /// unqualified type-name visibility — the current module's own enums
    /// plus bare-in-root (including the prelude Result) — and inference
    /// mirrors generic function calls: payloads are checked without an
    /// expected type, type parameters are solved structurally from payload
    /// types, remaining parameters are filled from the expected-type
    /// context, and anything still unsolved is an error pointing at make.
    /// Returns None when the head names no visible variant, so callers can
    /// fall through to their own resolution errors.
    pub(super) fn check_variant_shorthand(
        &mut self,
        expression: &Expr,
        payload_exprs: &[Expr],
        env: &mut Env,
        variant_name: &str,
        name_span: Span,
        expected: Option<&Type>,
    ) -> Option<TypedExpr> {
        if !is_type_name(variant_name) {
            return None;
        }
        let current_module = self.current_module.clone();
        let root_module = self.root_module.clone();
        let visible = |key: &str| -> bool {
            match key.rsplit_once('/') {
                Some((module, _)) => module == current_module,
                None => {
                    PRELUDE_TYPE_NAMES.contains(&key)
                        || current_module.is_empty()
                        || current_module == root_module
                }
            }
        };
        let mut candidates: Vec<(String, crate::typed::CheckedEnum)> = self
            .enums
            .iter()
            .filter(|(key, _)| visible(key))
            .filter(|(_, enum_def)| {
                enum_def
                    .variants
                    .iter()
                    .any(|variant| variant.name == variant_name)
            })
            .map(|(key, enum_def)| (key.clone(), enum_def.clone()))
            .collect();
        candidates.sort_by(|left, right| left.0.cmp(&right.0));
        if candidates.is_empty() {
            // A variant that exists but is not visible unqualified — owned
            // by another module — deserves a precise error rather than the
            // generic unknown-function fallback the caller would produce.
            let hidden: Vec<String> = self
                .enums
                .iter()
                .filter(|(_, enum_def)| {
                    enum_def
                        .variants
                        .iter()
                        .any(|variant| variant.name == variant_name)
                })
                .map(|(key, _)| key.clone())
                .collect();
            if hidden.is_empty() {
                return None;
            }
            let qualified = hidden
                .iter()
                .map(|key| format!("(make {} ({} ...))", key, variant_name))
                .collect::<Vec<_>>()
                .join(" or ");
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3040",
                    format!(
                        "variant constructor '{}' is not visible unqualified here",
                        variant_name
                    ),
                    Some(name_span),
                )
                .help(format!(
                    "construct through the qualified type: {}",
                    qualified
                )),
            );
            return Some(TypedExpr::error(expression.span));
        }
        // When several visible enums carry the variant, an expected type
        // naming one of them disambiguates — exactly how a human reader
        // resolves the same constructor. Anything else is a honest error.
        let (enum_key, enum_def) = if candidates.len() == 1 {
            candidates.into_iter().next().unwrap()
        } else {
            let named = expected
                .and_then(|expected_type| expected_type.named_parts())
                .map(|(expected_name, _)| expected_name.to_owned());
            let matching: Vec<_> = candidates
                .iter()
                .filter(|(key, _)| Some(key.clone()) == named)
                .cloned()
                .collect();
            if matching.len() == 1 {
                matching.into_iter().next().unwrap()
            } else {
                let names = candidates
                    .iter()
                    .map(|(key, _)| key.rsplit('/').next().unwrap_or(key).to_owned())
                    .collect::<Vec<_>>()
                    .join(", ");
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3038",
                        format!(
                            "variant constructor '{}' is ambiguous across enums: {}",
                            variant_name, names
                        ),
                        Some(name_span),
                    )
                    .help("write the make form with an explicit enum type to disambiguate"),
                );
                return Some(TypedExpr::error(expression.span));
            }
        };
        let variant = enum_def
            .variants
            .iter()
            .find(|variant| variant.name == variant_name)
            .cloned()?;
        self.member_references.push(MemberReference {
            kind: MemberReferenceKind::Variant,
            name: variant_name.to_owned(),
            owner_type: enum_key.clone(),
            span: name_span,
            module: self.current_module.clone(),
        });
        if variant.is_struct_variant() {
            let mut seen = HashSet::new();
            let mut named_entries: Vec<(String, &Expr, TypedExpr, Option<Type>)> = Vec::new();
            for entry in payload_exprs {
                let Some(parts) = entry.as_list() else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant initializer must be (field value)",
                        Some(entry.span),
                    ));
                    continue;
                };
                if parts.len() != 2 {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant initializer must be (field value)",
                        Some(entry.span),
                    ));
                    continue;
                }
                let Some(field_name) = parts[0].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant field name must be a symbol",
                        Some(parts[0].span),
                    ));
                    continue;
                };
                if !seen.insert(field_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3007",
                        format!("duplicate initializer for field '{}'", field_name),
                        Some(parts[0].span),
                    ));
                    continue;
                }
                let field_ty = variant
                    .fields
                    .iter()
                    .find(|f| f.name.as_deref() == Some(field_name.as_str()))
                    .map(|f| f.ty.clone());
                if field_ty.is_none() {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3006",
                        format!("variant '{}' has no field '{}'", variant_name, field_name),
                        Some(parts[0].span),
                    ));
                    continue;
                }
                self.member_references.push(MemberReference {
                    kind: MemberReferenceKind::Field,
                    name: field_name.clone(),
                    owner_type: format!("{}::{}", enum_key, variant_name),
                    span: parts[0].span,
                    module: self.current_module.clone(),
                });
                let typed = self.check_expr(&parts[1], env, None);
                named_entries.push((field_name, &parts[1], typed, field_ty));
            }
            for f in &variant.fields {
                if let Some(fname) = &f.name
                    && !seen.contains(fname)
                {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3008",
                        format!("missing initializer for field '{}'", fname),
                        Some(expression.span),
                    ));
                }
            }
            let mut substitutions = HashMap::new();
            for (_, _, typed, field_ty) in &named_entries {
                if let Some(fty) = field_ty {
                    infer_type_arguments(fty, &typed.ty, &mut substitutions);
                }
            }
            let enum_pattern = if enum_def.type_params.is_empty() {
                Type::Struct(enum_key.clone())
            } else {
                Type::Generic {
                    name: enum_key.clone(),
                    args: enum_def
                        .type_params
                        .iter()
                        .map(|param| Type::Param(param.name.clone()))
                        .collect(),
                }
            };
            if let Some(expected_type) = expected {
                let before = substitutions.clone();
                if !infer_type_arguments(&enum_pattern, expected_type, &mut substitutions) {
                    substitutions = before;
                }
            }
            for substitution in substitutions.values_mut() {
                *substitution = default_type_inference(substitution);
            }
            let mut missing = Vec::new();
            let type_args: Vec<Type> = enum_def
                .type_params
                .iter()
                .map(|param| {
                    substitutions.get(&param.name).cloned().unwrap_or_else(|| {
                        missing.push(param.name.clone());
                        Type::Error
                    })
                })
                .collect();
            if !missing.is_empty() {
                self.diagnostics.push(
                    Diagnostic::error(
                        "LST3039",
                        format!(
                            "cannot infer type parameter '{}' for variant constructor '{}'",
                            missing.join("', '"),
                            variant_name
                        ),
                        Some(expression.span),
                    )
                    .help("write (make (Enum Type ...) (Variant ...)) to specify type arguments explicitly"),
                );
            }
            let instantiated: HashMap<String, Type> = enum_def
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .zip(type_args.iter().cloned())
                .collect();
            let mut named_fields = Vec::new();
            let mut values = Vec::new();
            for (fname, val_expr, mut typed, field_ty) in named_entries {
                if let Some(fty) = field_ty {
                    let target = substitute_type(&fty, &instantiated);
                    unify_or_report(
                        &mut self.diagnostics,
                        &typed.ty,
                        &target,
                        val_expr.span,
                        "enum variant field",
                    );
                    force_type(&mut typed, &target);
                    default_inference(&mut typed);
                    box_coerce(
                        &mut typed,
                        env,
                        &mut self.stored_fn_params,
                        self.in_impl_method,
                        &mut self.diagnostics,
                    );
                } else {
                    default_inference(&mut typed);
                }
                named_fields.push(fname);
                values.push(typed);
            }
            let enum_type = if type_args.is_empty() {
                Type::Struct(enum_key.clone())
            } else {
                Type::Generic {
                    name: enum_key.clone(),
                    args: type_args.clone(),
                }
            };
            return Some(TypedExpr {
                kind: TypedExprKind::MakeEnum {
                    enum_name: enum_key,
                    type_args,
                    variant: variant_name.to_owned(),
                    named_fields,
                    args: values,
                },
                ty: enum_type,
                span: expression.span,
            });
        }
        if payload_exprs.len() != variant.fields.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "variant '{}' expects {} value(s) but received {}",
                        variant_name,
                        variant.fields.len(),
                        payload_exprs.len()
                    ),
                    Some(expression.span),
                )
                .expected(variant.fields.len().to_string())
                .actual(payload_exprs.len().to_string()),
            );
        }
        let enum_pattern = if enum_def.type_params.is_empty() {
            Type::Struct(enum_key.clone())
        } else {
            Type::Generic {
                name: enum_key.clone(),
                args: enum_def
                    .type_params
                    .iter()
                    .map(|param| Type::Param(param.name.clone()))
                    .collect(),
            }
        };
        let mut expected_subs = HashMap::new();
        if let Some(expected_type) = expected {
            let before = expected_subs.clone();
            if !infer_type_arguments(&enum_pattern, expected_type, &mut expected_subs) {
                expected_subs = before;
            }
        }
        let mut typed_payloads = Vec::new();
        for (index, payload) in payload_exprs.iter().enumerate() {
            let field_hint = variant.fields.get(index).and_then(|field| {
                let candidate = substitute_type(&field.ty, &expected_subs);
                (!contains_type_param(&candidate) && !matches!(candidate, Type::Error))
                    .then_some(candidate)
            });
            typed_payloads.push(self.check_expr(payload, env, field_hint.as_ref()));
        }
        let mut substitutions = HashMap::new();
        for (index, typed) in typed_payloads.iter().enumerate() {
            if let Some(field) = variant.fields.get(index) {
                infer_type_arguments(&field.ty, &typed.ty, &mut substitutions);
            }
        }
        // Unsolved parameters may still be pinned by the surrounding type
        // context: inferring the enum's own parameter pattern against the
        // expected type is the same backpropagation generic calls use.
        if let Some(expected_type) = expected {
            let before = substitutions.clone();
            if !infer_type_arguments(&enum_pattern, expected_type, &mut substitutions) {
                substitutions = before;
            }
        }
        for substitution in substitutions.values_mut() {
            *substitution = default_type_inference(substitution);
        }
        let mut missing = Vec::new();
        let type_args: Vec<Type> = enum_def
            .type_params
            .iter()
            .map(|param| {
                substitutions.get(&param.name).cloned().unwrap_or_else(|| {
                    missing.push(param.name.clone());
                    Type::Error
                })
            })
            .collect();
        if !missing.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3039",
                    format!(
                        "cannot infer type parameter '{}' for variant constructor '{}'",
                        missing.join("', '"),
                        variant_name
                    ),
                    Some(expression.span),
                )
                .help(
                    "write (make (Enum Type ...) (Variant ...)) to specify the type arguments explicitly",
                ),
            );
        }
        let instantiated: HashMap<String, Type> = enum_def
            .type_params
            .iter()
            .map(|param| param.name.clone())
            .zip(type_args.iter().cloned())
            .collect();
        let mut values = Vec::new();
        for (index, typed) in typed_payloads.iter_mut().enumerate() {
            if let Some(field) = variant.fields.get(index) {
                let field_type = substitute_type(&field.ty, &instantiated);
                unify_or_report(
                    &mut self.diagnostics,
                    &typed.ty,
                    &field_type,
                    payload_exprs[index].span,
                    "enum variant field",
                );
                force_type(typed, &field_type);
                default_inference(typed);
                box_coerce(
                    typed,
                    env,
                    &mut self.stored_fn_params,
                    self.in_impl_method,
                    &mut self.diagnostics,
                );
            } else {
                default_inference(typed);
            }
            values.push(std::mem::replace(typed, TypedExpr::error(expression.span)));
        }
        let enum_type = if type_args.is_empty() {
            Type::Struct(enum_key.clone())
        } else {
            Type::Generic {
                name: enum_key.clone(),
                args: type_args.clone(),
            }
        };
        Some(TypedExpr {
            kind: TypedExprKind::MakeEnum {
                enum_name: enum_key,
                type_args,
                variant: variant_name.to_owned(),
                named_fields: Vec::new(),
                args: values,
            },
            ty: enum_type,
            span: expression.span,
        })
    }

    pub(super) fn check_make_enum(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
        enum_type: &Type,
    ) -> TypedExpr {
        if args.len() != 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "enum construction requires exactly a type and one variant form",
                    Some(expression.span),
                )
                .expected("(make Enum (Variant value ...))"),
            );
            return TypedExpr::error(expression.span);
        }
        let Some((enum_name, type_args)) = enum_type
            .named_parts()
            .map(|(name, args)| (name.to_owned(), args.to_vec()))
        else {
            return TypedExpr::error(expression.span);
        };
        let Some(enum_def) = self.enums.get(&enum_name).cloned() else {
            return TypedExpr::error(expression.span);
        };
        let substitutions = instantiate_type_arguments(&enum_def.type_params, &type_args);
        let Some(constructor_items) = args[1].as_list() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    "enum constructor must be a (Variant value...) list",
                    Some(args[1].span),
                )
                .expected("(Variant value ...)"),
            );
            return TypedExpr::error(expression.span);
        };
        let Some(variant_name) = constructor_items
            .first()
            .and_then(Expr::as_symbol)
            .map(str::to_owned)
        else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "enum constructor must begin with a variant symbol",
                Some(args[1].span),
            ));
            return TypedExpr::error(expression.span);
        };
        let Some(variant) = enum_def
            .variants
            .iter()
            .find(|variant| variant.name == variant_name)
            .cloned()
        else {
            self.diagnostics.push(Diagnostic::error(
                "LST3026",
                format!("enum '{}' has no variant '{}'", enum_name, variant_name),
                Some(constructor_items[0].span),
            ));
            return TypedExpr::error(expression.span);
        };
        self.member_references.push(MemberReference {
            kind: MemberReferenceKind::Variant,
            name: variant_name.clone(),
            owner_type: enum_name.clone(),
            span: constructor_items[0].span,
            module: self.current_module.clone(),
        });
        if variant.is_struct_variant() {
            let mut seen = HashSet::new();
            let mut named_fields = Vec::new();
            let mut values = Vec::new();
            for entry in &constructor_items[1..] {
                let Some(parts) = entry.as_list() else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant initializer must be (field value)",
                        Some(entry.span),
                    ));
                    continue;
                };
                if parts.len() != 2 {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant initializer must be (field value)",
                        Some(entry.span),
                    ));
                    continue;
                }
                let Some(field_name) = parts[0].as_symbol().map(str::to_owned) else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3003",
                        "struct variant field name must be a symbol",
                        Some(parts[0].span),
                    ));
                    continue;
                };
                if !seen.insert(field_name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3007",
                        format!("duplicate initializer for field '{}'", field_name),
                        Some(parts[0].span),
                    ));
                    continue;
                }
                let Some(field_def) = variant
                    .fields
                    .iter()
                    .find(|f| f.name.as_deref() == Some(field_name.as_str()))
                else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3006",
                        format!("variant '{}' has no field '{}'", variant_name, field_name),
                        Some(parts[0].span),
                    ));
                    continue;
                };
                self.member_references.push(MemberReference {
                    kind: MemberReferenceKind::Field,
                    name: field_name.clone(),
                    owner_type: format!("{}::{}", enum_name, variant_name),
                    span: parts[0].span,
                    module: self.current_module.clone(),
                });
                let field_type = substitute_type(&field_def.ty, &substitutions);
                let mut value = self.check_expr(&parts[1], env, Some(&field_type));
                unify_or_report(
                    &mut self.diagnostics,
                    &value.ty,
                    &field_type,
                    parts[1].span,
                    "enum variant field",
                );
                force_type(&mut value, &field_type);
                default_inference(&mut value);
                box_coerce(
                    &mut value,
                    env,
                    &mut self.stored_fn_params,
                    self.in_impl_method,
                    &mut self.diagnostics,
                );
                named_fields.push(field_name);
                values.push(value);
            }
            for f in &variant.fields {
                if let Some(fname) = &f.name
                    && !seen.contains(fname)
                {
                    self.diagnostics.push(Diagnostic::error(
                        "LST3008",
                        format!("missing initializer for field '{}'", fname),
                        Some(args[1].span),
                    ));
                }
            }
            return TypedExpr {
                kind: TypedExprKind::MakeEnum {
                    enum_name,
                    type_args,
                    variant: variant_name,
                    named_fields,
                    args: values,
                },
                ty: enum_type.clone(),
                span: expression.span,
            };
        }
        let value_count = constructor_items.len() - 1;
        if value_count != variant.fields.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3003",
                    format!(
                        "variant '{}' expects {} value(s) but received {}",
                        variant_name,
                        variant.fields.len(),
                        value_count
                    ),
                    Some(args[1].span),
                )
                .expected(variant.fields.len().to_string())
                .actual(value_count.to_string()),
            );
        }
        let mut values = Vec::new();
        for (index, value_expr) in constructor_items[1..].iter().enumerate() {
            if let Some(field) = variant.fields.get(index) {
                let field_type = substitute_type(&field.ty, &substitutions);
                let mut value = self.check_expr(value_expr, env, Some(&field_type));
                unify_or_report(
                    &mut self.diagnostics,
                    &value.ty,
                    &field_type,
                    value_expr.span,
                    "enum variant field",
                );
                force_type(&mut value, &field_type);
                default_inference(&mut value);
                box_coerce(
                    &mut value,
                    env,
                    &mut self.stored_fn_params,
                    self.in_impl_method,
                    &mut self.diagnostics,
                );
                values.push(value);
            } else {
                let mut value = self.check_expr(value_expr, env, None);
                default_inference(&mut value);
                values.push(value);
            }
        }
        TypedExpr {
            kind: TypedExprKind::MakeEnum {
                enum_name,
                type_args,
                variant: variant_name,
                named_fields: Vec::new(),
                args: values,
            },
            ty: enum_type.clone(),
            span: expression.span,
        }
    }

    pub(super) fn check_field(
        &mut self,
        expression: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> TypedExpr {
        if args.len() != 2 {
            return self.arity_error(expression, "field", 2, args.len());
        }
        let base = self.check_expr(&args[0], env, None);
        let Some(field_name) = args[1].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST3003",
                "field name must be a symbol",
                Some(args[1].span),
            ));
            return TypedExpr::error(expression.span);
        };
        self.check_field_from_base(base, &field_name, args[1].span, expression.span)
    }

    pub(super) fn check_field_from_base(
        &mut self,
        base: TypedExpr,
        field_name: &str,
        field_span: Span,
        full_span: Span,
    ) -> TypedExpr {
        // References and shared ownership both read through indirection at
        // field access: Rust autoderefs rc.field exactly like (&s).field,
        // so the type resolution peels both layers uniformly.
        let base_type = peel_read_indirections(&base.ty);
        let Some((struct_name, type_args)) = base_type
            .named_parts()
            .map(|(name, args)| (name.to_owned(), args.to_vec()))
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST3004",
                    "field access requires a struct value or reference",
                    Some(base.span),
                )
                .actual(base.ty.to_string()),
            );
            return TypedExpr::error(full_span);
        };
        let Some(struct_def) = self.structs.get(&struct_name).cloned() else {
            self.diagnostics.push(Diagnostic::error(
                "LST3006",
                format!("unknown struct '{}'", struct_name),
                Some(base.span),
            ));
            return TypedExpr::error(full_span);
        };
        let substitutions = instantiate_type_arguments(&struct_def.type_params, &type_args);
        let Some(field) = struct_def
            .fields
            .iter()
            .find(|field| field.name == field_name)
        else {
            self.diagnostics.push(Diagnostic::error(
                "LST3006",
                format!("struct '{}' has no field '{}'", struct_name, field_name),
                Some(field_span),
            ));
            return TypedExpr::error(full_span);
        };
        self.member_references.push(MemberReference {
            kind: MemberReferenceKind::Field,
            name: field_name.to_owned(),
            owner_type: struct_name,
            span: field_span,
            module: self.current_module.clone(),
        });
        TypedExpr {
            kind: TypedExprKind::Field {
                base: Box::new(base),
                field: field_name.to_owned(),
            },
            ty: substitute_type(&field.ty, &substitutions),
            span: full_span,
        }
    }
}
