// The library: skills, guidelines and knowledge (what automations know and how
// they behave), connectors and actions (what they may touch and do).

import { showSendAfter } from "../send-after-card.js";
import { actionCard as pageActionCard } from "../pagedraft.js";
import { api, post } from "../api.js";
import { html, raw, v, ic, join, row, dhead, head, card, kv, grid, btn, empty, alert, skelRows, skelDetail, tbl, pill, tag, lnk, meta, chip, checkRing, ticks, input } from "../components.js";

/** "pr-review, pr-digest" as links to the automations. */
const autoLinks = (ids) => join(ids.map((a) => lnk(a, `#/automations/${a}`)), ", ");
import { layout, load, patch, ago, at, toast, hashFor, pageKeys, dialog, heldWhileEditing } from "../page.js";
import { tagQuery, filterDefs, renderFilterBar, noMatch, wireNoMatch, tagLine, tagHref } from "../tags.js";

/** The list filter to carry into links, so opening an item keeps it. */
const keep = (query) => ({ tag: query.getAll("tag"), q: query.get("q") || "" });
const KEYS = html`<div class="keys"><span><kbd>j</kbd><kbd>k</kbd>move</span><span><kbd>/</kbd>filter</span><span><kbd>#</kbd>tag</span></div>`;
/** Whether the user is typing in the detail pane (a live reload must not redraw it then). */
const busy = (detail) => !!document.activeElement && detail.contains(document.activeElement);
import { onChange } from "../live.js";
import { serialDraw, slotFor, latestAsk } from "../redraw.js";
import { setCrumbs, libCrumbs } from "../shell.js";
import { md } from "../md.js";
import { descLine } from "../describe.js";
import { changeSetting, keepSetting, undoSetting, isContract, settingQuestion, bindSettings } from "../suggest.js";
import { loadOffers, offersBlock, wireOffers } from "../skipoffer.js";
import { showHistory } from "../history.js";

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

  const asked = latestAsk();
  async function refresh() {
    const fresh = asked();
    const answer = await api(`/${plural}`);
    if (!fresh()) return;
    docs = answer;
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
      setCrumbs(libCrumbs(plural));
      detail.innerHTML = v(html`${head(title, [], lede)}${docs.length ? empty(`Select a ${kind}`, "", { icon: kind === "skill" ? "book" : "compass" }) : empty(`No ${plural} yet`, kind === "skill" ? "Add skills/<id>/SKILL.md to your Hangar home, or skills/ inside an automation for a local one." : "Add guidelines/<id>.md to your Hangar home, or guidelines/ inside an automation for a local one.", { icon: kind === "skill" ? "book" : "compass" })}`);
      return;
    }
    const owner = p.query.get("automation");
    const d = await load(detail, () => api(`/${plural}/${p.id}${owner ? `?automation=${owner}` : ""}`), { skel: skelDetail(2), what: `this ${kind}` });
    if (!d) return;
    setCrumbs(libCrumbs(plural, d.name));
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

const FOLD = raw('<svg class="i" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>');
const ACCESS = { paths: "paths", lookup: "lookup", both: html`lookup <span class="muted">and paths</span>` };
const n = (x) => Number(x || 0).toLocaleString("en-US");

