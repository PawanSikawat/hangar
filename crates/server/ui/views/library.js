// The library: skills, guidelines and knowledge (what automations know and how
// they behave), connectors and actions (what they may touch and do).

import { api, post } from "../api.js";
import { html, v, ic, join, row, dhead, head, card, kv, grid, btn, empty, alert, skelRows, skelDetail, tbl, pill, tag, lnk, meta, chip, checkRing, ticks } from "../components.js";

/** "release-vote, pr-digest" as links to the automations. */
const autoLinks = (ids) => join(ids.map((a) => lnk(a, `#/automations/${a}`)), ", ");
import { layout, load, patch, ago, at, toast, hashFor, pageKeys } from "../page.js";
import { tagQuery, filterDefs, renderFilterBar, noMatch, wireNoMatch, tagLine, tagHref } from "../tags.js";

/** The list filter to carry into links, so opening an item keeps it. */
const keep = (query) => ({ tag: query.getAll("tag"), q: query.get("q") || "" });
const KEYS = html`<div class="keys"><span><kbd>j</kbd><kbd>k</kbd>move</span><span><kbd>/</kbd>filter</span><span><kbd>#</kbd>tag</span></div>`;
/** Whether the user is typing in the detail pane (a live reload must not redraw it then). */
const busy = (detail) => !!document.activeElement && detail.contains(document.activeElement);
import { onChange } from "../live.js";
import { setCrumbs } from "../shell.js";
import { md } from "../md.js";
import { descLine } from "../describe.js";

const TITLES = {
  skill: ["Skills", "How to do a task. Global skills are shared; local skills belong to one automation (in its skills/ folder). Each is a Claude Code skill, copied into every run that links it."],
  guideline: ["Guidelines", "How an automation must behave. They go into the agent's system prompt. Hard limits belong in an automation's capabilities and permissions, not here."],
};

