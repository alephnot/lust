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
globalThis.checkVec2 = (p) => {
  console.log("vec2-in", p.x, p.y);
  const sum = p.x + p.y;
  if (typeof p.free === "function") p.free();
  return sum;
};
globalThis.sumBytes = (buf) => {
  let sum = 0;
  for (let i = 0; i < buf.length; i += 1) sum += buf[i];
  console.log("bytes-sum", sum, buf instanceof Uint8Array);
  return sum >>> 0;
};
JS
cat > "$pkg/src/main.lust" <<'LUST'
(defstruct pub Vec2
  (repr C)
  (x f32)
  (y f32))

(defextern notify (js "notify") ((x f32)) unit)
(defextern check-vec2 (js "checkVec2") ((p Vec2)) f32)
(defextern sum-bytes (js "sumBytes") ((buf (ref (vec u8)))) u32)

(defexport js double ((x f32)) f32 (+ x x))
(defexport js make-vec2 ((x f32) (y f32)) Vec2 (make Vec2 (x x) (y y)))
(defexport js scale-vec2 ((p Vec2) (k f32)) Vec2
  (make Vec2 (x (* (field p x) k)) (y (* (field p y) k))))
(defexport js scale-floats ((buf (mutref (vec f32))) (k f32)) unit
  (let ((mut i usize 0))
    (while (< i (len (deref buf)))
      (set! (at (deref buf) i) (* (at (deref buf) i) k))
      (set! i (+ i 1)))))

(defn main () unit
  (println "booted")
  (notify (as 1.5 f32))
  (let ((p Vec2 (make Vec2 (x (as 3.0 f32)) (y (as 4.0 f32)))))
    (println (fmt "vec2-sum {}" (check-vec2 p))))
  (let ((bytes (vec u8) (vector u8 (as 10 u8) (as 20 u8) (as 30 u8))))
    (println (fmt "bytes-ret {}" (sum-bytes (ref bytes))))))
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

mkdir -p "$root/httppkg/src"
cat > "$root/httppkg/lust.toml" <<'TOML'
[package]
name = "lust-http-smoke"
entry = "src/main.lust"

[dependencies]
http = { path = "../../../../std/http.lust" }

[crates]
lust-http-host = { path = "../../../../host/lust-http" }
wasm-bindgen = "=0.2.105"
wasm-bindgen-futures = "=0.4.55"
TOML
cat > "$root/httppkg/src/main.lust" <<'LUST'
(mod http)

(defasync probe-one ((url string) (label string)) unit
  (match (await (http/get-text url))
    ((Ok pair)
      (let ((status i64 (tuple-get pair 0)) (body string (tuple-get pair 1)))
        (println (fmt "{} status={}" label status))
        (println (fmt "{} body={}" label body))))
    ((Err e) (println (fmt "{} error={}" label e)))))

(defasync probe-headers ((url string)) unit
  (match (await (http/get url))
    ((Ok resp)
      (println (fmt "ctype={}" (http/resp-header (ref resp) "content-type")))
      (println (fmt "hstatus={}" (http/resp-status (ref resp))))
      (http/resp-close (ref resp)))
    ((Err e) (println (fmt "headers error={}" e)))))

(defasync boot () unit
  (println "http-wasm boot")
  (await (probe-one (string "./hello.txt") (string "GET")))
  (await (probe-one (string "./missing.txt") (string "MISSING")))
  (await (probe-headers (string "./hello.txt")))
  (println "http-wasm done"))

(defn main () unit
  (cfg-if
    (wasm (spawn-local (boot)))
    (else pass)))
LUST

