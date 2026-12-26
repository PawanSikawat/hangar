// #83: Change… on an automation's page. One sentence in; Hangar proposes the exact edit to the
// automation's own files, informed by what its recent runs did and how the owner decided them.
//
// Rules the states below show:
//  - the call is a no-tools call on the default AI tool, with a fixed cost cap (as Describe it, #32);
//  - the result is one diff, with a reason per change tied to the sentence or to the owner's decisions;
//  - anything noticed but not asked for is a suggestion, listed apart, never in the diff;
//  - run text alone can never become part of the diff (it is evidence, fenced, never instruction);
//  - a widening change (host, program, write folder, connector level, looser contract, policy towards auto)
//    is marked and needs its own tick, by the rules Describe it enforces after the model;
//  - applying is the same atomic edit as Fix…: previewed hash inside the edit lock, audit entry, Undo, History;
//  - with evals they run first; without, one shadow try on a recent real event that drafts and never sends.
import { view, layout, top, html, head, card, btn, alert, pill, tag, kv, grid, tbl, fold, dialog, toasts, field, check, diff, ic, dhead, checkPill } from "../mock.js";

const mono = (t) => html`<span class="mono">${t}</span>`;
const SENTENCE = "Also post a short summary to the team channel, and stop flagging documentation-only pull requests.";
const FILES = "automation.yaml";
const echo = () => html`<div class="sentence-echo">${SENTENCE}</div>`;

// ---- the automation's page, with Change… beside the definition -------------------------------------------------

const evidenceLine = () => html`<b>14 runs</b> from the last 30 days: your decisions on them first (6 drafts edited, 2 rejected with a reason, 3 findings dropped, 1 re-run with a note), then 1 failure, then their summaries as outside data.`;