/** #15: the pack's index card: counts, how runs reach it, what was skipped. */
function indexCard(k, x) {
  const i = x.index;
  const right = btn(x.indexing ? "Indexing…" : "Reindex", { icon: "refresh", cls: "sm", data: { reindex: "1" }, disabled: x.indexing });
  if (i?.refused) {
    return card({ icon: "layers", title: "Index", aside: "not indexed", id: "index-card", right, body: html`<div class="pad">${alert("Hangar does not index this pack.", i.refused, "warn")}</div>` });
  }
  if (!i) {
    return card({ icon: "layers", title: "Index", aside: x.indexing ? "indexing…" : "not indexed yet", id: "index-card", right,
      body: html`<div class="empty-line">${x.access === "paths" ? "Runs read its folders. Reindex to search it here; with access: lookup or both, runs look it up instead of reading whole folders." : "Indexed when a run first looks it up, or now with Reindex."}</div>` });
  }
  return html`${card({ icon: "layers", title: "Index", id: "index-card", aside: x.indexing ? "indexing…" : html`indexed ${at(i.indexed_at)} · generation ${i.generation}${i.label ? html` <span class="mono">(${i.label})</span>` : ""}`, right,
    body: html`${i.error ? html`<div class="pad">${alert("The last index stopped.", html`${ticks(i.error)} Nothing was removed; the last good index is kept.`, "warn")}</div>` : ""}${grid(4, [kv("Documents", n(i.docs)), kv("Sections", n(i.nodes)), kv("Runs reach it by", ACCESS[x.access] || x.access), kv("Skipped", `${n(i.skipped_n)} file${i.skipped_n === 1 ? "" : "s"}`, "binary, too large, or secret-shaped")])}`,
    note: "Hangar re-reads only files whose size or time changed, and keeps each section's last 20 versions. It never runs git in the clone, never follows a symlink, and never reads what runs are denied." })}
    ${i.skipped.length ? html`<details class="card fold"><summary class="h">${FOLD}<b>Skipped files</b><span class="muted">${i.skipped.length < i.skipped_n ? `${i.skipped.length} of ${n(i.skipped_n)}` : n(i.skipped_n)}</span></summary>${tbl(["File", "Why"], i.skipped.map(([key, why]) => [html`<span class="mono">${key.replace(/^\d+\//, "")}</span>`, why]))}</details>` : ""}`;
}

const CHANGE_TONE = { added: "ok", removed: "bad", changed: "info" };
const FETCH_TONE = { changed: "ok", unchanged: "ok", failed: "bad", waiting: "warn", skipped: "warn", removed: "bad" };

/** Where a remote source is: a page or folder path, or (Drive, Confluence, Notion: #15 slice 3b, 3c, #90) its title and connector. */
function remoteWhere(s, r) {
  if (!s.connector) return html`<span class="mono">${s.path || s.label || ""}</span>`;
  return html`<b>${r.title || s.label}</b>${s.shared ? html` ${tag("trust low")}` : ""}<div class="sub2 mono">${s.label} · via ${s.connector}</div>`;
}

/** #15 slice 3a: each remote source's last fetch; a new or changed one waits for Reindex. */
function remoteCard(k, x) {
  const f = x.index?.fetches || [];
  if (!f.length) return "";
  const gh = k.sources.some((s) => s.kind === "github");
  const pages = k.sources.some((s) => s.kind === "url");
  const drive = k.sources.some((s) => s.kind === "gdoc" || s.kind === "gdrive");
  const wiki = k.sources.some((s) => s.kind === "confluence");
  const notion = k.sources.some((s) => s.kind === "notion");
  return card({ icon: "refresh", title: "Remote sources", id: "remote-card", aside: "fetched by Hangar on Reindex and the pack's refresh",
    body: tbl(["Kind", "Where", "Last fetch"], f.map((r) => {
      const s = k.sources[r.source] || {};
      // A large removal waits for the owner: Reindex applies it.
      const confirm = r.status === "waiting" && /click Reindex to confirm/.test(r.detail || "")
        ? html`<div class="sub2">${btn("Reindex to confirm", { icon: "refresh", cls: "sm", data: { reindex: "1" } })}</div>` : "";
      return [s.kind || "", remoteWhere(s, r), html`<span class="${FETCH_TONE[r.status] || ""}">${r.status}${r.at ? html` ${at(r.at)}` : ""}</span><div class="sub2">${r.detail}</div>${confirm}`];
    })),
    note: html`Hangar fetches a new or changed remote source only when you click Reindex; then on the pack's refresh, never at startup.${pages ? " Pages: https only, never a private address, at most 2 MB, no redirects followed." : ""}${gh ? " GitHub folders are read with your GitHub login (gh), only the files that changed." : ""}${drive ? " Google Docs and Drive folders are read through your Drive connector in Claude: Hangar allows only the exact reads it planned (one session per document), and refuses every other call before it runs. A Drive folder's documents are served at trust low: anyone who can add a file to it adds a document." : ""}${wiki ? " Confluence pages are read through your Atlassian connector in Claude: Hangar allows only the exact reads it planned (one session per page), and checks every answer came from the source's site. A page alone is read at each refresh to compare (Confluence gives no version for it); pages under a tree's root are read only when they changed. A tree's pages are served at trust low: anyone who can add a page under it adds a document." : ""}${notion ? " Notion pages are read through your Notion connector in Claude: Hangar allows only the exact reads it planned (one session per page), and refuses every other call before it runs. Notion gives no version and no listing of a tree, so a page is read to compare, and a tree is read in turn, 25 pages a refresh. Pages are removed only when Notion says a page is not found or in the trash, or its parent no longer lists it. A tree's pages are served at trust low: anyone who can add a page under it adds a document." : ""}` });
}
const nodeLink = (k, key) => hashFor(`#/knowledge/${k.id}`, { node: key });

