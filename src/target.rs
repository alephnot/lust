//! Target triple specification, availability probing, and `cfg` / `cfg-if`
//! conditional compilation evaluation.

use crate::ast::{Expr, ExprKind};
use crate::diagnostic::Diagnostic;
use std::collections::HashMap;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetSpec {
    /// Explicit `--target` triple passed by the user or manifest; `None` means host.
    pub triple: Option<String>,
    pub arch: String,
    pub vendor: String,
    pub os: String,
    pub env: String,
    pub family: String,
    pub pointer_width: u16,
    pub is_wasm: bool,
}

impl Default for TargetSpec {
    fn default() -> Self {
        Self::host()
    }
}

impl TargetSpec {
    pub fn host() -> Self {
        let arch = std::env::consts::ARCH.to_owned();
        let os = std::env::consts::OS.to_owned();
        let family = std::env::consts::FAMILY.to_owned();
        let pointer_width = if cfg!(target_pointer_width = "64") {
            64
        } else {
            32
        };
        let is_wasm = arch == "wasm32" || arch == "wasm64";
        Self {
            triple: None,
            arch,
            vendor: "unknown".to_owned(),
            os,
            env: String::new(),
            family,
            pointer_width,
            is_wasm,
        }
    }

    pub fn from_triple(triple: &str) -> Result<Self, Diagnostic> {
        let trimmed = triple.trim();
        if trimmed.is_empty()
            || !trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            return Err(Diagnostic::error(
                "LST6022",
                format!("invalid target triple '{}'", triple),
                None,
            )
            .help("pass a valid rustc target triple such as wasm32-unknown-unknown"));
        }
        let parts: Vec<&str> = trimmed.split('-').collect();
        if parts.len() < 2 {
            return Err(Diagnostic::error(
                "LST6022",
                format!(
                    "malformed target triple '{}' (expected arch-vendor-os[-env])",
                    trimmed
                ),
                None,
            )
            .help(
                "examples: wasm32-unknown-unknown, x86_64-unknown-linux-gnu, aarch64-apple-darwin",
            ));
        }
        let arch = parts[0].to_owned();
        let (vendor, os, env) = match parts.len() {
            2 => ("unknown".to_owned(), parts[1].to_owned(), String::new()),
            3 => (parts[1].to_owned(), parts[2].to_owned(), String::new()),
            _ => (
                parts[1].to_owned(),
                parts[2].to_owned(),
                parts[3..].join("-"),
            ),
        };
        let is_wasm = arch == "wasm32" || arch == "wasm64" || os == "emscripten" || os == "wasi";
        let family = if is_wasm {
            "wasm".to_owned()
        } else if os == "windows" {
            "windows".to_owned()
        } else if matches!(os.as_str(), "none" | "uefi") {
            "none".to_owned()
        } else {
            "unix".to_owned()
        };
        let pointer_width = if matches!(
            arch.as_str(),
            "x86_64" | "aarch64" | "riscv64gc" | "riscv64" | "wasm64" | "powerpc64" | "s390x"
        ) {
            64
        } else {
            32
        };
        Ok(Self {
            triple: Some(trimmed.to_owned()),
            arch,
            vendor,
            os,
            env,
            family,
            pointer_width,
            is_wasm,
        })
    }

    pub fn from_opt(triple: Option<&str>) -> Result<Self, Diagnostic> {
        match triple {
            Some(t) => Self::from_triple(t),
            None => Ok(Self::host()),
        }
    }

    pub fn effective_triple(&self) -> Option<&str> {
        self.triple.as_deref()
    }

    pub fn cache_tag(&self) -> &str {
        self.triple.as_deref().unwrap_or("host")
    }

    pub fn is_wasm_target(&self) -> bool {
        self.is_wasm
    }

    /// Verify that `rustc` has stdlib artifacts installed for an explicit target triple.
    pub fn ensure_installed(&self) -> Result<(), Diagnostic> {
        let Some(triple) = self.triple.as_deref() else {
            return Ok(());
        };
        if is_target_libdir_present(triple) {
            return Ok(());
        }
        Err(Diagnostic::error(
            "LST6022",
            format!("rustc target '{}' is not installed", triple),
            None,
        )
        .help(format!("install it with: rustup target add {}", triple)))
    }
}

fn is_target_libdir_present(triple: &str) -> bool {
    static CACHE: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock()
        && let Some(&present) = map.get(triple)
    {
        return present;
    }
    let present = Command::new("rustc")
        .args(["--print", "target-libdir", "--target", triple])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| {
            let dir = std::path::Path::new(s.trim());
            dir.is_dir()
                && std::fs::read_dir(dir)
                    .map(|mut entries| entries.next().is_some())
                    .unwrap_or(false)
        })
        .unwrap_or(false);
    // Cache successful probes forever, but never cache a miss: a long-lived
    // LSP/MCP session should notice immediately after the user runs
    // `rustup target add` instead of requiring a server restart.
    if present && let Ok(mut map) = cache.lock() {
        map.insert(triple.to_owned(), present);
    }
    present
}

