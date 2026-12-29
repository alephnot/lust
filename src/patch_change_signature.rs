use super::*;

#[allow(clippy::too_many_arguments)]
pub(in crate::patch) fn resolve_change_signature(
    index: usize,
    id: &str,
    arity: Option<usize>,
    append_params: &[(String, String, String)],
    remove_params: &[String],
    reorder_params: &[String],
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
            "change-signature requires a resolved symbol graph",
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
    let def_file = if def.file.is_empty() {
        primary.to_owned()
    } else {
        def.file.clone()
    };
    let content_of = |file: &str| -> Option<&str> {
        if file == primary {
            Some(text)
        } else {
            input.foreign_files.get(file).map(|sf| sf.text.as_str())
        }
    };
    let Some(src_text) = content_of(&def_file) else {
        diagnostics.push(op_error(
            index,
            "LST8004",
            format!("source unavailable for '{}'", def_file),
        ));
        return;
    };

    // Route multi-arity definitions through explicit clause selection (`"arity": N`)
    // before touching any parameter list or call site.
    let def_span = resolve_defn_form_span(src_text, &def_file, def.span);
    if let Some(def_slice) = src_text.get(def_span.start..def_span.end) {
        let parsed = parse_source(&SourceFile::new(def_file.clone(), def_slice.to_owned()));
        if !has_errors(&parsed.diagnostics)
            && parsed.expressions.len() == 1
            && let Some(def_items) = parsed.expressions[0].as_list()
            && def_items.first().and_then(crate::ast::Expr::as_symbol) == Some("defn")
        {
            let pub_off = usize::from(def_items.get(1).is_some_and(|e| e.is_symbol("pub")));
            if def_items.len() >= 3 + pub_off && is_multi_arity_clause(&def_items[2 + pub_off]) {
                resolve_change_signature_multi_arity(
                    index,
                    def,
                    &def_file,
                    def_span,
                    def_slice,
                    &def_items[2 + pub_off..],
                    arity,
                    append_params,
                    remove_params,
                    reorder_params,
                    inspection,
                    input,
                    edits,
                    diagnostics,
                );
                return;
            }
        }
    }

    let existing_params: Vec<_> = inspection
        .definitions
        .iter()
        .filter(|d| d.kind == "parameter" && d.owner.as_deref() == Some(def.id.as_str()))
        .collect();
    if let Some(requested_arity) = arity
        && requested_arity != existing_params.len()
    {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!(
                "change-signature \"arity\" {} does not match single-arity '{}' parameter count {}",
                requested_arity,
                def.id,
                existing_params.len()
            ),
        ));
        return;
    }

    if !append_params.is_empty() {
        let Some(def_slice) = src_text.get(def.span.start..def.span.end) else {
            diagnostics.push(invalid_span_diagnostic(
                index,
                def.span.start,
                def.span.end,
                src_text.len(),
            ));
            return;
        };
        let parsed = parse_source(&SourceFile::new(def_file.clone(), def_slice.to_owned()));
        let (param_list_expr, param_specs, min_arity, has_defaults) =
            if !has_errors(&parsed.diagnostics)
                && parsed.expressions.len() == 1
                && let Some(def_items) = parsed.expressions[0].as_list()
                && let Some(header) = parse_defn_header(def_items)
                && let Some(plist_expr) = def_items.get(header.params_idx)
                && let Some(plist) = plist_expr.as_list()
            {
                match parse_param_specs(plist, def_slice) {
                    Ok((specs, min_a)) => {
                        let any_def = specs.iter().any(|p| p.default.is_some());
                        (plist_expr, specs, min_a, any_def)
                    }
                    Err(msg) => {
                        diagnostics.push(op_error(
                            index,
                            "LST8007",
                            format!("{} on '{}'", msg, def.id),
                        ));
                        return;
                    }
                }
            } else {
                diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "change-signature appendParams does not support multi-arity or non-defn '{}'",
                    def.id
                ),
            ));
                return;
            };
        // Keep trailing-default validity when appending to a function that
        // already has optional/default parameters.
        let param_text = append_params
            .iter()
            .map(|(n, t, d)| {
                if has_defaults {
                    format!("({} {} {})", n, t, d)
                } else {
                    format!("({} {})", n, t)
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        let insert_pos = def.span.start + param_list_expr.span.end.saturating_sub(1);
        let prefix = if existing_params.is_empty() { "" } else { " " };
        edits.push(ResolvedEdit {
            operation: index,
            file: def_file,
            edit: TextEdit {
                start: insert_pos,
                end: insert_pos,
                replacement: format!("{}{}", prefix, param_text),
            },
        });
        let arg_text = append_params
            .iter()
            .map(|(_, _, d)| d.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        for r in &inspection.references {
            if r.target.as_deref() != Some(def.id.as_str()) || r.kind != "call" {
                continue;
            }
            let ref_file = if r.file.is_empty() {
                primary.to_owned()
            } else {
                r.file.clone()
            };
            let Some(rs) = content_of(&ref_file) else {
                continue;
            };
            let Some((_, close_pos, _, call_items)) =
                parse_call_site(rs, &ref_file, r.span, &def.id, index, diagnostics)
            else {
                return;
            };
            let args = &call_items[1..];
            if args.len() < min_arity || args.len() > param_specs.len() {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!(
                        "call site arity {} does not match '{}' parameter range {}..={}",
                        args.len(),
                        def.id,
                        min_arity,
                        param_specs.len()
                    ),
                ));
                return;
            }
            // Normalize omitted trailing default arguments before appending
            // the new defaults so positional arguments stay aligned.
            let mut insertion = String::new();
            for spec in &param_specs[args.len()..] {
                if let Some(default_expr) = &spec.default {
                    insertion.push(' ');
                    insertion.push_str(default_expr);
                }
            }
            insertion.push(' ');
            insertion.push_str(&arg_text);
            edits.push(ResolvedEdit {
                operation: index,
                file: ref_file,
                edit: TextEdit {
                    start: close_pos,
                    end: close_pos,
                    replacement: insertion,
                },
            });
        }
        return;
    }

    let order_indices: Vec<usize> = if !remove_params.is_empty() {
        for rname in remove_params {
            let Some(pdef) = existing_params.iter().find(|p| &p.name == rname) else {
                diagnostics.push(op_error(
                    index,
                    "LST8006",
                    format!("parameter '{}' not found on '{}'", rname, def.id),
                ));
                return;
            };
            if inspection
                .references
                .iter()
                .any(|r| r.target.as_deref() == Some(pdef.id.as_str()))
            {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!(
                        "cannot remove parameter '{}' because it is still referenced in '{}'",
                        rname, def.id
                    ),
                ));
                return;
            }
        }
        existing_params
            .iter()
            .enumerate()
            .filter(|(_, p)| !remove_params.contains(&p.name))
            .map(|(i, _)| i)
            .collect()
    } else {
        if reorder_params.len() != existing_params.len() {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "reorderParams must list all {} parameters of '{}'",
                    existing_params.len(),
                    def.id
                ),
            ));
            return;
        }
        let mut seen = std::collections::HashSet::new();
        let mut idxs = Vec::with_capacity(reorder_params.len());
        for name in reorder_params {
            if !seen.insert(name.as_str()) {
                diagnostics.push(op_error(
                    index,
                    "LST8010",
                    format!("duplicate parameter '{}' in reorderParams", name),
                ));
                return;
            }
            let Some(pos) = existing_params.iter().position(|p| &p.name == name) else {
                diagnostics.push(op_error(
                    index,
                    "LST8006",
                    format!("parameter '{}' not found on '{}'", name, def.id),
                ));
                return;
            };
            idxs.push(pos);
        }
        idxs
    };

    let Some(def_slice) = src_text.get(def.span.start..def.span.end) else {
        diagnostics.push(invalid_span_diagnostic(
            index,
            def.span.start,
            def.span.end,
            src_text.len(),
        ));
        return;
    };
    let parsed_def = parse_source(&SourceFile::new(def_file.clone(), def_slice.to_owned()));
    let Some(def_items) = parsed_def
        .expressions
        .first()
        .and_then(crate::ast::Expr::as_list)
        .filter(|_| !has_errors(&parsed_def.diagnostics) && parsed_def.expressions.len() == 1)
    else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("could not parse definition for '{}'", def.id),
        ));
        return;
    };
    if def_items.first().and_then(crate::ast::Expr::as_symbol) != Some("defn") {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("change-signature only supports defn forms ('{}')", def.id),
        ));
        return;
    }
    let Some(header) = parse_defn_header(def_items) else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!(
                "change-signature does not support multi-arity or non-defn '{}'",
                def.id
            ),
        ));
        return;
    };
    let Some(param_list_expr) = def_items.get(header.params_idx) else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("could not locate parameter list for '{}'", def.id),
        ));
        return;
    };
    let Some(param_exprs) = param_list_expr.as_list() else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("could not parse parameter list for '{}'", def.id),
        ));
        return;
    };
    let (param_specs, min_arity) = match parse_param_specs(param_exprs, def_slice) {
        Ok(parsed) => parsed,
        Err(msg) => {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!("change-signature {} on '{}'", msg, def.id),
            ));
            return;
        }
    };
    if param_exprs.len() != existing_params.len() {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("change-signature parameter count mismatch on '{}'", def.id),
        ));
        return;
    }
    let mut param_slices = Vec::with_capacity(param_exprs.len());
    for pe in param_exprs {
        let Some(slice) = def_slice.get(pe.span.start..pe.span.end) else {
            diagnostics.push(op_error(
                index,
                "LST8004",
                format!("parameter span out of bounds in '{}'", def.id),
            ));
            return;
        };
        param_slices.push(slice);
    }
    let new_params = order_indices
        .iter()
        .map(|&i| param_slices[i])
        .collect::<Vec<_>>()
        .join(" ");
    edits.push(ResolvedEdit {
        operation: index,
        file: def_file,
        edit: TextEdit {
            start: def.span.start + param_list_expr.span.start,
            end: def.span.start + param_list_expr.span.end,
            replacement: format!("({})", new_params),
        },
    });

    for r in &inspection.references {
        if r.target.as_deref() != Some(def.id.as_str()) || r.kind != "call" {
            continue;
        }
        let ref_file = if r.file.is_empty() {
            primary.to_owned()
        } else {
            r.file.clone()
        };
        let Some(rs) = content_of(&ref_file) else {
            diagnostics.push(op_error(
                index,
                "LST8004",
                format!("source unavailable for '{}'", ref_file),
            ));
            return;
        };
        let Some((open_pos, close_pos, call_slice, call_items)) =
            parse_call_site(rs, &ref_file, r.span, &def.id, index, diagnostics)
        else {
            return;
        };
        let args = &call_items[1..];
        if args.len() < min_arity || args.len() > existing_params.len() {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "call site arity {} does not match '{}' parameter range {}..={}",
                    args.len(),
                    def.id,
                    min_arity,
                    existing_params.len()
                ),
            ));
            return;
        }
        let Some(callee_slice) = call_slice.get(call_items[0].span.start..call_items[0].span.end)
        else {
            diagnostics.push(op_error(
                index,
                "LST8004",
                format!("callee span out of bounds for '{}'", def.id),
            ));
            return;
        };
        let mut arg_slices: Vec<&str> = Vec::with_capacity(existing_params.len());
        for a in args {
            let Some(slice) = call_slice.get(a.span.start..a.span.end) else {
                diagnostics.push(op_error(
                    index,
                    "LST8004",
                    format!("call argument span out of bounds for '{}'", def.id),
                ));
                return;
            };
            arg_slices.push(slice);
        }
        for spec in &param_specs[args.len()..] {
            if let Some(default_expr) = &spec.default {
                arg_slices.push(default_expr.as_str());
            }
        }
        let replacement = if order_indices.is_empty() {
            format!("({})", callee_slice)
        } else {
            let new_args = order_indices
                .iter()
                .map(|&i| arg_slices[i])
                .collect::<Vec<_>>()
                .join(" ");
            format!("({} {})", callee_slice, new_args)
        };
        edits.push(ResolvedEdit {
            operation: index,
            file: ref_file,
            edit: TextEdit {
                start: open_pos,
                end: close_pos + 1,
                replacement,
            },
        });
    }
}
