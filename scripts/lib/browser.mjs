// A small headless-Chrome driver over the DevTools protocol, with no
// dependencies (Node 22+ has WebSocket and fetch). Shared by ui-smoke.mjs and
// ui-walk.mjs.
//
//   const b = await launch({ width: 1440, height: 1000 });
//   await b.open("http://127.0.0.1:7878/#/items");
//   await b.click(".row"); await b.key("d"); await b.shot("/tmp/x.png");
//   b.problems  // JS exceptions, console errors and failed requests since the last reset
//   await b.close();

import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export const CHROME = process.env.CHROME || "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

/** Keys the walkthrough presses, as DevTools key events. */
const KEYS = {
  Enter: { key: "Enter", code: "Enter", keyCode: 13, text: "\r" },
  Escape: { key: "Escape", code: "Escape", keyCode: 27 },
  ArrowDown: { key: "ArrowDown", code: "ArrowDown", keyCode: 40 },
  ArrowUp: { key: "ArrowUp", code: "ArrowUp", keyCode: 38 },
};

export async function launch({ width = 1440, height = 1000, chrome = CHROME } = {}) {
  const port = 9300 + Math.floor(Math.random() * 600);
  // CI runners (Ubuntu 24.04) restrict the user namespaces Chrome's sandbox needs.
  const sandbox = process.env.CI ? ["--no-sandbox"] : [];
  const profile = mkdtempSync(join(tmpdir(), "hangar-chrome-"));
  // A throwaway browser never touches the owner's keychain or password store: on macOS, Chrome otherwise
  // asks the keychain for its storage key and shows "Keychain Not Found" on the owner's screen.
  const secrets = ["--use-mock-keychain", "--password-store=basic"];
  const proc = spawn(chrome, ["--headless=new", "--disable-gpu", "--hide-scrollbars", ...secrets, ...sandbox, `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`, "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
  let stderr = "";
  proc.stderr.on("data", (d) => { stderr = (stderr + d).slice(-2000); });
  let exited = null;
  proc.once("exit", (code) => { exited = code; });
  // A walk that dies before it reaches close() (a thrown error, an exit) must not leave its Chrome running: this process's own
  // child, stopped by its handle, never by name.
  process.once("exit", () => { if (exited === null) proc.kill(); });
  let wsUrl;
  // A cold start on a CI runner can take well over the usual second.
  for (let i = 0; i < 300 && !wsUrl && exited === null; i++) {
    try { wsUrl = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((t) => t.type === "page")?.webSocketDebuggerUrl; } catch { /* starting */ }
    if (!wsUrl) await sleep(100);
  }
  if (!wsUrl) { proc.kill(); throw new Error(`Chrome did not start (${chrome}${exited !== null ? `, exited ${exited}` : ", no answer in 30 s"}): ${stderr.trim().split("\n").slice(-5).join(" | ")}`); }
  const ws = new WebSocket(wsUrl);
  await new Promise((r) => ws.addEventListener("open", r, { once: true }));

  let seq = 0;
  const pending = new Map();
  const problems = [];
  ws.addEventListener("message", (e) => {
    const m = JSON.parse(e.data);
    if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); return; }
    if (m.method === "Runtime.exceptionThrown") problems.push(m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text);
    if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") problems.push(m.params.args.map((a) => a.value ?? a.description).join(" "));
    if (m.method === "Log.entryAdded" && m.params.entry.level === "error" && !/favicon/.test(m.params.entry.url || "")) problems.push(`${m.params.entry.text} ${m.params.entry.url || ""}`);
  });
  const send = (method, params = {}) => new Promise((resolve) => { const id = ++seq; pending.set(id, resolve); ws.send(JSON.stringify({ id, method, params })); });
  await send("Runtime.enable");
  await send("Log.enable");
  await send("Page.enable");

  const b = {
    problems,
    send,
    async size(w, h = height) { await send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: false }); },
    async scheme(theme) { await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: theme }] }); },
    /** Evaluate an expression in the page (promises are awaited) and return its value. */
    async eval(expression) {
      const r = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
      if (r.result?.exceptionDetails) throw new Error(`eval failed: ${r.result.exceptionDetails.exception?.description || expression}`);
      return r.result?.result?.value;
    },
    /** Wait until `expression` is truthy; throws after `ms`. */
    async until(expression, ms = 15000) {
      const end = Date.now() + ms;
      while (Date.now() < end) { if (await b.eval(expression).catch(() => false)) return; await sleep(80); }
      throw new Error(`timed out waiting for ${expression}`);
    },
    /** Navigate and wait for the page to settle (no skeletons left). */
    async open(url) {
      await send("Page.navigate", { url });
      await b.until("document.readyState === 'complete'");
      await b.settle();
    },
    async settle(ms = 250) {
      await b.until("!document.querySelector('#view .skel')").catch(() => {});
      await sleep(ms);
    },
    /** Click the first element matching `selector` (optionally whose text includes `text`). */
    async click(selector, text = "") {
      const ok = await b.eval(`(() => { const el = [...document.querySelectorAll(${JSON.stringify(selector)})].find((e) => e.textContent.includes(${JSON.stringify(text)})); if (!el) return false; el.scrollIntoView({ block: "center" }); el.click(); return true; })()`);
      if (!ok) throw new Error(`nothing to click: ${selector}${text ? ` containing "${text}"` : ""}`);
      await b.settle();
    },
    /** Hold a key down: one press, then `repeats` auto-repeats, then release (what a held key sends). */
    async hold(k, repeats = 5, modifiers = 0) {
      const d = KEYS[k] || { key: k, code: `Key${k.toUpperCase()}`, text: k };
      const ev = (type, extra = {}) => send("Input.dispatchKeyEvent", { type, modifiers, ...d, windowsVirtualKeyCode: d.keyCode, ...extra });
      await ev("keyDown");
      for (let i = 0; i < repeats; i++) await ev("keyDown", { autoRepeat: true });
      await ev("keyUp");
      await b.settle();
    },
    /** Press a key (a single character or a name in KEYS), with optional modifiers (4 = meta). */
    async key(k, modifiers = 0) {
      const d = KEYS[k] || { key: k, code: `Key${k.toUpperCase()}`, text: k };
      await send("Input.dispatchKeyEvent", { type: "keyDown", modifiers, ...d, windowsVirtualKeyCode: d.keyCode });
      await send("Input.dispatchKeyEvent", { type: "keyUp", modifiers, ...d, windowsVirtualKeyCode: d.keyCode });
      await b.settle();
    },
    /** Type text into the focused element, or into `selector` after focusing it. */
    async type(text, selector = "") {
      if (selector) await b.eval(`document.querySelector(${JSON.stringify(selector)}).focus()`);
      await send("Input.insertText", { text });
      await b.settle(150);
    },
    async shot(file, { full = false } = {}) {
      const r = await send("Page.captureScreenshot", { format: "png", captureBeyondViewport: full });
      writeFileSync(file, Buffer.from(r.result.data, "base64"));
    },
    // Stop Chrome, then remove its throwaway profile.
    async close() {
      ws.close();
      if (exited === null) await new Promise((done) => { proc.once("exit", done); proc.kill(); });
      // Chrome's helpers may still be writing for a moment: retry, and never fail the run over it.
      try { rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }); } catch { /* left in the temp folder */ }
    },
  };
  await b.size(width, height);
  return b;
}
