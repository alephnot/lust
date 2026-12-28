//! Zero-dependency local HTTP dev server (`lust serve <dir>`) for browser
//! WebGPU bundles: serves `application/wasm` MIME types, COOP/COEP headers for
//! `SharedArrayBuffer`/threads, strict path-traversal rejection, and a live
//! reload SSE stream (`/__lust_reload`) plus a cheap probe endpoint.

use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

fn content_type_for(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "json" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "gz" | "gzip" => "application/gzip",
        "wgsl" | "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn percent_decode_path(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            out.push(bytes[index]);
            index += 1;
            continue;
        }
        if index + 2 >= bytes.len() {
            return None;
        }
        let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok()?;
        let value = u8::from_str_radix(hex, 16).ok()?;
        out.push(value);
        index += 3;
    }
    let decoded = String::from_utf8(out).ok()?;
    if decoded.chars().any(char::is_control) {
        return None;
    }
    Some(decoded)
}

pub fn resolve_safe_path(root: &Path, req_path: &str) -> Option<PathBuf> {
    let clean = req_path.split('?').next().unwrap_or(req_path);
    let decoded = percent_decode_path(clean)?;
    if decoded.contains('\\') {
        return None;
    }
    let trimmed = decoded.trim_start_matches('/');
    let rel = if trimmed.is_empty() {
        Path::new("index.html")
    } else {
        Path::new(trimmed)
    };
    if rel.is_absolute()
        || rel
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
    {
        return None;
    }
    let canon_root = root.canonicalize().ok()?;
    let candidate = canon_root.join(rel).canonicalize().ok()?;
    if !candidate.starts_with(&canon_root) || !candidate.is_file() {
        return None;
    }
    Some(candidate)
}

fn dir_latest_mtime(root: &Path) -> SystemTime {
    fn visit(dir: &Path, depth: usize, latest: &mut SystemTime) {
        // Dev bundles are small, but cap depth anyway so a hostile or broken
        // tree cannot turn the polling thread into unbounded recursion.
        if depth > 64 {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata()
                && let Ok(modified) = meta.modified()
                && modified > *latest
            {
                *latest = modified;
            }
            // DirEntry::file_type does not follow symlinks, so recursive
            // scanning cannot loop through a symlinked directory cycle.
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                visit(&entry.path(), depth + 1, latest);
            }
        }
    }
    let mut latest = SystemTime::UNIX_EPOCH;
    visit(root, 0, &mut latest);
    latest
}

fn send_response<W: Write>(stream: &mut W, status: &str, mime: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nX-Content-Type-Options: nosniff\r\nContent-Length: {}\r\nCross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn read_request_line<R: std::io::Read>(reader: &mut BufReader<R>) -> Option<String> {
    // A dev server must not let an idle or one-line-without-newline client
    // pin a thread or grow memory without bound. 8 KiB is far beyond any
    // static asset path this server can legitimately serve.
    let mut line = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while line.len() < 8192 {
        match reader.read(&mut byte) {
            Ok(0) | Err(_) => return None,
            Ok(_) if byte[0] == b'\n' => break,
            Ok(_) if byte[0] != b'\r' => line.push(byte[0]),
            Ok(_) => {}
        }
    }
    if line.len() >= 8192 {
        return None;
    }
    String::from_utf8(line).ok()
}

/// Drain request headers (capped at 64 KiB) and return them so callers can
/// honor `Accept-Encoding`; returns `None` on EOF/overflow like before.
fn drain_request_headers<R: std::io::Read>(reader: &mut BufReader<R>) -> Option<Vec<u8>> {
    // Draining before close keeps browsers from observing sporadic TCP RSTs
    // on unread header bytes.
    let mut buf = Vec::with_capacity(1024);
    let mut line_len = 0usize;
    let mut byte = [0u8; 1];
    while buf.len() < 65_536 {
        match reader.read(&mut byte) {
            Ok(0) | Err(_) => return None,
            Ok(_) => {
                buf.push(byte[0]);
                if byte[0] == b'\n' {
                    if line_len == 0 {
                        return Some(buf);
                    }
                    line_len = 0;
                } else if byte[0] != b'\r' {
                    line_len += 1;
                }
            }
        }
    }
    None
}

/// Content codings parsed from the raw header block as `(accepted, rejected)`,
/// lowercased and honoring `;q=0` exclusions (including wildcard `*`).
fn accepted_encodings(headers: &[u8]) -> (Vec<String>, Vec<String>) {
    let text = String::from_utf8_lossy(headers);
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    for line in text.lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("accept-encoding") {
            continue;
        }
        for part in value.split(',') {
            let mut pieces = part.split(';');
            let coding = pieces.next().unwrap_or("").trim().to_ascii_lowercase();
            let q_zero = pieces.any(|param| {
                let mut kv = param.splitn(2, '=');
                let name = kv.next().unwrap_or("").trim();
                let q = kv.next().unwrap_or("").trim();
                name.eq_ignore_ascii_case("q") && q.parse::<f32>().is_ok_and(|weight| weight <= 0.0)
            });
            if coding.is_empty() {
                continue;
            }
            if q_zero {
                rejected.push(coding);
            } else {
                accepted.push(coding);
            }
        }
    }
    (accepted, rejected)
}

