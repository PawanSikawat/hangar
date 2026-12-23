// #74: Fix all safe, on Health. One confirm applies every fix Hangar can make without a model, that can never widen what
// a run may do, and that starts nothing running. Brought up to what is built (review round 2).
//
// Rules the states below show:
//  - safe means all of: (1) no AI tool is asked, (2) the WHOLE file that goes live is judged, not only the lines changed:
//    a skill or guideline may hold name, description and tags in its front matter and nothing else; a pack an automation
//    links is left out; a connector level is compared with the Change… allow-list, (3) it starts nothing running (an
//    automation's own file is Fix…'s click), (4) the file then loads, whole, in a dry run on a private copy;
//  - kinds that qualify: wording fixes of a pack, skill or guideline that does not load; all of one automation's connector
//    levels as ONE fix; a local pack reindexed (no file changes, nothing to undo);
//  - never in: grants, a new host, anything a model suggests, an automation's own file, anything held (an unreadable hold
//    state counts as held; so does a global file a held automation links), remote packs, a pack's own Refresh, Tighten…;
//  - the preview is the exact combined diff with each fix's reason and proof; nothing is written before the confirm;
//  - applying is per fix: hash inside the lock, dry run, the journal row first, then the file; a stale or non-loading fix
//    writes nothing and is named; a batch where nothing applied records nothing;
//  - every applied fix has its own audit entry, History row and Undo (on the row, and on the card with Undo all);
//    every open batch has its own card, with its age; refusals are kept beside it; a reload shows them.
import { view, layout, top, html, head, card, btn, alert, pill, tag, tbl, fold, dialog, toasts, diff, ic, checkPill, checkRing, stats, dhead, lnk } from "../mock.js";

const mono = (t) => html`<span class="mono">${t}</span>`;
const PACK = "knowledge/release-guide/knowledge.yaml";
const SKILL = "automations/pr-digest/skills/triage/SKILL.md";
const PRD = "automations/pr-digest/automation.yaml";
const KIND = { definition: "Definition", level: "Connector level", reindex: "Reindex" };
const PROOF = { definition: "wording only", level: "narrows only", reindex: "neutral" };

// The safe fixes, in the order they are applied.
const FIXES = [
  { kind: "definition", file: PACK, who: "release-guide", words: "Quote the value on line 1", history: false,
    reason: "Hangar's own fix makes the file load. It changes 1 line of wording and nothing a run may do; no automation starts running because of it.",
    diff: [["@", "line 1"], ["-", "name: Release guide: how we ship"], ["+", 'name: "Release guide: how we ship"']] },
  { kind: "definition", file: SKILL, who: "pr-digest", words: "Quote the value on line 3", history: true,
    reason: "Hangar's own fix makes the file load. It changes 1 line of wording and nothing a run may do; no automation starts running because of it.",
    diff: [["@", "line 3"], ["-", "description: Sort: pull requests by risk"], ["+", 'description: "Sort: pull requests by risk"']] },
  { kind: "level", file: PRD, who: "pr-digest", words: "Lower github from write to read, then slack from write to read", history: true,
    reason: "Its runs never used more than read of github (13 runs looked at). Its runs never used more than read of slack (13 runs looked at). One step down each; nothing else in the file changes.",
    diff: [["@", PRD], ["", "capabilities:"], ["-", "  connectors: { github: write, slack: write }"], ["+", "  connectors: { github: read, slack: read }"]],
    note: "Undo widens github again to write, slack again to write" },
  { kind: "reindex", file: null, who: "lumen-list", words: "Reindex lumen-list", history: false,
    reason: "Its files changed since it was last indexed. Hangar rebuilds the search index from the pack's own local files; it fetches nothing and changes no definition file.", diff: null },
];
const PROOFTEXT = { definition: "wording only", level: "narrowing: write → read, write → read", reindex: "no definition file changes" };

