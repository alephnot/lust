use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_extract_function(
    index: usize,
    start: usize,
    end: usize,
    name: &str,
    explicit_params: Option<&[(String, String)]>,
    explicit_return_type: Option<&str>,
    input: &ResolveInput<'_>,
    edits: &mut Vec<ResolvedEdit>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let text = input.text;
    let primary = input.path.to_owned();
    if !valid_span(text, start, end) || start == end {
        diagnostics.push(invalid_span_diagnostic(index, start, end, text.len()));
        return;
    }
    let Some(enclosing) = input
        .top_level
        .iter()
        .find(|d| d.span.start <= start && end <= d.span.end)
    else {
        diagnostics.push(op_error(
            index,
            "LST8004",
            "extract-function span must lie inside a single top-level definition",
        ));
        return;
    };
    let raw_slice = &text[start..end];
    let lead_ws = raw_slice.len() - raw_slice.trim_start().len();
    let trail_ws = raw_slice.len() - raw_slice.trim_end().len();
    let expr_span = Span::new(start + lead_ws, end - trail_ws);
    let body = raw_slice.trim();

    let (params, mutref_names, mutref_ref_spans): (
        Vec<(String, String)>,
        std::collections::HashSet<String>,
        Vec<Span>,
    ) = if let Some(explicit) = explicit_params {
        (
            explicit.to_vec(),
            std::collections::HashSet::new(),
            Vec::new(),
        )
    } else {
        let Some(inspection) = input.inspection else {
            diagnostics.push(op_error(
                index,
                "LST8011",
                "extract-function parameter inference requires a resolved symbol graph",
            ));
            return;
        };
        let def_index = inspection.def_index();
        let mut mutated_targets = std::collections::HashSet::new();
        let mut refs_by_target: std::collections::HashMap<&str, Vec<Span>> =
            std::collections::HashMap::new();
        for r in &inspection.references {
            let ref_file = if r.file.is_empty() {
                primary.as_str()
            } else {
                r.file.as_str()
            };
            if ref_file == primary
                && r.span.start >= expr_span.start
                && r.span.end <= expr_span.end
                && let Some(target_id) = r.target.as_deref()
            {
                if r.kind == "write" {
                    mutated_targets.insert(target_id);
                }
                refs_by_target.entry(target_id).or_default().push(r.span);
            }
        }
        let mut seen = std::collections::HashSet::new();
        let mut inferred = Vec::new();
        let mut promoted_names = std::collections::HashSet::new();
        let mut ref_spans = Vec::new();
        for r in &inspection.references {
            let ref_file = if r.file.is_empty() {
                primary.as_str()
            } else {
                r.file.as_str()
            };
            if ref_file != primary || r.span.start < expr_span.start || r.span.end > expr_span.end {
                continue;
            }
            let Some(target_id) = r.target.as_deref() else {
                continue;
            };
            if !seen.insert(target_id) {
                continue;
            }
            let Some(&def_idx) = def_index.get(target_id) else {
                continue;
            };
            let def = &inspection.definitions[def_idx];
            if !matches!(
                def.kind,
                "parameter"
                    | "local"
                    | "mutable-local"
                    | "match-binding"
                    | "for-binding"
                    | "mutable-for-binding"
            ) {
                continue;
            }
            if def.span.start >= expr_span.start && def.span.end <= expr_span.end {
                continue;
            }
            let Some(sig) = def.signature.as_deref() else {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!("could not infer type for captured binding '{}'", def.name),
                ));
                return;
            };
            if mutated_targets.contains(target_id)
                && !sig.starts_with("(mutref ")
                && !sig.starts_with("(ref ")
            {
                promoted_names.insert(def.name.clone());
                inferred.push((def.name.clone(), format!("(mutref {sig})")));
                if let Some(spans) = refs_by_target.get(target_id) {
                    ref_spans.extend_from_slice(spans);
                }
            } else {
                inferred.push((def.name.clone(), sig.to_owned()));
            }
        }
        if !ref_spans.is_empty() {
            ref_spans.sort_by_key(|s| (s.start, s.end));
            ref_spans.dedup();
            for pair in ref_spans.windows(2) {
                if pair[0].end > pair[1].start {
                    diagnostics.push(op_error(
                        index,
                        "LST8007",
                        "overlapping mutated capture spans cannot be rewritten automatically; pass explicit \"params\"",
                    ));
                    return;
                }
            }
        }
        (inferred, promoted_names, ref_spans)
    };

    let body = if mutref_ref_spans.is_empty() {
        body.to_owned()
    } else {
        let mut rewritten = body.to_owned();
        for sp in mutref_ref_spans.iter().rev() {
            let rel_s = sp.start - expr_span.start;
            let rel_e = sp.end - expr_span.start;
            let ident = rewritten[rel_s..rel_e].to_owned();
            rewritten.replace_range(rel_s..rel_e, &format!("(deref {ident})"));
        }
        rewritten
    };

    let return_type: String = if let Some(explicit) = explicit_return_type {
        explicit.to_owned()
    } else {
        let Some(program) = input.checked_program else {
            diagnostics.push(op_error(
                index,
                "LST8011",
                "extract-function return-type inference requires a checked program",
            ));
            return;
        };
        let Some(ty) = find_expr_type_by_span(program, primary.as_str(), expr_span) else {
            diagnostics.push(op_error(
                index,
                "LST8007",
                "could not infer returnType for the selected span; pass \"returnType\" explicitly",
            ));
            return;
        };
        ty.to_string()
    };

    let param_list = params
        .iter()
        .map(|(pn, pt)| format!("({} {})", pn, pt))
        .collect::<Vec<_>>()
        .join(" ");
    let call_args = params
        .iter()
        .map(|(pn, _)| {
            if mutref_names.contains(pn) {
                format!("(mutref {pn})")
            } else {
                pn.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let new_fn = format!(
        "(defn {} ({}) {}\n  {})\n\n",
        name, param_list, return_type, body
    );
    let call_site = if call_args.is_empty() {
        format!("({})", name)
    } else {
        format!("({} {})", name, call_args)
    };
    edits.push(ResolvedEdit {
        operation: index,
        file: primary.clone(),
        edit: TextEdit {
            start: enclosing.span.start,
            end: enclosing.span.start,
            replacement: new_fn,
        },
    });
    edits.push(ResolvedEdit {
        operation: index,
        file: primary,
        edit: TextEdit {
            start,
            end,
            replacement: call_site,
        },
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_extract_constant(
    index: usize,
    start: usize,
    end: usize,
    name: &str,
    explicit_type: Option<&str>,
    input: &ResolveInput<'_>,
    edits: &mut Vec<ResolvedEdit>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let text = input.text;
    let primary = input.path.to_owned();
    if !valid_span(text, start, end) || start == end {
        diagnostics.push(invalid_span_diagnostic(index, start, end, text.len()));
        return;
    }
    let Some(enclosing) = input
        .top_level
        .iter()
        .find(|d| d.span.start <= start && end <= d.span.end)
    else {
        diagnostics.push(op_error(
            index,
            "LST8004",
            "extract-constant span must lie inside a single top-level definition",
        ));
        return;
    };
    let raw_slice = &text[start..end];
    let lead_ws = raw_slice.len() - raw_slice.trim_start().len();
    let trail_ws = raw_slice.len() - raw_slice.trim_end().len();
    let expr_span = Span::new(start + lead_ws, end - trail_ws);
    let expr_text = raw_slice.trim();
    if expr_text.is_empty() {
        diagnostics.push(invalid_span_diagnostic(index, start, end, text.len()));
        return;
    }
    let const_type = if let Some(explicit) = explicit_type {
        explicit.to_owned()
    } else if let Some(prog) = input.checked_program
        && let Some(ty) = find_expr_type_by_span(prog, &primary, expr_span)
    {
        ty.to_string()
    } else if expr_text.parse::<i64>().is_ok() {
        "i64".to_owned()
    } else if expr_text.parse::<f64>().is_ok() {
        "f64".to_owned()
    } else if expr_text == "true" || expr_text == "false" {
        "bool".to_owned()
    } else if expr_text.starts_with('"') && expr_text.ends_with('"') {
        "str".to_owned()
    } else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            "extract-constant could not infer a type for the selected expression; pass \"type\" explicitly",
        ));
        return;
    };
    edits.push(ResolvedEdit {
        operation: index,
        file: primary.clone(),
        edit: TextEdit {
            start: enclosing.span.start,
            end: enclosing.span.start,
            replacement: format!("(defconst {} {} {})\n\n", name, const_type, expr_text),
        },
    });
    edits.push(ResolvedEdit {
        operation: index,
        file: primary,
        edit: TextEdit {
            start,
            end,
            replacement: name.to_owned(),
        },
    });
}

fn find_expr_type_by_span<'a>(
    program: &'a crate::typed::CheckedProgram,
    file: &str,
    target: Span,
) -> Option<&'a crate::types::Type> {
    fn walk(expr: &crate::typed::TypedExpr, target: Span) -> Option<&crate::types::Type> {
        use crate::typed::TypedExprKind;
        if expr.span == target && !matches!(expr.ty, crate::types::Type::Error) {
            return Some(&expr.ty);
        }
        match &expr.kind {
            TypedExprKind::Do(items)
            | TypedExprKind::TupleLiteral(items)
            | TypedExprKind::Vector {
                elements: items, ..
            }
            | TypedExprKind::ArrayLiteral {
                elements: items, ..
            }
            | TypedExprKind::Format { args: items, .. }
            | TypedExprKind::Math { args: items, .. }
            | TypedExprKind::CollOp { args: items, .. }
            | TypedExprKind::Builtin { args: items, .. }
            | TypedExprKind::Call { args: items, .. }
            | TypedExprKind::LetrecCall { args: items, .. }
            | TypedExprKind::MakeEnum { args: items, .. }
            | TypedExprKind::NumericTower { args: items, .. }
            | TypedExprKind::SExprOp { args: items, .. }
            | TypedExprKind::Persistent { args: items, .. }
            | TypedExprKind::Prop { args: items, .. }
            | TypedExprKind::ThreadScope(items) => items.iter().find_map(|i| walk(i, target)),
            TypedExprKind::Let { bindings, body } => bindings
                .iter()
                .find_map(|b| walk(&b.value, target))
                .or_else(|| walk(body, target)),
            TypedExprKind::Letrec { bindings, body, .. } => bindings
                .iter()
                .find_map(|b| walk(&b.body, target))
                .or_else(|| walk(body, target)),
            TypedExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => walk(condition, target)
                .or_else(|| walk(then_branch, target))
                .or_else(|| walk(else_branch, target)),
            TypedExprKind::While { condition, body }
            | TypedExprKind::Binary {
                left: condition,
                right: body,
                ..
            }
            | TypedExprKind::Cmp {
                left: condition,
                right: body,
            }
            | TypedExprKind::Assign {
                target: condition,
                value: body,
            }
            | TypedExprKind::Push {
                vector: condition,
                value: body,
            }
            | TypedExprKind::Index {
                vector: condition,
                index: body,
            }
            | TypedExprKind::IndexRef {
                vector: condition,
                index: body,
            }
            | TypedExprKind::IndexMut {
                vector: condition,
                index: body,
            }
            | TypedExprKind::UnwindProtect {
                body: condition,
                cleanup: body,
            }
            | TypedExprKind::SortBy {
                vector: condition,
                comparator: body,
            }
            | TypedExprKind::Range {
                lo: condition,
                hi: body,
            }
            | TypedExprKind::MapGet {
                map: condition,
                key: body,
                ..
            }
            | TypedExprKind::MapContains {
                map: condition,
                key: body,
            }
            | TypedExprKind::MapRemove {
                map: condition,
                key: body,
            }
            | TypedExprKind::SetInsert {
                set: condition,
                element: body,
            }
            | TypedExprKind::SetRemove {
                set: condition,
                element: body,
            }
            | TypedExprKind::ArrayGet {
                array: condition,
                index: body,
            }
            | TypedExprKind::RcMutSet {
                cell: condition,
                value: body,
            }
            | TypedExprKind::ArcMutSet {
                cell: condition,
                value: body,
            }
            | TypedExprKind::RcMutWith {
                cell: condition,
                callback: body,
                ..
            }
            | TypedExprKind::ArcMutWith {
                cell: condition,
                callback: body,
            }
            | TypedExprKind::OrRecover {
                result: condition,
                handler: body,
            }
            | TypedExprKind::CondErr {
                kind: condition,
                message: body,
            }
            | TypedExprKind::AsyncSelect {
                first: condition,
                second: body,
            }
            | TypedExprKind::AsyncTimeout {
                future: condition,
                timeout_ms: body,
            } => walk(condition, target).or_else(|| walk(body, target)),
            TypedExprKind::For { iterable, body, .. } => {
                walk(iterable, target).or_else(|| walk(body, target))
            }
            TypedExprKind::Match { scrutinee, arms } => walk(scrutinee, target).or_else(|| {
                arms.iter().find_map(|a| {
                    a.guard
                        .as_ref()
                        .and_then(|g| walk(g, target))
                        .or_else(|| walk(&a.body, target))
                })
            }),
            TypedExprKind::ClosureCall { callee, args } => {
                walk(callee, target).or_else(|| args.iter().find_map(|a| walk(a, target)))
            }
            TypedExprKind::Make { fields, base, .. } => base
                .as_deref()
                .and_then(|b| walk(b, target))
                .or_else(|| fields.iter().find_map(|(_, v)| walk(v, target))),
            TypedExprKind::Swap {
                vector: a,
                first: b,
                second: c,
            }
            | TypedExprKind::ArraySet {
                array: a,
                index: b,
                value: c,
            }
            | TypedExprKind::MapInsert {
                map: a,
                key: b,
                value: c,
            }
            | TypedExprKind::DynamicWind {
                before: a,
                thunk: b,
                after: c,
            }
            | TypedExprKind::WithRestarts {
                max_retries: a,
                action: b,
                handler: c,
            } => walk(a, target)
                .or_else(|| walk(b, target))
                .or_else(|| walk(c, target)),
            TypedExprKind::Try {
                operand, map_err, ..
            } => walk(operand, target).or_else(|| map_err.as_deref().and_then(|m| walk(m, target))),
            TypedExprKind::ResultCombinator {
                result, operand, ..
            } => walk(result, target).or_else(|| operand.as_deref().and_then(|o| walk(o, target))),
            TypedExprKind::Stream {
                handle, operand, ..
            } => walk(handle, target).or_else(|| operand.as_deref().and_then(|o| walk(o, target))),
            TypedExprKind::Closure { body: inner, .. }
            | TypedExprKind::BoxClosure(inner)
            | TypedExprKind::Yield(inner)
            | TypedExprKind::GenNext(inner)
            | TypedExprKind::Await(inner)
            | TypedExprKind::BlockOn(inner)
            | TypedExprKind::SpawnLocal(inner)
            | TypedExprKind::ThreadSpawn(inner)
            | TypedExprKind::ThreadJoin(inner)
            | TypedExprKind::ThreadFinished(inner)
            | TypedExprKind::Assert(inner)
            | TypedExprKind::Panic(inner)
            | TypedExprKind::UnaryMinus(inner)
            | TypedExprKind::Not(inner)
            | TypedExprKind::Sqrt(inner)
            | TypedExprKind::Deref(inner)
            | TypedExprKind::Clone(inner)
            | TypedExprKind::Len(inner)
            | TypedExprKind::Cast { base: inner, .. }
            | TypedExprKind::Ref { base: inner, .. }
            | TypedExprKind::Field { base: inner, .. }
            | TypedExprKind::TupleGet { tuple: inner, .. }
            | TypedExprKind::Pop { vector: inner }
            | TypedExprKind::Sort { vector: inner }
            | TypedExprKind::ArrayLen(inner)
            | TypedExprKind::ArrayToVec(inner)
            | TypedExprKind::ArrayRepeat { value: inner, .. }
            | TypedExprKind::ToLeBytes(inner)
            | TypedExprKind::ToString(inner)
            | TypedExprKind::StringCoerce { expr: inner }
            | TypedExprKind::StrBorrowCoerce { expr: inner }
            | TypedExprKind::IndexCoerce { expr: inner }
            | TypedExprKind::Print { expr: inner, .. }
            | TypedExprKind::RcNew(inner)
            | TypedExprKind::RcMutNew(inner)
            | TypedExprKind::ArcNew(inner)
            | TypedExprKind::ArcMutNew(inner)
            | TypedExprKind::Return(Some(inner)) => walk(inner, target),
            TypedExprKind::Variable(_)
            | TypedExprKind::Integer(_)
            | TypedExprKind::Float(_)
            | TypedExprKind::Bool(_)
            | TypedExprKind::Char(_)
            | TypedExprKind::String(_)
            | TypedExprKind::Pass
            | TypedExprKind::Const(_)
            | TypedExprKind::Break
            | TypedExprKind::Continue
            | TypedExprKind::FnValue { .. }
            | TypedExprKind::SizeOf(_)
            | TypedExprKind::AlignOf(_)
            | TypedExprKind::IncludeBytes { .. }
            | TypedExprKind::IncludeStr(_)
            | TypedExprKind::HashMapNew
            | TypedExprKind::HashSetNew
            | TypedExprKind::SExprQuote(_)
            | TypedExprKind::Return(None) => None,
        }
    }

    let mod_paths: std::collections::HashMap<&str, &str> = program
        .modules
        .iter()
        .map(|m| (m.name.as_str(), m.path.as_str()))
        .collect();
    for f in &program.functions {
        let fpath = mod_paths.get(f.module.as_str()).copied().unwrap_or("");
        if !fpath.is_empty() && fpath != file {
            continue;
        }
        if let Some(ty) = walk(&f.body, target) {
            return Some(ty);
        }
    }
    None
}

