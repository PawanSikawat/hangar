// #87: share a general instruction. One guideline for many automations.
//
// Rules the states below show:
//  - Change… (and Talk it through) offers "Just this automation" (the default, today's behaviour) or "Make it a shared
//    guideline" only when Hangar itself finds nothing specific to the job in the text: the model's word is not enough;
//  - a shared guideline that already says something close is offered for extending, with the exact line added and the
//    automations that already use it named, so the owner sees whom it changes;
//  - the same rule in the local guidelines of two or more automations becomes a suggestion in the Inbox and on each
//    automation: one new guidelines/<id>.md, a link in each, the local copies removed;
//  - a shared guideline changes other automations, so it is a widening: the preview names every automation and every
//    file, held or paused ones are listed but not ticked, and nothing is written without the click;
//  - the text passes the learned-rule checks (no links, addresses, hidden characters or Markdown structure);
//  - Undo restores every file byte for byte and is refused if any was edited since.
import { view, layout, top, html, head, card, btn, alert, pill, tag, kv, grid, tbl, fold, dialog, toasts, check, diff, ic, dhead, lnk, row, meta, runRing, tabs, keys, checkPill } from "../mock.js";
import { questionBlock } from "../question.js";

const mono = (t) => html`<span class="mono">${t}</span>`;
const SENTENCE = "Keep replies short, no emoji, and sign off with my first name.";
const RULE = "Keep replies short, with no emoji, and sign off with the owner's first name.";
const SHARED = "keep-replies-short";

// ---- the automations a rule can be shared with ---------------------------------------------------------------------

const AUTOS = [
  { id: "pr-reply", name: "PR reply helper", note: "this automation", origin: true },
  { id: "issue-triage", name: "Issue triage", note: "uses 2 guidelines" },
  { id: "docs-links", name: "Docs link check", note: "uses 1 guideline" },
  { id: "release-notes", name: "Release notes", note: "paused", state: "paused", why: "paused: it does not run, so nothing would change for now" },
  { id: "inbox-sweep", name: "Inbox sweep", note: "held", state: "held", why: "held after a possible prompt injection: release it first" },
];

function autoRow(a, ticked) {
  const on = a.origin || (ticked ?? !a.state);
  return html`<div class="share-row${a.state ? ` is-${a.state}` : ""}">
    ${a.origin ? html`<span class="check on"><i></i></span>` : check("", on, { a: a.state === "held" ? { disabled: "" } : {} })}
    <div class="share-who"><b>${a.name}</b> <span class="muted mono">${a.id}</span>${a.state ? pill(a.state, a.state === "held" ? "bad" : "warn") : ""}${a.origin ? pill("always", "") : ""}
      <div class="sub2 muted">${a.why || a.note}</div></div></div>`;
}

const offerBox = (o = {}) => {
  const shared = o.mode === "shared" || o.mode === "extend";
  return html`<div class="share-offer" id="share-offer">
    <div class="share-q"><b>This sounds like how you want every reply written.</b> Use it for other automations too?</div>
    <div class="share-rule">${RULE}</div>
    <div class="share-modes">
      <label class="radio${shared ? "" : " on"}"><input type="radio" name="mode"${shared ? "" : " checked"}><i></i><span><b>Just this automation</b> ${pill("default", "")}<div class="sub2 muted">Adds the line to ${mono("guidelines/learned.md")} here, as Change… does today. Nothing else is touched.</div></span></label>
      <label class="radio${shared ? " on" : ""}"><input type="radio" name="mode"${shared ? " checked" : ""}><i></i><span><b>Make it a shared guideline</b><div class="sub2 muted">${o.mode === "extend" ? "Add it to a shared guideline that already says something close, and tick who uses it." : html`One new ${mono(`guidelines/${SHARED}.md`)}; each automation you tick gets a link to it.`}</div></span></label>
    </div>
    ${shared ? html`<div class="share-body">
      ${o.mode === "extend" ? extendBox() : ""}
      <div class="share-list-h"><b>Who uses it</b> <span class="muted">· ${o.mode === "extend" ? "automations that already use it are not listed" : "tick the automations that should get the link"}</span></div>
      <div class="share-list">${AUTOS.filter((a) => !(o.mode === "extend" && a.id === "docs-links")).map((a) => autoRow(a, o.ticked?.[a.id]))}</div>
      ${alert("A shared guideline changes how other automations write.", "It is a widening: the preview names every automation and every file before anything is written. Held and paused automations are listed but not ticked.", "warn")}
    </div>` : ""}
  </div>`;
};

