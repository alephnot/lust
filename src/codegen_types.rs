use super::*;

pub(super) fn emit_box_helper(emitter: &mut Emitter, index: usize, ty: &Type) {
    let mut type_params = Vec::new();
    crate::types::type_param_names(ty, &mut type_params);
    let mut generic_params = vec!["__LustBoxF".to_owned()];
    generic_params.extend(type_params.iter().map(|param| rust_type_ident(param)));
    emitter.writeln(&format!(
        "#[allow(dead_code)]\nfn __lust_box_fn{}<{}>(f: __LustBoxF) -> {}\nwhere\n    __LustBoxF: {} + 'static,\n{{\n    Box::new(f)\n}}\n",
        index,
        generic_params.join(", "),
        ty.rust_name(),
        ty.rust_fn_trait_name()
    ));
}

pub(super) fn type_reaches_fn(
    ty: &crate::types::Type,
    fn_types: &std::collections::HashSet<String>,
) -> bool {
    use crate::types::Type;
    match ty {
        Type::Fn { .. } => true,
        // JoinHandle is never Clone, so a thread field blocks the whole
        // derive group exactly like a closure field does. Stream handles
        // are trait objects — not even Debug — the same total drop.
        Type::Thread(_) | Type::Reader | Type::Writer => true,
        Type::Vec(inner) => type_reaches_fn(inner, fn_types),
        Type::Rc(inner) | Type::RcMut(inner) => type_reaches_fn(inner, fn_types),
        Type::Arc(inner) | Type::ArcMut(inner) => type_reaches_fn(inner, fn_types),
        Type::HashSet(inner)
        | Type::PList(inner)
        | Type::PVec(inner)
        | Type::PSet(inner)
        | Type::Array(inner, _) => type_reaches_fn(inner, fn_types),
        Type::Tuple(elems) => elems.iter().any(|e| type_reaches_fn(e, fn_types)),
        Type::PMap(k, v) => type_reaches_fn(k, fn_types) || type_reaches_fn(v, fn_types),
        Type::HashMap(key, value) => {
            type_reaches_fn(key, fn_types) || type_reaches_fn(value, fn_types)
        }
        Type::Ref { mutable: true, .. } => true,
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => type_reaches_fn(inner, fn_types),
        Type::Struct(name) => fn_types.contains(name),
        Type::Generic { name, args } | Type::LifetimeApp { name, args, .. } => {
            fn_types.contains(name) || args.iter().any(|arg| type_reaches_fn(arg, fn_types))
        }
        Type::Assoc { base, .. } => type_reaches_fn(base, fn_types),
        _ => false,
    }
}

/// Scan a field type tree for a predicate, treating user-defined types as
/// opaque leaves: cross-type propagation is the fixpoint's job, not the
/// scan's. Type parameters are opaque too — derives bound them conditionally,
/// so they never block anything by themselves.
pub(super) fn type_tree_any(
    ty: &crate::types::Type,
    predicate: &impl Fn(&crate::types::Type) -> bool,
) -> bool {
    use crate::types::Type;
    if predicate(ty) {
        return true;
    }
    match ty {
        Type::Vec(inner)
        | Type::Rc(inner)
        | Type::RcMut(inner)
        | Type::Arc(inner)
        | Type::ArcMut(inner)
        | Type::Thread(inner)
        | Type::HashSet(inner)
        | Type::Array(inner, _)
        | Type::Range(inner) => type_tree_any(inner, predicate),
        Type::Tuple(elems) => elems.iter().any(|e| type_tree_any(e, predicate)),
        Type::HashMap(key, value) => {
            type_tree_any(key, predicate) || type_tree_any(value, predicate)
        }
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => type_tree_any(inner, predicate),
        Type::Generic { args, .. } | Type::LifetimeApp { args, .. } => {
            args.iter().any(|arg| type_tree_any(arg, predicate))
        }
        Type::Assoc { base, .. } => type_tree_any(base, predicate),
        _ => false,
    }
}

