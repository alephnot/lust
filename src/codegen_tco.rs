use super::*;

pub(super) fn emit_mutual_top_level_group(
    emitter: &mut Emitter,
    root_module: &str,
    members: &[&CheckedFunction],
    member_keys: &HashMap<String, (usize, &[CheckedParam])>,
) {
    let id = emitter.tco_counter;
    emitter.tco_counter += 1;
    let state_enum = format!("LustTcoState{}", id);
    let dispatch_fn = format!("__lust_tco_dispatch_{}", id);
    let first = members[0];
    let has_explicit_lt = !first.lifetimes.is_empty();
    let any_borrow = first.return_type.contains_borrow()
        || members
            .iter()
            .any(|m| m.params.iter().any(|p| p.ty.contains_borrow()));
    let (lifetime, unified_lt) = if has_explicit_lt {
        (RustLifetimeMode::Elided, false)
    } else if any_borrow {
        (RustLifetimeMode::Unified("'__lust".to_owned()), true)
    } else {
        (RustLifetimeMode::Elided, false)
    };
    let (enum_generics, enum_type_args, enum_input_mode) = mutual_state_enum_signature(
        &first.lifetimes,
        &first.type_params,
        &members
            .iter()
            .map(|m| m.params.as_slice())
            .collect::<Vec<_>>(),
        has_explicit_lt,
    );
    let dispatch_generics =
        generic_params_with_lifetimes(&first.lifetimes, &first.type_params, unified_lt);

    emitter.writeln("#[allow(dead_code)]");
    emitter.writeln(&format!("enum {}{} {{", state_enum, enum_generics));
    emitter.indent += 1;
    for (variant_idx, member) in members.iter().enumerate() {
        emitter.write_indent();
        emitter.write(&format!("S{}", variant_idx));
        if !member.params.is_empty() {
            emitter.write("(");
            for (p_idx, param) in member.params.iter().enumerate() {
                if p_idx > 0 {
                    emitter.write(", ");
                }
                emitter.write(&param.ty.rust_name_with_lifetime(enum_input_mode.clone()));
            }
            emitter.write(")");
        }
        emitter.writeln(",");
    }
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");

    emitter.writeln("#[allow(dead_code)]");
    emitter.write(&format!(
        "fn {}{}(mut __lust_tco_state: {}{}) -> ",
        dispatch_fn, dispatch_generics, state_enum, enum_type_args
    ));
    emitter.write(&first.return_type.rust_name_with_lifetime(lifetime));
    emitter.writeln(" {");
    emitter.indent += 1;
    emitter.write_indent();
    emitter.writeln("loop {");
    emitter.indent += 1;
    emitter.write_indent();
    emitter.writeln("match __lust_tco_state {");
    emitter.indent += 1;
    let target = TcoTarget::MutualTopLevel {
        state_enum: &state_enum,
        members: member_keys,
    };
    for (variant_idx, member) in members.iter().enumerate() {
        emitter.write_indent();
        emitter.write(&format!("{}::S{}", state_enum, variant_idx));
        if !member.params.is_empty() {
            emitter.write("(");
            for (p_idx, param) in member.params.iter().enumerate() {
                if p_idx > 0 {
                    emitter.write(", ");
                }
                emitter.write_spanned(&rust_value_ident(&param.name), param.name_span);
            }
            emitter.write(")");
        }
        emitter.writeln(" => {");
        emitter.indent += 1;
        emitter.emit_tco_body(&member.body, &target);
        emitter.indent -= 1;
        emitter.write_indent();
        emitter.writeln("}");
    }
    emitter.indent -= 1;
    emitter.write_indent();
    emitter.writeln("}");
    emitter.indent -= 1;
    emitter.write_indent();
    emitter.writeln("}");
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");

    for (variant_idx, member) in members.iter().enumerate() {
        let _key = fn_canonical_key(root_module, member);
        let (fn_lt, fn_in_mode) = if !member.lifetimes.is_empty() {
            (RustLifetimeMode::Elided, RustLifetimeMode::Elided)
        } else {
            let mode = signature_lifetime_mode(&member.params, &member.return_type);
            (mode.clone(), input_lifetime_mode(mode))
        };
        emitter.writeln("#[allow(dead_code)]");
        emitter.write(vis_prefix(member.public, emitter.export_pub));
        emitter.write("fn ");
        emitter.write_spanned(&rust_value_ident(&member.name), member.span);
        emitter.write(&generic_params_with_lifetimes(
            &member.lifetimes,
            &member.type_params,
            member.lifetimes.is_empty() && matches!(fn_lt, RustLifetimeMode::Unified(_)),
        ));
        emitter.write("(");
        for (p_idx, param) in member.params.iter().enumerate() {
            if p_idx > 0 {
                emitter.write(", ");
            }
            emitter.write_spanned(&rust_value_ident(&param.name), param.name_span);
            emitter.write(": ");
            emitter.write_spanned(
                &param.ty.rust_impl_fn_name_with_lifetime(fn_in_mode.clone()),
                param.type_span,
            );
        }
        emitter.write(") -> ");
        emitter.write_spanned(
            &member.return_type.rust_impl_fn_name_with_lifetime(fn_lt),
            member.span,
        );
        emitter.writeln(" {");
        emitter.indent += 1;
        emitter.write_indent();
        emitter.write(&format!("{}(", dispatch_fn));
        emitter.write(&format!("{}::S{}", state_enum, variant_idx));
        if !member.params.is_empty() {
            emitter.write("(");
            for (p_idx, param) in member.params.iter().enumerate() {
                if p_idx > 0 {
                    emitter.write(", ");
                }
                emitter.write(&rust_value_ident(&param.name));
            }
            emitter.write(")");
        }
        emitter.writeln(")");
        emitter.indent -= 1;
        emitter.writeln("}");
        emitter.writeln("");
    }
}

