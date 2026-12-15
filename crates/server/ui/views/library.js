// The library: skills, guidelines and knowledge (what automations know and how
// they behave), connectors and actions (what they may touch and do).

import { api, post } from "../api.js";
import { html, v, ic, join, row, dhead, head, card, kv, grid, btn, empty, alert, skelRows, skelDetail, tbl, pill, tag, lnk, meta, chip, checkRing, ticks } from "../components.js";

/** "release-vote, pr-digest" as links to the automations. */
const autoLinks = (ids) => join(ids.map((a) => lnk(a, `#/automations/${a}`)), ", ");
import { layout, load, patch, ago, at, toast } from "../page.js";
import { onChange } from "../live.js";
import { setCrumbs } from "../shell.js";
import { md } from "../md.js";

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
  const href = (d) => (d.local ? `#/${plural}/${d.id}?automation=${d.automation}` : `#/${plural}/${d.id}`);

  list.innerHTML = v(html`<div class="rows"></div>`);
  const rowsEl = list.querySelector(".rows");

  async function refresh() {
    docs = await api(`/${plural}`);
    if (!docs.length) {
      patch(rowsEl, empty(`No ${plural} yet.`, "", { icon: kind === "skill" ? "book" : "compass" }));
      return;
    }
    const sel = p.id ? `${p.id}@${p.query.get("automation") || ""}` : "";
    patch(rowsEl, docs.map((d) => row(ic(kind === "skill" ? "book" : "compass", "i ri"), html`<a href="${href(d)}">${d.name}</a>`, "", meta([d.local ? `local to ${d.automation}` : "global", d.description]), { on: `${d.id}@${d.automation || ""}` === sel, id: `${d.id}@${d.automation || ""}` })));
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
      ${card({ icon: kind === "skill" ? "book" : "compass", title: kind === "skill" ? "SKILL.md" : "Guideline", body: html`<div class="md">${md(d.body)}</div>` })}`);
  }

  rowsEl.innerHTML = v(skelRows(4));
  await load(rowsEl, refresh, { what: plural });
  await showDetail();
  const stop = onChange(["registry"], async () => { await refresh(); await showDetail(); });
  return { async update(next) { p = next; await refresh(); await showDetail(); }, teardown: stop };
}

/** Knowledge packs: sources, freshness, who uses them, refresh. */
export async function renderKnowledge(host, params) {
  const { list, detail, select: selectPane } = layout(host, "split");
  let p = params;
  let packs = [];
  list.innerHTML = v(html`<div class="rows"></div>`);
  const rowsEl = list.querySelector(".rows");

  async function refresh() {
    packs = await api("/knowledge");
    if (!packs.length) {
      patch(rowsEl, empty("No knowledge packs yet.", "", { icon: "layers" }));
      return;
    }
    patch(rowsEl, packs.map((k) => row(checkRing(k.state.error ? "warn" : k.stale ? "warn" : k.sources.some((s) => s.exists === false) ? "fail" : "pass"),
      html`<a href="#/knowledge/${k.id}">${k.name}</a>`, k.last_fresh ? ago(k.last_fresh) : "", meta([`trust ${k.trust}`, `${k.sources.length} source(s)`, k.stale ? "stale" : "", k.used_by.length ? `used by ${k.used_by.length}` : "unused"]), { on: k.id === p.id, id: k.id })));
  }
  rowsEl.addEventListener("click", (e) => { const r = e.target.closest(".row"); if (r && !e.target.closest("a")) location.hash = `#/knowledge/${r.dataset.id}`; });

  async function showDetail() {
    selectPane(!!p.id);
    if (!p.id) {
      setCrumbs(["Build", "Knowledge"]);
      detail.innerHTML = v(html`${head("Knowledge", [], "Deep, changing context an automation can consult: a codebase, a project's principles, notes. Sources are read-only to agents. Git sources can refresh on a schedule; distilling notes from them is an automation's job.")}${packs.length ? empty("Select a knowledge pack", "", { icon: "layers" }) : empty("No knowledge packs yet", "Add knowledge/<id>/knowledge.yaml naming its sources: git clones, folders, files or URLs.", { icon: "layers" })}`);
      return;
    }
    const k = await load(detail, () => api(`/knowledge/${p.id}`), { skel: skelDetail(2), what: "this knowledge pack" });
    if (!k) return;
    setCrumbs(["Build", { label: "Knowledge", href: "#/knowledge" }, k.name]);
    detail.innerHTML = v(html`
      ${dhead(html`${k.sources.some((x) => x.exists === false) ? pill("source missing", "bad") : !k.last_fresh ? pill("never refreshed") : pill(k.stale ? "stale" : "fresh", k.stale ? "warn" : "ok")}${tag(`trust ${k.trust}`)}`, btn("Refresh now", { icon: "refresh", data: { refresh: "1" } }), { href: "#/knowledge", label: "Knowledge" })}
      ${head(k.name, [k.last_fresh ? html`fresh as of ${at(k.last_fresh)}` : "never refreshed", k.refresh ? html`refreshes on <span class="mono">${k.refresh}</span>` : "no refresh schedule", k.max_staleness_hours ? `stale after ${k.max_staleness_hours} h` : ""], k.purpose || k.description)}
      ${k.state.error ? alert("The last refresh failed.", ticks(k.state.error), "warn") : ""}
      ${k.sources.some((x) => x.exists === false) ? alert("A source is missing.", "Automations that link this pack fail their health check until it is back.", "bad") : ""}
      ${card({ icon: "folder", title: "Sources", body: tbl(["Kind", "Where", "Present"], k.sources.map((s) => [s.kind, html`<span class="mono">${s.path || s.label}</span>`, s.exists == null ? "—" : s.exists ? html`<span class="ok">yes</span>` : html`<span class="bad">missing</span>`])) })}
      ${card({ icon: "bot", title: "Used by", body: k.used_by.length ? html`<div class="pad chipset">${k.used_by.map((a) => lnk(a, `#/automations/${a}`))}</div>` : html`<div class="empty-line">No automation links it yet.</div>` })}
      ${card({ title: "Refresh history", body: grid(3, [kv("Last attempt", k.state.last_attempt_at ? at(k.state.last_attempt_at) : "—"), kv("Last success", k.state.refreshed_at ? at(k.state.refreshed_at) : "—"), kv("Description", k.description || "—")]) })}`);
    detail.querySelector("[data-refresh]").onclick = async () => {
      toast("Refreshing…", "info");
      try { const r = await post(`/knowledge/${k.id}/refresh`); toast(r.detail); } catch (e) { toast(e.message, "bad"); }
      showDetail();
    };
  }

  rowsEl.innerHTML = v(skelRows(3));
  await load(rowsEl, refresh, { what: "knowledge" });
  await showDetail();
  const stop = onChange(["knowledge", "registry"], async () => { await refresh(); await showDetail(); });
  return { async update(next) { p = next; await refresh(); await showDetail(); }, teardown: stop };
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
      ${head("Actions", [html`defined in <span class="mono">actions.yaml</span>`], "Automations never act outward themselves. They propose drafts naming one of these actions; each automation's permissions decide whether it runs automatically, waits in your inbox, or is refused.")}
      ${as.length ? card({ icon: "send", title: "Actions", body: tbl(["Action", "Kind", "Runs", "Policy per automation"], as.map((a) => [
        html`<b>${a.name}</b> <span class="muted mono">${a.id}</span><div class="muted">${a.description}</div>`,
        a.kind,
        a.command ? html`<span class="mono">${a.command.join(" ")}</span>` : "you, by hand",
        html`<span class="chipset">${Object.entries(a.policies).map(([auto, pol]) => html`<span class="chip">${auto}: <b class="${pol === "auto" ? "warn" : ""}">${pol}</b></span>`)}</span>`,
      ])) }) : empty("No actions.", "Define outward actions in actions.yaml.", { icon: "send" })}`);
  };
  await draw();
  return onChange(["registry"], draw);
}
