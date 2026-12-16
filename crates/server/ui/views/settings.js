// Settings: where Hangar keeps things, its settings, and the app-wide switches.

import { api, post, signOutEverywhere } from "../api.js";
import { html, v, head, card, kv, grid, btn, toggle, skelDetail, code, tbl, lnk } from "../components.js";
import { layout, load, toast } from "../page.js";
import { refreshBadges } from "../shell.js";
import { fmtAge } from "../utils.js";

const TOOLS = { claude: "Claude Code", codex: "Codex", antigravity: "Antigravity" };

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

/** A day like `16 Dec`. */
const day = (iso) => new Date(iso).toLocaleDateString(undefined, { day: "numeric", month: "short" });

export async function renderSettings(host) {
  const { detail } = layout(host, "canvas");
  const draw = async () => {
    const [meta, overview, sessions] = await Promise.all([api("/meta"), api("/overview"), api("/sessions")]);
    const s = meta.settings;
    detail.innerHTML = v(html`
      ${head("Settings", [html`<span class="mono">${meta.home}</span>`, `v${meta.version}`], "Hangar is local-first: definitions are files in this folder (keep it in a local git repository if you like), and everything it records stays on this machine.")}
      ${card({ icon: "settings", title: "Switches", body: html`<div class="pad stack">${toggle("Pause every schedule and event source (manual runs still work)", overview.paused_all, { name: "pause" })}</div>`, right: btn("Reload definitions", { icon: "refresh", cls: "sm", data: { reload: "1" } }) })}
      ${card({ icon: "server", title: "hangar.yaml", aside: "edit the file to change these", body: grid(4, [
        kv("Listens on", html`<span class="mono">${s.listen}</span>`), kv("Runs at once", s.max_concurrent_runs), kv("AI tools", html`${TOOLS[s.default_agent] || s.default_agent} (default) · ${lnk("manage", "#/agents")}`), kv("Triage", `${TOOLS[s.default_agent] || s.default_agent} · ${s.triage_model || (s.agents?.[s.default_agent] || {}).model || "its default model"}`),
        kv("Notifications", s.notifications ? "on" : "off"), kv("Scheduler tick", `${s.tick_secs} s`), kv("Disk warning below", `${s.min_free_disk_gb} GB`), kv("Shell tools every run gets", s.baseline_tools.join(", ")),
      ]) })}
      ${card({ icon: "shield", title: "Sessions", tag: sessions.length, id: "sessions", right: btn("Sign out everywhere", { icon: "x", cls: "sm", data: { rotate: "1" } }), body: tbl(["Browser", ["Opened", "nw"], ["Last used", "nw"], ""], sessions.map((x) => [x.label, day(x.created_at), x.current ? "now" : `${fmtAge(x.last_used)} ago`, x.current ? html`<span class="muted">this one</span>` : ""])), note: html`A browser gets a session from <span class="mono">hangar open</span>; one idle for 30 days ends. Signing out everywhere includes this browser.` })}
      ${card({ icon: "folder", title: "Where things live", body: tbl(["Path", "Holds"], LAYOUT.map(([p, h]) => [html`<span class="mono">${p}</span>`, h])) })}
      ${card({ icon: "terminal", title: "From the terminal", body: html`<div class="pad">${code("hangar open              # this app, signed in (--rotate signs every browser out)\nhangar serve --open      # start Hangar and open it\nhangar check             # validate definitions and run every health check\nhangar verify [tool]     # what each AI tool enforces; check one on this machine\nhangar run <automation> -i name=value\nhangar init              # add the example definitions (keeps your files)", { lang: "text" })}</div>` })}`);
    detail.querySelector('input[name="pause"]').onchange = async (e) => {
      await post("/pause", { paused: e.target.checked });
      toast(e.target.checked ? "Everything paused" : "Resumed", e.target.checked ? "warn" : "ok");
      refreshBadges();
      draw();
    };
    detail.querySelector("[data-rotate]").onclick = async () => {
      try {
        await signOutEverywhere();
      } catch (e) {
        toast(`Couldn’t sign out: ${e.message}`, "bad");
        return;
      }
      // This browser too: the reload lands on the page without a session.
      location.reload();
    };
    detail.querySelector("[data-reload]").onclick = async () => {
      const r = await post("/reload");
      toast(`Reloaded: ${r.automations} automation(s), ${r.problems.length} problem(s)`, r.problems.length ? "warn" : "ok");
    };
  };
  await load(detail, draw, { skel: skelDetail(3), what: "settings" });
}
