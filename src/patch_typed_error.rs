use super::*;

#[derive(Clone, Copy)]
struct ErrorWrap<'a> {
    target_name: &'a str,
    error_type: &'a str,
    /// Callable expression for `(try expr <mapper>)` and `(map-error expr <mapper>)`.
    mapper_expr: &'a str,
    /// Direct head symbol for `(Err (<head> expr))` when cheaper than invoking a closure.
    direct_ctor: &'a str,
}

#[allow(clippy::too_many_arguments)]
pub(in crate::patch) fn resolve_convert_to_typed_error(
    index: usize,
    id: &str,
    error_type: &str,
    mapper: Option<&str>,
    variant: Option<&str>,
    input: &ResolveInput<'_>,
    edits: &mut Vec<ResolvedEdit>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let text = input.text;
    let primary = input.path;
    let Some(inspection) = input.inspection else {
        diagnostics.push(op_error(
            index,
            "LST8011",
            "convert-to-typed-error requires a resolved symbol graph",
        ));
        return;
    };
    let Some(def) = resolve_def_by_id_or_pid(
        inspection,
        id,
        text,
        primary,
        input.foreign_files,
        index,
        diagnostics,
    ) else {
        return;
    };
    if def.kind != "function" {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!(
                "convert-to-typed-error requires a function definition, got {}",
                def.kind
            ),
        ));
        return;
    }
    let def_file = if def.file.is_empty() {
        primary.to_owned()
    } else {
        def.file.clone()
    };
    let def_src = if def_file == primary {
        Some(text)
    } else {
        input
            .foreign_files
            .get(&def_file)
            .map(|sf| sf.text.as_str())
    };
    let Some(def_src) = def_src else {
        diagnostics.push(op_error(
            index,
            "LST8004",
            format!("source unavailable for '{}'", def_file),
        ));
        return;
    };
    let def_span = resolve_defn_form_span(def_src, &def_file, def.span);
    let Some(def_slice) = def_src.get(def_span.start..def_span.end) else {
        diagnostics.push(invalid_span_diagnostic(
            index,
            def_span.start,
            def_span.end,
            def_src.len(),
        ));
        return;
    };
    let parsed = parse_source(&SourceFile::new(def_file.clone(), def_slice.to_owned()));
    if has_errors(&parsed.diagnostics) || parsed.expressions.len() != 1 {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("could not parse definition for '{}'", def.id),
        ));
        return;
    }
    let Some(items) = parsed.expressions[0].as_list() else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("definition '{}' is not a defn form", def.id),
        ));
        return;
    };
    let closure_mapper;
    let (mapper_expr, direct_ctor) = match (mapper, variant) {
        (Some(m), _) => (m, m),
        (None, Some(v)) => {
            closure_mapper = format!("(fn ((__e string)) ({v} __e))");
            (closure_mapper.as_str(), v)
        }
        (None, None) => {
            diagnostics.push(op_error(
                index,
                "LST8001",
                "convert-to-typed-error requires \"mapper\" or \"variant\"",
            ));
            return;
        }
    };
    let wrap = ErrorWrap {
        target_name: &def.name,
        error_type,
        mapper_expr,
        direct_ctor,
    };

    if let Some(clauses) = multi_arity_clauses(items) {
        for clause in clauses {
            let Some(clause_items) = clause.as_list() else {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!("malformed multi-arity clause in '{}'", def.id),
                ));
                return;
            };
            let Some(ret_expr) = clause_items.get(1) else {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!("could not locate clause return type for '{}'", def.id),
                ));
                return;
            };
            let Some(err_ty_span) = result_string_err_span(ret_expr) else {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!(
                        "convert-to-typed-error requires return type (Result T string) on every clause of '{}'",
                        def.id
                    ),
                ));
                return;
            };
            edits.push(ResolvedEdit {
                operation: index,
                file: def_file.clone(),
                edit: TextEdit {
                    start: def_span.start + err_ty_span.start,
                    end: def_span.start + err_ty_span.end,
                    replacement: error_type.to_owned(),
                },
            });
            let mut body_start = 2;
            if clause_items
                .get(body_start)
                .and_then(crate::ast::Expr::head_symbol)
                == Some("effects")
            {
                body_start += 1;
            }
            let body_exprs = &clause_items[body_start..];
            if body_exprs.is_empty() {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!("multi-arity clause in '{}' has no body to rewrite", def.id),
                ));
                return;
            }
            let last_idx = body_exprs.len() - 1;
            for (idx, expr) in body_exprs.iter().enumerate() {
                rewrite_expr(
                    expr,
                    idx == last_idx,
                    def_span.start,
                    def_slice,
                    &def_file,
                    index,
                    wrap,
                    edits,
                );
            }
        }
    } else if let Some(header) = parse_defn_header(items) {
        let Some(ret_expr) = items.get(header.params_idx + 1) else {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!("could not locate return type for '{}'", def.id),
            ));
            return;
        };
        let Some(err_ty_span) = result_string_err_span(ret_expr) else {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "convert-to-typed-error requires return type (Result T string) on '{}'",
                    def.id
                ),
            ));
            return;
        };
        edits.push(ResolvedEdit {
            operation: index,
            file: def_file.clone(),
            edit: TextEdit {
                start: def_span.start + err_ty_span.start,
                end: def_span.start + err_ty_span.end,
                replacement: error_type.to_owned(),
            },
        });
        let mut body_start = header.params_idx + 2;
        if items
            .get(body_start)
            .and_then(crate::ast::Expr::head_symbol)
            == Some("effects")
        {
            body_start += 1;
        }
        let body_exprs = &items[body_start..];
        if body_exprs.is_empty() {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!("function '{}' has no body to rewrite", def.id),
            ));
            return;
        }
        let last_idx = body_exprs.len() - 1;
        for (idx, expr) in body_exprs.iter().enumerate() {
            rewrite_expr(
                expr,
                idx == last_idx,
                def_span.start,
                def_slice,
                &def_file,
                index,
                wrap,
                edits,
            );
        }
    } else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("convert-to-typed-error could not parse defn '{}'", def.id),
        ));
        return;
    }
    if let Some(variant_name) = variant {
        rewrite_caller_match_arms(index, &def.id, variant_name, inspection, input, edits);
    }
}

