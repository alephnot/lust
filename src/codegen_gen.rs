use super::*;

pub(super) fn expr_has_yield(expr: &TypedExpr) -> bool {
    match &expr.kind {
        TypedExprKind::Yield(_) => true,
        TypedExprKind::Do(items) => items.iter().any(expr_has_yield),
        TypedExprKind::Let { bindings, body } => {
            bindings.iter().any(|b| expr_has_yield(&b.value)) || expr_has_yield(body)
        }
        TypedExprKind::Letrec { body, .. } => expr_has_yield(body),
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            expr_has_yield(condition) || expr_has_yield(then_branch) || expr_has_yield(else_branch)
        }
        TypedExprKind::While { condition, body } => {
            expr_has_yield(condition) || expr_has_yield(body)
        }
        TypedExprKind::For { iterable, body, .. } => {
            expr_has_yield(iterable) || expr_has_yield(body)
        }
        TypedExprKind::Match { scrutinee, arms } => {
            expr_has_yield(scrutinee)
                || arms.iter().any(|a| {
                    a.guard.as_ref().is_some_and(expr_has_yield) || expr_has_yield(&a.body)
                })
        }
        _ => false,
    }
}

pub(super) struct GenBuilder {
    states: Vec<String>,
    slots: Vec<(String, Type)>,
    var_to_slot: HashMap<String, String>,
    assign_target: HashMap<String, String>,
    loop_stack: Vec<(usize, usize)>,
    done_state: usize,
    extra_counter: usize,
    hoisted_letrecs: Vec<String>,
}

impl GenBuilder {
    pub(super) fn new_state(&mut self) -> usize {
        let id = self.states.len();
        self.states.push(String::new());
        id
    }

    pub(super) fn alloc_slot(&mut self, var_name: &str, hint: &str, ty: Type) -> String {
        let slot = format!("__lust_g_{}_{}", self.extra_counter, rust_value_ident(hint));
        self.extra_counter += 1;
        self.slots.push((slot.clone(), ty));
        if !var_name.is_empty() {
            self.var_to_slot.insert(var_name.to_owned(), slot.clone());
            self.assign_target
                .insert(var_name.to_owned(), format!("self.{} = Some", slot));
        }
        slot
    }

    pub(super) fn with_sub_emitter(
        &self,
        emitter: &mut Emitter,
        indent: usize,
        gen_slots: HashMap<String, String>,
        gen_done_state: Option<usize>,
        f: impl FnOnce(&mut Emitter),
    ) -> String {
        let mut sub = Emitter {
            output: String::new(),
            segments: Vec::new(),
            indent,
            current_file: emitter.current_file.clone(),
            box_helpers: Vec::new(),
            slice_helper_used: emitter.slice_helper_used,
            index_of_helper_used: emitter.index_of_helper_used,
            wind_guard_helper_used: emitter.wind_guard_helper_used,
            prop_helper_used: emitter.prop_helper_used,
            bigint_helper_used: emitter.bigint_helper_used,
            rational_helper_used: emitter.rational_helper_used,
            complex_helper_used: emitter.complex_helper_used,
            mono_time_helper_used: emitter.mono_time_helper_used,
            mono_time_ns_helper_used: emitter.mono_time_ns_helper_used,
            stream_helpers_used: emitter.stream_helpers_used,
            run_program_helper_used: emitter.run_program_helper_used,
            run_program_inherit_helper_used: emitter.run_program_inherit_helper_used,
            block_on_helper_used: emitter.block_on_helper_used,
            apply_helper_used: emitter.apply_helper_used,
            web_host_used: emitter.web_host_used,
            export_pub: emitter.export_pub,
            browser_abi: emitter.browser_abi,
            expansion_indices: emitter.expansion_indices.clone(),
            letrec_bindings: emitter.letrec_bindings.clone(),
            active_captures_by_id: HashMap::new(),
            active_captures_by_name: HashMap::new(),
            local_renames: Vec::new(),
            protected_var_names: HashMap::new(),
            var_rust_names: HashMap::new(),
            shadow_counter: emitter.shadow_counter,
            gen_slots,
            tco_counter: emitter.tco_counter,
            gen_done_state,
        };
        f(&mut sub);
        emitter.box_helpers.extend(sub.box_helpers);
        emitter.slice_helper_used = sub.slice_helper_used;
        emitter.index_of_helper_used = sub.index_of_helper_used;
        emitter.wind_guard_helper_used = sub.wind_guard_helper_used;
        emitter.prop_helper_used = sub.prop_helper_used;
        emitter.bigint_helper_used = sub.bigint_helper_used;
        emitter.rational_helper_used = sub.rational_helper_used;
        emitter.complex_helper_used = sub.complex_helper_used;
        emitter.mono_time_helper_used = sub.mono_time_helper_used;
        emitter.mono_time_ns_helper_used = sub.mono_time_ns_helper_used;
        emitter.stream_helpers_used = sub.stream_helpers_used;
        emitter.run_program_helper_used = sub.run_program_helper_used;
        emitter.run_program_inherit_helper_used = sub.run_program_inherit_helper_used;
        emitter.block_on_helper_used = sub.block_on_helper_used;
        emitter.apply_helper_used = sub.apply_helper_used;
        emitter.web_host_used = sub.web_host_used;
        emitter.letrec_bindings = sub.letrec_bindings;
        emitter.shadow_counter = sub.shadow_counter;
        emitter.tco_counter = sub.tco_counter;
        sub.output
    }