target/debug/lust build "$pkg" --web -o "$out" --json >/dev/null
target/debug/lust build "$rawpkg" --web -o "$rawout" --json >/dev/null
target/debug/lust build "$root/panicpkg" --web -o "$panicout" --json >/dev/null
target/debug/lust build examples/webgpu_game --web --locked -o "$gameout" --json > "$root/game-build.json"
target/debug/lust build examples/webgpu_compute --web --locked -o "$computeout" --json > "$root/compute-build.json"
game3dout="$root/webgpu_3d_out"
target/debug/lust build examples/webgpu_3d --web -o "$game3dout" --json > "$root/game3d-build.json"
httpout="$root/out-http"
target/debug/lust build "$root/httppkg" --web -o "$httpout" --json > "$root/http-build.json"
target/debug/lust new "$templatepkg" --webgpu --json > "$root/template-new.json"
target/debug/lust build "$templatepkg" --web -o "$templateout" --json > "$root/template-build.json"
cp -R "$out" "$www/bindgen"
cp -R "$rawout" "$www/raw"
cp -R "$panicout" "$www/panic"
cp -R "$gameout" "$www/game"
cp -R "$computeout" "$www/compute"
cp -R "$game3dout" "$www/webgpu3d"
cp -R "$httpout" "$www/http"
printf 'hello-from-loopback' > "$www/http/hello.txt"
cp -R "$templateout" "$www/template"
mkdir -p "$www/nested/assets" target/lust/tools
printf 'reload probe' > "$www/nested/assets/reload.txt"

oracle_bin="target/lust/tools/smoke_oracle"
if [[ ! -x "$oracle_bin" || scripts/smoke_oracle.lust -nt "$oracle_bin" || std/json.lust -nt "$oracle_bin" || target/debug/lust -nt "$oracle_bin" ]]; then
  target/debug/lust build scripts/smoke_oracle.lust -o "$oracle_bin" >/dev/null
fi

server_log="$root/serve.log"
sse_out="$root/sse.out"
sse_pid=""
target/debug/lust serve "$www" --port 0 >"$server_log" 2>&1 &
server_pid=$!
cleanup() {
  if [[ -n "$sse_pid" ]]; then
    kill "$sse_pid" >/dev/null 2>&1 || true
    wait "$sse_pid" >/dev/null 2>&1 || true
  fi
  kill "$server_pid" >/dev/null 2>&1 || true
  wait "$server_pid" >/dev/null 2>&1 || true
}
trap cleanup EXIT

