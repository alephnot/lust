use crate::diagnostic::Diagnostic;
use crate::typed::{
    BuiltinOp, CheckedFunction, CheckedProgram, ExternKind, TypedExpr, TypedExprKind,
};
use std::collections::{HashMap, HashSet};

pub const EFFECT_PURE: u8 = 0;
pub const EFFECT_IO: u8 = 1 << 0;
pub const EFFECT_FS: u8 = 1 << 1;
pub const EFFECT_NET: u8 = 1 << 2;
pub const EFFECT_THREAD: u8 = 1 << 3;
pub const EFFECT_GPU: u8 = 1 << 4;

pub fn parse_effect_name(name: &str) -> Option<u8> {
    match name {
        "pure" => Some(EFFECT_PURE),
        "io" => Some(EFFECT_IO),
        "fs" => Some(EFFECT_FS),
        "net" => Some(EFFECT_NET),
        "thread" => Some(EFFECT_THREAD),
        "gpu" => Some(EFFECT_GPU),
        _ => None,
    }
}

pub fn effect_labels(bits: u8) -> Vec<&'static str> {
    if bits == EFFECT_PURE {
        return vec!["pure"];
    }
    let mut out = Vec::new();
    for (flag, name) in [
        (EFFECT_FS, "fs"),
        (EFFECT_GPU, "gpu"),
        (EFFECT_IO, "io"),
        (EFFECT_NET, "net"),
        (EFFECT_THREAD, "thread"),
    ] {
        if bits & flag != 0 {
            out.push(name);
        }
    }
    out
}

fn fn_key(root: &str, func: &CheckedFunction) -> String {
    if func.is_test {
        let base = if func.module == root {
            func.name.clone()
        } else {
            format!("{}/{}", func.module, func.name)
        };
        format!("test/{}", base)
    } else if func.module == root {
        func.name.clone()
    } else {
        format!("{}/{}", func.module, func.name)
    }
}

fn classify_extern_effects(func: &CheckedFunction) -> u8 {
    let Some(spec) = &func.extern_spec else {
        return EFFECT_PURE;
    };
    if let Some(declared) = func.declared_effects {
        return declared;
    }
    let lower = spec.target.to_ascii_lowercase();
    if lower.contains("wgpu") || lower.contains("gpu") {
        EFFECT_GPU
    } else if (matches!(spec.kind, ExternKind::Js | ExternKind::Async)
        && (lower.contains("fetch") || lower.contains("ws")))
        || lower.contains("net::")
        || lower.contains("tcp")
        || lower.contains("http")
    {
        EFFECT_NET
    } else if lower.contains("::fs") || lower.contains("read_file") || lower.contains("write_file")
    {
        EFFECT_FS
    } else {
        EFFECT_IO
    }
}