fn coding_accepted(accepted: &[String], rejected: &[String], coding: &str) -> bool {
    let matches_coding = |list: &[String]| {
        list.iter()
            .any(|item| item == coding || (coding == "gzip" && item == "x-gzip"))
    };
    if matches_coding(rejected) {
        return false;
    }
    matches_coding(accepted) || accepted.iter().any(|item| item == "*")
}

fn representation_etag(bytes: &[u8], content_encoding: Option<&str>) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut tag = String::with_capacity(24);
    tag.push('"');
    for byte in &digest[..8] {
        tag.push(HEX[(byte >> 4) as usize] as char);
        tag.push(HEX[(byte & 0x0f) as usize] as char);
    }
    if let Some(coding) = content_encoding {
        tag.push('-');
        tag.push_str(coding);
    }
    tag.push('"');
    tag
}

/// Match `If-None-Match` against `etag` using weak comparison (RFC 9110
/// §8.8.3.2), supporting comma-separated tags and `*`.
fn if_none_match_hits(headers: &[u8], etag: &str) -> bool {
    fn strip_weak(s: &str) -> &str {
        let trimmed = s.trim();
        trimmed.strip_prefix("W/").unwrap_or(trimmed)
    }
    let target = strip_weak(etag);
    let text = String::from_utf8_lossy(headers);
    for line in text.lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("if-none-match") {
            continue;
        }
        for candidate in value.split(',') {
            let trimmed = candidate.trim();
            if trimmed == "*" || strip_weak(trimmed) == target {
                return true;
            }
        }
    }
    false
}

/// `path` with a precompression suffix appended to the whole file name
/// (`a.wasm` -> `a.wasm.br`).
fn suffixed_sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// Pick a `{file}.br`/`{file}.gz` sibling when the client accepts the coding
/// (brotli preferred) and the sibling stays inside the served root — the
/// same canonicalize-prefix guard `resolve_safe_path` applies to requests,
/// so a symlinked `.br` cannot escape the bundle directory. Also reports
/// whether any safe precompressed sibling exists so `Vary: Accept-Encoding`
/// is emitted on negotiated identity fallbacks too.
fn precompressed_variant(
    file_path: &Path,
    canon_root: &Path,
    encodings: &(Vec<String>, Vec<String>),
) -> (PathBuf, Option<&'static str>, bool) {
    let (accepted, rejected) = encodings;
    let mut any_variant = false;
    for (coding, suffix) in [("br", ".br"), ("gzip", ".gz")] {
        let candidate = suffixed_sibling(file_path, suffix);
        let inside = candidate
            .canonicalize()
            .ok()
            .is_some_and(|resolved| resolved.is_file() && resolved.starts_with(canon_root));
        if !inside {
            continue;
        }
        any_variant = true;
        if coding_accepted(accepted, rejected, coding) {
            return (candidate, Some(coding), true);
        }
    }
    (file_path.to_path_buf(), None, any_variant)
}

