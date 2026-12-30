//! Blocking TCP server and HTTP client host runtime callable from Lust's
//! typed extern FFI.
//!
//! The crate owns OS socket handles behind small integer IDs so Lust code can
//! multiplex many connections without exposing `std::net` types. All handles
//! are process-global; close them with the matching `*_close` function.

use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::io::{Read, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::net::{Shutdown, TcpListener, TcpStream};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

fn alloc_handle() -> u64 {
    NEXT_HANDLE.fetch_add(1, Ordering::Relaxed)
}

fn set_error(message: impl Into<String>) {
    if let Ok(mut slot) = LAST_ERROR.lock() {
        *slot = message.into();
    }
}

fn clear_error() {
    set_error("");
}

static LAST_ERROR: Mutex<String> = Mutex::new(String::new());

/// Most recent host error, or the empty string after a successful call.
pub fn last_error() -> String {
    LAST_ERROR.lock().map(|s| s.clone()).unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
struct ListenerSlot {
    listener: TcpListener,
}

#[cfg(not(target_arch = "wasm32"))]
struct ConnSlot {
    stream: TcpStream,
}

struct ResponseSlot {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

#[cfg(not(target_arch = "wasm32"))]
static LISTENERS: OnceLock<Mutex<HashMap<u64, ListenerSlot>>> = OnceLock::new();
#[cfg(not(target_arch = "wasm32"))]
static CONNS: OnceLock<Mutex<HashMap<u64, ConnSlot>>> = OnceLock::new();
static RESPONSES: OnceLock<Mutex<HashMap<u64, ResponseSlot>>> = OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
fn listeners() -> &'static Mutex<HashMap<u64, ListenerSlot>> {
    LISTENERS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(not(target_arch = "wasm32"))]
fn conns() -> &'static Mutex<HashMap<u64, ConnSlot>> {
    CONNS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn responses() -> &'static Mutex<HashMap<u64, ResponseSlot>> {
    RESPONSES.get_or_init(|| Mutex::new(HashMap::new()))
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

/// Bind a TCP listener on `addr` (e.g. `"0.0.0.0:7420"`). Returns a positive
/// handle for `server_accept`, or a negative errno-style code on failure.
#[cfg(not(target_arch = "wasm32"))]
pub fn server_bind(addr: &str) -> i64 {
    clear_error();
    match TcpListener::bind(addr) {
        Ok(listener) => {
            listener.set_nonblocking(false).ok();
            let handle = alloc_handle();
            if let Ok(mut map) = listeners().lock() {
                map.insert(handle, ListenerSlot { listener });
                handle as i64
            } else {
                set_error("listener registry poisoned");
                -1
            }
        }
        Err(e) => {
            set_error(format!("bind {addr}: {e}"));
            -1
        }
    }
}

/// Accept the next inbound connection on a listener handle. Blocks until a
/// connection arrives. Returns a positive connection handle, or -1 on error.
#[cfg(not(target_arch = "wasm32"))]
pub fn server_accept(handle: i64) -> i64 {
    clear_error();
    let listener = match listeners().lock() {
        Ok(map) => match map.get(&(handle as u64)) {
            Some(slot) => slot.listener.try_clone(),
            None => {
                set_error(format!("unknown listener handle {handle}"));
                return -1;
            }
        },
        Err(_) => {
            set_error("listener registry poisoned");
            return -1;
        }
    };
    match listener {
        Ok(listener) => match listener.accept() {
            Ok((stream, _peer)) => {
                stream.set_nodelay(true).ok();
                let conn_handle = alloc_handle();
                if let Ok(mut map) = conns().lock() {
                    map.insert(conn_handle, ConnSlot { stream });
                    conn_handle as i64
                } else {
                    set_error("connection registry poisoned");
                    -1
                }
            }
            Err(e) => {
                set_error(format!("accept: {e}"));
                -1
            }
        },
        Err(e) => {
            set_error(format!("listener clone: {e}"));
            -1
        }
    }
}

/// Read up to `max` bytes from a connection. Returns the bytes read; an empty
/// vector means EOF or error (inspect `last_error` to distinguish).
///
/// The registry lock is only held long enough to clone the stream handle:
/// blocking socket I/O must never run under it, or one idle connection (a
/// WebSocket, a keep-alive client) would freeze every other connection.
#[cfg(not(target_arch = "wasm32"))]
pub fn conn_read(conn: i64, max: u32) -> Vec<u8> {
    clear_error();
    let max = max.max(1) as usize;
    let mut stream = {
        let Ok(map) = conns().lock() else {
            set_error("connection registry poisoned");
            return Vec::new();
        };
        match map.get(&(conn as u64)) {
            Some(slot) => match slot.stream.try_clone() {
                Ok(stream) => stream,
                Err(e) => {
                    set_error(format!("clone: {e}"));
                    return Vec::new();
                }
            },
            None => {
                set_error(format!("unknown connection handle {conn}"));
                return Vec::new();
            }
        }
    };
    let mut buf = vec![0u8; max];
    match stream.read(&mut buf) {
        Ok(0) => Vec::new(), // EOF
        Ok(n) => {
            buf.truncate(n);
            buf
        }
        Err(e) => {
            set_error(format!("read: {e}"));
            Vec::new()
        }
    }
}

/// Write the whole buffer to a connection. Returns bytes written or -1.
/// Same locking rule as `conn_read`: clone under the lock, write unlocked.
#[cfg(not(target_arch = "wasm32"))]
pub fn conn_write(conn: i64, data: Vec<u8>) -> i64 {
    clear_error();
    let mut stream = {
        let Ok(map) = conns().lock() else {
            set_error("connection registry poisoned");
            return -1;
        };
        match map.get(&(conn as u64)) {
            Some(slot) => match slot.stream.try_clone() {
                Ok(stream) => stream,
                Err(e) => {
                    set_error(format!("clone: {e}"));
                    return -1;
                }
            },
            None => {
                set_error(format!("unknown connection handle {conn}"));
                return -1;
            }
        }
    };
    match stream.write_all(&data) {
        Ok(()) => {
            stream.flush().ok();
            data.len() as i64
        }
        Err(e) => {
            set_error(format!("write: {e}"));
            -1
        }
    }
}

/// Write UTF-8 text to a connection. Returns bytes written or -1.
#[cfg(not(target_arch = "wasm32"))]
pub fn conn_write_text(conn: i64, text: &str) -> i64 {
    conn_write(conn, text.as_bytes().to_vec())
}

/// Remote peer address ("ip:port") for a connection, or empty string.
#[cfg(not(target_arch = "wasm32"))]
pub fn conn_peer(conn: i64) -> String {
    match conns().lock() {
        Ok(map) => match map.get(&(conn as u64)) {
            Some(slot) => slot
                .stream
                .peer_addr()
                .map(|a| a.to_string())
                .unwrap_or_default(),
            None => String::new(),
        },
        Err(_) => String::new(),
    }
}

/// Close and forget a connection handle.
#[cfg(not(target_arch = "wasm32"))]
pub fn conn_close(conn: i64) {
    clear_error();
    if let Ok(mut map) = conns().lock()
        && let Some(slot) = map.remove(&(conn as u64))
    {
        slot.stream.shutdown(Shutdown::Both).ok();
    }
}

/// Close and forget a listener handle.
#[cfg(not(target_arch = "wasm32"))]
pub fn server_close(handle: i64) {
    clear_error();
    if let Ok(mut map) = listeners().lock() {
        map.remove(&(handle as u64));
    }
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
fn agent() -> &'static Arc<ureq::Agent> {
    static AGENT: OnceLock<Arc<ureq::Agent>> = OnceLock::new();
    AGENT.get_or_init(|| {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .http_status_as_error(false)
            .build();
        Arc::new(ureq::Agent::new_with_config(config))
    })
}

fn parse_headers(headers: &str) -> Vec<(String, String)> {
    // `headers` is "\n"-separated "Name: value" lines.
    let mut out = Vec::new();
    for line in headers.lines() {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim();
            let value = value.trim();
            if !name.is_empty() {
                out.push((name.to_string(), value.to_string()));
            }
        }
    }
    out
}

/// Perform an HTTP request. `headers` is "\n"-separated "Name: value" lines;
/// `body` may be empty. Returns a positive response handle for the `resp_*`
/// accessors, or -1 on transport error.
#[cfg(not(target_arch = "wasm32"))]
pub fn client_request(method: &str, url: &str, headers: &str, body: Vec<u8>) -> i64 {
    clear_error();
    let agent = agent();
    let header_list = parse_headers(headers);
    let result = match method.to_ascii_uppercase().as_str() {
        "GET" => {
            let mut builder = agent.get(url);
            for (name, value) in &header_list {
                builder = builder.header(name.as_str(), value.as_str());
            }
            builder.call()
        }
        "HEAD" => {
            let mut builder = agent.head(url);
            for (name, value) in &header_list {
                builder = builder.header(name.as_str(), value.as_str());
            }
            builder.call()
        }
        "POST" => {
            let mut builder = agent.post(url);
            for (name, value) in &header_list {
                builder = builder.header(name.as_str(), value.as_str());
            }
            builder.send(body.as_slice())
        }
        "PUT" => {
            let mut builder = agent.put(url);
            for (name, value) in &header_list {
                builder = builder.header(name.as_str(), value.as_str());
            }
            builder.send(body.as_slice())
        }
        "DELETE" => {
            if !body.is_empty() {
                set_error("DELETE with a request body is not supported");
                return -1;
            }
            let mut builder = agent.delete(url);
            for (name, value) in &header_list {
                builder = builder.header(name.as_str(), value.as_str());
            }
            builder.call()
        }
        other => {
            set_error(format!("unsupported method {other}"));
            return -1;
        }
    };

    match result {
        Ok(mut response) => {
            let status = response.status().as_u16();
            let mut header_list = Vec::new();
            for (name, value) in response.headers() {
                header_list.push((
                    name.as_str().to_string(),
                    value.to_str().unwrap_or("").to_string(),
                ));
            }
            let mut body_bytes = Vec::new();
            let read_result = response
                .body_mut()
                .with_config()
                .limit(256 * 1024 * 1024)
                .read_to_vec()
                .map(|v| {
                    body_bytes = v;
                });
            if let Err(e) = read_result {
                set_error(format!("response body: {e}"));
                return -1;
            }
            let handle = alloc_handle();
            if let Ok(mut map) = responses().lock() {
                map.insert(
                    handle,
                    ResponseSlot {
                        status,
                        headers: header_list,
                        body: body_bytes,
                    },
                );
                handle as i64
            } else {
                set_error("response registry poisoned");
                -1
            }
        }
        Err(e) => {
            set_error(format!("request {method} {url}: {e}"));
            -1
        }
    }
}

// ---------------------------------------------------------------------------
// Browser client (wasm32)
// ---------------------------------------------------------------------------
//
// The browser cannot open sockets, so the server half of this crate does not
// exist on wasm32 and the client goes through the browser's `fetch`. Only
// `client_request` is async; every `resp_*` accessor reads the stored
// response table exactly as on native. Browser-enforced divergences: cross-
// origin responses expose only CORS-safelisted headers (same-origin
// responses expose everything), redirects follow automatically, and the
// methods are limited to what `fetch` permits.

#[cfg(target_arch = "wasm32")]
pub async fn client_request(method: &str, url: &str, headers: &str, body: Vec<u8>) -> i64 {
    use wasm_bindgen::JsCast;

    clear_error();
    let Some(window) = web_sys::window() else {
        set_error("browser window is unavailable");
        return -1;
    };
    let init = web_sys::RequestInit::new();
    init.set_method(method);
    let header_list = parse_headers(headers);
    if !header_list.is_empty() {
        let hdrs = match web_sys::Headers::new() {
            Ok(hdrs) => hdrs,
            Err(error) => {
                set_error(format!("headers init failed: {error:?}"));
                return -1;
            }
        };
        for (name, value) in &header_list {
            if let Err(error) = hdrs.append(name, value) {
                set_error(format!("header {name}: {error:?}"));
                return -1;
            }
        }
        init.set_headers(&hdrs);
    }
    if !body.is_empty() {
        let array = js_sys::Uint8Array::from(body.as_slice());
        init.set_body(&array);
    }
    let request = match web_sys::Request::new_with_str_and_init(url, &init) {
        Ok(request) => request,
        Err(error) => {
            set_error(format!("request init {method} {url}: {error:?}"));
            return -1;
        }
    };
    let response_value =
        match wasm_bindgen_futures::JsFuture::from(window.fetch_with_request(&request)).await {
            Ok(value) => value,
            Err(error) => {
                set_error(format!("fetch {method} {url}: {error:?}"));
                return -1;
            }
        };
    let response: web_sys::Response = match response_value.dyn_into() {
        Ok(response) => response,
        Err(error) => {
            set_error(format!("fetch did not return a Response: {error:?}"));
            return -1;
        }
    };
    let status = response.status();

    // Enumerate response headers through the Headers iterator: entries are
    // two-element [name, value] arrays.
    let mut header_list = Vec::new();
    let resp_headers = response.headers();
    let entries = resp_headers.entries();
    loop {
        let next = match entries.next() {
            Ok(next) => next,
            Err(_) => break,
        };
        if next.done() {
            break;
        }
        let value = next.value();
        if let Some(array) = value.dyn_ref::<js_sys::Array>() {
            let name = array.get(0).as_string().unwrap_or_default();
            let val = array.get(1).as_string().unwrap_or_default();
            if !name.is_empty() {
                header_list.push((name, val));
            }
        }
    }

    let body_bytes = match response.array_buffer() {
        Ok(promise) => match wasm_bindgen_futures::JsFuture::from(promise).await {
            Ok(buffer) => {
                let array = js_sys::Uint8Array::new(&buffer);
                array.to_vec()
            }
            Err(error) => {
                set_error(format!("response body: {error:?}"));
                return -1;
            }
        },
        Err(error) => {
            set_error(format!("response body init: {error:?}"));
            return -1;
        }
    };

    let handle = alloc_handle();
    if let Ok(mut map) = responses().lock() {
        map.insert(
            handle,
            ResponseSlot {
                status,
                headers: header_list,
                body: body_bytes,
            },
        );
        handle as i64
    } else {
        set_error("response registry poisoned");
        -1
    }
}

/// HTTP status code of a response handle, or -1 when unknown.
pub fn resp_status(handle: i64) -> i64 {
    match responses().lock() {
        Ok(map) => map
            .get(&(handle as u64))
            .map(|r| r.status as i64)
            .unwrap_or(-1),
        Err(_) => -1,
    }
}

/// First value of a response header (case-insensitive name), or empty string.
pub fn resp_header(handle: i64, name: &str) -> String {
    let want = name.to_ascii_lowercase();
    match responses().lock() {
        Ok(map) => match map.get(&(handle as u64)) {
            Some(resp) => resp
                .headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&want))
                .map(|(_, v)| v.clone())
                .unwrap_or_default(),
            None => String::new(),
        },
        Err(_) => String::new(),
    }
}

