use super::*;

const MAX_PROC_CALL_DEPTH: usize = 128;

thread_local! {
    static PROC_CALL_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct ProcDepthGuard;

impl ProcDepthGuard {
    fn enter() -> Option<Self> {
        PROC_CALL_DEPTH.with(|cell| {
            let depth = cell.get();
            if depth >= MAX_PROC_CALL_DEPTH {
                return None;
            }
            cell.set(depth + 1);
            Some(Self)
        })
    }
}

impl Drop for ProcDepthGuard {
    fn drop(&mut self) {
        PROC_CALL_DEPTH.with(|cell| cell.set(cell.get().saturating_sub(1)));
    }
}

pub(super) fn eval_proc_expr(
    expr: &Expr,
    env: &HashMap<String, Expr>,
    macros: &HashMap<String, MacroDef>,
    invoke_span: Span,
    hygiene_counter: &mut usize,
    steps: &mut usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Expr> {
    *steps += 1;
    if *steps > 10_000 {
        diagnostics.push(Diagnostic::error(
            "LST4004",
            "defproc evaluation exceeded 10000 steps",
            Some(invoke_span),
        ));
        return None;
    }
    match &expr.kind {
        ExprKind::Symbol(s) => env.get(s).cloned().or_else(|| {
            diagnostics.push(Diagnostic::error(
                "LST4001",
                format!("unknown variable '{}' in defproc", s),
                Some(expr.span),
            ));
            None
        }),
        ExprKind::Integer(_)
        | ExprKind::Float(_)
        | ExprKind::String(_)
        | ExprKind::Bool(_)
        | ExprKind::Char(_) => Some(expr.clone()),
        ExprKind::List(items) => {
            if items.is_empty() {
                return Some(expr.clone());
            }
            let Some(head) = items[0].as_symbol() else {
                diagnostics.push(Diagnostic::error(
                    "LST4001",
                    "defproc call head must be a symbol",
                    Some(items[0].span),
                ));
                return None;
            };
            let args = &items[1..];
            match head {
                "quote" => {
                    if args.len() != 1 {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "defproc quote expects 1 argument",
                            Some(expr.span),
                        ));
                        return None;
                    }
                    Some(args[0].clone())
                }
                "quasiquote" => {
                    if args.len() != 1 {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "defproc quasiquote expects 1 argument",
                            Some(expr.span),
                        ));
                        return None;
                    }
                    eval_proc_quasi(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )
                }
                "if" => {
                    if args.len() != 3 {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "defproc if expects 3 arguments",
                            Some(expr.span),
                        ));
                        return None;
                    }
                    let cond = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let truthy = !matches!(cond.kind, ExprKind::Bool(false));
                    eval_proc_expr(
                        if truthy { &args[1] } else { &args[2] },
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )
                }
                "let" => {
                    if args.len() < 2 {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "defproc let expects bindings and body",
                            Some(expr.span),
                        ));
                        return None;
                    }
                    let Some(binds) = args[0].as_list() else {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "defproc let bindings must be a list",
                            Some(args[0].span),
                        ));
                        return None;
                    };
                    let mut next_env = env.clone();
                    for b in binds {
                        let Some(pair) = b.as_list() else {
                            diagnostics.push(Diagnostic::error(
                                "LST4001",
                                "defproc let binding must be a (name value) pair",
                                Some(b.span),
                            ));
                            return None;
                        };
                        if pair.len() != 2 {
                            diagnostics.push(Diagnostic::error(
                                "LST4001",
                                "defproc let binding must be a (name value) pair",
                                Some(b.span),
                            ));
                            return None;
                        }
                        let Some(k) = pair[0].as_symbol() else {
                            diagnostics.push(Diagnostic::error(
                                "LST4001",
                                "defproc let binding name must be a symbol",
                                Some(pair[0].span),
                            ));
                            return None;
                        };
                        let v = eval_proc_expr(
                            &pair[1],
                            &next_env,
                            macros,
                            invoke_span,
                            hygiene_counter,
                            steps,
                            diagnostics,
                        )?;
                        next_env.insert(k.to_owned(), v);
                    }
                    let mut last = Expr::new(ExprKind::List(Vec::new()), expr.span);
                    for item in &args[1..] {
                        last = eval_proc_expr(
                            item,
                            &next_env,
                            macros,
                            invoke_span,
                            hygiene_counter,
                            steps,
                            diagnostics,
                        )?;
                    }
                    Some(last)
                }
                "do" => {
                    let mut last = Expr::new(ExprKind::List(Vec::new()), expr.span);
                    for item in args {
                        last = eval_proc_expr(
                            item,
                            env,
                            macros,
                            invoke_span,
                            hygiene_counter,
                            steps,
                            diagnostics,
                        )?;
                    }
                    Some(last)
                }
                "list" => {
                    let mut out = Vec::with_capacity(args.len());
                    for a in args {
                        out.push(eval_proc_expr(
                            a,
                            env,
                            macros,
                            invoke_span,
                            hygiene_counter,
                            steps,
                            diagnostics,
                        )?);
                    }
                    Some(Expr::new(ExprKind::List(out), invoke_span))
                }
                "cons" => {
                    if !proc_expect_arity(head, args, 2, expr.span, diagnostics) {
                        return None;
                    }
                    let h = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let t = eval_proc_expr(
                        &args[1],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let mut out = vec![h];
                    if let ExprKind::List(rest) = t.kind {
                        out.extend(rest);
                    } else {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "defproc cons tail must be a list",
                            Some(args[1].span),
                        ));
                        return None;
                    }
                    Some(Expr::new(ExprKind::List(out), invoke_span))
                }
                "append" => {
                    let mut out = Vec::new();
                    for a in args {
                        let v = eval_proc_expr(
                            a,
                            env,
                            macros,
                            invoke_span,
                            hygiene_counter,
                            steps,
                            diagnostics,
                        )?;
                        if let ExprKind::List(xs) = v.kind {
                            out.extend(xs);
                        } else {
                            diagnostics.push(Diagnostic::error(
                                "LST4001",
                                "defproc append expects lists",
                                Some(a.span),
                            ));
                            return None;
                        }
                    }
                    Some(Expr::new(ExprKind::List(out), invoke_span))
                }
                "reverse" => {
                    if !proc_expect_arity(head, args, 1, expr.span, diagnostics) {
                        return None;
                    }
                    let v = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let ExprKind::List(mut xs) = v.kind else {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "defproc reverse expects a list",
                            Some(expr.span),
                        ));
                        return None;
                    };
                    xs.reverse();
                    Some(Expr::new(ExprKind::List(xs), invoke_span))
                }
                "car" => {
                    if !proc_expect_arity(head, args, 1, expr.span, diagnostics) {
                        return None;
                    }
                    let v = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let ExprKind::List(xs) = v.kind else {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "defproc car expects a list",
                            Some(expr.span),
                        ));
                        return None;
                    };
                    xs.into_iter().next().or_else(|| {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "defproc car on empty list",
                            Some(expr.span),
                        ));
                        None
                    })
                }
                "cdr" => {
                    if !proc_expect_arity(head, args, 1, expr.span, diagnostics) {
                        return None;
                    }
                    let v = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let ExprKind::List(xs) = v.kind else {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "defproc cdr expects a list",
                            Some(expr.span),
                        ));
                        return None;
                    };
                    if xs.is_empty() {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "defproc cdr on empty list",
                            Some(expr.span),
                        ));
                        return None;
                    }
                    Some(Expr::new(ExprKind::List(xs[1..].to_vec()), invoke_span))
                }
                "len" => {
                    if !proc_expect_arity(head, args, 1, expr.span, diagnostics) {
                        return None;
                    }
                    let v = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let ExprKind::List(xs) = v.kind else {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "defproc len expects a list",
                            Some(expr.span),
                        ));
                        return None;
                    };
                    Some(Expr::new(
                        ExprKind::Integer(xs.len().to_string()),
                        invoke_span,
                    ))
                }
                "null?" => {
                    if !proc_expect_arity(head, args, 1, expr.span, diagnostics) {
                        return None;
                    }
                    let v = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let empty = matches!(&v.kind, ExprKind::List(xs) if xs.is_empty());
                    Some(Expr::new(ExprKind::Bool(empty), invoke_span))
                }
                "sym?" | "list?" | "int?" | "str?" => {
                    if !proc_expect_arity(head, args, 1, expr.span, diagnostics) {
                        return None;
                    }
                    let v = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let ok = match head {
                        "sym?" => matches!(v.kind, ExprKind::Symbol(_)),
                        "list?" => matches!(v.kind, ExprKind::List(_)),
                        "int?" => matches!(v.kind, ExprKind::Integer(_)),
                        _ => matches!(v.kind, ExprKind::String(_)),
                    };
                    Some(Expr::new(ExprKind::Bool(ok), invoke_span))
                }
                "sym" => {
                    if !proc_expect_arity(head, args, 1, expr.span, diagnostics) {
                        return None;
                    }
                    let v = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let text = match v.kind {
                        ExprKind::String(s) | ExprKind::Symbol(s) => s,
                        _ => {
                            diagnostics.push(Diagnostic::error(
                                "LST4001",
                                "defproc sym expects a string or symbol",
                                Some(expr.span),
                            ));
                            return None;
                        }
                    };
                    Some(Expr::new(ExprKind::Symbol(text), invoke_span))
                }
                "str-of" => {
                    if !proc_expect_arity(head, args, 1, expr.span, diagnostics) {
                        return None;
                    }
                    let v = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let text = match v.kind {
                        ExprKind::String(s)
                        | ExprKind::Symbol(s)
                        | ExprKind::Integer(s)
                        | ExprKind::Float(s) => s,
                        ExprKind::Bool(b) => b.to_string(),
                        ExprKind::Char(c) => c.to_string(),
                        ExprKind::List(_) => {
                            diagnostics.push(Diagnostic::error(
                                "LST4001",
                                "defproc str-of expects an atom",
                                Some(expr.span),
                            ));
                            return None;
                        }
                    };
                    Some(Expr::new(ExprKind::String(text), invoke_span))
                }
                "concat" => {
                    let mut buf = String::new();
                    for a in args {
                        let v = eval_proc_expr(
                            a,
                            env,
                            macros,
                            invoke_span,
                            hygiene_counter,
                            steps,
                            diagnostics,
                        )?;
                        match v.kind {
                            ExprKind::String(s) | ExprKind::Symbol(s) | ExprKind::Integer(s) => {
                                buf.push_str(&s)
                            }
                            ExprKind::Bool(b) => buf.push_str(&b.to_string()),
                            ExprKind::Char(c) => buf.push(c),
                            _ => {
                                diagnostics.push(Diagnostic::error(
                                    "LST4001",
                                    "defproc concat expects strings, symbols, or integers",
                                    Some(a.span),
                                ));
                                return None;
                            }
                        }
                    }
                    Some(Expr::new(ExprKind::String(buf), invoke_span))
                }
                "gensym" => {
                    *hygiene_counter += 1;
                    let prefix = if let Some(a) = args.first() {
                        let v = eval_proc_expr(
                            a,
                            env,
                            macros,
                            invoke_span,
                            hygiene_counter,
                            steps,
                            diagnostics,
                        )?;
                        match v.kind {
                            ExprKind::String(s) | ExprKind::Symbol(s) => s,
                            _ => "g".to_owned(),
                        }
                    } else {
                        "g".to_owned()
                    };
                    Some(Expr::new(
                        ExprKind::Symbol(format!("__proc_{}_{}", hygiene_counter, prefix)),
                        invoke_span,
                    ))
                }
                "+" | "-" | "*" | "<" | ">" => {
                    if !proc_expect_arity(head, args, 2, expr.span, diagnostics) {
                        return None;
                    }
                    let a = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let b = eval_proc_expr(
                        &args[1],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let (ExprKind::Integer(sa), ExprKind::Integer(sb)) = (a.kind, b.kind) else {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            format!("defproc '{}' expects integers", head),
                            Some(expr.span),
                        ));
                        return None;
                    };
                    let (Ok(ia), Ok(ib)) = (sa.parse::<i64>(), sb.parse::<i64>()) else {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            format!("defproc '{}' integer literal is out of i64 range", head),
                            Some(expr.span),
                        ));
                        return None;
                    };
                    let result = match head {
                        "+" => ia.checked_add(ib).map(|v| ExprKind::Integer(v.to_string())),
                        "-" => ia.checked_sub(ib).map(|v| ExprKind::Integer(v.to_string())),
                        "*" => ia.checked_mul(ib).map(|v| ExprKind::Integer(v.to_string())),
                        "<" => Some(ExprKind::Bool(ia < ib)),
                        _ => Some(ExprKind::Bool(ia > ib)),
                    };
                    let Some(kind) = result else {
                        diagnostics.push(Diagnostic::error(
                            "LST4001",
                            format!("defproc '{}' integer overflow", head),
                            Some(expr.span),
                        ));
                        return None;
                    };
                    Some(Expr::new(kind, invoke_span))
                }
                "=" | "!=" => {
                    if !proc_expect_arity(head, args, 2, expr.span, diagnostics) {
                        return None;
                    }
                    let a = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let b = eval_proc_expr(
                        &args[1],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let eq = proc_expr_eq(&a, &b);
                    Some(Expr::new(
                        ExprKind::Bool(if head == "=" { eq } else { !eq }),
                        invoke_span,
                    ))
                }
                "not" => {
                    if !proc_expect_arity(head, args, 1, expr.span, diagnostics) {
                        return None;
                    }
                    let a = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    Some(Expr::new(
                        ExprKind::Bool(matches!(a.kind, ExprKind::Bool(false))),
                        invoke_span,
                    ))
                }
                "error" => {
                    if !proc_expect_arity(head, args, 1, expr.span, diagnostics) {
                        return None;
                    }
                    let v = eval_proc_expr(
                        &args[0],
                        env,
                        macros,
                        invoke_span,
                        hygiene_counter,
                        steps,
                        diagnostics,
                    )?;
                    let msg = match v.kind {
                        ExprKind::String(s) | ExprKind::Symbol(s) => s,
                        _ => "defproc error".to_owned(),
                    };
                    diagnostics.push(Diagnostic::error("LST4001", msg, Some(invoke_span)));
                    None
                }
                other => {
                    if let Some(callee) = macros.get(other).and_then(|def| def.proc_macro.as_ref())
                    {
                        let mut evaluated = Vec::with_capacity(args.len());
                        for arg in args {
                            evaluated.push(eval_proc_expr(
                                arg,
                                env,
                                macros,
                                invoke_span,
                                hygiene_counter,
                                steps,
                                diagnostics,
                            )?);
                        }
                        let fixed_len = callee.fixed_params.len();
                        let valid = if callee.rest_param.is_some() {
                            evaluated.len() >= fixed_len
                        } else {
                            evaluated.len() == fixed_len
                        };
                        if !valid {
                            let expected = if callee.rest_param.is_some() {
                                format!("at least {}", fixed_len)
                            } else {
                                fixed_len.to_string()
                            };
                            diagnostics.push(
                                Diagnostic::error(
                                    "LST4003",
                                    format!(
                                        "defproc arity mismatch for '{}': expected {}, received {}",
                                        other,
                                        expected,
                                        evaluated.len()
                                    ),
                                    Some(expr.span),
                                )
                                .expected(expected)
                                .actual(evaluated.len().to_string()),
                            );
                            return None;
                        }
                        let mut callee_env = HashMap::new();
                        for (name, val) in callee.fixed_params.iter().zip(evaluated.iter()) {
                            callee_env.insert(name.clone(), val.clone());
                        }
                        if let Some(rest_name) = &callee.rest_param {
                            callee_env.insert(
                                rest_name.clone(),
                                Expr::new(
                                    ExprKind::List(evaluated[fixed_len..].to_vec()),
                                    invoke_span,
                                ),
                            );
                        }
                        let Some(_guard) = ProcDepthGuard::enter() else {
                            diagnostics.push(Diagnostic::error(
                                "LST4004",
                                format!(
                                    "defproc call depth exceeded {} levels",
                                    MAX_PROC_CALL_DEPTH
                                ),
                                Some(invoke_span),
                            ));
                            return None;
                        };
                        return eval_proc_expr(
                            &callee.body,
                            &callee_env,
                            macros,
                            invoke_span,
                            hygiene_counter,
                            steps,
                            diagnostics,
                        );
                    }
                    diagnostics.push(Diagnostic::error(
                        "LST4001",
                        format!("unknown compile-time form '{}' in defproc", other),
                        Some(items[0].span),
                    ));
                    None
                }
            }
        }
    }
}