port=""
for _ in $(seq 1 50); do
  if [[ -s "$server_log" ]]; then
    line="$(head -n1 "$server_log")"
    if [[ "$line" =~ http://127\.0\.0\.1:([0-9]+) ]]; then
      port="${BASH_REMATCH[1]}"
      break
    fi
  fi
  sleep 0.1
done
if [[ -z "$port" ]]; then
  echo "browser smoke failed: lust serve did not report a bound port" >&2
  cat "$server_log" >&2
  exit 1
fi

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

: > "$sse_out"
curl -sS -N --max-time 5 "http://127.0.0.1:$port/__lust_reload" >"$sse_out" 2>&1 &
sse_pid=$!
sleep 0.7
touch "$www/nested/assets/reload.txt"
reload_ok=0
for _ in $(seq 1 40); do
  if [[ -f "$sse_out" ]] && grep -q 'data: reload' "$sse_out"; then
    reload_ok=1
    break
  fi
  sleep 0.1
done
kill "$sse_pid" >/dev/null 2>&1 || true
wait "$sse_pid" >/dev/null 2>&1 || true
sse_pid=""
if [[ "$reload_ok" != 1 ]]; then
  echo "browser smoke failed: live reload SSE did not emit 'data: reload'" >&2
  cat "$sse_out" >&2
  exit 1
fi
echo "live reload SSE ok"

run_smoke() {
  local label="$1"
  local out_file="$2"
  shift 2
  local attempt
  for attempt in 1 2; do
    if node scripts/browser_smoke.mjs "$@" > "$out_file" 2> "${out_file}.stderr"; then
      return 0
    fi
    if [[ "$attempt" -eq 1 ]]; then
      echo "browser smoke transient failure on ${label} (attempt 1); retrying once" >&2
      sleep 1
    fi
  done
  echo "browser smoke FAILED on ${label}:" >&2
  if [[ -s "$out_file" ]]; then
    cat "$out_file" >&2
  fi
  if [[ -s "${out_file}.stderr" ]]; then
    echo "--- stderr (${label}) ---" >&2
    tail -n 40 "${out_file}.stderr" >&2
  fi
  return 1
}

run_smoke bindgen "$root/result.json" \
  "http://127.0.0.1:$port/bindgen/index.html" \
  --expect running \
  --expect-console 'notify 1.5' \
  --expect-console 'vec2-in 3 4' \
  --expect-console 'vec2-sum 7' \
  --expect-console 'bytes-sum 60 true' \
  --expect-console 'bytes-ret 60' \
  --require-webgpu \
  --eval 'globalThis.lust.double(21)' \
  --eval 'document.getElementById("lust-status").textContent' \
  --eval '(() => { const v = globalThis.lust.scale_vec2(globalThis.lust.make_vec2(3, 4), 2.5); const out = { x: v.x, y: v.y }; if (typeof v.free === "function") v.free(); const a = new Float32Array([1, 2, 3]); globalThis.lust.scale_floats(a, 2); return { out, floats: Array.from(a) }; })()'

run_smoke raw "$root/raw-result.json" \
  "http://127.0.0.1:$port/raw/index.html" \
  --expect running \
  --expect-console 'raw booted' \
  --require-webgpu

run_smoke panic "$root/panic-result.json" \
  "http://127.0.0.1:$port/panic/index.html" \
  --timeout 10000 \
  --settle 300 \
  --expect-panic \
  --expect-console 'main.lust:1:35' \
  --expect-console 'macros: boom-mac' \
  --allow-console-error

run_smoke game "$root/game-result.json" \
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
  --screenshot "$root/game.png"

run_smoke compute "$root/compute-result.json" \
  "http://127.0.0.1:$port/compute/index.html" \
  --timeout 20000 \
  --settle 500 \
  --expect running \
  --expect-console 'webgpu-compute values 3 5 7 9' \
  --require-webgpu

run_smoke webgpu3d "$root/game3d-result.json" \
  "http://127.0.0.1:$port/webgpu3d/index.html" \
  --timeout 20000 \
  --settle 500 \
  --expect running \
  --expect-console 'webgpu-3d browser ok (8 cubes)' \
  --expect-console 'webgpu-3d audio-pan' \
  --expect-console 'webgpu-3d camera-json' \
  --tap-key ArrowRight \
  --tap-key Space \
  --tap-key KeyC \
  --require-webgpu

run_smoke template "$root/template-result.json" \
  "http://127.0.0.1:$port/template/index.html" \
  --timeout 20000 \
  --settle 500 \
  --expect running \
  --expect-console 'webgpu-template browser checksum' \
  --require-webgpu \
  --eval '({w:document.getElementById("lust-canvas").width,h:document.getElementById("lust-canvas").height,status:document.getElementById("lust-status").textContent})'

run_smoke template-webgl2 "$root/template-webgl2-result.json" \
  "http://127.0.0.1:$port/template/index.html" \
  --timeout 20000 \
  --settle 500 \
  --expect running \
  --expect-console 'webgpu-template browser checksum' \
  --browser-flag --disable-unsafe-webgpu \
  --allow-console-error

run_smoke http "$root/http-result.json" \
  "http://127.0.0.1:$port/http/index.html" \
  --timeout 15000 \
  --expect-console 'http-wasm boot' \
  --expect-console 'GET status=200' \
  --expect-console 'GET body=hello-from-loopback' \
  --expect-console 'MISSING status=404' \
  --expect-console 'ctype=text/plain' \
  --expect-console 'hstatus=200' \
  --expect-console 'http-wasm done'

"$oracle_bin" \
  "$root/result.json" \
  "$root/game-result.json" \
  "$root/game-build.json" \
  "$gameout" \
  "$root/compute-result.json" \
  "$root/compute-build.json" \
  "$root/panic-result.json" \
  "$root/template-result.json" \
  "$root/template-build.json" \
  "$root/game.png"
