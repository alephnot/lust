use lust::diagnostic::{Diagnostic, Severity};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::ExitCode;

fn load_manifest_or_workspace(
    target: &Path,
) -> Result<(lust::manifest::Manifest, Vec<lust::manifest::Manifest>), Vec<Diagnostic>> {
    let manifest_path = lust::manifest::find_manifest(target).ok_or_else(|| {
        vec![Diagnostic::error(
            "LST6020",
            format!("no lust.toml found at '{}'", target.display()),
            None,
        )]
    })?;
    let (manifest_opt, mut diags) = lust::manifest::load_manifest(&manifest_path);
    let Some(mut root) = manifest_opt else {
        return Err(diags);
    };
    let mut members = Vec::new();
    if !root.workspace_members.is_empty() {
        for rel in &root.workspace_members {
            let mp = root.root_dir.join(rel).join("lust.toml");
            let (mopt, m_diags) = lust::manifest::load_manifest(&mp);
            diags.extend(m_diags);
            if let Some(mut member) = mopt {
                diags.extend(lust::packages::resolve(&mut member));
                members.push(member);
            }
        }
    } else {
        diags.extend(lust::packages::resolve(&mut root));
    }
    if diags.iter().any(|d| d.severity == Severity::Error) {
        return Err(diags);
    }
    Ok((root, members))
}

fn manifest_deps_json(m: &lust::manifest::Manifest) -> Value {
    let deps: Vec<Value> = m
        .dep_specs
        .iter()
        .map(|spec| {
            let (kind, source) = match &spec.source {
                lust::manifest::DepSource::Path(p) => ("path", p.display().to_string()),
                lust::manifest::DepSource::Registry(p) => ("registry", p.display().to_string()),
                lust::manifest::DepSource::Git { location, .. } => ("git", location.clone()),
            };
            let locked_ver = m
                .package_lock
                .as_ref()
                .and_then(|l| l.packages.get(&spec.name))
                .map(|e| e.version.clone());
            json!({
                "name": spec.name,
                "kind": kind,
                "source": source,
                "requirement": spec.req.as_ref().map(|r| r.to_string()),
                "resolvedVersion": locked_ver,
            })
        })
        .collect();
    let crates: Vec<Value> = m
        .crates
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "version": c.version,
                "path": c.path.as_ref().map(|p| p.display().to_string()),
                "git": c.git,
            })
        })
        .collect();
    json!({
        "package": m.package.name.as_deref().unwrap_or("unnamed"),
        "version": m.package.version.as_deref().unwrap_or("0.0.0"),
        "dependencies": deps,
        "crates": crates,
    })
}

pub fn tree_command(target: &Path, json_output: bool) -> ExitCode {
    let (root, members) = match load_manifest_or_workspace(target) {
        Ok(pair) => pair,
        Err(diags) => {
            if json_output {
                let payload = json!({
                    "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                    "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                    "command": "tree",
                    "ok": false,
                    "diagnostics": diags.iter().map(|d| json!({ "severity": "error", "code": d.code, "message": d.message })).collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
            } else {
                for d in &diags {
                    eprintln!("error[{}]: {}", d.code, d.message);
                }
            }
            return ExitCode::FAILURE;
        }
    };
    let packages: Vec<Value> = if members.is_empty() {
        vec![manifest_deps_json(&root)]
    } else {
        members.iter().map(manifest_deps_json).collect()
    };
    if json_output {
        let payload = json!({
            "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
            "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
            "command": "tree",
            "ok": true,
            "diagnostics": [],
            "workspace": !members.is_empty(),
            "packages": packages,
        });
        println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
    } else {
        for pkg in &packages {
            println!(
                "{} v{}",
                pkg["package"].as_str().unwrap_or(""),
                pkg["version"].as_str().unwrap_or("")
            );
            if let Some(deps) = pkg["dependencies"].as_array() {
                for dep in deps {
                    println!(
                        "  ├── {} ({} {})",
                        dep["name"].as_str().unwrap_or(""),
                        dep["kind"].as_str().unwrap_or(""),
                        dep["resolvedVersion"]
                            .as_str()
                            .or_else(|| dep["requirement"].as_str())
                            .unwrap_or("*")
                    );
                }
            }
        }
    }
    ExitCode::SUCCESS
}

fn latest_non_yanked_version(registry_root: &Path, name: &str) -> Option<semver::Version> {
    let idx_path = registry_root.join("index.json");
    if let Ok(raw) = fs::read_to_string(&idx_path)
        && let Ok(val) = serde_json::from_str::<Value>(&raw)
        && let Some(versions) = val
            .pointer(&format!("/packages/{}/versions", name))
            .and_then(Value::as_object)
    {
        return versions
            .iter()
            .filter(|(_, info)| info["yanked"].as_bool() != Some(true))
            .filter_map(|(v, _)| semver::Version::parse(v).ok())
            .max();
    }
    let pkg_dir = registry_root.join(name);
    let rd = fs::read_dir(pkg_dir).ok()?;
    rd.flatten()
        .filter(|e| e.path().is_dir() && !e.path().join("yanked").exists())
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|s| semver::Version::parse(s).ok())
        })
        .max()
}