    pub(super) fn render_expr(&self, emitter: &mut Emitter, expr: &TypedExpr) -> String {
        let gen_slots = self
            .var_to_slot
            .iter()
            .map(|(name, slot)| {
                let text = if slot.starts_with("__lust_p_") {
                    format!("self.{}.clone()", slot)
                } else {
                    format!("self.{}.as_ref().unwrap().clone()", slot)
                };
                (name.clone(), text)
            })
            .collect();
        self.with_sub_emitter(emitter, 0, gen_slots, Some(self.done_state), |sub| {
            sub.emit_expr(expr);
        })
    }

    pub(super) fn compile(
        &mut self,
        emitter: &mut Emitter,
        expr: &TypedExpr,
        state: usize,
        next: usize,
    ) {
        if !expr_has_yield(expr)
            && !matches!(
                expr.kind,
                TypedExprKind::Break | TypedExprKind::Continue | TypedExprKind::Return(_)
            )
            && !matches!(
                expr.kind,
                TypedExprKind::Do(_) | TypedExprKind::Let { .. } | TypedExprKind::Assign { .. }
            )
        {
            if matches!(expr.kind, TypedExprKind::Pass) {
                self.states[state].push_str(&format!("self.__lust_state = {};", next));
            } else {
                let code = self.render_expr(emitter, expr);
                self.states[state]
                    .push_str(&format!("let _ = {}; self.__lust_state = {};", code, next));
            }
            return;
        }
        match &expr.kind {
            TypedExprKind::Pass => {
                self.states[state].push_str(&format!("self.__lust_state = {};", next));
            }
            TypedExprKind::Yield(inner) => {
                let code = self.render_expr(emitter, inner);
                self.states[state].push_str(&format!(
                    "let __lust_y = {}; self.__lust_state = {}; return Some(__lust_y);",
                    code, next
                ));
            }
            TypedExprKind::Return(_) => {
                self.states[state].push_str(&format!(
                    "self.__lust_state = {}; return None;",
                    self.done_state
                ));
            }
            TypedExprKind::Break => {
                if let Some(&(_, after)) = self.loop_stack.last() {
                    self.states[state].push_str(&format!("self.__lust_state = {};", after));
                }
            }
            TypedExprKind::Continue => {
                if let Some(&(cont, _)) = self.loop_stack.last() {
                    self.states[state].push_str(&format!("self.__lust_state = {};", cont));
                }
            }
            TypedExprKind::Assign { target, value } => {
                if let TypedExprKind::Variable(name) = &target.kind
                    && let Some(lhs) = self.assign_target.get(name).cloned()
                {
                    let val_code = self.render_expr(emitter, value);
                    if lhs.ends_with("Some") {
                        self.states[state].push_str(&format!(
                            "{}({}); self.__lust_state = {};",
                            lhs, val_code, next
                        ));
                    } else {
                        self.states[state].push_str(&format!(
                            "{} = {}; self.__lust_state = {};",
                            lhs, val_code, next
                        ));
                    }
                    return;
                }
                let code = self.render_expr(emitter, expr);
                self.states[state]
                    .push_str(&format!("let _ = {}; self.__lust_state = {};", code, next));
            }
            TypedExprKind::Do(items) => {
                if items.is_empty() {
                    self.states[state].push_str(&format!("self.__lust_state = {};", next));
                    return;
                }
                let mut cur = state;
                for (idx, item) in items.iter().enumerate() {
                    let target = if idx + 1 == items.len() {
                        next
                    } else {
                        self.new_state()
                    };
                    self.compile(emitter, item, cur, target);
                    cur = target;
                }
            }
            TypedExprKind::Let { bindings, body } => {
                let saved_vars = self.var_to_slot.clone();
                let saved_assign = self.assign_target.clone();
                let mut init_code = String::new();
                for binding in bindings {
                    let val_code = self.render_expr(emitter, &binding.value);
                    let slot = self.alloc_slot(&binding.name, &binding.name, binding.ty.clone());
                    init_code.push_str(&format!("self.{} = Some({}); ", slot, val_code));
                }
                let body_state = self.new_state();
                self.states[state]
                    .push_str(&format!("{}self.__lust_state = {};", init_code, body_state));
                self.compile(emitter, body, body_state, next);
                self.var_to_slot = saved_vars;
                self.assign_target = saved_assign;
            }
            TypedExprKind::Letrec {
                letrec_id,
                bindings,
                body,
            } if expr_has_yield(body) => {
                // Hoist letrec definitions into the generator's `next()` scope
                // so sibling states can call them across `yield` points.
                let hoisted = self.with_sub_emitter(emitter, 2, HashMap::new(), None, |sub| {
                    sub.letrec_bindings.insert(*letrec_id, bindings.to_vec());
                    sub.emit_letrec_defs(*letrec_id, bindings);
                });
                self.hoisted_letrecs.push(hoisted);
                self.compile(emitter, body, state, next);
            }
            TypedExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let cond_code = self.render_expr(emitter, condition);
                let then_state = self.new_state();
                let else_state = self.new_state();
                self.states[state].push_str(&format!(
                    "if {} {{ self.__lust_state = {}; }} else {{ self.__lust_state = {}; }}",
                    cond_code, then_state, else_state
                ));
                self.compile(emitter, then_branch, then_state, next);
                self.compile(emitter, else_branch, else_state, next);
            }
            TypedExprKind::While { condition, body } => {
                let cond_state = self.new_state();
                let body_state = self.new_state();
                self.states[state].push_str(&format!("self.__lust_state = {};", cond_state));
                let cond_code = self.render_expr(emitter, condition);
                self.states[cond_state].push_str(&format!(
                    "if {} {{ self.__lust_state = {}; }} else {{ self.__lust_state = {}; }}",
                    cond_code, body_state, next
                ));
                self.loop_stack.push((cond_state, next));
                self.compile(emitter, body, body_state, cond_state);
                self.loop_stack.pop();
            }
            TypedExprKind::For {
                binding,
                binding_type,
                iterable,
                body,
                ..
            } => {
                if let TypedExprKind::Range { lo, hi } = &iterable.kind {
                    let saved_vars = self.var_to_slot.clone();
                    let saved_assign = self.assign_target.clone();
                    let start_code = self.render_expr(emitter, lo);
                    let end_code = self.render_expr(emitter, hi);
                    let var_slot = self.alloc_slot(binding, binding, binding_type.clone());
                    let end_slot = self.alloc_slot("", "end", binding_type.clone());
                    let cond_state = self.new_state();
                    let body_state = self.new_state();
                    let step_state = self.new_state();
                    self.states[state].push_str(&format!(
                        "self.{} = Some({}); self.{} = Some({}); self.__lust_state = {};",
                        var_slot, start_code, end_slot, end_code, cond_state
                    ));
                    self.states[cond_state].push_str(&format!(
                        "if self.{}.as_ref().unwrap() < self.{}.as_ref().unwrap() {{ self.__lust_state = {}; }} else {{ self.__lust_state = {}; }}",
                        var_slot, end_slot, body_state, next
                    ));
                    self.loop_stack.push((step_state, next));
                    self.compile(emitter, body, body_state, step_state);
                    self.loop_stack.pop();
                    self.states[step_state].push_str(&format!(
                        "self.{} = Some(self.{}.as_ref().unwrap().clone() + 1); self.__lust_state = {};",
                        var_slot, var_slot, cond_state
                    ));
                    self.var_to_slot = saved_vars;
                    self.assign_target = saved_assign;
                } else {
                    let code = self.render_expr(emitter, expr);
                    self.states[state]
                        .push_str(&format!("let _ = {}; self.__lust_state = {};", code, next));
                }
            }
            TypedExprKind::Match { scrutinee, arms } => {
                let scrut_code = self.render_expr(emitter, scrutinee);
                let mut dispatch = format!("match {} {{ ", scrut_code);
                for arm in arms {
                    let arm_state = self.new_state();
                    let saved_vars = self.var_to_slot.clone();
                    let saved_assign = self.assign_target.clone();
                    let pat_str = render_pattern_string(&arm.pattern);
                    let guard_str = arm
                        .guard
                        .as_ref()
                        .map(|g| format!(" if {}", self.render_expr(emitter, g)))
                        .unwrap_or_default();
                    dispatch.push_str(&format!(
                        "{}{} => self.__lust_state = {}, ",
                        pat_str, guard_str, arm_state
                    ));
                    self.compile(emitter, &arm.body, arm_state, next);
                    self.var_to_slot = saved_vars;
                    self.assign_target = saved_assign;
                }
                dispatch.push('}');
                self.states[state].push_str(&dispatch);
            }
            _ => {
                let code = self.render_expr(emitter, expr);
                self.states[state]
                    .push_str(&format!("let _ = {}; self.__lust_state = {};", code, next));
            }
        }
    }
}

