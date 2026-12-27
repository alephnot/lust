use crate::diagnostic::{Diagnostic, FixSafety, TextEdit, fix};
use crate::source::Span;
use crate::typed::{CheckedFunction, CheckedProgram, TypedExpr, TypedExprKind};
use crate::types::Type;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub struct OwnershipHint {
    pub function_id: String,
    pub kind: &'static str,
    pub target: String,
    pub message: String,
    pub suggestion: String,
    pub span: Span,
    pub file: String,
    pub fix_id: Option<String>,
    pub edits: Vec<TextEdit>,
}

fn is_copy_scalar(ty: &Type) -> bool {
    matches!(
        ty.strip_lifetimes(),
        Type::Unit
            | Type::Bool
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
            | Type::Complex
    )
}

fn is_owned_non_copy_hint_candidate(ty: &Type) -> bool {
    matches!(
        ty.strip_lifetimes(),
        Type::String | Type::Vec(_) | Type::HashMap(_, _) | Type::HashSet(_) | Type::Struct(_)
    )
}

fn fn_id(root: &str, func: &CheckedFunction) -> String {
    if func.is_test {
        let base = if func.module == root {
            func.name.clone()
        } else {
            format!("{}/{}", func.module, func.name)
        };
        format!("test/{}", base)
    } else if func.module == root {
        format!("function/{}", func.name)
    } else {
        format!("function/{}/{}", func.module, func.name)
    }
}

fn expr_root_is_var(expr: &TypedExpr, target: &str) -> bool {
    match &expr.kind {
        TypedExprKind::Variable(name) => name == target,
        TypedExprKind::Deref(inner)
        | TypedExprKind::Field { base: inner, .. }
        | TypedExprKind::Ref { base: inner, .. } => expr_root_is_var(inner, target),
        TypedExprKind::Index { vector, .. }
        | TypedExprKind::IndexRef { vector, .. }
        | TypedExprKind::IndexMut { vector, .. }
        | TypedExprKind::ArrayGet { array: vector, .. } => expr_root_is_var(vector, target),
        _ => false,
    }
}

fn collect_mutref_pattern_bindings<'a>(
    pattern: &'a crate::typed::TypedPattern,
    out: &mut Vec<&'a str>,
) {
    match pattern {
        crate::typed::TypedPattern::Binding(b) => {
            if matches!(b.ty.strip_lifetimes(), Type::Ref { mutable: true, .. }) {
                out.push(b.name.as_str());
            }
        }
        crate::typed::TypedPattern::Variant { fields, .. }
        | crate::typed::TypedPattern::Tuple {
            elements: fields, ..
        }
        | crate::typed::TypedPattern::Array {
            elements: fields, ..
        } => {
            for f in fields {
                collect_mutref_pattern_bindings(f, out);
            }
        }
        crate::typed::TypedPattern::Struct { fields, .. } => {
            for (_, f) in fields {
                collect_mutref_pattern_bindings(f, out);
            }
        }
        crate::typed::TypedPattern::Or { patterns, .. } => {
            if let Some(first) = patterns.first() {
                collect_mutref_pattern_bindings(first, out);
            }
        }
        crate::typed::TypedPattern::Wildcard { .. }
        | crate::typed::TypedPattern::Literal { .. }
        | crate::typed::TypedPattern::Range { .. } => {}
    }
}

