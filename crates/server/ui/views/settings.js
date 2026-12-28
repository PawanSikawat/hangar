// Settings: where Hangar keeps things, its settings, and the app-wide switches.

import { api, post, put, del, signOutEverywhere } from "../api.js";
import { html, v, head, card, kv, grid, btn, toggle, skelDetail, code, tbl, lnk, input, select, empty, pill, alert, diff } from "../components.js";
import { layout, load, toast, dialog } from "../page.js";
import { refreshBadges } from "../shell.js";
import { onChange } from "../live.js";
import { setPausedAll } from "../pause.js";
import { awayCard } from "../away.js";
import { awayModel, wireAway } from "../away-actions.js";
import { fmtAge } from "../utils.js";
import { menubarCard, wireMenubar } from "../menubar.js";

const TOOLS = { claude: "Claude Code", codex: "Codex", antigravity: "Antigravity" };

const LAYOUT = [
  ["hangar.yaml", "these settings"],
  ["profile.yaml", "your named values: addresses, names, handles"],
  ["triage.md", "your rules for triaging items you capture"],
  ["analyse.md", "your rules for what Hangar proposes"],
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

/** #14 slice 8: triage you can steer: your rules, and where triage and you disagreed. */
function triageCard(t, editing = false) {
  const stats = grid(3, [kv("Triaged", `${t.triaged} item${t.triaged === 1 ? "" : "s"}`, "captured by you, last 30 days"), kv("Kept as triage set them", `${t.kept} of ${t.triaged}`, "no change within 48 hours"), kv("Model", t.model, "triage_model in hangar.yaml")]);
  const changes = t.corrections.length
    ? tbl(["Change", "Times", "Items"], t.corrections.map((g) => [html`${g.field} <b>${g.claude} → ${g.yours}</b>`, String(g.items.length), html`${g.items.slice(0, 2).map(([id, title], n) => html`${n ? ", " : ""}${lnk(title, `#/items/${id}`)}`)}${g.items.length > 2 ? `, and ${g.items.length - 2} more` : ""}`]))
    : html`<div class="empty-line">No disagreements in the last 30 days.</div>`;
  const rules = editing
    ? html`<div class="pad"><textarea class="area sans" name="rules" rows="5">${t.rules || ""}</textarea><div class="tune-btns" style="margin-top:8px">${btn("Cancel", { cls: "sm", data: { rcancel: "1" } })}${btn("Save…", { cls: "sm", kind: "primary", data: { rsave: "1" } })}</div></div>`
    : t.problem
      ? html`<div class="pad">${alert(`${"triage.md"} cannot be used.`, `${t.problem[0].toUpperCase()}${t.problem.slice(1)}. Triage of new items fails, with this reason, until you fix it.`, "bad")}${btn("Edit rules", { cls: "sm", icon: "edit", data: { redit: "1" } })}</div>`
      : t.rules && t.rules.trim()
        ? html`<div class="pad"><div class="mono" style="white-space:pre-wrap">${t.rules}</div><div class="tune-btns" style="margin-top:8px">${btn("Edit rules", { cls: "sm", icon: "edit", data: { redit: "1" } })}</div></div>`
        : html`<div class="empty-line">No rules yet: triage uses the AI tool's own judgement. Write one when you see it get something wrong above. ${btn("Write rules", { cls: "sm", icon: "edit", data: { redit: "1" } })}</div>`;
  return card({ icon: "sparkle", title: "Triage", aside: "how triage sets priority and owner on items you capture", id: "triage-card",
    body: html`${stats}<div class="pad"><b>Where triage and you disagreed</b> <span class="muted">(changed within 48 hours of triage)</span></div>${changes}
      <div class="pad"><b>Your rules</b> <span class="muted">· triage.md${t.version ? ` · version ${t.version}` : ""}</span></div>${rules}`,
    note: "Your rules go into every triage as yours; the item's own text stays fenced as data. Only your own edit of one item counts as a disagreement: bulk changes, runs and Hangar never do. Nothing is written for you." });
}

function wireTriage(slot, t) {
  const redraw = async (editing = false) => { const fresh = await api("/triage"); slot.innerHTML = v(triageCard(fresh, editing)); wireTriage(slot, fresh); };
  slot.querySelector("[data-redit]")?.addEventListener("click", () => { slot.innerHTML = v(triageCard(t, true)); wireTriage(slot, t); slot.querySelector('textarea[name="rules"]')?.focus(); });
  slot.querySelector("[data-rcancel]")?.addEventListener("click", () => redraw());
  slot.querySelector("[data-rsave]")?.addEventListener("click", async () => {
    const text = slot.querySelector('textarea[name="rules"]').value;
    try {
      const dry = await post("/triage/rules", { text, dry_run: true });
      const lines = dry.diff.split("\n").filter(Boolean).map((l) => [l[0] === "+" || l[0] === "-" ? l[0] : "", l.replace(/^[+-] ?/, "")]);
      const d = await dialog("Save your triage rules?", html`<div>Hangar writes <span class="mono">triage.md</span>; the next triage uses it.</div>${diff(lines)}`,
        html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Save", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "edit" });
      if (d?.act !== "yes") return;
      const done = await post("/triage/rules", { text, hash: dry.hash });
      toast(`Saved · triage.md${done.version ? ` · version ${done.version}` : ""}`, "ok");
      redraw();
    } catch (e) { toast(e.message, "bad"); }
  });
}

/** #14 slice 17: what Hangar suggested and what you answered, and your rules for proposals. */
const FAMILY = {
  "guideline.text": "Rules from your edits",
  "automation.steps": "Rules for a step",
  "automation.findings": "A rule for findings you drop",
  "trigger.schedule": "A slower schedule",
  "trigger.routine": "A schedule for what you start by hand",
  "alerts.digest": "A digest time from your decisions",
  "alerts.quiet": "Quiet hours from your own times",
  "lifecycle.stale_after_days": "A later reminder",
  "executor.model": "A cheaper model",
  "action.contract": "Tighter contracts",
  "capabilities.connectors": "Lower connector levels",
};
function analyseCard(a, editing = false) {
  const n = (x) => (x ? String(x) : "");
  const rows = a.tally.map((t) => [html`${FAMILY[t.family] || t.family}<div class="sub2 mono">${t.family}${t.family.includes(".contract") || t.family.includes(".connectors") ? ".*" : ""}</div>`, n(t.offered), n(t.taken), n(t.turned_down), n(t.put_back), n(t.waiting)]);
  const table = rows.length ? tbl(["Suggestion", ["Offered", "nw"], ["Taken", "nw"], ["Turned down", "nw"], ["Put back", "nw"], ["Waiting", "nw"]], rows) : html`<div class="empty-line">Hangar has suggested nothing in the last 180 days.</div>`;
  const reasons = a.reasons.length ? html`<div class="pad"><b>Your last reasons</b> <span class="muted">(as you wrote them)</span><div class="sub2">${a.reasons.map((r, i) => html`${i ? " · " : ""}“${r}”`)}</div></div>` : "";
  const rules = editing
    ? html`<div class="pad"><textarea class="area sans" name="arules" rows="4">${a.rules || ""}</textarea><div class="tune-btns" style="margin-top:8px">${btn("Cancel", { cls: "sm", data: { acancel: "1" } })}${btn("Save…", { cls: "sm", kind: "primary", data: { asave: "1" } })}</div></div>`
    : a.problem
      ? html`<div class="pad">${alert("analyse.md cannot be used.", `${a.problem}. Proposals fail, with this reason, until you fix it.`, "bad")}${btn("Edit rules", { cls: "sm", icon: "edit", data: { aedit: "1" } })}</div>`
      : a.rules && a.rules.trim()
        ? html`<div class="pad"><div class="mono" style="white-space:pre-wrap">${a.rules}</div><div class="tune-btns" style="margin-top:8px">${btn("Edit rules", { cls: "sm", icon: "edit", data: { aedit: "1" } })}</div></div>`
        : html`<div class="empty-line">No rules yet: proposals follow only each automation's own evidence. ${btn("Write rules", { cls: "sm", icon: "edit", data: { aedit: "1" } })}</div>`;
  return card({ icon: "sparkle", title: "What Hangar suggests", aside: "and what you answered, last 180 days", id: "analyse-card",
    body: html`${table}${reasons}<div class="pad"><b>Your rules for proposals</b> <span class="muted">· analyse.md${a.version ? ` · version ${a.version}` : ""}</span></div>${rules}`,
    note: html`Your rules go into every proposal Hangar asks a model for (rules from your edits, rules for a step) as yours. Schedules, reminders, models, contracts and connector levels are worked out from records with no model, so these rules do not change them: turn one off for an automation with <span class="mono">analyse: skip</span>. Counts come from your own clicks only.` });
}

function wireAnalyse(slot, a) {
  const redraw = async (editing = false) => { const fresh = await api("/analyse/answers"); slot.innerHTML = v(analyseCard(fresh, editing)); wireAnalyse(slot, fresh); };
  slot.querySelector("[data-aedit]")?.addEventListener("click", () => { slot.innerHTML = v(analyseCard(a, true)); wireAnalyse(slot, a); slot.querySelector('textarea[name="arules"]')?.focus(); });
  slot.querySelector("[data-acancel]")?.addEventListener("click", () => redraw());
  slot.querySelector("[data-asave]")?.addEventListener("click", async () => {
    const text = slot.querySelector('textarea[name="arules"]').value;
    try {
      const dry = await post("/analyse/rules", { text, dry_run: true });
      const lines = dry.diff.split("\n").filter(Boolean).map((l) => [l[0] === "+" || l[0] === "-" ? l[0] : "", l.replace(/^[+-] ?/, "")]);
      const d = await dialog("Save your rules for proposals?", html`<div>Hangar writes <span class="mono">analyse.md</span>; the next proposal uses it.</div>${diff(lines)}`,
        html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Save", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "edit" });
      if (d?.act !== "yes") return;
      const done = await post("/analyse/rules", { text, hash: dry.hash });
      toast(`Saved · analyse.md${done.version ? ` · version ${done.version}` : ""}`, "ok");
      redraw();
    } catch (e) { toast(e.message, "bad"); }
  });
}

export async function renderSettings(host) {
  const { detail } = layout(host, "canvas");
  let os = "macos";
  // Only the Away card is drawn again when it changes (another browser, the clock, this page's own send): the rest of
  // the page may hold a form someone is typing in (a profile value, the triage or analyse rules).
  const drawAway = async () => {
    const slot = detail.querySelector("#away-slot");
    if (!slot) return;
    const away = await api("/away");
    slot.innerHTML = v(awayCard(awayModel(away, os)));
  };
  const draw = async () => {
    const [meta, overview, sessions, profile, triage, answers, away, menubar] = await Promise.all([api("/meta"), api("/overview"), api("/sessions"), api("/profile"), api("/triage"), api("/analyse/answers"), api("/away"), api("/app/info").catch(() => ({ supported: false }))]);
    const s = meta.settings;
    os = meta.os;
    detail.innerHTML = v(html`
      ${head("Settings", [html`<span class="mono">${meta.home}</span>`, `v${meta.version}`], "Hangar is local-first: definitions are files in this folder (keep it in a local git repository if you like), and everything it records stays on this machine.")}
      <div id="away-slot">${awayCard(awayModel(away, meta.os))}</div>
      ${card({ icon: "settings", title: "Switches", body: html`<div class="pad stack">${toggle("Pause every schedule and event source (manual runs still work)", overview.paused_all, { name: "pause" })}</div>`, right: btn("Reload definitions", { icon: "refresh", cls: "sm", data: { reload: "1" } }) })}
      ${card({ icon: "server", title: "hangar.yaml", aside: "edit the file to change these", body: grid(4, [
        kv("Listens on", html`<span class="mono">${s.listen}</span>`), kv("Runs at once", s.max_concurrent_runs), kv("AI tools", html`${TOOLS[s.default_agent] || s.default_agent} (default) · ${lnk("manage", "#/agents")}`), kv("Triage", `${TOOLS[s.default_agent] || s.default_agent} · ${s.triage_model || (s.agents?.[s.default_agent] || {}).model || "its default model"}`),
        kv("Notifications", html`${s.notifications ? "on" : "off"} · ${lnk("Alerts", "#/alerts")}`), kv("Scheduler tick", `${s.tick_secs} s`), kv("Disk warning below", `${s.min_free_disk_gb} GB`), kv("Shell tools every run gets", s.baseline_tools.join(", ")),
        kv("A run may read", s.reads === "granted" ? html`only what it is given <span class="muted">(granted)</span> · ${lnk("see what it reads", "#/health")}` : html`anything not denied <span class="muted">(open)</span> · ${lnk("switch to granted…", "#/health")}`),
      ]) })}
      ${card({ icon: "pulse", title: "Friction log", id: "friction-link", aside: s.friction_log ? "recording on this machine only" : "off", right: lnk("See the numbers", "#/settings/friction"), body: html`<div class="pad">How much effort Hangar asks of you, measured as counts and times: never what a draft, item or search says. It never leaves this machine; turn it off with <span class="mono">friction_log: false</span> in hangar.yaml or on its page.</div>` })}
      <div id="menubar-slot">${menubarCard(menubar, meta.os)}</div>
      <div id="profile-slot">${profileCard(profile)}</div>
      <div id="triage-slot">${triageCard(triage)}</div>
      <div id="analyse-slot">${analyseCard(answers)}</div>
      ${card({ icon: "shield", title: "Sessions", tag: sessions.length, id: "sessions", right: btn("Sign out everywhere", { icon: "x", cls: "sm", data: { rotate: "1" } }), body: tbl(["Browser", ["Opened", "nw"], ["Last used", "nw"], ""], sessions.map((x) => [x.label, day(x.created_at), x.current ? "now" : `${fmtAge(x.last_used)} ago`, x.current ? html`<span class="muted">this one</span>` : x.scope === "app" ? html`<span class="muted">counts, capture and pause only</span>` : ""])), note: html`A browser gets a session from <span class="mono">hangar open</span>; one idle for 30 days ends. Signing out everywhere includes this browser.${sessions.some((x) => x.scope === "app") ? " It also ends the menu bar app’s session; the app signs in again by itself." : ""}` })}
      ${card({ icon: "folder", title: "Where things live", body: tbl(["Path", "Holds"], LAYOUT.map(([p, h]) => [html`<span class="mono">${p}</span>`, h])) })}
      ${card({ icon: "terminal", title: "From the terminal", body: html`<div class="pad">${code("hangar open              # this app, signed in (--rotate signs every browser out)\nhangar serve --open      # start Hangar and open it\nhangar check             # validate definitions and run every health check\nhangar verify [tool]     # what each AI tool enforces; check one on this machine\nhangar run <automation> -i name=value\nhangar init              # add the example definitions (keeps your files)", { lang: "text" })}</div>` })}`);
    detail.querySelector('input[name="pause"]').onchange = async (e) => {
      // Whatever happened, the switch is drawn from what the server says, never from the click.
      await setPausedAll(e.target.checked, { post, toast, refreshBadges, pausedText: "Everything paused" });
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
    wireMenubar(detail.querySelector("#menubar-slot"), draw);
    wireProfile(detail.querySelector("#profile-slot"), profile);
    wireTriage(detail.querySelector("#triage-slot"), triage);
    wireAnalyse(detail.querySelector("#analyse-slot"), answers);
    detail.querySelector("[data-reload]").onclick = async () => {
      let r;
      try {
        r = await post("/reload");
      } catch (e) {
        toast(`Couldn’t reload the definitions: ${e.message}`, "bad");
        return;
      }
      toast(`Reloaded: ${r.automations} automation(s), ${r.problems.length} problem(s)`, r.problems.length ? "warn" : "ok");
    };
  };
  await load(detail, draw, { skel: skelDetail(3), what: "settings" });
  wireAway(detail, drawAway);
  // Another browser (or the clock) changed it: the card shows what is true now.
  // Never under the owner's hands: a form they are typing in is left alone (a stale send is refused by the server).
  const off = onChange(["away"], () => { if (!document.activeElement?.closest?.("#away-card")) drawAway().catch(() => {}); }, 300);
  return () => off();
}