/// User-defined type names referenced anywhere in a field type tree, for
/// fixpoint propagation of the derive blockers.
pub(super) fn collect_user_type_refs(ty: &crate::types::Type, output: &mut Vec<String>) {
    use crate::types::Type;
    match ty {
        Type::Struct(name) => output.push(name.clone()),
        Type::Generic { name, args } | Type::LifetimeApp { name, args, .. } => {
            output.push(name.clone());
            for arg in args {
                collect_user_type_refs(arg, output);
            }
        }
        Type::Vec(inner)
        | Type::Rc(inner)
        | Type::RcMut(inner)
        | Type::Arc(inner)
        | Type::ArcMut(inner)
        | Type::Thread(inner)
        | Type::HashSet(inner)
        | Type::Array(inner, _)
        | Type::Range(inner) => collect_user_type_refs(inner, output),
        Type::Tuple(elems) => {
            for e in elems {
                collect_user_type_refs(e, output);
            }
        }
        Type::HashMap(key, value) => {
            collect_user_type_refs(key, output);
            collect_user_type_refs(value, output);
        }
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => {
            collect_user_type_refs(inner, output);
        }
        Type::Assoc { base, .. } => collect_user_type_refs(base, output),
        _ => {}
    }
}

/// Types that cannot derive `Eq`/`Hash` because of what they transitively
/// store. `Eq` is blocked by floats (Rust refuses the derive: `f64` is not
/// `Eq`); `Hash` is blocked by everything `Eq` is, plus hashmaps, hashsets,
/// and `RefCell` interiors — none of which implement `Hash` because their
/// contents or iteration order can change under the table, literally.
pub(super) fn derive_blockers() -> (
    impl Fn(&crate::types::Type) -> bool,
    impl Fn(&crate::types::Type) -> bool,
    impl Fn(&crate::types::Type) -> bool,
) {
    use crate::types::Type;
    // PartialEq is the base tier: Mutex and JoinHandle implement no
    // equality at all, so containment blocks even the unconditional derive.
    let pe_block = |ty: &Type| {
        matches!(
            ty,
            Type::ArcMut(_) | Type::Thread(_) | Type::Reader | Type::Writer
        )
    };
    let eq_block = |ty: &Type| {
        matches!(
            ty,
            Type::F32
                | Type::F64
                | Type::Complex
                | Type::SExpr
                | Type::ArcMut(_)
                | Type::Thread(_)
                | Type::Reader
                | Type::Writer
        )
    };
    let hash_block = |ty: &Type| {
        matches!(
            ty,
            Type::F32
                | Type::F64
                | Type::Complex
                | Type::HashMap(..)
                | Type::HashSet(_)
                | Type::PMap(..)
                | Type::PSet(_)
                | Type::RcMut(_)
                | Type::ArcMut(_)
                | Type::Thread(_)
                | Type::Reader
                | Type::Writer
        )
    };
    (pe_block, eq_block, hash_block)
}

pub(super) fn derive_attribute(
    name: &str,
    pe_blocked: &std::collections::HashSet<String>,
    eq_blocked: &std::collections::HashSet<String>,
    hash_blocked: &std::collections::HashSet<String>,
) -> String {
    let mut derives = "Debug, Clone".to_owned();
    if !pe_blocked.contains(name) {
        derives.push_str(", PartialEq");
    }
    if !pe_blocked.contains(name) && !eq_blocked.contains(name) {
        derives.push_str(", Eq");
    }
    if !hash_blocked.contains(name) {
        derives.push_str(", Hash");
    }
    format!("#[derive({})]", derives)
}

