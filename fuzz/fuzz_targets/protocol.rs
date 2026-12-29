#![no_main]

use libfuzzer_sys::fuzz_target;
use serde_json::json;

// Protocol framing surfaces: LSP Content-Length frames must decode or error
// without panicking (and never allocate beyond the 64 MiB cap), and daemon
// dispatch must answer arbitrary JSON shapes with a JSON value.
fuzz_target!(|data: &[u8]| {
    let mut cursor = std::io::Cursor::new(data.to_vec());
    // Must terminate one way or another; must not panic.
    let _ = lust::protocol::read_lsp_message(&mut cursor);

    // Daemon dispatch over arbitrary parsed JSON plus shapes built from the
    // raw bytes: ops are attacker-controlled strings on the socket.
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(data) {
        let mut state = lust::daemon::DaemonState::default();
        let response = lust::daemon::handle_request(&mut state, &value);
        assert!(response.is_object(), "daemon always answers a JSON object");
        // A second identical request must not panic either (cache paths).
        let _ = lust::daemon::handle_request(&mut state, &value);
    }
    let op = String::from_utf8_lossy(data).into_owned();
    let mut state = lust::daemon::DaemonState::default();
    let shaped = json!({ "op": op });
    let _ = lust::daemon::handle_request(&mut state, &shaped);
});