fn collect_direct_effects(expr: &TypedExpr, effects: &mut u8, callees: &mut HashSet<String>) {
    match &expr.kind {
        TypedExprKind::Print { expr: inner, .. } => {
            *effects |= EFFECT_IO;
            collect_direct_effects(inner, effects, callees);
        }
        TypedExprKind::Stream {
            handle, operand, ..
        } => {
            *effects |= EFFECT_IO | EFFECT_FS;
            collect_direct_effects(handle, effects, callees);
            if let Some(op) = operand {
                collect_direct_effects(op, effects, callees);
            }
        }
        TypedExprKind::ThreadSpawn(inner) => {
            *effects |= EFFECT_THREAD;
            collect_direct_effects(inner, effects, callees);
        }
        TypedExprKind::ThreadScope(thunks) => {
            *effects |= EFFECT_THREAD;
            for thunk in thunks {
                collect_direct_effects(thunk, effects, callees);
            }
        }
        TypedExprKind::AsyncSelect { first, second } => {
            collect_direct_effects(first, effects, callees);
            collect_direct_effects(second, effects, callees);
        }
        TypedExprKind::AsyncTimeout { future, timeout_ms } => {
            collect_direct_effects(future, effects, callees);
            collect_direct_effects(timeout_ms, effects, callees);
        }
        TypedExprKind::ThreadJoin(inner)
        | TypedExprKind::ThreadFinished(inner)
        | TypedExprKind::ArcNew(inner)
        | TypedExprKind::ArcMutNew(inner)
        | TypedExprKind::SpawnLocal(inner)
        | TypedExprKind::BlockOn(inner) => {
            *effects |= EFFECT_THREAD;
            collect_direct_effects(inner, effects, callees);
        }
        TypedExprKind::ArcMutSet { cell, value } => {
            *effects |= EFFECT_THREAD;
            collect_direct_effects(cell, effects, callees);
            collect_direct_effects(value, effects, callees);
        }
        TypedExprKind::ArcMutWith { cell, callback } => {
            *effects |= EFFECT_THREAD;
            collect_direct_effects(cell, effects, callees);
            collect_direct_effects(callback, effects, callees);
        }
        TypedExprKind::Await(inner) => collect_direct_effects(inner, effects, callees),
        TypedExprKind::Builtin { op, args } => {
            match op {
                BuiltinOp::ReadFile
                | BuiltinOp::ReadBytes
                | BuiltinOp::ReadDir
                | BuiltinOp::WriteFile
                | BuiltinOp::FileExists
                | BuiltinOp::IsDir
                | BuiltinOp::IsFile
                | BuiltinOp::CreateDirAll
                | BuiltinOp::RemoveFile
                | BuiltinOp::OpenReader
                | BuiltinOp::OpenWriter
                | BuiltinOp::OpenAppender => *effects |= EFFECT_FS,
                BuiltinOp::RunProgram | BuiltinOp::RunProgramInherit => {
                    *effects |= EFFECT_IO | EFFECT_FS
                }
                BuiltinOp::Args | BuiltinOp::Exit | BuiltinOp::EnvVar | BuiltinOp::StdinReader => {
                    *effects |= EFFECT_IO
                }
                BuiltinOp::SleepMs => *effects |= EFFECT_THREAD,
                BuiltinOp::UnixTimeMs | BuiltinOp::MonoTimeMs | BuiltinOp::MonoTimeNs => {
                    *effects |= EFFECT_IO
                }
                BuiltinOp::Lines
                | BuiltinOp::Split
                | BuiltinOp::SplitWhitespace
                | BuiltinOp::Join
                | BuiltinOp::Trim
                | BuiltinOp::Replace
                | BuiltinOp::Contains
                | BuiltinOp::StartsWith
                | BuiltinOp::EndsWith
                | BuiltinOp::Slice
                | BuiltinOp::CharLen
                | BuiltinOp::IndexOf
                | BuiltinOp::Uppercase
                | BuiltinOp::Lowercase
                | BuiltinOp::Zip
                | BuiltinOp::Enumerate
                | BuiltinOp::Chars
                | BuiltinOp::Digit
                | BuiltinOp::Alphabetic
                | BuiltinOp::Whitespace
                | BuiltinOp::ParseInt
                | BuiltinOp::IntParses
                | BuiltinOp::PathJoin
                | BuiltinOp::PathParent
                | BuiltinOp::PathFileName
                | BuiltinOp::PathStem
                | BuiltinOp::PathExtension => {}
            }
            for arg in args {
                collect_direct_effects(arg, effects, callees);
            }
        }
        TypedExprKind::Call {
            function,
            args,
            through_trait,
            ..
        } => {
            if let Some(trait_name) = through_trait {
                callees.insert(format!("trait:{}:{}", trait_name, function));
            } else {
                callees.insert(function.clone());
            }
            for arg in args {
                collect_direct_effects(arg, effects, callees);
            }
        }
        TypedExprKind::FnValue { function, .. } => {
            callees.insert(function.clone());
        }
        TypedExprKind::ClosureCall { callee, args } => {
            collect_direct_effects(callee, effects, callees);
            for arg in args {
                collect_direct_effects(arg, effects, callees);
            }
        }
        TypedExprKind::Closure { body, .. }
        | TypedExprKind::BoxClosure(body)
        | TypedExprKind::Yield(body)
        | TypedExprKind::GenNext(body)
        | TypedExprKind::Assert(body)
        | TypedExprKind::Panic(body)
        | TypedExprKind::UnaryMinus(body)
        | TypedExprKind::Not(body)
        | TypedExprKind::Deref(body)
        | TypedExprKind::Clone(body)
        | TypedExprKind::Len(body)
        | TypedExprKind::Cast { base: body, .. }
        | TypedExprKind::Ref { base: body, .. }
        | TypedExprKind::IndexCoerce { expr: body }
        | TypedExprKind::StringCoerce { expr: body }
        | TypedExprKind::StrBorrowCoerce { expr: body }
        | TypedExprKind::ToString(body)
        | TypedExprKind::Field { base: body, .. }
        | TypedExprKind::TupleGet { tuple: body, .. }
        | TypedExprKind::Pop { vector: body }
        | TypedExprKind::Sort { vector: body }
        | TypedExprKind::RcNew(body)
        | TypedExprKind::RcMutNew(body) => collect_direct_effects(body, effects, callees),
        TypedExprKind::Return(Some(inner)) => collect_direct_effects(inner, effects, callees),
        TypedExprKind::Try {
            operand, map_err, ..
        } => {
            collect_direct_effects(operand, effects, callees);
            if let Some(m) = map_err {
                collect_direct_effects(m, effects, callees);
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
        } => {
            collect_direct_effects(left, effects, callees);
            collect_direct_effects(right, effects, callees);
        }
        TypedExprKind::ResultCombinator {
            result, operand, ..
        } => {
            collect_direct_effects(result, effects, callees);
            if let Some(op) = operand {
                collect_direct_effects(op, effects, callees);
            }
        }
        TypedExprKind::MapInsert { map, key, value } => {
            collect_direct_effects(map, effects, callees);
            collect_direct_effects(key, effects, callees);
            collect_direct_effects(value, effects, callees);
        }
        TypedExprKind::Swap {
            vector,
            first,
            second,
        } => {
            collect_direct_effects(vector, effects, callees);
            collect_direct_effects(first, effects, callees);
            collect_direct_effects(second, effects, callees);
        }
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            collect_direct_effects(condition, effects, callees);
            collect_direct_effects(then_branch, effects, callees);
            collect_direct_effects(else_branch, effects, callees);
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
        | TypedExprKind::MakeEnum { args: items, .. }
        | TypedExprKind::LetrecCall { args: items, .. }
        | TypedExprKind::NumericTower { args: items, .. }
        | TypedExprKind::SExprOp { args: items, .. }
        | TypedExprKind::Persistent { args: items, .. } => {
            for item in items {
                collect_direct_effects(item, effects, callees);
            }
        }
        TypedExprKind::Let { bindings, body } => {
            for binding in bindings {
                collect_direct_effects(&binding.value, effects, callees);
            }
            collect_direct_effects(body, effects, callees);
        }
        TypedExprKind::Letrec { bindings, body, .. } => {
            for binding in bindings {
                collect_direct_effects(&binding.body, effects, callees);
            }
            collect_direct_effects(body, effects, callees);
        }
        TypedExprKind::For { iterable, body, .. } => {
            collect_direct_effects(iterable, effects, callees);
            collect_direct_effects(body, effects, callees);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            collect_direct_effects(scrutinee, effects, callees);
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    collect_direct_effects(guard, effects, callees);
                }
                collect_direct_effects(&arm.body, effects, callees);
            }
        }
        TypedExprKind::Make { fields, base, .. } => {
            if let Some(b) = base {
                collect_direct_effects(b, effects, callees);
            }
            for (_, val) in fields {
                collect_direct_effects(val, effects, callees);
            }
        }
        TypedExprKind::ArrayRepeat { value, .. } => {
            collect_direct_effects(value, effects, callees);
        }
        TypedExprKind::RcMutWith { cell, callback, .. } => {
            collect_direct_effects(cell, effects, callees);
            collect_direct_effects(callback, effects, callees);
        }
        TypedExprKind::DynamicWind {
            before,
            thunk,
            after,
        } => {
            collect_direct_effects(before, effects, callees);
            collect_direct_effects(thunk, effects, callees);
            collect_direct_effects(after, effects, callees);
        }
        TypedExprKind::WithRestarts {
            max_retries,
            action,
            handler,
        } => {
            collect_direct_effects(max_retries, effects, callees);
            collect_direct_effects(action, effects, callees);
            collect_direct_effects(handler, effects, callees);
        }
        TypedExprKind::ArraySet {
            array,
            index,
            value,
        } => {
            collect_direct_effects(array, effects, callees);
            collect_direct_effects(index, effects, callees);
            collect_direct_effects(value, effects, callees);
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
        | TypedExprKind::OrRecover {
            result: a,
            handler: b,
        }
        | TypedExprKind::CondErr {
            kind: a,
            message: b,
        } => {
            collect_direct_effects(a, effects, callees);
            collect_direct_effects(b, effects, callees);
        }
        TypedExprKind::ArrayLen(inner)
        | TypedExprKind::ArrayToVec(inner)
        | TypedExprKind::ToLeBytes(inner)
        | TypedExprKind::Sqrt(inner) => collect_direct_effects(inner, effects, callees),
        TypedExprKind::Prop { args, .. } => {
            for arg in args {
                collect_direct_effects(arg, effects, callees);
            }
        }
        TypedExprKind::SExprQuote(tmpl) => collect_sexpr_effects(tmpl, effects, callees),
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

fn collect_sexpr_effects(
    tmpl: &crate::typed::SExprTemplate,
    effects: &mut u8,
    callees: &mut HashSet<String>,
) {
    if let crate::typed::SExprTemplate::List(items) = tmpl {
        for item in items {
            match item {
                crate::typed::SExprTemplateItem::Item(inner) => {
                    collect_sexpr_effects(inner, effects, callees);
                }
                crate::typed::SExprTemplateItem::Unquote(expr)
                | crate::typed::SExprTemplateItem::Splice(expr) => {
                    collect_direct_effects(expr, effects, callees);
                }
            }
        }
    }
}

/// Infer transitive effect bitsets for every function in `program`,
/// including higher-order `FnValue` propagation and trait/`dyn Trait` dispatch.
pub fn infer_program_effects(program: &CheckedProgram) -> HashMap<String, u8> {
    let root = &program.root_module;
    let mut effects: HashMap<String, u8> = HashMap::new();
    let mut edges: HashMap<String, HashSet<String>> = HashMap::new();
    for func in &program.functions {
        let key = fn_key(root, func);
        if func.extern_spec.is_some() {
            effects.insert(key, classify_extern_effects(func));
        } else {
            let mut direct = EFFECT_PURE;
            let mut callees = HashSet::new();
            collect_direct_effects(&func.body, &mut direct, &mut callees);
            effects.insert(key.clone(), direct);
            edges.insert(key, callees);
        }
    }
    for tr in &program.traits {
        let trait_key = if tr.module == *root {
            tr.name.clone()
        } else {
            format!("{}/{}", tr.module, tr.name)
        };
        for method in &tr.methods {
            if let Some(default_body) = &method.default_body {
                let mut direct = EFFECT_PURE;
                let mut callees = HashSet::new();
                collect_direct_effects(default_body, &mut direct, &mut callees);
                let agg_key = format!("trait:{}:{}", trait_key, method.name);
                *effects.entry(agg_key.clone()).or_insert(EFFECT_PURE) |= direct;
                edges.entry(agg_key).or_default().extend(callees);
            }
        }
    }
    for imp in &program.impls {
        if imp.trait_name.is_empty() {
            continue;
        }
        let mut trait_keys = vec![imp.trait_name.clone()];
        if let Some((_, simple)) = imp.trait_name.rsplit_once('/') {
            trait_keys.push(simple.to_owned());
        }
        for method in &imp.methods {
            let mut direct = EFFECT_PURE;
            let mut callees = HashSet::new();
            collect_direct_effects(&method.body, &mut direct, &mut callees);
            for tkey in &trait_keys {
                let agg_key = format!("trait:{}:{}", tkey, method.name);
                *effects.entry(agg_key.clone()).or_insert(EFFECT_PURE) |= direct;
                edges
                    .entry(agg_key)
                    .or_default()
                    .extend(callees.iter().cloned());
            }
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for (caller, callees) in &edges {
            let mut next = effects.get(caller).copied().unwrap_or(EFFECT_PURE);
            for callee in callees {
                if let Some(&ce) = effects.get(callee) {
                    next |= ce;
                }
            }
            let cur = effects.get(caller).copied().unwrap_or(EFFECT_PURE);
            if next != cur {
                effects.insert(caller.clone(), next);
                changed = true;
            }
        }
    }
    effects
}

/// Verify that every function with an explicit `(effects ...)` annotation stays
/// within its declared effect boundary.
pub fn check_declared_effects(program: &CheckedProgram) -> Vec<Diagnostic> {
    let inferred = infer_program_effects(program);
    let root = &program.root_module;
    let mut diagnostics = Vec::new();
    for func in &program.functions {
        let Some(declared) = func.declared_effects else {
            continue;
        };
        if func.extern_spec.is_some() {
            continue;
        }
        let key = fn_key(root, func);
        let actual = inferred.get(&key).copied().unwrap_or(EFFECT_PURE);
        let forbidden = actual & !declared;
        if forbidden != 0 {
            diagnostics.push(
                Diagnostic::error(
                    "LST3044",
                    format!(
                        "function '{}' exceeds declared effects: unexpected [{}]",
                        func.name,
                        effect_labels(forbidden).join(", ")
                    ),
                    Some(func.name_span),
                )
                .expected(effect_labels(declared).join(" "))
                .actual(effect_labels(actual).join(" "))
                .help("remove the disallowed effectful calls or widen the (effects ...) clause"),
            );
        }
    }
    diagnostics
}
