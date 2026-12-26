use crate::ast::{Expr, ExprKind, MacroProvenance};
use crate::diagnostic::Diagnostic;
use crate::source::Span;
use std::collections::HashMap;

pub struct ExpandOutput {
    pub expressions: Vec<Expr>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn expand_program(expressions: &[Expr]) -> ExpandOutput {
    Expander::new().expand_program(expressions)
}

/// Surface-parse one defmacro form for project-level registration. Silent
/// by design: malformed macros export nothing here and are diagnosed during
/// their own module's expansion, so errors appear exactly once.
pub fn parse_macro_definition(expression: &Expr) -> Option<(String, MacroDef)> {
    Expander::new().parse_macro(expression, false)
}

/// Expand with cross-module macros pre-seeded under qualified names
/// (`module/macro`). The seeds are the public macros of the modules this
/// file directly imports — nothing more, mirroring how functions resolve.
pub fn expand_program_with_seed(
    expressions: &[Expr],
    seed: HashMap<String, MacroDef>,
    home_module: Option<&str>,
) -> ExpandOutput {
    let mut expander = Expander::new();
    expander.macros.extend(seed);
    expander.home_module = home_module.map(str::to_owned);
    expander.expand_program(expressions)
}

/// One arity-shape of a multi-clause macro: positional fixed parameters,
/// an optional trailing rest parameter, and the template expanded when the
/// invocation matches this clause. Clauses are tried in definition order
/// and the first arity match wins — discrimination by arity is what makes
/// recursive variadic macros terminate.
#[derive(Clone)]
struct MacroClause {
    fixed_params: Vec<String>,
    rest_param: Option<String>,
    template: Expr,
}

#[derive(Clone)]
pub struct MacroDef {
    clauses: Vec<MacroClause>,
    /// Whether importers may invoke this macro qualified. Irrelevant within
    /// the defining file, where every macro is visible regardless.
    pub public: bool,
    /// Prelude macros are defined in synthetic source, so their template
    /// spans are meaningless in user-file coordinates. Template-derived
    /// nodes of internal macros are retargeted to the invocation span —
    /// the most honest location available — while substituted arguments
    /// always keep their precise user-code spans.
    internal: bool,
}

#[derive(Clone)]
enum MacroValue {
    One(Expr),
    Many(Vec<Expr>),
}

struct Expander {
    macros: HashMap<String, MacroDef>,
    diagnostics: Vec<Diagnostic>,
    /// Simple name of the module being expanded; defmacro registration
    /// publishes both the bare and the self-qualified form.
    home_module: Option<String>,
}

impl Expander {
    fn new() -> Self {
        let mut expander = Self {
            macros: HashMap::new(),
            diagnostics: Vec::new(),
            home_module: None,
        };
        let prelude = r#"
(defmacro when (condition body ...)
  (quasiquote
    (if (unquote condition)
      (do (unquote-splicing body))
      pass)))

(defmacro unless (condition body ...)
  (quasiquote
    (if (unquote condition)
      pass
      (do (unquote-splicing body)))))

(defmacro cond
  ((clause rest ...)
   (quasiquote
     (if (unquote-splicing clause)
       (cond (unquote-splicing rest)))))
  (()
   (quasiquote (panic "cond: no clause matched"))))

(defmacro unwrap (e)
  (quasiquote
    (match (unquote e)
      ((Ok v) v)
      ((Err err) (panic (fmt "unwrap called on Err: {:?}" err))))))

(defmacro expect (e message)
  (quasiquote
    (match (unquote e)
      ((Ok v) v)
      ((Err err) (panic (fmt "{}: {:?}" (unquote message) err))))))
"#;
        let source = crate::source::SourceFile::new("<prelude>", prelude);
        let parsed = crate::parser::parse_source(&source);
        debug_assert!(
            parsed.diagnostics.is_empty(),
            "prelude must parse: {:?}",
            parsed.diagnostics
        );
        for expression in &parsed.expressions {
            let before = expander.diagnostics.len();
            if let Some((name, macro_def)) = expander.parse_macro(expression, true) {
                expander.macros.insert(name, macro_def);
            }
            debug_assert_eq!(
                before,
                expander.diagnostics.len(),
                "prelude macro must be valid"
            );
        }
        expander
    }