pub(super) fn vis_prefix(public: bool, export_pub: bool) -> &'static str {
    if public && export_pub {
        "pub "
    } else {
        "pub(crate) "
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_layout_attrs(
    emitter: &mut Emitter,
    name: &str,
    repr: Option<crate::typed::ReprKind>,
    extra_derives: &[String],
    has_fn_type: bool,
    pe_blocked: &std::collections::HashSet<String>,
    eq_blocked: &std::collections::HashSet<String>,
    hash_blocked: &std::collections::HashSet<String>,
) {
    if let Some(repr) = repr {
        let attr = match repr {
            crate::typed::ReprKind::C => "#[repr(C)]",
            crate::typed::ReprKind::Transparent => "#[repr(transparent)]",
        };
        emitter.writeln(attr);
    }
    if !has_fn_type {
        let mut attr = derive_attribute(name, pe_blocked, eq_blocked, hash_blocked);
        if !extra_derives.is_empty() {
            let mut extras: Vec<&str> = Vec::new();
            let needs_copy = extra_derives
                .iter()
                .any(|d| matches!(d.as_str(), "Copy" | "Pod"));
            if needs_copy {
                extras.push("Copy");
            }
            for d in extra_derives {
                match d.as_str() {
                    "Copy" => {}
                    "Pod" => extras.push("bytemuck::Pod"),
                    "Zeroable" => extras.push("bytemuck::Zeroable"),
                    other => extras.push(other),
                }
            }
            if !extras.is_empty() {
                attr.pop(); // strip trailing ']'
                attr.pop(); // strip trailing ')'
                attr.push_str(", ");
                attr.push_str(&extras.join(", "));
                attr.push_str(")]");
            }
        }
        emitter.writeln(&attr);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_struct(
    emitter: &mut Emitter,
    struct_def: &crate::typed::CheckedStruct,
    root_module: &str,
    fn_types: &std::collections::HashSet<String>,
    pe_blocked: &std::collections::HashSet<String>,
    eq_blocked: &std::collections::HashSet<String>,
    hash_blocked: &std::collections::HashSet<String>,
    js_flat_structs: &std::collections::HashSet<String>,
) {
    // `(defopaque name "rust::path")` lowers to a non-constructible alias:
    // no fields, no derives, no layout attributes — the foreign type keeps
    // its own definition and trait impls.
    if let Some(path) = &struct_def.opaque_path {
        emitter.writeln(&format!(
            "{}type {} = {};",
            vis_prefix(struct_def.public, emitter.export_pub),
            rust_type_ident(&struct_def.name),
            path
        ));
        emitter.writeln("");
        return;
    }
    // Injected prelude types exist whether or not a program uses them;
    // compiler infrastructure must not surface as dead-code warnings.
    if matches!(
        struct_def.name.as_str(),
        "ProcessOutput" | "Pair" | "Condition"
    ) {
        emitter.writeln("#[allow(dead_code)]");
    }
    let derive_key = crate::check::canonical_key(root_module, &struct_def.module, &struct_def.name);
    let is_js_flat = js_flat_structs.contains(&derive_key);
    if is_js_flat {
        emitter.writeln("#[wasm_bindgen::prelude::wasm_bindgen]");
    }
    emit_layout_attrs(
        emitter,
        &derive_key,
        struct_def.repr,
        &struct_def.extra_derives,
        fn_types.contains(&derive_key),
        pe_blocked,
        eq_blocked,
        hash_blocked,
    );
    let vis = if is_js_flat {
        "pub "
    } else {
        vis_prefix(struct_def.public, emitter.export_pub)
    };
    emitter.writeln(&format!(
        "{}struct {}{} {{",
        vis,
        rust_type_ident(&struct_def.name),
        generic_params_with_lifetimes(&struct_def.lifetimes, &struct_def.type_params, false)
    ));
    emitter.indent += 1;
    for field in &struct_def.fields {
        emitter.write_indent();
        emitter.write(&format!(
            "{}{}: {},\n",
            vis,
            rust_value_ident(&field.name),
            field.ty.rust_name_with_lifetime(RustLifetimeMode::Static)
        ));
    }
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");
}

pub(super) fn emit_enum(
    emitter: &mut Emitter,
    enum_def: &crate::typed::CheckedEnum,
    root_module: &str,
    fn_types: &std::collections::HashSet<String>,
    pe_blocked: &std::collections::HashSet<String>,
    eq_blocked: &std::collections::HashSet<String>,
    hash_blocked: &std::collections::HashSet<String>,
) {
    // The injected prelude types exist whether or not a program uses
    // them; compiler infrastructure must not surface as dead-code warnings.
    if matches!(
        enum_def.name.as_str(),
        "Result" | "Maybe" | "Ordering" | "Restart"
    ) {
        emitter.writeln("#[allow(dead_code)]");
    }
    let derive_key = crate::check::canonical_key(root_module, &enum_def.module, &enum_def.name);
    emit_layout_attrs(
        emitter,
        &derive_key,
        enum_def.repr,
        &enum_def.extra_derives,
        fn_types.contains(&derive_key),
        pe_blocked,
        eq_blocked,
        hash_blocked,
    );
    emitter.writeln(&format!(
        "{}enum {}{} {{",
        vis_prefix(enum_def.public, emitter.export_pub),
        rust_type_ident(&enum_def.name),
        generic_params_with_lifetimes(&enum_def.lifetimes, &enum_def.type_params, false)
    ));
    emitter.indent += 1;
    for variant in &enum_def.variants {
        emitter.write_indent();
        if variant.fields.is_empty() {
            emitter.write(&format!("{},\n", rust_type_ident(&variant.name)));
        } else if variant.is_struct_variant() {
            let fields = variant
                .fields
                .iter()
                .map(|field| {
                    format!(
                        "{}: {}",
                        rust_value_ident(field.name.as_deref().unwrap_or("_")),
                        field.ty.rust_name_with_lifetime(RustLifetimeMode::Static)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            emitter.write(&format!(
                "{} {{ {} }},\n",
                rust_type_ident(&variant.name),
                fields
            ));
        } else {
            let fields = variant
                .fields
                .iter()
                .map(|field| field.ty.rust_name_with_lifetime(RustLifetimeMode::Static))
                .collect::<Vec<_>>()
                .join(", ");
            emitter.write(&format!(
                "{}({}),\n",
                rust_type_ident(&variant.name),
                fields
            ));
        }
    }
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");
}

pub(super) fn trait_self_receiver(ty: &Type, input_mode: RustLifetimeMode) -> Option<String> {
    match ty.strip_lifetimes() {
        Type::Ref { mutable, inner } if matches!(inner.strip_lifetimes(), Type::Param(name) if name == "Self") => {
            Some(match (input_mode, mutable) {
                (RustLifetimeMode::Elided, false) => "&self".to_owned(),
                (RustLifetimeMode::Elided, true) => "&mut self".to_owned(),
                (RustLifetimeMode::Unified(lt), false) => format!("&{} self", lt),
                (RustLifetimeMode::Unified(lt), true) => format!("&{} mut self", lt),
                (RustLifetimeMode::Static, false) => "&'static self".to_owned(),
                (RustLifetimeMode::Static, true) => "&'static mut self".to_owned(),
            })
        }
        _ => None,
    }
}

pub(super) fn emit_trait(emitter: &mut Emitter, trait_def: &crate::typed::CheckedTrait) {
    let super_clause = if trait_def.supertraits.is_empty() {
        String::new()
    } else {
        format!(
            ": {}",
            trait_def
                .supertraits
                .iter()
                .map(|s| rust_type_path(s))
                .collect::<Vec<_>>()
                .join(" + ")
        )
    };
    emitter.writeln(&format!(
        "{}trait {}{}{} {{",
        vis_prefix(trait_def.public, emitter.export_pub),
        rust_type_ident(&trait_def.name),
        generic_params_with_lifetimes(&[], &trait_def.type_params, false),
        super_clause
    ));
    emitter.indent += 1;
    for assoc in &trait_def.assoc_types {
        emitter.write_indent();
        emitter.writeln(&format!("type {};", rust_type_ident(&assoc.name)));
    }
    for method in &trait_def.methods {
        emitter.write_indent();
        let lifetime = signature_lifetime_mode(&method.params, &method.return_type);
        let input_mode = input_lifetime_mode(lifetime.clone());
        emitter.write(&format!(
            "fn {}{}(",
            rust_value_ident(&method.name),
            if matches!(lifetime, RustLifetimeMode::Unified(_)) {
                "<'__lust>"
            } else {
                ""
            }
        ));
        let mut self_rename: Option<String> = None;
        for (index, param) in method.params.iter().enumerate() {
            if index > 0 {
                emitter.write(", ");
            }
            if index == 0
                && let Some(recv) = trait_self_receiver(&param.ty, input_mode.clone())
            {
                self_rename = Some(param.name.clone());
                emitter.write(&recv);
                continue;
            }
            let mut rendered = param.ty.rust_impl_fn_name_with_lifetime(input_mode.clone());
            if param.static_fn {
                rendered.push_str(" + 'static");
            }
            emitter.write(&format!("{}: {}", rust_value_ident(&param.name), rendered));
        }
        if let Some(body) = &method.default_body {
            emitter.write(&format!(
                ") -> {} {{\n",
                method.return_type.rust_impl_fn_name_with_lifetime(lifetime)
            ));
            emitter.indent += 1;
            if let Some(name) = self_rename {
                emitter
                    .local_renames
                    .push(HashMap::from([(name, "self".to_owned())]));
                emitter.emit_function_body(body);
                emitter.local_renames.pop();
            } else {
                emitter.emit_function_body(body);
            }
            emitter.indent -= 1;
            emitter.write_indent();
            emitter.writeln("}");
        } else {
            emitter.write(&format!(
                ") -> {};\n",
                method.return_type.rust_impl_fn_name_with_lifetime(lifetime)
            ));
        }
    }
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");
}

pub(super) fn emit_impl(
    emitter: &mut Emitter,
    impl_def: &crate::typed::CheckedImpl,
    trait_def: Option<&crate::typed::CheckedTrait>,
) {
    let impl_generics = generic_params_with_lifetimes(&[], &impl_def.type_params, false);
    let target_ty = if impl_def.type_args.is_empty() {
        rust_type_path(&impl_def.type_name)
    } else {
        format!(
            "{}<{}>",
            rust_type_path(&impl_def.type_name),
            impl_def
                .type_args
                .iter()
                .map(|a| a.rust_name_with_lifetime(RustLifetimeMode::Static))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    if impl_def.trait_name.is_empty() {
        emitter.writeln(&format!("impl{} {} {{", impl_generics, target_ty));
    } else {
        let trait_ty = if impl_def.trait_args.is_empty() {
            rust_type_path(&impl_def.trait_name)
        } else {
            format!(
                "{}<{}>",
                rust_type_path(&impl_def.trait_name),
                impl_def
                    .trait_args
                    .iter()
                    .map(|a| a.rust_name_with_lifetime(RustLifetimeMode::Static))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        emitter.writeln(&format!(
            "impl{} {} for {} {{",
            impl_generics, trait_ty, target_ty
        ));
    }
    emitter.indent += 1;
    for assoc in &impl_def.assoc_types {
        emitter.write_indent();
        emitter.writeln(&format!(
            "type {} = {};",
            rust_type_ident(&assoc.name),
            assoc.ty.rust_name_with_lifetime(RustLifetimeMode::Static)
        ));
    }
    for method in &impl_def.methods {
        emitter.write_indent();
        // Match the trait declaration's lifetime mode: when a trait method
        // returns an associated type directly (e.g. `type Output = &'static str`),
        // the normalized concrete `str` return must stay `'static` rather than
        // binding to the receiver lifetime.
        let declared_method = trait_def.and_then(|td| {
            td.methods
                .iter()
                .find(|candidate| candidate.name == method.name)
        });
        let (lifetime, input_mode) = if let Some(declared) = declared_method {
            let trait_mode = signature_lifetime_mode(&declared.params, &declared.return_type);
            let input_mode = input_lifetime_mode(trait_mode.clone());
            let return_mode = if matches!(trait_mode, RustLifetimeMode::Elided)
                && method.return_type.contains_borrow()
            {
                RustLifetimeMode::Static
            } else {
                trait_mode
            };
            (return_mode, input_mode)
        } else {
            let mode = signature_lifetime_mode(&method.params, &method.return_type);
            (mode.clone(), input_lifetime_mode(mode))
        };
        emitter.write(&format!(
            "fn {}{}(",
            rust_value_ident(&method.name),
            if matches!(lifetime, RustLifetimeMode::Unified(_)) {
                "<'__lust>"
            } else {
                ""
            }
        ));
        let mut self_rename: Option<String> = None;
        for (index, param) in method.params.iter().enumerate() {
            if index > 0 {
                emitter.write(", ");
            }
            if index == 0
                && let Some(declared) = declared_method
                && let Some(recv) = trait_self_receiver(&declared.params[0].ty, input_mode.clone())
            {
                self_rename = Some(param.name.clone());
                emitter.write_spanned(&recv, param.name_span);
                continue;
            }
            emitter.write_spanned(&rust_value_ident(&param.name), param.name_span);
            emitter.write(": ");
            let mut rendered = param.ty.rust_impl_fn_name_with_lifetime(input_mode.clone());
            if param.static_fn {
                rendered.push_str(" + 'static");
            }
            emitter.write(&rendered);
        }
        emitter.write(") -> ");
        emitter.write(&method.return_type.rust_impl_fn_name_with_lifetime(lifetime));
        emitter.writeln(" {");
        emitter.indent += 1;
        if let Some(name) = self_rename {
            emitter
                .local_renames
                .push(HashMap::from([(name, "self".to_owned())]));
            emitter.emit_function_body(&method.body);
            emitter.local_renames.pop();
        } else {
            emitter.emit_function_body(&method.body);
        }
        emitter.indent -= 1;
        emitter.writeln("}");
    }
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");
}

pub(super) fn fn_canonical_key(root_module: &str, function: &CheckedFunction) -> String {
    if function.is_test {
        let base = if function.module == root_module {
            function.name.clone()
        } else {
            format!("{}/{}", function.module, function.name)
        };
        return format!("test/{}", base);
    }
    if function.module == root_module {
        function.name.clone()
    } else {
        format!("{}/{}", function.module, function.name)
    }
}

pub(super) fn emit_module_functions(
    emitter: &mut Emitter,
    root_module: &str,
    functions: &[&CheckedFunction],
) {
    let key_to_index: HashMap<String, usize> = functions
        .iter()
        .enumerate()
        .map(|(idx, func)| (fn_canonical_key(root_module, func), idx))
        .collect();
    let mut tail_adj: Vec<Vec<usize>> = vec![Vec::new(); functions.len()];
    for (idx, func) in functions.iter().enumerate() {
        if func.extern_spec.is_some()
            || func.is_test
            || func.gen_elem_type.is_some()
            || func.async_fn
            || func.export_kind.is_some()
        {
            continue;
        }
        collect_tail_edges(&func.body, &mut tail_adj[idx], &|expr| match &expr.kind {
            TypedExprKind::Call {
                function,
                through_trait: None,
                ..
            } => key_to_index.get(function).copied(),
            _ => None,
        });
    }
    let sccs = find_tco_sccs(&tail_adj);
    let mut handled = vec![false; functions.len()];
    for scc in sccs {
        if scc.len() < 2 {
            continue;
        }
        let members: Vec<&CheckedFunction> = scc.iter().map(|&idx| functions[idx]).collect();
        let member_keys: HashMap<String, (usize, &[CheckedParam])> = scc
            .iter()
            .enumerate()
            .map(|(variant_idx, &fn_idx)| {
                (
                    fn_canonical_key(root_module, functions[fn_idx]),
                    (variant_idx, functions[fn_idx].params.as_slice()),
                )
            })
            .collect();
        if mutual_top_level_eligible(&members, &member_keys) {
            emit_mutual_top_level_group(emitter, root_module, &members, &member_keys);
            for &idx in &scc {
                handled[idx] = true;
            }
        }
    }
    for (idx, func) in functions.iter().enumerate() {
        if !handled[idx] {
            if let Some(elem_ty) = &func.gen_elem_type {
                emit_generator(emitter, func, elem_ty);
            } else {
                let fn_key = fn_canonical_key(root_module, func);
                emit_function(emitter, func, &fn_key);
            }
        }
    }
}