pub(super) fn is_type_param_list(expr: &crate::ast::Expr) -> bool {
    let Some(items) = expr.as_list() else {
        return false;
    };
    !items.is_empty()
        && items.iter().all(|e| {
            e.as_symbol()
                .is_some_and(|s| s.chars().next().is_some_and(|c| c.is_ascii_uppercase()))
                || e.as_list().is_some_and(|bound| {
                    bound.len() >= 2
                        && bound[0].as_symbol().is_some_and(|s| {
                            s.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                        })
                })
        })
}

pub(super) fn is_lifetime_list(expr: &crate::ast::Expr) -> bool {
    expr.as_list().is_some_and(|items| {
        !items.is_empty()
            && items
                .iter()
                .all(|e| e.as_symbol().is_some_and(|s| s.starts_with('\'')))
    })
}

/// Locate the clause slice of a multi-arity (optionally generic/lifetime) `defn`.
fn multi_arity_clauses(items: &[crate::ast::Expr]) -> Option<&[crate::ast::Expr]> {
    if items.first()?.as_symbol()? != "defn" {
        return None;
    }
    let mut idx = 1;
    if items.get(idx).is_some_and(|e| e.is_symbol("pub")) {
        idx += 1;
    }
    items.get(idx)?.as_symbol()?;
    idx += 1;
    if items.get(idx).is_some_and(is_lifetime_list) {
        idx += 1;
    }
    if items.get(idx).is_some_and(is_type_param_list) {
        idx += 1;
    }
    let clauses = items.get(idx..)?;
    if clauses.is_empty()
        || !clauses.iter().all(|c| {
            c.as_list()
                .is_some_and(|ci| ci.len() >= 3 && ci[0].as_list().is_some())
        })
    {
        return None;
    }
    Some(clauses)
}

