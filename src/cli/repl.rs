use lust::backend::rustc_check_or_build_with_externs;
use lust::diagnostic::{Diagnostic, SCHEMA_VERSION, Severity};
use lust::format::format_program;
use lust::parser::parse_source;
use lust::pipeline::{compile_project_path_with_overlay, compile_source};
use lust::source::SourceFile;
use lust::typed::{TypedExpr, TypedExprKind};
use lust::types::Type;
use serde_json::json;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

struct ReplSession {
    defs: Vec<String>,
    base_dir: Option<PathBuf>,
    tempdir: tempfile::TempDir,
    json_mode: bool,
    history: Vec<String>,
    history_path: Option<PathBuf>,
}

fn default_history_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("LUST_REPL_HISTORY")
        && !explicit.is_empty()
    {
        return Some(PathBuf::from(explicit));
    }
    if let Ok(xdg) = std::env::var("XDG_STATE_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("lust").join("repl_history"));
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".lust_history"))
}

impl ReplSession {
    fn new(json_mode: bool) -> io::Result<Self> {
        let history_path = default_history_path();
        let history = history_path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|raw| {
                raw.lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            defs: Vec::new(),
            base_dir: None,
            tempdir: tempfile::tempdir()?,
            json_mode,
            history,
            history_path,
        })
    }

    fn record_history(&mut self, entry: &str) {
        let trimmed = entry.trim();
        if trimmed.is_empty() || matches!(trimmed, ":quit" | ":q") {
            return;
        }
        if self.history.last().map(String::as_str) != Some(trimmed) {
            self.history.push(trimmed.to_owned());
            if self.history.len() > 1000 {
                let drop_count = self.history.len() - 1000;
                self.history.drain(..drop_count);
            }
        }
    }

    fn save_history(&self) {
        let Some(path) = &self.history_path else {
            return;
        };
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut payload = self.history.join("\n");
        if !payload.is_empty() {
            payload.push('\n');
        }
        let _ = lust::fsutil::write_file_atomic(path, payload.as_bytes());
    }

    fn source_with(&self, extra: &[&str]) -> String {
        let mut out = String::new();
        for def in &self.defs {
            out.push_str(def);
            out.push('\n');
        }
        for item in extra {
            out.push_str(item);
            out.push('\n');
        }
        out
    }

    fn compile_candidate(&self, text: &str) -> lust::pipeline::CompileResult {
        if let Some(dir) = &self.base_dir {
            let path = dir.join("__lust_repl__.lust");
            compile_project_path_with_overlay(&path, Some((&path, text)))
        } else {
            compile_source("__lust_repl__.lust", text)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_result(
        &self,
        kind: &str,
        ok: bool,
        ty: Option<&str>,
        stdout: Option<&str>,
        stderr: Option<&str>,
        diagnostics: &[Diagnostic],
        message: Option<&str>,
    ) {
        if self.json_mode {
            let diag_json: Vec<_> = diagnostics
                .iter()
                .map(|d| {
                    json!({
                        "code": d.code,
                        "severity": match d.severity {
                            Severity::Error => "error",
                            Severity::Warning => "warning",
                            Severity::Note => "note",
                        },
                        "message": d.message,
                    })
                })
                .collect();
            let payload = json!({
                "schemaVersion": SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "repl",
                "kind": kind,
                "ok": ok,
                "type": ty,
                "stdout": stdout,
                "stderr": stderr,
                "message": message,
                "diagnostics": diag_json,
            });
            println!("{}", payload);
            let _ = io::stdout().flush();
            return;
        }
        if !ok {
            if let Some(msg) = message {
                eprintln!("error: {}", msg);
            }
            for d in diagnostics {
                eprintln!(
                    "{}[{}]: {}",
                    match d.severity {
                        Severity::Error => "error",
                        Severity::Warning => "warning",
                        Severity::Note => "note",
                    },
                    d.code,
                    d.message
                );
            }
            return;
        }
        if let Some(out) = stdout
            && !out.is_empty()
        {
            print!("{}", out);
        }
        if let Some(msg) = message {
            println!("{}", msg);
        }
    }

    fn is_top_level_form(form: &str) -> Option<(String, String)> {
        let parsed = parse_source(&SourceFile::new("<repl>", form.to_owned()));
        let expr = parsed.expressions.first()?;
        let items = expr.as_list()?;
        let head = items.first()?.as_symbol()?;
        if !matches!(
            head,
            "defn"
                | "defextern"
                | "defopaque"
                | "defasync"
                | "defexport"
                | "defstruct"
                | "defenum"
                | "deftrait"
                | "impl"
                | "defmacro"
                | "defsyntax"
                | "defproc"
                | "defgen"
                | "mod"
                | "deftest"
        ) {
            return None;
        }
        let name_idx = if items.get(1).is_some_and(|e| e.is_symbol("pub")) {
            2
        } else {
            1
        };
        let name = items
            .get(name_idx)
            .and_then(|e| {
                e.as_symbol().map(str::to_owned).or_else(|| {
                    e.as_list()
                        .and_then(|l| l.first()?.as_symbol().map(str::to_owned))
                })
            })
            .unwrap_or_default();
        Some((head.to_owned(), name))
    }

    fn is_main_defn(form: &str) -> bool {
        Self::is_top_level_form(form).is_some_and(|(head, name)| head == "defn" && name == "main")
    }

    fn eval_definition(&mut self, form: &str, head: &str, name: &str) {
        let candidate = self.source_with(&[form]);
        let mut res = self.compile_candidate(&candidate);
        if !res.has_errors()
            && let Some(rust) = &res.rust
        {
            let generated = self
                .tempdir
                .path()
                .join(rust.safe_root_file_name("repl_check.rs"));
            if rust.write_to_root(&generated).is_ok()
                && let Ok(checked) = rustc_check_or_build_with_externs(
                    &generated,
                    rust,
                    None,
                    self.tempdir.path(),
                    false,
                    true,
                    &[],
                )
            {
                res.diagnostics.extend(checked.diagnostics);
            }
        }
        if res.has_errors() {
            self.emit_result(
                "definition",
                false,
                None,
                None,
                None,
                &res.diagnostics,
                None,
            );
            return;
        }
        self.defs.push(form.to_owned());
        self.emit_result(
            "definition",
            true,
            None,
            None,
            None,
            &[],
            Some(&format!("defined {} {}", head, name)),
        );
    }

    fn probe_expr_type(&self, expr_src: &str) -> Result<Type, Vec<Diagnostic>> {
        let probe = format!("(defn __lust_repl_probe () unit {} pass)", expr_src);
        let candidate = self.source_with(&[&probe]);
        let res = self.compile_candidate(&candidate);
        if res.has_errors() {
            return Err(res.diagnostics);
        }
        let Some(checked) = res.checked else {
            return Err(res.diagnostics);
        };
        let Some(func) = checked
            .program
            .functions
            .iter()
            .find(|f| f.name == "__lust_repl_probe")
        else {
            return Err(res.diagnostics);
        };
        let ty = match &func.body.kind {
            TypedExprKind::Do(items) => items
                .first()
                .map(|e: &TypedExpr| e.ty.clone())
                .unwrap_or(Type::Unit),
            _ => func.body.ty.clone(),
        };
        Ok(ty)
    }

    fn eval_expression(&self, expr_src: &str) {
        let ty = match self.probe_expr_type(expr_src) {
            Ok(ty) => ty,
            Err(diags) => {
                self.emit_result("expr", false, None, None, None, &diags, None);
                return;
            }
        };
        let ty_text = ty.to_string();
        let printable = !matches!(
            ty.strip_lifetimes(),
            Type::Unit
                | Type::Never
                | Type::Error
                | Type::Reader
                | Type::Writer
                | Type::Fn { .. }
                | Type::Thread(_)
        );
        let wrapper = if matches!(ty, Type::Unit | Type::Never | Type::Error) {
            format!("(defn main () unit {})", expr_src)
        } else if printable {
            format!(
                "(defn main () unit (let ((__lust_repl_val {} {})) (println __lust_repl_val)))",
                ty_text, expr_src
            )
        } else {
            format!(
                "(defn main () unit (let ((_lust_repl_val {} {})) pass))",
                ty_text, expr_src
            )
        };
        let candidate = self.source_with(&[&wrapper]);
        let mut res = self.compile_candidate(&candidate);
        if res.has_errors() {
            self.emit_result(
                "expr",
                false,
                Some(&ty_text),
                None,
                None,
                &res.diagnostics,
                None,
            );
            return;
        }
        let Some(rust) = &res.rust else {
            return;
        };
        let generated = self
            .tempdir
            .path()
            .join(rust.safe_root_file_name("repl_main.rs"));
        if let Err(err) = rust.write_to_root(&generated) {
            self.emit_result(
                "expr",
                false,
                Some(&ty_text),
                None,
                None,
                &[],
                Some(&err.to_string()),
            );
            return;
        }
        let binary = self.tempdir.path().join("repl_bin");
        let externs: Vec<(String, PathBuf)> = res
            .manifest
            .as_ref()
            .map(|m| {
                m.extern_crates
                    .iter()
                    .map(|c| (c.name.clone(), c.path.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let build = match rustc_check_or_build_with_externs(
            &generated,
            rust,
            Some(&binary),
            self.tempdir.path(),
            false,
            false,
            &externs,
        ) {
            Ok(b) => b,
            Err(err) => {
                self.emit_result(
                    "expr",
                    false,
                    Some(&ty_text),
                    None,
                    None,
                    &[],
                    Some(&err.to_string()),
                );
                return;
            }
        };
        if !build.success {
            res.diagnostics.extend(build.diagnostics);
            self.emit_result(
                "expr",
                false,
                Some(&ty_text),
                None,
                None,
                &res.diagnostics,
                None,
            );
            return;
        }
        match Command::new(&binary).output() {
            Ok(out) => {
                let stdout_str = String::from_utf8_lossy(&out.stdout).into_owned();
                let stderr_str = String::from_utf8_lossy(&out.stderr).into_owned();
                let ok = out.status.success();
                let summary = if ok && !matches!(ty, Type::Unit | Type::Never | Type::Error) {
                    if printable {
                        Some(format!("=> {} :: {}", stdout_str.trim_end(), ty_text))
                    } else {
                        Some(format!("=> <{}> :: {}", ty_text, ty_text))
                    }
                } else {
                    None
                };
                self.emit_result(
                    "expr",
                    ok,
                    Some(&ty_text),
                    if summary.is_some() {
                        None
                    } else {
                        Some(&stdout_str)
                    },
                    if stderr_str.is_empty() {
                        None
                    } else {
                        Some(&stderr_str)
                    },
                    &[],
                    summary.as_deref(),
                );
            }
            Err(err) => {
                self.emit_result(
                    "expr",
                    false,
                    Some(&ty_text),
                    None,
                    None,
                    &[],
                    Some(&err.to_string()),
                );
            }
        }
    }

    fn load_file(&mut self, path: &Path) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(err) => {
                self.emit_result(
                    "load",
                    false,
                    None,
                    None,
                    None,
                    &[],
                    Some(&format!("failed to read {}: {}", path.display(), err)),
                );
                return;
            }
        };
        let parsed = parse_source(&SourceFile::new(path.display().to_string(), text.clone()));
        if parsed
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
        {
            self.emit_result("load", false, None, None, None, &parsed.diagnostics, None);
            return;
        }
        let mut new_forms = Vec::new();
        let mut skipped_main = false;
        for expr in &parsed.expressions {
            let slice = text
                .get(expr.span.start..expr.span.end)
                .unwrap_or("")
                .trim()
                .to_owned();
            if slice.is_empty() {
                continue;
            }
            if Self::is_main_defn(&slice) {
                skipped_main = true;
                continue;
            }
            new_forms.push(slice);
        }
        let saved_defs = self.defs.clone();
        let saved_dir = self.base_dir.clone();
        self.base_dir = path.parent().map(|p| {
            if p.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                p.to_path_buf()
            }
        });
        let count = new_forms.len();
        self.defs.extend(new_forms);
        let candidate = self.source_with(&[]);
        let res = self.compile_candidate(&candidate);
        if res.has_errors() {
            self.defs = saved_defs;
            self.base_dir = saved_dir;
            self.emit_result("load", false, None, None, None, &res.diagnostics, None);
            return;
        }
        let note = if skipped_main {
            format!(
                "loaded {} definitions from {} (skipped main)",
                count,
                path.display()
            )
        } else {
            format!("loaded {} definitions from {}", count, path.display())
        };
        self.emit_result("load", true, None, None, None, &[], Some(&note));
    }

    fn handle_command(&mut self, line: &str) -> bool {
        let trimmed = line.trim();
        let (cmd, arg) = match trimmed.split_once(char::is_whitespace) {
            Some((c, rest)) => (c, rest.trim()),
            None => (trimmed, ""),
        };
        match cmd {
            ":quit" | ":q" => return false,
            ":help" | ":h" => {
                self.emit_result(
                    "help",
                    true,
                    None,
                    None,
                    None,
                    &[],
                    Some("commands: :load FILE, :type EXPR, :expand FORM, :rust EXPR, :effects [EXPR], :hints, :doc NAME, :history, :defs, :clear, :help, :quit"),
                );
            }
            ":history" => {
                let msg = if self.history.is_empty() {
                    "(empty history)".to_owned()
                } else {
                    self.history
                        .iter()
                        .enumerate()
                        .map(|(i, h)| format!("{}: {}", i + 1, h))
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                self.emit_result("history", true, None, None, None, &[], Some(&msg));
            }
            ":effects" => {
                let candidate = if arg.is_empty() {
                    self.source_with(&[])
                } else {
                    let probe = format!("(defn __lust_repl_eff () unit (do {} pass))", arg);
                    self.source_with(&[&probe])
                };
                let res = self.compile_candidate(&candidate);
                if res.has_errors() {
                    self.emit_result("effects", false, None, None, None, &res.diagnostics, None);
                } else if let Some(checked) = &res.checked {
                    let effs = lust::effects::infer_program_effects(&checked.program);
                    let msg = if !arg.is_empty() {
                        let bits = effs.get("__lust_repl_eff").copied().unwrap_or(0);
                        format!("[{}]", lust::effects::effect_labels(bits).join(", "))
                    } else {
                        let mut lines: Vec<String> = effs
                            .iter()
                            .filter(|(k, _)| !k.starts_with("trait:") && !k.starts_with("__lust_"))
                            .map(|(k, b)| {
                                format!("{}: [{}]", k, lust::effects::effect_labels(*b).join(", "))
                            })
                            .collect();
                        lines.sort();
                        if lines.is_empty() {
                            "(no functions)".to_owned()
                        } else {
                            lines.join("\n")
                        }
                    };
                    self.emit_result("effects", true, None, None, None, &[], Some(&msg));
                }
            }
            ":hints" => {
                let res = self.compile_candidate(&self.source_with(&[]));
                if res.has_errors() {
                    self.emit_result("hints", false, None, None, None, &res.diagnostics, None);
                } else if let Some(checked) = &res.checked {
                    let (hints, _) = lust::ownership::analyze_ownership(&checked.program);
                    let msg = if hints.is_empty() {
                        "(no ownership hints)".to_owned()
                    } else {
                        hints
                            .iter()
                            .map(|h| format!("[{}] {}: {}", h.kind, h.target, h.suggestion))
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    self.emit_result("hints", true, None, None, None, &[], Some(&msg));
                }
            }
            ":doc" => {
                if arg.is_empty() {
                    self.emit_result(
                        "doc",
                        false,
                        None,
                        None,
                        None,
                        &[],
                        Some("usage: :doc NAME"),
                    );
                } else {
                    let res = self.compile_candidate(&self.source_with(&[]));
                    let user_doc = res.checked.as_ref().and_then(|checked| {
                        let insp = lust::inspect::inspect_program(&checked.program);
                        let effs = lust::effects::infer_program_effects(&checked.program);
                        insp.definitions.iter().find(|d| d.name == arg).map(|d| {
                            let sig = d.signature.as_deref().unwrap_or("");
                            let eff = if d.kind == "function" {
                                let k = d.id.strip_prefix("function/").unwrap_or(&d.name);
                                effs.get(k)
                                    .map(|b| {
                                        format!(
                                            " [{}]",
                                            lust::effects::effect_labels(*b).join(", ")
                                        )
                                    })
                                    .unwrap_or_default()
                            } else {
                                String::new()
                            };
                            format!("({} {} {}){}", d.kind, d.name, sig, eff)
                        })
                    });
                    let guide = lust::guide::guide_json();
                    let guide_doc = user_doc.or_else(|| {
                        for section in ["grammar", "forms"] {
                            if let Some(val) = guide.get(section).and_then(|s| s.get(arg)) {
                                return Some(match val {
                                    serde_json::Value::String(s) => s.clone(),
                                    other => other.to_string(),
                                });
                            }
                        }
                        None
                    });
                    match guide_doc {
                        Some(msg) => {
                            self.emit_result("doc", true, None, None, None, &[], Some(&msg));
                        }
                        None => {
                            self.emit_result(
                                "doc",
                                false,
                                None,
                                None,
                                None,
                                &[],
                                Some(&format!("no documentation found for '{}'", arg)),
                            );
                        }
                    }
                }
            }
            ":defs" => {
                let list: Vec<String> = self
                    .defs
                    .iter()
                    .filter_map(|d| Self::is_top_level_form(d).map(|(h, n)| format!("{} {}", h, n)))
                    .collect();
                let msg = if list.is_empty() {
                    "(no definitions)".to_owned()
                } else {
                    list.join("\n")
                };
                self.emit_result("defs", true, None, None, None, &[], Some(&msg));
            }
            ":clear" | ":reset" => {
                self.defs.clear();
                self.base_dir = None;
                self.emit_result(
                    "clear",
                    true,
                    None,
                    None,
                    None,
                    &[],
                    Some("cleared session"),
                );
            }
            ":load" => {
                if arg.is_empty() {
                    self.emit_result(
                        "load",
                        false,
                        None,
                        None,
                        None,
                        &[],
                        Some("usage: :load FILE"),
                    );
                } else {
                    self.load_file(Path::new(arg));
                }
            }
            ":type" => {
                if arg.is_empty() {
                    self.emit_result(
                        "type",
                        false,
                        None,
                        None,
                        None,
                        &[],
                        Some("usage: :type EXPR"),
                    );
                } else {
                    match self.probe_expr_type(arg) {
                        Ok(ty) => {
                            let ty_s = ty.to_string();
                            self.emit_result(
                                "type",
                                true,
                                Some(&ty_s),
                                None,
                                None,
                                &[],
                                Some(&ty_s),
                            );
                        }
                        Err(diags) => {
                            self.emit_result("type", false, None, None, None, &diags, None);
                        }
                    }
                }
            }
            ":expand" => {
                if arg.is_empty() {
                    self.emit_result(
                        "expand",
                        false,
                        None,
                        None,
                        None,
                        &[],
                        Some("usage: :expand FORM"),
                    );
                } else {
                    let probe = format!("(defn __lust_repl_exp () unit (do {} pass))", arg);
                    let res = self.compile_candidate(&self.source_with(&[&probe]));
                    if res.has_errors() {
                        self.emit_result("expand", false, None, None, None, &res.diagnostics, None);
                    } else if let Some(last) = res.expanded.last() {
                        let expanded = format_program(std::slice::from_ref(last));
                        self.emit_result(
                            "expand",
                            true,
                            None,
                            None,
                            None,
                            &[],
                            Some(expanded.trim_end()),
                        );
                    }
                }
            }
            ":rust" => {
                if arg.is_empty() {
                    self.emit_result(
                        "rust",
                        false,
                        None,
                        None,
                        None,
                        &[],
                        Some("usage: :rust EXPR"),
                    );
                } else {
                    let probe = format!("(defn __lust_repl_exp () unit (do {} pass))", arg);
                    let res = self.compile_candidate(&self.source_with(&[&probe]));
                    if res.has_errors() {
                        self.emit_result("rust", false, None, None, None, &res.diagnostics, None);
                    } else if let Some(rust) = res.rust {
                        self.emit_result(
                            "rust",
                            true,
                            None,
                            None,
                            None,
                            &[],
                            Some(rust.code.trim_end()),
                        );
                    }
                }
            }
            other => {
                self.emit_result(
                    "command",
                    false,
                    None,
                    None,
                    None,
                    &[],
                    Some(&format!("unknown command '{}' (try :help)", other)),
                );
            }
        }
        true
    }

    fn eval_input(&mut self, input: &str) {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return;
        }
        let parsed = parse_source(&SourceFile::new("<repl>", trimmed.to_owned()));
        if parsed
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
        {
            self.emit_result("parse", false, None, None, None, &parsed.diagnostics, None);
            return;
        }
        for expr in &parsed.expressions {
            let slice = trimmed
                .get(expr.span.start..expr.span.end)
                .unwrap_or(trimmed)
                .trim();
            if slice.is_empty() {
                continue;
            }
            if let Some((head, name)) = Self::is_top_level_form(slice) {
                self.eval_definition(slice, &head, &name);
            } else {
                self.eval_expression(slice);
            }
        }
    }
}

fn form_delimiter_depth(text: &str) -> i32 {
    let mut depth = 0i32;
    let mut in_string = false;
    let mut in_comment = false;
    let mut escaped = false;
    for ch in text.chars() {
        if in_comment {
            if ch == '\n' {
                in_comment = false;
            }
            continue;
        }
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            ';' => in_comment = true,
            '"' => in_string = true,
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            _ => {}
        }
    }
    depth
}

pub fn repl_command(load: Option<&Path>, json_mode: bool) -> ExitCode {
    let mut session = match ReplSession::new(json_mode) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("error: failed to initialize REPL: {}", err);
            return ExitCode::FAILURE;
        }
    };
    let interactive = io::stdin().is_terminal() && !json_mode;
    if interactive {
        println!(
            "Lust v{} REPL — type :help for commands, :quit to exit",
            env!("CARGO_PKG_VERSION")
        );
    }
    if let Some(path) = load {
        session.load_file(path);
    }
    let stdin = io::stdin();
    let mut buffer = String::new();
    let mut line = String::new();
    loop {
        if interactive {
            print!(
                "{}",
                if buffer.is_empty() {
                    "lust> "
                } else {
                    "  ...> "
                }
            );
            let _ = io::stdout().flush();
        }
        line.clear();
        let read = match stdin.lock().read_line(&mut line) {
            Ok(n) => n,
            Err(err) => {
                eprintln!("error: {}", err);
                return ExitCode::FAILURE;
            }
        };
        if read == 0 {
            if !buffer.trim().is_empty() {
                session.eval_input(&buffer);
            }
            break;
        }
        if buffer.is_empty() && line.trim_start().starts_with(':') {
            session.record_history(&line);
            if !session.handle_command(&line) {
                break;
            }
            continue;
        }
        buffer.push_str(&line);
        if buffer.trim().is_empty() {
            buffer.clear();
            continue;
        }
        if form_delimiter_depth(&buffer) <= 0 {
            let input = std::mem::take(&mut buffer);
            session.record_history(&input);
            session.eval_input(&input);
        }
    }
    session.save_history();
    ExitCode::SUCCESS
}