fn proc_expr_eq(a: &Expr, b: &Expr) -> bool {
    match (&a.kind, &b.kind) {
        (ExprKind::Symbol(x), ExprKind::Symbol(y))
        | (ExprKind::Integer(x), ExprKind::Integer(y))
        | (ExprKind::Float(x), ExprKind::Float(y))
        | (ExprKind::String(x), ExprKind::String(y)) => x == y,
        (ExprKind::Bool(x), ExprKind::Bool(y)) => x == y,
        (ExprKind::Char(x), ExprKind::Char(y)) => x == y,
        (ExprKind::List(xs), ExprKind::List(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| proc_expr_eq(x, y))
        }
        _ => false,
    }
}

pub(super) fn eval_proc_quasi(
    expr: &Expr,
    env: &HashMap<String, Expr>,
    macros: &HashMap<String, MacroDef>,
    invoke_span: Span,
    hygiene_counter: &mut usize,
    steps: &mut usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Expr> {
    let ExprKind::List(items) = &expr.kind else {
        return Some(expr.clone());
    };
    if items.len() == 2 && items[0].is_symbol("unquote") {
        return eval_proc_expr(
            &items[1],
            env,
            macros,
            invoke_span,
            hygiene_counter,
            steps,
            diagnostics,
        );
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if let Some(sub) = item.as_list()
            && sub.len() == 2
            && sub[0].is_symbol("unquote-splicing")
        {
            let spliced = eval_proc_expr(
                &sub[1],
                env,
                macros,
                invoke_span,
                hygiene_counter,
                steps,
                diagnostics,
            )?;
            let ExprKind::List(xs) = spliced.kind else {
                diagnostics.push(Diagnostic::error(
                    "LST4001",
                    "defproc unquote-splicing expects a list",
                    Some(sub[1].span),
                ));
                return None;
            };
            out.extend(xs);
            continue;
        }
        out.push(eval_proc_quasi(
            item,
            env,
            macros,
            invoke_span,
            hygiene_counter,
            steps,
            diagnostics,
        )?);
    }
    Some(Expr::new(ExprKind::List(out), invoke_span))
}
