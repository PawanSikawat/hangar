import { view, layout, top, html, alert, input, row, dhead, head, card, kv, grid, btn, empty, tbl, pill, tag, lnk, meta, checkRing, at, toasts } from "../mock.js";
import { KNOWLEDGE } from "../data.js";
import { tagBar, tagLine, withTags } from "../tags.js";

const LEDE = "Deep, changing context an automation can consult: a codebase, a project's principles, notes. Sources are read-only to agents, unless an automation grants the folder write itself. Git sources can refresh on a schedule.";
const SOURCES = {
  "lumen-repo": [["git", "~/lumen", true]],
  "rc-history": [["folder", "~/rc-checks", true], ["file", "~/rc-checks/NOTES.md", true]],
  "lumen-dev-list": [["url", "https://lists.example.org/list.html?dev@lumen.example.org", null]],
};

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
    ${card({ icon: "folder", title: "Sources", body: tbl(["Kind", "Where", "Present"], sources) })}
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
    "tag-add": { label: "Tagging a pack", sel: true, covers: ["knowledge.yaml tags", "PUT /knowledge/:id/tags"], render: () => page("rc-history", { tagEdit: "" }) },
  },
});
