use super::*;

pub(super) fn determine_capture_mode(var_info: &VarInfo, mutated: bool) -> CaptureMode {
    let stripped = var_info.ty.strip_lifetimes();
    if matches!(stripped, Type::Ref { mutable: true, .. }) && !var_info.mutable {
        return CaptureMode::ReborrowMut;
    }
    if mutated {
        return CaptureMode::MutRef;
    }
    if matches!(stripped, Type::Fn { .. }) && !var_info.fn_boxed {
        return CaptureMode::FnRef;
    }
    if matches!(
        stripped,
        Type::Bool
            | Type::Char
            | Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::I128
            | Type::Isize
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::U128
            | Type::Usize
            | Type::F32
            | Type::F64
            | Type::Unit
            | Type::Str
            | Type::Ref { mutable: false, .. }
    ) {
        CaptureMode::ByValue
    } else {
        CaptureMode::SharedRef
    }
}

pub(super) struct CaptureCtx<'a> {
    pub(super) current_letrec_id: usize,
    pub(super) outer_locals_by_id: &'a HashMap<usize, (String, VarInfo)>,
    pub(super) outer_locals_by_name: &'a HashMap<String, usize>,
    pub(super) outer_letrec_captures: &'a HashMap<(usize, usize), Vec<LetrecCapture>>,
    pub(super) captures: &'a mut HashMap<usize, bool>,
    pub(super) sibling_deps: &'a mut HashSet<usize>,
}

fn record_capture(var_id: usize, mutated: bool, ctx: &mut CaptureCtx<'_>) {
    if !ctx.outer_locals_by_id.contains_key(&var_id) {
        return;
    }
    let entry = ctx.captures.entry(var_id).or_insert(false);
    if mutated {
        *entry = true;
    }
}

fn mark_place_mut(expr: &TypedExpr, local_scope: &HashSet<String>, ctx: &mut CaptureCtx<'_>) {
    match &expr.kind {
        TypedExprKind::Variable(name) => {
            if !local_scope.contains(name)
                && let Some(&var_id) = ctx.outer_locals_by_name.get(name)
            {
                record_capture(var_id, true, ctx);
            }
        }
        TypedExprKind::Field { base, .. } | TypedExprKind::Deref(base) => {
            mark_place_mut(base, local_scope, ctx);
        }
        TypedExprKind::Index { vector, index }
        | TypedExprKind::IndexRef { vector, index }
        | TypedExprKind::IndexMut { vector, index } => {
            mark_place_mut(vector, local_scope, ctx);
            walk_expr_captures(index, local_scope, ctx);
        }
        _ => walk_expr_captures(expr, local_scope, ctx),
    }
}

fn collect_pattern_binding_names(pattern: &TypedPattern, out: &mut Vec<String>) {
    match pattern {
        TypedPattern::Binding(binding) => out.push(binding.name.clone()),
        TypedPattern::Variant { fields, .. } => {
            for field in fields {
                collect_pattern_binding_names(field, out);
            }
        }
        TypedPattern::Struct { fields, .. } => {
            for (_, field) in fields {
                collect_pattern_binding_names(field, out);
            }
        }
        TypedPattern::Tuple { elements, .. } | TypedPattern::Array { elements, .. } => {
            for elem in elements {
                collect_pattern_binding_names(elem, out);
            }
        }
        TypedPattern::Range { .. } => {}
        TypedPattern::Or { patterns, .. } => {
            for alt in patterns {
                collect_pattern_binding_names(alt, out);
            }
        }
        TypedPattern::Wildcard { .. } | TypedPattern::Literal { .. } => {}
    }
}

