// Settings: where Hangar keeps things, its settings, and the app-wide switches.

import { api, post, put, del, signOutEverywhere } from "../api.js";
import { html, v, head, card, kv, grid, btn, toggle, skelDetail, code, tbl, lnk, input, select, empty, pill, alert } from "../components.js";
import { layout, load, toast, dialog } from "../page.js";
import { refreshBadges } from "../shell.js";
import { fmtAge } from "../utils.js";

const TOOLS = { claude: "Claude Code", codex: "Codex", antigravity: "Antigravity" };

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

const TYPES = [["text", "text"], ["email", "email: one address"], ["url", "url: an http(s) link"], ["handle", "handle: a user name"]];

/** Where a definition uses a value, linked where it has a page. */
function useLink(u) {
  const [kind, id] = u.owner.split(":");
  const href = { automation: `#/automations/${id}`, skill: `#/skills/${id}`, guideline: `#/guidelines/${id}`, action: "#/actions" }[kind];
  const label = kind === "automation" ? id : kind === "action" ? `actions.yaml · ${id}` : u.file;
  return html`${href ? lnk(label, href) : label} <span class="muted">· ${u.field}</span>`;
}

/** The owner's named values (#17), each with what uses it; edited one at a time. */
function profileCard(pr, editing = "") {
  const right = btn("Add a value", { icon: "plus", cls: "sm", data: { padd: "1" } });
  const note = html`Definitions refer to a value as <span class="mono">{{profile.email}}</span>. A run sees only the values its own definitions use, already filled in, never <span class="mono">${pr.file}</span>. Not for secrets: a credential belongs to a Hangar-run tool.`;
  const problems = [...pr.problems.map((p) => p.message), ...pr.missing.map(([k, uses]) => `{{profile.${k}}} is used by ${uses.map((u) => u.owner.split(":")[1]).join(", ")} but is not in ${pr.file}`)];
  const warn = problems.length ? html`<div class="pad">${alert(`${problems.length} problem${problems.length === 1 ? "" : "s"} in your profile`, html`${problems.map((m) => html`<div>${m}</div>`)}`, "bad")}</div>` : "";
  if (!pr.values.length) {
    return card({ icon: "user", title: "Profile", id: "profile-card", right, note,
      body: html`${warn}${empty("No profile yet.", html`Put your address, name and handles here once, and refer to them from any definition as <span class="mono">{{profile.email}}</span> instead of writing them out.`, { icon: "user" })}` });
  }
  const rows = pr.values.map((x) => [
    html`<span class="mono">${x.key}</span>${x.description ? html`<div class="sub2">${x.description}</div>` : ""}`,
    x.key === editing ? html`<div class="prof-edit">${input(x.value, { name: "pvalue", mono: true })}${btn("Cancel", { cls: "sm", kind: "quiet", data: { pcancel: "1" } })}${btn("Save", { cls: "sm", kind: "primary", data: { psave: x.key } })}</div>` : html`<span class="mono">${x.value}</span>`,
    pill(x.type),
    x.uses.length ? html`${x.uses.map((u, i) => html`${i ? html`<br>` : ""}${useLink(u)}`)}` : html`<span class="muted">not used</span>`,
    x.key === editing ? "" : html`<div class="tune-btns">${btn("", { icon: "edit", cls: "sm icon", title: `Edit ${x.key}`, data: { pedit: x.key } })}${btn("", { icon: "x", cls: "sm icon", title: `Remove ${x.key}`, data: { premove: x.key } })}</div>`,
  ]);
  return card({ icon: "user", title: "Profile", tag: pr.values.length, id: "profile-card", right, note, body: html`${warn}${tbl(["Key", "Value", "Type", "Used by", ""], rows)}` });
}

