#!/usr/bin/env node
// Headless Chromium smoke harness for Lust web bundles. Zero npm deps: it
// speaks CDP over Node's built-in WebSocket and reports console output,
// exceptions, WebGPU availability, the #lust-status element, optional JS
// evaluations, and an optional screenshot as machine-readable JSON.

import { spawn } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import process from "node:process";

function usage() {
  console.error(`usage: node scripts/browser_smoke.mjs URL [options]

options:
  --timeout MS          readiness timeout (default 15000)
  --settle MS           quiet period after readiness (default 350)
  --expect TEXT         required substring in #lust-status (default: none)
  --eval EXPR           evaluate EXPR after readiness (repeatable)
  --expect-console TXT  require a console entry containing TXT (repeatable)
  --tap-key CODE        dispatch keyDown/keyUp for CODE after readiness (repeatable)
  --require-webgpu      require navigator.gpu plus a non-null adapter
  --preload FILE        evaluate FILE before any page script (repeatable)
  --screenshot FILE     write a PNG screenshot after evaluations
  --browser PATH        Chromium/Chrome executable (default: chromium)
  --browser-flag FLAG   extra Chromium flag (repeatable)
  --allow-console-error do not fail on console.error/exception entries
  --expect-panic       require a panic: status instead of treating it as failure
`);
}

function parseArgs(argv) {
  const opts = {
    timeout: 15000,
    settle: 350,
    expect: null,
    evals: [],
    expectConsole: [],
    tapKeys: [],
    requireWebgpu: false,
    preloads: [],
    screenshot: null,
    browser: process.env.LUST_CHROME || process.env.CHROME || "chromium",
    browserFlags: [],
    allowConsoleError: false,
    expectPanic: false,
    url: null,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const take = () => {
      i += 1;
      if (i >= argv.length) throw new Error(`${arg} requires a value`);
      return argv[i];
    };
    if (arg === "--help" || arg === "-h") {
      usage();
      process.exit(0);
    } else if (arg === "--timeout") opts.timeout = Number(take());
    else if (arg === "--settle") opts.settle = Number(take());
    else if (arg === "--expect") opts.expect = take();
    else if (arg === "--eval") opts.evals.push(take());
    else if (arg === "--expect-console") opts.expectConsole.push(take());
    else if (arg === "--tap-key") opts.tapKeys.push(take());
    else if (arg === "--require-webgpu") opts.requireWebgpu = true;
    else if (arg === "--preload") opts.preloads.push(take());
    else if (arg === "--screenshot") opts.screenshot = take();
    else if (arg === "--browser") opts.browser = take();
    else if (arg === "--browser-flag") opts.browserFlags.push(take());
    else if (arg === "--allow-console-error") opts.allowConsoleError = true;
    else if (arg === "--expect-panic") opts.expectPanic = true;
    else if (arg.startsWith("--")) throw new Error(`unknown option ${arg}`);
    else if (opts.url) throw new Error(`unexpected extra URL ${arg}`);
    else opts.url = arg;
  }
  if (!opts.url) throw new Error("missing URL");
  if (!Number.isFinite(opts.timeout) || opts.timeout <= 0) throw new Error("invalid --timeout");
  if (!Number.isFinite(opts.settle) || opts.settle < 0) throw new Error("invalid --settle");
  return opts;
}

class Cdp {
  constructor(wsUrl) {
    this.wsUrl = wsUrl;
    this.nextId = 1;
    this.pending = new Map();
    this.listeners = [];
  }

  async open() {
    this.ws = new WebSocket(this.wsUrl);
    this.ws.addEventListener("message", (event) => {
      const msg = JSON.parse(event.data);
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(`${msg.error.message} (${msg.error.code})`));
        else resolve(msg.result || {});
      } else if (msg.method) {
        for (const listener of this.listeners) listener(msg);
      }
    });
    await new Promise((resolve, reject) => {
      this.ws.addEventListener("open", resolve, { once: true });
      this.ws.addEventListener("error", () => reject(new Error("CDP WebSocket failed")), { once: true });
    });
  }

  onEvent(listener) {
    this.listeners.push(listener);
  }

  send(method, params = {}, sessionId = undefined) {
    const id = this.nextId;
    this.nextId += 1;
    const payload = { id, method, params };
    if (sessionId) payload.sessionId = sessionId;
    this.ws.send(JSON.stringify(payload));
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
    });
  }

  close() {
    try { this.ws?.close(); } catch { /* best effort */ }
  }
}

function keyNameForCode(code) {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3).toLowerCase();
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (code === "Space") return " ";
  return code;
}