pub(super) fn emit_function(emitter: &mut Emitter, function: &CheckedFunction, fn_key: &str) {
    // Externs have no optimizable body; async fns and foreign-ABI exports
    // must keep their exact signature and body shape, so none of them
    // participate in tail-call optimization.
    let tco_excluded =
        function.extern_spec.is_some() || function.async_fn || function.export_kind.is_some();
    let (lifetime, input_mode) = if !function.lifetimes.is_empty() {
        (RustLifetimeMode::Elided, RustLifetimeMode::Elided)
    } else {
        let mode = signature_lifetime_mode(&function.params, &function.return_type);
        (mode.clone(), input_lifetime_mode(mode))
    };
    let self_tco = if tco_excluded {
        None
    } else {
        analyze_self_tco(&function.body, &function.params, &|expr| match &expr.kind {
            TypedExprKind::Call {
                function: callee,
                args,
                through_trait: None,
                ..
            } if callee == fn_key => Some(args.as_slice()),
            _ => None,
        })
    };
    if function.is_test {
        emitter.writeln("#[allow(dead_code)]");
    }
    // Foreign-ABI declarations precede the Lust-visible wrapper so the
    // emitted module reads import-then-bind.
    match function
        .extern_spec
        .as_ref()
        .map(|spec| spec.kind.clone())
        .unwrap_or(ExternKind::Rust)
    {
        ExternKind::Js => {
            emitter.writeln("#[wasm_bindgen::prelude::wasm_bindgen]");
            emitter.writeln("unsafe extern \"C\" {");
            emitter.indent += 1;
            emitter.write_indent();
            emitter.writeln(&format!(
                "#[wasm_bindgen(js_name = {})]",
                escape_string(
                    &function
                        .extern_spec
                        .as_ref()
                        .map(|spec| spec.target.clone())
                        .unwrap_or_default()
                )
            ));
            emitter.write_indent();
            emitter.write(&format!("fn {}(", js_extern_import_ident(function)));
            for (index, param) in function.params.iter().enumerate() {
                if index > 0 {
                    emitter.write(", ");
                }
                emitter.write(&rust_value_ident(&param.name));
                emitter.write(": ");
                if let Some(slice_ty) = js_slice_param_type(&param.ty) {
                    emitter.write(&slice_ty);
                } else {
                    emitter.write(&param.ty.rust_name());
                }
            }
            emitter.write(")");
            if !matches!(function.return_type, Type::Unit) {
                emitter.write(" -> ");
                emitter.write(&function.return_type.rust_name());
            }
            emitter.writeln(";");
            emitter.indent -= 1;
            emitter.writeln("}");
            emitter.writeln("");
        }
        ExternKind::C => {
            emitter.writeln("unsafe extern \"C\" {");
            emitter.indent += 1;
            emitter.write_indent();
            emitter.writeln(&format!(
                "#[link_name = {}]",
                escape_string(
                    &function
                        .extern_spec
                        .as_ref()
                        .map(|spec| spec.target.clone())
                        .unwrap_or_default()
                )
            ));
            emitter.write_indent();
            emitter.write(&format!("fn {}(", c_extern_import_ident(function)));
            for (index, param) in function.params.iter().enumerate() {
                if index > 0 {
                    emitter.write(", ");
                }
                emitter.write(&rust_value_ident(&param.name));
                emitter.write(": ");
                emitter.write(&param.ty.rust_name());
            }
            emitter.write(")");
            if !matches!(function.return_type, Type::Unit) {
                emitter.write(" -> ");
                emitter.write(&function.return_type.rust_name());
            }
            emitter.writeln(";");
            emitter.indent -= 1;
            emitter.writeln("}");
            emitter.writeln("");
        }
        _ => {}
    }
    if let Some(ExportKind::Js) = function.export_kind {
        emitter.writeln("#[wasm_bindgen::prelude::wasm_bindgen]");
    }
    if function.export_kind == Some(ExportKind::C) {
        emitter.writeln("#[unsafe(no_mangle)]");
    }
    // Foreign exports are real symbols: they must be `pub`, independent of
    // the library-crate visibility flag.
    match function.export_kind {
        Some(ExportKind::C) => emitter.write("pub extern \"C\" "),
        Some(ExportKind::Js) => emitter.write("pub "),
        None => emitter.write(vis_prefix(function.public, emitter.export_pub)),
    }
    if function.async_fn {
        emitter.write("async ");
    }
    emitter.write("fn ");
    let emitted_name = if function.is_test {
        format!("lust_test_{}", rust_value_ident(&function.name))
    } else {
        rust_value_ident(&function.name)
    };
    emitter.write_spanned(&emitted_name, function.span);
    emitter.write(&generic_params_with_lifetimes(
        &function.lifetimes,
        &function.type_params,
        function.lifetimes.is_empty() && matches!(lifetime, RustLifetimeMode::Unified(_)),
    ));
    emitter.write("(");
    for (index, param) in function.params.iter().enumerate() {
        if index > 0 {
            emitter.write(", ");
        }
        if self_tco.as_ref().is_some_and(|changed| changed[index]) {
            emitter.write("mut ");
        }
        emitter.write_spanned(&rust_value_ident(&param.name), param.name_span);
        emitter.write(": ");
        let is_js_boundary = function.export_kind == Some(ExportKind::Js)
            || function
                .extern_spec
                .as_ref()
                .is_some_and(|s| s.kind == ExternKind::Js);
        let mut rendered = if is_js_boundary && let Some(slice_ty) = js_slice_param_type(&param.ty)
        {
            slice_ty
        } else {
            param.ty.rust_impl_fn_name_with_lifetime(input_mode.clone())
        };
        if param.static_fn {
            rendered.push_str(" + 'static");
        }
        emitter.write_spanned(&rendered, param.type_span);
    }
    emitter.write(") -> ");
    emitter.write_spanned(
        &function
            .return_type
            .rust_impl_fn_name_with_lifetime(lifetime),
        function.span,
    );
    emitter.writeln(" {");
    emitter.indent += 1;
    if let Some(spec) = &function.extern_spec {
        let args = function
            .params
            .iter()
            .map(|param| rust_value_ident(&param.name))
            .collect::<Vec<_>>();
        match spec.kind {
            ExternKind::Js => {
                emitter.write_indent();
                emitter.write(&format!("{}(", js_extern_import_ident(function)));
                emitter.write(&args.join(", "));
                emitter.writeln(")");
            }
            ExternKind::C => {
                emitter.write_indent();
                emitter.write("unsafe {");
                emitter.write(&format!("{}(", c_extern_import_ident(function)));
                emitter.write(&args.join(", "));
                emitter.writeln(") }");
            }
            ExternKind::Method => {
                emitter.write_indent();
                if let Some(receiver) = args.first() {
                    emitter.write(&format!("({}).{}(", receiver, spec.target));
                    emitter.write(&args[1..].join(", "));
                    emitter.writeln(")");
                } else {
                    emitter.writeln("()");
                }
            }
            ExternKind::Rust | ExternKind::Async => {
                emitter.write_indent();
                emitter.write(&format!("{}(", spec.target));
                emitter.write(&args.join(", "));
                if spec.kind == ExternKind::Async {
                    emitter.write(").await");
                } else {
                    emitter.write(")");
                }
                emitter.writeln("");
            }
        }
    } else if let Some(changed) = self_tco {
        emitter.emit_self_tco_loop(
            &function.body,
            &function.params,
            &changed,
            TcoTarget::SelfTopLevel {
                fn_key,
                params: &function.params,
                changed: &changed,
            },
        );
    } else {
        emitter.emit_function_body(&function.body);
    }
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");
}