pub fn outdated_command(target: &Path, json_output: bool) -> ExitCode {
    let (root, members) = match load_manifest_or_workspace(target) {
        Ok(pair) => pair,
        Err(diags) => {
            if json_output {
                let payload = json!({
                    "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                    "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                    "command": "outdated",
                    "ok": false,
                    "diagnostics": diags.iter().map(|d| json!({ "severity": "error", "code": d.code, "message": d.message })).collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
            } else {
                for d in &diags {
                    eprintln!("error[{}]: {}", d.code, d.message);
                }
            }
            return ExitCode::FAILURE;
        }
    };
    let all: Vec<&lust::manifest::Manifest> = if members.is_empty() {
        vec![&root]
    } else {
        members.iter().collect()
    };
    let mut outdated = Vec::new();
    for m in all {
        for spec in &m.dep_specs {
            let lust::manifest::DepSource::Registry(raw_reg) = &spec.source else {
                continue;
            };
            let reg_root = if raw_reg.is_absolute() {
                raw_reg.clone()
            } else {
                m.root_dir.join(raw_reg)
            };
            let current = m
                .package_lock
                .as_ref()
                .and_then(|l| l.packages.get(&spec.name))
                .and_then(|e| semver::Version::parse(&e.version).ok());
            let latest = latest_non_yanked_version(&reg_root, &spec.name);
            if let (Some(cur), Some(lat)) = (current, latest)
                && lat > cur
            {
                outdated.push(json!({
                    "package": m.package.name.as_deref().unwrap_or("unnamed"),
                    "dependency": spec.name,
                    "current": cur.to_string(),
                    "latest": lat.to_string(),
                }));
            }
        }
    }
    if json_output {
        let payload = json!({
            "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
            "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
            "command": "outdated",
            "ok": true,
            "diagnostics": [],
            "outdated": outdated,
        });
        println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
    } else if outdated.is_empty() {
        println!("all registry dependencies are up to date");
    } else {
        for item in &outdated {
            println!(
                "{}: {} {} -> {}",
                item["package"].as_str().unwrap_or(""),
                item["dependency"].as_str().unwrap_or(""),
                item["current"].as_str().unwrap_or(""),
                item["latest"].as_str().unwrap_or(""),
            );
        }
    }
    ExitCode::SUCCESS
}

pub fn audit_command(target: &Path, json_output: bool) -> ExitCode {
    let (root, members) = match load_manifest_or_workspace(target) {
        Ok(pair) => pair,
        Err(diags) => {
            if json_output {
                let payload = json!({
                    "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                    "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                    "command": "audit",
                    "ok": false,
                    "diagnostics": diags.iter().map(|d| json!({ "severity": "error", "code": d.code, "message": d.message })).collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
            } else {
                for d in &diags {
                    eprintln!("error[{}]: {}", d.code, d.message);
                }
            }
            return ExitCode::FAILURE;
        }
    };
    let all: Vec<&lust::manifest::Manifest> = if members.is_empty() {
        vec![&root]
    } else {
        members.iter().collect()
    };
    let mut findings = Vec::new();
    for m in all {
        for spec in &m.dep_specs {
            match &spec.source {
                lust::manifest::DepSource::Git {
                    reference: lust::manifest::GitReference::Head,
                    ..
                } => {
                    let pinned = m
                        .package_lock
                        .as_ref()
                        .and_then(|l| l.packages.get(&spec.name))
                        .and_then(|e| e.commit.as_deref())
                        .is_some();
                    if !pinned {
                        findings.push(json!({
                            "severity": "warning",
                            "kind": "unpinned-git",
                            "dependency": spec.name,
                            "message": "git dependency tracks HEAD without a locked commit in lust.lock",
                        }));
                    }
                }
                lust::manifest::DepSource::Registry(raw_reg) => {
                    let reg_root = if raw_reg.is_absolute() {
                        raw_reg.clone()
                    } else {
                        m.root_dir.join(raw_reg)
                    };
                    if let Some(ver) = m
                        .package_lock
                        .as_ref()
                        .and_then(|l| l.packages.get(&spec.name))
                        .map(|e| e.version.as_str())
                    {
                        let yanked_file =
                            reg_root.join(&spec.name).join(ver).join("yanked").exists();
                        let yanked_idx = fs::read_to_string(reg_root.join("index.json"))
                            .ok()
                            .and_then(|r| serde_json::from_str::<Value>(&r).ok())
                            .and_then(|v| {
                                v.pointer(&format!(
                                    "/packages/{}/versions/{}/yanked",
                                    spec.name, ver
                                ))
                                .and_then(Value::as_bool)
                            })
                            .unwrap_or(false);
                        if yanked_file || yanked_idx {
                            findings.push(json!({
                                "severity": "error",
                                "kind": "yanked-package",
                                "dependency": spec.name,
                                "version": ver,
                                "message": format!("registry dependency '{}@{}' is yanked", spec.name, ver),
                            }));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let has_errors = findings.iter().any(|f| f["severity"] == "error");
    if json_output {
        let payload = json!({
            "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
            "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
            "command": "audit",
            "ok": !has_errors,
            "diagnostics": [],
            "findings": findings,
        });
        println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
    } else if findings.is_empty() {
        println!("audit ok: no issues found");
    } else {
        for f in &findings {
            println!(
                "{}[{}]: {}",
                f["severity"].as_str().unwrap_or(""),
                f["kind"].as_str().unwrap_or(""),
                f["message"].as_str().unwrap_or(""),
            );
        }
    }
    if has_errors {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
