#!/usr/bin/env bash
# End-to-end browser smoke: build a wasm-bindgen package, serve it through
# `lust serve`, and verify boot, JS FFI import/export, WebGPU availability,
# and the browser harness in real headless Chromium. Skips with code 0 when
# the local machine lacks the browser/wasm toolchain pieces.
set -euo pipefail

cd "$(dirname "$0")/.."

missing=()
command -v node >/dev/null 2>&1 || missing+=(node)
command -v chromium >/dev/null 2>&1 || missing+=(chromium)
if ! rustup target list --installed 2>/dev/null | grep -qx 'wasm32-unknown-unknown'; then
  missing+=(wasm32-unknown-unknown)
fi
if ((${#missing[@]})); then
  printf 'browser smoke skipped: missing %s\n' "${missing[*]}"
  exit 0
fi

cargo build --bin lust >/dev/null

root="target/lust/browser-smoke"
pkg="$root/pkg"
out="$root/out-bindgen"
rawpkg="$root/rawpkg"
rawout="$root/out-raw"
www="$root/www"
rm -rf "$root"
mkdir -p "$pkg/src" "$rawpkg/src" "$www"
cat > "$pkg/lust.toml" <<'TOML'
[package]
name = "lust-smoke"
entry = "src/main.lust"

[crates]
wasm-bindgen = "=0.2.105"

[web]
scripts = ["src/host.js"]
TOML
cat > "$pkg/src/host.js" <<'JS'
globalThis.notify = (value) => console.log("notify", value);
JS
cat > "$pkg/src/main.lust" <<'LUST'
(defextern notify (js "notify") ((x f32)) unit)
(defexport js double ((x f32)) f32 (+ x x))

(defn main () unit
  (println "booted")
  (notify (as 1.5 f32)))
LUST

cat > "$rawpkg/lust.toml" <<'TOML'
[package]
name = "lust-raw"
entry = "src/main.lust"
TOML
cat > "$rawpkg/src/main.lust" <<'LUST'
(defn main () unit
  (println "raw booted")
  (println (mono-time-ms)))
LUST

target/debug/lust build "$pkg" --web -o "$out" --json >/dev/null
target/debug/lust build "$rawpkg" --web -o "$rawout" --json >/dev/null
cp -R "$out" "$www/bindgen"
cp -R "$rawout" "$www/raw"
port="$(python3 - <<'PYPORT'
import socket
with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    print(sock.getsockname()[1])
PYPORT
)"

server_log="$root/serve.log"
target/debug/lust serve "$www" --port "$port" >"$server_log" 2>&1 &
server_pid=$!
cleanup() {
  kill "$server_pid" >/dev/null 2>&1 || true
  wait "$server_pid" >/dev/null 2>&1 || true
}
trap cleanup EXIT

ready=0
for _ in $(seq 1 50); do
  if curl -fsS "http://127.0.0.1:$port/__lust_reload_probe" 2>/dev/null | grep -qx 'lust-serve'; then
    ready=1
    break
  fi
  sleep 0.1
done
if [[ "$ready" != 1 ]]; then
  echo "browser smoke failed: lust serve did not become ready" >&2
  cat "$server_log" >&2
  exit 1
fi

node scripts/browser_smoke.mjs \
  "http://127.0.0.1:$port/bindgen/index.html" \
  --expect running \
  --expect-console 'notify 1.5' \
  --require-webgpu \
  --eval 'globalThis.lust.double(21)' \
  --eval 'document.getElementById("lust-status").textContent' \
  > "$root/result.json"

node scripts/browser_smoke.mjs \
  "http://127.0.0.1:$port/raw/index.html" \
  --expect running \
  --expect-console 'raw booted' \
  --require-webgpu \
  > "$root/raw-result.json"

python3 - "$root/result.json" <<'PY'
import json
import sys
with open(sys.argv[1], encoding="utf-8") as handle:
    result = json.load(handle)
assert result["ok"], json.dumps(result, indent=2)
assert result["evaluations"][0]["value"] == 42, result["evaluations"]
assert result["evaluations"][1]["value"] == "running", result["evaluations"]
print("browser smoke ok (raw + wasm-bindgen boot, JS FFI import/export, WebGPU adapter)")
PY