/// Rust-side name of the `wasm_bindgen` import backing a `(js ...)` extern.
pub(super) fn js_extern_import_ident(function: &CheckedFunction) -> String {
    format!("__lust_js_{}", rust_value_ident(&function.name))
}

/// Lower scalar `(ref (vec T))` / `(mutref (vec T))` parameters on `js`
/// `defextern`/`defexport` boundaries to zero-copy `&[T]` / `&mut [T]`
/// typed-array views (`Uint8Array`, `Float32Array`, etc.) for `wasm-bindgen`.
fn js_slice_param_type(ty: &Type) -> Option<String> {
    match ty.strip_lifetimes() {
        Type::Ref { mutable, inner } => match inner.strip_lifetimes() {
            Type::Vec(elem) if mutable => Some(format!("&mut [{}]", elem.rust_name())),
            Type::Vec(elem) => Some(format!("&[{}]", elem.rust_name())),
            _ => None,
        },
        _ => None,
    }
}

/// Rust-side name of the `extern "C"` declaration backing a `(c ...)` extern.
pub(super) fn c_extern_import_ident(function: &CheckedFunction) -> String {
    format!("__lust_c_{}", rust_value_ident(&function.name))
}

// Marker traits like Clone and PartialEq live in the Rust prelude, but
// Display and Debug do not; emitted bounds always use fully-qualified paths.
pub(super) fn rust_trait_path(name: &str) -> String {
    match name {
        "Display" => "std::fmt::Display".to_string(),
        "Debug" => "std::fmt::Debug".to_string(),
        // Hash lives in std::hash, not the prelude — same qualification
        // reason as Display/Debug.
        "Hash" => "std::hash::Hash".to_string(),
        "Clone" | "Copy" | "PartialEq" | "Eq" | "PartialOrd" | "Ord" => name.to_string(),
        // User-defined traits carry canonical module keys; emit as paths.
        other => rust_type_path(other),
    }
}

