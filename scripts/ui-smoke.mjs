#!/usr/bin/env node
// UI smoke check: open each route of a running Hangar in headless Chrome, fail on
// any JavaScript exception or console error, and save a screenshot per route and
// theme.
//
//   node scripts/ui-smoke.mjs --auth "$(hangar open --print)" --out /tmp/shots overview items runs
//
// `--auth` is the one-time link from `hangar open --print`: the browser signs in
// with it first (every page needs a session). Its address is the base.
// Routes are hash paths without `#/`. Exit status is the number of failing pages.
// For a scripted walk through every state, see ui-walk.mjs.

import { mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { launch } from "./lib/browser.mjs";

const args = process.argv.slice(2);
const opt = (name, def) => { const i = args.indexOf(`--${name}`); return i >= 0 ? args.splice(i, 2)[1] : def; };
const auth = opt("auth", "");
const base = auth ? new URL(auth).origin : opt("base", "http://127.0.0.1:7878");
const out = opt("out", join(tmpdir(), "hangar-shots"));
const themes = opt("themes", "dark,light").split(",");
const routes = args.length ? args : ["overview"];
mkdirSync(out, { recursive: true });

const b = await launch({ width: 1440, height: 1000 });
let failures = 0;
if (auth) await b.open(auth);
for (const theme of themes) {
  await b.scheme(theme);
  for (const route of routes) {
    b.problems.length = 0;
    await b.open(`${base}/#/${route}`);
    await b.shot(join(out, `${route.replace(/[/?=&]/g, "_")}-${theme}.png`));
    const skeletons = await b.eval("document.querySelectorAll('#view .skel').length");
    if (skeletons > 0) b.problems.push(`still loading (${skeletons} skeleton blocks)`);
    if (b.problems.length) failures++;
    console.log(`${b.problems.length ? "✗" : "✓"} ${route} (${theme})${b.problems.length ? `\n    ${b.problems.join("\n    ")}` : ""}`);
  }
}
await b.close();
console.log(`screenshots in ${out}`);
process.exit(failures);