/// Mark the root variable of a mutating place (`(set! (field (deref p) f) ...)`,
/// `(push! (deref v) ...)`, `(vec-clear! (deref v))`, etc.) as mutated without
/// flipping `under_borrow` to `true` while peeling `Field`/`Deref`/`Index`.
fn mark_place_mutated(
    expr: &TypedExpr,
    param: &str,
    moved_or_mutated: &mut bool,
    borrowed_or_read: &mut bool,
) {
    if *moved_or_mutated {
        return;
    }
    match &expr.kind {
        TypedExprKind::Variable(name) if name == param => {
            *moved_or_mutated = true;
        }
        TypedExprKind::Deref(inner)
        | TypedExprKind::Field { base: inner, .. }
        | TypedExprKind::Ref { base: inner, .. } => {
            mark_place_mutated(inner, param, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::Index { vector, index }
        | TypedExprKind::IndexRef { vector, index }
        | TypedExprKind::IndexMut { vector, index }
        | TypedExprKind::ArrayGet {
            array: vector,
            index,
        } => {
            mark_place_mutated(vector, param, moved_or_mutated, borrowed_or_read);
            scan_param_uses(index, param, true, moved_or_mutated, borrowed_or_read);
        }
        _ => scan_param_uses(expr, param, false, moved_or_mutated, borrowed_or_read),
    }
}

/// Analyze whether `param` is only ever borrowed or inspected inside `expr`
/// (never moved into a consuming slot, assigned, mutated, or returned).
/// Exhaustive over `TypedExprKind` so new mutating/consuming forms cannot
/// silently produce false-positive `mutref-param` or `borrow-param` hints.
fn scan_param_uses(
    expr: &TypedExpr,
    param: &str,
    under_borrow: bool,
    moved_or_mutated: &mut bool,
    borrowed_or_read: &mut bool,
) {
    if *moved_or_mutated {
        return;
    }
    match &expr.kind {
        TypedExprKind::Variable(name) if name == param => {
            if under_borrow {
                *borrowed_or_read = true;
            } else {
                *moved_or_mutated = true;
            }
        }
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
        | TypedExprKind::Return(None) => {}
        TypedExprKind::SExprQuote(tmpl) => {
            if sexpr_template_references_var(tmpl, param) {
                *moved_or_mutated = true;
            }
        }
        TypedExprKind::Ref {
            mutable: true,
            base,
        } => {
            mark_place_mutated(base, param, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::Ref {
            mutable: false,
            base,
        } => {
            scan_param_uses(base, param, true, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::Len(inner)
        | TypedExprKind::ArrayLen(inner)
        | TypedExprKind::Field { base: inner, .. }
        | TypedExprKind::Deref(inner)
        | TypedExprKind::Clone(inner)
        | TypedExprKind::ToString(inner)
        | TypedExprKind::ToLeBytes(inner)
        | TypedExprKind::StrBorrowCoerce { expr: inner }
        | TypedExprKind::Assert(inner)
        | TypedExprKind::Panic(inner)
        | TypedExprKind::Print { expr: inner, .. }
        | TypedExprKind::ThreadFinished(inner)
        | TypedExprKind::Sqrt(inner) => {
            scan_param_uses(inner, param, true, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::Format { args, .. } | TypedExprKind::Builtin { args, .. } => {
            for arg in args {
                scan_param_uses(arg, param, true, moved_or_mutated, borrowed_or_read);
            }
        }
        TypedExprKind::Math { args, .. }
        | TypedExprKind::NumericTower { args, .. }
        | TypedExprKind::SExprOp { args, .. }
        | TypedExprKind::Persistent { args, .. }
        | TypedExprKind::Prop { args, .. } => {
            for arg in args {
                scan_param_uses(arg, param, true, moved_or_mutated, borrowed_or_read);
            }
        }
        TypedExprKind::Binary { left, right, .. } | TypedExprKind::Cmp { left, right } => {
            scan_param_uses(left, param, true, moved_or_mutated, borrowed_or_read);
            scan_param_uses(right, param, true, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::Index { vector, index }
        | TypedExprKind::IndexRef { vector, index }
        | TypedExprKind::ArrayGet {
            array: vector,
            index,
        }
        | TypedExprKind::MapContains {
            map: vector,
            key: index,
        }
        | TypedExprKind::MapGet {
            map: vector,
            key: index,
            ..
        } => {
            scan_param_uses(vector, param, true, moved_or_mutated, borrowed_or_read);
            scan_param_uses(index, param, true, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::IndexMut { vector, index } => {
            mark_place_mutated(vector, param, moved_or_mutated, borrowed_or_read);
            scan_param_uses(index, param, true, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::CollOp { op, args, .. } => {
            for (idx, arg) in args.iter().enumerate() {
                if idx == 0 && op.mutates_first_arg() {
                    mark_place_mutated(arg, param, moved_or_mutated, borrowed_or_read);
                } else {
                    scan_param_uses(arg, param, true, moved_or_mutated, borrowed_or_read);
                }
            }
        }
        TypedExprKind::Stream {
            handle, operand, ..
        } => {
            mark_place_mutated(handle, param, moved_or_mutated, borrowed_or_read);
            if let Some(op) = operand {
                scan_param_uses(op, param, true, moved_or_mutated, borrowed_or_read);
            }
        }
        TypedExprKind::Do(items) | TypedExprKind::ThreadScope(items) => {
            for item in items {
                scan_param_uses(item, param, false, moved_or_mutated, borrowed_or_read);
            }
        }
        TypedExprKind::Let { bindings, body } => {
            let mut shadowed = false;
            for binding in bindings {
                if !shadowed {
                    scan_param_uses(
                        &binding.value,
                        param,
                        false,
                        moved_or_mutated,
                        borrowed_or_read,
                    );
                }
                if binding.name == param {
                    shadowed = true;
                }
            }
            if !shadowed {
                scan_param_uses(body, param, false, moved_or_mutated, borrowed_or_read);
            }
        }
        TypedExprKind::Letrec { bindings, body, .. } => {
            for b in bindings {
                if !b.params.iter().any(|p| p.name == param) {
                    scan_param_uses(&b.body, param, false, moved_or_mutated, borrowed_or_read);
                }
            }
            scan_param_uses(body, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            scan_param_uses(condition, param, false, moved_or_mutated, borrowed_or_read);
            scan_param_uses(
                then_branch,
                param,
                false,
                moved_or_mutated,
                borrowed_or_read,
            );
            scan_param_uses(
                else_branch,
                param,
                false,
                moved_or_mutated,
                borrowed_or_read,
            );
        }
        TypedExprKind::While { condition, body } => {
            scan_param_uses(condition, param, false, moved_or_mutated, borrowed_or_read);
            scan_param_uses(body, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::For {
            binding,
            iterable,
            body,
            ..
        } => {
            scan_param_uses(iterable, param, false, moved_or_mutated, borrowed_or_read);
            if binding != param {
                scan_param_uses(body, param, false, moved_or_mutated, borrowed_or_read);
            }
        }
        TypedExprKind::Match { scrutinee, arms } => {
            let mut_scrutinee = expr_root_is_var(scrutinee, param)
                && matches!(
                    scrutinee.ty.strip_lifetimes(),
                    Type::Ref { mutable: true, .. }
                );
            scan_param_uses(scrutinee, param, true, moved_or_mutated, borrowed_or_read);
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    scan_param_uses(guard, param, false, moved_or_mutated, borrowed_or_read);
                }
                if mut_scrutinee && !*moved_or_mutated {
                    let mut bindings = Vec::new();
                    collect_mutref_pattern_bindings(&arm.pattern, &mut bindings);
                    for bname in bindings {
                        let mut dummy_read = false;
                        scan_param_uses(&arm.body, bname, false, moved_or_mutated, &mut dummy_read);
                        if *moved_or_mutated {
                            break;
                        }
                    }
                }
                scan_param_uses(&arm.body, param, false, moved_or_mutated, borrowed_or_read);
            }
        }
        TypedExprKind::Call { args, .. }
        | TypedExprKind::LetrecCall { args, .. }
        | TypedExprKind::TupleLiteral(args)
        | TypedExprKind::Vector { elements: args, .. }
        | TypedExprKind::ArrayLiteral { elements: args, .. }
        | TypedExprKind::MakeEnum { args, .. } => {
            for arg in args {
                scan_param_uses(arg, param, false, moved_or_mutated, borrowed_or_read);
            }
        }
        TypedExprKind::Make { fields, base, .. } => {
            if let Some(b) = base {
                scan_param_uses(b, param, false, moved_or_mutated, borrowed_or_read);
            }
            for (_, v) in fields {
                scan_param_uses(v, param, false, moved_or_mutated, borrowed_or_read);
            }
        }
        TypedExprKind::ClosureCall { callee, args } => {
            scan_param_uses(callee, param, false, moved_or_mutated, borrowed_or_read);
            for arg in args {
                scan_param_uses(arg, param, false, moved_or_mutated, borrowed_or_read);
            }
        }
        TypedExprKind::Closure { params, body, .. } => {
            if !params.iter().any(|p| p.name == param) {
                scan_param_uses(body, param, false, moved_or_mutated, borrowed_or_read);
            }
        }
        TypedExprKind::Assign { target, value } => {
            mark_place_mutated(target, param, moved_or_mutated, borrowed_or_read);
            scan_param_uses(value, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::Push { vector, value } => {
            mark_place_mutated(vector, param, moved_or_mutated, borrowed_or_read);
            scan_param_uses(value, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::Pop { vector } | TypedExprKind::Sort { vector } => {
            mark_place_mutated(vector, param, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::SortBy { vector, comparator } => {
            mark_place_mutated(vector, param, moved_or_mutated, borrowed_or_read);
            scan_param_uses(comparator, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::Swap {
            vector,
            first,
            second,
        } => {
            mark_place_mutated(vector, param, moved_or_mutated, borrowed_or_read);
            scan_param_uses(first, param, true, moved_or_mutated, borrowed_or_read);
            scan_param_uses(second, param, true, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::ArraySet {
            array,
            index,
            value,
        } => {
            mark_place_mutated(array, param, moved_or_mutated, borrowed_or_read);
            scan_param_uses(index, param, true, moved_or_mutated, borrowed_or_read);
            scan_param_uses(value, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::MapInsert { map, key, value } => {
            mark_place_mutated(map, param, moved_or_mutated, borrowed_or_read);
            scan_param_uses(key, param, false, moved_or_mutated, borrowed_or_read);
            scan_param_uses(value, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::MapRemove { map, key } => {
            mark_place_mutated(map, param, moved_or_mutated, borrowed_or_read);
            scan_param_uses(key, param, true, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::SetInsert { set, element } => {
            mark_place_mutated(set, param, moved_or_mutated, borrowed_or_read);
            scan_param_uses(element, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::SetRemove { set, element } => {
            mark_place_mutated(set, param, moved_or_mutated, borrowed_or_read);
            scan_param_uses(element, param, true, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::RcMutSet { cell, value } | TypedExprKind::ArcMutSet { cell, value } => {
            mark_place_mutated(cell, param, moved_or_mutated, borrowed_or_read);
            scan_param_uses(value, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::RcMutWith {
            cell,
            callback,
            mutable,
        } => {
            if *mutable {
                mark_place_mutated(cell, param, moved_or_mutated, borrowed_or_read);
            } else {
                scan_param_uses(cell, param, true, moved_or_mutated, borrowed_or_read);
            }
            scan_param_uses(callback, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::ArcMutWith { cell, callback } => {
            mark_place_mutated(cell, param, moved_or_mutated, borrowed_or_read);
            scan_param_uses(callback, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::Return(Some(inner))
        | TypedExprKind::Yield(inner)
        | TypedExprKind::BoxClosure(inner)
        | TypedExprKind::StringCoerce { expr: inner }
        | TypedExprKind::IndexCoerce { expr: inner }
        | TypedExprKind::Cast { base: inner, .. }
        | TypedExprKind::Not(inner)
        | TypedExprKind::UnaryMinus(inner)
        | TypedExprKind::TupleGet { tuple: inner, .. }
        | TypedExprKind::ArrayToVec(inner)
        | TypedExprKind::ArrayRepeat { value: inner, .. }
        | TypedExprKind::RcNew(inner)
        | TypedExprKind::RcMutNew(inner)
        | TypedExprKind::ArcNew(inner)
        | TypedExprKind::ArcMutNew(inner)
        | TypedExprKind::ThreadSpawn(inner)
        | TypedExprKind::ThreadJoin(inner)
        | TypedExprKind::GenNext(inner)
        | TypedExprKind::Await(inner)
        | TypedExprKind::SpawnLocal(inner)
        | TypedExprKind::BlockOn(inner) => {
            scan_param_uses(inner, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::Try {
            operand, map_err, ..
        } => {
            scan_param_uses(operand, param, false, moved_or_mutated, borrowed_or_read);
            if let Some(m) = map_err {
                scan_param_uses(m, param, false, moved_or_mutated, borrowed_or_read);
            }
        }
        TypedExprKind::ResultCombinator {
            result, operand, ..
        } => {
            scan_param_uses(result, param, false, moved_or_mutated, borrowed_or_read);
            if let Some(op) = operand {
                scan_param_uses(op, param, false, moved_or_mutated, borrowed_or_read);
            }
        }
        TypedExprKind::Range { lo, hi } => {
            scan_param_uses(lo, param, true, moved_or_mutated, borrowed_or_read);
            scan_param_uses(hi, param, true, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::UnwindProtect { body, cleanup } => {
            scan_param_uses(body, param, false, moved_or_mutated, borrowed_or_read);
            scan_param_uses(cleanup, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::DynamicWind {
            before,
            thunk,
            after,
        } => {
            scan_param_uses(before, param, false, moved_or_mutated, borrowed_or_read);
            scan_param_uses(thunk, param, false, moved_or_mutated, borrowed_or_read);
            scan_param_uses(after, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::WithRestarts {
            max_retries,
            action,
            handler,
        } => {
            scan_param_uses(
                max_retries,
                param,
                false,
                moved_or_mutated,
                borrowed_or_read,
            );
            scan_param_uses(action, param, false, moved_or_mutated, borrowed_or_read);
            scan_param_uses(handler, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::OrRecover { result, handler } => {
            scan_param_uses(result, param, false, moved_or_mutated, borrowed_or_read);
            scan_param_uses(handler, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::CondErr { kind, message } => {
            scan_param_uses(kind, param, false, moved_or_mutated, borrowed_or_read);
            scan_param_uses(message, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::AsyncSelect { first, second } => {
            scan_param_uses(first, param, false, moved_or_mutated, borrowed_or_read);
            scan_param_uses(second, param, false, moved_or_mutated, borrowed_or_read);
        }
        TypedExprKind::AsyncTimeout { future, timeout_ms } => {
            scan_param_uses(future, param, false, moved_or_mutated, borrowed_or_read);
            scan_param_uses(timeout_ms, param, true, moved_or_mutated, borrowed_or_read);
        }
    }
}

fn collect_redundant_clones(
    expr: &TypedExpr,
    file: &str,
    fn_key: &str,
    hints: &mut Vec<OwnershipHint>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match &expr.kind {
        TypedExprKind::Clone(inner) if is_copy_scalar(&inner.ty) => {
            let clone_edits =
                if inner.span.start > expr.span.start && inner.span.end < expr.span.end {
                    vec![
                        TextEdit {
                            start: expr.span.start,
                            end: inner.span.start,
                            replacement: String::new(),
                        },
                        TextEdit {
                            start: inner.span.end,
                            end: expr.span.end,
                            replacement: String::new(),
                        },
                    ]
                } else {
                    Vec::new()
                };
            hints.push(OwnershipHint {
                function_id: fn_key.to_owned(),
                kind: "redundant-clone",
                target: inner.ty.to_string(),
                message: format!("redundant clone of Copy value of type {}", inner.ty),
                suggestion: "remove the (clone ...) wrapper".to_owned(),
                span: expr.span,
                file: file.to_owned(),
                fix_id: (!clone_edits.is_empty()).then(|| "remove-redundant-clone".to_owned()),
                edits: clone_edits.clone(),
            });
            let mut diag = Diagnostic::warning(
                "LST3502",
                format!("redundant clone of Copy type {}", inner.ty),
                Some(expr.span),
            )
            .help("Copy scalars duplicate by value without calling clone");
            if !clone_edits.is_empty() {
                diag = diag.fix(fix(
                    "remove-redundant-clone",
                    "Remove the redundant (clone ...) wrapper around this Copy value",
                    FixSafety::BehaviorPreserving,
                    clone_edits,
                ));
            }
            diagnostics.push(diag);
            collect_redundant_clones(inner, file, fn_key, hints, diagnostics);
        }
        TypedExprKind::Clone(inner)
        | TypedExprKind::Yield(inner)
        | TypedExprKind::GenNext(inner)
        | TypedExprKind::Await(inner)
        | TypedExprKind::SpawnLocal(inner)
        | TypedExprKind::BlockOn(inner)
        | TypedExprKind::Assert(inner)
        | TypedExprKind::Panic(inner)
        | TypedExprKind::UnaryMinus(inner)
        | TypedExprKind::Not(inner)
        | TypedExprKind::Deref(inner)
        | TypedExprKind::Len(inner)
        | TypedExprKind::Ref { base: inner, .. }
        | TypedExprKind::Cast { base: inner, .. }
        | TypedExprKind::Field { base: inner, .. }
        | TypedExprKind::TupleGet { tuple: inner, .. }
        | TypedExprKind::IndexCoerce { expr: inner }
        | TypedExprKind::StringCoerce { expr: inner }
        | TypedExprKind::StrBorrowCoerce { expr: inner }
        | TypedExprKind::ToString(inner)
        | TypedExprKind::BoxClosure(inner)
        | TypedExprKind::Closure { body: inner, .. }
        | TypedExprKind::Print { expr: inner, .. }
        | TypedExprKind::Return(Some(inner))
        | TypedExprKind::Pop { vector: inner }
        | TypedExprKind::Sort { vector: inner }
        | TypedExprKind::ThreadFinished(inner) => {
            collect_redundant_clones(inner, file, fn_key, hints, diagnostics);
        }
        TypedExprKind::Try {
            operand, map_err, ..
        } => {
            collect_redundant_clones(operand, file, fn_key, hints, diagnostics);
            if let Some(m) = map_err {
                collect_redundant_clones(m, file, fn_key, hints, diagnostics);
            }
        }
        TypedExprKind::Binary { left, right, .. }
        | TypedExprKind::Cmp { left, right }
        | TypedExprKind::Index {
            vector: left,
            index: right,
        }
        | TypedExprKind::IndexMut {
            vector: left,
            index: right,
        }
        | TypedExprKind::Push {
            vector: left,
            value: right,
        }
        | TypedExprKind::Assign {
            target: left,
            value: right,
        }
        | TypedExprKind::While {
            condition: left,
            body: right,
        } => {
            collect_redundant_clones(left, file, fn_key, hints, diagnostics);
            collect_redundant_clones(right, file, fn_key, hints, diagnostics);
        }
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            collect_redundant_clones(condition, file, fn_key, hints, diagnostics);
            collect_redundant_clones(then_branch, file, fn_key, hints, diagnostics);
            collect_redundant_clones(else_branch, file, fn_key, hints, diagnostics);
        }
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
        | TypedExprKind::Call { args: items, .. }
        | TypedExprKind::LetrecCall { args: items, .. }
        | TypedExprKind::MakeEnum { args: items, .. } => {
            for item in items {
                collect_redundant_clones(item, file, fn_key, hints, diagnostics);
            }
        }
        TypedExprKind::Let { bindings, body } => {
            for b in bindings {
                collect_redundant_clones(&b.value, file, fn_key, hints, diagnostics);
            }
            collect_redundant_clones(body, file, fn_key, hints, diagnostics);
        }
        TypedExprKind::Letrec { bindings, body, .. } => {
            for b in bindings {
                collect_redundant_clones(&b.body, file, fn_key, hints, diagnostics);
            }
            collect_redundant_clones(body, file, fn_key, hints, diagnostics);
        }
        TypedExprKind::For { iterable, body, .. } => {
            collect_redundant_clones(iterable, file, fn_key, hints, diagnostics);
            collect_redundant_clones(body, file, fn_key, hints, diagnostics);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            collect_redundant_clones(scrutinee, file, fn_key, hints, diagnostics);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    collect_redundant_clones(g, file, fn_key, hints, diagnostics);
                }
                collect_redundant_clones(&arm.body, file, fn_key, hints, diagnostics);
            }
        }
        TypedExprKind::Make { fields, base, .. } => {
            if let Some(b) = base {
                collect_redundant_clones(b, file, fn_key, hints, diagnostics);
            }
            for (_, v) in fields {
                collect_redundant_clones(v, file, fn_key, hints, diagnostics);
            }
        }
        TypedExprKind::ClosureCall { callee, args } => {
            collect_redundant_clones(callee, file, fn_key, hints, diagnostics);
            for a in args {
                collect_redundant_clones(a, file, fn_key, hints, diagnostics);
            }
        }
        TypedExprKind::Builtin { args: items, .. }
        | TypedExprKind::NumericTower { args: items, .. }
        | TypedExprKind::SExprOp { args: items, .. }
        | TypedExprKind::Persistent { args: items, .. }
        | TypedExprKind::Prop { args: items, .. }
        | TypedExprKind::ThreadScope(items) => {
            for item in items {
                collect_redundant_clones(item, file, fn_key, hints, diagnostics);
            }
        }
        TypedExprKind::Sqrt(inner)
        | TypedExprKind::ArrayLen(inner)
        | TypedExprKind::ArrayToVec(inner)
        | TypedExprKind::ArrayRepeat { value: inner, .. }
        | TypedExprKind::ToLeBytes(inner)
        | TypedExprKind::RcNew(inner)
        | TypedExprKind::RcMutNew(inner)
        | TypedExprKind::ArcNew(inner)
        | TypedExprKind::ArcMutNew(inner)
        | TypedExprKind::ThreadSpawn(inner)
        | TypedExprKind::ThreadJoin(inner) => {
            collect_redundant_clones(inner, file, fn_key, hints, diagnostics);
        }
        TypedExprKind::IndexRef {
            vector: a,
            index: b,
        }
        | TypedExprKind::ArrayGet { array: a, index: b }
        | TypedExprKind::UnwindProtect {
            body: a,
            cleanup: b,
        }
        | TypedExprKind::SortBy {
            vector: a,
            comparator: b,
        }
        | TypedExprKind::Range { lo: a, hi: b }
        | TypedExprKind::RcMutSet { cell: a, value: b }
        | TypedExprKind::ArcMutSet { cell: a, value: b }
        | TypedExprKind::RcMutWith {
            cell: a,
            callback: b,
            ..
        }
        | TypedExprKind::ArcMutWith {
            cell: a,
            callback: b,
        }
        | TypedExprKind::MapGet { map: a, key: b, .. }
        | TypedExprKind::MapContains { map: a, key: b }
        | TypedExprKind::MapRemove { map: a, key: b }
        | TypedExprKind::SetInsert { set: a, element: b }
        | TypedExprKind::SetRemove { set: a, element: b }
        | TypedExprKind::OrRecover {
            result: a,
            handler: b,
        }
        | TypedExprKind::CondErr {
            kind: a,
            message: b,
        }
        | TypedExprKind::AsyncSelect {
            first: a,
            second: b,
        }
        | TypedExprKind::AsyncTimeout {
            future: a,
            timeout_ms: b,
        } => {
            collect_redundant_clones(a, file, fn_key, hints, diagnostics);
            collect_redundant_clones(b, file, fn_key, hints, diagnostics);
        }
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
        } => {
            collect_redundant_clones(a, file, fn_key, hints, diagnostics);
            collect_redundant_clones(b, file, fn_key, hints, diagnostics);
            collect_redundant_clones(c, file, fn_key, hints, diagnostics);
        }
        TypedExprKind::ResultCombinator {
            result, operand, ..
        } => {
            collect_redundant_clones(result, file, fn_key, hints, diagnostics);
            if let Some(op) = operand {
                collect_redundant_clones(op, file, fn_key, hints, diagnostics);
            }
        }
        TypedExprKind::Stream {
            handle, operand, ..
        } => {
            collect_redundant_clones(handle, file, fn_key, hints, diagnostics);
            if let Some(op) = operand {
                collect_redundant_clones(op, file, fn_key, hints, diagnostics);
            }
        }
        TypedExprKind::SExprQuote(tmpl) => {
            collect_sexpr_redundant_clones(tmpl, file, fn_key, hints, diagnostics);
        }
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
        | TypedExprKind::Return(None) => {}
    }
}

fn collect_sexpr_redundant_clones(
    tmpl: &crate::typed::SExprTemplate,
    file: &str,
    fn_key: &str,
    hints: &mut Vec<OwnershipHint>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if let crate::typed::SExprTemplate::List(items) = tmpl {
        for item in items {
            match item {
                crate::typed::SExprTemplateItem::Item(inner) => {
                    collect_sexpr_redundant_clones(inner, file, fn_key, hints, diagnostics);
                }
                crate::typed::SExprTemplateItem::Unquote(expr)
                | crate::typed::SExprTemplateItem::Splice(expr) => {
                    collect_redundant_clones(expr, file, fn_key, hints, diagnostics);
                }
            }
        }
    }
}

fn count_lifetime_occurrences(ty: &Type, target: &str) -> usize {
    match ty {
        Type::Lifetime { lifetime, inner } => {
            usize::from(lifetime == target) + count_lifetime_occurrences(inner, target)
        }
        Type::LifetimeApp {
            lifetimes, args, ..
        } => {
            lifetimes.iter().filter(|lt| lt.as_str() == target).count()
                + args
                    .iter()
                    .map(|a| count_lifetime_occurrences(a, target))
                    .sum::<usize>()
        }
        Type::Ref { inner, .. }
        | Type::Vec(inner)
        | Type::Rc(inner)
        | Type::RcMut(inner)
        | Type::Arc(inner)
        | Type::ArcMut(inner)
        | Type::Thread(inner)
        | Type::HashSet(inner)
        | Type::Array(inner, _)
        | Type::Range(inner)
        | Type::Iter(inner)
        | Type::Future(inner)
        | Type::PList(inner)
        | Type::PVec(inner)
        | Type::PSet(inner) => count_lifetime_occurrences(inner, target),
        Type::HashMap(k, v) | Type::PMap(k, v) => {
            count_lifetime_occurrences(k, target) + count_lifetime_occurrences(v, target)
        }
        Type::Tuple(elems) => elems
            .iter()
            .map(|e| count_lifetime_occurrences(e, target))
            .sum(),
        Type::Generic { args, .. } => args
            .iter()
            .map(|a| count_lifetime_occurrences(a, target))
            .sum(),
        Type::Fn { params, ret } => {
            params
                .iter()
                .map(|p| count_lifetime_occurrences(p, target))
                .sum::<usize>()
                + count_lifetime_occurrences(ret, target)
        }
        _ => 0,
    }
}

fn collect_called_functions(expr: &TypedExpr, out: &mut HashSet<String>) {
    match &expr.kind {
        TypedExprKind::Call {
            function,
            args,
            through_trait,
            ..
        } => {
            if through_trait.is_none() {
                out.insert(function.clone());
            }
            for a in args {
                collect_called_functions(a, out);
            }
        }
        TypedExprKind::FnValue { function, .. } => {
            out.insert(function.clone());
        }
        TypedExprKind::ClosureCall { callee, args } => {
            collect_called_functions(callee, out);
            for a in args {
                collect_called_functions(a, out);
            }
        }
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
        | TypedExprKind::MakeEnum { args: items, .. }
        | TypedExprKind::LetrecCall { args: items, .. }
        | TypedExprKind::NumericTower { args: items, .. }
        | TypedExprKind::SExprOp { args: items, .. }
        | TypedExprKind::Persistent { args: items, .. }
        | TypedExprKind::Prop { args: items, .. }
        | TypedExprKind::ThreadScope(items) => {
            for item in items {
                collect_called_functions(item, out);
            }
        }
        TypedExprKind::Let { bindings, body } => {
            for b in bindings {
                collect_called_functions(&b.value, out);
            }
            collect_called_functions(body, out);
        }
        TypedExprKind::Letrec { bindings, body, .. } => {
            for b in bindings {
                collect_called_functions(&b.body, out);
            }
            collect_called_functions(body, out);
        }
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            collect_called_functions(condition, out);
            collect_called_functions(then_branch, out);
            collect_called_functions(else_branch, out);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            collect_called_functions(scrutinee, out);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    collect_called_functions(g, out);
                }
                collect_called_functions(&arm.body, out);
            }
        }
        TypedExprKind::For { iterable, body, .. } => {
            collect_called_functions(iterable, out);
            collect_called_functions(body, out);
        }
        TypedExprKind::While { condition, body }
        | TypedExprKind::Assign {
            target: condition,
            value: body,
        }
        | TypedExprKind::Binary {
            left: condition,
            right: body,
            ..
        }
        | TypedExprKind::Cmp {
            left: condition,
            right: body,
        }
        | TypedExprKind::Index {
            vector: condition,
            index: body,
        }
        | TypedExprKind::Push {
            vector: condition,
            value: body,
        }
        | TypedExprKind::SortBy {
            vector: condition,
            comparator: body,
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
        } => {
            collect_called_functions(condition, out);
            collect_called_functions(body, out);
        }
        TypedExprKind::Make { fields, base, .. } => {
            if let Some(b) = base {
                collect_called_functions(b, out);
            }
            for (_, v) in fields {
                collect_called_functions(v, out);
            }
        }
        TypedExprKind::Closure { body, .. }
        | TypedExprKind::BoxClosure(body)
        | TypedExprKind::Yield(body)
        | TypedExprKind::GenNext(body)
        | TypedExprKind::Await(body)
        | TypedExprKind::BlockOn(body)
        | TypedExprKind::SpawnLocal(body)
        | TypedExprKind::ThreadSpawn(body)
        | TypedExprKind::ThreadJoin(body)
        | TypedExprKind::ThreadFinished(body)
        | TypedExprKind::Assert(body)
        | TypedExprKind::Panic(body)
        | TypedExprKind::UnaryMinus(body)
        | TypedExprKind::Not(body)
        | TypedExprKind::Deref(body)
        | TypedExprKind::Clone(body)
        | TypedExprKind::Len(body)
        | TypedExprKind::Cast { base: body, .. }
        | TypedExprKind::Ref { base: body, .. }
        | TypedExprKind::Print { expr: body, .. }
        | TypedExprKind::Field { base: body, .. }
        | TypedExprKind::TupleGet { tuple: body, .. }
        | TypedExprKind::Pop { vector: body }
        | TypedExprKind::Sort { vector: body }
        | TypedExprKind::RcNew(body)
        | TypedExprKind::RcMutNew(body)
        | TypedExprKind::ArcNew(body)
        | TypedExprKind::ArcMutNew(body)
        | TypedExprKind::StringCoerce { expr: body }
        | TypedExprKind::StrBorrowCoerce { expr: body }
        | TypedExprKind::IndexCoerce { expr: body }
        | TypedExprKind::ToString(body) => collect_called_functions(body, out),
        TypedExprKind::AsyncSelect { first, second } => {
            collect_called_functions(first, out);
            collect_called_functions(second, out);
        }
        TypedExprKind::AsyncTimeout { future, timeout_ms } => {
            collect_called_functions(future, out);
            collect_called_functions(timeout_ms, out);
        }
        TypedExprKind::Return(Some(inner)) => collect_called_functions(inner, out),
        TypedExprKind::Try {
            operand, map_err, ..
        } => {
            collect_called_functions(operand, out);
            if let Some(m) = map_err {
                collect_called_functions(m, out);
            }
        }
        TypedExprKind::ResultCombinator {
            result, operand, ..
        } => {
            collect_called_functions(result, out);
            if let Some(op) = operand {
                collect_called_functions(op, out);
            }
        }
        TypedExprKind::Stream {
            handle, operand, ..
        } => {
            collect_called_functions(handle, out);
            if let Some(op) = operand {
                collect_called_functions(op, out);
            }
        }
        TypedExprKind::Sqrt(body)
        | TypedExprKind::ArrayLen(body)
        | TypedExprKind::ArrayToVec(body)
        | TypedExprKind::ArrayRepeat { value: body, .. }
        | TypedExprKind::ToLeBytes(body) => collect_called_functions(body, out),
        TypedExprKind::IndexRef {
            vector: a,
            index: b,
        }
        | TypedExprKind::IndexMut {
            vector: a,
            index: b,
        }
        | TypedExprKind::ArrayGet { array: a, index: b }
        | TypedExprKind::UnwindProtect {
            body: a,
            cleanup: b,
        }
        | TypedExprKind::Range { lo: a, hi: b }
        | TypedExprKind::MapGet { map: a, key: b, .. }
        | TypedExprKind::MapContains { map: a, key: b }
        | TypedExprKind::MapRemove { map: a, key: b }
        | TypedExprKind::SetInsert { set: a, element: b }
        | TypedExprKind::SetRemove { set: a, element: b }
        | TypedExprKind::OrRecover {
            result: a,
            handler: b,
        }
        | TypedExprKind::CondErr {
            kind: a,
            message: b,
        } => {
            collect_called_functions(a, out);
            collect_called_functions(b, out);
        }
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
        } => {
            collect_called_functions(a, out);
            collect_called_functions(b, out);
            collect_called_functions(c, out);
        }
        TypedExprKind::SExprQuote(tmpl) => collect_sexpr_template_calls(tmpl, out),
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
        | TypedExprKind::SizeOf(_)
        | TypedExprKind::AlignOf(_)
        | TypedExprKind::IncludeBytes { .. }
        | TypedExprKind::IncludeStr(_)
        | TypedExprKind::HashMapNew
        | TypedExprKind::HashSetNew
        | TypedExprKind::Return(None) => {}
    }
}

fn collect_sexpr_template_calls(tmpl: &crate::typed::SExprTemplate, out: &mut HashSet<String>) {
    if let crate::typed::SExprTemplate::List(items) = tmpl {
        for item in items {
            match item {
                crate::typed::SExprTemplateItem::Item(inner) => {
                    collect_sexpr_template_calls(inner, out);
                }
                crate::typed::SExprTemplateItem::Unquote(expr)
                | crate::typed::SExprTemplateItem::Splice(expr) => {
                    collect_called_functions(expr, out);
                }
            }
        }
    }
}

fn sexpr_template_references_var(tmpl: &crate::typed::SExprTemplate, target: &str) -> bool {
    match tmpl {
        crate::typed::SExprTemplate::List(items) => items.iter().any(|item| match item {
            crate::typed::SExprTemplateItem::Item(inner) => {
                sexpr_template_references_var(inner, target)
            }
            crate::typed::SExprTemplateItem::Unquote(expr)
            | crate::typed::SExprTemplateItem::Splice(expr) => expr_references_var(expr, target),
        }),
        _ => false,
    }
}

fn expr_references_var(expr: &TypedExpr, target: &str) -> bool {
    let f = |e: &TypedExpr| expr_references_var(e, target);
    let f_opt = |e: &Option<Box<TypedExpr>>| e.as_deref().is_some_and(f);
    let f_all = |items: &[TypedExpr]| items.iter().any(f);
    match &expr.kind {
        TypedExprKind::Variable(name) => name == target,
        TypedExprKind::Integer(_)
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
        | TypedExprKind::Return(None) => false,
        TypedExprKind::SExprQuote(tmpl) => sexpr_template_references_var(tmpl, target),
        TypedExprKind::Return(Some(inner))
        | TypedExprKind::UnaryMinus(inner)
        | TypedExprKind::Not(inner)
        | TypedExprKind::Sqrt(inner)
        | TypedExprKind::Deref(inner)
        | TypedExprKind::Clone(inner)
        | TypedExprKind::Len(inner)
        | TypedExprKind::Assert(inner)
        | TypedExprKind::Panic(inner)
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
        | TypedExprKind::ThreadSpawn(inner)
        | TypedExprKind::ThreadJoin(inner)
        | TypedExprKind::ThreadFinished(inner)
        | TypedExprKind::BoxClosure(inner)
        | TypedExprKind::Yield(inner)
        | TypedExprKind::GenNext(inner)
        | TypedExprKind::Await(inner)
        | TypedExprKind::SpawnLocal(inner)
        | TypedExprKind::BlockOn(inner) => f(inner),
        TypedExprKind::Closure { params, body, .. } => {
            !params.iter().any(|p| p.name == target) && f(body)
        }
        TypedExprKind::Binary { left, right, .. }
        | TypedExprKind::Cmp { left, right }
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
        | TypedExprKind::UnwindProtect {
            body: left,
            cleanup: right,
        }
        | TypedExprKind::ArrayGet {
            array: left,
            index: right,
        }
        | TypedExprKind::Push {
            vector: left,
            value: right,
        }
        | TypedExprKind::SortBy {
            vector: left,
            comparator: right,
        }
        | TypedExprKind::Range {
            lo: left,
            hi: right,
        }
        | TypedExprKind::Assign {
            target: left,
            value: right,
        }
        | TypedExprKind::While {
            condition: left,
            body: right,
        }
        | TypedExprKind::RcMutSet {
            cell: left,
            value: right,
        }
        | TypedExprKind::ArcMutSet {
            cell: left,
            value: right,
        }
        | TypedExprKind::RcMutWith {
            cell: left,
            callback: right,
            ..
        }
        | TypedExprKind::ArcMutWith {
            cell: left,
            callback: right,
        }
        | TypedExprKind::MapGet {
            map: left,
            key: right,
            ..
        }
        | TypedExprKind::MapContains {
            map: left,
            key: right,
        }
        | TypedExprKind::MapRemove {
            map: left,
            key: right,
        }
        | TypedExprKind::SetInsert {
            set: left,
            element: right,
        }
        | TypedExprKind::SetRemove {
            set: left,
            element: right,
        }
        | TypedExprKind::OrRecover {
            result: left,
            handler: right,
        }
        | TypedExprKind::CondErr {
            kind: left,
            message: right,
        }
        | TypedExprKind::AsyncSelect {
            first: left,
            second: right,
        }
        | TypedExprKind::AsyncTimeout {
            future: left,
            timeout_ms: right,
        } => f(left) || f(right),
        TypedExprKind::Swap {
            vector,
            first,
            second,
        } => f(vector) || f(first) || f(second),
        TypedExprKind::ArraySet {
            array,
            index,
            value,
        } => f(array) || f(index) || f(value),
        TypedExprKind::MapInsert { map, key, value } => f(map) || f(key) || f(value),
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => f(condition) || f(then_branch) || f(else_branch),
        TypedExprKind::DynamicWind {
            before,
            thunk,
            after,
        } => f(before) || f(thunk) || f(after),
        TypedExprKind::WithRestarts {
            max_retries,
            action,
            handler,
        } => f(max_retries) || f(action) || f(handler),
        TypedExprKind::Try {
            operand, map_err, ..
        } => f(operand) || f_opt(map_err),
        TypedExprKind::ResultCombinator {
            result, operand, ..
        } => f(result) || f_opt(operand),
        TypedExprKind::Stream {
            handle, operand, ..
        } => f(handle) || f_opt(operand),
        TypedExprKind::ClosureCall { callee, args } => f(callee) || f_all(args),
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
        | TypedExprKind::ThreadScope(items) => f_all(items),
        TypedExprKind::Make { fields, base, .. } => f_opt(base) || fields.iter().any(|(_, v)| f(v)),
        TypedExprKind::Let { bindings, body } => {
            let mut shadowed = false;
            for b in bindings {
                if !shadowed && f(&b.value) {
                    return true;
                }
                if b.name == target {
                    shadowed = true;
                }
            }
            !shadowed && f(body)
        }
        TypedExprKind::Letrec { bindings, body, .. } => {
            bindings
                .iter()
                .any(|b| !b.params.iter().any(|p| p.name == target) && f(&b.body))
                || f(body)
        }
        TypedExprKind::For {
            binding,
            iterable,
            body,
            ..
        } => f(iterable) || (binding != target && f(body)),
        TypedExprKind::Match { scrutinee, arms } => {
            f(scrutinee)
                || arms
                    .iter()
                    .any(|arm| arm.guard.as_ref().is_some_and(f) || f(&arm.body))
        }
        TypedExprKind::HashMapNew | TypedExprKind::HashSetNew => false,
    }
}

fn collect_unused_lets(expr: &TypedExpr, file: &str, fn_key: &str, hints: &mut Vec<OwnershipHint>) {
    match &expr.kind {
        TypedExprKind::Let { bindings, body } => {
            for (idx, binding) in bindings.iter().enumerate() {
                collect_unused_lets(&binding.value, file, fn_key, hints);
                if binding.name.starts_with('_') || binding.name.starts_with("__lust_") {
                    continue;
                }
                let shadowed_later = bindings[idx + 1..]
                    .iter()
                    .position(|b| b.name == binding.name);
                let limit = shadowed_later
                    .map(|off| idx + 1 + off + 1)
                    .unwrap_or(bindings.len());
                let used_in_later_inits = bindings[idx + 1..limit]
                    .iter()
                    .any(|b| expr_references_var(&b.value, &binding.name));
                let used_in_body =
                    shadowed_later.is_none() && expr_references_var(body, &binding.name);
                if !used_in_later_inits && !used_in_body {
                    hints.push(OwnershipHint {
                        function_id: fn_key.to_owned(),
                        kind: "unused-let",
                        target: binding.name.clone(),
                        message: format!("local binding '{}' is never used", binding.name),
                        suggestion: format!(
                            "prefix with '_{}' or remove the binding",
                            binding.name
                        ),
                        span: binding.name_span,
                        file: file.to_owned(),
                        fix_id: Some(format!("prefix-unused-{}", binding.name)),
                        edits: vec![TextEdit {
                            start: binding.name_span.start,
                            end: binding.name_span.end,
                            replacement: format!("_{}", binding.name),
                        }],
                    });
                }
            }
            collect_unused_lets(body, file, fn_key, hints);
        }
        TypedExprKind::Do(items) => {
            for item in items {
                collect_unused_lets(item, file, fn_key, hints);
            }
        }
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            collect_unused_lets(condition, file, fn_key, hints);
            collect_unused_lets(then_branch, file, fn_key, hints);
            collect_unused_lets(else_branch, file, fn_key, hints);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            collect_unused_lets(scrutinee, file, fn_key, hints);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    collect_unused_lets(g, file, fn_key, hints);
                }
                collect_unused_lets(&arm.body, file, fn_key, hints);
            }
        }
        TypedExprKind::For { iterable, body, .. } => {
            collect_unused_lets(iterable, file, fn_key, hints);
            collect_unused_lets(body, file, fn_key, hints);
        }
        TypedExprKind::While { condition, body } => {
            collect_unused_lets(condition, file, fn_key, hints);
            collect_unused_lets(body, file, fn_key, hints);
        }
        TypedExprKind::Letrec { bindings, body, .. } => {
            for b in bindings {
                collect_unused_lets(&b.body, file, fn_key, hints);
            }
            collect_unused_lets(body, file, fn_key, hints);
        }
        TypedExprKind::Closure { body, .. }
        | TypedExprKind::BoxClosure(body)
        | TypedExprKind::Await(body)
        | TypedExprKind::BlockOn(body)
        | TypedExprKind::SpawnLocal(body)
        | TypedExprKind::ThreadSpawn(body)
        | TypedExprKind::ThreadJoin(body)
        | TypedExprKind::ThreadFinished(body)
        | TypedExprKind::Yield(body)
        | TypedExprKind::GenNext(body)
        | TypedExprKind::Assert(body)
        | TypedExprKind::Panic(body)
        | TypedExprKind::UnaryMinus(body)
        | TypedExprKind::Not(body)
        | TypedExprKind::Sqrt(body)
        | TypedExprKind::Deref(body)
        | TypedExprKind::Clone(body)
        | TypedExprKind::Len(body)
        | TypedExprKind::Cast { base: body, .. }
        | TypedExprKind::Ref { base: body, .. }
        | TypedExprKind::Field { base: body, .. }
        | TypedExprKind::TupleGet { tuple: body, .. }
        | TypedExprKind::Pop { vector: body }
        | TypedExprKind::Sort { vector: body }
        | TypedExprKind::ArrayLen(body)
        | TypedExprKind::ArrayToVec(body)
        | TypedExprKind::ArrayRepeat { value: body, .. }
        | TypedExprKind::ToLeBytes(body)
        | TypedExprKind::ToString(body)
        | TypedExprKind::StringCoerce { expr: body }
        | TypedExprKind::StrBorrowCoerce { expr: body }
        | TypedExprKind::IndexCoerce { expr: body }
        | TypedExprKind::Print { expr: body, .. }
        | TypedExprKind::RcNew(body)
        | TypedExprKind::RcMutNew(body)
        | TypedExprKind::ArcNew(body)
        | TypedExprKind::ArcMutNew(body)
        | TypedExprKind::Return(Some(body)) => collect_unused_lets(body, file, fn_key, hints),
        TypedExprKind::Binary {
            left: a, right: b, ..
        }
        | TypedExprKind::Cmp { left: a, right: b }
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
        | TypedExprKind::ArrayGet { array: a, index: b }
        | TypedExprKind::UnwindProtect {
            body: a,
            cleanup: b,
        }
        | TypedExprKind::Push {
            vector: a,
            value: b,
        }
        | TypedExprKind::SortBy {
            vector: a,
            comparator: b,
        }
        | TypedExprKind::Range { lo: a, hi: b }
        | TypedExprKind::Assign {
            target: a,
            value: b,
        }
        | TypedExprKind::RcMutSet { cell: a, value: b }
        | TypedExprKind::ArcMutSet { cell: a, value: b }
        | TypedExprKind::RcMutWith {
            cell: a,
            callback: b,
            ..
        }
        | TypedExprKind::ArcMutWith {
            cell: a,
            callback: b,
        }
        | TypedExprKind::MapGet { map: a, key: b, .. }
        | TypedExprKind::MapContains { map: a, key: b }
        | TypedExprKind::MapRemove { map: a, key: b }
        | TypedExprKind::SetInsert { set: a, element: b }
        | TypedExprKind::SetRemove { set: a, element: b }
        | TypedExprKind::OrRecover {
            result: a,
            handler: b,
        }
        | TypedExprKind::CondErr {
            kind: a,
            message: b,
        }
        | TypedExprKind::AsyncSelect {
            first: a,
            second: b,
        }
        | TypedExprKind::AsyncTimeout {
            future: a,
            timeout_ms: b,
        } => {
            collect_unused_lets(a, file, fn_key, hints);
            collect_unused_lets(b, file, fn_key, hints);
        }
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
        } => {
            collect_unused_lets(a, file, fn_key, hints);
            collect_unused_lets(b, file, fn_key, hints);
            collect_unused_lets(c, file, fn_key, hints);
        }
        TypedExprKind::Try {
            operand, map_err, ..
        } => {
            collect_unused_lets(operand, file, fn_key, hints);
            if let Some(m) = map_err {
                collect_unused_lets(m, file, fn_key, hints);
            }
        }
        TypedExprKind::ResultCombinator {
            result, operand, ..
        } => {
            collect_unused_lets(result, file, fn_key, hints);
            if let Some(op) = operand {
                collect_unused_lets(op, file, fn_key, hints);
            }
        }
        TypedExprKind::Stream {
            handle, operand, ..
        } => {
            collect_unused_lets(handle, file, fn_key, hints);
            if let Some(op) = operand {
                collect_unused_lets(op, file, fn_key, hints);
            }
        }
        TypedExprKind::ClosureCall { callee, args } => {
            collect_unused_lets(callee, file, fn_key, hints);
            for a in args {
                collect_unused_lets(a, file, fn_key, hints);
            }
        }
        TypedExprKind::TupleLiteral(items)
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
        | TypedExprKind::ThreadScope(items) => {
            for item in items {
                collect_unused_lets(item, file, fn_key, hints);
            }
        }
        TypedExprKind::Make { fields, base, .. } => {
            if let Some(b) = base {
                collect_unused_lets(b, file, fn_key, hints);
            }
            for (_, v) in fields {
                collect_unused_lets(v, file, fn_key, hints);
            }
        }
        TypedExprKind::SExprQuote(tmpl) => collect_sexpr_unused_lets(tmpl, file, fn_key, hints),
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
        | TypedExprKind::Return(None) => {}
    }
}

fn collect_sexpr_unused_lets(
    tmpl: &crate::typed::SExprTemplate,
    file: &str,
    fn_key: &str,
    hints: &mut Vec<OwnershipHint>,
) {
    if let crate::typed::SExprTemplate::List(items) = tmpl {
        for item in items {
            match item {
                crate::typed::SExprTemplateItem::Item(inner) => {
                    collect_sexpr_unused_lets(inner, file, fn_key, hints);
                }
                crate::typed::SExprTemplateItem::Unquote(expr)
                | crate::typed::SExprTemplateItem::Splice(expr) => {
                    collect_unused_lets(expr, file, fn_key, hints);
                }
            }
        }
    }
}

pub fn analyze_ownership(program: &CheckedProgram) -> (Vec<OwnershipHint>, Vec<Diagnostic>) {
    let root = &program.root_module;
    let module_paths: HashMap<&str, &str> = program
        .modules
        .iter()
        .map(|m| (m.name.as_str(), m.path.as_str()))
        .collect();
    let mut called_fns = HashSet::new();
    for func in &program.functions {
        collect_called_functions(&func.body, &mut called_fns);
    }
    for imp in &program.impls {
        for m in &imp.methods {
            collect_called_functions(&m.body, &mut called_fns);
        }
    }
    for tr in &program.traits {
        for m in &tr.methods {
            if let Some(body) = &m.default_body {
                collect_called_functions(body, &mut called_fns);
            }
        }
    }
    let mut hints = Vec::new();
    let mut diagnostics = Vec::new();
    for func in &program.functions {
        if func.extern_spec.is_some()
            || func.export_kind.is_some()
            || func.overload_wrapper
            || func.gen_elem_type.is_some()
            || func.async_fn
        {
            continue;
        }
        let file = module_paths
            .get(func.module.as_str())
            .copied()
            .unwrap_or("");
        let fid = fn_id(root, func);
        collect_redundant_clones(&func.body, file, &fid, &mut hints, &mut diagnostics);
        collect_unused_lets(&func.body, file, &fid, &mut hints);
        let key_name = fid.strip_prefix("function/").unwrap_or(&func.name);
        if !func.public
            && !func.is_test
            && func.overload_group.is_none()
            && func.name != "main"
            && !func.name.starts_with('_')
            && !called_fns.contains(key_name)
            && !called_fns.contains(&func.name)
        {
            hints.push(OwnershipHint {
                function_id: fid.clone(),
                kind: "dead-defn",
                target: func.name.clone(),
                message: format!("private function '{}' is never called", func.name),
                suggestion: "remove unused definition or mark pub if exported".to_owned(),
                span: func.name_span,
                file: file.to_owned(),
                fix_id: Some(format!("remove-dead-{}", func.name)),
                edits: vec![TextEdit {
                    start: func.span.start,
                    end: func.span.end,
                    replacement: String::new(),
                }],
            });
        }
        for lt in &func.lifetimes {
            let count: usize = func
                .params
                .iter()
                .map(|p| count_lifetime_occurrences(&p.ty, lt))
                .sum::<usize>()
                + count_lifetime_occurrences(&func.return_type, lt);
            if count <= 1 {
                hints.push(OwnershipHint {
                    function_id: fid.clone(),
                    kind: "redundant-lifetime",
                    target: lt.clone(),
                    message: format!(
                        "lifetime parameter '{}' appears {} time(s) in '{}' signature",
                        lt, count, func.name
                    ),
                    suggestion: "omit the explicit lifetime parameter when borrows are independent"
                        .to_owned(),
                    span: func.name_span,
                    file: file.to_owned(),
                    fix_id: Some(format!(
                        "remove-redundant-lifetime-{}",
                        lt.trim_start_matches('\'')
                    )),
                    edits: Vec::new(),
                });
            }
        }
        if !func.public {
            for param in &func.params {
                if matches!(param.ty.strip_lifetimes(), Type::Ref { mutable: true, .. }) {
                    let mut mutated = false;
                    let mut read = false;
                    scan_param_uses(&func.body, &param.name, false, &mut mutated, &mut read);
                    if read && !mutated {
                        let inner_ty = match param.ty.strip_lifetimes() {
                            Type::Ref { inner, .. } => inner.to_string(),
                            _ => unreachable!(),
                        };
                        let replacement = format!("({} (ref {}))", param.name, inner_ty);
                        hints.push(OwnershipHint {
                            function_id: fid.clone(),
                            kind: "mutref-param",
                            target: param.name.clone(),
                            message: format!(
                                "mutable reference parameter '{}' is only read",
                                param.name
                            ),
                            suggestion: replacement.clone(),
                            span: param.span,
                            file: file.to_owned(),
                            fix_id: Some(format!("weaken-mutref-{}", param.name)),
                            edits: vec![TextEdit {
                                start: param.span.start,
                                end: param.span.end,
                                replacement,
                            }],
                        });
                    }
                    continue;
                }
                if !is_owned_non_copy_hint_candidate(&param.ty) {
                    continue;
                }
                let mut moved_or_mutated = false;
                let mut borrowed_or_read = false;
                scan_param_uses(
                    &func.body,
                    &param.name,
                    false,
                    &mut moved_or_mutated,
                    &mut borrowed_or_read,
                );
                if borrowed_or_read && !moved_or_mutated {
                    let replacement = format!("({} (ref {}))", param.name, param.ty);
                    hints.push(OwnershipHint {
                        function_id: fid.clone(),
                        kind: "borrow-param",
                        target: param.name.clone(),
                        message: format!(
                            "parameter '{}' of type {} is only borrowed or inspected",
                            param.name, param.ty
                        ),
                        suggestion: replacement.clone(),
                        span: param.span,
                        file: file.to_owned(),
                        fix_id: Some(format!("borrow-param-{}", param.name)),
                        edits: vec![TextEdit {
                            start: param.span.start,
                            end: param.span.end,
                            replacement,
                        }],
                    });
                }
            }
        }
    }
    (hints, diagnostics)
}

/// Compute exact non-overlapping `TextEdit`s removing a single redundant
/// lifetime parameter `lt` from a `defn` header and simplifying `(str 'a)` ->
/// `str`, `(ref 'a T)` -> `(ref T)`, and `(mutref 'a T)` -> `(mutref T)`.
/// Returns an empty vector for complex forms (such as `(View 'a)`) so callers
/// keep those hints safely advisory.
pub fn redundant_lifetime_edits(src: &str, func_span: Span, lt: &str) -> Vec<TextEdit> {
    use crate::ast::{Expr, ExprKind};
    let Some(func_slice) = src.get(func_span.start..func_span.end) else {
        return Vec::new();
    };
    let sf = crate::source::SourceFile::new("<lt>", func_slice.to_owned());
    let parsed = crate::parser::parse_source(&sf);
    if !parsed.diagnostics.is_empty() || parsed.expressions.len() != 1 {
        return Vec::new();
    }
    let Some(items) = parsed.expressions[0].as_list() else {
        return Vec::new();
    };
    if items.first().and_then(Expr::as_symbol) != Some("defn") {
        return Vec::new();
    }
    let pub_off = usize::from(items.get(1).is_some_and(|e| e.is_symbol("pub")));
    let header_idx = 2 + pub_off;
    let (Some(header), Some(params), Some(ret_ty)) = (
        items.get(header_idx),
        items.get(header_idx + 1),
        items.get(header_idx + 2),
    ) else {
        return Vec::new();
    };
    let Some(header_items) = header.as_list() else {
        return Vec::new();
    };
    let Some(pos) = header_items.iter().position(|e| e.is_symbol(lt)) else {
        return Vec::new();
    };
    let mut edits = Vec::new();
    let bytes = func_slice.as_bytes();
    if header_items.len() == 1 {
        let mut end = header.span.end;
        while end < bytes.len() && bytes[end] == b' ' {
            end += 1;
        }
        edits.push(TextEdit {
            start: func_span.start + header.span.start,
            end: func_span.start + end,
            replacement: String::new(),
        });
    } else {
        let item_span = header_items[pos].span;
        let mut start = item_span.start;
        let mut end = item_span.end;
        if pos + 1 < header_items.len() {
            while end < bytes.len() && bytes[end] == b' ' {
                end += 1;
            }
        } else {
            while start > 0 && bytes[start - 1] == b' ' {
                start -= 1;
            }
        }
        edits.push(TextEdit {
            start: func_span.start + start,
            end: func_span.start + end,
            replacement: String::new(),
        });
    }

    fn collect_type_lt_edits(
        expr: &Expr,
        lt: &str,
        base_offset: usize,
        func_slice: &str,
        out: &mut Vec<TextEdit>,
    ) -> bool {
        let ExprKind::List(items) = &expr.kind else {
            return !expr.is_symbol(lt);
        };
        if let Some(head) = items.first().and_then(Expr::as_symbol) {
            if head == "str" && items.len() == 2 && items[1].is_symbol(lt) {
                out.push(TextEdit {
                    start: base_offset + expr.span.start,
                    end: base_offset + expr.span.end,
                    replacement: "str".to_owned(),
                });
                return true;
            }
            if matches!(head, "ref" | "mutref") && items.len() == 3 && items[1].is_symbol(lt) {
                let bytes = func_slice.as_bytes();
                let mut end = items[1].span.end;
                while end < bytes.len() && bytes[end] == b' ' {
                    end += 1;
                }
                out.push(TextEdit {
                    start: base_offset + items[1].span.start,
                    end: base_offset + end,
                    replacement: String::new(),
                });
                return collect_type_lt_edits(&items[2], lt, base_offset, func_slice, out);
            }
            if items.iter().skip(1).any(|item| item.is_symbol(lt)) {
                return false;
            }
        }
        for item in items {
            if !collect_type_lt_edits(item, lt, base_offset, func_slice, out) {
                return false;
            }
        }
        true
    }

    if let Some(param_list) = params.as_list() {
        for p in param_list {
            if let Some(pair) = p.as_list()
                && let Some(pty) = pair.get(1)
                && !collect_type_lt_edits(pty, lt, func_span.start, func_slice, &mut edits)
            {
                return Vec::new();
            }
        }
    }
    if !collect_type_lt_edits(ret_ty, lt, func_span.start, func_slice, &mut edits) {
        return Vec::new();
    }
    fn expr_mentions_symbol(expr: &Expr, sym: &str) -> bool {
        match &expr.kind {
            ExprKind::List(items) => items.iter().any(|i| expr_mentions_symbol(i, sym)),
            _ => expr.is_symbol(sym),
        }
    }
    if items
        .iter()
        .skip(header_idx + 3)
        .any(|e| expr_mentions_symbol(e, lt))
    {
        return Vec::new();
    }
    edits.sort_by_key(|e| (e.start, e.end));
    for pair in edits.windows(2) {
        if pair[0].end > pair[1].start {
            return Vec::new();
        }
    }
    edits
}

/// Return whether an ownership-hint kind carries safe, behavior-preserving
/// mechanical edits suitable for batch application (`--all-hints`).
pub fn is_safe_auto_hint_kind(kind: &str) -> bool {
    matches!(
        kind,
        "unused-let" | "redundant-clone" | "redundant-lifetime" | "dead-defn"
    )
}

pub fn hints_json(hints: &[OwnershipHint]) -> Value {
    json!(
        hints
            .iter()
            .map(|h| {
                let mut obj = json!({
                    "function": h.function_id,
                    "kind": h.kind,
                    "target": h.target,
                    "message": h.message,
                    "suggestion": h.suggestion,
                });
                if let Some(id) = &h.fix_id {
                    obj["fixId"] = json!(id);
                }
                if !h.edits.is_empty() {
                    obj["edits"] = json!(
                        h.edits
                            .iter()
                            .map(|e| json!({
                                "startByte": e.start,
                                "endByte": e.end,
                                "replacement": e.replacement,
                            }))
                            .collect::<Vec<_>>()
                    );
                }
                obj
            })
            .collect::<Vec<_>>()
    )
}
