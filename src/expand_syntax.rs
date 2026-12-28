use super::*;

pub(super) fn compile_syn_pat(
    expr: &Expr,
    literals: &std::collections::HashSet<String>,
    pat_vars: &mut std::collections::HashSet<String>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<SynPat> {
    match &expr.kind {
        ExprKind::Symbol(s) if s == "_" => Some(SynPat::Wildcard),
        ExprKind::Symbol(s) if s == "..." => {
            diagnostics.push(Diagnostic::error(
                "LST4001",
                "unexpected '...' in defsyntax pattern",
                Some(expr.span),
            ));
            None
        }
        ExprKind::Symbol(s) if literals.contains(s) => Some(SynPat::LiteralSym(s.clone())),
        ExprKind::Symbol(s) => {
            let (var, fragment) = if let Some((name, spec)) = s.split_once(':') {
                if name.is_empty() {
                    diagnostics.push(Diagnostic::error(
                        "LST4001",
                        format!("missing pattern variable name in '{}'", s),
                        Some(expr.span),
                    ));
                    return None;
                }
                let frag = match spec {
                    "ident" => SynFragment::Ident,
                    "expr" => SynFragment::Expr,
                    "ty" => SynFragment::Ty,
                    other => {
                        diagnostics.push(
                            Diagnostic::error(
                                "LST4001",
                                format!("unknown defsyntax fragment specifier ':{}'", other),
                                Some(expr.span),
                            )
                            .expected(":ident, :expr, or :ty"),
                        );
                        return None;
                    }
                };
                (name.to_owned(), Some(frag))
            } else {
                (s.clone(), None)
            };
            if !pat_vars.insert(var.clone()) {
                diagnostics.push(Diagnostic::error(
                    "LST4001",
                    format!("duplicate pattern variable '{}' in defsyntax rule", var),
                    Some(expr.span),
                ));
                return None;
            }
            Some(SynPat::Var(var, fragment))
        }
        ExprKind::Integer(raw) => Some(SynPat::Int(raw.clone())),
        ExprKind::Float(raw) => Some(SynPat::Float(raw.clone())),
        ExprKind::String(s) => Some(SynPat::Str(s.clone())),
        ExprKind::Bool(b) => Some(SynPat::Bool(*b)),
        ExprKind::Char(c) => Some(SynPat::Char(*c)),
        ExprKind::List(items) => compile_syn_pat_list(items, literals, pat_vars, diagnostics),
    }
}

pub(super) fn compile_syn_pat_list(
    items: &[Expr],
    literals: &std::collections::HashSet<String>,
    pat_vars: &mut std::collections::HashSet<String>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<SynPat> {
    let mut prefix = Vec::new();
    let mut repeat = None;
    let mut i = 0usize;
    while i < items.len() {
        if i + 1 < items.len() && items[i + 1].is_symbol("...") {
            if repeat.is_some() {
                diagnostics.push(Diagnostic::error(
                    "LST4001",
                    "defsyntax list pattern may contain at most one '...' repetition",
                    Some(items[i + 1].span),
                ));
                return None;
            }
            let rep = compile_syn_pat(&items[i], literals, pat_vars, diagnostics)?;
            let mut suffix = Vec::new();
            i += 2;
            while i < items.len() {
                if i + 1 < items.len() && items[i + 1].is_symbol("...") {
                    diagnostics.push(Diagnostic::error(
                        "LST4001",
                        "defsyntax list pattern may contain at most one '...' repetition",
                        Some(items[i + 1].span),
                    ));
                    return None;
                }
                suffix.push(compile_syn_pat(&items[i], literals, pat_vars, diagnostics)?);
                i += 1;
            }
            repeat = Some((Box::new(rep), suffix));
            break;
        }
        prefix.push(compile_syn_pat(&items[i], literals, pat_vars, diagnostics)?);
        i += 1;
    }
    Some(SynPat::List { prefix, repeat })
}

pub(super) fn collect_syn_pat_vars(pat: &SynPat, out: &mut Vec<String>) {
    match pat {
        SynPat::Var(v, _) => out.push(v.clone()),
        SynPat::List { prefix, repeat } => {
            for p in prefix {
                collect_syn_pat_vars(p, out);
            }
            if let Some((rep, suffix)) = repeat {
                collect_syn_pat_vars(rep, out);
                for s in suffix {
                    collect_syn_pat_vars(s, out);
                }
            }
        }
        _ => {}
    }
}

pub(super) fn match_syn_pat(
    pat: &SynPat,
    expr: &Expr,
    bindings: &mut HashMap<String, SynBinding>,
) -> bool {
    match (pat, &expr.kind) {
        (SynPat::Wildcard, _) => true,
        (SynPat::LiteralSym(lit), ExprKind::Symbol(s)) => lit == s,
        (SynPat::Var(v, fragment), _) => {
            let matches_fragment = match fragment {
                None => true,
                Some(SynFragment::Ident) => matches!(expr.kind, ExprKind::Symbol(_)),
                Some(SynFragment::Expr) => {
                    !matches!(&expr.kind, ExprKind::List(items) if items.is_empty())
                }
                Some(SynFragment::Ty) => crate::types::parse_type(expr).is_ok(),
            };
            if matches_fragment {
                bindings.insert(v.clone(), SynBinding::One(expr.clone()));
                true
            } else {
                false
            }
        }
        (SynPat::Int(a), ExprKind::Integer(b)) => a == b,
        (SynPat::Float(a), ExprKind::Float(b)) => a == b,
        (SynPat::Str(a), ExprKind::String(b)) => a == b,
        (SynPat::Bool(a), ExprKind::Bool(b)) => a == b,
        (SynPat::Char(a), ExprKind::Char(b)) => a == b,
        (SynPat::List { .. }, ExprKind::List(items)) => match_syn_pat_list(pat, items, bindings),
        _ => false,
    }
}

pub(super) fn match_syn_pat_list(
    pat: &SynPat,
    items: &[Expr],
    bindings: &mut HashMap<String, SynBinding>,
) -> bool {
    let SynPat::List { prefix, repeat } = pat else {
        return false;
    };
    let Some((rep_pat, suffix)) = repeat else {
        if items.len() != prefix.len() {
            return false;
        }
        return prefix
            .iter()
            .zip(items.iter())
            .all(|(p, e)| match_syn_pat(p, e, bindings));
    };
    if items.len() < prefix.len() + suffix.len() {
        return false;
    }
    let mid_end = items.len() - suffix.len();
    for (p, e) in prefix.iter().zip(&items[..prefix.len()]) {
        if !match_syn_pat(p, e, bindings) {
            return false;
        }
    }
    let mut rep_vars = Vec::new();
    collect_syn_pat_vars(rep_pat, &mut rep_vars);
    let mut seqs: HashMap<String, Vec<SynBinding>> =
        rep_vars.iter().map(|v| (v.clone(), Vec::new())).collect();
    for e in &items[prefix.len()..mid_end] {
        let mut sub = HashMap::new();
        if !match_syn_pat(rep_pat, e, &mut sub) {
            return false;
        }
        for v in &rep_vars {
            if let Some(b) = sub.remove(v) {
                seqs.get_mut(v).unwrap().push(b);
            }
        }
    }
    for (v, list) in seqs {
        bindings.insert(v, SynBinding::Seq(list));
    }
    for (s, e) in suffix.iter().zip(&items[mid_end..]) {
        if !match_syn_pat(s, e, bindings) {
            return false;
        }
    }
    true
}

pub(super) fn collect_template_seq_vars(
    expr: &Expr,
    bindings: &HashMap<String, SynBinding>,
    out: &mut Vec<(String, usize)>,
) {
    match &expr.kind {
        ExprKind::Symbol(s) => {
            if let Some(SynBinding::Seq(list)) = bindings.get(s)
                && !out.iter().any(|(name, _)| name == s)
            {
                out.push((s.clone(), list.len()));
            }
        }
        ExprKind::List(items) => {
            for item in items {
                collect_template_seq_vars(item, bindings, out);
            }
        }
        _ => {}
    }
}

pub(super) fn expand_syn_template(
    expr: &Expr,
    bindings: &HashMap<String, SynBinding>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Expr {
    match &expr.kind {
        ExprKind::Symbol(s) => match bindings.get(s) {
            Some(SynBinding::One(val)) => val.clone(),
            Some(SynBinding::Seq(_)) => {
                diagnostics.push(Diagnostic::error(
                    "LST4001",
                    format!(
                        "defsyntax pattern variable '{}' must be followed by '...'",
                        s
                    ),
                    Some(expr.span),
                ));
                expr.clone()
            }
            None => expr.clone(),
        },
        ExprKind::List(items) => {
            let mut out = Vec::new();
            let mut i = 0usize;
            while i < items.len() {
                if i + 1 < items.len() && items[i + 1].is_symbol("...") {
                    let mut seq_vars = Vec::new();
                    collect_template_seq_vars(&items[i], bindings, &mut seq_vars);
                    if seq_vars.is_empty() {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "defsyntax '...' template contains no repeated pattern variables",
                            Some(items[i + 1].span),
                        ));
                        i += 2;
                        continue;
                    }
                    let count = seq_vars[0].1;
                    if let Some((other_name, other_len)) =
                        seq_vars.iter().find(|(_, n)| *n != count)
                    {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            format!(
                                "defsyntax repetition length mismatch: '{}' has {} item(s) vs '{}' with {}",
                                seq_vars[0].0, count, other_name, other_len
                            ),
                            Some(items[i + 1].span),
                        ));
                        i += 2;
                        continue;
                    }
                    for idx in 0..count {
                        let mut sub = bindings.clone();
                        for (name, _) in &seq_vars {
                            if let Some(SynBinding::Seq(list)) = bindings.get(name) {
                                sub.insert(name.clone(), list[idx].clone());
                            }
                        }
                        out.push(expand_syn_template(&items[i], &sub, diagnostics));
                    }
                    i += 2;
                    continue;
                }
                out.push(expand_syn_template(&items[i], bindings, diagnostics));
                i += 1;
            }
            let mut res = Expr::new(ExprKind::List(out), expr.span);
            res.provenance = expr.provenance.clone();
            res
        }
        _ => expr.clone(),
    }
}

