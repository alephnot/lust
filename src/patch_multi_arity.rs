use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_change_signature_multi_arity(
    index: usize,
    def: &crate::inspect::DefinitionInfo,
    def_file: &str,
    def_span: Span,
    def_slice: &str,
    clause_exprs: &[crate::ast::Expr],
    arity: Option<usize>,
    append_params: &[(String, String, String)],
    remove_params: &[String],
    reorder_params: &[String],
    inspection: &crate::inspect::Inspection,
    input: &ResolveInput<'_>,
    edits: &mut Vec<ResolvedEdit>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let primary = input.path;
    let content_of = |file: &str| -> Option<&str> {
        if file == primary {
            Some(input.text)
        } else {
            input.foreign_files.get(file).map(|sf| sf.text.as_str())
        }
    };
    let Some(target_arity) = arity else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!(
                "change-signature on multi-arity '{}' requires \"arity\": N to select one clause",
                def.id
            ),
        ));
        return;
    };
    let mut arities = Vec::with_capacity(clause_exprs.len());
    let mut selected = None;
    for ce in clause_exprs {
        let Some(clause_items) = ce.as_list() else {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!("malformed multi-arity clause in '{}'", def.id),
            ));
            return;
        };
        let Some(plist_expr) = clause_items.first() else {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!("malformed multi-arity clause in '{}'", def.id),
            ));
            return;
        };
        let Some(plist) = plist_expr.as_list() else {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!("malformed multi-arity parameter list in '{}'", def.id),
            ));
            return;
        };
        let Ok((specs, min_a)) = parse_param_specs(plist, def_slice) else {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!("unsupported parameter shape in multi-arity '{}'", def.id),
            ));
            return;
        };
        if min_a != specs.len() {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "default parameters not supported in multi-arity '{}'",
                    def.id
                ),
            ));
            return;
        }
        arities.push(specs.len());
        if specs.len() == target_arity {
            if selected.is_some() {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!(
                        "ambiguous multi-arity '{}': multiple clauses have arity {}",
                        def.id, target_arity
                    ),
                ));
                return;
            }
            selected = Some((plist_expr, plist, specs));
        }
    }
    let Some((plist_expr, plist, specs)) = selected else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!(
                "multi-arity '{}' has no clause with arity {}",
                def.id, target_arity
            ),
        ));
        return;
    };

    if !append_params.is_empty() {
        let new_arity = target_arity + append_params.len();
        if arities.contains(&new_arity) {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "change-signature on '{}': new arity {} collides with an existing clause",
                    def.id, new_arity
                ),
            ));
            return;
        }
        let param_text = append_params
            .iter()
            .map(|(n, t, _)| format!("({} {})", n, t))
            .collect::<Vec<_>>()
            .join(" ");
        let insert_pos = def_span.start + plist_expr.span.end.saturating_sub(1);
        let prefix = if specs.is_empty() { "" } else { " " };
        edits.push(ResolvedEdit {
            operation: index,
            file: def_file.to_owned(),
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
                primary
            } else {
                r.file.as_str()
            };
            let Some(rs) = content_of(ref_file) else {
                continue;
            };
            let Some((_, close_pos, _, call_items)) =
                parse_call_site(rs, ref_file, r.span, &def.id, index, diagnostics)
            else {
                return;
            };
            if call_items.len() - 1 != target_arity {
                continue;
            }
            edits.push(ResolvedEdit {
                operation: index,
                file: ref_file.to_owned(),
                edit: TextEdit {
                    start: close_pos,
                    end: close_pos,
                    replacement: format!(" {}", arg_text),
                },
            });
        }
        return;
    }

    let order_indices: Vec<usize> = if !remove_params.is_empty() {
        let arity_prefix = format!("{}/arity/{}/param/", def.id, target_arity);
        for rname in remove_params {
            if !specs.iter().any(|s| &s.name == rname) {
                diagnostics.push(op_error(
                    index,
                    "LST8006",
                    format!(
                        "parameter '{}' not found on arity {} of '{}'",
                        rname, target_arity, def.id
                    ),
                ));
                return;
            }
            let param_id = format!("{}{}", arity_prefix, rname);
            if inspection
                .references
                .iter()
                .any(|r| r.target.as_deref() == Some(param_id.as_str()))
            {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!(
                        "cannot remove parameter '{}' because it is still referenced in arity {} of '{}'",
                        rname, target_arity, def.id
                    ),
                ));
                return;
            }
        }
        let kept: Vec<usize> = specs
            .iter()
            .enumerate()
            .filter(|(_, s)| !remove_params.contains(&s.name))
            .map(|(i, _)| i)
            .collect();
        if kept.len() != target_arity && arities.contains(&kept.len()) {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "change-signature on '{}': new arity {} collides with an existing clause",
                    def.id,
                    kept.len()
                ),
            ));
            return;
        }
        kept
    } else {
        if reorder_params.len() != specs.len() {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "reorderParams must list all {} parameters of arity {} of '{}'",
                    specs.len(),
                    target_arity,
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
            let Some(pos) = specs.iter().position(|s| &s.name == name) else {
                diagnostics.push(op_error(
                    index,
                    "LST8006",
                    format!(
                        "parameter '{}' not found on arity {} of '{}'",
                        name, target_arity, def.id
                    ),
                ));
                return;
            };
            idxs.push(pos);
        }
        idxs
    };

    let mut param_slices = Vec::with_capacity(plist.len());
    for pe in plist {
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
        file: def_file.to_owned(),
        edit: TextEdit {
            start: def_span.start + plist_expr.span.start,
            end: def_span.start + plist_expr.span.end,
            replacement: format!("({})", new_params),
        },
    });
    for r in &inspection.references {
        if r.target.as_deref() != Some(def.id.as_str()) || r.kind != "call" {
            continue;
        }
        let ref_file = if r.file.is_empty() {
            primary
        } else {
            r.file.as_str()
        };
        let Some(rs) = content_of(ref_file) else {
            continue;
        };
        let Some((open_pos, close_pos, call_slice, call_items)) =
            parse_call_site(rs, ref_file, r.span, &def.id, index, diagnostics)
        else {
            return;
        };
        let args = &call_items[1..];
        if args.len() != target_arity {
            continue;
        }
        let Some(callee_slice) = call_slice.get(call_items[0].span.start..call_items[0].span.end)
        else {
            continue;
        };
        let mut arg_slices = Vec::with_capacity(args.len());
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
            file: ref_file.to_owned(),
            edit: TextEdit {
                start: open_pos,
                end: close_pos + 1,
                replacement,
            },
        });
    }
}

