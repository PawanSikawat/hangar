#!/usr/bin/env node
// A scripted walk through every screen of the real app, the way a person uses
// it: clicks, keys, dialogs, approvals. Each step's screen is saved in both
// themes (and 1000 px wide for list + detail pages), named like the mockups on
// the `designs` branch (<view>-<state>-<theme>.png) so the two can be compared.
//
//   cargo build --release
//   node scripts/ui-walk.mjs --out /tmp/walk [--bin target/release/hangar] [--only items,inbox]
//
// It builds a fresh demo home (scripts/demo/make-home.sh: a fake `claude`, so it
// is offline, free and repeatable), serves it on 127.0.0.1:7879, seeds runs
// through the API, then walks. Exit status: the number of failed steps or pages
// with JavaScript errors.

import { spawn, execFileSync } from "node:child_process";
import { appendFileSync, chmodSync, mkdirSync, mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { launch, sleep } from "./lib/browser.mjs";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const opt = (name, def) => { const i = args.indexOf(`--${name}`); return i >= 0 ? args[i + 1] : def; };
const out = resolve(opt("out", join(tmpdir(), "hangar-walk")));
const bin = resolve(opt("bin", join(repo, "target/release/hangar")));
const only = opt("only", "") ? opt("only", "").split(",") : null;
mkdirSync(out, { recursive: true });

// ---- a demo home, served ----------------------------------------------------------------
const home = join(mkdtempSync(join(tmpdir(), "hangar-walk-")), "home");
execFileSync(join(repo, "scripts/demo/make-home.sh"), [home], { stdio: "inherit" });
const base = "http://127.0.0.1:7879";
const server = spawn(bin, ["serve"], { env: { ...process.env, HANGAR_HOME: home }, stdio: ["ignore", "ignore", "inherit"] });
process.on("exit", () => server.kill());
for (let i = 0; i < 100; i++) { try { await fetch(`${base}/api/meta`); break; } catch { await sleep(100); } }

const api = async (method, path, body) => {
  const r = await fetch(`${base}/api${path}`, { method, headers: { "content-type": "application/json", "x-hangar": "1" }, body: body ? JSON.stringify(body) : undefined });
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`);
  return r.json();
};
const event = (auto, id, kase, title) => appendFileSync(join(home, "events", `${auto}.jsonl`), `${JSON.stringify({ id, case: kase, title, url: `https://lists.example.org/thread/${id}` })}\n`);
/** Wait until no run is queued or running, except ones whose title matches `keep`. */
async function quiet(keep = /3\.2\.0rc2/) {
  for (let i = 0; i < 150; i++) {
    const busy = (await api("GET", "/runs?status=queued,running")).filter((r) => !keep.test(r.title));
    if (!busy.length) return;
    await sleep(200);
  }
  throw new Error("runs did not finish");
}

// ---- seed: the same world as the mockups -----------------------------------------------------
event("lumen-discuss", "m1", "subdag", "[DISCUSS] Deprecate the SubDAG compatibility layer");
event("lumen-discuss", "m2", "uv", "[DISCUSS] Move the monorepo to uv workspaces");
event("release-vote", "m3", "providers-2026-12-10", "[VOTE] Release Lumen Providers 2026-12-10");
await api("POST", "/automations/lumen-discuss/poll");
await api("POST", "/automations/release-vote/poll");
await quiet();
event("release-vote", "m4", "providers-2026-12-10", "Re: [VOTE] Release Lumen Providers 2026-12-10");
await api("POST", "/automations/release-vote/poll");
await quiet();
event("release-vote", "m5", "providers-2026-12-10", "[RESULT] [VOTE] Release Lumen Providers 2026-12-10");
await api("POST", "/automations/release-vote/poll");
await quiet();
await api("POST", "/automations/example-script/runs", { inputs: { topic: "hangar" } });
await api("POST", "/automations/pr-digest/runs", { inputs: {} }).catch(() => {});
await quiet();
event("release-vote", "m6", "3.2.0rc2", "[VOTE] Release Lumen 3.2.0 from 3.2.0rc2");
await api("POST", "/automations/release-vote/poll");
await api("POST", "/knowledge/lumen-repo/refresh");
await api("POST", "/health");
await sleep(800);

// ---- the walk ------------------------------------------------------------------------------
const b = await launch({ width: 1440, height: 900 });
const failures = [];
const id = async (path, pred) => (await api("GET", path)).find(pred)?.id;
const go = (hash) => b.open(`${base}/${hash}`);
const runId = (re) => id("/runs?limit=100", (r) => re.test(r.title));
const itemId = (re) => id("/items?limit=500", (i) => re.test(i.title));
const draftId = (re) => id("/drafts?limit=100", (d) => re.test(d.subject || ""));

/** Fail the step unless `check()` turns true within a few seconds. */
async function expect(check, what) {
  for (let i = 0; i < 40; i++) { if (await check()) return; await sleep(100); }
  throw new Error(`expected: ${what}`);
}

/** Save the current screen as <name>-dark/-light (+ -1000 for split pages). */
async function shoot(name) {
  if (only && !only.some((p) => name.startsWith(p))) return;
  for (const theme of ["dark", "light"]) {
    await b.scheme(theme);
    await sleep(120);
    await b.shot(join(out, `${name}-${theme}.png`));
  }
  const split = await b.eval("!document.getElementById('view').classList.contains('canvas')");
  if (split) {
    await b.scheme("dark");
    await b.size(1000, 900);
    await sleep(200);
    await b.shot(join(out, `${name}-dark-1000.png`));
    await b.size(1440, 900);
    await sleep(150);
  }
  await b.scheme("dark");
}

async function step(name, fn) {
  b.problems.length = 0;
  try {
    await fn();
    if (b.problems.length) failures.push(`${name}: ${b.problems.join(" | ")}`);
    console.log(`${b.problems.length ? "✗" : "✓"} ${name}${b.problems.length ? `  ${b.problems.join(" | ")}` : ""}`);
  } catch (e) {
    failures.push(`${name}: ${e.message}`);
    console.log(`✗ ${name}  ${e.message}`);
    await b.key("Escape").catch(() => {});
  }
}

await b.scheme("dark");
await go("#/overview");

await step("overview-default", async () => { await go("#/overview"); await shoot("overview-default"); });
await step("shell-palette", async () => { await b.key("k", 4); await b.until("document.querySelector('.pal .pi')"); await shoot("shell-palette"); });
await step("shell-palette-search", async () => { await b.type("vote"); await sleep(300); await shoot("shell-palette-search"); });
await step("shell-palette-none", async () => { await b.type(" kubernetes"); await sleep(300); await shoot("shell-palette-none"); await b.key("Escape"); });
await step("shell-help", async () => { await b.key("?"); await shoot("shell-help"); });
await step("shell-capture", async () => {
  await b.key("c");
  await b.type("Tell the release manager the NOTICE fix is merged, by Friday", ".capture textarea");
  await shoot("shell-capture");
  await b.key("Enter", 4);
  await b.until("document.querySelector('.toast')");
  await shoot("shell-toasts");
});

await step("items-mine", async () => { await go("#/items"); await shoot("items-mine"); });
await step("items-kb", async () => { await b.key("j"); await b.key("j"); await shoot("items-kb"); });
await step("items-selected", async () => { await go(`#/items/${await itemId(/^Verify signatures/)}`); await shoot("items-selected"); });
await step("items-triaged", async () => { await go(`#/items/${await itemId(/NOTICE fix is merged/)}`); await b.until("document.body.textContent.includes('Triaged by Claude')", 15000); await shoot("items-triaging"); });
await step("items-blocked", async () => {
  await b.key("b"); await b.type("The release manager's reply"); await shoot("items-blocked"); await b.click('.dialog [data-act="yes"]');
  // The key acts on the open item, not on a row highlighted earlier.
  await expect(async () => (await api("GET", `/items/${await itemId(/NOTICE fix is merged/)}`)).status === "blocked", "b blocks the open item");
});
await step("items-edit", async () => { await b.key("e"); await shoot("items-edit"); await b.key("Escape"); });
await step("items-drop", async () => { await b.key("x"); await shoot("items-drop"); await b.key("Escape"); });
await step("items-delete", async () => { await b.click("[data-delete]"); await shoot("items-delete"); await b.key("Escape"); });
await step("items-done", async () => {
  await b.key("j"); // highlight some row, then open another item: d must act on the open one
  const target = await itemId(/^Verify signatures/);
  await go(`#/items/${target}`);
  await b.key("d");
  await shoot("items-done");
  await expect(async () => (await api("GET", `/items/${target}`)).status === "done", "d completes the open item");
});
await step("items-filtered", async () => { await go("#/items?tab=open&priority=recommended&tag=lumen"); await shoot("items-filtered"); });
await step("items-no-match", async () => { await go("#/items?q=kubernetes"); await shoot("items-no-match"); });
await step("items-claude", async () => { await go("#/items?tab=claude"); await shoot("items-claude"); });
await step("items-waiting", async () => { await go("#/items?tab=waiting"); await shoot("items-waiting"); });
await step("items-resolved", async () => { await go("#/items?tab=resolved"); await shoot("items-resolved"); });

await step("inbox-list", async () => { await go("#/inbox"); await shoot("inbox-list"); });
await step("inbox-manual", async () => { await go(`#/inbox/${await draftId(/^Re: \[DISCUSS\] Deprecate/)}`); await shoot("inbox-manual"); });
await step("inbox-reject", async () => { await b.key("r"); await shoot("inbox-reject"); await b.key("Escape"); });
await step("inbox-command", async () => { await go(`#/inbox/${await draftId(/^Comment on example/)}`); await shoot("inbox-command"); });
await step("inbox-approve-fails", async () => { await b.key("a"); await b.until("document.querySelector('.toast.bad')", 10000); await shoot("inbox-approve-fails"); });
await step("inbox-approved", async () => { await go(`#/inbox/${await draftId(/^Re: \[VOTE\] Release Lumen Providers/)}`); await b.key("a"); await b.until("document.querySelector('.toast')", 10000); await shoot("inbox-approved"); });
await step("inbox-failed", async () => { await go(`#/inbox/${await draftId(/^Comment on example/)}?show=decided`); await shoot("inbox-failed"); });
await step("inbox-decided", async () => { await go(`#/inbox/${await draftId(/^Re: \[VOTE\] Release Lumen Providers/)}?show=decided`); await shoot("inbox-decided"); });

await step("runs-list", async () => { await go("#/runs"); await shoot("runs-list"); });
await step("runs-running", async () => { await go(`#/runs/${await runId(/3\.2\.0rc2/)}`); await shoot("runs-running"); });
await step("runs-succeeded", async () => { await go(`#/runs/${await runId(/SubDAG/)}`); await shoot("runs-succeeded"); });
await step("runs-prompt", async () => { await b.click("#prompt-fold summary"); await b.until("document.querySelector('#prompt-body .code')"); await shoot("runs-prompt"); });
await step("runs-failed", async () => { await go(`#/runs/${await runId(/uv workspaces/)}?show=failed`); await shoot("runs-failed"); });
await step("runs-blocked", async () => { await go(`#/runs/${await runId(/Weekly PR digest/)}?show=failed`); await shoot("runs-blocked"); });
await step("runs-attention", async () => { await go("#/runs?show=open"); await shoot("runs-attention"); });

await step("cases-closed", async () => { await go(`#/cases/${await id("/cases", (c) => /Providers/.test(c.title))}`); await shoot("cases-closed"); });
await step("cases-active", async () => { await go(`#/cases/${await id("/cases", (c) => /3\.2\.0rc2/.test(c.title))}`); await shoot("cases-active"); });

await step("automations-list", async () => { await go("#/automations"); await shoot("automations-list"); });
await step("automations-event", async () => { await go("#/automations/release-vote"); await shoot("automations-event"); });
await step("automations-confinement", async () => { await b.click("details.fold summary", "What Claude may do"); await shoot("automations-confinement"); });
await step("automations-paused", async () => { await b.click("[data-pause]"); await sleep(400); await shoot("automations-paused"); await b.click("[data-pause]"); });
await step("automations-unhealthy", async () => { await go("#/automations/pr-digest"); await shoot("automations-unhealthy"); });
await step("automations-command", async () => { await go("#/automations/example-script"); await shoot("automations-command"); });
await step("automations-run-dialog", async () => { await b.key("r"); await b.until("document.querySelector('.dialog')"); await shoot("automations-run-dialog"); await b.click('.dialog [data-act="yes"]'); await b.until("document.querySelector('.toast')"); await shoot("automations-started"); });
await step("automations-broken", async () => { await go("#/automations/release-notes"); await sleep(400); await shoot("automations-broken"); });

// ---- tags (Build pages) ----
await step("automations-tag-filter", async () => { await go("#/automations?tag=lumen"); await shoot("automations-tag-filter"); });
await step("automations-tag-filter-two", async () => { await go("#/automations/release-vote?tag=lumen&tag=release"); await shoot("automations-tag-filter-two"); });
await step("automations-tag-filter-none", async () => { await go("#/automations?tag=lumen&tag=github"); await shoot("automations-tag-filter-none"); });
await step("automations-tag-search", async () => { await go("#/automations"); await b.key("/"); await b.type("#air"); await shoot("automations-tag-search"); });
await step("automations-tag-add", async () => {
  await go("#/automations/release-vote");
  await b.eval("document.activeElement?.blur()"); // the filter box from the step before keeps focus
  await b.key("#");
  await b.until("document.querySelector('.tag-edit input') && document.querySelector('.tag-edit .pop')");
  await shoot("automations-tag-add");
  await b.type("ma");
  await sleep(200);
  await shoot("automations-tag-typing");
  await b.eval("(() => { const i = document.querySelector('.tag-edit input'); i.value = ''; i.dispatchEvent(new Event('input')); })()");
  await b.type("rc");
  await sleep(200);
  await shoot("automations-tag-new");
  await b.key("Enter");
  await b.until("document.querySelector('.toast')");
  await shoot("automations-tag-saved");
  await expect(async () => (await api("GET", "/automations/release-vote")).tags.includes("rc"), "the tag is saved");
  await expect(async () => readFileSync(join(home, "automations/release-vote/automation.yaml"), "utf8").includes("tags: [lumen, team, release, rc]"), "the file has the tag");
  await b.key("Escape");
});
await step("automations-tag-remove", async () => {
  await b.click('.tagc [data-rm="rc"]');
  await expect(async () => !(await api("GET", "/automations/release-vote")).tags.includes("rc"), "× removes the tag");
});
await step("automations-tag-error", async () => {
  const dir = join(home, "automations/release-vote");
  chmodSync(dir, 0o555); // a folder Hangar cannot write to
  try {
    await go("#/automations/release-vote");
    await b.key("#");
    await b.type("rc");
    await b.key("Enter");
    await b.until("document.querySelector('.toast.bad')");
    await shoot("automations-tag-error");
    await expect(async () => (await b.eval("document.querySelector('.tag-edit input')?.value")) === "rc", "the typed tag stays to retry");
    // The failed request is the point of this step; the browser logs it.
    b.problems.splice(0, b.problems.length, ...b.problems.filter((x) => !/\/tags/.test(x)));
  } finally {
    chmodSync(dir, 0o755);
  }
  await b.key("Escape");
  await expect(async () => !(await api("GET", "/automations/release-vote")).tags.includes("rc"), "a failed save changes nothing");
});
await step("skills-tag-filter", async () => { await go("#/skills?tag=release"); await shoot("skills-tag-filter"); });
await step("skills-tag-add", async () => {
  await go("#/skills/provider-checks?automation=release-vote");
  await b.key("#");
  await b.until("document.querySelector('.tag-edit .pop')");
  await shoot("skills-tag-add");
  await b.type("checks");
  await b.key("Enter");
  await expect(async () => readFileSync(join(home, "automations/release-vote/skills/provider-checks/SKILL.md"), "utf8").includes("tags: [lumen, release, checks]"), "front matter tagged");
  await b.key("Escape");
});
await step("guidelines-tag-filter", async () => { await go("#/guidelines/public-voice?tag=writing"); await shoot("guidelines-tag-filter"); });
await step("guidelines-tag-add", async () => { await go("#/guidelines/public-voice"); await b.key("#"); await b.type("air"); await sleep(200); await shoot("guidelines-tag-add"); await b.key("Escape"); });
await step("knowledge-tag-filter", async () => { await go("#/knowledge/lumen-repo?tag=lumen"); await shoot("knowledge-tag-filter"); });
await step("knowledge-tag-add", async () => { await go("#/knowledge/rc-history"); await b.key("#"); await b.until("document.querySelector('.tag-edit .pop')"); await shoot("knowledge-tag-add"); await b.key("Escape"); });
await step("shell-palette-tag", async () => { await go("#/overview"); await b.key("k", 4); await b.type("#lumen"); await sleep(300); await shoot("shell-palette-tag"); await b.key("Escape"); });

await step("skills-index", async () => { await go("#/skills"); await shoot("skills-index"); });
await step("skills-global", async () => { await go("#/skills/rc-verification"); await shoot("skills-global"); });
await step("skills-local", async () => { await go("#/skills/provider-checks?automation=release-vote"); await shoot("skills-local"); });
await step("guidelines-index", async () => { await go("#/guidelines"); await shoot("guidelines-index"); });
await step("guidelines-local", async () => { await go("#/guidelines/vote-format?automation=release-vote"); await shoot("guidelines-local"); });
await step("knowledge-index", async () => { await go("#/knowledge"); await shoot("knowledge-index"); });
await step("knowledge-fresh", async () => { await go("#/knowledge/lumen-repo"); await shoot("knowledge-fresh"); });
await step("knowledge-missing", async () => { await go("#/knowledge/design-notes"); await shoot("knowledge-missing"); });
await step("connectors-default", async () => { await go("#/connectors"); await shoot("connectors-default"); });
await step("actions-default", async () => { await go("#/actions"); await shoot("actions-default"); });
await step("health-failing", async () => { await go("#/health"); await shoot("health-failing"); });
await step("audit-everything", async () => { await go("#/audit"); await shoot("audit-everything"); });
await step("audit-drafts", async () => { await go("#/audit?subject=draft:"); await b.click("#view details summary"); await shoot("audit-drafts"); });
await step("settings-default", async () => { await go("#/settings"); await shoot("settings-default"); });
await step("settings-paused", async () => { await b.click('input[name="pause"]'); await b.until("!document.getElementById('sys-banner').hidden"); await shoot("settings-paused"); await go("#/overview"); await shoot("overview-paused"); await b.click("#resume-all"); });
await step("overview-after", async () => { await go("#/overview"); await shoot("overview-after"); });

b.close();
server.kill();
console.log(`\n${failures.length ? `${failures.length} problem(s):\n  ${failures.join("\n  ")}` : "every step passed"}\nscreens in ${out}\nhome: ${home}`);
process.exit(failures.length);
