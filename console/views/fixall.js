// #74: Fix all safe, on Health. One confirm applies every fix Hangar can make without a model and that can never
// widen what a run may do.
//
// Rules the states below show:
//  - safe means all three: (1) no AI tool is asked, (2) the change is proved narrowing or neutral by the same
//    allow-list Change… (#83) uses for widening (core::change::widen), run on the files before and after, and
//    (3) the file then loads. A fix that fails any of the three is not in the list; it is named apart with why;
//  - three kinds qualify: Hangar's own definition fixes that touch wording only, a connector level its runs never
//    used lowered one step, a local knowledge pack reindexed (no file changes, so no diff and nothing to undo);
//  - never in: one-click grants, a new host, anything a model must suggest, a held automation, remote packs
//    (their Reindex stays owner-only), Tighten… (its own click: it can drop an action used rarely);
//  - the preview is the exact combined diff, one block per fix with its reason; nothing is written before the confirm;
//  - applying is per fix, in its own edit lock: the previewed hash is checked inside the lock, the file is written
//    atomically and put back if it would not load; a refused fix writes nothing and the others go on;
//  - every applied fix has its own audit entry and History row (History is per automation), and the result offers one
//    Undo all that calls each row's own exact Undo (a file changed since is left alone and named).
import { view, layout, top, html, head, card, btn, alert, pill, tag, tbl, fold, dialog, toasts, diff, ic, checkPill, checkRing, stats, dhead } from "../mock.js";

const mono = (t) => html`<span class="mono">${t}</span>`;
const REL = "automations/release-notes/automation.yaml";
const PRD = "automations/pr-digest/automation.yaml";

// The safe fixes, in the order they are applied.
const FIXES = [
  {
    id: "q", kind: "Definition", file: REL, who: "release-notes", words: "Quote the value on line 9",
    reason: "A value with a colon is quoted so the file loads. Only a step's wording changes.",
    diff: [["@", "line 9"], ["-", "    instructions: Summarise each merged PR: title, author, why it matters."], ["+", '    instructions: "Summarise each merged PR: title, author, why it matters."']],
    proof: "wording only: steps → instructions",
  },
  {
    id: "t", kind: "Definition", file: REL, who: "release-notes", words: "Rename titel to title on line 12",
    reason: "A misspelt key of a step, written the way the file's format spells it. Chained with the fix above (one file, one write).",
    diff: [["@", "line 12"], ["-", "  - titel: Draft"], ["+", "  - title: Draft"]],
    proof: "wording only: steps → title",
  },
  {
    id: "c", kind: "Connector level", file: PRD, who: "pr-digest", words: "Lower github from write to read",
    reason: "Its last 41 runs over 90 days read from github and never wrote. One step down; Hangar never lowers below what a run used.",
    diff: [["@", "capabilities.connectors"], ["-", "    github: write"], ["+", "    github: read"]],
    proof: "narrowing: connector level write → read",
  },
  {
    id: "r", kind: "Reindex", file: "knowledge/lumen-list", who: "lumen-list", words: "Reindex the local pack",
    reason: "Its files changed 3 days ago and the index is behind (stale warning). It rebuilds a search index from the pack's own files.",
    diff: null,
    proof: "no definition file changes",
  },
];

// What stays out, each with the one reason.
const OUT = [
  { what: "issue-triage's definition does not load (line 14)", kind: "Needs an AI tool", why: "Hangar has no fix of its own: the indentation is probably wrong. Fix… can ask Claude Code, on your click." },
  { what: "Allow hooks.example.org for pr-review", kind: "Widens", why: "A one-click grant adds a host. Never in a batch; open it from the automation." },
  { what: "Reindex the pack vendor-docs", kind: "Remote pack", why: "Reindex of a remote pack stays your own click on the Knowledge page." },
  { what: "Lower slack on weekly-pulse", kind: "Held", why: "weekly-pulse is held. Nothing is changed on a held automation." },
  { what: "Tighten… release-notes: drop 2 unused actions", kind: "Its own click", why: "It narrows, but removes actions you may want again; it shows its own list of what was and was not used." },
];

const outTable = (rows = OUT) => tbl(["Left out", "Why it is not in", ""], rows.map((o) => [o.what, o.why, tag(o.kind, o.kind === "Widens" ? "warn" : "")]));
const n = FIXES.length;
const files = [...new Set(FIXES.filter((f) => f.diff).map((f) => f.file))].length;

// ---- the Health page -------------------------------------------------------------------------------------------

const row = (status, label, cat, det) => html`<div class="check-row">${checkRing(status)}<span class="lab">${label}<small>${cat}</small></span><span class="det">${det}</span></div>`;