/// How generated Rust is hosted when the effective target is a browser
/// (`wasm32-unknown-unknown`). `Native` is every non-browser target and the
/// single-file/check/test default; `Raw` emits a plain cdylib with
/// `#[link(wasm_import_module)]` host imports; `Bindgen` emits
/// `wasm-bindgen` attributes for the `--web` JS glue path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrowserAbi {
    #[default]
    Native,
    Raw,
    Bindgen,
}

impl BrowserAbi {
    pub fn is_browser(self) -> bool {
        !matches!(self, BrowserAbi::Native)
    }
}

/// Resolve the browser ABI for an effective target plus the merged `[crates]`
/// dependency names: wasm32-unknown-unknown without `wasm-bindgen` uses the
/// raw ABI; a manifest that pulls `wasm-bindgen` in selects the bindgen ABI.
pub fn browser_abi_for(
    target: &TargetSpec,
    crates: impl IntoIterator<Item = impl AsRef<str>>,
) -> BrowserAbi {
    if target.effective_triple() != Some("wasm32-unknown-unknown") {
        return BrowserAbi::Native;
    }
    if crates
        .into_iter()
        .any(|name| name.as_ref() == "wasm-bindgen")
    {
        BrowserAbi::Bindgen
    } else {
        BrowserAbi::Raw
    }
}

/// Resolve the effective build profile: an explicit `--release` or the
/// manifest's `release = true` selects release unless `--dev` suppresses it.
/// `--dev` never cancels an explicit `--release` flag on the same invocation;
/// the CLI marks the two conflicting so that case cannot arise here.
pub fn resolve_effective_release(
    release_override: bool,
    dev_override: bool,
    manifest_release: bool,
) -> bool {
    (release_override || manifest_release) && !dev_override
}

#[derive(Clone, Debug, Default)]
pub struct CfgContext {
    pub target: TargetSpec,
    pub release: bool,
}

impl CfgContext {
    pub fn new(target: TargetSpec, release: bool) -> Self {
        Self { target, release }
    }

    pub fn eval(&self, expr: &Expr) -> Result<bool, String> {
        match &expr.kind {
            ExprKind::Symbol(sym) => match sym.as_str() {
                "wasm" => Ok(self.target.is_wasm),
                "native" => Ok(!self.target.is_wasm),
                "unix" => Ok(self.target.family == "unix"),
                "windows" => Ok(self.target.family == "windows"),
                "debug" => Ok(!self.release),
                "release" => Ok(self.release),
                "true" => Ok(true),
                "false" => Ok(false),
                other => Err(format!(
                    "unknown cfg flag '{}' (expected wasm, native, unix, windows, debug, release, or a predicate list)",
                    other
                )),
            },
            ExprKind::List(items) => {
                let Some(head) = items.first().and_then(Expr::as_symbol) else {
                    return Err("cfg predicate list must start with a symbol".to_owned());
                };
                match head {
                    "not" => {
                        if items.len() != 2 {
                            return Err("cfg 'not' expects exactly 1 predicate".to_owned());
                        }
                        Ok(!self.eval(&items[1])?)
                    }
                    "all" | "and" => {
                        for item in &items[1..] {
                            if !self.eval(item)? {
                                return Ok(false);
                            }
                        }
                        Ok(true)
                    }
                    "any" | "or" => {
                        for item in &items[1..] {
                            if self.eval(item)? {
                                return Ok(true);
                            }
                        }
                        Ok(false)
                    }
                    "target-arch" => Ok(self.target.arch == expect_cfg_string(head, items)?),
                    "target-os" => Ok(self.target.os == expect_cfg_string(head, items)?),
                    "target-family" => Ok(self.target.family == expect_cfg_string(head, items)?),
                    "target-env" => Ok(self.target.env == expect_cfg_string(head, items)?),
                    "target-vendor" => Ok(self.target.vendor == expect_cfg_string(head, items)?),
                    "target-pointer-width" => {
                        let expected = expect_cfg_string(head, items)?;
                        Ok(self.target.pointer_width.to_string() == expected)
                    }
                    "wasm" if items.len() == 1 => Ok(self.target.is_wasm),
                    "native" if items.len() == 1 => Ok(!self.target.is_wasm),
                    "debug" if items.len() == 1 => Ok(!self.release),
                    "release" if items.len() == 1 => Ok(self.release),
                    other => Err(format!("unknown cfg predicate '{}'", other)),
                }
            }
            _ => Err("cfg predicate must be a symbol or predicate list".to_owned()),
        }
    }
}

fn expect_cfg_string(head: &str, items: &[Expr]) -> Result<String, String> {
    if items.len() != 2 {
        return Err(format!("cfg '{}' expects exactly 1 string argument", head));
    }
    match &items[1].kind {
        ExprKind::String(s) => Ok(s.clone()),
        ExprKind::Symbol(s) => Ok(s.clone()),
        ExprKind::Integer(n) => Ok(n.clone()),
        _ => Err(format!("cfg '{}' argument must be a string literal", head)),
    }
}