function chromeArgs(profile, extra) {
  const disableWebgpu = extra.includes("--disable-unsafe-webgpu");
  return [
    "--headless=new",
    "--no-sandbox",
    "--disable-dev-shm-usage",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "--metrics-recording-only",
    "--mute-audio",
    "--no-first-run",
    "--remote-debugging-port=0",
    `--user-data-dir=${profile}`,
    // Software WebGPU/WebGL for CI. These flags opt in to SwiftShader only
    // for this throwaway Chromium profile and trusted local test pages.
    ...(disableWebgpu ? [] : ["--enable-unsafe-webgpu"]),
    "--enable-unsafe-swiftshader",
    "--use-angle=swiftshader",
    // SwiftShader must back both ANGLE/WebGL and Dawn/Vulkan in headless CI.
    // Without these two additive flags Linux Chromium can render offscreen
    // successfully while the WebGPU canvas instance is dropped before it ever
    // reaches the compositor (producing a blank white screenshot).
    "--use-vulkan=swiftshader",
    "--enable-features=Vulkan",
    "--ignore-gpu-blocklist",
    "--disable-gpu-sandbox",
    ...extra,
    "about:blank",
  ];
}

async function waitForDevtools(proc, stderrChunks, timeoutMs = 8000) {
  const started = Date.now();
  while (Date.now() - started < timeoutMs) {
    const text = stderrChunks.join("");
    const match = text.match(/DevTools listening on (ws:\/\/[^\s]+)/);
    if (match) return match[1];
    if (proc.exitCode !== null) throw new Error(`browser exited early with code ${proc.exitCode}`);
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error("timed out waiting for Chromium DevTools endpoint");
}

function cdpValue(arg) {
  if (!arg) return "undefined";
  if (Object.prototype.hasOwnProperty.call(arg, "value")) return String(arg.value);
  if (arg.description) return String(arg.description);
  if (arg.unserializableValue) return String(arg.unserializableValue);
  return String(arg.type);
}

async function evaluate(cdp, sessionId, expression) {
  const result = await cdp.send("Runtime.evaluate", {
    expression,
    returnByValue: true,
    awaitPromise: true,
  }, sessionId);
  if (result.exceptionDetails) {
    return {
      ok: false,
      error: result.exceptionDetails.exception?.description
        || result.exceptionDetails.text
        || "evaluation failed",
    };
  }
  return { ok: true, value: result.result?.value };
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const profile = await mkdtemp(path.join(tmpdir(), "lust-browser-smoke-"));
  const stderrChunks = [];
  const browser = spawn(opts.browser, chromeArgs(profile, opts.browserFlags), {
    stdio: ["ignore", "ignore", "pipe"],
  });
  browser.stderr.on("data", (chunk) => stderrChunks.push(String(chunk)));

  let cdp = null;
  let targetId = null;
  const events = { console: [], exceptions: [], log: [] };
  try {
    const wsUrl = await waitForDevtools(browser, stderrChunks);
    cdp = new Cdp(wsUrl);
    await cdp.open();
    ({ targetId } = await cdp.send("Target.createTarget", { url: "about:blank" }));
    const { sessionId } = await cdp.send("Target.attachToTarget", { targetId, flatten: true });

    cdp.onEvent((msg) => {
      if (msg.sessionId !== sessionId) return;
      if (msg.method === "Runtime.consoleAPICalled") {
        const p = msg.params || {};
        events.console.push({
          type: p.type || "log",
          text: (p.args || []).map(cdpValue).join(" "),
        });
      } else if (msg.method === "Runtime.exceptionThrown") {
        const details = msg.params?.exceptionDetails || {};
        events.exceptions.push(
          details.exception?.description || details.text || "uncaught exception",
        );
      } else if (msg.method === "Log.entryAdded") {
        const entry = msg.params?.entry || {};
        events.log.push({
          level: entry.level || "info",
          source: entry.source || "unknown",
          text: entry.text || "",
        });
      }
    });

    await cdp.send("Runtime.enable", {}, sessionId);
    await cdp.send("Page.enable", {}, sessionId);
    await cdp.send("Log.enable", {}, sessionId);
    for (const preload of opts.preloads) {
      const source = await import("node:fs/promises").then((fs) => fs.readFile(preload, "utf8"));
      await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source }, sessionId);
    }
    await cdp.send("Page.navigate", { url: opts.url }, sessionId);

    const stateExpression = `({
      href: location.href,
      readyState: document.readyState,
      status: document.getElementById("lust-status")?.textContent ?? null,
      title: document.title
    })`;
    const started = Date.now();
    let state = null;
    let ready = false;
    while (Date.now() - started < opts.timeout) {
      const result = await evaluate(cdp, sessionId, stateExpression);
      if (result.ok) {
        state = result.value;
        const status = state?.status || "";
        const booted = status && !/^loading\b/.test(status);
        ready = opts.expect ? status.includes(opts.expect) : Boolean(booted);
        if (ready) break;
      }
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    if (opts.settle > 0) await new Promise((resolve) => setTimeout(resolve, opts.settle));
    for (const code of opts.tapKeys) {
      const key = keyNameForCode(code);
      for (const type of ["keyDown", "keyUp"]) {
        await cdp.send("Input.dispatchKeyEvent", { type, code, key }, sessionId);
      }
      // Give the next rAF tick a chance to observe the edge-triggered input.
      await new Promise((resolve) => setTimeout(resolve, 150));
    }
    // `--expect running` only proves wasm instantiation returned; async boot
    // (GPU adapter/device requests, offscreen render, readback, key-triggered
    // output) keeps running afterwards. Poll for the expected console lines
    // instead of sampling once after --settle so slow SwiftShader startups do
    // not flake the smoke.
    const consoleDeadline = Date.now() + opts.timeout;
    while (
      opts.expectConsole.length > 0 &&
      Date.now() < consoleDeadline &&
      opts.expectConsole.some(
        (needle) => !events.console.some((entry) => entry.text.includes(needle)),
      )
    ) {
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    const finalState = await evaluate(cdp, sessionId, stateExpression);
    if (finalState.ok) state = finalState.value;

    const evaluations = [];
    for (const expression of opts.evals) {
      evaluations.push({ expression, ...(await evaluate(cdp, sessionId, expression)) });
    }

    const gpuProbe = await evaluate(cdp, sessionId, `(async () => {
      const out = { api: typeof navigator.gpu, adapter: false, webgl2: false, error: null };
      try {
        if (navigator.gpu) out.adapter = Boolean(await navigator.gpu.requestAdapter());
        out.webgl2 = Boolean(document.createElement("canvas").getContext("webgl2"));
      } catch (error) { out.error = String(error); }
      return out;
    })()`);

    let screenshotWritten = false;
    if (opts.screenshot) {
      const shot = await cdp.send("Page.captureScreenshot", { format: "png" }, sessionId);
      await writeFile(opts.screenshot, Buffer.from(shot.data || "", "base64"));
      screenshotWritten = true;
    }

    const consoleErrors = events.console.filter((entry) => entry.type === "error");
    const logErrors = events.log.filter((entry) => entry.level === "error");
    const status = state?.status || null;
    const statusFailed = typeof status === "string"
      && (opts.expectPanic ? !status.startsWith("panic:") : /^(error|panic):/.test(status));
    const missingConsole = opts.expectConsole.filter((needle) =>
      !events.console.some((entry) => entry.text.includes(needle)),
    );
    const webgpuMissing = opts.requireWebgpu
      && !(gpuProbe.ok && gpuProbe.value?.api === "object" && gpuProbe.value?.adapter === true);
    const ok = ready
      && !statusFailed
      && missingConsole.length === 0
      && !webgpuMissing
      && (opts.allowConsoleError || (events.exceptions.length === 0 && consoleErrors.length === 0))
      && evaluations.every((entry) => entry.ok);

    console.log(JSON.stringify({
      ok,
      ready,
      url: opts.url,
      state,
      gpu: gpuProbe.ok ? gpuProbe.value : { error: gpuProbe.error },
      evaluations,
      missingConsole,
      webgpuMissing,
      console: events.console,
      exceptions: events.exceptions,
      browserLogErrors: logErrors,
      screenshot: screenshotWritten ? path.resolve(opts.screenshot) : null,
    }, null, 2));
    process.exitCode = ok ? 0 : 1;
  } catch (error) {
    console.log(JSON.stringify({
      ok: false,
      error: String(error && error.message ? error.message : error),
      console: events.console,
      exceptions: events.exceptions,
      chromiumStderrTail: stderrChunks.join("").split("\n").slice(-20).join("\n"),
    }, null, 2));
    process.exitCode = 1;
  } finally {
    if (cdp) {
      try {
        if (targetId) await cdp.send("Target.closeTarget", { targetId });
      } catch { /* best effort */ }
      cdp.close();
    }
    if (browser.exitCode === null) {
      const exited = new Promise((resolve) => browser.once("exit", resolve));
      browser.kill("SIGKILL");
      await Promise.race([exited, new Promise((resolve) => setTimeout(resolve, 1500))]);
    }
    try {
      await rm(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
    } catch { /* best effort cleanup of Chromium profile */ }
  }
}

await main();
