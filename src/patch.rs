//! Exact, transactional source patching for agents.
//!
//! A patch document is a versioned JSON value describing operations against a
//! single `.lust` source file. Operations come in two tiers:
//!
//! - span operations (`replace`/`insert`/`delete`) address raw byte ranges of
//!   the original document;
//! - graph operations (`rename`, `replace-definition`, `insert-definition`,
//!   `delete-definition`) address inspect-graph definition ids and are lowered
//!   to exact byte edits before application.
//!
//! All edits are expressed against the original document, validated for
//! overlap, and applied atomically. The patched result is recompiled so the
//! caller can report exactly what the compiler thinks of the new source.

use crate::diagnostic::{Diagnostic, TextEdit};
use crate::inspect::{Inspection, inspect_program};
use crate::parser::parse_source;
use crate::pipeline::{
    CompileResult, compile_project_path, compile_project_with_overlays, compile_source, has_errors,
};
use crate::source::{SourceFile, Span};
use crate::types::is_value_ident;
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq)]
pub enum PatchOperation {
    Replace {
        start: usize,
        end: usize,
        text: String,
    },
    Insert {
        at: usize,
        text: String,
    },
    Delete {
        start: usize,
        end: usize,
    },
    ReplaceDefinition {
        id: String,
        text: String,
    },
    InsertDefinition {
        text: String,
        before: Option<String>,
        after: Option<String>,
    },
    DeleteDefinition {
        id: String,
    },
    Rename {
        id: String,
        new_name: String,
    },
    ConvertToRef {
        id: String,
        param: String,
    },
    ExtractFunction {
        start: usize,
        end: usize,
        name: String,
        params: Vec<(String, String)>,
        return_type: String,
    },
    ApplyHint {
        fix_id: String,
        function: Option<String>,
    },
    ChangeSignature {
        id: String,
        append_params: Vec<(String, String, String)>,
        remove_params: Vec<String>,
        reorder_params: Vec<String>,
    },
    InlineFunction {
        id: String,
        remove_def: bool,
    },
}

impl PatchOperation {
    fn needs_graph(&self) -> bool {
        matches!(
            self,
            PatchOperation::Rename { .. }
                | PatchOperation::ConvertToRef { .. }
                | PatchOperation::ApplyHint { .. }
                | PatchOperation::ChangeSignature { .. }
                | PatchOperation::InlineFunction { .. }
        )
    }

    fn needs_definitions(&self) -> bool {
        matches!(
            self,
            PatchOperation::ReplaceDefinition { .. }
                | PatchOperation::InsertDefinition { .. }
                | PatchOperation::DeleteDefinition { .. }
                | PatchOperation::Rename { .. }
                | PatchOperation::ConvertToRef { .. }
                | PatchOperation::ExtractFunction { .. }
                | PatchOperation::ApplyHint { .. }
                | PatchOperation::ChangeSignature { .. }
                | PatchOperation::InlineFunction { .. }
        )
    }
}

#[derive(Clone, Debug)]
pub struct PatchDocument {
    pub operations: Vec<PatchOperation>,
    pub base_sha256: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ResolvedEdit {
    pub operation: usize,
    /// Path key of the file this edit applies to, as the loader reports it.
    /// Span/definition operations target the patched file; rename edits
    /// distribute across the project because references live where they live.
    pub file: String,
    pub edit: TextEdit,
}

/// One file's contribution to a patch transaction.
#[derive(Clone, Debug)]
pub struct PatchedFile {
    pub path: String,
    /// Content read at resolution time — the freshness baseline verified
    /// again immediately before writing.
    pub original_text: String,
    pub patched_text: String,
    pub patched_sha256: String,
}

pub struct PatchOutcome {
    /// LST8xxx patch-protocol diagnostics. Empty means the document and all
    /// operations were valid and applied.
    pub diagnostics: Vec<Diagnostic>,
    pub resolved_edits: Vec<ResolvedEdit>,
    /// Patched content of the primary file (kept for single-file callers);
    /// the complete transaction is in `patched_files`.
    pub patched_text: Option<String>,
    /// Every file the transaction rewrites, primary first. Usually one;
    /// cross-file renames produce several.
    pub patched_files: Vec<PatchedFile>,
    /// Frontend compile of the patched source, when application succeeded.
    pub compile: Option<CompileResult>,
    pub base_sha256: String,
    pub patched_sha256: Option<String>,
}

/// Compile the unmodified file for graph resolution. When the file exists
/// on disk the whole project is compiled so cross-module references resolve;
/// in-memory unit-test paths fall back to standalone compilation.
fn compile_graph_source(path: &str, text: &str) -> CompileResult {
    let disk = std::path::Path::new(path);
    if disk.exists() {
        compile_project_path(disk)
    } else {
        compile_source(path.to_owned(), text.to_owned())
    }
}

/// Verify patched content. Existing files compile as a project with every
/// patched file overlaid in memory, so edits inside one module are checked
/// against the real state of every other module without writing anything.
fn compile_verification_project(path: &str, patched_files: &[PatchedFile]) -> CompileResult {
    let disk = std::path::Path::new(path);
    if disk.exists() {
        let overlays = patched_files
            .iter()
            .map(|file| (file.path.clone(), file.patched_text.clone()))
            .collect();
        compile_project_with_overlays(disk, overlays)
    } else {
        let primary = &patched_files[0].patched_text;
        compile_source(path.to_owned(), primary.clone())
    }
}

pub fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{:02x}", byte))
        .collect()
}

