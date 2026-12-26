// wasm-bindgen ABI boot: the generated glue module ({stem}.js) imports the
// globalThis.lust_* host functions installed above, fetches and instantiates
// {stem}_bg.wasm itself, and exposes lust_start as a JS export.

const module = await import(LUST_GLUE_URL);
// default() runs wasm-bindgen's init. Passing the wasm URL explicitly is both
// required (undefined input never starts a fetch) and non-deprecated in modern
// wasm-bindgen glue, which expects a single { module_or_path } object.
await module.default({
  module_or_path: new URL(LUST_WASM_URL, import.meta.url),
});
// Expose the module namespace for js defexport consumers and tooling.
globalThis.lust = module;
if (typeof module.lust_start !== "function") {
  throw new Error(
    "[lust] wasm-bindgen module does not export lust_start — was it built for the browser target?"
  );
}
module.lust_start();
setStatus("running");