function safeCard(o = {}) {
  if (o.none) {
    return card({ icon: "check", title: "Safe fixes", aside: "none waiting", body: html`<div class="pad muted">Nothing Hangar can fix by itself right now. It looks again after each re-check.</div>`,
      note: "A fix is safe when no AI tool is asked, it can never widen what a run may do, and the file then loads." });
  }
  const unsafe = o.onlyUnsafe;
  return card({
    icon: "check", title: "Safe fixes", tag: unsafe ? "0" : n, aside: unsafe ? "none that Hangar may apply together" : `${n} fixes in ${files} files and 1 index`,
    right: btn(unsafe ? "Fix all safe (0)" : `Fix all safe (${n})`, { kind: "primary", icon: "check", disabled: unsafe, kbd: "A" }),
    body: html`<div class="pad stack">
      ${unsafe ? "" : tbl(["Fix", "Where", "Kind"], FIXES.map((f) => [f.words, mono(f.who), tag(f.kind)]))}
      ${fold("What counts as safe", "all three, or it is left out", html`<div class="pad stack">
        <div>${ic("check")} <b>No AI tool.</b> Hangar's own deterministic fixes only.</div>
        <div>${ic("check")} <b>It can never widen.</b> The same list that marks a widening in Change… runs on the file before and after; anything it does not know to be harmless counts as widening, and the fix is left out.</div>
        <div>${ic("check")} <b>The file then loads.</b> A fix that would break it is refused with nothing written.</div>
        <div class="muted">Never in: one-click grants, a new host, anything a model suggests, a held automation, remote packs, Tighten….</div></div>`, !!o.rules)}
      ${fold(`Left out (${OUT.length})`, "each with why", outTable(), !!o.openOut)}
    </div>`,
    note: unsafe ? "Fix… on a definition problem still works one at a time." : "Fix all safe shows the exact combined change first and writes nothing until you confirm.",
  });
}

function healthPage({ safe = {}, allGood = false, result = null } = {}) {
  top(["Govern", "Health"]);
  const { detail } = layout("canvas");
  detail(html`
    ${head("Health", ["Checks come from each automation's definition: its executor, tools, paths, connectors, knowledge and extra checks. A failing check blocks runs."])}
    <div class="note-act">${stats([["Healthy", allGood ? 4 : 2, "ok"], ["Warnings", allGood ? 0 : 2, allGood ? "" : "warn"], ["Failing", allGood ? 0 : 1, allGood ? "" : "bad"], ["Definition problems", allGood ? 0 : 2, allGood ? "" : "bad"]])}${btn("Re-check everything", { icon: "refresh" })}</div>
    ${result || ""}
    ${safeCard(safe)}
    ${allGood ? "" : card({ icon: "alert", title: "Definition problems", tag: 2, body: tbl(["File", "Problem", ""], [
      [mono(REL), html`mapping values are not allowed in this context at line 9 column 24<div class="sub2 ok">Hangar can fix this: quote the value on line 9.</div>`, btn("Fix…", { cls: "sm" })],
      [mono("automations/issue-triage/automation.yaml"), "mapping values are not allowed in this context at line 14 column 19", btn("Fix…", { cls: "sm" })]]) })}
    ${card({ icon: "bot", title: "pr-digest", right: checkPill("warn"), body: html`<div class="checks">${row("warn", "Connector: github", "connector", "granted write; its last 41 runs only read")}</div>` })}`);
}

// ---- the preview -----------------------------------------------------------------------------------------------