pub(super) fn render_pattern_string(pattern: &TypedPattern) -> String {
    match pattern {
        TypedPattern::Wildcard { .. } => "_".to_owned(),
        TypedPattern::Binding(binding) => rust_value_ident(&binding.name),
        TypedPattern::Literal { value, .. } => match value {
            crate::typed::LiteralPatternValue::Integer(raw) => raw.clone(),
            crate::typed::LiteralPatternValue::Char(ch) => emit_char_literal(*ch),
            crate::typed::LiteralPatternValue::Bool(flag) => flag.to_string(),
            crate::typed::LiteralPatternValue::String(text) => escape_string(text),
        },
        TypedPattern::Variant {
            enum_name,
            variant,
            fields,
            named_fields,
            rest,
            ..
        } => {
            let head = format!(
                "{}::{}",
                rust_type_path(enum_name),
                rust_type_ident(variant)
            );
            if !named_fields.is_empty() || *rest {
                let mut parts: Vec<String> = named_fields
                    .iter()
                    .zip(fields.iter())
                    .map(|(n, p)| format!("{}: {}", rust_value_ident(n), render_pattern_string(p)))
                    .collect();
                if *rest {
                    parts.push("..".to_owned());
                }
                format!("{} {{ {} }}", head, parts.join(", "))
            } else if fields.is_empty() {
                head
            } else {
                let inner: Vec<String> = fields.iter().map(render_pattern_string).collect();
                format!("{}({})", head, inner.join(", "))
            }
        }
        TypedPattern::Struct {
            struct_name,
            fields,
            rest,
            ..
        } => {
            let mut parts: Vec<String> = fields
                .iter()
                .map(|(name, pat)| {
                    format!("{}: {}", rust_value_ident(name), render_pattern_string(pat))
                })
                .collect();
            if *rest {
                parts.push("..".to_owned());
            }
            format!("{} {{ {} }}", rust_type_path(struct_name), parts.join(", "))
        }
        TypedPattern::Tuple { elements, .. } => {
            let inner: Vec<String> = elements.iter().map(render_pattern_string).collect();
            format!("({})", inner.join(", "))
        }
        TypedPattern::Array { elements, .. } => {
            let inner: Vec<String> = elements.iter().map(render_pattern_string).collect();
            format!("[{}]", inner.join(", "))
        }
        TypedPattern::Range {
            start,
            end,
            inclusive,
            ..
        } => {
            let render_lit = |v: &crate::typed::LiteralPatternValue| match v {
                crate::typed::LiteralPatternValue::Integer(raw) => raw.clone(),
                crate::typed::LiteralPatternValue::Char(ch) => emit_char_literal(*ch),
                crate::typed::LiteralPatternValue::Bool(flag) => flag.to_string(),
                crate::typed::LiteralPatternValue::String(text) => escape_string(text),
            };
            format!(
                "{}{}{}",
                render_lit(start),
                if *inclusive { "..=" } else { ".." },
                render_lit(end)
            )
        }
        TypedPattern::Or { patterns, .. } => {
            let parts: Vec<String> = patterns.iter().map(render_pattern_string).collect();
            parts.join(" | ")
        }
    }
}

