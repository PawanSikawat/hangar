#!/usr/bin/env node
// UI smoke check: open each route of a running Hangar in headless Chrome, fail on
// any JavaScript exception or console error, and save a screenshot per route and
// theme. No dependencies: it speaks the DevTools protocol over Node's WebSocket.
//
//   node scripts/ui-smoke.mjs --base http://127.0.0.1:7878 --out /tmp/shots overview items runs
//
// Routes are hash paths without `#/`. Exit status is the number of failing pages.

import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const args = process.argv.slice(2);
const opt = (name, def) => { const i = args.indexOf(`--${name}`); return i >= 0 ? args.splice(i, 2)[1] : def; };
const base = opt("base", "http://127.0.0.1:7878");
const out = opt("out", join(tmpdir(), "hangar-shots"));
const themes = opt("themes", "dark,light").split(",");
const wait = Number(opt("wait", "1500"));
const chrome = opt("chrome", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
const routes = args.length ? args : ["overview"];
mkdirSync(out, { recursive: true });

const port = 9300 + Math.floor(Math.random() * 500);
const proc = spawn(chrome, ["--headless=new", "--disable-gpu", "--hide-scrollbars", `--remote-debugging-port=${port}`, `--user-data-dir=${mkdtempSync(join(tmpdir(), "hangar-chrome-"))}`, "--window-size=1440,1000", "about:blank"], { stdio: "ignore" });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function connect() {
  for (let i = 0; i < 50; i++) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      const page = list.find((t) => t.type === "page");
      if (page) return page.webSocketDebuggerUrl;
    } catch { /* not up yet */ }
    await sleep(100);
  }
  throw new Error("Chrome did not start");
}

const ws = new WebSocket(await connect());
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
await send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 1000, deviceScaleFactor: 1, mobile: false });

let failures = 0;
for (const theme of themes) {
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: theme }] });
  for (const route of routes) {
    problems.length = 0;
    await send("Page.navigate", { url: `${base}/#/${route}` });
    await sleep(wait);
    const shot = await send("Page.captureScreenshot", { format: "png" });
    const file = join(out, `${route.replace(/[/?=&]/g, "_")}-${theme}.png`);
    writeFileSync(file, Buffer.from(shot.result.data, "base64"));
    const skeleton = await send("Runtime.evaluate", { expression: "document.querySelectorAll('#view .skel').length", returnByValue: true });
    if (skeleton.result.result.value > 0) problems.push(`still loading after ${wait} ms (${skeleton.result.result.value} skeleton blocks)`);
    if (problems.length) failures++;
    console.log(`${problems.length ? "✗" : "✓"} ${route} (${theme})${problems.length ? `\n    ${problems.join("\n    ")}` : ""}`);
  }
}
ws.close();
proc.kill();
console.log(`screenshots in ${out}`);
process.exit(failures);
