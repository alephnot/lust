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
    emit_rust_internal(program, source_text, module_sources, export_pub, None)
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
        false,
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

const LUST_PROP_RUNTIME: &str = r#"#[allow(dead_code)]
fn __lust_splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[allow(dead_code)]
fn __lust_prop_check<F: Fn(u64) -> bool>(name: &str, trials: u64, predicate: F) {
    let base_seed = std::env::var("LUST_PROP_SEED")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0x9e37_79b9_7f4a_7c15);
    let mut state = base_seed;
    for trial in 0..trials {
        state = __lust_splitmix64(state);
        if !predicate(state) {
            panic!("property '{}' failed at trial {} (seed={}, base={})", name, trial, state, base_seed);
        }
    }
}

#[allow(dead_code)]
fn __lust_prop_int(seed: u64, lo: i64, hi: i64) -> i64 {
    if lo > hi {
        panic!("prop-int: lower bound {} exceeds upper bound {}", lo, hi);
    }
    let span = (hi as i128 - lo as i128) as u128 + 1;
    let mixed = __lust_splitmix64(seed) as u128;
    let offset = if span == 0 { 0 } else { mixed % span };
    (lo as i128 + offset as i128) as i64
}

#[allow(dead_code)]
fn __lust_prop_bool(seed: u64) -> bool {
    (__lust_splitmix64(seed) >> 63) != 0
}

#[allow(dead_code)]
fn __lust_prop_string(seed: u64, max_len: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut state = __lust_splitmix64(seed);
    let len = if max_len == 0 { 0 } else { (state as usize) % (max_len + 1) };
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        state = __lust_splitmix64(state);
        out.push(ALPHABET[(state as usize) % ALPHABET.len()] as char);
    }
    out
}
"#;

const LUST_PLIST_RUNTIME: &str = r#"#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct LustPList<T> {
    head: Option<std::rc::Rc<LustPListNode<T>>>,
    len: usize,
}

#[allow(dead_code)]
#[derive(Debug)]
struct LustPListNode<T> {
    value: T,
    next: Option<std::rc::Rc<LustPListNode<T>>>,
}

#[allow(dead_code)]
impl<T> LustPList<T> {
    fn empty() -> Self {
        Self { head: None, len: 0 }
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn len(&self) -> usize {
        self.len
    }

    fn cons(value: T, tail: &Self) -> Self {
        Self {
            head: Some(std::rc::Rc::new(LustPListNode {
                value,
                next: tail.head.clone(),
            })),
            len: tail.len + 1,
        }
    }

    fn from_vec(items: Vec<T>) -> Self {
        let mut out = Self::empty();
        for item in items.into_iter().rev() {
            out = Self::cons(item, &out);
        }
        out
    }

    fn head(&self) -> crate::Maybe<T>
    where
        T: Clone,
    {
        match &self.head {
            Some(node) => crate::Maybe::Some(node.value.clone()),
            None => crate::Maybe::None,
        }
    }

    fn tail(&self) -> crate::Maybe<Self> {
        match &self.head {
            Some(node) => crate::Maybe::Some(Self {
                head: node.next.clone(),
                len: self.len - 1,
            }),
            None => crate::Maybe::None,
        }
    }

    fn to_vec(&self) -> Vec<T>
    where
        T: Clone,
    {
        let mut out = Vec::with_capacity(self.len);
        let mut cur = self.head.as_ref();
        while let Some(node) = cur {
            out.push(node.value.clone());
            cur = node.next.as_ref();
        }
        out
    }
}

impl<T: PartialEq> PartialEq for LustPList<T> {
    fn eq(&self, other: &Self) -> bool {
        if self.len != other.len {
            return false;
        }
        let mut a = self.head.as_ref();
        let mut b = other.head.as_ref();
        while let (Some(na), Some(nb)) = (a, b) {
            if na.value != nb.value {
                return false;
            }
            a = na.next.as_ref();
            b = nb.next.as_ref();
        }
        true
    }
}

impl<T: Eq> Eq for LustPList<T> {}

impl<T: std::hash::Hash> std::hash::Hash for LustPList<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.len.hash(state);
        let mut cur = self.head.as_ref();
        while let Some(node) = cur {
            node.value.hash(state);
            cur = node.next.as_ref();
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct LustPVec<T> {
    root: Option<std::rc::Rc<LustPVecNode<T>>>,
    len: usize,
    shift: u32,
}

#[allow(dead_code)]
#[derive(Debug)]
enum LustPVecNode<T> {
    Branch(Vec<std::rc::Rc<LustPVecNode<T>>>),
    Leaf(Vec<T>),
}

#[allow(dead_code)]
impl<T> LustPVec<T> {
    const BITS: u32 = 5;
    const WIDTH: usize = 1 << Self::BITS;
    const MASK: usize = Self::WIDTH - 1;

    fn empty() -> Self {
        Self { root: None, len: 0, shift: 0 }
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn len(&self) -> usize {
        self.len
    }

    fn from_vec(items: Vec<T>) -> Self
    where
        T: Clone,
    {
        let mut out = Self::empty();
        for item in items {
            out = out.push(item);
        }
        out
    }

    fn get(&self, idx: usize) -> crate::Maybe<T>
    where
        T: Clone,
    {
        if idx >= self.len {
            return crate::Maybe::None;
        }
        let Some(mut cur) = self.root.as_ref() else {
            return crate::Maybe::None;
        };
        let mut s = self.shift;
        while s > 0 {
            match cur.as_ref() {
                LustPVecNode::Branch(children) => {
                    cur = &children[(idx >> s) & Self::MASK];
                    s -= Self::BITS;
                }
                LustPVecNode::Leaf(_) => unreachable!(),
            }
        }
        match cur.as_ref() {
            LustPVecNode::Leaf(items) => crate::Maybe::Some(items[idx & Self::MASK].clone()),
            LustPVecNode::Branch(_) => unreachable!(),
        }
    }

    fn set_node(
        node: &std::rc::Rc<LustPVecNode<T>>,
        idx: usize,
        val: T,
        shift: u32,
    ) -> std::rc::Rc<LustPVecNode<T>>
    where
        T: Clone,
    {
        match node.as_ref() {
            LustPVecNode::Leaf(items) => {
                let mut next = items.clone();
                next[idx & Self::MASK] = val;
                std::rc::Rc::new(LustPVecNode::Leaf(next))
            }
            LustPVecNode::Branch(children) => {
                let slot = (idx >> shift) & Self::MASK;
                let mut next = children.clone();
                next[slot] = Self::set_node(&children[slot], idx, val, shift - Self::BITS);
                std::rc::Rc::new(LustPVecNode::Branch(next))
            }
        }
    }

    fn set(&self, idx: usize, val: T) -> Self
    where
        T: Clone,
    {
        if idx >= self.len {
            panic!("pvec-set: index {} out of bounds for length {}", idx, self.len);
        }
        let root = Self::set_node(self.root.as_ref().unwrap(), idx, val, self.shift);
        Self { root: Some(root), len: self.len, shift: self.shift }
    }

    fn new_path(shift: u32, val: T) -> std::rc::Rc<LustPVecNode<T>> {
        if shift == 0 {
            std::rc::Rc::new(LustPVecNode::Leaf(vec![val]))
        } else {
            std::rc::Rc::new(LustPVecNode::Branch(vec![Self::new_path(shift - Self::BITS, val)]))
        }
    }

    fn push_node(
        node: &std::rc::Rc<LustPVecNode<T>>,
        idx: usize,
        val: T,
        shift: u32,
    ) -> std::rc::Rc<LustPVecNode<T>>
    where
        T: Clone,
    {
        match node.as_ref() {
            LustPVecNode::Leaf(items) => {
                let mut next = items.clone();
                next.push(val);
                std::rc::Rc::new(LustPVecNode::Leaf(next))
            }
            LustPVecNode::Branch(children) => {
                let slot = (idx >> shift) & Self::MASK;
                let mut next = children.clone();
                if slot < children.len() {
                    next[slot] = Self::push_node(&children[slot], idx, val, shift - Self::BITS);
                } else {
                    next.push(Self::new_path(shift - Self::BITS, val));
                }
                std::rc::Rc::new(LustPVecNode::Branch(next))
            }
        }
    }

    fn push(&self, val: T) -> Self
    where
        T: Clone,
    {
        let Some(root) = &self.root else {
            return Self {
                root: Some(std::rc::Rc::new(LustPVecNode::Leaf(vec![val]))),
                len: 1,
                shift: 0,
            };
        };
        let cap = 1usize << (self.shift + Self::BITS);
        if self.len >= cap {
            let new_shift = self.shift + Self::BITS;
            let new_root = std::rc::Rc::new(LustPVecNode::Branch(vec![
                root.clone(),
                Self::new_path(self.shift, val),
            ]));
            return Self { root: Some(new_root), len: self.len + 1, shift: new_shift };
        }
        Self {
            root: Some(Self::push_node(root, self.len, val, self.shift)),
            len: self.len + 1,
            shift: self.shift,
        }
    }

    fn pop_node(
        node: &std::rc::Rc<LustPVecNode<T>>,
        last_idx: usize,
        shift: u32,
    ) -> Option<std::rc::Rc<LustPVecNode<T>>>
    where
        T: Clone,
    {
        match node.as_ref() {
            LustPVecNode::Leaf(items) => {
                if items.len() <= 1 {
                    None
                } else {
                    let mut next = items.clone();
                    next.pop();
                    Some(std::rc::Rc::new(LustPVecNode::Leaf(next)))
                }
            }
            LustPVecNode::Branch(children) => {
                let slot = (last_idx >> shift) & Self::MASK;
                let mut next = children.clone();
                match Self::pop_node(&children[slot], last_idx, shift - Self::BITS) {
                    Some(updated) => next[slot] = updated,
                    None => {
                        next.pop();
                    }
                }
                if next.is_empty() {
                    None
                } else {
                    Some(std::rc::Rc::new(LustPVecNode::Branch(next)))
                }
            }
        }
    }

    fn pop(&self) -> crate::Maybe<Self>
    where
        T: Clone,
    {
        if self.len == 0 {
            return crate::Maybe::None;
        }
        if self.len == 1 {
            return crate::Maybe::Some(Self::empty());
        }
        let mut root = Self::pop_node(self.root.as_ref().unwrap(), self.len - 1, self.shift);
        let mut shift = self.shift;
        while shift > 0 {
            let single = match root.as_ref() {
                Some(node) => match node.as_ref() {
                    LustPVecNode::Branch(children) if children.len() == 1 => {
                        Some(children[0].clone())
                    }
                    _ => None,
                },
                None => None,
            };
            if let Some(child) = single {
                root = Some(child);
                shift -= Self::BITS;
            } else {
                break;
            }
        }
        crate::Maybe::Some(Self { root, len: self.len - 1, shift })
    }

    fn collect(node: &LustPVecNode<T>, out: &mut Vec<T>)
    where
        T: Clone,
    {
        match node {
            LustPVecNode::Leaf(items) => out.extend(items.iter().cloned()),
            LustPVecNode::Branch(children) => {
                for c in children {
                    Self::collect(c.as_ref(), out);
                }
            }
        }
    }

    fn to_vec(&self) -> Vec<T>
    where
        T: Clone,
    {
        let mut out = Vec::with_capacity(self.len);
        if let Some(root) = &self.root {
            Self::collect(root.as_ref(), &mut out);
        }
        out
    }
}

impl<T: PartialEq + Clone> PartialEq for LustPVec<T> {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.to_vec() == other.to_vec()
    }
}

impl<T: Eq + Clone> Eq for LustPVec<T> {}

impl<T: std::hash::Hash + Clone> std::hash::Hash for LustPVec<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.to_vec().hash(state);
    }
}
"#;

const LUST_PMAP_RUNTIME: &str = r#"#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct LustPMap<K, V> {
    root: std::rc::Rc<LustPMapNode<K, V>>,
    len: usize,
}

#[allow(dead_code)]
#[derive(Debug)]
enum LustPMapNode<K, V> {
    Empty,
    Leaf { hash: u64, key: K, val: V },
    Collision { hash: u64, entries: Vec<(K, V)> },
    Branch { bitmap: u32, children: Vec<std::rc::Rc<LustPMapNode<K, V>>> },
}

#[allow(dead_code)]
impl<K: Eq + std::hash::Hash + Clone, V: Clone> LustPMap<K, V> {
    const BITS: u32 = 5;
    const MASK: u64 = (1 << Self::BITS) - 1;

    fn hash_key(key: &K) -> u64 {
        use std::hash::Hasher;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut h);
        h.finish()
    }

    fn empty() -> Self {
        Self { root: std::rc::Rc::new(LustPMapNode::Empty), len: 0 }
    }

    fn len(&self) -> usize {
        self.len
    }

    fn contains_key(&self, key: &K) -> bool {
        matches!(self.get(key), crate::Maybe::Some(_))
    }

    fn get(&self, key: &K) -> crate::Maybe<V> {
        let hash = Self::hash_key(key);
        let mut cur = self.root.as_ref();
        let mut shift = 0u32;
        loop {
            match cur {
                LustPMapNode::Empty => return crate::Maybe::None,
                LustPMapNode::Leaf { hash: lh, key: lk, val } => {
                    return if *lh == hash && lk == key {
                        crate::Maybe::Some(val.clone())
                    } else {
                        crate::Maybe::None
                    };
                }
                LustPMapNode::Collision { hash: ch, entries } => {
                    if *ch != hash {
                        return crate::Maybe::None;
                    }
                    return match entries.iter().find(|(ek, _)| ek == key) {
                        Some((_, v)) => crate::Maybe::Some(v.clone()),
                        None => crate::Maybe::None,
                    };
                }
                LustPMapNode::Branch { bitmap, children } => {
                    let bit = 1u32 << ((hash >> shift) & Self::MASK);
                    if bitmap & bit == 0 {
                        return crate::Maybe::None;
                    }
                    let idx = (bitmap & (bit - 1)).count_ones() as usize;
                    cur = children[idx].as_ref();
                    shift += Self::BITS;
                }
            }
        }
    }

    fn insert_node(
        node: &std::rc::Rc<LustPMapNode<K, V>>,
        hash: u64,
        key: K,
        val: V,
        shift: u32,
    ) -> (std::rc::Rc<LustPMapNode<K, V>>, bool) {
        match node.as_ref() {
            LustPMapNode::Empty => {
                (std::rc::Rc::new(LustPMapNode::Leaf { hash, key, val }), true)
            }
            LustPMapNode::Leaf { hash: lh, key: lk, val: lv } => {
                if *lh == hash && lk == &key {
                    return (
                        std::rc::Rc::new(LustPMapNode::Leaf { hash, key, val }),
                        false,
                    );
                }
                if *lh == hash {
                    return (
                        std::rc::Rc::new(LustPMapNode::Collision {
                            hash,
                            entries: vec![(lk.clone(), lv.clone()), (key, val)],
                        }),
                        true,
                    );
                }
                let mut branch = std::rc::Rc::new(LustPMapNode::Branch {
                    bitmap: 0,
                    children: Vec::new(),
                });
                let (b1, _) = Self::insert_node(&branch, *lh, lk.clone(), lv.clone(), shift);
                branch = b1;
                let (b2, added) = Self::insert_node(&branch, hash, key, val, shift);
                (b2, added)
            }
            LustPMapNode::Collision { hash: ch, entries } => {
                if *ch == hash {
                    let mut next = entries.clone();
                    if let Some(slot) = next.iter_mut().find(|(ek, _)| ek == &key) {
                        slot.1 = val;
                        return (
                            std::rc::Rc::new(LustPMapNode::Collision { hash, entries: next }),
                            false,
                        );
                    }
                    next.push((key, val));
                    return (
                        std::rc::Rc::new(LustPMapNode::Collision { hash, entries: next }),
                        true,
                    );
                }
                let bit_old = 1u32 << ((*ch >> shift) & Self::MASK);
                let branch = std::rc::Rc::new(LustPMapNode::Branch {
                    bitmap: bit_old,
                    children: vec![node.clone()],
                });
                Self::insert_node(&branch, hash, key, val, shift)
            }
            LustPMapNode::Branch { bitmap, children } => {
                let bit = 1u32 << ((hash >> shift) & Self::MASK);
                let idx = (bitmap & (bit - 1)).count_ones() as usize;
                if bitmap & bit == 0 {
                    let mut next_children = children.clone();
                    next_children.insert(
                        idx,
                        std::rc::Rc::new(LustPMapNode::Leaf { hash, key, val }),
                    );
                    (
                        std::rc::Rc::new(LustPMapNode::Branch {
                            bitmap: bitmap | bit,
                            children: next_children,
                        }),
                        true,
                    )
                } else {
                    let (updated, added) =
                        Self::insert_node(&children[idx], hash, key, val, shift + Self::BITS);
                    let mut next_children = children.clone();
                    next_children[idx] = updated;
                    (
                        std::rc::Rc::new(LustPMapNode::Branch {
                            bitmap: *bitmap,
                            children: next_children,
                        }),
                        added,
                    )
                }
            }
        }
    }

    fn insert(&self, key: K, val: V) -> Self {
        let hash = Self::hash_key(&key);
        let (root, added) = Self::insert_node(&self.root, hash, key, val, 0);
        Self { root, len: self.len + usize::from(added) }
    }

    fn remove_node(
        node: &std::rc::Rc<LustPMapNode<K, V>>,
        hash: u64,
        key: &K,
        shift: u32,
    ) -> (std::rc::Rc<LustPMapNode<K, V>>, bool) {
        match node.as_ref() {
            LustPMapNode::Empty => (node.clone(), false),
            LustPMapNode::Leaf { hash: lh, key: lk, .. } => {
                if *lh == hash && lk == key {
                    (std::rc::Rc::new(LustPMapNode::Empty), true)
                } else {
                    (node.clone(), false)
                }
            }
            LustPMapNode::Collision { hash: ch, entries } => {
                if *ch != hash {
                    return (node.clone(), false);
                }
                let Some(pos) = entries.iter().position(|(ek, _)| ek == key) else {
                    return (node.clone(), false);
                };
                let mut next = entries.clone();
                next.remove(pos);
                let rebuilt = if next.len() == 1 {
                    let (k, v) = next.pop().unwrap();
                    std::rc::Rc::new(LustPMapNode::Leaf { hash, key: k, val: v })
                } else {
                    std::rc::Rc::new(LustPMapNode::Collision { hash, entries: next })
                };
                (rebuilt, true)
            }
            LustPMapNode::Branch { bitmap, children } => {
                let bit = 1u32 << ((hash >> shift) & Self::MASK);
                if bitmap & bit == 0 {
                    return (node.clone(), false);
                }
                let idx = (bitmap & (bit - 1)).count_ones() as usize;
                let (updated, removed) =
                    Self::remove_node(&children[idx], hash, key, shift + Self::BITS);
                if !removed {
                    return (node.clone(), false);
                }
                if matches!(updated.as_ref(), LustPMapNode::Empty) {
                    let mut next_children = children.clone();
                    next_children.remove(idx);
                    let next_bitmap = bitmap & !bit;
                    if next_children.is_empty() {
                        return (std::rc::Rc::new(LustPMapNode::Empty), true);
                    }
                    if next_children.len() == 1
                        && matches!(
                            next_children[0].as_ref(),
                            LustPMapNode::Leaf { .. } | LustPMapNode::Collision { .. }
                        )
                    {
                        return (next_children.pop().unwrap(), true);
                    }
                    return (
                        std::rc::Rc::new(LustPMapNode::Branch {
                            bitmap: next_bitmap,
                            children: next_children,
                        }),
                        true,
                    );
                }
                let mut next_children = children.clone();
                next_children[idx] = updated;
                (
                    std::rc::Rc::new(LustPMapNode::Branch {
                        bitmap: *bitmap,
                        children: next_children,
                    }),
                    true,
                )
            }
        }
    }

    fn remove(&self, key: &K) -> Self {
        let hash = Self::hash_key(key);
        let (root, removed) = Self::remove_node(&self.root, hash, key, 0);
        Self { root, len: self.len - usize::from(removed) }
    }

    fn collect_entries(node: &LustPMapNode<K, V>, out: &mut Vec<(K, V)>) {
        match node {
            LustPMapNode::Empty => {}
            LustPMapNode::Leaf { key, val, .. } => out.push((key.clone(), val.clone())),
            LustPMapNode::Collision { entries, .. } => {
                for (k, v) in entries {
                    out.push((k.clone(), v.clone()));
                }
            }
            LustPMapNode::Branch { children, .. } => {
                for c in children {
                    Self::collect_entries(c.as_ref(), out);
                }
            }
        }
    }

    fn keys(&self) -> Vec<K> {
        let mut raw = Vec::with_capacity(self.len);
        Self::collect_entries(self.root.as_ref(), &mut raw);
        raw.into_iter().map(|(k, _)| k).collect()
    }

    fn entries(&self) -> Vec<crate::Pair<K, V>> {
        let mut raw = Vec::with_capacity(self.len);
        Self::collect_entries(self.root.as_ref(), &mut raw);
        raw.into_iter()
            .map(|(first, second)| crate::Pair { first, second })
            .collect()
    }
}

impl<K: Eq + std::hash::Hash + Clone, V: PartialEq + Clone> PartialEq for LustPMap<K, V> {
    fn eq(&self, other: &Self) -> bool {
        if self.len != other.len {
            return false;
        }
        let mut raw = Vec::with_capacity(self.len);
        Self::collect_entries(self.root.as_ref(), &mut raw);
        raw.iter().all(|(k, v)| match other.get(k) {
            crate::Maybe::Some(ov) => &ov == v,
            crate::Maybe::None => false,
        })
    }
}

impl<K: Eq + std::hash::Hash + Clone, V: Eq + Clone> Eq for LustPMap<K, V> {}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct LustPSet<T> {
    inner: LustPMap<T, ()>,
}

#[allow(dead_code)]
impl<T: Eq + std::hash::Hash + Clone> LustPSet<T> {
    fn empty() -> Self {
        Self { inner: LustPMap::empty() }
    }

    fn insert(&self, item: T) -> Self {
        Self { inner: self.inner.insert(item, ()) }
    }

    fn remove(&self, item: &T) -> Self {
        Self { inner: self.inner.remove(item) }
    }

    fn contains(&self, item: &T) -> bool {
        self.inner.contains_key(item)
    }

    fn len(&self) -> usize {
        self.inner.len()
    }

    fn to_vec(&self) -> Vec<T> {
        self.inner.keys()
    }
}

impl<T: Eq + std::hash::Hash + Clone> PartialEq for LustPSet<T> {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl<T: Eq + std::hash::Hash + Clone> Eq for LustPSet<T> {}
"#;

const LUST_SEXPR_RUNTIME: &str = r#"#[allow(dead_code)]
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum LustSExpr {
    Sym(String),
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Char(char),
    List(Vec<LustSExpr>),
}

#[allow(dead_code)]
impl LustSExpr {
    fn tag(&self) -> String {
        match self {
            Self::Sym(_) => "sym",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Str(_) => "str",
            Self::Bool(_) => "bool",
            Self::Char(_) => "char",
            Self::List(_) => "list",
        }
        .to_owned()
    }

    fn items(&self) -> crate::Maybe<Vec<Self>> {
        match self {
            Self::List(items) => crate::Maybe::Some(items.clone()),
            _ => crate::Maybe::None,
        }
    }

    fn to_string(&self) -> String {
        format!("{}", self)
    }
}

impl std::fmt::Display for LustSExpr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sym(s) => f.write_str(s),
            Self::Int(n) => write!(f, "{}", n),
            Self::Float(v) => write!(f, "{}", v),
            Self::Bool(b) => write!(f, "{}", b),
            Self::Char(c) => write!(f, "{:?}", c),
            Self::Str(s) => write!(f, "{:?}", s),
            Self::List(items) => {
                f.write_str("(")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" ")?;
                    }
                    write!(f, "{}", item)?;
                }
                f.write_str(")")
            }
        }
    }
}
"#;

const LUST_BIGINT_RUNTIME: &str = r#"#[allow(dead_code)]
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct LustBigInt {
    neg: bool,
    limbs: Vec<u32>,
}

#[allow(dead_code)]
impl LustBigInt {
    const BASE: u64 = 1_000_000_000;

    fn zero() -> Self {
        Self { neg: false, limbs: Vec::new() }
    }

    fn one() -> Self {
        Self { neg: false, limbs: vec![1] }
    }

    fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    fn normalize(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
        if self.limbs.is_empty() {
            self.neg = false;
        }
    }

    fn from_i128(value: i128) -> Self {
        if value == 0 {
            return Self::zero();
        }
        let neg = value < 0;
        let mut mag = value.unsigned_abs();
        let mut limbs = Vec::new();
        while mag > 0 {
            limbs.push((mag % (Self::BASE as u128)) as u32);
            mag /= Self::BASE as u128;
        }
        Self { neg, limbs }
    }

    fn parse(s: &str) -> crate::Result<Self, String> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return crate::Result::Err(format!("invalid bigint '{}': empty string", s));
        }
        let (neg, digits) = if let Some(rest) = trimmed.strip_prefix('-') {
            (true, rest)
        } else if let Some(rest) = trimmed.strip_prefix('+') {
            (false, rest)
        } else {
            (false, trimmed)
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return crate::Result::Err(format!("invalid bigint '{}'", s));
        }
        let mut limbs = Vec::with_capacity(digits.len().div_ceil(9));
        let mut end = digits.len();
        while end > 0 {
            let start = end.saturating_sub(9);
            let chunk: u32 = digits[start..end].parse().unwrap();
            limbs.push(chunk);
            end = start;
        }
        let mut out = Self { neg, limbs };
        out.normalize();
        crate::Result::Ok(out)
    }

    fn cmp_mag(a: &[u32], b: &[u32]) -> std::cmp::Ordering {
        match a.len().cmp(&b.len()) {
            std::cmp::Ordering::Equal => {
                for (da, db) in a.iter().rev().zip(b.iter().rev()) {
                    match da.cmp(db) {
                        std::cmp::Ordering::Equal => {}
                        ord => return ord,
                    }
                }
                std::cmp::Ordering::Equal
            }
            ord => ord,
        }
    }

    fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let n = a.len().max(b.len());
        let mut out = Vec::with_capacity(n + 1);
        let mut carry = 0u64;
        for i in 0..n {
            let sum = a.get(i).copied().unwrap_or(0) as u64
                + b.get(i).copied().unwrap_or(0) as u64
                + carry;
            if sum >= Self::BASE {
                out.push((sum - Self::BASE) as u32);
                carry = 1;
            } else {
                out.push(sum as u32);
                carry = 0;
            }
        }
        if carry > 0 {
            out.push(carry as u32);
        }
        out
    }

    fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let mut out = Vec::with_capacity(a.len());
        let mut borrow = 0i64;
        for i in 0..a.len() {
            let mut diff = a[i] as i64 - b.get(i).copied().unwrap_or(0) as i64 - borrow;
            if diff < 0 {
                diff += Self::BASE as i64;
                borrow = 1;
            } else {
                borrow = 0;
            }
            out.push(diff as u32);
        }
        while out.last() == Some(&0) {
            out.pop();
        }
        out
    }

    fn mul_u32(a: &[u32], k: u32) -> Vec<u32> {
        if k == 0 || a.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(a.len() + 1);
        let mut carry = 0u64;
        for &d in a {
            let prod = d as u64 * k as u64 + carry;
            out.push((prod % Self::BASE) as u32);
            carry = prod / Self::BASE;
        }
        if carry > 0 {
            out.push(carry as u32);
        }
        out
    }

    fn add(a: &Self, b: &Self) -> Self {
        let mut out = if a.neg == b.neg {
            Self { neg: a.neg, limbs: Self::add_mag(&a.limbs, &b.limbs) }
        } else {
            match Self::cmp_mag(&a.limbs, &b.limbs) {
                std::cmp::Ordering::Equal => Self::zero(),
                std::cmp::Ordering::Greater => {
                    Self { neg: a.neg, limbs: Self::sub_mag(&a.limbs, &b.limbs) }
                }
                std::cmp::Ordering::Less => {
                    Self { neg: b.neg, limbs: Self::sub_mag(&b.limbs, &a.limbs) }
                }
            }
        };
        out.normalize();
        out
    }

    fn neg(a: &Self) -> Self {
        if a.is_zero() {
            Self::zero()
        } else {
            Self { neg: !a.neg, limbs: a.limbs.clone() }
        }
    }

    fn abs(a: &Self) -> Self {
        Self { neg: false, limbs: a.limbs.clone() }
    }

    fn sub(a: &Self, b: &Self) -> Self {
        Self::add(a, &Self::neg(b))
    }

    fn mul(a: &Self, b: &Self) -> Self {
        if a.is_zero() || b.is_zero() {
            return Self::zero();
        }
        let mut limbs = vec![0u64; a.limbs.len() + b.limbs.len()];
        for (i, &da) in a.limbs.iter().enumerate() {
            let mut carry = 0u64;
            for (j, &db) in b.limbs.iter().enumerate() {
                let cur = limbs[i + j] + da as u64 * db as u64 + carry;
                limbs[i + j] = cur % Self::BASE;
                carry = cur / Self::BASE;
            }
            if carry > 0 {
                limbs[i + b.limbs.len()] += carry;
            }
        }
        let mut out = Self {
            neg: a.neg != b.neg,
            limbs: limbs.into_iter().map(|d| d as u32).collect(),
        };
        out.normalize();
        out
    }

    fn div_rem_mag(a: &[u32], b: &[u32]) -> (Vec<u32>, Vec<u32>) {
        if b.is_empty() {
            panic!("bigint division by zero");
        }
        if Self::cmp_mag(a, b) == std::cmp::Ordering::Less {
            return (Vec::new(), a.to_vec());
        }
        let mut q = vec![0u32; a.len()];
        let mut rem: Vec<u32> = Vec::new();
        for i in (0..a.len()).rev() {
            if !rem.is_empty() || a[i] != 0 {
                rem.insert(0, a[i]);
            }
            let mut lo = 0u64;
            let mut hi = Self::BASE - 1;
            let mut best = 0u32;
            while lo <= hi {
                let mid = (lo + hi) / 2;
                let prod = Self::mul_u32(b, mid as u32);
                if Self::cmp_mag(&prod, &rem) != std::cmp::Ordering::Greater {
                    best = mid as u32;
                    lo = mid + 1;
                } else {
                    if mid == 0 {
                        break;
                    }
                    hi = mid - 1;
                }
            }
            if best > 0 {
                let prod = Self::mul_u32(b, best);
                rem = Self::sub_mag(&rem, &prod);
            }
            q[i] = best;
        }
        while q.last() == Some(&0) {
            q.pop();
        }
        while rem.last() == Some(&0) {
            rem.pop();
        }
        (q, rem)
    }

    fn div(a: &Self, b: &Self) -> Self {
        let (q, _) = Self::div_rem_mag(&a.limbs, &b.limbs);
        let mut out = Self { neg: a.neg != b.neg, limbs: q };
        out.normalize();
        out
    }

    fn rem(a: &Self, b: &Self) -> Self {
        let (_, r) = Self::div_rem_mag(&a.limbs, &b.limbs);
        let mut out = Self { neg: a.neg, limbs: r };
        out.normalize();
        out
    }

    fn pow(base: &Self, mut exp: u64) -> Self {
        let mut result = Self::one();
        let mut factor = base.clone();
        while exp > 0 {
            if exp & 1 == 1 {
                result = Self::mul(&result, &factor);
            }
            exp >>= 1;
            if exp > 0 {
                factor = Self::mul(&factor, &factor);
            }
        }
        result
    }

    fn gcd(a: &Self, b: &Self) -> Self {
        let mut x = a.limbs.clone();
        let mut y = b.limbs.clone();
        while !y.is_empty() {
            let (_, r) = Self::div_rem_mag(&x, &y);
            x = y;
            y = r;
        }
        let mut out = Self { neg: false, limbs: x };
        out.normalize();
        out
    }

    fn to_i64(a: &Self) -> crate::Result<i64, String> {
        let mut mag = 0u128;
        for &d in a.limbs.iter().rev() {
            match mag
                .checked_mul(Self::BASE as u128)
                .and_then(|v| v.checked_add(d as u128))
            {
                Some(next) => mag = next,
                None => return crate::Result::Err(format!("bigint {} overflows i64", a)),
            }
        }
        if a.neg {
            if mag > (i64::MAX as u128) + 1 {
                crate::Result::Err(format!("bigint {} overflows i64", a))
            } else if mag == (i64::MAX as u128) + 1 {
                crate::Result::Ok(i64::MIN)
            } else {
                crate::Result::Ok(-(mag as i64))
            }
        } else if mag > i64::MAX as u128 {
            crate::Result::Err(format!("bigint {} overflows i64", a))
        } else {
            crate::Result::Ok(mag as i64)
        }
    }

    fn to_f64(a: &Self) -> f64 {
        let mut acc = 0.0f64;
        for &d in a.limbs.iter().rev() {
            acc = acc * (Self::BASE as f64) + (d as f64);
        }
        if a.neg { -acc } else { acc }
    }

    fn to_string(a: &Self) -> String {
        format!("{}", a)
    }
}

