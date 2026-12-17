import { view, layout, top, html, alert, input, row, dhead, head, card, kv, grid, btn, empty, tbl, pill, tag, lnk, meta, checkRing, at, toasts, chip, diff, fold } from "../mock.js";
import { KNOWLEDGE } from "../data.js";
import { tagBar, tagLine, withTags } from "../tags.js";

const LEDE = "Deep, changing context an automation can consult: a codebase, a project's principles, notes. Sources are read-only to agents, unless an automation grants the folder write itself. Git sources can refresh on a schedule.";
const SOURCES = {
  "lumen-repo": [["git", "~/lumen", true]],
  "rc-history": [["folder", "~/rc-checks", true], ["file", "~/rc-checks/NOTES.md", true]],
  "lumen-dev-list": [["url", "https://lists.example.org/list.html?dev@lumen.example.org", null]],
};

/** #15: the pack's index: documents and sections, refreshed incrementally, with history. */
const CHANGES = [
  ["changed", "docs/lumen/administration-and-deployment/scheduler.rst#Fine-tuning your Scheduler performance", "42"],
  ["changed", "lumen-core/src/lumen/jobs/scheduler_job_runner.py", "42"],
  ["added", "docs/lumen/howto/dynamic-dag-generation.rst#Registering dynamic DAGs", "42"],
  ["removed", "docs/lumen/core-concepts/subdags.rst", "42"],
];
function indexCard({ skipped = false, indexing = false, refused = false } = {}) {
  if (refused) {
    return card({ icon: "layers", title: "Index", aside: "not indexed", body: html`<div class="pad">${alert("Hangar does not index this pack.", html`<span class="mono">rc-checker</span> may write <span class="mono">~/rc-checks</span>, so a run could plant what Hangar's own reader would then serve. Runs still read it through their folder grant. Drop that write grant to index it.`, "warn")}</div>` });
  }
  return card({ icon: "layers", title: "Index", aside: indexing ? "indexing…" : "indexed 2026-12-15 08:01 · generation 42 (60ace4c)",
    right: btn(indexing ? "Indexing…" : "Reindex", { icon: "refresh", cls: "sm", disabled: indexing }),
    body: html`${grid(4, [kv("Documents", "6,412"), kv("Sections", "21,904"), kv("Runs reach it by", html`lookup <span class="muted">and paths</span>`), kv("Skipped", skipped ? html`<span class="warn">3,108 files</span>` : "214 files", skipped ? "past the pack's 20,000 files" : "binary, too large, or secret-shaped")])}
      ${fold("Skipped files", "4 of 214", tbl(["File", "Why"], [[html`<span class="mono">lumen-core/src/lumen/ui/static/logo.png</span>`, "binary"], [html`<span class="mono">tests/fixtures/big.json</span>`, "over 256 KB"], [html`<span class="mono">dev/.env.example</span>`, "a name secrets use"], [html`<span class="mono">docs/link-to-home</span>`, "a symlink (never followed)"]]), false)}
      ${skipped ? html`<div class="pad">${alert("Part of this pack is not indexed.", "It has more than 20,000 text files; the rest are skipped, and a run that looks something up there finds nothing. Narrow the source to the folders runs need.", "warn")}</div>` : ""}`,
    note: html`Hangar re-reads only files whose size or time changed, and keeps each section's last 20 versions. It never runs git in the clone, never follows a symlink, and never reads what runs are denied.` });
}
function changesCard() {
  return card({ icon: "refresh", title: "Changed at the last refresh", aside: "generation 41 → 42 · 4 of 21,904 sections",
    body: tbl(["", "Section", "Generation"], CHANGES.map(([k, key, v]) => [pill(k, k === "added" ? "ok" : k === "removed" ? "bad" : "info"), k === "removed" ? html`<span class="mono muted">${key}</span>` : lnk(html`<span class="mono">${key}</span>`, "#"), html`<span class="mono">${v}</span>`])),
    note: "A follow-up run can ask for only what changed since the generation it saw." });
}
function searchCard(q = "", { none = false } = {}) {
  const hits = none ? [] : [
    ["docs/…/scheduler.rst#Fine-tuning your Scheduler performance", "Fine-tuning your Scheduler performance", "… <b>max_tis_per_query</b> controls how many task instances the scheduler examines in one loop …"],
    ["lumen-core/src/lumen/config_templates/config.yml#scheduler/max_tis_per_query", "max_tis_per_query", "… The batch size of queries in the scheduling main loop. If this is too high …"],
  ];
  return card({ icon: "search", title: "Search this pack", body: html`<div class="pad">${input(q, { ph: "Words to find, as a run would look them up", icon: "search", type: "search" })}</div>
    ${q ? (hits.length ? tbl(["Section", "Where"], hits.map(([key, title, snip]) => [html`${lnk(title, "#")}<div class="sub2">${snip.replace(/<\/?b>/g, "")}</div>`, html`<span class="mono muted">${key}</span>`])) : html`<div class="empty-line">Nothing matches “${q}”.</div>`) : ""}` });
}
function nodeView() {
  return html`
    ${card({ icon: "book", title: "Fine-tuning your Scheduler performance", aside: html`<span class="mono">docs/lumen/administration-and-deployment/scheduler.rst</span>`,
      body: html`<div class="pad md"><p>What impacts scheduler's performance: the number of DAG files, their complexity, the scheduler's configuration …</p><p><code>max_tis_per_query</code> controls how many task instances the scheduler examines in one loop. Raising it can …</p></div>`,
      note: "As indexed at generation 42. Runs get it fenced as data from the pack, whatever its trust." })}
    ${card({ icon: "clock", title: "History", tag: 3, body: tbl(["Generation", "When", "Change"], [[html`42 <span class="mono muted">60ace4c</span> ${pill("current", "ok")}`, "2026-12-15 08:01", "changed"], [html`39 <span class="mono muted">4f77a10</span>`, "2026-12-13 08:00", "changed"], [html`31 <span class="mono muted">2c0d9e1</span>`, "2026-12-02 08:00", "added"]]) })}`;
}

function page(sel, opts = {}) {
  const { packs = KNOWLEDGE, missing = false, refreshed = false, tags = [], tagEdit = null } = opts;
  const shown = withTags(packs, tags);
  const k = packs.find((x) => x.id === sel);
  top(k ? ["Build", "Knowledge", k.name] : ["Build", "Knowledge"]);
  const { list, detail } = layout("split", { sel: !!k });
  list(html`<div class="list-top">${input("", { ph: "Filter by name or #tag", icon: "search", type: "search" })}${tagBar(packs, tags)}</div><div class="rows">${shown.length ? shown.map((p) => row(checkRing(p.error || p.stale ? "warn" : missing && p.id === sel ? "fail" : "pass"), html`<a href="#">${p.name}</a>`, p.fresh,
    meta([`trust ${p.trust}`, `${p.sources} source${p.sources > 1 ? "s" : ""}`, p.stale ? "stale" : "", `used by ${p.used.length}`, ...(p.tags || []).map((t) => `#${t}`)]), { on: p.id === sel, id: p.id }))
    : empty("No knowledge packs yet.", "", { icon: "layers" })}</div>`);
  if (!k) { detail(html`${head("Knowledge", [], LEDE)}${empty(packs.length ? "Select a knowledge pack" : "No knowledge packs yet", packs.length ? "" : "Add knowledge/<id>/knowledge.yaml naming its sources: git clones, folders or URLs.", { icon: "layers" })}`); return; }
  const sources = SOURCES[k.id].map(([kind, where, ok], i) => [kind, html`<span class="mono">${where}</span>`, missing && i === 0 ? html`<span class="bad">missing</span>` : ok == null ? "—" : html`<span class="ok">yes</span>`]);
  detail(html`
    ${dhead(html`${pill(k.stale ? "stale" : "fresh", k.stale ? "warn" : "ok")}${tag(`trust ${k.trust}`)}`, btn("Refresh now", { icon: "refresh" }), { href: "#", label: "Knowledge" })}
    ${head(k.name, [`fresh as of ${k.stale ? "2026-12-12 09:00" : "2026-12-15 08:00"}`, k.id === "lumen-repo" ? html`refreshes on <span class="mono">0 */6 * * *</span>` : k.id === "lumen-dev-list" ? html`refreshes on <span class="mono">0 8 * * *</span>` : "no refresh schedule", "stale after 48 h"], k.id === "lumen-repo" ? "The example/lumen checkout: code, docs and ADRs. Pulled is off; I keep it current myself." : "")}
    ${tagLine(k.tags || [], { editing: tagEdit, file: `knowledge/${k.id}/knowledge.yaml` })}
    ${k.error ? alert("The last refresh failed.", k.error, "warn") : ""}
    ${missing ? alert("A source is missing.", "Automations that link this pack fail their health check until it is back.", "bad") : ""}
    ${opts.node ? nodeView() : html`${k.id === "lumen-repo" ? indexCard(opts) : ""}${opts.search !== undefined ? searchCard(opts.search, opts) : ""}${k.id === "lumen-repo" && !opts.indexing && !opts.refused ? changesCard() : ""}`}
    ${card({ icon: "folder", title: "Sources", body: tbl(["Kind", "Where", "Present"], sources), note: k.id === "lumen-repo" ? html`<span class="mono">access: both</span>: runs get the folder read-only and can look the index up. With <span class="mono">lookup</span> they get only the lookup, never the folder.` : "" })}
    ${card({ icon: "bot", title: "Used by", body: html`<div class="pad chipset">${k.used.map((a) => lnk(a, "#"))}</div>` })}
    ${opts.versions ? card({ icon: "layers", title: "Versions", aside: "the last 7; runs record the one they read", body: tbl(["Version", "Since", "Read by"], [[html`<span class="mono">60ace4c</span> ${pill("current", "ok")}`, "2026-12-15 08:00", "3 runs"], [html`<span class="mono">9b1e0d2</span>`, "2026-12-14 08:00", "1 run"], [html`<span class="mono">4f77a10</span>`, "2026-12-13 08:00", "—"]]) }) : ""}
    ${card({ title: "Refresh history", body: grid(3, [kv("Last attempt", at(k.error ? "2026-12-15 08:00" : "2026-12-15 08:00")), kv("Last success", at(k.stale ? "2026-12-12 09:00" : "2026-12-15 08:00")), kv("Purpose", k.id === "lumen-repo" ? "ground answers in the code" : "what was decided before")]) })}`);
  if (refreshed) toasts([["Pulled 14 new commits"]]);
}

view("knowledge", {
  label: "Knowledge", icon: "layers", summary: "Deep context, refreshed over time; read-only to agents.",
  states: {
    index: { label: "Index", covers: ["GET /knowledge", "freshness rings"], render: () => page("") },
    fresh: { label: "Fresh pack", sel: true, covers: ["sources", "used by", "Refresh now"], render: () => page("lumen-repo") },
    stale: { label: "Stale, refresh failed", sel: true, render: () => page("lumen-dev-list") },
    missing: { label: "Source missing", sel: true, render: () => page("lumen-repo", { missing: true }) },
    refreshed: { label: "Refreshed", sel: true, render: () => page("lumen-repo", { refreshed: true }) },
    empty: { label: "Empty", render: () => page("", { packs: [] }) },
    "tag-filter": { label: "Filtered by #lumen", covers: ["tag strip"], render: () => page("lumen-repo", { tags: ["lumen"] }) },
    versions: { label: "Versions read by runs", sel: true, covers: ["knowledge version ids", "last 7 kept"], render: () => page("lumen-repo", { versions: true }) },
    "index": { label: "Index: documents, sections, what changed", sel: true, tall: true, covers: ["GET /knowledge/:id/index", "changed at the last refresh", "Reindex"], render: () => page("lumen-repo") },
    "index-search": { label: "Searching the pack, as a run would", sel: true, tall: true, covers: ["GET /knowledge/:id/search?q=", "FTS5 ranked"], render: () => page("lumen-repo", { search: "max_tis_per_query" }) },
    "index-search-none": { label: "Nothing matches", sel: true, covers: ["empty result"], render: () => page("lumen-repo", { search: "kubernetes executor", none: true }) },
    "index-node": { label: "One section: its text and history", sel: true, tall: true, covers: ["GET /knowledge/:id/nodes?key=", "versions kept"], render: () => page("lumen-repo", { node: true }) },
    "index-skipped": { label: "A pack past its limits", sel: true, tall: true, covers: ["20,000 files / 64 MB", "skipped counted"], render: () => page("lumen-repo", { skipped: true }) },
    "index-refused": { label: "A pack an automation may write is not indexed", sel: true, covers: ["writable check", "folder grant still works"], render: () => page("lumen-repo", { refused: true }) },
    "index-running": { label: "Indexing", sel: true, covers: ["one job per pack"], render: () => page("lumen-repo", { indexing: true }) },
    "tag-add": { label: "Tagging a pack", sel: true, covers: ["knowledge.yaml tags", "PUT /knowledge/:id/tags"], render: () => page("rc-history", { tagEdit: "" }) },
  },
});
