use crate::ast::escape_string;
use crate::diagnostic::ExpansionContext;
use crate::ident::{
    rust_module_file_name, rust_module_ident, rust_type_ident, rust_type_path, rust_value_ident,
    rust_value_path,
};
use crate::source::Span;
use crate::target::BrowserAbi;
use crate::typed::{
    BinaryOp, BuiltinOp, CaptureMode, CheckedFunction, CheckedParam, CheckedProgram,
    CheckedTypeParam, ExpansionIndices, ExportKind, ExternKind, LetrecCapture, TypedBinding,
    TypedExpr, TypedExprKind, TypedLetrecBinding, TypedPattern,
};
use crate::types::{RustLifetimeMode, Type};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

#[derive(Clone, Debug)]
pub struct GeneratedModule {
    pub name: String,
    pub file_name: String,
    pub code: String,
    pub segments: Vec<SourceSegment>,
    pub source_text: String,
}

pub struct RustOutput {
    pub code: String,
    pub segments: Vec<SourceSegment>,
    pub source_text: String,
    pub modules: Vec<GeneratedModule>,
    pub edition: String,
    pub embedded_assets: Vec<std::path::PathBuf>,
    /// Browser ABI the program was emitted for; `Native` for ordinary builds.
    pub browser_abi: BrowserAbi,
}

#[derive(Clone, Debug)]
pub struct SourceSegment {
    pub rust_start: usize,
    pub rust_end: usize,
    pub source_span: Span,
    /// Path of the module file this segment's surface code lives in.
    pub file: String,
    /// Macro expansion provenance for this segment's surface span,
    /// innermost first; empty for code written directly in the module.
    pub expansion_stack: Vec<ExpansionContext>,
}

fn map_segment_in_slice(segments: &[SourceSegment], byte: usize) -> Option<&SourceSegment> {
    segments
        .iter()
        .filter(|segment| segment.rust_start <= byte && byte <= segment.rust_end)
        .min_by_key(|segment| segment.rust_end.saturating_sub(segment.rust_start))
}

fn map_source_offset_in_slice(segments: &[SourceSegment], byte: usize) -> Option<usize> {
    let segment = map_segment_in_slice(segments, byte)?;
    if byte == segment.rust_start {
        return Some(segment.source_span.start);
    }
    if byte == segment.rust_end {
        return Some(segment.source_span.end);
    }
    let rust_width = segment.rust_end.saturating_sub(segment.rust_start).max(1);
    let source_width = segment.source_span.len();
    let ratio = (byte - segment.rust_start) as f64 / rust_width as f64;
    Some(segment.source_span.start + (ratio * source_width as f64).round() as usize)
}

impl RustOutput {
    pub fn map_byte(&self, byte: usize) -> Option<Span> {
        self.map_segment(byte).map(|segment| segment.source_span)
    }

    pub fn map_segment(&self, byte: usize) -> Option<&SourceSegment> {
        map_segment_in_slice(&self.segments, byte)
    }

    pub fn map_source_offset(&self, byte: usize) -> Option<usize> {
        map_source_offset_in_slice(&self.segments, byte)
    }

    pub fn map_edit_range(&self, start: usize, end: usize) -> Option<(usize, usize)> {
        let mapped_start = self.map_source_offset(start)?;
        let mapped_end = self.map_source_offset(end)?;
        Some((mapped_start.min(mapped_end), mapped_start.max(mapped_end)))
    }

    fn module_for_file(&self, file_name: &str, generated_root: &Path) -> Option<&GeneratedModule> {
        let span_path = Path::new(file_name);
        if span_path == generated_root {
            return None;
        }
        if let (Ok(a), Ok(b)) = (span_path.canonicalize(), generated_root.canonicalize())
            && a == b
        {
            return None;
        }
        self.modules
            .iter()
            .filter(|module| span_path.ends_with(&module.file_name))
            .max_by_key(|module| module.file_name.len())
    }

    pub fn map_segment_in(
        &self,
        file_name: &str,
        generated_root: &Path,
        byte: usize,
    ) -> Option<&SourceSegment> {
        let segments = match self.module_for_file(file_name, generated_root) {
            Some(module) => &module.segments,
            None => &self.segments,
        };
        map_segment_in_slice(segments, byte)
    }

    pub fn map_byte_in(&self, file_name: &str, generated_root: &Path, byte: usize) -> Option<Span> {
        self.map_segment_in(file_name, generated_root, byte)
            .map(|segment| segment.source_span)
    }

    pub fn map_edit_range_in(
        &self,
        file_name: &str,
        generated_root: &Path,
        start: usize,
        end: usize,
    ) -> Option<(usize, usize)> {
        let segments = match self.module_for_file(file_name, generated_root) {
            Some(module) => &module.segments,
            None => &self.segments,
        };
        let mapped_start = map_source_offset_in_slice(segments, start)?;
        let mapped_end = map_source_offset_in_slice(segments, end)?;
        Some((mapped_start.min(mapped_end), mapped_start.max(mapped_end)))
    }

    pub fn source_text_for_file(&self, file_name: &str, generated_root: &Path) -> &str {
        match self.module_for_file(file_name, generated_root) {
            Some(module) => &module.source_text,
            None => &self.source_text,
        }
    }

    /// Write the crate root to `root_path` and any non-root module `.rs` files
    /// beside it in the same directory so `rustc <root_path>` resolves `mod`
    /// declarations directly.
    pub fn write_to_root(&self, root_path: &Path) -> std::io::Result<()> {
        let dir = root_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        crate::fsutil::write_file_atomic(root_path, self.code.as_bytes())?;
        for module in &self.modules {
            let module_path = dir.join(&module.file_name);
            crate::fsutil::write_file_atomic(&module_path, module.code.as_bytes())?;
        }
        Ok(())
    }

    /// Choose a root filename that does not collide with any emitted module file
    /// in the same directory.
    pub fn safe_root_file_name<'a>(&self, preferred: &'a str) -> &'a str {
        if self.modules.iter().any(|m| m.file_name == preferred) {
            "__lust_root.rs"
        } else {
            preferred
        }
    }

    /// Build a versioned source-map JSON document mapping generated `.rs`
    /// coordinates (DWARF/PDB/panic frames) back to `.lust` files and lines.
    pub fn source_map_json(
        &self,
        root_file_name: &str,
        root_lust_file: &str,
        module_sources: &HashMap<String, String>,
    ) -> serde_json::Value {
        let build_entries = |rust_code: &str,
                             segments: &[SourceSegment],
                             fallback_file: &str,
                             fallback_text: &str| {
            let rust_sf = crate::source::SourceFile::new(root_file_name, rust_code.to_owned());
            // SourceFile construction scans the whole text; cache one per
            // distinct Lust file instead of rebuilding per segment.
            let mut lust_files: HashMap<String, crate::source::SourceFile> = HashMap::new();
            let mut out = Vec::with_capacity(segments.len());
            for seg in segments {
                let lust_file = if seg.file.is_empty() {
                    fallback_file
                } else {
                    seg.file.as_str()
                };
                let lust_text = module_sources
                    .get(lust_file)
                    .map(String::as_str)
                    .unwrap_or(fallback_text);
                let lust_sf = lust_files.entry(lust_file.to_owned()).or_insert_with(|| {
                    crate::source::SourceFile::new(lust_file, lust_text.to_owned())
                });
                let (rust_line, rust_col) = rust_sf.line_col(seg.rust_start);
                let (rust_end_line, rust_end_col) = rust_sf.line_col(seg.rust_end);
                let (lust_line, lust_col) = lust_sf.line_col(seg.source_span.start);
                let mut entry = serde_json::json!({
                    "rustStart": seg.rust_start,
                    "rustEnd": seg.rust_end,
                    "rustLine": rust_line,
                    "rustColumn": rust_col,
                    "rustEndLine": rust_end_line,
                    "rustEndColumn": rust_end_col,
                    "lustFile": lust_file,
                    "lustLine": lust_line,
                    "lustColumn": lust_col,
                    "startByte": seg.source_span.start,
                    "endByte": seg.source_span.end,
                });
                if !seg.expansion_stack.is_empty() {
                    let expansion_stack: Vec<serde_json::Value> = seg
                        .expansion_stack
                        .iter()
                        .map(|context| {
                            let (inv_line, inv_col) =
                                lust_sf.line_col(context.invocation_span.start);
                            let (inv_end_line, inv_end_col) =
                                lust_sf.line_col(context.invocation_span.end);
                            serde_json::json!({
                                "macro": context.macro_name,
                                "invocation": {
                                    "path": lust_file,
                                    "startByte": context.invocation_span.start,
                                    "endByte": context.invocation_span.end,
                                    "line": inv_line,
                                    "column": inv_col,
                                    "endLine": inv_end_line,
                                    "endColumn": inv_end_col,
                                }
                            })
                        })
                        .collect();
                    entry["expansionStack"] = serde_json::json!(expansion_stack);
                }
                out.push(entry);
            }
            out
        };
        let mut rust_files = serde_json::Map::new();
        rust_files.insert(
            root_file_name.to_owned(),
            serde_json::json!({
                "segments": build_entries(&self.code, &self.segments, root_lust_file, &self.source_text)
            }),
        );
        for module in &self.modules {
            rust_files.insert(
                module.file_name.clone(),
                serde_json::json!({
                    "segments": build_entries(&module.code, &module.segments, &module.name, &module.source_text)
                }),
            );
        }
        serde_json::json!({
            "schemaVersion": crate::diagnostic::SCHEMA_VERSION,
            "rootFile": root_file_name,
            "lustRoot": root_lust_file,
            "rustFiles": rust_files,
        })
    }
}

