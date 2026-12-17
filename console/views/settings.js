import { view, layout, top, html, head, card, kv, grid, btn, toggle, code, tbl, toasts, lnk, input, select, dialog, dialogActions, empty, pill } from "../mock.js";

const LAYOUT = [
  ["hangar.yaml", "these settings"],
  ["profile.yaml", "your named values: addresses, names, handles"],
  ["connectors.yaml", "services and what each access level grants"],
  ["actions.yaml", "outward actions an approved draft can run"],
  ["automations/<id>/automation.yaml", "an automation (+ runbook, local skills/ and guidelines/)"],
  ["skills/<id>/SKILL.md", "global skills"],
  ["guidelines/<id>.md", "global guidelines"],
  ["knowledge/<id>/knowledge.yaml", "knowledge packs"],
  ["state/hangar.db", "runs, items, drafts, audit (never edit by hand)"],
  ["runs/<run-id>/", "each run's prompt, transcript and workspace"],
];

/** #17: the owner's named values, referenced from definitions as {{profile.key}}. */
const PROFILE = [
  ["email", "you@example.org", "email", "The address I send from", [["actions.yaml", "dev-list-reply · instructions"]]],
  ["name", "Sam Example", "text", "How I sign messages", [["guidelines/public-voice.md", "body"]]],
  ["project_id", "samexample", "handle", "My project ID", [["release-vote", "event source"], ["lumen-discuss", "event source"]]],
  ["github", "sam-example", "handle", "", []],
  ["dev_list", "dev@lumen.example.org", "email", "The Lumen dev list", [["actions.yaml", "dev-list-reply · contract to"], ["release-vote", "description"], ["skills/rc-verification", "SKILL.md"]]],
];

function profileCard({ editing = "", none = false } = {}) {
  if (none) {
    return card({ icon: "user", title: "Profile", right: btn("Add a value", { icon: "plus", cls: "sm" }),
      body: empty("No profile yet.", html`Put your address, name and handles here once, and refer to them from any definition as <span class="mono">{{profile.email}}</span> instead of writing them out.`, { icon: "user" }),
      note: html`Saved in <span class="mono">profile.yaml</span>. Not for secrets: a credential belongs to a Hangar-run tool.` });
  }
  const rows = PROFILE.map(([k, val, type, desc, used]) => [
    html`<span class="mono">${k}</span>${desc ? html`<div class="sub2">${desc}</div>` : ""}`,
    k === editing ? html`<div class="prof-edit">${input(val, { name: "value", mono: true })}${btn("Cancel", { cls: "sm", kind: "quiet" })}${btn("Save", { cls: "sm", kind: "primary" })}</div>` : html`<span class="mono">${val}</span>`,
    pill(type),
    used.length ? html`${used.map(([d, where], i) => html`${i ? html`<br>` : ""}${lnk(d, "#")} <span class="muted">· ${where}</span>`)}` : html`<span class="muted">not used</span>`,
    k === editing ? "" : html`<div class="tune-btns">${btn("", { icon: "edit", cls: "sm icon", title: "Edit" })}${btn("", { icon: "x", cls: "sm icon", title: "Remove" })}</div>`,
  ]);
  return card({ icon: "user", title: "Profile", tag: PROFILE.length, right: btn("Add a value", { icon: "plus", cls: "sm" }),
    body: tbl(["Key", "Value", "Type", "Used by", ""], rows),
    note: html`Definitions refer to a value as <span class="mono">{{profile.dev_list}}</span>. A run sees only the values its own definitions use, already filled in, never <span class="mono">profile.yaml</span>. Not for secrets: a credential belongs to a Hangar-run tool.` });
}

function addDialog() {
  dialog("Add a profile value", html`<div class="form one" style="padding:0">
    <div class="field"><label>Key</label>${input("signature_line", { name: "key", mono: true })}<span class="help">Lowercase letters, digits and _; used as <span class="mono">{{profile.signature_line}}</span>.</span></div>
    <div class="field"><label>Value</label>${input("Sam · Lumen contributor", { name: "value" })}<span class="help">One line. No { or }.</span></div>
    <div class="field"><label>Type</label>${select([["text", "text"], ["email", "email: one address"], ["url", "url: an http(s) link"], ["handle", "handle: a user name"]], "text", { name: "type" })}</div>
    <div class="field"><label>What it is for</label>${input("", { name: "description", ph: "Optional" })}</div></div>`, dialogActions("Add", { icon: "plus" }), { icon: "user" });
}