function extendBox() {
  return html`<div class="share-extend">
    <div class="share-ext-h">${pill("close match", "info")} <b>Public voice</b> ${mono("guidelines/public-voice.md")} <span class="muted">already says something close:</span></div>
    <div class="share-rule quiet">Replies are short and friendly; no emoji.</div>
    <div class="share-modes tight">
      <label class="radio on"><input type="radio" name="ext" checked><i></i><span><b>Extend Public voice</b> ${pill("recommended", "ok")}<div class="sub2 muted">Adds one line to the end of it. No near-duplicate is made.</div></span></label>
      <label class="radio"><input type="radio" name="ext"><i></i><span><b>Make a new guideline instead</b></span></label>
    </div>
    <div class="sub2 muted">It is used today by <b>Issue triage</b>, <b>Docs link check</b> and <b>Weekly PR digest</b>. All three will read the added line.</div>
  </div>`;
}

function proposalBody(o = {}) {
  return html`<div class="stack">
    <div class="muted">Proposed by Claude Code for $0.04 from your sentence. This is the exact edit to <b>this automation's own files</b>. Hangar has changed nothing yet.</div>
    <div class="sentence-echo">${SENTENCE}</div>
    <div class="chg"><div class="hd"><b>1. Keep replies short and signed with your first name</b></div>
      ${diff([["@", "guidelines/learned.md"], ["", "Edit or delete any of these rules."], ["", ""], ["+", `- ${RULE}`]])}
      <div class="why"><b>Why</b> Your sentence: “keep replies short, no emoji, and sign off with my first name”.</div></div>
    ${o.note ? html`<div class="muted share-note" id="share-note">Not offered as a shared guideline: it is kept for this automation only: the line names “pull request”, which this automation is about.</div>` : offerBox(o)}
    <div id="summary" class="apply-sum">${ic("info")}<span>${o.mode === "shared" || o.mode === "extend" ? html`<b>Share instead of apply.</b> The line is then not added to ${mono("learned.md")} here; it lives in the shared guideline, and this automation links it.` : html`<b>Applying 1 of 1 changes.</b> The write still has to load, or nothing is written.`}</span></div>
  </div>`;
}

function proposalDialog(o = {}) {
  const shared = o.mode === "shared" || o.mode === "extend";
  dialog("Change: PR reply helper", proposalBody(o),
    html`${btn("Cancel", { kind: "quiet" })}${btn("Propose again", { icon: "refresh" })}${shared ? btn("Preview the shared change", { kind: "primary", icon: "check" }) : btn("Try it, then apply", { kind: "primary", icon: "check" })}`, { icon: "sparkle", wide: true });
}

// ---- the preview: every automation and every file --------------------------------------------------------------------

const NEW_FILE = [["@", `guidelines/${SHARED}.md`], ["+", "---"], ["+", "name: Keep replies short"], ["+", "description: A writing rule shared by several automations."], ["+", "---"], ["+", ""], ["+", `- ${RULE}`]];
const LINK = (id) => [["@", `automations/${id}/automation.yaml`], ["", "name: " + id], ["-", "guidelines: [review-format]"], ["+", "guidelines: [review-format, keep-replies-short]"]];
const LINK_NEW = (id) => [["@", `automations/${id}/automation.yaml`], ["", "description: Drafts a short reply to each comment."], ["+", "guidelines: [keep-replies-short]"]];
const EXTEND = [["@", "guidelines/public-voice.md"], ["", "- Replies are short and friendly; no emoji."], ["+", `- ${RULE}`]];
const REMOVE = (id) => [["@", `automations/${id}/guidelines/learned.md`], ["", "Edit or delete any of these rules."], ["-", `- ${RULE}`]];

