#!/usr/bin/env bash
# End-to-end browser smoke: build a wasm-bindgen package, serve it through
# `lust serve`, and verify boot, JS FFI import/export, WebGPU availability,
# and the browser harness in real headless Chromium. Skips with code 0 when
# the local machine lacks the browser/wasm toolchain pieces.
set -euo pipefail

cd "$(dirname "$0")/.."

missing=()
command -v node >/dev/null 2>&1 || missing+=(node)
browser=""
for candidate in chromium chromium-browser google-chrome google-chrome-stable chrome; do
  if command -v "$candidate" >/dev/null 2>&1; then
    browser="$candidate"
    break
  fi
done
if [[ -z "$browser" ]]; then
  missing+=(chromium-or-chrome)
else
  export LUST_CHROME="$browser"
fi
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
panicout="$root/out-panic"
gameout="$root/out-game"
computeout="$root/out-compute"
templatepkg="$root/new-webgpu"
templateout="$root/out-template"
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

mkdir -p "$root/panicpkg/src"
cat > "$root/panicpkg/lust.toml" <<'TOML'
[package]
name = "lust-panic-smoke"
entry = "src/main.lust"
TOML
cat > "$root/panicpkg/src/main.lust" <<'LUST'
(defmacro boom-mac () (quasiquote (panic "boom-test")))

(defn boom ((x i64)) i64
  (if (= x 0) (boom-mac) x))

(defn main () unit
  (println (boom 0)))
LUST

target/debug/lust build "$pkg" --web -o "$out" --json >/dev/null
target/debug/lust build "$rawpkg" --web -o "$rawout" --json >/dev/null
target/debug/lust build "$root/panicpkg" --web -o "$panicout" --json >/dev/null
target/debug/lust build examples/webgpu_game --web --locked -o "$gameout" --json > "$root/game-build.json"
target/debug/lust build examples/webgpu_compute --web --locked -o "$computeout" --json > "$root/compute-build.json"
target/debug/lust new "$templatepkg" --webgpu --json > "$root/template-new.json"
target/debug/lust build "$templatepkg" --web -o "$templateout" --json > "$root/template-build.json"
cp -R "$out" "$www/bindgen"
cp -R "$rawout" "$www/raw"
cp -R "$panicout" "$www/panic"
cp -R "$gameout" "$www/game"
cp -R "$computeout" "$www/compute"
cp -R "$templateout" "$www/template"
mkdir -p "$www/nested/assets"
printf 'reload probe' > "$www/nested/assets/reload.txt"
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

python3 - "$port" "$www/nested/assets/reload.txt" <<'PYRELOAD'
import os
import socket
import sys
import time