impl std::cmp::Ord for LustBigInt {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self.neg, other.neg) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            (false, false) => Self::cmp_mag(&self.limbs, &other.limbs),
            (true, true) => Self::cmp_mag(&other.limbs, &self.limbs),
        }
    }
}

impl std::cmp::PartialOrd for LustBigInt {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for LustBigInt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.limbs.is_empty() {
            return f.write_str("0");
        }
        if self.neg {
            f.write_str("-")?;
        }
        let mut iter = self.limbs.iter().rev();
        if let Some(first) = iter.next() {
            write!(f, "{}", first)?;
        }
        for limb in iter {
            write!(f, "{:09}", limb)?;
        }
        Ok(())
    }
}

impl std::fmt::Debug for LustBigInt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
"#;

const LUST_RATIONAL_RUNTIME: &str = r#"#[allow(dead_code)]
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct LustRational {
    num: LustBigInt,
    den: LustBigInt,
}

#[allow(dead_code)]
impl LustRational {
    fn new(mut num: LustBigInt, mut den: LustBigInt) -> Self {
        if den.is_zero() {
            panic!("rational denominator cannot be zero");
        }
        if num.is_zero() {
            return Self { num: LustBigInt::zero(), den: LustBigInt::one() };
        }
        if den.neg {
            num = LustBigInt::neg(&num);
            den = LustBigInt::neg(&den);
        }
        let g = LustBigInt::gcd(&num, &den);
        if g != LustBigInt::one() {
            num = LustBigInt::div(&num, &g);
            den = LustBigInt::div(&den, &g);
        }
        Self { num, den }
    }

    fn add(a: &Self, b: &Self) -> Self {
        let num = LustBigInt::add(
            &LustBigInt::mul(&a.num, &b.den),
            &LustBigInt::mul(&b.num, &a.den),
        );
        let den = LustBigInt::mul(&a.den, &b.den);
        Self::new(num, den)
    }

    fn sub(a: &Self, b: &Self) -> Self {
        let num = LustBigInt::sub(
            &LustBigInt::mul(&a.num, &b.den),
            &LustBigInt::mul(&b.num, &a.den),
        );
        let den = LustBigInt::mul(&a.den, &b.den);
        Self::new(num, den)
    }

    fn mul(a: &Self, b: &Self) -> Self {
        Self::new(
            LustBigInt::mul(&a.num, &b.num),
            LustBigInt::mul(&a.den, &b.den),
        )
    }

    fn div(a: &Self, b: &Self) -> Self {
        if b.num.is_zero() {
            panic!("rational division by zero");
        }
        Self::new(
            LustBigInt::mul(&a.num, &b.den),
            LustBigInt::mul(&a.den, &b.num),
        )
    }

    fn neg(a: &Self) -> Self {
        Self { num: LustBigInt::neg(&a.num), den: a.den.clone() }
    }

    fn abs(a: &Self) -> Self {
        Self { num: LustBigInt::abs(&a.num), den: a.den.clone() }
    }

    fn to_f64(a: &Self) -> f64 {
        let (q, r) = LustBigInt::div_rem_mag(&a.num.limbs, &a.den.limbs);
        let q_big = LustBigInt { neg: false, limbs: q };
        let r_big = LustBigInt { neg: false, limbs: r };
        let mag = LustBigInt::to_f64(&q_big) + LustBigInt::to_f64(&r_big) / LustBigInt::to_f64(&a.den);
        if a.num.neg { -mag } else { mag }
    }

    fn to_string(a: &Self) -> String {
        format!("{}", a)
    }
}

impl std::cmp::Ord for LustRational {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let lhs = LustBigInt::mul(&self.num, &other.den);
        let rhs = LustBigInt::mul(&other.num, &self.den);
        lhs.cmp(&rhs)
    }
}

impl std::cmp::PartialOrd for LustRational {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for LustRational {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.den == LustBigInt::one() {
            write!(f, "{}", self.num)
        } else {
            write!(f, "{}/{}", self.num, self.den)
        }
    }
}

impl std::fmt::Debug for LustRational {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
"#;

const LUST_COMPLEX_RUNTIME: &str = r#"#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct LustComplex {
    re: f64,
    im: f64,
}

#[allow(dead_code)]
impl LustComplex {
    fn add(a: Self, b: Self) -> Self {
        Self { re: a.re + b.re, im: a.im + b.im }
    }

    fn sub(a: Self, b: Self) -> Self {
        Self { re: a.re - b.re, im: a.im - b.im }
    }

    fn mul(a: Self, b: Self) -> Self {
        Self {
            re: a.re * b.re - a.im * b.im,
            im: a.re * b.im + a.im * b.re,
        }
    }

    fn div(a: Self, b: Self) -> Self {
        if b.re.abs() >= b.im.abs() {
            let r = b.im / b.re;
            let d = b.re + b.im * r;
            Self {
                re: (a.re + a.im * r) / d,
                im: (a.im - a.re * r) / d,
            }
        } else {
            let r = b.re / b.im;
            let d = b.im + b.re * r;
            Self {
                re: (a.re * r + a.im) / d,
                im: (a.im * r - a.re) / d,
            }
        }
    }

    fn neg(a: Self) -> Self {
        Self { re: -a.re, im: -a.im }
    }

    fn conj(a: Self) -> Self {
        Self { re: a.re, im: -a.im }
    }

    fn abs(a: Self) -> f64 {
        a.re.hypot(a.im)
    }

    fn norm(a: Self) -> f64 {
        a.re * a.re + a.im * a.im
    }

    fn to_string(a: Self) -> String {
        format!("{}", a)
    }
}

impl std::fmt::Display for LustComplex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.im < 0.0 {
            write!(f, "{}{}i", self.re, self.im)
        } else {
            write!(f, "{}+{}i", self.re, self.im)
        }
    }
}
"#;