/// Parse a patch document from JSON, collecting every malformed-operation
/// error rather than failing fast; agents benefit from complete feedback.
pub fn parse_patch_document(document: &Value) -> (Option<PatchDocument>, Vec<Diagnostic>) {
    let mut diagnostics = Vec::new();
    let Some(object) = document.as_object() else {
        return (
            None,
            vec![
                Diagnostic::error("LST8001", "patch document must be a JSON object", None)
                    .expected(r#"{"schemaVersion": 1, "operations": [...]}"#),
            ],
        );
    };
    match object.get("schemaVersion").and_then(Value::as_i64) {
        Some(1) => {}
        Some(other) => diagnostics.push(
            Diagnostic::error(
                "LST8001",
                format!("unsupported patch schemaVersion {}", other),
                None,
            )
            .expected("1"),
        ),
        None => diagnostics.push(
            Diagnostic::error("LST8001", "patch document requires schemaVersion: 1", None)
                .help("the version field lets the protocol evolve without breaking agents"),
        ),
    }
    let base_sha256 = match object.get("baseSha256") {
        None => None,
        Some(value) => match value.as_str() {
            Some(hash) => Some(hash.to_owned()),
            None => {
                diagnostics.push(Diagnostic::error(
                    "LST8001",
                    "baseSha256 must be a hex string",
                    None,
                ));
                None
            }
        },
    };
    let mut operations = Vec::new();
    match object.get("operations").and_then(Value::as_array) {
        Some(list) => {
            for (index, operation) in list.iter().enumerate() {
                match parse_operation(index, operation) {
                    Ok(operation) => operations.push(operation),
                    Err(mut errors) => diagnostics.append(&mut errors),
                }
            }
        }
        None => diagnostics.push(
            Diagnostic::error(
                "LST8001",
                "patch document requires an operations array",
                None,
            )
            .expected(r#"{"op": "replace", "span": {...}, "text": "..."} entries"#),
        ),
    }
    if operations.is_empty() && diagnostics.is_empty() {
        diagnostics.push(Diagnostic::error(
            "LST8001",
            "patch document contains no operations",
            None,
        ));
    }
    if diagnostics.is_empty() {
        (
            Some(PatchDocument {
                operations,
                base_sha256,
            }),
            diagnostics,
        )
    } else {
        (None, diagnostics)
    }
}

fn op_error(index: usize, code: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::error(
        code,
        format!("operation {}: {}", index, message.into()),
        None,
    )
}

fn parse_operation(index: usize, value: &Value) -> Result<PatchOperation, Vec<Diagnostic>> {
    let mut errors = Vec::new();
    let Some(object) = value.as_object() else {
        return Err(vec![op_error(
            index,
            "LST8001",
            "operation must be a JSON object",
        )]);
    };
    let Some(op) = object.get("op").and_then(Value::as_str) else {
        return Err(vec![op_error(
            index,
            "LST8001",
            "operation requires an \"op\" string",
        )
        .expected(
            "replace | insert | delete | replace-definition | insert-definition | delete-definition | rename",
        )]);
    };
    let span = |errors: &mut Vec<Diagnostic>| -> Option<(usize, usize)> {
        let span = object.get("span")?;
        let start = span.get("startByte").and_then(Value::as_u64);
        let end = span.get("endByte").and_then(Value::as_u64);
        match (start, end) {
            (Some(start), Some(end)) => Some((start as usize, end as usize)),
            _ => {
                errors.push(op_error(
                    index,
                    "LST8001",
                    "span requires integer startByte and endByte",
                ));
                None
            }
        }
    };
    let text = |errors: &mut Vec<Diagnostic>| -> Option<String> {
        match object.get("text").and_then(Value::as_str) {
            Some(text) => Some(text.to_owned()),
            None => {
                errors.push(op_error(
                    index,
                    "LST8001",
                    "operation requires a \"text\" string",
                ));
                None
            }
        }
    };
    let id = |errors: &mut Vec<Diagnostic>| -> Option<String> {
        match object.get("id").and_then(Value::as_str) {
            Some(id) => Some(id.to_owned()),
            None => {
                errors.push(op_error(
                    index,
                    "LST8001",
                    "operation requires an \"id\" string such as function/main",
                ));
                None
            }
        }
    };
    match op {
        "replace" => {
            let span = span(&mut errors);
            let text = text(&mut errors);
            if errors.is_empty() {
                let (start, end) = span.expect("validated");
                Ok(PatchOperation::Replace {
                    start,
                    end,
                    text: text.expect("validated"),
                })
            } else {
                Err(errors)
            }
        }
        "insert" => match object.get("atByte").and_then(Value::as_u64) {
            Some(at) => {
                let text = text(&mut errors);
                if errors.is_empty() {
                    Ok(PatchOperation::Insert {
                        at: at as usize,
                        text: text.expect("validated"),
                    })
                } else {
                    Err(errors)
                }
            }
            None => Err(vec![op_error(
                index,
                "LST8001",
                "insert requires an integer atByte",
            )]),
        },
        "delete" => {
            let span = span(&mut errors);
            if errors.is_empty() {
                let (start, end) = span.expect("validated");
                Ok(PatchOperation::Delete { start, end })
            } else {
                Err(errors)
            }
        }
        "replace-definition" => {
            let id = id(&mut errors);
            let text = text(&mut errors);
            if errors.is_empty() {
                Ok(PatchOperation::ReplaceDefinition {
                    id: id.expect("validated"),
                    text: text.expect("validated"),
                })
            } else {
                Err(errors)
            }
        }
        "insert-definition" => {
            let text = text(&mut errors);
            let before = object
                .get("before")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let after = object
                .get("after")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if before.is_some() && after.is_some() {
                errors.push(op_error(
                    index,
                    "LST8010",
                    "insert-definition accepts either before or after, not both",
                ));
            }
            if errors.is_empty() {
                Ok(PatchOperation::InsertDefinition {
                    text: text.expect("validated"),
                    before,
                    after,
                })
            } else {
                Err(errors)
            }
        }
        "delete-definition" => {
            let id = id(&mut errors);
            if errors.is_empty() {
                Ok(PatchOperation::DeleteDefinition {
                    id: id.expect("validated"),
                })
            } else {
                Err(errors)
            }
        }
        "rename" => {
            let id = id(&mut errors);
            let new_name = match object.get("newName").and_then(Value::as_str) {
                Some(name) => Some(name.to_owned()),
                None => {
                    errors.push(op_error(
                        index,
                        "LST8001",
                        "rename requires a \"newName\" string",
                    ));
                    None
                }
            };
            if errors.is_empty() {
                Ok(PatchOperation::Rename {
                    id: id.expect("validated"),
                    new_name: new_name.expect("validated"),
                })
            } else {
                Err(errors)
            }
        }
        "convert-to-ref" => {
            let fn_id = id(&mut errors);
            let param = match object.get("param").and_then(Value::as_str) {
                Some(name) if !name.is_empty() => Some(name.to_owned()),
                _ => {
                    errors.push(op_error(
                        index,
                        "LST8001",
                        "convert-to-ref requires a non-empty \"param\" string",
                    ));
                    None
                }
            };
            if errors.is_empty() {
                Ok(PatchOperation::ConvertToRef {
                    id: fn_id.expect("validated"),
                    param: param.expect("validated"),
                })
            } else {
                Err(errors)
            }
        }
        "extract-function" => {
            let span = object
                .get("span")
                .and_then(Value::as_object)
                .and_then(|s| {
                    Some((
                        s.get("startByte")?.as_u64()? as usize,
                        s.get("endByte")?.as_u64()? as usize,
                    ))
                });
            if span.is_none() {
                errors.push(op_error(
                    index,
                    "LST8001",
                    "extract-function requires a \"span\" object with startByte/endByte",
                ));
            }
            let name = match object.get("name").and_then(Value::as_str) {
                Some(n) if is_value_ident(n) => Some(n.to_owned()),
                _ => {
                    errors.push(op_error(
                        index,
                        "LST8009",
                        "extract-function requires a valid value identifier \"name\"",
                    ));
                    None
                }
            };
            let return_type = match object.get("returnType").and_then(Value::as_str) {
                Some(t) if !t.trim().is_empty() => Some(t.to_owned()),
                _ => {
                    errors.push(op_error(
                        index,
                        "LST8001",
                        "extract-function requires a non-empty \"returnType\" string",
                    ));
                    None
                }
            };
            let mut params = Vec::new();
            if let Some(arr) = object.get("params").and_then(Value::as_array) {
                for item in arr {
                    if let (Some(pn), Some(pt)) = (
                        item.get("name").and_then(Value::as_str),
                        item.get("type").and_then(Value::as_str),
                    ) {
                        params.push((pn.to_owned(), pt.to_owned()));
                    } else {
                        errors.push(op_error(
                            index,
                            "LST8001",
                            "extract-function params entries require name and type strings",
                        ));
                    }
                }
            }
            if errors.is_empty() {
                let (start, end) = span.expect("validated");
                Ok(PatchOperation::ExtractFunction {
                    start,
                    end,
                    name: name.expect("validated"),
                    params,
                    return_type: return_type.expect("validated"),
                })
            } else {
                Err(errors)
            }
        }
        "apply-hint" => {
            let fix_id = match object.get("fixId").and_then(Value::as_str) {
                Some(s) if !s.is_empty() => Some(s.to_owned()),
                _ => {
                    errors.push(op_error(
                        index,
                        "LST8001",
                        "apply-hint requires a non-empty \"fixId\" string",
                    ));
                    None
                }
            };
            let function = match object.get("function") {
                None => None,
                Some(v) => match v.as_str() {
                    Some(s) if !s.is_empty() => Some(s.to_owned()),
                    _ => {
                        errors.push(op_error(
                            index,
                            "LST8001",
                            "apply-hint \"function\" must be a non-empty string",
                        ));
                        None
                    }
                },
            };
            if errors.is_empty() {
                Ok(PatchOperation::ApplyHint {
                    fix_id: fix_id.expect("validated"),
                    function,
                })
            } else {
                Err(errors)
            }
        }
        "change-signature" => {
            let fn_id = id(&mut errors);
            let mut append_params = Vec::new();
            let mut remove_params = Vec::new();
            let mut reorder_params = Vec::new();
            let has_append = object.get("appendParams").is_some();
            let has_remove = object.get("removeParams").is_some();
            let has_reorder = object.get("reorderParams").is_some();
            let mode_count =
                usize::from(has_append) + usize::from(has_remove) + usize::from(has_reorder);
            if mode_count > 1 {
                errors.push(op_error(
                    index,
                    "LST8010",
                    "change-signature accepts only one of appendParams, removeParams, or reorderParams per operation",
                ));
            } else if mode_count == 0 {
                errors.push(op_error(
                    index,
                    "LST8001",
                    "change-signature requires one of appendParams, removeParams, or reorderParams",
                ));
            } else if has_append {
                match object.get("appendParams").and_then(Value::as_array) {
                    Some(arr) if !arr.is_empty() => {
                        for entry in arr {
                            if let (Some(n), Some(t), Some(d)) = (
                                entry.get("name").and_then(Value::as_str),
                                entry.get("type").and_then(Value::as_str),
                                entry.get("default").and_then(Value::as_str),
                            ) {
                                append_params.push((n.to_owned(), t.to_owned(), d.to_owned()));
                            } else {
                                errors.push(op_error(
                                    index,
                                    "LST8001",
                                    "change-signature appendParams entries require name, type, and default strings",
                                ));
                            }
                        }
                    }
                    _ => errors.push(op_error(
                        index,
                        "LST8001",
                        "change-signature requires a non-empty \"appendParams\" array",
                    )),
                }
            } else {
                let (key, target) = if has_remove {
                    ("removeParams", &mut remove_params)
                } else {
                    ("reorderParams", &mut reorder_params)
                };
                match object.get(key).and_then(Value::as_array) {
                    Some(arr) if !arr.is_empty() => {
                        for entry in arr {
                            if let Some(s) = entry.as_str()
                                && !s.is_empty()
                            {
                                target.push(s.to_owned());
                            } else {
                                errors.push(op_error(
                                    index,
                                    "LST8001",
                                    format!("change-signature {} entries must be non-empty strings", key),
                                ));
                            }
                        }
                    }
                    _ => errors.push(op_error(
                        index,
                        "LST8001",
                        format!("change-signature requires a non-empty \"{}\" array", key),
                    )),
                }
            }
            if errors.is_empty() {
                Ok(PatchOperation::ChangeSignature {
                    id: fn_id.expect("validated"),
                    append_params,
                    remove_params,
                    reorder_params,
                })
            } else {
                Err(errors)
            }
        }
        "inline-function" => {
            let fn_id = id(&mut errors);
            let remove_def = match object.get("removeDef") {
                None => true,
                Some(v) => match v.as_bool() {
                    Some(b) => b,
                    None => {
                        errors.push(op_error(
                            index,
                            "LST8001",
                            "inline-function \"removeDef\" must be a boolean",
                        ));
                        true
                    }
                },
            };
            if errors.is_empty() {
                Ok(PatchOperation::InlineFunction {
                    id: fn_id.expect("validated"),
                    remove_def,
                })
            } else {
                Err(errors)
            }
        }
        other => Err(vec![op_error(
            index,
            "LST8003",
            format!("unknown operation '{}'", other),
        )
        .expected(
            "replace | insert | delete | replace-definition | insert-definition | delete-definition | rename | convert-to-ref | extract-function | apply-hint | change-signature | inline-function",
        )]),
    }
}

/// A top-level definition visible to definition-level patch operations.
struct TopLevelDefinition {
    id: String,
    span: Span,
}

/// Scan the parsed (pre-expansion) surface syntax for top-level definitions.
/// Definition operations intentionally work on surface syntax so they remain
/// available for macro-using and even type-incorrect programs.
fn scan_top_level_definitions(source: &SourceFile) -> (Vec<TopLevelDefinition>, bool) {
    let parsed = parse_source(source);
    let clean = !has_errors(&parsed.diagnostics);
    let mut definitions = Vec::new();
    for expression in &parsed.expressions {
        let Some(items) = expression.as_list() else {
            continue;
        };
        let Some(head) = items.first().and_then(crate::ast::Expr::as_symbol) else {
            continue;
        };
        let kind = match head {
            "defn" | "defextern" => Some("function"),
            "defstruct" => Some("struct"),
            "defenum" => Some("enum"),
            "deftype" => Some("type-alias"),
            "defmacro" | "defsyntax" | "defproc" => Some("macro"),
            _ => None,
        };
        let Some(kind) = kind else {
            continue;
        };
        let name_idx = if items.get(1).is_some_and(|e| e.is_symbol("pub")) {
            2
        } else {
            1
        };
        let Some(name_expr) = items.get(name_idx) else {
            continue;
        };
        // Generic type definitions use (Name T ...) in the name position; the
        // type name is the first symbol inside that form.
        let name = name_expr.as_symbol().map(str::to_owned).or_else(|| {
            name_expr
                .as_list()
                .and_then(|parts| parts.first())
                .and_then(crate::ast::Expr::as_symbol)
                .map(str::to_owned)
        });
        if let Some(name) = name {
            definitions.push(TopLevelDefinition {
                id: format!("{}/{}", kind, name),
                span: expression.span,
            });
        }
    }
    (definitions, clean)
}

fn whitespace_aware_insertion(text: &str, at: usize, insertion: &str) -> String {
    let before = if at == 0 {
        ""
    } else if text[..at].ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let after = if at >= text.len() {
        "\n"
    } else if text[at..].starts_with('\n') {
        ""
    } else {
        "\n\n"
    };
    format!("{}{}{}", before, insertion, after)
}

/// Compute the exact edit for removing a top-level form. Whitespace handling
/// is positional: middle/first forms consume the following separation, while
/// a final form consumes its preceding separation and leaves the file
/// newline-terminated.
fn deletion_edit_for_form(text: &str, start: usize, end: usize) -> TextEdit {
    let rest = &text[end..];
    let trailing_whitespace = rest.len() - rest.trim_start().len();
    let reaches_eof = end + trailing_whitespace >= text.len();

    if !reaches_eof {
        return TextEdit {
            start,
            end: end + trailing_whitespace,
            replacement: String::new(),
        };
    }

    // Final form in the file: consume preceding whitespace back toward the
    // previous form, and keep the result newline-terminated.
    let before = &text[..start];
    let preceding_whitespace = before.len() - before.trim_end().len();
    let ws_start = start - preceding_whitespace;
    if ws_start == 0 {
        // The file contains only this form (plus whitespace): the result is empty.
        return TextEdit {
            start: 0,
            end: text.len(),
            replacement: String::new(),
        };
    }
    TextEdit {
        start: ws_start,
        end: text.len(),
        replacement: "\n".to_owned(),
    }
}

/// Resolve and apply a patch document against source text.
///
/// The outcome is purely computational: callers decide whether to write the
/// patched text to disk and whether to augment it with rustc diagnostics.
pub fn patch_source(path: &str, text: &str, document: &PatchDocument) -> PatchOutcome {
    let base_sha256 = sha256_hex(text);
    let mut diagnostics = Vec::new();
    let mut resolved_edits = Vec::new();

    if let Some(expected) = &document.base_sha256
        && expected != &base_sha256
    {
        diagnostics.push(
            Diagnostic::error(
                "LST8002",
                "base hash mismatch: the file changed since the patch was computed",
                None,
            )
            .expected(expected.clone())
            .actual(base_sha256.clone())
            .help("re-read the file, recompute the patch, and include the fresh baseSha256"),
        );
        return PatchOutcome {
            diagnostics,
            resolved_edits,
            patched_text: None,
            patched_files: Vec::new(),
            compile: None,
            base_sha256,
            patched_sha256: None,
        };
    }

    let needs_definitions = document
        .operations
        .iter()
        .any(PatchOperation::needs_definitions);
    let needs_graph = document.operations.iter().any(PatchOperation::needs_graph);

    let source = SourceFile::new(path.to_owned(), text.to_owned());
    let mut top_level = Vec::new();
    let mut inspection: Option<Inspection> = None;

    if needs_definitions {
        let (definitions, parse_clean) = scan_top_level_definitions(&source);
        if !parse_clean {
            diagnostics.push(Diagnostic::error(
                "LST8011",
                "definition and rename operations require a syntactically valid original file",
                None,
            ).help("repair syntax first (lust fix), or use raw span operations which tolerate broken surroundings"));
        } else {
            top_level = definitions;
        }
    }
    let mut foreign_files: std::collections::HashMap<String, SourceFile> =
        std::collections::HashMap::new();
    if needs_graph && diagnostics.is_empty() {
        let compile = compile_graph_source(path, text);
        if compile.has_errors() || compile.checked.is_none() {
            diagnostics.push(Diagnostic::error(
                "LST8011",
                "rename requires a frontend-clean original file so the reference graph is accurate",
                None,
            )
            .help("run lust check to see the errors that block graph resolution"));
        } else if let Some(checked) = &compile.checked {
            inspection = Some(inspect_program(&checked.program));
            foreign_files = compile.files.clone();
        }
    }

    if diagnostics.is_empty() {
        for (index, operation) in document.operations.iter().enumerate() {
            resolve_operation(
                index,
                operation,
                &ResolveInput {
                    text,
                    top_level: &top_level,
                    inspection: inspection.as_ref(),
                    path,
                    foreign_files: &foreign_files,
                },
                &mut resolved_edits,
                &mut diagnostics,
            );
        }
    }

    if diagnostics.is_empty() {
        validate_edit_layout(
            &resolved_edits,
            path,
            text,
            &foreign_files,
            &mut diagnostics,
        );
    }

    if !diagnostics.is_empty() {
        return PatchOutcome {
            diagnostics,
            resolved_edits,
            patched_text: None,
            patched_files: Vec::new(),
            compile: None,
            base_sha256,
            patched_sha256: None,
        };
    }

    // Apply per file: the primary file starts from the caller-supplied text,
    // foreign files from the contents the project loader read. Edits within
    // one file address original-document coordinates and apply in reverse.
    let mut by_file: std::collections::BTreeMap<String, Vec<&ResolvedEdit>> =
        std::collections::BTreeMap::new();
    for resolved in &resolved_edits {
        by_file
            .entry(resolved.file.clone())
            .or_default()
            .push(resolved);
    }
    let mut patched_files = Vec::new();
    let mut patched = text.to_owned();
    for (file, edits) in &by_file {
        let original = if file == path {
            text.to_owned()
        } else {
            foreign_files
                .get(file)
                .map(|source| source.text.clone())
                .unwrap_or_default()
        };
        let mut ordered = edits.clone();
        ordered.sort_by_key(|resolved| resolved.edit.start);
        let mut content = original.clone();
        for resolved in ordered.iter().rev() {
            content.replace_range(
                resolved.edit.start..resolved.edit.end,
                &resolved.edit.replacement,
            );
        }
        if file == path {
            patched = content.clone();
        }
        patched_files.push(PatchedFile {
            path: file.clone(),
            original_text: original,
            patched_sha256: sha256_hex(&content),
            patched_text: content,
        });
    }
    // The primary file is part of every transaction, even when no edit
    // touches it (a no-op or foreign-only patch still verifies as a unit).
    if !patched_files.iter().any(|file| file.path == path) {
        patched_files.push(PatchedFile {
            path: path.to_owned(),
            original_text: text.to_owned(),
            patched_sha256: sha256_hex(text),
            patched_text: text.to_owned(),
        });
    }
    // The primary file is always first in the transaction, foreign files
    // follow in deterministic path order.
    patched_files.sort_by_key(|file| if file.path == path { 0 } else { 1 });
    let patched_sha256 = sha256_hex(&patched);
    let compile = compile_verification_project(path, &patched_files);

    PatchOutcome {
        diagnostics,
        resolved_edits,
        patched_text: Some(patched),
        patched_files,
        compile: Some(compile),
        base_sha256,
        patched_sha256: Some(patched_sha256),
    }
}

/// Immutable inputs shared by operation resolution: the original text, the
/// surface-scanned definitions, the reference graph when available, and the
/// path of the file being patched.
struct ResolveInput<'a> {
    text: &'a str,
    top_level: &'a [TopLevelDefinition],
    inspection: Option<&'a Inspection>,
    path: &'a str,
    /// Project file contents keyed by loader path strings, for cross-file
    /// rename slice verification and application.
    foreign_files: &'a std::collections::HashMap<String, SourceFile>,
}

fn resolve_operation(
    index: usize,
    operation: &PatchOperation,
    input: &ResolveInput<'_>,
    edits: &mut Vec<ResolvedEdit>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let text = input.text;
    let top_level = input.top_level;
    let primary = input.path.to_owned();
    let mut push = |edit: TextEdit| {
        edits.push(ResolvedEdit {
            operation: index,
            file: primary.clone(),
            edit,
        })
    };
    match operation {
        PatchOperation::Replace {
            start,
            end,
            text: replacement,
        } => {
            if valid_span(text, *start, *end) {
                push(TextEdit {
                    start: *start,
                    end: *end,
                    replacement: replacement.clone(),
                });
            } else {
                diagnostics.push(invalid_span_diagnostic(index, *start, *end, text.len()));
            }
        }
        PatchOperation::Insert {
            at,
            text: insertion,
        } => {
            if *at <= text.len() && text.is_char_boundary(*at) {
                push(TextEdit {
                    start: *at,
                    end: *at,
                    replacement: insertion.clone(),
                });
            } else {
                diagnostics.push(
                    op_error(
                        index,
                        "LST8004",
                        format!("insert position {} is out of bounds or mid-character", at),
                    )
                    .actual(format!("document length {} bytes", text.len())),
                );
            }
        }
        PatchOperation::Delete { start, end } => {
            if valid_span(text, *start, *end) {
                push(TextEdit {
                    start: *start,
                    end: *end,
                    replacement: String::new(),
                });
            } else {
                diagnostics.push(invalid_span_diagnostic(index, *start, *end, text.len()));
            }
        }
        PatchOperation::ReplaceDefinition {
            id,
            text: replacement,
        } => match top_level.iter().find(|definition| &definition.id == id) {
            Some(definition) => push(TextEdit {
                start: definition.span.start,
                end: definition.span.end,
                replacement: replacement.clone(),
            }),
            None => diagnostics.push(unknown_id_diagnostic(index, id, top_level)),
        },
        PatchOperation::DeleteDefinition { id } => {
            match top_level.iter().find(|definition| &definition.id == id) {
                Some(definition) => push(deletion_edit_for_form(
                    text,
                    definition.span.start,
                    definition.span.end,
                )),
                None => diagnostics.push(unknown_id_diagnostic(index, id, top_level)),
            }
        }
        PatchOperation::InsertDefinition {
            text: insertion,
            before,
            after,
        } => {
            let point = if let Some(id) = before {
                match top_level.iter().find(|definition| &definition.id == id) {
                    Some(definition) => Some(definition.span.start),
                    None => {
                        diagnostics.push(unknown_id_diagnostic(index, id, top_level));
                        None
                    }
                }
            } else if let Some(id) = after {
                match top_level.iter().find(|definition| &definition.id == id) {
                    Some(definition) => Some(definition.span.end),
                    None => {
                        diagnostics.push(unknown_id_diagnostic(index, id, top_level));
                        None
                    }
                }
            } else {
                Some(text.len())
            };
            if let Some(point) = point {
                let insertion = whitespace_aware_insertion(text, point, insertion);
                push(TextEdit {
                    start: point,
                    end: point,
                    replacement: insertion,
                });
            }
        }
        PatchOperation::Rename { id, new_name } => {
            resolve_rename(index, id, new_name, input, edits, diagnostics);
        }
        PatchOperation::ConvertToRef { id, param } => {
            let Some(inspection) = input.inspection else {
                diagnostics.push(op_error(
                    index,
                    "LST8011",
                    "convert-to-ref requires a resolved symbol graph",
                ));
                return;
            };
            let Some(param_def) = inspection.definitions.iter().find(|d| {
                d.kind == "parameter" && d.owner.as_deref() == Some(id.as_str()) && d.name == *param
            }) else {
                diagnostics.push(op_error(
                    index,
                    "LST8005",
                    format!("parameter '{}' not found on '{}'", param, id),
                ));
                return;
            };
            let Some(slice) = text.get(param_def.span.start..param_def.span.end) else {
                diagnostics.push(op_error(
                    index,
                    "LST8004",
                    format!("parameter span out of bounds for '{}'", param),
                ));
                return;
            };
            let replacement = if let Some(ty) = param_def.signature.as_deref() {
                if ty.starts_with("(ref ") || ty.starts_with("(mutref ") {
                    diagnostics.push(op_error(
                        index,
                        "LST8007",
                        format!("parameter '{}' is already a reference ({})", param, ty),
                    ));
                    return;
                }
                format!("({} (ref {}))", param, ty)
            } else {
                let inner = slice
                    .trim_matches(|c| c == '(' || c == ')')
                    .split_once(char::is_whitespace)
                    .map(|(_, t)| t.trim())
                    .unwrap_or("");
                if inner.is_empty() {
                    diagnostics.push(op_error(
                        index,
                        "LST8007",
                        format!("could not determine type for parameter '{}'", param),
                    ));
                    return;
                }
                format!("({} (ref {}))", param, inner)
            };
            push(TextEdit {
                start: param_def.span.start,
                end: param_def.span.end,
                replacement,
            });
        }
        PatchOperation::ExtractFunction {
            start,
            end,
            name,
            params,
            return_type,
        } => {
            if !valid_span(text, *start, *end) || *start == *end {
                diagnostics.push(invalid_span_diagnostic(index, *start, *end, text.len()));
                return;
            }
            let Some(enclosing) = top_level
                .iter()
                .find(|d| d.span.start <= *start && *end <= d.span.end)
            else {
                diagnostics.push(op_error(
                    index,
                    "LST8004",
                    "extract-function span must lie inside a single top-level definition",
                ));
                return;
            };
            let body = text[*start..*end].trim();
            let param_list = params
                .iter()
                .map(|(pn, pt)| format!("({} {})", pn, pt))
                .collect::<Vec<_>>()
                .join(" ");
            let call_args = params
                .iter()
                .map(|(pn, _)| pn.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let new_fn = format!(
                "(defn {} ({}) {}\n  {})\n\n",
                name, param_list, return_type, body
            );
            let call_site = if call_args.is_empty() {
                format!("({})", name)
            } else {
                format!("({} {})", name, call_args)
            };
            push(TextEdit {
                start: enclosing.span.start,
                end: enclosing.span.start,
                replacement: new_fn,
            });
            push(TextEdit {
                start: *start,
                end: *end,
                replacement: call_site,
            });
        }
        PatchOperation::ApplyHint { fix_id, function } => {
            let Some(inspection) = input.inspection else {
                diagnostics.push(op_error(
                    index,
                    "LST8011",
                    "apply-hint requires a resolved symbol graph",
                ));
                return;
            };
            let matches: Vec<_> = inspection
                .ownership_hints
                .iter()
                .filter(|h| {
                    h.fix_id.as_deref() == Some(fix_id.as_str())
                        && function.as_deref().is_none_or(|f| h.function_id == f)
                })
                .collect();
            let hint = match matches.as_slice() {
                [] => {
                    diagnostics.push(op_error(
                        index,
                        "LST8006",
                        format!("no ownership hint with fixId '{}'", fix_id),
                    ));
                    return;
                }
                [single] => *single,
                many => {
                    let owners = many
                        .iter()
                        .map(|h| h.function_id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    diagnostics.push(
                        op_error(
                            index,
                            "LST8006",
                            format!(
                                "ownership hint fixId '{}' is ambiguous across {} hints ({})",
                                fix_id,
                                many.len(),
                                owners
                            ),
                        )
                        .help("pass \"function\": \"function/<name>\" to disambiguate"),
                    );
                    return;
                }
            };
            let target_file = if hint.file.is_empty() {
                primary.clone()
            } else {
                hint.file.clone()
            };
            let file_src = if target_file == primary {
                Some(text)
            } else {
                input
                    .foreign_files
                    .get(&target_file)
                    .map(|sf| sf.text.as_str())
            };
            let resolved_edits: Vec<TextEdit> = if hint.kind == "redundant-lifetime" {
                let Some(def) = inspection
                    .definitions
                    .iter()
                    .find(|d| d.id == hint.function_id)
                else {
                    diagnostics.push(op_error(
                        index,
                        "LST8006",
                        format!(
                            "owner '{}' not found for hint '{}'",
                            hint.function_id, fix_id
                        ),
                    ));
                    return;
                };
                file_src
                    .map(|src| {
                        crate::ownership::redundant_lifetime_edits(src, def.span, &hint.target)
                    })
                    .unwrap_or_default()
            } else if hint.kind == "dead-defn" {
                hint.edits
                    .iter()
                    .map(|e| {
                        if e.replacement.is_empty()
                            && let Some(src) = file_src
                        {
                            deletion_edit_for_form(src, e.start, e.end)
                        } else {
                            e.clone()
                        }
                    })
                    .collect()
            } else {
                hint.edits.clone()
            };
            if resolved_edits.is_empty() {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!("ownership hint '{}' has no automated edits", fix_id),
                ));
                return;
            }
            for edit in resolved_edits {
                edits.push(ResolvedEdit {
                    operation: index,
                    file: target_file.clone(),
                    edit,
                });
            }
        }
        PatchOperation::ChangeSignature {
            id,
            append_params,
            remove_params,
            reorder_params,
        } => {
            resolve_change_signature(
                index,
                id,
                append_params,
                remove_params,
                reorder_params,
                input,
                edits,
                diagnostics,
            );
        }
        PatchOperation::InlineFunction { id, remove_def } => {
            resolve_inline_function(index, id, *remove_def, input, edits, diagnostics);
        }
    }
}

fn parse_call_site(
    rs: &str,
    ref_file: &str,
    call_span: Span,
    def_id: &str,
    index: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<(usize, usize, String, Vec<crate::ast::Expr>)> {
    let mut open_pos = call_span.start;
    let bytes = rs.as_bytes();
    while open_pos > 0 && bytes[open_pos - 1].is_ascii_whitespace() {
        open_pos -= 1;
    }
    if open_pos == 0 || !matches!(bytes[open_pos - 1], b'(' | b'[') {
        diagnostics.push(op_error(
            index,
            "LST8008",
            format!(
                "could not locate opening parenthesis for call to '{}'",
                def_id
            ),
        ));
        return None;
    }
    open_pos -= 1;
    let Some(close_pos) = find_enclosing_close_paren(rs, call_span.end) else {
        diagnostics.push(op_error(
            index,
            "LST8008",
            format!(
                "could not locate closing parenthesis for call to '{}'",
                def_id
            ),
        ));
        return None;
    };
    let Some(call_slice) = rs.get(open_pos..=close_pos) else {
        diagnostics.push(invalid_span_diagnostic(
            index,
            open_pos,
            close_pos + 1,
            rs.len(),
        ));
        return None;
    };
    let parsed_call = parse_source(&SourceFile::new(ref_file.to_owned(), call_slice.to_owned()));
    if has_errors(&parsed_call.diagnostics) || parsed_call.expressions.len() != 1 {
        diagnostics.push(op_error(
            index,
            "LST8008",
            format!("could not parse call site for '{}'", def_id),
        ));
        return None;
    }
    let Some(items) = parsed_call.expressions[0].as_list() else {
        diagnostics.push(op_error(
            index,
            "LST8008",
            format!("could not parse call site for '{}'", def_id),
        ));
        return None;
    };
    Some((open_pos, close_pos, call_slice.to_owned(), items.to_vec()))
}

#[allow(clippy::too_many_arguments)]
fn resolve_change_signature(
    index: usize,
    id: &str,
    append_params: &[(String, String, String)],
    remove_params: &[String],
    reorder_params: &[String],
    input: &ResolveInput<'_>,
    edits: &mut Vec<ResolvedEdit>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let text = input.text;
    let primary = input.path;
    let Some(inspection) = input.inspection else {
        diagnostics.push(op_error(
            index,
            "LST8011",
            "change-signature requires a resolved symbol graph",
        ));
        return;
    };
    let Some(def) = resolve_def_by_id_or_pid(
        inspection,
        id,
        text,
        primary,
        input.foreign_files,
        index,
        diagnostics,
    ) else {
        return;
    };
    let def_file = if def.file.is_empty() {
        primary.to_owned()
    } else {
        def.file.clone()
    };
    let content_of = |file: &str| -> Option<&str> {
        if file == primary {
            Some(text)
        } else {
            input.foreign_files.get(file).map(|sf| sf.text.as_str())
        }
    };
    let Some(src_text) = content_of(&def_file) else {
        diagnostics.push(op_error(
            index,
            "LST8004",
            format!("source unavailable for '{}'", def_file),
        ));
        return;
    };
    let existing_params: Vec<_> = inspection
        .definitions
        .iter()
        .filter(|d| d.kind == "parameter" && d.owner.as_deref() == Some(def.id.as_str()))
        .collect();

    if !append_params.is_empty() {
        let param_text = append_params
            .iter()
            .map(|(n, t, _)| format!("({} {})", n, t))
            .collect::<Vec<_>>()
            .join(" ");
        let insert_pos = if let Some(last) = existing_params.last() {
            last.span.end
        } else if let Some(name_span) = def.name_span
            && let Some(open_rel) = src_text[name_span.end..def.span.end].find('(')
        {
            name_span.end + open_rel + 1
        } else {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!("could not locate parameter list for '{}'", id),
            ));
            return;
        };
        let prefix = if existing_params.is_empty() { "" } else { " " };
        edits.push(ResolvedEdit {
            operation: index,
            file: def_file,
            edit: TextEdit {
                start: insert_pos,
                end: insert_pos,
                replacement: format!("{}{}", prefix, param_text),
            },
        });
        let arg_text = append_params
            .iter()
            .map(|(_, _, d)| d.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        for r in &inspection.references {
            if r.target.as_deref() != Some(def.id.as_str()) || r.kind != "call" {
                continue;
            }
            let ref_file = if r.file.is_empty() {
                primary.to_owned()
            } else {
                r.file.clone()
            };
            let Some(rs) = content_of(&ref_file) else {
                continue;
            };
            let Some(close_pos) = find_enclosing_close_paren(rs, r.span.end) else {
                continue;
            };
            edits.push(ResolvedEdit {
                operation: index,
                file: ref_file,
                edit: TextEdit {
                    start: close_pos,
                    end: close_pos,
                    replacement: format!(" {}", arg_text),
                },
            });
        }
        return;
    }

    let order_indices: Vec<usize> = if !remove_params.is_empty() {
        for rname in remove_params {
            let Some(pdef) = existing_params.iter().find(|p| &p.name == rname) else {
                diagnostics.push(op_error(
                    index,
                    "LST8006",
                    format!("parameter '{}' not found on '{}'", rname, def.id),
                ));
                return;
            };
            if inspection
                .references
                .iter()
                .any(|r| r.target.as_deref() == Some(pdef.id.as_str()))
            {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!(
                        "cannot remove parameter '{}' because it is still referenced in '{}'",
                        rname, def.id
                    ),
                ));
                return;
            }
        }
        existing_params
            .iter()
            .enumerate()
            .filter(|(_, p)| !remove_params.contains(&p.name))
            .map(|(i, _)| i)
            .collect()
    } else {
        if reorder_params.len() != existing_params.len() {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "reorderParams must list all {} parameters of '{}'",
                    existing_params.len(),
                    def.id
                ),
            ));
            return;
        }
        let mut seen = std::collections::HashSet::new();
        let mut idxs = Vec::with_capacity(reorder_params.len());
        for name in reorder_params {
            if !seen.insert(name.as_str()) {
                diagnostics.push(op_error(
                    index,
                    "LST8010",
                    format!("duplicate parameter '{}' in reorderParams", name),
                ));
                return;
            }
            let Some(pos) = existing_params.iter().position(|p| &p.name == name) else {
                diagnostics.push(op_error(
                    index,
                    "LST8006",
                    format!("parameter '{}' not found on '{}'", name, def.id),
                ));
                return;
            };
            idxs.push(pos);
        }
        idxs
    };

    let Some(def_slice) = src_text.get(def.span.start..def.span.end) else {
        diagnostics.push(invalid_span_diagnostic(
            index,
            def.span.start,
            def.span.end,
            src_text.len(),
        ));
        return;
    };
    let parsed_def = parse_source(&SourceFile::new(def_file.clone(), def_slice.to_owned()));
    let Some(def_items) = parsed_def
        .expressions
        .first()
        .and_then(crate::ast::Expr::as_list)
        .filter(|_| !has_errors(&parsed_def.diagnostics) && parsed_def.expressions.len() == 1)
    else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("could not parse definition for '{}'", def.id),
        ));
        return;
    };
    if def_items.first().and_then(crate::ast::Expr::as_symbol) != Some("defn") {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("change-signature only supports defn forms ('{}')", def.id),
        ));
        return;
    }
    let pub_off = usize::from(def_items.get(1).is_some_and(|e| e.is_symbol("pub")));
    let name_idx = 1 + pub_off;
    let Some(param_list_expr) = def_items.get(name_idx + 1) else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("could not locate parameter list for '{}'", def.id),
        ));
        return;
    };
    let Some(param_exprs) = param_list_expr.as_list() else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("could not parse parameter list for '{}'", def.id),
        ));
        return;
    };
    if param_exprs.len() != existing_params.len() {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!(
                "change-signature remove/reorder does not support generic, lifetime, multi-arity, default, or rest parameters on '{}'",
                def.id
            ),
        ));
        return;
    }
    let mut param_slices = Vec::with_capacity(param_exprs.len());
    for pe in param_exprs {
        let Some(slice) = def_slice.get(pe.span.start..pe.span.end) else {
            diagnostics.push(op_error(
                index,
                "LST8004",
                format!("parameter span out of bounds in '{}'", def.id),
            ));
            return;
        };
        param_slices.push(slice);
    }
    let new_params = order_indices
        .iter()
        .map(|&i| param_slices[i])
        .collect::<Vec<_>>()
        .join(" ");
    edits.push(ResolvedEdit {
        operation: index,
        file: def_file,
        edit: TextEdit {
            start: def.span.start + param_list_expr.span.start,
            end: def.span.start + param_list_expr.span.end,
            replacement: format!("({})", new_params),
        },
    });

    for r in &inspection.references {
        if r.target.as_deref() != Some(def.id.as_str()) || r.kind != "call" {
            continue;
        }
        let ref_file = if r.file.is_empty() {
            primary.to_owned()
        } else {
            r.file.clone()
        };
        let Some(rs) = content_of(&ref_file) else {
            diagnostics.push(op_error(
                index,
                "LST8004",
                format!("source unavailable for '{}'", ref_file),
            ));
            return;
        };
        let Some((open_pos, close_pos, call_slice, call_items)) =
            parse_call_site(rs, &ref_file, r.span, &def.id, index, diagnostics)
        else {
            return;
        };
        let args = &call_items[1..];
        if args.len() != existing_params.len() {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "call site arity {} does not match '{}' parameter count {}",
                    args.len(),
                    def.id,
                    existing_params.len()
                ),
            ));
            return;
        }
        let Some(callee_slice) = call_slice.get(call_items[0].span.start..call_items[0].span.end)
        else {
            diagnostics.push(op_error(
                index,
                "LST8004",
                format!("callee span out of bounds for '{}'", def.id),
            ));
            return;
        };
        let mut arg_slices = Vec::with_capacity(args.len());
        for a in args {
            let Some(slice) = call_slice.get(a.span.start..a.span.end) else {
                diagnostics.push(op_error(
                    index,
                    "LST8004",
                    format!("call argument span out of bounds for '{}'", def.id),
                ));
                return;
            };
            arg_slices.push(slice);
        }
        let replacement = if order_indices.is_empty() {
            format!("({})", callee_slice)
        } else {
            let new_args = order_indices
                .iter()
                .map(|&i| arg_slices[i])
                .collect::<Vec<_>>()
                .join(" ");
            format!("({} {})", callee_slice, new_args)
        };
        edits.push(ResolvedEdit {
            operation: index,
            file: ref_file,
            edit: TextEdit {
                start: open_pos,
                end: close_pos + 1,
                replacement,
            },
        });
    }
}