// What stays out, each with the one reason and, where the owner's own click is on another page, a link.
const OUT = [
  { what: "automations/release-notes/automation.yaml does not load", kind: "Would start running", why: "it would start release-notes running again: it has not been running, so that is for you to decide; use Fix… on it.", link: "#" },
  { what: "skills/sorter/SKILL.md does not load", kind: "Widens", why: "it would bring allowed-tools: Bash, hooks: {\"pre\":\"x\"} into pr-review's runs once the file loads: use Fix… to review it.", link: "#" },
  { what: "knowledge/team-wiki/knowledge.yaml does not load", kind: "Widens", why: "it would bring the pack's sources and access into pr-digest's runs once the file loads: use Fix… to review it.", link: "#" },
  { what: "automations/issue-triage/automation.yaml does not load", kind: "Needs an AI tool", why: "Hangar has no fix of its own for this one. Fix… can ask your default AI tool, on your click." },
  { what: "skills/voice/SKILL.md does not load", kind: "Held", why: "weekly-pulse is held after a possible prompt injection: nothing is changed on it.", link: "#" },
  { what: "Reindex vendor-docs", kind: "Remote pack", why: "a remote pack is fetched over the network, so its Reindex stays your own click on the Knowledge page.", link: "#" },
  { what: "Refresh Lumen list", kind: "Its own click", why: "3 h old (limit 1 h); a refresh runs the pack's own refresh and fetches its sources, so it stays your click on the Knowledge page.", link: "#" },
];
const outTable = (rows = OUT) => tbl(["Left out", "Why it is not in", ""], rows.map((o) => [o.what, html`${o.why}${o.link ? html` ${lnk("Open", o.link)}` : ""}`, tag(o.kind, o.kind === "Widens" ? "warn" : "")]));
const n = FIXES.length;
const files = [...new Set(FIXES.filter((f) => f.file).map((f) => f.file))].length;
const counts = `${n} fixes in ${files} files and 1 index`;

// ---- the Health page -------------------------------------------------------------------------------------------

const row = (status, label, cat, det) => html`<div class="check-row">${checkRing(status)}<span class="lab">${label}<small>${cat}</small></span><span class="det">${det}</span></div>`;

