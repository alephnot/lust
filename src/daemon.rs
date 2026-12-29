//! Shared local warm workspace daemon for CLI, MCP, and LSP clients.
//!
//! Binds strictly to loopback TCP (`127.0.0.1:<port>`) or an owner-only Unix
//! domain socket (`--unix PATH` on Unix). Keeps an in-memory cache of compiled
//! `CompileResult`s and `Inspection` graphs keyed by canonical entry path,
//! guarded by a `(size, mtime_ns)` metadata fast path before falling back to a
//! SHA-256 content fingerprint of every loaded source file. Handles concurrent
//! client connections on worker threads.

use crate::diagnostic::{SCHEMA_VERSION, explain_code};
use crate::inspect::{InspectFilter, inspect_program, inspection_json_in_filtered};
use crate::patch::sha256_hex;
use crate::pipeline::{CompileResult, compile_project_path};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

type FileMetaSnapshot = Vec<(String, u64, u128)>;

struct CachedEntry {
    file_stats: FileMetaSnapshot,
    fingerprint: String,
    compile: Arc<CompileResult>,
    inspection: Option<Arc<crate::inspect::Inspection>>,
}

pub struct DaemonState {
    started: Instant,
    cache: HashMap<PathBuf, CachedEntry>,
    pub hits: u64,
    pub misses: u64,
    pub meta_fast_hits: u64,
    pub shutdown: bool,
}

impl Default for DaemonState {
    fn default() -> Self {
        Self::new()
    }
}

impl DaemonState {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            cache: HashMap::new(),
            hits: 0,
            misses: 0,
            meta_fast_hits: 0,
            shutdown: false,
        }
    }

    fn snapshot_file_stats(
        files: &HashMap<String, crate::source::SourceFile>,
    ) -> Option<FileMetaSnapshot> {
        let mut keys: Vec<&String> = files.keys().collect();
        keys.sort();
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            let meta = std::fs::metadata(key).ok()?;
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            out.push((key.clone(), meta.len(), mtime_ns));
        }
        Some(out)
    }

    fn stats_match(prev: &FileMetaSnapshot) -> bool {
        for (path, size, mtime_ns) in prev {
            let Ok(meta) = std::fs::metadata(path) else {
                return false;
            };
            let cur_mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            if meta.len() != *size || cur_mtime != *mtime_ns {
                return false;
            }
        }
        !prev.is_empty()
    }

    fn compute_fingerprint_from_files(
        files: &HashMap<String, crate::source::SourceFile>,
    ) -> String {
        let mut keys: Vec<&String> = files.keys().collect();
        keys.sort();
        let mut combined = String::new();
        for key in keys {
            let Ok(disk) = std::fs::read(key) else {
                return String::new();
            };
            let digest = sha256_hex(&String::from_utf8_lossy(&disk));
            combined.push_str(key);
            combined.push(':');
            combined.push_str(&digest);
            combined.push('\n');
        }
        sha256_hex(&combined)
    }

    fn compile_cached(&mut self, raw_path: &Path) -> (Arc<CompileResult>, bool) {
        let canon = raw_path
            .canonicalize()
            .unwrap_or_else(|_| raw_path.to_path_buf());
        if let Some(entry) = self.cache.get_mut(&canon) {
            if Self::stats_match(&entry.file_stats) {
                self.hits += 1;
                self.meta_fast_hits += 1;
                return (Arc::clone(&entry.compile), true);
            }
            let current = Self::compute_fingerprint_from_files(&entry.compile.files);
            if !current.is_empty() && current == entry.fingerprint {
                if let Some(refreshed) = Self::snapshot_file_stats(&entry.compile.files) {
                    entry.file_stats = refreshed;
                }
                self.hits += 1;
                return (Arc::clone(&entry.compile), true);
            }
        }
        self.misses += 1;
        let compile = Arc::new(compile_project_path(&canon));
        let file_stats = Self::snapshot_file_stats(&compile.files).unwrap_or_default();
        let fingerprint = Self::compute_fingerprint_from_files(&compile.files);
        self.cache.insert(
            canon,
            CachedEntry {
                file_stats,
                fingerprint,
                compile: Arc::clone(&compile),
                inspection: None,
            },
        );
        (compile, false)
    }

    fn inspect_cached(
        &mut self,
        raw_path: &Path,
    ) -> (
        Arc<CompileResult>,
        Option<Arc<crate::inspect::Inspection>>,
        bool,
    ) {
        let canon = raw_path
            .canonicalize()
            .unwrap_or_else(|_| raw_path.to_path_buf());
        let (compile, hit) = self.compile_cached(&canon);
        let Some(checked) = &compile.checked else {
            return (compile, None, hit);
        };
        if let Some(entry) = self.cache.get_mut(&canon) {
            if let Some(ref insp) = entry.inspection {
                return (compile, Some(Arc::clone(insp)), hit);
            }
            let insp = Arc::new(inspect_program(&checked.program));
            entry.inspection = Some(Arc::clone(&insp));
            return (compile, Some(insp), false);
        }
        let insp = Arc::new(inspect_program(&checked.program));
        (compile, Some(insp), false)
    }

    pub fn stats_json(&self) -> Value {
        let total = self.hits + self.misses;
        let hit_rate = (total > 0).then_some(self.hits as f64 / total as f64);
        json!({
            "schemaVersion": SCHEMA_VERSION,
            "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
            "command": "daemon",
            "ok": true,
            "hits": self.hits,
            "misses": self.misses,
            "metaFastHits": self.meta_fast_hits,
            "hitRate": hit_rate,
            "cachedProjects": self.cache.len(),
            "uptimeMs": self.started.elapsed().as_millis() as u64,
            "diagnostics": [],
        })
    }
}

