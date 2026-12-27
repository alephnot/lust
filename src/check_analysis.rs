use super::*;

/// Insert a Box::new coercion around a function-typed value when it is not
/// already boxed, recursing into tail positions of branches and sequences so
/// the conversion lands exactly on the producing expression. When a
/// function-typed `defn` parameter flows into storage, mark that parameter
/// so emission adds `+ 'static` to its `impl Fn` bound (impl methods still
/// report `LST2031` because their signatures must match the trait verbatim).
pub(super) fn box_coerce(
    expression: &mut TypedExpr,
    env: &Env,
    stored_fn_params: &mut [bool],
    in_impl_method: bool,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if !matches!(expression.ty, Type::Fn { .. }) {
        return;
    }
    match &mut expression.kind {
        TypedExprKind::If {
            then_branch,
            else_branch,
            ..
        } => {
            box_coerce(
                then_branch,
                env,
                stored_fn_params,
                in_impl_method,
                diagnostics,
            );
            box_coerce(
                else_branch,
                env,
                stored_fn_params,
                in_impl_method,
                diagnostics,
            );
        }
        TypedExprKind::Match { arms, .. } => {
            for arm in arms {
                box_coerce(
                    &mut arm.body,
                    env,
                    stored_fn_params,
                    in_impl_method,
                    diagnostics,
                );
            }
        }
        TypedExprKind::Do(items) => {
            if let Some(last) = items.last_mut() {
                box_coerce(last, env, stored_fn_params, in_impl_method, diagnostics);
            }
        }
        TypedExprKind::Let { body, .. } | TypedExprKind::Letrec { body, .. } => {
            box_coerce(body, env, stored_fn_params, in_impl_method, diagnostics);
        }
        _ => {
            if fn_value_is_boxed(expression, env) {
                return;
            }
            if let TypedExprKind::Variable(name) = &expression.kind
                && let Some(info) = env.lookup(name)
                && let Some(param_index) = info.fn_generic_param
            {
                if in_impl_method && !info.fn_static {
                    diagnostics.push(
                        Diagnostic::error(
                            "LST2031",
                            format!(
                                "closure parameter '{}' cannot be stored inside a trait impl method",
                                name
                            ),
                            Some(expression.span),
                        )
                        .help("annotate the trait method parameter with static: (cb (fn ...) static)"),
                    );
                    return;
                }
                if let Some(flag) = stored_fn_params.get_mut(param_index) {
                    *flag = true;
                }
            }
            let inner = std::mem::replace(expression, TypedExpr::error(expression.span));
            let ty = inner.ty.clone();
            let span = inner.span;
            *expression = TypedExpr {
                kind: TypedExprKind::BoxClosure(Box::new(inner)),
                ty,
                span,
            };
        }
    }
}