    fn expand_program(mut self, expressions: &[Expr]) -> ExpandOutput {
        let mut output = Vec::new();
        for expression in expressions {
            if expression.head_symbol() == Some("defmacro") {
                if let Some(macro_def) = self.parse_macro(expression, false) {
                    if let Some(home) = &self.home_module {
                        self.macros
                            .insert(format!("{}/{}", home, macro_def.0), macro_def.1.clone());
                    }
                    self.macros.insert(macro_def.0, macro_def.1);
                }
            } else {
                output.push(self.expand_expr(expression, 0));
            }
        }
        ExpandOutput {
            expressions: output,
            diagnostics: self.diagnostics,
        }
    }

    fn parse_macro(&mut self, expression: &Expr, internal: bool) -> Option<(String, MacroDef)> {
        let items = expression.as_list()?;
        if items.len() < 4 {
            self.diagnostics.push(
                Diagnostic::error("LST4001", "malformed defmacro", Some(expression.span))
                    .expected("(defmacro name ((param ...) (quasiquote template)) ...)"),
            );
            return None;
        }
        // (defmacro pub name ...) marks the macro invocable from importing
        // modules under the module-qualified name, mirroring pub on defn.
        let public = items[1].is_symbol("pub");
        let name_index = if public { 2 } else { 1 };
        if public && items.len() < 5 {
            self.diagnostics.push(
                Diagnostic::error("LST4001", "malformed defmacro", Some(expression.span))
                    .expected("(defmacro pub name ((param ...) (quasiquote template)) ...)"),
            );
            return None;
        }
        let Some(name) = items[name_index].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST4001",
                "macro name must be a symbol",
                Some(items[name_index].span),
            ));
            return None;
        };
        if name.contains('/') {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST4001",
                    format!("macro name '{}' must not contain '/'", name),
                    Some(items[name_index].span),
                )
                .help("the slash is the module qualifier; macro names themselves are simple"),
            );
            return None;
        }
        if is_reserved_form(&name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST4006",
                    format!("macro '{}' attempts to shadow a core form", name),
                    Some(items[1].span),
                )
                .help("core forms are stable extension points and cannot be shadowed in v0"),
            );
            return None;
        }
        if self.macros.contains_key(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST4002",
                format!("duplicate macro '{}'", name),
                Some(items[1].span),
            ));
            return None;
        }
        // Two shapes: the legacy single clause
        //   (defmacro name (param ...) template)
        // and the multi-clause form
        //   (defmacro name ((param ...) template) ((param ...) template) ...)
        // discriminated by whether the third item is a bare parameter list
        // (symbols only) or a clause whose first element is itself a list.
        let clause_exprs: Vec<(Vec<Expr>, &Expr)> = {
            let base = name_index + 1;
            let bare_params = items.len() == base + 2
                && items[base]
                    .as_list()
                    .is_some_and(|ps| ps.iter().all(|p| p.as_symbol().is_some()));
            if bare_params {
                vec![(items[base].as_list().unwrap().to_vec(), &items[base + 1])]
            } else {
                let mut clauses = Vec::new();
                let mut valid = true;
                for clause in &items[base..] {
                    let Some(pair) = clause.as_list() else {
                        self.diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "macro clause must be a (parameters template) pair",
                            Some(clause.span),
                        ));
                        valid = false;
                        continue;
                    };
                    if pair.len() != 2 {
                        self.diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "macro clause must be a (parameters template) pair",
                            Some(clause.span),
                        ));
                        valid = false;
                        continue;
                    }
                    let Some(params) = pair[0].as_list() else {
                        self.diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "macro parameters must form a list",
                            Some(pair[0].span),
                        ));
                        valid = false;
                        continue;
                    };
                    clauses.push((params.to_vec(), &pair[1]));
                }
                if clauses.is_empty() || !valid {
                    // malformed shapes fall through with zero clauses, which
                    // the empty-clause guard below reports once
                    Vec::new()
                } else {
                    clauses
                }
            }
        };
        if clause_exprs.is_empty() && items.len() < 4 {
            // already reported by the len!=4 guard only when truly short;
            // multi-clause defmacros have no fixed length, so re-check here
        }
        let mut clauses = Vec::new();
        for (param_exprs, template_expr) in &clause_exprs {
            let mut fixed_params = Vec::new();
            let mut rest_param = None;
            for (index, parameter) in param_exprs.iter().enumerate() {
                let Some(parameter_name) = parameter.as_symbol() else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST4001",
                        "macro parameter must be a symbol",
                        Some(parameter.span),
                    ));
                    continue;
                };
                if parameter_name == "..." {
                    if index != param_exprs.len() - 1 || index == 0 || rest_param.is_some() {
                        self.diagnostics.push(Diagnostic::error(
                            "LST4001",
                            "macro rest marker ... must appear once after the final parameter",
                            Some(parameter.span),
                        ));
                        continue;
                    }
                    rest_param = fixed_params.pop();
                } else {
                    if fixed_params
                        .iter()
                        .any(|existing| existing == parameter_name)
                    {
                        self.diagnostics.push(Diagnostic::error(
                            "LST4001",
                            format!("duplicate macro parameter '{}'", parameter_name),
                            Some(parameter.span),
                        ));
                    }
                    fixed_params.push(parameter_name.to_owned());
                }
            }
            match parse_quasiquote_template(template_expr) {
                Ok(template) => clauses.push(MacroClause {
                    fixed_params,
                    rest_param,
                    template,
                }),
                Err(diagnostic) => {
                    self.diagnostics.push(diagnostic);
                }
            }
        }
        if clauses.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "LST4001",
                    "defmacro declares no valid clauses",
                    Some(expression.span),
                )
                .expected("at least one ((param ...) (quasiquote template)) clause"),
            );
            return None;
        }
        Some((
            name,
            MacroDef {
                clauses,
                public,
                internal,
            },
        ))
    }

    fn expand_expr(&mut self, expression: &Expr, depth: usize) -> Expr {
        // The depth cap mirrors rustc's macro recursion limit of 128. It
        // exists to terminate runaway expansion, but legitimate recursive
        // macros (multi-clause variadics like cond) consume one level per
        // iteration, so the message names both possibilities.
        if depth > 128 {
            self.diagnostics.push(Diagnostic::error(
                "LST4004",
                "macro expansion exceeded 128 levels; the recursion is either infinite or deeper than the input should require",
                Some(expression.span),
            ));
            return expression.clone();
        }
        let ExprKind::List(items) = &expression.kind else {
            return expression.clone();
        };
        if let Some(head) = items.first().and_then(Expr::as_symbol)
            && let Some(macro_def) = self.macros.get(head).cloned()
        {
            let args = &items[1..];
            let Some((clause, bindings)) = self.bind_macro_args(&macro_def, args, expression.span)
            else {
                return expression.clone();
            };
            let mut expanded = instantiate_template(
                &clause.template,
                &bindings,
                if macro_def.internal {
                    Some(expression.span)
                } else {
                    None
                },
                &mut self.diagnostics,
            );
            // Expansion keeps natural spans: template skeleton nodes point at
            // the defmacro body and substituted arguments point at the actual
            // argument text, so diagnostics and reference resolution stay
            // byte-exact. Provenance records which macro produced each node.
            expanded.tag_provenance(&MacroProvenance {
                macro_name: head.to_owned(),
                invocation_span: expression.span,
            });
            return self.expand_expr(&expanded, depth + 1);
        }
        let expanded_items = items
            .iter()
            .map(|item| self.expand_expr(item, depth))
            .collect::<Vec<_>>();
        let mut rebuilt = Expr::new(ExprKind::List(expanded_items), expression.span);
        rebuilt.provenance = expression.provenance.clone();
        rebuilt
    }

    /// Bind invocation arguments against the first clause whose arity shape
    /// accepts them. Clause order is significant: more specific shapes must
    /// precede looser variadic ones, exactly as in multi-method dispatch.
    fn bind_macro_args(
        &mut self,
        macro_def: &MacroDef,
        args: &[Expr],
        span: Span,
    ) -> Option<(MacroClause, HashMap<String, MacroValue>)> {
        for clause in &macro_def.clauses {
            let fixed_len = clause.fixed_params.len();
            let valid = if clause.rest_param.is_some() {
                args.len() >= fixed_len
            } else {
                args.len() == fixed_len
            };
            if !valid {
                continue;
            }
            let mut bindings = HashMap::new();
            for (name, value) in clause.fixed_params.iter().zip(args.iter()) {
                bindings.insert(name.clone(), MacroValue::One(value.clone()));
            }
            if let Some(rest_name) = &clause.rest_param {
                bindings.insert(
                    rest_name.clone(),
                    MacroValue::Many(args[fixed_len..].to_vec()),
                );
            }
            return Some((clause.clone(), bindings));
        }
        let expectations = macro_def
            .clauses
            .iter()
            .map(|clause| {
                if clause.rest_param.is_some() {
                    format!("at least {}", clause.fixed_params.len())
                } else {
                    clause.fixed_params.len().to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(" or ");
        self.diagnostics.push(
            Diagnostic::error(
                "LST4003",
                format!(
                    "macro arity mismatch: expected {}, received {}",
                    expectations,
                    args.len()
                ),
                Some(span),
            )
            .expected(expectations)
            .actual(args.len().to_string()),
        );
        None
    }
}

fn parse_quasiquote_template(expression: &Expr) -> Result<Expr, Diagnostic> {
    let Some(items) = expression.as_list() else {
        return Err(Diagnostic::error(
            "LST4001",
            "macro body must be (quasiquote template)",
            Some(expression.span),
        ));
    };
    if items.len() != 2 || !items[0].is_symbol("quasiquote") {
        return Err(Diagnostic::error(
            "LST4001",
            "macro body must be exactly (quasiquote template)",
            Some(expression.span),
        )
        .help("v0 macros are template macros; procedural compile-time evaluation is deliberately not yet available"));
    }
    Ok(items[1].clone())
}

fn instantiate_template(
    template: &Expr,
    bindings: &HashMap<String, MacroValue>,
    retarget_template: Option<Span>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Expr {
    // Nodes produced from the template itself are retargeted when the macro
    // is internal (prelude spans are meaningless in user coordinates);
    // substituted argument values are never retargeted.
    fn retarget(mut expression: Expr, retarget_template: Option<Span>) -> Expr {
        if let Some(span) = retarget_template {
            expression.span = span;
        }
        expression
    }
    match &template.kind {
        ExprKind::List(items) => {
            if items.first().is_some_and(|head| head.is_symbol("unquote")) {
                if items.len() != 2 {
                    diagnostics.push(Diagnostic::error(
                        "LST4005",
                        "unquote requires exactly one parameter name",
                        Some(template.span),
                    ));
                    return template.clone();
                }
                let Some(name) = items[1].as_symbol() else {
                    diagnostics.push(Diagnostic::error(
                        "LST4005",
                        "unquote currently accepts only a macro parameter name",
                        Some(items[1].span),
                    ));
                    return template.clone();
                };
                return match bindings.get(name) {
                    Some(MacroValue::One(value)) => value.clone(),
                    Some(MacroValue::Many(_)) => {
                        diagnostics.push(Diagnostic::error(
                            "LST4005",
                            format!(
                                "rest parameter '{}' must be used with unquote-splicing",
                                name
                            ),
                            Some(items[1].span),
                        ));
                        template.clone()
                    }
                    None => {
                        diagnostics.push(Diagnostic::error(
                            "LST4005",
                            format!("unbound macro parameter '{}'", name),
                            Some(items[1].span),
                        ));
                        template.clone()
                    }
                };
            }
            let mut output = Vec::new();
            for item in items {
                if item.head_symbol() == Some("unquote-splicing") {
                    let Some(list) = item.as_list() else {
                        unreachable!()
                    };
                    if list.len() != 2 {
                        diagnostics.push(Diagnostic::error(
                            "LST4005",
                            "unquote-splicing requires exactly one rest parameter",
                            Some(item.span),
                        ));
                        continue;
                    }
                    let Some(name) = list[1].as_symbol() else {
                        diagnostics.push(Diagnostic::error(
                            "LST4005",
                            "unquote-splicing currently accepts only a macro parameter name",
                            Some(list[1].span),
                        ));
                        continue;
                    };
                    match bindings.get(name) {
                        Some(MacroValue::Many(values)) => output.extend(values.iter().cloned()),
                        // A fixed parameter bound to a list value splices the
                        // list's elements — the destructuring mechanism for
                        // structured arguments such as cond's (test body)
                        // clauses. Atoms have no elements and stay errors.
                        Some(MacroValue::One(value)) => match &value.kind {
                            ExprKind::List(elements) => output.extend(elements.iter().cloned()),
                            _ => diagnostics.push(Diagnostic::error(
                                "LST4005",
                                format!(
                                    "fixed parameter '{}' is not a list and cannot be spliced",
                                    name
                                ),
                                Some(list[1].span),
                            )),
                        },
                        None => diagnostics.push(Diagnostic::error(
                            "LST4005",
                            format!("unbound macro rest parameter '{}'", name),
                            Some(list[1].span),
                        )),
                    }
                } else {
                    output.push(instantiate_template(
                        item,
                        bindings,
                        retarget_template,
                        diagnostics,
                    ));
                }
            }
            // The list node mirrors a list that textually exists in the
            // template, so it keeps the template span even when splicing
            // changed its contents.
            retarget(
                Expr::new(ExprKind::List(output), template.span),
                retarget_template,
            )
        }
        _ => retarget(template.clone(), retarget_template),
    }
}

fn is_reserved_form(name: &str) -> bool {
    matches!(
        name,
        "defn"
            | "defstruct"
            | "defenum"
            | "defmacro"
            | "do"
            | "let"
            | "set!"
            | "if"
            | "while"
            | "for"
            | "break"
            | "continue"
            | "return"
            | "vector"
            | "at"
            | "at-ref"
            | "len"
            | "push!"
            | "make"
            | "match"
            | "field"
            | "ref"
            | "mutref"
            | "deref"
            | "clone"
            | "as"
            | "fmt"
            | "print"
            | "println"
            | "assert"
            | "panic"
            | "sqrt"
            | "string"
            | "not"
            | "and"
            | "or"
            | "quasiquote"
            | "unquote"
            | "unquote-splicing"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_source;
    use crate::source::SourceFile;

    fn expand(source: &str) -> ExpandOutput {
        let source = SourceFile::new("test.lust", source);
        let parsed = parse_source(&source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        expand_program(&parsed.expressions)
    }

    #[test]
    fn expands_template_macro_with_rest_args() {
        let output = expand(
            "(defmacro whenever (condition body ...)
               (quasiquote (if (unquote condition) (do (unquote-splicing body)) pass)))
             (defn main () unit (whenever true (println \"yes\")))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        assert_eq!(output.expressions.len(), 1);
        assert!(
            output.expressions[0].flat().contains("(if true"),
            "{}",
            output.expressions[0].flat()
        );
    }

    #[test]
    fn reports_macro_arity() {
        let output = expand(
            "(defmacro one (x) (quasiquote (unquote x)))
             (defn main () unit (one 1 2))",
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST4003")
        );
    }
    #[test]
    fn expansion_keeps_natural_spans_and_tags_provenance() {
        let output = expand(
            "(defmacro twice (body) (quasiquote (do (unquote body) (unquote body))))
             (defn main () unit (twice (println 1)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        // Find the println call inside the expansion: its span must slice to
        // the argument text in the invocation, not the invocation itself.
        let source = "(defmacro twice (body) (quasiquote (do (unquote body) (unquote body))))
             (defn main () unit (twice (println 1)))";
        fn find<'a>(expression: &'a Expr, head: &str) -> Option<&'a Expr> {
            if expression.head_symbol() == Some(head) {
                return Some(expression);
            }
            expression
                .as_list()
                .and_then(|items| items.iter().find_map(|item| find(item, head)))
        }
        let println_expr = find(&output.expressions[0], "println").expect("println in expansion");
        assert_eq!(
            &source[println_expr.span.start..println_expr.span.end],
            "(println 1)",
            "argument copies keep their precise invocation-argument span"
        );
        assert!(
            println_expr
                .provenance
                .as_ref()
                .is_some_and(|provenance| provenance.macro_name == "twice"),
            "expansion nodes carry macro provenance"
        );
    }

    #[test]
    fn user_template_nodes_keep_template_spans() {
        let output = expand(
            "(defmacro scoped () (quasiquote (+ 1 2)))
             (defn main () unit (println (scoped)))",
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        let source = "(defmacro scoped () (quasiquote (+ 1 2)))
             (defn main () unit (println (scoped)))";
        // The expanded (+ 1 2) list node should point at the template text.
        fn first_list_with_head<'a>(expression: &'a Expr, head: &str) -> Option<&'a Expr> {
            if expression.head_symbol() == Some(head) {
                return Some(expression);
            }
            expression.as_list().and_then(|items| {
                items
                    .iter()
                    .find_map(|item| first_list_with_head(item, head))
            })
        }
        let plus = first_list_with_head(&output.expressions[0], "+").expect("+ in expansion");
        assert_eq!(&source[plus.span.start..plus.span.end], "(+ 1 2)");
    }
}