pub fn handle_request(state: &mut DaemonState, req: &Value) -> Value {
    let op = req.get("op").and_then(Value::as_str).unwrap_or("");
    match op {
        "ping" => json!({
            "ok": true,
            "pong": true,
            "version": env!("CARGO_PKG_VERSION"),
        }),
        "stats" => state.stats_json(),
        "clear" => {
            state.cache.clear();
            json!({ "ok": true, "cleared": true })
        }
        "shutdown" => {
            state.shutdown = true;
            json!({ "ok": true, "shutdown": true })
        }
        "explain" => {
            let code = req.get("code").and_then(Value::as_str).unwrap_or("");
            if let Some(info) = explain_code(code) {
                json!({
                    "schemaVersion": SCHEMA_VERSION,
                    "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                    "command": "explain",
                    "ok": true,
                    "diagnostics": [],
                    "explanation": info,
                })
            } else {
                json!({
                    "schemaVersion": SCHEMA_VERSION,
                    "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                    "command": "explain",
                    "ok": false,
                    "diagnostics": [{
                        "severity": "error",
                        "code": "LST0001",
                        "message": format!("unknown diagnostic code '{code}'"),
                    }],
                })
            }
        }
        "check" => {
            let Some(path_str) = req.get("path").and_then(Value::as_str) else {
                return json!({ "ok": false, "error": "missing path" });
            };
            let path = Path::new(path_str);
            let (result, hit) = state.compile_cached(path);
            let ok = !result.has_errors();
            let diags: Vec<Value> = result
                .diagnostics
                .iter()
                .map(|d| {
                    let mut entry = json!({
                        "code": d.code,
                        "severity": format!("{:?}", d.severity).to_ascii_lowercase(),
                        "message": d.message,
                        "help": d.help,
                    });
                    if let Some(ref f) = d.file {
                        entry["file"] = json!(f);
                    }
                    if let Some(s) = d.span {
                        entry["startByte"] = json!(s.start);
                        entry["endByte"] = json!(s.end);
                    }
                    entry
                })
                .collect();
            let mut value = json!({
                "schemaVersion": SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "check",
                "input": path.display().to_string(),
                "ok": ok,
                "daemonCache": if hit { "hit" } else { "miss" },
                "diagnostics": diags,
            });
            if !result.source.text.is_empty()
                && let Some(obj) = value.as_object_mut()
            {
                obj.insert(
                    "etag".to_owned(),
                    json!(crate::schema::content_etag(&result.source.text)),
                );
            }
            value
        }
        "inspect" | "symbol" | "references" => {
            let Some(path_str) = req.get("path").and_then(Value::as_str) else {
                return json!({ "ok": false, "error": "missing path" });
            };
            let summary =
                op == "inspect" && req.get("summary").and_then(Value::as_bool).unwrap_or(false);
            let query = req
                .get("query")
                .or_else(|| req.get("symbol"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let path = Path::new(path_str);
            let (result, insp_opt, hit) = state.inspect_cached(path);
            let ok = !result.has_errors();
            let mut value = json!({
                "schemaVersion": SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": op,
                "input": path.display().to_string(),
                "ok": ok,
                "daemonCache": if hit { "hit" } else { "miss" },
                "diagnostics": [],
            });
            if !result.source.text.is_empty()
                && let Some(obj) = value.as_object_mut()
            {
                obj.insert(
                    "etag".to_owned(),
                    json!(crate::schema::content_etag(&result.source.text)),
                );
            }
            if let Some(insp) = insp_opt {
                let filter = InspectFilter {
                    summary,
                    no_refs: op == "symbol",
                    symbol: query,
                    ..InspectFilter::default()
                };
                let slice =
                    inspection_json_in_filtered(&result.files, &result.source, &insp, &filter);
                if let (Some(dst), Some(src)) = (value.as_object_mut(), slice.as_object()) {
                    for (k, v) in src {
                        dst.insert(k.clone(), v.clone());
                    }
                }
            }
            value
        }
        "doc" => {
            let Some(path_str) = req.get("path").and_then(Value::as_str) else {
                return json!({ "ok": false, "error": "missing path" });
            };
            let path = Path::new(path_str);
            let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            let (result, insp_opt, hit) = state.inspect_cached(path);
            let ok = !result.has_errors();
            let entries: Vec<Value> = insp_opt
                .map(|insp| {
                    insp.definitions
                        .iter()
                        .filter(|d| {
                            d.owner.is_none()
                                && !d.file.is_empty()
                                && Path::new(&d.file) == canon.as_path()
                                && !matches!(
                                    d.id.as_str(),
                                    "struct/ProcessOutput"
                                        | "enum/Result"
                                        | "enum/Maybe"
                                        | "struct/Pair"
                                        | "enum/Ordering"
                                        | "struct/Condition"
                                        | "enum/Restart"
                                )
                        })
                        .map(|d| {
                            let doc = result
                                .files
                                .get(&d.file)
                                .map(|sf| {
                                    let start_line = sf.line_col(d.span.start).0;
                                    sf.doc_comment_lines_before(start_line).join("\n")
                                })
                                .unwrap_or_default();
                            json!({
                                "file": d.file,
                                "id": d.id,
                                "kind": d.kind,
                                "name": d.name,
                                "signature": d.signature,
                                "effects": insp.effects.get(&d.id),
                                "doc": doc,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "schemaVersion": SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "doc",
                "input": path.display().to_string(),
                "ok": ok,
                "daemonCache": if hit { "hit" } else { "miss" },
                "diagnostics": [],
                "entries": entries,
            })
        }
        other => json!({ "ok": false, "error": format!("unknown daemon op '{other}'") }),
    }
}

fn serve_stream<S: std::io::Read + Write + 'static>(
    stream: S,
    state: &Arc<Mutex<DaemonState>>,
    stop: &Arc<AtomicBool>,
) {
    let Ok(mut writer) = stream_try_clone_write(&stream) else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        let req: Value = match serde_json::from_str(line.trim()) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(
                    writer,
                    "{}",
                    json!({ "ok": false, "error": format!("invalid json: {e}") })
                );
                let _ = writer.flush();
                line.clear();
                continue;
            }
        };
        let resp = {
            let mut guard = state.lock().expect("daemon state poisoned");
            let r = handle_request(&mut guard, &req);
            if guard.shutdown {
                stop.store(true, Ordering::Release);
            }
            r
        };
        let _ = writeln!(writer, "{}", resp);
        let _ = writer.flush();
        line.clear();
        if stop.load(Ordering::Acquire) {
            break;
        }
    }
}

fn stream_try_clone_write<S: std::any::Any>(stream: &S) -> std::io::Result<Box<dyn Write>> {
    let any: &dyn std::any::Any = stream;
    if let Some(tcp) = any.downcast_ref::<TcpStream>() {
        return Ok(Box::new(tcp.try_clone()?));
    }
    #[cfg(unix)]
    if let Some(unix) = any.downcast_ref::<std::os::unix::net::UnixStream>() {
        return Ok(Box::new(unix.try_clone()?));
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "unsupported stream type",
    ))
}

/// Bind loopback TCP (`127.0.0.1:<port>`) and serve concurrent clients until `shutdown`.
pub fn serve_tcp(port: u16, json_output: bool) -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let addr = listener.local_addr()?;
    if json_output {
        println!(
            "{}",
            json!({
                "ok": true,
                "command": "daemon",
                "transport": "tcp",
                "addr": addr.to_string(),
            })
        );
    } else {
        println!("lust daemon: listening on {addr}");
    }
    let _ = std::io::stdout().flush();
    listener.set_nonblocking(true)?;
    let state = Arc::new(Mutex::new(DaemonState::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let mut workers = Vec::new();
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
                let st = Arc::clone(&state);
                let fl = Arc::clone(&stop);
                workers.push(std::thread::spawn(move || serve_stream(stream, &st, &fl)));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }
    for w in workers {
        let _ = w.join();
    }
    Ok(())
}

/// Bind an owner-only Unix domain socket and serve concurrent clients until `shutdown`.
#[cfg(unix)]
pub fn serve_unix(path: &Path, json_output: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    if path.exists() {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "refusing to replace symlink socket path",
            ));
        }
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    if json_output {
        println!(
            "{}",
            json!({
                "ok": true,
                "command": "daemon",
                "transport": "unix",
                "addr": format!("unix:{}", path.display()),
            })
        );
    } else {
        println!("lust daemon: listening on unix:{}", path.display());
    }
    let _ = std::io::stdout().flush();
    listener.set_nonblocking(true)?;
    let state = Arc::new(Mutex::new(DaemonState::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let mut workers = Vec::new();
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
                let st = Arc::clone(&state);
                let fl = Arc::clone(&stop);
                workers.push(std::thread::spawn(move || serve_stream(stream, &st, &fl)));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }
    for w in workers {
        let _ = w.join();
    }
    let _ = std::fs::remove_file(path);
    Ok(())
}

