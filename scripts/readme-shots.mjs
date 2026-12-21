#!/usr/bin/env node
// The README's screenshots (docs/assets/screens/), from a fresh `hangar test` demo home with a
// neutral path and no toasts: the New… dialog, the file it drafts, and a draft in the Inbox.
//
//   cargo build --release && node scripts/readme-shots.mjs [--port 7951]
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, rmSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { launch, sleep } from "./lib/browser.mjs";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const opt = (name, def) => { const i = args.indexOf(`--${name}`); return i >= 0 ? args[i + 1] : def; };
const bin = resolve(opt("bin", join(repo, "target/release/hangar")));
const out = join(repo, "docs/assets/screens");
const port = opt("port", "7951");
const home = "/tmp/hangar-demo";
rmSync(home, { recursive: true, force: true });
mkdirSync(out, { recursive: true });
const base = `http://127.0.0.1:${port}`;
if (await fetch(`${base}/api/meta`).then(() => true, () => false)) throw new Error(`port ${port} is taken`);
const server = spawn(bin, ["test", "--dir", home, "--listen", `127.0.0.1:${port}`, "--no-open"], { stdio: "ignore" });
process.on("exit", () => server.kill());
for (let i = 0; i < 300; i++) { if (await fetch(`${base}/api/meta`).then(() => true, () => false)) break; await sleep(100); }
await sleep(1500);
const link = spawnSync(bin, ["--home", home, "open", "--print"], { encoding: "utf8" }).stdout.trim();
const code = new URL(link).hash.replace(/^#auth=/, "");
const token = (await (await fetch(`${base}/api/session`, { method: "POST", headers: { "content-type": "application/json", "x-hangar": "1" }, body: JSON.stringify({ code }) })).json()).token;
const api = async (path) => (await fetch(`${base}/api${path}`, { headers: { "x-hangar": "1", "x-hangar-token": token } })).json();

const b = await launch({ width: 1280, height: 800 });
await b.open(spawnSync(bin, ["--home", home, "open", "--print"], { encoding: "utf8" }).stdout.trim());
await sleep(1500);
const clean = () => b.eval("document.getElementById('toasts')?.remove(); true");
async function shoot(name) {
  await clean();
  for (const theme of ["light", "dark"]) {
    await b.scheme(theme);
    await sleep(250);
    await clean();
    await b.shot(join(out, `${name}-${theme}.png`));
  }
}

await b.open(`${base}/#/automations`);
await sleep(800);
await b.click("[data-describe]");
await b.until("document.querySelector('.dialog textarea[name=sentence]')");
await b.type("Every Monday at 9, summarise my open pull requests and post a team note.", ".dialog textarea[name=sentence]");
await shoot("new-automation");
await b.click('.dialog [data-act="yes"]');
await b.until("document.querySelector('.dialog')?.textContent.includes('weekly-pr-digest')", 20000);
await sleep(400);
await shoot("new-automation-drafted");
await b.click(".dialog button", "Cancel");

const d = (await api("/drafts?limit=100")).find((x) => /Rename the default queue/.test(x.subject || ""));
await b.open(`${base}/#/inbox/${d.id}`);
await sleep(1200);
await shoot("inbox-draft");
await b.close();
server.kill();
rmSync(home, { recursive: true, force: true });
console.log("done");
