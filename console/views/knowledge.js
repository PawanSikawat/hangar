import { view, layout, top, html, alert, input, row, dhead, head, card, kv, grid, btn, empty, tbl, pill, tag, lnk, meta, checkRing, at, toasts, chip, diff, fold, dialog, dialogActions } from "../mock.js";
import { KNOWLEDGE } from "../data.js";
import { tagBar, tagLine, withTags } from "../tags.js";

const LEDE = "Deep, changing context an automation can consult: a codebase, a project's principles, notes. Sources are read-only to agents, unless an automation grants the folder write itself. Git sources can refresh on a schedule.";
const SOURCES = {
  "lumen-repo": [["git", "~/lumen", true]],
  "review-history": [["folder", "~/pr-checks", true], ["file", "~/pr-checks/NOTES.md", true]],
  "lumen-list": [["url", "https://lists.example.org/archive?dev@lists.example.org", null]],
  "release-docs": [["gdoc", "Google Doc demo-release-process · via gdrive", null], ["gdrive", "Drive folder demo-runbooks · via gdrive", null]],
  "team-wiki": [["confluence", "page 5767522 on example.atlassian.net · via atlassian", null], ["confluence", "page 5767501 and the pages under it on example.atlassian.net · via atlassian", null]],
};

/** #15: the pack's index: documents and sections, refreshed incrementally, with history. */
const CHANGES = [
  ["changed", "docs/scheduler.md#Fine-tuning your Scheduler performance", "42"],
  ["changed", "lumen-core/src/lumen/jobs/scheduler_job_runner.py", "42"],
  ["added", "docs/howto/dynamic-jobs.md#Registering jobs at runtime", "42"],
  ["removed", "docs/plugins/legacy.md", "42"],
];
function indexCard({ skipped = false, indexing = false, refused = false } = {}) {
  if (refused) {
    return card({ icon: "layers", title: "Index", aside: "not indexed", body: html`<div class="pad">${alert("Hangar does not index this pack.", html`<span class="mono">rc-checker</span> may write <span class="mono">~/pr-checks</span>, so a run could plant what Hangar's own reader would then serve. Runs still read it through their folder grant. Drop that write grant to index it.`, "warn")}</div>` });
  }
  return card({ icon: "layers", title: "Index", aside: indexing ? "indexing…" : "indexed 2026-12-15 08:01 · generation 42 (60ace4c)",
    right: btn(indexing ? "Indexing…" : "Reindex", { icon: "refresh", cls: "sm", disabled: indexing }),
    body: html`${grid(4, [kv("Documents", "6,412"), kv("Sections", "21,904"), kv("Runs reach it by", html`lookup <span class="muted">and paths</span>`), kv("Skipped", skipped ? html`<span class="warn">3,108 files</span>` : "214 files", skipped ? "past the pack's 20,000 files" : "binary, too large, or secret-shaped")])}
      ${fold("Skipped files", "4 of 214", tbl(["File", "Why"], [[html`<span class="mono">lumen-core/src/lumen/ui/static/logo.png</span>`, "binary"], [html`<span class="mono">tests/fixtures/big.json</span>`, "over 256 KB"], [html`<span class="mono">dev/.env.example</span>`, "a name secrets use"], [html`<span class="mono">docs/link-to-home</span>`, "a symlink (never followed)"]]), false)}
      ${skipped ? html`<div class="pad">${alert("Part of this pack is not indexed.", "It has more than 20,000 text files; the rest are skipped, and a run that looks something up there finds nothing. Narrow the source to the folders runs need.", "warn")}</div>` : ""}`,
    note: html`Hangar re-reads only files whose size or time changed, and keeps each section's last 20 versions. It never runs git in the clone, never follows a symlink, and never reads what runs are denied.` });
}
/** The Release docs pack's index: Drive documents, looked up only. */
function driveIndexCard(d) {
  const docs = d === "waiting" ? "0" : d === "trashed" ? "2" : "3";
  return card({ icon: "layers", title: "Index", aside: d === "waiting" ? "nothing fetched yet" : "indexed 2026-12-17 08:00 · generation 3",
    right: btn("Reindex", { icon: "refresh", cls: "sm" }),
    body: grid(4, [kv("Documents", docs), kv("Sections", d === "waiting" ? "0" : "7"), kv("Runs reach it by", "lookup"), kv("Skipped", "0 files")]),
    note: "Reindex fetches the Drive sources now (and confirms a removal that is waiting); the pack's refresh fetches them on its schedule." });
}
/** #15 slice 3c: the Team wiki pack's index: Confluence pages, looked up only. */
function wikiIndexCard(c) {
  const docs = c === "waiting" ? "0" : "13";
  return card({ icon: "layers", title: "Index", aside: c === "waiting" ? "nothing fetched yet" : "indexed 2026-12-18 08:00 · generation 5",
    right: btn("Reindex", { icon: "refresh", cls: "sm" }),
    body: grid(4, [kv("Documents", docs), kv("Sections", c === "waiting" ? "0" : "61"), kv("Runs reach it by", "lookup"), kv("Skipped", c === "waiting" ? "0" : "2 entries", "a folder and a whiteboard")]),
    note: "Reindex fetches the Confluence sources now (and confirms a removal that is waiting); the pack's refresh fetches them on its schedule." });
}
function changesCard() {
  return card({ icon: "refresh", title: "Changed at the last refresh", aside: "generation 41 → 42 · 4 of 21,904 sections",
    body: tbl(["", "Section", "Generation"], CHANGES.map(([k, key, v]) => [pill(k, k === "added" ? "ok" : k === "removed" ? "bad" : "info"), k === "removed" ? html`<span class="mono muted">${key}</span>` : lnk(html`<span class="mono">${key}</span>`, "#"), html`<span class="mono">${v}</span>`])),
    note: "A follow-up run can ask for only what changed since the generation it saw." });
}
function searchCard(q = "", { none = false } = {}) {
  const hits = none ? [] : [
    ["docs/…/scheduler.rst#Fine-tuning your Scheduler performance", "Fine-tuning your Scheduler performance", "… <b>max_batch_size</b> controls how many jobs the scheduler examines in one loop …"],
    ["lumen-core/src/lumen/config_templates/config.yml#scheduler/max_batch_size", "max_batch_size", "… The batch size of queries in the scheduling main loop. If this is too high …"],
  ];
  return card({ icon: "search", title: "Search this pack", body: html`<div class="pad">${input(q, { ph: "Words to find, as a run would look them up", icon: "search", type: "search" })}</div>
    ${q ? (hits.length ? tbl(["Section", "Where"], hits.map(([key, title, snip]) => [html`${lnk(title, "#")}<div class="sub2">${snip.replace(/<\/?b>/g, "")}</div>`, html`<span class="mono muted">${key}</span>`])) : html`<div class="empty-line">Nothing matches “${q}”.</div>`) : ""}` });
}
/** #15 slice 6: names declared at the top level of its code files, and where they are mentioned. */
function entitiesCard(q = "", mode = "found") {
  const key = (k) => html`<span class="mono muted">${k}</span>`;
  const defs = [[html`${lnk("class SchedulerJob(BaseJob)", "#")}<div class="sub2">${key("lumen-core/src/lumen/jobs/scheduler_job.py#class SchedulerJob(BaseJob)")}</div>`, "Python"]];
  const mentions = [
    [html`${lnk("Fine-tuning your Scheduler performance", "#")}<div class="sub2">… the <code>SchedulerJob</code> loop examines at most max_batch_size jobs …</div>`, key("docs/scheduler.md")],
    [html`${lnk("def _run_scheduler_loop(self)", "#")}<div class="sub2">… SchedulerJob._critical_section_enqueue_task_instances …</div>`, key("…/scheduler_job.py")],
    [html`${lnk("Upgrading to Lumen 3", "#")}<div class="sub2">… <code>SchedulerJob</code> is now a job runner …</div>`, key("docs/upgrading.md")],
  ];
  const body = {
    found: html`${tbl(["Declared in · 1", ""], defs)}${tbl(["Mentioned in · 3 sections, 3 documents", ""], mentions)}`,
    cut: html`${tbl(["Declared in · 1", ""], defs)}${tbl(["Mentioned in · at least 50", ""], mentions)}<div class="pad muted">The name is common: only the 2,000 best search hits were read, so more mentions may exist.</div>`,
    none: html`<div class="empty-line">No code in this pack declares “${q}”, and no section mentions it.</div>`,
  }[mode];
  return card({ icon: "search", title: "Entities", aside: "1,284 names declared at the top level of its code files", id: "entities-card",
    body: html`<div class="pad">${input(q, { ph: "A name from its code: a class, function, type or constant", icon: "search", type: "search" })}</div>${q ? body : ""}`,
    note: "Names are read from each code file's top-level declarations, as Hangar's splitter reads them (not parsed: a docstring line that looks like a declaration can add one). A Markdown mention counts only in code (backticks or a fenced block). A run asks with knowledge_entity and knowledge_entities." });
}

/** #15 slice 4: links inside the pack, computed when asked (never followed out). */
function linksCard(mode = "links") {
  const key = (k) => html`<span class="mono muted">${k}</span>`;
  const to = [
    [html`${lnk("Configuration reference: scheduler", "#")}<div class="sub2">${key("docs/configurations-ref.md#scheduler")}</div>`, ""],
    [html`${lnk("Job file processing", "#")}<div class="sub2">${key("docs/job-file-processing.md")}</div>`, ""],
    [html`<span class="muted">docs/howto/tuning.md</span>`, pill("missing", "warn")],
  ];
  const from = [
    [html`${lnk("README", "#")}<div class="sub2">${key("README.md")} · ${lnk("Getting started", "#")}</div>`, "1"],
    [html`${lnk("Production deployment", "#")}<div class="sub2">${key("docs/production-deployment.md")} · ${lnk("Scheduler", "#")}, ${lnk("Tuning", "#")}</div>`, "2"],
  ];
  const body = {
    links: html`${tbl(["Links to · 3", ""], to)}${tbl(["Linked from · 2 documents", ["Links", "nw"]], from)}`,
    none: html`<div class="empty-line">No links to or from it inside the pack.</div>`,
    flat: html`<div class="empty-line">Links are read only from Markdown documents in folders and repositories (dir, git and github sources).</div>`,
  }[mode];
  return card({ icon: "link", title: "Links", aside: "inside this pack, as runs see them", body,
    note: "Read from the pack's own Markdown when asked: a relative link to another document of the same source. Hangar follows no link out of the pack and keeps no URL; a run asks with knowledge_links." });
}

function nodeView({ derived = false, links = "" } = {}) {
  return html`${derived ? card({ icon: "sparkle", title: "summary", aside: "derived at generation 42 · current", body: html`<div class="pad md"><p>Tuning the scheduler: <code>max_batch_size</code> sets how many jobs one loop examines; raising it helps large deployments at the cost of longer queries. <code>worker_threads</code> sets parallel job parsing. Several schedulers can run for high availability.</p></div>`, note: "Written by the default AI tool from this document; runs read it as outside data, trust low." }) : ""}
    ${card({ icon: "book", title: "Fine-tuning your Scheduler performance", aside: html`<span class="mono">docs/scheduler.md</span>`,
      body: html`<div class="pad md"><p>What impacts scheduler's performance: the number of job files, their complexity, the scheduler's configuration …</p><p><code>max_batch_size</code> controls how many jobs the scheduler examines in one loop. Raising it can …</p></div>`,
      note: "As indexed at generation 42. Runs get it fenced as data from the pack, whatever its trust." })}
    ${card({ icon: "clock", title: "History", tag: 3, body: tbl(["Generation", "When", "Change"], [[html`42 <span class="mono muted">60ace4c</span> ${pill("current", "ok")}`, "2026-12-15 08:01", "changed"], [html`39 <span class="mono muted">4f77a10</span>`, "2026-12-13 08:00", "changed"], [html`31 <span class="mono muted">2c0d9e1</span>`, "2026-12-02 08:00", "added"]]) })}
    ${links ? linksCard(links) : ""}`;
}

/** #15 slice 2: derived values, one per document, recomputed only when its inputs changed. */
function derivedCard(mode = "current") {
  const rows = {
    current: [["summary", "What a contributor must know from this document, in five lines.", "412 current · 3 stale · 0 waiting", "$0.38 of $1.00"]],
    waiting: [["summary", "What a contributor must know from this document, in five lines.", "180 current · 232 waiting", html`<span class="warn">$1.00 of $1.00</span>`]],
    none: [],
  }[mode];
  const right = btn("Derive now…", { icon: "sparkle", cls: "sm", kind: mode === "none" ? "" : "primary" });
  return card({ icon: "sparkle", title: "Derived", aside: mode === "none" ? "not yet" : "made by the default AI tool from this pack", right,
    body: html`${mode === "waiting" ? html`<div class="pad">${alert("Waiting for this month's budget.", "This pack's derivations spent their $1.00 this month (derive.max_usd_per_month). The other 232 documents get a value in January, or when you raise the cap.", "warn")}</div>` : ""}
      ${rows.length ? tbl(["Name", "Prompt", "Values", "This month"], rows.map(([n, p, v, c]) => [html`<span class="mono">${n}</span>`, html`<span class="muted">${p}</span>`, v, c])) : html`<div class="empty-line">Nothing derived yet: Derive now shows what it would compute and cost first.</div>`}`,
    note: "One value per document, recomputed only when that document, the prompt or the model changed. Runs read them fenced as outside data with trust low, whatever the pack's trust." });
}
function deriveConfirm() {
  dialog("Derive summary for Lumen repository?", html`<p>The default AI tool (Claude Code, haiku) writes one value per document, with no tools: <b>415 documents</b> now (at most 200 here, <span class="mono">max_values</span>), <b>up to $0.62</b>.</p>
    <ul class="plain"><li>Each document is sent fenced as data; the answer is plain text, at most 4 KB.</li><li>This pack may spend $1.00 a month on it; the home's caps apply too.</li><li>Later it runs on the pack's refresh schedule, for changed documents only.</li></ul>`,
    dialogActions("Derive", { icon: "sparkle" }), { icon: "sparkle" });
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
  const remoteRows = !opts.remote ? [] : [["url", html`<span class="mono">https://lumen.example.org/docs/lumen/stable/administration-and-deployment/scheduler.html</span>`, opts.remote === "failed" ? html`<span class="bad">failed 08:00</span><div class="sub2">curl: (28) Operation timed out after 20000 ms</div>` : opts.remote === "waiting" ? html`<span class="warn">waiting</span><div class="sub2">waiting for Reindex: Hangar fetches a new or changed remote source only when you start it</div>` : html`<span class="ok">unchanged 08:00</span><div class="sub2">48211 bytes</div>`],
       ["github", html`<span class="mono">example/lumen · docs/lumen @ main</span>`, html`<span class="ok">changed 08:00</span><div class="sub2">412 files, 3 fetched, main at 60ace4c</div>`]];
  // #15 slice 3b: Google Docs and Drive folders through the owner's Drive connector, every call pinned by Hangar.
  const d = opts.drive;
  if (d) {
    remoteRows.push(
      ["gdoc", html`<b>Lumen release process</b><div class="sub2 mono">Google Doc demo-release-process · via gdrive</div>`,
        d === "waiting" ? html`<span class="warn">waiting</span><div class="sub2">waiting for Reindex: Hangar fetches a new or changed remote source only when you start it</div>`
          : d === "docfail" ? html`<span class="bad">failed 08:00</span><div class="sub2">the connector's answer was cut (over 400 KB): not indexed, the last version kept</div>`
          : d === "trashed" ? html`<span class="bad">removed 08:00</span><div class="sub2">the file is in Drive's trash: its text is no longer served</div>`
          : html`<span class="ok">unchanged 08:00</span><div class="sub2">edited 2026-12-14 · $0.01</div>`],
      ["gdrive", html`<b>Release runbooks</b> ${tag("trust low")}<div class="sub2 mono">Drive folder demo-runbooks · via gdrive</div>`,
        d === "waiting" ? html`<span class="warn">waiting</span><div class="sub2">waiting for Reindex: Hangar fetches a new or changed remote source only when you start it</div>`
          : d === "removals" ? html`<span class="warn">waiting 08:00</span><div class="sub2">2 of 2 documents would be removed: nothing removed yet; click Reindex to confirm</div><div class="sub2">${btn("Reindex to confirm", { icon: "refresh", cls: "sm" })}</div>`
          : d === "refused" ? html`<span class="bad">failed 08:00</span><div class="sub2">“Rotation notes” asked for a call Hangar did not plan (<span class="mono">share_file</span>): refused before it ran; this document keeps its last version</div>`
          : html`<span class="ok">changed 08:00</span><div class="sub2">2 documents, 2 read · skipped: 1 Sheets · $0.01</div>`]);
  }
  // #15 slice 3c: Confluence pages through the owner's Atlassian connector, every call pinned by Hangar.
  const c = opts.confluence;
  if (c) {
    const wait = html`<span class="warn">waiting</span><div class="sub2">waiting for Reindex: Hangar fetches a new or changed remote source only when you start it</div>`;
    remoteRows.push(
      ["confluence", html`<b>Release checklist</b><div class="sub2 mono">page 5767522 · example.atlassian.net · via atlassian</div>`,
        c === "waiting" ? wait
          : c === "site" ? html`<span class="bad">failed 08:00</span><div class="sub2">the connector answered from another site (other.atlassian.net): nothing indexed, the last version kept</div>`
          : c === "gone" ? html`<span class="bad">removed 08:00</span><div class="sub2">the page is not on example.atlassian.net, or no longer shared with you: its text is no longer served</div>`
          : html`<span class="ok">unchanged 08:00</span><div class="sub2">read to compare: same text as 2026-12-17 · under $0.01</div>`],
      ["confluence", html`<b>Release engineering</b> ${tag("trust low")}<div class="sub2 mono">page 5767501 and the pages under it · example.atlassian.net · via atlassian</div>`,
        c === "waiting" ? wait
          : c === "removals" ? html`<span class="warn">waiting 08:00</span><div class="sub2">12 of 12 pages would be removed: nothing removed yet; click Reindex to confirm</div><div class="sub2">${btn("Reindex to confirm", { icon: "refresh", cls: "sm" })}</div>`
          : c === "more" ? html`<span class="warn">changed 08:00</span><div class="sub2">250 pages, 4 read · more than 250 pages under it: only the first 250 are indexed, nothing removed · $0.03</div>`
          : html`<span class="ok">changed 08:00</span><div class="sub2">12 pages, 2 read · skipped: 1 folders, 1 whiteboards · $0.02</div>`]);
  }
  const remoteCard = opts.remote || d || c ? card({ icon: "refresh", title: "Remote sources", aside: "fetched by Hangar on Reindex and the pack's refresh", body: tbl(["Kind", "Where", "Last fetch"], remoteRows),
    note: html`Hangar fetches a new or changed remote source only when you click Reindex; then on the pack's refresh, never at startup.${opts.remote ? " Pages: https only, never a private address, at most 2 MB, no redirects followed. GitHub folders are read with your GitHub login (gh), only the files that changed." : ""}${d ? " Google Docs and Drive folders are read through your Drive connector in Claude: Hangar allows only the exact reads it planned (one session per document), and refuses every other call before it runs. A Drive folder's documents are served at trust low: anyone who can add a file to it adds a document." : ""}${c ? " Confluence pages are read through your Atlassian connector in Claude: Hangar allows only the exact reads it planned (one session per page), and checks every answer came from the source's site. A page alone is read at each refresh to compare (Confluence gives no version for it); pages under a tree's root are read only when they changed. A tree's pages are served at trust low: anyone who can add a page under it adds a document." : ""}` }) : "";
  const sources = SOURCES[k.id].map(([kind, where, ok], i) => [kind, html`<span class="mono">${where}</span>`, missing && i === 0 ? html`<span class="bad">missing</span>` : ok == null ? "—" : html`<span class="ok">yes</span>`]);
  detail(html`
    ${dhead(html`${pill(k.stale ? "stale" : "fresh", k.stale ? "warn" : "ok")}${tag(`trust ${k.trust}`)}`, btn("Refresh now", { icon: "refresh" }), { href: "#", label: "Knowledge" })}
    ${head(k.name, [`fresh as of ${k.stale ? "2026-12-12 09:00" : "2026-12-15 08:00"}`, k.id === "lumen-repo" ? html`refreshes on <span class="mono">0 */6 * * *</span>` : k.id === "lumen-list" ? html`refreshes on <span class="mono">0 8 * * *</span>` : k.id === "release-docs" || k.id === "team-wiki" ? html`refreshes on <span class="mono">0 9 * * *</span>` : "no refresh schedule", "stale after 48 h"], k.id === "lumen-repo" ? "The example/lumen checkout: code, docs and ADRs. Pulled is off; I keep it current myself." : "")}
    ${tagLine(k.tags || [], { editing: tagEdit, file: `knowledge/${k.id}/knowledge.yaml` })}
    ${k.error ? alert("The last refresh failed.", k.error, "warn") : ""}
    ${opts.waitingPack ? alert("A source waits for you.", "Hangar fetches a new or changed remote source only when you start it, so the last refresh kept the pack as it was. Press Reindex to fetch it; nothing has failed.", "info") : ""}
    ${missing ? alert("A source is missing.", "Automations that link this pack fail their health check until it is back.", "bad") : ""}
    ${opts.node ? nodeView(opts) : html`${k.id === "lumen-repo" ? indexCard(opts) : k.id === "release-docs" ? driveIndexCard(opts.drive) : k.id === "team-wiki" ? wikiIndexCard(opts.confluence) : ""}${opts.search !== undefined ? searchCard(opts.search, opts) : ""}${opts.entity !== undefined ? entitiesCard(opts.entity, opts.entityMode) : ""}${k.id === "lumen-repo" && !opts.indexing && !opts.refused ? changesCard() : ""}${k.id === "lumen-repo" && opts.derived ? derivedCard(opts.derived) : ""}`}
    ${remoteCard}${card({ icon: "folder", title: "Sources", body: tbl(["Kind", "Where", "Present"], sources), note: k.id === "lumen-repo" ? html`<span class="mono">access: both</span>: runs get the folder read-only and can look the index up. With <span class="mono">lookup</span> they get only the lookup, never the folder.` : "" })}
    ${card({ icon: "bot", title: "Used by", body: k.used.length ? html`<div class="pad chipset">${k.used.map((a) => lnk(a, "#"))}</div>` : html`<div class="empty-line">No automation links this pack yet.</div>` })}
    ${opts.versions ? card({ icon: "layers", title: "Versions", aside: "the last 7; runs record the one they read", body: tbl(["Version", "Since", "Read by"], [[html`<span class="mono">60ace4c</span> ${pill("current", "ok")}`, "2026-12-15 08:00", "3 runs"], [html`<span class="mono">9b1e0d2</span>`, "2026-12-14 08:00", "1 run"], [html`<span class="mono">4f77a10</span>`, "2026-12-13 08:00", "—"]]) }) : ""}
    ${card({ title: "Refresh history", body: grid(3, [kv("Last attempt", at(k.error ? "2026-12-15 08:00" : "2026-12-15 08:00")), kv("Last success", at(k.stale ? "2026-12-12 09:00" : "2026-12-15 08:00")), kv("Purpose", k.id === "lumen-repo" ? "ground answers in the code" : k.id === "release-docs" ? "how a release is cut and voted on" : k.id === "team-wiki" ? "the team's release pages in Confluence" : "what was decided before")]) })}`);
  if (refreshed) toasts([["Pulled 14 new commits"]]);
}

view("knowledge", {
  label: "Knowledge", icon: "layers", summary: "Deep context, refreshed over time; read-only to agents.",
  states: {
    index: { label: "Index", covers: ["GET /knowledge", "freshness rings"], render: () => page("") },
    fresh: { label: "Fresh pack", sel: true, covers: ["sources", "used by", "Refresh now"], render: () => page("lumen-repo") },
    stale: { label: "Stale, refresh failed", sel: true, render: () => page("lumen-list") },
    missing: { label: "Source missing", sel: true, render: () => page("lumen-repo", { missing: true }) },
    refreshed: { label: "Refreshed", sel: true, render: () => page("lumen-repo", { refreshed: true }) },
    empty: { label: "Empty", render: () => page("", { packs: [] }) },
    "tag-filter": { label: "Filtered by #lumen", covers: ["tag strip"], render: () => page("lumen-repo", { tags: ["lumen"] }) },
    versions: { label: "Versions read by runs", sel: true, covers: ["knowledge version ids", "last 7 kept"], render: () => page("lumen-repo", { versions: true }) },
    "pack-index": { label: "Index: documents, sections, what changed", sel: true, tall: true, covers: ["GET /knowledge/:id/index", "changed at the last refresh", "Reindex"], render: () => page("lumen-repo") },
    "pack-search": { label: "Searching the pack, as a run would", sel: true, tall: true, covers: ["GET /knowledge/:id/search?q=", "FTS5 ranked"], render: () => page("lumen-repo", { search: "max_batch_size" }) },
    "pack-entity": { label: "An entity: where it is declared and mentioned", sel: true, tall: true, covers: ["GET /knowledge/:id/entity?name=", "definitions and mentions, each fenced per node"], render: () => page("lumen-repo", { entity: "SchedulerJob" }) },
    "pack-entity-cut": { label: "A common name: mentions cut at the search cap", sel: true, tall: true, covers: ["at least N", "2,000 hits read"], render: () => page("lumen-repo", { entity: "SchedulerJob", entityMode: "cut" }) },
    "pack-entity-none": { label: "No entity by that name", sel: true, tall: true, render: () => page("lumen-repo", { entity: "kubernetes_pod", entityMode: "none" }) },
    "pack-search-none": { label: "Nothing matches", sel: true, covers: ["empty result"], render: () => page("lumen-repo", { search: "kubernetes executor", none: true }) },
    "pack-node": { label: "One section: its text and history", sel: true, tall: true, covers: ["GET /knowledge/:id/nodes?key=", "versions kept"], render: () => page("lumen-repo", { node: true }) },
    "pack-skipped": { label: "A pack past its limits", sel: true, tall: true, covers: ["20,000 files / 64 MB", "skipped counted"], render: () => page("lumen-repo", { skipped: true }) },
    "pack-waiting": { label: "A source waits for Reindex: not stale, not failed (#88)", sel: true, tall: true, covers: ["knowledge_state.waiting", "Reindex clears it"], render: () => page("lumen-repo", { remote: "waiting", waitingPack: true }) },
    "pack-refused": { label: "A pack an automation may write is not indexed", sel: true, covers: ["writable check", "folder grant still works"], render: () => page("lumen-repo", { refused: true }) },
    "pack-derived": { label: "Derived values: current, stale, this month's spend", sel: true, tall: true, covers: ["GET /knowledge/:id/derived", "per document, recomputed on input change"], render: () => page("lumen-repo", { derived: "current" }) },
    "pack-derive-confirm": { label: "Derive now: what it computes and costs first", sel: true, tall: true, covers: ["POST /knowledge/:id/derive {dry_run}", "max_values, max_usd_per_month"], render: () => { page("lumen-repo", { derived: "none" }); deriveConfirm(); } },
    "pack-derived-waiting": { label: "Derivations waiting for the month's budget", sel: true, tall: true, covers: ["waiting, never failed", "notified once"], render: () => page("lumen-repo", { derived: "waiting" }) },
    "pack-node-links": { label: "A section's links inside the pack", sel: true, tall: true, covers: ["GET /knowledge/:id/node (links_to, links_from)", "missing target", "grouped by document"], render: () => page("lumen-repo", { node: true, links: "links" }) },
    "pack-node-links-none": { label: "A section with no links", sel: true, tall: true, covers: ["empty"], render: () => page("lumen-repo", { node: true, links: "none" }) },
    "pack-node-links-flat": { label: "A Drive document: links are not read", sel: true, tall: true, covers: ["only dir, git, github"], render: () => page("lumen-repo", { node: true, links: "flat" }) },
    "pack-node-derived": { label: "A document with its derived summary", sel: true, tall: true, covers: ["GET /knowledge/:id/node (derived)"], render: () => page("lumen-repo", { node: true, derived: true }) },
    "pack-remote": { label: "Remote sources: a page and a GitHub folder, each with its last fetch", sel: true, tall: true, covers: ["url: hash only, pinned public address", "github: blob SHAs, only changed blobs fetched"], render: () => page("lumen-repo", { remote: "ok" }) },
    "pack-remote-waiting": { label: "A new remote source waits for Reindex", sel: true, tall: true, covers: ["the owner starts every remote source"], render: () => page("lumen-repo", { remote: "waiting" }) },
    "pack-drive-waiting": { label: "New Drive sources wait for Reindex", sel: true, tall: true, covers: ["the owner starts every remote source"], render: () => page("release-docs", { drive: "waiting" }) },
    "pack-drive": { label: "Google Docs and a Drive folder, read through the connector", sel: true, tall: true, covers: ["titles, connector, cost", "skipped by kind", "trust low for folders"], render: () => page("release-docs", { drive: "ok" }) },
    "pack-drive-removals": { label: "A refresh that would remove most or all of a folder's documents waits for Reindex", sel: true, tall: true, covers: ["nothing removed until the owner confirms"], render: () => page("release-docs", { drive: "removals" }) },
    "pack-drive-refused": { label: "A document asked for an unplanned call: refused before it ran", sel: true, tall: true, covers: ["one poisoned document fails only itself"], render: () => page("release-docs", { drive: "refused" }) },
    "pack-drive-docfail": { label: "A cut answer is never indexed as the whole document", sel: true, tall: true, covers: ["truncation fails the document"], render: () => page("release-docs", { drive: "docfail" }) },
    "pack-drive-trashed": { label: "A trashed Google Doc is removed", sel: true, tall: true, covers: ["confidentiality over keeping a copy"], render: () => page("release-docs", { drive: "trashed" }) },
    "pack-confluence-waiting": { label: "New Confluence sources wait for Reindex", sel: true, tall: true, covers: ["the owner starts every remote source"], render: () => page("team-wiki", { confluence: "waiting" }) },
    "pack-confluence": { label: "A Confluence page and a page tree, read through the connector", sel: true, tall: true, covers: ["title, site, connector, cost", "skipped by kind", "trust low for a tree", "a page alone is read to compare"], render: () => page("team-wiki", { confluence: "ok" }) },
    "pack-confluence-removals": { label: "A tree whose pages all vanished waits for Reindex", sel: true, tall: true, covers: ["nothing removed until the owner confirms"], render: () => page("team-wiki", { confluence: "removals" }) },
    "pack-confluence-more": { label: "A tree past 250 pages", sel: true, tall: true, covers: ["the listing is incomplete: nothing removed"], render: () => page("team-wiki", { confluence: "more" }) },
    "pack-confluence-site": { label: "An answer from another site is refused", sel: true, tall: true, covers: ["page ids repeat across sites"], render: () => page("team-wiki", { confluence: "site" }) },
    "pack-confluence-gone": { label: "A page that is gone or no longer shared is removed", sel: true, tall: true, covers: ["confidentiality over keeping a copy"], render: () => page("team-wiki", { confluence: "gone" }) },
    "pack-remote-failed": { label: "A fetch that failed keeps the last index", sel: true, tall: true, covers: ["curl error named", "the last index kept"], render: () => page("lumen-repo", { remote: "failed" }) },
    "pack-indexing": { label: "Indexing", sel: true, covers: ["one job per pack"], render: () => page("lumen-repo", { indexing: true }) },
    "tag-add": { label: "Tagging a pack", sel: true, covers: ["knowledge.yaml tags", "PUT /knowledge/:id/tags"], render: () => page("review-history", { tagEdit: "" }) },
  },
});