async function addValue() {
  const r = await dialog("Add a profile value", html`<div class="form one" style="padding:0">
    <div class="field"><label>Key</label>${input("", { name: "key", mono: true, ph: "email" })}<span class="help">Lowercase letters, digits and _; used as <span class="mono">{{profile.key}}</span>.</span></div>
    <div class="field"><label>Value</label>${input("", { name: "value", ph: "you@example.org" })}<span class="help">One line. No { or }.</span></div>
    <div class="field"><label>Type</label>${select(TYPES, "text", { name: "type" })}</div>
    <div class="field"><label>What it is for</label>${input("", { name: "description", ph: "Optional" })}</div></div>`,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Add", { kind: "primary", icon: "plus", data: { act: "yes" } })}`, { icon: "user" });
  if (r?.act !== "yes") return false;
  const { key, value, type, description } = r.values;
  try {
    await post("/profile", { key: key.trim(), value, type, description: description || null });
    toast(html`Added <b>${key.trim()}</b> · profile.yaml`, "ok");
    return true;
  } catch (e) { toast(`Not added: ${e.message}`, "bad"); return false; }
}

/** A day like `16 Dec`. */
const day = (iso) => new Date(iso).toLocaleDateString(undefined, { day: "numeric", month: "short" });

/** The Profile card's buttons; it redraws itself only, so the rest of the page keeps its state. */
function wireProfile(slot, pr) {
  const redraw = async (key = "") => { const fresh = await api("/profile"); slot.innerHTML = v(profileCard(fresh, key)); wireProfile(slot, fresh); };
  slot.querySelector("[data-padd]").onclick = async () => { if (await addValue()) redraw(); };
  slot.querySelectorAll("[data-pedit]").forEach((b) => (b.onclick = () => { slot.innerHTML = v(profileCard(pr, b.dataset.pedit)); wireProfile(slot, pr); slot.querySelector('input[name="pvalue"]')?.focus(); }));
  slot.querySelector("[data-pcancel]")?.addEventListener("click", () => redraw());
  const save = slot.querySelector("[data-psave]");
  if (save) {
    const go = async () => {
      const key = save.dataset.psave;
      try {
        const fresh = await put(`/profile/${encodeURIComponent(key)}`, { value: slot.querySelector('input[name="pvalue"]').value });
        const n = new Set((fresh.values.find((x) => x.key === key)?.uses || []).map((u) => u.owner)).size;
        toast(html`<b>${key}</b> saved · profile.yaml${n ? ` · used by ${n} definition${n === 1 ? "" : "s"}` : ""}`, "ok");
        redraw();
      } catch (e) { toast(`Not saved: ${e.message}`, "bad"); }
    };
    save.onclick = go;
    slot.querySelector('input[name="pvalue"]').onkeydown = (e) => { if (e.key === "Enter") go(); if (e.key === "Escape") redraw(); };
  }
  slot.querySelectorAll("[data-premove]").forEach((b) => (b.onclick = async () => {
    const key = b.dataset.premove;
    const r = await dialog(`Remove ${key}?`, html`<div>Hangar removes this one line from <span class="mono">profile.yaml</span>. A value still used by a definition is not removed.</div>`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Remove", { kind: "danger", data: { act: "yes" } })}`, { icon: "x" });
    if (r?.act !== "yes") return;
    try {
      await del(`/profile/${encodeURIComponent(key)}`);
      toast(html`Removed <b>${key}</b> · profile.yaml`, "ok");
      redraw();
    } catch (e) { toast(`Not removed: ${e.message}`, "bad"); }
  }));
}

export async function renderSettings(host) {
  const { detail } = layout(host, "canvas");
  const draw = async () => {
    const [meta, overview, sessions, profile] = await Promise.all([api("/meta"), api("/overview"), api("/sessions"), api("/profile")]);
    const s = meta.settings;
    detail.innerHTML = v(html`
      ${head("Settings", [html`<span class="mono">${meta.home}</span>`, `v${meta.version}`], "Hangar is local-first: definitions are files in this folder (keep it in a local git repository if you like), and everything it records stays on this machine.")}
      ${card({ icon: "settings", title: "Switches", body: html`<div class="pad stack">${toggle("Pause every schedule and event source (manual runs still work)", overview.paused_all, { name: "pause" })}</div>`, right: btn("Reload definitions", { icon: "refresh", cls: "sm", data: { reload: "1" } }) })}
      ${card({ icon: "server", title: "hangar.yaml", aside: "edit the file to change these", body: grid(4, [
        kv("Listens on", html`<span class="mono">${s.listen}</span>`), kv("Runs at once", s.max_concurrent_runs), kv("AI tools", html`${TOOLS[s.default_agent] || s.default_agent} (default) · ${lnk("manage", "#/agents")}`), kv("Triage", `${TOOLS[s.default_agent] || s.default_agent} · ${s.triage_model || (s.agents?.[s.default_agent] || {}).model || "its default model"}`),
        kv("Notifications", s.notifications ? "on" : "off"), kv("Scheduler tick", `${s.tick_secs} s`), kv("Disk warning below", `${s.min_free_disk_gb} GB`), kv("Shell tools every run gets", s.baseline_tools.join(", ")),
      ]) })}
      <div id="profile-slot">${profileCard(profile)}</div>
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
    wireProfile(detail.querySelector("#profile-slot"), profile);
    detail.querySelector("[data-reload]").onclick = async () => {
      const r = await post("/reload");
      toast(`Reloaded: ${r.automations} automation(s), ${r.problems.length} problem(s)`, r.problems.length ? "warn" : "ok");
    };
  };
  await load(detail, draw, { skel: skelDetail(3), what: "settings" });
}