function page({ paused = false, reloaded = false, profile = {} } = {}) {
  top(["App", "Settings"]);
  layout("canvas").detail(html`
    ${head("Settings", [html`<span class="mono">~/Hangar</span>`, "v0.1.0"], "Hangar is local-first: definitions are files in this folder (keep it in a local git repository if you like), and everything it records stays on this machine.")}
    ${card({ icon: "settings", title: "Switches", right: btn("Reload definitions", { icon: "refresh", cls: "sm" }), body: html`<div class="pad stack">${toggle("Pause every schedule and event source (manual runs still work)", paused)}</div>` })}
    ${card({ icon: "server", title: "hangar.yaml", aside: "edit the file to change these", body: grid(4, [
      kv("Listens on", html`<span class="mono">127.0.0.1:7878</span>`), kv("Runs at once", 2), kv("AI tools", html`Claude Code (default), Codex · ${lnk("manage", "#")}`), kv("Triage", "Claude Code · haiku"),
      kv("Notifications", "on"), kv("Scheduler tick", "15 s"), kv("Disk warning below", "10 GB"), kv("Shell tools every run gets", "ls, cat, head, tail, wc, grep, find, diff, jq"),
    ]) })}
    ${profileCard(profile)}
    ${card({ icon: "shield", title: "Sessions", tag: 2, right: btn("Sign out everywhere", { icon: "x", cls: "sm" }), body: tbl(["Browser", ["Opened", "nw"], ["Last used", "nw"], ""], [["Safari", "16 Dec", "now", html`<span class="muted">this one</span>`], ["Chrome", "2 Dec", "3d ago", ""]]), note: html`A browser gets a session from <span class="mono">hangar open</span>; one idle for 30 days ends. Signing out everywhere includes this browser.` })}
    ${card({ icon: "folder", title: "Where things live", body: tbl(["Path", "Holds"], LAYOUT.map(([p, h]) => [html`<span class="mono">${p}</span>`, h])) })}
    ${card({ icon: "terminal", title: "From the terminal", body: html`<div class="pad">${code("hangar open              # this app, signed in (--rotate signs every browser out)\nhangar serve --open      # start Hangar and open it\nhangar check             # validate definitions and run every health check\nhangar run <automation>  # start a run and wait for it\nhangar init              # a starter home with two examples", { lang: "text" })}</div>` })}`);
  if (reloaded) toasts([["Reloaded: 4 automations, 0 problems"]]);
}

view("settings", {
  label: "Settings", icon: "settings", shape: "canvas", summary: "Where Hangar keeps things, its settings and the app-wide switches.",
  states: {
    default: { label: "Settings", covers: ["GET /meta", "pause all", "reload"], render: () => page({ reloaded: true }) },
    paused: { label: "Everything paused", paused: true, render: () => page({ paused: true }) },
    profile: { label: "Profile: your named values and what uses each", covers: ["GET /profile", "used by: definition and field", "type"], render: () => page() },
    "profile-edit": { label: "Editing a profile value in place", covers: ["PUT /profile/:key", "validated by type before writing", "atomic, reloaded"], render: () => page({ profile: { editing: "dev_list" } }) },
    "profile-saved": { label: "Saved: every definition that uses it changes at once", render: () => { page(); toasts([[html`<b>dev_list</b> saved · profile.yaml · used by 3 definitions`, "ok"]]); } },
    "profile-invalid": { label: "A value of the wrong type is refused", covers: ["nothing written"], render: () => { page({ profile: { editing: "email" } }); toasts([["Not saved: email must be one address; “sam at example” is not. Nothing was changed.", "bad"]]); } },
    "profile-add": { label: "Adding a value", covers: ["POST /profile"], render: () => { page(); addDialog(); } },
    "profile-remove-used": { label: "Removing a value that is still used is refused", covers: ["DELETE /profile/:key → 409", "names the users"], render: () => { page(); toasts([["Not removed: project_id is used by release-vote (event source) and lumen-discuss (event source). Remove those references first.", "bad"]]); } },
    "profile-secret": { label: "A secret is refused", covers: ["key or value that looks like a credential"], render: () => { page(); toasts([["Not added: github_token looks like a credential. A profile is read into prompts; give credentials to a Hangar-run tool instead.", "bad"]]); } },
    "profile-none": { label: "No profile yet", covers: ["what it is for", "an example reference"], render: () => page({ profile: { none: true } }) },
  },
});
