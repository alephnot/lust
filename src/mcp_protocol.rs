use lust::diagnostic::{SCHEMA_VERSION, explain_code};
use lust::guide::guide_json;
use lust::schema::{JSON_SCHEMA_DRAFT, schema_for};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum LogLevel {
    Debug = 0,
    Info = 1,
    Notice = 2,
    #[default]
    Warning = 3,
    Error = 4,
    Critical = 5,
    Alert = 6,
    Emergency = 7,
}

impl LogLevel {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "debug" => Some(Self::Debug),
            "info" => Some(Self::Info),
            "notice" => Some(Self::Notice),
            "warning" => Some(Self::Warning),
            "error" => Some(Self::Error),
            "critical" => Some(Self::Critical),
            "alert" => Some(Self::Alert),
            "emergency" => Some(Self::Emergency),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Notice => "notice",
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Critical => "critical",
            Self::Alert => "alert",
            Self::Emergency => "emergency",
        }
    }
}

pub struct McpState {
    pub session_id: String,
    pub log_level: LogLevel,
    pub cancelled: HashSet<String>,
}

impl Default for McpState {
    fn default() -> Self {
        Self {
            session_id: lust::schema::new_session_id("mcp"),
            log_level: LogLevel::default(),
            cancelled: HashSet::new(),
        }
    }
}

impl McpState {
    pub fn request_key(id: &Value) -> String {
        serde_json::to_string(id).unwrap_or_default()
    }

    pub fn cancel(&mut self, request_id: &Value) {
        self.cancelled.insert(Self::request_key(request_id));
    }

    pub fn take_cancelled(&mut self, id: &Value) -> bool {
        self.cancelled.remove(&Self::request_key(id))
    }

    pub fn is_cancelled(&self, id: &Value) -> bool {
        self.cancelled.contains(&Self::request_key(id))
    }
}

pub fn progress_notification(token: &Value, progress: u64, total: u64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "notifications/progress",
        "params": {
            "progressToken": token,
            "progress": progress,
            "total": total,
            "message": message,
        },
    })
}

pub fn log_notification(level: LogLevel, logger: &str, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "notifications/message",
        "params": {
            "level": level.as_str(),
            "logger": logger,
            "data": message,
        },
    })
}

fn generic_envelope_output_schema(command: &str) -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT,
        "type": "object",
        "required": ["schemaVersion", "tool", "command", "ok", "diagnostics"],
        "properties": {
            "schemaVersion": { "const": SCHEMA_VERSION },
            "tool": {
                "type": "object",
                "required": ["name", "version"],
                "properties": {
                    "name": { "const": "lust" },
                    "version": { "type": "string" }
                }
            },
            "command": { "const": command },
            "ok": { "type": "boolean" },
            "diagnostics": { "type": "array" },
            "truncated": { "type": "boolean" },
            "omittedCount": { "type": "integer", "minimum": 0 },
            "nextCursor": { "anyOf": [{ "type": "integer", "minimum": 0 }, { "type": "null" }] },
            "maxBytes": { "type": "integer", "minimum": 1 }
        },
        "additionalProperties": true
    })
}

pub fn output_schema_for(tool: &str) -> Value {
    match tool {
        "check" | "inspect" | "patch" | "fix" | "test" | "explain" => {
            schema_for(tool).expect("known schema")
        }
        "guide" => json!({
            "$schema": JSON_SCHEMA_DRAFT,
            "type": "object",
            "required": ["ok"],
            "properties": {
                "ok": { "type": "boolean" },
                "guide": schema_for("guide").expect("guide schema"),
                "diagnostics": { "type": "array" }
            },
            "additionalProperties": true
        }),
        "batch" => json!({
            "$schema": JSON_SCHEMA_DRAFT,
            "type": "object",
            "required": ["schemaVersion", "tool", "command", "ok", "completed", "total", "results", "diagnostics"],
            "properties": {
                "schemaVersion": { "const": SCHEMA_VERSION },
                "tool": { "type": "object" },
                "command": { "const": "batch" },
                "ok": { "type": "boolean" },
                "completed": { "type": "integer", "minimum": 0 },
                "total": { "type": "integer", "minimum": 0 },
                "results": { "type": "array" },
                "diagnostics": { "type": "array" }
            },
            "additionalProperties": true
        }),
        "symbol" | "references" | "callers" | "callees" => {
            schema_for("inspect").expect("inspect schema")
        }
        other => generic_envelope_output_schema(other),
    }
}