pub(super) fn emit_generator(emitter: &mut Emitter, func: &CheckedFunction, elem_ty: &Type) {
    let gen_id = emitter.tco_counter;
    emitter.tco_counter += 1;
    let struct_name = format!("LustGen{}", gen_id);
    let mut builder = GenBuilder {
        states: Vec::new(),
        slots: Vec::new(),
        var_to_slot: HashMap::new(),
        assign_target: HashMap::new(),
        loop_stack: Vec::new(),
        done_state: 0,
        extra_counter: 0,
        hoisted_letrecs: Vec::new(),
    };
    let mut param_fields = Vec::new();
    for param in &func.params {
        let field = format!("__lust_p_{}", rust_value_ident(&param.name));
        builder
            .var_to_slot
            .insert(param.name.clone(), field.clone());
        builder
            .assign_target
            .insert(param.name.clone(), format!("self.{}", field));
        param_fields.push((field, param.ty.clone()));
    }
    let entry = builder.new_state();
    let done = builder.new_state();
    builder.done_state = done;
    builder.states[done] = "return None;".to_owned();
    builder.compile(emitter, &func.body, entry, done);

    let vis = if func.public && emitter.export_pub {
        "pub "
    } else if func.public {
        "pub(crate) "
    } else {
        ""
    };
    let type_params_decl = generic_params_with_lifetimes(&func.lifetimes, &func.type_params, false);
    let mut impl_args: Vec<String> = func
        .lifetimes
        .iter()
        .map(|lt| crate::types::rust_lifetime_ident(lt))
        .collect();
    impl_args.extend(func.type_params.iter().map(|p| rust_type_ident(&p.name)));
    let type_args = if impl_args.is_empty() {
        String::new()
    } else {
        format!("<{}>", impl_args.join(", "))
    };
    let struct_ty = format!("{}{}", struct_name, type_args);
    emitter.writeln("#[allow(dead_code)]");
    emitter.writeln(&format!(
        "{}struct {}{} {{",
        vis, struct_name, type_params_decl
    ));
    emitter.writeln("    __lust_state: usize,");
    for (field, ty) in &param_fields {
        emitter.writeln(&format!("    {}: {},", field, ty.rust_name()));
    }
    for (slot, ty) in &builder.slots {
        emitter.writeln(&format!("    {}: Option<{}>,", slot, ty.rust_name()));
    }
    emitter.writeln("}");
    emitter.writeln(&format!(
        "#[allow(dead_code)]\nimpl{} std::iter::Iterator for {} {{",
        type_params_decl, struct_ty
    ));
    emitter.writeln(&format!("    type Item = {};", elem_ty.rust_name()));
    emitter.writeln(&format!(
        "    fn next(&mut self) -> Option<{}> {{",
        elem_ty.rust_name()
    ));
    for hoisted in &builder.hoisted_letrecs {
        emitter.write(hoisted);
    }
    emitter.writeln("        loop {");
    emitter.writeln("            match self.__lust_state {");
    for (id, body) in builder.states.iter().enumerate() {
        emitter.writeln(&format!("                {} => {{ {} }}", id, body));
    }
    emitter.writeln("                _ => return None,");
    emitter.writeln("            }");
    emitter.writeln("        }");
    emitter.writeln("    }");
    emitter.writeln("}");
    let fn_params: Vec<String> = func
        .params
        .iter()
        .map(|p| format!("{}: {}", rust_value_ident(&p.name), p.ty.rust_name()))
        .collect();
    emitter.writeln("#[allow(dead_code)]");
    emitter.writeln(&format!(
        "{}fn {}{}({}) -> {} {{",
        vis,
        rust_value_ident(&func.name),
        type_params_decl,
        fn_params.join(", "),
        struct_ty
    ));
    emitter.writeln(&format!("    {} {{", struct_name));
    emitter.writeln("        __lust_state: 0,");
    for (param, (field, _)) in func.params.iter().zip(&param_fields) {
        emitter.writeln(&format!(
            "        {}: {},",
            field,
            rust_value_ident(&param.name)
        ));
    }
    for (slot, _) in &builder.slots {
        emitter.writeln(&format!("        {}: None,", slot));
    }
    emitter.writeln("    }");
    emitter.writeln("}\n");
}
