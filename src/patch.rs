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
    ConvertToTypedError {
        id: String,
        error_type: String,
        mapper: Option<String>,
        variant: Option<String>,
    },
    ExtractFunction {
        start: usize,
        end: usize,
        name: String,
        params: Option<Vec<(String, String)>>,
        return_type: Option<String>,
    },
    ExtractConstant {
        start: usize,
        end: usize,
        name: String,
        ty: Option<String>,
    },
    ApplyHint {
        fix_id: String,
        function: Option<String>,
    },
    ChangeSignature {
        id: String,
        arity: Option<usize>,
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
                | PatchOperation::ConvertToTypedError { .. }
                | PatchOperation::ApplyHint { .. }
                | PatchOperation::ChangeSignature { .. }
                | PatchOperation::InlineFunction { .. }
        ) || matches!(
            self,
            PatchOperation::ExtractFunction { params: None, .. }
                | PatchOperation::ExtractFunction {
                    return_type: None,
                    ..
                }
                | PatchOperation::ExtractConstant { ty: None, .. }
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
                | PatchOperation::ConvertToTypedError { .. }
                | PatchOperation::ExtractFunction { .. }
                | PatchOperation::ExtractConstant { .. }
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
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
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
        "convert-to-typed-error" => {
            let fn_id = id(&mut errors);
            let error_type = match object.get("errorType").and_then(Value::as_str) {
                Some(t) if !t.trim().is_empty() => Some(t.trim().to_owned()),
                _ => {
                    errors.push(op_error(
                        index,
                        "LST8001",
                        "convert-to-typed-error requires a non-empty \"errorType\" string",
                    ));
                    None
                }
            };
            let mapper = match object.get("mapper") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_str() {
                    Some(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
                    _ => {
                        errors.push(op_error(
                            index,
                            "LST8001",
                            "convert-to-typed-error \"mapper\" must be a non-empty string",
                        ));
                        None
                    }
                },
            };
            let variant = match object.get("variant") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_str() {
                    Some(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
                    _ => {
                        errors.push(op_error(
                            index,
                            "LST8001",
                            "convert-to-typed-error \"variant\" must be a non-empty string",
                        ));
                        None
                    }
                },
            };
            if mapper.is_some() && variant.is_some() {
                errors.push(op_error(
                    index,
                    "LST8010",
                    "convert-to-typed-error accepts either \"mapper\" or \"variant\", not both",
                ));
            } else if mapper.is_none() && variant.is_none() {
                errors.push(op_error(
                    index,
                    "LST8001",
                    "convert-to-typed-error requires \"mapper\" or \"variant\"",
                ));
            }
            if errors.is_empty() {
                Ok(PatchOperation::ConvertToTypedError {
                    id: fn_id.expect("validated"),
                    error_type: error_type.expect("validated"),
                    mapper,
                    variant,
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
            let return_type = match object.get("returnType") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_str() {
                    Some(t) if !t.trim().is_empty() => Some(t.to_owned()),
                    _ => {
                        errors.push(op_error(
                            index,
                            "LST8001",
                            "extract-function \"returnType\" must be a non-empty string",
                        ));
                        None
                    }
                },
            };
            let params = match object.get("params") {
                None | Some(Value::Null) => None,
                Some(Value::Array(arr)) => {
                    let mut parsed_params = Vec::new();
                    for item in arr {
                        if let (Some(pn), Some(pt)) = (
                            item.get("name").and_then(Value::as_str),
                            item.get("type").and_then(Value::as_str),
                        ) {
                            parsed_params.push((pn.to_owned(), pt.to_owned()));
                        } else {
                            errors.push(op_error(
                                index,
                                "LST8001",
                                "extract-function params entries require name and type strings",
                            ));
                        }
                    }
                    Some(parsed_params)
                }
                Some(_) => {
                    errors.push(op_error(
                        index,
                        "LST8001",
                        "extract-function \"params\" must be an array",
                    ));
                    None
                }
            };
            if errors.is_empty() {
                let (start, end) = span.expect("validated");
                Ok(PatchOperation::ExtractFunction {
                    start,
                    end,
                    name: name.expect("validated"),
                    params,
                    return_type,
                })
            } else {
                Err(errors)
            }
        }
        "extract-constant" => {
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
                    "extract-constant requires a \"span\" object with startByte/endByte",
                ));
            }
            let name = match object.get("name").and_then(Value::as_str) {
                Some(n) if is_value_ident(n) => Some(n.to_owned()),
                _ => {
                    errors.push(op_error(
                        index,
                        "LST8009",
                        "extract-constant requires a valid value identifier \"name\"",
                    ));
                    None
                }
            };
            let ty = match object.get("type") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_str() {
                    Some(t) if !t.trim().is_empty() => Some(t.to_owned()),
                    _ => {
                        errors.push(op_error(
                            index,
                            "LST8001",
                            "extract-constant \"type\" must be a non-empty string",
                        ));
                        None
                    }
                },
            };
            if errors.is_empty() {
                let (start, end) = span.expect("validated");
                Ok(PatchOperation::ExtractConstant {
                    start,
                    end,
                    name: name.expect("validated"),
                    ty,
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
            let arity = match object.get("arity") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_u64() {
                    Some(n) => Some(n as usize),
                    None => {
                        errors.push(op_error(
                            index,
                            "LST8001",
                            "change-signature \"arity\" must be a non-negative integer",
                        ));
                        None
                    }
                },
            };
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
                    arity,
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
            "replace | insert | delete | replace-definition | insert-definition | delete-definition | rename | convert-to-ref | convert-to-typed-error | extract-function | extract-constant | apply-hint | change-signature | inline-function",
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
    let mut graph_compile: Option<CompileResult> = None;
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
            graph_compile = Some(compile);
        }
    }
    let checked_program = graph_compile
        .as_ref()
        .and_then(|c| c.checked.as_ref())
        .map(|c| &c.program);

    if diagnostics.is_empty() {
        for (index, operation) in document.operations.iter().enumerate() {
            resolve_operation(
                index,
                operation,
                &ResolveInput {
                    text,
                    top_level: &top_level,
                    inspection: inspection.as_ref(),
                    checked_program,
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
    checked_program: Option<&'a crate::typed::CheckedProgram>,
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
        PatchOperation::ConvertToTypedError {
            id,
            error_type,
            mapper,
            variant,
        } => {
            patch_refactors::resolve_convert_to_typed_error(
                index,
                id,
                error_type,
                mapper.as_deref(),
                variant.as_deref(),
                input,
                edits,
                diagnostics,
            );
        }
        PatchOperation::ExtractFunction {
            start,
            end,
            name,
            params,
            return_type,
        } => {
            resolve_extract_function(
                index,
                *start,
                *end,
                name,
                params.as_deref(),
                return_type.as_deref(),
                input,
                edits,
                diagnostics,
            );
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
        PatchOperation::ExtractConstant {
            start,
            end,
            name,
            ty,
        } => {
            resolve_extract_constant(
                index,
                *start,
                *end,
                name,
                ty.as_deref(),
                input,
                edits,
                diagnostics,
            );
        }
        PatchOperation::ChangeSignature {
            id,
            arity,
            append_params,
            remove_params,
            reorder_params,
        } => {
            resolve_change_signature(
                index,
                id,
                *arity,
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

#[path = "patch_refactors.rs"]
mod patch_refactors;
use self::patch_refactors::*;
#[cfg(test)]
#[path = "patch_tests.rs"]
mod tests;