port = int(sys.argv[1])
nested = sys.argv[2]
with socket.create_connection(("127.0.0.1", port), timeout=4) as sock:
    sock.sendall(b"GET /__lust_reload HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
    sock.settimeout(4)
    time.sleep(0.7)
    os.utime(nested, None)
    data = b""
    deadline = time.monotonic() + 4
    while b"data: reload" not in data and time.monotonic() < deadline:
        try:
            chunk = sock.recv(4096)
        except socket.timeout:
            break
        if not chunk:
            break
        data += chunk
    assert b"data: reload" in data, data[-1000:]
print("live reload SSE ok")
PYRELOAD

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

node scripts/browser_smoke.mjs \
  "http://127.0.0.1:$port/panic/index.html" \
  --timeout 10000 \
  --settle 300 \
  --expect-panic \
  --expect-console 'main.lust:1:35' \
  --expect-console 'macros: boom-mac' \
  --allow-console-error \
  > "$root/panic-result.json"

node scripts/browser_smoke.mjs \
  "http://127.0.0.1:$port/game/index.html" \
  --timeout 20000 \
  --settle 1000 \
  --expect score \
  --expect-console 'webgpu-game browser checksums corner' \
  --expect-console 'webgpu-game memory-stats' \
  --expect-console 'webgpu-game frame-stats' \
  --tap-key KeyP \
  --require-webgpu \
  --eval 'document.title' \
  --eval '({w:document.getElementById("lust-canvas").width,h:document.getElementById("lust-canvas").height,status:document.getElementById("lust-status").textContent})' \
  --screenshot "$root/game.png" \
  > "$root/game-result.json"

node scripts/browser_smoke.mjs \
  "http://127.0.0.1:$port/compute/index.html" \
  --timeout 20000 \
  --settle 500 \
  --expect running \
  --expect-console 'webgpu-compute values 3 5 7 9' \
  --require-webgpu \
  > "$root/compute-result.json"

node scripts/browser_smoke.mjs \
  "http://127.0.0.1:$port/template/index.html" \
  --timeout 20000 \
  --settle 500 \
  --expect running \
  --expect-console 'webgpu-template browser checksum' \
  --require-webgpu \
  --eval '({w:document.getElementById("lust-canvas").width,h:document.getElementById("lust-canvas").height,status:document.getElementById("lust-status").textContent})' \
  > "$root/template-result.json"

python3 - "$root/result.json" "$root/game-result.json" "$root/game-build.json" "$gameout" "$root/compute-result.json" "$root/compute-build.json" "$root/panic-result.json" "$root/template-result.json" "$root/template-build.json" "$root/game.png" <<'PY'
import json
import struct
import sys
import zlib
from pathlib import Path


def png_stats(path):
    """Small zero-dependency PNG decoder for CDP screenshots (8-bit RGB/RGBA)."""
    data = Path(path).read_bytes()
    assert data.startswith(b"\x89PNG\r\n\x1a\n"), "not a PNG screenshot"
    pos = 8
    width = height = bit_depth = color_type = None
    compressed = bytearray()
    while pos + 8 <= len(data):
        length = struct.unpack(">I", data[pos:pos + 4])[0]
        kind = data[pos + 4:pos + 8]
        payload = data[pos + 8:pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            width, height, bit_depth, color_type, compression, filtering, interlace = struct.unpack(">IIBBBBB", payload)
            assert bit_depth == 8 and color_type in (2, 6) and compression == 0 and filtering == 0 and interlace == 0, (
                width, height, bit_depth, color_type, compression, filtering, interlace,
            )
        elif kind == b"IDAT":
            compressed.extend(payload)
        elif kind == b"IEND":
            break
    channels = 3 if color_type == 2 else 4
    stride = width * channels
    raw = zlib.decompress(bytes(compressed))
    rows = []
    prev = bytearray(stride)
    offset = 0

    def paeth(a, b, c):
        p = a + b - c
        pa = abs(p - a)
        pb = abs(p - b)
        pc = abs(p - c)
        if pa <= pb and pa <= pc:
            return a
        if pb <= pc:
            return b
        return c

    for _y in range(height):
        filter_type = raw[offset]
        offset += 1
        row = bytearray(raw[offset:offset + stride])
        offset += stride
        for i in range(stride):
            left = row[i - channels] if i >= channels else 0
            up = prev[i]
            up_left = prev[i - channels] if i >= channels else 0
            if filter_type == 1:
                row[i] = (row[i] + left) & 0xff
            elif filter_type == 2:
                row[i] = (row[i] + up) & 0xff
            elif filter_type == 3:
                row[i] = (row[i] + ((left + up) // 2)) & 0xff
            elif filter_type == 4:
                row[i] = (row[i] + paeth(left, up, up_left)) & 0xff
            else:
                assert filter_type == 0, f"unsupported PNG filter {filter_type}"
        rows.append(bytes(row))
        prev = row

    xstep = max(1, width // 160)
    ystep = max(1, height // 120)
    total = 0
    white = 0
    dark = 0
    colors = set()
    for y in range(0, height, ystep):
        row = rows[y]
        for x in range(0, width, xstep):
            base = x * channels
            rgb = (row[base], row[base + 1], row[base + 2])
            colors.add(rgb)
            total += 1
            if min(rgb) >= 240:
                white += 1
            if max(rgb) <= 80:
                dark += 1
    return {
        "width": width,
        "height": height,
        "samples": total,
        "uniqueColors": len(colors),
        "whiteFraction": white / total,
        "darkFraction": dark / total,
    }


with open(sys.argv[1], encoding="utf-8") as handle:
    result = json.load(handle)
assert result["ok"], json.dumps(result, indent=2)
assert result["evaluations"][0]["value"] == 42, result["evaluations"]
assert result["evaluations"][1]["value"] == "running", result["evaluations"]

with open(sys.argv[2], encoding="utf-8") as handle:
    game = json.load(handle)
assert game["ok"], json.dumps(game, indent=2)
assert game["state"]["title"] == "Lust Starfall", game["state"]
assert game["evaluations"][0]["value"] == "Lust Starfall", game["evaluations"]
canvas = game["evaluations"][1]["value"]
assert canvas["w"] > 0 and canvas["h"] > 0, canvas
assert canvas["status"].startswith("paused"), canvas
assert "score" in canvas["status"], canvas
console_text = "\n".join(entry.get("text", "") for entry in game.get("console", []))
assert "wasmMemoryBytes" in console_text, game.get("console")
assert "wasmMemoryDeltaBytes" in console_text, game.get("console")
shot = png_stats(sys.argv[10])
# The offscreen checksum proves GPU rasterization; this complementary oracle
# proves the canvas actually reached Chromium's compositor. Default headless
# Linux WebGPU otherwise has a known failure mode in which every oracle passes
# while the visible page remains a blank white canvas.
assert shot["uniqueColors"] >= 8, shot
assert shot["whiteFraction"] < 0.20, shot
assert shot["darkFraction"] > 0.50, shot

with open(sys.argv[3], encoding="utf-8") as handle:
    build = json.load(handle)
assert build["ok"] and not build["diagnostics"], json.dumps(build, indent=2)[:4000]
assert build["release"] is True, build
assert (Path(sys.argv[4]) / "assets" / "tone.wav").is_file()

with open(sys.argv[5], encoding="utf-8") as handle:
    compute = json.load(handle)
assert compute["ok"], json.dumps(compute, indent=2)
with open(sys.argv[6], encoding="utf-8") as handle:
    compute_build = json.load(handle)
assert compute_build["ok"] and not compute_build["diagnostics"], json.dumps(compute_build, indent=2)[:4000]
assert compute_build["release"] is True, compute_build

with open(sys.argv[7], encoding="utf-8") as handle:
    panic = json.load(handle)
assert panic["ok"], json.dumps(panic, indent=2)
assert panic["state"]["status"].startswith("panic:"), panic["state"]
assert "main.lust:1:35" in panic["state"]["status"], panic["state"]
assert "macros: boom-mac" in panic["state"]["status"], panic["state"]
with open(sys.argv[8], encoding="utf-8") as handle:
    template = json.load(handle)
assert template["ok"], json.dumps(template, indent=2)
metrics = template["evaluations"][0]["value"]
assert metrics["w"] > 0 and metrics["h"] > 0, metrics
assert metrics["status"] == "running", metrics
with open(sys.argv[9], encoding="utf-8") as handle:
    template_build = json.load(handle)
assert template_build["ok"] and not template_build["diagnostics"], json.dumps(template_build, indent=2)[:4000]
assert template_build["release"] is True, template_build
print("browser smoke ok (raw + wasm-bindgen FFI, WebGPU template/game/compute/input/panic/reload/compositor oracles)")
PY