pub(super) fn hygienize_template_except(
    template: &Expr,
    hygiene_id: usize,
    protected: &std::collections::HashSet<String>,
) -> Expr {
    let mut env: HashMap<String, String> = HashMap::new();
    for name in protected {
        env.insert(name.clone(), name.clone());
    }
    fn rename_protected(
        expr: &Expr,
        hygiene_id: usize,
        protected: &std::collections::HashSet<String>,
    ) -> Expr {
        // Re-use hygienize_template, then restore any protected pattern-var
        // occurrences that were renamed from `__hyg_{id}_{orig}` back to `{orig}`.
        fn restore(
            node: &Expr,
            prefix: &str,
            protected: &std::collections::HashSet<String>,
        ) -> Expr {
            match &node.kind {
                ExprKind::Symbol(s) => {
                    if let Some(orig) = s.strip_prefix(prefix)
                        && protected.contains(orig)
                    {
                        let mut res = Expr::new(ExprKind::Symbol(orig.to_owned()), node.span);
                        res.provenance = node.provenance.clone();
                        return res;
                    }
                    node.clone()
                }
                ExprKind::List(items) => {
                    let mut res = Expr::new(
                        ExprKind::List(
                            items
                                .iter()
                                .map(|i| restore(i, prefix, protected))
                                .collect(),
                        ),
                        node.span,
                    );
                    res.provenance = node.provenance.clone();
                    res
                }
                _ => node.clone(),
            }
        }
        let renamed = hygienize_template(expr, hygiene_id);
        if protected.is_empty() {
            return renamed;
        }
        let prefix = format!("__hyg_{}_", hygiene_id);
        restore(&renamed, &prefix, protected)
    }
    rename_protected(template, hygiene_id, protected)
}