/** Skills and guidelines: a list (global, then local per automation) and the document. */
export async function renderDocs(host, params, kind) {
  const { list, detail, select: selectPane } = layout(host, "split");
  let p = params;
  let docs = [];
  const plural = `${kind}s`;
  const [title, lede] = TITLES[kind];
  const icon = kind === "skill" ? "book" : "compass";
  const href = (d) => hashFor(`#/${plural}/${d.id}`, { ...keep(p.query), automation: d.local ? d.automation : "" });
  let tagEditor = null;

  list.innerHTML = v(html`<div class="list-top"></div><div class="rows"></div>${KEYS}`);
  const topEl = list.querySelector(".list-top");
  const rowsEl = list.querySelector(".rows");

  async function refresh() {
    docs = await api(`/${plural}`);
    const f = tagQuery(p.query);
    renderFilterBar(topEl, docs, f);
    if (!docs.length) {
      patch(rowsEl, empty(`No ${plural} yet.`, "", { icon }));
      return;
    }
    const shown = filterDefs(docs, f);
    if (!shown.length) {
      patch(rowsEl, noMatch(f, icon));
      wireNoMatch(rowsEl);
      return;
    }
    const sel = p.id ? `${p.id}@${p.query.get("automation") || ""}` : "";
    patch(rowsEl, shown.map((d) => row(ic(icon, "i ri"), html`<a href="${href(d)}">${d.name}</a>`, "", meta([d.local ? `local to ${d.automation}` : "global", ...d.tags.map((t) => `#${t}`), d.description]), { on: `${d.id}@${d.automation || ""}` === sel, id: `${d.id}@${d.automation || ""}` })));
  }

  rowsEl.addEventListener("click", (e) => {
    const r = e.target.closest(".row");
    if (!r || e.target.closest("a")) return;
    const d = docs.find((x) => `${x.id}@${x.automation || ""}` === r.dataset.id);
    if (d) location.hash = href(d);
  });

  async function showDetail() {
    selectPane(!!p.id);
    if (!p.id) {
      tagEditor = null;
      setCrumbs(["Build", title]);
      detail.innerHTML = v(html`${head(title, [], lede)}${docs.length ? empty(`Select a ${kind}`, "", { icon: kind === "skill" ? "book" : "compass" }) : empty(`No ${plural} yet`, kind === "skill" ? "Add skills/<id>/SKILL.md to your Hangar home, or skills/ inside an automation for a local one." : "Add guidelines/<id>.md to your Hangar home, or guidelines/ inside an automation for a local one.", { icon: kind === "skill" ? "book" : "compass" })}`);
      return;
    }
    const owner = p.query.get("automation");
    const d = await load(detail, () => api(`/${plural}/${p.id}${owner ? `?automation=${owner}` : ""}`), { skel: skelDetail(2), what: `this ${kind}` });
    if (!d) return;
    setCrumbs(["Build", { label: title, href: `#/${plural}` }, d.name]);
    detail.innerHTML = v(html`
      ${dhead(html`${tag(d.local ? `local to ${d.automation}` : "global")}`, "", { href: `#/${plural}`, label: title })}
      ${head(d.name, [html`<span class="mono">${d.path}</span>`, d.used_by.length ? html`<span>used by ${autoLinks(d.used_by)}</span>` : "not used by any automation"], d.description)}
      <div class="descline-host"></div>
      <div class="tagline-host"></div>
      ${card({ icon, title: kind === "skill" ? "SKILL.md" : "Guideline", body: html`<div class="md">${md(d.body)}</div>` })}`);
    descLine(detail.querySelector(".descline-host"), d.description_status, { kind, id: d.id, automation: owner || null }, { onChange: () => showDetail() });
    tagEditor = tagLine(detail.querySelector(".tagline-host"), {
      tags: d.tags,
      endpoint: `/${plural}/${d.id}/tags${owner ? `?automation=${owner}` : ""}`,
      filterHref: tagHref(`#/${plural}`),
      file: d.path,
      onSaved: () => refresh(),
    });
  }

  rowsEl.innerHTML = v(skelRows(4));
  await load(rowsEl, refresh, { what: plural });
  await showDetail();
  const stop = onChange(["registry", "description"], async () => { await refresh(); if (!busy(detail)) await showDetail(); });
  const stopKeys = pageKeys({ "#": () => tagEditor?.edit() });
  return { async update(next) { p = next; await refresh(); await showDetail(); }, teardown() { stop(); stopKeys(); } };
}