pub(super) fn resolve_defn_form_span(def_src: &str, def_file: &str, reported: Span) -> Span {
    if let Some(slice) = def_src.get(reported.start..reported.end) {
        let parsed = parse_source(&SourceFile::new(def_file.to_owned(), slice.to_owned()));
        if !has_errors(&parsed.diagnostics)
            && parsed.expressions.len() == 1
            && parsed.expressions[0]
                .as_list()
                .and_then(|l| l.first())
                .and_then(crate::ast::Expr::as_symbol)
                == Some("defn")
        {
            return reported;
        }
    }
    let full = parse_source(&SourceFile::new(def_file.to_owned(), def_src.to_owned()));
    full.expressions
        .into_iter()
        .find(|expr| {
            expr.span.start <= reported.start
                && reported.end <= expr.span.end
                && expr
                    .as_list()
                    .and_then(|l| l.first())
                    .and_then(crate::ast::Expr::as_symbol)
                    == Some("defn")
        })
        .map_or(reported, |expr| expr.span)
}

pub(super) struct ParamSpec {
    pub(super) name: String,
    pub(super) ty: String,
    pub(super) default: Option<String>,
}

pub(super) fn is_multi_arity_clause(expr: &crate::ast::Expr) -> bool {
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

pub(super) fn parse_param_specs(
    param_list: &[crate::ast::Expr],
    def_slice: &str,
) -> Result<(Vec<ParamSpec>, usize), String> {
    let mut specs = Vec::with_capacity(param_list.len());
    let mut min_arity = 0usize;
    let mut saw_default = false;
    for pe in param_list {
        let Some(items) = pe.as_list() else {
            return Err("encountered unsupported parameter shape".to_owned());
        };
        if items.first().is_some_and(|e| e.is_symbol("&")) {
            return Err("does not support rest parameters".to_owned());
        }
        if items.len() != 2 && items.len() != 3 {
            return Err("encountered unsupported parameter shape".to_owned());
        }
        let Some(name) = items[0].as_symbol() else {
            return Err("encountered non-symbol parameter name".to_owned());
        };
        let Some(ty) = def_slice.get(items[1].span.start..items[1].span.end) else {
            return Err("encountered out-of-bounds parameter type span".to_owned());
        };
        let default = if items.len() == 3 {
            saw_default = true;
            let Some(def_expr) = def_slice.get(items[2].span.start..items[2].span.end) else {
                return Err("encountered out-of-bounds default parameter span".to_owned());
            };
            Some(def_expr.to_owned())
        } else {
            if saw_default {
                return Err("encountered required parameter after default parameter".to_owned());
            }
            min_arity += 1;
            None
        };
        specs.push(ParamSpec {
            name: name.to_owned(),
            ty: ty.to_owned(),
            default,
        });
    }
    Ok((specs, min_arity))
}

pub(super) fn parse_multi_arity_clauses<'a>(
    items: &'a [crate::ast::Expr],
    def_slice: &'a str,
) -> Option<Vec<(Vec<ParamSpec>, Vec<&'a str>)>> {
    if items.first().and_then(crate::ast::Expr::as_symbol) != Some("defn") {
        return None;
    }
    let pub_off = usize::from(items.get(1).is_some_and(|e| e.is_symbol("pub")));
    if items.len() < 3 + pub_off || !is_multi_arity_clause(&items[2 + pub_off]) {
        return None;
    }
    let mut seen_arities = std::collections::HashSet::new();
    let mut clauses = Vec::new();
    for clause_expr in &items[2 + pub_off..] {
        if !is_multi_arity_clause(clause_expr) {
            return None;
        }
        let clause = clause_expr.as_list()?;
        let plist = clause[0].as_list()?;
        let (specs, min_arity) = parse_param_specs(plist, def_slice).ok()?;
        if min_arity != specs.len() || !seen_arities.insert(specs.len()) {
            return None;
        }
        let mut body_start = 2;
        if clause
            .get(body_start)
            .and_then(crate::ast::Expr::head_symbol)
            == Some("effects")
        {
            body_start += 1;
        }
        let body_exprs = &clause[body_start..];
        if body_exprs.is_empty() {
            return None;
        }
        let mut body_slices = Vec::with_capacity(body_exprs.len());
        for b in body_exprs {
            body_slices.push(def_slice.get(b.span.start..b.span.end)?);
        }
        clauses.push((specs, body_slices));
    }
    Some(clauses)
}