pub(super) fn parse_call_site(
    rs: &str,
    ref_file: &str,
    call_span: Span,
    def_id: &str,
    index: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<(usize, usize, String, Vec<crate::ast::Expr>)> {
    let mut open_pos = call_span.start;
    let bytes = rs.as_bytes();
    while open_pos > 0 && bytes[open_pos - 1].is_ascii_whitespace() {
        open_pos -= 1;
    }
    if open_pos == 0 || !matches!(bytes[open_pos - 1], b'(' | b'[') {
        diagnostics.push(op_error(
            index,
            "LST8008",
            format!(
                "could not locate opening parenthesis for call to '{}'",
                def_id
            ),
        ));
        return None;
    }
    open_pos -= 1;
    let Some(close_pos) = find_enclosing_close_paren(rs, call_span.end) else {
        diagnostics.push(op_error(
            index,
            "LST8008",
            format!(
                "could not locate closing parenthesis for call to '{}'",
                def_id
            ),
        ));
        return None;
    };
    let Some(call_slice) = rs.get(open_pos..=close_pos) else {
        diagnostics.push(invalid_span_diagnostic(
            index,
            open_pos,
            close_pos + 1,
            rs.len(),
        ));
        return None;
    };
    let parsed_call = parse_source(&SourceFile::new(ref_file.to_owned(), call_slice.to_owned()));
    if has_errors(&parsed_call.diagnostics) || parsed_call.expressions.len() != 1 {
        diagnostics.push(op_error(
            index,
            "LST8008",
            format!("could not parse call site for '{}'", def_id),
        ));
        return None;
    }
    let Some(items) = parsed_call.expressions[0].as_list() else {
        diagnostics.push(op_error(
            index,
            "LST8008",
            format!("could not parse call site for '{}'", def_id),
        ));
        return None;
    };
    Some((open_pos, close_pos, call_slice.to_owned(), items.to_vec()))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_change_signature(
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

pub(super) fn resolve_inline_function(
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

#[allow(clippy::too_many_arguments)]
fn resolve_change_signature_multi_arity(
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

fn resolve_defn_form_span(def_src: &str, def_file: &str, reported: Span) -> Span {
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

struct ParamSpec {
    name: String,
    ty: String,
    default: Option<String>,
}

fn is_multi_arity_clause(expr: &crate::ast::Expr) -> bool {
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

fn parse_param_specs(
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

fn parse_multi_arity_clauses<'a>(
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

struct DefnHeader {
    params_idx: usize,
    type_params: Vec<String>,
    lifetimes: Vec<String>,
}

fn parse_defn_header(items: &[crate::ast::Expr]) -> Option<DefnHeader> {
    if items.first().and_then(crate::ast::Expr::as_symbol) != Some("defn") {
        return None;
    }
    let pub_off = usize::from(items.get(1).is_some_and(|e| e.is_symbol("pub")));
    let name_idx = 1 + pub_off;
    items.get(name_idx).and_then(crate::ast::Expr::as_symbol)?;
    if items.len() < name_idx + 4 {
        return None;
    }
    if is_multi_arity_clause(&items[name_idx + 1]) {
        return None;
    }
    if items.len() >= name_idx + 5
        && let Some(maybe_tp) = items.get(name_idx + 1).and_then(|e| e.as_list())
        && !maybe_tp.is_empty()
        && items.get(name_idx + 2).and_then(|e| e.as_list()).is_some()
    {
        let mut type_params = Vec::new();
        let mut lifetimes = Vec::new();
        let mut valid_header = true;
        for entry in maybe_tp {
            if let Some(sym) = entry.as_symbol() {
                if sym.starts_with('\'') {
                    lifetimes.push(sym.to_owned());
                } else if sym.bytes().next().is_some_and(|b| b.is_ascii_uppercase()) {
                    type_params.push(sym.to_owned());
                } else {
                    valid_header = false;
                    break;
                }
            } else if let Some(bounded) = entry.as_list()
                && bounded.len() >= 2
                && let Some(tp_name) = bounded[0].as_symbol()
                && tp_name
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_uppercase())
            {
                type_params.push(tp_name.to_owned());
            } else {
                valid_header = false;
                break;
            }
        }
        if valid_header {
            return Some(DefnHeader {
                params_idx: name_idx + 2,
                type_params,
                lifetimes,
            });
        }
    }
    items.get(name_idx + 1).and_then(|e| e.as_list())?;
    Some(DefnHeader {
        params_idx: name_idx + 1,
        type_params: Vec::new(),
        lifetimes: Vec::new(),
    })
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

pub(super) fn find_enclosing_close_paren(src: &str, from: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut i = from.min(bytes.len());
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escaped = false;
    let mut in_comment = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_comment {
            if b == b'\n' {
                in_comment = false;
            }
            i += 1;
            continue;
        }
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b';' => in_comment = true,
            b'"' => in_str = true,
            b'(' | b'[' => depth += 1,
            b')' | b']' => {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

pub(super) fn resolve_def_by_id_or_pid<'a>(
    inspection: &'a Inspection,
    id: &str,
    text: &str,
    path: &str,
    foreign_files: &std::collections::HashMap<String, SourceFile>,
    index: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<&'a crate::inspect::DefinitionInfo> {
    if let Some(def) = inspection
        .definitions
        .iter()
        .find(|definition| definition.id == id)
    {
        return Some(def);
    }
    let pid_matches: Vec<_> = inspection
        .definitions
        .iter()
        .filter(|d| {
            let file_key = if d.file.is_empty() {
                path
            } else {
                d.file.as_str()
            };
            let src = if file_key == path {
                Some(text)
            } else {
                foreign_files.get(file_key).map(|sf| sf.text.as_str())
            };
            let slice = src
                .and_then(|s| s.get(d.span.start..d.span.end))
                .unwrap_or(d.name.as_str());
            let hash = sha256_hex(slice);
            format!("{}:{}", d.kind, &hash[..16]) == id
        })
        .collect();
    match pid_matches.len() {
        1 => Some(pid_matches[0]),
        0 => {
            diagnostics.push(
                op_error(
                    index,
                    "LST8006",
                    format!("no graph definition with id or persistentId '{}'", id),
                )
                .help("run lust inspect --summary --json and use an id or persistentId"),
            );
            None
        }
        n => {
            diagnostics.push(
                op_error(
                    index,
                    "LST8006",
                    format!(
                        "persistentId '{}' is ambiguous ({} matching definitions)",
                        id, n
                    ),
                )
                .help("use the path-based id from lust inspect --summary --json"),
            );
            None
        }
    }
}

pub(super) fn resolve_rename(
    index: usize,
    id: &str,
    new_name: &str,
    input: &ResolveInput<'_>,
    edits: &mut Vec<ResolvedEdit>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let text = input.text;
    let inspection = input.inspection;
    let path = input.path;
    let Some(inspection) = inspection else {
        diagnostics.push(op_error(
            index,
            "LST8011",
            "rename requires the reference graph but it is unavailable",
        ));
        return;
    };
    let Some(definition) = resolve_def_by_id_or_pid(
        inspection,
        id,
        text,
        path,
        input.foreign_files,
        index,
        diagnostics,
    ) else {
        return;
    };
    let renameable = matches!(
        definition.kind,
        "function"
            | "letrec-function"
            | "parameter"
            | "local"
            | "mutable-local"
            | "match-binding"
            | "for-binding"
            | "mutable-for-binding"
            | "struct"
            | "enum"
            | "field"
            | "enum-variant"
            | "variant-field"
            | "trait-method"
            | "trait-assoc-type"
            | "impl-method"
            | "const"
            | "trait"
            | "type-alias"
            | "macro"
            | "lifetime"
    );
    if !renameable {
        diagnostics.push(
            op_error(
                index,
                "LST8007",
                format!(
                    "renaming {} definitions is not yet supported",
                    definition.kind
                ),
            )
            .help("rename supports functions, macros, consts, letrec functions, parameters, locals, match/for bindings, structs, enums, type aliases, fields, enum variants, variant fields, traits, trait methods, impl methods, trait associated types, and lifetimes"),
        );
        return;
    }
    let valid_name = match definition.kind {
        "struct" | "enum" | "enum-variant" | "trait" | "trait-assoc-type" | "type-alias" => {
            crate::types::is_type_name(new_name)
        }
        "lifetime" => crate::types::is_decl_lifetime_name(new_name),
        _ => is_value_ident(new_name),
    };
    if !valid_name {
        let (what, hint) = match definition.kind {
            "struct" | "enum" | "enum-variant" | "trait" | "trait-assoc-type" | "type-alias" => (
                "type identifier",
                "use ASCII UpperCamelCase names such as ParseTree or TokenKind",
            ),
            "lifetime" => (
                "lifetime identifier",
                "use a lifetime name such as 'src or 'input ('static and '_ cannot be declared)",
            ),
            _ => (
                "value identifier",
                "use lowercase snake_case ASCII names such as total-count",
            ),
        };
        diagnostics.push(
            op_error(
                index,
                "LST8009",
                format!("'{}' is not a valid Lust {}", new_name, what),
            )
            .help(hint),
        );
        return;
    }
    let Some(name_span) = definition.name_span else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            "the compiler does not know the exact identifier span for this definition",
        ));
        return;
    };
    let old_name = &definition.name;

    // Self-verifying rename: every rewrite target must slice exactly to the
    // symbol being renamed. Macro expansion currently retargets spans to the
    // invocation site, so macro-generated references fail this check and the
    // rename is refused rather than silently corrupting source.
    // Multi-file rename: the graph spans the whole project and the
    // transaction rewrites every file the symbol touches. Each rewrite
    // target is verified against the content of the file it lives in, so a
    // foreign file that changed since the project was loaded fails the
    // slice check and refuses the rename rather than corrupting it.
    let content_of = |file: &str| -> Option<&str> {
        if file.is_empty() || file == path {
            Some(text)
        } else {
            input
                .foreign_files
                .get(file)
                .map(|source| source.text.as_str())
        }
    };

    let mut targets: Vec<(String, Span, String)> = Vec::new();
    let definition_file = if definition.file.is_empty() {
        path.to_owned()
    } else {
        definition.file.clone()
    };
    targets.push((definition_file, name_span, "definition".to_owned()));
    for reference in &inspection.references {
        if reference.target.as_deref() == Some(definition.id.as_str()) {
            let file = if reference.file.is_empty() {
                path.to_owned()
            } else {
                reference.file.clone()
            };
            targets.push((
                file,
                reference.span,
                format!("reference in {}", reference.owner),
            ));
        }
    }
    targets.sort_by_key(|(file, span, _)| (file.clone(), span.start, span.end));
    targets.dedup_by_key(|(file, span, _)| (file.clone(), span.start, span.end));

    // Narrow qualified tokens: a reference written `geometry/helper` spans
    // the whole token, but only the final segment is the symbol being
    // renamed. Bare references are already exact.
    let mut imprecise = Vec::new();
    let mut narrowed: Vec<(String, Span, String)> = Vec::new();
    for (file, span, origin) in &targets {
        let Some(content) = content_of(file) else {
            imprecise.push((*span, format!("{} in unavailable file {}", origin, file)));
            continue;
        };
        let Some(slice) = content.get(span.start..span.end) else {
            imprecise.push((*span, origin.clone()));
            continue;
        };
        if slice == old_name {
            narrowed.push((file.clone(), *span, origin.clone()));
            continue;
        }
        if let Some(slash) = slice.rfind('/')
            && slice[slash + 1..] == *old_name
        {
            let narrowed_span = Span {
                start: span.start + slash + 1,
                end: span.end,
            };
            narrowed.push((file.clone(), narrowed_span, origin.clone()));
            continue;
        }
        imprecise.push((*span, origin.clone()));
    }
    if !imprecise.is_empty() {
        let (span, origin) = &imprecise[0];
        let content = targets
            .iter()
            .find(|(_, target_span, target_origin)| target_span == span && target_origin == origin)
            .and_then(|(file, _, _)| content_of(file).map(|content| (file, content)));
        diagnostics.push(
            op_error(
                index,
                "LST8008",
                format!(
                    "rename refused: {} at bytes {}..{} does not slice exactly to '{}'",
                    origin, span.start, span.end, old_name
                ),
            )
            .actual(
                content
                    .and_then(|(_, content)| content.get(span.start..span.end))
                    .map(|slice| format!("'{}'", slice))
                    .unwrap_or_else(|| "<out of bounds>".to_owned()),
            )
            .help("macro-expanded references can carry coarse invocation spans; expand the macro manually or use raw span operations"),
        );
        return;
    }

    let shorthand_bindings: std::collections::HashSet<(String, Span)> =
        if matches!(definition.kind, "field" | "variant-field") {
            inspection
                .definitions
                .iter()
                .filter(|d| {
                    matches!(
                        d.kind,
                        "match-binding"
                            | "local"
                            | "mutable-local"
                            | "for-binding"
                            | "mutable-for-binding"
                    ) && d.name == *old_name
                })
                .filter_map(|d| {
                    let s = d.name_span?;
                    let f = if d.file.is_empty() {
                        path.to_owned()
                    } else {
                        d.file.clone()
                    };
                    Some((f, s))
                })
                .collect()
        } else {
            std::collections::HashSet::new()
        };

    for (file, span, origin) in narrowed {
        let replacement =
            if origin != "definition" && shorthand_bindings.contains(&(file.clone(), span)) {
                format!("({} {})", new_name, old_name)
            } else {
                new_name.to_owned()
            };
        edits.push(ResolvedEdit {
            operation: index,
            file,
            edit: TextEdit {
                start: span.start,
                end: span.end,
                replacement,
            },
        });
    }
}