/// Rewrite bare `(Err <binding>)` arms in `(match (<fn> ...) ...)` call sites
/// across the project when converting with `"variant"`.
fn rewrite_caller_match_arms(
    op_index: usize,
    target_id: &str,
    variant_name: &str,
    inspection: &crate::inspect::Inspection,
    input: &ResolveInput<'_>,
    edits: &mut Vec<ResolvedEdit>,
) {
    let mut parsed_cache: std::collections::HashMap<String, Vec<crate::ast::Expr>> =
        std::collections::HashMap::new();
    let mut seen_patterns: std::collections::HashSet<(String, usize, usize)> =
        std::collections::HashSet::new();

    for r in &inspection.references {
        if r.target.as_deref() != Some(target_id) || r.kind != "call" {
            continue;
        }
        let ref_file = if r.file.is_empty() {
            input.path
        } else {
            r.file.as_str()
        };
        let src = if ref_file == input.path {
            Some(input.text)
        } else {
            input.foreign_files.get(ref_file).map(|sf| sf.text.as_str())
        };
        let Some(src) = src else {
            continue;
        };
        let exprs = parsed_cache.entry(ref_file.to_owned()).or_insert_with(|| {
            parse_source(&SourceFile::new(ref_file.to_owned(), src.to_owned())).expressions
        });
        for expr in exprs.iter() {
            collect_matching_err_arms(
                expr,
                r.span,
                ref_file,
                src,
                variant_name,
                op_index,
                &mut seen_patterns,
                edits,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_matching_err_arms(
    node: &crate::ast::Expr,
    call_span: Span,
    file: &str,
    src: &str,
    variant_name: &str,
    op_index: usize,
    seen: &mut std::collections::HashSet<(String, usize, usize)>,
    edits: &mut Vec<ResolvedEdit>,
) {
    let Some(items) = node.as_list() else {
        return;
    };
    if items.len() >= 3
        && items[0].is_symbol("match")
        && items[1].span.start <= call_span.start
        && call_span.end <= items[1].span.end
    {
        for arm in &items[2..] {
            if let Some(arm_items) = arm.as_list()
                && !arm_items.is_empty()
                && let Some(pat_items) = arm_items[0].as_list()
                && pat_items.len() == 2
                && pat_items[0].is_symbol("Err")
                && let Some(bind_name) = pat_items[1].as_symbol()
                && bind_name != "_"
                && let Some(bind_slice) = src.get(pat_items[1].span.start..pat_items[1].span.end)
                && seen.insert((
                    file.to_owned(),
                    pat_items[1].span.start,
                    pat_items[1].span.end,
                ))
            {
                edits.push(ResolvedEdit {
                    operation: op_index,
                    file: file.to_owned(),
                    edit: TextEdit {
                        start: pat_items[1].span.start,
                        end: pat_items[1].span.end,
                        replacement: format!("({variant_name} {bind_slice})"),
                    },
                });
            }
        }
    }
    for child in items {
        if child.span.start <= call_span.start && call_span.end <= child.span.end {
            collect_matching_err_arms(
                child,
                call_span,
                file,
                src,
                variant_name,
                op_index,
                seen,
                edits,
            );
        }
    }
}

/// Match `(Result <T> string)` and return the relative span of `string`.
fn result_string_err_span(ty_expr: &crate::ast::Expr) -> Option<Span> {
    let list = ty_expr.as_list()?;
    if list.len() == 3
        && list[0].as_symbol() == Some("Result")
        && list[2].as_symbol() == Some("string")
    {
        Some(list[2].span)
    } else {
        None
    }
}

/// Rewrite `(try ...)`, `(Err ...)`, `(make (Result T string) ...)`, and
/// tail/returned `(Result T string)` expressions without crossing nested
/// closure, `letrec`, or generator boundaries.
#[allow(clippy::too_many_arguments)]
fn rewrite_expr(
    expr: &crate::ast::Expr,
    in_tail: bool,
    base: usize,
    def_slice: &str,
    file: &str,
    op_index: usize,
    wrap: ErrorWrap<'_>,
    edits: &mut Vec<ResolvedEdit>,
) {
    let Some(list) = expr.as_list() else {
        if in_tail {
            wrap_with_map_error(expr, base, def_slice, file, op_index, wrap, edits);
        }
        return;
    };
    let Some(head) = list.first().and_then(crate::ast::Expr::as_symbol) else {
        for child in list {
            rewrite_expr(child, false, base, def_slice, file, op_index, wrap, edits);
        }
        if in_tail {
            wrap_with_map_error(expr, base, def_slice, file, op_index, wrap, edits);
        }
        return;
    };
    // Nested callables introduce their own `return`/`try` boundary.
    if matches!(head, "fn" | "letrec" | "defgen" | "defmacro" | "defsyntax") {
        if in_tail {
            wrap_with_map_error(expr, base, def_slice, file, op_index, wrap, edits);
        }
        return;
    }
    match head {
        "try" if list.len() == 2 => {
            rewrite_expr(
                &list[1], false, base, def_slice, file, op_index, wrap, edits,
            );
            if in_tail {
                let Some(inner_slice) = def_slice.get(list[1].span.start..list[1].span.end) else {
                    return;
                };
                edits.push(ResolvedEdit {
                    operation: op_index,
                    file: file.to_owned(),
                    edit: TextEdit {
                        start: base + expr.span.start,
                        end: base + expr.span.end,
                        replacement: format!(
                            "(map-error (try {} {}) {})",
                            inner_slice, wrap.mapper_expr, wrap.mapper_expr
                        ),
                    },
                });
            } else {
                edits.push(ResolvedEdit {
                    operation: op_index,
                    file: file.to_owned(),
                    edit: TextEdit {
                        start: base + expr.span.end.saturating_sub(1),
                        end: base + expr.span.end.saturating_sub(1),
                        replacement: format!(" {}", wrap.mapper_expr),
                    },
                });
            }
        }
        "Err" if list.len() == 2 => {
            rewrite_expr(
                &list[1], false, base, def_slice, file, op_index, wrap, edits,
            );
            wrap_err_payload(&list[1], base, def_slice, file, op_index, wrap, edits);
        }
        "Ok" if list.len() == 2 => {
            rewrite_expr(
                &list[1], false, base, def_slice, file, op_index, wrap, edits,
            );
        }
        "make" if list.len() == 3 => {
            if let Some(err_ty_span) = result_string_err_span(&list[1]) {
                edits.push(ResolvedEdit {
                    operation: op_index,
                    file: file.to_owned(),
                    edit: TextEdit {
                        start: base + err_ty_span.start,
                        end: base + err_ty_span.end,
                        replacement: wrap.error_type.to_owned(),
                    },
                });
                if let Some(variant_list) = list[2].as_list()
                    && variant_list.len() == 2
                    && variant_list[0].as_symbol() == Some("Err")
                {
                    rewrite_expr(
                        &variant_list[1],
                        false,
                        base,
                        def_slice,
                        file,
                        op_index,
                        wrap,
                        edits,
                    );
                    wrap_err_payload(
                        &variant_list[1],
                        base,
                        def_slice,
                        file,
                        op_index,
                        wrap,
                        edits,
                    );
                    return;
                }
                if let Some(variant_list) = list[2].as_list()
                    && variant_list.len() == 2
                    && variant_list[0].as_symbol() == Some("Ok")
                {
                    rewrite_expr(
                        &variant_list[1],
                        false,
                        base,
                        def_slice,
                        file,
                        op_index,
                        wrap,
                        edits,
                    );
                    return;
                }
            }
            for child in &list[1..] {
                rewrite_expr(child, false, base, def_slice, file, op_index, wrap, edits);
            }
            if in_tail {
                wrap_with_map_error(expr, base, def_slice, file, op_index, wrap, edits);
            }
        }
        "return" if list.len() == 2 => {
            rewrite_expr(&list[1], true, base, def_slice, file, op_index, wrap, edits);
        }
        "panic" | "exit" => {
            for child in &list[1..] {
                rewrite_expr(child, false, base, def_slice, file, op_index, wrap, edits);
            }
        }
        "do" if list.len() >= 2 => {
            let last = list.len() - 1;
            for (idx, child) in list[1..].iter().enumerate() {
                rewrite_expr(
                    child,
                    in_tail && idx + 1 == last,
                    base,
                    def_slice,
                    file,
                    op_index,
                    wrap,
                    edits,
                );
            }
        }
        "let" | "let*" if list.len() >= 3 => {
            if let Some(bindings) = list[1].as_list() {
                for binding in bindings {
                    if let Some(parts) = binding.as_list()
                        && let Some(init) = parts.last()
                    {
                        rewrite_expr(init, false, base, def_slice, file, op_index, wrap, edits);
                    }
                }
            }
            let last = list.len() - 1;
            for (idx, child) in list[2..].iter().enumerate() {
                rewrite_expr(
                    child,
                    in_tail && idx + 2 == last,
                    base,
                    def_slice,
                    file,
                    op_index,
                    wrap,
                    edits,
                );
            }
        }
        "try" if list.len() == 3 => {
            rewrite_expr(
                &list[1], false, base, def_slice, file, op_index, wrap, edits,
            );
            // The user mapper yields the old string error type, so compose it
            // inside the try through map-error and convert with the typed
            // mapper instead: (try (map-error expr user-mapper) conv). This is
            // position-independent because the try shape (and its unwrapped
            // success type) is preserved, unlike a tail wrap of the whole try.
            edits.push(ResolvedEdit {
                operation: op_index,
                file: file.to_owned(),
                edit: TextEdit {
                    start: base + list[1].span.start,
                    end: base + list[1].span.start,
                    replacement: "(map-error ".to_owned(),
                },
            });
            edits.push(ResolvedEdit {
                operation: op_index,
                file: file.to_owned(),
                edit: TextEdit {
                    start: base + expr.span.end.saturating_sub(1),
                    end: base + expr.span.end.saturating_sub(1),
                    replacement: format!(") {}", wrap.mapper_expr),
                },
            });
        }
        "if-let" if list.len() == 5 => {
            rewrite_expr(
                &list[2], false, base, def_slice, file, op_index, wrap, edits,
            );
            rewrite_expr(
                &list[3], in_tail, base, def_slice, file, op_index, wrap, edits,
            );
            rewrite_expr(
                &list[4], in_tail, base, def_slice, file, op_index, wrap, edits,
            );
        }
        "when-let" if list.len() >= 4 => {
            rewrite_expr(
                &list[2], false, base, def_slice, file, op_index, wrap, edits,
            );
            for child in &list[3..] {
                rewrite_expr(child, false, base, def_slice, file, op_index, wrap, edits);
            }
        }
        "if" if list.len() == 4 => {
            rewrite_expr(
                &list[1], false, base, def_slice, file, op_index, wrap, edits,
            );
            rewrite_expr(
                &list[2], in_tail, base, def_slice, file, op_index, wrap, edits,
            );
            rewrite_expr(
                &list[3], in_tail, base, def_slice, file, op_index, wrap, edits,
            );
        }
        "match" if list.len() >= 3 => {
            rewrite_expr(
                &list[1], false, base, def_slice, file, op_index, wrap, edits,
            );
            for arm in &list[2..] {
                if let Some(arm_items) = arm.as_list()
                    && arm_items.len() >= 2
                {
                    let body_idx = if arm_items.len() >= 4 && arm_items[1].is_symbol("when") {
                        rewrite_expr(
                            &arm_items[2],
                            false,
                            base,
                            def_slice,
                            file,
                            op_index,
                            wrap,
                            edits,
                        );
                        3
                    } else {
                        1
                    };
                    let last = arm_items.len() - 1;
                    for (idx, child) in arm_items[body_idx..].iter().enumerate() {
                        rewrite_expr(
                            child,
                            in_tail && idx + body_idx == last,
                            base,
                            def_slice,
                            file,
                            op_index,
                            wrap,
                            edits,
                        );
                    }
                }
            }
        }
        "cond" | "case" if list.len() >= 2 => {
            let start_idx = usize::from(head == "case");
            if head == "case" {
                rewrite_expr(
                    &list[1], false, base, def_slice, file, op_index, wrap, edits,
                );
            }
            for clause in &list[1 + start_idx..] {
                if let Some(clause_items) = clause.as_list()
                    && clause_items.len() >= 2
                {
                    rewrite_expr(
                        &clause_items[0],
                        false,
                        base,
                        def_slice,
                        file,
                        op_index,
                        wrap,
                        edits,
                    );
                    let last = clause_items.len() - 1;
                    for (idx, child) in clause_items[1..].iter().enumerate() {
                        rewrite_expr(
                            child,
                            in_tail && idx + 1 == last,
                            base,
                            def_slice,
                            file,
                            op_index,
                            wrap,
                            edits,
                        );
                    }
                }
            }
        }
        _ => {
            for child in &list[1..] {
                rewrite_expr(child, false, base, def_slice, file, op_index, wrap, edits);
            }
            // Direct self-recursive calls already return the converted error type.
            if in_tail && head != wrap.target_name {
                wrap_with_map_error(expr, base, def_slice, file, op_index, wrap, edits);
            }
        }
    }
}

fn wrap_err_payload(
    payload: &crate::ast::Expr,
    base: usize,
    def_slice: &str,
    file: &str,
    op_index: usize,
    wrap: ErrorWrap<'_>,
    edits: &mut Vec<ResolvedEdit>,
) {
    let Some(slice) = def_slice.get(payload.span.start..payload.span.end) else {
        return;
    };
    edits.push(ResolvedEdit {
        operation: op_index,
        file: file.to_owned(),
        edit: TextEdit {
            start: base + payload.span.start,
            end: base + payload.span.end,
            replacement: format!("({} {})", wrap.direct_ctor, slice),
        },
    });
}

fn wrap_with_map_error(
    expr: &crate::ast::Expr,
    base: usize,
    def_slice: &str,
    file: &str,
    op_index: usize,
    wrap: ErrorWrap<'_>,
    edits: &mut Vec<ResolvedEdit>,
) {
    let Some(slice) = def_slice.get(expr.span.start..expr.span.end) else {
        return;
    };
    edits.push(ResolvedEdit {
        operation: op_index,
        file: file.to_owned(),
        edit: TextEdit {
            start: base + expr.span.start,
            end: base + expr.span.end,
            replacement: format!("(map-error {} {})", slice, wrap.mapper_expr),
        },
    });
}