function previewBody(o = {}) {
  const merge = o.kind === "merge";
  const extend = o.kind === "extend";
  const files = merge ? 6 : 3;
  return html`<div class="stack">
    ${alert(merge ? "Hangar will move one rule into a shared guideline." : "A shared guideline changes other automations.", merge ? "It says the same thing in the local guidelines of three automations. After this it is written once, and each of them links it." : "Every automation and file below is named. Nothing is written until you click, and Undo puts every file back byte for byte.", "warn")}
    <div class="share-files">
      <div><b>${files} files change</b> <span class="muted">· previewed as ${mono("a3f9…c21e")}</span></div>
      ${tbl(["File", "What happens", "Affects"], merge ? [
        [mono(`guidelines/${SHARED}.md`), pill("new", "ok"), "the three below"],
        [mono("automations/pr-reply/automation.yaml"), pill("link added", "info"), "PR reply helper"],
        [mono("automations/pr-reply/guidelines/learned.md"), pill("local copy removed", "warn"), "PR reply helper"],
        [mono("automations/issue-triage/automation.yaml"), pill("link added", "info"), "Issue triage"],
        [mono("automations/issue-triage/guidelines/learned.md"), pill("local copy removed", "warn"), "Issue triage"],
        [mono("automations/docs-links/automation.yaml"), pill("link added", "info"), "Docs link check"],
      ] : extend ? [
        [mono("guidelines/public-voice.md"), pill("one line added", "info"), "Issue triage, Docs link check, Weekly PR digest (already use it) + PR reply helper"],
        [mono("automations/pr-reply/automation.yaml"), pill("link added", "info"), "PR reply helper"],
        [mono("automations/release-notes/automation.yaml"), pill("link added", "info"), "Release notes (paused: you ticked it)"],
      ] : [
        [mono(`guidelines/${SHARED}.md`), pill("new", "ok"), "the two below"],
        [mono("automations/pr-reply/automation.yaml"), pill("link added", "info"), "PR reply helper"],
        [mono("automations/issue-triage/automation.yaml"), pill("link added", "info"), "Issue triage"],
      ])}
    </div>
    ${extend ? diff(EXTEND) : diff(NEW_FILE)}
    ${merge ? html`${diff(REMOVE("pr-reply"))}${diff(REMOVE("issue-triage"))}${diff(LINK_NEW("docs-links"))}` : html`${diff(LINK_NEW("pr-reply"))}${diff(LINK("issue-triage"))}`}
    ${merge ? html`<div class="share-list-h"><b>Automations</b> <span class="muted">· the rule is in all five; two are not ticked</span></div>
      <div class="share-list">${[
        { id: "pr-reply", name: "PR reply helper", note: "has it in learned.md" },
        { id: "issue-triage", name: "Issue triage", note: "has it in learned.md" },
        { id: "docs-links", name: "Docs link check", note: "has it in review-format.md: the local line stays, the link is added" },
        { id: "release-notes", name: "Release notes", note: "paused", state: "paused", why: "paused: its local copy stays" },
        { id: "inbox-sweep", name: "Inbox sweep", note: "held", state: "held", why: "held after a possible prompt injection: its local copy stays" },
      ].map((a) => autoRow(a))}</div>` : ""}
    <div class="muted">${merge ? "Anything not named here is not touched. A held automation is never changed." : "The text passed the same checks as a learned rule: no links, addresses, hidden characters or Markdown structure."} The edit is journalled first, so a stop in the middle is settled from the files at the next start.</div>
  </div>`;
}

function previewDialog(o = {}) {
  dialog(o.kind === "merge" ? "Share one rule across 3 automations?" : "Share this guideline?", previewBody(o),
    html`${btn("Cancel", { kind: "quiet" })}${btn(o.kind === "merge" ? "Write the shared guideline" : "Write it", { kind: "primary", icon: "check" })}`, { icon: "sparkle", wide: true });
}

// ---- the suggestion card: Inbox, and on each automation ----------------------------------------------------------------