fn handle_client(stream: TcpStream, root: PathBuf) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut stream = stream;
    handle_rw(&mut stream, root);
}

fn handle_rw<S: std::io::Read + Write>(mut stream: &mut S, root: PathBuf) {
    let mut reader = BufReader::new(&mut *stream);
    let Some(request_line) = read_request_line(&mut reader) else {
        return;
    };
    if request_line.is_empty() {
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_path = parts.next().unwrap_or("/");
    let clean_path = raw_path.split('?').next().unwrap_or(raw_path);
    let Some(headers) = drain_request_headers(&mut reader) else {
        return;
    };
    drop(reader);
    if method != "GET" && method != "HEAD" {
        send_response(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"method not allowed",
        );
        return;
    }
    if clean_path == "/__lust_reload_probe" {
        send_response(&mut stream, "200 OK", "text/plain", b"lust-serve");
        return;
    }
    if clean_path == "/__lust_reload" {
        let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\nCross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\n\r\n: connected\n\n";
        if stream.write_all(header.as_bytes()).is_err() {
            return;
        }
        let mut last = dir_latest_mtime(&root);
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let now = dir_latest_mtime(&root);
            if now > last {
                last = now;
                if stream.write_all(b"data: reload\n\n").is_err() || stream.flush().is_err() {
                    break;
                }
            } else if stream.write_all(b": keepalive\n\n").is_err() {
                break;
            }
        }
        return;
    }
    let Some(file_path) = resolve_safe_path(&root, raw_path) else {
        send_response(&mut stream, "404 Not Found", "text/plain", b"not found");
        return;
    };
    // Honor Accept-Encoding with `{file}.br`/`{file}.gz` siblings (emitted by
    // `lust build --web --prod` or any precompressor); Content-Type still
    // describes the decoded entity.
    let canon_root = root.canonicalize().unwrap_or_else(|_| root.clone());
    let (serve_path, content_encoding, any_variant) =
        precompressed_variant(&file_path, &canon_root, &accepted_encodings(&headers));
    match fs::read(&serve_path) {
        Ok(bytes) => {
            let etag = representation_etag(&bytes, content_encoding);
            let encoding_headers = match content_encoding {
                Some(coding) => format!("Content-Encoding: {coding}\r\nVary: Accept-Encoding\r\n"),
                None if any_variant => "Vary: Accept-Encoding\r\n".to_owned(),
                None => String::new(),
            };
            if if_none_match_hits(&headers, &etag) {
                let header = format!(
                    "HTTP/1.1 304 Not Modified\r\nETag: {etag}\r\n{encoding_headers}Cache-Control: no-cache\r\nCross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.flush();
                return;
            }
            let body = if method == "HEAD" {
                &[][..]
            } else {
                &bytes[..]
            };
            // X-Lust-Serve lets the generated loader scope its reload SSE to
            // bundles actually served by `lust serve`.
            let serve_hint = if file_path.extension().and_then(|e| e.to_str()) == Some("wasm") {
                "X-Lust-Serve: 1\r\n"
            } else {
                ""
            };
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nX-Content-Type-Options: nosniff\r\nETag: {}\r\nContent-Length: {}\r\n{}{}Cross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
                content_type_for(&file_path),
                etag,
                bytes.len(),
                encoding_headers,
                serve_hint
            );
            let _ = stream.write_all(header.as_bytes());
            if !body.is_empty() {
                let _ = stream.write_all(body);
            }
            let _ = stream.flush();
        }
        Err(_) => send_response(
            &mut stream,
            "500 Internal Server Error",
            "text/plain",
            b"read error",
        ),
    }
}

