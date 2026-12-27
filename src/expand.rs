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
    match expression.head_symbol() {
        Some("defmacro") => Expander::new().parse_macro(expression, false),
        Some("defsyntax") => Expander::new().parse_syntax(expression),
        Some("defproc") => Expander::new().parse_proc(expression),
        _ => None,
    }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SynFragment {
    Ident,
    Expr,
    Ty,
}

#[derive(Clone)]
enum SynPat {
    Wildcard,
    LiteralSym(String),
    Var(String, Option<SynFragment>),
    Int(String),
    Float(String),
    Str(String),
    Bool(bool),
    Char(char),
    List {
        prefix: Vec<SynPat>,
        repeat: Option<(Box<SynPat>, Vec<SynPat>)>,
    },
}

#[derive(Clone)]
enum SynBinding {
    One(Expr),
    Seq(Vec<SynBinding>),
}

#[derive(Clone)]
struct SyntaxRule {
    args_pattern: SynPat,
    pat_vars: std::collections::HashSet<String>,
    template: Expr,
}

#[derive(Clone)]
struct ProcMacro {
    fixed_params: Vec<String>,
    rest_param: Option<String>,
    body: Expr,
}

#[derive(Clone)]
pub struct MacroDef {
    clauses: Vec<MacroClause>,
    syntax_rules: Vec<SyntaxRule>,
    proc_macro: Option<ProcMacro>,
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
    /// Monotonic counter for hygienic alpha-renaming of template-introduced
    /// local bindings (`let`, `for`, `fn`, and `match` pattern binders).
    hygiene_counter: usize,
}

impl Expander {
    fn new() -> Self {
        let mut expander = Self {
            macros: HashMap::new(),
            diagnostics: Vec::new(),
            home_module: None,
            hygiene_counter: 0,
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
            if matches!(
                expression.head_symbol(),
                Some("defmacro" | "defsyntax" | "defproc")
            ) {
                let parsed = match expression.head_symbol() {
                    Some("defmacro") => self.parse_macro(expression, false),
                    Some("defsyntax") => self.parse_syntax(expression),
                    _ => self.parse_proc(expression),
                };
                if let Some(macro_def) = parsed {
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
                syntax_rules: Vec::new(),
                proc_macro: None,
                public,
                internal,
            },
        ))
    }