pub(super) fn generic_parts_with_lifetimes(
    lifetimes: &[String],
    type_params: &[CheckedTypeParam],
    unified_lifetime: bool,
) -> Vec<String> {
    let mut parts = Vec::new();
    if unified_lifetime {
        parts.push("'__lust".to_owned());
    }
    for lt in lifetimes {
        parts.push(crate::types::rust_lifetime_ident(lt));
    }
    parts.extend(type_params.iter().map(|param| {
        if param.bounds.is_empty() {
            rust_type_ident(&param.name)
        } else {
            // Hash implies Eq in Lust's capability algebra, but not in
            // Rust — expand it at emission so `K: Hash` alone satisfies the
            // table's `Eq + Hash` requirement. A user-written explicit Eq
            // bound alongside is deduplicated.
            let mut paths: Vec<String> = param
                .bounds
                .iter()
                .map(|bound| {
                    if bound.external {
                        bound.name.clone()
                    } else {
                        rust_trait_path(&bound.name)
                    }
                })
                .collect();
            if param.bounds.iter().any(|bound| bound.name == "Hash")
                && !param.bounds.iter().any(|bound| bound.name == "Eq")
            {
                paths.push("Eq".to_owned());
            }
            format!("{}: {}", rust_type_ident(&param.name), paths.join(" + "))
        }
    }));
    parts
}

pub(super) fn generic_params_with_lifetimes(
    lifetimes: &[String],
    type_params: &[CheckedTypeParam],
    unified_lifetime: bool,
) -> String {
    let parts = generic_parts_with_lifetimes(lifetimes, type_params, unified_lifetime);
    if parts.is_empty() {
        String::new()
    } else {
        format!("<{}>", parts.join(", "))
    }
}

pub(super) fn mutual_state_enum_signature(
    lifetimes: &[String],
    type_params: &[CheckedTypeParam],
    member_params: &[&[CheckedParam]],
    has_explicit_lt: bool,
) -> (String, String, RustLifetimeMode) {
    let mut used_lts = Vec::new();
    let mut used_tps = Vec::new();
    let mut any_param_borrow = false;
    for params in member_params {
        for param in *params {
            crate::types::lifetime_names(&param.ty, &mut used_lts);
            crate::types::type_param_names(&param.ty, &mut used_tps);
            if param.ty.contains_borrow() {
                any_param_borrow = true;
            }
        }
    }
    let enum_lts: Vec<String> = lifetimes
        .iter()
        .filter(|lt| used_lts.iter().any(|u| u == *lt))
        .cloned()
        .collect();
    let enum_tps: Vec<CheckedTypeParam> = type_params
        .iter()
        .filter(|tp| used_tps.iter().any(|u| u == &tp.name))
        .cloned()
        .collect();
    let (enum_unified_lt, enum_input_mode) = if has_explicit_lt {
        (false, RustLifetimeMode::Elided)
    } else if any_param_borrow {
        let mode = RustLifetimeMode::Unified("'__lust".to_owned());
        (true, mode)
    } else {
        (false, RustLifetimeMode::Elided)
    };
    (
        generic_params_with_lifetimes(&enum_lts, &enum_tps, enum_unified_lt),
        generic_type_args_with_lifetimes(&enum_lts, &enum_tps, enum_unified_lt),
        enum_input_mode,
    )
}