function changesCard(k, x) {
  const i = x.index;
  if (!i || i.refused || !x.changes.length) return "";
  return card({ icon: "refresh", title: "Changed at the last refresh", aside: `generation ${i.generation - 1} → ${i.generation} · ${x.changes.length} of ${n(i.nodes)} sections`, id: "changes-card",
    body: tbl(["", "Section", "Generation"], x.changes.map((c) => [pill(c.change, CHANGE_TONE[c.change]), c.change === "removed" ? html`<span class="mono muted">${c.key.replace(/^\d+\//, "")}</span>` : lnk(html`<span class="mono">${c.key.replace(/^\d+\//, "")}</span>`, nodeLink(k, c.key)), String(c.generation)])),
    note: "A follow-up run can ask for only what changed since the generation it saw." });
}

function searchCard(k, q, hits) {
  return card({ icon: "search", title: "Search this pack", id: "search-card",
    body: html`<div class="pad">${input(q, { ph: "Words to find, as a run would look them up", icon: "search", type: "search", name: "ksearch" })}</div>
      ${q ? (hits.length ? tbl(["Section", "Where"], hits.map((h) => [html`${lnk(h.title, nodeLink(k, h.key))}<div class="sub2">${h.snippet}</div>`, html`<span class="mono muted">${h.key.replace(/^\d+\//, "")}</span>`])) : html`<div class="empty-line">Nothing matches “${q}”.</div>`) : ""}` });
}

/** #15 slice 6: names declared at the top level of its code files, and where they are mentioned. */
function entitiesCard(k, count, name, ent) {
  const key = (x) => html`<span class="mono muted">${x.replace(/^\d+\//, "")}</span>`;
  const n = count ? `${count.cut ? "at least " : ""}${count.names.toLocaleString()} name${count.names === 1 ? "" : "s"} declared at the top level of its code files` : "";
  let body = "";
  if (name && ent) {
    body = !ent.defs.length && !ent.mentions.length
      ? html`<div class="empty-line">No code in this pack declares “${name}”, and no section mentions it.</div>`
      : html`${tbl([`Declared in · ${ent.defs.length}`], ent.defs.length ? ent.defs.map((d) => [html`${lnk(d.title, nodeLink(k, d.key))}<div class="sub2">${key(d.key)}</div>`]) : [[html`<span class="muted">No top-level declaration${ent.map_cut ? " among the files read: the pack is large" : ""}.</span>`]])}
        ${tbl([`Mentioned in · ${ent.at_least ? "at least " : ""}${ent.mentions.length}`, ""], ent.mentions.map((m) => [html`${lnk(m.title, nodeLink(k, m.key))}<div class="sub2">${m.line}</div>`, key(m.key)]))}
        ${ent.at_least ? html`<div class="pad muted">The name is common: only the best search hits were read, so more mentions may exist.</div>` : ""}`;
  }
  return card({ icon: "search", title: "Entities", aside: n, id: "entities-card",
    body: html`<div class="pad">${input(name, { ph: "A name from its code: a class, function, type or constant", icon: "search", type: "search", name: "kentity" })}</div>${body}`,
    note: "Names are read from each code file's top-level declarations, as Hangar's splitter reads them (not parsed: a docstring line that looks like a declaration can add one). A Markdown mention counts only in code (backticks or a fenced block). A run asks with knowledge_entity and knowledge_entities." });
}

/** #15 slice 2: values derived per document, made only on the owner's click the first time. */
function derivedCard(dv) {
  const usd = (x) => `$${x.toFixed(2)}`;
  const over = dv.month_usd >= dv.max_usd_per_month;
  const waiting = dv.derivations.reduce((a, d) => a + d.waiting + d.stale, 0);
  const any = dv.derivations.some((d) => d.current + d.stale + d.failed > 0);
  return card({ icon: "sparkle", title: "Derived", id: "derived-card", aside: any ? "made by the default AI tool from this pack" : "not yet",
    right: dv.blocked ? "" : btn(dv.deriving ? "Deriving…" : "Derive now…", { icon: "sparkle", cls: "sm", kind: any ? "" : "primary", data: { derive: "1" }, disabled: dv.deriving }),
    body: html`${dv.blocked ? html`<div class="pad">${alert("Nothing can be derived yet.", dv.blocked, "warn")}</div>` : ""}
      ${over && waiting ? html`<div class="pad">${alert("Waiting for this month's budget.", `This pack's derivations spent their ${usd(dv.max_usd_per_month)} this month (derive.max_usd_per_month). The other ${waiting} get a value next month, or when you raise the cap.`, "warn")}</div>` : ""}
      ${tbl(["Name", "Prompt", "Values", "This month"], dv.derivations.map((d) => [html`<span class="mono">${d.name}</span>${d.approved ? "" : html`<div class="sub2 warn">needs Derive now</div>`}`, html`<span class="muted">${d.prompt}</span>`,
        [`${d.current} current`, d.stale ? `${d.stale} stale` : "", `${d.waiting} waiting`, d.failed ? `${d.failed} failed` : ""].filter(Boolean).join(" · "), over ? html`<span class="warn">${usd(dv.month_usd)} of ${usd(dv.max_usd_per_month)}</span>` : `${usd(dv.month_usd)} of ${usd(dv.max_usd_per_month)}`]))}`,
    note: "One value per document, recomputed only when that document, the prompt or the model changed. Runs read them fenced as outside data with trust low, whatever the pack's trust." });
}

/** #15 slice 4: links inside the pack, computed when asked (never followed out). */
function linksCard(k, l) {
  const key = (x) => html`<span class="mono muted">${x.replace(/^\d+\//, "")}</span>`;
  const body = !l.linkable ? html`<div class="empty-line">Links are read only from Markdown documents in folders and repositories (dir, git and github sources).</div>`
    : !l.to.length && !l.from.length ? html`<div class="empty-line">No links to or from it inside the pack.</div>`
    : html`${l.to.length ? tbl([`Links to · ${l.to.length + l.to_more}`, ""], [
        ...l.to.map((t) => [t.missing ? html`<span class="muted">${t.key.replace(/^\d+\//, "")}</span>` : html`${lnk(t.title || t.key, nodeLink(k, t.key))}<div class="sub2">${key(t.key)}</div>`, t.missing ? pill("missing", "warn") : ""]),
        ...(l.to_more ? [[html`<span class="muted">+${l.to_more} more</span>`, ""]] : []),
      ]) : ""}${l.from.length ? tbl([`Linked from · ${l.at_least ? "at least " : ""}${l.from.length + l.from_more} document${l.from.length + l.from_more === 1 ? "" : "s"}`, ["Links", "nw"]], [
        ...l.from.map((f) => [html`${lnk(f.title || f.doc, nodeLink(k, f.doc))}<div class="sub2">${key(f.doc)} · ${f.sections.map(([sk, st], i) => html`${i ? ", " : ""}${lnk(st || sk, nodeLink(k, sk))}`)}${f.more ? ` +${f.more} more` : ""}</div>`, String(f.sections.length + f.more)]),
        ...(l.from_more ? [[html`<span class="muted">+${l.from_more} more</span>`, ""]] : []),
      ]) : ""}`;
  return card({ icon: "link", title: "Links", aside: "inside this pack, as runs see them", id: "links-card", body,
    note: "Read from the pack's own Markdown when asked: a relative link to another document of the same source. Hangar follows no link out of the pack and keeps no URL; a run asks with knowledge_links." });
}

function nodeCards(k, node) {
  return html`${(node.derived || []).map((d) => card({ icon: "sparkle", title: d.name, aside: `derived at generation ${d.generation}${d.generation < node.changed_gen ? " · stale" : ""}`,
      body: html`<div class="pad"><pre class="node-text">${d.text}</pre></div>`, note: "Written by the default AI tool from this document; runs read it as outside data, trust low." }))}${card({ icon: "book", title: node.title, aside: html`<span class="mono">${node.doc.replace(/^\d+\//, "")}</span>${node.deleted_gen != null ? html` ${pill("removed", "bad")}` : ""}`, id: "node-card",
      right: lnk("Back to the pack", hashFor(`#/knowledge/${k.id}`)),
      body: html`<div class="pad"><pre class="node-text">${node.text}</pre></div>`,
      note: `As indexed at generation ${node.changed_gen}. Runs get it fenced as data from the pack, whatever its trust.` })}
    ${card({ icon: "clock", title: "History", tag: node.history.length, body: tbl(["Generation", "When", "Change"], node.history.map(([g, change, when], idx) => [html`${g}${idx === 0 && node.deleted_gen == null ? html` ${pill("current", "ok")}` : ""}`, at(when), change])) })}
    ${node.links ? linksCard(k, node.links) : ""}`;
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

  const asked = latestAsk();
  async function refresh() {
    const fresh = asked();
    const answer = await api("/knowledge");
    if (!fresh()) return;
    packs = answer;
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
      setCrumbs(libCrumbs("knowledge"));
      detail.innerHTML = v(html`${head("Knowledge", [], "Deep, changing context an automation can consult: a codebase, a project's principles, notes. Sources are read-only to agents, unless an automation grants the folder write itself. Git sources can refresh on a schedule; distilling notes from them is an automation's job.")}${packs.length ? empty("Select a knowledge pack", "", { icon: "layers" }) : empty("No knowledge packs yet", "Add knowledge/<id>/knowledge.yaml naming its sources: git clones, folders or URLs.", { icon: "layers" })}`);
      return;
    }
    const k = await load(detail, () => api(`/knowledge/${p.id}`), { skel: skelDetail(2), what: "this knowledge pack" });
    if (!k) return;
    setCrumbs(libCrumbs("knowledge", k.name));
    detail.innerHTML = v(html`
      ${dhead(html`${k.sources.some((x) => x.exists === false) ? pill("source missing", "bad") : !k.last_fresh ? pill("never refreshed") : pill(k.stale ? "stale" : "fresh", k.stale ? "warn" : "ok")}${tag(`trust ${k.trust}`)}`, btn("Refresh now", { icon: "refresh", data: { refresh: "1" } }), { href: "#/knowledge", label: "Knowledge" })}
      ${head(k.name, [k.last_fresh ? html`fresh as of ${at(k.last_fresh)}` : "never refreshed", k.refresh ? html`refreshes on <span class="mono">${k.refresh}</span>` : "no refresh schedule", k.max_staleness_hours ? `stale after ${k.max_staleness_hours} h` : ""], k.description || k.purpose)}
      <div class="descline-host"></div>
      <div class="tagline-host"></div>
      ${k.state.error ? alert("The last refresh failed.", ticks(k.state.error), "warn") : ""}
      ${k.state.waiting ? alert("A source waits for you.", "Hangar fetches a new or changed remote source only when you start it, so the last refresh kept the pack as it was. Press Reindex to fetch it; nothing has failed.", "info") : ""}
      ${k.sources.some((x) => x.exists === false) ? alert("A source is missing.", "Automations that link this pack fail their health check until it is back.", "bad") : ""}
      <div id="index-slot" data-pack="${k.id}"></div>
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
    drawIndex(k);
    detail.querySelector("[data-refresh]").onclick = async () => {
      toast("Refreshing…", "info");
      try { const r = await post(`/knowledge/${k.id}/refresh`); toast(r.detail); } catch (e) { toast(e.message, "bad"); }
      showDetail();
    };
  }

  /** Derive now: what it computes and can cost first; the click approves the prompt and model. */
  async function deriveNow(k, dv) {
    const todo = dv.derivations.reduce((a, d) => a + d.todo, 0);
    const est = dv.derivations.reduce((a, d) => a + d.estimate_usd, 0);
    const r = await dialog(`Derive ${dv.derivations.map((d) => d.name).join(" and ")} for ${k.name}?`, html`<p>The default AI tool writes one value per document, with no tools: <b>${todo} value${todo === 1 ? "" : "s"}</b> to make now (at most ${dv.max_values} documents, <span class="mono">max_values</span>), <b>up to $${est.toFixed(2)}</b>.</p>
      <ul class="plain"><li>Each document is sent fenced as data; the answer is plain text, at most 4 KB.</li><li>This pack may spend $${dv.max_usd_per_month.toFixed(2)} a month on it; the home's caps apply too.</li><li>Later it runs on the pack's refresh schedule, for changed documents only.</li></ul>`,
      html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Derive", { kind: "primary", icon: "sparkle", data: { act: "yes" } })}`, { icon: "sparkle" });
    if (r?.act !== "yes") return;
    toast("Deriving…", "info");
    try {
      const out = await post(`/knowledge/${k.id}/derive`);
      toast(`Derived: ${out.made} made${out.failed ? `, ${out.failed} failed` : ""}${out.waiting ? `, ${out.waiting} waiting for budget` : ""} · $${out.cost_usd.toFixed(2)}`, out.failed || out.waiting ? "warn" : "ok");
    } catch (e) { toast(e.message, "bad"); }
    drawIndex(k);
  }

  /** The index, search and a node (#15), drawn after the pack itself. */
  async function drawIndex(k) {
    // Derive and Reindex finish minutes later: the cards go to the pack that started them, never to the one open now.
    const slot = slotFor(detail, k.id);
    if (!slot) return;
    const node = p.query.get("node");
    const q = p.query.get("search") || "";
    const en = p.query.get("entity") || "";
    try {
      if (node) {
        const nd = await api(`/knowledge/${k.id}/node?key=${encodeURIComponent(node)}`);
        slot.innerHTML = v(nodeCards(k, nd));
        return;
      }
      const [x, hits] = await Promise.all([api(`/knowledge/${k.id}/index`), q ? api(`/knowledge/${k.id}/search?q=${encodeURIComponent(q)}`) : Promise.resolve([])]);
      const dv = k.derive ? await api(`/knowledge/${k.id}/derived`).catch(() => null) : null;
      const indexed = x.index && !x.index.refused;
      const count = indexed ? await api(`/knowledge/${k.id}/entities`).catch(() => null) : null;
      const ent = indexed && en ? await api(`/knowledge/${k.id}/entity?name=${encodeURIComponent(en)}`).catch((e) => { toast(e.message, "bad"); return null; }) : null;
      slot.innerHTML = v(html`${indexCard(k, x)}${indexed ? searchCard(k, q, hits) : ""}${indexed && count?.names ? entitiesCard(k, count, en, ent) : ""}${remoteCard(k, x)}${changesCard(k, x)}${dv ? derivedCard(dv) : ""}`);
      slot.querySelector("[data-derive]")?.addEventListener("click", () => deriveNow(k, dv));
    } catch (e) {
      slot.innerHTML = v(alert("Couldn’t load the index.", e.message, "warn"));
      return;
    }
    for (const b of slot.querySelectorAll("[data-reindex]")) b.addEventListener("click", async () => {
      try {
        const r = await post(`/knowledge/${k.id}/reindex`);
        toast(r.refused ? "Not indexed: see why on the card" : r.error ? `Index stopped: ${r.error}` : r.changed ? `Indexed: ${r.changed} section(s) changed, generation ${r.generation}` : "Indexed: nothing changed", r.refused || r.error ? "warn" : "ok");
      } catch (e) { toast(e.message, "bad"); }
      drawIndex(k);
    });
    const box = slot.querySelector('input[name="ksearch"]');
    if (box) box.onkeydown = (e) => { if (e.key === "Enter") location.hash = hashFor(`#/knowledge/${k.id}`, { search: box.value.trim() }); };
    const ebox = slot.querySelector('input[name="kentity"]');
    if (ebox) ebox.onkeydown = (e) => { if (e.key === "Enter") location.hash = hashFor(`#/knowledge/${k.id}`, { entity: ebox.value.trim() }); };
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
  // The skeleton is for the first draw only; a live change replaces the page in place (scroll stays).
  const d = serialDraw(async (first) => {
    const cs = await load(detail, () => api("/connectors"), { skel: first ? skelDetail(2) : "", what: "connectors" });
    if (!cs) return;
    detail.innerHTML = v(html`
      ${head("Connectors", [html`defined in <span class="mono">connectors.yaml</span>`], "Services automations may use. An automation asks for one at a level (read, draft, write, destructive); levels are cumulative, and only the tools listed up to that level are allowed.")}
      ${cs.length ? cs.map((c) => card({ icon: "plug", title: c.name, tag: c.id, aside: c.description, right: c.check ? html`<span class="muted">checked by</span> <span class="mono">${c.check.command.join(" ")}</span>` : html`<span class="muted">no check: unverified</span>`,
        body: tbl(["Level", "Grants"], Object.entries(c.levels).map(([lvl, tools]) => [pill(lvl, lvl === "read" ? "" : lvl === "destructive" ? "bad" : "warn"), html`<span class="chipset">${tools.map((t) => chip(t, "mono"))}</span>`])),
        note: c.used_by.length ? html`Used by ${autoLinks(c.used_by)}` : "Not used by any automation." })) : empty("No connectors.", "Define services in connectors.yaml.", { icon: "plug" })}`);
  }, heldWhileEditing(detail));
  await d.run();
  return onChange(["registry"], d.live);
}

/** Actions: the outward actions an approved draft can carry out. */
export async function renderActions(host) {
  const { detail } = layout(host, "canvas");
  // The skeleton is for the first draw only; draws are one at a time and a live one waits during an edit.
  const draw = () => d.run();
  const d = serialDraw(async (first) => {
    const as = await load(detail, () => api("/actions"), { skel: first ? skelDetail(2) : "", what: "actions" });
    if (!as) return;
    detail.innerHTML = v(html`
      ${head("Actions", [html`defined in <span class="mono">actions.yaml</span>`], "Automations never act outward themselves. They propose drafts naming one of these actions; each automation's permissions decide whether it runs automatically, waits in your inbox, or is refused. A contract is checked by Hangar on every draft: one that breaks it is refused, whatever the policy.")}
      ${as.length ? card({ icon: "send", title: "Actions", body: tbl(["Action", "Kind", "Runs", "Contract", "Policy per automation"], as.map((a) => [
        html`<b>${a.name}</b> <span class="muted mono">${a.id}</span><div class="muted">${a.description}</div>`,
        a.kind,
        a.command ? html`<span class="mono">${a.command.join(" ")}</span>` : a.delivery || "you, by hand",
        a.contract.length ? html`<span class="chipset">${a.contract.map((r) => html`<span class="chip">${r}</span>`)}</span>` : html`<span class="muted">none</span>`,
        html`<span class="chipset">${Object.entries(a.policies).map(([auto, pol]) => html`<span class="chip">${auto}: <b class="${pol === "auto" ? "warn" : ""}">${pol}</b></span>`)}</span><div class="ap-tag auto-since" data-action="${a.id}"></div>`,
      ])) }) : empty("No actions.", "Define outward actions in actions.yaml.", { icon: "send" })}
      ${as.filter((a) => a.page).map(pageActionCard)}
      <div id="send-after-slot"></div>
      <div id="contract-learning"></div>
      <div id="actions-history"></div>`);
    // #44: "auto since <date>" for each automation whose autopilot is on.
    api("/autopilots").then((all) => all.forEach((n) => {
      const el = detail.querySelector(`.auto-since[data-action="${CSS.escape(n.action)}"]`);
      if (!el) return;
      el.append(`${n.automation}: auto since ${n.since ? new Date(n.since).toLocaleDateString(undefined, { day: "numeric", month: "short" }) : "you wrote it"} · undo window ${n.window}. `);
      if (n.suggestion_id) { const link = document.createElement("a"); link.href = `#/inbox/${n.suggestion_id}`; link.textContent = "Undo… "; el.append(link); }
    })).catch(() => {});
    // #75: "send unless you stop it" on an action that has it, with what it did.
    showSendAfter(detail.querySelector("#send-after-slot"), () => true, () => draw());
    api("/send-afters").then((all) => all.forEach((n) => {
      const el = detail.querySelector(`.auto-since[data-action="${CSS.escape(n.action)}"]`);
      if (!el) return;
      el.append(`${n.automation}: send unless you stop it · ${n.delay}${n.since ? ` · since ${new Date(n.since).toLocaleDateString(undefined, { day: "numeric", month: "short" })}` : ""} · last 30 days: ${n.sent} sent, ${n.stopped} stopped. `);
      if (n.suggestion_id) { const link = document.createElement("a"); link.href = `#/inbox/${n.suggestion_id}`; link.textContent = "Undo… "; el.append(link); }
    })).catch(() => {});
    showHistory(detail.querySelector("#actions-history"), "/actions/history", { named: true, aside: "changes made through Hangar to actions.yaml" });
    // #14 slice 10: tighter contracts, suggested from your own decisions.
    const slot = detail.querySelector("#contract-learning");
    const all = (await api("/suggestions").catch(() => [])).filter(isContract).filter((x) => ["pending", "applied", "dismissed"].includes(x.status));
    // #14 slice 17: Stop suggesting contract rules for an action you keep turning down.
    const offers = await loadOffers("action:*");
    if ((!all.length && !offers.length) || !slot) return;
    const rows = all.map((x) => {
      const c = x.contract || {};
      const status = x.status === "pending" ? pill("suggested", "info") : x.status === "applied" ? pill("applied", "ok") : pill("kept as is");
      const sub = x.status === "pending" ? `${x.runs ? `would have caught ${x.runs} of your refusals · ` : ""}passes all ${c.kept ?? x.days} drafts it kept · ${ago(x.created_at)} ago`
        : x.status === "applied" ? `since: ${c.since ? `${c.since[0]} drafts, ${c.since[1]} refused by this rule` : "no drafts yet"} · applied ${ago(x.decided_at)} ago`
          : `kept as is ${ago(x.decided_at)} ago: not suggested again until its evidence or contract changes`;
      const act = x.status === "pending" ? settingQuestion(x)
        : x.status === "applied" ? btn("Undo", { cls: "sm", icon: "refresh", data: { undo: x.id } }) : "";
      return [status, html`${x.status === "pending" ? lnk(`${x.name}: ${x.to_words}`, `#/inbox/${x.id}`) : `${x.name}: ${x.to_words}`}<div class="sub2">${sub}</div>`, act];
    });
    slot.innerHTML = v(card({ icon: "sparkle", title: "Learning", aside: "tighter contracts, from your decisions", id: "contract-card", body: html`${offersBlock(offers)}${rows.length ? tbl(["Status", "Contract", ""], rows) : ""}`,
      note: html`When you reject or edit out what a contract rule would have refused, in at least two runs, and the rule passes every draft the action kept in 90 days (sent on their own too), Hangar suggests it. It only ever tightens, and only one key inside <span class="mono">contract:</span> changes, when you click Change.` }));
    const byId = (id) => all.find((x) => x.id === id);
    for (const [attr, act] of [["undo", undoSetting]]) {
      slot.querySelectorAll(`[data-${attr}]`).forEach((b) => (b.onclick = async () => { if (await act(byId(b.dataset[attr]))) draw(); }));
    }
    bindSettings(slot, byId, () => draw());
    wireOffers(slot, offers, () => draw());
  }, heldWhileEditing(detail));
  await d.run();
  return onChange(["registry", "suggestion", "proposal"], d.live);
}