const MERGE_Q = { kind: "suggestion", recommended: "change", reason: "the same line is in the local guidelines of 3 automations",
  choices: [{ id: "change", label: "Change…", effect: "Widens: writes one shared guideline, links it from 3 automations and removes their local copies; Undo puts every file back.", widens: true },
    { id: "keep", label: "Keep as is", effect: "Changes nothing and is not suggested again.", widens: false }] };

function mergeRow(on) {
  return row(runRing("queued"), html`<a href="#">Share one rule: “${RULE.slice(0, 40)}…”</a>`, "2h", meta([html`<span class="info">shared guideline</span>`, "in 3 automations"]), { on, id: "sg1" });
}

function mergeDetail(status = "pending") {
  const pending = status === "pending";
  return html`
    ${dhead(html`${pill(pending ? "suggested" : status, pending ? "info" : status === "applied" ? "ok" : "warn")}<span class="muted">from your own guidelines · it changes other automations</span>`, "", { href: "#", label: "Inbox" })}
    ${head(`Share one rule: “${RULE.slice(0, 40)}…”`, [lnk("PR reply helper", "#"), lnk("Issue triage", "#"), lnk("Docs link check", "#"), html`suggested 2h ago`])}
    ${pending ? questionBlock(MERGE_Q) : ""}
    ${status === "applied" ? alert("Shared: the rule is now in one guideline.", html`${mono(`guidelines/${SHARED}.md`)} is linked from 3 automations and their local copies are gone. Undo puts every file back exactly while none was edited since.`, "ok", btn("Undo", { icon: "refresh" })) : ""}
    ${status === "refused" ? alert("Not undone: nothing was changed.", html`${mono("automations/issue-triage/guidelines/learned.md")} was edited since the share, so Hangar will not guess. Put your edit aside, or leave the share as it is.`, "bad") : ""}
    ${status === "stale" ? alert("No longer suggested.", html`${mono("automations/pr-reply/guidelines/learned.md")} no longer has the line (you edited it). Nothing was changed.`, "warn") : ""}
    ${status === "undone" ? alert("Undone: the local copies are back.", "Every file is exactly as it was. Hangar will not suggest this again.") : ""}
    ${card({ icon: "edit", title: "The rule", aside: html`the same words in 3 automations`, body: html`<div class="pad stack"><div class="share-rule">${RULE}</div>
      ${tbl(["Automation", "Where it is now"], [[lnk("PR reply helper", "#"), mono("guidelines/learned.md")], [lnk("Issue triage", "#"), mono("guidelines/learned.md")], [lnk("Docs link check", "#"), mono("guidelines/review-format.md")]])}</div>`,
      note: "Found by comparing the words of each local guideline, ignoring capitals, punctuation and spacing. No model is used." })}
    ${alert("Why it is safe to offer:", "It names no automation, trigger, repository or action, and it passes the same checks as a learned rule. A rule that mentions something specific to one job is never offered. Local is the default: this changes nothing until you click Change….")}`;
}