pub(super) fn generic_type_args_with_lifetimes(
    lifetimes: &[String],
    type_params: &[CheckedTypeParam],
    unified_lifetime: bool,
) -> String {
    let mut parts = Vec::new();
    if unified_lifetime {
        parts.push("'__lust".to_owned());
    }
    for lt in lifetimes {
        parts.push(crate::types::rust_lifetime_ident(lt));
    }
    for param in type_params {
        parts.push(rust_type_ident(&param.name));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("<{}>", parts.join(", "))
    }
}

pub(super) fn letrec_lifetime_mode(
    binding: &TypedLetrecBinding,
) -> (RustLifetimeMode, RustLifetimeMode, bool) {
    if !binding.outer_lifetimes.is_empty() {
        (RustLifetimeMode::Elided, RustLifetimeMode::Elided, false)
    } else {
        let mut sig_params = binding.params.clone();
        for cap in &binding.captures {
            if !matches!(cap.mode, CaptureMode::FnRef) {
                let param_ty = match cap.mode {
                    CaptureMode::SharedRef => Type::Ref {
                        mutable: false,
                        inner: Box::new(cap.ty.clone()),
                    },
                    CaptureMode::MutRef => Type::Ref {
                        mutable: true,
                        inner: Box::new(cap.ty.clone()),
                    },
                    _ => cap.ty.clone(),
                };
                sig_params.push(CheckedParam {
                    name: cap.name.clone(),
                    var_id: cap.var_id,
                    ty: param_ty,
                    span: binding.span,
                    name_span: binding.span,
                    type_span: binding.span,
                    static_fn: false,
                });
            }
        }
        let mode = signature_lifetime_mode(&sig_params, &binding.return_type);
        let unified = matches!(mode, RustLifetimeMode::Unified(_));
        (mode.clone(), input_lifetime_mode(mode), unified)
    }
}

pub(super) fn render_capture_param_type(
    cap: &LetrecCapture,
    input_mode: RustLifetimeMode,
) -> String {
    match cap.mode {
        CaptureMode::ByValue | CaptureMode::ReborrowMut => {
            cap.ty.rust_name_with_lifetime(input_mode)
        }
        CaptureMode::SharedRef => format!("&{}", cap.ty.rust_name_with_lifetime(input_mode)),
        CaptureMode::MutRef => format!("&mut {}", cap.ty.rust_name_with_lifetime(input_mode)),
        CaptureMode::FnRef => format!("&LustLrFn{}", cap.fn_type_param.unwrap_or(0)),
    }
}

pub(super) enum TcoTarget<'a> {
    SelfTopLevel {
        fn_key: &'a str,
        params: &'a [CheckedParam],
        changed: &'a [bool],
    },
    SelfLetrec {
        letrec_id: usize,
        binding_index: usize,
        params: &'a [CheckedParam],
        changed: &'a [bool],
    },
    MutualTopLevel {
        state_enum: &'a str,
        members: &'a HashMap<String, (usize, &'a [CheckedParam])>,
    },
    MutualLetrec {
        letrec_id: usize,
        state_enum: &'a str,
        members: &'a HashMap<usize, (usize, &'a [CheckedParam])>,
    },
}

pub(super) fn collect_pattern_names(pattern: &TypedPattern, out: &mut HashSet<String>) {
    match pattern {
        TypedPattern::Binding(binding) => {
            out.insert(binding.name.clone());
        }
        TypedPattern::Variant { fields, .. } => {
            for field in fields {
                collect_pattern_names(field, out);
            }
        }
        TypedPattern::Struct { fields, .. } => {
            for (_, field) in fields {
                collect_pattern_names(field, out);
            }
        }
        TypedPattern::Tuple { elements, .. } | TypedPattern::Array { elements, .. } => {
            for elem in elements {
                collect_pattern_names(elem, out);
            }
        }
        TypedPattern::Range { .. } => {}
        TypedPattern::Or { patterns, .. } => {
            for alt in patterns {
                collect_pattern_names(alt, out);
            }
        }
        TypedPattern::Wildcard { .. } | TypedPattern::Literal { .. } => {}
    }
}

pub(super) fn is_unchanged_param(
    param: &CheckedParam,
    arg: &TypedExpr,
    shadowed: &HashSet<String>,
) -> bool {
    !shadowed.contains(&param.name)
        && matches!(&arg.kind, TypedExprKind::Variable(name) if name == &param.name)
}

pub(super) fn is_safe_borrow_tail_arg(
    arg: &TypedExpr,
    safe_str_params: &HashSet<String>,
    shadowed: &HashSet<String>,
) -> bool {
    match &arg.kind {
        TypedExprKind::String(_) => true,
        TypedExprKind::Variable(name) => !shadowed.contains(name) && safe_str_params.contains(name),
        TypedExprKind::Builtin {
            op: BuiltinOp::Slice,
            args,
        } => args
            .first()
            .is_some_and(|s| is_safe_borrow_tail_arg(s, safe_str_params, shadowed)),
        _ => false,
    }
}