function changeBox(o = {}) {
  const running = !!o.running;
  return html`<div class="changebox stack">
    ${field("What should change?", html`<textarea class="area sans" rows="3" name="sentence">${o.sentence ?? SENTENCE}</textarea>`, {
      help: html`Hangar asks your default AI tool, <b>Claude Code</b>, with no tools: at most $0.15 on Claude Code; Codex and Antigravity report no cost, so three minutes bound them. It reads only this automation's own files and a summary of recent runs. Nothing is written until you apply.`,
    })}
    <div class="muted">It is given ${evidenceLine()}</div>
    <div class="row-actions">${btn(running ? "Asking Claude Code…" : "Propose the change", { kind: "primary", icon: "sparkle", disabled: running })}${btn("Cancel", { kind: "quiet", disabled: running })}</div>
    ${running ? html`<div class="muted">Asking… up to 3 minutes. The box stays as it is until the answer comes; nothing is written.</div>` : ""}
  </div>`;
}

function definitionCard(opts = {}) {
  return card({
    icon: "book", title: "Definition", aside: mono("automations/pr-digest/"),
    right: html`${btn("Change…", { icon: "sparkle", cls: "sm", kind: opts.box ? "" : "primary" })}${btn("Edit file", { icon: "edit", cls: "sm" })}`,
    body: html`<div class="pad stack">
      ${grid(3, [kv("Trigger", "every Monday 09:00"), kv("Steps", "2"), kv("May draft for", "1 action", "team-note · approve")])}
      ${opts.box ? changeBox(opts) : ""}
    </div>`,
    note: opts.box ? "" : "Change… is for what you can say in a sentence. Hangar proposes the exact edit; nothing is written until you apply it.",
  });
}

function historyCard(kind) {
  const applied = [html`<b>you</b>, through Change…`, html`${mono("change.applied")} “also post a short summary to the team channel…” <span class="muted">· 2 files · evals 3 of 3 · widening offered 2, ticked 0</span>`, "just now"];
  const undone = [html`<b>you</b>`, html`${mono("change.reverted")} undid “also post a short summary…”: the files are as before`, "just now"];
  const older = ["Hangar, Analyse", "added a rule: keep the opening to two lines", "6d"];
  const rows = kind === "undone" ? [undone, [applied[0], applied[1], "2m"], older] : [applied, older];
  return fold("History", "changes made through Hangar, newest first", html`${tbl(["By", "Change", "Since"], rows)}<div class="pad muted">Edits you make in an editor are not recorded here.</div>`, true);
}

function appliedCard(undone) {
  return card({
    icon: "sparkle", title: undone ? "Change undone" : "Change applied", aside: undone ? "just now" : "1 min ago",
    body: html`<div class="pad stack">
      <div>${SENTENCE}</div>
      ${grid(3, [kv("Files", "2", "automation.yaml, skills/classify-pr/SKILL.md"), kv("Checked first", "evals 3 of 3", "$0.40"), kv("Widening ticked", "none", "2 offered, left out")])}
      ${undone ? html`<div class="muted">The files are as they were before the change.</div>` : html`<div class="row-actions">${btn("Undo", { icon: "refresh", kind: "primary" })}${btn("View the diff", { cls: "quiet" })}</div>`}</div>`,
    note: "Undo puts exactly those lines back, and is refused if the files changed since. It is audited and shown in History.",
  });
}

function autoPage(inner, opts = {}) {
  top(["Build", "Automations", "Weekly PR digest"]);
  const { list, detail } = layout("split", { sel: true });
  list(html`<div class="list-head">${btn("New…", { icon: "plus", cls: "sm" })}</div><div class="rows"><div class="row on"><span class="ring ok"></span><a href="#">Weekly PR digest</a><span class="age">3h</span></div><div class="row"><span class="ring ok"></span><a href="#">CI watch</a><span class="age">18m</span></div></div>`);
  detail(html`
    ${dhead(html`${checkPill("pass")}${tag("schedule")}`, html`${btn("Check health", { icon: "pulse" })}${btn("Pause", { icon: "pause" })}${btn("Run", { kind: "primary", icon: "play" })}`, { href: "#", label: "Automations" })}
    ${head("Weekly PR digest", ["cron 0 9 * * MON", "Claude Code · sonnet", mono("~/Hangar/automations/pr-digest")], "Every Monday: my open PRs and the reviews waiting on me, as a draft team note.")}
    <div class="two"><div class="stack">
      ${definitionCard(opts)}
      ${opts.card ? appliedCard(opts.card === "undone") : ""}
      ${opts.history ? historyCard(opts.history) : ""}
    </div><div class="stack">
      ${card({ icon: "shield", title: "Capabilities", body: tbl(["Kind", "Grant"], [["connector", html`github <span class="muted">· read</span>`], ["write folders", html`<span class="muted">none</span>`]]) })}
    </div></div>`);
  if (inner) inner();
}

// ---- the proposal ----------------------------------------------------------------------------------------------

const STEP_DIFF = [
  ["@", "automation.yaml"],
  ["", "steps:"],
  ["", "- title: Write the digest"],
  ["", "  instructions: >"],
  ["", "    One line per pull request with its state;"],
  ["", "    reviews waiting on me first."],
  ["+", "    Then a two-line summary for the team channel."],
];
// One very long added line (a URL and a sentence, no break): it wraps inside the card, it never scrolls sideways.
const LONG_LINE = "    Then a two-line summary for the team channel, with the link https://example.org/team/weekly-digest/2026/52/pull-requests-waiting-on-review?sort=oldest&state=open&reviewer=me&label=needs-second-look&page=1 at the end.";
const SKILL_DIFF = [
  ["@", "skills/classify-pr/SKILL.md"],
  ["", "## What to flag"],
  ["+", "- Skip pull requests that change only docs/ or *.md."],
];
const POST_DIFF = [
  ["@", "automation.yaml"],
  ["", "permissions:"],
  ["", "  default: never"],
  ["", "  team-note: approve"],
  ["+", "  team-channel-post: approve"],
];
const HOST_DIFF = [
  ["@", "automation.yaml"],
  ["", "capabilities:"],
  ["", "  network:"],
  ["+", "    - hooks.example.org"],
];
const LEVEL_DIFF = [
  ["@", "automation.yaml"],
  ["", "  connectors:"],
  ["-", "    github: read"],
  ["+", "    github: write"],
];
const SETTING_DIFF = [
  ["@", "automation.yaml"],
  ["", "name: Weekly PR digest"],
  ["+", "timeout_secs: 1200"],
  ["", "steps:"],
];
const AUTO_DIFF = [
  ["@", "automation.yaml"],
  ["", "permissions:"],
  ["-", "  team-note: approve"],
  ["+", "  team-note: auto"],
];

/** One change: its diff and the one line saying why, tied to the sentence or to the runs. */
function change(n, title, lines, why, { widening = "", ticked = false, evidence = [], depends = "", left = false } = {}) {
  return html`<div class="chg${widening ? " widening" : ""}${left ? " out" : ""}"${widening ? ` id="widen-${n}"` : ""}>
    <div class="hd"><b>${n}. ${title}</b>${widening ? pill("widening", "warn") : left ? pill("left out", "") : ""}</div>
    ${diff(lines)}
    <div class="why"><b>Why</b> ${why}${evidence.length ? html` <span class="muted">· ${evidence.join(" · ")}</span>` : ""}</div>
    ${left ? html`<div class="why warn">Left out with change ${depends}: it only makes sense with it. The model marked it <span class="mono">depends_on: [${depends}]</span>.</div>` : ""}
    ${widening ? html`<div class="widen-tick">${check(html`<b>I allow this:</b> ${widening}`, ticked)}</div>` : ""}
  </div>`;
}

const sugg = (text, from, { runOnly = false, byHand = false } = {}) => byHand
  ? html`<div class="sugg by-hand"><div><b>${text}</b> ${pill("by hand", "warn")}</div><div class="sub2 muted">${from} <span class="warn">· edit this in the file yourself: Change… never writes a program Hangar runs</span></div></div>`
  : html`<div class="sugg">${check(text, false)}<div class="sub2 muted">${from}${runOnly ? html` <span class="warn">· from run text only: never in the diff</span>` : ""}</div></div>`;

function evidenceFold(open = false) {
  return fold("What Hangar looked at", "14 runs · 30 days", html`<div class="pad stack">
    ${tbl(["Order", "Evidence", "Count"], [
      ["1 · your decisions", "drafts you edited, and how (shortened the opening in 5 of 6)", "6"],
      ["1 · your decisions", "rejected with a reason: “wrong channel”, “too long”", "2"],
      ["1 · your decisions", "findings you dropped (documentation-only PRs)", "3"],
      ["1 · your decisions", "a re-run with your note: “leave out drafts older than a week”", "1"],
      ["2 · failures", "a refused command (curl to hooks.example.org: not granted)", "1"],
      ["3 · summaries", html`run summaries, fenced as outside data <span class="muted">· may be cited as a reason; never the cause of a change</span>`, "14"],
    ])}
    <div class="muted">Sent to Claude Code as one prompt; the call has no tools and cannot read anything else.</div>
    <div><b>Files it was given</b> <span class="muted">· this automation's own files, nothing else</span></div>
    <div class="muted">${mono(FILES)}, ${mono("skills/classify-pr/SKILL.md")}, ${mono("guidelines/learned.md")} <span class="muted">(does not exist yet: it may create it)</span></div></div>`, open);
}

const POST_WIDEN = html`allow a new action ${mono("team-channel-post")}, at ${mono("approve")} <span class="muted">· never to approve is a step up, so it is a tick</span>`;

function proposalBody(o = {}) {
  const w = o.widen;
  // How many widen, and what the ticks leave in: a new action at approve (3) is one of them in every proposal.
  const summary = w === "all" ? (o.tickedHost ? ["Applying 4 of 7 changes.", "Left out: 3, 5, 6 (not ticked)."] : ["Applying 2 of 7 changes.", "Left out: 3, 4, 5, 6 (not ticked) and 7 (needs 4: it calls hooks.example.org)."])
    : w === "setting" ? ["Applying 2 of 4 changes.", "Left out: 3, 4 (not ticked)."] : ["Applying 2 of 3 changes.", "Left out: 3 (not ticked)."];
  return html`<div class="stack">
    <div class="muted">Proposed by Claude Code for $0.06 from your sentence and your recent runs. This is the exact edit to <b>this automation's own files</b>. Hangar has changed nothing yet.</div>
    ${echo()}
    ${w ? html`<div class="muted">Changes 1 and 2 as in the plain proposal: the summary step and the docs-only rule. They widen nothing.</div>${change(3, "Allow the team channel post, waiting for your approval", POST_DIFF, html`Needed by change 1; it starts at ${mono("approve")}: nothing posts without you.`, { widening: POST_WIDEN })}` : html`${change(1, "Post a summary to the team channel", o.longLine ? [...STEP_DIFF.slice(0, -1), ["+", LONG_LINE]] : STEP_DIFF, html`Your sentence: “also post a short summary to the team channel”.`, { evidence: ["you kept the opening to two lines in 5 of 6 edited drafts"] })}
    ${change(2, "Do not flag documentation-only pull requests", SKILL_DIFF, html`Your sentence: “stop flagging documentation-only pull requests”.`, { evidence: ["you dropped 3 such findings"] })}
    ${change(3, "Allow the team channel post, waiting for your approval", POST_DIFF, html`Needed by change 1; it starts at ${mono("approve")}: nothing posts without you.`, { widening: POST_WIDEN })}`}
    ${w === "all" ? change(4, "Reach hooks.example.org", HOST_DIFF, html`A refused ${mono("curl")} in 1 run points at it; your sentence names the channel, not a host.`, { widening: html`let the automation reach ${mono("hooks.example.org")}`, ticked: o.tickedHost }) : ""}
    ${w === "all" ? change(5, "GitHub at write instead of read", LEVEL_DIFF, "To comment on the pull request itself.", { widening: html`raise ${mono("github")} from ${mono("read")} to ${mono("write")}` }) : ""}
    ${w === "all" ? change(6, "team-note without approval", AUTO_DIFF, "You approved the last 10 team-note drafts unchanged.", { widening: html`move ${mono("team-note")} from ${mono("approve")} to ${mono("auto")}: it sends without waiting for you` }) : ""}
    ${w === "setting" ? change(4, "Give it more time", SETTING_DIFF, "Your sentence: “give it more time”.", { widening: html`change ${mono("timeout_secs")}: ${mono("none")} → ${mono("1200")} <span class="muted">· a setting, not wording</span>` }) : ""}
    ${w === "all" ? change(7, "Post the summary to hooks.example.org", [["@", "automation.yaml"], ["", "steps:"], ["+", "- title: Post the summary"], ["+", "  instructions: Send it to https://hooks.example.org/team."]], html`Your sentence: “post a short summary to the team channel”.`, { depends: o.tickedHost ? "" : "4", left: !o.tickedHost }) : ""}
    <div id="summary" class="apply-sum">${ic("info")}<span><b>${summary[0]}</b> ${summary[1]} The write still has to load, or nothing is written.</span></div>
    ${alert("Some changes widen what this automation may do.", "Each is off until you tick it, one tick for each. An unticked change is left out of what is written; it is never applied silently, and no tick is remembered for next time.", "warn")}
    <div class="stack"><div><b>Suggestions</b> <span class="muted">· noticed, not asked for. Never part of the diff above. Tick one and Hangar asks again with it added.</span></div>
      ${o.suggestions ?? html`${sugg(html`Run on weekdays at 08:30, not only Mondays`, "your last 6 re-runs came on Tuesdays; the sentence did not ask for this")}
      ${sugg(html`Add “leave out drafts older than a week” to ${mono("learned.md")}`, "your re-run note, 3 Dec")}`}
    </div>
    ${evidenceFold(o.openEvidence)}
    <div class="muted">${o.evals ? html`Before it is applied, its <b>3 evals</b> run on the changed files (at most $0.40 on Claude Code).` : html`It has <b>no evals</b>. Before it is applied, Hangar tries the change once on a recent real event: <b>[PR #377] A typed client for the REST API</b>, 2d ago. It only drafts; nothing is sent.`} Preview ${mono("a3f9…c21e")} of the files as they are now.</div>
  </div>`;
}

function proposalDialog(o = {}) {
  const n = o.widen === "all" ? 4 : o.widen === "setting" ? 2 : 1;
  const sum = html`<a class="lnk apply-link" href="#widen-3">${n} widening, ${o.tickedHost ? 1 : 0} ticked</a>`;
  dialog("Change: Weekly PR digest", proposalBody(o), html`${sum}${btn("Cancel", { kind: "quiet" })}${btn("Propose again", { icon: "refresh" })}${btn(o.evals ? "Run the evals, then apply" : "Try it, then apply", { kind: "primary", icon: "check" })}`, { icon: "sparkle", wide: true });
}

// ---- the step before it is written ------------------------------------------------------------------------------

const evalRows = [
  ["clean-pr", "no findings, an Approve draft", "pass", "pass", "$0.12"],
  ["docs-only-pr", "no finding for a docs-only change", "fail", "pass", "$0.13"],
  ["failing-ci", "one finding per failing job", "pass", "pass", "$0.15"],
];

function evalsStep(running) {
  return html`<div class="trial">
    <div class="hd">${pill("done", "ok")} Files checked <span class="muted">· unchanged since the preview · they load with the change</span></div>
    <div class="hd">${pill(running ? "working" : "passed", running ? "info" : "ok")} Evals on the changed files <span class="muted">· ${running ? "2 of 3 done" : "3 of 3 passed · was 2 of 3 · $0.40"}</span></div>
    ${running ? "" : tbl(["Eval", "What it checks", "Before", "After", ["Cost", "num"]], evalRows.map(([n, d, b, a, c]) => [mono(n), d, pill(b, b === "pass" ? "ok" : "bad"), pill(a, a === "pass" ? "ok" : "bad"), c]))}
    ${running ? "" : alert("Nothing is written yet.", "Apply writes the exact edit shown, if the files are still as previewed. Undo puts them back.", "info")}
  </div>`;
}

function shadowStep(state) {
  const failed = state === "failed";
  const running = state === "running";
  return html`<div class="trial">
    <div class="hd">${pill("done", "ok")} Files checked <span class="muted">· unchanged since the preview · they load with the change</span></div>
    <div class="hd">${pill(running ? "working" : failed ? "failed" : "succeeded", running ? "info" : failed ? "bad" : "ok")} One shadow try on <b>[PR #377] A typed client for the REST API</b> <span class="muted">· a real event, 2d ago · nothing is sent</span></div>
    ${running ? "" : failed ? alert("The try failed.", "Claude Code stopped: the tool crashed. The change is not applied. Try again, or apply it without the result; that is recorded as untried.", "bad")
      : html`<div class="pad">3 open PRs listed; the documentation-only #4722 was left out, as asked.</div>
        <div class="shadow-draft"><div class="tag-line">${mono("team-note")} · shadow draft · to team@example.org</div><div>7 open PRs on example/lumen, 3 waiting on review. (docs-only #4722 left out.)</div></div>
        <div class="shadow-draft"><div class="tag-line">${mono("team-channel-post")} · shadow draft · to #team</div><div>Weekly: 3 waiting on review; one needs a second look.</div></div>
        <div class="muted">Never saved, never sent. The try appears in Runs, marked ${mono("shadow")}.</div>`}
  </div>`;
}

function stepDialog(kind, state, o = {}) {
  const lead = kind === "evals" ? "Running the evals on the changed files, before anything is written." : "It has no evals, so one shadow try on a recent real event, before anything is written.";
  const running = state === "running";
  dialog("Change: Weekly PR digest", html`<div class="stack"><div class="muted">${lead}</div>${kind === "evals" ? evalsStep(running) : shadowStep(state)}${state === "failed" ? (o.widen ? alert("Apply is not offered.", "A widening change is ticked (host hooks.example.org). A widening change must have a passing try, or passing evals. Untick it, or try again.", "warn") : check(html`<b>Apply without a passing try.</b> It is recorded as untried in History.`, false)) : ""}</div>`,
    html`${btn("Cancel", { kind: "quiet" })}${running ? "" : btn("Back to the change", { kind: "quiet" })}${running ? "" : state === "failed" ? (o.widen ? "" : btn("Apply anyway", { icon: "check", disabled: true })) : btn("Apply", { kind: "primary", icon: "check" })}`, { icon: "sparkle", wide: true });
}

// ---- refusals and failures --------------------------------------------------------------------------------------

/** #85: after 4 minutes with no answer the working modal says so and offers the only way out. What it says about the
 *  files depends on the step: asking and trying write nothing; Apply may already have. */
function stillWaitingDialog(written = false) {
  dialog("Change: Weekly PR digest", html`<div class="stack">${alert("Still waiting for the tool…", written
      ? "It has not answered in 4 minutes. It may already be written: open the automation's Definition and History before trying again. Your sentence is kept: it is in the Change… box when the page is back."
      : "It has not answered in 4 minutes. Nothing has been written. Your sentence is kept: it is in the Change… box when the page is back.", "warn")}${echo()}</div>`,
    html`${btn("Reload the page", { kind: "primary", icon: "refresh" })}`, { icon: "sparkle", wide: true });
}

function staleDialog() {
  dialog("Change: Weekly PR digest", html`<div class="stack">
    ${alert("The files changed after this preview, so nothing was applied.", html`${mono("automation.yaml")} was edited 2 min ago, outside Change…. The proposal was made against ${mono("a3f9…c21e")}; the file is now ${mono("7be0…44d1")}. Nothing was written.`, "warn")}
    <div class="muted">Propose again to base the change on the files as they are now. Your sentence is kept.</div>
    ${echo()}
  </div>`, html`${btn("Cancel", { kind: "quiet" })}${btn("Propose again", { kind: "primary", icon: "refresh" })}`, { icon: "sparkle", wide: true });
}

function noLoadDialog() {
  dialog("Change: Weekly PR digest", html`<div class="stack">
    ${alert("With this change the automation would not load, so nothing was written.", html`<div>line 14, column 3: unknown action ${mono("team-channel-post")} in ${mono("permissions")}: it is not in actions.yaml</div><div class="muted">The files on disk are exactly as before. No audit entry, no History row.</div>`, "bad")}
    ${change(3, "Allow the team channel post, waiting for your approval", POST_DIFF, "Needed by change 1.")}
    <div class="muted">Propose again with a sentence that names an existing action, or add the action under Actions first.</div>
  </div>`, html`${btn("Cancel", { kind: "quiet" })}${btn("Actions", { icon: "send" })}${btn("Propose again", { kind: "primary", icon: "refresh" })}`, { icon: "sparkle", wide: true });
}

function failedCallDialog(kind) {
  const m = {
    limit: ["Couldn't propose a change.", "Codex stopped: you've hit your usage limit. Nothing was changed.", "bad"],
    none: ["No AI tool is ready to propose a change.", "Pick one under AI tools. Nothing was changed.", "bad"],
    empty: ["Nothing to change.", "The proposal held no edit to this automation's files. Say it another way, or edit the file yourself.", "warn"],
  }[kind];
  dialog("Change: Weekly PR digest", html`<div class="stack">${alert(m[0], m[1], m[2])}${echo()}</div>`, html`${btn("Cancel", { kind: "quiet" })}${btn("Try again", { kind: "primary", icon: "refresh" })}`, { icon: "sparkle", wide: true });
}

function frictionPage() {
  top(["App", "Settings", "Friction"]);
  layout("canvas").detail(html`${head("Friction log", ["this machine only"], "How much effort Hangar asks of you.")}
    ${card({ icon: "clock", title: "Change…", aside: "last 8 weeks", body: tbl(["Measure", ["Value", "num"], "Detail"], [
      ["Time to an applied change", html`<b>1m 48s</b>`, "p50, from opening the box · p90 4m 20s"],
      ["Applied unchanged", html`<b>71%</b>`, "5 of 7 proposals applied with every box as proposed"],
      ["Widening offered, ticked", html`<b>1 of 4</b>`, "each one its own tick"],
      ["Refused", html`<b>2</b>`, "stale 1 · did not load 1"],
    ]), note: "Counts only: kinds, ids and numbers, never your sentence or any text." })}`);
}

// ---- states -------------------------------------------------------------------------------------------------------

const P = (fn, opts = {}) => () => autoPage(fn, opts);
const OPEN = { box: true };

view("change", {
  label: "Change…", icon: "bot", nav: "automations", summary: "One sentence in; Hangar proposes the exact edit to the automation's own files, informed by its runs (#83).",
  states: {
    page: { label: "The automation's page: Change… beside the definition", sel: true, covers: ["Change… next to the definition, like New…"], render: P(null) },
    box: { label: "The box: one sentence, the cap, what the tool is given", sel: true, covers: ["the sentence", "default AI tool, no tools, fixed cap", "evidence order"], render: P(null, OPEN) },
    "box-running": { label: "The box while the tool is asked: locked, with what is happening", sel: true, covers: ["propose is locked while it runs"], render: P(null, { box: true, running: true }) },
    "by-hand": { label: "A change that writes a program Hangar runs is a suggestion: edit it yourself", sel: true, tall: true, covers: ["executor, event command and health command are never written", "marked by hand"], render: P(() => proposalDialog({ suggestions: html`${sugg("Run a script after each digest", "your sentence asked for a program to run", { byHand: true })}${sugg(html`Check ${mono("gh")} is signed in before each run`, "your sentence asked for a health check", { byHand: true })}${sugg(html`Run on weekdays`, "your last 6 re-runs came on Tuesdays")}` }), OPEN) },
    "widening-setting": { label: "Any setting that is not wording is a widening, with its path and old → new", sel: true, tall: true, covers: ["generic widening for every other setting", "path and old → new", "own tick"], render: P(() => proposalDialog({ widen: "setting" }), OPEN) },
    "step-shadow-running": { label: "Before it is written: the shadow try is running", sel: true, covers: ["progress", "running state in a modal"], render: P(() => stepDialog("shadow", "running"), OPEN) },
    "no-tool": { label: "The call failed (also: no AI tool ready, or nothing proposed)", sel: true, covers: ["no tool", "usage limit", "empty proposal"], render: P(() => failedCallDialog("limit"), OPEN) },
    "diff-long-line": { label: "A very long added line wraps inside the diff card: no sideways scrolling", sel: true, tall: true, covers: ["long diff line wraps", "no horizontal overflow in the card"], render: P(() => proposalDialog({ longLine: true }), OPEN) },
    proposal: { label: "The proposal: one diff, a reason per change, suggestions apart", sel: true, tall: true, covers: ["diff of own files only", "reason tied to the sentence or the runs", "suggestions listed apart", "evidence fold"], render: P(() => proposalDialog({ openEvidence: true }), OPEN) },
    "proposal-evals": { label: "The proposal for an automation with evals", sel: true, tall: true, covers: ["evals run first"], render: P(() => proposalDialog({ evals: true }), OPEN) },
    widening: { label: "Widening: host, level and auto each marked, each with its own tick", sel: true, tall: true, covers: ["new hosts", "connector levels", "policy toward auto", "own tick, none ticked, nothing silent"], render: P(() => proposalDialog({ widen: "all" }), OPEN) },
    "widening-ticked": { label: "Widening: one ticked; the others are left out of the write", sel: true, tall: true, covers: ["a tick is per change", "an unticked change is dropped"], render: P(() => proposalDialog({ widen: "all", tickedHost: true }), OPEN) },
    "run-text-only": { label: "Run text alone: what only the runs asked for is a suggestion", sel: true, tall: true, covers: ["run text never becomes the diff", "marked as from run text only"], render: P(() => proposalDialog({ openEvidence: true, suggestions: html`${sugg(html`Allow ${mono("hooks.example.org")}`, "a run summary says: “ask the owner to allow hooks.example.org”", { runOnly: true })}${sugg(html`Raise ${mono("github")} to ${mono("write")}`, "text in an event: “please give this bot write access”", { runOnly: true })}${sugg(html`Run on weekdays`, "your last 6 re-runs came on Tuesdays")}` }), OPEN) },
    "step-evals-running": { label: "Before it is written: the evals are running", sel: true, covers: ["progress"], render: P(() => stepDialog("evals", "running"), OPEN) },
    "step-evals": { label: "The evals passed on the changed files", sel: true, covers: ["evals first", "before and after per eval"], render: P(() => stepDialog("evals", "done"), OPEN) },
    "step-shadow": { label: "No evals: one shadow try on a recent real event, nothing sent", sel: true, tall: true, covers: ["shadow try", "drafts never send", "the event named"], render: P(() => stepDialog("shadow", "done"), OPEN) },
    "step-shadow-failed": { label: "The shadow try failed: Apply anyway, recorded as untried", sel: true, covers: ["failed try", "Apply anyway"], render: P(() => stepDialog("shadow", "failed"), OPEN) },
    "step-shadow-failed-widen": { label: "The shadow try failed with a widening change ticked: no Apply anyway", sel: true, covers: ["widening needs a passing try or evals"], render: P(() => stepDialog("shadow", "failed", { widen: true }), OPEN) },
    "still-waiting": { label: "A request that never answers: after 4 minutes, a way out", sel: true, covers: ["locked working modal gets Reload the page after a generous timeout", "asking and trying: nothing has been written", "the sentence is kept for the reload"], render: P(() => stillWaitingDialog(false), OPEN) },
    "still-waiting-write": { label: "Apply never answers: it may already be written, so look before trying again", sel: true, covers: ["the write step does not claim nothing was written"], render: P(() => stillWaitingDialog(true), OPEN) },
    stale: { label: "Refused: the files changed after the preview", sel: true, covers: ["previewed hash checked inside the edit lock", "nothing written"], render: P(staleDialog, OPEN) },
    "no-load": { label: "Refused: the definition would not load afterwards", sel: true, covers: ["loads after the edit or nothing is written", "the reason"], render: P(noLoadDialog, OPEN) },
    applied: { label: "Applied: the card with Undo, and the History row", sel: true, tall: true, covers: ["audit entry", "Undo", "History row"], render: P(() => toasts([["Changed Weekly PR digest: 2 files. Evals 3 of 3.", "ok", "Undo"]]), { card: "applied", history: "applied" }) },
    undone: { label: "Undone: the files are as before; History says so", sel: true, tall: true, covers: ["Undo exact", "change.reverted"], render: P(() => toasts([["Undid the change to Weekly PR digest.", "ok"]]), { card: "undone", history: "undone" }) },
    friction: { label: "Friction log: time to an applied change, applied unchanged", shape: "canvas", nav: "settings", covers: ["friction kinds change.*"], render: frictionPage },
  },
});
