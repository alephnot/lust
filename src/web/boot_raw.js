// Raw ABI boot: instantiate the cdylib wasm directly against the
// `env.lust_*` host imports installed above.

async function instantiateRaw() {
  // Streaming first (it also enforces the application/wasm MIME type when
  // served by a real HTTP server); fall back to a buffered instantiate for
  // static file hosts and file:// URLs.
  try {
    const streaming = await WebAssembly.instantiateStreaming(
      fetch(LUST_WASM_URL),
      { env: {
          lust_log: (ptr, len, stderr, newline) => {
            globalThis.lust_log(
              decoder.decode(new Uint8Array(memory.buffer, ptr, len)),
              stderr,
              newline
            );
          },
          lust_now: (epoch) => globalThis.lust_now(epoch),
          lust_panic: (ptr, len) => {
            globalThis.lust_panic(
              decoder.decode(new Uint8Array(memory.buffer, ptr, len))
            );
          },
        } },
    );
    return streaming.instance;
  } catch (streamErr) {
    const resp = await fetch(LUST_WASM_URL);
    if (!resp.ok) {
      throw new Error(`failed to fetch ${LUST_WASM_URL}: HTTP ${resp.status}`);
    }
    globalThis.__lustServeHint =
      resp.headers.get("x-lust-serve") === "1";
    const bytes = await resp.arrayBuffer();
    const { instance } = await WebAssembly.instantiate(bytes, {
      env: {
        lust_log: (ptr, len, stderr, newline) => {
          globalThis.lust_log(
            decoder.decode(new Uint8Array(memory.buffer, ptr, len)),
            stderr,
            newline
          );
        },
        lust_now: (epoch) => globalThis.lust_now(epoch),
        lust_panic: (ptr, len) => {
          globalThis.lust_panic(
            decoder.decode(new Uint8Array(memory.buffer, ptr, len))
          );
        },
      },
    });
    return instance;
  }
}

const instance = await instantiateRaw();
// Memory must be visible to the host imports before the entry point runs;
// the Memory object identity is stable across growth, only .buffer changes.
memory = instance.exports.memory;
if (typeof instance.exports.lust_start !== "function") {
  throw new Error(
    "[lust] wasm module does not export lust_start — was it built for the browser target?"
  );
}
instance.exports.lust_start();
setStatus("running");