/** Knowledge packs: sources, freshness, who uses them, refresh. */
export async function renderKnowledge(host, params) {
  const { list, detail, select: selectPane } = layout(host, "split");
  let p = params;
  let packs = [];
  let tagEditor = null;
  const href = (id) => hashFor(`#/knowledge/${id}`, keep(p.query));
  list.innerHTML = v(html`<div class="list-top"></div><div class="rows"></div>${KEYS}`);
  const topEl = list.querySelector(".list-top");
  const rowsEl = list.querySelector(".rows");

  async function refresh() {
    packs = await api("/knowledge");
    const f = tagQuery(p.query);
    renderFilterBar(topEl, packs, f);
    if (!packs.length) {
      patch(rowsEl, empty("No knowledge packs yet.", "", { icon: "layers" }));
      return;
    }
    const shown = filterDefs(packs, f, (k) => `${k.name} ${k.id} ${k.description} ${k.purpose}`);
    if (!shown.length) {
      patch(rowsEl, noMatch(f, "layers"));
      wireNoMatch(rowsEl);
      return;
    }
    patch(rowsEl, shown.map((k) => row(checkRing(k.state.error ? "warn" : k.stale ? "warn" : k.sources.some((s) => s.exists === false) ? "fail" : "pass"),
      html`<a href="${href(k.id)}">${k.name}</a>`, k.last_fresh ? ago(k.last_fresh) : "", meta([`trust ${k.trust}`, `${k.sources.length} source(s)`, k.stale ? "stale" : "", k.used_by.length ? `used by ${k.used_by.length}` : "unused", ...k.tags.map((t) => `#${t}`)]), { on: k.id === p.id, id: k.id })));
  }
  rowsEl.addEventListener("click", (e) => { const r = e.target.closest(".row"); if (r && !e.target.closest("a")) location.hash = href(r.dataset.id); });

  async function showDetail() {
    selectPane(!!p.id);
    if (!p.id) {
      tagEditor = null;
      setCrumbs(["Build", "Knowledge"]);
      detail.innerHTML = v(html`${head("Knowledge", [], "Deep, changing context an automation can consult: a codebase, a project's principles, notes. Sources are read-only to agents, unless an automation grants the folder write itself. Git sources can refresh on a schedule; distilling notes from them is an automation's job.")}${packs.length ? empty("Select a knowledge pack", "", { icon: "layers" }) : empty("No knowledge packs yet", "Add knowledge/<id>/knowledge.yaml naming its sources: git clones, folders or URLs.", { icon: "layers" })}`);
      return;
    }
    const k = await load(detail, () => api(`/knowledge/${p.id}`), { skel: skelDetail(2), what: "this knowledge pack" });
    if (!k) return;
    setCrumbs(["Build", { label: "Knowledge", href: "#/knowledge" }, k.name]);
    detail.innerHTML = v(html`
      ${dhead(html`${k.sources.some((x) => x.exists === false) ? pill("source missing", "bad") : !k.last_fresh ? pill("never refreshed") : pill(k.stale ? "stale" : "fresh", k.stale ? "warn" : "ok")}${tag(`trust ${k.trust}`)}`, btn("Refresh now", { icon: "refresh", data: { refresh: "1" } }), { href: "#/knowledge", label: "Knowledge" })}
      ${head(k.name, [k.last_fresh ? html`fresh as of ${at(k.last_fresh)}` : "never refreshed", k.refresh ? html`refreshes on <span class="mono">${k.refresh}</span>` : "no refresh schedule", k.max_staleness_hours ? `stale after ${k.max_staleness_hours} h` : ""], k.description || k.purpose)}
      <div class="descline-host"></div>
      <div class="tagline-host"></div>
      ${k.state.error ? alert("The last refresh failed.", ticks(k.state.error), "warn") : ""}
      ${k.sources.some((x) => x.exists === false) ? alert("A source is missing.", "Automations that link this pack fail their health check until it is back.", "bad") : ""}
      ${card({ icon: "folder", title: "Sources", body: tbl(["Kind", "Where", "Present"], k.sources.map((s) => [s.kind, html`<span class="mono">${s.path || s.label}</span>`, s.exists == null ? "—" : s.exists ? html`<span class="ok">yes</span>` : html`<span class="bad">missing</span>`])) })}
      ${card({ icon: "bot", title: "Used by", body: k.used_by.length ? html`<div class="pad chipset">${k.used_by.map((a) => lnk(a, `#/automations/${a}`))}</div>` : html`<div class="empty-line">No automation links it yet.</div>` })}
      ${k.state.versions?.length ? card({ icon: "layers", title: "Versions", aside: "the last 7; runs record the one they read", body: tbl(["Version", "Since", "Read by"], k.state.versions.map((x) => [
        html`<span class="mono">${x.version}</span>${x.version === k.state.version ? html` ${pill("current", "ok")}` : ""}`,
        at(x.since),
        k.read_by?.[x.version] ? `${k.read_by[x.version]} run(s)` : "—",
      ])) }) : ""}
      ${card({ title: "Refresh history", body: grid(3, [kv("Last attempt", k.state.last_attempt_at ? at(k.state.last_attempt_at) : "—"), kv("Last success", k.state.refreshed_at ? at(k.state.refreshed_at) : "—"), kv("Purpose", k.purpose || "—")]) })}`);
    descLine(detail.querySelector(".descline-host"), k.description_status, { kind: "knowledge", id: k.id }, { onChange: () => showDetail() });
    tagEditor = tagLine(detail.querySelector(".tagline-host"), {
      tags: k.tags,
      endpoint: `/knowledge/${k.id}/tags`,
      filterHref: tagHref("#/knowledge"),
      file: `knowledge/${k.id}/knowledge.yaml`,
      onSaved: () => refresh(),
    });
    detail.querySelector("[data-refresh]").onclick = async () => {
      toast("Refreshing…", "info");
      try { const r = await post(`/knowledge/${k.id}/refresh`); toast(r.detail); } catch (e) { toast(e.message, "bad"); }
      showDetail();
    };
  }

  rowsEl.innerHTML = v(skelRows(3));
  await load(rowsEl, refresh, { what: "knowledge" });
  await showDetail();
  const stop = onChange(["knowledge", "registry", "description"], async () => { await refresh(); if (!busy(detail)) await showDetail(); });
  const stopKeys = pageKeys({ "#": () => tagEditor?.edit() });
  return { async update(next) { p = next; await refresh(); await showDetail(); }, teardown() { stop(); stopKeys(); } };
}

