use super::output::io_diagnostic;
use lust::diagnostic::Diagnostic;
use serde_json::json;
use std::path::Path;
use std::process::ExitCode;

pub fn registry_command(
    action: &str,
    dir: &str,
    output: Option<&Path>,
    json_output: bool,
) -> ExitCode {
    let fail = |diag: Diagnostic| -> ExitCode {
        if json_output {
            let payload = json!({
                "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "registry",
                "action": action,
                "ok": false,
                "diagnostics": [{
                    "severity": "error",
                    "code": diag.code,
                    "message": diag.message,
                }],
            });
            println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
        } else {
            eprintln!("error[{}]: {}", diag.code, diag.message);
        }
        ExitCode::FAILURE
    };
    let (index, from_cache) = match action {
        "index" => match lust::packages::build_registry_index(Path::new(dir)) {
            Ok(index) => (index, false),
            Err(diag) => return fail(diag),
        },
        "fetch" => {
            let cache_dir = lust::backend::resolve_cache_dir(None);
            match lust::packages::fetch_static_registry_index(dir, &cache_dir) {
                Ok(pair) => pair,
                Err(diag) => return fail(diag),
            }
        }
        _ => {
            return fail(Diagnostic::error(
                "LST6025",
                format!(
                    "unknown registry action '{}'; expected index or fetch",
                    action
                ),
                None,
            ));
        }
    };
    let rendered = serde_json::to_string_pretty(&index).expect("index json");
    if let Some(out_path) = output
        && let Err(error) = lust::fsutil::write_file_atomic(out_path, rendered.as_bytes())
    {
        return fail(io_diagnostic(out_path, "write registry index", &error));
    }
    if json_output {
        let payload = json!({
            "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
            "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
            "command": "registry",
            "action": action,
            "ok": true,
            "fromCache": from_cache,
            "diagnostics": [],
            "registryDir": dir,
            "output": output.map(|p| p.display().to_string()),
            "index": index,
        });
        println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
    } else if let Some(out_path) = output {
        println!("wrote {}", out_path.display());
    } else {
        println!("{}", rendered);
    }
    ExitCode::SUCCESS
}