pub(super) fn walk_expr_captures(
    expr: &TypedExpr,
    local_scope: &HashSet<String>,
    ctx: &mut CaptureCtx<'_>,
) {
    match &expr.kind {
        TypedExprKind::Integer(_)
        | TypedExprKind::Float(_)
        | TypedExprKind::Bool(_)
        | TypedExprKind::Char(_)
        | TypedExprKind::String(_)
        | TypedExprKind::Pass
        | TypedExprKind::IncludeStr(_)
        | TypedExprKind::IncludeBytes(_)
        | TypedExprKind::SizeOf(_)
        | TypedExprKind::AlignOf(_)
        | TypedExprKind::Break
        | TypedExprKind::Continue
        | TypedExprKind::HashMapNew
        | TypedExprKind::HashSetNew
        | TypedExprKind::Const(_)
        | TypedExprKind::FnValue { .. } => {}
        TypedExprKind::Yield(inner)
        | TypedExprKind::GenNext(inner)
        | TypedExprKind::Await(inner)
        | TypedExprKind::SpawnLocal(inner)
        | TypedExprKind::BlockOn(inner) => {
            walk_expr_captures(inner, local_scope, ctx);
        }
        TypedExprKind::ThreadScope(thunks) => {
            for thunk in thunks {
                walk_expr_captures(thunk, local_scope, ctx);
            }
        }
        TypedExprKind::AsyncSelect { first, second } => {
            walk_expr_captures(first, local_scope, ctx);
            walk_expr_captures(second, local_scope, ctx);
        }
        TypedExprKind::AsyncTimeout { future, timeout_ms } => {
            walk_expr_captures(future, local_scope, ctx);
            walk_expr_captures(timeout_ms, local_scope, ctx);
        }
        TypedExprKind::Math { args, .. } => {
            for arg in args {
                walk_expr_captures(arg, local_scope, ctx);
            }
        }
        TypedExprKind::CollOp { op, args, .. } => {
            if op.mutates_first_arg() && !args.is_empty() {
                mark_place_mut(&args[0], local_scope, ctx);
                for arg in &args[1..] {
                    walk_expr_captures(arg, local_scope, ctx);
                }
            } else {
                for arg in args {
                    walk_expr_captures(arg, local_scope, ctx);
                }
            }
        }
        TypedExprKind::ArrayLiteral { elements, .. } => {
            for elem in elements {
                walk_expr_captures(elem, local_scope, ctx);
            }
        }
        TypedExprKind::ArrayRepeat { value, .. } => {
            walk_expr_captures(value, local_scope, ctx);
        }
        TypedExprKind::ArrayLen(arr)
        | TypedExprKind::ArrayToVec(arr)
        | TypedExprKind::ToLeBytes(arr) => {
            walk_expr_captures(arr, local_scope, ctx);
        }
        TypedExprKind::ArrayGet { array, index } => {
            walk_expr_captures(array, local_scope, ctx);
            walk_expr_captures(index, local_scope, ctx);
        }
        TypedExprKind::ArraySet {
            array,
            index,
            value,
        } => {
            walk_expr_captures(array, local_scope, ctx);
            walk_expr_captures(index, local_scope, ctx);
            walk_expr_captures(value, local_scope, ctx);
        }
        TypedExprKind::WithRestarts {
            max_retries,
            action,
            handler,
        } => {
            walk_expr_captures(max_retries, local_scope, ctx);
            walk_expr_captures(action, local_scope, ctx);
            walk_expr_captures(handler, local_scope, ctx);
        }
        TypedExprKind::OrRecover { result, handler } => {
            walk_expr_captures(result, local_scope, ctx);
            walk_expr_captures(handler, local_scope, ctx);
        }
        TypedExprKind::CondErr { kind, message } => {
            walk_expr_captures(kind, local_scope, ctx);
            walk_expr_captures(message, local_scope, ctx);
        }
        TypedExprKind::NumericTower { args, .. }
        | TypedExprKind::SExprOp { args, .. }
        | TypedExprKind::Persistent { args, .. }
        | TypedExprKind::Prop { args, .. } => {
            for arg in args {
                walk_expr_captures(arg, local_scope, ctx);
            }
        }
        TypedExprKind::SExprQuote(tmpl) => walk_sexpr_template_captures(tmpl, local_scope, ctx),
        TypedExprKind::DynamicWind {
            before,
            thunk,
            after,
        } => {
            walk_expr_captures(before, local_scope, ctx);
            walk_expr_captures(thunk, local_scope, ctx);
            walk_expr_captures(after, local_scope, ctx);
        }
        TypedExprKind::UnwindProtect { body, cleanup } => {
            walk_expr_captures(body, local_scope, ctx);
            walk_expr_captures(cleanup, local_scope, ctx);
        }
        TypedExprKind::Variable(name) => {
            if !local_scope.contains(name)
                && let Some(&var_id) = ctx.outer_locals_by_name.get(name)
            {
                record_capture(var_id, false, ctx);
            }
        }
        TypedExprKind::Do(items) => {
            for item in items {
                walk_expr_captures(item, local_scope, ctx);
            }
        }
        TypedExprKind::Let { bindings, body } => {
            let mut inner = local_scope.clone();
            for binding in bindings {
                walk_expr_captures(&binding.value, &inner, ctx);
                inner.insert(binding.name.clone());
            }
            walk_expr_captures(body, &inner, ctx);
        }
        TypedExprKind::Letrec { bindings, body, .. } => {
            for binding in bindings {
                for cap in &binding.captures {
                    record_capture(cap.var_id, matches!(cap.mode, CaptureMode::MutRef), ctx);
                }
            }
            walk_expr_captures(body, local_scope, ctx);
        }
        TypedExprKind::LetrecCall {
            letrec_id,
            binding_index,
            args,
            ..
        } => {
            for arg in args {
                walk_expr_captures(arg, local_scope, ctx);
            }
            if *letrec_id == ctx.current_letrec_id {
                ctx.sibling_deps.insert(*binding_index);
            } else if let Some(outer_caps) =
                ctx.outer_letrec_captures.get(&(*letrec_id, *binding_index))
            {
                for cap in outer_caps {
                    record_capture(cap.var_id, matches!(cap.mode, CaptureMode::MutRef), ctx);
                }
            }
        }
        TypedExprKind::Assign { target, value } => {
            mark_place_mut(target, local_scope, ctx);
            walk_expr_captures(value, local_scope, ctx);
        }
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            walk_expr_captures(condition, local_scope, ctx);
            walk_expr_captures(then_branch, local_scope, ctx);
            walk_expr_captures(else_branch, local_scope, ctx);
        }
        TypedExprKind::While { condition, body } => {
            walk_expr_captures(condition, local_scope, ctx);
            walk_expr_captures(body, local_scope, ctx);
        }
        TypedExprKind::For {
            binding,
            iterable,
            body,
            ..
        } => {
            walk_expr_captures(iterable, local_scope, ctx);
            let mut inner = local_scope.clone();
            inner.insert(binding.clone());
            walk_expr_captures(body, &inner, ctx);
        }
        TypedExprKind::Return(value) => {
            if let Some(value) = value {
                walk_expr_captures(value, local_scope, ctx);
            }
        }
        TypedExprKind::Try {
            operand, map_err, ..
        } => {
            walk_expr_captures(operand, local_scope, ctx);
            if let Some(mapper) = map_err {
                walk_expr_captures(mapper, local_scope, ctx);
            }
        }
        TypedExprKind::ResultCombinator {
            result, operand, ..
        } => {
            walk_expr_captures(result, local_scope, ctx);
            if let Some(operand) = operand {
                walk_expr_captures(operand, local_scope, ctx);
            }
        }
        TypedExprKind::Call { args, .. }
        | TypedExprKind::Builtin { args, .. }
        | TypedExprKind::Format { args, .. }
        | TypedExprKind::MakeEnum { args, .. } => {
            for arg in args {
                walk_expr_captures(arg, local_scope, ctx);
            }
        }
        TypedExprKind::Binary { left, right, .. }
        | TypedExprKind::Index {
            vector: left,
            index: right,
        }
        | TypedExprKind::IndexRef {
            vector: left,
            index: right,
        }
        | TypedExprKind::IndexMut {
            vector: left,
            index: right,
        }
        | TypedExprKind::Cmp { left, right }
        | TypedExprKind::Range {
            lo: left,
            hi: right,
        }
        | TypedExprKind::RcMutSet {
            cell: left,
            value: right,
        }
        | TypedExprKind::RcMutWith {
            cell: left,
            callback: right,
            ..
        }
        | TypedExprKind::ArcMutSet {
            cell: left,
            value: right,
        }
        | TypedExprKind::ArcMutWith {
            cell: left,
            callback: right,
        } => {
            walk_expr_captures(left, local_scope, ctx);
            walk_expr_captures(right, local_scope, ctx);
        }
        TypedExprKind::UnaryMinus(inner)
        | TypedExprKind::Not(inner)
        | TypedExprKind::Len(inner)
        | TypedExprKind::Deref(inner)
        | TypedExprKind::Clone(inner)
        | TypedExprKind::ToString(inner)
        | TypedExprKind::Assert(inner)
        | TypedExprKind::Panic(inner)
        | TypedExprKind::Sqrt(inner)
        | TypedExprKind::IndexCoerce { expr: inner }
        | TypedExprKind::StringCoerce { expr: inner }
        | TypedExprKind::StrBorrowCoerce { expr: inner }
        | TypedExprKind::RcNew(inner)
        | TypedExprKind::RcMutNew(inner)
        | TypedExprKind::ArcNew(inner)
        | TypedExprKind::ArcMutNew(inner)
        | TypedExprKind::ThreadSpawn(inner)
        | TypedExprKind::ThreadJoin(inner)
        | TypedExprKind::ThreadFinished(inner)
        | TypedExprKind::Field { base: inner, .. }
        | TypedExprKind::Cast { base: inner, .. }
        | TypedExprKind::Print { expr: inner, .. }
        | TypedExprKind::BoxClosure(inner) => walk_expr_captures(inner, local_scope, ctx),
        TypedExprKind::Ref { mutable, base } => {
            if *mutable {
                mark_place_mut(base, local_scope, ctx);
            } else {
                walk_expr_captures(base, local_scope, ctx);
            }
        }
        TypedExprKind::Vector { elements, .. } => {
            for elem in elements {
                walk_expr_captures(elem, local_scope, ctx);
            }
        }
        TypedExprKind::Push { vector, value } => {
            mark_place_mut(vector, local_scope, ctx);
            walk_expr_captures(value, local_scope, ctx);
        }
        TypedExprKind::Pop { vector } | TypedExprKind::Sort { vector } => {
            mark_place_mut(vector, local_scope, ctx);
        }
        TypedExprKind::Swap {
            vector,
            first,
            second,
        } => {
            mark_place_mut(vector, local_scope, ctx);
            walk_expr_captures(first, local_scope, ctx);
            walk_expr_captures(second, local_scope, ctx);
        }
        TypedExprKind::SortBy { vector, comparator } => {
            mark_place_mut(vector, local_scope, ctx);
            walk_expr_captures(comparator, local_scope, ctx);
        }
        TypedExprKind::Stream {
            handle, operand, ..
        } => {
            mark_place_mut(handle, local_scope, ctx);
            if let Some(operand) = operand {
                walk_expr_captures(operand, local_scope, ctx);
            }
        }
        TypedExprKind::MapInsert { map, key, value } => {
            mark_place_mut(map, local_scope, ctx);
            walk_expr_captures(key, local_scope, ctx);
            walk_expr_captures(value, local_scope, ctx);
        }
        TypedExprKind::MapGet { mode, map, key } => {
            if matches!(mode, crate::typed::MapGetMode::Mut) {
                mark_place_mut(map, local_scope, ctx);
            } else {
                walk_expr_captures(map, local_scope, ctx);
            }
            walk_expr_captures(key, local_scope, ctx);
        }
        TypedExprKind::MapRemove { map, key } => {
            mark_place_mut(map, local_scope, ctx);
            walk_expr_captures(key, local_scope, ctx);
        }
        TypedExprKind::MapContains { map, key } => {
            walk_expr_captures(map, local_scope, ctx);
            walk_expr_captures(key, local_scope, ctx);
        }
        TypedExprKind::SetInsert { set, element } | TypedExprKind::SetRemove { set, element } => {
            mark_place_mut(set, local_scope, ctx);
            walk_expr_captures(element, local_scope, ctx);
        }
        TypedExprKind::Make { fields, base, .. } => {
            for (_, value) in fields {
                walk_expr_captures(value, local_scope, ctx);
            }
            if let Some(base) = base {
                walk_expr_captures(base, local_scope, ctx);
            }
        }
        TypedExprKind::TupleLiteral(elements) => {
            for elem in elements {
                walk_expr_captures(elem, local_scope, ctx);
            }
        }
        TypedExprKind::TupleGet { tuple, .. } => {
            walk_expr_captures(tuple, local_scope, ctx);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            walk_expr_captures(scrutinee, local_scope, ctx);
            for arm in arms {
                let mut inner = local_scope.clone();
                let mut names = Vec::new();
                collect_pattern_binding_names(&arm.pattern, &mut names);
                inner.extend(names);
                if let Some(guard) = &arm.guard {
                    walk_expr_captures(guard, &inner, ctx);
                }
                walk_expr_captures(&arm.body, &inner, ctx);
            }
        }
        TypedExprKind::Closure { params, body, .. } => {
            let mut inner = local_scope.clone();
            for param in params {
                inner.insert(param.name.clone());
            }
            walk_expr_captures(body, &inner, ctx);
        }
        TypedExprKind::ClosureCall { callee, args } => {
            walk_expr_captures(callee, local_scope, ctx);
            for arg in args {
                walk_expr_captures(arg, local_scope, ctx);
            }
        }
    }
}