fn resolve_inline_function(
    index: usize,
    id: &str,
    remove_def: bool,
    input: &ResolveInput<'_>,
    edits: &mut Vec<ResolvedEdit>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let text = input.text;
    let primary = input.path;
    let Some(inspection) = input.inspection else {
        diagnostics.push(op_error(
            index,
            "LST8011",
            "inline-function requires a resolved symbol graph",
        ));
        return;
    };
    let Some(def) = resolve_def_by_id_or_pid(
        inspection,
        id,
        text,
        primary,
        input.foreign_files,
        index,
        diagnostics,
    ) else {
        return;
    };
    if def.kind != "function" {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!(
                "inline-function requires a function definition, got {}",
                def.kind
            ),
        ));
        return;
    }
    if def.name == "main" {
        diagnostics.push(op_error(
            index,
            "LST8007",
            "inline-function cannot inline main",
        ));
        return;
    }
    let def_file = if def.file.is_empty() {
        primary.to_owned()
    } else {
        def.file.clone()
    };
    let content_of = |file: &str| -> Option<&str> {
        if file == primary {
            Some(text)
        } else {
            input.foreign_files.get(file).map(|sf| sf.text.as_str())
        }
    };
    let Some(def_src) = content_of(&def_file) else {
        diagnostics.push(op_error(
            index,
            "LST8004",
            format!("source unavailable for '{}'", def_file),
        ));
        return;
    };
    let Some(def_slice) = def_src.get(def.span.start..def.span.end) else {
        diagnostics.push(invalid_span_diagnostic(
            index,
            def.span.start,
            def.span.end,
            def_src.len(),
        ));
        return;
    };
    let parsed_def = parse_source(&SourceFile::new(def_file.clone(), def_slice.to_owned()));
    if has_errors(&parsed_def.diagnostics) || parsed_def.expressions.len() != 1 {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("could not parse definition for '{}'", def.id),
        ));
        return;
    }
    let Some(items) = parsed_def.expressions[0].as_list() else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("definition '{}' is not a defn form", def.id),
        ));
        return;
    };
    if items.first().and_then(crate::ast::Expr::as_symbol) != Some("defn") {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("inline-function only supports defn forms ('{}')", def.id),
        ));
        return;
    }
    let pub_off = usize::from(items.get(1).is_some_and(|e| e.is_symbol("pub")));
    let name_idx = 1 + pub_off;
    if items
        .get(name_idx)
        .and_then(crate::ast::Expr::as_symbol)
        .is_none()
        || items.len() < name_idx + 4
    {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("inline-function does not support multi-arity '{}'", def.id),
        ));
        return;
    }
    let existing_params: Vec<_> = inspection
        .definitions
        .iter()
        .filter(|d| d.kind == "parameter" && d.owner.as_deref() == Some(def.id.as_str()))
        .collect();
    let Some(param_list) = items[name_idx + 1].as_list() else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!(
                "inline-function could not read parameter list for '{}'",
                def.id
            ),
        ));
        return;
    };
    if param_list.len() != existing_params.len() {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!(
                "inline-function does not yet support generic, lifetime, default, or rest parameters on '{}'",
                def.id
            ),
        ));
        return;
    }
    let mut param_specs: Vec<(String, String)> = Vec::with_capacity(param_list.len());
    for (p_expr, p_def) in param_list.iter().zip(existing_params.iter()) {
        let Some(pair) = p_expr.as_list() else {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!("unsupported parameter shape in '{}'", def.id),
            ));
            return;
        };
        if pair.len() != 2 || pair[0].as_symbol() != Some(p_def.name.as_str()) {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "inline-function does not support default, rest, or generic parameters on '{}'",
                    def.id
                ),
            ));
            return;
        }
        let Some(ty_slice) = def_slice.get(pair[1].span.start..pair[1].span.end) else {
            diagnostics.push(op_error(
                index,
                "LST8004",
                format!("parameter type span out of bounds in '{}'", def.id),
            ));
            return;
        };
        param_specs.push((p_def.name.clone(), ty_slice.to_owned()));
    }
    let mut body_start = name_idx + 3;
    if items
        .get(body_start)
        .and_then(crate::ast::Expr::head_symbol)
        == Some("effects")
    {
        body_start += 1;
    }
    let body_exprs = &items[body_start..];
    if body_exprs.is_empty() {
        diagnostics.push(op_error(
            index,
            "LST8007",
            format!("function '{}' has no body to inline", def.id),
        ));
        return;
    }
    let mut body_slices: Vec<&str> = Vec::with_capacity(body_exprs.len());
    for b in body_exprs {
        let Some(slice) = def_slice.get(b.span.start..b.span.end) else {
            diagnostics.push(op_error(
                index,
                "LST8004",
                format!("body span out of bounds in '{}'", def.id),
            ));
            return;
        };
        body_slices.push(slice);
    }
    let mut call_refs = Vec::new();
    for r in &inspection.references {
        if r.target.as_deref() != Some(def.id.as_str()) {
            continue;
        }
        if r.owner == def.id {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "inline-function cannot inline recursive function '{}'",
                    def.id
                ),
            ));
            return;
        }
        if r.kind != "call" {
            if remove_def {
                diagnostics.push(op_error(
                    index,
                    "LST8007",
                    format!(
                        "cannot remove '{}' while non-call {} reference exists in {}",
                        def.id, r.kind, r.owner
                    ),
                ));
                return;
            }
            continue;
        }
        call_refs.push(r);
    }
    for r in call_refs {
        let ref_file = if r.file.is_empty() {
            primary.to_owned()
        } else {
            r.file.clone()
        };
        let Some(rs) = content_of(&ref_file) else {
            diagnostics.push(op_error(
                index,
                "LST8004",
                format!("source unavailable for '{}'", ref_file),
            ));
            return;
        };
        let Some((open_pos, close_pos, call_slice, call_items)) =
            parse_call_site(rs, &ref_file, r.span, &def.id, index, diagnostics)
        else {
            return;
        };
        let args = &call_items[1..];
        if args.len() != param_specs.len() {
            diagnostics.push(op_error(
                index,
                "LST8007",
                format!(
                    "call site arity {} does not match '{}' parameter count {}",
                    args.len(),
                    def.id,
                    param_specs.len()
                ),
            ));
            return;
        }
        let body_joined = body_slices.join("\n  ");
        let replacement = if param_specs.is_empty() {
            if body_slices.len() == 1 {
                body_slices[0].to_owned()
            } else {
                format!("(do\n  {})", body_joined)
            }
        } else {
            let mut bindings = Vec::with_capacity(param_specs.len());
            for ((pname, pty), arg) in param_specs.iter().zip(args.iter()) {
                let Some(arg_slice) = call_slice.get(arg.span.start..arg.span.end) else {
                    diagnostics.push(op_error(
                        index,
                        "LST8004",
                        format!("call argument span out of bounds for '{}'", def.id),
                    ));
                    return;
                };
                bindings.push(format!("({} {} {})", pname, pty, arg_slice));
            }
            format!("(let ({})\n  {})", bindings.join(" "), body_joined)
        };
        edits.push(ResolvedEdit {
            operation: index,
            file: ref_file,
            edit: TextEdit {
                start: open_pos,
                end: close_pos + 1,
                replacement,
            },
        });
    }
    if remove_def {
        edits.push(ResolvedEdit {
            operation: index,
            file: def_file,
            edit: deletion_edit_for_form(def_src, def.span.start, def.span.end),
        });
    }
}