pub(super) fn param_allows_tco_update(
    param: &CheckedParam,
    arg: &TypedExpr,
    safe_str_params: &HashSet<String>,
    shadowed: &HashSet<String>,
) -> bool {
    if is_unchanged_param(param, arg, shadowed) {
        return true;
    }
    if matches!(arg.ty, Type::Never) {
        return false;
    }
    if param.ty.strip_lifetimes() != arg.ty.strip_lifetimes() {
        return false;
    }
    if matches!(
        param.ty.strip_lifetimes(),
        Type::Fn { .. } | Type::Ref { mutable: true, .. }
    ) {
        return false;
    }
    if param.ty.contains_borrow() {
        return matches!(param.ty.strip_lifetimes(), Type::Str)
            && is_safe_borrow_tail_arg(arg, safe_str_params, shadowed);
    }
    true
}

pub(super) fn collect_tail_edges(
    expr: &TypedExpr,
    edges: &mut Vec<usize>,
    match_target: &impl Fn(&TypedExpr) -> Option<usize>,
) {
    match &expr.kind {
        TypedExprKind::Do(items) => {
            if let Some(last) = items.last() {
                collect_tail_edges(last, edges, match_target);
            }
        }
        TypedExprKind::Let { body, .. } | TypedExprKind::Letrec { body, .. } => {
            collect_tail_edges(body, edges, match_target);
        }
        TypedExprKind::If {
            then_branch,
            else_branch,
            ..
        } => {
            collect_tail_edges(then_branch, edges, match_target);
            collect_tail_edges(else_branch, edges, match_target);
        }
        TypedExprKind::Match { arms, .. } => {
            for arm in arms {
                collect_tail_edges(&arm.body, edges, match_target);
            }
        }
        TypedExprKind::Return(Some(inner)) => {
            collect_tail_edges(inner, edges, match_target);
        }
        _ => {
            if let Some(target) = match_target(expr)
                && !edges.contains(&target)
            {
                edges.push(target);
            }
        }
    }
}

pub(super) fn find_tco_sccs(adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    struct Tarjan<'a> {
        adj: &'a [Vec<usize>],
        index: usize,
        indices: Vec<Option<usize>>,
        lowlink: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        sccs: Vec<Vec<usize>>,
    }
    impl Tarjan<'_> {
        fn strongconnect(&mut self, v: usize) {
            let v_idx = self.index;
            self.index += 1;
            self.indices[v] = Some(v_idx);
            self.lowlink[v] = v_idx;
            self.stack.push(v);
            self.on_stack[v] = true;
            for &w in &self.adj[v] {
                if self.indices[w].is_none() {
                    self.strongconnect(w);
                    self.lowlink[v] = self.lowlink[v].min(self.lowlink[w]);
                } else if self.on_stack[w] {
                    self.lowlink[v] = self.lowlink[v].min(self.indices[w].unwrap());
                }
            }
            if self.lowlink[v] == v_idx {
                let mut scc = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack[w] = false;
                    scc.push(w);
                    if w == v {
                        break;
                    }
                }
                scc.sort();
                self.sccs.push(scc);
            }
        }
    }
    let n = adj.len();
    let mut tarjan = Tarjan {
        adj,
        index: 0,
        indices: vec![None; n],
        lowlink: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        sccs: Vec::new(),
    };
    for v in 0..n {
        if tarjan.indices[v].is_none() {
            tarjan.strongconnect(v);
        }
    }
    tarjan.sccs.sort();
    tarjan.sccs
}