fn collect_pattern_type_and_lifetime_refs(
    pattern: &TypedPattern,
    type_params: &mut Vec<String>,
    lifetimes: &mut Vec<String>,
) {
    match pattern {
        TypedPattern::Binding(binding) => {
            collect_type_param_names(&binding.ty, type_params);
            collect_lifetime_names(&binding.ty, lifetimes);
        }
        TypedPattern::Literal { ty, .. } => {
            collect_type_param_names(ty, type_params);
            collect_lifetime_names(ty, lifetimes);
        }
        TypedPattern::Variant { fields, .. } => {
            for field in fields {
                collect_pattern_type_and_lifetime_refs(field, type_params, lifetimes);
            }
        }
        TypedPattern::Struct { fields, .. } => {
            for (_, field) in fields {
                collect_pattern_type_and_lifetime_refs(field, type_params, lifetimes);
            }
        }
        TypedPattern::Tuple { elements, .. } | TypedPattern::Array { elements, .. } => {
            for elem in elements {
                collect_pattern_type_and_lifetime_refs(elem, type_params, lifetimes);
            }
        }
        TypedPattern::Range { ty, .. } => {
            collect_type_param_names(ty, type_params);
            collect_lifetime_names(ty, lifetimes);
        }
        TypedPattern::Or { patterns, .. } => {
            for alt in patterns {
                collect_pattern_type_and_lifetime_refs(alt, type_params, lifetimes);
            }
        }
        TypedPattern::Wildcard { .. } => {}
    }
}