function fixBlock(f) {
  return html`<div class="stack fixall-item">
    <div class="row-actions"><b>${f.words}</b>${tag(f.kind)}${mono(f.who)}${pill(f.proof.startsWith("no ") ? "neutral" : "narrows only", "ok", "check")}</div>
    <div class="muted">${f.reason}</div>
    ${f.diff ? html`${mono(f.file)}${diff(f.diff)}` : html`<div class="sub2">No file changes: the index is rebuilt from the pack's files. Reindexing again is the way back, so there is no Undo.</div>`}
    <div class="sub2 ok">Checked: ${f.proof}; the file then loads.</div></div>`;
}

function previewDialog() {
  dialog(`Fix all safe: ${n} changes?`, html`<div class="stack">
    <div>${n} fixes, ${files} files and 1 index. No AI tool is asked, none can widen what a run may do, and each file loads afterwards. Hangar proved it again just now.</div>
    ${FIXES.map((f) => fixBlock(f))}
    ${fold(`Left out (${OUT.length})`, "not in this confirm", outTable())}
    <div class="muted">Each fix is applied on its own, checked against the file you see here. If a file changed since, or would not load, that fix writes nothing and the others still go on. Each applied fix has its own History row; one Undo puts every file back.</div></div>`,
  html`${btn("Cancel", { kind: "quiet" })}${btn(`Apply ${n} fixes`, { kind: "primary", icon: "check" })}`, { icon: "check", wide: true });
}

function previewSmall() {
  dialog("Fix all safe: 1 change?", html`<div class="stack">
    <div>1 fix, 1 file. No AI tool is asked, it cannot widen what a run may do, and the file loads afterwards.</div>
    ${fixBlock(FIXES[2])}
    <div class="muted">The other 5 things Hangar can see are left out.</div></div>`, html`${btn("Cancel", { kind: "quiet" })}${btn("Apply 1 fix", { kind: "primary", icon: "check" })}`, { icon: "check", wide: true });
}

// ---- the result ------------------------------------------------------------------------------------------------

const done = (f) => [f.words, mono(f.who), pill("applied", "ok", "check"), f.diff ? "own History row" : "reindexed"];
function resultCard(kind) {
  const partly = kind === "partly";
  const rows = partly ? [
    done(FIXES[0]), done(FIXES[1]),
    [FIXES[2].words, mono(FIXES[2].who), pill("not applied", "bad"), html`The file changed after the preview (its hash is not the one you saw). Nothing was written. Open Health again to see it as it is now.`],
    [FIXES[3].words, mono(FIXES[3].who), pill("not applied", "bad"), html`The pack's folder is gone, so there is nothing to index. Nothing was changed.`],
  ] : kind === "undone" ? FIXES.map((f) => [f.words, mono(f.who), pill(f.diff ? "undone" : "left as is", ""), f.diff ? "file as before" : "reindexing needs no undo"]) : FIXES.map((f) => done(f));
  const title = kind === "undone" ? "Fix all safe undone" : partly ? "Fix all safe: 2 of 4 applied" : `Fix all safe: ${n} applied`;
  return card({
    icon: partly ? "alert" : "check", title, aside: "just now",
    right: kind === "undone" ? "" : btn(partly ? "Undo the 2 applied" : "Undo all", { icon: "refresh", kind: "primary" }),
    body: html`<div class="pad stack">
      ${partly ? alert("2 fixes were not applied.", "A fix that is stale or would not load writes nothing. The others are in and each has its own History row.", "warn") : kind === "undone" ? alert("Every file is as it was before.", "Each undo was exact. The reindexed pack was left as it is.", "ok") : ""}
      ${tbl(["Fix", "Where", "Result", "Detail"], rows)}
    </div>`,
    note: kind === "undone" ? "Audited per fix, shown in each automation's History." : "Undo all puts each file back, exactly, and only while it is as the fix left it. A file you changed since is left alone and named.",
  });
}

function undoPartly() {
  dialog("Undo all: 1 of 2 files could be put back", html`<div class="stack">
    ${alert("release-notes was changed since the fixes.", "Nothing was undone for it: your later edit would be lost. pr-digest was put back exactly.", "warn")}
    ${tbl(["Fix", "Where", "Result"], [[FIXES[0].words, mono("release-notes"), pill("kept", "warn")], [FIXES[1].words, mono("release-notes"), pill("kept", "warn")], [FIXES[2].words, mono("pr-digest"), pill("undone", "ok", "check")]])}</div>`,
  html`${btn("Close", { kind: "quiet" })}`, { icon: "refresh" });
}

// ---- History on the automation's page --------------------------------------------------------------------------

function historyPage(undone = false) {
  top(["Build", "Automations", "pr-digest"]);
  const { list, detail } = layout("split", { sel: true });
  list(html`<div class="rows"><div class="row on"><span class="ring ok"></span><a href="#">pr-digest</a><span class="age">3h</span></div><div class="row"><span class="ring ok"></span><a href="#">release-notes</a><span class="age">18m</span></div></div>`);
  const fix = html`${mono("definition.tuned")} Lowered github from write to read <span class="muted">· 1 of 4 in one Fix all safe</span>`;
  const older = ["Hangar, Analyse", "added a rule: keep the opening to two lines", "6d"];
  const rows = undone
    ? [[html`<b>you</b>`, html`${mono("definition.untuned")} undid “Lower github from write to read”: the file is as before`, "just now"], [html`<b>you</b>, Fix all safe`, fix, "2m"], older]
    : [[html`<b>you</b>, Fix all safe`, html`${fix} ${btn("Undo", { cls: "sm", icon: "refresh" })}`, "just now"], older];
  detail(html`
    ${dhead(html`${checkPill("pass")}${tag("schedule")}`, html`${btn("Run", { kind: "primary", icon: "play" })}`, { href: "#", label: "Automations" })}
    ${head("pr-digest", ["cron 0 9 * * MON", "Claude Code · sonnet"], "Every Monday: my open PRs and the reviews waiting on me.")}
    ${fold("History", "changes made through Hangar, newest first", html`${tbl(["By", "Change", "Since"], rows)}<div class="pad muted">Each fix of a Fix all safe has its own row and its own Undo, here on the automation it changed.</div>`, true)}`);
}