/// All response header values for `name`, joined with ", ".
pub fn resp_header_all(handle: i64, name: &str) -> String {
    let want = name.to_ascii_lowercase();
    match responses().lock() {
        Ok(map) => match map.get(&(handle as u64)) {
            Some(resp) => resp
                .headers
                .iter()
                .filter(|(n, _)| n.eq_ignore_ascii_case(&want))
                .map(|(_, v)| v.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            None => String::new(),
        },
        Err(_) => String::new(),
    }
}

/// Response body decoded as UTF-8 (lossy). Empty when the handle is unknown.
pub fn resp_body_text(handle: i64) -> String {
    match responses().lock() {
        Ok(map) => match map.get(&(handle as u64)) {
            Some(resp) => String::from_utf8_lossy(&resp.body).into_owned(),
            None => String::new(),
        },
        Err(_) => String::new(),
    }
}

/// Raw response body bytes (for image/binary proxying).
pub fn resp_body_bytes(handle: i64) -> Vec<u8> {
    match responses().lock() {
        Ok(map) => match map.get(&(handle as u64)) {
            Some(resp) => resp.body.clone(),
            None => Vec::new(),
        },
        Err(_) => Vec::new(),
    }
}

/// Drop a response handle.
pub fn resp_close(handle: i64) {
    clear_error();
    if let Ok(mut map) = responses().lock() {
        map.remove(&(handle as u64));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn loopback_server_and_client_roundtrip() {
        // Reserve a free loopback port, then rebind through server_bind.
        let probe = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let addr = probe.local_addr().expect("local addr");
        drop(probe);

        let srv = server_bind(&addr.to_string());
        assert!(srv > 0, "server_bind failed: {}", last_error());
        let handle = std::thread::spawn(move || {
            let conn = server_accept(srv);
            assert!(conn > 0, "server_accept failed: {}", last_error());
            let req = conn_read(conn, 4096);
            let req_text = String::from_utf8_lossy(&req);
            assert!(req_text.starts_with("GET /hello HTTP/1.1"), "{req_text}");
            let body = "hello from lust-http";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            assert!(conn_write_text(conn, &resp) > 0);
            conn_close(conn);
            server_close(srv);
        });

        let url = format!("http://{addr}/hello");
        let resp = client_request("GET", &url, "", Vec::new());
        assert!(resp > 0, "client_request failed: {}", last_error());
        assert_eq!(resp_status(resp), 200);
        assert_eq!(resp_header(resp, "content-type"), "text/plain");
        assert_eq!(resp_body_text(resp), "hello from lust-http");
        assert_eq!(resp_body_bytes(resp), b"hello from lust-http");
        resp_close(resp);
        handle.join().expect("server thread");
    }

    #[test]
    fn raw_websocket_upgrade_and_frame_echo_roundtrip() {
        let probe = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let addr = probe.local_addr().expect("local addr");
        drop(probe);

        let srv = server_bind(&addr.to_string());
        assert!(srv > 0, "server_bind failed: {}", last_error());
        let handle = std::thread::spawn(move || {
            let conn = server_accept(srv);
            assert!(conn > 0, "server_accept failed: {}", last_error());
            let req = conn_read(conn, 4096);
            let req_text = String::from_utf8_lossy(&req);
            assert!(req_text.contains("Upgrade: websocket"), "{req_text}");
            let upgrade = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n";
            assert!(conn_write_text(conn, upgrade) > 0);
            // Read masked client RFC 6455 text frame, unmask, and echo back unmasked.
            let frame = conn_read(conn, 64);
            assert_eq!(frame[0], 0x81);
            assert_eq!(frame[1] & 0x80, 0x80);
            let len = (frame[1] & 0x7f) as usize;
            let mask = &frame[2..6];
            let payload: Vec<u8> = frame[6..6 + len]
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ mask[i % 4])
                .collect();
            let mut reply = vec![0x81, payload.len() as u8];
            reply.extend_from_slice(&payload);
            assert!(conn_write(conn, reply) > 0);
            conn_close(conn);
            server_close(srv);
        });

        let mut client = TcpStream::connect(addr).expect("connect");
        client
            .write_all(
                b"GET /ws HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
            )
            .expect("send upgrade");
        let mut buf = [0u8; 256];
        let n = client.read(&mut buf).expect("read upgrade");
        assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 101 Switching Protocols"));

        let mask = [0x37u8, 0xfa, 0x21, 0x3d];
        let msg = b"hello";
        let mut frame = vec![0x81, 0x80 | (msg.len() as u8)];
        frame.extend_from_slice(&mask);
        for (i, b) in msg.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        client.write_all(&frame).expect("send frame");
        let n2 = client.read(&mut buf).expect("read echo");
        assert_eq!(&buf[..n2], &[0x81, 5, b'h', b'e', b'l', b'l', b'o']);
        handle.join().expect("server thread");
    }
}
