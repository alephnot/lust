//! Wire framing shared by the JSON-RPC-ish protocol servers: LSP uses
//! `Content-Length` headers, MCP and the daemon use newline-delimited JSON.
//! The parsers live in the library so fuzz targets can drive them directly.

use serde_json::Value;
use std::io::{self, BufRead, Write};

/// Largest LSP message body accepted, in bytes. 64 MiB accommodates the
/// biggest plausible `didOpen`/`didChange` payloads while preventing a
/// client-supplied `Content-Length` from allocating unbounded memory up
/// front — the header is attacker-controlled input on the socket.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// Read one `Content-Length`-framed JSON-RPC message (LSP transport).
/// Returns `Ok(None)` on clean EOF before any header byte.
pub fn read_lsp_message(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        if line.len() > MAX_MESSAGE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "header line exceeds maximum message size",
            ));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse::<usize>().ok();
        }
    }
    let Some(len) = content_length else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing Content-Length header",
        ));
    };
    if len > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Content-Length {len} exceeds maximum {MAX_MESSAGE_BYTES}"),
        ));
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    let value: Value = serde_json::from_slice(&body)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    Ok(Some(value))
}

/// Write one `Content-Length`-framed JSON-RPC message (LSP transport).
pub fn write_lsp_message(writer: &mut impl Write, payload: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(payload)?;
    write!(writer, "Content-Length: {}\r\n\r\n", bytes.len())?;
    writer.write_all(&bytes)?;
    writer.flush()
}