fn emit_rust_internal(
    program: &CheckedProgram,
    source_text: &str,
    module_sources: &HashMap<String, String>,
    export_pub: bool,
    test_filter: Option<&str>,
) -> RustOutput {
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
        stream_helpers_used: false,
        run_program_helper_used: false,
        block_on_helper_used: false,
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
            if fn_types.contains(&struct_def.name) {
                continue;
            }
            if struct_def
                .fields
                .iter()
                .any(|field| type_reaches_fn(&field.ty, &fn_types))
            {
                fn_types.insert(struct_def.name.clone());
                changed = true;
            }
        }
        for enum_def in &program.enums {
            if fn_types.contains(&enum_def.name) {
                continue;
            }
            if enum_def
                .variants
                .iter()
                .flat_map(|variant| variant.fields.iter())
                .any(|field| type_reaches_fn(&field.ty, &fn_types))
            {
                fn_types.insert(enum_def.name.clone());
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
            scan(&struct_def.name.clone(), &field_types);
        }
        for enum_def in &program.enums {
            let field_types: Vec<crate::types::Type> = enum_def
                .variants
                .iter()
                .flat_map(|variant| variant.fields.iter().map(|field| field.ty.clone()))
                .collect();
            scan(&enum_def.name.clone(), &field_types);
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
        for struct_def in program
            .structs
            .iter()
            .filter(|definition| &definition.module == module_name)
        {
            emit_struct(
                &mut emitter,
                struct_def,
                &fn_types,
                &pe_blocked,
                &eq_blocked,
                &hash_blocked,
            );
        }
        for enum_def in program
            .enums
            .iter()
            .filter(|definition| &definition.module == module_name)
        {
            emit_enum(
                &mut emitter,
                enum_def,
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
    if emitter.slice_helper_used {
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
    if emitter.wind_guard_helper_used {
        emitter.writeln(
            "#[allow(dead_code)]\nstruct __LustWindGuard<F: FnOnce()>(Option<F>);\n#[allow(dead_code)]\nimpl<F: FnOnce()> Drop for __LustWindGuard<F> {\n    fn drop(&mut self) {\n        if let Some(after) = self.0.take() {\n            after();\n        }\n    }\n}\n",
        );
    }
    if emitter.prop_helper_used {
        emitter.writeln(LUST_PROP_RUNTIME);
    }
    let (sig_big, sig_rat, sig_cx, sig_sx, sig_plist, sig_pmap) = scan_program_tower_usage(program);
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
    if emitter.index_of_helper_used {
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
    if emitter.stream_helpers_used {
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

fn emit_box_helper(emitter: &mut Emitter, index: usize, ty: &Type) {
    let mut type_params = Vec::new();
    crate::types::type_param_names(ty, &mut type_params);
    let mut generic_params = vec!["__LustBoxF".to_owned()];
    generic_params.extend(type_params.iter().map(|param| rust_type_ident(param)));
    emitter.writeln(&format!(
        "#[allow(dead_code)]\nfn __lust_box_fn{}<{}>(f: __LustBoxF) -> {}\nwhere\n    __LustBoxF: {} + 'static,\n{{\n    Box::new(f)\n}}\n",
        index,
        generic_params.join(", "),
        ty.rust_name(),
        ty.rust_fn_trait_name()
    ));
}

fn type_reaches_fn(ty: &crate::types::Type, fn_types: &std::collections::HashSet<String>) -> bool {
    use crate::types::Type;
    match ty {
        Type::Fn { .. } => true,
        // JoinHandle is never Clone, so a thread field blocks the whole
        // derive group exactly like a closure field does. Stream handles
        // are trait objects — not even Debug — the same total drop.
        Type::Thread(_) | Type::Reader | Type::Writer => true,
        Type::Vec(inner) => type_reaches_fn(inner, fn_types),
        Type::Rc(inner) | Type::RcMut(inner) => type_reaches_fn(inner, fn_types),
        Type::Arc(inner) | Type::ArcMut(inner) => type_reaches_fn(inner, fn_types),
        Type::HashSet(inner)
        | Type::PList(inner)
        | Type::PVec(inner)
        | Type::PSet(inner)
        | Type::Array(inner, _) => type_reaches_fn(inner, fn_types),
        Type::Tuple(elems) => elems.iter().any(|e| type_reaches_fn(e, fn_types)),
        Type::PMap(k, v) => type_reaches_fn(k, fn_types) || type_reaches_fn(v, fn_types),
        Type::HashMap(key, value) => {
            type_reaches_fn(key, fn_types) || type_reaches_fn(value, fn_types)
        }
        Type::Ref { mutable: true, .. } => true,
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => type_reaches_fn(inner, fn_types),
        Type::Struct(name) => fn_types.contains(name),
        Type::Generic { name, args } | Type::LifetimeApp { name, args, .. } => {
            fn_types.contains(name) || args.iter().any(|arg| type_reaches_fn(arg, fn_types))
        }
        Type::Assoc { base, .. } => type_reaches_fn(base, fn_types),
        _ => false,
    }
}

/// Scan a field type tree for a predicate, treating user-defined types as
/// opaque leaves: cross-type propagation is the fixpoint's job, not the
/// scan's. Type parameters are opaque too — derives bound them conditionally,
/// so they never block anything by themselves.
fn type_tree_any(
    ty: &crate::types::Type,
    predicate: &impl Fn(&crate::types::Type) -> bool,
) -> bool {
    use crate::types::Type;
    if predicate(ty) {
        return true;
    }
    match ty {
        Type::Vec(inner)
        | Type::Rc(inner)
        | Type::RcMut(inner)
        | Type::Arc(inner)
        | Type::ArcMut(inner)
        | Type::Thread(inner)
        | Type::HashSet(inner)
        | Type::Array(inner, _)
        | Type::Range(inner) => type_tree_any(inner, predicate),
        Type::Tuple(elems) => elems.iter().any(|e| type_tree_any(e, predicate)),
        Type::HashMap(key, value) => {
            type_tree_any(key, predicate) || type_tree_any(value, predicate)
        }
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => type_tree_any(inner, predicate),
        Type::Generic { args, .. } | Type::LifetimeApp { args, .. } => {
            args.iter().any(|arg| type_tree_any(arg, predicate))
        }
        Type::Assoc { base, .. } => type_tree_any(base, predicate),
        _ => false,
    }
}

/// User-defined type names referenced anywhere in a field type tree, for
/// fixpoint propagation of the derive blockers.
fn collect_user_type_refs(ty: &crate::types::Type, output: &mut Vec<String>) {
    use crate::types::Type;
    match ty {
        Type::Struct(name) => output.push(name.clone()),
        Type::Generic { name, args } | Type::LifetimeApp { name, args, .. } => {
            output.push(name.clone());
            for arg in args {
                collect_user_type_refs(arg, output);
            }
        }
        Type::Vec(inner)
        | Type::Rc(inner)
        | Type::RcMut(inner)
        | Type::Arc(inner)
        | Type::ArcMut(inner)
        | Type::Thread(inner)
        | Type::HashSet(inner)
        | Type::Array(inner, _)
        | Type::Range(inner) => collect_user_type_refs(inner, output),
        Type::Tuple(elems) => {
            for e in elems {
                collect_user_type_refs(e, output);
            }
        }
        Type::HashMap(key, value) => {
            collect_user_type_refs(key, output);
            collect_user_type_refs(value, output);
        }
        Type::Ref { inner, .. } | Type::Lifetime { inner, .. } => {
            collect_user_type_refs(inner, output);
        }
        Type::Assoc { base, .. } => collect_user_type_refs(base, output),
        _ => {}
    }
}

/// Types that cannot derive `Eq`/`Hash` because of what they transitively
/// store. `Eq` is blocked by floats (Rust refuses the derive: `f64` is not
/// `Eq`); `Hash` is blocked by everything `Eq` is, plus hashmaps, hashsets,
/// and `RefCell` interiors — none of which implement `Hash` because their
/// contents or iteration order can change under the table, literally.
fn derive_blockers() -> (
    impl Fn(&crate::types::Type) -> bool,
    impl Fn(&crate::types::Type) -> bool,
    impl Fn(&crate::types::Type) -> bool,
) {
    use crate::types::Type;
    // PartialEq is the base tier: Mutex and JoinHandle implement no
    // equality at all, so containment blocks even the unconditional derive.
    let pe_block = |ty: &Type| {
        matches!(
            ty,
            Type::ArcMut(_) | Type::Thread(_) | Type::Reader | Type::Writer
        )
    };
    let eq_block = |ty: &Type| {
        matches!(
            ty,
            Type::F32
                | Type::F64
                | Type::Complex
                | Type::SExpr
                | Type::ArcMut(_)
                | Type::Thread(_)
                | Type::Reader
                | Type::Writer
        )
    };
    let hash_block = |ty: &Type| {
        matches!(
            ty,
            Type::F32
                | Type::F64
                | Type::Complex
                | Type::HashMap(..)
                | Type::HashSet(_)
                | Type::PMap(..)
                | Type::PSet(_)
                | Type::RcMut(_)
                | Type::ArcMut(_)
                | Type::Thread(_)
                | Type::Reader
                | Type::Writer
        )
    };
    (pe_block, eq_block, hash_block)
}

fn derive_attribute(
    name: &str,
    pe_blocked: &std::collections::HashSet<String>,
    eq_blocked: &std::collections::HashSet<String>,
    hash_blocked: &std::collections::HashSet<String>,
) -> String {
    let mut derives = "Debug, Clone".to_owned();
    if !pe_blocked.contains(name) {
        derives.push_str(", PartialEq");
    }
    if !pe_blocked.contains(name) && !eq_blocked.contains(name) {
        derives.push_str(", Eq");
    }
    if !hash_blocked.contains(name) {
        derives.push_str(", Hash");
    }
    format!("#[derive({})]", derives)
}

fn vis_prefix(public: bool, export_pub: bool) -> &'static str {
    if public && export_pub {
        "pub "
    } else {
        "pub(crate) "
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_layout_attrs(
    emitter: &mut Emitter,
    name: &str,
    repr: Option<crate::typed::ReprKind>,
    extra_derives: &[String],
    has_fn_type: bool,
    pe_blocked: &std::collections::HashSet<String>,
    eq_blocked: &std::collections::HashSet<String>,
    hash_blocked: &std::collections::HashSet<String>,
) {
    if let Some(repr) = repr {
        let attr = match repr {
            crate::typed::ReprKind::C => "#[repr(C)]",
            crate::typed::ReprKind::Transparent => "#[repr(transparent)]",
        };
        emitter.writeln(attr);
    }
    if !has_fn_type {
        let mut attr = derive_attribute(name, pe_blocked, eq_blocked, hash_blocked);
        if !extra_derives.is_empty() {
            let mut extras: Vec<&str> = Vec::new();
            let needs_copy = extra_derives
                .iter()
                .any(|d| matches!(d.as_str(), "Copy" | "Pod"));
            if needs_copy {
                extras.push("Copy");
            }
            for d in extra_derives {
                match d.as_str() {
                    "Copy" => {}
                    "Pod" => extras.push("bytemuck::Pod"),
                    "Zeroable" => extras.push("bytemuck::Zeroable"),
                    other => extras.push(other),
                }
            }
            if !extras.is_empty() {
                attr.pop(); // strip trailing ']'
                attr.pop(); // strip trailing ')'
                attr.push_str(", ");
                attr.push_str(&extras.join(", "));
                attr.push_str(")]");
            }
        }
        emitter.writeln(&attr);
    }
}

fn emit_struct(
    emitter: &mut Emitter,
    struct_def: &crate::typed::CheckedStruct,
    fn_types: &std::collections::HashSet<String>,
    pe_blocked: &std::collections::HashSet<String>,
    eq_blocked: &std::collections::HashSet<String>,
    hash_blocked: &std::collections::HashSet<String>,
) {
    // `(defopaque name "rust::path")` lowers to a non-constructible alias:
    // no fields, no derives, no layout attributes — the foreign type keeps
    // its own definition and trait impls.
    if let Some(path) = &struct_def.opaque_path {
        emitter.writeln(&format!(
            "pub(crate) type {} = {};",
            rust_type_ident(&struct_def.name),
            path
        ));
        emitter.writeln("");
        return;
    }
    // Injected prelude types exist whether or not a program uses them;
    // compiler infrastructure must not surface as dead-code warnings.
    if matches!(
        struct_def.name.as_str(),
        "ProcessOutput" | "Pair" | "Condition"
    ) {
        emitter.writeln("#[allow(dead_code)]");
    }
    emit_layout_attrs(
        emitter,
        &struct_def.name,
        struct_def.repr,
        &struct_def.extra_derives,
        fn_types.contains(&struct_def.name),
        pe_blocked,
        eq_blocked,
        hash_blocked,
    );
    let vis = vis_prefix(struct_def.public, emitter.export_pub);
    emitter.writeln(&format!(
        "{}struct {}{} {{",
        vis,
        rust_type_ident(&struct_def.name),
        generic_params_with_lifetimes(&struct_def.lifetimes, &struct_def.type_params, false)
    ));
    emitter.indent += 1;
    for field in &struct_def.fields {
        emitter.write_indent();
        emitter.write(&format!(
            "{}{}: {},\n",
            vis,
            rust_value_ident(&field.name),
            field.ty.rust_name_with_lifetime(RustLifetimeMode::Static)
        ));
    }
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");
}

fn emit_enum(
    emitter: &mut Emitter,
    enum_def: &crate::typed::CheckedEnum,
    fn_types: &std::collections::HashSet<String>,
    pe_blocked: &std::collections::HashSet<String>,
    eq_blocked: &std::collections::HashSet<String>,
    hash_blocked: &std::collections::HashSet<String>,
) {
    // The injected prelude types exist whether or not a program uses
    // them; compiler infrastructure must not surface as dead-code warnings.
    if matches!(
        enum_def.name.as_str(),
        "Result" | "Maybe" | "Ordering" | "Restart"
    ) {
        emitter.writeln("#[allow(dead_code)]");
    }
    emit_layout_attrs(
        emitter,
        &enum_def.name,
        enum_def.repr,
        &enum_def.extra_derives,
        fn_types.contains(&enum_def.name),
        pe_blocked,
        eq_blocked,
        hash_blocked,
    );
    emitter.writeln(&format!(
        "{}enum {}{} {{",
        vis_prefix(enum_def.public, emitter.export_pub),
        rust_type_ident(&enum_def.name),
        generic_params_with_lifetimes(&enum_def.lifetimes, &enum_def.type_params, false)
    ));
    emitter.indent += 1;
    for variant in &enum_def.variants {
        emitter.write_indent();
        if variant.fields.is_empty() {
            emitter.write(&format!("{},\n", rust_type_ident(&variant.name)));
        } else if variant.is_struct_variant() {
            let fields = variant
                .fields
                .iter()
                .map(|field| {
                    format!(
                        "{}: {}",
                        rust_value_ident(field.name.as_deref().unwrap_or("_")),
                        field.ty.rust_name_with_lifetime(RustLifetimeMode::Static)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            emitter.write(&format!(
                "{} {{ {} }},\n",
                rust_type_ident(&variant.name),
                fields
            ));
        } else {
            let fields = variant
                .fields
                .iter()
                .map(|field| field.ty.rust_name_with_lifetime(RustLifetimeMode::Static))
                .collect::<Vec<_>>()
                .join(", ");
            emitter.write(&format!(
                "{}({}),\n",
                rust_type_ident(&variant.name),
                fields
            ));
        }
    }
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");
}

fn trait_self_receiver(ty: &Type, input_mode: RustLifetimeMode) -> Option<String> {
    match ty.strip_lifetimes() {
        Type::Ref { mutable, inner } if matches!(inner.strip_lifetimes(), Type::Param(name) if name == "Self") => {
            Some(match (input_mode, mutable) {
                (RustLifetimeMode::Elided, false) => "&self".to_owned(),
                (RustLifetimeMode::Elided, true) => "&mut self".to_owned(),
                (RustLifetimeMode::Unified(lt), false) => format!("&{} self", lt),
                (RustLifetimeMode::Unified(lt), true) => format!("&{} mut self", lt),
                (RustLifetimeMode::Static, false) => "&'static self".to_owned(),
                (RustLifetimeMode::Static, true) => "&'static mut self".to_owned(),
            })
        }
        _ => None,
    }
}

fn emit_trait(emitter: &mut Emitter, trait_def: &crate::typed::CheckedTrait) {
    let super_clause = if trait_def.supertraits.is_empty() {
        String::new()
    } else {
        format!(
            ": {}",
            trait_def
                .supertraits
                .iter()
                .map(|s| rust_type_path(s))
                .collect::<Vec<_>>()
                .join(" + ")
        )
    };
    emitter.writeln(&format!(
        "{}trait {}{}{} {{",
        vis_prefix(trait_def.public, emitter.export_pub),
        rust_type_ident(&trait_def.name),
        generic_params_with_lifetimes(&[], &trait_def.type_params, false),
        super_clause
    ));
    emitter.indent += 1;
    for assoc in &trait_def.assoc_types {
        emitter.write_indent();
        emitter.writeln(&format!("type {};", rust_type_ident(&assoc.name)));
    }
    for method in &trait_def.methods {
        emitter.write_indent();
        let lifetime = signature_lifetime_mode(&method.params, &method.return_type);
        let input_mode = input_lifetime_mode(lifetime.clone());
        emitter.write(&format!(
            "fn {}{}(",
            rust_value_ident(&method.name),
            if matches!(lifetime, RustLifetimeMode::Unified(_)) {
                "<'__lust>"
            } else {
                ""
            }
        ));
        let mut self_rename: Option<String> = None;
        for (index, param) in method.params.iter().enumerate() {
            if index > 0 {
                emitter.write(", ");
            }
            if index == 0
                && let Some(recv) = trait_self_receiver(&param.ty, input_mode.clone())
            {
                self_rename = Some(param.name.clone());
                emitter.write(&recv);
                continue;
            }
            let mut rendered = param.ty.rust_impl_fn_name_with_lifetime(input_mode.clone());
            if param.static_fn {
                rendered.push_str(" + 'static");
            }
            emitter.write(&format!("{}: {}", rust_value_ident(&param.name), rendered));
        }
        if let Some(body) = &method.default_body {
            emitter.write(&format!(
                ") -> {} {{\n",
                method.return_type.rust_impl_fn_name_with_lifetime(lifetime)
            ));
            emitter.indent += 1;
            if let Some(name) = self_rename {
                emitter
                    .local_renames
                    .push(HashMap::from([(name, "self".to_owned())]));
                emitter.emit_function_body(body);
                emitter.local_renames.pop();
            } else {
                emitter.emit_function_body(body);
            }
            emitter.indent -= 1;
            emitter.write_indent();
            emitter.writeln("}");
        } else {
            emitter.write(&format!(
                ") -> {};\n",
                method.return_type.rust_impl_fn_name_with_lifetime(lifetime)
            ));
        }
    }
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");
}

fn emit_impl(
    emitter: &mut Emitter,
    impl_def: &crate::typed::CheckedImpl,
    trait_def: Option<&crate::typed::CheckedTrait>,
) {
    let impl_generics = generic_params_with_lifetimes(&[], &impl_def.type_params, false);
    let target_ty = if impl_def.type_args.is_empty() {
        rust_type_path(&impl_def.type_name)
    } else {
        format!(
            "{}<{}>",
            rust_type_path(&impl_def.type_name),
            impl_def
                .type_args
                .iter()
                .map(|a| a.rust_name_with_lifetime(RustLifetimeMode::Static))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    if impl_def.trait_name.is_empty() {
        emitter.writeln(&format!("impl{} {} {{", impl_generics, target_ty));
    } else {
        let trait_ty = if impl_def.trait_args.is_empty() {
            rust_type_path(&impl_def.trait_name)
        } else {
            format!(
                "{}<{}>",
                rust_type_path(&impl_def.trait_name),
                impl_def
                    .trait_args
                    .iter()
                    .map(|a| a.rust_name_with_lifetime(RustLifetimeMode::Static))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        emitter.writeln(&format!(
            "impl{} {} for {} {{",
            impl_generics, trait_ty, target_ty
        ));
    }
    emitter.indent += 1;
    for assoc in &impl_def.assoc_types {
        emitter.write_indent();
        emitter.writeln(&format!(
            "type {} = {};",
            rust_type_ident(&assoc.name),
            assoc.ty.rust_name_with_lifetime(RustLifetimeMode::Static)
        ));
    }
    for method in &impl_def.methods {
        emitter.write_indent();
        // Match the trait declaration's lifetime mode: when a trait method
        // returns an associated type directly (e.g. `type Output = &'static str`),
        // the normalized concrete `str` return must stay `'static` rather than
        // binding to the receiver lifetime.
        let declared_method = trait_def.and_then(|td| {
            td.methods
                .iter()
                .find(|candidate| candidate.name == method.name)
        });
        let (lifetime, input_mode) = if let Some(declared) = declared_method {
            let trait_mode = signature_lifetime_mode(&declared.params, &declared.return_type);
            let input_mode = input_lifetime_mode(trait_mode.clone());
            let return_mode = if matches!(trait_mode, RustLifetimeMode::Elided)
                && method.return_type.contains_borrow()
            {
                RustLifetimeMode::Static
            } else {
                trait_mode
            };
            (return_mode, input_mode)
        } else {
            let mode = signature_lifetime_mode(&method.params, &method.return_type);
            (mode.clone(), input_lifetime_mode(mode))
        };
        emitter.write(&format!(
            "fn {}{}(",
            rust_value_ident(&method.name),
            if matches!(lifetime, RustLifetimeMode::Unified(_)) {
                "<'__lust>"
            } else {
                ""
            }
        ));
        let mut self_rename: Option<String> = None;
        for (index, param) in method.params.iter().enumerate() {
            if index > 0 {
                emitter.write(", ");
            }
            if index == 0
                && let Some(declared) = declared_method
                && let Some(recv) = trait_self_receiver(&declared.params[0].ty, input_mode.clone())
            {
                self_rename = Some(param.name.clone());
                emitter.write_spanned(&recv, param.name_span);
                continue;
            }
            emitter.write_spanned(&rust_value_ident(&param.name), param.name_span);
            emitter.write(": ");
            let mut rendered = param.ty.rust_impl_fn_name_with_lifetime(input_mode.clone());
            if param.static_fn {
                rendered.push_str(" + 'static");
            }
            emitter.write(&rendered);
        }
        emitter.write(") -> ");
        emitter.write(&method.return_type.rust_impl_fn_name_with_lifetime(lifetime));
        emitter.writeln(" {");
        emitter.indent += 1;
        if let Some(name) = self_rename {
            emitter
                .local_renames
                .push(HashMap::from([(name, "self".to_owned())]));
            emitter.emit_function_body(&method.body);
            emitter.local_renames.pop();
        } else {
            emitter.emit_function_body(&method.body);
        }
        emitter.indent -= 1;
        emitter.writeln("}");
    }
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");
}

fn fn_canonical_key(root_module: &str, function: &CheckedFunction) -> String {
    if function.is_test {
        let base = if function.module == root_module {
            function.name.clone()
        } else {
            format!("{}/{}", function.module, function.name)
        };
        return format!("test/{}", base);
    }
    if function.module == root_module {
        function.name.clone()
    } else {
        format!("{}/{}", function.module, function.name)
    }
}

fn emit_module_functions(emitter: &mut Emitter, root_module: &str, functions: &[&CheckedFunction]) {
    let key_to_index: HashMap<String, usize> = functions
        .iter()
        .enumerate()
        .map(|(idx, func)| (fn_canonical_key(root_module, func), idx))
        .collect();
    let mut tail_adj: Vec<Vec<usize>> = vec![Vec::new(); functions.len()];
    for (idx, func) in functions.iter().enumerate() {
        if func.extern_spec.is_some()
            || func.is_test
            || func.gen_elem_type.is_some()
            || func.async_fn
            || func.export_kind.is_some()
        {
            continue;
        }
        collect_tail_edges(&func.body, &mut tail_adj[idx], &|expr| match &expr.kind {
            TypedExprKind::Call {
                function,
                through_trait: None,
                ..
            } => key_to_index.get(function).copied(),
            _ => None,
        });
    }
    let sccs = find_tco_sccs(&tail_adj);
    let mut handled = vec![false; functions.len()];
    for scc in sccs {
        if scc.len() < 2 {
            continue;
        }
        let members: Vec<&CheckedFunction> = scc.iter().map(|&idx| functions[idx]).collect();
        let member_keys: HashMap<String, (usize, &[CheckedParam])> = scc
            .iter()
            .enumerate()
            .map(|(variant_idx, &fn_idx)| {
                (
                    fn_canonical_key(root_module, functions[fn_idx]),
                    (variant_idx, functions[fn_idx].params.as_slice()),
                )
            })
            .collect();
        if mutual_top_level_eligible(&members, &member_keys) {
            emit_mutual_top_level_group(emitter, root_module, &members, &member_keys);
            for &idx in &scc {
                handled[idx] = true;
            }
        }
    }
    for (idx, func) in functions.iter().enumerate() {
        if !handled[idx] {
            if let Some(elem_ty) = &func.gen_elem_type {
                emit_generator(emitter, func, elem_ty);
            } else {
                let fn_key = fn_canonical_key(root_module, func);
                emit_function(emitter, func, &fn_key);
            }
        }
    }
}

fn expr_has_yield(expr: &TypedExpr) -> bool {
    match &expr.kind {
        TypedExprKind::Yield(_) => true,
        TypedExprKind::Do(items) => items.iter().any(expr_has_yield),
        TypedExprKind::Let { bindings, body } => {
            bindings.iter().any(|b| expr_has_yield(&b.value)) || expr_has_yield(body)
        }
        TypedExprKind::Letrec { body, .. } => expr_has_yield(body),
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            expr_has_yield(condition) || expr_has_yield(then_branch) || expr_has_yield(else_branch)
        }
        TypedExprKind::While { condition, body } => {
            expr_has_yield(condition) || expr_has_yield(body)
        }
        TypedExprKind::For { iterable, body, .. } => {
            expr_has_yield(iterable) || expr_has_yield(body)
        }
        TypedExprKind::Match { scrutinee, arms } => {
            expr_has_yield(scrutinee)
                || arms.iter().any(|a| {
                    a.guard.as_ref().is_some_and(expr_has_yield) || expr_has_yield(&a.body)
                })
        }
        _ => false,
    }
}

struct GenBuilder {
    states: Vec<String>,
    slots: Vec<(String, Type)>,
    var_to_slot: HashMap<String, String>,
    assign_target: HashMap<String, String>,
    loop_stack: Vec<(usize, usize)>,
    done_state: usize,
    extra_counter: usize,
    hoisted_letrecs: Vec<String>,
}

impl GenBuilder {
    fn new_state(&mut self) -> usize {
        let id = self.states.len();
        self.states.push(String::new());
        id
    }

    fn alloc_slot(&mut self, var_name: &str, hint: &str, ty: Type) -> String {
        let slot = format!("__lust_g_{}_{}", self.extra_counter, rust_value_ident(hint));
        self.extra_counter += 1;
        self.slots.push((slot.clone(), ty));
        if !var_name.is_empty() {
            self.var_to_slot.insert(var_name.to_owned(), slot.clone());
            self.assign_target
                .insert(var_name.to_owned(), format!("self.{} = Some", slot));
        }
        slot
    }

    fn with_sub_emitter(
        &self,
        emitter: &mut Emitter,
        indent: usize,
        gen_slots: HashMap<String, String>,
        gen_done_state: Option<usize>,
        f: impl FnOnce(&mut Emitter),
    ) -> String {
        let mut sub = Emitter {
            output: String::new(),
            segments: Vec::new(),
            indent,
            current_file: emitter.current_file.clone(),
            box_helpers: Vec::new(),
            slice_helper_used: emitter.slice_helper_used,
            index_of_helper_used: emitter.index_of_helper_used,
            wind_guard_helper_used: emitter.wind_guard_helper_used,
            prop_helper_used: emitter.prop_helper_used,
            bigint_helper_used: emitter.bigint_helper_used,
            rational_helper_used: emitter.rational_helper_used,
            complex_helper_used: emitter.complex_helper_used,
            mono_time_helper_used: emitter.mono_time_helper_used,
            stream_helpers_used: emitter.stream_helpers_used,
            run_program_helper_used: emitter.run_program_helper_used,
            block_on_helper_used: emitter.block_on_helper_used,
            web_host_used: emitter.web_host_used,
            export_pub: emitter.export_pub,
            browser_abi: emitter.browser_abi,
            expansion_indices: emitter.expansion_indices.clone(),
            letrec_bindings: emitter.letrec_bindings.clone(),
            active_captures_by_id: HashMap::new(),
            active_captures_by_name: HashMap::new(),
            local_renames: Vec::new(),
            protected_var_names: HashMap::new(),
            var_rust_names: HashMap::new(),
            shadow_counter: emitter.shadow_counter,
            gen_slots,
            tco_counter: emitter.tco_counter,
            gen_done_state,
        };
        f(&mut sub);
        emitter.box_helpers.extend(sub.box_helpers);
        emitter.slice_helper_used = sub.slice_helper_used;
        emitter.index_of_helper_used = sub.index_of_helper_used;
        emitter.wind_guard_helper_used = sub.wind_guard_helper_used;
        emitter.prop_helper_used = sub.prop_helper_used;
        emitter.bigint_helper_used = sub.bigint_helper_used;
        emitter.rational_helper_used = sub.rational_helper_used;
        emitter.complex_helper_used = sub.complex_helper_used;
        emitter.mono_time_helper_used = sub.mono_time_helper_used;
        emitter.stream_helpers_used = sub.stream_helpers_used;
        emitter.run_program_helper_used = sub.run_program_helper_used;
        emitter.block_on_helper_used = sub.block_on_helper_used;
        emitter.web_host_used = sub.web_host_used;
        emitter.letrec_bindings = sub.letrec_bindings;
        emitter.shadow_counter = sub.shadow_counter;
        emitter.tco_counter = sub.tco_counter;
        sub.output
    }

    fn render_expr(&self, emitter: &mut Emitter, expr: &TypedExpr) -> String {
        let gen_slots = self
            .var_to_slot
            .iter()
            .map(|(name, slot)| {
                let text = if slot.starts_with("__lust_p_") {
                    format!("self.{}.clone()", slot)
                } else {
                    format!("self.{}.as_ref().unwrap().clone()", slot)
                };
                (name.clone(), text)
            })
            .collect();
        self.with_sub_emitter(emitter, 0, gen_slots, Some(self.done_state), |sub| {
            sub.emit_expr(expr);
        })
    }

    fn compile(&mut self, emitter: &mut Emitter, expr: &TypedExpr, state: usize, next: usize) {
        if !expr_has_yield(expr)
            && !matches!(
                expr.kind,
                TypedExprKind::Break | TypedExprKind::Continue | TypedExprKind::Return(_)
            )
            && !matches!(
                expr.kind,
                TypedExprKind::Do(_) | TypedExprKind::Let { .. } | TypedExprKind::Assign { .. }
            )
        {
            if matches!(expr.kind, TypedExprKind::Pass) {
                self.states[state].push_str(&format!("self.__lust_state = {};", next));
            } else {
                let code = self.render_expr(emitter, expr);
                self.states[state]
                    .push_str(&format!("let _ = {}; self.__lust_state = {};", code, next));
            }
            return;
        }
        match &expr.kind {
            TypedExprKind::Pass => {
                self.states[state].push_str(&format!("self.__lust_state = {};", next));
            }
            TypedExprKind::Yield(inner) => {
                let code = self.render_expr(emitter, inner);
                self.states[state].push_str(&format!(
                    "let __lust_y = {}; self.__lust_state = {}; return Some(__lust_y);",
                    code, next
                ));
            }
            TypedExprKind::Return(_) => {
                self.states[state].push_str(&format!(
                    "self.__lust_state = {}; return None;",
                    self.done_state
                ));
            }
            TypedExprKind::Break => {
                if let Some(&(_, after)) = self.loop_stack.last() {
                    self.states[state].push_str(&format!("self.__lust_state = {};", after));
                }
            }
            TypedExprKind::Continue => {
                if let Some(&(cont, _)) = self.loop_stack.last() {
                    self.states[state].push_str(&format!("self.__lust_state = {};", cont));
                }
            }
            TypedExprKind::Assign { target, value } => {
                if let TypedExprKind::Variable(name) = &target.kind
                    && let Some(lhs) = self.assign_target.get(name).cloned()
                {
                    let val_code = self.render_expr(emitter, value);
                    if lhs.ends_with("Some") {
                        self.states[state].push_str(&format!(
                            "{}({}); self.__lust_state = {};",
                            lhs, val_code, next
                        ));
                    } else {
                        self.states[state].push_str(&format!(
                            "{} = {}; self.__lust_state = {};",
                            lhs, val_code, next
                        ));
                    }
                    return;
                }
                let code = self.render_expr(emitter, expr);
                self.states[state]
                    .push_str(&format!("let _ = {}; self.__lust_state = {};", code, next));
            }
            TypedExprKind::Do(items) => {
                if items.is_empty() {
                    self.states[state].push_str(&format!("self.__lust_state = {};", next));
                    return;
                }
                let mut cur = state;
                for (idx, item) in items.iter().enumerate() {
                    let target = if idx + 1 == items.len() {
                        next
                    } else {
                        self.new_state()
                    };
                    self.compile(emitter, item, cur, target);
                    cur = target;
                }
            }
            TypedExprKind::Let { bindings, body } => {
                let saved_vars = self.var_to_slot.clone();
                let saved_assign = self.assign_target.clone();
                let mut init_code = String::new();
                for binding in bindings {
                    let val_code = self.render_expr(emitter, &binding.value);
                    let slot = self.alloc_slot(&binding.name, &binding.name, binding.ty.clone());
                    init_code.push_str(&format!("self.{} = Some({}); ", slot, val_code));
                }
                let body_state = self.new_state();
                self.states[state]
                    .push_str(&format!("{}self.__lust_state = {};", init_code, body_state));
                self.compile(emitter, body, body_state, next);
                self.var_to_slot = saved_vars;
                self.assign_target = saved_assign;
            }
            TypedExprKind::Letrec {
                letrec_id,
                bindings,
                body,
            } if expr_has_yield(body) => {
                // Hoist letrec definitions into the generator's `next()` scope
                // so sibling states can call them across `yield` points.
                let hoisted = self.with_sub_emitter(emitter, 2, HashMap::new(), None, |sub| {
                    sub.letrec_bindings.insert(*letrec_id, bindings.to_vec());
                    sub.emit_letrec_defs(*letrec_id, bindings);
                });
                self.hoisted_letrecs.push(hoisted);
                self.compile(emitter, body, state, next);
            }
            TypedExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let cond_code = self.render_expr(emitter, condition);
                let then_state = self.new_state();
                let else_state = self.new_state();
                self.states[state].push_str(&format!(
                    "if {} {{ self.__lust_state = {}; }} else {{ self.__lust_state = {}; }}",
                    cond_code, then_state, else_state
                ));
                self.compile(emitter, then_branch, then_state, next);
                self.compile(emitter, else_branch, else_state, next);
            }
            TypedExprKind::While { condition, body } => {
                let cond_state = self.new_state();
                let body_state = self.new_state();
                self.states[state].push_str(&format!("self.__lust_state = {};", cond_state));
                let cond_code = self.render_expr(emitter, condition);
                self.states[cond_state].push_str(&format!(
                    "if {} {{ self.__lust_state = {}; }} else {{ self.__lust_state = {}; }}",
                    cond_code, body_state, next
                ));
                self.loop_stack.push((cond_state, next));
                self.compile(emitter, body, body_state, cond_state);
                self.loop_stack.pop();
            }
            TypedExprKind::For {
                binding,
                binding_type,
                iterable,
                body,
                ..
            } => {
                if let TypedExprKind::Range { lo, hi } = &iterable.kind {
                    let saved_vars = self.var_to_slot.clone();
                    let saved_assign = self.assign_target.clone();
                    let start_code = self.render_expr(emitter, lo);
                    let end_code = self.render_expr(emitter, hi);
                    let var_slot = self.alloc_slot(binding, binding, binding_type.clone());
                    let end_slot = self.alloc_slot("", "end", binding_type.clone());
                    let cond_state = self.new_state();
                    let body_state = self.new_state();
                    let step_state = self.new_state();
                    self.states[state].push_str(&format!(
                        "self.{} = Some({}); self.{} = Some({}); self.__lust_state = {};",
                        var_slot, start_code, end_slot, end_code, cond_state
                    ));
                    self.states[cond_state].push_str(&format!(
                        "if self.{}.as_ref().unwrap() < self.{}.as_ref().unwrap() {{ self.__lust_state = {}; }} else {{ self.__lust_state = {}; }}",
                        var_slot, end_slot, body_state, next
                    ));
                    self.loop_stack.push((step_state, next));
                    self.compile(emitter, body, body_state, step_state);
                    self.loop_stack.pop();
                    self.states[step_state].push_str(&format!(
                        "self.{} = Some(self.{}.as_ref().unwrap().clone() + 1); self.__lust_state = {};",
                        var_slot, var_slot, cond_state
                    ));
                    self.var_to_slot = saved_vars;
                    self.assign_target = saved_assign;
                } else {
                    let code = self.render_expr(emitter, expr);
                    self.states[state]
                        .push_str(&format!("let _ = {}; self.__lust_state = {};", code, next));
                }
            }
            TypedExprKind::Match { scrutinee, arms } => {
                let scrut_code = self.render_expr(emitter, scrutinee);
                let mut dispatch = format!("match {} {{ ", scrut_code);
                for arm in arms {
                    let arm_state = self.new_state();
                    let saved_vars = self.var_to_slot.clone();
                    let saved_assign = self.assign_target.clone();
                    let pat_str = render_pattern_string(&arm.pattern);
                    let guard_str = arm
                        .guard
                        .as_ref()
                        .map(|g| format!(" if {}", self.render_expr(emitter, g)))
                        .unwrap_or_default();
                    dispatch.push_str(&format!(
                        "{}{} => self.__lust_state = {}, ",
                        pat_str, guard_str, arm_state
                    ));
                    self.compile(emitter, &arm.body, arm_state, next);
                    self.var_to_slot = saved_vars;
                    self.assign_target = saved_assign;
                }
                dispatch.push('}');
                self.states[state].push_str(&dispatch);
            }
            _ => {
                let code = self.render_expr(emitter, expr);
                self.states[state]
                    .push_str(&format!("let _ = {}; self.__lust_state = {};", code, next));
            }
        }
    }
}

fn render_pattern_string(pattern: &TypedPattern) -> String {
    match pattern {
        TypedPattern::Wildcard { .. } => "_".to_owned(),
        TypedPattern::Binding(binding) => rust_value_ident(&binding.name),
        TypedPattern::Literal { value, .. } => match value {
            crate::typed::LiteralPatternValue::Integer(raw) => raw.clone(),
            crate::typed::LiteralPatternValue::Char(ch) => emit_char_literal(*ch),
            crate::typed::LiteralPatternValue::Bool(flag) => flag.to_string(),
            crate::typed::LiteralPatternValue::String(text) => escape_string(text),
        },
        TypedPattern::Variant {
            enum_name,
            variant,
            fields,
            named_fields,
            rest,
            ..
        } => {
            let head = format!(
                "{}::{}",
                rust_type_path(enum_name),
                rust_type_ident(variant)
            );
            if !named_fields.is_empty() || *rest {
                let mut parts: Vec<String> = named_fields
                    .iter()
                    .zip(fields.iter())
                    .map(|(n, p)| format!("{}: {}", rust_value_ident(n), render_pattern_string(p)))
                    .collect();
                if *rest {
                    parts.push("..".to_owned());
                }
                format!("{} {{ {} }}", head, parts.join(", "))
            } else if fields.is_empty() {
                head
            } else {
                let inner: Vec<String> = fields.iter().map(render_pattern_string).collect();
                format!("{}({})", head, inner.join(", "))
            }
        }
        TypedPattern::Struct {
            struct_name,
            fields,
            rest,
            ..
        } => {
            let mut parts: Vec<String> = fields
                .iter()
                .map(|(name, pat)| {
                    format!("{}: {}", rust_value_ident(name), render_pattern_string(pat))
                })
                .collect();
            if *rest {
                parts.push("..".to_owned());
            }
            format!("{} {{ {} }}", rust_type_path(struct_name), parts.join(", "))
        }
        TypedPattern::Tuple { elements, .. } => {
            let inner: Vec<String> = elements.iter().map(render_pattern_string).collect();
            format!("({})", inner.join(", "))
        }
        TypedPattern::Array { elements, .. } => {
            let inner: Vec<String> = elements.iter().map(render_pattern_string).collect();
            format!("[{}]", inner.join(", "))
        }
        TypedPattern::Range {
            start,
            end,
            inclusive,
            ..
        } => {
            let render_lit = |v: &crate::typed::LiteralPatternValue| match v {
                crate::typed::LiteralPatternValue::Integer(raw) => raw.clone(),
                crate::typed::LiteralPatternValue::Char(ch) => emit_char_literal(*ch),
                crate::typed::LiteralPatternValue::Bool(flag) => flag.to_string(),
                crate::typed::LiteralPatternValue::String(text) => escape_string(text),
            };
            format!(
                "{}{}{}",
                render_lit(start),
                if *inclusive { "..=" } else { ".." },
                render_lit(end)
            )
        }
        TypedPattern::Or { patterns, .. } => {
            let parts: Vec<String> = patterns.iter().map(render_pattern_string).collect();
            parts.join(" | ")
        }
    }
}

fn emit_generator(emitter: &mut Emitter, func: &CheckedFunction, elem_ty: &Type) {
    let gen_id = emitter.tco_counter;
    emitter.tco_counter += 1;
    let struct_name = format!("LustGen{}", gen_id);
    let mut builder = GenBuilder {
        states: Vec::new(),
        slots: Vec::new(),
        var_to_slot: HashMap::new(),
        assign_target: HashMap::new(),
        loop_stack: Vec::new(),
        done_state: 0,
        extra_counter: 0,
        hoisted_letrecs: Vec::new(),
    };
    let mut param_fields = Vec::new();
    for param in &func.params {
        let field = format!("__lust_p_{}", rust_value_ident(&param.name));
        builder
            .var_to_slot
            .insert(param.name.clone(), field.clone());
        builder
            .assign_target
            .insert(param.name.clone(), format!("self.{}", field));
        param_fields.push((field, param.ty.clone()));
    }
    let entry = builder.new_state();
    let done = builder.new_state();
    builder.done_state = done;
    builder.states[done] = "return None;".to_owned();
    builder.compile(emitter, &func.body, entry, done);

    let vis = if func.public && emitter.export_pub {
        "pub "
    } else if func.public {
        "pub(crate) "
    } else {
        ""
    };
    let type_params_decl = generic_params_with_lifetimes(&func.lifetimes, &func.type_params, false);
    let mut impl_args: Vec<String> = func
        .lifetimes
        .iter()
        .map(|lt| crate::types::rust_lifetime_ident(lt))
        .collect();
    impl_args.extend(func.type_params.iter().map(|p| rust_type_ident(&p.name)));
    let type_args = if impl_args.is_empty() {
        String::new()
    } else {
        format!("<{}>", impl_args.join(", "))
    };
    let struct_ty = format!("{}{}", struct_name, type_args);
    emitter.writeln("#[allow(dead_code)]");
    emitter.writeln(&format!(
        "{}struct {}{} {{",
        vis, struct_name, type_params_decl
    ));
    emitter.writeln("    __lust_state: usize,");
    for (field, ty) in &param_fields {
        emitter.writeln(&format!("    {}: {},", field, ty.rust_name()));
    }
    for (slot, ty) in &builder.slots {
        emitter.writeln(&format!("    {}: Option<{}>,", slot, ty.rust_name()));
    }
    emitter.writeln("}");
    emitter.writeln(&format!(
        "#[allow(dead_code)]\nimpl{} std::iter::Iterator for {} {{",
        type_params_decl, struct_ty
    ));
    emitter.writeln(&format!("    type Item = {};", elem_ty.rust_name()));
    emitter.writeln(&format!(
        "    fn next(&mut self) -> Option<{}> {{",
        elem_ty.rust_name()
    ));
    for hoisted in &builder.hoisted_letrecs {
        emitter.write(hoisted);
    }
    emitter.writeln("        loop {");
    emitter.writeln("            match self.__lust_state {");
    for (id, body) in builder.states.iter().enumerate() {
        emitter.writeln(&format!("                {} => {{ {} }}", id, body));
    }
    emitter.writeln("                _ => return None,");
    emitter.writeln("            }");
    emitter.writeln("        }");
    emitter.writeln("    }");
    emitter.writeln("}");
    let fn_params: Vec<String> = func
        .params
        .iter()
        .map(|p| format!("{}: {}", rust_value_ident(&p.name), p.ty.rust_name()))
        .collect();
    emitter.writeln("#[allow(dead_code)]");
    emitter.writeln(&format!(
        "{}fn {}{}({}) -> {} {{",
        vis,
        rust_value_ident(&func.name),
        type_params_decl,
        fn_params.join(", "),
        struct_ty
    ));
    emitter.writeln(&format!("    {} {{", struct_name));
    emitter.writeln("        __lust_state: 0,");
    for (param, (field, _)) in func.params.iter().zip(&param_fields) {
        emitter.writeln(&format!(
            "        {}: {},",
            field,
            rust_value_ident(&param.name)
        ));
    }
    for (slot, _) in &builder.slots {
        emitter.writeln(&format!("        {}: None,", slot));
    }
    emitter.writeln("    }");
    emitter.writeln("}\n");
}

fn emit_mutual_top_level_group(
    emitter: &mut Emitter,
    root_module: &str,
    members: &[&CheckedFunction],
    member_keys: &HashMap<String, (usize, &[CheckedParam])>,
) {
    let id = emitter.tco_counter;
    emitter.tco_counter += 1;
    let state_enum = format!("LustTcoState{}", id);
    let dispatch_fn = format!("__lust_tco_dispatch_{}", id);
    let first = members[0];
    let has_explicit_lt = !first.lifetimes.is_empty();
    let any_borrow = first.return_type.contains_borrow()
        || members
            .iter()
            .any(|m| m.params.iter().any(|p| p.ty.contains_borrow()));
    let (lifetime, unified_lt) = if has_explicit_lt {
        (RustLifetimeMode::Elided, false)
    } else if any_borrow {
        (RustLifetimeMode::Unified("'__lust".to_owned()), true)
    } else {
        (RustLifetimeMode::Elided, false)
    };
    let (enum_generics, enum_type_args, enum_input_mode) = mutual_state_enum_signature(
        &first.lifetimes,
        &first.type_params,
        &members
            .iter()
            .map(|m| m.params.as_slice())
            .collect::<Vec<_>>(),
        has_explicit_lt,
    );
    let dispatch_generics =
        generic_params_with_lifetimes(&first.lifetimes, &first.type_params, unified_lt);

    emitter.writeln("#[allow(dead_code)]");
    emitter.writeln(&format!("enum {}{} {{", state_enum, enum_generics));
    emitter.indent += 1;
    for (variant_idx, member) in members.iter().enumerate() {
        emitter.write_indent();
        emitter.write(&format!("S{}", variant_idx));
        if !member.params.is_empty() {
            emitter.write("(");
            for (p_idx, param) in member.params.iter().enumerate() {
                if p_idx > 0 {
                    emitter.write(", ");
                }
                emitter.write(&param.ty.rust_name_with_lifetime(enum_input_mode.clone()));
            }
            emitter.write(")");
        }
        emitter.writeln(",");
    }
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");

    emitter.writeln("#[allow(dead_code)]");
    emitter.write(&format!(
        "fn {}{}(mut __lust_tco_state: {}{}) -> ",
        dispatch_fn, dispatch_generics, state_enum, enum_type_args
    ));
    emitter.write(&first.return_type.rust_name_with_lifetime(lifetime));
    emitter.writeln(" {");
    emitter.indent += 1;
    emitter.write_indent();
    emitter.writeln("loop {");
    emitter.indent += 1;
    emitter.write_indent();
    emitter.writeln("match __lust_tco_state {");
    emitter.indent += 1;
    let target = TcoTarget::MutualTopLevel {
        state_enum: &state_enum,
        members: member_keys,
    };
    for (variant_idx, member) in members.iter().enumerate() {
        emitter.write_indent();
        emitter.write(&format!("{}::S{}", state_enum, variant_idx));
        if !member.params.is_empty() {
            emitter.write("(");
            for (p_idx, param) in member.params.iter().enumerate() {
                if p_idx > 0 {
                    emitter.write(", ");
                }
                emitter.write_spanned(&rust_value_ident(&param.name), param.name_span);
            }
            emitter.write(")");
        }
        emitter.writeln(" => {");
        emitter.indent += 1;
        emitter.emit_tco_body(&member.body, &target);
        emitter.indent -= 1;
        emitter.write_indent();
        emitter.writeln("}");
    }
    emitter.indent -= 1;
    emitter.write_indent();
    emitter.writeln("}");
    emitter.indent -= 1;
    emitter.write_indent();
    emitter.writeln("}");
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");

    for (variant_idx, member) in members.iter().enumerate() {
        let _key = fn_canonical_key(root_module, member);
        let (fn_lt, fn_in_mode) = if !member.lifetimes.is_empty() {
            (RustLifetimeMode::Elided, RustLifetimeMode::Elided)
        } else {
            let mode = signature_lifetime_mode(&member.params, &member.return_type);
            (mode.clone(), input_lifetime_mode(mode))
        };
        emitter.writeln("#[allow(dead_code)]");
        emitter.write(vis_prefix(member.public, emitter.export_pub));
        emitter.write("fn ");
        emitter.write_spanned(&rust_value_ident(&member.name), member.span);
        emitter.write(&generic_params_with_lifetimes(
            &member.lifetimes,
            &member.type_params,
            member.lifetimes.is_empty() && matches!(fn_lt, RustLifetimeMode::Unified(_)),
        ));
        emitter.write("(");
        for (p_idx, param) in member.params.iter().enumerate() {
            if p_idx > 0 {
                emitter.write(", ");
            }
            emitter.write_spanned(&rust_value_ident(&param.name), param.name_span);
            emitter.write(": ");
            emitter.write_spanned(
                &param.ty.rust_impl_fn_name_with_lifetime(fn_in_mode.clone()),
                param.type_span,
            );
        }
        emitter.write(") -> ");
        emitter.write_spanned(
            &member.return_type.rust_impl_fn_name_with_lifetime(fn_lt),
            member.span,
        );
        emitter.writeln(" {");
        emitter.indent += 1;
        emitter.write_indent();
        emitter.write(&format!("{}(", dispatch_fn));
        emitter.write(&format!("{}::S{}", state_enum, variant_idx));
        if !member.params.is_empty() {
            emitter.write("(");
            for (p_idx, param) in member.params.iter().enumerate() {
                if p_idx > 0 {
                    emitter.write(", ");
                }
                emitter.write(&rust_value_ident(&param.name));
            }
            emitter.write(")");
        }
        emitter.writeln(")");
        emitter.indent -= 1;
        emitter.writeln("}");
        emitter.writeln("");
    }
}

fn emit_function(emitter: &mut Emitter, function: &CheckedFunction, fn_key: &str) {
    // Externs have no optimizable body; async fns and foreign-ABI exports
    // must keep their exact signature and body shape, so none of them
    // participate in tail-call optimization.
    let tco_excluded =
        function.extern_spec.is_some() || function.async_fn || function.export_kind.is_some();
    let (lifetime, input_mode) = if !function.lifetimes.is_empty() {
        (RustLifetimeMode::Elided, RustLifetimeMode::Elided)
    } else {
        let mode = signature_lifetime_mode(&function.params, &function.return_type);
        (mode.clone(), input_lifetime_mode(mode))
    };
    let self_tco = if tco_excluded {
        None
    } else {
        analyze_self_tco(&function.body, &function.params, &|expr| match &expr.kind {
            TypedExprKind::Call {
                function: callee,
                args,
                through_trait: None,
                ..
            } if callee == fn_key => Some(args.as_slice()),
            _ => None,
        })
    };
    if function.is_test {
        emitter.writeln("#[allow(dead_code)]");
    }
    // Foreign-ABI declarations precede the Lust-visible wrapper so the
    // emitted module reads import-then-bind.
    match function
        .extern_spec
        .as_ref()
        .map(|spec| spec.kind.clone())
        .unwrap_or(ExternKind::Rust)
    {
        ExternKind::Js => {
            emitter.writeln("#[wasm_bindgen::prelude::wasm_bindgen]");
            emitter.writeln("unsafe extern \"C\" {");
            emitter.indent += 1;
            emitter.write_indent();
            emitter.writeln(&format!(
                "#[wasm_bindgen(js_name = {})]",
                escape_string(
                    &function
                        .extern_spec
                        .as_ref()
                        .map(|spec| spec.target.clone())
                        .unwrap_or_default()
                )
            ));
            emitter.write_indent();
            emitter.write(&format!("fn {}(", js_extern_import_ident(function)));
            for (index, param) in function.params.iter().enumerate() {
                if index > 0 {
                    emitter.write(", ");
                }
                emitter.write(&rust_value_ident(&param.name));
                emitter.write(": ");
                emitter.write(&param.ty.rust_name());
            }
            emitter.write(")");
            if !matches!(function.return_type, Type::Unit) {
                emitter.write(" -> ");
                emitter.write(&function.return_type.rust_name());
            }
            emitter.writeln(";");
            emitter.indent -= 1;
            emitter.writeln("}");
            emitter.writeln("");
        }
        ExternKind::C => {
            emitter.writeln("unsafe extern \"C\" {");
            emitter.indent += 1;
            emitter.write_indent();
            emitter.writeln(&format!(
                "#[link_name = {}]",
                escape_string(
                    &function
                        .extern_spec
                        .as_ref()
                        .map(|spec| spec.target.clone())
                        .unwrap_or_default()
                )
            ));
            emitter.write_indent();
            emitter.write(&format!("fn {}(", c_extern_import_ident(function)));
            for (index, param) in function.params.iter().enumerate() {
                if index > 0 {
                    emitter.write(", ");
                }
                emitter.write(&rust_value_ident(&param.name));
                emitter.write(": ");
                emitter.write(&param.ty.rust_name());
            }
            emitter.write(")");
            if !matches!(function.return_type, Type::Unit) {
                emitter.write(" -> ");
                emitter.write(&function.return_type.rust_name());
            }
            emitter.writeln(";");
            emitter.indent -= 1;
            emitter.writeln("}");
            emitter.writeln("");
        }
        _ => {}
    }
    if let Some(ExportKind::Js) = function.export_kind {
        emitter.writeln("#[wasm_bindgen::prelude::wasm_bindgen]");
    }
    if function.export_kind == Some(ExportKind::C) {
        emitter.writeln("#[unsafe(no_mangle)]");
    }
    // Foreign exports are real symbols: they must be `pub`, independent of
    // the library-crate visibility flag.
    match function.export_kind {
        Some(ExportKind::C) => emitter.write("pub extern \"C\" "),
        Some(ExportKind::Js) => emitter.write("pub "),
        None => emitter.write(vis_prefix(function.public, emitter.export_pub)),
    }
    if function.async_fn {
        emitter.write("async ");
    }
    emitter.write("fn ");
    let emitted_name = if function.is_test {
        format!("lust_test_{}", rust_value_ident(&function.name))
    } else {
        rust_value_ident(&function.name)
    };
    emitter.write_spanned(&emitted_name, function.span);
    emitter.write(&generic_params_with_lifetimes(
        &function.lifetimes,
        &function.type_params,
        function.lifetimes.is_empty() && matches!(lifetime, RustLifetimeMode::Unified(_)),
    ));
    emitter.write("(");
    for (index, param) in function.params.iter().enumerate() {
        if index > 0 {
            emitter.write(", ");
        }
        if self_tco.as_ref().is_some_and(|changed| changed[index]) {
            emitter.write("mut ");
        }
        emitter.write_spanned(&rust_value_ident(&param.name), param.name_span);
        emitter.write(": ");
        let mut rendered = param.ty.rust_impl_fn_name_with_lifetime(input_mode.clone());
        if param.static_fn {
            rendered.push_str(" + 'static");
        }
        emitter.write_spanned(&rendered, param.type_span);
    }
    emitter.write(") -> ");
    emitter.write_spanned(
        &function
            .return_type
            .rust_impl_fn_name_with_lifetime(lifetime),
        function.span,
    );
    emitter.writeln(" {");
    emitter.indent += 1;
    if let Some(spec) = &function.extern_spec {
        let args = function
            .params
            .iter()
            .map(|param| rust_value_ident(&param.name))
            .collect::<Vec<_>>();
        match spec.kind {
            ExternKind::Js => {
                emitter.write_indent();
                emitter.write(&format!("{}(", js_extern_import_ident(function)));
                emitter.write(&args.join(", "));
                emitter.writeln(")");
            }
            ExternKind::C => {
                emitter.write_indent();
                emitter.write("unsafe {");
                emitter.write(&format!("{}(", c_extern_import_ident(function)));
                emitter.write(&args.join(", "));
                emitter.writeln(") }");
            }
            ExternKind::Method => {
                emitter.write_indent();
                if let Some(receiver) = args.first() {
                    emitter.write(&format!("({}).{}(", receiver, spec.target));
                    emitter.write(&args[1..].join(", "));
                    emitter.writeln(")");
                } else {
                    emitter.writeln("()");
                }
            }
            ExternKind::Rust | ExternKind::Async => {
                emitter.write_indent();
                emitter.write(&format!("{}(", spec.target));
                emitter.write(&args.join(", "));
                if spec.kind == ExternKind::Async {
                    emitter.write(").await");
                } else {
                    emitter.write(")");
                }
                emitter.writeln("");
            }
        }
    } else if let Some(changed) = self_tco {
        emitter.emit_self_tco_loop(
            &function.body,
            &function.params,
            &changed,
            TcoTarget::SelfTopLevel {
                fn_key,
                params: &function.params,
                changed: &changed,
            },
        );
    } else {
        emitter.emit_function_body(&function.body);
    }
    emitter.indent -= 1;
    emitter.writeln("}");
    emitter.writeln("");
}

/// Rust-side name of the `wasm_bindgen` import backing a `(js ...)` extern.
fn js_extern_import_ident(function: &CheckedFunction) -> String {
    format!("__lust_js_{}", rust_value_ident(&function.name))
}

/// Rust-side name of the `extern "C"` declaration backing a `(c ...)` extern.
fn c_extern_import_ident(function: &CheckedFunction) -> String {
    format!("__lust_c_{}", rust_value_ident(&function.name))
}

// Marker traits like Clone and PartialEq live in the Rust prelude, but
// Display and Debug do not; emitted bounds always use fully-qualified paths.
fn rust_trait_path(name: &str) -> String {
    match name {
        "Display" => "std::fmt::Display".to_string(),
        "Debug" => "std::fmt::Debug".to_string(),
        // Hash lives in std::hash, not the prelude — same qualification
        // reason as Display/Debug.
        "Hash" => "std::hash::Hash".to_string(),
        "Clone" | "Copy" | "PartialEq" | "Eq" | "PartialOrd" | "Ord" => name.to_string(),
        // User-defined traits carry canonical module keys; emit as paths.
        other => rust_type_path(other),
    }
}

fn generic_parts_with_lifetimes(
    lifetimes: &[String],
    type_params: &[CheckedTypeParam],
    unified_lifetime: bool,
) -> Vec<String> {
    let mut parts = Vec::new();
    if unified_lifetime {
        parts.push("'__lust".to_owned());
    }
    for lt in lifetimes {
        parts.push(crate::types::rust_lifetime_ident(lt));
    }
    parts.extend(type_params.iter().map(|param| {
        if param.bounds.is_empty() {
            rust_type_ident(&param.name)
        } else {
            // Hash implies Eq in Lust's capability algebra, but not in
            // Rust — expand it at emission so `K: Hash` alone satisfies the
            // table's `Eq + Hash` requirement. A user-written explicit Eq
            // bound alongside is deduplicated.
            let mut paths: Vec<String> = param
                .bounds
                .iter()
                .map(|bound| {
                    if bound.external {
                        bound.name.clone()
                    } else {
                        rust_trait_path(&bound.name)
                    }
                })
                .collect();
            if param.bounds.iter().any(|bound| bound.name == "Hash")
                && !param.bounds.iter().any(|bound| bound.name == "Eq")
            {
                paths.push("Eq".to_owned());
            }
            format!("{}: {}", rust_type_ident(&param.name), paths.join(" + "))
        }
    }));
    parts
}

fn generic_params_with_lifetimes(
    lifetimes: &[String],
    type_params: &[CheckedTypeParam],
    unified_lifetime: bool,
) -> String {
    let parts = generic_parts_with_lifetimes(lifetimes, type_params, unified_lifetime);
    if parts.is_empty() {
        String::new()
    } else {
        format!("<{}>", parts.join(", "))
    }
}

fn mutual_state_enum_signature(
    lifetimes: &[String],
    type_params: &[CheckedTypeParam],
    member_params: &[&[CheckedParam]],
    has_explicit_lt: bool,
) -> (String, String, RustLifetimeMode) {
    let mut used_lts = Vec::new();
    let mut used_tps = Vec::new();
    let mut any_param_borrow = false;
    for params in member_params {
        for param in *params {
            crate::types::lifetime_names(&param.ty, &mut used_lts);
            crate::types::type_param_names(&param.ty, &mut used_tps);
            if param.ty.contains_borrow() {
                any_param_borrow = true;
            }
        }
    }
    let enum_lts: Vec<String> = lifetimes
        .iter()
        .filter(|lt| used_lts.iter().any(|u| u == *lt))
        .cloned()
        .collect();
    let enum_tps: Vec<CheckedTypeParam> = type_params
        .iter()
        .filter(|tp| used_tps.iter().any(|u| u == &tp.name))
        .cloned()
        .collect();
    let (enum_unified_lt, enum_input_mode) = if has_explicit_lt {
        (false, RustLifetimeMode::Elided)
    } else if any_param_borrow {
        let mode = RustLifetimeMode::Unified("'__lust".to_owned());
        (true, mode)
    } else {
        (false, RustLifetimeMode::Elided)
    };
    (
        generic_params_with_lifetimes(&enum_lts, &enum_tps, enum_unified_lt),
        generic_type_args_with_lifetimes(&enum_lts, &enum_tps, enum_unified_lt),
        enum_input_mode,
    )
}

fn generic_type_args_with_lifetimes(
    lifetimes: &[String],
    type_params: &[CheckedTypeParam],
    unified_lifetime: bool,
) -> String {
    let mut parts = Vec::new();
    if unified_lifetime {
        parts.push("'__lust".to_owned());
    }
    for lt in lifetimes {
        parts.push(crate::types::rust_lifetime_ident(lt));
    }
    for param in type_params {
        parts.push(rust_type_ident(&param.name));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("<{}>", parts.join(", "))
    }
}

fn letrec_lifetime_mode(
    binding: &TypedLetrecBinding,
) -> (RustLifetimeMode, RustLifetimeMode, bool) {
    if !binding.outer_lifetimes.is_empty() {
        (RustLifetimeMode::Elided, RustLifetimeMode::Elided, false)
    } else {
        let mut sig_params = binding.params.clone();
        for cap in &binding.captures {
            if !matches!(cap.mode, CaptureMode::FnRef) {
                let param_ty = match cap.mode {
                    CaptureMode::SharedRef => Type::Ref {
                        mutable: false,
                        inner: Box::new(cap.ty.clone()),
                    },
                    CaptureMode::MutRef => Type::Ref {
                        mutable: true,
                        inner: Box::new(cap.ty.clone()),
                    },
                    _ => cap.ty.clone(),
                };
                sig_params.push(CheckedParam {
                    name: cap.name.clone(),
                    var_id: cap.var_id,
                    ty: param_ty,
                    span: binding.span,
                    name_span: binding.span,
                    type_span: binding.span,
                    static_fn: false,
                });
            }
        }
        let mode = signature_lifetime_mode(&sig_params, &binding.return_type);
        let unified = matches!(mode, RustLifetimeMode::Unified(_));
        (mode.clone(), input_lifetime_mode(mode), unified)
    }
}

fn render_capture_param_type(cap: &LetrecCapture, input_mode: RustLifetimeMode) -> String {
    match cap.mode {
        CaptureMode::ByValue | CaptureMode::ReborrowMut => {
            cap.ty.rust_name_with_lifetime(input_mode)
        }
        CaptureMode::SharedRef => format!("&{}", cap.ty.rust_name_with_lifetime(input_mode)),
        CaptureMode::MutRef => format!("&mut {}", cap.ty.rust_name_with_lifetime(input_mode)),
        CaptureMode::FnRef => format!("&LustLrFn{}", cap.fn_type_param.unwrap_or(0)),
    }
}

enum TcoTarget<'a> {
    SelfTopLevel {
        fn_key: &'a str,
        params: &'a [CheckedParam],
        changed: &'a [bool],
    },
    SelfLetrec {
        letrec_id: usize,
        binding_index: usize,
        params: &'a [CheckedParam],
        changed: &'a [bool],
    },
    MutualTopLevel {
        state_enum: &'a str,
        members: &'a HashMap<String, (usize, &'a [CheckedParam])>,
    },
    MutualLetrec {
        letrec_id: usize,
        state_enum: &'a str,
        members: &'a HashMap<usize, (usize, &'a [CheckedParam])>,
    },
}

fn collect_pattern_names(pattern: &TypedPattern, out: &mut HashSet<String>) {
    match pattern {
        TypedPattern::Binding(binding) => {
            out.insert(binding.name.clone());
        }
        TypedPattern::Variant { fields, .. } => {
            for field in fields {
                collect_pattern_names(field, out);
            }
        }
        TypedPattern::Struct { fields, .. } => {
            for (_, field) in fields {
                collect_pattern_names(field, out);
            }
        }
        TypedPattern::Tuple { elements, .. } | TypedPattern::Array { elements, .. } => {
            for elem in elements {
                collect_pattern_names(elem, out);
            }
        }
        TypedPattern::Range { .. } => {}
        TypedPattern::Or { patterns, .. } => {
            for alt in patterns {
                collect_pattern_names(alt, out);
            }
        }
        TypedPattern::Wildcard { .. } | TypedPattern::Literal { .. } => {}
    }
}

fn is_unchanged_param(param: &CheckedParam, arg: &TypedExpr, shadowed: &HashSet<String>) -> bool {
    !shadowed.contains(&param.name)
        && matches!(&arg.kind, TypedExprKind::Variable(name) if name == &param.name)
}

fn is_safe_borrow_tail_arg(
    arg: &TypedExpr,
    safe_str_params: &HashSet<String>,
    shadowed: &HashSet<String>,
) -> bool {
    match &arg.kind {
        TypedExprKind::String(_) => true,
        TypedExprKind::Variable(name) => !shadowed.contains(name) && safe_str_params.contains(name),
        TypedExprKind::Builtin {
            op: BuiltinOp::Slice,
            args,
        } => args
            .first()
            .is_some_and(|s| is_safe_borrow_tail_arg(s, safe_str_params, shadowed)),
        _ => false,
    }
}

fn param_allows_tco_update(
    param: &CheckedParam,
    arg: &TypedExpr,
    safe_str_params: &HashSet<String>,
    shadowed: &HashSet<String>,
) -> bool {
    if is_unchanged_param(param, arg, shadowed) {
        return true;
    }
    if matches!(arg.ty, Type::Never) {
        return false;
    }
    if param.ty.strip_lifetimes() != arg.ty.strip_lifetimes() {
        return false;
    }
    if matches!(
        param.ty.strip_lifetimes(),
        Type::Fn { .. } | Type::Ref { mutable: true, .. }
    ) {
        return false;
    }
    if param.ty.contains_borrow() {
        return matches!(param.ty.strip_lifetimes(), Type::Str)
            && is_safe_borrow_tail_arg(arg, safe_str_params, shadowed);
    }
    true
}

fn collect_tail_edges(
    expr: &TypedExpr,
    edges: &mut Vec<usize>,
    match_target: &impl Fn(&TypedExpr) -> Option<usize>,
) {
    match &expr.kind {
        TypedExprKind::Do(items) => {
            if let Some(last) = items.last() {
                collect_tail_edges(last, edges, match_target);
            }
        }
        TypedExprKind::Let { body, .. } | TypedExprKind::Letrec { body, .. } => {
            collect_tail_edges(body, edges, match_target);
        }
        TypedExprKind::If {
            then_branch,
            else_branch,
            ..
        } => {
            collect_tail_edges(then_branch, edges, match_target);
            collect_tail_edges(else_branch, edges, match_target);
        }
        TypedExprKind::Match { arms, .. } => {
            for arm in arms {
                collect_tail_edges(&arm.body, edges, match_target);
            }
        }
        TypedExprKind::Return(Some(inner)) => {
            collect_tail_edges(inner, edges, match_target);
        }
        _ => {
            if let Some(target) = match_target(expr)
                && !edges.contains(&target)
            {
                edges.push(target);
            }
        }
    }
}

fn find_tco_sccs(adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    struct Tarjan<'a> {
        adj: &'a [Vec<usize>],
        index: usize,
        indices: Vec<Option<usize>>,
        lowlink: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        sccs: Vec<Vec<usize>>,
    }
    impl Tarjan<'_> {
        fn strongconnect(&mut self, v: usize) {
            let v_idx = self.index;
            self.index += 1;
            self.indices[v] = Some(v_idx);
            self.lowlink[v] = v_idx;
            self.stack.push(v);
            self.on_stack[v] = true;
            for &w in &self.adj[v] {
                if self.indices[w].is_none() {
                    self.strongconnect(w);
                    self.lowlink[v] = self.lowlink[v].min(self.lowlink[w]);
                } else if self.on_stack[w] {
                    self.lowlink[v] = self.lowlink[v].min(self.indices[w].unwrap());
                }
            }
            if self.lowlink[v] == v_idx {
                let mut scc = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack[w] = false;
                    scc.push(w);
                    if w == v {
                        break;
                    }
                }
                scc.sort();
                self.sccs.push(scc);
            }
        }
    }
    let n = adj.len();
    let mut tarjan = Tarjan {
        adj,
        index: 0,
        indices: vec![None; n],
        lowlink: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        sccs: Vec::new(),
    };
    for v in 0..n {
        if tarjan.indices[v].is_none() {
            tarjan.strongconnect(v);
        }
    }
    tarjan.sccs.sort();
    tarjan.sccs
}

fn analyze_self_tco(
    body: &TypedExpr,
    params: &[CheckedParam],
    match_self: &impl Fn(&TypedExpr) -> Option<&[TypedExpr]>,
) -> Option<Vec<bool>> {
    fn walk(
        expr: &TypedExpr,
        params: &[CheckedParam],
        safe_str_params: &HashSet<String>,
        shadowed: &HashSet<String>,
        match_self: &impl Fn(&TypedExpr) -> Option<&[TypedExpr]>,
        changed: &mut [bool],
        found: &mut bool,
    ) -> bool {
        match &expr.kind {
            TypedExprKind::Do(items) => match items.last() {
                Some(last) => walk(
                    last,
                    params,
                    safe_str_params,
                    shadowed,
                    match_self,
                    changed,
                    found,
                ),
                None => true,
            },
            TypedExprKind::Let { bindings, body } => {
                let mut inner = shadowed.clone();
                for b in bindings {
                    inner.insert(b.name.clone());
                }
                walk(
                    body,
                    params,
                    safe_str_params,
                    &inner,
                    match_self,
                    changed,
                    found,
                )
            }
            TypedExprKind::Letrec { body, .. } => walk(
                body,
                params,
                safe_str_params,
                shadowed,
                match_self,
                changed,
                found,
            ),
            TypedExprKind::If {
                then_branch,
                else_branch,
                ..
            } => {
                walk(
                    then_branch,
                    params,
                    safe_str_params,
                    shadowed,
                    match_self,
                    changed,
                    found,
                ) && walk(
                    else_branch,
                    params,
                    safe_str_params,
                    shadowed,
                    match_self,
                    changed,
                    found,
                )
            }
            TypedExprKind::Match { arms, .. } => arms.iter().all(|arm| {
                let mut inner = shadowed.clone();
                collect_pattern_names(&arm.pattern, &mut inner);
                walk(
                    &arm.body,
                    params,
                    safe_str_params,
                    &inner,
                    match_self,
                    changed,
                    found,
                )
            }),
            TypedExprKind::Return(Some(inner)) => walk(
                inner,
                params,
                safe_str_params,
                shadowed,
                match_self,
                changed,
                found,
            ),
            _ => {
                if let Some(args) = match_self(expr) {
                    if args.len() != params.len() {
                        return false;
                    }
                    for (idx, (param, arg)) in params.iter().zip(args.iter()).enumerate() {
                        if !param_allows_tco_update(param, arg, safe_str_params, shadowed) {
                            return false;
                        }
                        if !is_unchanged_param(param, arg, shadowed) {
                            changed[idx] = true;
                        }
                    }
                    *found = true;
                }
                true
            }
        }
    }

    let safe_str_params: HashSet<String> = params
        .iter()
        .filter(|p| matches!(p.ty.strip_lifetimes(), Type::Str))
        .map(|p| p.name.clone())
        .collect();
    let mut changed = vec![false; params.len()];
    let mut found = false;
    let ok = walk(
        body,
        params,
        &safe_str_params,
        &HashSet::new(),
        match_self,
        &mut changed,
        &mut found,
    );
    (ok && found).then_some(changed)
}

fn check_mutual_tail_args<'a>(
    body: &'a TypedExpr,
    safe_str_params: &HashSet<String>,
    shadowed: &HashSet<String>,
    match_member: &impl Fn(&'a TypedExpr) -> Option<(&'a [CheckedParam], &'a [TypedExpr])>,
) -> bool {
    match &body.kind {
        TypedExprKind::Do(items) => match items.last() {
            Some(last) => check_mutual_tail_args(last, safe_str_params, shadowed, match_member),
            None => true,
        },
        TypedExprKind::Let { bindings, body } => {
            let mut inner = shadowed.clone();
            for b in bindings {
                inner.insert(b.name.clone());
            }
            check_mutual_tail_args(body, safe_str_params, &inner, match_member)
        }
        TypedExprKind::Letrec { body, .. } => {
            check_mutual_tail_args(body, safe_str_params, shadowed, match_member)
        }
        TypedExprKind::If {
            then_branch,
            else_branch,
            ..
        } => {
            check_mutual_tail_args(then_branch, safe_str_params, shadowed, match_member)
                && check_mutual_tail_args(else_branch, safe_str_params, shadowed, match_member)
        }
        TypedExprKind::Match { arms, .. } => arms.iter().all(|arm| {
            let mut inner = shadowed.clone();
            collect_pattern_names(&arm.pattern, &mut inner);
            check_mutual_tail_args(&arm.body, safe_str_params, &inner, match_member)
        }),
        TypedExprKind::Return(Some(inner)) => {
            check_mutual_tail_args(inner, safe_str_params, shadowed, match_member)
        }
        _ => {
            if let Some((target_params, args)) = match_member(body) {
                if args.len() != target_params.len() {
                    return false;
                }
                for (param, arg) in target_params.iter().zip(args.iter()) {
                    if matches!(arg.ty, Type::Never)
                        || param.ty.strip_lifetimes() != arg.ty.strip_lifetimes()
                    {
                        return false;
                    }
                    if param.ty.contains_borrow()
                        && !(matches!(param.ty.strip_lifetimes(), Type::Str)
                            && is_safe_borrow_tail_arg(arg, safe_str_params, shadowed))
                    {
                        return false;
                    }
                }
            }
            true
        }
    }
}

fn same_type_params(a: &[CheckedTypeParam], b: &[CheckedTypeParam]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(pa, pb)| {
            pa.name == pb.name
                && pa.bounds.len() == pb.bounds.len()
                && pa
                    .bounds
                    .iter()
                    .zip(pb.bounds.iter())
                    .all(|(ba, bb)| ba.name == bb.name)
        })
}

fn params_mutual_safe(params: &[CheckedParam]) -> bool {
    params.iter().all(|p| {
        let stripped = p.ty.strip_lifetimes();
        !matches!(stripped, Type::Fn { .. } | Type::Ref { mutable: true, .. })
            && (!p.ty.contains_borrow() || matches!(stripped, Type::Str))
    })
}

fn mutual_top_level_eligible<'a>(
    members: &[&'a CheckedFunction],
    member_keys: &HashMap<String, (usize, &'a [CheckedParam])>,
) -> bool {
    let first = members[0];
    if members.iter().any(|m| {
        m.extern_spec.is_some()
            || m.async_fn
            || m.export_kind.is_some()
            || m.return_type.strip_lifetimes() != first.return_type.strip_lifetimes()
            || m.lifetimes != first.lifetimes
            || !same_type_params(&m.type_params, &first.type_params)
            || !params_mutual_safe(&m.params)
            || m.params.iter().any(|p| p.static_fn)
    }) {
        return false;
    }
    members.iter().all(|m| {
        let safe_str: HashSet<String> = m
            .params
            .iter()
            .filter(|p| matches!(p.ty.strip_lifetimes(), Type::Str))
            .map(|p| p.name.clone())
            .collect();
        check_mutual_tail_args(
            &m.body,
            &safe_str,
            &HashSet::new(),
            &|expr| match &expr.kind {
                TypedExprKind::Call {
                    function,
                    args,
                    through_trait: None,
                    ..
                } => member_keys
                    .get(function)
                    .map(|&(_, params)| (params, args.as_slice())),
                _ => None,
            },
        )
    })
}

fn mutual_letrec_eligible<'a>(
    letrec_id: usize,
    members: &[(usize, &'a TypedLetrecBinding)],
    member_map: &HashMap<usize, (usize, &'a [CheckedParam])>,
) -> bool {
    let first = members[0].1;
    let first_caps: Vec<(usize, CaptureMode, Option<usize>)> = first
        .captures
        .iter()
        .map(|c| (c.var_id, c.mode, c.fn_type_param))
        .collect();
    if members.iter().any(|(_, m)| {
        let caps: Vec<(usize, CaptureMode, Option<usize>)> = m
            .captures
            .iter()
            .map(|c| (c.var_id, c.mode, c.fn_type_param))
            .collect();
        m.return_type.strip_lifetimes() != first.return_type.strip_lifetimes()
            || m.outer_lifetimes != first.outer_lifetimes
            || !same_type_params(&m.outer_type_params, &first.outer_type_params)
            || caps != first_caps
            || !params_mutual_safe(&m.params)
    }) {
        return false;
    }
    members.iter().all(|(_, m)| {
        let safe_str: HashSet<String> = m
            .params
            .iter()
            .filter(|p| matches!(p.ty.strip_lifetimes(), Type::Str))
            .map(|p| p.name.clone())
            .collect();
        check_mutual_tail_args(
            &m.body,
            &safe_str,
            &HashSet::new(),
            &|expr| match &expr.kind {
                TypedExprKind::LetrecCall {
                    letrec_id: call_lr,
                    binding_index,
                    args,
                    ..
                } if *call_lr == letrec_id => member_map
                    .get(binding_index)
                    .map(|&(_, params)| (params, args.as_slice())),
                _ => None,
            },
        )
    })
}

/// Choose the implicit lifetime rendering for a function-like signature.
/// Surface lifetimes are erased in v0. When a return type contains a borrow
/// and at least one input does, every syntactically visible borrow shares
/// one synthetic lifetime — a conservative analogue of writing the same
/// lifetime on the relevant Rust parameters. If no input can provide the
/// borrow, only a static return can possibly be valid, so the output is
/// rendered that way and rustc remains the final authority.
fn signature_lifetime_mode(
    params: &[crate::typed::CheckedParam],
    return_type: &Type,
) -> RustLifetimeMode {
    if !return_type.contains_borrow() {
        RustLifetimeMode::Elided
    } else if params.iter().any(|param| param.ty.contains_borrow()) {
        RustLifetimeMode::Unified("'__lust".to_owned())
    } else {
        RustLifetimeMode::Static
    }
}

fn input_lifetime_mode(mode: RustLifetimeMode) -> RustLifetimeMode {
    match mode {
        RustLifetimeMode::Unified(name) => RustLifetimeMode::Unified(name),
        RustLifetimeMode::Elided | RustLifetimeMode::Static => RustLifetimeMode::Elided,
    }
}

fn constructor_path(name: &str, type_args: &[Type]) -> String {
    if type_args.is_empty() {
        rust_type_path(name)
    } else {
        format!(
            "{}::<{}>",
            rust_type_path(name),
            type_args
                .iter()
                .map(Type::rust_name)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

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
    stream_helpers_used: bool,
    run_program_helper_used: bool,
    block_on_helper_used: bool,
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

impl Emitter {
    /// Register a concrete higher-ranked closure boxing helper. rustc often
    /// cannot infer HRTB closure signatures through a direct Box::new + cast,
    /// while a generic function bound guides the same inference correctly.
    fn box_helper_name(&mut self, ty: &Type) -> Option<String> {
        let needs_hrtb_guidance = match ty {
            Type::Fn { ret, .. } => ret.contains_borrow(),
            _ => false,
        };
        if !needs_hrtb_guidance {
            return None;
        }
        let mut type_params = Vec::new();
        crate::types::type_param_names(ty, &mut type_params);
        if type_params.iter().any(|param| param == "Self") {
            return None;
        }
        let index = match self.box_helpers.iter().position(|existing| existing == ty) {
            Some(index) => index,
            None => {
                self.box_helpers.push(ty.clone());
                self.box_helpers.len() - 1
            }
        };
        Some(format!("__lust_box_fn{}", index))
    }

    fn position(&self) -> usize {
        self.output.len()
    }

    fn write(&mut self, text: &str) {
        self.output.push_str(text);
    }

    fn writeln(&mut self, text: &str) {
        self.output.push_str(text);
        self.output.push('\n');
    }

    fn write_indent(&mut self) {
        for _ in 0..self.indent {
            self.output.push_str("    ");
        }
    }

    fn record(&mut self, start: usize, span: Span) {
        let end = self.position();
        if end > start {
            let expansion_stack = self
                .expansion_indices
                .get(&self.current_file)
                .and_then(|index| index.get(&(span.start, span.end)))
                .cloned()
                .unwrap_or_default();
            self.segments.push(SourceSegment {
                rust_start: start,
                rust_end: end,
                source_span: span,
                file: self.current_file.clone(),
                expansion_stack,
            });
        }
    }

    fn write_spanned(&mut self, text: &str, span: Span) {
        let start = self.position();
        self.write(text);
        self.record(start, span);
    }

    fn emit_function_body(&mut self, body: &TypedExpr) {
        let items = match &body.kind {
            TypedExprKind::Do(items) => items.clone(),
            _ => vec![body.clone()],
        };
        for (index, item) in items.iter().enumerate() {
            self.write_indent();
            self.emit_expr(item);
            if index + 1 != items.len() {
                self.write(";");
            }
            self.write("\n");
        }
        if items.is_empty() {
            self.write_indent();
            self.write("()\n");
        }
    }

    /// Emit a non-receiver string operand. Owned strings need an explicit
    /// borrow at Pattern/AsRef/&str positions; str and reference operands
    /// are already borrowed, and std's forwarding impls accept `&&str`
    /// uniformly, so no other case needs adjustment.
    fn emit_string_operand(&mut self, arg: &TypedExpr) {
        if matches!(arg.ty, crate::types::Type::String) {
            self.write("(&");
            self.emit_expr(arg);
            self.write(")");
        } else {
            self.emit_expr(arg);
        }
    }

    /// Emit a standard-library builtin. String receivers emit as method
    /// calls, which auto-borrow in Rust — operands are never consumed.
    /// Text-constructing results are owned; the v0 stdlib does not expose
    /// substring-style borrowing results. I/O and parsing operations bind borrowed operands
    /// into temporaries so they evaluate once and can appear in error text.
    fn emit_builtin(&mut self, op: crate::typed::BuiltinOp, args: &[TypedExpr]) {
        use crate::typed::BuiltinOp::*;
        match op {
            Lines | Split | SplitWhitespace => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").");
                if op == Split {
                    self.write("split(");
                    self.emit_string_operand(&args[1]);
                    self.write(")");
                } else if op == SplitWhitespace {
                    self.write("split_whitespace()");
                } else {
                    self.write("lines()");
                }
                self.write(".map(|piece| piece.to_string()).collect::<Vec<String>>()");
            }
            Join => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").join(");
                self.emit_string_operand(&args[1]);
                self.write(")");
            }
            Trim => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").trim().to_string()");
            }
            Replace => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").replace(");
                self.emit_string_operand(&args[1]);
                self.write(", ");
                self.emit_string_operand(&args[2]);
                self.write(")");
            }
            Contains | StartsWith | EndsWith => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").");
                self.write(match op {
                    Contains => "contains(",
                    StartsWith => "starts_with(",
                    _ => "ends_with(",
                });
                self.emit_string_operand(&args[1]);
                self.write(")");
            }
            Slice => {
                // Character-indexed slicing through the crate-root helper:
                // indices count Unicode scalar values, so a slice can never
                // split inside a multi-byte character. The operand passes
                // borrowed (never consumed, per the string-builtin
                // invariant) and the result borrows from it — the first
                // borrowing builtin result, rustc enforcing lifetimes.
                self.slice_helper_used = true;
                self.write("crate::__lust_slice(");
                self.emit_string_operand(&args[0]);
                self.write(", ");
                self.emit_expr(&args[1]);
                self.write(", ");
                if args.len() > 2 {
                    self.write("Some(");
                    self.emit_expr(&args[2]);
                    self.write(")");
                } else {
                    self.write("None");
                }
                self.write(")");
            }
            CharLen => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").chars().count()");
            }
            IndexOf => {
                let haystack_base = match &args[0].ty {
                    crate::types::Type::Ref { inner, .. } => inner.as_ref(),
                    other => other,
                };
                if matches!(haystack_base, crate::types::Type::Vec(_)) {
                    self.write("{ let __lust_needle = ");
                    if matches!(args[1].ty, crate::types::Type::Ref { .. }) {
                        self.emit_expr(&args[1]);
                    } else {
                        self.write("&(");
                        self.emit_expr(&args[1]);
                        self.write(")");
                    }
                    self.write("; match (");
                    self.emit_expr(&args[0]);
                    self.write(").iter().position(|__lust_item| __lust_item == __lust_needle) { Some(__lust_idx) => crate::Maybe::Some(__lust_idx), None => crate::Maybe::None } }");
                } else {
                    // find-then-slice coherence: the result counts characters,
                    // matching slice's units. The helper converts Rust's byte
                    // index by counting characters up to the hit — owned
                    // result, so no lifetime question arises, but the helper
                    // keeps the operand evaluation single and the generated
                    // code readable.
                    self.index_of_helper_used = true;
                    self.write("crate::__lust_index_of(");
                    self.emit_string_operand(&args[0]);
                    self.write(", ");
                    self.emit_string_operand(&args[1]);
                    self.write(")");
                }
            }
            Uppercase => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").to_uppercase()");
            }
            Lowercase => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").to_lowercase()");
            }
            Zip | Enumerate => {
                // Rust's own adapters do everything: into_iter consumes,
                // zip truncates at the shorter input, enumerate counts.
                // The Pair construction lets rustc infer both type
                // parameters from the elements — no ascription needed.
                self.write("(");
                self.emit_expr(&args[0]);
                if op == Zip {
                    self.write(").into_iter().zip((");
                    self.emit_expr(&args[1]);
                    self.write(").into_iter()).map(|(first, second)| crate::Pair { first, second }).collect::<Vec<_>>()");
                } else {
                    self.write(").into_iter().enumerate().map(|(first, second)| crate::Pair { first, second }).collect::<Vec<_>>()");
                }
            }
            RunProgram => {
                self.run_program_helper_used = true;
                self.write("crate::__lust_run_program(");
                self.emit_string_operand(&args[0]);
                self.write(", &(");
                self.emit_expr(&args[1]);
                self.write("), ");
                if args.len() == 3 {
                    self.write("Some(");
                    self.emit_string_operand(&args[2]);
                    self.write(")");
                } else {
                    self.write("None");
                }
                self.write(")");
            }
            ReadDir => {
                self.write("{ let __lust_path = ");
                self.emit_string_operand(&args[0]);
                self.write("; match std::fs::read_dir(__lust_path) { Ok(__lust_rd) => { let mut __lust_names = Vec::new(); let mut __lust_err: Option<std::io::Error> = None; for __lust_entry in __lust_rd { match __lust_entry { Ok(__lust_e) => __lust_names.push(__lust_e.file_name().to_string_lossy().into_owned()), Err(e) => { __lust_err = Some(e); break; } } } match __lust_err { Some(e) => crate::Result::Err(format!(\"read-dir '{}': {}\", __lust_path, e)), None => { __lust_names.sort(); crate::Result::Ok(__lust_names) } } }, Err(e) => crate::Result::Err(format!(\"read-dir '{}': {}\", __lust_path, e)) } }");
            }
            ReadFile | WriteFile => {
                // Fallible I/O yields the shared lust Result rather than
                // panicking: the std error is stringified into the Err
                // payload and the caller decides — unwrap for scripts,
                // try/match for real programs.
                self.write("{ let __lust_path = ");
                self.emit_string_operand(&args[0]);
                self.write("; match ");
                if op == ReadFile {
                    self.write("std::fs::read_to_string(__lust_path)");
                } else {
                    self.write("std::fs::write(__lust_path, ");
                    self.emit_string_operand(&args[1]);
                    self.write(")");
                }
                let form = if op == ReadFile {
                    "read-file"
                } else {
                    "write-file"
                };
                self.write(&format!(
                    " {{ Ok(v) => crate::Result::Ok(v), Err(e) => crate::Result::Err(format!(\"{} '{{}}': {{}}\", __lust_path, e)) }} }}",
                    form
                ));
            }
            FileExists => {
                self.write("std::path::Path::new(");
                self.emit_string_operand(&args[0]);
                self.write(").exists()");
            }
            Args => {
                self.write("std::env::args().collect::<Vec<String>>()");
            }
            Exit => {
                self.write("std::process::exit((");
                self.emit_expr(&args[0]);
                self.write(") as i32)");
            }
            ParseInt => {
                // Fallible like the I/O builtins: the Err payload names the
                // offending input, bound once so it is not re-evaluated.
                self.write("{ let __lust_input = ");
                self.emit_string_operand(&args[0]);
                self.write("; match __lust_input.trim().parse::<i64>() { Ok(v) => crate::Result::Ok(v), Err(_) => crate::Result::Err(format!(\"parse-int: invalid integer '{}'\", __lust_input)) } }");
            }
            Chars => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").chars().collect::<Vec<char>>()");
            }
            Digit | Alphabetic | Whitespace => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").");
                self.write(match op {
                    Digit => "is_ascii_digit()",
                    Alphabetic => "is_alphabetic()",
                    _ => "is_whitespace()",
                });
            }
            IntParses => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").trim().parse::<i64>().is_ok()");
            }
            EnvVar => {
                // Absence and non-Unicode both collapse to None — Lust
                // strings are UTF-8, so a non-Unicode value could not
                // round-trip through the language in any case. The lookup
                // allocates: process-global state cannot be borrowed.
                self.write("match std::env::var(");
                self.emit_string_operand(&args[0]);
                self.write(") { Ok(__lust_v) => crate::Maybe::Some(__lust_v), Err(_) => crate::Maybe::None }");
            }
            UnixTimeMs => {
                if self.browser_abi.is_browser() {
                    self.web_host_used = true;
                    self.write("crate::__lust_web::now(true) as i64");
                } else {
                    // Pre-epoch clocks panic rather than reporting silently
                    // wrong data; the branch is impossible on any configured
                    // system.
                    self.write("std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect(\"unix-time-ms: system clock is before the unix epoch\").as_millis() as i64");
                }
            }
            MonoTimeMs => {
                if self.browser_abi.is_browser() {
                    self.web_host_used = true;
                    self.write("crate::__lust_web::now(false) as i64");
                } else {
                    self.mono_time_helper_used = true;
                    self.write("crate::__lust_mono_ms()");
                }
            }
            SleepMs => {
                // Negative durations clamp to zero: the dominant dynamic
                // input is remaining-time arithmetic where negative means
                // already-overdue — Go's time.Sleep semantics exactly.
                self.write("std::thread::sleep(std::time::Duration::from_millis((");
                self.emit_expr(&args[0]);
                self.write(").max(0) as u64))");
            }
            PathJoin => {
                // Joining two valid-UTF-8 components keeps the result
                // valid UTF-8, so the lossy conversion is theoretical-only.
                self.write("std::path::Path::new(");
                self.emit_string_operand(&args[0]);
                self.write(").join(");
                self.emit_string_operand(&args[1]);
                self.write(").to_string_lossy().into_owned()");
            }
            PathParent | PathFileName | PathStem | PathExtension => {
                // to_str() rather than to_string_lossy(): non-Unicode
                // components yield None honestly instead of corrupting
                // data that could never round-trip through UTF-8 strings.
                self.write("match std::path::Path::new(");
                self.emit_string_operand(&args[0]);
                self.write(").");
                self.write(match op {
                    PathParent => "parent()",
                    PathFileName => "file_name()",
                    PathStem => "file_stem()",
                    _ => "extension()",
                });
                self.write(".and_then(|__lust_x| __lust_x.to_str()) { Some(__lust_x) => crate::Maybe::Some(__lust_x.to_string()), None => crate::Maybe::None }");
            }
            IsDir | IsFile => {
                self.write("std::path::Path::new(");
                self.emit_string_operand(&args[0]);
                if op == IsDir {
                    self.write(").is_dir()");
                } else {
                    self.write(").is_file()");
                }
            }
            CreateDirAll | RemoveFile => {
                // Same Result shape as write-file: the Err payload carries
                // the operation, path, and OS error text.
                self.write("{ let __lust_path = ");
                self.emit_string_operand(&args[0]);
                self.write("; match ");
                if op == CreateDirAll {
                    self.write("std::fs::create_dir_all(__lust_path)");
                } else {
                    self.write("std::fs::remove_file(__lust_path)");
                }
                let form = if op == CreateDirAll {
                    "create-dir-all"
                } else {
                    "remove-file"
                };
                self.write(&format!(
                    " {{ Ok(()) => crate::Result::Ok(()), Err(e) => crate::Result::Err(format!(\"{} '{{}}': {{}}\", __lust_path, e)) }} }}",
                    form
                ));
            }
            OpenReader | OpenWriter | OpenAppender => {
                // Handle construction boxes the concrete buffered stream
                // into the trait object immediately — files and stdin share
                // one opaque type because both satisfy BufRead/Write + Send.
                self.write("{ let __lust_path = ");
                self.emit_string_operand(&args[0]);
                self.write("; match ");
                if op == OpenReader {
                    self.write("std::fs::File::open(__lust_path)");
                } else if op == OpenWriter {
                    self.write("std::fs::File::create(__lust_path)");
                } else {
                    self.write(
                        "std::fs::OpenOptions::new().append(true).create(true).open(__lust_path)",
                    );
                }
                let (form, trait_object) = if op == OpenReader {
                    ("open-reader", "std::io::BufRead")
                } else {
                    (
                        if op == OpenWriter {
                            "open-writer"
                        } else {
                            "open-appender"
                        },
                        "std::io::Write",
                    )
                };
                let wrapper = if op == OpenReader {
                    "std::io::BufReader::new"
                } else {
                    "std::io::BufWriter::new"
                };
                self.write(&format!(
                    " {{ Ok(v) => crate::Result::Ok(Box::new({}(v)) as Box<dyn {} + Send>), Err(e) => crate::Result::Err(format!(\"{} '{{}}': {{}}\", __lust_path, e)) }} }}",
                    wrapper, trait_object, form
                ));
            }
            StdinReader => {
                // Stdin exposes read_line as an inherent method but does
                // not implement BufRead (only the lifetime-bound StdinLock
                // does), so it wraps in a BufReader like every file. The
                // inner buffer rarely engages — reads fill the outer one.
                self.write("Box::new(std::io::BufReader::new(std::io::stdin())) as Box<dyn std::io::BufRead + Send>");
            }
        }
    }

    /// A borrowed lookup key. Owned operands are borrowed in place; `str`
    /// and reference operands already are references in the emitted Rust and
    /// pass straight through — which is exactly what makes `str` lookups
    /// against `string`-keyed tables zero-cost. References to `str` peel one
    /// layer: `&&str` is not a borrow of `str` as far as `Borrow` lookup is
    /// concerned.
    fn emit_lookup_key(&mut self, key: &crate::typed::TypedExpr) {
        match &key.ty {
            crate::types::Type::Str => self.emit_expr(key),
            crate::types::Type::Ref { inner, .. }
                if matches!(inner.as_ref(), crate::types::Type::Str) =>
            {
                self.write("(*");
                self.emit_expr(key);
                self.write(")");
            }
            crate::types::Type::Ref { .. } => self.emit_expr(key),
            _ => {
                self.write("&(");
                self.emit_expr(key);
                self.write(")");
            }
        }
    }

    fn emit_expr(&mut self, expression: &TypedExpr) {
        let start = self.position();
        match &expression.kind {
            TypedExprKind::Integer(value) => {
                let normalized = value.strip_prefix('+').unwrap_or(value);
                self.write("(");
                self.write(normalized);
                if expression.ty.is_integer() {
                    self.write(&expression.ty.rust_name());
                }
                self.write(")");
            }
            TypedExprKind::Float(value) => {
                let normalized = value.strip_prefix('+').unwrap_or(value);
                self.write("(");
                self.write(normalized);
                if expression.ty.is_float() {
                    self.write(&expression.ty.rust_name());
                }
                self.write(")");
            }
            TypedExprKind::Bool(value) => self.write(if *value { "true" } else { "false" }),
            TypedExprKind::Char(value) => {
                self.write(&crate::codegen::emit_char_literal(*value));
            }
            TypedExprKind::String(value) => self.write(&escape_string(value)),
            TypedExprKind::Pass => self.write("()"),
            TypedExprKind::Variable(name) => self.emit_variable(name),
            TypedExprKind::Const(key) => self.write(&crate::ident::rust_const_path(key)),
            TypedExprKind::NumericTower { op, args } => self.emit_numeric_tower(*op, args),
            TypedExprKind::SExprQuote(tmpl) => self.emit_sexpr_template(tmpl),
            TypedExprKind::SExprOp { op, args } => self.emit_sexpr_op(*op, args),
            TypedExprKind::Persistent { op, args } => self.emit_persistent(*op, args),
            TypedExprKind::Yield(inner) => {
                self.write("{ let __lust_y = ");
                self.emit_expr(inner);
                self.write("; __lust_y }");
            }
            TypedExprKind::WithRestarts {
                max_retries,
                action,
                handler,
            } => {
                self.write("{ let __lust_max = (");
                self.emit_expr(max_retries);
                self.write(") as i64; let __lust_act = ");
                self.emit_expr(action);
                self.write("; let __lust_hdl = ");
                self.emit_expr(handler);
                self.write("; let mut __lust_att: i64 = 0; loop { match __lust_act(__lust_att) { crate::Result::Ok(__lust_v) => break crate::Result::Ok(__lust_v), crate::Result::Err(__lust_e) => match __lust_hdl(&__lust_e, __lust_att) { crate::Restart::UseValue(__lust_v) => break crate::Result::Ok(__lust_v), crate::Restart::Propagate(__lust_e2) => break crate::Result::Err(__lust_e2), crate::Restart::Retry => { if __lust_att < __lust_max { __lust_att += 1; } else { break crate::Result::Err(__lust_e); } } } } } }");
            }
            TypedExprKind::OrRecover { result, handler } => {
                self.write("match ");
                self.emit_expr(result);
                self.write(" { crate::Result::Ok(__lust_v) => crate::Result::Ok(__lust_v), crate::Result::Err(__lust_e) => (");
                self.emit_expr(handler);
                self.write(")(__lust_e) }");
            }
            TypedExprKind::CondErr { kind, message } => {
                let emit_owned = |this: &mut Self, expr: &TypedExpr| {
                    let s = expr.ty.strip_lifetimes();
                    if matches!(s, crate::types::Type::String) {
                        this.emit_expr(expr);
                    } else if let crate::types::Type::Ref { inner, .. } = &s
                        && matches!(inner.as_ref(), crate::types::Type::Str)
                    {
                        this.write("(*");
                        this.emit_expr(expr);
                        this.write(").to_owned()");
                    } else {
                        this.write("(");
                        this.emit_expr(expr);
                        this.write(").to_owned()");
                    }
                };
                self.write("crate::Condition { kind: ");
                emit_owned(self, kind);
                self.write(", message: ");
                emit_owned(self, message);
                self.write(" }");
            }
            TypedExprKind::GenNext(inner) => {
                self.write("match (");
                self.emit_expr(inner);
                self.write(").next() { Some(__lust_nv) => crate::Maybe::Some(__lust_nv), None => crate::Maybe::None }");
            }
            TypedExprKind::Await(inner) => {
                self.write("(");
                self.emit_expr(inner);
                self.write(").await");
            }
            TypedExprKind::SpawnLocal(inner) => {
                self.write("wasm_bindgen_futures::spawn_local(");
                self.emit_expr(inner);
                self.write(")");
            }
            TypedExprKind::BlockOn(inner) => {
                self.block_on_helper_used = true;
                self.write("crate::__lust_block_on(");
                self.emit_expr(inner);
                self.write(")");
            }
            TypedExprKind::Prop { op, args } => self.emit_prop(*op, args),
            TypedExprKind::DynamicWind {
                before,
                thunk,
                after,
            } => {
                self.wind_guard_helper_used = true;
                self.write("{ (");
                self.emit_expr(before);
                self.write(")(); let __lust_wind = crate::__LustWindGuard(Some(");
                self.emit_expr(after);
                self.write(")); let __lust_wind_val = (");
                self.emit_expr(thunk);
                self.write(")(); drop(__lust_wind); __lust_wind_val }");
            }
            TypedExprKind::UnwindProtect { body, cleanup } => {
                self.wind_guard_helper_used = true;
                self.write("{ let __lust_wind = crate::__LustWindGuard(Some(|| { ");
                self.emit_expr(cleanup);
                if matches!(body.ty, crate::types::Type::Never) {
                    self.write(" })); ");
                    self.emit_expr(body);
                    self.write(" }");
                } else {
                    self.write(" })); let __lust_wind_val = ");
                    self.emit_expr(body);
                    self.write("; drop(__lust_wind); __lust_wind_val }");
                }
            }
            TypedExprKind::FnValue {
                function,
                type_args,
            } => {
                self.write(&rust_value_path(function));
                if !type_args.is_empty() {
                    self.write("::<");
                    for (index, ty) in type_args.iter().enumerate() {
                        if index > 0 {
                            self.write(", ");
                        }
                        self.write(&ty.rust_name());
                    }
                    self.write(">");
                }
            }
            TypedExprKind::Do(items) => self.emit_do(items),
            TypedExprKind::Let { bindings, body } => self.emit_let(bindings, body),
            TypedExprKind::Letrec {
                letrec_id,
                bindings,
                body,
            } => self.emit_letrec(*letrec_id, bindings, body),
            TypedExprKind::LetrecCall {
                letrec_id,
                binding_index,
                name,
                name_span,
                args,
            } => self.emit_letrec_call(*letrec_id, *binding_index, name, *name_span, args),
            TypedExprKind::Assign { target, value } => {
                self.emit_expr(target);
                self.write(" = ");
                self.emit_expr(value);
            }
            TypedExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.write("if ");
                self.emit_expr(condition);
                self.write(" ");
                self.emit_expression_block(then_branch);
                self.write(" else ");
                self.emit_expression_block(else_branch);
            }
            TypedExprKind::While { condition, body } => {
                self.write("while ");
                self.emit_expr(condition);
                self.write(" ");
                self.emit_expression_block(body);
            }
            TypedExprKind::For {
                binding,
                binding_var_id,
                mutable,
                binding_span,
                iterable,
                body,
                ..
            } => {
                self.write("for ");
                if *mutable {
                    self.write("mut ");
                }
                let binding_ident = self.alloc_binding_ident(*binding_var_id, binding);
                self.write_spanned(&binding_ident, *binding_span);
                self.write(" in ");
                // Hashmap iteration re-packs Rust's (K, V) tuples into
                // prelude Pair values — the language-level iteration item.
                // Keys are always shared borrows in Rust's iter/iter_mut,
                // which is exactly why in-place key corruption is impossible.
                // Sets iterate their elements directly and need no adapter.
                let adapter = match &iterable.ty {
                    crate::types::Type::HashMap(..) => Some(".into_iter()"),
                    crate::types::Type::Ref { inner, mutable, .. } => match inner.as_ref() {
                        crate::types::Type::HashMap(..) => {
                            Some(if *mutable { ".iter_mut()" } else { ".iter()" })
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(adapter) = adapter {
                    self.write("(");
                    self.emit_expr(iterable);
                    self.write(")");
                    self.write(adapter);
                    self.write(".map(|(__lust_k, __lust_v)| crate::Pair { first: __lust_k, second: __lust_v })");
                } else {
                    self.emit_expr(iterable);
                }
                self.write(" ");
                self.local_renames
                    .push(HashMap::from([(binding.clone(), binding_ident)]));
                self.emit_expression_block(body);
                self.local_renames.pop();
            }
            TypedExprKind::Try {
                operand,
                is_maybe,
                map_err,
            } => {
                // Rust's own inference rebuilds Err/None at the enclosing
                // function's instantiation in return position, so emission
                // needs no type ascription. Qualify every variant: module
                // bodies do not have the crate-root enum in scope.
                self.write("match ");
                self.emit_expr(operand);
                if let Some(done) = self.gen_done_state {
                    if *is_maybe {
                        self.write(&format!(
                            " {{ crate::Maybe::Some(v) => v, crate::Maybe::None => {{ self.__lust_state = {}; return None; }} }}",
                            done
                        ));
                    } else if let Some(mapper) = map_err {
                        self.write(&format!(
                            " {{ crate::Result::Ok(v) => v, crate::Result::Err(e) => {{ self.__lust_state = {}; return Some(crate::Result::Err((",
                            done
                        ));
                        self.emit_expr(mapper);
                        self.write(")(e))); } }");
                    } else {
                        self.write(&format!(
                            " {{ crate::Result::Ok(v) => v, crate::Result::Err(e) => {{ self.__lust_state = {}; return Some(crate::Result::Err(e)); }} }}",
                            done
                        ));
                    }
                } else if *is_maybe {
                    self.write(
                        " { crate::Maybe::Some(v) => v, crate::Maybe::None => return crate::Maybe::None }",
                    );
                } else if let Some(mapper) = map_err {
                    self.write(" { crate::Result::Ok(v) => v, crate::Result::Err(e) => return crate::Result::Err((");
                    self.emit_expr(mapper);
                    self.write(")(e)) }");
                } else {
                    self.write(
                        " { crate::Result::Ok(v) => v, crate::Result::Err(e) => return crate::Result::Err(e) }",
                    );
                }
            }
            TypedExprKind::ResultCombinator {
                combinator,
                is_maybe,
                result,
                operand,
            } => {
                // Emission is a plain Rust match, so rustc performs the
                // inference the frontend deliberately avoids. Binary
                // combinators bind their operand in a block-scoped let first:
                // it must evaluate exactly once and eagerly, mirroring Rust
                // argument semantics — and `let` needs no type ascription
                // because rustc infers it. Bindings use collision-proof
                // names: the operand is user code evaluated outside the arms,
                // but the arm bodies invoke it, and ordinary names would
                // capture user variables the closure references — the
                // unhygienic macro problem in miniature.
                use crate::typed::Combinator::*;
                let Some(operand) = operand else {
                    debug_assert_eq!(*combinator, Ok);
                    self.write("match ");
                    self.emit_expr(result);
                    self.write(
                        " { crate::Result::Ok(__lust_ok) => crate::Maybe::Some(__lust_ok), crate::Result::Err(_) => crate::Maybe::None }",
                    );
                    return;
                };
                self.write("{ let __lust_comb = ");
                self.emit_expr(operand);
                self.write("; match ");
                self.emit_expr(result);
                if *is_maybe {
                    self.write(" { crate::Maybe::Some(__lust_some) => ");
                    match combinator {
                        MapSome => self.write("crate::Maybe::Some((__lust_comb)(__lust_some))"),
                        AndThen => self.write("(__lust_comb)(__lust_some)"),
                        OrElse => self.write("crate::Maybe::Some(__lust_some)"),
                        UnwrapOr | UnwrapOrElse => self.write("__lust_some"),
                        OkOr => self.write("crate::Result::Ok(__lust_some)"),
                        MapOk | MapError | Ok => unreachable!(),
                    }
                    self.write(", crate::Maybe::None => ");
                    match combinator {
                        MapSome | AndThen => self.write("crate::Maybe::None"),
                        OrElse | UnwrapOrElse => self.write("(__lust_comb)()"),
                        UnwrapOr => self.write("__lust_comb"),
                        OkOr => self.write("crate::Result::Err(__lust_comb)"),
                        MapOk | MapError | Ok => unreachable!(),
                    }
                } else {
                    self.write(" { crate::Result::Ok(__lust_ok) => ");
                    match combinator {
                        MapOk => self.write("crate::Result::Ok((__lust_comb)(__lust_ok))"),
                        MapError | OrElse => self.write("crate::Result::Ok(__lust_ok)"),
                        UnwrapOr | UnwrapOrElse => self.write("__lust_ok"),
                        AndThen => self.write("(__lust_comb)(__lust_ok)"),
                        MapSome | Ok | OkOr => unreachable!(),
                    }
                    // unwrap-or never inspects the error payload, so its pattern
                    // binds nothing — a uniform binding would be dead code noise
                    // in every program that uses the most common combinator.
                    if matches!(combinator, UnwrapOr) {
                        self.write(", crate::Result::Err(_) => ");
                    } else {
                        self.write(", crate::Result::Err(__lust_err) => ");
                    }
                    match combinator {
                        MapOk | AndThen => self.write("crate::Result::Err(__lust_err)"),
                        MapError => self.write("crate::Result::Err((__lust_comb)(__lust_err))"),
                        OrElse | UnwrapOrElse => self.write("(__lust_comb)(__lust_err)"),
                        UnwrapOr => self.write("__lust_comb"),
                        MapSome | Ok | OkOr => unreachable!(),
                    }
                }
                self.write(" } }");
            }
            TypedExprKind::Break => self.write("break"),
            TypedExprKind::Continue => self.write("continue"),
            TypedExprKind::Return(value) => {
                self.write("return");
                if let Some(value) = value {
                    self.write(" ");
                    self.emit_expr(value);
                }
            }
            TypedExprKind::Closure {
                move_capture,
                params,
                body,
            } => {
                if *move_capture {
                    self.write("move ");
                }
                self.write("|");
                let mut renames = HashMap::new();
                for (index, param) in params.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    let param_ident = self.alloc_binding_ident(param.var_id, &param.name);
                    renames.insert(param.name.clone(), param_ident.clone());
                    self.write_spanned(&param_ident, param.name_span);
                    self.write(": ");
                    self.write_spanned(&param.ty.rust_name(), param.type_span);
                }
                self.write("| -> ");
                if let Type::Fn { ret, .. } = &expression.ty {
                    self.write(&ret.rust_name());
                } else {
                    self.write("()");
                }
                self.write(
                    " {
",
                );
                self.indent += 1;
                self.local_renames.push(renames);
                let saved_gen_done = self.gen_done_state.take();
                self.emit_function_body(body);
                self.gen_done_state = saved_gen_done;
                self.local_renames.pop();
                self.indent -= 1;
                self.write_indent();
                self.write("}");
            }
            TypedExprKind::BoxClosure(inner) => {
                if let Some(helper) = self.box_helper_name(&expression.ty) {
                    self.write(&format!("crate::{}(", helper));
                    self.emit_expr(inner);
                    self.write(")");
                } else {
                    // Box::new alone yields Box<concrete closure type>; the
                    // unsizing to Box<dyn Fn> happens only at ascription sites,
                    // so the coercion carries its target type explicitly.
                    self.write("(Box::new(");
                    self.emit_expr(inner);
                    self.write(") as ");
                    self.write(&expression.ty.rust_name());
                    self.write(")");
                }
            }
            TypedExprKind::ClosureCall { callee, args } => {
                self.write("(");
                self.emit_expr(callee);
                self.write(")(");
                for (index, argument) in args.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.emit_expr(argument);
                }
                self.write(")");
            }
            TypedExprKind::Call {
                function,
                args,
                through_trait,
                ..
            } => {
                if let Some(trait_key) = through_trait {
                    self.write(&rust_type_path(trait_key));
                    self.write("::");
                    let simple = function.rsplit('/').next().unwrap_or(function);
                    self.write(&rust_value_ident(simple));
                } else {
                    self.write(&rust_value_path(function));
                }
                self.write("(");
                for (index, argument) in args.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.emit_expr(argument);
                }
                self.write(")");
            }
            TypedExprKind::Binary { op, left, right } => {
                // Comparison operands that are references emit dereferenced:
                // the checker peels reference layers when unifying comparison
                // types because operators borrow rather than consume, and
                // `(*r)` turns the reference back into the corresponding
                // place so both sides are homogeneous for rustc.
                // Arithmetic peels too: numeric operands are copy types, so
                // dereferencing is a copy, and the transparency rule is uniform
                // across every binary operator.
                let comparison = matches!(
                    op,
                    BinaryOp::Eq
                        | BinaryOp::Ne
                        | BinaryOp::Lt
                        | BinaryOp::Le
                        | BinaryOp::Gt
                        | BinaryOp::Ge
                        | BinaryOp::Add
                        | BinaryOp::Sub
                        | BinaryOp::Mul
                        | BinaryOp::Div
                        | BinaryOp::Rem
                );
                let emit_operand = |emitter: &mut Self, operand: &TypedExpr| {
                    if comparison
                        && matches!(operand.ty.strip_lifetimes(), crate::types::Type::Ref { .. })
                    {
                        emitter.write("(*");
                        emitter.emit_expr(operand);
                        emitter.write(")");
                    } else {
                        emitter.emit_expr(operand);
                    }
                };
                self.write("(");
                emit_operand(self, left);
                self.write(match op {
                    BinaryOp::Add => " + ",
                    BinaryOp::Sub => " - ",
                    BinaryOp::Mul => " * ",
                    BinaryOp::Div => " / ",
                    BinaryOp::Rem => " % ",
                    BinaryOp::Eq => " == ",
                    BinaryOp::Ne => " != ",
                    BinaryOp::Lt => " < ",
                    BinaryOp::Le => " <= ",
                    BinaryOp::Gt => " > ",
                    BinaryOp::Ge => " >= ",
                    BinaryOp::And => " && ",
                    BinaryOp::Or => " || ",
                });
                emit_operand(self, right);
                self.write(")");
            }
            TypedExprKind::UnaryMinus(inner) => {
                self.write("(-");
                self.emit_expr(inner);
                self.write(")");
            }
            TypedExprKind::Not(inner) => {
                self.write("(!");
                self.emit_expr(inner);
                self.write(")");
            }
            TypedExprKind::Vector {
                element_type,
                elements,
            } => {
                if elements.is_empty() {
                    self.write(&format!("Vec::<{}>::new()", element_type.rust_name()));
                } else {
                    self.write("vec![");
                    for (index, element) in elements.iter().enumerate() {
                        if index > 0 {
                            self.write(", ");
                        }
                        self.emit_expr(element);
                    }
                    self.write("]");
                }
            }
            TypedExprKind::Index { vector, index } => {
                self.write("(");
                self.emit_expr(vector);
                self.write("[");
                self.emit_expr(index);
                self.write("])");
            }
            TypedExprKind::IndexRef { vector, index } => {
                self.write("(&");
                self.emit_expr(vector);
                self.write("[");
                self.emit_expr(index);
                self.write("])");
            }
            TypedExprKind::IndexMut { vector, index } => {
                self.write("(&mut ");
                self.emit_expr(vector);
                self.write("[");
                self.emit_expr(index);
                self.write("])");
            }
            TypedExprKind::CollOp {
                op,
                elem_type,
                args,
            } => {
                use crate::typed::CollOp::*;
                match op {
                    VecWithCapacity => {
                        let ty = elem_type
                            .as_ref()
                            .map(Type::rust_name)
                            .unwrap_or_else(|| "_".to_owned());
                        self.write(&format!("Vec::<{}>::with_capacity(", ty));
                        self.emit_expr(&args[0]);
                        self.write(")");
                    }
                    VecClear => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").clear()");
                    }
                    VecReverse => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").reverse()");
                    }
                    VecTruncate => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").truncate(");
                        self.emit_expr(&args[1]);
                        self.write(")");
                    }
                    VecRemove => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").remove(");
                        self.emit_expr(&args[1]);
                        self.write(")");
                    }
                    VecInsert => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").insert(");
                        self.emit_expr(&args[1]);
                        self.write(", ");
                        self.emit_expr(&args[2]);
                        self.write(")");
                    }
                    VecExtend => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").extend(");
                        self.emit_expr(&args[1]);
                        self.write(")");
                    }
                    VecContains => {
                        let mut vty = &args[0].ty;
                        while let Type::Ref { inner, .. } = vty {
                            vty = inner;
                        }
                        let mut nty = &args[1].ty;
                        let mut nrefs = 0usize;
                        while let Type::Ref { inner, .. } = nty {
                            nrefs += 1;
                            nty = inner;
                        }
                        let is_str_against_string = matches!(vty, Type::Vec(inner) if matches!(inner.as_ref(), Type::String))
                            && matches!(nty, Type::Str);
                        self.write("(");
                        self.emit_expr(&args[0]);
                        if is_str_against_string {
                            self.write(").iter().any(|__lust_e| __lust_e.as_str() == ");
                            self.write(&"*".repeat(nrefs));
                            self.write("(");
                            self.emit_expr(&args[1]);
                            self.write("))");
                        } else if nrefs == 1 {
                            self.write(").contains(");
                            self.emit_expr(&args[1]);
                            self.write(")");
                        } else {
                            self.write(").contains(&(");
                            self.write(&"*".repeat(nrefs));
                            self.write("(");
                            self.emit_expr(&args[1]);
                            self.write(")))");
                        }
                    }
                    MapKeys => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").keys().cloned().collect::<Vec<_>>()");
                    }
                    MapValues => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").values().cloned().collect::<Vec<_>>()");
                    }
                    StrAsBytes => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").as_bytes().to_vec()");
                    }
                    FromUtf8 => {
                        let owned = matches!(&args[0].ty, Type::Vec(_));
                        if owned {
                            self.write("match String::from_utf8(");
                            self.emit_expr(&args[0]);
                            self.write(") { Ok(__lust_s) => crate::Result::Ok(__lust_s), Err(__lust_e) => crate::Result::Err(format!(\"from-utf8: {}\", __lust_e)) }");
                        } else {
                            self.write("match std::str::from_utf8(");
                            self.emit_expr(&args[0]);
                            self.write(") { Ok(__lust_s) => crate::Result::Ok(__lust_s.to_owned()), Err(__lust_e) => crate::Result::Err(format!(\"from-utf8: {}\", __lust_e)) }");
                        }
                    }
                    BytesSlice => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write("[");
                        self.emit_expr(&args[1]);
                        self.write("..");
                        if let Some(hi) = args.get(2) {
                            self.emit_expr(hi);
                        }
                        self.write("]).to_vec()");
                    }
                    WithContext => {
                        self.write("match ");
                        self.emit_expr(&args[0]);
                        self.write(" { crate::Result::Ok(__lust_v) => crate::Result::Ok(__lust_v), crate::Result::Err(__lust_e) => crate::Result::Err(format!(\"{}: {}\", ");
                        self.emit_expr(&args[1]);
                        self.write(", __lust_e)) }");
                    }
                }
            }
            TypedExprKind::Len(value) => {
                self.write("(");
                self.emit_expr(value);
                self.write(").len()");
            }
            TypedExprKind::HashMapNew => {
                if let crate::types::Type::HashMap(key, value) = &expression.ty {
                    self.write(&format!(
                        "std::collections::HashMap::<{}, {}>::new()",
                        key.rust_name(),
                        value.rust_name()
                    ));
                } else {
                    self.write("std::collections::HashMap::new()");
                }
            }
            TypedExprKind::HashSetNew => {
                if let crate::types::Type::HashSet(inner) = &expression.ty {
                    self.write(&format!(
                        "std::collections::HashSet::<{}>::new()",
                        inner.rust_name()
                    ));
                } else {
                    self.write("std::collections::HashSet::new()");
                }
            }
            TypedExprKind::MapInsert { map, key, value } => {
                // HashMap::insert returns the evicted value as an Option;
                // v0 discards it deliberately — statement-level replacement
                // matches Rust's own default of ignoring the return.
                self.write("{ let _ = (");
                self.emit_expr(map);
                self.write(").insert(");
                self.emit_expr(key);
                self.write(", ");
                self.emit_expr(value);
                self.write("); }");
            }
            TypedExprKind::MapGet { map, key, mode } => {
                use crate::typed::MapGetMode;
                self.write("match (");
                self.emit_expr(map);
                self.write(")");
                self.write(match mode {
                    MapGetMode::Mut => ".get_mut(",
                    _ => ".get(",
                });
                self.emit_lookup_key(key);
                self.write(")");
                if matches!(mode, MapGetMode::Copy) {
                    self.write(".copied()");
                }
                self.write(
                    " { Some(__lust_v) => crate::Maybe::Some(__lust_v), None => crate::Maybe::None }",
                );
            }
            TypedExprKind::MapRemove { map, key } => {
                self.write("match (");
                self.emit_expr(map);
                self.write(").remove(");
                self.emit_lookup_key(key);
                self.write(
                    ") { Some(__lust_v) => crate::Maybe::Some(__lust_v), None => crate::Maybe::None }",
                );
            }
            TypedExprKind::MapContains { map, key } => {
                // Sets and maps share the node; the container type picks the
                // method — HashSet::contains vs HashMap::contains_key.
                let mut layer = &map.ty;
                let is_set = loop {
                    match layer {
                        crate::types::Type::HashSet(_) => break true,
                        crate::types::Type::HashMap(..) => break false,
                        crate::types::Type::Ref { inner, .. } => layer = inner,
                        _ => break false,
                    }
                };
                self.write("(");
                self.emit_expr(map);
                self.write(if is_set {
                    ").contains("
                } else {
                    ").contains_key("
                });
                self.emit_lookup_key(key);
                self.write(")");
            }
            TypedExprKind::SetInsert { set, element } => {
                // HashSet::insert reports novelty as a bool; v0 discards it
                // for symmetry with map insertion — test membership first
                // when dedup detection is the point.
                self.write("{ let _ = (");
                self.emit_expr(set);
                self.write(").insert(");
                self.emit_expr(element);
                self.write("); }");
            }
            TypedExprKind::SetRemove { set, element } => {
                self.write("(");
                self.emit_expr(set);
                self.write(").remove(");
                self.emit_lookup_key(element);
                self.write(")");
            }
            TypedExprKind::Push { vector, value } => {
                self.write("(");
                self.emit_expr(vector);
                self.write(").push(");
                self.emit_expr(value);
                self.write(")");
            }
            TypedExprKind::IndexCoerce { expr } => {
                self.write("(");
                self.emit_expr(expr);
                self.write(") as usize");
            }
            TypedExprKind::StringCoerce { expr } => {
                self.write("(");
                self.emit_expr(expr);
                self.write(").to_string()");
            }
            TypedExprKind::StrBorrowCoerce { expr } => {
                if crate::types::reference_to_string(&expr.ty) {
                    self.write("(");
                    self.emit_expr(expr);
                    self.write(").as_str()");
                } else {
                    self.write("(");
                    for _ in 0..crate::types::surface_reference_depth(&expr.ty) {
                        self.write("*");
                    }
                    self.write("(");
                    self.emit_expr(expr);
                    self.write("))");
                }
            }
            TypedExprKind::Pop { vector } => {
                self.write("(");
                self.emit_expr(vector);
                self.write(").pop().expect(\"pop! on empty vector\")");
            }
            TypedExprKind::Builtin { op, args } => self.emit_builtin(*op, args),
            TypedExprKind::Stream {
                op,
                handle,
                operand,
            } => {
                // All stream logic lives in crate-root helpers: the trait
                // imports, newline stripping, and error formats exist in
                // exactly one place rather than inlined at every call site.
                // The handle peels one box layer (&mut *handle) — owned
                // boxes match the helper's dyn parameter directly, and
                // mutref places land one layer up where deref coercion
                // finishes the job.
                use crate::typed::StreamOp;
                self.stream_helpers_used = true;
                let helper = match op {
                    StreamOp::ReadLine => "__lust_read_line",
                    StreamOp::ReadRest => "__lust_read_rest",
                    StreamOp::WriteString => "__lust_write_string",
                    StreamOp::WriteLine => "__lust_write_line",
                    StreamOp::Flush => "__lust_flush",
                };
                self.write("crate::");
                self.write(helper);
                self.write("(&mut *(");
                self.emit_expr(handle);
                self.write(")");
                if let Some(operand) = operand {
                    self.write(", ");
                    self.emit_string_operand(operand);
                }
                self.write(")");
            }
            TypedExprKind::Range { lo, hi } => {
                self.write("(");
                self.emit_expr(lo);
                self.write("..");
                self.emit_expr(hi);
                self.write(")");
            }
            TypedExprKind::Swap {
                vector,
                first,
                second,
            } => {
                self.write("(");
                self.emit_expr(vector);
                self.write(").swap(");
                self.emit_expr(first);
                self.write(", ");
                self.emit_expr(second);
                self.write(")");
            }
            TypedExprKind::Cmp { left, right } => {
                // cmp(&self, other: &Self) borrows both sides. The receiver
                // auto-borrows (peeled references emit dereferenced back to
                // places, exactly like the comparison operators); the
                // argument emits borrowed when owned, directly when it
                // already is a reference — str operands included, since
                // Lust str is already &str in Rust.
                self.write("match ");
                if matches!(left.ty.strip_lifetimes(), crate::types::Type::Ref { .. }) {
                    self.write("(*");
                    self.emit_expr(left);
                    self.write(")");
                } else {
                    self.emit_expr(left);
                }
                // The argument position is exactly the inspect-without-
                // consuming shape lookup keys use: str operands are already
                // references, (ref str) peels one layer, other references
                // pass through, owned operands borrow.
                self.write(".cmp(");
                self.emit_lookup_key(right);
                self.write(") { std::cmp::Ordering::Less => crate::Ordering::Less, std::cmp::Ordering::Equal => crate::Ordering::Equal, std::cmp::Ordering::Greater => crate::Ordering::Greater }");
            }
            TypedExprKind::Sort { vector } => {
                self.write("(");
                self.emit_expr(vector);
                self.write(").sort()");
            }
            TypedExprKind::SortBy { vector, comparator } => {
                // Exactly one comparator call per comparison: the wrapper
                // closure only converts the prelude Ordering into
                // std::cmp::Ordering. Wrapper parameters stay unannotated
                // so rustc infers the borrow lifetimes sort_by requires.
                self.write("(");
                self.emit_expr(vector);
                self.write(").sort_by(|__lust_a, __lust_b| match (");
                self.emit_expr(comparator);
                self.write(")(__lust_a, __lust_b) { crate::Ordering::Less => std::cmp::Ordering::Less, crate::Ordering::Equal => std::cmp::Ordering::Equal, crate::Ordering::Greater => std::cmp::Ordering::Greater })");
            }
            TypedExprKind::Make {
                struct_name,
                type_args,
                fields,
                base,
            } => {
                if matches!(expression.ty, Type::LifetimeApp { .. }) {
                    self.write(&rust_type_path(struct_name));
                } else {
                    self.write(&constructor_path(struct_name, type_args));
                }
                self.write(" { ");
                for (index, (name, value)) in fields.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.write(&rust_value_ident(name));
                    self.write(": ");
                    self.emit_expr(value);
                }
                if let Some(base) = base {
                    if !fields.is_empty() {
                        self.write(", ");
                    }
                    self.write("..");
                    self.emit_expr(base);
                }
                self.write(" }");
            }
            TypedExprKind::TupleLiteral(elements) => {
                self.write("(");
                for (index, elem) in elements.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.emit_expr(elem);
                }
                self.write(")");
            }
            TypedExprKind::TupleGet { tuple, index } => {
                self.write("(");
                self.emit_expr(tuple);
                self.write(&format!(").{}", index));
            }
            TypedExprKind::MakeEnum {
                enum_name,
                type_args,
                variant,
                named_fields,
                args,
            } => {
                let path = match &expression.ty {
                    Type::LifetimeApp { lifetimes, .. } if !type_args.is_empty() => {
                        let mut parts: Vec<String> = lifetimes
                            .iter()
                            .map(|lt| crate::types::rust_lifetime_ident(lt))
                            .collect();
                        parts.extend(type_args.iter().map(Type::rust_name));
                        format!("{}::<{}>", rust_type_path(enum_name), parts.join(", "))
                    }
                    Type::LifetimeApp { .. } => rust_type_path(enum_name),
                    _ => constructor_path(enum_name, type_args),
                };
                self.write(&format!("{}::{}", path, rust_type_ident(variant)));
                if !named_fields.is_empty() {
                    self.write(" { ");
                    for (index, (field_name, argument)) in
                        named_fields.iter().zip(args.iter()).enumerate()
                    {
                        if index > 0 {
                            self.write(", ");
                        }
                        self.write(&format!("{}: ", rust_value_ident(field_name)));
                        self.emit_expr(argument);
                    }
                    self.write(" }");
                } else if !args.is_empty() {
                    self.write("(");
                    for (index, argument) in args.iter().enumerate() {
                        if index > 0 {
                            self.write(", ");
                        }
                        self.emit_expr(argument);
                    }
                    self.write(")");
                }
            }
            TypedExprKind::Match { scrutinee, arms } => {
                self.write("match ");
                // Rc does not participate in Rust match ergonomics, and a
                // bare deref would be a value place whose bindings move.
                // Borrowing the contents instead reproduces exactly the
                // shared-reference scrutinee shape the checker types
                // bindings against.
                {
                    let mut cur = scrutinee.ty.strip_lifetimes();
                    let mut has_rc = false;
                    let mut derefs = 0usize;
                    loop {
                        match cur {
                            Type::Ref { inner, .. } => {
                                derefs += 1;
                                cur = *inner;
                            }
                            Type::Rc(inner) => {
                                has_rc = true;
                                derefs += 1;
                                cur = *inner;
                            }
                            _ => break,
                        }
                    }
                    if has_rc {
                        self.write(&format!("(&{}", "*".repeat(derefs)));
                        self.emit_expr(scrutinee);
                        self.write(")");
                    } else {
                        self.emit_expr(scrutinee);
                    }
                }
                self.write(
                    " {
",
                );
                self.indent += 1;
                for arm in arms {
                    self.write_indent();
                    let mut pat_renames = HashMap::new();
                    self.emit_pattern_with_renames(&arm.pattern, &mut pat_renames);
                    self.local_renames.push(pat_renames);
                    if let Some(guard) = &arm.guard {
                        self.write(" if ");
                        self.emit_expr(guard);
                    }
                    self.write(" => ");
                    self.emit_expression_block(&arm.body);
                    self.local_renames.pop();
                    self.write(
                        ",
",
                    );
                }
                self.indent -= 1;
                self.write_indent();
                self.write("}");
            }
            TypedExprKind::Field { base, field } => {
                self.write("(");
                self.emit_expr(base);
                self.write(").");
                self.write(&rust_value_ident(field));
            }
            TypedExprKind::Ref { mutable, base } => {
                self.write(if *mutable { "&mut " } else { "&" });
                self.write("(");
                self.emit_expr(base);
                self.write(")");
            }
            TypedExprKind::Deref(base) => {
                self.write("(*(");
                self.emit_expr(base);
                self.write("))");
            }
            TypedExprKind::Cast { base, target } => {
                self.write("(");
                self.emit_expr(base);
                self.write(" as ");
                self.write(&target.rust_name());
                self.write(")");
            }
            TypedExprKind::RcNew(inner) => {
                self.write("std::rc::Rc::new(");
                self.emit_expr(inner);
                self.write(")");
            }
            TypedExprKind::RcMutNew(inner) => {
                self.write("std::rc::Rc::new(std::cell::RefCell::new(");
                self.emit_expr(inner);
                self.write("))");
            }
            TypedExprKind::RcMutSet { cell, value } => {
                // Evaluate the replacement value before taking borrow_mut so
                // `(rc-set! c (+ (with-ref c ...) 1))` does not trip RefCell.
                self.write("{ let __lust_val = ");
                self.emit_expr(value);
                self.write("; *(");
                self.emit_expr(cell);
                self.write(").borrow_mut() = __lust_val; }");
            }
            TypedExprKind::RcMutWith {
                cell,
                callback,
                mutable,
            } => {
                if *mutable {
                    self.write("{ let mut __lust_guard = (");
                    self.emit_expr(cell);
                    self.write(").borrow_mut(); let __lust_f = ");
                    self.emit_expr(callback);
                    self.write("; (__lust_f)(&mut *__lust_guard) }");
                } else {
                    self.write("{ let __lust_guard = (");
                    self.emit_expr(cell);
                    self.write(").borrow(); let __lust_f = ");
                    self.emit_expr(callback);
                    self.write("; (__lust_f)(&*__lust_guard) }");
                }
            }
            TypedExprKind::ArcNew(inner) => {
                self.write("std::sync::Arc::new(");
                self.emit_expr(inner);
                self.write(")");
            }
            TypedExprKind::ArcMutNew(inner) => {
                self.write("std::sync::Arc::new(std::sync::Mutex::new(");
                self.emit_expr(inner);
                self.write("))");
            }
            TypedExprKind::ArcMutSet { cell, value } => {
                // Evaluate the replacement value before locking so the
                // self-referential replace shape cannot deadlock.
                self.write("{ let __lust_val = ");
                self.emit_expr(value);
                self.write("; *(");
                self.emit_expr(cell);
                self.write(").lock().expect(\"arc-set!: mutex poisoned\") = __lust_val; }");
            }
            TypedExprKind::ArcMutWith { cell, callback } => {
                // The guard lives in the block scope for the whole callback
                // duration; poisoning propagates as a panic here rather
                // than reading potentially inconsistent state silently.
                self.write("{ let mut __lust_guard = (");
                self.emit_expr(cell);
                self.write(").lock().expect(\"with-lock: mutex poisoned\"); let __lust_f = ");
                self.emit_expr(callback);
                self.write("; (__lust_f)(&mut *__lust_guard) }");
            }
            TypedExprKind::ThreadSpawn(closure) => {
                // The return type is annotated explicitly because rustc
                // pins an unannotated closure's return type before spawn's
                // own inference can unify it — a body ending in panic would
                // otherwise emit JoinHandle<!> and mismatch the resolved
                // payload type. The annotation is also what makes the
                // never-to-payload coercion a real coercion site.
                let payload = match &expression.ty {
                    crate::types::Type::Thread(inner) => inner.rust_name(),
                    _ => "()".to_owned(),
                };
                self.write("std::thread::spawn({ let __lust_f = ");
                self.emit_expr(closure);
                self.write("; move || -> ");
                self.write(&payload);
                self.write(" { (__lust_f)() } })");
            }
            TypedExprKind::ThreadFinished(handle) => {
                self.write("(");
                self.emit_expr(handle);
                self.write(").is_finished()");
            }
            TypedExprKind::ThreadJoin(handle) => {
                // join consumes the handle — emission passes the operand
                // directly, so rustc's move enforcement is the ownership
                // authority. Panic payloads extract string messages when
                // the panic carried one.
                self.write("match (");
                self.emit_expr(handle);
                self.write(").join() { Ok(__lust_v) => crate::Result::Ok(__lust_v), Err(__lust_e) => crate::Result::Err(if let Some(__lust_s) = __lust_e.downcast_ref::<&str>() { __lust_s.to_string() } else if let Some(__lust_s) = __lust_e.downcast_ref::<String>() { __lust_s.clone() } else { \"thread panicked\".to_string() }) }");
            }
            TypedExprKind::Clone(base) => {
                if matches!(base.ty, Type::Ref { .. }) {
                    self.write("((*");
                    self.emit_expr(base);
                    self.write(").clone())");
                } else {
                    self.write("(");
                    self.emit_expr(base);
                    self.write(").clone()");
                }
            }
            TypedExprKind::ToString(base) => {
                self.write("(");
                self.emit_expr(base);
                self.write(").to_string()");
            }
            TypedExprKind::Format { template, args } => {
                self.write("format!(");
                self.write(&escape_string(template));
                for argument in args {
                    self.write(", ");
                    self.emit_expr(argument);
                }
                self.write(")");
            }
            TypedExprKind::Print {
                newline,
                stderr,
                expr,
            } => {
                let placeholder = if expr.ty.is_display() { "{}" } else { "{:?}" };
                if self.browser_abi.is_browser() {
                    // Browser builds route through the JS host import; the
                    // format! borrow matches println!'s non-consuming operand.
                    self.web_host_used = true;
                    self.write("crate::__lust_web::log(&format!(\"");
                    self.write(placeholder);
                    self.write("\", ");
                    self.emit_expr(expr);
                    self.write("), ");
                    self.write(if *stderr { "true" } else { "false" });
                    self.write(", ");
                    self.write(if *newline { "true" } else { "false" });
                    self.write(")");
                } else {
                    self.write(match (*newline, *stderr) {
                        (true, true) => "eprintln!",
                        (false, true) => "eprint!",
                        (true, false) => "println!",
                        (false, false) => "print!",
                    });
                    self.write("(\"");
                    self.write(placeholder);
                    self.write("\", ");
                    self.emit_expr(expr);
                    self.write(")");
                }
            }
            TypedExprKind::Assert(condition) => {
                self.write("assert!(");
                self.emit_expr(condition);
                self.write(")");
            }
            TypedExprKind::Panic(value) => {
                let placeholder = if value.ty.is_display() { "{}" } else { "{:?}" };
                self.write("panic!(\"");
                self.write(placeholder);
                self.write("\", ");
                self.emit_expr(value);
                self.write(")");
            }
            TypedExprKind::Sqrt(value) => {
                self.write("(");
                self.emit_expr(value);
                self.write(").sqrt()");
            }
            TypedExprKind::IncludeStr(path) => {
                self.write(&format!("include_str!({})", escape_string(path)));
            }
            TypedExprKind::IncludeBytes(path) => {
                self.write(&format!("include_bytes!({}).to_vec()", escape_string(path)));
            }
            TypedExprKind::ArrayLiteral { elements, .. } => {
                self.write("[");
                for (i, elem) in elements.iter().enumerate() {
                    if i > 0 {
                        self.write(", ");
                    }
                    self.emit_expr(elem);
                }
                self.write("]");
            }
            TypedExprKind::ArrayRepeat { value, len, .. } => {
                self.write("[");
                self.emit_expr(value);
                self.write(&format!("; {}]", len));
            }
            TypedExprKind::ArrayLen(arr) => {
                self.write("(");
                self.emit_expr(arr);
                self.write(").len()");
            }
            TypedExprKind::ArrayGet { array, index } => {
                self.write("(");
                self.emit_expr(array);
                self.write(")[");
                self.emit_expr(index);
                self.write("]");
            }
            TypedExprKind::ArraySet {
                array,
                index,
                value,
            } => {
                self.write("{ ");
                self.emit_expr(array);
                self.write("[");
                self.emit_expr(index);
                self.write("] = ");
                self.emit_expr(value);
                self.write("; }");
            }
            TypedExprKind::ArrayToVec(arr) => {
                self.write("(");
                self.emit_expr(arr);
                self.write(").to_vec()");
            }
            TypedExprKind::SizeOf(ty) => {
                self.write(&format!("std::mem::size_of::<{}>()", ty.rust_name()));
            }
            TypedExprKind::AlignOf(ty) => {
                self.write(&format!("std::mem::align_of::<{}>()", ty.rust_name()));
            }
            TypedExprKind::ToLeBytes(val) => {
                self.write("(");
                self.emit_expr(val);
                self.write(").to_le_bytes().to_vec()");
            }
            TypedExprKind::Math { op, args } => {
                use crate::typed::MathOp::*;
                let is_f32 = expression.ty == Type::F32;
                match op {
                    Pi => self.write(if is_f32 {
                        "std::f32::consts::PI"
                    } else {
                        "std::f64::consts::PI"
                    }),
                    Tau => self.write(if is_f32 {
                        "std::f32::consts::TAU"
                    } else {
                        "std::f64::consts::TAU"
                    }),
                    Inf => self.write(if is_f32 {
                        "f32::INFINITY"
                    } else {
                        "f64::INFINITY"
                    }),
                    NegInf => self.write(if is_f32 {
                        "f32::NEG_INFINITY"
                    } else {
                        "f64::NEG_INFINITY"
                    }),
                    BitNot => {
                        self.write("!(");
                        self.emit_expr(&args[0]);
                        self.write(")");
                    }
                    BitAnd | BitOr | BitXor | Shl | Shr => {
                        let sym = match op {
                            BitAnd => "&",
                            BitOr => "|",
                            BitXor => "^",
                            Shl => "<<",
                            Shr => ">>",
                            _ => unreachable!(),
                        };
                        self.write("((");
                        self.emit_expr(&args[0]);
                        self.write(&format!(") {} (", sym));
                        self.emit_expr(&args[1]);
                        self.write("))");
                    }
                    IsNan | IsFinite | IsInfinite | Popcount | LeadingZeros | TrailingZeros => {
                        let method = match op {
                            IsNan => "is_nan",
                            IsFinite => "is_finite",
                            IsInfinite => "is_infinite",
                            Popcount => "count_ones",
                            LeadingZeros => "leading_zeros",
                            TrailingZeros => "trailing_zeros",
                            _ => unreachable!(),
                        };
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(&format!(").{}()", method));
                    }
                    DivEuclid | RemEuclid | WrappingAdd | WrappingSub | WrappingMul
                    | SaturatingAdd | SaturatingSub | SaturatingMul => {
                        let method = match op {
                            DivEuclid => "div_euclid",
                            RemEuclid => "rem_euclid",
                            WrappingAdd => "wrapping_add",
                            WrappingSub => "wrapping_sub",
                            WrappingMul => "wrapping_mul",
                            SaturatingAdd => "saturating_add",
                            SaturatingSub => "saturating_sub",
                            SaturatingMul => "saturating_mul",
                            _ => unreachable!(),
                        };
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(&format!(").{}(", method));
                        self.emit_expr(&args[1]);
                        self.write(")");
                    }
                    CheckedAdd | CheckedSub | CheckedMul => {
                        let method = match op {
                            CheckedAdd => "checked_add",
                            CheckedSub => "checked_sub",
                            CheckedMul => "checked_mul",
                            _ => unreachable!(),
                        };
                        self.write("match (");
                        self.emit_expr(&args[0]);
                        self.write(&format!(").{}(", method));
                        self.emit_expr(&args[1]);
                        self.write(") { Some(__lust_v) => crate::Maybe::Some(__lust_v), None => crate::Maybe::None }");
                    }
                    Sin | Cos | Tan | Asin | Acos | Atan | Exp | Log | Floor | Ceil | Round
                    | Abs | ToRadians | ToDegrees => {
                        let method = match op {
                            Sin => "sin",
                            Cos => "cos",
                            Tan => "tan",
                            Asin => "asin",
                            Acos => "acos",
                            Atan => "atan",
                            Exp => "exp",
                            Log => "ln",
                            Floor => "floor",
                            Ceil => "ceil",
                            Round => "round",
                            Abs => "abs",
                            ToRadians => "to_radians",
                            ToDegrees => "to_degrees",
                            _ => unreachable!(),
                        };
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(&format!(").{}()", method));
                    }
                    Atan2 | Pow | Min | Max => {
                        let method = match op {
                            Atan2 => "atan2",
                            Pow => "powf",
                            Min => "min",
                            Max => "max",
                            _ => unreachable!(),
                        };
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(&format!(").{}(", method));
                        self.emit_expr(&args[1]);
                        self.write(")");
                    }
                    Clamp => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").clamp(");
                        self.emit_expr(&args[1]);
                        self.write(", ");
                        self.emit_expr(&args[2]);
                        self.write(")");
                    }
                    Lerp => {
                        self.write("{ let __lust_a = ");
                        self.emit_expr(&args[0]);
                        self.write("; let __lust_b = ");
                        self.emit_expr(&args[1]);
                        self.write("; let __lust_t = ");
                        self.emit_expr(&args[2]);
                        self.write("; __lust_a + (__lust_b - __lust_a) * __lust_t }");
                    }
                }
            }
        }
        self.record(start, expression.span);
    }

    fn emit_pattern_with_renames(
        &mut self,
        pattern: &TypedPattern,
        renames: &mut HashMap<String, String>,
    ) {
        match pattern {
            TypedPattern::Variant {
                enum_name,
                variant,
                fields,
                named_fields,
                rest,
                ..
            } => {
                self.write(&format!(
                    "{}::{}",
                    rust_type_path(enum_name),
                    rust_type_ident(variant)
                ));
                if !named_fields.is_empty() || *rest {
                    self.write(" { ");
                    for (index, (field_name, field)) in
                        named_fields.iter().zip(fields.iter()).enumerate()
                    {
                        if index > 0 {
                            self.write(", ");
                        }
                        self.write(&format!("{}: ", rust_value_ident(field_name)));
                        self.emit_pattern_with_renames(field, renames);
                    }
                    if *rest {
                        if !named_fields.is_empty() {
                            self.write(", ");
                        }
                        self.write("..");
                    }
                    self.write(" }");
                } else if !fields.is_empty() {
                    self.write("(");
                    for (index, field) in fields.iter().enumerate() {
                        if index > 0 {
                            self.write(", ");
                        }
                        self.emit_pattern_with_renames(field, renames);
                    }
                    self.write(")");
                }
            }
            TypedPattern::Struct {
                struct_name,
                fields,
                rest,
                ..
            } => {
                self.write(&format!("{} {{ ", rust_type_path(struct_name)));
                for (index, (name, pat)) in fields.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.write(&format!("{}: ", rust_value_ident(name)));
                    self.emit_pattern_with_renames(pat, renames);
                }
                if *rest {
                    if !fields.is_empty() {
                        self.write(", ");
                    }
                    self.write("..");
                }
                self.write(" }");
            }
            TypedPattern::Tuple { elements, .. } => {
                self.write("(");
                for (index, elem) in elements.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.emit_pattern_with_renames(elem, renames);
                }
                self.write(")");
            }
            TypedPattern::Array { elements, .. } => {
                self.write("[");
                for (index, elem) in elements.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.emit_pattern_with_renames(elem, renames);
                }
                self.write("]");
            }
            TypedPattern::Range {
                start,
                end,
                inclusive,
                ..
            } => {
                let emit_lit = |this: &mut Self, v: &crate::typed::LiteralPatternValue| match v {
                    crate::typed::LiteralPatternValue::Integer(raw) => this.write(raw),
                    crate::typed::LiteralPatternValue::Char(ch) => {
                        this.write(&crate::codegen::emit_char_literal(*ch))
                    }
                    crate::typed::LiteralPatternValue::Bool(flag) => this.write(&flag.to_string()),
                    crate::typed::LiteralPatternValue::String(text) => {
                        this.write(&crate::ast::escape_string(text))
                    }
                };
                emit_lit(self, start);
                self.write(if *inclusive { "..=" } else { ".." });
                emit_lit(self, end);
            }
            TypedPattern::Binding(binding) => {
                let ident = if let Some(existing) = renames.get(&binding.name) {
                    self.var_rust_names.insert(binding.var_id, existing.clone());
                    existing.clone()
                } else {
                    let chosen = self.alloc_binding_ident(binding.var_id, &binding.name);
                    renames.insert(binding.name.clone(), chosen.clone());
                    chosen
                };
                self.write_spanned(&ident, binding.span);
            }
            TypedPattern::Wildcard { .. } => self.write("_"),
            TypedPattern::Literal { value, .. } => match value {
                crate::typed::LiteralPatternValue::Integer(literal) => self.write(literal),
                crate::typed::LiteralPatternValue::String(literal) => {
                    self.write(&crate::ast::escape_string(literal))
                }
                crate::typed::LiteralPatternValue::Bool(value) => self.write(&value.to_string()),
                crate::typed::LiteralPatternValue::Char(value) => {
                    self.write(&crate::codegen::emit_char_literal(*value))
                }
            },
            TypedPattern::Or { patterns, .. } => {
                for (index, alternative) in patterns.iter().enumerate() {
                    if index > 0 {
                        self.write(" | ");
                    }
                    self.emit_pattern_with_renames(alternative, renames);
                }
            }
        }
    }

    fn emit_do(&mut self, items: &[TypedExpr]) {
        if items.is_empty() {
            self.write("()");
            return;
        }
        self.write("{\n");
        self.indent += 1;
        for (index, item) in items.iter().enumerate() {
            self.write_indent();
            self.emit_expr(item);
            if index + 1 != items.len() {
                self.write(";");
            }
            self.write("\n");
        }
        self.indent -= 1;
        self.write_indent();
        self.write("}");
    }

    fn emit_let(&mut self, bindings: &[TypedBinding], body: &TypedExpr) {
        self.write("{\n");
        self.indent += 1;
        self.local_renames.push(HashMap::new());
        for binding in bindings {
            let binding_ident = self.alloc_binding_ident(binding.var_id, &binding.name);
            self.write_indent();
            self.write("let ");
            if binding.mutable {
                self.write("mut ");
            }
            self.write_spanned(&binding_ident, binding.name_span);
            // `impl Trait` is invalid in let bindings: closure-typed
            // annotations are checking-only and rustc infers the concrete
            // closure type, which is always self-sufficient because closure
            // literals carry fully annotated parameters and return types.
            if !matches!(
                binding.ty,
                Type::Fn { .. } | Type::Iter(_) | Type::Future(_)
            ) {
                self.write(": ");
                self.write_spanned(&binding.ty.rust_name(), binding.type_span);
            }
            self.write(" = ");
            self.emit_expr(&binding.value);
            self.write(";\n");
            if let Some(scope) = self.local_renames.last_mut() {
                scope.insert(binding.name.clone(), binding_ident);
            }
        }
        self.write_indent();
        self.emit_expr(body);
        self.write("\n");
        self.local_renames.pop();
        self.indent -= 1;
        self.write_indent();
        self.write("}");
    }

    fn alloc_binding_ident(&mut self, var_id: usize, name: &str) -> String {
        if self.protected_var_names.contains_key(name) {
            let fresh = format!(
                "__lust_sh_{}_{}",
                self.shadow_counter,
                rust_value_ident(name)
            );
            self.shadow_counter += 1;
            self.var_rust_names.insert(var_id, fresh.clone());
            fresh
        } else {
            rust_value_ident(name)
        }
    }

    fn emit_prop(&mut self, op: crate::typed::PropOp, args: &[TypedExpr]) {
        use crate::typed::PropOp as P;
        self.prop_helper_used = true;
        let emit_str_ref = |this: &mut Self, expr: &TypedExpr| {
            let s = expr.ty.strip_lifetimes();
            if matches!(s, crate::types::Type::Str) {
                this.emit_expr(expr);
            } else if let crate::types::Type::Ref { inner, .. } = &s
                && matches!(inner.as_ref(), crate::types::Type::Str)
            {
                this.write("(*");
                this.emit_expr(expr);
                this.write(")");
            } else if matches!(s, crate::types::Type::Ref { .. }) {
                this.emit_expr(expr);
                this.write(".as_str()");
            } else {
                this.write("&");
                this.emit_expr(expr);
            }
        };
        match op {
            P::Check => {
                self.write("crate::__lust_prop_check(");
                emit_str_ref(self, &args[0]);
                self.write(", (");
                self.emit_expr(&args[1]);
                self.write(") as u64, ");
                self.emit_expr(&args[2]);
                self.write(")");
            }
            P::Int => {
                self.write("crate::__lust_prop_int(");
                self.emit_expr(&args[0]);
                self.write(", (");
                self.emit_expr(&args[1]);
                self.write(") as i64, (");
                self.emit_expr(&args[2]);
                self.write(") as i64)");
            }
            P::Bool => {
                self.write("crate::__lust_prop_bool(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
            P::String => {
                self.write("crate::__lust_prop_string(");
                self.emit_expr(&args[0]);
                self.write(", (");
                self.emit_expr(&args[1]);
                self.write(") as usize)");
            }
        }
    }

    fn emit_persistent(&mut self, op: crate::typed::PersistentOp, args: &[TypedExpr]) {
        use crate::typed::PersistentOp as P;
        let emit_ref = |this: &mut Self, expr: &TypedExpr| {
            if matches!(expr.ty.strip_lifetimes(), crate::types::Type::Ref { .. }) {
                this.emit_expr(expr);
            } else {
                this.write("&");
                this.emit_expr(expr);
            }
        };
        let emit_key_ref = |this: &mut Self, expr: &TypedExpr| {
            let s = expr.ty.strip_lifetimes();
            if matches!(s, crate::types::Type::Ref { .. }) {
                this.emit_expr(expr);
            } else {
                this.write("&");
                this.emit_expr(expr);
            }
        };
        match op {
            P::PListNew => {
                if args.is_empty() {
                    self.write("crate::LustPList::empty()");
                } else {
                    self.write("crate::LustPList::from_vec(vec![");
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            self.write(", ");
                        }
                        self.emit_expr(a);
                    }
                    self.write("])");
                }
            }
            P::PListCons => {
                self.write("crate::LustPList::cons(");
                self.emit_expr(&args[0]);
                self.write(", ");
                emit_ref(self, &args[1]);
                self.write(")");
            }
            P::PListHead => {
                self.write("crate::LustPList::head(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PListTail => {
                self.write("crate::LustPList::tail(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PListEmpty => {
                self.write("crate::LustPList::is_empty(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PListLen => {
                self.write("crate::LustPList::len(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PListToVec => {
                self.write("crate::LustPList::to_vec(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PVecNew => {
                if args.is_empty() {
                    self.write("crate::LustPVec::empty()");
                } else {
                    self.write("crate::LustPVec::from_vec(vec![");
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            self.write(", ");
                        }
                        self.emit_expr(a);
                    }
                    self.write("])");
                }
            }
            P::PVecPush => {
                self.write("crate::LustPVec::push(");
                emit_ref(self, &args[0]);
                self.write(", ");
                self.emit_expr(&args[1]);
                self.write(")");
            }
            P::PVecPop => {
                self.write("crate::LustPVec::pop(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PVecGet => {
                self.write("crate::LustPVec::get(");
                emit_ref(self, &args[0]);
                self.write(", (");
                self.emit_expr(&args[1]);
                self.write(") as usize)");
            }
            P::PVecSet => {
                self.write("crate::LustPVec::set(");
                emit_ref(self, &args[0]);
                self.write(", (");
                self.emit_expr(&args[1]);
                self.write(") as usize, ");
                self.emit_expr(&args[2]);
                self.write(")");
            }
            P::PVecLen => {
                self.write("crate::LustPVec::len(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PVecEmpty => {
                self.write("crate::LustPVec::is_empty(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PVecToVec => {
                self.write("crate::LustPVec::to_vec(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PMapNew => self.write("crate::LustPMap::empty()"),
            P::PMapInsert => {
                self.write("crate::LustPMap::insert(");
                emit_ref(self, &args[0]);
                self.write(", ");
                self.emit_expr(&args[1]);
                self.write(", ");
                self.emit_expr(&args[2]);
                self.write(")");
            }
            P::PMapRemove => {
                self.write("crate::LustPMap::remove(");
                emit_ref(self, &args[0]);
                self.write(", ");
                emit_key_ref(self, &args[1]);
                self.write(")");
            }
            P::PMapGet => {
                self.write("crate::LustPMap::get(");
                emit_ref(self, &args[0]);
                self.write(", ");
                emit_key_ref(self, &args[1]);
                self.write(")");
            }
            P::PMapContains => {
                self.write("crate::LustPMap::contains_key(");
                emit_ref(self, &args[0]);
                self.write(", ");
                emit_key_ref(self, &args[1]);
                self.write(")");
            }
            P::PMapLen => {
                self.write("crate::LustPMap::len(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PMapKeys => {
                self.write("crate::LustPMap::keys(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PMapEntries => {
                self.write("crate::LustPMap::entries(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PSetNew => self.write("crate::LustPSet::empty()"),
            P::PSetInsert => {
                self.write("crate::LustPSet::insert(");
                emit_ref(self, &args[0]);
                self.write(", ");
                self.emit_expr(&args[1]);
                self.write(")");
            }
            P::PSetRemove => {
                self.write("crate::LustPSet::remove(");
                emit_ref(self, &args[0]);
                self.write(", ");
                emit_key_ref(self, &args[1]);
                self.write(")");
            }
            P::PSetContains => {
                self.write("crate::LustPSet::contains(");
                emit_ref(self, &args[0]);
                self.write(", ");
                emit_key_ref(self, &args[1]);
                self.write(")");
            }
            P::PSetLen => {
                self.write("crate::LustPSet::len(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PSetToVec => {
                self.write("crate::LustPSet::to_vec(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
        }
    }

    fn emit_sexpr_template(&mut self, tmpl: &crate::typed::SExprTemplate) {
        use crate::typed::{SExprTemplate as T, SExprTemplateItem as I};
        match tmpl {
            T::Sym(s) => {
                self.write("crate::LustSExpr::Sym(");
                self.write(&escape_string(s));
                self.write(".to_owned())");
            }
            T::Int(n) => self.write(&format!("crate::LustSExpr::Int({}i64)", n)),
            T::Float(v) => {
                let mut lit = format!("{}", v);
                if !lit.contains(['.', 'e', 'E']) {
                    lit.push_str(".0");
                }
                self.write(&format!("crate::LustSExpr::Float({}f64)", lit));
            }
            T::Str(s) => {
                self.write("crate::LustSExpr::Str(");
                self.write(&escape_string(s));
                self.write(".to_owned())");
            }
            T::Bool(b) => self.write(&format!("crate::LustSExpr::Bool({})", b)),
            T::Char(c) => {
                self.write("crate::LustSExpr::Char(");
                self.write(&emit_char_literal(*c));
                self.write(")");
            }
            T::List(items) => {
                if items.is_empty() {
                    self.write("crate::LustSExpr::List(Vec::new())");
                    return;
                }
                let has_splice = items.iter().any(|i| matches!(i, I::Splice(_)));
                if !has_splice {
                    self.write("crate::LustSExpr::List(vec![");
                    for (idx, item) in items.iter().enumerate() {
                        if idx > 0 {
                            self.write(", ");
                        }
                        match item {
                            I::Item(sub) => self.emit_sexpr_template(sub),
                            I::Unquote(expr) => {
                                if matches!(
                                    expr.ty.strip_lifetimes(),
                                    crate::types::Type::Ref { .. }
                                ) {
                                    self.write("(");
                                    self.emit_expr(expr);
                                    self.write(").clone()");
                                } else {
                                    self.emit_expr(expr);
                                }
                            }
                            I::Splice(_) => unreachable!(),
                        }
                    }
                    self.write("])");
                } else {
                    self.write("{ let mut __lust_sx: Vec<crate::LustSExpr> = Vec::new(); ");
                    for item in items {
                        match item {
                            I::Item(sub) => {
                                self.write("__lust_sx.push(");
                                self.emit_sexpr_template(sub);
                                self.write("); ");
                            }
                            I::Unquote(expr) => {
                                self.write("__lust_sx.push(");
                                if matches!(
                                    expr.ty.strip_lifetimes(),
                                    crate::types::Type::Ref { .. }
                                ) {
                                    self.write("(");
                                    self.emit_expr(expr);
                                    self.write(").clone()");
                                } else {
                                    self.emit_expr(expr);
                                }
                                self.write("); ");
                            }
                            I::Splice(expr) => {
                                if matches!(
                                    expr.ty.strip_lifetimes(),
                                    crate::types::Type::Ref { .. }
                                ) {
                                    self.write("__lust_sx.extend((");
                                    self.emit_expr(expr);
                                    self.write(").iter().cloned()); ");
                                } else {
                                    self.write("__lust_sx.extend(");
                                    self.emit_expr(expr);
                                    self.write("); ");
                                }
                            }
                        }
                    }
                    self.write("crate::LustSExpr::List(__lust_sx) }");
                }
            }
        }
    }

    fn emit_sexpr_op(&mut self, op: crate::typed::SExprOp, args: &[TypedExpr]) {
        use crate::typed::SExprOp as S;
        let emit_str_owned = |this: &mut Self, expr: &TypedExpr| {
            let s = expr.ty.strip_lifetimes();
            if matches!(s, crate::types::Type::String) {
                this.emit_expr(expr);
            } else if matches!(s, crate::types::Type::Str) {
                this.write("(");
                this.emit_expr(expr);
                this.write(").to_owned()");
            } else if let crate::types::Type::Ref { inner, .. } = &s
                && matches!(inner.as_ref(), crate::types::Type::Str)
            {
                this.write("(*");
                this.emit_expr(expr);
                this.write(").to_owned()");
            } else {
                this.write("(");
                this.emit_expr(expr);
                this.write(").to_owned()");
            }
        };
        let emit_sx_ref = |this: &mut Self, expr: &TypedExpr| {
            if matches!(expr.ty.strip_lifetimes(), crate::types::Type::Ref { .. }) {
                this.emit_expr(expr);
            } else {
                this.write("&");
                this.emit_expr(expr);
            }
        };
        match op {
            S::Sym => {
                self.write("crate::LustSExpr::Sym(");
                emit_str_owned(self, &args[0]);
                self.write(")");
            }
            S::Str => {
                self.write("crate::LustSExpr::Str(");
                emit_str_owned(self, &args[0]);
                self.write(")");
            }
            S::Int => {
                self.write("crate::LustSExpr::Int(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
            S::Float => {
                self.write("crate::LustSExpr::Float(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
            S::Bool => {
                self.write("crate::LustSExpr::Bool(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
            S::Char => {
                self.write("crate::LustSExpr::Char(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
            S::List => {
                self.write("crate::LustSExpr::List(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
            S::ToString => {
                self.write("crate::LustSExpr::to_string(");
                emit_sx_ref(self, &args[0]);
                self.write(")");
            }
            S::Tag => {
                self.write("crate::LustSExpr::tag(");
                emit_sx_ref(self, &args[0]);
                self.write(")");
            }
            S::Items => {
                self.write("crate::LustSExpr::items(");
                emit_sx_ref(self, &args[0]);
                self.write(")");
            }
        }
    }

    fn emit_numeric_tower(&mut self, op: crate::typed::NumericTowerOp, args: &[TypedExpr]) {
        use crate::typed::NumericTowerOp as N;
        let emit_borrowed = |this: &mut Self, expr: &TypedExpr| {
            if matches!(expr.ty.strip_lifetimes(), crate::types::Type::Ref { .. }) {
                this.emit_expr(expr);
            } else {
                this.write("&");
                this.emit_expr(expr);
            }
        };
        let emit_str_ref = |this: &mut Self, expr: &TypedExpr| {
            let s = expr.ty.strip_lifetimes();
            if matches!(s, crate::types::Type::Str) {
                this.emit_expr(expr);
            } else if let crate::types::Type::Ref { inner, .. } = &s
                && matches!(inner.as_ref(), crate::types::Type::Str)
            {
                this.write("(*");
                this.emit_expr(expr);
                this.write(")");
            } else if matches!(s, crate::types::Type::Ref { .. }) {
                this.emit_expr(expr);
                this.write(".as_str()");
            } else {
                this.write("&");
                this.emit_expr(expr);
            }
        };
        match op {
            N::BigIntFromInt => {
                self.bigint_helper_used = true;
                self.write("crate::LustBigInt::from_i128((");
                self.emit_expr(&args[0]);
                self.write(") as i128)");
            }
            N::ParseBigInt => {
                self.bigint_helper_used = true;
                self.write("crate::LustBigInt::parse(");
                emit_str_ref(self, &args[0]);
                self.write(")");
            }
            N::BigAdd | N::BigSub | N::BigMul | N::BigDiv | N::BigRem | N::BigGcd => {
                self.bigint_helper_used = true;
                let method = match op {
                    N::BigAdd => "add",
                    N::BigSub => "sub",
                    N::BigMul => "mul",
                    N::BigDiv => "div",
                    N::BigRem => "rem",
                    _ => "gcd",
                };
                self.write(&format!("crate::LustBigInt::{}(", method));
                emit_borrowed(self, &args[0]);
                self.write(", ");
                emit_borrowed(self, &args[1]);
                self.write(")");
            }
            N::BigNeg | N::BigAbs => {
                self.bigint_helper_used = true;
                let method = if matches!(op, N::BigNeg) {
                    "neg"
                } else {
                    "abs"
                };
                self.write(&format!("crate::LustBigInt::{}(", method));
                emit_borrowed(self, &args[0]);
                self.write(")");
            }
            N::BigPow => {
                self.bigint_helper_used = true;
                self.write("crate::LustBigInt::pow(");
                emit_borrowed(self, &args[0]);
                self.write(", (");
                self.emit_expr(&args[1]);
                self.write(") as u64)");
            }
            N::BigToI64 => {
                self.bigint_helper_used = true;
                self.write("crate::LustBigInt::to_i64(");
                emit_borrowed(self, &args[0]);
                self.write(")");
            }
            N::BigToString => {
                self.bigint_helper_used = true;
                self.write("crate::LustBigInt::to_string(");
                emit_borrowed(self, &args[0]);
                self.write(")");
            }
            N::RationalFromInts => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                self.write("crate::LustRational::new(crate::LustBigInt::from_i128((");
                self.emit_expr(&args[0]);
                self.write(") as i128), crate::LustBigInt::from_i128((");
                self.emit_expr(&args[1]);
                self.write(") as i128))");
            }
            N::RationalFromBigInts => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                self.write("crate::LustRational::new((");
                emit_borrowed(self, &args[0]);
                self.write(").clone(), (");
                emit_borrowed(self, &args[1]);
                self.write(").clone())");
            }
            N::RatNum | N::RatDen => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                let field = if matches!(op, N::RatNum) {
                    "num"
                } else {
                    "den"
                };
                self.write("(");
                emit_borrowed(self, &args[0]);
                self.write(&format!(").{}.clone()", field));
            }
            N::RatAdd | N::RatSub | N::RatMul | N::RatDiv => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                let method = match op {
                    N::RatAdd => "add",
                    N::RatSub => "sub",
                    N::RatMul => "mul",
                    _ => "div",
                };
                self.write(&format!("crate::LustRational::{}(", method));
                emit_borrowed(self, &args[0]);
                self.write(", ");
                emit_borrowed(self, &args[1]);
                self.write(")");
            }
            N::RatNeg | N::RatAbs => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                let method = if matches!(op, N::RatNeg) {
                    "neg"
                } else {
                    "abs"
                };
                self.write(&format!("crate::LustRational::{}(", method));
                emit_borrowed(self, &args[0]);
                self.write(")");
            }
            N::RatToF64 => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                self.write("crate::LustRational::to_f64(");
                emit_borrowed(self, &args[0]);
                self.write(")");
            }
            N::RatToString => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                self.write("crate::LustRational::to_string(");
                emit_borrowed(self, &args[0]);
                self.write(")");
            }
            N::ComplexNew => {
                self.complex_helper_used = true;
                self.write("crate::LustComplex { re: ");
                self.emit_expr(&args[0]);
                self.write(", im: ");
                self.emit_expr(&args[1]);
                self.write(" }");
            }
            N::CxRe | N::CxIm => {
                self.complex_helper_used = true;
                let field = if matches!(op, N::CxRe) { "re" } else { "im" };
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(&format!(").{}", field));
            }
            N::CxAdd | N::CxSub | N::CxMul | N::CxDiv => {
                self.complex_helper_used = true;
                let method = match op {
                    N::CxAdd => "add",
                    N::CxSub => "sub",
                    N::CxMul => "mul",
                    _ => "div",
                };
                self.write(&format!("crate::LustComplex::{}(", method));
                self.emit_expr(&args[0]);
                self.write(", ");
                self.emit_expr(&args[1]);
                self.write(")");
            }
            N::CxNeg | N::CxConj | N::CxAbs | N::CxNorm => {
                self.complex_helper_used = true;
                let method = match op {
                    N::CxNeg => "neg",
                    N::CxConj => "conj",
                    N::CxAbs => "abs",
                    _ => "norm",
                };
                self.write(&format!("crate::LustComplex::{}(", method));
                self.emit_expr(&args[0]);
                self.write(")");
            }
            N::CxToString => {
                self.complex_helper_used = true;
                self.write("crate::LustComplex::to_string(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
        }
    }

    fn emit_variable(&mut self, name: &str) {
        if let Some(expr_text) = self.gen_slots.get(name) {
            let cloned = expr_text.clone();
            self.write(&cloned);
            return;
        }
        if let Some(renamed) = self
            .local_renames
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
        {
            let renamed = renamed.clone();
            self.write(&renamed);
            return;
        }
        if let Some((mode, ident)) = self
            .active_captures_by_name
            .get(name)
            .map(|(mode, ident)| (*mode, ident.clone()))
        {
            match mode {
                CaptureMode::ByValue | CaptureMode::ReborrowMut | CaptureMode::FnRef => {
                    self.write(&ident);
                }
                CaptureMode::SharedRef | CaptureMode::MutRef => {
                    self.write(&format!("(*{})", ident));
                }
            }
            return;
        }
        self.write(&rust_value_ident(name));
    }

    fn emit_capture_arg(&self, cap: &LetrecCapture) -> String {
        if let Some((outer_mode, param_ident)) = self.active_captures_by_id.get(&cap.var_id) {
            return match (outer_mode, cap.mode) {
                (CaptureMode::MutRef, CaptureMode::MutRef)
                | (CaptureMode::ReborrowMut, CaptureMode::ReborrowMut) => {
                    format!("(&mut *{})", param_ident)
                }
                (CaptureMode::MutRef, CaptureMode::SharedRef)
                | (CaptureMode::MutRef, CaptureMode::FnRef) => format!("(&*{})", param_ident),
                (CaptureMode::MutRef, CaptureMode::ByValue)
                | (CaptureMode::SharedRef, CaptureMode::ByValue) => format!("(*{})", param_ident),
                (CaptureMode::SharedRef, CaptureMode::SharedRef)
                | (CaptureMode::FnRef, CaptureMode::FnRef)
                | (CaptureMode::ByValue, CaptureMode::ByValue) => param_ident.clone(),
                (CaptureMode::ByValue, CaptureMode::SharedRef)
                | (CaptureMode::ByValue, CaptureMode::FnRef) => format!("(&{})", param_ident),
                (CaptureMode::ByValue, CaptureMode::MutRef) => format!("(&mut {})", param_ident),
                (CaptureMode::ReborrowMut, CaptureMode::SharedRef) => format!("(&{})", param_ident),
                (CaptureMode::ReborrowMut, CaptureMode::MutRef) => {
                    format!("(&mut {})", param_ident)
                }
                _ => param_ident.clone(),
            };
        }
        let local_ident = self
            .var_rust_names
            .get(&cap.var_id)
            .cloned()
            .or_else(|| {
                self.local_renames.iter().rev().find_map(|scope| {
                    scope
                        .get(&cap.name)
                        .filter(|r| r.as_str() == "self")
                        .cloned()
                })
            })
            .unwrap_or_else(|| rust_value_ident(&cap.name));
        match cap.mode {
            CaptureMode::ByValue => local_ident,
            CaptureMode::SharedRef | CaptureMode::FnRef => format!("(&{})", local_ident),
            CaptureMode::MutRef => format!("(&mut {})", local_ident),
            CaptureMode::ReborrowMut => format!("(&mut *{})", local_ident),
        }
    }

    fn emit_letrec(&mut self, letrec_id: usize, bindings: &[TypedLetrecBinding], body: &TypedExpr) {
        self.letrec_bindings.insert(letrec_id, bindings.to_vec());
        self.write("{\n");
        self.indent += 1;
        let protected = self.emit_letrec_defs(letrec_id, bindings);
        self.write_indent();
        self.emit_expr(body);
        self.write("\n");
        self.unprotect_names(protected);
        self.indent -= 1;
        self.write_indent();
        self.write("}");
    }

    fn emit_letrec_defs(
        &mut self,
        letrec_id: usize,
        bindings: &[TypedLetrecBinding],
    ) -> Vec<String> {
        let saved_gen_done = self.gen_done_state.take();
        let out = self.emit_letrec_defs_inner(letrec_id, bindings);
        self.gen_done_state = saved_gen_done;
        out
    }

    fn emit_letrec_defs_inner(
        &mut self,
        letrec_id: usize,
        bindings: &[TypedLetrecBinding],
    ) -> Vec<String> {
        let mut tail_adj: Vec<Vec<usize>> = vec![Vec::new(); bindings.len()];
        for (idx, binding) in bindings.iter().enumerate() {
            collect_tail_edges(
                &binding.body,
                &mut tail_adj[idx],
                &|expr| match &expr.kind {
                    TypedExprKind::LetrecCall {
                        letrec_id: target_lr,
                        binding_index,
                        ..
                    } if *target_lr == letrec_id => Some(*binding_index),
                    _ => None,
                },
            );
        }
        let sccs = find_tco_sccs(&tail_adj);
        let mut handled = vec![false; bindings.len()];
        for scc in sccs {
            if scc.len() < 2 {
                continue;
            }
            let members: Vec<(usize, &TypedLetrecBinding)> =
                scc.iter().map(|&idx| (idx, &bindings[idx])).collect();
            let member_map: HashMap<usize, (usize, &[CheckedParam])> = scc
                .iter()
                .enumerate()
                .map(|(variant_idx, &bind_idx)| {
                    (
                        bind_idx,
                        (variant_idx, bindings[bind_idx].params.as_slice()),
                    )
                })
                .collect();
            if mutual_letrec_eligible(letrec_id, &members, &member_map) {
                self.emit_mutual_letrec_group(letrec_id, &members, &member_map);
                for &idx in &scc {
                    handled[idx] = true;
                }
            }
        }
        for (idx, binding) in bindings.iter().enumerate() {
            if !handled[idx] {
                self.emit_letrec_fn(letrec_id, idx, binding);
            }
        }
        let mut protected = Vec::new();
        for binding in bindings {
            for cap in &binding.captures {
                *self
                    .protected_var_names
                    .entry(cap.name.clone())
                    .or_insert(0) += 1;
                protected.push(cap.name.clone());
            }
        }
        protected
    }

    fn unprotect_names(&mut self, names: Vec<String>) {
        for name in names {
            if let Some(count) = self.protected_var_names.get_mut(&name) {
                *count -= 1;
                if *count == 0 {
                    self.protected_var_names.remove(&name);
                }
            }
        }
    }

    fn emit_mutual_letrec_group(
        &mut self,
        letrec_id: usize,
        members: &[(usize, &TypedLetrecBinding)],
        member_map: &HashMap<usize, (usize, &[CheckedParam])>,
    ) {
        let id = self.tco_counter;
        self.tco_counter += 1;
        let state_enum = format!("LustTcoState{}", id);
        let dispatch_fn = format!("__lust_tco_dispatch_{}", id);
        let first = members[0].1;
        let has_explicit_lt = !first.outer_lifetimes.is_empty();
        let any_borrow = first.return_type.contains_borrow()
            || members
                .iter()
                .any(|(_, m)| m.params.iter().any(|p| p.ty.contains_borrow()))
            || first.captures.iter().any(|cap| {
                !matches!(cap.mode, CaptureMode::FnRef)
                    && (matches!(cap.mode, CaptureMode::SharedRef | CaptureMode::MutRef)
                        || cap.ty.contains_borrow())
            });
        let (lifetime, input_mode, unified_lt) = if has_explicit_lt {
            (RustLifetimeMode::Elided, RustLifetimeMode::Elided, false)
        } else if any_borrow {
            let mode = RustLifetimeMode::Unified("'__lust".to_owned());
            (mode.clone(), mode, true)
        } else {
            (RustLifetimeMode::Elided, RustLifetimeMode::Elided, false)
        };
        let param_slices: Vec<&[CheckedParam]> =
            members.iter().map(|(_, m)| m.params.as_slice()).collect();
        let (enum_generics, enum_type_args, enum_input_mode) = mutual_state_enum_signature(
            &first.outer_lifetimes,
            &first.outer_type_params,
            &param_slices,
            has_explicit_lt,
        );

        let mut dispatch_generics = generic_parts_with_lifetimes(
            &first.outer_lifetimes,
            &first.outer_type_params,
            unified_lt,
        );
        for cap in &first.captures {
            if let Some(fn_idx) = cap.fn_type_param {
                dispatch_generics.push(format!(
                    "LustLrFn{}: {}",
                    fn_idx,
                    cap.ty.rust_fn_trait_name()
                ));
            }
        }

        self.write_indent();
        self.writeln("#[allow(dead_code)]");
        self.write_indent();
        self.writeln(&format!("enum {}{} {{", state_enum, enum_generics));
        self.indent += 1;
        for (variant_idx, (_, member)) in members.iter().enumerate() {
            self.write_indent();
            self.write(&format!("S{}", variant_idx));
            if !member.params.is_empty() {
                self.write("(");
                for (p_idx, param) in member.params.iter().enumerate() {
                    if p_idx > 0 {
                        self.write(", ");
                    }
                    self.write(&param.ty.rust_name_with_lifetime(enum_input_mode.clone()));
                }
                self.write(")");
            }
            self.writeln(",");
        }
        self.indent -= 1;
        self.write_indent();
        self.writeln("}");

        self.write_indent();
        self.writeln("#[allow(dead_code)]");
        self.write_indent();
        self.write(&format!("fn {}", dispatch_fn));
        if !dispatch_generics.is_empty() {
            self.write(&format!("<{}>", dispatch_generics.join(", ")));
        }
        self.write(&format!(
            "(mut __lust_tco_state: {}{}",
            state_enum, enum_type_args
        ));
        let mut next_active_by_id = HashMap::new();
        for cap in &first.captures {
            self.write(", ");
            let param_ident = format!("__lust_lr_{}", cap.var_id);
            let rendered_ty = render_capture_param_type(cap, input_mode.clone());
            self.write(&format!("{}: {}", param_ident, rendered_ty));
            next_active_by_id.insert(cap.var_id, (cap.mode, param_ident));
        }
        self.write(") -> ");
        self.write(&first.return_type.rust_name_with_lifetime(lifetime));
        self.writeln(" {");
        self.indent += 1;
        self.write_indent();
        self.writeln("loop {");
        self.indent += 1;
        self.write_indent();
        self.writeln("match __lust_tco_state {");
        self.indent += 1;
        let saved_by_id = std::mem::replace(&mut self.active_captures_by_id, next_active_by_id);
        let saved_renames = std::mem::take(&mut self.local_renames);
        let saved_protected = std::mem::take(&mut self.protected_var_names);
        let target = TcoTarget::MutualLetrec {
            letrec_id,
            state_enum: &state_enum,
            members: member_map,
        };
        for (variant_idx, (_, member)) in members.iter().enumerate() {
            let mut arm_by_name = HashMap::new();
            for cap in &member.captures {
                if let Some(entry) = self.active_captures_by_id.get(&cap.var_id) {
                    arm_by_name.insert(cap.name.clone(), entry.clone());
                }
            }
            for param in &member.params {
                arm_by_name.remove(&param.name);
            }
            let saved_by_name = std::mem::replace(&mut self.active_captures_by_name, arm_by_name);
            self.write_indent();
            self.write(&format!("{}::S{}", state_enum, variant_idx));
            if !member.params.is_empty() {
                self.write("(");
                for (p_idx, param) in member.params.iter().enumerate() {
                    if p_idx > 0 {
                        self.write(", ");
                    }
                    self.write_spanned(&rust_value_ident(&param.name), param.name_span);
                }
                self.write(")");
            }
            self.writeln(" => {");
            self.indent += 1;
            self.emit_tco_body(&member.body, &target);
            self.indent -= 1;
            self.write_indent();
            self.writeln("}");
            self.active_captures_by_name = saved_by_name;
        }
        self.active_captures_by_id = saved_by_id;
        self.local_renames = saved_renames;
        self.protected_var_names = saved_protected;
        self.indent -= 1;
        self.write_indent();
        self.writeln("}");
        self.indent -= 1;
        self.write_indent();
        self.writeln("}");
        self.indent -= 1;
        self.write_indent();
        self.writeln("}");

        for (variant_idx, (_, member)) in members.iter().enumerate() {
            let (wrap_lt, wrap_in, wrap_unified) = letrec_lifetime_mode(member);
            let mut wrap_generics = generic_parts_with_lifetimes(
                &member.outer_lifetimes,
                &member.outer_type_params,
                wrap_unified,
            );
            for cap in &member.captures {
                if let Some(fn_idx) = cap.fn_type_param {
                    wrap_generics.push(format!(
                        "LustLrFn{}: {}",
                        fn_idx,
                        cap.ty.rust_fn_trait_name()
                    ));
                }
            }
            self.write_indent();
            self.writeln("#[allow(dead_code)]");
            self.write_indent();
            self.write("fn ");
            self.write_spanned(&rust_value_ident(&member.name), member.name_span);
            if !wrap_generics.is_empty() {
                self.write(&format!("<{}>", wrap_generics.join(", ")));
            }
            self.write("(");
            let mut first_arg = true;
            for param in &member.params {
                if !first_arg {
                    self.write(", ");
                }
                first_arg = false;
                self.write_spanned(&rust_value_ident(&param.name), param.name_span);
                self.write(": ");
                self.write_spanned(
                    &param.ty.rust_impl_fn_name_with_lifetime(wrap_in.clone()),
                    param.type_span,
                );
            }
            for cap in &member.captures {
                if !first_arg {
                    self.write(", ");
                }
                first_arg = false;
                let param_ident = format!("__lust_lr_{}", cap.var_id);
                let rendered_ty = render_capture_param_type(cap, wrap_in.clone());
                self.write(&format!("{}: {}", param_ident, rendered_ty));
            }
            self.write(") -> ");
            self.write_spanned(
                &member.return_type.rust_impl_fn_name_with_lifetime(wrap_lt),
                member.return_type_span,
            );
            self.writeln(" {");
            self.indent += 1;
            self.write_indent();
            self.write(&dispatch_fn);
            if !first.outer_type_params.is_empty() {
                let mut turbo: Vec<String> = first
                    .outer_type_params
                    .iter()
                    .map(|p| rust_type_ident(&p.name))
                    .collect();
                for cap in &first.captures {
                    if cap.fn_type_param.is_some() {
                        turbo.push("_".to_owned());
                    }
                }
                self.write(&format!("::<{}>", turbo.join(", ")));
            }
            self.write(&format!("({}::S{}", state_enum, variant_idx));
            if !member.params.is_empty() {
                self.write("(");
                for (p_idx, param) in member.params.iter().enumerate() {
                    if p_idx > 0 {
                        self.write(", ");
                    }
                    self.write(&rust_value_ident(&param.name));
                }
                self.write(")");
            }
            for cap in &first.captures {
                self.write(&format!(", __lust_lr_{}", cap.var_id));
            }
            self.writeln(")");
            self.indent -= 1;
            self.write_indent();
            self.writeln("}");
        }
    }

    fn emit_letrec_fn(
        &mut self,
        letrec_id: usize,
        binding_index: usize,
        binding: &TypedLetrecBinding,
    ) {
        let (lifetime, input_mode, unified_lifetime) = letrec_lifetime_mode(binding);
        let self_tco = analyze_self_tco(&binding.body, &binding.params, &|expr| match &expr.kind {
            TypedExprKind::LetrecCall {
                letrec_id: target_lr,
                binding_index: target_idx,
                args,
                ..
            } if *target_lr == letrec_id && *target_idx == binding_index => Some(args.as_slice()),
            _ => None,
        });

        let mut generic_parts = generic_parts_with_lifetimes(
            &binding.outer_lifetimes,
            &binding.outer_type_params,
            unified_lifetime,
        );
        for cap in &binding.captures {
            if let Some(fn_idx) = cap.fn_type_param {
                generic_parts.push(format!(
                    "LustLrFn{}: {}",
                    fn_idx,
                    cap.ty.rust_fn_trait_name()
                ));
            }
        }

        self.write_indent();
        self.write("fn ");
        self.write_spanned(&rust_value_ident(&binding.name), binding.name_span);
        if !generic_parts.is_empty() {
            self.write(&format!("<{}>", generic_parts.join(", ")));
        }
        self.write("(");
        let mut first = true;
        for (index, param) in binding.params.iter().enumerate() {
            if !first {
                self.write(", ");
            }
            first = false;
            if self_tco.as_ref().is_some_and(|changed| changed[index]) {
                self.write("mut ");
            }
            self.write_spanned(&rust_value_ident(&param.name), param.name_span);
            self.write(": ");
            self.write_spanned(
                &param.ty.rust_impl_fn_name_with_lifetime(input_mode.clone()),
                param.type_span,
            );
        }
        let mut next_active_by_id = HashMap::new();
        let mut next_active_by_name = HashMap::new();
        for cap in &binding.captures {
            if !first {
                self.write(", ");
            }
            first = false;
            let param_ident = format!("__lust_lr_{}", cap.var_id);
            let rendered_ty = render_capture_param_type(cap, input_mode.clone());
            self.write(&format!("{}: {}", param_ident, rendered_ty));
            next_active_by_id.insert(cap.var_id, (cap.mode, param_ident.clone()));
            next_active_by_name.insert(cap.name.clone(), (cap.mode, param_ident));
        }
        // Own parameters always shadow outer captures in bare variable lookups,
        // while `next_active_by_id` keeps outer captures reachable for calls.
        for param in &binding.params {
            next_active_by_name.remove(&param.name);
        }
        self.write(") -> ");
        self.write_spanned(
            &binding
                .return_type
                .rust_impl_fn_name_with_lifetime(lifetime),
            binding.return_type_span,
        );
        self.writeln(" {");
        self.indent += 1;
        let saved_by_id = std::mem::replace(&mut self.active_captures_by_id, next_active_by_id);
        let saved_by_name =
            std::mem::replace(&mut self.active_captures_by_name, next_active_by_name);
        let saved_renames = std::mem::take(&mut self.local_renames);
        let saved_protected = std::mem::take(&mut self.protected_var_names);
        if let Some(changed) = self_tco {
            self.emit_self_tco_loop(
                &binding.body,
                &binding.params,
                &changed,
                TcoTarget::SelfLetrec {
                    letrec_id,
                    binding_index,
                    params: &binding.params,
                    changed: &changed,
                },
            );
        } else {
            self.emit_function_body(&binding.body);
        }
        self.active_captures_by_id = saved_by_id;
        self.active_captures_by_name = saved_by_name;
        self.local_renames = saved_renames;
        self.protected_var_names = saved_protected;
        self.indent -= 1;
        self.write_indent();
        self.writeln("}");
    }

    fn emit_self_tco_loop(
        &mut self,
        body: &TypedExpr,
        params: &[CheckedParam],
        changed: &[bool],
        target: TcoTarget<'_>,
    ) {
        let mut protected = Vec::new();
        for (idx, param) in params.iter().enumerate() {
            if changed[idx] {
                *self
                    .protected_var_names
                    .entry(param.name.clone())
                    .or_insert(0) += 1;
                protected.push(param.name.clone());
            }
        }
        self.write_indent();
        self.writeln("loop {");
        self.indent += 1;
        self.emit_tco_body(body, &target);
        self.indent -= 1;
        self.write_indent();
        self.writeln("}");
        self.unprotect_names(protected);
    }

    fn emit_tco_body(&mut self, expr: &TypedExpr, target: &TcoTarget<'_>) {
        let start = self.position();
        match &expr.kind {
            TypedExprKind::Do(items) => {
                if items.is_empty() {
                    self.write_indent();
                    self.writeln("return ();");
                } else {
                    for item in &items[..items.len() - 1] {
                        self.write_indent();
                        self.emit_expr(item);
                        self.writeln(";");
                    }
                    self.emit_tco_body(&items[items.len() - 1], target);
                }
            }
            TypedExprKind::Let { bindings, body } => {
                self.write_indent();
                self.writeln("{");
                self.indent += 1;
                self.local_renames.push(HashMap::new());
                for binding in bindings {
                    let binding_ident = self.alloc_binding_ident(binding.var_id, &binding.name);
                    self.write_indent();
                    self.write("let ");
                    if binding.mutable {
                        self.write("mut ");
                    }
                    self.write_spanned(&binding_ident, binding.name_span);
                    if !matches!(
                        binding.ty,
                        Type::Fn { .. } | Type::Iter(_) | Type::Future(_)
                    ) {
                        self.write(": ");
                        self.write_spanned(&binding.ty.rust_name(), binding.type_span);
                    }
                    self.write(" = ");
                    self.emit_expr(&binding.value);
                    self.writeln(";");
                    if let Some(scope) = self.local_renames.last_mut() {
                        scope.insert(binding.name.clone(), binding_ident);
                    }
                }
                self.emit_tco_body(body, target);
                self.local_renames.pop();
                self.indent -= 1;
                self.write_indent();
                self.writeln("}");
            }
            TypedExprKind::Letrec {
                letrec_id,
                bindings,
                body,
            } => {
                self.letrec_bindings.insert(*letrec_id, bindings.to_vec());
                self.write_indent();
                self.writeln("{");
                self.indent += 1;
                let protected = self.emit_letrec_defs(*letrec_id, bindings);
                self.emit_tco_body(body, target);
                self.unprotect_names(protected);
                self.indent -= 1;
                self.write_indent();
                self.writeln("}");
            }
            TypedExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.write_indent();
                self.write("if ");
                self.emit_expr(condition);
                self.writeln(" {");
                self.indent += 1;
                self.emit_tco_body(then_branch, target);
                self.indent -= 1;
                self.write_indent();
                self.writeln("} else {");
                self.indent += 1;
                self.emit_tco_body(else_branch, target);
                self.indent -= 1;
                self.write_indent();
                self.writeln("}");
            }
            TypedExprKind::Match { scrutinee, arms } => {
                self.write_indent();
                self.write("match ");
                {
                    let mut cur = scrutinee.ty.strip_lifetimes();
                    let mut has_rc = false;
                    let mut derefs = 0usize;
                    loop {
                        match cur {
                            Type::Ref { inner, .. } => {
                                derefs += 1;
                                cur = *inner;
                            }
                            Type::Rc(inner) => {
                                has_rc = true;
                                derefs += 1;
                                cur = *inner;
                            }
                            _ => break,
                        }
                    }
                    if has_rc {
                        self.write(&format!("(&{}", "*".repeat(derefs)));
                        self.emit_expr(scrutinee);
                        self.write(")");
                    } else {
                        self.emit_expr(scrutinee);
                    }
                }
                self.writeln(" {");
                self.indent += 1;
                for arm in arms {
                    self.write_indent();
                    let mut pat_renames = HashMap::new();
                    self.emit_pattern_with_renames(&arm.pattern, &mut pat_renames);
                    self.local_renames.push(pat_renames);
                    if let Some(guard) = &arm.guard {
                        self.write(" if ");
                        self.emit_expr(guard);
                    }
                    self.writeln(" => {");
                    self.indent += 1;
                    self.emit_tco_body(&arm.body, target);
                    self.indent -= 1;
                    self.write_indent();
                    self.writeln("},");
                    self.local_renames.pop();
                }
                self.indent -= 1;
                self.write_indent();
                self.writeln("}");
            }
            TypedExprKind::Return(Some(inner)) => {
                self.emit_tco_body(inner, target);
            }
            TypedExprKind::Return(None) => {
                self.write_indent();
                self.writeln("return;");
            }
            _ => {
                if self.try_emit_tco_jump(expr, target) {
                    self.record(start, expr.span);
                    return;
                }
                self.write_indent();
                if matches!(expr.ty, Type::Never) {
                    self.emit_expr(expr);
                    self.writeln(";");
                } else {
                    self.write("return ");
                    self.emit_expr(expr);
                    self.writeln(";");
                }
            }
        }
        self.record(start, expr.span);
    }

    fn try_emit_tco_jump(&mut self, expr: &TypedExpr, target: &TcoTarget<'_>) -> bool {
        match (target, &expr.kind) {
            (
                TcoTarget::SelfTopLevel {
                    fn_key,
                    params,
                    changed,
                },
                TypedExprKind::Call {
                    function,
                    args,
                    through_trait: None,
                    ..
                },
            ) if function == fn_key => {
                self.emit_self_tco_jump(params, changed, args);
                true
            }
            (
                TcoTarget::SelfLetrec {
                    letrec_id,
                    binding_index,
                    params,
                    changed,
                },
                TypedExprKind::LetrecCall {
                    letrec_id: call_lr,
                    binding_index: call_idx,
                    args,
                    ..
                },
            ) if call_lr == letrec_id && call_idx == binding_index => {
                self.emit_self_tco_jump(params, changed, args);
                true
            }
            (
                TcoTarget::MutualTopLevel {
                    state_enum,
                    members,
                },
                TypedExprKind::Call {
                    function,
                    args,
                    through_trait: None,
                    ..
                },
            ) => {
                if let Some(&(variant_idx, _)) = members.get(function) {
                    self.emit_mutual_tco_jump(state_enum, variant_idx, args);
                    true
                } else {
                    false
                }
            }
            (
                TcoTarget::MutualLetrec {
                    letrec_id,
                    state_enum,
                    members,
                },
                TypedExprKind::LetrecCall {
                    letrec_id: call_lr,
                    binding_index: call_idx,
                    args,
                    ..
                },
            ) if call_lr == letrec_id => {
                if let Some(&(variant_idx, _)) = members.get(call_idx) {
                    self.emit_mutual_tco_jump(state_enum, variant_idx, args);
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn emit_self_tco_jump(
        &mut self,
        params: &[CheckedParam],
        changed: &[bool],
        args: &[TypedExpr],
    ) {
        let updates: Vec<(usize, &TypedExpr)> = params
            .iter()
            .zip(args.iter())
            .enumerate()
            .filter(|(idx, (param, arg))| {
                let shadowed = self
                    .local_renames
                    .iter()
                    .any(|scope| scope.contains_key(&param.name));
                changed[*idx]
                    && (shadowed
                        || !matches!(&arg.kind, TypedExprKind::Variable(name) if name == &param.name))
            })
            .map(|(idx, (_, arg))| (idx, arg))
            .collect();
        if updates.is_empty() {
            self.write_indent();
            self.writeln("continue;");
            return;
        }
        self.write_indent();
        if updates.len() == 1 {
            self.write("let __lust_tco_0 = ");
            self.emit_expr(updates[0].1);
            self.writeln(";");
            self.write_indent();
            self.writeln(&format!(
                "{} = __lust_tco_0;",
                rust_value_ident(&params[updates[0].0].name)
            ));
        } else {
            let names: Vec<String> = (0..updates.len())
                .map(|i| format!("__lust_tco_{}", i))
                .collect();
            self.write(&format!("let ({}) = (", names.join(", ")));
            for (i, (_, arg)) in updates.iter().enumerate() {
                if i > 0 {
                    self.write(", ");
                }
                self.emit_expr(arg);
            }
            self.writeln(");");
            for (i, (param_idx, _)) in updates.iter().enumerate() {
                self.write_indent();
                self.writeln(&format!(
                    "{} = {};",
                    rust_value_ident(&params[*param_idx].name),
                    names[i]
                ));
            }
        }
        self.write_indent();
        self.writeln("continue;");
    }

    fn emit_mutual_tco_jump(&mut self, state_enum: &str, variant_idx: usize, args: &[TypedExpr]) {
        self.write_indent();
        self.write(&format!(
            "__lust_tco_state = {}::S{}",
            state_enum, variant_idx
        ));
        if !args.is_empty() {
            self.write("(");
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    self.write(", ");
                }
                self.emit_expr(arg);
            }
            self.write(")");
        }
        self.writeln(";");
        self.write_indent();
        self.writeln("continue;");
    }

    fn emit_letrec_call(
        &mut self,
        letrec_id: usize,
        binding_index: usize,
        name: &str,
        name_span: Span,
        args: &[TypedExpr],
    ) {
        self.write_spanned(&rust_value_ident(name), name_span);
        let target = self
            .letrec_bindings
            .get(&letrec_id)
            .and_then(|bindings| bindings.get(binding_index))
            .cloned();
        if let Some(target) = &target
            && !target.outer_type_params.is_empty()
        {
            let mut turbo: Vec<String> = target
                .outer_type_params
                .iter()
                .map(|param| rust_type_ident(&param.name))
                .collect();
            for cap in &target.captures {
                if cap.fn_type_param.is_some() {
                    turbo.push("_".to_owned());
                }
            }
            self.write(&format!("::<{}>", turbo.join(", ")));
        }
        self.write("(");
        let mut first = true;
        for arg in args {
            if !first {
                self.write(", ");
            }
            first = false;
            self.emit_expr(arg);
        }
        if let Some(target) = &target {
            for cap in &target.captures {
                if !first {
                    self.write(", ");
                }
                first = false;
                let rendered = self.emit_capture_arg(cap);
                self.write(&rendered);
            }
        }
        self.write(")");
    }

    fn emit_expression_block(&mut self, expression: &TypedExpr) {
        self.write("{\n");
        self.indent += 1;
        self.write_indent();
        self.emit_expr(expression);
        self.write("\n");
        self.indent -= 1;
        self.write_indent();
        self.write("}");
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::check_program;
    use crate::parser::parse_source;
    use crate::source::SourceFile;

    fn emit(source: &str) -> RustOutput {
        let source = SourceFile::new("test.lust", source);
        let parsed = parse_source(&source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let checked = check_program(&parsed.expressions);
        assert!(
            checked
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.severity != crate::diagnostic::Severity::Error),
            "{:?}",
            checked.diagnostics
        );
        emit_rust(&checked.program, "ignored")
    }

    #[test]
    fn emits_simple_function() {
        let rust = emit("(defn add ((x i64) (y i64)) i64 (+ x y))");
        assert!(
            rust.code.contains("fn add(x: i64, y: i64) -> i64"),
            "{}",
            rust.code
        );
        assert!(rust.code.contains("(x + y)"), "{}", rust.code);
    }

    #[test]
    fn emitted_spans_can_be_mapped_back() {
        let rust = emit("(defn main () unit (println \"hello\"))");
        let position = rust.code.find("hello").unwrap();
        assert!(rust.map_byte(position).is_some());
    }
}