pub fn annotations_for(tool: &str) -> Value {
    let (read_only, destructive, idempotent, open_world) = match tool {
        "check" | "inspect" | "expand" | "emit" | "map-trace" | "guide" | "symbol"
        | "references" | "callers" | "callees" | "explain" | "tree" | "outdated" | "audit"
        | "doc" => (true, false, true, false),
        "fmt" | "build" => (false, false, true, false),
        "test" => (false, false, true, true),
        "fix" | "patch" | "new" => (false, false, false, false),
        "cache" => (false, true, false, false),
        "registry" => (false, false, false, true),
        "run" => (false, true, false, true),
        "batch" => (false, false, false, true),
        _ => (false, false, false, true),
    };
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": open_world,
    })
}

pub fn enrich_tools(mut tools: Value) -> Value {
    if let Some(list) = tools.as_array_mut() {
        for tool in list {
            let Some(obj) = tool.as_object_mut() else {
                continue;
            };
            let Some(name) = obj.get("name").and_then(Value::as_str).map(str::to_owned) else {
                continue;
            };
            obj.insert("annotations".to_owned(), annotations_for(&name));
            obj.insert("outputSchema".to_owned(), output_schema_for(&name));
        }
    }
    tools
}

pub fn resources_list() -> Value {
    let guide = guide_json();
    let mut resources = vec![json!({
        "uri": "lust://guide/all",
        "name": "guide-all",
        "description": "Full machine-readable Lust language guide (schemaVersion=1)",
        "mimeType": "application/json",
    })];
    if let Some(map) = guide.as_object() {
        for key in map.keys() {
            if key == "schemaVersion" {
                continue;
            }
            resources.push(json!({
                "uri": format!("lust://guide/{key}"),
                "name": format!("guide-{key}"),
                "description": format!("Lust language guide section '{key}'"),
                "mimeType": "application/json",
            }));
        }
    }
    resources.push(json!({
        "uri": "lust://project/manifest",
        "name": "project-manifest",
        "description": "Current directory lust.toml package manifest",
        "mimeType": "text/plain",
    }));
    resources.push(json!({
        "uri": "lust://project/graph",
        "name": "project-graph",
        "description": "Compact symbol/effects summary for the current directory project",
        "mimeType": "application/json",
    }));
    json!({ "resources": resources })
}

pub fn resource_templates_list() -> Value {
    json!({
        "resourceTemplates": [
            {
                "uriTemplate": "lust://guide/{section}",
                "name": "guide-section",
                "description": "Read a single section of the Lust language guide",
                "mimeType": "application/json",
            },
            {
                "uriTemplate": "lust://diagnostics/{code}",
                "name": "diagnostic-explanation",
                "description": "Explain a Lust LSTxxxx or remapped rustc E-code",
                "mimeType": "application/json",
            },
            {
                "uriTemplate": "lust://file/{path}",
                "name": "workspace-file",
                "description": "Read a workspace-relative source file inside the current working directory",
                "mimeType": "text/plain",
            },
        ]
    })
}

fn safe_workspace_file(rel: &str) -> Result<PathBuf, (i64, String)> {
    let candidate = Path::new(rel);
    if candidate.is_absolute() {
        return Err((
            -32602,
            format!("lust://file/ path must be relative: '{rel}'"),
        ));
    }
    for comp in candidate.components() {
        if matches!(comp, Component::ParentDir | Component::Prefix(_)) {
            return Err((
                -32602,
                format!("lust://file/ path traversal rejected: '{rel}'"),
            ));
        }
    }
    let cwd = std::env::current_dir()
        .map_err(|e| (-32603, format!("failed to resolve working directory: {e}")))?;
    let joined = cwd.join(candidate);
    if joined.exists() {
        let canon_cwd = cwd.canonicalize().map_err(|e| {
            (
                -32603,
                format!("failed to canonicalize working directory: {e}"),
            )
        })?;
        let canon_target = joined
            .canonicalize()
            .map_err(|e| (-32002, format!("failed to resolve '{rel}': {e}")))?;
        if !canon_target.starts_with(&canon_cwd) {
            return Err((
                -32602,
                format!("lust://file/ symlink escape rejected: '{rel}'"),
            ));
        }
        return Ok(canon_target);
    }
    Ok(joined)
}

