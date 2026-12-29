use super::*;

pub(in crate::patch) fn resolve_inline_function(
    index: usize,
    id: &str,
    remove_def: bool,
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
            "inline-function requires a resolved symbol graph",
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
                "inline-function requires a function definition, got {}",
                def.kind
            ),
        ));
        return;
    }
    if def.name == "main" {
        diagnostics.push(op_error(
            index,
            "LST8007",
            "inline-function cannot inline main",
        ));
        return;
    }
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
    let Some(def_src) = content_of(&def_file) else {
        diagnostics.push(op_error(
            index,
            "LST8004",
            format!("source unavailable for '{}'", def_file),
        ));
        return;
    };
    // Multi-arity definitions report clause 0's span in `inspect`; recover the
    // enclosing top-level `(defn ...)` span so both parsing and `removeDef`
    // target the full definition.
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
    let parsed_def = parse_source(&SourceFile::new(def_file.clone(), def_slice.to_owned()));
    if has_errors(&parsed_def.diagnostics) || parsed_def.expressions.len() != 1 {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("could not parse definition for '{}'", def.id),
        ));
        return;
    }
    let Some(items) = parsed_def.expressions[0].as_list() else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("definition '{}' is not a defn form", def.id),
        ));
        return;
    };
    if items.first().and_then(crate::ast::Expr::as_symbol) != Some("defn") {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("inline-function only supports defn forms ('{}')", def.id),
        ));
        return;
    }
    let Some(header) = parse_defn_header(items) else {
        let Some(clauses) = parse_multi_arity_clauses(items, def_slice) else {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "inline-function does not support ambiguous or unsupported multi-arity '{}'",
                    def.id
                ),
            ));
            return;
        };
        let mut call_refs = Vec::new();
        for r in &inspection.references {
            if r.target.as_deref() != Some(def.id.as_str()) {
                continue;
            }
            if r.owner == def.id {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!(
                        "inline-function cannot inline recursive function '{}'",
                        def.id
                    ),
                ));
                return;
            }
            if r.kind != "call" {
                if remove_def {
                    diagnostics.push(op_error(
                        index,
                        "LST8007",
                        format!(
                            "cannot remove '{}' while non-call {} reference exists in {}",
                            def.id, r.kind, r.owner
                        ),
                    ));
                    return;
                }
                continue;
            }
            call_refs.push(r);
        }
        for r in call_refs {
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
            let Some((params, body_slices)) = clauses.iter().find(|(p, _)| p.len() == args.len())
            else {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!(
                        "call site arity {} does not match any clause of multi-arity '{}'",
                        args.len(),
                        def.id
                    ),
                ));
                return;
            };
            let body_joined = body_slices.join("\n  ");
            let replacement = if params.is_empty() {
                if body_slices.len() == 1 {
                    body_slices[0].to_owned()
                } else {
                    format!("(do\n  {})", body_joined)
                }
            } else {
                let mut bindings = Vec::with_capacity(params.len());
                for (spec, arg) in params.iter().zip(args.iter()) {
                    let Some(arg_slice) = call_slice.get(arg.span.start..arg.span.end) else {
                        diagnostics.push(op_error(
                            index,
                            "LST8004",
                            format!("call argument span out of bounds for '{}'", def.id),
                        ));
                        return;
                    };
                    bindings.push(format!("({} {} {})", spec.name, spec.ty, arg_slice));
                }
                format!("(let ({})\n  {})", bindings.join(" "), body_joined)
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
        if remove_def {
            edits.push(ResolvedEdit {
                operation: index,
                file: def_file,
                edit: deletion_edit_for_form(def_src, def_span.start, def_span.end),
            });
        }
        return;
    };
    let existing_params: Vec<_> = inspection
        .definitions
        .iter()
        .filter(|d| d.kind == "parameter" && d.owner.as_deref() == Some(def.id.as_str()))
        .collect();
    let type_params = header.type_params;
    let lifetime_params = header.lifetimes;
    let params_idx = header.params_idx;
    let Some(param_list) = items[params_idx].as_list() else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!(
                "inline-function could not read parameter list for '{}'",
                def.id
            ),
        ));
        return;
    };
    let (param_specs, min_arity) = match parse_param_specs(param_list, def_slice) {
        Ok(parsed) => parsed,
        Err(msg) => {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!("inline-function {} on '{}'", msg, def.id),
            ));
            return;
        }
    };
    if param_specs.len() != existing_params.len()
        || param_specs
            .iter()
            .zip(existing_params.iter())
            .any(|(spec, p_def)| spec.name != p_def.name)
    {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!(
                "inline-function parameter metadata mismatch on '{}'",
                def.id
            ),
        ));
        return;
    }
    let mut body_start = params_idx + 2;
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
            format!("function '{}' has no body to inline", def.id),
        ));
        return;
    }
    let mut body_slices: Vec<&str> = Vec::with_capacity(body_exprs.len());
    for b in body_exprs {
        let Some(slice) = def_slice.get(b.span.start..b.span.end) else {
            diagnostics.push(op_error(
                index,
                "LST8004",
                format!("body span out of bounds in '{}'", def.id),
            ));
            return;
        };
        body_slices.push(slice);
    }
    let mut call_refs = Vec::new();
    for r in &inspection.references {
        if r.target.as_deref() != Some(def.id.as_str()) {
            continue;
        }
        if r.owner == def.id {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "inline-function cannot inline recursive function '{}'",
                    def.id
                ),
            ));
            return;
        }
        if r.kind != "call" {
            if remove_def {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!(
                        "cannot remove '{}' while non-call {} reference exists in {}",
                        def.id, r.kind, r.owner
                    ),
                ));
                return;
            }
            continue;
        }
        call_refs.push(r);
    }
    for r in call_refs {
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
        let body_joined = body_slices.join("\n  ");
        let replacement = if param_specs.is_empty() {
            if body_slices.len() == 1 {
                body_slices[0].to_owned()
            } else {
                format!("(do\n  {})", body_joined)
            }
        } else {
            let mut inferred_tps: std::collections::HashMap<String, String> =
                std::collections::HashMap::new();
            if !type_params.is_empty() {
                let tp_set: std::collections::HashSet<&str> =
                    type_params.iter().map(String::as_str).collect();
                for (spec, arg) in param_specs.iter().zip(args.iter()) {
                    let pty = spec.ty.as_str();
                    let abs_start = open_pos + arg.span.start;
                    let abs_end = open_pos + arg.span.end;
                    let inferred = if let Some(prog) = input.checked_program
                        && let Some(ast_ty) =
                            find_expr_type_by_span(prog, &ref_file, Span::new(abs_start, abs_end))
                    {
                        Some(ast_ty.to_string())
                    } else if let Some(ref_ty) = inspection
                        .references
                        .iter()
                        .find(|rr| {
                            let rf = if rr.file.is_empty() {
                                primary
                            } else {
                                rr.file.as_str()
                            };
                            rf == ref_file && rr.span.start == abs_start && rr.span.end == abs_end
                        })
                        .map(|rr| rr.ty.as_str())
                        .filter(|t| !t.is_empty())
                    {
                        Some(ref_ty.to_owned())
                    } else if let Some(arg_slice) = call_slice.get(arg.span.start..arg.span.end) {
                        if arg_slice.parse::<i64>().is_ok() {
                            Some("i64".to_owned())
                        } else if arg_slice.parse::<f64>().is_ok() {
                            Some("f64".to_owned())
                        } else if arg_slice == "true" || arg_slice == "false" {
                            Some("bool".to_owned())
                        } else if arg_slice.starts_with('"') {
                            Some("str".to_owned())
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(arg_ty) = inferred {
                        let pat_stripped = if lifetime_params.is_empty() {
                            pty.trim().to_owned()
                        } else {
                            strip_callee_lifetimes(pty.trim(), &lifetime_params)
                        };
                        if !match_type_pattern(
                            &pat_stripped,
                            arg_ty.trim(),
                            &tp_set,
                            &mut inferred_tps,
                        ) {
                            diagnostics.push(op_error(
                                index,
                                "LST8007",
                                format!(
                                    "inline-function encountered conflicting generic instantiation at call site of '{}'",
                                    def.id
                                ),
                            ));
                            return;
                        }
                    }
                }
                for tp in &type_params {
                    if !inferred_tps.contains_key(tp) {
                        diagnostics.push(op_error(
                            index,
                            "LST8007",
                            format!(
                                "inline-function could not infer concrete type for generic parameter '{}' at call site of '{}'",
                                tp, def.id
                            ),
                        ));
                        return;
                    }
                }
            }
            let mut bindings = Vec::with_capacity(param_specs.len());
            for (idx, spec) in param_specs.iter().enumerate() {
                let value_slice = if let Some(arg) = args.get(idx) {
                    let Some(arg_slice) = call_slice.get(arg.span.start..arg.span.end) else {
                        diagnostics.push(op_error(
                            index,
                            "LST8004",
                            format!("call argument span out of bounds for '{}'", def.id),
                        ));
                        return;
                    };
                    arg_slice
                } else if let Some(default_expr) = spec.default.as_deref() {
                    default_expr
                } else {
                    diagnostics.push(op_error(
                        index,
                        "LST8007",
                        format!(
                            "missing required argument '{}' at call site of '{}'",
                            spec.name, def.id
                        ),
                    ));
                    return;
                };
                let eff_ty = if inferred_tps.is_empty() {
                    spec.ty.clone()
                } else {
                    substitute_type_text(&spec.ty, &inferred_tps)
                };
                let eff_ty = if lifetime_params.is_empty() {
                    eff_ty
                } else {
                    strip_callee_lifetimes(&eff_ty, &lifetime_params)
                };
                bindings.push(format!("({} {} {})", spec.name, eff_ty, value_slice));
            }
            format!("(let ({})\n  {})", bindings.join(" "), body_joined)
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
    if remove_def {
        edits.push(ResolvedEdit {
            operation: index,
            file: def_file,
            edit: deletion_edit_for_form(def_src, def.span.start, def.span.end),
        });
    }
}

fn strip_callee_lifetimes(ty_text: &str, lifetimes: &[String]) -> String {
    let mut out = ty_text.to_owned();
    for lt in lifetimes {
        if lt == "'static" || lt == "'_" {
            continue;
        }
        out = out.replace(&format!("(str {lt})"), "str");
        out = out.replace(&format!("(ref {lt} "), "(ref ");
        out = out.replace(&format!("(mutref {lt} "), "(mutref ");
        let mut rebuilt = String::with_capacity(out.len());
        let mut token = String::new();
        let flush = |tok: &mut String, dst: &mut String| {
            if tok.is_empty() {
                return;
            }
            if tok == lt {
                dst.push_str("'_");
            } else {
                dst.push_str(tok);
            }
            tok.clear();
        };
        for ch in out.chars() {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '\'' {
                token.push(ch);
            } else {
                flush(&mut token, &mut rebuilt);
                rebuilt.push(ch);
            }
        }
        flush(&mut token, &mut rebuilt);
        out = rebuilt;
    }
    out
}

fn match_type_pattern(
    pat: &str,
    actual: &str,
    tp_set: &std::collections::HashSet<&str>,
    subs: &mut std::collections::HashMap<String, String>,
) -> bool {
    if tp_set.contains(pat) {
        if let Some(prev) = subs.get(pat) {
            return prev == actual;
        }
        subs.insert(pat.to_owned(), actual.to_owned());
        return true;
    }
    for prefix in ["(ref ", "(mutref ", "(vec "] {
        if let Some(pi) = pat.strip_prefix(prefix).and_then(|s| s.strip_suffix(')')) {
            if let Some(ai) = actual
                .strip_prefix(prefix)
                .and_then(|s| s.strip_suffix(')'))
            {
                return match_type_pattern(pi.trim(), ai.trim(), tp_set, subs);
            }
            return true;
        }
    }
    true
}

fn substitute_type_text(ty_text: &str, subs: &std::collections::HashMap<String, String>) -> String {
    let mut out = String::with_capacity(ty_text.len() + 8);
    let mut token = String::new();
    let flush = |tok: &mut String, dst: &mut String| {
        if tok.is_empty() {
            return;
        }
        if let Some(repl) = subs.get(tok.as_str()) {
            dst.push_str(repl);
        } else {
            dst.push_str(tok);
        }
        tok.clear();
    };
    for ch in ty_text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '\'' || ch == '/' {
            token.push(ch);
        } else {
            flush(&mut token, &mut out);
            out.push(ch);
        }
    }
    flush(&mut token, &mut out);
    out
}
