// Render every page × state × theme of the mockups to shots/, and write
// shots/manifest.json for the viewer. Split pages are also rendered 1000 px wide.
//
// usage: node render.mjs [--views a,b] [--themes dark,light] [--port 9351]
// Needs Node 22+ and Google Chrome. Serves this folder itself (ES modules do
// not load from file://). Exits non-zero when a page throws or logs an error.
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { readFile, writeFile, mkdir, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import path from "node:path";

const here = path.dirname(fileURLToPath(import.meta.url));
const arg = (k, d) => { const i = process.argv.indexOf(k); return i > 0 ? process.argv[i + 1] : d; };
const only = arg("--views", "") ? arg("--views", "").split(",") : null;
const themes = arg("--themes", "dark,light").split(",");
const cdpPort = Number(arg("--port", "9351"));
const CHROME = process.env.CHROME || "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---- a static server for this folder ----
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".png": "image/png", ".json": "application/json" };
const server = createServer(async (req, res) => {
  const p = path.join(here, decodeURIComponent(new URL(req.url, "http://x").pathname));
  if (!p.startsWith(here)) { res.writeHead(403).end(); return; }
  try { res.writeHead(200, { "content-type": TYPES[path.extname(p)] || "application/octet-stream" }).end(await readFile(p)); } catch { res.writeHead(404).end(); }
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const base = `http://127.0.0.1:${server.address().port}`;

// ---- Chrome over the DevTools protocol ----
const profile = path.join(tmpdir(), `hangar-mock-${cdpPort}-${Date.now()}`);
const chrome = spawn(CHROME, ["--headless=new", `--remote-debugging-port=${cdpPort}`, "--disable-gpu", "--no-first-run", "--hide-scrollbars", `--user-data-dir=${profile}`, "about:blank"], { stdio: "ignore" });
let ver;
for (let i = 0; i < 80 && !ver; i++) { try { ver = await (await fetch(`http://127.0.0.1:${cdpPort}/json/version`)).json(); } catch { await sleep(150); } }
const ws = new WebSocket(ver.webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener("open", r));
let seq = 0;
const pending = new Map();
let problems = [];
ws.addEventListener("message", (m) => {
  const d = JSON.parse(m.data);
  if (d.id && pending.has(d.id)) { pending.get(d.id)(d); pending.delete(d.id); return; }
  if (d.method === "Runtime.exceptionThrown") problems.push(d.params.exceptionDetails?.exception?.description || d.params.exceptionDetails?.text);
  if (d.method === "Runtime.consoleAPICalled" && d.params.type === "error") problems.push(d.params.args.map((a) => a.value ?? a.description).join(" "));
  if (d.method === "Log.entryAdded" && d.params.entry.level === "error") problems.push(`${d.params.entry.text} ${d.params.entry.url || ""}`);
});
const send = (method, params = {}, sessionId) => new Promise((res) => { const id = ++seq; pending.set(id, res); ws.send(JSON.stringify({ id, method, params, sessionId })); });
const { result: { targetId } } = await send("Target.createTarget", { url: "about:blank" });
const { result: { sessionId } } = await send("Target.attachToTarget", { targetId, flatten: true });
const s = (m, p) => send(m, p, sessionId);
await s("Page.enable"); await s("Runtime.enable"); await s("Log.enable");
const evalJs = async (e) => (await s("Runtime.evaluate", { expression: e, returnByValue: true, awaitPromise: true })).result?.result?.value;
async function open(url) {
  await s("Page.navigate", { url });
  for (let i = 0; i < 100; i++) { if (await evalJs("document.documentElement.dataset.ready === '1' || document.readyState === 'complete' && !document.getElementById('view')")) break; await sleep(50); }
  await evalJs("document.fonts.ready.then(() => true)");
  await sleep(120);
}

// ---- the page list, from the registry itself ----
await s("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 2, mobile: false });
await open(`${base}/index.html`);
const pages = JSON.parse(await evalJs(`import('./mock.js').then((m) => m.loadViews()).then((V) => JSON.stringify(Object.values(V).map((p) => ({ name: p.name, states: Object.entries(p.states).map(([k, st]) => ({ key: k, shape: st.shape || p.shape || 'split', tall: !!st.tall, narrow: !!st.narrow })) }))))`));
problems = [];

await mkdir(path.join(here, "shots"), { recursive: true });
const manifest = {};
const failures = [];
let n = 0;
for (const pg of pages.filter((p) => !only || only.includes(p.name))) {
  for (const st of pg.states) {
    for (const theme of themes) {
      for (const w of st.shape === "split" || st.narrow ? [1440, 1000] : [1440]) {
        await s("Emulation.setDeviceMetricsOverride", { width: w, height: 900, deviceScaleFactor: 2, mobile: false });
        problems = [];
        await open(`${base}/index.html?${new URLSearchParams({ view: pg.name, state: st.key, theme })}`);
        if (st.tall) {
          // Long reference pages: grow the window to the content so one shot holds it all.
          const h = await evalJs("(() => { const d = document.querySelector('#view .detail'); return d.scrollHeight - d.clientHeight + window.innerHeight; })()");
          await s("Emulation.setDeviceMetricsOverride", { width: w, height: Math.min(h, 8000), deviceScaleFactor: 2, mobile: false });
          await sleep(150);
        }
        const file = `${pg.name}-${st.key}-${theme}${w === 1440 ? "" : `-${w}`}.png`;
        const { result } = await s("Page.captureScreenshot", { format: "png" });
        await writeFile(path.join(here, "shots", file), Buffer.from(result.data, "base64"));
        ((manifest[pg.name] ??= {})[st.key] ??= {})[theme] ??= {};
        manifest[pg.name][st.key][theme][w === 1440 ? "wide" : "narrow"] = `shots/${file}`;
        if (problems.length) failures.push(`${file}: ${problems.join(" | ")}`);
        n++;
      }
    }
  }
}
// Keep entries for pages not rendered this time.
try {
  const old = JSON.parse(await readFile(path.join(here, "shots", "manifest.json"), "utf8"));
  for (const [k, x] of Object.entries(old)) if (!manifest[k] && pages.some((p) => p.name === k)) manifest[k] = x;
} catch { /* first render */ }
const ordered = Object.fromEntries(pages.filter((p) => manifest[p.name]).map((p) => [p.name, manifest[p.name]]));
await writeFile(path.join(here, "shots", "manifest.json"), JSON.stringify(ordered, null, 1));
const files = (await readdir(path.join(here, "shots"))).filter((f) => f.endsWith(".png"));
console.log(`rendered ${n} screenshots (${files.length} in shots/)`);
if (failures.length) console.log(`problems:\n  ${failures.join("\n  ")}`);
// Stop Chrome, then remove its throwaway profile.
await new Promise((done) => { chrome.once("exit", done); chrome.kill(); });
await rm(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }).catch(() => {});
server.close();
process.exit(failures.length ? 1 : 0);