pub fn resources_read(params: &Value) -> Result<Value, (i64, String)> {
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or((
            -32602,
            "resources/read requires a \"uri\" string".to_owned(),
        ))?;

    if uri == "lust://guide/all" {
        let text = serde_json::to_string_pretty(&guide_json()).expect("guide json");
        return Ok(json!({
            "contents": [{ "uri": uri, "mimeType": "application/json", "text": text }]
        }));
    }
    if let Some(section) = uri.strip_prefix("lust://guide/") {
        let val = lust::guide::guide_filtered(Some(section), None).map_err(|msg| (-32002, msg))?;
        let text = serde_json::to_string_pretty(&val).expect("guide section json");
        return Ok(json!({
            "contents": [{ "uri": uri, "mimeType": "application/json", "text": text }]
        }));
    }
    if let Some(code) = uri.strip_prefix("lust://diagnostics/") {
        let info = explain_code(code)
            .ok_or_else(|| (-32002, format!("unknown diagnostic code '{code}'")))?;
        let text = serde_json::to_string_pretty(&info).expect("explain json");
        return Ok(json!({
            "contents": [{ "uri": uri, "mimeType": "application/json", "text": text }]
        }));
    }
    if uri == "lust://project/manifest" {
        let manifest_path = Path::new("lust.toml");
        let text = std::fs::read_to_string(manifest_path)
            .map_err(|e| (-32002, format!("failed to read lust.toml: {e}")))?;
        return Ok(json!({
            "contents": [{ "uri": uri, "mimeType": "text/plain", "text": text }]
        }));
    }
    if uri == "lust://project/graph" {
        let cwd = std::env::current_dir()
            .map_err(|e| (-32603, format!("failed to resolve working directory: {e}")))?;
        let compiled = crate::cli::driver::compile_file_with_options(&cwd, None, false);
        if compiled.has_errors() {
            let msg = compiled
                .diagnostics
                .iter()
                .map(|d| format!("[{}] {}", d.code, d.message))
                .collect::<Vec<_>>()
                .join("; ");
            return Err((-32002, format!("project graph unavailable: {msg}")));
        }
        let mut graph = json!({});
        if let Some(checked) = &compiled.checked {
            let insp = lust::inspect::inspect_program(&checked.program);
            graph = lust::inspect::inspection_json_in_filtered(
                &compiled.files,
                &compiled.source,
                &insp,
                &lust::inspect::InspectFilter {
                    summary: true,
                    ..Default::default()
                },
            );
        }
        let text = serde_json::to_string_pretty(&graph).expect("graph json");
        return Ok(json!({
            "contents": [{ "uri": uri, "mimeType": "application/json", "text": text }]
        }));
    }
    if let Some(rel) = uri.strip_prefix("lust://file/") {
        let path = safe_workspace_file(rel)?;
        let text = std::fs::read_to_string(&path)
            .map_err(|e| (-32002, format!("failed to read '{}': {e}", rel)))?;
        return Ok(json!({
            "contents": [{ "uri": uri, "mimeType": "text/plain", "text": text }]
        }));
    }
    Err((-32002, format!("unknown resource URI: {uri}")))
}

pub fn prompts_list() -> Value {
    json!({
        "prompts": [
            {
                "name": "fix-diagnostic",
                "description": "Diagnose and repair a Lust compiler or ownership diagnostic using explain, fix, and patch.",
                "arguments": [
                    { "name": "path", "description": "Source file or project directory", "required": true },
                    { "name": "code", "description": "Optional LSTxxxx or rustc E-code", "required": false },
                ],
            },
            {
                "name": "refactor-safe",
                "description": "Safely refactor a symbol using inspect persistentId/callers, atomic patch, and test verification.",
                "arguments": [
                    { "name": "path", "description": "Source file or project directory", "required": true },
                    { "name": "symbol", "description": "Target symbol name or persistentId", "required": true },
                    { "name": "goal", "description": "Desired refactoring goal", "required": false },
                ],
            },
            {
                "name": "review-ownership",
                "description": "Audit explicit clones, borrows, and inferred effects across a Lust file or package.",
                "arguments": [
                    { "name": "path", "description": "Source file or project directory", "required": true },
                ],
            },
            {
                "name": "write-deftest",
                "description": "Author deterministic inline deftest and prop-check coverage for a Lust function.",
                "arguments": [
                    { "name": "path", "description": "Source file path", "required": true },
                    { "name": "function", "description": "Target function name", "required": true },
                ],
            },
        ]
    })
}