/** Connectors: what each access level grants, and who uses them. */
export async function renderConnectors(host) {
  const { detail } = layout(host, "canvas");
  const draw = async () => {
    const cs = await load(detail, () => api("/connectors"), { skel: skelDetail(2), what: "connectors" });
    if (!cs) return;
    detail.innerHTML = v(html`
      ${head("Connectors", [html`defined in <span class="mono">connectors.yaml</span>`], "Services automations may use. An automation asks for one at a level (read, draft, write, destructive); levels are cumulative, and only the tools listed up to that level are allowed.")}
      ${cs.length ? cs.map((c) => card({ icon: "plug", title: c.name, tag: c.id, aside: c.description, right: c.check ? html`<span class="muted">checked by</span> <span class="mono">${c.check.command.join(" ")}</span>` : html`<span class="muted">no check: unverified</span>`,
        body: tbl(["Level", "Grants"], Object.entries(c.levels).map(([lvl, tools]) => [pill(lvl, lvl === "read" ? "" : lvl === "destructive" ? "bad" : "warn"), html`<span class="chipset">${tools.map((t) => chip(t, "mono"))}</span>`])),
        note: c.used_by.length ? html`Used by ${autoLinks(c.used_by)}` : "Not used by any automation." })) : empty("No connectors.", "Define services in connectors.yaml.", { icon: "plug" })}`);
  };
  await draw();
  return onChange(["registry"], draw);
}

/** Actions: the outward actions an approved draft can carry out. */
export async function renderActions(host) {
  const { detail } = layout(host, "canvas");
  const draw = async () => {
    const as = await load(detail, () => api("/actions"), { skel: skelDetail(2), what: "actions" });
    if (!as) return;
    detail.innerHTML = v(html`
      ${head("Actions", [html`defined in <span class="mono">actions.yaml</span>`], "Automations never act outward themselves. They propose drafts naming one of these actions; each automation's permissions decide whether it runs automatically, waits in your inbox, or is refused. A contract is checked by Hangar on every draft: one that breaks it is refused, whatever the policy.")}
      ${as.length ? card({ icon: "send", title: "Actions", body: tbl(["Action", "Kind", "Runs", "Contract", "Policy per automation"], as.map((a) => [
        html`<b>${a.name}</b> <span class="muted mono">${a.id}</span><div class="muted">${a.description}</div>`,
        a.kind,
        a.command ? html`<span class="mono">${a.command.join(" ")}</span>` : a.delivery || "you, by hand",
        a.contract.length ? html`<span class="chipset">${a.contract.map((r) => html`<span class="chip">${r}</span>`)}</span>` : html`<span class="muted">none</span>`,
        html`<span class="chipset">${Object.entries(a.policies).map(([auto, pol]) => html`<span class="chip">${auto}: <b class="${pol === "auto" ? "warn" : ""}">${pol}</b></span>`)}</span>`,
      ])) }) : empty("No actions.", "Define outward actions in actions.yaml.", { icon: "send" })}`);
  };
  await draw();
  return onChange(["registry"], draw);
}