/// Remap any `file.rs:LINE:COL` or `file.rs:LINE` panic/DWARF/PDB frame
/// references inside `trace` back to `.lust` coordinates using `source_map`.
pub fn remap_trace_text(
    source_map: &serde_json::Value,
    trace: &str,
) -> (String, Vec<serde_json::Value>) {
    let Some(rust_files) = source_map.get("rustFiles").and_then(|v| v.as_object()) else {
        return (trace.to_owned(), Vec::new());
    };
    let lookup_segment =
        |file_token: &str, line: u64, col: Option<u64>| -> Option<&serde_json::Value> {
            let base = Path::new(file_token)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(file_token);
            let segs = rust_files
                .iter()
                .find(|(k, _)| {
                    k.as_str() == file_token
                        || Path::new(k.as_str()).file_name().and_then(|n| n.to_str()) == Some(base)
                        || file_token.ends_with(k.as_str())
                })?
                .1
                .get("segments")?
                .as_array()?;
            let covering = segs
                .iter()
                .filter(|s| {
                    let sl = s["rustLine"].as_u64().unwrap_or(0);
                    let el = s["rustEndLine"].as_u64().unwrap_or(sl);
                    if line < sl || line > el {
                        return false;
                    }
                    if let Some(c) = col {
                        let sc = s["rustColumn"].as_u64().unwrap_or(0);
                        let ec = s["rustEndColumn"].as_u64().unwrap_or(u64::MAX);
                        if line == sl && c < sc {
                            return false;
                        }
                        if line == el && c > ec {
                            return false;
                        }
                    }
                    true
                })
                .min_by_key(|s| {
                    s["rustEnd"]
                        .as_u64()
                        .unwrap_or(0)
                        .saturating_sub(s["rustStart"].as_u64().unwrap_or(0))
                });
            covering.or_else(|| {
                segs.iter()
                    .filter(|s| s["rustLine"].as_u64() == Some(line))
                    .min_by_key(|s| {
                        let sc = s["rustColumn"].as_u64().unwrap_or(0);
                        col.map(|c| c.abs_diff(sc)).unwrap_or(0)
                    })
            })
        };
    let mut mapped_frames = Vec::new();
    let mut out_lines = Vec::new();
    for raw_line in trace.lines() {
        let mut annotations = Vec::new();
        let mut pos = 0usize;
        while let Some(rel) = raw_line[pos..].find(".rs:") {
            let rs_end = pos + rel + 3;
            let mut file_start = pos + rel;
            while file_start > 0 {
                let b = raw_line.as_bytes()[file_start - 1];
                if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'\\' | b'_' | b'-' | b'.') {
                    file_start -= 1;
                } else {
                    break;
                }
            }
            let file_token = &raw_line[file_start..rs_end];
            let after_colon = &raw_line[rs_end + 1..];
            let line_digits: String = after_colon
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            pos = rs_end + 1 + line_digits.len();
            let Ok(rust_line) = line_digits.parse::<u64>() else {
                continue;
            };
            let rest = &raw_line[pos..];
            let rust_col = if let Some(after_col) = rest.strip_prefix(':') {
                let col_digits: String = after_col
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                pos += 1 + col_digits.len();
                col_digits.parse::<u64>().ok()
            } else {
                None
            };
            if let Some(seg) = lookup_segment(file_token, rust_line, rust_col) {
                let lf = seg["lustFile"].as_str().unwrap_or("");
                let ll = seg["lustLine"].as_u64().unwrap_or(0);
                let lc = seg["lustColumn"].as_u64().unwrap_or(0);
                let mut label = format!("{}:{}:{}", lf, ll, lc);
                if let Some(stack) = seg.get("expansionStack").and_then(|v| v.as_array()) {
                    let names: Vec<&str> = stack
                        .iter()
                        .filter_map(|context| context["macro"].as_str())
                        .collect();
                    if !names.is_empty() {
                        label.push_str(&format!(" (macros: {})", names.join(" > ")));
                    }
                }
                annotations.push(label);
                let mut frame = serde_json::json!({
                    "rustFile": file_token,
                    "rustLine": rust_line,
                    "rustColumn": rust_col,
                    "lustFile": lf,
                    "lustLine": ll,
                    "lustColumn": lc,
                });
                if let Some(stack) = seg.get("expansionStack") {
                    frame["expansionStack"] = stack.clone();
                }
                mapped_frames.push(frame);
            }
        }
        if annotations.is_empty() {
            out_lines.push(raw_line.to_owned());
        } else {
            out_lines.push(format!("{} [lust: {}]", raw_line, annotations.join(", ")));
        }
    }
    let mut joined = out_lines.join("\n");
    if trace.ends_with('\n') {
        joined.push('\n');
    }
    (joined, mapped_frames)
}

#[derive(Clone, Copy, Debug)]
pub struct EmitOptions {
    pub export_pub: bool,
    pub module_export_pub: bool,
    pub emit_mod_decls: bool,
    pub emit_prelude: bool,
    pub emit_runtime: bool,
}

impl Default for EmitOptions {
    fn default() -> Self {
        Self {
            export_pub: false,
            module_export_pub: false,
            emit_mod_decls: true,
            emit_prelude: true,
            emit_runtime: true,
        }
    }
}

pub fn emit_rust(program: &CheckedProgram, source_text: &str) -> RustOutput {
    emit_rust_with_options(program, source_text, &HashMap::new(), false)
}

pub fn emit_rust_with_sources(
    program: &CheckedProgram,
    source_text: &str,
    module_sources: &HashMap<String, String>,
) -> RustOutput {
    emit_rust_with_options(program, source_text, module_sources, false)
}

pub fn emit_rust_with_options(
    program: &CheckedProgram,
    source_text: &str,
    module_sources: &HashMap<String, String>,
    export_pub: bool,
) -> RustOutput {
    emit_rust_with_emit_options(
        program,
        source_text,
        module_sources,
        EmitOptions {
            export_pub,
            ..EmitOptions::default()
        },
    )
}

