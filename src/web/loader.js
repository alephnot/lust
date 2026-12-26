// Lust browser runtime — shared loader. Generated per bundle by
// `lust build --web`; __LUST_*__ tokens are substituted at emit time.
//
// Host contract (installed before any wasm code runs):
//   lust_log(text, stderr, newline)  buffered console output
//   lust_now(epoch)                  Date.now() / performance.now()
//   lust_panic(text)                 panic payload with file.rs:line:col
//
// The .lustmap.json source map (when present) remaps panic locations back
// to Lust coordinates, including macro expansion stacks.

const LUST_WASM_URL = "__LUST_WASM_URL__";
const LUST_GLUE_URL = "__LUST_GLUE_URL__";
const LUST_MAP_URL = "__LUST_MAP_URL__";
const LUST_STEM = "__LUST_STEM__";

const status = document.getElementById("lust-status");
const decoder = new TextDecoder();
let memory = null;
let sourceMap = null;

function setStatus(text) {
  if (status) status.textContent = text;
}

// Print output may split across host calls; newline-terminated fragments
// flush immediately, partial fragments buffer per stream.
const pending = { stdout: "", stderr: "" };
function emitLog(text, isStderr, newline) {
  const key = isStderr ? "stderr" : "stdout";
  pending[key] += text;
  if (newline) {
    const line = pending[key];
    pending[key] = "";
    if (isStderr) {
      console.error(line.endsWith("\n") ? line.slice(0, -1) : line);
    } else {
      console.log(line.endsWith("\n") ? line.slice(0, -1) : line);
    }
  }
}

async function loadSourceMap() {
  if (sourceMap !== null) return sourceMap;
  try {
    const resp = await fetch(LUST_MAP_URL);
    sourceMap = resp.ok ? await resp.json() : false;
  } catch {
    sourceMap = false;
  }
  return sourceMap;
}

// Mirror of Rust remap_trace_text's lookup_segment: narrowest covering
// segment, else the same-line segment nearest the column.
function lookupSegment(segs, line, col) {
  let best = null;
  let bestSpan = Infinity;
  for (const seg of segs) {
    const sl = seg.rustLine || 0;
    const el = seg.rustEndLine || sl;
    if (line < sl || line > el) continue;
    const sc = seg.rustColumn || 0;
    const ec = seg.rustEndColumn ?? Number.MAX_SAFE_INTEGER;
    if (line === sl && col < sc) continue;
    if (line === el && col > ec) continue;
    const span = (seg.rustEnd ?? seg.rustStart ?? 0) - (seg.rustStart ?? 0);
    if (span < bestSpan) {
      bestSpan = span;
      best = seg;
    }
  }
  if (best) return best;
  let lineBest = null;
  let lineDist = Infinity;
  for (const seg of segs) {
    if ((seg.rustLine || 0) !== line) continue;
    const dist = Math.abs((seg.rustColumn || 0) - col);
    if (dist < lineDist) {
      lineDist = dist;
      lineBest = seg;
    }
  }
  return lineBest;
}

function remapRustLocation(text) {
  const match = text.match(/([^\s:]+\.rs):(\d+):(\d+)/);
  if (!match || !sourceMap) return null;
  const [, rustFile, lineStr, colStr] = match;
  const line = Number(lineStr);
  const col = Number(colStr);
  const base = rustFile.split("/").pop();
  const files = sourceMap.rustFiles || {};
  for (const [rustName, entry] of Object.entries(files)) {
    const rustBase = rustName.split("/").pop();
    if (rustName !== rustFile && rustBase !== base && !rustFile.endsWith(rustName)) {
      continue;
    }
    const best = lookupSegment(entry.segments || [], line, col);
    if (best) {
      return {
        seg: best,
        rustLocation: `${rustFile}:${lineStr}:${colStr}`,
      };
    }
  }
  return null;
}

function describeMapped(seg) {
  const stack = seg.expansionStack || [];
  const macros = stack.map((c) => c.macro).filter(Boolean).join(" > ");
  return (
    `${seg.lustFile}:${seg.lustLine}:${seg.lustColumn}` +
    (macros ? ` (macros: ${macros})` : "")
  );
}

function reportPanic(text) {
  const mapped = remapRustLocation(text);
  if (mapped) {
    const where = describeMapped(mapped.seg);
    console.error(
      `[lust panic] ${where}\n  rust: ${mapped.rustLocation}\n  ${text}`
    );
    setStatus(`panic: ${where}`);
  } else {
    console.error("[lust panic]", text);
    const first = String(text).split("\n")[0];
    setStatus(`panic: ${first}`);
  }
}

function reportBootError(err) {
  console.error("[lust] boot failed:", err);
  setStatus(`error: ${err && err.message ? err.message : err}`);
}

// Installed before wasm instantiation in every ABI mode.
function installHostGlobals() {
  globalThis.lust_log = (text, stderr, newline) => {
    emitLog(String(text), Boolean(stderr), Boolean(newline));
  };
  globalThis.lust_now = (epoch) =>
    epoch ? Date.now() : performance.now();
  globalThis.lust_panic = (text) => {
    reportPanic(String(text));
  };
}

installHostGlobals();

async function boot() {
  // The map is small and needed synchronously inside the panic hook, so it
  // is fetched up front rather than lazily.
  await loadSourceMap();
  /*__LUST_BOOT__*/
}

boot().catch((err) => {
  reportBootError(err);
  // Preserve the failure as an unhandled rejection so devtools and
  // automation still observe the original error.
  setTimeout(() => {
    throw err;
  }, 0);
});

// Live reload only under `lust serve`. A tiny probe distinguishes that dev
// server from an arbitrary localhost/static host, so production deployments
// and unrelated localhost servers never open reload traffic.
async function connectLiveReload() {
  if (typeof EventSource === "undefined") return;
  try {
    const probe = await fetch("/__lust_reload_probe", { cache: "no-store" });
    if (!probe.ok || (await probe.text()).trim() !== "lust-serve") return;
    const es = new EventSource("/__lust_reload");
    es.onmessage = (ev) => {
      if (ev.data === "reload") location.reload();
    };
  } catch {
    // SSE is best-effort dev convenience only.
  }
}
connectLiveReload();