/// Evaluate `(cfg pred form ...)` and `(cfg-if (pred form ...) ... (else form ...))`
/// forms at top level (and recursively inside matched branches). Non-matching
/// branches are stripped before module discovery and macro expansion so
/// target-specific `(mod ...)` declarations never try to load inactive files.
pub fn filter_cfg_forms(expressions: &[Expr], cfg: &CfgContext) -> (Vec<Expr>, Vec<Diagnostic>) {
    let mut out = Vec::with_capacity(expressions.len());
    let mut diagnostics = Vec::new();
    for expr in expressions {
        filter_cfg_into(expr, cfg, &mut out, &mut diagnostics);
    }
    (out, diagnostics)
}

fn filter_cfg_into(
    expr: &Expr,
    cfg: &CfgContext,
    out: &mut Vec<Expr>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(items) = expr.as_list() else {
        out.push(expr.clone());
        return;
    };
    match items.first().and_then(Expr::as_symbol) {
        Some("cfg") => {
            if items.len() < 2 {
                diagnostics.push(
                    Diagnostic::error(
                        "LST6023",
                        "cfg requires a predicate followed by zero or more forms",
                        Some(expr.span),
                    )
                    .expected("(cfg (target-arch \"wasm32\") form ...)"),
                );
                return;
            }
            match cfg.eval(&items[1]) {
                Ok(true) => {
                    for body in &items[2..] {
                        filter_cfg_into(body, cfg, out, diagnostics);
                    }
                }
                Ok(false) => {}
                Err(msg) => {
                    diagnostics.push(Diagnostic::error("LST6023", msg, Some(items[1].span)))
                }
            }
        }
        Some("cfg-if") => {
            if items.len() < 2 {
                diagnostics.push(
                    Diagnostic::error(
                        "LST6023",
                        "cfg-if requires at least one (predicate form ...) branch",
                        Some(expr.span),
                    )
                    .expected("(cfg-if ((target-arch \"wasm32\") form ...) (else form ...))"),
                );
                return;
            }
            for branch in &items[1..] {
                let Some(branch_items) = branch.as_list() else {
                    diagnostics.push(Diagnostic::error(
                        "LST6023",
                        "cfg-if branch must be a list starting with a predicate or 'else'",
                        Some(branch.span),
                    ));
                    return;
                };
                if branch_items.is_empty() {
                    diagnostics.push(Diagnostic::error(
                        "LST6023",
                        "cfg-if branch cannot be empty",
                        Some(branch.span),
                    ));
                    return;
                }
                if branch_items[0].as_symbol() == Some("else") {
                    for body in &branch_items[1..] {
                        filter_cfg_into(body, cfg, out, diagnostics);
                    }
                    return;
                }
                match cfg.eval(&branch_items[0]) {
                    Ok(true) => {
                        for body in &branch_items[1..] {
                            filter_cfg_into(body, cfg, out, diagnostics);
                        }
                        return;
                    }
                    Ok(false) => continue,
                    Err(msg) => {
                        diagnostics.push(Diagnostic::error(
                            "LST6023",
                            msg,
                            Some(branch_items[0].span),
                        ));
                        return;
                    }
                }
            }
        }
        _ => out.push(expr.clone()),
    }
}

/// Rewrite expression-level `(cfg ...)` and `(cfg-if ...)` forms anywhere inside
/// a syntax tree (called after/during expansion so target branches work inside
/// functions, `let` bindings, and structs as well as at top level).
pub fn eval_cfg_in_expr(expr: &Expr, cfg: &CfgContext, diagnostics: &mut Vec<Diagnostic>) -> Expr {
    let Some(items) = expr.as_list() else {
        return expr.clone();
    };
    let head = items.first().and_then(Expr::as_symbol);
    if matches!(head, Some("cfg" | "cfg-if")) {
        let mut matched = Vec::new();
        filter_cfg_into(expr, cfg, &mut matched, diagnostics);
        let rewritten: Vec<Expr> = matched
            .iter()
            .map(|e| eval_cfg_in_expr(e, cfg, diagnostics))
            .collect();
        return match rewritten.len() {
            0 => Expr::new(ExprKind::Symbol("pass".to_owned()), expr.span),
            1 => rewritten.into_iter().next().unwrap(),
            _ => {
                let mut do_items = Vec::with_capacity(rewritten.len() + 1);
                do_items.push(Expr::new(ExprKind::Symbol("do".to_owned()), expr.span));
                do_items.extend(rewritten);
                Expr::new(ExprKind::List(do_items), expr.span)
            }
        };
    }
    if matches!(head, Some("quote")) {
        return expr.clone();
    }
    let children: Vec<Expr> = items
        .iter()
        .map(|child| eval_cfg_in_expr(child, cfg, diagnostics))
        .collect();
    let mut result = Expr::new(ExprKind::List(children), expr.span);
    result.provenance = expr.provenance.clone();
    result
}