fn prompt_arg<'a>(
    args: &'a Map<String, Value>,
    name: &str,
    prompt: &str,
    required: bool,
) -> Result<&'a str, (i64, String)> {
    match args.get(name).and_then(Value::as_str) {
        Some(v) if !v.is_empty() => Ok(v),
        _ if required => Err((
            -32602,
            format!("prompt '{prompt}' requires non-empty string argument '{name}'"),
        )),
        _ => Ok(""),
    }
}

pub fn prompts_get(params: &Value) -> Result<Value, (i64, String)> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or((-32602, "prompts/get requires a \"name\" string".to_owned()))?;
    let empty = Map::new();
    let args = match params.get("arguments") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(m)) => m,
        Some(_) => {
            return Err((
                -32602,
                "prompts/get \"arguments\" must be an object".to_owned(),
            ));
        }
    };
    let (desc, text) = match name {
        "fix-diagnostic" => {
            let path = prompt_arg(args, "path", name, true)?;
            let code = prompt_arg(args, "code", name, false)?;
            let code_step = if code.is_empty() {
                "Run `check` on the target and inspect each diagnostic's `why` URI (`lust://diagnostics/<code>`).".to_owned()
            } else {
                format!(
                    "Read resource `lust://diagnostics/{code}` (or run `explain` for `{code}`) before editing."
                )
            };
            (
                "Fix a Lust diagnostic using structured tools",
                format!(
                    "Target: `{path}`.\n1. {code_step}\n2. Run `fix` with `dryRun: true` first to preview mechanical/behavior-preserving edits.\n3. Keep ownership changes explicit (`ref`, `mutref`, `clone`, `fn move`) — never hide allocations.\n4. Apply minimal `patch` edits with `baseSha256` and re-run `check` + `test`."
                ),
            )
        }
        "refactor-safe" => {
            let path = prompt_arg(args, "path", name, true)?;
            let symbol = prompt_arg(args, "symbol", name, true)?;
            let goal = prompt_arg(args, "goal", name, false)?;
            let goal_line = if goal.is_empty() {
                "Apply the minimal behavior-preserving refactor."
            } else {
                goal
            };
            (
                "Safely refactor a Lust symbol",
                format!(
                    "Target: `{path}`, symbol: `{symbol}`.\nGoal: {goal_line}\n1. Query `symbol`, `callers`, and `references` (bounded with `maxBytes`) to gather `persistentId` and `baseSha256`.\n2. Use `patch` (`rename`, `extract-function`, `change-signature`, or `inline-function`) with `dryRun: true` first.\n3. Commit atomically with `requireClean: true` and verify with `test`."
                ),
            )
        }
        "review-ownership" => {
            let path = prompt_arg(args, "path", name, true)?;
            (
                "Review Lust ownership hints and effects",
                format!(
                    "Target: `{path}`.\n1. Call `inspect` with `hintsOnly: true` and `effectsOnly: true`.\n2. Review each `LST3502` / `borrow-param` / `redundant-lifetime` / `dead-defn` hint.\n3. Apply safe hints via `fix` (`dryRun: true` first) while keeping any `manual-review` clone/borrow changes explicit for human review.\n4. Confirm zero regressions with `check` and `test`."
                ),
            )
        }
        "write-deftest" => {
            let path = prompt_arg(args, "path", name, true)?;
            let func = prompt_arg(args, "function", name, true)?;
            (
                "Add deterministic deftest and prop-check tests",
                format!(
                    "Target: `{path}`, function: `{func}`.\n1. Query `symbol` for `{func}` to inspect exact parameter types, return type, and effects.\n2. Add `(deftest ...)` covering normal, boundary, and error paths plus `(prop-check ...)` where invariants apply.\n3. Insert via `patch`, format via `fmt`, and run `test` with a deterministic `seed`."
                ),
            )
        }
        other => return Err((-32602, format!("unknown prompt: {other}"))),
    };
    Ok(json!({
        "description": desc,
        "messages": [
            {
                "role": "user",
                "content": { "type": "text", "text": text },
            }
        ],
    }))
}