function mergePage(status = "pending", confirm = false) {
  top(["Work", "Inbox", `Share one rule: “${RULE.slice(0, 40)}…”`]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(html`<div class="list-top">${tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], "pending", "", { hrefFor: () => "#" })}</div><div class="rows">${mergeRow(true)}</div>${keys([["j k", "move"], ["a", "change"], ["r", "keep"]])}`);
  D(mergeDetail(status));
  if (confirm) previewDialog({ kind: "merge" });
}

function autoPage(inner, o = {}) {
  top(["Build", "Automations", "PR reply helper"]);
  const { list, detail } = layout("split", { sel: true });
  list(html`<div class="list-head">${btn("New…", { icon: "plus", cls: "sm" })}</div><div class="rows"><div class="row on"><span class="ring ok"></span><a href="#">PR reply helper</a><span class="age">3h</span></div><div class="row"><span class="ring ok"></span><a href="#">Issue triage</a><span class="age">18m</span></div></div>`);
  detail(html`
    ${dhead(html`${checkPill("pass")}${tag("event")}`, html`${btn("Check health", { icon: "pulse" })}${btn("Pause", { icon: "pause" })}${btn("Run", { kind: "primary", icon: "play" })}`, { href: "#", label: "Automations" })}
    ${head("PR reply helper", ["on pull request comments", "Claude Code · sonnet"], "Drafts a short reply to each comment on my pull requests.")}
    <div class="two"><div class="stack">
      ${o.merge ? card({ icon: "sparkle", title: "Learning", aside: "a rule shared with others", id: "share-card", body: html`<div class="pad stack">
        <div><b>Share one rule across 3 automations?</b></div>
        <div class="share-rule">${RULE}</div>
        <div class="sub2 muted">It is in ${mono("guidelines/learned.md")} here, and in Issue triage and Docs link check. Hangar would write it once in ${mono(`guidelines/${SHARED}.md`)}, link it from each, and remove the local copies.</div>
        <div class="row-actions">${btn("Change…", { kind: "primary", icon: "check" })}${btn("Keep as is", { kind: "quiet" })}</div></div>`,
        note: "Nothing is written until you click. The preview names every automation and file." }) : ""}
      ${o.applied ? card({ icon: "sparkle", title: "Shared guideline", aside: "just now", body: html`<div class="pad stack">
        <div>${RULE}</div>
        ${grid(3, [kv("Shared file", mono(`guidelines/${SHARED}.md`), "new"), kv("Automations", "3", "PR reply helper, Issue triage, Docs link check"), kv("Local copies", "removed", "2 files")])}
        <div class="row-actions">${btn("Undo", { icon: "refresh", kind: "primary" })}${btn("View the diff", { cls: "quiet" })}</div></div>`, note: "Undo puts every file back byte for byte, and is refused if any was edited since." }) : ""}
      ${o.outside ? alert("Undo is not offered.", html`Weekly digest links ${mono(SHARED)}, which this share made: undoing would leave it a link to nothing. Take the link out of ${mono("automations/paused-one/automation.yaml")} first.`, "warn") : ""}
      ${o.refused ? alert("Not undone: nothing was changed.", html`${mono("automations/issue-triage/guidelines/learned.md")} was edited since it was shared. Hangar puts back exact files only. Undo is offered again when that file is as the share left it.`, "bad") : ""}
      ${o.history ? fold("History", "changes made through Hangar, newest first", html`${tbl(["By", "Change", "Since"], [
        [html`<b>you</b>, through Change…`, html`${mono("change.shared")} shared “${RULE.slice(0, 44)}…” as ${mono(SHARED)} · linked here and in 2 other automations`, "just now"],
        ["Hangar, Analyse", "added a rule: keep the opening to two lines", "6d"]])}<div class="pad muted">Edits you make in an editor are not recorded here.</div>`, true) : ""}
    </div><div class="stack">
      ${card({ icon: "book", title: "Guidelines", body: tbl(["Guideline", "Where"], [[lnk("Learned from your decisions", "#"), html`<span class="muted">local</span>`], ...(o.applied ? [[lnk("Keep replies short", "#"), html`<span class="muted">shared · used by 3</span>`]] : [])]) })}
    </div></div>`);
  if (inner) inner();
}

const P = (fn, opts = {}) => () => autoPage(fn, opts);

function staleDialog() {
  dialog("Share this guideline?", html`<div class="stack">
    ${alert("The files changed after this preview, so nothing was written.", html`${mono("automations/issue-triage/automation.yaml")} was edited 2 min ago, outside Hangar. It was ${mono("a3f9…c21e")} in the preview and is ${mono("7be0…44d1")} now. Nothing was written.`, "warn")}
    <div class="muted">Open the preview again to base it on the files as they are now.</div></div>`, html`${btn("Cancel", { kind: "quiet" })}${btn("Preview again", { kind: "primary", icon: "refresh" })}`, { icon: "sparkle", wide: true });
}

function refusedDialog() {
  dialog("Share this guideline?", html`<div class="stack">
    ${alert("This text cannot be shared.", "It names this job (its trigger and an action), so it stays local. Hangar decides this itself: the model's word is not enough.", "bad")}
    <div class="share-rule">Mention the release number in the reply, and tag the release-notes action.</div>
    <div class="muted">“Just this automation” is always available and is the default.</div></div>`, html`${btn("Cancel", { kind: "quiet" })}${btn("Just this automation", { kind: "primary", icon: "check" })}`, { icon: "sparkle", wide: true });
}

// ---- states -----------------------------------------------------------------------------------------------------------------

view("share", {
  label: "Share a guideline", icon: "compass", nav: "automations", summary: "A general instruction becomes one guideline for many automations; repeats are merged (#87).",
  states: {
    "offer-local": { label: "Change… offers the choice: just this automation is the default", sel: true, tall: true, covers: ["notice a general instruction", "local by default", "words of the offer"], render: P(() => proposalDialog({ mode: "local" })) },
    "offer-shared": { label: "Make it a shared guideline: tick the automations; held and paused ones are not ticked", sel: true, tall: true, covers: ["automations to tick", "held and paused unticked with the reason", "a wider change is a warning"], render: P(() => proposalDialog({ mode: "shared" })) },
    extend: { label: "A shared guideline already says something close: extend it", sel: true, tall: true, covers: ["reuse first", "who already uses it is named", "no near-duplicate"], render: P(() => proposalDialog({ mode: "extend" })) },
    "offer-note": { label: "A single line that is not general: one muted line says why it is kept local", sel: true, covers: ["local by default", "the offer area says why nothing is offered"], render: P(() => proposalDialog({ note: true })) },
    "not-general": { label: "Specific to the job: sharing is refused by Hangar, not only by the model", sel: true, covers: ["local by default", "Hangar judges it itself"], render: P(refusedDialog) },
    preview: { label: "The preview names every automation and file; nothing is written yet", sel: true, tall: true, covers: ["every automation and file named", "widening", "nothing without a click"], render: P(() => previewDialog({ kind: "new" })) },
    "preview-extend": { label: "The preview of an extension: the line added, and who already uses it", sel: true, tall: true, covers: ["how extending is shown", "existing users named"], render: P(() => previewDialog({ kind: "extend" })) },
    "merge-inbox": { label: "Inbox: the same rule is in 3 automations; Change… or Keep as is", sel: true, tall: true, covers: ["merge suggestion card", "one-click suggestion flow"], render: () => mergePage("pending") },
    "merge-auto": { label: "On the automation: the same suggestion beside its Learning card", sel: true, covers: ["suggestion on the automation"], render: P(null, { merge: true }) },
    "merge-preview": { label: "The merge preview: the new file, each link, each local copy removed", sel: true, tall: true, covers: ["exact edits", "held automations unticked", "files listed"], render: () => mergePage("pending", true) },
    applied: { label: "Applied: Undo on the card, the History row, a toast", sel: true, tall: true, covers: ["applied with Undo", "History row"], render: P(() => toasts([["Shared “Keep replies short” with 3 automations: 2 local copies removed.", "ok", "Undo"]]), { applied: true, history: true }) },
    "merge-applied": { label: "Inbox: applied, with Undo", sel: true, tall: true, covers: ["Undo on the suggestion"], render: () => mergePage("applied") },
    "undo-refused": { label: "Undo refused: a file was edited since", sel: true, tall: true, covers: ["Undo is exact", "refused after an edit"], render: () => { mergePage("refused"); toasts([["Not undone: a file changed since the share.", "bad"]]); } },
    "undo-outside-link": { label: "Undo not offered: an automation outside the share links what it made", sel: true, covers: ["the blocking automation is named"], render: P(null, { applied: true, outside: true }) },
    "undo-refused-auto": { label: "Undo refused, on the automation's card", sel: true, covers: ["refusal names the file"], render: P(null, { applied: true, refused: true }) },
    undone: { label: "Undone: every file is as before", sel: true, covers: ["Undo exact"], render: () => mergePage("undone") },
    stale: { label: "Stale: the files changed after the preview, nothing written", sel: true, covers: ["previewed hash checked in the lock"], render: P(staleDialog) },
    "stale-card": { label: "Stale suggestion: the rule is no longer there", sel: true, covers: ["no longer suggested"], render: () => mergePage("stale") },
  },
});