pub fn emit_rust_with_emit_options(
    program: &CheckedProgram,
    source_text: &str,
    module_sources: &HashMap<String, String>,
    options: EmitOptions,
) -> RustOutput {
    emit_rust_internal(program, source_text, module_sources, options, None)
}

/// Emit a standalone Rust test-runner crate executing all `(deftest ...)`
/// functions matching `filter` via `catch_unwind`. Returns the generated Rust
/// output plus the list of `(test_name, source_file)` skipped by `filter`.
pub fn emit_test_runner_rust(
    program: &CheckedProgram,
    source_text: &str,
    module_sources: &HashMap<String, String>,
    filter: Option<&str>,
) -> (RustOutput, Vec<(String, String)>, usize) {
    let all_tests: Vec<&CheckedFunction> = program.functions.iter().filter(|f| f.is_test).collect();
    let mut skipped = Vec::new();
    let mut selected = 0usize;
    for t in &all_tests {
        let matches = filter.is_none_or(|needle| t.name.contains(needle));
        if matches {
            selected += 1;
        } else {
            let file = program
                .modules
                .iter()
                .find(|m| m.name == t.module)
                .map(|m| m.path.clone())
                .unwrap_or_default();
            skipped.push((t.name.clone(), file));
        }
    }
    let output = emit_rust_internal(
        program,
        source_text,
        module_sources,
        EmitOptions::default(),
        Some(filter.unwrap_or("")),
    );
    (output, skipped, selected)
}