pub(super) fn collect_expr_type_and_lifetime_refs(
    expr: &TypedExpr,
    type_params: &mut Vec<String>,
    lifetimes: &mut Vec<String>,
) {
    collect_type_param_names(&expr.ty, type_params);
    collect_lifetime_names(&expr.ty, lifetimes);
    match &expr.kind {
        TypedExprKind::Integer(_)
        | TypedExprKind::Float(_)
        | TypedExprKind::Bool(_)
        | TypedExprKind::Char(_)
        | TypedExprKind::String(_)
        | TypedExprKind::Pass
        | TypedExprKind::Variable(_)
        | TypedExprKind::Const(_)
        | TypedExprKind::Break
        | TypedExprKind::Continue
        | TypedExprKind::HashMapNew
        | TypedExprKind::HashSetNew
        | TypedExprKind::IncludeStr(_)
        | TypedExprKind::IncludeBytes(_) => {}
        TypedExprKind::SizeOf(ty) | TypedExprKind::AlignOf(ty) => {
            collect_type_param_names(ty, type_params);
            collect_lifetime_names(ty, lifetimes);
        }
        TypedExprKind::ArrayLiteral {
            element_type,
            elements,
        } => {
            collect_type_param_names(element_type, type_params);
            collect_lifetime_names(element_type, lifetimes);
            for elem in elements {
                collect_expr_type_and_lifetime_refs(elem, type_params, lifetimes);
            }
        }
        TypedExprKind::ArrayRepeat {
            element_type,
            value,
            ..
        } => {
            collect_type_param_names(element_type, type_params);
            collect_lifetime_names(element_type, lifetimes);
            collect_expr_type_and_lifetime_refs(value, type_params, lifetimes);
        }
        TypedExprKind::ArrayLen(arr)
        | TypedExprKind::ArrayToVec(arr)
        | TypedExprKind::ToLeBytes(arr) => {
            collect_expr_type_and_lifetime_refs(arr, type_params, lifetimes);
        }
        TypedExprKind::ArrayGet { array, index } => {
            collect_expr_type_and_lifetime_refs(array, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(index, type_params, lifetimes);
        }
        TypedExprKind::ArraySet {
            array,
            index,
            value,
        } => {
            collect_expr_type_and_lifetime_refs(array, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(index, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(value, type_params, lifetimes);
        }
        TypedExprKind::FnValue { type_args, .. } => {
            for arg in type_args {
                collect_type_param_names(arg, type_params);
                collect_lifetime_names(arg, lifetimes);
            }
        }
        TypedExprKind::Yield(inner)
        | TypedExprKind::GenNext(inner)
        | TypedExprKind::Await(inner)
        | TypedExprKind::SpawnLocal(inner)
        | TypedExprKind::BlockOn(inner) => {
            collect_expr_type_and_lifetime_refs(inner, type_params, lifetimes);
        }
        TypedExprKind::ThreadScope(thunks) => {
            for thunk in thunks {
                collect_expr_type_and_lifetime_refs(thunk, type_params, lifetimes);
            }
        }
        TypedExprKind::AsyncSelect { first, second } => {
            collect_expr_type_and_lifetime_refs(first, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(second, type_params, lifetimes);
        }
        TypedExprKind::AsyncTimeout { future, timeout_ms } => {
            collect_expr_type_and_lifetime_refs(future, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(timeout_ms, type_params, lifetimes);
        }
        TypedExprKind::Math { args, .. } => {
            for arg in args {
                collect_expr_type_and_lifetime_refs(arg, type_params, lifetimes);
            }
        }
        TypedExprKind::CollOp {
            elem_type, args, ..
        } => {
            if let Some(ty) = elem_type {
                collect_type_param_names(ty, type_params);
                collect_lifetime_names(ty, lifetimes);
            }
            for arg in args {
                collect_expr_type_and_lifetime_refs(arg, type_params, lifetimes);
            }
        }
        TypedExprKind::WithRestarts {
            max_retries,
            action,
            handler,
        } => {
            collect_expr_type_and_lifetime_refs(max_retries, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(action, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(handler, type_params, lifetimes);
        }
        TypedExprKind::OrRecover { result, handler } => {
            collect_expr_type_and_lifetime_refs(result, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(handler, type_params, lifetimes);
        }
        TypedExprKind::CondErr { kind, message } => {
            collect_expr_type_and_lifetime_refs(kind, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(message, type_params, lifetimes);
        }
        TypedExprKind::NumericTower { args, .. }
        | TypedExprKind::SExprOp { args, .. }
        | TypedExprKind::Persistent { args, .. }
        | TypedExprKind::Prop { args, .. } => {
            for arg in args {
                collect_expr_type_and_lifetime_refs(arg, type_params, lifetimes);
            }
        }
        TypedExprKind::SExprQuote(tmpl) => {
            collect_sexpr_template_refs(tmpl, type_params, lifetimes)
        }
        TypedExprKind::DynamicWind {
            before,
            thunk,
            after,
        } => {
            collect_expr_type_and_lifetime_refs(before, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(thunk, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(after, type_params, lifetimes);
        }
        TypedExprKind::UnwindProtect { body, cleanup } => {
            collect_expr_type_and_lifetime_refs(body, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(cleanup, type_params, lifetimes);
        }
        TypedExprKind::Do(items) => {
            for item in items {
                collect_expr_type_and_lifetime_refs(item, type_params, lifetimes);
            }
        }
        TypedExprKind::Let { bindings, body } => {
            for binding in bindings {
                collect_type_param_names(&binding.ty, type_params);
                collect_lifetime_names(&binding.ty, lifetimes);
                collect_expr_type_and_lifetime_refs(&binding.value, type_params, lifetimes);
            }
            collect_expr_type_and_lifetime_refs(body, type_params, lifetimes);
        }
        TypedExprKind::Letrec { bindings, body, .. } => {
            for binding in bindings {
                for param in &binding.params {
                    collect_type_param_names(&param.ty, type_params);
                    collect_lifetime_names(&param.ty, lifetimes);
                }
                collect_type_param_names(&binding.return_type, type_params);
                collect_lifetime_names(&binding.return_type, lifetimes);
                for cap in &binding.captures {
                    collect_type_param_names(&cap.ty, type_params);
                    collect_lifetime_names(&cap.ty, lifetimes);
                }
                collect_expr_type_and_lifetime_refs(&binding.body, type_params, lifetimes);
            }
            collect_expr_type_and_lifetime_refs(body, type_params, lifetimes);
        }
        TypedExprKind::LetrecCall { args, .. }
        | TypedExprKind::Call { args, .. }
        | TypedExprKind::Builtin { args, .. }
        | TypedExprKind::Format { args, .. } => {
            for arg in args {
                collect_expr_type_and_lifetime_refs(arg, type_params, lifetimes);
            }
        }
        TypedExprKind::MakeEnum {
            type_args, args, ..
        } => {
            for arg in type_args {
                collect_type_param_names(arg, type_params);
                collect_lifetime_names(arg, lifetimes);
            }
            for arg in args {
                collect_expr_type_and_lifetime_refs(arg, type_params, lifetimes);
            }
        }
        TypedExprKind::Make {
            type_args,
            fields,
            base,
            ..
        } => {
            for arg in type_args {
                collect_type_param_names(arg, type_params);
                collect_lifetime_names(arg, lifetimes);
            }
            for (_, value) in fields {
                collect_expr_type_and_lifetime_refs(value, type_params, lifetimes);
            }
            if let Some(base) = base {
                collect_expr_type_and_lifetime_refs(base, type_params, lifetimes);
            }
        }
        TypedExprKind::TupleLiteral(elements) => {
            for elem in elements {
                collect_expr_type_and_lifetime_refs(elem, type_params, lifetimes);
            }
        }
        TypedExprKind::TupleGet { tuple, .. } => {
            collect_expr_type_and_lifetime_refs(tuple, type_params, lifetimes);
        }
        TypedExprKind::Vector {
            element_type,
            elements,
        } => {
            collect_type_param_names(element_type, type_params);
            collect_lifetime_names(element_type, lifetimes);
            for elem in elements {
                collect_expr_type_and_lifetime_refs(elem, type_params, lifetimes);
            }
        }
        TypedExprKind::For {
            binding_type,
            iterable,
            body,
            ..
        } => {
            collect_type_param_names(binding_type, type_params);
            collect_lifetime_names(binding_type, lifetimes);
            collect_expr_type_and_lifetime_refs(iterable, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(body, type_params, lifetimes);
        }
        TypedExprKind::Cast { base, target } => {
            collect_type_param_names(target, type_params);
            collect_lifetime_names(target, lifetimes);
            collect_expr_type_and_lifetime_refs(base, type_params, lifetimes);
        }
        TypedExprKind::Assign {
            target: a,
            value: b,
        }
        | TypedExprKind::If {
            condition: a,
            then_branch: b,
            else_branch: _,
        }
        | TypedExprKind::While {
            condition: a,
            body: b,
        }
        | TypedExprKind::Binary {
            left: a, right: b, ..
        }
        | TypedExprKind::Index {
            vector: a,
            index: b,
        }
        | TypedExprKind::IndexRef {
            vector: a,
            index: b,
        }
        | TypedExprKind::IndexMut {
            vector: a,
            index: b,
        }
        | TypedExprKind::Cmp { left: a, right: b }
        | TypedExprKind::SortBy {
            vector: a,
            comparator: b,
        }
        | TypedExprKind::Range { lo: a, hi: b }
        | TypedExprKind::Push {
            vector: a,
            value: b,
        }
        | TypedExprKind::RcMutSet { cell: a, value: b }
        | TypedExprKind::RcMutWith {
            cell: a,
            callback: b,
            ..
        }
        | TypedExprKind::ArcMutSet { cell: a, value: b }
        | TypedExprKind::ArcMutWith {
            cell: a,
            callback: b,
        }
        | TypedExprKind::MapGet { map: a, key: b, .. }
        | TypedExprKind::MapRemove { map: a, key: b }
        | TypedExprKind::MapContains { map: a, key: b }
        | TypedExprKind::SetInsert { set: a, element: b }
        | TypedExprKind::SetRemove { set: a, element: b } => {
            collect_expr_type_and_lifetime_refs(a, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(b, type_params, lifetimes);
            if let TypedExprKind::If { else_branch, .. } = &expr.kind {
                collect_expr_type_and_lifetime_refs(else_branch, type_params, lifetimes);
            }
        }
        TypedExprKind::Swap {
            vector,
            first,
            second,
        }
        | TypedExprKind::MapInsert {
            map: vector,
            key: first,
            value: second,
        } => {
            collect_expr_type_and_lifetime_refs(vector, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(first, type_params, lifetimes);
            collect_expr_type_and_lifetime_refs(second, type_params, lifetimes);
        }
        TypedExprKind::Return(value) => {
            if let Some(value) = value {
                collect_expr_type_and_lifetime_refs(value, type_params, lifetimes);
            }
        }
        TypedExprKind::Try {
            operand, map_err, ..
        } => {
            collect_expr_type_and_lifetime_refs(operand, type_params, lifetimes);
            if let Some(mapper) = map_err {
                collect_expr_type_and_lifetime_refs(mapper, type_params, lifetimes);
            }
        }
        TypedExprKind::UnaryMinus(operand)
        | TypedExprKind::Not(operand)
        | TypedExprKind::Len(operand)
        | TypedExprKind::Pop { vector: operand }
        | TypedExprKind::Sort { vector: operand }
        | TypedExprKind::Deref(operand)
        | TypedExprKind::Clone(operand)
        | TypedExprKind::ToString(operand)
        | TypedExprKind::Assert(operand)
        | TypedExprKind::Panic(operand)
        | TypedExprKind::Sqrt(operand)
        | TypedExprKind::IndexCoerce { expr: operand }
        | TypedExprKind::StringCoerce { expr: operand }
        | TypedExprKind::StrBorrowCoerce { expr: operand }
        | TypedExprKind::RcNew(operand)
        | TypedExprKind::RcMutNew(operand)
        | TypedExprKind::ArcNew(operand)
        | TypedExprKind::ArcMutNew(operand)
        | TypedExprKind::ThreadSpawn(operand)
        | TypedExprKind::ThreadJoin(operand)
        | TypedExprKind::ThreadFinished(operand)
        | TypedExprKind::Field { base: operand, .. }
        | TypedExprKind::Ref { base: operand, .. }
        | TypedExprKind::Print { expr: operand, .. }
        | TypedExprKind::BoxClosure(operand) => {
            collect_expr_type_and_lifetime_refs(operand, type_params, lifetimes);
        }
        TypedExprKind::ResultCombinator {
            result, operand, ..
        } => {
            collect_expr_type_and_lifetime_refs(result, type_params, lifetimes);
            if let Some(operand) = operand {
                collect_expr_type_and_lifetime_refs(operand, type_params, lifetimes);
            }
        }
        TypedExprKind::Stream {
            handle, operand, ..
        } => {
            collect_expr_type_and_lifetime_refs(handle, type_params, lifetimes);
            if let Some(operand) = operand {
                collect_expr_type_and_lifetime_refs(operand, type_params, lifetimes);
            }
        }
        TypedExprKind::Match { scrutinee, arms } => {
            collect_expr_type_and_lifetime_refs(scrutinee, type_params, lifetimes);
            for arm in arms {
                collect_pattern_type_and_lifetime_refs(&arm.pattern, type_params, lifetimes);
                if let Some(guard) = &arm.guard {
                    collect_expr_type_and_lifetime_refs(guard, type_params, lifetimes);
                }
                collect_expr_type_and_lifetime_refs(&arm.body, type_params, lifetimes);
            }
        }
        TypedExprKind::Closure { params, body, .. } => {
            for param in params {
                collect_type_param_names(&param.ty, type_params);
                collect_lifetime_names(&param.ty, lifetimes);
            }
            collect_expr_type_and_lifetime_refs(body, type_params, lifetimes);
        }
        TypedExprKind::ClosureCall { callee, args } => {
            collect_expr_type_and_lifetime_refs(callee, type_params, lifetimes);
            for arg in args {
                collect_expr_type_and_lifetime_refs(arg, type_params, lifetimes);
            }
        }
    }
}

pub(super) fn validate_format_template(
    template: &str,
    argument_count: usize,
) -> Result<(), String> {
    let mut implicit = 0usize;
    let mut chars = template.chars().peekable();
    while let Some(character) = chars.next() {
        if character != '{' {
            continue;
        }
        match chars.peek() {
            Some('{') => {
                chars.next();
            }
            Some('}') => {
                chars.next();
                implicit += 1;
            }
            Some(':') => {
                chars.next();
                implicit += 1;
            }
            Some(digit) if digit.is_ascii_digit() => {
                while chars
                    .peek()
                    .is_some_and(|character| character.is_ascii_digit() || *character == ':')
                {
                    chars.next();
                }
            }
            _ => {}
        }
    }
    if implicit != argument_count {
        return Err(format!(
            "format template expects approximately {} positional arguments but {} were supplied",
            implicit, argument_count
        ));
    }
    Ok(())
}

pub fn rust_value_ident(name: &str) -> String {
    crate::ident::rust_value_ident(name)
}

pub fn rust_type_ident(name: &str) -> String {
    crate::ident::rust_type_ident(name)
}