/// Validate type usage with module context: cross-module references must name
/// a directly declared module and a public type. `referring_module` is the
/// canonical module of the reference site; empty means the single-file crate
/// root, where all references are local.
#[allow(clippy::too_many_arguments)]
pub(super) fn validate_named_type_usage_in(
    ty: &Type,
    span: Span,
    structs: &HashMap<String, CheckedStruct>,
    enums: &HashMap<String, CheckedEnum>,
    local_type_params: &HashSet<String>,
    diagnostics: &mut Vec<Diagnostic>,
    referring_module: &str,
    referring_imports: &[String],
    root_module: &str,
) {
    // Cross-module access rules for one canonical named type. Bare canonical
    // names are root-module types: local inside the root itself, but anywhere
    // else they arise from explicit root-qualified syntax (`main/Token`) and
    // obey the same import/visibility rules as other qualified references.
    let check_access = |name: &str, diagnostics: &mut Vec<Diagnostic>| {
        let module = match name.rsplit_once('/') {
            Some((module, _)) => module,
            None => {
                // Prelude types are module-less: one canonical definition
                // visible bare in every module without any import.
                if PRELUDE_TYPE_NAMES.contains(&name)
                    || referring_module.is_empty()
                    || referring_module == root_module
                {
                    return;
                }
                root_module
            }
        };
        if module == referring_module || referring_module.is_empty() {
            return;
        }
        if !referring_imports.iter().any(|import| import == module) {
            diagnostics.push(
                Diagnostic::error(
                    "LST6007",
                    format!("module '{}' is not declared in this file", module),
                    Some(span),
                )
                .help(format!("add (mod {}) at top level to reference it", module)),
            );
            return;
        }
        let public = structs
            .get(name)
            .map(|definition| definition.public)
            .or_else(|| enums.get(name).map(|definition| definition.public));
        if public == Some(false) {
            diagnostics.push(
                Diagnostic::error(
                    "LST6008",
                    format!("type '{}' is private to module '{}'", name, module),
                    Some(span),
                )
                .help("mark the definition pub: (defstruct pub Name ...)"),
            );
        }
    };
    match ty {
        // Also check struct/enum usage without lifetime args when lifetimes exist.
        Type::Struct(name) => {
            let def_info = structs
                .get(name)
                .map(|definition| (definition.lifetimes.len(), definition.type_params.len()))
                .or_else(|| {
                    enums.get(name).map(|definition| {
                        (definition.lifetimes.len(), definition.type_params.len())
                    })
                });
            match def_info {
                Some((0, 0)) => check_access(name, diagnostics),
                Some((expected_lts, expected_tys)) => {
                    if expected_lts > 0 {
                        diagnostics.push(
                            Diagnostic::error(
                                "LST2046",
                                format!(
                                    "type '{}' requires {} lifetime argument(s)",
                                    name, expected_lts
                                ),
                                Some(span),
                            )
                            .expected(format!("({} 'a ...)", name))
                            .actual(name.clone()),
                        );
                    }
                    if expected_tys > 0 {
                        diagnostics.push(
                            Diagnostic::error(
                                "LST2022",
                                format!(
                                    "generic type '{}' requires {} type argument(s)",
                                    name, expected_tys
                                ),
                                Some(span),
                            )
                            .expected(format!("({} ...)", name))
                            .actual(name.clone()),
                        );
                    }
                }
                None => {
                    diagnostics.push(Diagnostic::error(
                        "LST2011",
                        format!("unknown user-defined type '{}'", name),
                        Some(span),
                    ));
                }
            }
        }
        Type::Generic { name, args } => {
            if local_type_params.contains(name) {
                diagnostics.push(
                    Diagnostic::error(
                        "LST2025",
                        format!(
                            "type parameter '{}' cannot be used as a type constructor",
                            name
                        ),
                        Some(span),
                    )
                    .help("higher-kinded type parameters are not supported"),
                );
            } else {
                let arity = structs
                    .get(name)
                    .map(|definition| definition.type_params.len())
                    .or_else(|| {
                        enums
                            .get(name)
                            .map(|definition| definition.type_params.len())
                    });
                match arity {
                    Some(expected) if expected == args.len() => check_access(name, diagnostics),
                    Some(expected) => {
                        diagnostics.push(
                            Diagnostic::error(
                                "LST2021",
                                format!(
                                    "type '{}' expects {} type argument(s) but received {}",
                                    name,
                                    expected,
                                    args.len()
                                ),
                                Some(span),
                            )
                            .expected(expected.to_string())
                            .actual(args.len().to_string()),
                        );
                    }
                    None => {
                        diagnostics.push(Diagnostic::error(
                            "LST2011",
                            format!("unknown user-defined type '{}'", name),
                            Some(span),
                        ));
                    }
                }
            }
            for argument in args {
                validate_named_type_usage_in(
                    argument,
                    span,
                    structs,
                    enums,
                    local_type_params,
                    diagnostics,
                    referring_module,
                    referring_imports,
                    root_module,
                );
            }
        }
        Type::Fn { params, ret } => {
            for param in params {
                validate_named_type_usage_in(
                    param,
                    span,
                    structs,
                    enums,
                    local_type_params,
                    diagnostics,
                    referring_module,
                    referring_imports,
                    root_module,
                );
            }
            validate_named_type_usage_in(
                ret,
                span,
                structs,
                enums,
                local_type_params,
                diagnostics,
                referring_module,
                referring_imports,
                root_module,
            );
        }
        Type::Rc(inner) | Type::RcMut(inner) | Type::Arc(inner) | Type::ArcMut(inner) => {
            validate_named_type_usage_in(
                inner,
                span,
                structs,
                enums,
                local_type_params,
                diagnostics,
                referring_module,
                referring_imports,
                root_module,
            )
        }
        Type::Thread(inner) => validate_named_type_usage_in(
            inner,
            span,
            structs,
            enums,
            local_type_params,
            diagnostics,
            referring_module,
            referring_imports,
            root_module,
        ),
        Type::HashMap(key, value) => {
            validate_named_type_usage_in(
                key,
                span,
                structs,
                enums,
                local_type_params,
                diagnostics,
                referring_module,
                referring_imports,
                root_module,
            );
            validate_named_type_usage_in(
                value,
                span,
                structs,
                enums,
                local_type_params,
                diagnostics,
                referring_module,
                referring_imports,
                root_module,
            );
        }
        Type::HashSet(inner)
        | Type::PList(inner)
        | Type::PVec(inner)
        | Type::PSet(inner)
        | Type::Array(inner, _)
        | Type::Iter(inner)
        | Type::Future(inner) => validate_named_type_usage_in(
            inner,
            span,
            structs,
            enums,
            local_type_params,
            diagnostics,
            referring_module,
            referring_imports,
            root_module,
        ),
        Type::PMap(k, v) => {
            validate_named_type_usage_in(
                k,
                span,
                structs,
                enums,
                local_type_params,
                diagnostics,
                referring_module,
                referring_imports,
                root_module,
            );
            validate_named_type_usage_in(
                v,
                span,
                structs,
                enums,
                local_type_params,
                diagnostics,
                referring_module,
                referring_imports,
                root_module,
            );
        }
        Type::Vec(inner) => validate_named_type_usage_in(
            inner,
            span,
            structs,
            enums,
            local_type_params,
            diagnostics,
            referring_module,
            referring_imports,
            root_module,
        ),
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => validate_named_type_usage_in(
            inner,
            span,
            structs,
            enums,
            local_type_params,
            diagnostics,
            referring_module,
            referring_imports,
            root_module,
        ),
        Type::LifetimeApp {
            name,
            lifetimes,
            args,
        } => {
            let def_info = structs
                .get(name)
                .map(|d| (d.lifetimes.len(), d.type_params.len()))
                .or_else(|| {
                    enums
                        .get(name)
                        .map(|d| (d.lifetimes.len(), d.type_params.len()))
                });
            match def_info {
                Some((expected_lts, expected_tys)) => {
                    if expected_lts != lifetimes.len() {
                        diagnostics.push(
                            Diagnostic::error(
                                "LST2046",
                                format!(
                                    "type '{}' expects {} lifetime argument(s) but received {}",
                                    name,
                                    expected_lts,
                                    lifetimes.len()
                                ),
                                Some(span),
                            )
                            .expected(expected_lts.to_string())
                            .actual(lifetimes.len().to_string()),
                        );
                    }
                    if expected_tys != args.len() {
                        diagnostics.push(
                            Diagnostic::error(
                                "LST2021",
                                format!(
                                    "type '{}' expects {} type argument(s) but received {}",
                                    name,
                                    expected_tys,
                                    args.len()
                                ),
                                Some(span),
                            )
                            .expected(expected_tys.to_string())
                            .actual(args.len().to_string()),
                        );
                    }
                    if expected_lts == lifetimes.len() && expected_tys == args.len() {
                        check_access(name, diagnostics);
                    }
                }
                None => {
                    diagnostics.push(Diagnostic::error(
                        "LST2011",
                        format!("unknown user-defined type '{}'", name),
                        Some(span),
                    ));
                }
            }
            for argument in args {
                validate_named_type_usage_in(
                    argument,
                    span,
                    structs,
                    enums,
                    local_type_params,
                    diagnostics,
                    referring_module,
                    referring_imports,
                    root_module,
                );
            }
        }
        Type::Assoc { base, .. } => validate_named_type_usage_in(
            base,
            span,
            structs,
            enums,
            local_type_params,
            diagnostics,
            referring_module,
            referring_imports,
            root_module,
        ),
        _ => {}
    }
}