pub(super) fn hygienize_template(template: &Expr, hygiene_id: usize) -> Expr {
    fn fresh_name(hygiene_id: usize, name: &str) -> String {
        format!("__hyg_{}_{}", hygiene_id, name)
    }

    fn is_bindable_local(name: &str) -> bool {
        name != "_"
            && name != "true"
            && name != "false"
            && !name.contains('/')
            && name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
    }

    fn hygienize_pattern(
        pattern: &Expr,
        hygiene_id: usize,
        map: &mut HashMap<String, String>,
    ) -> Expr {
        match &pattern.kind {
            ExprKind::Symbol(name) if is_bindable_local(name) => {
                let renamed = map
                    .entry(name.clone())
                    .or_insert_with(|| fresh_name(hygiene_id, name))
                    .clone();
                let mut rebuilt = Expr::symbol(renamed, pattern.span);
                rebuilt.provenance = pattern.provenance.clone();
                rebuilt
            }
            ExprKind::List(items)
                if items
                    .first()
                    .is_some_and(|h| h.is_symbol("unquote") || h.is_symbol("unquote-splicing")) =>
            {
                pattern.clone()
            }
            ExprKind::List(items) if items.first().is_some_and(|h| h.is_symbol("or")) => {
                let mut out = vec![items[0].clone()];
                for alt in &items[1..] {
                    out.push(hygienize_pattern(alt, hygiene_id, map));
                }
                let mut rebuilt = Expr::new(ExprKind::List(out), pattern.span);
                rebuilt.provenance = pattern.provenance.clone();
                rebuilt
            }
            ExprKind::List(items) if !items.is_empty() => {
                // Constructor pattern: keep the variant head, hygienize nested patterns.
                let mut out = vec![items[0].clone()];
                for nested in &items[1..] {
                    out.push(hygienize_pattern(nested, hygiene_id, map));
                }
                let mut rebuilt = Expr::new(ExprKind::List(out), pattern.span);
                rebuilt.provenance = pattern.provenance.clone();
                rebuilt
            }
            _ => pattern.clone(),
        }
    }

    fn hygienize_destr_pattern(
        pattern: &Expr,
        hygiene_id: usize,
        env: &mut HashMap<String, String>,
    ) -> Expr {
        if let Some(name) = pattern.as_symbol() {
            if is_bindable_local(name) {
                let fresh = fresh_name(hygiene_id, name);
                env.insert(name.to_owned(), fresh.clone());
                let mut rebuilt = Expr::symbol(fresh, pattern.span);
                rebuilt.provenance = pattern.provenance.clone();
                return rebuilt;
            }
            return pattern.clone();
        }
        let Some(items) = pattern.as_list() else {
            return pattern.clone();
        };
        let Some(head) = items.first().and_then(Expr::as_symbol) else {
            return pattern.clone();
        };
        if matches!(head, "unquote" | "unquote-splicing") {
            return pattern.clone();
        }
        if head == "mut" && items.len() == 2 {
            let new_name = hygienize_destr_pattern(&items[1], hygiene_id, env);
            let mut rebuilt = Expr::new(
                ExprKind::List(vec![items[0].clone(), new_name]),
                pattern.span,
            );
            rebuilt.provenance = pattern.provenance.clone();
            return rebuilt;
        }
        if head == "pair" {
            let mut out = vec![items[0].clone()];
            for elem in &items[1..] {
                out.push(hygienize_destr_pattern(elem, hygiene_id, env));
            }
            let mut rebuilt = Expr::new(ExprKind::List(out), pattern.span);
            rebuilt.provenance = pattern.provenance.clone();
            return rebuilt;
        }
        // Struct destructuring: keep struct name and field names intact; rewrite
        // shorthand punning `field` -> `(field __hyg_N_field)` and `(mut field)`
        // -> `(field (mut __hyg_N_field))` so field resolution stays untouched.
        let mut out = vec![items[0].clone()];
        for spec in &items[1..] {
            if let Some(field_name) = spec.as_symbol() {
                if is_bindable_local(field_name) {
                    let fresh = fresh_name(hygiene_id, field_name);
                    env.insert(field_name.to_owned(), fresh.clone());
                    let mut pair = Expr::new(
                        ExprKind::List(vec![spec.clone(), Expr::symbol(fresh, spec.span)]),
                        spec.span,
                    );
                    pair.provenance = spec.provenance.clone();
                    out.push(pair);
                } else {
                    out.push(spec.clone());
                }
            } else if let Some(spec_items) = spec.as_list()
                && spec_items.len() == 2
                && spec_items[0].is_symbol("mut")
            {
                if let Some(field_name) = spec_items[1].as_symbol()
                    && is_bindable_local(field_name)
                {
                    let fresh = fresh_name(hygiene_id, field_name);
                    env.insert(field_name.to_owned(), fresh.clone());
                    let mut mut_bind = Expr::new(
                        ExprKind::List(vec![
                            spec_items[0].clone(),
                            Expr::symbol(fresh, spec_items[1].span),
                        ]),
                        spec.span,
                    );
                    mut_bind.provenance = spec.provenance.clone();
                    let mut pair = Expr::new(
                        ExprKind::List(vec![spec_items[1].clone(), mut_bind]),
                        spec.span,
                    );
                    pair.provenance = spec.provenance.clone();
                    out.push(pair);
                } else {
                    out.push(spec.clone());
                }
            } else if let Some(spec_items) = spec.as_list()
                && spec_items.len() == 2
            {
                let mut pair = Expr::new(
                    ExprKind::List(vec![
                        spec_items[0].clone(),
                        hygienize_destr_pattern(&spec_items[1], hygiene_id, env),
                    ]),
                    spec.span,
                );
                pair.provenance = spec.provenance.clone();
                out.push(pair);
            } else {
                out.push(spec.clone());
            }
        }
        let mut rebuilt = Expr::new(ExprKind::List(out), pattern.span);
        rebuilt.provenance = pattern.provenance.clone();
        rebuilt
    }

    fn is_fn_define_expr(expr: &Expr) -> bool {
        expr.as_list().is_some_and(|items| {
            items.len() >= 2
                && items[0].is_symbol("define")
                && items[1].as_list().is_some_and(|header| {
                    header
                        .first()
                        .and_then(Expr::as_symbol)
                        .is_some_and(|head| {
                            head != "pair"
                                && !crate::types::is_type_reference_name(head)
                                && header[1..]
                                    .iter()
                                    .all(|p| p.as_list().is_some_and(|pp| pp.len() == 2))
                        })
                })
        })
    }

    fn walk_sequence(
        exprs: &[Expr],
        hygiene_id: usize,
        env: &HashMap<String, String>,
    ) -> Vec<Expr> {
        let mut local_env = env.clone();
        let mut out = Vec::with_capacity(exprs.len());
        let mut i = 0;
        while i < exprs.len() {
            if is_fn_define_expr(&exprs[i]) {
                let mut end = i;
                while end < exprs.len() && is_fn_define_expr(&exprs[end]) {
                    end += 1;
                }
                let mut renamed_names = Vec::with_capacity(end - i);
                for def_expr in &exprs[i..end] {
                    let items = def_expr.as_list().unwrap();
                    let header = items[1].as_list().unwrap();
                    let renamed = if let Some(name) = header.first().and_then(Expr::as_symbol)
                        && is_bindable_local(name)
                    {
                        let fresh = fresh_name(hygiene_id, name);
                        local_env.insert(name.to_owned(), fresh.clone());
                        Some(fresh)
                    } else {
                        None
                    };
                    renamed_names.push(renamed);
                }
                for (def_expr, renamed_name) in exprs[i..end].iter().zip(renamed_names) {
                    let items = def_expr.as_list().unwrap();
                    let header = items[1].as_list().unwrap();
                    let mut fn_env = local_env.clone();
                    let mut new_header = Vec::with_capacity(header.len());
                    if let Some(first) = header.first() {
                        let fn_name = match renamed_name {
                            Some(fresh) => Expr::symbol(fresh, first.span),
                            None => first.clone(),
                        };
                        new_header.push(fn_name);
                    }
                    for param in header.iter().skip(1) {
                        if let Some(parts) = param.as_list()
                            && parts.len() == 2
                            && let Some(name) = parts[0].as_symbol()
                        {
                            let new_param = if is_bindable_local(name) {
                                let fresh = fresh_name(hygiene_id, name);
                                fn_env.insert(name.to_owned(), fresh.clone());
                                Expr::symbol(fresh, parts[0].span)
                            } else {
                                parts[0].clone()
                            };
                            let mut p = Expr::new(
                                ExprKind::List(vec![new_param, parts[1].clone()]),
                                param.span,
                            );
                            p.provenance = param.provenance.clone();
                            new_header.push(p);
                        } else {
                            new_header.push(param.clone());
                        }
                    }
                    let mut header_list = Expr::new(ExprKind::List(new_header), items[1].span);
                    header_list.provenance = items[1].provenance.clone();
                    let mut rebuilt = vec![items[0].clone(), header_list];
                    if items.len() >= 3 {
                        rebuilt.push(items[2].clone());
                    }
                    if items.len() >= 4 {
                        rebuilt.extend(walk_sequence(&items[3..], hygiene_id, &fn_env));
                    }
                    let mut res = Expr::new(ExprKind::List(rebuilt), def_expr.span);
                    res.provenance = def_expr.provenance.clone();
                    out.push(res);
                }
                i = end;
                continue;
            }
            if let Some(items) = exprs[i].as_list()
                && items.first().is_some_and(|head| head.is_symbol("define"))
            {
                let is_mut = items.get(1).is_some_and(|p| p.is_symbol("mut"));
                let offset = 1 + usize::from(is_mut);
                if items.len() == offset + 3 {
                    let new_init = walk(&items[offset + 2], hygiene_id, &local_env);
                    let new_name = if !is_mut && items[offset].as_list().is_some() {
                        hygienize_destr_pattern(&items[offset], hygiene_id, &mut local_env)
                    } else if let Some(name) = items[offset].as_symbol()
                        && is_bindable_local(name)
                    {
                        let fresh = fresh_name(hygiene_id, name);
                        local_env.insert(name.to_owned(), fresh.clone());
                        Expr::symbol(fresh, items[offset].span)
                    } else {
                        items[offset].clone()
                    };
                    let mut rebuilt = items[..offset].to_vec();
                    rebuilt.push(new_name);
                    rebuilt.push(items[offset + 1].clone());
                    rebuilt.push(new_init);
                    let mut res = Expr::new(ExprKind::List(rebuilt), exprs[i].span);
                    res.provenance = exprs[i].provenance.clone();
                    out.push(res);
                    i += 1;
                    continue;
                }
            }
            out.push(walk(&exprs[i], hygiene_id, &local_env));
            i += 1;
        }
        out
    }

    fn walk(expr: &Expr, hygiene_id: usize, env: &HashMap<String, String>) -> Expr {
        let mut rebuilt = match &expr.kind {
            ExprKind::Symbol(name) => {
                if let Some(renamed) = env.get(name) {
                    Expr::symbol(renamed.clone(), expr.span)
                } else {
                    expr.clone()
                }
            }
            ExprKind::List(items) => {
                if let Some(head) = items.first().and_then(Expr::as_symbol) {
                    if matches!(head, "unquote" | "unquote-splicing") {
                        // Caller-supplied expressions substitute verbatim and
                        // must never be alpha-renamed by this macro's binders.
                        return expr.clone();
                    }
                    if head == "letrec"
                        && items.len() >= 3
                        && let Some(bindings) = items[1].as_list()
                    {
                        let mut letrec_env = env.clone();
                        let mut renamed_names = Vec::with_capacity(bindings.len());
                        for binding in bindings {
                            let renamed = if let Some(parts) = binding.as_list()
                                && parts.len() >= 4
                                && let Some(name) = parts[0].as_symbol()
                                && is_bindable_local(name)
                            {
                                let fresh = fresh_name(hygiene_id, name);
                                letrec_env.insert(name.to_owned(), fresh.clone());
                                Some(fresh)
                            } else {
                                None
                            };
                            renamed_names.push(renamed);
                        }
                        let mut new_bindings = Vec::with_capacity(bindings.len());
                        for (binding, renamed_name) in bindings.iter().zip(renamed_names) {
                            if let Some(parts) = binding.as_list()
                                && parts.len() >= 4
                                && let Some(params) = parts[1].as_list()
                            {
                                let mut fn_env = letrec_env.clone();
                                let mut new_params = Vec::with_capacity(params.len());
                                for param in params {
                                    if let Some(param_parts) = param.as_list()
                                        && param_parts.len() == 2
                                        && let Some(name) = param_parts[0].as_symbol()
                                    {
                                        let new_param_name = if is_bindable_local(name) {
                                            let fresh = fresh_name(hygiene_id, name);
                                            fn_env.insert(name.to_owned(), fresh.clone());
                                            Expr::symbol(fresh, param_parts[0].span)
                                        } else {
                                            param_parts[0].clone()
                                        };
                                        let mut rebuilt_param = Expr::new(
                                            ExprKind::List(vec![
                                                new_param_name,
                                                param_parts[1].clone(),
                                            ]),
                                            param.span,
                                        );
                                        rebuilt_param.provenance = param.provenance.clone();
                                        new_params.push(rebuilt_param);
                                    } else {
                                        new_params.push(param.clone());
                                    }
                                }
                                let fn_name = match renamed_name {
                                    Some(fresh) => Expr::symbol(fresh, parts[0].span),
                                    None => parts[0].clone(),
                                };
                                let mut param_list =
                                    Expr::new(ExprKind::List(new_params), parts[1].span);
                                param_list.provenance = parts[1].provenance.clone();
                                let mut rebuilt_binding =
                                    vec![fn_name, param_list, parts[2].clone()];
                                for body in walk_sequence(&parts[3..], hygiene_id, &fn_env) {
                                    rebuilt_binding.push(body);
                                }
                                let mut b =
                                    Expr::new(ExprKind::List(rebuilt_binding), binding.span);
                                b.provenance = binding.provenance.clone();
                                new_bindings.push(b);
                                continue;
                            }
                            new_bindings.push(walk(binding, hygiene_id, &letrec_env));
                        }
                        let mut bindings_list =
                            Expr::new(ExprKind::List(new_bindings), items[1].span);
                        bindings_list.provenance = items[1].provenance.clone();
                        let mut out = vec![items[0].clone(), bindings_list];
                        out.extend(walk_sequence(&items[2..], hygiene_id, &letrec_env));
                        let mut res = Expr::new(ExprKind::List(out), expr.span);
                        res.provenance = expr.provenance.clone();
                        return res;
                    }
                    if matches!(head, "let" | "let*")
                        && items.len() >= 3
                        && let Some(bindings) = items[1].as_list()
                    {
                        let mut local_env = env.clone();
                        let mut new_bindings = Vec::with_capacity(bindings.len());
                        for binding in bindings {
                            if let Some(parts) = binding.as_list() {
                                let is_mut = parts.first().is_some_and(|p| p.is_symbol("mut"));
                                let offset = usize::from(is_mut);
                                if parts.len() == 3 + offset {
                                    let new_init = walk(&parts[offset + 2], hygiene_id, &local_env);
                                    let new_name = if !is_mut && parts[offset].as_list().is_some() {
                                        hygienize_destr_pattern(
                                            &parts[offset],
                                            hygiene_id,
                                            &mut local_env,
                                        )
                                    } else if let Some(name) = parts[offset].as_symbol()
                                        && is_bindable_local(name)
                                    {
                                        let fresh = fresh_name(hygiene_id, name);
                                        local_env.insert(name.to_owned(), fresh.clone());
                                        Expr::symbol(fresh, parts[offset].span)
                                    } else {
                                        parts[offset].clone()
                                    };
                                    let mut rebuilt_parts = Vec::with_capacity(parts.len());
                                    if is_mut {
                                        rebuilt_parts.push(parts[0].clone());
                                    }
                                    rebuilt_parts.push(new_name);
                                    rebuilt_parts.push(parts[offset + 1].clone());
                                    rebuilt_parts.push(new_init);
                                    let mut b =
                                        Expr::new(ExprKind::List(rebuilt_parts), binding.span);
                                    b.provenance = binding.provenance.clone();
                                    new_bindings.push(b);
                                    continue;
                                }
                            }
                            new_bindings.push(walk(binding, hygiene_id, &local_env));
                        }
                        let mut bindings_list =
                            Expr::new(ExprKind::List(new_bindings), items[1].span);
                        bindings_list.provenance = items[1].provenance.clone();
                        let mut out = vec![items[0].clone(), bindings_list];
                        out.extend(walk_sequence(&items[2..], hygiene_id, &local_env));
                        let mut res = Expr::new(ExprKind::List(out), expr.span);
                        res.provenance = expr.provenance.clone();
                        return res;
                    }
                    if head == "for"
                        && items.len() >= 3
                        && let Some(header) = items[1].as_list()
                        && header.len() == 2
                        && let Some(binding_parts) = header[0].as_list()
                    {
                        let new_iter = walk(&header[1], hygiene_id, env);
                        let mut local_env = env.clone();
                        let is_mut = binding_parts.first().is_some_and(|p| p.is_symbol("mut"));
                        let offset = usize::from(is_mut);
                        let new_binding = if binding_parts.len() == 2 + offset {
                            let new_name = if !is_mut && binding_parts[offset].as_list().is_some() {
                                hygienize_destr_pattern(
                                    &binding_parts[offset],
                                    hygiene_id,
                                    &mut local_env,
                                )
                            } else if let Some(name) = binding_parts[offset].as_symbol()
                                && is_bindable_local(name)
                            {
                                let fresh = fresh_name(hygiene_id, name);
                                local_env.insert(name.to_owned(), fresh.clone());
                                Expr::symbol(fresh, binding_parts[offset].span)
                            } else {
                                binding_parts[offset].clone()
                            };
                            let mut bp = Vec::with_capacity(binding_parts.len());
                            if is_mut {
                                bp.push(binding_parts[0].clone());
                            }
                            bp.push(new_name);
                            bp.push(binding_parts[offset + 1].clone());
                            let mut res = Expr::new(ExprKind::List(bp), header[0].span);
                            res.provenance = header[0].provenance.clone();
                            res
                        } else {
                            header[0].clone()
                        };
                        let mut new_header =
                            Expr::new(ExprKind::List(vec![new_binding, new_iter]), items[1].span);
                        new_header.provenance = items[1].provenance.clone();
                        let mut out = vec![items[0].clone(), new_header];
                        out.extend(walk_sequence(&items[2..], hygiene_id, &local_env));
                        let mut res = Expr::new(ExprKind::List(out), expr.span);
                        res.provenance = expr.provenance.clone();
                        return res;
                    }
                    if head == "fn" && items.len() >= 3 {
                        let has_move = items.get(1).is_some_and(|item| item.is_symbol("move"));
                        let param_idx = if has_move { 2 } else { 1 };
                        if let Some(params) = items.get(param_idx).and_then(Expr::as_list) {
                            let mut local_env = env.clone();
                            let mut new_params = Vec::with_capacity(params.len());
                            for param in params {
                                if let Some(parts) = param.as_list()
                                    && parts.len() == 2
                                    && let Some(name) = parts[0].as_symbol()
                                {
                                    let new_name = if is_bindable_local(name) {
                                        let fresh = fresh_name(hygiene_id, name);
                                        local_env.insert(name.to_owned(), fresh.clone());
                                        Expr::symbol(fresh, parts[0].span)
                                    } else {
                                        parts[0].clone()
                                    };
                                    let mut p = Expr::new(
                                        ExprKind::List(vec![new_name, parts[1].clone()]),
                                        param.span,
                                    );
                                    p.provenance = param.provenance.clone();
                                    new_params.push(p);
                                } else {
                                    new_params.push(param.clone());
                                }
                            }
                            let mut out = items[..param_idx].to_vec();
                            let mut pl =
                                Expr::new(ExprKind::List(new_params), items[param_idx].span);
                            pl.provenance = items[param_idx].provenance.clone();
                            out.push(pl);
                            let mut body_idx = param_idx + 1;
                            if items.get(body_idx).is_some_and(|item| item.is_symbol("->"))
                                && body_idx + 1 < items.len()
                            {
                                out.push(items[body_idx].clone());
                                out.push(items[body_idx + 1].clone());
                                body_idx += 2;
                            }
                            out.extend(walk_sequence(&items[body_idx..], hygiene_id, &local_env));
                            let mut res = Expr::new(ExprKind::List(out), expr.span);
                            res.provenance = expr.provenance.clone();
                            return res;
                        }
                    }
                    if head == "match" && items.len() >= 3 {
                        let mut out = vec![items[0].clone(), walk(&items[1], hygiene_id, env)];
                        for arm in &items[2..] {
                            if let Some(arm_items) = arm.as_list()
                                && arm_items.len() >= 2
                            {
                                let mut local_env = env.clone();
                                let mut pat_map = HashMap::new();
                                let new_pat =
                                    hygienize_pattern(&arm_items[0], hygiene_id, &mut pat_map);
                                local_env.extend(pat_map);
                                let mut new_arm = vec![new_pat];
                                let mut body_idx = 1;
                                if arm_items.get(1).is_some_and(|it| it.is_symbol("when"))
                                    && arm_items.len() >= 4
                                {
                                    new_arm.push(arm_items[1].clone());
                                    new_arm.push(walk(&arm_items[2], hygiene_id, &local_env));
                                    body_idx = 3;
                                }
                                new_arm.extend(walk_sequence(
                                    &arm_items[body_idx..],
                                    hygiene_id,
                                    &local_env,
                                ));
                                let mut rebuilt_arm = Expr::new(ExprKind::List(new_arm), arm.span);
                                rebuilt_arm.provenance = arm.provenance.clone();
                                out.push(rebuilt_arm);
                            } else {
                                out.push(walk(arm, hygiene_id, env));
                            }
                        }
                        let mut res = Expr::new(ExprKind::List(out), expr.span);
                        res.provenance = expr.provenance.clone();
                        return res;
                    }
                    if head == "case" && items.len() >= 3 {
                        let mut out = vec![items[0].clone(), walk(&items[1], hygiene_id, env)];
                        for clause in &items[2..] {
                            if let Some(clause_items) = clause.as_list()
                                && clause_items.len() >= 2
                            {
                                let mut new_clause = vec![clause_items[0].clone()];
                                new_clause.extend(walk_sequence(
                                    &clause_items[1..],
                                    hygiene_id,
                                    env,
                                ));
                                let mut rc = Expr::new(ExprKind::List(new_clause), clause.span);
                                rc.provenance = clause.provenance.clone();
                                out.push(rc);
                            } else {
                                out.push(walk(clause, hygiene_id, env));
                            }
                        }
                        let mut res = Expr::new(ExprKind::List(out), expr.span);
                        res.provenance = expr.provenance.clone();
                        return res;
                    }
                    if head == "do" && items.len() >= 2 {
                        let mut out = vec![items[0].clone()];
                        out.extend(walk_sequence(&items[1..], hygiene_id, env));
                        let mut res = Expr::new(ExprKind::List(out), expr.span);
                        res.provenance = expr.provenance.clone();
                        return res;
                    }
                    if head == "unwind-protect" && items.len() >= 3 {
                        let mut out = vec![items[0].clone(), walk(&items[1], hygiene_id, env)];
                        out.extend(walk_sequence(&items[2..], hygiene_id, env));
                        let mut res = Expr::new(ExprKind::List(out), expr.span);
                        res.provenance = expr.provenance.clone();
                        return res;
                    }
                    if head == "while" && items.len() >= 3 {
                        let mut out = vec![items[0].clone(), walk(&items[1], hygiene_id, env)];
                        out.extend(walk_sequence(&items[2..], hygiene_id, env));
                        let mut res = Expr::new(ExprKind::List(out), expr.span);
                        res.provenance = expr.provenance.clone();
                        return res;
                    }
                    if head == "field" && items.len() == 3 {
                        let mut res = Expr::new(
                            ExprKind::List(vec![
                                items[0].clone(),
                                walk(&items[1], hygiene_id, env),
                                items[2].clone(),
                            ]),
                            expr.span,
                        );
                        res.provenance = expr.provenance.clone();
                        return res;
                    }
                    if head == "make" && items.len() >= 2 {
                        let mut out = vec![items[0].clone(), items[1].clone()];
                        for field in &items[2..] {
                            if let Some(parts) = field.as_list()
                                && !parts.is_empty()
                            {
                                let mut new_parts = vec![parts[0].clone()];
                                for value in &parts[1..] {
                                    new_parts.push(walk(value, hygiene_id, env));
                                }
                                let mut rf = Expr::new(ExprKind::List(new_parts), field.span);
                                rf.provenance = field.provenance.clone();
                                out.push(rf);
                            } else {
                                out.push(field.clone());
                            }
                        }
                        let mut res = Expr::new(ExprKind::List(out), expr.span);
                        res.provenance = expr.provenance.clone();
                        return res;
                    }
                    if head == "as" && items.len() == 3 {
                        let mut res = Expr::new(
                            ExprKind::List(vec![
                                items[0].clone(),
                                walk(&items[1], hygiene_id, env),
                                items[2].clone(),
                            ]),
                            expr.span,
                        );
                        res.provenance = expr.provenance.clone();
                        return res;
                    }
                    if head == "vector" && items.len() >= 2 {
                        let mut out = vec![items[0].clone(), items[1].clone()];
                        for elem in &items[2..] {
                            out.push(walk(elem, hygiene_id, env));
                        }
                        let mut res = Expr::new(ExprKind::List(out), expr.span);
                        res.provenance = expr.provenance.clone();
                        return res;
                    }
                    if matches!(head, "hashmap" | "hashset") {
                        return expr.clone();
                    }
                }
                Expr::new(
                    ExprKind::List(
                        items
                            .iter()
                            .map(|item| walk(item, hygiene_id, env))
                            .collect(),
                    ),
                    expr.span,
                )
            }
            _ => expr.clone(),
        };
        rebuilt.provenance = expr.provenance.clone();
        rebuilt
    }

    walk(template, hygiene_id, &HashMap::new())
}
