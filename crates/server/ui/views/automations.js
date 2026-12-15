// Automations: each one with everything it links (skills, knowledge,
// guidelines, connectors, actions), what it may do, its health and its runs.

import { api, post } from "../api.js";
import {
  html, raw, v, row, dhead, head, card, btn, input, empty, alert, skelRows, skelDetail, tbl, pill, tag, lnk, label, meta, chip,
  checkRing, checkPill, runPill, field, checkRows, failingChecks, ticks,
} from "../components.js";
import { layout, load, patch, hashFor, ago, dialog, toast, pageKeys } from "../page.js";
import { onChange } from "../live.js";
import { setCrumbs } from "../shell.js";
import { md } from "../md.js";
import { fmtIn } from "../utils.js";
import { tagQuery, filterDefs, renderFilterBar, noMatch, wireNoMatch, tagLine, tagHref } from "../tags.js";

const POLICY_TONE = { auto: "warn", approve: "ok", never: "" };

export async function renderAutomations(host, params) {
  const { list, detail, select: selectPane } = layout(host, "split");
  let p = params;
  let autos = [];

  list.innerHTML = v(html`<div class="list-top"></div><div class="rows"></div><div class="keys"><span><kbd>j</kbd><kbd>k</kbd>move</span><span><kbd>r</kbd>run</span><span><kbd>h</kbd>check health</span><span><kbd>#</kbd>tag</span></div>`);
  const topEl = list.querySelector(".list-top");
  const rowsEl = list.querySelector(".rows");
  let tagEditor = null;

  async function refresh() {
    autos = await api("/automations");
    const f = tagQuery(p.query);
    renderFilterBar(topEl, autos, f);
    if (!autos.length) {
      patch(rowsEl, empty("No automations yet.", "", { icon: "bot" }));
      return;
    }
    const shown = filterDefs(autos, f, (a) => `${a.name} ${a.id} ${a.description || ""} ${a.trigger.kind}`);
    if (!shown.length) {
      patch(rowsEl, noMatch(f, "bot"));
      wireNoMatch(rowsEl);
      return;
    }
    patch(rowsEl, shown.map((a) => row(
      checkRing(a.broken ? "fail" : a.health || "skip"),
      html`<a href="${hashFor(`#/automations/${a.id}`, p.query)}">${a.name}</a>`,
      a.last_run ? ago(a.last_run.created_at) : "",
      meta([a.broken ? "cannot load" : a.trigger.kind, a.state.paused ? "paused" : "", !a.enabled && !a.broken ? "disabled" : "", a.problems ? `${a.problems} problem(s)` : "", ...a.tags.map((t) => `#${t}`)]),
      { on: a.id === p.id, id: a.id },
    )));
  }

  rowsEl.addEventListener("click", (e) => {
    const r = e.target.closest(".row");
    if (r && !e.target.closest("a")) location.hash = hashFor(`#/automations/${r.dataset.id}`, p.query);
  });

  async function startRun(a) {
    const inputs = a.spec?.inputs || [];
    let values = {};
    if (inputs.length) {
      const r = await dialog(`Run ${a.name}`, html`<div class="form one" style="padding:0">${inputs.map((i) => field(i.name, input(i.default || "", { name: i.name, ph: i.description || "" }), { req: i.required, help: i.description, code: true }))}</div>`,
        html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Run", { kind: "primary", icon: "play", data: { act: "yes" } })}`, { icon: "play" });
      if (!r || r.act !== "yes") return;
      values = Object.fromEntries(Object.entries(r.values).filter(([, x]) => x !== ""));
    }
    try {
      const run = await post(`/automations/${a.id}/runs`, { inputs: values });
      toast("Run started", "ok", { href: `#/runs/${run.id}`, label: "Watch it" });
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  async function checkHealth(id) {
    toast("Checking…", "info");
    try { await post(`/automations/${id}/health`); } catch (e) { toast(e.message, "bad"); }
    await showDetail();
  }

  function renderDetail(a) {
    setCrumbs(["Build", { label: "Automations", href: "#/automations" }, a.name]);
    const s = a.spec;
    const caps = s.capabilities;
    const report = a.health_report;
    const facts = [
      a.trigger.detail,
      a.trigger.next ? html`next ${fmtIn(a.trigger.next)}` : "",
      `${a.executor} executor`,
      a.state.paused ? html`<span class="warn">paused</span>` : "",
      !a.enabled ? html`<span class="warn">disabled</span>` : "",
      a.state.last_polled_at ? html`polled ${ago(a.state.last_polled_at, " ago")}` : "",
      html`<span class="mono">${a.dir}</span>`,
    ];
    const docRows = (docs, kind) => docs.length ? html`<div class="links">${docs.map((d) => html`<a class="link-row" href="${d.local ? `#/${kind}s/${d.id}?automation=${a.id}` : `#/${kind}s/${d.id}`}"><b>${d.name}</b>${tag(d.local ? "local" : "global")}<span class="d">${d.description}</span></a>`)}</div>` : html`<div class="empty-line">None linked.</div>`;
    const connectors = a.connectors.length ? html`<div class="links">${a.connectors.map((c) => html`<div class="link-row"><b>${c.name}</b>${pill(c.level, c.level === "read" ? "" : c.level === "destructive" ? "bad" : "warn")}<div class="tools">${c.defined ? c.tools.map((t) => chip(t, "mono")) : html`<span class="bad">not defined in connectors.yaml</span>`}</div></div>`)}</div>` : html`<div class="empty-line">No connectors.</div>`;
    const actions = tbl(["Action", "Kind", "Policy"], a.actions.map((x) => [lnk(x.name, "#/actions"), x.kind, pill(x.policy, POLICY_TONE[x.policy])]));
    const capRows = [
      ...caps.tools.map((t) => ["tool", typeof t === "string" ? t : `${t.name} (${t.allow.join(", ")})`]),
      ...Object.entries(caps.paths).map(([path, acc]) => [`path · ${acc}`, path]),
      ...caps.network.map((h) => ["network", h]),
    ];
    const checks = report ? checkRows(report.checks) : html`<div class="empty-line">Not checked yet.</div>`;
    const active = (r) => r.status === "running" || r.status === "queued";
    const runs = a.runs.map((r) => ({ cells: [runPill(r.status), html`${lnk(r.title, `#/runs/${r.id}`)}<span class="sub2">${label(r.trigger)}${active(r) || r.closure === "closed" ? "" : ` · ${label(r.closure)}`}</span>`, ago(r.created_at)], href: `#/runs/${r.id}` }));
    const steps = s.steps.length ? html`<div class="steplist">${s.steps.map((st) => html`<div class="st-i"><b>${st.title}</b>${st.instructions ? html`<p>${st.instructions}</p>` : ""}</div>`)}</div>` : s.executor.type === "command" ? html`<div class="empty-line">No steps; the command does the work: <span class="mono">${(s.executor.command || []).join(" ")}</span></div>` : html`<div class="empty-line">No steps; ${a.runbook ? "the runbook guides the agent" : "the description is the whole task"}.</div>`;
    detail.innerHTML = v(html`
      ${dhead(html`${checkPill(report ? report.status : a.health || "skip")}${tag(a.trigger.kind)}`,
        html`${btn("Check health", { icon: "pulse", data: { health: "1" }, kbd: "h" })}${a.trigger.kind === "event" ? btn("Poll now", { icon: "refresh", data: { poll: "1" } }) : ""}${a.trigger.kind !== "manual" ? btn(a.state.paused ? "Resume" : "Pause", { icon: a.state.paused ? "play" : "pause", data: { pause: "1" } }) : ""}${btn("Run", { kind: "primary", icon: "play", data: { run: "1" }, kbd: "r" })}`,
        { href: hashFor("#/automations", p.query), label: "Automations" })}
      ${head(a.name, facts, a.description)}
      <div class="tagline-host"></div>
      ${report && report.status === "fail" ? alert("Runs are blocked until the failing checks pass.", failingChecks(report.checks), "bad", btn("Check again", { icon: "refresh", cls: "sm", data: { health: "1" } })) : ""}
      ${a.problems.length ? alert(`${a.problems.length} problem(s) in the definition`, html`${a.problems.map((x) => html`<div>${ticks(x.message)} <span class="muted">(${x.file})</span></div>`)}`, "bad") : ""}
      ${a.state.last_error ? alert("The trigger's last attempt failed.", ticks(a.state.last_error), "warn") : ""}
      <div class="two">
        <div class="stack">
          ${card({ icon: "logs", title: "Steps", tag: s.steps.length || "", body: steps })}
          ${a.runbook ? html`<details class="card fold"><summary class="h">${raw('<svg class="i" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>')}<b>Runbook</b><span class="muted">${s.runbook}</span></summary><div class="md">${md(a.runbook)}</div></details>` : ""}
          ${s.on_finding.length ? card({ icon: "alert", title: "When it finds something", body: tbl(["When", "Then"], s.on_finding.map((f) => [f.when, f.then])) }) : ""}
          ${card({ icon: "runs", title: "Recent runs", right: lnk("all runs", hashFor("#/runs", { automation: a.id })), body: runs.length ? tbl(["Status", "Run", ["Started", "nw"]], runs) : html`<div class="empty-line">Never run.</div>` })}
          ${a.cases.length ? card({ icon: "case", title: "Active cases", tag: a.cases.length, body: tbl(["Case", "Updated"], a.cases.map((c) => ({ cells: [lnk(c.title, `#/cases/${c.id}`), ago(c.updated_at)], href: `#/cases/${c.id}` }))) }) : ""}
          ${card({ icon: "pulse", title: "Health", aside: report ? `checked ${report.checked_at ? new Date(report.checked_at).toLocaleTimeString() : ""}` : "", body: checks })}
        </div>
        <div class="stack">
          ${card({ icon: "book", title: "Skills", tag: a.skills.length || "", body: docRows(a.skills, "skill") })}
          ${card({ icon: "layers", title: "Knowledge", tag: a.knowledge.length || "", body: a.knowledge.length ? html`<div class="links">${a.knowledge.map((k) => html`<a class="link-row" href="#/knowledge/${k.id}"><b>${k.name}</b>${tag(`trust ${k.trust}`)}<span class="d">${k.purpose}</span></a>`)}</div>` : html`<div class="empty-line">None linked.</div>` })}
          ${card({ icon: "compass", title: "Guidelines", tag: a.guidelines.length || "", body: docRows(a.guidelines, "guideline") })}
          ${card({ icon: "plug", title: "Connectors", tag: a.connectors.length || "", body: connectors })}
          ${card({ icon: "send", title: "Permissions", aside: `default: ${s.permissions.default}`, body: a.actions.length ? actions : html`<div class="empty-line">No actions defined in actions.yaml.</div>`, note: "auto runs without asking · approve waits in the inbox · never is refused" })}
          ${card({ icon: "shield", title: "Capabilities", tag: capRows.length || "", body: capRows.length ? tbl(["Kind", "Grant"], capRows.map(([k, x]) => [k, html`<span class="mono">${x}</span>`])) : html`<div class="empty-line">Nothing beyond reading its workspace.</div>` })}
          <details class="card fold"><summary class="h">${raw('<svg class="i" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>')}<b>What Claude may do</b><span class="muted">${a.confinement.allow.length} allowed · ${a.confinement.deny.length} denied</span></summary>
            <div class="pad stack"><div><small class="muted">Allowed tools and rules</small><div class="chipset" style="margin-top:6px">${a.confinement.allow.map((t) => chip(t, "mono"))}</div></div>
            ${a.confinement.deny.length ? html`<div><small class="muted">Denied</small><div class="chipset" style="margin-top:6px">${a.confinement.deny.map((t) => chip(t, "mono"))}</div></div>` : ""}
            ${a.confinement.add_dirs.length ? html`<div><small class="muted">Directories it can reach</small><div class="chipset" style="margin-top:6px">${a.confinement.add_dirs.map((t) => chip(t, "mono"))}</div></div>` : ""}
            <span class="muted">Anything else is denied by Claude Code (permission mode dontAsk), except the read-only commands Claude Code itself treats as safe (such as <code>whoami</code>). Writing, network access and connector tools are only what is listed.</span></div></details>
        </div>
      </div>`);
    detail.querySelector("[data-run]").onclick = () => startRun(a);
    detail.querySelectorAll("[data-health]").forEach((b) => (b.onclick = () => checkHealth(a.id)));
    tagEditor = tagLine(detail.querySelector(".tagline-host"), {
      tags: a.tags,
      endpoint: `/automations/${a.id}/tags`,
      filterHref: tagHref("#/automations"),
      file: `automations/${a.id}/automation.yaml`,
      onSaved: (tags) => { a.tags = tags; refresh(); },
    });
    detail.querySelector("[data-poll]")?.addEventListener("click", async () => {
      try { const runs = await post(`/automations/${a.id}/poll`); toast(runs.length ? `${runs.length} new run(s)` : "No new events", "info"); } catch (e) { toast(e.message, "bad"); }
    });
    detail.querySelector("[data-pause]")?.addEventListener("click", async () => {
      await post(`/automations/${a.id}/pause`, { paused: !a.state.paused });
      toast(a.state.paused ? "Resumed" : "Paused", a.state.paused ? "ok" : "warn");
      showDetail();
    });
  }

  let current = null;
  async function showDetail() {
    selectPane(!!p.id);
    if (!p.id) {
      current = null;
      tagEditor = null;
      detail.innerHTML = v(autos.length
        ? empty("Select an automation", "You will see its trigger, steps, linked skills, knowledge and guidelines, what it may do, its health and its runs.", { icon: "bot" })
        : empty("Nothing here yet.", "An automation is a folder: automations/<id>/automation.yaml, with an optional runbook, skills/ and guidelines/. Run hangar init to start from two examples.", { icon: "bot" }));
      return;
    }
    const broken = autos.find((x) => x.id === p.id && x.broken);
    if (broken) {
      setCrumbs(["Build", { label: "Automations", href: "#/automations" }, p.id]);
      const h = await post(`/automations/${p.id}/health`).catch(() => null);
      detail.innerHTML = v(html`${head(p.id, ["cannot load"])}${alert("This automation's definition cannot be loaded.", h ? html`${h.checks.map((c) => html`<div>${ticks(c.detail)}${c.remedy ? html` <span class="muted">${ticks(c.remedy)}</span>` : ""}</div>`)}` : "", "bad")}`);
      return;
    }
    const a = await load(detail, () => api(`/automations/${p.id}`), { skel: skelDetail(4), what: "this automation" });
    if (a) { current = a; renderDetail(a); }
  }

  const target = () => {
    const id = document.querySelector("#view .list .row.kb")?.dataset.id;
    return id && id !== current?.id ? autos.find((x) => x.id === id) : current;
  };
  const stopKeys = pageKeys({
    "#": () => tagEditor?.edit(),
    r: async () => {
      const t = target();
      if (!t) return;
      startRun(t.spec ? t : await api(`/automations/${t.id}`));
    },
    h: () => { const t = target(); if (t) checkHealth(t.id); },
  });

  rowsEl.innerHTML = v(skelRows(4));
  await load(rowsEl, refresh, { what: "automations" });
  await showDetail();
  const stop = onChange(["run", "registry", "health", "trigger", "case"], async (c) => {
    await refresh();
    const isBroken = autos.some((x) => x.id === p.id && x.broken);
    if (p.id && !isBroken && !(document.activeElement && detail.contains(document.activeElement))) {
      const open = [...detail.querySelectorAll("details[open]")].map((d) => d.querySelector("b")?.textContent);
      const a = await api(`/automations/${p.id}`).catch(() => null);
      if (a) {
        current = a;
        renderDetail(a);
        detail.querySelectorAll("details").forEach((d) => { if (open.includes(d.querySelector("b")?.textContent)) d.open = true; });
      }
    }
  }, 600);
  return {
    async update(next) {
      p = next;
      await refresh();
      await showDetail();
    },
    teardown() { stop(); stopKeys(); },
  };
}