/// Resolve the default local daemon address: explicit `LUST_DAEMON_ADDR` first,
/// then `unix:$XDG_RUNTIME_DIR/lust.sock` on Unix when that socket exists.
pub fn default_addr() -> Option<String> {
    if let Ok(addr) = std::env::var("LUST_DAEMON_ADDR") {
        let trimmed = addr.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    #[cfg(unix)]
    if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR") {
        let sock = PathBuf::from(runtime).join("lust.sock");
        if sock.exists() {
            return Some(format!("unix:{}", sock.display()));
        }
    }
    None
}

/// Query a local daemon specified by `addr` (`unix:/path` or loopback `127.0.0.1:port`).
/// Refuses non-loopback TCP addresses for safety.
pub fn query_addr(addr: &str, req: &Value) -> Option<Value> {
    let payload = format!("{}\n", serde_json::to_string(req).ok()?);
    #[cfg(unix)]
    if let Some(sock_path) = addr.strip_prefix("unix:") {
        let mut stream = std::os::unix::net::UnixStream::connect(sock_path).ok()?;
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .ok()?;
        stream
            .set_write_timeout(Some(Duration::from_secs(10)))
            .ok()?;
        stream.write_all(payload.as_bytes()).ok()?;
        stream.flush().ok()?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).ok()?;
        return serde_json::from_str(&line).ok();
    }
    let parsed: SocketAddr = addr.parse().ok()?;
    if !parsed.ip().is_loopback() {
        return None;
    }
    let mut stream = TcpStream::connect_timeout(&parsed, Duration::from_secs(2)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .ok()?;
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .ok()?;
    stream.write_all(payload.as_bytes()).ok()?;
    stream.flush().ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

/// Query the daemon from `LUST_DAEMON_ADDR` or `$XDG_RUNTIME_DIR/lust.sock`,
/// returning `None` when unset or unreachable so callers fall back cleanly.
pub fn try_query_env(req: &Value) -> Option<Value> {
    let addr = default_addr()?;
    query_addr(&addr, req)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_caches_with_meta_fast_path_and_invalidates_on_file_edit() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("app.lust");
        std::fs::write(&file, "(defn main () unit (println \"v1\"))\n").unwrap();

        let mut state = DaemonState::new();
        let r1 = handle_request(
            &mut state,
            &json!({ "op": "inspect", "path": file.to_str().unwrap(), "summary": true }),
        );
        assert_eq!(r1["daemonCache"], "miss", "{r1}");
        assert_eq!(r1["ok"], true, "{r1}");

        let r2 = handle_request(
            &mut state,
            &json!({ "op": "inspect", "path": file.to_str().unwrap(), "summary": true }),
        );
        assert_eq!(r2["daemonCache"], "hit", "{r2}");
        assert_eq!(state.stats_json()["metaFastHits"], 1);

        // Editing changes size/content and invalidates cleanly.
        std::fs::write(&file, "(defn main () unit (println \"version-2\"))\n").unwrap();
        let r3 = handle_request(
            &mut state,
            &json!({ "op": "inspect", "path": file.to_str().unwrap(), "summary": true }),
        );
        assert_eq!(r3["daemonCache"], "miss", "{r3}");
    }

    #[test]
    fn daemon_refuses_non_loopback_query_addr() {
        assert!(query_addr("1.2.3.4:9999", &json!({ "op": "ping" })).is_none());
    }

    #[test]
    fn daemon_tcp_handles_concurrent_clients_and_shutdown() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let addr = format!("127.0.0.1:{port}");

        let thread = std::thread::spawn(move || serve_tcp(port, false).unwrap());
        let mut ready = false;
        for _ in 0..40 {
            if query_addr(&addr, &json!({ "op": "ping" })).is_some_and(|r| r["pong"] == true) {
                ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(ready, "daemon failed to bind");
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let a = addr.clone();
                std::thread::spawn(move || {
                    query_addr(&a, &json!({ "op": "stats" })).unwrap()["ok"] == true
                })
            })
            .collect();
        for h in handles {
            assert!(h.join().unwrap());
        }
        let shut = query_addr(&addr, &json!({ "op": "shutdown" })).unwrap();
        assert_eq!(shut["shutdown"], true);
        thread.join().unwrap();
    }

    #[test]
    fn daemon_serves_symbol_references_doc_and_check_spans_from_warm_cache() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lib.lust");
        std::fs::write(
            &file,
            ";; Adds one to x.\n(defn helper ((x i64)) i64 (+ x 1))\n(defn main () unit (println (helper 41)))\n",
        )
        .unwrap();
        let p = file.to_str().unwrap();
        let mut state = DaemonState::new();

        let chk = handle_request(&mut state, &json!({ "op": "check", "path": p }));
        assert_eq!(chk["daemonCache"], "miss", "{chk}");
        assert_eq!(chk["ok"], true, "{chk}");

        let sym = handle_request(
            &mut state,
            &json!({ "op": "symbol", "path": p, "query": "helper" }),
        );
        // First inspection populates the cached Inspection graph on top of the
        // cached CompileResult; subsequent symbol/references/doc calls hit it.
        assert_eq!(sym["ok"], true, "{sym}");
        assert!(sym.get("references").is_none(), "{sym}");
        assert!(
            sym["definitions"]
                .as_array()
                .is_some_and(|a| a.iter().any(|d| d["name"] == "helper")),
            "{sym}"
        );

        let refs = handle_request(
            &mut state,
            &json!({ "op": "references", "path": p, "query": "helper" }),
        );
        assert_eq!(refs["daemonCache"], "hit", "{refs}");
        assert!(
            refs["references"].as_array().is_some_and(|a| !a.is_empty()),
            "{refs}"
        );

        let doc = handle_request(&mut state, &json!({ "op": "doc", "path": p }));
        assert_eq!(doc["daemonCache"], "hit", "{doc}");
        assert!(
            doc["entries"]
                .as_array()
                .is_some_and(|a| a.iter().any(|e| e["name"] == "helper")),
            "{doc}"
        );
        // Shape parity with `lust doc --json`: extracted doc comments, and
        // every CLI entry field present.
        let helper_entry = doc["entries"]
            .as_array()
            .and_then(|a| a.iter().find(|e| e["name"] == "helper").cloned())
            .expect("helper entry");
        assert_eq!(helper_entry["doc"], "Adds one to x.", "{helper_entry}");
        for field in ["file", "id", "kind", "signature", "effects"] {
            assert!(helper_entry.get(field).is_some(), "missing {field}");
        }

        // inspect-family ops carry the content etag so MCP/LSP consumers can
        // use it as a patch baseSha256.
        assert!(
            sym.get("etag")
                .and_then(Value::as_str)
                .is_some_and(|e| !e.is_empty()),
            "symbol op emits etag: {sym}"
        );
    }
}
