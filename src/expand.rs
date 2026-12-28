use crate::ast::{Expr, ExprKind, MacroProvenance};
use crate::diagnostic::Diagnostic;
use crate::source::Span;
use crate::typed::{MacroDefRecord, MacroRefRecord};
use std::collections::HashMap;

pub struct ExpandOutput {
    pub expressions: Vec<Expr>,
    pub diagnostics: Vec<Diagnostic>,
    pub macro_defs: Vec<MacroDefRecord>,
    pub macro_refs: Vec<MacroRefRecord>,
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
    /// Defining module name (None for single-file/prelude macros).
    pub def_module: Option<String>,
    /// Unqualified macro name in its defining module.
    pub def_name: String,
    /// Public top-level item names exported by `def_module`, used to
    /// auto-qualify bare template references during cross-module expansion.
    pub pub_exports: std::collections::HashSet<String>,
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
    macro_defs: Vec<MacroDefRecord>,
    macro_refs: Vec<MacroRefRecord>,
}

impl Expander {
    fn new() -> Self {
        let mut expander = Self {
            macros: HashMap::new(),
            diagnostics: Vec::new(),
            home_module: None,
            hygiene_counter: 0,
            macro_defs: Vec::new(),
            macro_refs: Vec::new(),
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

(defmacro if-let (pat expr then-branch else-branch)
  (quasiquote
    (match (unquote expr)
      ((unquote pat) (unquote then-branch))
      (_ (unquote else-branch)))))

(defmacro when-let (pat expr body ...)
  (quasiquote
    (match (unquote expr)
      ((unquote pat) (do (unquote-splicing body)))
      (_ pass))))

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
        let mut proc_bodies: Vec<(MacroDefRecord, Expr, Vec<String>)> = Vec::new();
        for expression in expressions {
            if let Some(form) = expression
                .head_symbol()
                .filter(|h| matches!(*h, "defmacro" | "defsyntax" | "defproc"))
            {
                let form_static: &'static str = match form {
                    "defmacro" => "defmacro",
                    "defsyntax" => "defsyntax",
                    _ => "defproc",
                };
                let parsed = match form_static {
                    "defmacro" => self.parse_macro(expression, false),
                    "defsyntax" => self.parse_syntax(expression),
                    _ => self.parse_proc(expression),
                };
                if let Some((name, mut macro_def)) = parsed {
                    macro_def.def_module = self.home_module.clone();
                    macro_def.def_name = name.clone();
                    let cur_mod = self.home_module.clone().unwrap_or_default();
                    if let Some(items) = expression.as_list() {
                        let name_index = if items.get(1).is_some_and(|e| e.is_symbol("pub")) {
                            2
                        } else {
                            1
                        };
                        if let Some(name_expr) = items.get(name_index) {
                            let rec = MacroDefRecord {
                                name: name.clone(),
                                module: cur_mod.clone(),
                                form: form_static,
                                public: macro_def.public,
                                span: expression.span,
                                name_span: name_expr.span,
                            };
                            if form_static == "defsyntax" {
                                for rule_expr in items.iter().skip(name_index + 2) {
                                    if let Some(pair) = rule_expr.as_list()
                                        && let Some(pat_items) =
                                            pair.first().and_then(Expr::as_list)
                                        && let Some(head_expr) = pat_items.first()
                                        && head_expr.is_symbol(&name)
                                    {
                                        self.macro_refs.push(MacroRefRecord {
                                            target_name: name.clone(),
                                            target_module: cur_mod.clone(),
                                            span: head_expr.span,
                                            module: cur_mod.clone(),
                                        });
                                    }
                                }
                            } else if form_static == "defproc"
                                && let Some(proc_def) = &macro_def.proc_macro
                            {
                                let mut params = proc_def.fixed_params.clone();
                                if let Some(rest) = &proc_def.rest_param {
                                    params.push(rest.clone());
                                }
                                proc_bodies.push((rec.clone(), proc_def.body.clone(), params));
                            }
                            self.macro_defs.push(rec);
                        }
                    }
                    if let Some(home) = &self.home_module {
                        self.macros
                            .insert(format!("{}/{}", home, name), macro_def.clone());
                    }
                    self.macros.insert(name, macro_def);
                }
            } else {
                output.push(self.expand_expr(expression, 0));
            }
        }
        let cur_mod = self.home_module.clone().unwrap_or_default();
        for (_rec, body, params) in proc_bodies {
            let shadowed: std::collections::HashSet<String> = params.into_iter().collect();
            collect_proc_macro_refs(
                &body,
                &self.macros,
                &cur_mod,
                &shadowed,
                &mut self.macro_refs,
            );
        }
        self.macro_refs.sort_by_key(|r| {
            (
                r.module.clone(),
                r.span.start,
                r.span.end,
                r.target_module.clone(),
                r.target_name.clone(),
            )
        });
        self.macro_refs.dedup_by_key(|r| {
            (
                r.module.clone(),
                r.span.start,
                r.span.end,
                r.target_module.clone(),
                r.target_name.clone(),
            )
        });
        ExpandOutput {
            expressions: output,
            diagnostics: self.diagnostics,
            macro_defs: self.macro_defs,
            macro_refs: self.macro_refs,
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
                .help("core forms are stable extension points and cannot be shadowed"),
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
            name.clone(),
            MacroDef {
                clauses,
                syntax_rules: Vec::new(),
                proc_macro: None,
                public,
                def_module: None,
                def_name: name,
                pub_exports: std::collections::HashSet::new(),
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
                .help("core forms are stable extension points and cannot be shadowed"),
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
            name.clone(),
            MacroDef {
                clauses: Vec::new(),
                syntax_rules,
                proc_macro: None,
                public,
                def_module: None,
                def_name: name,
                pub_exports: std::collections::HashSet::new(),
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
                .help("core forms are stable extension points and cannot be shadowed"),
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
            name.clone(),
            MacroDef {
                clauses: Vec::new(),
                syntax_rules: Vec::new(),
                proc_macro: Some(ProcMacro {
                    fixed_params,
                    rest_param,
                    body,
                }),
                public,
                def_module: None,
                def_name: name,
                pub_exports: std::collections::HashSet::new(),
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
            if !macro_def.internal && !macro_def.def_name.is_empty() {
                self.macro_refs.push(MacroRefRecord {
                    target_name: macro_def.def_name.clone(),
                    target_module: macro_def.def_module.clone().unwrap_or_default(),
                    span: items[0].span,
                    module: self.home_module.clone().unwrap_or_default(),
                });
            }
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
                let mut hygienized_template =
                    hygienize_template_except(&rule.template, hygiene_id, &rule.pat_vars);
                if let Some(def_mod) = macro_def.def_module.as_deref()
                    && self.home_module.as_deref() != Some(def_mod)
                    && !macro_def.pub_exports.is_empty()
                {
                    hygienized_template = qualify_template_pub_refs(
                        &hygienized_template,
                        def_mod,
                        &macro_def.pub_exports,
                        &rule.pat_vars,
                    );
                }
                expand_syn_template(&hygienized_template, &bindings, &mut self.diagnostics)
            } else {
                let Some((clause, bindings)) =
                    self.bind_macro_args(&macro_def, args, expression.span)
                else {
                    return expression.clone();
                };
                self.hygiene_counter += 1;
                let hygiene_id = self.hygiene_counter;
                let mut hygienized_template = hygienize_template(&clause.template, hygiene_id);
                if let Some(def_mod) = macro_def.def_module.as_deref()
                    && self.home_module.as_deref() != Some(def_mod)
                    && !macro_def.pub_exports.is_empty()
                {
                    let mut skip = std::collections::HashSet::new();
                    skip.extend(clause.fixed_params.iter().cloned());
                    if let Some(rest) = &clause.rest_param {
                        skip.insert(rest.clone());
                    }
                    hygienized_template = qualify_template_pub_refs(
                        &hygienized_template,
                        def_mod,
                        &macro_def.pub_exports,
                        &skip,
                    );
                }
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

#[path = "expand_proc.rs"]
mod expand_proc;
use self::expand_proc::eval_proc_expr;

fn collect_proc_macro_refs(
    expr: &Expr,
    macros: &HashMap<String, MacroDef>,
    cur_mod: &str,
    shadowed: &std::collections::HashSet<String>,
    out: &mut Vec<MacroRefRecord>,
) {
    let Some(items) = expr.as_list() else {
        return;
    };
    let Some(head) = items.first().and_then(Expr::as_symbol) else {
        for item in items {
            collect_proc_macro_refs(item, macros, cur_mod, shadowed, out);
        }
        return;
    };
    match head {
        "quote" => {}
        "quasiquote" => {
            if let Some(tpl) = items.get(1) {
                collect_proc_quasiquote_refs(tpl, macros, cur_mod, shadowed, out);
            }
        }
        "let" => {
            let mut inner = shadowed.clone();
            if let Some(bindings) = items.get(1).and_then(Expr::as_list) {
                for b in bindings {
                    if let Some(pair) = b.as_list()
                        && pair.len() == 2
                    {
                        collect_proc_macro_refs(&pair[1], macros, cur_mod, &inner, out);
                        if let Some(sym) = pair[0].as_symbol() {
                            inner.insert(sym.to_owned());
                        }
                    }
                }
            }
            for body in items.iter().skip(2) {
                collect_proc_macro_refs(body, macros, cur_mod, &inner, out);
            }
        }
        _ => {
            if !shadowed.contains(head)
                && let Some(def) = macros.get(head)
                && def.proc_macro.is_some()
                && !def.internal
                && !def.def_name.is_empty()
            {
                out.push(MacroRefRecord {
                    target_name: def.def_name.clone(),
                    target_module: def.def_module.clone().unwrap_or_default(),
                    span: items[0].span,
                    module: cur_mod.to_owned(),
                });
            }
            for arg in &items[1..] {
                collect_proc_macro_refs(arg, macros, cur_mod, shadowed, out);
            }
        }
    }
}

fn collect_proc_quasiquote_refs(
    expr: &Expr,
    macros: &HashMap<String, MacroDef>,
    cur_mod: &str,
    shadowed: &std::collections::HashSet<String>,
    out: &mut Vec<MacroRefRecord>,
) {
    let Some(items) = expr.as_list() else {
        return;
    };
    if matches!(
        items.first().and_then(Expr::as_symbol),
        Some("unquote" | "unquote-splicing")
    ) {
        if let Some(inner) = items.get(1) {
            collect_proc_macro_refs(inner, macros, cur_mod, shadowed, out);
        }
        return;
    }
    for item in items {
        collect_proc_quasiquote_refs(item, macros, cur_mod, shadowed, out);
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

fn qualify_template_pub_refs(
    expr: &Expr,
    def_module: &str,
    pub_exports: &std::collections::HashSet<String>,
    skip: &std::collections::HashSet<String>,
) -> Expr {
    match &expr.kind {
        ExprKind::Symbol(sym) => {
            if !sym.contains('/')
                && !sym.starts_with("__lust_")
                && !skip.contains(sym)
                && !is_reserved_form(sym)
                && pub_exports.contains(sym)
            {
                let mut out = Expr::new(ExprKind::Symbol(format!("{def_module}/{sym}")), expr.span);
                out.provenance = expr.provenance.clone();
                out
            } else {
                expr.clone()
            }
        }
        ExprKind::List(items) => {
            let head = items.first().and_then(Expr::as_symbol);
            if matches!(head, Some("quote" | "unquote" | "unquote-splicing")) {
                return expr.clone();
            }
            let out_items: Vec<Expr> = match head {
                Some("field") if items.len() == 3 => vec![
                    items[0].clone(),
                    qualify_template_pub_refs(&items[1], def_module, pub_exports, skip),
                    items[2].clone(),
                ],
                Some("make") if items.len() >= 2 => {
                    let mut out = Vec::with_capacity(items.len());
                    out.push(items[0].clone());
                    out.push(qualify_template_pub_refs(
                        &items[1],
                        def_module,
                        pub_exports,
                        skip,
                    ));
                    for arg in &items[2..] {
                        if let ExprKind::List(pair) = &arg.kind
                            && pair.len() == 2
                        {
                            let mut p = Expr::new(
                                ExprKind::List(vec![
                                    pair[0].clone(),
                                    qualify_template_pub_refs(
                                        &pair[1],
                                        def_module,
                                        pub_exports,
                                        skip,
                                    ),
                                ]),
                                arg.span,
                            );
                            p.provenance = arg.provenance.clone();
                            out.push(p);
                        } else {
                            out.push(qualify_template_pub_refs(
                                arg,
                                def_module,
                                pub_exports,
                                skip,
                            ));
                        }
                    }
                    out
                }
                _ => items
                    .iter()
                    .map(|item| qualify_template_pub_refs(item, def_module, pub_exports, skip))
                    .collect(),
            };
            let mut rebuilt = Expr::new(ExprKind::List(out_items), expr.span);
            rebuilt.provenance = expr.provenance.clone();
            rebuilt
        }
        _ => expr.clone(),
    }
}

#[cfg(test)]
#[path = "expand_tests.rs"]
mod tests;

#[path = "expand_syntax.rs"]
mod expand_syntax;
use self::expand_syntax::*;