pub(super) fn analyze_self_tco(
    body: &TypedExpr,
    params: &[CheckedParam],
    match_self: &impl Fn(&TypedExpr) -> Option<&[TypedExpr]>,
) -> Option<Vec<bool>> {
    pub(super) fn walk(
        expr: &TypedExpr,
        params: &[CheckedParam],
        safe_str_params: &HashSet<String>,
        shadowed: &HashSet<String>,
        match_self: &impl Fn(&TypedExpr) -> Option<&[TypedExpr]>,
        changed: &mut [bool],
        found: &mut bool,
    ) -> bool {
        match &expr.kind {
            TypedExprKind::Do(items) => match items.last() {
                Some(last) => walk(
                    last,
                    params,
                    safe_str_params,
                    shadowed,
                    match_self,
                    changed,
                    found,
                ),
                None => true,
            },
            TypedExprKind::Let { bindings, body } => {
                let mut inner = shadowed.clone();
                for b in bindings {
                    inner.insert(b.name.clone());
                }
                walk(
                    body,
                    params,
                    safe_str_params,
                    &inner,
                    match_self,
                    changed,
                    found,
                )
            }
            TypedExprKind::Letrec { body, .. } => walk(
                body,
                params,
                safe_str_params,
                shadowed,
                match_self,
                changed,
                found,
            ),
            TypedExprKind::If {
                then_branch,
                else_branch,
                ..
            } => {
                walk(
                    then_branch,
                    params,
                    safe_str_params,
                    shadowed,
                    match_self,
                    changed,
                    found,
                ) && walk(
                    else_branch,
                    params,
                    safe_str_params,
                    shadowed,
                    match_self,
                    changed,
                    found,
                )
            }
            TypedExprKind::Match { arms, .. } => arms.iter().all(|arm| {
                let mut inner = shadowed.clone();
                collect_pattern_names(&arm.pattern, &mut inner);
                walk(
                    &arm.body,
                    params,
                    safe_str_params,
                    &inner,
                    match_self,
                    changed,
                    found,
                )
            }),
            TypedExprKind::Return(Some(inner)) => walk(
                inner,
                params,
                safe_str_params,
                shadowed,
                match_self,
                changed,
                found,
            ),
            _ => {
                if let Some(args) = match_self(expr) {
                    if args.len() != params.len() {
                        return false;
                    }
                    for (idx, (param, arg)) in params.iter().zip(args.iter()).enumerate() {
                        if !param_allows_tco_update(param, arg, safe_str_params, shadowed) {
                            return false;
                        }
                        if !is_unchanged_param(param, arg, shadowed) {
                            changed[idx] = true;
                        }
                    }
                    *found = true;
                }
                true
            }
        }
    }

    let safe_str_params: HashSet<String> = params
        .iter()
        .filter(|p| matches!(p.ty.strip_lifetimes(), Type::Str))
        .map(|p| p.name.clone())
        .collect();
    let mut changed = vec![false; params.len()];
    let mut found = false;
    let ok = walk(
        body,
        params,
        &safe_str_params,
        &HashSet::new(),
        match_self,
        &mut changed,
        &mut found,
    );
    (ok && found).then_some(changed)
}

pub(super) fn check_mutual_tail_args<'a>(
    body: &'a TypedExpr,
    safe_str_params: &HashSet<String>,
    shadowed: &HashSet<String>,
    match_member: &impl Fn(&'a TypedExpr) -> Option<(&'a [CheckedParam], &'a [TypedExpr])>,
) -> bool {
    match &body.kind {
        TypedExprKind::Do(items) => match items.last() {
            Some(last) => check_mutual_tail_args(last, safe_str_params, shadowed, match_member),
            None => true,
        },
        TypedExprKind::Let { bindings, body } => {
            let mut inner = shadowed.clone();
            for b in bindings {
                inner.insert(b.name.clone());
            }
            check_mutual_tail_args(body, safe_str_params, &inner, match_member)
        }
        TypedExprKind::Letrec { body, .. } => {
            check_mutual_tail_args(body, safe_str_params, shadowed, match_member)
        }
        TypedExprKind::If {
            then_branch,
            else_branch,
            ..
        } => {
            check_mutual_tail_args(then_branch, safe_str_params, shadowed, match_member)
                && check_mutual_tail_args(else_branch, safe_str_params, shadowed, match_member)
        }
        TypedExprKind::Match { arms, .. } => arms.iter().all(|arm| {
            let mut inner = shadowed.clone();
            collect_pattern_names(&arm.pattern, &mut inner);
            check_mutual_tail_args(&arm.body, safe_str_params, &inner, match_member)
        }),
        TypedExprKind::Return(Some(inner)) => {
            check_mutual_tail_args(inner, safe_str_params, shadowed, match_member)
        }
        _ => {
            if let Some((target_params, args)) = match_member(body) {
                if args.len() != target_params.len() {
                    return false;
                }
                for (param, arg) in target_params.iter().zip(args.iter()) {
                    if matches!(arg.ty, Type::Never)
                        || param.ty.strip_lifetimes() != arg.ty.strip_lifetimes()
                    {
                        return false;
                    }
                    if param.ty.contains_borrow()
                        && !(matches!(param.ty.strip_lifetimes(), Type::Str)
                            && is_safe_borrow_tail_arg(arg, safe_str_params, shadowed))
                    {
                        return false;
                    }
                }
            }
            true
        }
    }
}

pub(super) fn same_type_params(a: &[CheckedTypeParam], b: &[CheckedTypeParam]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(pa, pb)| {
            pa.name == pb.name
                && pa.bounds.len() == pb.bounds.len()
                && pa
                    .bounds
                    .iter()
                    .zip(pb.bounds.iter())
                    .all(|(ba, bb)| ba.name == bb.name)
        })
}

