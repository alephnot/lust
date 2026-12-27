//! Zero-dependency local HTTP dev server (`lust serve <dir>`) for browser
//! WebGPU bundles: serves `application/wasm` MIME types, COOP/COEP headers for
//! `SharedArrayBuffer`/threads, strict path-traversal rejection, and a live
//! reload SSE stream (`/__lust_reload`) plus a cheap probe endpoint.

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

fn send_response(stream: &mut TcpStream, status: &str, mime: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nX-Content-Type-Options: nosniff\r\nContent-Length: {}\r\nCross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn read_request_line(reader: &mut BufReader<TcpStream>) -> Option<String> {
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

fn drain_request_headers(reader: &mut BufReader<TcpStream>) -> bool {
    // Drain request headers (capped at 64 KiB) before closing the socket so
    // browsers do not observe sporadic TCP RSTs on unread header bytes.
    let mut consumed = 0usize;
    let mut line_len = 0usize;
    let mut byte = [0u8; 1];
    while consumed < 65_536 {
        match reader.read(&mut byte) {
            Ok(0) | Err(_) => return false,
            Ok(_) => {
                consumed += 1;
                if byte[0] == b'\n' {
                    if line_len == 0 {
                        return true;
                    }
                    line_len = 0;
                } else if byte[0] != b'\r' {
                    line_len += 1;
                }
            }
        }
    }
    false
}

fn handle_client(mut stream: TcpStream, root: PathBuf) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let Ok(clone) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(clone);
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
    if !drain_request_headers(&mut reader) {
        return;
    }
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
    match fs::read(&file_path) {
        Ok(bytes) => {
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
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nX-Content-Type-Options: nosniff\r\nContent-Length: {}\r\n{}Cross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                content_type_for(&file_path),
                bytes.len(),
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

pub fn serve_command(dir: &Path, port: u16) -> ExitCode {
    if !dir.is_dir() {
        eprintln!(
            "error[LST0001]: serve directory '{}' does not exist",
            dir.display()
        );
        return ExitCode::FAILURE;
    }
    let addr = format!("127.0.0.1:{}", port);
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(err) => {
            eprintln!("error[LST0001]: failed to bind {}: {}", addr, err);
            return ExitCode::FAILURE;
        }
    };
    let bound_addr = listener.local_addr().map(|a| a.to_string()).unwrap_or(addr);
    println!(
        "lust serve listening at http://{} (root: {}, COOP/COEP + application/wasm + live reload)",
        bound_addr,
        dir.display()
    );
    let _ = std::io::stdout().flush();
    let root = dir.to_path_buf();
    for stream in listener.incoming().flatten() {
        let root_clone = root.clone();
        std::thread::spawn(move || handle_client(stream, root_clone));
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_type_is_case_insensitive() {
        assert_eq!(content_type_for(Path::new("SPRITE.PNG")), "image/png");
        assert_eq!(content_type_for(Path::new("APP.WASM")), "application/wasm");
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
}