fn find_enclosing_close_paren(src: &str, from: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut i = from.min(bytes.len());
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escaped = false;
    let mut in_comment = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_comment {
            if b == b'\n' {
                in_comment = false;
            }
            i += 1;
            continue;
        }
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b';' => in_comment = true,
            b'"' => in_str = true,
            b'(' | b'[' => depth += 1,
            b')' | b']' => {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn resolve_def_by_id_or_pid<'a>(
    inspection: &'a Inspection,
    id: &str,
    text: &str,
    path: &str,
    foreign_files: &std::collections::HashMap<String, SourceFile>,
    index: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<&'a crate::inspect::DefinitionInfo> {
    if let Some(def) = inspection
        .definitions
        .iter()
        .find(|definition| definition.id == id)
    {
        return Some(def);
    }
    let pid_matches: Vec<_> = inspection
        .definitions
        .iter()
        .filter(|d| {
            let file_key = if d.file.is_empty() {
                path
            } else {
                d.file.as_str()
            };
            let src = if file_key == path {
                Some(text)
            } else {
                foreign_files.get(file_key).map(|sf| sf.text.as_str())
            };
            let slice = src
                .and_then(|s| s.get(d.span.start..d.span.end))
                .unwrap_or(d.name.as_str());
            let hash = sha256_hex(slice);
            format!("{}:{}", d.kind, &hash[..16]) == id
        })
        .collect();
    match pid_matches.len() {
        1 => Some(pid_matches[0]),
        0 => {
            diagnostics.push(
                op_error(
                    index,
                    "LST8006",
                    format!("no graph definition with id or persistentId '{}'", id),
                )
                .help("run lust inspect --summary --json and use an id or persistentId"),
            );
            None
        }
        n => {
            diagnostics.push(
                op_error(
                    index,
                    "LST8006",
                    format!(
                        "persistentId '{}' is ambiguous ({} matching definitions)",
                        id, n
                    ),
                )
                .help("use the path-based id from lust inspect --summary --json"),
            );
            None
        }
    }
}

fn resolve_rename(
    index: usize,
    id: &str,
    new_name: &str,
    input: &ResolveInput<'_>,
    edits: &mut Vec<ResolvedEdit>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let text = input.text;
    let inspection = input.inspection;
    let path = input.path;
    let Some(inspection) = inspection else {
        diagnostics.push(op_error(
            index,
            "LST8011",
            "rename requires the reference graph but it is unavailable",
        ));
        return;
    };
    let Some(definition) = resolve_def_by_id_or_pid(
        inspection,
        id,
        text,
        path,
        input.foreign_files,
        index,
        diagnostics,
    ) else {
        return;
    };
    let renameable = matches!(
        definition.kind,
        "function"
            | "letrec-function"
            | "parameter"
            | "local"
            | "mutable-local"
            | "match-binding"
            | "for-binding"
            | "mutable-for-binding"
            | "struct"
            | "enum"
            | "field"
            | "enum-variant"
            | "variant-field"
            | "trait-method"
            | "trait-assoc-type"
            | "impl-method"
            | "const"
            | "trait"
            | "type-alias"
            | "macro"
            | "lifetime"
    );
    if !renameable {
        diagnostics.push(
            op_error(
                index,
                "LST8007",
                format!(
                    "renaming {} definitions is not yet supported",
                    definition.kind
                ),
            )
            .help("rename supports functions, macros, consts, letrec functions, parameters, locals, match/for bindings, structs, enums, type aliases, fields, enum variants, variant fields, traits, trait methods, impl methods, trait associated types, and lifetimes"),
        );
        return;
    }
    let valid_name = match definition.kind {
        "struct" | "enum" | "enum-variant" | "trait" | "trait-assoc-type" | "type-alias" => {
            crate::types::is_type_name(new_name)
        }
        "lifetime" => crate::types::is_decl_lifetime_name(new_name),
        _ => is_value_ident(new_name),
    };
    if !valid_name {
        let (what, hint) = match definition.kind {
            "struct" | "enum" | "enum-variant" | "trait" | "trait-assoc-type" | "type-alias" => (
                "type identifier",
                "use ASCII UpperCamelCase names such as ParseTree or TokenKind",
            ),
            "lifetime" => (
                "lifetime identifier",
                "use a lifetime name such as 'src or 'input ('static and '_ cannot be declared)",
            ),
            _ => (
                "value identifier",
                "use lowercase snake_case ASCII names such as total-count",
            ),
        };
        diagnostics.push(
            op_error(
                index,
                "LST8009",
                format!("'{}' is not a valid Lust {}", new_name, what),
            )
            .help(hint),
        );
        return;
    }
    let Some(name_span) = definition.name_span else {
        diagnostics.push(op_error(
            index,
            "LST8007",
            "the compiler does not know the exact identifier span for this definition",
        ));
        return;
    };
    let old_name = &definition.name;

    // Self-verifying rename: every rewrite target must slice exactly to the
    // symbol being renamed. Macro expansion currently retargets spans to the
    // invocation site, so macro-generated references fail this check and the
    // rename is refused rather than silently corrupting source.
    // Multi-file rename: the graph spans the whole project and the
    // transaction rewrites every file the symbol touches. Each rewrite
    // target is verified against the content of the file it lives in, so a
    // foreign file that changed since the project was loaded fails the
    // slice check and refuses the rename rather than corrupting it.
    let content_of = |file: &str| -> Option<&str> {
        if file.is_empty() || file == path {
            Some(text)
        } else {
            input
                .foreign_files
                .get(file)
                .map(|source| source.text.as_str())
        }
    };

    let mut targets: Vec<(String, Span, String)> = Vec::new();
    let definition_file = if definition.file.is_empty() {
        path.to_owned()
    } else {
        definition.file.clone()
    };
    targets.push((definition_file, name_span, "definition".to_owned()));
    for reference in &inspection.references {
        if reference.target.as_deref() == Some(definition.id.as_str()) {
            let file = if reference.file.is_empty() {
                path.to_owned()
            } else {
                reference.file.clone()
            };
            targets.push((
                file,
                reference.span,
                format!("reference in {}", reference.owner),
            ));
        }
    }
    targets.sort_by_key(|(file, span, _)| (file.clone(), span.start, span.end));
    targets.dedup_by_key(|(file, span, _)| (file.clone(), span.start, span.end));

    // Narrow qualified tokens: a reference written `geometry/helper` spans
    // the whole token, but only the final segment is the symbol being
    // renamed. Bare references are already exact.
    let mut imprecise = Vec::new();
    let mut narrowed: Vec<(String, Span, String)> = Vec::new();
    for (file, span, origin) in &targets {
        let Some(content) = content_of(file) else {
            imprecise.push((*span, format!("{} in unavailable file {}", origin, file)));
            continue;
        };
        let Some(slice) = content.get(span.start..span.end) else {
            imprecise.push((*span, origin.clone()));
            continue;
        };
        if slice == old_name {
            narrowed.push((file.clone(), *span, origin.clone()));
            continue;
        }
        if let Some(slash) = slice.rfind('/')
            && slice[slash + 1..] == *old_name
        {
            let narrowed_span = Span {
                start: span.start + slash + 1,
                end: span.end,
            };
            narrowed.push((file.clone(), narrowed_span, origin.clone()));
            continue;
        }
        imprecise.push((*span, origin.clone()));
    }
    if !imprecise.is_empty() {
        let (span, origin) = &imprecise[0];
        let content = targets
            .iter()
            .find(|(_, target_span, target_origin)| target_span == span && target_origin == origin)
            .and_then(|(file, _, _)| content_of(file).map(|content| (file, content)));
        diagnostics.push(
            op_error(
                index,
                "LST8008",
                format!(
                    "rename refused: {} at bytes {}..{} does not slice exactly to '{}'",
                    origin, span.start, span.end, old_name
                ),
            )
            .actual(
                content
                    .and_then(|(_, content)| content.get(span.start..span.end))
                    .map(|slice| format!("'{}'", slice))
                    .unwrap_or_else(|| "<out of bounds>".to_owned()),
            )
            .help("macro-expanded references can carry coarse invocation spans; expand the macro manually or use raw span operations"),
        );
        return;
    }

    let shorthand_bindings: std::collections::HashSet<(String, Span)> =
        if matches!(definition.kind, "field" | "variant-field") {
            inspection
                .definitions
                .iter()
                .filter(|d| {
                    matches!(
                        d.kind,
                        "match-binding"
                            | "local"
                            | "mutable-local"
                            | "for-binding"
                            | "mutable-for-binding"
                    ) && d.name == *old_name
                })
                .filter_map(|d| {
                    let s = d.name_span?;
                    let f = if d.file.is_empty() {
                        path.to_owned()
                    } else {
                        d.file.clone()
                    };
                    Some((f, s))
                })
                .collect()
        } else {
            std::collections::HashSet::new()
        };

    for (file, span, origin) in narrowed {
        let replacement =
            if origin != "definition" && shorthand_bindings.contains(&(file.clone(), span)) {
                format!("({} {})", new_name, old_name)
            } else {
                new_name.to_owned()
            };
        edits.push(ResolvedEdit {
            operation: index,
            file,
            edit: TextEdit {
                start: span.start,
                end: span.end,
                replacement,
            },
        });
    }
}

fn valid_span(text: &str, start: usize, end: usize) -> bool {
    start <= end && end <= text.len() && text.is_char_boundary(start) && text.is_char_boundary(end)
}

fn invalid_span_diagnostic(index: usize, start: usize, end: usize, len: usize) -> Diagnostic {
    op_error(
        index,
        "LST8004",
        format!(
            "span {}..{} is out of bounds, inverted, or mid-character",
            start, end
        ),
    )
    .actual(format!("document length {} bytes", len))
}

fn unknown_id_diagnostic(index: usize, id: &str, top_level: &[TopLevelDefinition]) -> Diagnostic {
    let available = top_level
        .iter()
        .map(|definition| definition.id.clone())
        .collect::<Vec<_>>()
        .join(", ");
    op_error(
        index,
        "LST8006",
        format!("no top-level definition with id '{}'", id),
    )
    .help(format!("available definitions: {}", available))
}

/// All edits are expressed against the original document. Any overlap between
/// edits from different operations (or within one operation) makes the
/// transaction ambiguous and is rejected wholesale.
fn validate_edit_layout(
    edits: &[ResolvedEdit],
    path: &str,
    text: &str,
    foreign_files: &std::collections::HashMap<String, SourceFile>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    // Overlap is only meaningful within one file: byte coordinates are
    // per-file, so edits in different files can never collide.
    let mut by_file: std::collections::BTreeMap<&str, Vec<&ResolvedEdit>> =
        std::collections::BTreeMap::new();
    for resolved in edits {
        by_file
            .entry(resolved.file.as_str())
            .or_default()
            .push(resolved);
    }
    for (file, file_edits) in &by_file {
        let file_len = if *file == path {
            text.len()
        } else {
            foreign_files
                .get(*file)
                .map(|source| source.text.len())
                .unwrap_or(0)
        };
        let mut ordered = file_edits.clone();
        ordered.sort_by_key(|resolved| (resolved.edit.start, resolved.edit.end));
        for pair in ordered.windows(2) {
            let first = &pair[0];
            let second = &pair[1];
            let overlap = first.edit.end > second.edit.start;
            let coincident_inserts = first.edit.start == first.edit.end
                && second.edit.start == second.edit.end
                && first.edit.start == second.edit.start;
            if overlap || coincident_inserts {
                diagnostics.push(
                    Diagnostic::error(
                        "LST8005",
                        format!(
                            "edits from operations {} and {} overlap at bytes {}..{} in {}",
                            first.operation,
                            second.operation,
                            second.edit.start,
                            first.edit.end.min(file_len),
                            file
                        ),
                        None,
                    )
                    .help("express the combined change as a single operation or non-overlapping spans"),
                );
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn document(value: Value) -> PatchDocument {
        let (document, diagnostics) = parse_patch_document(&value);
        assert!(diagnostics.is_empty(), "{:?}", diagnostics);
        document.expect("valid document")
    }

    fn patch(text: &str, value: Value) -> PatchOutcome {
        patch_source("test.lust", text, &document(value))
    }

    const SAMPLE: &str = "(defn helper ((x i64)) i64 (+ x 1))\n\n(defn main () unit\n  (let ((y i64 (helper 2)))\n    (println (helper y))))\n";

    #[test]
    fn replace_insert_delete_apply_against_original_spans() {
        let outcome = patch(
            "abcdef",
            json!({"schemaVersion": 1, "operations": [
                {"op": "replace", "span": {"startByte": 0, "endByte": 1}, "text": "X"},
                {"op": "insert", "atByte": 3, "text": "-"},
                {"op": "delete", "span": {"startByte": 4, "endByte": 5}}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        // Original coordinates: a->X, insert at 3 (after c), delete e.
        assert_eq!(outcome.patched_text.as_deref(), Some("Xbc-df"));
    }

    #[test]
    fn overlapping_edits_are_rejected() {
        let outcome = patch(
            "abcdef",
            json!({"schemaVersion": 1, "operations": [
                {"op": "replace", "span": {"startByte": 0, "endByte": 3}, "text": "X"},
                {"op": "delete", "span": {"startByte": 2, "endByte": 4}}
            ]}),
        );
        assert!(
            outcome
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST8005"),
            "{:?}",
            outcome.diagnostics
        );
        assert!(outcome.patched_text.is_none());
    }

    #[test]
    fn base_hash_mismatch_is_rejected() {
        let outcome = patch(
            "abcdef",
            json!({"schemaVersion": 1, "baseSha256": "deadbeef", "operations": [
                {"op": "delete", "span": {"startByte": 0, "endByte": 1}}
            ]}),
        );
        assert!(
            outcome
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST8002"),
            "{:?}",
            outcome.diagnostics
        );
        assert!(outcome.patched_text.is_none());
    }

    #[test]
    fn matching_base_hash_is_accepted() {
        let hash = sha256_hex("abcdef");
        let outcome = patch(
            "abcdef",
            json!({"schemaVersion": 1, "baseSha256": hash, "operations": [
                {"op": "delete", "span": {"startByte": 0, "endByte": 1}}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        assert_eq!(outcome.patched_text.as_deref(), Some("bcdef"));
    }

    #[test]
    fn rename_function_rewrites_definition_and_call_sites() {
        let outcome = patch(
            SAMPLE,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "function/helper", "newName": "assist"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(patched.contains("(defn assist"));
        assert!(patched.contains("(assist 2)"));
        assert!(patched.contains("(assist y)"));
        assert!(!patched.contains("helper"));
        let compile = outcome.compile.expect("compile");
        assert!(!compile.has_errors(), "{:?}", compile.diagnostics);
    }

    #[test]
    fn rename_local_respects_shadowing() {
        let source = "(defn main () unit\n  (let ((x i64 1))\n    (let ((x i64 2))\n      (println x))\n    (println x)))\n";
        // Rename the outer x: find its id via inspect first.
        let compile = compile_source("test.lust".to_owned(), source.to_owned());
        let inspection = inspect_program(&compile.checked.expect("checked").program);
        let outer = inspection
            .definitions
            .iter()
            .find(|definition| definition.name == "x")
            .expect("outer x");
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": outer.id, "newName": "outer-x"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        // The outer binding and the outer println reference are renamed;
        // the inner shadowing binding and its reference are untouched.
        assert!(patched.contains("(outer-x i64 1)"));
        assert!(patched.contains("(x i64 2)"));
        assert!(patched.matches("outer-x").count() == 2, "{}", patched);
        assert!(patched.matches("(println x)").count() == 1, "{}", patched);
    }

    #[test]
    fn rename_inside_macro_arguments_uses_natural_spans() {
        // Expansion keeps argument spans precise, so references inside macro
        // arguments slice exactly and rename proceeds; the rewritten source
        // re-expands to the new name in every substituted copy.
        let source = "(defmacro twice (body)\n  (quasiquote (do (unquote body) (unquote body))))\n\n(defn helper ((x i64)) i64 (+ x 1))\n\n(defn main () unit\n  (twice (println (helper 1))))\n";
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "function/helper", "newName": "assist"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(
            patched.contains("(twice (println (assist 1)))"),
            "{}",
            patched
        );
        assert!(patched.contains("(defn assist"));
        let compile = outcome.compile.expect("compile");
        assert!(!compile.has_errors(), "{:?}", compile.diagnostics);
    }

    #[test]
    fn rename_inside_macro_templates_rewrites_the_definition() {
        // Template-generated references slice into the defmacro body, so
        // renaming rewrites the template itself and every invocation picks up
        // the new name on re-expansion.
        let source = "(defmacro call-it ()\n  (quasiquote (helper 1)))\n\n(defn helper ((x i64)) i64 (+ x 1))\n\n(defn main () unit\n  (println (call-it)))\n";
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "function/helper", "newName": "assist"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(patched.contains("(quasiquote (assist 1))"), "{}", patched);
        assert!(patched.contains("(defn assist"));
        assert!(patched.contains("(println (call-it))"), "{}", patched);
        let compile = outcome.compile.expect("compile");
        assert!(!compile.has_errors(), "{:?}", compile.diagnostics);
    }

    #[test]
    fn insert_definition_at_eof_uses_blank_line_separation() {
        let outcome = patch(
            SAMPLE,
            json!({"schemaVersion": 1, "operations": [
                {"op": "insert-definition", "text": "(defn extra () unit pass)"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(
            patched.ends_with("    (println (helper y))))\n\n(defn extra () unit pass)\n"),
            "{}",
            patched
        );
    }

    #[test]
    fn insert_definition_after_anchor() {
        let outcome = patch(
            SAMPLE,
            json!({"schemaVersion": 1, "operations": [
                {"op": "insert-definition", "text": "(defn extra () unit pass)", "after": "function/helper"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(
            patched.contains("(+ x 1))\n\n(defn extra () unit pass)\n\n(defn main"),
            "{}",
            patched
        );
    }

    #[test]
    fn delete_definition_consumes_separation_whitespace() {
        let outcome = patch(
            SAMPLE,
            json!({"schemaVersion": 1, "operations": [
                {"op": "delete-definition", "id": "function/helper"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        assert_eq!(
            outcome.patched_text.as_deref(),
            Some("(defn main () unit\n  (let ((y i64 (helper 2)))\n    (println (helper y))))\n")
        );
    }

    #[test]
    fn delete_last_definition_keeps_single_trailing_newline() {
        let outcome = patch(
            SAMPLE,
            json!({"schemaVersion": 1, "operations": [
                {"op": "delete-definition", "id": "function/main"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        assert_eq!(
            outcome.patched_text.as_deref(),
            Some("(defn helper ((x i64)) i64 (+ x 1))\n")
        );
    }

    #[test]
    fn replace_definition_is_exact() {
        let outcome = patch(
            SAMPLE,
            json!({"schemaVersion": 1, "operations": [
                {"op": "replace-definition", "id": "function/helper", "text": "(defn helper ((x i64)) i64 (+ x 2))"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(patched.contains("(+ x 2)"));
        assert!(patched.starts_with("(defn helper ((x i64)) i64 (+ x 2))\n\n(defn main"));
    }

    #[test]
    fn patched_result_is_recompiled() {
        let outcome = patch(
            SAMPLE,
            json!({"schemaVersion": 1, "operations": [
                {"op": "replace", "span": {"startByte": 25, "endByte": 26}, "text": "str"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let compile = outcome.compile.expect("compile");
        // x is declared i64 but annotated str now: the patched compile must
        // report the mismatch so agents see consequences immediately.
        assert!(compile.has_errors(), "{:?}", compile.diagnostics);
    }

    #[test]
    fn malformed_operations_collect_errors() {
        let (_, diagnostics) = parse_patch_document(&json!({"schemaVersion": 1, "operations": [
            {"op": "replace", "span": {"startByte": 0}},
            {"op": "frobnicate"},
            {"text": "x"}
        ]}));
        assert!(diagnostics.len() >= 3, "{:?}", diagnostics);
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST8003"),
            "{:?}",
            diagnostics
        );
    }

    #[test]
    fn unknown_definition_id_lists_available() {
        let outcome = patch(
            SAMPLE,
            json!({"schemaVersion": 1, "operations": [
                {"op": "delete-definition", "id": "function/nope"}
            ]}),
        );
        assert!(
            outcome
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST8006"),
            "{:?}",
            outcome.diagnostics
        );
    }

    #[test]
    fn mid_character_spans_are_rejected() {
        // é is two bytes in UTF-8.
        let outcome = patch(
            "éabc",
            json!({"schemaVersion": 1, "operations": [
                {"op": "delete", "span": {"startByte": 1, "endByte": 3}}
            ]}),
        );
        assert!(
            outcome
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST8004"),
            "{:?}",
            outcome.diagnostics
        );
    }

    #[test]
    fn rename_parameter_rewrites_annotation_and_body_references() {
        let outcome = patch(
            SAMPLE,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "function/helper/param/x", "newName": "value"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(
            patched.contains("(defn helper ((value i64)) i64 (+ value 1))"),
            "{}",
            patched
        );
        // main's local y is untouched.
        assert!(patched.contains("(y i64"));
        let compile = outcome.compile.expect("compile");
        assert!(!compile.has_errors(), "{:?}", compile.diagnostics);
    }

    #[test]
    fn rename_match_binding() {
        let source = "\n(defn main () unit\n  (match (make (Maybe i64) (Some 1))\n    ((Some x) (println x))\n    ((None) pass)))\n";
        let compile = compile_source("test.lust".to_owned(), source.to_owned());
        let inspection = inspect_program(&compile.checked.expect("checked").program);
        let binding = inspection
            .definitions
            .iter()
            .find(|definition| definition.kind == "match-binding")
            .expect("match binding");
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": binding.id, "newName": "inner"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(
            patched.contains("(Some inner) (println inner)"),
            "{}",
            patched
        );
    }

    #[test]
    fn rename_overlapping_span_edit_is_rejected() {
        // A span edit covering the whole defn overlaps the rename's edits.
        let outcome = patch(
            SAMPLE,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "function/helper", "newName": "assist"},
                {"op": "replace", "span": {"startByte": 0, "endByte": 20}, "text": "(defn x"}
            ]}),
        );
        assert!(
            outcome
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST8005"),
            "{:?}",
            outcome.diagnostics
        );
    }

    #[test]
    fn rename_rejects_invalid_identifier() {
        let outcome = patch(
            SAMPLE,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "function/helper", "newName": "not valid"}
            ]}),
        );
        assert!(
            outcome
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST8009"),
            "{:?}",
            outcome.diagnostics
        );
    }

    #[test]
    fn generic_definition_ids_resolve() {
        let source = "(defstruct (Box T) (value T))\n\n(defn main () unit pass)\n";
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "delete-definition", "id": "struct/Box"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        assert_eq!(
            outcome.patched_text.as_deref(),
            Some("(defn main () unit pass)\n")
        );
    }

    #[test]
    fn struct_rename_rewrites_annotations_make_and_definitions() {
        let source = "(defstruct Point (x f64) (y f64))\n\n(defn move ((p Point)) Point\n  (make Point (x (field p x)) (y (field p y))))\n\n(defn main () unit\n  (let ((origin Point (move (make Point (x 1.0) (y 2.0)))))\n    (println (field origin x))))\n";
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "struct/Point", "newName": "Vec2"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(patched.contains("(defstruct Vec2"), "{}", patched);
        assert!(patched.contains("((p Vec2)) Vec2"), "{}", patched);
        assert!(patched.contains("(make Vec2"), "{}", patched);
        assert!(patched.contains("(origin Vec2"), "{}", patched);
        assert!(!patched.contains("Point"), "{}", patched);
        assert!(
            outcome
                .compile
                .as_ref()
                .is_some_and(|compile| !compile.has_errors())
        );
    }

    #[test]
    fn struct_rename_reaches_nested_and_vector_annotations() {
        // User-type tokens inside (vec T), (ref T), casts, and vector element
        // annotations are all tracked references.
        let source = "(defstruct Node (value i64) (children (vec Node)))\n\n(defn first-node ((nodes (vec Node))) (ref Node)\n  (at-ref nodes 0))\n\n(defn main () unit\n  (let ((tree Node (make Node (value 1) (children (vector Node)))))\n    (println (field tree value))))\n";
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "struct/Node", "newName": "TreeNode"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(patched.contains("(children (vec TreeNode))"), "{}", patched);
        assert!(
            patched.contains("((nodes (vec TreeNode))) (ref TreeNode)"),
            "{}",
            patched
        );
        assert!(patched.contains("(vector TreeNode)"), "{}", patched);
        assert!(patched.contains("(tree TreeNode"), "{}", patched);
        assert!(!patched.contains("(vec Node)"), "{}", patched);
        assert!(!patched.contains("(ref Node)"), "{}", patched);
        assert!(!patched.contains("(vector Node)"), "{}", patched);
        assert!(
            outcome
                .compile
                .as_ref()
                .is_some_and(|compile| !compile.has_errors())
        );
    }

    #[test]
    fn generic_struct_rename_rewrites_instantiated_annotations() {
        let source = "(defstruct (Pair2 A B) (first A) (second B))\n\n(defn make-pair (A B) ((a A) (b B)) (Pair2 A B)\n  (make (Pair2 A B) (first a) (second b)))\n\n(defn main () unit\n  (let ((pair (Pair2 i64 str) (make-pair 1 \"x\")))\n    (println (field pair second))))\n";
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "struct/Pair2", "newName": "Duo"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(patched.contains("(defstruct (Duo A B)"), "{}", patched);
        assert!(patched.contains("(Duo A B)"), "{}", patched);
        assert!(patched.contains("(pair (Duo i64 str)"), "{}", patched);
        // Type parameters are not type references and must be untouched.
        assert!(patched.contains("(first A)"), "{}", patched);
        assert!(
            outcome
                .compile
                .as_ref()
                .is_some_and(|compile| !compile.has_errors())
        );
    }

    #[test]
    fn enum_rename_rewrites_annotations_and_construction() {
        let source = "(defenum (Opt T) (None) (Some T))\n\n(defn unwrap-or (T) ((value (Opt T)) (default T)) T\n  (match value\n    ((Some x) x)\n    ((None) default)))\n\n(defn main () unit\n  (println (unwrap-or (make (Opt i64) (Some 9)) 3)))\n";
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "enum/Opt", "newName": "Optional"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(patched.contains("(defenum (Optional T)"), "{}", patched);
        assert!(patched.contains("((value (Optional T))"), "{}", patched);
        assert!(patched.contains("(make (Optional i64)"), "{}", patched);
        // Variant names and pattern contents are unaffected by the enum rename.
        assert!(patched.contains("(Some 9)"), "{}", patched);
        assert!(patched.contains("((Some x) x)"), "{}", patched);
        assert!(
            outcome
                .compile
                .as_ref()
                .is_some_and(|compile| !compile.has_errors())
        );
    }

    #[test]
    fn variant_rename_rewrites_patterns_and_construction() {
        let source = "(defenum (Opt T) (None) (Some T))\n\n(defn unwrap-or (T) ((value (Opt T)) (default T)) T\n  (match value\n    ((Some x) x)\n    ((None) default)))\n\n(defn main () unit\n  (println (unwrap-or (make (Opt i64) (Some 9)) 3)))\n";
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "enum/Opt/variant/Some", "newName": "Just"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(
            patched.contains("(Just T))"),
            "definition rewritten: {}",
            patched
        );
        assert!(
            patched.contains("((Just x) x)"),
            "pattern rewritten: {}",
            patched
        );
        assert!(
            patched.contains("(Just 9)"),
            "construction rewritten: {}",
            patched
        );
        assert!(
            patched.contains("(None)"),
            "sibling variant untouched: {}",
            patched
        );
        assert!(
            outcome
                .compile
                .as_ref()
                .is_some_and(|compile| !compile.has_errors())
        );
    }

    #[test]
    fn field_rename_is_type_directed() {
        // Two structs share a field name; renaming one must not touch the other.
        let source = "(defstruct Alpha (count i64))\n(defstruct Beta (count i64))\n\n(defn main () unit\n  (let ((mut a Alpha (make Alpha (count 1))))\n    (set! (field a count) 2)\n    (println (field a count)))\n  (let ((b Beta (make Beta (count 3))))\n    (println (field b count))))\n";
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "struct/Alpha/field/count", "newName": "total"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        assert!(
            patched.contains("(defstruct Alpha (total i64))"),
            "{}",
            patched
        );
        assert!(patched.contains("(make Alpha (total 1))"), "{}", patched);
        assert!(
            patched.contains("(set! (field a total) 2)"),
            "assignment place rewritten: {}",
            patched
        );
        assert!(patched.contains("(println (field a total))"), "{}", patched);
        assert!(
            patched.contains("(defstruct Beta (count i64))"),
            "Beta untouched: {}",
            patched
        );
        assert!(
            patched.contains("(println (field b count))"),
            "Beta uses untouched: {}",
            patched
        );
        assert!(
            outcome
                .compile
                .as_ref()
                .is_some_and(|compile| !compile.has_errors())
        );
    }

    #[test]
    fn type_rename_inside_macro_templates_and_arguments() {
        let source = "(defmacro make-maybe (value)\n  (quasiquote (make (Opt i64) (Some (unquote value)))))\n\n(defenum (Opt T) (None) (Some T))\n\n(defn main () unit\n  (let ((x (Opt i64) (make-maybe 4)))\n    (println 1)))\n";
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "enum/Opt", "newName": "Optional"}
            ]}),
        );
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let patched = outcome.patched_text.expect("patched");
        // Template occurrence rewritten inside the defmacro body.
        assert!(
            patched.contains("(make (Optional i64)"),
            "template rewritten: {}",
            patched
        );
        // Argument-position annotation in the invocation rewritten.
        assert!(
            patched.contains("(x (Optional i64)"),
            "invocation rewritten: {}",
            patched
        );
        assert!(
            outcome
                .compile
                .as_ref()
                .is_some_and(|compile| !compile.has_errors())
        );
    }

    #[test]
    fn type_rename_rejects_lowercase_names() {
        let source = "(defstruct Point (x f64) (y f64))\n\n(defn main () unit pass)\n";
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "struct/Point", "newName": "point2"}
            ]}),
        );
        assert!(
            outcome
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST8009"),
            "{:?}",
            outcome.diagnostics
        );
    }

    #[test]
    fn value_rename_rejects_invalid_identifiers() {
        let source =
            "(defn helper ((x i64)) i64 (+ x 1))\n\n(defn main () unit (println (helper 1)))\n";
        let outcome = patch(
            source,
            json!({"schemaVersion": 1, "operations": [
                {"op": "rename", "id": "function/helper", "newName": "9lives"}
            ]}),
        );
        assert!(
            outcome
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST8009"),
            "{:?}",
            outcome.diagnostics
        );
    }
}