fn scan_program_tower_usage(program: &CheckedProgram) -> (bool, bool, bool, bool, bool, bool) {
    let mut big = false;
    let mut rat = false;
    let mut cx = false;
    let mut sx = false;
    let mut plist = false;
    let mut pmap = false;
    fn scan_ty(
        ty: &Type,
        big: &mut bool,
        rat: &mut bool,
        cx: &mut bool,
        sx: &mut bool,
        plist: &mut bool,
        pmap: &mut bool,
    ) {
        match ty {
            Type::BigInt => *big = true,
            Type::Rational => *rat = true,
            Type::Complex => *cx = true,
            Type::SExpr => *sx = true,
            Type::PList(inner) | Type::PVec(inner) => {
                *plist = true;
                scan_ty(inner, big, rat, cx, sx, plist, pmap);
            }
            Type::Array(inner, _) => {
                scan_ty(inner, big, rat, cx, sx, plist, pmap);
            }
            Type::Tuple(elems) => {
                for e in elems {
                    scan_ty(e, big, rat, cx, sx, plist, pmap);
                }
            }
            Type::PSet(inner) => {
                *pmap = true;
                scan_ty(inner, big, rat, cx, sx, plist, pmap);
            }
            Type::PMap(k, v) => {
                *pmap = true;
                scan_ty(k, big, rat, cx, sx, plist, pmap);
                scan_ty(v, big, rat, cx, sx, plist, pmap);
            }
            Type::Vec(inner)
            | Type::Rc(inner)
            | Type::RcMut(inner)
            | Type::Arc(inner)
            | Type::ArcMut(inner)
            | Type::Thread(inner)
            | Type::HashSet(inner)
            | Type::Range(inner)
            | Type::Iter(inner)
            | Type::Future(inner)
            | Type::Ref { inner, .. }
            | Type::Lifetime { inner, .. } => scan_ty(inner, big, rat, cx, sx, plist, pmap),
            Type::HashMap(k, v) => {
                scan_ty(k, big, rat, cx, sx, plist, pmap);
                scan_ty(v, big, rat, cx, sx, plist, pmap);
            }
            Type::Generic { args, .. } | Type::LifetimeApp { args, .. } => {
                for a in args {
                    scan_ty(a, big, rat, cx, sx, plist, pmap);
                }
            }
            Type::Fn { params, ret } => {
                for p in params {
                    scan_ty(p, big, rat, cx, sx, plist, pmap);
                }
                scan_ty(ret, big, rat, cx, sx, plist, pmap);
            }
            Type::Assoc { base, .. } => scan_ty(base, big, rat, cx, sx, plist, pmap),
            _ => {}
        }
    }
    for s in &program.structs {
        for f in &s.fields {
            scan_ty(
                &f.ty, &mut big, &mut rat, &mut cx, &mut sx, &mut plist, &mut pmap,
            );
        }
    }
    for e in &program.enums {
        for v in &e.variants {
            for f in &v.fields {
                scan_ty(
                    &f.ty, &mut big, &mut rat, &mut cx, &mut sx, &mut plist, &mut pmap,
                );
            }
        }
    }
    fn scan_expr(
        expr: &TypedExpr,
        big: &mut bool,
        rat: &mut bool,
        cx: &mut bool,
        sx: &mut bool,
        plist: &mut bool,
        pmap: &mut bool,
    ) {
        scan_ty(&expr.ty, big, rat, cx, sx, plist, pmap);
        match &expr.kind {
            TypedExprKind::SExprQuote(_) | TypedExprKind::SExprOp { .. } => *sx = true,
            TypedExprKind::Persistent { args, .. } => {
                for a in args {
                    scan_expr(a, big, rat, cx, sx, plist, pmap);
                }
            }
            TypedExprKind::NumericTower { op, .. } => {
                use crate::typed::NumericTowerOp as N;
                match op {
                    N::BigIntFromInt
                    | N::ParseBigInt
                    | N::BigAdd
                    | N::BigSub
                    | N::BigMul
                    | N::BigDiv
                    | N::BigRem
                    | N::BigNeg
                    | N::BigAbs
                    | N::BigPow
                    | N::BigGcd
                    | N::BigToI64
                    | N::BigToString => *big = true,
                    N::RationalFromInts
                    | N::RationalFromBigInts
                    | N::RatNum
                    | N::RatDen
                    | N::RatAdd
                    | N::RatSub
                    | N::RatMul
                    | N::RatDiv
                    | N::RatNeg
                    | N::RatAbs
                    | N::RatToF64
                    | N::RatToString => {
                        *big = true;
                        *rat = true;
                    }
                    _ => *cx = true,
                }
            }
            TypedExprKind::Do(items) => {
                for item in items {
                    scan_expr(item, big, rat, cx, sx, plist, pmap);
                }
            }
            TypedExprKind::Let { bindings, body } => {
                for b in bindings {
                    scan_ty(&b.ty, big, rat, cx, sx, plist, pmap);
                    scan_expr(&b.value, big, rat, cx, sx, plist, pmap);
                }
                scan_expr(body, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::Letrec { bindings, body, .. } => {
                for b in bindings {
                    for p in &b.params {
                        scan_ty(&p.ty, big, rat, cx, sx, plist, pmap);
                    }
                    scan_ty(&b.return_type, big, rat, cx, sx, plist, pmap);
                    scan_expr(&b.body, big, rat, cx, sx, plist, pmap);
                }
                scan_expr(body, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                scan_expr(condition, big, rat, cx, sx, plist, pmap);
                scan_expr(then_branch, big, rat, cx, sx, plist, pmap);
                scan_expr(else_branch, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::While { condition, body } => {
                scan_expr(condition, big, rat, cx, sx, plist, pmap);
                scan_expr(body, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::For {
                binding_type,
                iterable,
                body,
                ..
            } => {
                scan_ty(binding_type, big, rat, cx, sx, plist, pmap);
                scan_expr(iterable, big, rat, cx, sx, plist, pmap);
                scan_expr(body, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::Match { scrutinee, arms } => {
                scan_expr(scrutinee, big, rat, cx, sx, plist, pmap);
                for arm in arms {
                    if let Some(g) = &arm.guard {
                        scan_expr(g, big, rat, cx, sx, plist, pmap);
                    }
                    scan_expr(&arm.body, big, rat, cx, sx, plist, pmap);
                }
            }
            TypedExprKind::Closure { params, body, .. } => {
                for p in params {
                    scan_ty(&p.ty, big, rat, cx, sx, plist, pmap);
                }
                scan_expr(body, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::DynamicWind {
                before,
                thunk,
                after,
            } => {
                scan_expr(before, big, rat, cx, sx, plist, pmap);
                scan_expr(thunk, big, rat, cx, sx, plist, pmap);
                scan_expr(after, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::UnwindProtect { body, cleanup } => {
                scan_expr(body, big, rat, cx, sx, plist, pmap);
                scan_expr(cleanup, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::Call { args, .. } | TypedExprKind::LetrecCall { args, .. } => {
                for a in args {
                    scan_expr(a, big, rat, cx, sx, plist, pmap);
                }
            }
            TypedExprKind::Binary { left, right, .. } => {
                scan_expr(left, big, rat, cx, sx, plist, pmap);
                scan_expr(right, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::Assert(inner)
            | TypedExprKind::Print { expr: inner, .. }
            | TypedExprKind::Return(Some(inner))
            | TypedExprKind::Yield(inner)
            | TypedExprKind::GenNext(inner)
            | TypedExprKind::Await(inner)
            | TypedExprKind::SpawnLocal(inner)
            | TypedExprKind::BlockOn(inner)
            | TypedExprKind::Deref(inner)
            | TypedExprKind::Clone(inner) => {
                scan_expr(inner, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::Try {
                operand, map_err, ..
            } => {
                scan_expr(operand, big, rat, cx, sx, plist, pmap);
                if let Some(mapper) = map_err {
                    scan_expr(mapper, big, rat, cx, sx, plist, pmap);
                }
            }
            TypedExprKind::Format { args, .. } | TypedExprKind::Math { args, .. } => {
                for a in args {
                    scan_expr(a, big, rat, cx, sx, plist, pmap);
                }
            }
            TypedExprKind::CollOp {
                elem_type, args, ..
            } => {
                if let Some(ty) = elem_type {
                    scan_ty(ty, big, rat, cx, sx, plist, pmap);
                }
                for a in args {
                    scan_expr(a, big, rat, cx, sx, plist, pmap);
                }
            }
            TypedExprKind::Vector {
                element_type,
                elements,
            }
            | TypedExprKind::ArrayLiteral {
                element_type,
                elements,
            } => {
                scan_ty(element_type, big, rat, cx, sx, plist, pmap);
                for e in elements {
                    scan_expr(e, big, rat, cx, sx, plist, pmap);
                }
            }
            TypedExprKind::TupleLiteral(elements) => {
                for e in elements {
                    scan_expr(e, big, rat, cx, sx, plist, pmap);
                }
            }
            TypedExprKind::ArrayRepeat {
                element_type,
                value,
                ..
            } => {
                scan_ty(element_type, big, rat, cx, sx, plist, pmap);
                scan_expr(value, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::ArrayLen(arr)
            | TypedExprKind::ArrayToVec(arr)
            | TypedExprKind::ToLeBytes(arr)
            | TypedExprKind::TupleGet { tuple: arr, .. } => {
                scan_expr(arr, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::ArrayGet { array, index } => {
                scan_expr(array, big, rat, cx, sx, plist, pmap);
                scan_expr(index, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::ArraySet {
                array,
                index,
                value,
            } => {
                scan_expr(array, big, rat, cx, sx, plist, pmap);
                scan_expr(index, big, rat, cx, sx, plist, pmap);
                scan_expr(value, big, rat, cx, sx, plist, pmap);
            }
            TypedExprKind::SizeOf(ty) | TypedExprKind::AlignOf(ty) => {
                scan_ty(ty, big, rat, cx, sx, plist, pmap);
            }
            _ => {}
        }
    }
    for c in &program.consts {
        scan_ty(
            &c.ty, &mut big, &mut rat, &mut cx, &mut sx, &mut plist, &mut pmap,
        );
        scan_expr(
            &c.value, &mut big, &mut rat, &mut cx, &mut sx, &mut plist, &mut pmap,
        );
    }
    for f in &program.functions {
        for p in &f.params {
            scan_ty(
                &p.ty, &mut big, &mut rat, &mut cx, &mut sx, &mut plist, &mut pmap,
            );
        }
        scan_ty(
            &f.return_type,
            &mut big,
            &mut rat,
            &mut cx,
            &mut sx,
            &mut plist,
            &mut pmap,
        );
        scan_expr(
            &f.body, &mut big, &mut rat, &mut cx, &mut sx, &mut plist, &mut pmap,
        );
    }
    (big, rat, cx, sx, plist, pmap)
}

#[path = "codegen_runtime.rs"]
mod runtime;
pub use self::runtime::{
    LUST_BIGINT_RUNTIME, LUST_COMPLEX_RUNTIME, LUST_PLIST_RUNTIME, LUST_PMAP_RUNTIME,
    LUST_RATIONAL_RUNTIME, LUST_SEXPR_RUNTIME,
};
use runtime::*;

fn emit_rust_internal(
    program: &CheckedProgram,
    source_text: &str,
    module_sources: &HashMap<String, String>,
    options: EmitOptions,
    test_filter: Option<&str>,
) -> RustOutput {
    let export_pub = options.export_pub;
    let mut emitter = Emitter {
        output: String::new(),
        segments: Vec::new(),
        indent: 0,
        current_file: program
            .modules
            .first()
            .map(|module| module.path.clone())
            .unwrap_or_default(),
        box_helpers: Vec::new(),
        slice_helper_used: false,
        index_of_helper_used: false,
        wind_guard_helper_used: false,
        prop_helper_used: false,
        gen_slots: HashMap::new(),
        bigint_helper_used: false,
        rational_helper_used: false,
        complex_helper_used: false,
        mono_time_helper_used: false,
        mono_time_ns_helper_used: false,
        stream_helpers_used: false,
        run_program_helper_used: false,
        run_program_inherit_helper_used: false,
        block_on_helper_used: false,
        apply_helper_used: false,
        web_host_used: false,
        export_pub,
        browser_abi: program.browser_abi,
        expansion_indices: Rc::new(program.expansion_indices.clone()),
        letrec_bindings: HashMap::new(),
        active_captures_by_id: HashMap::new(),
        active_captures_by_name: HashMap::new(),
        local_renames: Vec::new(),
        protected_var_names: HashMap::new(),
        var_rust_names: HashMap::new(),
        shadow_counter: 0,
        tco_counter: 0,
        gen_done_state: None,
    };
    emitter.writeln("// Generated by lust. Edit the .lust source, not this file.");
    emitter.writeln("#![allow(unused_parens)]");
    emitter.writeln("");

    // Module order: crate root first, then modules in first-appearance order.
    // Rust resolves the whole crate at once, so emission order is free.
    let mut module_order = vec![program.root_module.clone()];
    for module in program
        .structs
        .iter()
        .map(|definition| &definition.module)
        .chain(program.enums.iter().map(|definition| &definition.module))
        .chain(
            program
                .type_aliases
                .iter()
                .map(|definition| &definition.module),
        )
        .chain(program.consts.iter().map(|definition| &definition.module))
        .chain(program.traits.iter().map(|definition| &definition.module))
        .chain(
            program
                .functions
                .iter()
                .map(|definition| &definition.module),
        )
        .chain(program.impls.iter().map(|definition| &definition.module))
    {
        if !module_order.contains(module) {
            module_order.push(module.clone());
        }
    }
    let module_path = |name: &str| {
        program
            .modules
            .iter()
            .find(|module| module.name == name)
            .map(|module| module.path.clone())
            .unwrap_or_default()
    };

    // Declare non-root modules at the top of the crate root; each module body
    // is emitted into its own sibling `.rs` file below.
    let mut declared_mods = false;
    if options.emit_mod_decls {
        for module_name in module_order
            .iter()
            .filter(|name| *name != &program.root_module)
        {
            if module_name.contains('/') {
                emitter.writeln(&format!(
                    "#[path = \"{}\"]",
                    rust_module_file_name(module_name)
                ));
            }
            emitter.writeln(&format!(
                "{}mod {};",
                if export_pub { "pub " } else { "pub(crate) " },
                rust_module_ident(module_name)
            ));
            declared_mods = true;
        }
    }
    if declared_mods {
        emitter.writeln("");
    }

    // Derives must be dropped for any type transitively storing closures:
    // Box<dyn Fn> implements neither Debug, Clone, nor PartialEq, and a
    // struct holding such a struct cannot derive them either. Compute the
    // reachability closure to a fixpoint; cycles among type definitions
    // terminate because the set is finite.
    let mut fn_types: std::collections::HashSet<String> = std::collections::HashSet::new();
    loop {
        let mut changed = false;
        for struct_def in &program.structs {
            let key = crate::check::canonical_key(
                &program.root_module,
                &struct_def.module,
                &struct_def.name,
            );
            if fn_types.contains(&key) {
                continue;
            }
            if struct_def
                .fields
                .iter()
                .any(|field| type_reaches_fn(&field.ty, &fn_types))
            {
                fn_types.insert(key);
                changed = true;
            }
        }
        for enum_def in &program.enums {
            let key =
                crate::check::canonical_key(&program.root_module, &enum_def.module, &enum_def.name);
            if fn_types.contains(&key) {
                continue;
            }
            if enum_def
                .variants
                .iter()
                .flat_map(|variant| variant.fields.iter())
                .any(|field| type_reaches_fn(&field.ty, &fn_types))
            {
                fn_types.insert(key);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // Eq/Hash derive reachability, same fixpoint shape as the closure
    // reachability above: a type is blocked when any field tree directly
    // contains a blocker, or references a blocked user type. Generic type
    // parameters never block — the derives bind them conditionally.
    let (pe_block, eq_block, hash_block) = derive_blockers();
    let mut pe_blocked: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut eq_blocked: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut hash_blocked: std::collections::HashSet<String> = std::collections::HashSet::new();
    loop {
        let mut changed = false;
        let mut scan = |name: &str, field_types: &[crate::types::Type]| {
            for ty in field_types {
                let mut refs = Vec::new();
                collect_user_type_refs(ty, &mut refs);
                if !pe_blocked.contains(name)
                    && (type_tree_any(ty, &pe_block) || refs.iter().any(|r| pe_blocked.contains(r)))
                {
                    pe_blocked.insert(name.to_owned());
                    changed = true;
                }
                if !eq_blocked.contains(name)
                    && (type_tree_any(ty, &eq_block) || refs.iter().any(|r| eq_blocked.contains(r)))
                {
                    eq_blocked.insert(name.to_owned());
                    changed = true;
                }
                if !hash_blocked.contains(name)
                    && (type_tree_any(ty, &hash_block)
                        || refs.iter().any(|r| hash_blocked.contains(r)))
                {
                    hash_blocked.insert(name.to_owned());
                    changed = true;
                }
            }
        };
        for struct_def in &program.structs {
            let field_types: Vec<crate::types::Type> = struct_def
                .fields
                .iter()
                .map(|field| field.ty.clone())
                .collect();
            let key = crate::check::canonical_key(
                &program.root_module,
                &struct_def.module,
                &struct_def.name,
            );
            scan(&key, &field_types);
        }
        for enum_def in &program.enums {
            let field_types: Vec<crate::types::Type> = enum_def
                .variants
                .iter()
                .flat_map(|variant| variant.fields.iter().map(|field| field.ty.clone()))
                .collect();
            let key =
                crate::check::canonical_key(&program.root_module, &enum_def.module, &enum_def.name);
            scan(&key, &field_types);
        }
        if !changed {
            break;
        }
    }

    let mut modules = Vec::new();
    for module_name in &module_order {
        let is_root = module_name == &program.root_module;
        let path = module_path(module_name);
        let saved = if !is_root {
            let saved_output = std::mem::take(&mut emitter.output);
            let saved_segments = std::mem::take(&mut emitter.segments);
            emitter.writeln("// Generated by lust. Edit the .lust source, not this file.");
            emitter.writeln("#![allow(unused_parens)]");
            // Non-root modules are library surfaces even when linked into a
            // binary: Rust's crate-local dead-code analysis cannot see their
            // downstream consumers, and warnings about unused public library
            // APIs (or externs reachable only from those APIs) are not
            // actionable in the application target. Standalone module checks
            // still compile the file itself as the partial library crate.
            emitter.writeln("#![allow(dead_code)]");
            emitter.writeln("");
            Some((saved_output, saved_segments))
        } else {
            None
        };
        emitter.current_file = path.clone();
        emitter.export_pub = if is_root {
            options.export_pub
        } else {
            options.export_pub || options.module_export_pub
        };
        let mut js_flat_structs: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        if program.browser_abi == BrowserAbi::Bindgen {
            for f in &program.functions {
                let is_js = f.export_kind == Some(crate::typed::ExportKind::Js)
                    || f.extern_spec
                        .as_ref()
                        .is_some_and(|s| s.kind == crate::typed::ExternKind::Js);
                if !is_js {
                    continue;
                }
                for ty in f
                    .params
                    .iter()
                    .map(|p| &p.ty)
                    .chain(std::iter::once(&f.return_type))
                {
                    if let Type::Struct(name) = ty.strip_lifetimes() {
                        js_flat_structs.insert(name.to_owned());
                    }
                }
            }
        }
        for struct_def in program
            .structs
            .iter()
            .filter(|definition| &definition.module == module_name)
        {
            if is_root
                && !options.emit_prelude
                && matches!(
                    struct_def.name.as_str(),
                    "ProcessOutput" | "Pair" | "Condition"
                )
            {
                continue;
            }
            emit_struct(
                &mut emitter,
                struct_def,
                &program.root_module,
                &fn_types,
                &pe_blocked,
                &eq_blocked,
                &hash_blocked,
                &js_flat_structs,
            );
        }
        for enum_def in program
            .enums
            .iter()
            .filter(|definition| &definition.module == module_name)
        {
            if is_root
                && !options.emit_prelude
                && matches!(
                    enum_def.name.as_str(),
                    "Result" | "Maybe" | "Ordering" | "Restart"
                )
            {
                continue;
            }
            emit_enum(
                &mut emitter,
                enum_def,
                &program.root_module,
                &fn_types,
                &pe_blocked,
                &eq_blocked,
                &hash_blocked,
            );
        }
        for reexport in program
            .reexports
            .iter()
            .filter(|r| &r.module == module_name)
        {
            let target_key = if reexport.target_module == program.root_module {
                reexport.target_name.clone()
            } else {
                format!("{}/{}", reexport.target_module, reexport.target_name)
            };
            let target_path = match reexport.kind {
                crate::typed::ReexportKind::Function => rust_value_path(&target_key),
                crate::typed::ReexportKind::Type | crate::typed::ReexportKind::Trait => {
                    rust_type_path(&target_key)
                }
            };
            let alias = match reexport.kind {
                crate::typed::ReexportKind::Function => rust_value_ident(&reexport.alias),
                crate::typed::ReexportKind::Type | crate::typed::ReexportKind::Trait => {
                    rust_type_ident(&reexport.alias)
                }
            };
            let vis = vis_prefix(reexport.public, emitter.export_pub);
            emitter.writeln("#[allow(unused_imports)]");
            if reexport.alias == reexport.target_name {
                emitter.writeln(&format!("{}use {};", vis, target_path));
            } else {
                emitter.writeln(&format!("{}use {} as {};", vis, target_path, alias));
            }
        }
        for const_def in program
            .consts
            .iter()
            .filter(|definition| &definition.module == module_name)
        {
            let vis = vis_prefix(const_def.public, emitter.export_pub);
            emitter.write(&format!(
                "#[allow(dead_code)]\n{}const {}: {} = ",
                vis,
                crate::ident::rust_const_ident(&const_def.name),
                const_def.ty.rust_name()
            ));
            emitter.emit_expr(&const_def.value);
            emitter.writeln(";\n");
        }
        for trait_def in program
            .traits
            .iter()
            .filter(|definition| &definition.module == module_name)
        {
            emit_trait(&mut emitter, trait_def);
        }
        let module_functions: Vec<&CheckedFunction> = program
            .functions
            .iter()
            .filter(|definition| &definition.module == module_name)
            .filter(|definition| {
                !(test_filter.is_some()
                    && module_name == &program.root_module
                    && !definition.is_test
                    && definition.name == "main")
            })
            .collect();
        emit_module_functions(&mut emitter, &program.root_module, &module_functions);
        for impl_def in program
            .impls
            .iter()
            .filter(|definition| &definition.module == module_name)
        {
            let trait_def = program.traits.iter().find(|candidate| {
                let key = if candidate.module == program.root_module {
                    candidate.name.clone()
                } else {
                    format!("{}/{}", candidate.module, candidate.name)
                };
                key == impl_def.trait_name
            });
            emit_impl(&mut emitter, impl_def, trait_def);
        }
        if let Some((saved_output, saved_segments)) = saved {
            let mod_code = std::mem::replace(&mut emitter.output, saved_output);
            let mod_segments = std::mem::replace(&mut emitter.segments, saved_segments);
            let mod_source = module_sources.get(&path).cloned().unwrap_or_default();
            modules.push(GeneratedModule {
                name: module_name.clone(),
                file_name: rust_module_file_name(module_name),
                code: mod_code,
                segments: mod_segments,
                source_text: mod_source,
            });
        }
    }
    if let Some(filter) = test_filter {
        emitter.writeln("#[allow(dead_code)]");
        emitter.writeln("fn __lust_json_escape(s: &str) -> String {");
        emitter.writeln("    let mut out = String::with_capacity(s.len());");
        emitter.writeln("    for ch in s.chars() {");
        emitter.writeln("        match ch {");
        emitter.writeln("            '\"' => out.push_str(\"\\\\\\\"\"),");
        emitter.writeln("            '\\\\' => out.push_str(\"\\\\\\\\\"),");
        emitter.writeln("            '\\n' => out.push_str(\"\\\\n\"),");
        emitter.writeln("            '\\r' => out.push_str(\"\\\\r\"),");
        emitter.writeln("            '\\t' => out.push_str(\"\\\\t\"),");
        emitter.writeln("            c if (c as u32) < 0x20 => out.push_str(&format!(\"\\\\u{:04x}\", c as u32)),");
        emitter.writeln("            c => out.push(c),");
        emitter.writeln("        }");
        emitter.writeln("    }");
        emitter.writeln("    out");
        emitter.writeln("}");
        emitter.writeln("fn main() {");
        emitter.writeln("    let __lust_results_path = std::env::var(\"LUST_TEST_RESULTS\").unwrap_or_default();");
        emitter.writeln("    let mut __lust_lines = String::new();");
        emitter.writeln("    let mut __lust_failed = false;");
        for func in program.functions.iter().filter(|f| f.is_test) {
            if !filter.is_empty() && !func.name.contains(filter) {
                continue;
            }
            let call_path = if func.module == program.root_module {
                format!("crate::lust_test_{}()", rust_value_ident(&func.name))
            } else {
                format!(
                    "crate::{}::lust_test_{}()",
                    rust_module_ident(&func.module),
                    rust_value_ident(&func.name)
                )
            };
            let file_path = program
                .modules
                .iter()
                .find(|m| m.name == func.module)
                .map(|m| m.path.clone())
                .unwrap_or_default();
            emitter.writeln("    {");
            emitter.writeln("        let __lust_t0 = std::time::Instant::now();");
            emitter.writeln(&format!(
                "        let __lust_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {{ {} }}));",
                call_path
            ));
            emitter.writeln("        let __lust_ms = __lust_t0.elapsed().as_secs_f64() * 1000.0;");
            let ok_prefix = format!(
                "{{\"name\":{},\"file\":{},\"ok\":true,\"durationMs\":",
                serde_json::to_string(&func.name).unwrap_or_else(|_| "\"\"".to_owned()),
                serde_json::to_string(&file_path).unwrap_or_else(|_| "\"\"".to_owned()),
            );
            let err_prefix = format!(
                "{{\"name\":{},\"file\":{},\"ok\":false,\"error\":\"",
                serde_json::to_string(&func.name).unwrap_or_else(|_| "\"\"".to_owned()),
                serde_json::to_string(&file_path).unwrap_or_else(|_| "\"\"".to_owned()),
            );
            emitter.writeln("        match __lust_res {");
            emitter.writeln(&format!(
                "            Ok(()) => {{ __lust_lines.push_str({:?}); __lust_lines.push_str(&format!(\"{{:.3}}\", __lust_ms)); __lust_lines.push_str(\"}}\\n\"); }}",
                ok_prefix
            ));
            emitter.writeln("            Err(__lust_payload) => {");
            emitter.writeln("                __lust_failed = true;");
            emitter.writeln("                let __lust_msg = if let Some(s) = __lust_payload.downcast_ref::<&str>() { (*s).to_owned() } else if let Some(s) = __lust_payload.downcast_ref::<String>() { s.clone() } else { \"panic\".to_owned() };");
            emitter.writeln(&format!(
                "                __lust_lines.push_str({:?}); __lust_lines.push_str(&__lust_json_escape(&__lust_msg)); __lust_lines.push_str(\"\\\",\\\"durationMs\\\":\"); __lust_lines.push_str(&format!(\"{{:.3}}\", __lust_ms)); __lust_lines.push_str(\"}}\\n\");",
                err_prefix
            ));
            emitter.writeln("            }");
            emitter.writeln("        }");
            emitter.writeln("    }");
        }
        emitter.writeln("    if !__lust_results_path.is_empty() { let _ = std::fs::write(&__lust_results_path, &__lust_lines); }");
        emitter.writeln("    if __lust_failed { std::process::exit(1); }");
        emitter.writeln("}");
    }
    let helper_types = emitter.box_helpers.clone();
    for (index, ty) in helper_types.iter().enumerate() {
        emit_box_helper(&mut emitter, index, ty);
    }
    emitter.export_pub = options.export_pub;
    if options.emit_prelude && emitter.slice_helper_used {
        // One crate-root helper per program. A function boundary is what
        // makes slicing temporaries legal: the borrowed operand lives for
        // the caller's enclosing statement, where an inline block's let
        // would end the temporary at the block edge — rustc correctly
        // rejected that shape. Elided lifetimes tie the output borrow to
        // the input exactly as Rust's own slicing does.
        emitter.writeln(
            "#[allow(dead_code)]\nfn __lust_slice(s: &str, lo: usize, hi: Option<usize>) -> &str {\n    let mut lo_byte = None;\n    let mut hi_byte = None;\n    let mut char_len = 0usize;\n    for (byte, _) in s.char_indices() {\n        if char_len == lo {\n            lo_byte = Some(byte);\n        }\n        if hi == Some(char_len) {\n            hi_byte = Some(byte);\n        }\n        char_len += 1;\n    }\n    let hi = hi.unwrap_or(char_len);\n    if lo > hi || hi > char_len {\n        panic!(\"slice: invalid range {}..{} for string of {} characters\", lo, hi, char_len);\n    }\n    let start = lo_byte.unwrap_or(s.len());\n    let end = hi_byte.unwrap_or(s.len());\n    &s[start..end]\n}\n",
        );
    }
    if emitter.apply_helper_used {
        // with-lock/with-mut/with-ref hand the guard borrow to a callback
        // exactly once. The FnOnce bound keeps Fn, FnMut, and FnOnce
        // callbacks callable alike: a plain `let f = cb; f(arg)` binding
        // cannot name the mutability an FnMut capture needs, and `mut`
        // would warn unused_mut on plain Fn closures.
        emitter.writeln(
            "#[allow(dead_code)]\nfn __lust_apply1<A, R, F>(f: F, a: A) -> R\nwhere F: FnOnce(A) -> R {\n    f(a)\n}\n",
        );
    }
    if emitter.wind_guard_helper_used {
        emitter.writeln(
            "#[allow(dead_code)]\nstruct __LustWindGuard<F: FnOnce()>(Option<F>);\n#[allow(dead_code)]\nimpl<F: FnOnce()> Drop for __LustWindGuard<F> {\n    fn drop(&mut self) {\n        if let Some(after) = self.0.take() {\n            after();\n        }\n    }\n}\n",
        );
    }
    if emitter.prop_helper_used {
        emitter.writeln(LUST_PROP_RUNTIME);
    }
    if options.emit_runtime {
        let (sig_big, sig_rat, sig_cx, sig_sx, sig_plist, sig_pmap) =
            scan_program_tower_usage(program);
        let need_rat = emitter.rational_helper_used || sig_rat;
        let need_big = emitter.bigint_helper_used || sig_big || need_rat;
        let need_cx = emitter.complex_helper_used || sig_cx;
        if need_big {
            emitter.writeln(LUST_BIGINT_RUNTIME);
        }
        if need_rat {
            emitter.writeln(LUST_RATIONAL_RUNTIME);
        }
        if need_cx {
            emitter.writeln(LUST_COMPLEX_RUNTIME);
        }
        if sig_sx {
            emitter.writeln(LUST_SEXPR_RUNTIME);
        }
        if sig_plist {
            emitter.writeln(LUST_PLIST_RUNTIME);
        }
        if sig_pmap {
            emitter.writeln(LUST_PMAP_RUNTIME);
        }
    }
    if options.emit_prelude && emitter.index_of_helper_used {
        // The byte index Rust's find returns is converted to a character
        // index by counting the characters before it — coherent with
        // slice, so (slice s (index-of s sub)) never splits a character
        // and never disagrees about units. Maybe is the prelude type,
        // constructed at crate root like every other prelude reference.
        emitter.writeln(
            "#[allow(dead_code)]\nfn __lust_index_of(haystack: &str, needle: &str) -> crate::Maybe<usize> {\n    match haystack.find(needle) {\n        Some(byte) => crate::Maybe::Some(haystack[..byte].chars().count()),\n        None => crate::Maybe::None,\n    }\n}\n",
        );
    }
    if emitter.mono_time_helper_used {
        // The monotonic epoch is process-fixed but lazily anchored on
        // first use — differences between samples are the only meaningful
        // readings, so the anchor point never matters. OnceLock keeps the
        // anchor race-free when threads arrive.
        emitter.writeln(
            "#[allow(dead_code)]\nfn __lust_mono_ms() -> i64 {\n    use std::sync::OnceLock;\n    static START: OnceLock<std::time::Instant> = OnceLock::new();\n    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as i64\n}\n",
        );
    }
    if emitter.mono_time_ns_helper_used {
        emitter.writeln(
            "#[allow(dead_code)]\nfn __lust_mono_ns() -> i64 {\n    use std::sync::OnceLock;\n    static START: OnceLock<std::time::Instant> = OnceLock::new();\n    START.get_or_init(std::time::Instant::now).elapsed().as_nanos() as i64\n}\n",
        );
    }
    if options.emit_prelude && emitter.stream_helpers_used {
        // Stream operations centralize here: the io trait imports, the
        // newline discipline, and the error formats are single-sourced.
        // read-line mirrors std's lines() exactly — strip the trailing
        // newline, then a trailing carriage return when one precedes it.
        // Error payloads name the operation like the file builtins do.
        emitter.writeln(
            "#[allow(dead_code)]\nfn __lust_read_line(reader: &mut (dyn std::io::BufRead + Send)) -> crate::Result<crate::Maybe<String>, String> {\n    let mut buf = String::new();\n    match reader.read_line(&mut buf) {\n        Ok(0) => crate::Result::Ok(crate::Maybe::None),\n        Ok(_) => {\n            if buf.ends_with('\\n') {\n                buf.pop();\n                if buf.ends_with('\\r') {\n                    buf.pop();\n                }\n            }\n            crate::Result::Ok(crate::Maybe::Some(buf))\n        }\n        Err(e) => crate::Result::Err(format!(\"read-line!: {}\", e)),\n    }\n}\n",
        );
        emitter.writeln(
            "#[allow(dead_code)]\nfn __lust_read_rest(reader: &mut (dyn std::io::BufRead + Send)) -> crate::Result<String, String> {\n    let mut buf = String::new();\n    match reader.read_to_string(&mut buf) {\n        Ok(_) => crate::Result::Ok(buf),\n        Err(e) => crate::Result::Err(format!(\"read-rest!: {}\", e)),\n    }\n}\n",
        );
        emitter.writeln(
            "#[allow(dead_code)]\nfn __lust_write_string(writer: &mut (dyn std::io::Write + Send), s: &str) -> crate::Result<(), String> {\n    match writer.write_all(s.as_bytes()) {\n        Ok(()) => crate::Result::Ok(()),\n        Err(e) => crate::Result::Err(format!(\"write-string!: {}\", e)),\n    }\n}\n",
        );
        emitter.writeln(
            "#[allow(dead_code)]\nfn __lust_write_line(writer: &mut (dyn std::io::Write + Send), s: &str) -> crate::Result<(), String> {\n    match writer.write_all(s.as_bytes()).and_then(|()| writer.write_all(b\"\\n\")) {\n        Ok(()) => crate::Result::Ok(()),\n        Err(e) => crate::Result::Err(format!(\"write-line!: {}\", e)),\n    }\n}\n",
        );
        emitter.writeln(
            "#[allow(dead_code)]\nfn __lust_flush(writer: &mut (dyn std::io::Write + Send)) -> crate::Result<(), String> {\n    match writer.flush() {\n        Ok(()) => crate::Result::Ok(()),\n        Err(e) => crate::Result::Err(format!(\"flush!: {}\", e)),\n    }\n}\n",
        );
    }
    if emitter.run_program_helper_used {
        // Hardened process execution: writes optional stdin on a dedicated
        // thread so large input/output pipes cannot deadlock, ignores only
        // BrokenPipe (child exited early), and avoids shell interpretation.
        emitter.writeln(
            "#[allow(dead_code)]\nfn __lust_run_program(program: &str, args: &[String], stdin_text: Option<&str>) -> crate::Result<crate::ProcessOutput, String> {\n    use std::io::Write;\n    use std::process::{Command, Stdio};\n    let mut cmd = Command::new(program);\n    cmd.args(args);\n    let out = if let Some(input) = stdin_text {\n        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());\n        let mut child = match cmd.spawn() {\n            Ok(c) => c,\n            Err(e) => return crate::Result::Err(format!(\"run-program {}: {}\", program, e)),\n        };\n        let writer = if input.is_empty() {\n            drop(child.stdin.take());\n            None\n        } else {\n            let owned_input = input.as_bytes().to_vec();\n            child.stdin.take().map(|mut pipe| {\n                std::thread::spawn(move || pipe.write_all(&owned_input))\n            })\n        };\n        let output = child.wait_with_output();\n        if let Some(handle) = writer {\n            match handle.join() {\n                Ok(Err(e)) if e.kind() != std::io::ErrorKind::BrokenPipe => {\n                    return crate::Result::Err(format!(\"run-program {} stdin: {}\", program, e));\n                }\n                Err(_) => {\n                    return crate::Result::Err(format!(\"run-program {} stdin: writer thread panicked\", program));\n                }\n                _ => {}\n            }\n        }\n        output\n    } else {\n        cmd.output()\n    };\n    match out {\n        Ok(o) => crate::Result::Ok(crate::ProcessOutput {\n            status: o.status.code().unwrap_or(-1) as i64,\n            stdout: String::from_utf8_lossy(&o.stdout).to_string(),\n            stderr: String::from_utf8_lossy(&o.stderr).to_string(),\n        }),\n        Err(e) => crate::Result::Err(format!(\"run-program {}: {}\", program, e)),\n    }\n}\n",
        );
    }
    if emitter.run_program_inherit_helper_used {
        emitter.writeln(
            "#[allow(dead_code)]
fn __lust_run_program_inherit(program: &str, args: &[String]) -> crate::Result<i64, String> {
    match std::process::Command::new(program).args(args).status() {
        Ok(status) => crate::Result::Ok(status.code().unwrap_or(-1) as i64),
        Err(e) => crate::Result::Err(format!(\"run-program-inherit {}: {}\", program, e)),
    }
}
",
        );
    }
    if emitter.block_on_helper_used {
        // Demand-driven native executor: park the thread until the waker
        // unparks it. `std::pin::pin!` keeps the future stack-pinned without
        // a Box; Wake is implemented once per program.
        emitter.writeln(
            "#[allow(dead_code)]\nfn __lust_block_on<F: std::future::Future>(future: F) -> F::Output {\n    use std::sync::Arc;\n    use std::task::{Context, Poll, Wake, Waker};\n    struct __LustThreadWaker(std::thread::Thread);\n    impl Wake for __LustThreadWaker {\n        fn wake(self: Arc<Self>) {\n            self.0.unpark();\n        }\n        fn wake_by_ref(self: &Arc<Self>) {\n            self.0.unpark();\n        }\n    }\n    let waker = Waker::from(Arc::new(__LustThreadWaker(std::thread::current())));\n    let mut context = Context::from_waker(&waker);\n    let mut future = std::pin::pin!(future);\n    loop {\n        match future.as_mut().poll(&mut context) {\n            Poll::Ready(value) => return value,\n            Poll::Pending => std::thread::park(),\n        }\n    }\n}\n",
        );
    }
    // `lust_start` is the single browser entry point: install the panic
    // hook that forwards to the JS host, then run the Lust main exactly
    // once. Library builds and entry-less programs export nothing.
    let has_root_main = program.functions.iter().any(|function| {
        function.name == "main"
            && function.module == program.root_module
            && function.extern_spec.is_none()
            && function.gen_elem_type.is_none()
    });
    let emit_lust_start =
        emitter.browser_abi.is_browser() && test_filter.is_none() && !export_pub && has_root_main;
    if emitter.web_host_used || emit_lust_start {
        emitter.writeln(match emitter.browser_abi {
            BrowserAbi::Bindgen => LUST_WEB_BINDGEN,
            _ => LUST_WEB_RAW,
        });
    }
    if emit_lust_start {
        emitter.writeln(match emitter.browser_abi {
            BrowserAbi::Bindgen => LUST_START_BINDGEN,
            _ => LUST_START_RAW,
        });
    }
    RustOutput {
        code: emitter.output,
        segments: emitter.segments,
        source_text: source_text.to_owned(),
        modules,
        edition: "2024".to_owned(),
        embedded_assets: program.embedded_assets.clone(),
        browser_abi: emitter.browser_abi,
    }
}

const LUST_WEB_RAW: &str = r#"#[allow(dead_code)]
mod __lust_web {
    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        fn lust_log(ptr: *const u8, len: usize, stderr: bool, newline: bool);
        fn lust_now(epoch: bool) -> f64;
        fn lust_panic(ptr: *const u8, len: usize);
    }

    pub(crate) fn log(text: &str, stderr: bool, newline: bool) {
        unsafe { lust_log(text.as_ptr(), text.len(), stderr, newline) }
    }

    pub(crate) fn now(epoch: bool) -> f64 {
        unsafe { lust_now(epoch) }
    }

    pub(crate) fn panic(text: &str) {
        unsafe { lust_panic(text.as_ptr(), text.len()) }
    }
}
"#;

const LUST_WEB_BINDGEN: &str = r#"#[allow(dead_code)]
mod __lust_web {
    #[wasm_bindgen::prelude::wasm_bindgen]
    unsafe extern "C" {
        fn lust_log(text: &str, stderr: bool, newline: bool);
        fn lust_now(epoch: bool) -> f64;
        fn lust_panic(text: &str);
    }

    // wasm-bindgen expands each import into a safe Rust wrapper around the
    // raw wasm import, so calls need no unsafe block.
    pub(crate) fn log(text: &str, stderr: bool, newline: bool) {
        lust_log(text, stderr, newline)
    }

    pub(crate) fn now(epoch: bool) -> f64 {
        lust_now(epoch)
    }

    pub(crate) fn panic(text: &str) {
        lust_panic(text)
    }
}
"#;

const LUST_START_RAW: &str = r#"#[unsafe(no_mangle)]
pub extern "C" fn lust_start() {
    std::panic::set_hook(Box::new(|info| {
        crate::__lust_web::panic(&format!("{info}"));
    }));
    crate::main();
}
"#;

const LUST_START_BINDGEN: &str = r#"#[wasm_bindgen::prelude::wasm_bindgen]
pub fn lust_start() {
    std::panic::set_hook(Box::new(|info| {
        crate::__lust_web::panic(&format!("{info}"));
    }));
    crate::main();
}
"#;

struct Emitter {
    output: String,
    segments: Vec<SourceSegment>,
    indent: usize,
    current_file: String,
    box_helpers: Vec<Type>,
    slice_helper_used: bool,
    index_of_helper_used: bool,
    wind_guard_helper_used: bool,
    prop_helper_used: bool,
    gen_slots: HashMap<String, String>,
    bigint_helper_used: bool,
    rational_helper_used: bool,
    complex_helper_used: bool,
    mono_time_helper_used: bool,
    mono_time_ns_helper_used: bool,
    stream_helpers_used: bool,
    run_program_helper_used: bool,
    run_program_inherit_helper_used: bool,
    block_on_helper_used: bool,
    apply_helper_used: bool,
    web_host_used: bool,
    export_pub: bool,
    browser_abi: BrowserAbi,
    expansion_indices: Rc<ExpansionIndices>,
    letrec_bindings: HashMap<usize, Vec<TypedLetrecBinding>>,
    active_captures_by_id: HashMap<usize, (CaptureMode, String)>,
    active_captures_by_name: HashMap<String, (CaptureMode, String)>,
    local_renames: Vec<HashMap<String, String>>,
    protected_var_names: HashMap<String, usize>,
    var_rust_names: HashMap<usize, String>,
    shadow_counter: usize,
    tco_counter: usize,
    gen_done_state: Option<usize>,
}

/// Render a Rust char literal with correct escaping, mirroring the lexer's
/// accepted escape set.
pub fn emit_char_literal(value: char) -> String {
    match value {
        '\n' => "'\\n'".to_owned(),
        '\r' => "'\\r'".to_owned(),
        '\t' => "'\\t'".to_owned(),
        '\0' => "'\\0'".to_owned(),
        '\\' => "'\\\\'".to_owned(),
        '\'' => "'\\''".to_owned(),
        other => format!("'{other}'"),
    }
}

#[path = "codegen_types.rs"]
mod codegen_types;
use self::codegen_types::*;
#[path = "codegen_gen.rs"]
mod codegen_gen;
use self::codegen_gen::*;
#[path = "codegen_tco.rs"]
mod codegen_tco;
use self::codegen_tco::*;
#[path = "codegen_exprs.rs"]
mod codegen_exprs;
#[path = "codegen_forms.rs"]
mod codegen_forms;
#[cfg(test)]
#[path = "codegen_tests.rs"]
mod tests;