pub(super) fn params_mutual_safe(params: &[CheckedParam]) -> bool {
    params.iter().all(|p| {
        let stripped = p.ty.strip_lifetimes();
        !matches!(stripped, Type::Fn { .. } | Type::Ref { mutable: true, .. })
            && (!p.ty.contains_borrow() || matches!(stripped, Type::Str))
    })
}

pub(super) fn mutual_top_level_eligible<'a>(
    members: &[&'a CheckedFunction],
    member_keys: &HashMap<String, (usize, &'a [CheckedParam])>,
) -> bool {
    let first = members[0];
    if members.iter().any(|m| {
        m.extern_spec.is_some()
            || m.async_fn
            || m.export_kind.is_some()
            || m.return_type.strip_lifetimes() != first.return_type.strip_lifetimes()
            || m.lifetimes != first.lifetimes
            || !same_type_params(&m.type_params, &first.type_params)
            || !params_mutual_safe(&m.params)
            || m.params.iter().any(|p| p.static_fn)
    }) {
        return false;
    }
    members.iter().all(|m| {
        let safe_str: HashSet<String> = m
            .params
            .iter()
            .filter(|p| matches!(p.ty.strip_lifetimes(), Type::Str))
            .map(|p| p.name.clone())
            .collect();
        check_mutual_tail_args(
            &m.body,
            &safe_str,
            &HashSet::new(),
            &|expr| match &expr.kind {
                TypedExprKind::Call {
                    function,
                    args,
                    through_trait: None,
                    ..
                } => member_keys
                    .get(function)
                    .map(|&(_, params)| (params, args.as_slice())),
                _ => None,
            },
        )
    })
}

pub(super) fn mutual_letrec_eligible<'a>(
    letrec_id: usize,
    members: &[(usize, &'a TypedLetrecBinding)],
    member_map: &HashMap<usize, (usize, &'a [CheckedParam])>,
) -> bool {
    let first = members[0].1;
    let first_caps: Vec<(usize, CaptureMode, Option<usize>)> = first
        .captures
        .iter()
        .map(|c| (c.var_id, c.mode, c.fn_type_param))
        .collect();
    if members.iter().any(|(_, m)| {
        let caps: Vec<(usize, CaptureMode, Option<usize>)> = m
            .captures
            .iter()
            .map(|c| (c.var_id, c.mode, c.fn_type_param))
            .collect();
        m.return_type.strip_lifetimes() != first.return_type.strip_lifetimes()
            || m.outer_lifetimes != first.outer_lifetimes
            || !same_type_params(&m.outer_type_params, &first.outer_type_params)
            || caps != first_caps
            || !params_mutual_safe(&m.params)
    }) {
        return false;
    }
    members.iter().all(|(_, m)| {
        let safe_str: HashSet<String> = m
            .params
            .iter()
            .filter(|p| matches!(p.ty.strip_lifetimes(), Type::Str))
            .map(|p| p.name.clone())
            .collect();
        check_mutual_tail_args(
            &m.body,
            &safe_str,
            &HashSet::new(),
            &|expr| match &expr.kind {
                TypedExprKind::LetrecCall {
                    letrec_id: call_lr,
                    binding_index,
                    args,
                    ..
                } if *call_lr == letrec_id => member_map
                    .get(binding_index)
                    .map(|&(_, params)| (params, args.as_slice())),
                _ => None,
            },
        )
    })
}

/// Choose the implicit lifetime rendering for a function-like signature.
/// When surface lifetimes are omitted and a return type contains a borrow
/// and at least one input does, every syntactically visible borrow shares
/// one synthetic lifetime — a conservative analogue of writing the same
/// lifetime on the relevant Rust parameters. If no input can provide the
/// borrow, only a static return can possibly be valid, so the output is
/// rendered that way and rustc remains the final authority.
pub(super) fn signature_lifetime_mode(
    params: &[crate::typed::CheckedParam],
    return_type: &Type,
) -> RustLifetimeMode {
    if !return_type.contains_borrow() {
        RustLifetimeMode::Elided
    } else if params.iter().any(|param| param.ty.contains_borrow()) {
        RustLifetimeMode::Unified("'__lust".to_owned())
    } else {
        RustLifetimeMode::Static
    }
}

pub(super) fn input_lifetime_mode(mode: RustLifetimeMode) -> RustLifetimeMode {
    match mode {
        RustLifetimeMode::Unified(name) => RustLifetimeMode::Unified(name),
        RustLifetimeMode::Elided | RustLifetimeMode::Static => RustLifetimeMode::Elided,
    }
}

pub(super) fn constructor_path(name: &str, type_args: &[Type]) -> String {
    if type_args.is_empty() {
        rust_type_path(name)
    } else {
        format!(
            "{}::<{}>",
            rust_type_path(name),
            type_args
                .iter()
                .map(Type::rust_name)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}