pub(super) fn infer_type_arguments(
    parameter_type: &Type,
    actual_type: &Type,
    substitutions: &mut HashMap<String, Type>,
) -> bool {
    match parameter_type {
        Type::Param(name) => {
            if let Some(existing) = substitutions.get(name).cloned() {
                if let Some(unified) = unify(&existing, actual_type) {
                    substitutions.insert(name.clone(), unified);
                    true
                } else {
                    false
                }
            } else {
                substitutions.insert(name.clone(), actual_type.clone());
                true
            }
        }
        Type::Vec(parameter_inner) => match actual_type {
            Type::Vec(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Rc(parameter_inner) => match actual_type {
            Type::Rc(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::RcMut(parameter_inner) => match actual_type {
            Type::RcMut(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Arc(parameter_inner) => match actual_type {
            Type::Arc(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::ArcMut(parameter_inner) => match actual_type {
            Type::ArcMut(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Thread(parameter_inner) => match actual_type {
            Type::Thread(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::HashMap(parameter_key, parameter_value) => match actual_type {
            Type::HashMap(actual_key, actual_value) => {
                infer_type_arguments(parameter_key, actual_key, substitutions)
                    && infer_type_arguments(parameter_value, actual_value, substitutions)
            }
            _ => false,
        },
        Type::HashSet(parameter_inner) => match actual_type {
            Type::HashSet(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::PList(parameter_inner) => match actual_type {
            Type::PList(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::PVec(parameter_inner) => match actual_type {
            Type::PVec(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::PSet(parameter_inner) => match actual_type {
            Type::PSet(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Array(parameter_inner, param_len) => match actual_type {
            Type::Array(actual_inner, actual_len) if param_len == actual_len => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Tuple(param_elems) => match actual_type {
            Type::Tuple(actual_elems) if param_elems.len() == actual_elems.len() => param_elems
                .iter()
                .zip(actual_elems.iter())
                .all(|(p, a)| infer_type_arguments(p, a, substitutions)),
            _ => false,
        },
        Type::Range(parameter_inner) => match actual_type {
            Type::Range(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Iter(parameter_inner) => match actual_type {
            Type::Iter(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Future(parameter_inner) => match actual_type {
            Type::Future(actual_inner) => {
                infer_type_arguments(parameter_inner, actual_inner, substitutions)
            }
            _ => false,
        },
        Type::PMap(pk, pv) => match actual_type {
            Type::PMap(ak, av) => {
                infer_type_arguments(pk, ak, substitutions)
                    && infer_type_arguments(pv, av, substitutions)
            }
            _ => false,
        },
        Type::Assoc { .. } => true,
        Type::Fn {
            params: parameter_params,
            ret: parameter_ret,
        } => match actual_type {
            Type::Fn {
                params: actual_params,
                ret: actual_ret,
            } if parameter_params.len() == actual_params.len() => {
                parameter_params
                    .iter()
                    .zip(actual_params)
                    .all(|(parameter, actual)| {
                        infer_type_arguments(parameter, actual, substitutions)
                    })
                    && infer_type_arguments(parameter_ret, actual_ret, substitutions)
            }
            _ => false,
        },
        Type::Ref {
            mutable: parameter_mutable,
            inner: parameter_inner,
        } => match actual_type.strip_lifetimes() {
            Type::Ref {
                mutable: actual_mutable,
                inner: actual_inner,
            } if *parameter_mutable == actual_mutable => {
                infer_type_arguments(parameter_inner, &actual_inner, substitutions)
            }
            _ => false,
        },
        Type::Lifetime {
            inner: parameter_inner,
            ..
        } => infer_type_arguments(
            parameter_inner,
            &actual_type.strip_lifetimes(),
            substitutions,
        ),
        Type::LifetimeApp {
            name: parameter_name,
            args: parameter_args,
            ..
        } => match actual_type.named_parts() {
            Some((actual_name, actual_args))
                if parameter_name == actual_name && parameter_args.len() == actual_args.len() =>
            {
                parameter_args
                    .iter()
                    .zip(actual_args)
                    .all(|(parameter, actual)| {
                        infer_type_arguments(parameter, actual, substitutions)
                    })
            }
            _ => false,
        },
        Type::Generic {
            name: parameter_name,
            args: parameter_args,
        } => match actual_type {
            Type::Generic {
                name: actual_name,
                args: actual_args,
            } if parameter_name == actual_name && parameter_args.len() == actual_args.len() => {
                parameter_args
                    .iter()
                    .zip(actual_args)
                    .all(|(parameter, actual)| {
                        infer_type_arguments(parameter, actual, substitutions)
                    })
            }
            _ => false,
        },
        _ => unify(parameter_type, actual_type).is_some(),
    }
}

pub(super) fn instantiate_type_arguments(
    type_params: &[CheckedTypeParam],
    type_args: &[Type],
) -> HashMap<String, Type> {
    type_params
        .iter()
        .enumerate()
        .map(|(index, param)| {
            (
                param.name.clone(),
                type_args.get(index).cloned().unwrap_or(Type::Error),
            )
        })
        .collect()
}

pub(super) fn visit_type_node(
    node: &str,
    edges: &HashMap<String, Vec<(String, Span)>>,
    states: &mut HashMap<String, u8>,
    path: &mut Vec<String>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    states.insert(node.to_owned(), 1);
    path.push(node.to_owned());
    if let Some(outgoing) = edges.get(node) {
        for (target, span) in outgoing {
            match states.get(target).copied().unwrap_or(0) {
                0 => visit_type_node(target, edges, states, path, diagnostics),
                1 => {
                    if let Some(position) = path.iter().position(|item| item == target) {
                        let mut cycle = path[position..].to_vec();
                        cycle.push(target.clone());
                        diagnostics.push(
                            Diagnostic::error(
                                "LST2018",
                                "recursive type definition has infinite size",
                                Some(*span),
                            )
                            .actual(cycle.join(" -> "))
                            .help("use (vec T) or another form of indirection for recursive data; direct infinitely nested values are impossible"),
                        );
                    }
                }
                _ => {}
            }
        }
    }
    path.pop();
    states.insert(node.to_owned(), 2);
}

/// Rows for the exhaustiveness matrix. Guards make coverage conditional —
/// a guarded arm may not fire — so guarded rows do not count toward
/// exhaustiveness at all, matching Rust's treatment.
fn unguarded_rows(arms: &[TypedMatchArm]) -> Vec<Vec<TypedPattern>> {
    arms.iter()
        .filter(|arm| arm.guard.is_none())
        .map(|arm| vec![arm.pattern.clone()])
        .collect()
}

pub(super) fn patterns_are_exhaustive(
    arms: &[TypedMatchArm],
    scrutinee_type: &Type,
    enums: &HashMap<String, CheckedEnum>,
) -> bool {
    pattern_matrix_exhaustive(
        unguarded_rows(arms),
        std::slice::from_ref(scrutinee_type),
        enums,
        0,
    )
}

pub(super) fn missing_pattern_witness(
    arms: &[TypedMatchArm],
    scrutinee_type: &Type,
    enums: &HashMap<String, CheckedEnum>,
) -> Option<String> {
    missing_matrix_witness(
        unguarded_rows(arms),
        std::slice::from_ref(scrutinee_type),
        enums,
        0,
    )
    .and_then(|columns| columns.first().cloned())
}

/// Expand rows whose first column is an or-pattern into one row per
/// alternative. Or-patterns in deeper columns are exposed as specialization
/// brings them to the front, so this applies at every recursion step.
fn expand_or_rows(matrix: Vec<Vec<TypedPattern>>) -> Vec<Vec<TypedPattern>> {
    let mut expanded = Vec::new();
    for row in matrix {
        match row.first() {
            Some(TypedPattern::Or { patterns, .. }) => {
                for alternative in patterns {
                    let mut next = vec![alternative.clone()];
                    next.extend(row[1..].iter().cloned());
                    expanded.push(next);
                }
            }
            _ => expanded.push(row),
        }
    }
    expanded
}

/// Specialize matrix rows matching a boolean literal constructor. Catch-all
/// rows contribute their remainder with no added columns, since the
/// constructor is nullary.
fn specialize_bool_matrix(matrix: &[Vec<TypedPattern>], value: bool) -> Vec<Vec<TypedPattern>> {
    let mut specialized_matrix = Vec::new();
    for row in matrix {
        if row.is_empty() {
            continue;
        }
        let matches = match &row[0] {
            TypedPattern::Literal {
                value: LiteralPatternValue::Bool(literal),
                ..
            } => *literal == value,
            pattern if pattern.is_catch_all() => true,
            _ => false,
        };
        if matches {
            specialized_matrix.push(row[1..].to_vec());
        }
    }
    specialized_matrix
}

fn pattern_matrix_exhaustive(
    matrix: Vec<Vec<TypedPattern>>,
    types: &[Type],
    enums: &HashMap<String, CheckedEnum>,
    depth: usize,
) -> bool {
    if depth > 64 {
        return false;
    }
    if types.is_empty() {
        return !matrix.is_empty();
    }
    // Expansion precedes the catch-all shortcut: or-patterns of bindings
    // are themselves catch-all coverage once flattened.
    let matrix = expand_or_rows(matrix);
    if matrix
        .iter()
        .any(|row| row.len() == types.len() && row.iter().all(TypedPattern::is_catch_all))
    {
        return true;
    }
    let first_type = &types[0];
    if matches!(first_type, Type::Error) {
        return true;
    }
    if let Type::Tuple(elem_tys) = first_type {
        let mut specialized_matrix = Vec::new();
        for row in &matrix {
            if row.is_empty() {
                continue;
            }
            match &row[0] {
                TypedPattern::Tuple { elements, .. } if elements.len() == elem_tys.len() => {
                    let mut next = elements.clone();
                    next.extend(row[1..].iter().cloned());
                    specialized_matrix.push(next);
                }
                p if p.is_catch_all() => {
                    let mut next = vec![
                        TypedPattern::Wildcard {
                            span: Span::default(),
                        };
                        elem_tys.len()
                    ];
                    next.extend(row[1..].iter().cloned());
                    specialized_matrix.push(next);
                }
                _ => {}
            }
        }
        let mut specialized_types = elem_tys.clone();
        specialized_types.extend(types[1..].iter().cloned());
        return pattern_matrix_exhaustive(specialized_matrix, &specialized_types, enums, depth + 1);
    }
    if let Type::Array(elem_ty, arr_len) = first_type {
        let mut specialized_matrix = Vec::new();
        for row in &matrix {
            if row.is_empty() {
                continue;
            }
            match &row[0] {
                TypedPattern::Array { elements, .. } if elements.len() == *arr_len => {
                    let mut next = elements.clone();
                    next.extend(row[1..].iter().cloned());
                    specialized_matrix.push(next);
                }
                p if p.is_catch_all() => {
                    let mut next = vec![
                        TypedPattern::Wildcard {
                            span: Span::default(),
                        };
                        *arr_len
                    ];
                    next.extend(row[1..].iter().cloned());
                    specialized_matrix.push(next);
                }
                _ => {}
            }
        }
        let mut specialized_types = vec![(**elem_ty).clone(); *arr_len];
        specialized_types.extend(types[1..].iter().cloned());
        return pattern_matrix_exhaustive(specialized_matrix, &specialized_types, enums, depth + 1);
    }
    if matches!(first_type, Type::Bool) {
        // bool is a two-constructor type: both literal values must be
        // covered for the match to be exhaustive without a catch-all.
        for value in [true, false] {
            let specialized_matrix = specialize_bool_matrix(&matrix, value);
            if !pattern_matrix_exhaustive(specialized_matrix, &types[1..], enums, depth + 1) {
                return false;
            }
        }
        return true;
    }
    let Some((enum_name, type_args)) = first_type.named_parts() else {
        return false;
    };
    let Some(enum_def) = enums.get(enum_name) else {
        return false;
    };
    let substitutions = instantiate_type_arguments(&enum_def.type_params, type_args);

    for variant in &enum_def.variants {
        let specialized_matrix = specialize_pattern_matrix(&matrix, enum_name, variant);
        let mut specialized_types = variant
            .fields
            .iter()
            .map(|field| substitute_type(&field.ty, &substitutions))
            .collect::<Vec<_>>();
        specialized_types.extend(types[1..].iter().cloned());
        if !pattern_matrix_exhaustive(specialized_matrix, &specialized_types, enums, depth + 1) {
            return false;
        }
    }
    true
}

fn missing_matrix_witness(
    matrix: Vec<Vec<TypedPattern>>,
    types: &[Type],
    enums: &HashMap<String, CheckedEnum>,
    depth: usize,
) -> Option<Vec<String>> {
    if depth > 64 {
        return None;
    }
    if types.is_empty() {
        return if matrix.is_empty() {
            Some(Vec::new())
        } else {
            None
        };
    }
    let matrix = expand_or_rows(matrix);
    if matrix
        .iter()
        .any(|row| row.len() == types.len() && row.iter().all(TypedPattern::is_catch_all))
    {
        return None;
    }
    let first_type = &types[0];
    if matches!(first_type, Type::Error) {
        return None;
    }
    if matches!(first_type, Type::Bool) {
        for value in [true, false] {
            let specialized_matrix = specialize_bool_matrix(&matrix, value);
            if let Some(witness_columns) =
                missing_matrix_witness(specialized_matrix, &types[1..], enums, depth + 1)
            {
                let mut columns = vec![value.to_string()];
                columns.extend(witness_columns);
                return Some(columns);
            }
        }
        return None;
    }
    let Some((enum_name, type_args)) = first_type.named_parts() else {
        return Some(vec!["_".to_owned()]);
    };
    let enum_def = enums.get(enum_name)?;
    let substitutions = instantiate_type_arguments(&enum_def.type_params, type_args);

    for variant in &enum_def.variants {
        let specialized_matrix = specialize_pattern_matrix(&matrix, enum_name, variant);
        let mut specialized_types = variant
            .fields
            .iter()
            .map(|field| substitute_type(&field.ty, &substitutions))
            .collect::<Vec<_>>();
        specialized_types.extend(types[1..].iter().cloned());
        if let Some(witness_columns) =
            missing_matrix_witness(specialized_matrix, &specialized_types, enums, depth + 1)
        {
            let field_count = variant.fields.len();
            if witness_columns.len() < field_count {
                continue;
            }
            let rest_columns = witness_columns[field_count..].to_vec();
            let field_columns = &witness_columns[..field_count];
            let constructor = if field_columns.is_empty() {
                format!("({})", variant.name)
            } else {
                format!("({} {})", variant.name, field_columns.join(" "))
            };
            let mut result = vec![constructor];
            result.extend(rest_columns);
            return Some(result);
        }
    }
    None
}

/// Variant constructors appearing anywhere in a pattern, including inside
/// or-alternatives, for missing-variant reporting.
pub(super) fn represented_variants(pattern: &TypedPattern) -> Vec<String> {
    match pattern {
        TypedPattern::Variant {
            variant, fields, ..
        } => {
            let mut names = vec![variant.clone()];
            for field in fields {
                names.extend(represented_variants(field));
            }
            names
        }
        TypedPattern::Or { patterns, .. } => {
            patterns.iter().flat_map(represented_variants).collect()
        }
        _ => Vec::new(),
    }
}

fn specialize_pattern_matrix(
    matrix: &[Vec<TypedPattern>],
    enum_name: &str,
    variant: &CheckedVariant,
) -> Vec<Vec<TypedPattern>> {
    let mut specialized_matrix = Vec::new();
    for row in matrix {
        if row.is_empty() {
            continue;
        }
        let specialized = match &row[0] {
            TypedPattern::Variant {
                enum_name: pattern_enum,
                variant: pattern_variant,
                fields,
                named_fields,
                rest,
                ..
            } if pattern_enum == enum_name && pattern_variant == &variant.name => {
                let mut next = if !named_fields.is_empty() || *rest {
                    variant
                        .fields
                        .iter()
                        .map(|vf| {
                            vf.name
                                .as_ref()
                                .and_then(|fname| {
                                    named_fields
                                        .iter()
                                        .position(|nf| nf == fname)
                                        .and_then(|idx| fields.get(idx).cloned())
                                })
                                .unwrap_or(TypedPattern::Wildcard {
                                    span: Span::default(),
                                })
                        })
                        .collect()
                } else {
                    fields.clone()
                };
                next.extend(row[1..].iter().cloned());
                Some(next)
            }
            pattern if pattern.is_catch_all() => {
                let mut next = vec![
                    TypedPattern::Wildcard {
                        span: Span::default(),
                    };
                    variant.fields.len()
                ];
                next.extend(row[1..].iter().cloned());
                Some(next)
            }
            _ => None,
        };
        if let Some(specialized) = specialized {
            specialized_matrix.push(specialized);
        }
    }
    specialized_matrix
}

pub(super) fn numeric_unify(left: &Type, right: &Type) -> Option<Type> {
    let unified = unify(left, right)?;
    if unified.is_numeric() || unified.is_infer_numeric() || unified == Type::Error {
        Some(unified)
    } else {
        None
    }
}

pub(super) fn unify_or_report(
    diagnostics: &mut Vec<Diagnostic>,
    actual: &Type,
    expected: &Type,
    span: Span,
    context: &str,
) -> bool {
    if matches!(actual, Type::Error) || matches!(expected, Type::Error) {
        return true;
    }
    // Unification is a join, but these call sites are directional coercion
    // boundaries. The join must land exactly on the expected type; otherwise
    // the symmetric rule would incorrectly accept the reverse direction of a
    // one-way coercion (for example owned string where str is expected).
    // Explicit lifetimes erase at shape boundaries; rustc enforces them on
    // the generated Rust.
    let actual_shape = actual.strip_lifetimes();
    let expected_shape = expected.strip_lifetimes();
    if unify(&actual_shape, &expected_shape).is_some_and(|joined| joined == expected_shape) {
        true
    } else {
        diagnostics.push(
            Diagnostic::error(
                "LST3004",
                format!("type mismatch in {}", context),
                Some(span),
            )
            .expected(expected.to_string())
            .actual(actual.to_string()),
        );
        false
    }
}

pub(super) fn vector_element_type(ty: &Type) -> Option<Type> {
    match ty {
        Type::Vec(inner) => Some((**inner).clone()),
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => vector_element_type(inner),
        _ => None,
    }
}

/// Key and value types of a hashmap behind any reference layers. Method-call
/// emission auto-derefs receivers, so lookup and mutation forms alike can
/// peel uniformly; mutability validation happens separately at each form.
pub(super) fn hashmap_parts(ty: &Type) -> Option<(Type, Type)> {
    match ty {
        Type::HashMap(key, value) => Some(((**key).clone(), (**value).clone())),
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => hashmap_parts(inner),
        _ => None,
    }
}

pub(super) fn hashset_element(ty: &Type) -> Option<Type> {
    match ty {
        Type::HashSet(inner) => Some((**inner).clone()),
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => hashset_element(inner),
        _ => None,
    }
}

pub(super) fn iteration_item_type(ty: &Type) -> Option<Type> {
    match ty {
        Type::Vec(inner) | Type::Array(inner, _) => Some((**inner).clone()),
        Type::PList(inner) | Type::PVec(inner) | Type::PSet(inner) => Some((**inner).clone()),
        Type::Range(inner) | Type::Iter(inner) => Some((**inner).clone()),
        Type::HashMap(key, value) | Type::PMap(key, value) => Some(Type::Generic {
            name: "Pair".to_owned(),
            args: vec![(**key).clone(), (**value).clone()],
        }),
        Type::HashSet(inner) => Some((**inner).clone()),
        Type::Ref { mutable, inner } => match &**inner {
            Type::Vec(element) | Type::Array(element, _) => Some(Type::Ref {
                mutable: *mutable,
                inner: Box::new((**element).clone()),
            }),
            Type::PList(element) | Type::PVec(element) | Type::PSet(element) if !mutable => {
                Some((**element).clone())
            }
            Type::PMap(key, value) if !mutable => Some(Type::Generic {
                name: "Pair".to_owned(),
                args: vec![(**key).clone(), (**value).clone()],
            }),
            // Keys are always shared borrows — mutating a key in place
            // would corrupt the table's hashing invariants, so even
            // iter_mut yields &K. Values follow the iterable's mutability.
            Type::HashMap(key, value) => Some(Type::Generic {
                name: "Pair".to_owned(),
                args: vec![
                    Type::Ref {
                        mutable: false,
                        inner: Box::new((**key).clone()),
                    },
                    Type::Ref {
                        mutable: *mutable,
                        inner: Box::new((**value).clone()),
                    },
                ],
            }),
            // HashSet has no iter_mut in Rust for the same reason; a
            // mutable set reference is deliberately not iterable rather
            // than silently downgraded.
            Type::HashSet(element) if !mutable => Some(Type::Ref {
                mutable: false,
                inner: Box::new((**element).clone()),
            }),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn is_sequence_like(ty: &Type) -> bool {
    match ty {
        Type::Vec(_)
        | Type::Array(..)
        | Type::Str
        | Type::String
        | Type::HashMap(..)
        | Type::HashSet(_) => true,
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => is_sequence_like(inner),
        _ => false,
    }
}

pub(super) fn peel_references(ty: &Type) -> Type {
    match ty {
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => peel_references(inner),
        other => other.clone(),
    }
}

/// Peel every read-transparent indirection layer — references and shared
/// ownership alike. Read paths (field access) treat both uniformly because
/// Rust autoderef does; ownership-sensitive paths keep using peel_references,
/// which deliberately stops at rc since an rc is an owned value, not a borrow.
pub(super) fn peel_read_indirections(ty: &Type) -> Type {
    match ty {
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => peel_read_indirections(inner),
        Type::Rc(inner) => peel_read_indirections(inner),
        Type::Arc(inner) => peel_read_indirections(inner),
        other => other.clone(),
    }
}

pub(super) fn rc_mut_inner(ty: &Type) -> Option<Type> {
    match ty {
        Type::RcMut(inner) => Some((**inner).clone()),
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => rc_mut_inner(inner),
        _ => None,
    }
}

pub(super) fn arc_mut_inner(ty: &Type) -> Option<Type> {
    match ty {
        Type::ArcMut(inner) => Some((**inner).clone()),
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => arc_mut_inner(inner),
        _ => None,
    }
}

/// Replace bare `Self` symbols with the implementing type's simple name
/// across an impl item syntax tree.
pub(super) fn substitute_self_expr(expr: &Expr, type_simple: &str) -> Expr {
    match &expr.kind {
        crate::ast::ExprKind::Symbol(symbol) if symbol == "Self" => {
            Expr::symbol(type_simple, expr.span)
        }
        crate::ast::ExprKind::List(items) => Expr::new(
            crate::ast::ExprKind::List(
                items
                    .iter()
                    .map(|item| substitute_self_expr(item, type_simple))
                    .collect(),
            ),
            expr.span,
        ),
        _ => expr.clone(),
    }
}

/// Substitute the trait `Self` type parameter with a concrete type,
/// recursively through composite types.
pub(super) fn substitute_self(ty: &Type, concrete: &Type) -> Type {
    match ty {
        Type::Param(name) if name == "Self" => concrete.clone(),
        Type::Vec(inner) => Type::Vec(Box::new(substitute_self(inner, concrete))),
        Type::Rc(inner) => Type::Rc(Box::new(substitute_self(inner, concrete))),
        Type::RcMut(inner) => Type::RcMut(Box::new(substitute_self(inner, concrete))),
        Type::Arc(inner) => Type::Arc(Box::new(substitute_self(inner, concrete))),
        Type::ArcMut(inner) => Type::ArcMut(Box::new(substitute_self(inner, concrete))),
        Type::Thread(inner) => Type::Thread(Box::new(substitute_self(inner, concrete))),
        Type::HashMap(key, value) => Type::HashMap(
            Box::new(substitute_self(key, concrete)),
            Box::new(substitute_self(value, concrete)),
        ),
        Type::HashSet(inner) => Type::HashSet(Box::new(substitute_self(inner, concrete))),
        Type::PList(inner) => Type::PList(Box::new(substitute_self(inner, concrete))),
        Type::PVec(inner) => Type::PVec(Box::new(substitute_self(inner, concrete))),
        Type::PSet(inner) => Type::PSet(Box::new(substitute_self(inner, concrete))),
        Type::Array(inner, len) => Type::Array(Box::new(substitute_self(inner, concrete)), *len),
        Type::Tuple(elems) => {
            Type::Tuple(elems.iter().map(|e| substitute_self(e, concrete)).collect())
        }
        Type::Iter(inner) => Type::Iter(Box::new(substitute_self(inner, concrete))),
        Type::Future(inner) => Type::Future(Box::new(substitute_self(inner, concrete))),
        Type::PMap(k, v) => Type::PMap(
            Box::new(substitute_self(k, concrete)),
            Box::new(substitute_self(v, concrete)),
        ),
        Type::Ref { mutable, inner } => Type::Ref {
            mutable: *mutable,
            inner: Box::new(substitute_self(inner, concrete)),
        },
        Type::Lifetime { lifetime, inner } => Type::Lifetime {
            lifetime: lifetime.clone(),
            inner: Box::new(substitute_self(inner, concrete)),
        },
        Type::LifetimeApp {
            name,
            lifetimes,
            args,
        } => Type::LifetimeApp {
            name: name.clone(),
            lifetimes: lifetimes.clone(),
            args: args
                .iter()
                .map(|arg| substitute_self(arg, concrete))
                .collect(),
        },
        Type::Generic { name, args } => Type::Generic {
            name: name.clone(),
            args: args
                .iter()
                .map(|arg| substitute_self(arg, concrete))
                .collect(),
        },
        Type::Assoc {
            base,
            trait_key,
            name,
        } => Type::Assoc {
            base: Box::new(substitute_self(base, concrete)),
            trait_key: trait_key.clone(),
            name: name.clone(),
        },
        Type::Fn { params, ret } => Type::Fn {
            params: params
                .iter()
                .map(|param| substitute_self(param, concrete))
                .collect(),
            ret: Box::new(substitute_self(ret, concrete)),
        },
        other => other.clone(),
    }
}

pub(super) fn force_type(expression: &mut TypedExpr, target: &Type) {
    if matches!(expression.ty, Type::InferInt) && target.is_integer()
        || matches!(expression.ty, Type::InferFloat) && target.is_float()
    {
        expression.ty = target.clone();
    }
    // Composite types rewritten through the strict join carry no value-level
    // coercion: the only permitted differences are inference atoms (never,
    // infer-int/float) resolving to their pinned types. Emission positions
    // that render the outer type — thread payload annotations, container
    // instantiations — must see the joined type, not the local inference.
    if expression.ty != *target
        && crate::types::unify_strict(&expression.ty, target)
            .is_some_and(|joined| joined == *target)
    {
        expression.ty = target.clone();
    }
    // References to strings borrow into string-slice positions at every
    // type-driven boundary. This direction is free; the source borrow stays
    // explicit at the call site because the owned string itself does not
    // coerce. str-to-string below remains the allocating opposite direction.
    let target_shape = target.strip_lifetimes();
    let expr_shape = expression.ty.strip_lifetimes();
    if matches!(target_shape, Type::Str)
        && (crate::types::reference_to_string(&expression.ty)
            || crate::types::reference_to_str(&expression.ty))
    {
        let span = expression.span;
        let inner = std::mem::replace(expression, TypedExpr::error(span));
        expression.kind = TypedExprKind::StrBorrowCoerce {
            expr: Box::new(inner),
        };
        expression.ty = Type::Str;
        return;
    }
    // Borrowed strings coerce into owned positions at every type-driven
    // boundary; force_type is the funnel those boundaries already use.
    if matches!(expr_shape, Type::Str) && matches!(target_shape, Type::String) {
        let span = expression.span;
        let inner = std::mem::replace(expression, TypedExpr::error(span));
        expression.kind = TypedExprKind::StringCoerce {
            expr: Box::new(inner),
        };
        expression.ty = Type::String;
        return;
    }
    match &mut expression.kind {
        TypedExprKind::Binary { op, left, right } => {
            if matches!(
                op,
                BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem
            ) && target.is_numeric()
            {
                force_type(left, target);
                force_type(right, target);
            }
        }
        TypedExprKind::UnaryMinus(inner) | TypedExprKind::Sqrt(inner) => {
            if target.is_numeric() {
                force_type(inner, target);
            }
        }
        TypedExprKind::If {
            then_branch,
            else_branch,
            ..
        } => {
            force_type(then_branch, target);
            force_type(else_branch, target);
        }
        TypedExprKind::Do(items) => {
            if let Some(last) = items.last_mut() {
                force_type(last, target);
            }
        }
        TypedExprKind::Let { body, .. } | TypedExprKind::Letrec { body, .. } => {
            force_type(body, target)
        }
        TypedExprKind::Match { arms, .. } => {
            for arm in arms {
                force_type(&mut arm.body, target);
            }
        }
        TypedExprKind::Closure { body, .. } => {
            if let Type::Fn { ret, .. } = target {
                force_type(body, ret);
            }
        }
        _ => {}
    }
}

pub(super) fn default_inference(expression: &mut TypedExpr) {
    if matches!(expression.ty, Type::InferInt) {
        expression.ty = Type::I64;
    } else if matches!(expression.ty, Type::InferFloat) {
        expression.ty = Type::F64;
    }
    match &mut expression.kind {
        TypedExprKind::Integer(_)
        | TypedExprKind::Float(_)
        | TypedExprKind::Bool(_)
        | TypedExprKind::Char(_)
        | TypedExprKind::String(_)
        | TypedExprKind::IncludeStr(_)
        | TypedExprKind::IncludeBytes(_)
        | TypedExprKind::SizeOf(_)
        | TypedExprKind::AlignOf(_)
        | TypedExprKind::Pass
        | TypedExprKind::Variable(_)
        | TypedExprKind::Const(_)
        | TypedExprKind::FnValue { .. }
        | TypedExprKind::Break
        | TypedExprKind::Continue => {}
        TypedExprKind::Yield(inner)
        | TypedExprKind::GenNext(inner)
        | TypedExprKind::Await(inner)
        | TypedExprKind::SpawnLocal(inner)
        | TypedExprKind::BlockOn(inner) => {
            default_inference(inner);
        }
        TypedExprKind::ThreadScope(thunks) => {
            for thunk in thunks {
                default_inference(thunk);
            }
        }
        TypedExprKind::AsyncSelect { first, second } => {
            default_inference(first);
            default_inference(second);
        }
        TypedExprKind::AsyncTimeout { future, timeout_ms } => {
            default_inference(future);
            default_inference(timeout_ms);
        }
        TypedExprKind::Math { args, .. } | TypedExprKind::CollOp { args, .. } => {
            for arg in args {
                default_inference(arg);
            }
        }
        TypedExprKind::ArrayLiteral { elements, .. } => {
            for elem in elements {
                default_inference(elem);
            }
        }
        TypedExprKind::ArrayRepeat { value, .. } => default_inference(value),
        TypedExprKind::ArrayLen(arr)
        | TypedExprKind::ArrayToVec(arr)
        | TypedExprKind::ToLeBytes(arr) => default_inference(arr),
        TypedExprKind::ArrayGet { array, index } => {
            default_inference(array);
            default_inference(index);
        }
        TypedExprKind::ArraySet {
            array,
            index,
            value,
        } => {
            default_inference(array);
            default_inference(index);
            default_inference(value);
        }
        TypedExprKind::WithRestarts {
            max_retries,
            action,
            handler,
        } => {
            default_inference(max_retries);
            default_inference(action);
            default_inference(handler);
        }
        TypedExprKind::OrRecover { result, handler } => {
            default_inference(result);
            default_inference(handler);
        }
        TypedExprKind::CondErr { kind, message } => {
            default_inference(kind);
            default_inference(message);
        }
        TypedExprKind::NumericTower { args, .. }
        | TypedExprKind::SExprOp { args, .. }
        | TypedExprKind::Persistent { args, .. }
        | TypedExprKind::Prop { args, .. } => {
            for arg in args {
                default_inference(arg);
            }
        }
        TypedExprKind::SExprQuote(tmpl) => default_sexpr_template(tmpl),
        TypedExprKind::DynamicWind {
            before,
            thunk,
            after,
        } => {
            default_inference(before);
            default_inference(thunk);
            default_inference(after);
        }
        TypedExprKind::UnwindProtect { body, cleanup } => {
            default_inference(body);
            default_inference(cleanup);
        }
        TypedExprKind::Do(items) => {
            for item in items {
                default_inference(item);
            }
        }
        TypedExprKind::Let { bindings, body } => {
            for binding in bindings {
                default_inference(&mut binding.value);
            }
            default_inference(body);
        }
        TypedExprKind::Letrec { bindings, body, .. } => {
            for binding in bindings {
                default_inference(&mut binding.body);
            }
            default_inference(body);
        }
        TypedExprKind::LetrecCall { args, .. } => {
            for argument in args {
                default_inference(argument);
            }
        }
        TypedExprKind::Assign { target, value } => {
            default_inference(target);
            default_inference(value);
        }
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            default_inference(condition);
            default_inference(then_branch);
            default_inference(else_branch);
        }
        TypedExprKind::While { condition, body } => {
            default_inference(condition);
            default_inference(body);
        }
        TypedExprKind::For { iterable, body, .. } => {
            default_inference(iterable);
            default_inference(body);
        }
        TypedExprKind::Return(value) => {
            if let Some(value) = value {
                default_inference(value);
            }
        }
        TypedExprKind::Try {
            operand, map_err, ..
        } => {
            default_inference(operand);
            if let Some(mapper) = map_err {
                default_inference(mapper);
            }
        }
        TypedExprKind::ResultCombinator {
            result, operand, ..
        } => {
            default_inference(result);
            if let Some(operand) = operand {
                default_inference(operand);
            }
        }
        TypedExprKind::Call { args, .. } => {
            for argument in args {
                default_inference(argument);
            }
        }
        TypedExprKind::Binary { left, right, .. } => {
            default_inference(left);
            default_inference(right);
        }
        TypedExprKind::UnaryMinus(inner)
        | TypedExprKind::Not(inner)
        | TypedExprKind::Len(inner)
        | TypedExprKind::Deref(inner)
        | TypedExprKind::Clone(inner)
        | TypedExprKind::ToString(inner)
        | TypedExprKind::Assert(inner)
        | TypedExprKind::Panic(inner)
        | TypedExprKind::Sqrt(inner) => default_inference(inner),
        TypedExprKind::Vector { elements, .. } => {
            for element in elements {
                default_inference(element);
            }
        }
        TypedExprKind::Index { vector, index }
        | TypedExprKind::IndexRef { vector, index }
        | TypedExprKind::IndexMut { vector, index } => {
            default_inference(vector);
            default_inference(index);
        }
        TypedExprKind::Pop { vector } => {
            default_inference(vector);
        }
        TypedExprKind::Builtin { args, .. } => {
            for argument in args {
                default_inference(argument);
            }
        }
        TypedExprKind::Swap {
            vector,
            first,
            second,
        } => {
            default_inference(vector);
            default_inference(first);
            default_inference(second);
        }
        TypedExprKind::Cmp { left, right } => {
            default_inference(left);
            default_inference(right);
        }
        TypedExprKind::Sort { vector } => {
            default_inference(vector);
        }
        TypedExprKind::SortBy { vector, comparator } => {
            default_inference(vector);
            default_inference(comparator);
        }
        TypedExprKind::ArcNew(inner) | TypedExprKind::ArcMutNew(inner) => {
            default_inference(inner);
        }
        TypedExprKind::ArcMutSet { cell, value } => {
            default_inference(cell);
            default_inference(value);
        }
        TypedExprKind::ArcMutWith { cell, callback } => {
            default_inference(cell);
            default_inference(callback);
        }
        TypedExprKind::ThreadSpawn(closure) => {
            default_inference(closure);
        }
        TypedExprKind::ThreadJoin(handle) | TypedExprKind::ThreadFinished(handle) => {
            default_inference(handle);
        }
        TypedExprKind::Stream {
            handle, operand, ..
        } => {
            default_inference(handle);
            if let Some(operand) = operand {
                default_inference(operand);
            }
        }
        TypedExprKind::Range { lo, hi } => {
            default_inference(lo);
            default_inference(hi);
        }
        TypedExprKind::IndexCoerce { expr } => {
            default_inference(expr);
        }
        TypedExprKind::StringCoerce { expr } | TypedExprKind::StrBorrowCoerce { expr } => {
            default_inference(expr);
        }
        TypedExprKind::RcNew(inner) | TypedExprKind::RcMutNew(inner) => {
            default_inference(inner);
        }
        TypedExprKind::RcMutSet { cell, value } => {
            default_inference(cell);
            default_inference(value);
        }
        TypedExprKind::RcMutWith { cell, callback, .. } => {
            default_inference(cell);
            default_inference(callback);
        }
        TypedExprKind::HashMapNew | TypedExprKind::HashSetNew => {}
        TypedExprKind::MapInsert { map, key, value } => {
            default_inference(map);
            default_inference(key);
            default_inference(value);
        }
        TypedExprKind::MapGet { map, key, .. }
        | TypedExprKind::MapRemove { map, key }
        | TypedExprKind::MapContains { map, key } => {
            default_inference(map);
            default_inference(key);
        }
        TypedExprKind::SetInsert { set, element } | TypedExprKind::SetRemove { set, element } => {
            default_inference(set);
            default_inference(element);
        }
        TypedExprKind::Push { vector, value } => {
            default_inference(vector);
            default_inference(value);
        }
        TypedExprKind::Make { fields, base, .. } => {
            for (_, value) in fields {
                default_inference(value);
            }
            if let Some(base) = base {
                default_inference(base);
            }
        }
        TypedExprKind::TupleLiteral(elements) => {
            for elem in elements {
                default_inference(elem);
            }
        }
        TypedExprKind::TupleGet { tuple, .. } => default_inference(tuple),
        TypedExprKind::MakeEnum { args, .. } => {
            for value in args {
                default_inference(value);
            }
        }
        TypedExprKind::Match { scrutinee, arms } => {
            default_inference(scrutinee);
            for arm in arms {
                default_inference(&mut arm.body);
            }
        }
        TypedExprKind::Field { base, .. } => default_inference(base),
        TypedExprKind::Ref { base, .. } => default_inference(base),
        TypedExprKind::Cast { base, .. } => default_inference(base),
        TypedExprKind::Format { args, .. } => {
            for argument in args {
                default_inference(argument);
            }
        }
        TypedExprKind::Print { expr, .. } => default_inference(expr),
        TypedExprKind::Closure { body, .. } => default_inference(body),
        TypedExprKind::BoxClosure(inner) => default_inference(inner),
        TypedExprKind::ClosureCall { callee, args } => {
            default_inference(callee);
            for argument in args {
                default_inference(argument);
            }
        }
    }
}