function safeCard(o = {}) {
  if (o.error) {
    return card({ icon: "alert", title: "Safe fixes", body: html`<div class="pad">${alert("Fix all safe could not be listed.", "the server did not answer", "bad", btn("Retry", { icon: "refresh", cls: "sm" }))}</div>` });
  }
  if (o.none) {
    return card({ icon: "check", title: "Safe fixes", aside: "none waiting", body: html`<div class="pad muted">Nothing Hangar can fix by itself right now. It looks again after each re-check.</div>`,
      note: "A fix is safe when no AI tool is asked, it can never widen what a run may do, and the file then loads." });
  }
  const unsafe = o.onlyUnsafe;
  return card({
    icon: "check", title: "Safe fixes", tag: unsafe ? "0" : n, aside: unsafe ? "none that Hangar may apply together" : counts,
    right: btn(unsafe ? "Fix all safe (0)" : `Fix all safe (${n})`, { kind: "primary", icon: "check", disabled: unsafe, kbd: unsafe ? "" : "⇧A" }),
    body: html`<div class="pad stack">
      ${unsafe ? "" : tbl(["Fix", "Where", "Kind"], FIXES.map((f) => [f.words, mono(f.who), tag(KIND[f.kind])]))}
      ${fold("What counts as safe", "all three, or it is left out", html`<div class="pad stack">
        <div>${ic("check")} <b>No AI tool.</b> Hangar's own deterministic fixes only.</div>
        <div>${ic("check")} <b>It can never widen, and starts nothing.</b> The same list that marks a widening in Change… runs on the file before and after; anything it does not know to be harmless counts as widening, and the fix is left out. A fix that would make an automation run again that has not been running is left out too: that is Fix…'s click.</div>
        <div>${ic("check")} <b>The file then loads.</b> A fix that would break it is refused with nothing written.</div>
        <div class="muted">Never in: one-click grants, a new host, anything a model suggests, an automation's own file that does not load, a held automation, remote packs, Tighten….</div></div>`, !!o.rules)}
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
    <div class="note-act">${stats([["Healthy", allGood ? 4 : 2, "ok"], ["Warnings", allGood ? 0 : 2, allGood ? "" : "warn"], ["Failing", allGood ? 0 : 1, allGood ? "" : "bad"], ["Definition problems", allGood ? 0 : 3, allGood ? "" : "bad"]])}${btn("Re-check everything", { icon: "refresh" })}</div>
    ${result || ""}
    ${safeCard(safe)}
    ${allGood ? "" : card({ icon: "alert", title: "Definition problems", tag: 3, body: tbl(["File", "Problem", ""], [
      [mono(PACK), html`mapping values are not allowed in this context at line 1 column 22<div class="sub2 ok">Hangar can fix this: quote the value on line 1.</div>`, btn("Fix…", { cls: "sm" })],
      [mono(SKILL), "mapping values are not allowed in this context at line 3 column 19", btn("Fix…", { cls: "sm" })],
      [mono("automations/issue-triage/automation.yaml"), "mapping values are not allowed in this context at line 14 column 19", btn("Fix…", { cls: "sm" })]]) })}
    ${card({ icon: "bot", title: "pr-digest", right: checkPill("warn"), body: html`<div class="checks">${row("warn", "Connector: github", "connector", "granted write; its last 41 runs only read")}</div>` })}`);
}

// ---- the preview -----------------------------------------------------------------------------------------------

function fixBlock(f) {
  return html`<div class="stack">
    <div class="row-actions"><b>${f.words}</b>${tag(KIND[f.kind])}${mono(f.who)}${pill(PROOF[f.kind], "ok", "check")}</div>
    <div class="muted">${f.reason}</div>
    ${f.diff ? html`${mono(f.file)}${diff(f.diff)}` : html`<div class="sub2">No file changes: the index is rebuilt from the pack's files. Reindexing again is the way back, so there is no Undo.</div>`}
    <div class="sub2 ok">Checked: ${PROOFTEXT[f.kind]}${f.kind === "reindex" ? "" : "; the file then loads"}.</div>
    ${f.kind === "definition" && !f.history ? html`<div class="sub2 muted">It belongs to no one automation, so it appears in the Audit log, not in a History.</div>` : ""}</div>`;
}

function previewDialog() {
  dialog(`Fix all safe: ${n} changes?`, html`<div class="stack">
    <div>${counts}. No AI tool is asked, none can widen what a run may do or start anything running, and each file loads afterwards. Hangar proved it again just now.</div>
    ${FIXES.map(fixBlock)}
    ${fold(`Left out (${OUT.length})`, "not in this confirm", outTable())}
    <div class="muted">Each fix is applied on its own, checked against the file you see here. If a file changed since, or would not load, that fix writes nothing and the others still go on. Each applied fix has its own History row and its own Undo.</div></div>`,
  html`${btn("Cancel", { kind: "quiet" })}${btn(`Apply ${n} fixes`, { kind: "primary", icon: "check" })}`, { icon: "check", wide: true });
}

function previewSmall() {
  dialog("Fix all safe: 1 change?", html`<div class="stack">
    <div>1 fix, 1 file. No AI tool is asked, none can widen what a run may do or start anything running, and each file loads afterwards. Hangar proved it again just now.</div>
    ${fixBlock(FIXES[2])}
    <div class="muted">Each fix is applied on its own. Each applied fix has its own History row and its own Undo.</div></div>`, html`${btn("Cancel", { kind: "quiet" })}${btn("Apply 1 fix", { kind: "primary", icon: "check" })}`, { icon: "check", wide: true });
}

// A batch nothing of which went in records nothing: a dialog names what was refused, and the page lists them again.
function nothingApplied() {
  dialog("Fix all safe: nothing was applied", html`<div class="stack">
    ${alert("Nothing was written.", "Each fix was refused on its own; the page lists them again as they are now.", "warn")}
    ${tbl(["Fix", "Where", "Why"], [[FIXES[0].words, mono(FIXES[0].who), "the file changed since the preview: nothing was written"], [FIXES[2].words, mono("pr-digest"), "automations/pr-digest/automation.yaml changed since the preview: nothing was written"]])}</div>`,
  btn("Close", { kind: "quiet" }), { icon: "alert", wide: true });
}

// ---- the result ------------------------------------------------------------------------------------------------

function undoCell(f) {
  return html`${btn("Undo", { cls: "sm", icon: "refresh", title: f.note || "" })}${f.note ? html`<div class="sub2 muted">${f.note}</div>` : ""}`;
}
function batchCard(kind, { age = "3m ago" } = {}) {
  const partly = kind === "partly";
  const undone = kind === "undone";
  const rows = FIXES.map((f, i) => {
    if (partly && i === 1) return [f.words, mono(f.who), pill("not applied", "bad"), "the file changed since the preview: nothing was written"];
    if (undone) return [f.words, mono(f.who), pill(f.kind === "reindex" ? "undone" : "undone"), f.kind === "reindex" ? "file as before" : "file as before"];
    return [f.words, mono(f.who), pill("applied", "ok", "check"), f.kind === "reindex" ? html`<span class="muted">nothing to undo: reindex again to go back</span>` : undoCell(f)];
  });
  const title = undone ? "Fix all safe undone" : partly ? "Fix all safe: 3 of 4 applied" : `Fix all safe: ${n} fixes applied`;
  return card({
    icon: partly ? "alert" : "check", title, aside: age,
    right: undone ? "" : btn(partly ? "Undo the 2 applied" : "Undo all", { icon: "refresh", kind: "primary" }),
    body: html`<div class="pad stack">
      ${partly ? alert("1 fix was not applied.", "A fix that is stale or would not load writes nothing. The others are in and each has its own History row.", "warn") : undone ? alert("Every file is as it was before.", "Each undo was exact.", "ok") : ""}
      ${tbl(["Fix", "Where", "Result", "Detail"], rows)}
    </div>`,
    note: "Undo puts each file back, exactly, and only while it is as the fix left it. A file you changed since is left alone and named.",
  });
}
const olderBatch = () => card({
  icon: "check", title: "Fix all safe: 1 fix applied", aside: "2 d ago", right: btn("Undo all", { icon: "refresh", kind: "primary" }),
  body: html`<div class="pad stack">${tbl(["Fix", "Where", "Result", "Detail"], [[FIXES[1].words, mono("pr-digest"), pill("applied", "ok", "check"), undoCell(FIXES[1])]])}</div>`,
  note: "Undo puts each file back, exactly, and only while it is as the fix left it. A file you changed since is left alone and named.",
});

// Undo all when a file changed since: every kept file is named, with why; the rest was put back.
function undoPartly() {
  dialog("Undo: 2 of 3 could be put back", html`<div class="stack">
    ${alert("1 fix was kept as it is.", "A file changed since the fix would lose your later edit, so it was left alone.", "warn")}
    ${tbl(["Fix", "Where", "Result"], [
      [FIXES[0].words, mono(FIXES[0].who), html`${pill("kept", "warn")} <span class="muted">${PACK} changed since the fix, so it was kept as it is</span>`],
      [FIXES[2].words, mono("pr-digest"), pill("undone", "ok", "check")],
      [FIXES[3].words, mono("lumen-list"), pill("left as is", "ok", "check")]])}</div>`,
  btn("Close", { kind: "quiet" }), { icon: "refresh", wide: true });
}

// ---- History on the automation's page --------------------------------------------------------------------------

function historyPage(undone = false) {
  top(["Build", "Automations", "pr-digest"]);
  const { list, detail } = layout("split", { sel: true });
  list(html`<div class="rows"><div class="row on"><span class="ring ok"></span><a href="#">pr-digest</a><span class="age">3h</span></div><div class="row"><span class="ring ok"></span><a href="#">release-notes</a><span class="age">18m</span></div></div>`);
  const fix = (n) => html`Fixed: quote the value on line 3 <span class="muted">· ${n} of 4 in one Fix all safe</span>`;
  const level = html`Connector level: github: write → read <span class="muted">· 3 of 4 in one Fix all safe</span>`;
  const older = ["Hangar, Analyse", "added a rule: keep the opening to two lines", "6d"];
  // The row that made a change carries its Undo only while the fix is applied: undone, the row loses it.
  const rows = undone
    ? [[html`<b>you</b>`, html`Fix undone: quote the value on line 3; the file is as before`, "just now"], [html`<b>you</b>`, html`${fix(2)}`, "2m"], [html`<b>you</b>`, html`${level} ${btn("Undo", { cls: "sm", icon: "refresh" })}`, "2m"], older]
    : [[html`<b>you</b>`, html`${fix(2)} ${btn("Undo", { cls: "sm", icon: "refresh" })}`, "just now"], [html`<b>you</b>`, html`${level} ${btn("Undo", { cls: "sm", icon: "refresh" })}`, "just now"], older];
  detail(html`
    ${dhead(html`${checkPill("pass")}${tag("schedule")}`, html`${btn("Run", { kind: "primary", icon: "play" })}`, { href: "#", label: "Automations" })}
    ${head("pr-digest", ["cron 0 9 * * MON", "Claude Code · sonnet"], "Every Monday: my open PRs and the reviews waiting on me.")}
    ${fold("History", "changes made through Hangar, newest first", html`${tbl(["By", "Change", "Since"], rows)}<div class="pad muted">Edits you make in an editor are not recorded here. A fix to a global skill, guideline or pack belongs to no one automation: it is in the Audit log.</div>`, true)}`);
}

// ---- friction ------------------------------------------------------------------------------------------------------

function frictionPage() {
  top(["Settings", "Friction"]);
  const { detail } = layout("canvas");
  detail(html`${head("Friction", ["Counts and times on this machine; nothing is sent anywhere."])}
    ${card({ icon: "clock", title: "Fix all safe", aside: "last 8 weeks", body: tbl(["Measure", ["Value", "num"], "Detail"], [
      ["Opened", html`<b>11</b>`, "previews of Fix all safe"],
      ["Applied", html`<b>82%</b>`, "9 of 11 previews were confirmed"],
      ["Applied whole", html`<b>78%</b>`, "7 of 9 batches had every fix go in"],
      ["Fixes applied together", html`<b>31</b>`, "each one a separate fix, edit and Undo"],
      ["Refused", html`<b>3</b>`, "stale 2 · would not load 1 · other 0"],
    ]), note: "Counts only: kinds, ids and numbers, never a file name or text." })}`);
}

const P = (fn, opts) => () => { healthPage(opts); if (fn) fn(); };
const R = (result) => ({ result });

view("fixall", {
  label: "Fix all safe", icon: "pulse", nav: "health", shape: "canvas",
  summary: "One confirm applies every fix Hangar makes without a model, that can never widen and that starts nothing running (#74).",
  states: {
    page: { label: "Health: the Safe fixes card with Fix all safe (4), ⇧A, and what is left out", sel: true, covers: ["the button with its count and key", "the list in words", "left-out list with Open links"], render: P(null, { safe: { rules: false } }) },
    rules: { label: "What counts as safe: the whole file, starts nothing, loads; and what is never in", sel: true, covers: ["whole-file judgement", "an automation's own file is Fix…'s click", "never: grants, hosts, held, remote, Tighten"], render: P(null, { safe: { rules: true, openOut: true } }) },
    preview: { label: "The preview: the combined diff, each fix with its reason, proof, and where it is recorded", sel: true, tall: true, covers: ["exact combined diff", "per-fix proof pill", "Audit log line for a global file", "own History row and Undo"], render: P(previewDialog) },
    "preview-one": { label: "The preview with one fix (all of a file's levels are one)", sel: true, covers: ["N = 1", "two levels, one fix"], render: P(previewSmall) },
    applied: { label: "Applied: the batch's card with its age, Undo per fix and Undo all; the toast offers Undo all", sel: true, tall: true, covers: ["audit entry per fix", "History row per fix", "Undo all", "age", "reindex has nothing to undo", "Undo widens again"], render: P(() => toasts([["Fix all safe: 4 fixes applied", "ok", "Undo all"]]), { safe: { none: true }, ...R(batchCard("applied")) }) },
    "older-batch": { label: "An older batch stays undoable: every open batch has its own card", sel: true, tall: true, covers: ["every open batch listed", "age from the batch"], render: P(null, { safe: { none: true }, ...R(html`${batchCard("applied", { age: "3m ago" })}${olderBatch()}`) }) },
    partly: { label: "Partly refused: one stale, the others in; the refusal is kept, so a reload shows it", sel: true, tall: true, covers: ["a changed file is skipped, with why", "a failing fix does not stop the others", "refused rows kept server-side"], render: P(() => toasts([["Fix all safe: 3 of 4 applied; 1 not applied", "warn", "Undo all"]]), { safe: { none: true }, ...R(batchCard("partly")) }) },
    "refused-all": { label: "Nothing was applied: a dialog names each refusal, and nothing is recorded", sel: true, covers: ["no batch, no audit row, no applied event", "each refusal named"], render: P(nothingApplied) },
    undone: { label: "Undone: every file as before; the batch's own rows are listed", sel: true, tall: true, covers: ["Undo exact", "the batch's rows after the last Undo"], render: P(() => toasts([["Undone: every file is as before", "ok"]]), R(batchCard("undone"))) },
    "undo-partly": { label: "Undo when a file changed since: the dialog names every kept file", sel: true, covers: ["kept per file, named with why", "no lost later edit"], render: P(undoPartly, R(batchCard("applied"))) },
    history: { label: "History on the automation: its own row and Undo per fix", sel: true, covers: ["History row per fix", "marked as one of a Fix all safe", "Undo on the row"], render: () => historyPage(false) },
    "history-undone": { label: "History after an Undo: the undone row loses its Undo", sel: true, covers: ["reverted row", "Undo gone once undone"], render: () => historyPage(true) },
    error: { label: "The list could not be read: an error card with Retry (a good card is never replaced by it on a refresh)", sel: true, covers: ["error card with Retry", "a failed refresh keeps the last good card"], render: P(null, { safe: { error: true } }) },
    nothing: { label: "Nothing to fix: the card says so, the button is not offered", sel: true, covers: ["N = 0"], render: P(null, { safe: { none: true }, allGood: true }) },
    "only-left-out": { label: "Only fixes that stay out: Fix all safe (0), disabled, with why", sel: true, covers: ["N = 0 with items left out", "never a widening in the list"], render: P(null, { safe: { onlyUnsafe: true, openOut: true } }) },
    friction: { label: "Friction log: openings, confirmed, whole, fixes, refused by why", shape: "canvas", nav: "settings", covers: ["friction kinds fixall.*"], render: frictionPage },
  },
});