// ---- friction ------------------------------------------------------------------------------------------------------

function frictionPage() {
  top(["Settings", "Friction"]);
  const { detail } = layout("canvas");
  detail(html`${head("Friction", ["Counts and times on this machine; nothing is sent anywhere."])}
    ${card({ icon: "clock", title: "Clearing Health", aside: "last 8 weeks", body: tbl(["Measure", ["Before", "num"], ["Now", "num"], "Detail"], [
      ["Clicks to clear Health", html`<b>11</b>`, html`<b>3</b>`, "median per visit with at least 3 fixable items; Fix all safe, confirm, Close"],
      ["Time to clear", html`<b>4m 10s</b>`, html`<b>35s</b>`, "p50, from opening Health to no safe fix left"],
      ["Fix all safe applied whole", "", html`<b>82%</b>`, "9 of 11 batches had every fix go in"],
      ["Refused in a batch", "", html`<b>3</b>`, "stale 2 · would not load 1"],
    ]), note: "Counts only: kinds, ids and numbers, never a file name or text." })}`);
}

const P = (fn, opts) => () => { healthPage(opts); if (fn) fn(); };
const R = (kind) => ({ result: resultCard(kind) });

view("fixall", {
  label: "Fix all safe", icon: "pulse", nav: "health", shape: "canvas",
  summary: "One confirm applies every fix Hangar makes without a model and that can never widen (#74).",
  states: {
    page: { label: "Health: the Safe fixes card with Fix all safe (4) and what is left out", sel: true, covers: ["the button with its count", "the list in words", "left-out list"], render: P(null, { safe: { rules: false } }) },
    rules: { label: "What counts as safe: three tests, and what is never in", sel: true, covers: ["no AI tool", "never widens (the Change… allow-list)", "loads afterwards", "never: grants, hosts, held, remote, Tighten"], render: P(null, { safe: { rules: true, openOut: true } }) },
    preview: { label: "The preview: the combined diff, one block per fix with its reason", sel: true, tall: true, covers: ["exact combined diff", "per-fix reasons and proof", "left out named", "per fix apply, hash inside the lock"], render: P(previewDialog) },
    "preview-one": { label: "The preview with one fix", sel: true, covers: ["N = 1"], render: P(previewSmall) },
    applied: { label: "Applied: all four, with Undo all", sel: true, tall: true, covers: ["audit entry per fix", "History row per fix", "Undo all"], render: P(() => toasts([["Fix all safe: 4 applied.", "ok", "Undo all"]]), { safe: { none: true }, ...R("applied") }) },
    partly: { label: "Partly refused: one stale, one would not load; the others are in", sel: true, tall: true, covers: ["a changed file is skipped, with why", "a failing fix does not stop the others", "nothing written for a refused one"], render: P(() => toasts([["Fix all safe: 2 of 4 applied; 2 not applied.", "warn", "Undo the 2"]]), { safe: { none: true }, ...R("partly") }) },
    undone: { label: "Undone: every file as before", sel: true, tall: true, covers: ["Undo exact", "the reindex is not undone"], render: P(() => toasts([["Undid Fix all safe: every file is as before.", "ok"]]), R("undone")) },
    "undo-partly": { label: "Undo all when one file changed since: it is kept, the rest are put back", sel: true, covers: ["Undo refused per file, named", "no lost later edit"], render: P(undoPartly, R("applied")) },
    history: { label: "History on the automation: its own row and Undo per fix", sel: true, covers: ["History row per fix", "marked as one of a Fix all safe"], render: () => historyPage(false) },
    "history-undone": { label: "History after an Undo of one fix", sel: true, covers: ["reverted row"], render: () => historyPage(true) },
    nothing: { label: "Nothing to fix: the card says so, the button is not offered", sel: true, covers: ["N = 0"], render: P(null, { safe: { none: true }, allGood: true }) },
    "only-left-out": { label: "Only fixes that stay out: Fix all safe (0), disabled, with why", sel: true, covers: ["N = 0 with items left out", "never a widening in the list"], render: P(null, { safe: { onlyUnsafe: true, openOut: true } }) },
    friction: { label: "Friction log: clicks and time to clear Health, before and after", shape: "canvas", nav: "settings", covers: ["friction kinds fixall.*"], render: frictionPage },
  },
});
