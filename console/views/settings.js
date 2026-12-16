import { view, layout, top, html, head, card, kv, grid, btn, toggle, code, tbl, toasts, lnk } from "../mock.js";

const LAYOUT = [
  ["hangar.yaml", "these settings"],
  ["connectors.yaml", "services and what each access level grants"],
  ["actions.yaml", "outward actions an approved draft can run"],
  ["automations/<id>/automation.yaml", "an automation (+ runbook, local skills/ and guidelines/)"],
  ["skills/<id>/SKILL.md", "global skills"],
  ["guidelines/<id>.md", "global guidelines"],
  ["knowledge/<id>/knowledge.yaml", "knowledge packs"],
  ["state/hangar.db", "runs, items, drafts, audit (never edit by hand)"],
  ["runs/<run-id>/", "each run's prompt, transcript and workspace"],
];

function page({ paused = false, reloaded = false } = {}) {
  top(["App", "Settings"]);
  layout("canvas").detail(html`
    ${head("Settings", [html`<span class="mono">~/Hangar</span>`, "v0.1.0"], "Hangar is local-first: definitions are files in this folder (keep it in a local git repository if you like), and everything it records stays on this machine.")}
    ${card({ icon: "settings", title: "Switches", right: btn("Reload definitions", { icon: "refresh", cls: "sm" }), body: html`<div class="pad stack">${toggle("Pause every schedule and event source (manual runs still work)", paused)}</div>` })}
    ${card({ icon: "server", title: "hangar.yaml", aside: "edit the file to change these", body: grid(4, [
      kv("Listens on", html`<span class="mono">127.0.0.1:7878</span>`), kv("Runs at once", 2), kv("AI tools", html`Claude Code (default), Codex · ${lnk("manage", "#")}`), kv("Triage", "Claude Code · haiku"),
      kv("Notifications", "on"), kv("Scheduler tick", "15 s"), kv("Disk warning below", "10 GB"), kv("Shell tools every run gets", "ls, cat, head, tail, wc, grep, find, diff, jq"),
    ]) })}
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
  },
});