    fn parse_syntax(&mut self, expression: &Expr) -> Option<(String, MacroDef)> {
        let items = expression.as_list()?;
        if items.len() < 4 {
            self.diagnostics.push(
                Diagnostic::error("LST4001", "malformed defsyntax", Some(expression.span))
                    .expected("(defsyntax name (literals ...) ((name pattern ...) template) ...)"),
            );
            return None;
        }
        let public = items[1].is_symbol("pub");
        let name_index = if public { 2 } else { 1 };
        if public && items.len() < 5 {
            self.diagnostics.push(
                Diagnostic::error("LST4001", "malformed defsyntax", Some(expression.span))
                    .expected(
                        "(defsyntax pub name (literals ...) ((name pattern ...) template) ...)",
                    ),
            );
            return None;
        }
        let Some(name) = items[name_index].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST4001",
                "syntax macro name must be a symbol",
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
                    Some(items[name_index].span),
                )
                .help("core forms are stable extension points and cannot be shadowed in v0"),
            );
            return None;
        }
        if self.macros.contains_key(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST4002",
                format!("duplicate macro '{}'", name),
                Some(items[name_index].span),
            ));
            return None;
        }
        let Some(lit_exprs) = items[name_index + 1].as_list() else {
            self.diagnostics.push(Diagnostic::error(
                "LST4001",
                "defsyntax literal list must be a list of symbols",
                Some(items[name_index + 1].span),
            ));
            return None;
        };
        let mut literals = std::collections::HashSet::new();
        for lit in lit_exprs {
            let Some(sym) = lit.as_symbol() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST4001",
                    "defsyntax literal must be a symbol",
                    Some(lit.span),
                ));
                return None;
            };
            literals.insert(sym.to_owned());
        }
        let mut syntax_rules = Vec::new();
        for rule_expr in &items[name_index + 2..] {
            let Some(pair) = rule_expr.as_list() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST4001",
                    "defsyntax rule must be a (pattern template) pair",
                    Some(rule_expr.span),
                ));
                continue;
            };
            if pair.len() != 2 {
                self.diagnostics.push(Diagnostic::error(
                    "LST4001",
                    "defsyntax rule must be a (pattern template) pair",
                    Some(rule_expr.span),
                ));
                continue;
            }
            let Some(pat_items) = pair[0].as_list() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST4001",
                    "defsyntax rule pattern must be a list starting with the macro name or _",
                    Some(pair[0].span),
                ));
                continue;
            };
            if pat_items.is_empty()
                || !(pat_items[0].is_symbol(&name) || pat_items[0].is_symbol("_"))
            {
                self.diagnostics.push(Diagnostic::error(
                    "LST4001",
                    format!("defsyntax pattern head must be '{}' or '_'", name),
                    Some(pair[0].span),
                ));
                continue;
            }
            let mut pat_vars = std::collections::HashSet::new();
            let Some(args_pattern) = compile_syn_pat_list(
                &pat_items[1..],
                &literals,
                &mut pat_vars,
                &mut self.diagnostics,
            ) else {
                continue;
            };
            syntax_rules.push(SyntaxRule {
                args_pattern,
                pat_vars,
                template: pair[1].clone(),
            });
        }
        if syntax_rules.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "LST4001",
                "defsyntax declares no valid rules",
                Some(expression.span),
            ));
            return None;
        }
        Some((
            name,
            MacroDef {
                clauses: Vec::new(),
                syntax_rules,
                proc_macro: None,
                public,
                internal: false,
            },
        ))
    }

    fn parse_proc(&mut self, expression: &Expr) -> Option<(String, MacroDef)> {
        let items = expression.as_list()?;
        if items.len() < 4 {
            self.diagnostics.push(
                Diagnostic::error("LST4001", "malformed defproc", Some(expression.span))
                    .expected("(defproc pub? name (param ...) body)"),
            );
            return None;
        }
        let public = items[1].is_symbol("pub");
        let name_index = if public { 2 } else { 1 };
        if public && items.len() < 5 {
            self.diagnostics.push(
                Diagnostic::error("LST4001", "malformed defproc", Some(expression.span))
                    .expected("(defproc pub name (param ...) body)"),
            );
            return None;
        }
        let Some(name) = items[name_index].as_symbol().map(str::to_owned) else {
            self.diagnostics.push(Diagnostic::error(
                "LST4001",
                "procedural macro name must be a symbol",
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
                    Some(items[name_index].span),
                )
                .help("core forms are stable extension points and cannot be shadowed in v0"),
            );
            return None;
        }
        if self.macros.contains_key(&name) {
            self.diagnostics.push(Diagnostic::error(
                "LST4002",
                format!("duplicate macro '{}'", name),
                Some(items[name_index].span),
            ));
            return None;
        }
        let Some(param_exprs) = items[name_index + 1].as_list() else {
            self.diagnostics.push(Diagnostic::error(
                "LST4001",
                "defproc parameter list must be a list of symbols",
                Some(items[name_index + 1].span),
            ));
            return None;
        };
        let mut fixed_params = Vec::new();
        let mut rest_param = None;
        for (idx, p) in param_exprs.iter().enumerate() {
            let Some(pname) = p.as_symbol() else {
                self.diagnostics.push(Diagnostic::error(
                    "LST4001",
                    "defproc parameter must be a symbol",
                    Some(p.span),
                ));
                return None;
            };
            if pname == "..." {
                if idx + 1 != param_exprs.len() || fixed_params.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        "LST4001",
                        "defproc '...' must follow the final parameter name",
                        Some(p.span),
                    ));
                    return None;
                }
                rest_param = fixed_params.pop();
            } else {
                fixed_params.push(pname.to_owned());
            }
        }
        let body = if items.len() == name_index + 3 {
            items[name_index + 2].clone()
        } else {
            let mut seq = vec![Expr::new(
                ExprKind::Symbol("do".to_owned()),
                expression.span,
            )];
            seq.extend(items[name_index + 2..].iter().cloned());
            Expr::new(ExprKind::List(seq), expression.span)
        };
        Some((
            name,
            MacroDef {
                clauses: Vec::new(),
                syntax_rules: Vec::new(),
                proc_macro: Some(ProcMacro {
                    fixed_params,
                    rest_param,
                    body,
                }),
                public,
                internal: false,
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
            let mut expanded = if let Some(proc_def) = &macro_def.proc_macro {
                let fixed_len = proc_def.fixed_params.len();
                let valid = if proc_def.rest_param.is_some() {
                    args.len() >= fixed_len
                } else {
                    args.len() == fixed_len
                };
                if !valid {
                    let expected = if proc_def.rest_param.is_some() {
                        format!("at least {}", fixed_len)
                    } else {
                        fixed_len.to_string()
                    };
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST4003",
                            format!(
                                "defproc arity mismatch for '{}': expected {}, received {}",
                                head,
                                expected,
                                args.len()
                            ),
                            Some(expression.span),
                        )
                        .expected(expected)
                        .actual(args.len().to_string()),
                    );
                    return expression.clone();
                }
                let mut env: HashMap<String, Expr> = HashMap::new();
                for (name, val) in proc_def.fixed_params.iter().zip(args.iter()) {
                    env.insert(name.clone(), val.clone());
                }
                if let Some(rest_name) = &proc_def.rest_param {
                    env.insert(
                        rest_name.clone(),
                        Expr::new(ExprKind::List(args[fixed_len..].to_vec()), expression.span),
                    );
                }
                let mut steps = 0usize;
                match eval_proc_expr(
                    &proc_def.body,
                    &env,
                    &self.macros,
                    expression.span,
                    &mut self.hygiene_counter,
                    &mut steps,
                    &mut self.diagnostics,
                ) {
                    Some(res) => res,
                    None => return expression.clone(),
                }
            } else if !macro_def.syntax_rules.is_empty() {
                let mut matched = None;
                for rule in &macro_def.syntax_rules {
                    let mut bindings = HashMap::new();
                    if match_syn_pat_list(&rule.args_pattern, args, &mut bindings) {
                        matched = Some((rule, bindings));
                        break;
                    }
                }
                let Some((rule, bindings)) = matched else {
                    self.diagnostics.push(Diagnostic::error(
                        "LST4003",
                        format!("no defsyntax rule of '{}' matched this invocation", head),
                        Some(expression.span),
                    ));
                    return expression.clone();
                };
                self.hygiene_counter += 1;
                let hygiene_id = self.hygiene_counter;
                let hygienized_template =
                    hygienize_template_except(&rule.template, hygiene_id, &rule.pat_vars);
                expand_syn_template(&hygienized_template, &bindings, &mut self.diagnostics)
            } else {
                let Some((clause, bindings)) =
                    self.bind_macro_args(&macro_def, args, expression.span)
                else {
                    return expression.clone();
                };
                self.hygiene_counter += 1;
                let hygiene_id = self.hygiene_counter;
                let hygienized_template = hygienize_template(&clause.template, hygiene_id);
                instantiate_template(
                    &hygienized_template,
                    &bindings,
                    if macro_def.internal {
                        Some(expression.span)
                    } else {
                        None
                    },
                    &mut self.diagnostics,
                )
            };
            // Expansion keeps natural spans: template skeleton nodes point at
            // the defmacro body and substituted arguments point at the actual
            // argument text, so diagnostics and reference resolution stay
            // byte-exact. Provenance records the full stack of macros that
            // produced each node (outermost to innermost).
            let mut combined_stack = expression.provenance.clone();
            let this_frame = MacroProvenance {
                macro_name: head.to_owned(),
                invocation_span: expression.span,
            };
            if !combined_stack.contains(&this_frame) {
                combined_stack.push(this_frame);
            }
            for frame in &combined_stack {
                expanded.tag_provenance(frame);
            }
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

fn proc_expect_arity(
    head: &str,
    args: &[Expr],
    expected: usize,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> bool {
    if args.len() == expected {
        return true;
    }
    diagnostics.push(
        Diagnostic::error(
            "LST4001",
            format!(
                "defproc {} expects {} argument(s), received {}",
                head,
                expected,
                args.len()
            ),
            Some(span),
        )
        .expected(expected.to_string())
        .actual(args.len().to_string()),
    );
    false
}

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

fn eval_proc_expr(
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

fn eval_proc_quasi(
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

fn compile_syn_pat(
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

fn compile_syn_pat_list(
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

fn collect_syn_pat_vars(pat: &SynPat, out: &mut Vec<String>) {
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

fn match_syn_pat(pat: &SynPat, expr: &Expr, bindings: &mut HashMap<String, SynBinding>) -> bool {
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

fn match_syn_pat_list(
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

fn collect_template_seq_vars(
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

fn expand_syn_template(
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

fn hygienize_template_except(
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

fn hygienize_template(template: &Expr, hygiene_id: usize) -> Expr {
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
        .help("use (defmacro name (params ...) (quasiquote template)), (defsyntax ...), or (defproc ...)"));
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
            | "deftest"
            | "defextern"
            | "defopaque"
            | "defasync"
            | "defexport"
            | "defstruct"
            | "defenum"
            | "deftrait"
            | "impl"
            | "mod"
            | "cfg"
            | "cfg-if"
            | "pub-use"
            | "include-str"
            | "include-bytes"
            | "wgsl"
            | "await"
            | "spawn-local"
            | "block-on"
            | "array"
            | "array-repeat"
            | "array-len"
            | "array-get"
            | "array-set!"
            | "array-to-vec"
            | "size-of"
            | "align-of"
            | "to-le-bytes"
            | "tuple"
            | "tuple-get"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "atan2"
            | "pow"
            | "exp"
            | "log"
            | "floor"
            | "ceil"
            | "round"
            | "abs"
            | "min"
            | "max"
            | "clamp"
            | "lerp"
            | "to-radians"
            | "to-degrees"
            | "pi"
            | "tau"
            | "inf"
            | "neg-inf"
            | "is-nan?"
            | "is-finite?"
            | "is-infinite?"
            | "bit-and"
            | "bit-or"
            | "bit-xor"
            | "bit-not"
            | "shl"
            | "shr"
            | "popcount"
            | "leading-zeros"
            | "trailing-zeros"
            | "div-euclid"
            | "rem-euclid"
            | "wrapping-add"
            | "wrapping-sub"
            | "wrapping-mul"
            | "saturating-add"
            | "saturating-sub"
            | "saturating-mul"
            | "checked-add"
            | "checked-sub"
            | "checked-mul"
            | "at-mut"
            | "vec-with-capacity"
            | "vec-clear!"
            | "vec-truncate!"
            | "vec-insert!"
            | "vec-remove!"
            | "vec-reverse!"
            | "vec-contains?"
            | "vec-extend!"
            | "map-keys"
            | "map-values"
            | "str-as-bytes"
            | "from-utf8"
            | "bytes-slice"
            | "with-context"
            | "defmacro"
            | "defsyntax"
            | "defproc"
            | "defgen"
            | "defconst"
            | "deftype"
            | "yield"
            | "gen-next!"
            | "with-restarts"
            | "or-recover"
            | "cond-err"
            | "do"
            | "let"
            | "let*"
            | "letrec"
            | "define"
            | "case"
            | "dynamic-wind"
            | "unwind-protect"
            | "bigint"
            | "parse-bigint"
            | "big-add"
            | "big-sub"
            | "big-mul"
            | "big-div"
            | "big-rem"
            | "big-neg"
            | "big-abs"
            | "big-pow"
            | "big-gcd"
            | "big-to-i64"
            | "big-to-string"
            | "rational"
            | "rat-num"
            | "rat-den"
            | "rat-add"
            | "rat-sub"
            | "rat-mul"
            | "rat-div"
            | "rat-neg"
            | "rat-abs"
            | "rat-to-f64"
            | "rat-to-string"
            | "complex"
            | "cx-re"
            | "cx-im"
            | "cx-add"
            | "cx-sub"
            | "cx-mul"
            | "cx-div"
            | "cx-neg"
            | "cx-conj"
            | "cx-abs"
            | "cx-norm"
            | "cx-to-string"
            | "quote"
            | "sexpr-sym"
            | "sexpr-int"
            | "sexpr-float"
            | "sexpr-str"
            | "sexpr-bool"
            | "sexpr-char"
            | "sexpr-list"
            | "sexpr-to-string"
            | "sexpr-tag"
            | "sexpr-items"
            | "plist"
            | "plist-cons"
            | "plist-head"
            | "plist-tail"
            | "plist-empty?"
            | "plist-len"
            | "plist-to-vec"
            | "pvec"
            | "pvec-push"
            | "pvec-pop"
            | "pvec-get"
            | "pvec-set"
            | "pvec-len"
            | "pvec-empty?"
            | "pvec-to-vec"
            | "pmap"
            | "pmap-insert"
            | "pmap-remove"
            | "pmap-get"
            | "pmap-contains?"
            | "pmap-len"
            | "pmap-keys"
            | "pmap-entries"
            | "pset"
            | "pset-insert"
            | "pset-remove"
            | "pset-contains?"
            | "pset-len"
            | "pset-to-vec"
            | "prop-check"
            | "prop-int"
            | "prop-bool"
            | "prop-string"
            | "set!"
            | "if"
            | "while"
            | "for"
            | "range"
            | "break"
            | "continue"
            | "return"
            | "try"
            | "vector"
            | "hashmap"
            | "hashset"
            | "map-insert!"
            | "map-remove!"
            | "map-get"
            | "map-get-ref"
            | "map-get-mut"
            | "map-contains?"
            | "set-insert!"
            | "set-remove!"
            | "set-contains?"
            | "at"
            | "at-ref"
            | "len"
            | "push!"
            | "pop!"
            | "swap!"
            | "cmp"
            | "sort!"
            | "sort-by!"
            | "make"
            | "match"
            | "field"
            | "ref"
            | "mutref"
            | "deref"
            | "clone"
            | "rc"
            | "rc-mut"
            | "rc-set!"
            | "with-ref"
            | "with-mut"
            | "arc"
            | "arc-mut"
            | "arc-set!"
            | "with-lock"
            | "thread-spawn"
            | "thread-join"
            | "thread-finished?"
            | "read-line!"
            | "read-rest!"
            | "write-string!"
            | "write-line!"
            | "flush!"
            | "as"
            | "fmt"
            | "print"
            | "println"
            | "eprint"
            | "eprintln"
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
                .iter()
                .any(|provenance| provenance.macro_name == "twice"),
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
