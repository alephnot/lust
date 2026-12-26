// wasm-bindgen ABI boot: the generated glue module ({stem}.js) imports the
// globalThis.lust_* host functions installed above, fetches and instantiates
// {stem}_bg.wasm itself, and exposes lust_start as a JS export.

const module = await import(LUST_GLUE_URL);
// default() runs wasm-bindgen's init: it fetches {stem}_bg.wasm relative to
// the glue module URL and resolves every import.
await module.default();
// Expose the module namespace for js defexport consumers and tooling.
globalThis.lust = module;
if (typeof module.lust_start !== "function") {
  throw new Error(
    "[lust] wasm-bindgen module does not export lust_start — was it built for the browser target?"
  );
}
module.lust_start();
setStatus("running");