pub fn serve_command(
    dir: &Path,
    port: u16,
    tls_cert: Option<&Path>,
    tls_key: Option<&Path>,
) -> ExitCode {
    if !dir.is_dir() {
        eprintln!(
            "error[LST0001]: serve directory '{}' does not exist",
            dir.display()
        );
        return ExitCode::FAILURE;
    }
    let tls_pair = match (tls_cert, tls_key) {
        (Some(c), Some(k)) => Some((c, k)),
        (None, None) => None,
        _ => {
            eprintln!("error[LST6020]: --tls-cert and --tls-key must be supplied together");
            return ExitCode::FAILURE;
        }
    };
    #[cfg(not(feature = "serve-tls"))]
    if tls_pair.is_some() {
        eprintln!(
            "error[LST6020]: HTTPS serving requires rebuilding lust with `--features serve-tls`"
        );
        return ExitCode::FAILURE;
    }
    #[cfg(feature = "serve-tls")]
    let tls_config = if let Some((cert_path, key_path)) = tls_pair {
        match load_tls_config(cert_path, key_path) {
            Ok(cfg) => Some(std::sync::Arc::new(cfg)),
            Err(msg) => {
                eprintln!("error[LST6020]: {msg}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    let addr = format!("127.0.0.1:{}", port);
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(err) => {
            eprintln!("error[LST0001]: failed to bind {}: {}", addr, err);
            return ExitCode::FAILURE;
        }
    };
    let bound_addr = listener.local_addr().map(|a| a.to_string()).unwrap_or(addr);
    let scheme = if tls_pair.is_some() { "https" } else { "http" };
    println!(
        "lust serve listening at {}://{} (root: {}, COOP/COEP + application/wasm + live reload)",
        scheme,
        bound_addr,
        dir.display()
    );
    let _ = std::io::stdout().flush();
    let root = dir.to_path_buf();
    for stream in listener.incoming().flatten() {
        let root_clone = root.clone();
        #[cfg(feature = "serve-tls")]
        if let Some(ref cfg) = tls_config {
            let cfg_clone = std::sync::Arc::clone(cfg);
            std::thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                if let Ok(conn) = rustls::ServerConnection::new(cfg_clone) {
                    let mut tls_stream = rustls::StreamOwned::new(conn, stream);
                    handle_rw(&mut tls_stream, root_clone);
                }
            });
            continue;
        }
        std::thread::spawn(move || handle_client(stream, root_clone));
    }
    ExitCode::SUCCESS
}

#[cfg(feature = "serve-tls")]
fn load_tls_config(cert_path: &Path, key_path: &Path) -> Result<rustls::ServerConfig, String> {
    use rustls_pki_types::pem::PemObject;
    use rustls_pki_types::{CertificateDer, PrivateKeyDer};
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert_path)
        .map_err(|e| format!("failed to read TLS cert '{}': {e}", cert_path.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("invalid TLS cert PEM '{}': {e}", cert_path.display()))?;
    if certs.is_empty() {
        return Err(format!(
            "no certificates found in '{}'",
            cert_path.display()
        ));
    }
    let key = PrivateKeyDer::from_pem_file(key_path)
        .map_err(|e| format!("failed to read TLS key '{}': {e}", key_path.display()))?;
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS protocol config failed: {e}"))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("invalid TLS cert/key pair: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_type_is_case_insensitive() {
        assert_eq!(content_type_for(Path::new("SPRITE.PNG")), "image/png");
        assert_eq!(content_type_for(Path::new("APP.WASM")), "application/wasm");
        assert_eq!(
            content_type_for(Path::new("site.webmanifest")),
            "application/manifest+json"
        );
        assert_eq!(content_type_for(Path::new("a.tar.gz")), "application/gzip");
    }

    #[test]
    fn accepted_encodings_honor_q_zero_and_case() {
        let headers = b"GET /x HTTP/1.1\r\nHost: h\r\nAccept-Encoding: BR, gzip;q=0.5, deflate;q=0, x-GZIP\r\n\r\n";
        let (accepted, rejected) = accepted_encodings(headers);
        assert_eq!(accepted, vec!["br", "gzip", "x-gzip"]);
        assert_eq!(rejected, vec!["deflate"]);
        let (empty_acc, empty_rej) = accepted_encodings(b"GET / HTTP/1.1\r\n\r\n");
        assert!(empty_acc.is_empty() && empty_rej.is_empty());
    }

    #[test]
    fn precompressed_variant_prefers_br_then_gzip() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let wasm = root.join("app.wasm");
        fs::write(&wasm, b"wasm").unwrap();
        fs::write(suffixed_sibling(&wasm, ".br"), b"br").unwrap();
        fs::write(suffixed_sibling(&wasm, ".gz"), b"gz").unwrap();

        let (path, coding, any) =
            precompressed_variant(&wasm, &root, &(vec!["gzip".into()], vec![]));
        assert_eq!(path, suffixed_sibling(&wasm, ".gz"));
        assert_eq!(coding, Some("gzip"));
        assert!(any);

        let (path, coding, any) =
            precompressed_variant(&wasm, &root, &(vec!["gzip".into(), "br".into()], vec![]));
        assert_eq!(path, suffixed_sibling(&wasm, ".br"));
        assert_eq!(coding, Some("br"));
        assert!(any);

        // Wildcard `*` accepts br unless explicitly excluded with `;q=0`.
        let (path, coding, any) =
            precompressed_variant(&wasm, &root, &(vec!["*".into()], vec!["br".into()]));
        assert_eq!(path, suffixed_sibling(&wasm, ".gz"));
        assert_eq!(coding, Some("gzip"));
        assert!(any);

        // x-gzip is an accepted alias for the .gz sibling.
        let (path, coding, any) =
            precompressed_variant(&wasm, &root, &(vec!["x-gzip".into()], vec![]));
        assert_eq!(path, suffixed_sibling(&wasm, ".gz"));
        assert_eq!(coding, Some("gzip"));
        assert!(any);

        // No acceptable coding (or none advertised) serves identity while still
        // flagging `any_variant` so caches receive `Vary: Accept-Encoding`.
        let (path, coding, any) =
            precompressed_variant(&wasm, &root, &(vec!["deflate".into()], vec![]));
        assert_eq!(path, wasm);
        assert_eq!(coding, None);
        assert!(any);
        let (path, coding, any) = precompressed_variant(&wasm, &root, &(vec![], vec![]));
        assert_eq!(path, wasm);
        assert_eq!(coding, None);
        assert!(any);
    }

    #[cfg(unix)]
    #[test]
    fn precompressed_variant_rejects_sibling_escape() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        fs::create_dir_all(&root).unwrap();
        let canon_root = root.canonicalize().unwrap();
        let wasm = root.join("app.wasm");
        fs::write(&wasm, b"wasm").unwrap();
        // A .br symlink pointing outside the root must not be served.
        let outside = dir.path().join("outside.br");
        fs::write(&outside, b"evil").unwrap();
        std::os::unix::fs::symlink(&outside, suffixed_sibling(&wasm, ".br")).unwrap();
        let (path, coding, any) =
            precompressed_variant(&wasm, &canon_root, &(vec!["br".into()], vec![]));
        assert_eq!(path, wasm);
        assert_eq!(coding, None);
        assert!(!any);
    }

    #[test]
    fn serve_sends_precompressed_bytes_with_content_encoding() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        fs::write(root.join("app.wasm"), b"identity-bytes").unwrap();
        fs::write(root.join("app.wasm.br"), b"br-bytes").unwrap();
        fs::write(root.join("app.wasm.gz"), b"gzip-bytes").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(3).flatten() {
                handle_client(stream, root.clone());
            }
        });
        let probe = |accept: &str| -> (String, Vec<u8>) {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(
                stream,
                "GET /app.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept-Encoding: {accept}\r\n\r\n"
            )
            .unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).unwrap();
            let split = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            (
                String::from_utf8_lossy(&response[..split]).into_owned(),
                response[split + 4..].to_vec(),
            )
        };
        let (headers, body) = probe("br, gzip");
        assert!(headers.contains("Content-Encoding: br"), "{headers}");
        assert!(headers.contains("Vary: Accept-Encoding"), "{headers}");
        assert!(
            headers.contains("Content-Type: application/wasm"),
            "{headers}"
        );
        assert!(headers.contains("Content-Length: 8"), "{headers}");
        assert_eq!(body, b"br-bytes");

        let (headers, body) = probe("gzip");
        assert!(headers.contains("Content-Encoding: gzip"), "{headers}");
        assert_eq!(body, b"gzip-bytes");

        let (headers, body) = probe("identity");
        assert!(!headers.contains("Content-Encoding"), "{headers}");
        assert!(headers.contains("Vary: Accept-Encoding"), "{headers}");
        assert_eq!(body, b"identity-bytes");
    }

    #[test]
    fn resolve_safe_path_rejects_backslashes_and_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("index.html");
        fs::write(&file, "ok").unwrap();
        assert_eq!(
            resolve_safe_path(dir.path(), "/index.html"),
            Some(file.canonicalize().unwrap())
        );
        assert_eq!(resolve_safe_path(dir.path(), "/..%5cindex.html"), None);
        assert_eq!(resolve_safe_path(dir.path(), "/a\\b"), None);
        assert_eq!(resolve_safe_path(dir.path(), "/%2e%2e/etc/passwd"), None);
    }

    #[test]
    fn reload_routes_match_exact_path_only() {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let root = dir.path().to_path_buf();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(2).flatten() {
                handle_client(stream, root.clone());
            }
        });
        let probe = |path: &str| -> String {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        };
        assert!(probe("/__lust_reload_probe?t=1").starts_with("HTTP/1.1 200 OK"));
        assert!(probe("/__lust_reload_probe_extra").starts_with("HTTP/1.1 404 Not Found"));
    }

    #[test]
    fn serve_emits_encoding_specific_etag_and_304() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        fs::write(root.join("app.wasm"), b"identity-bytes").unwrap();
        fs::write(root.join("app.wasm.br"), b"br-bytes").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(3).flatten() {
                handle_client(stream, root.clone());
            }
        });
        let probe = |accept: &str, inm: Option<&str>| -> (String, Vec<u8>) {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let inm_line = inm
                .map(|v| format!("If-None-Match: {v}\r\n"))
                .unwrap_or_default();
            write!(
                stream,
                "GET /app.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept-Encoding: {accept}\r\n{inm_line}\r\n"
            )
            .unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).unwrap();
            let split = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            (
                String::from_utf8_lossy(&response[..split]).into_owned(),
                response[split + 4..].to_vec(),
            )
        };
        let (h_br, _) = probe("br", None);
        let etag_br = h_br
            .lines()
            .find_map(|l| l.strip_prefix("ETag: "))
            .expect("ETag header")
            .to_owned();
        let (h_id, _) = probe("identity", None);
        let etag_id = h_id
            .lines()
            .find_map(|l| l.strip_prefix("ETag: "))
            .expect("ETag header")
            .to_owned();
        assert_ne!(etag_br, etag_id);

        let weak_list = format!("\"other\", W/{etag_br}");
        let (h_304, body_304) = probe("br", Some(&weak_list));
        assert!(h_304.starts_with("HTTP/1.1 304 Not Modified"), "{h_304}");
        assert!(h_304.contains(&format!("ETag: {etag_br}")), "{h_304}");
        assert!(h_304.contains("Vary: Accept-Encoding"), "{h_304}");
        assert!(body_304.is_empty());
    }

    #[test]
    fn serve_command_rejects_half_tls_pair() {
        let dir = tempfile::tempdir().unwrap();
        let cert = dir.path().join("cert.pem");
        fs::write(&cert, "dummy").unwrap();
        assert_eq!(
            serve_command(dir.path(), 0, Some(&cert), None),
            ExitCode::FAILURE
        );
    }

    #[cfg(feature = "serve-tls")]
    #[test]
    fn serve_tls_loopback_roundtrip() {
        use rustls::client::danger::{
            HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
        };
        use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
        use rustls::{DigitallySignedStruct, SignatureScheme};
        use std::process::Command;
        use std::sync::Arc;

        #[derive(Debug)]
        struct AcceptAnyCert;

        impl ServerCertVerifier for AcceptAnyCert {
            fn verify_server_cert(
                &self,
                _end_entity: &CertificateDer<'_>,
                _intermediates: &[CertificateDer<'_>],
                _server_name: &ServerName<'_>,
                _ocsp_response: &[u8],
                _now: UnixTime,
            ) -> Result<ServerCertVerified, rustls::Error> {
                Ok(ServerCertVerified::assertion())
            }
            fn verify_tls12_signature(
                &self,
                _message: &[u8],
                _cert: &CertificateDer<'_>,
                _dss: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, rustls::Error> {
                Ok(HandshakeSignatureValid::assertion())
            }
            fn verify_tls13_signature(
                &self,
                _message: &[u8],
                _cert: &CertificateDer<'_>,
                _dss: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, rustls::Error> {
                Ok(HandshakeSignatureValid::assertion())
            }
            fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
                vec![
                    SignatureScheme::RSA_PSS_SHA256,
                    SignatureScheme::RSA_PKCS1_SHA256,
                    SignatureScheme::ECDSA_NISTP256_SHA256,
                    SignatureScheme::ED25519,
                ]
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        fs::write(root.join("hello.txt"), b"hello tls").unwrap();
        let cert = root.join("cert.pem");
        let key = root.join("key.pem");
        let status = match Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-keyout",
                key.to_str().unwrap(),
                "-out",
                cert.to_str().unwrap(),
                "-days",
                "1",
                "-subj",
                "/CN=127.0.0.1",
                "-addext",
                "subjectAltName=IP:127.0.0.1",
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
        {
            Ok(s) => s,
            Err(_) => {
                eprintln!("note: openssl not found; skipping serve_tls_loopback_roundtrip");
                return;
            }
        };
        assert!(status.success(), "openssl cert generation failed");

        let server_cfg = Arc::new(load_tls_config(&cert, &key).expect("load_tls_config"));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv_root = root.clone();
        let srv = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let conn = rustls::ServerConnection::new(server_cfg).unwrap();
            let mut tls_stream = rustls::StreamOwned::new(conn, stream);
            handle_rw(&mut tls_stream, srv_root);
        });

        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let client_cfg = Arc::new(
            rustls::ClientConfig::builder_with_provider(Arc::new(provider))
                .with_safe_default_protocol_versions()
                .unwrap()
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptAnyCert))
                .with_no_client_auth(),
        );
        let server_name = ServerName::try_from("127.0.0.1").unwrap();
        let conn = rustls::ClientConnection::new(client_cfg, server_name).unwrap();
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut tls_client = rustls::StreamOwned::new(conn, tcp);
        tls_client
            .write_all(b"GET /hello.txt HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut response = Vec::new();
        let _ = tls_client.read_to_end(&mut response);
        let text = String::from_utf8_lossy(&response);
        assert!(text.starts_with("HTTP/1.1 200 OK"), "{text}");
        assert!(text.ends_with("hello tls"), "{text}");
        srv.join().unwrap();
    }
}
