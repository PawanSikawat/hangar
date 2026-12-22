import { questionBlock } from "../question.js";
import { view, layout, top, html, head, card, btn, tbl, lnk, checkRing, checkPill, stats, skelDetail, toasts, dialog, dialogActions, diff, alert } from "../mock.js";

// #46: a definition problem asks Fix… or Open Health; Hangar's own fix is recommended, a fix it would have to ask a tool for is not.
const PQ = (rec) => ({ kind: "problem", recommended: rec ? "fix" : null, reason: rec ? "Hangar has a fix: quote the value on line 9" : null,
  choices: [{ id: "open", label: "Open Health", effect: "Shows the problem with the rest of the checks; nothing changes.", widens: false },
    { id: "fix", label: "Fix…", effect: "Shows the exact change first and writes nothing until you agree.", widens: false }] });
const row = (status, label, cat, det, fix = "") => html`<div class="check-row">${checkRing(status)}<span class="lab">${label}<small>${cat}</small></span><span class="det">${det}</span>${fix && status !== "pass" ? html`<span class="fix">Fix: <code>${fix}</code></span>` : ""}</div>`;
const checks = (rows) => html`<div class="checks">${rows}</div>`;

const APP = [row("pass", "Claude Code", "app", "claude 2.3.1 at /opt/homebrew/bin/claude"), row("pass", "Free disk", "app", "212 GB free (warn below 10 GB)"), row("pass", "Home folder", "app", "~/Hangar is writable")];
const REPORTS = {
  "pr-digest": ["fail", [row("pass", "Executor: claude", "executor", "claude 2.3.1"), row("fail", "Connector: github", "connector", "gh auth status: You are not logged into any GitHub hosts.", "gh auth login")]],
  "issue-triage": ["warn", [row("pass", "Executor: claude", "executor", "claude 2.3.1"), row("warn", "Drafts only for its own actions", "permissions", "default approve: it may also draft github-comment, reply-by-hand and team-note, which its permissions never name", "Tighten… on the automation"), row("warn", "Knowledge: lumen-list", "knowledge", "stale: last fresh 3d ago (limit 48 h); last refresh timed out", "open Knowledge and press Refresh now"), row("skip", "Connector: gmail", "connector", "account connectors can only be checked from inside Claude")]],
  "pr-review": ["pass", [row("pass", "Executor: claude", "executor", "claude 2.3.1"), row("pass", "Tool: make", "tool", "GNU Make 4.4.1"), row("pass", "Tool: git", "tool", "git 2.47.1"), row("pass", "Tool: python3", "tool", "Python 3.12.8"), row("pass", "Path: ~/pr-checks", "path", "exists, writable"), row("skip", "Connector: gmail", "connector", "account connectors can only be checked from inside Claude")]],
  "example-script": ["pass", [row("pass", "Executor: sh", "executor", "/bin/sh")]],
};

function page({ allGood = false, problems = false, loading = false, checked = false } = {}) {
  top(["Govern", "Health"]);
  const { detail } = layout("canvas");
  if (loading) { detail(skelDetail(3)); return; }
  const reports = allGood ? Object.fromEntries(Object.entries(REPORTS).map(([k]) => [k, REPORTS["pr-review"]])) : REPORTS;
  const count = (s) => Object.values(reports).filter(([st]) => st === s).length + (s === "pass" ? 1 : 0);
  detail(html`
    ${head("Health", ["Checks come from each automation's definition: its executor, tools, paths, connectors, knowledge and extra checks. A failing check blocks runs."])}
    <div class="note-act">${stats([["Healthy", count("pass"), "ok"], ["Warnings", count("warn"), count("warn") ? "warn" : ""], ["Failing", count("fail"), count("fail") ? "bad" : ""], ["Definition problems", problems ? 2 : 0, problems ? "bad" : ""]])}${btn("Re-check everything", { icon: "refresh" })}</div>
    ${problems ? card({ icon: "alert", title: "Definition problems", tag: 2, body: tbl(["File", "Problem", ""], [
      [html`<span class="mono">automations/release-notes/automation.yaml</span>`, html`mapping values are not allowed in this context at line 9 column 24 <span class="muted">(a value containing “: ” must be quoted, or written as a <code>></code> or <code>|</code> block)</span><div class="sub2 ok">Hangar can fix this: quote the value on line 9.</div>`, questionBlock(PQ(true), ["fix"], { compact: true })],
      [html`<span class="mono">automations/issue-triage/automation.yaml</span>`, html`mapping values are not allowed in this context at line 14 column 19`, questionBlock(PQ(false), ["fix"], { compact: true })]]),
      note: "Fix… shows the exact change before anything is written. Or fix the file yourself; Hangar reloads definitions on its own." }) : ""}
    ${card({ icon: "server", title: "Hangar", right: checkPill("pass"), body: checks(APP) })}
    ${Object.entries(reports).sort(([, [a]], [, [b]]) => ["fail", "warn", "skip", "pass"].indexOf(a) - ["fail", "warn", "skip", "pass"].indexOf(b)).map(([id, [st, rows]]) => card({ icon: "bot", title: id, right: html`${checkPill(st)}${lnk("open", "#")}`, body: checks(rows) }))}`);
  if (checked) toasts([["Checked"]]);
}

const REL = "automations/release-notes/automation.yaml";
const AIR = "automations/issue-triage/automation.yaml";
function fixDialog(kind) {
  const problem = (f, m) => html`<div><span class="mono">${f}</span> does not load:</div><div class="muted">${m}</div>`;
  if (kind === "auto") {
    dialog("Fix release-notes's definition?", html`<div class="stack">${problem(REL, "mapping values are not allowed in this context at line 9 column 24")}
      <div>Hangar's fix: quote the value on line 9.</div>
      ${diff([["@", "line 9"], ["-", "    instructions: Summarise each merged PR: title, author, why it matters."], ["+", '    instructions: "Summarise each merged PR: title, author, why it matters."']])}
      <div class="sub2 ok">The file then loads.</div>
      <div class="muted">Hangar checks it again when you apply. If the file changed since, nothing is written.</div></div>`, dialogActions("Apply", { icon: "check" }), { icon: "check", wide: true });
  } else if (kind === "chain") {
    dialog("Fix release-notes's definition?", html`<div class="stack">${problem(REL, "mapping values are not allowed in this context at line 9 column 24")}
      <div>Hangar's fix, 2 changes: quote the value on line 9, and rename <code>titel</code> to <code>title</code> on line 12.</div>
      ${diff([["@", "line 9"], ["-", "    instructions: Summarise each merged PR: title, author, why it matters."], ["+", '    instructions: "Summarise each merged PR: title, author, why it matters."'], ["@", "line 12"], ["-", "  - titel: Draft"], ["+", "  - title: Draft"]])}
      ${alert("Then one problem is left, which Hangar cannot fix by itself:", html`<span class="mono">missing field \`instructions\` at line 12 column 5</span>`, "warn")}
      <div class="muted">Applying keeps these two changes; you can then fix the rest, or ask Claude Code.</div></div>`, dialogActions("Apply 2 changes", { icon: "check" }), { icon: "check", wide: true });
  } else if (kind === "ask") {
    dialog("Fix issue-triage's definition?", html`<div class="stack">${problem(AIR, "mapping values are not allowed in this context at line 14 column 19")}
      <div>Hangar has no fix of its own for this one: the colon at column 19 is the key's own, so the line is probably indented wrongly.</div>
      <div>Claude Code (your default tool) can suggest one. It gets only these lines, with no tools, and answers with replacements for them:</div>
      ${diff([["@", "lines 11–17, sent as they are"], ["", "steps:"], ["", "  - title: Read the thread"], ["", "    instructions: Read every message in the thread."], ["", "  - title: List open questions"], ["", "     instructions: Read the thread and list the open questions."], ["", "  - title: Draft"], ["", "    instructions: Propose one reply draft."]])}
      <div class="muted">At most $0.05, counted in this month's budget. Nothing is written until you apply its change.</div></div>`, dialogActions("Ask Claude Code", { icon: "sparkle" }), { icon: "check", wide: true });
  } else if (kind === "asking") {
    dialog("Fix issue-triage's definition?", html`<div class="stack">${problem(AIR, "mapping values are not allowed in this context at line 14 column 19")}<div class="muted">Asking Claude Code… (up to 3 minutes)</div></div>`, html`${btn("Cancel", { kind: "quiet" })}`, { icon: "check", wide: true });
  } else if (kind === "answer") {
    dialog("Fix issue-triage's definition?", html`<div class="stack">${problem(AIR, "mapping values are not allowed in this context at line 14 column 19")}
      ${diff([["@", "line 15"], ["-", "     instructions: Read the thread and list the open questions."], ["+", "    instructions: Read the thread and list the open questions."]])}
      <div class="muted">The tool's description, not checked: “Line 15 was indented one space too far.”</div>
      <div class="sub2 ok">Hangar checked it: the file then loads. Only lines 11–17 can change.</div>
      <div class="muted">issue-triage has not been running while its file did not load. Applying makes it live again on its trigger.</div></div>`, dialogActions("Apply", { icon: "check" }), { icon: "check", wide: true });
  } else if (kind === "access") {
    dialog("Fix issue-triage's definition?", html`<div class="stack">${problem(AIR, "did not find expected ',' or ']' at line 30 column 3, while parsing a flow sequence at line 29 column 10")}
      ${diff([["@", "line 29"], ["-", "  tools: [gh, rg"], ["+", "  tools: [gh, rg]"]])}
      <div class="muted">The tool's description, not checked: “The tools list was missing its closing bracket.”</div>
      ${alert("This can change what issue-triage does or may do.", "A changed line is under capabilities. Read it before you apply.", "warn")}
      <div class="sub2 ok">Hangar checked it: the file then loads.</div></div>`, dialogActions("Apply", { icon: "check" }), { icon: "check", wide: true });
  } else if (kind === "refused") {
    dialog("Fix issue-triage's definition?", html`<div class="stack">${problem(AIR, "mapping values are not allowed in this context at line 14 column 19")}
      ${alert("Claude Code's suggestion was not offered.", "With its change the file still does not load: did not find expected key at line 16 column 5. Nothing was written.", "bad")}
      <div class="muted">You can ask again, or fix the file yourself.</div></div>`, html`${btn("Close", { kind: "quiet" })}${btn("Ask again", { icon: "sparkle" })}`, { icon: "check", wide: true });
  } else if (kind === "changed") {
    dialog("Fix release-notes's definition?", html`<div class="stack">${alert("The file or its problem changed since this fix was worked out.", "Nothing was written. Open Fix… again to see the problem as it is now.", "bad")}</div>`, html`${btn("Close", { kind: "quiet" })}`, { icon: "check" });
  }
}

view("health", {
  label: "Health", icon: "pulse", shape: "canvas", summary: "Can each automation run right now? Every failing check comes with its fix.",
  states: {
    failing: { label: "Failing and warnings", covers: ["GET /health", "remedies", "skip is neutral"], render: () => page() },
    problems: { label: "Definition problems, each with Fix…", covers: ["registry problems", "a deterministic fix named in the row"], render: () => page({ problems: true }) },
    "fix-auto": { label: "Fix…: Hangar's own fix, the exact change first", sel: true, covers: ["GET /definitions/fix", "yaml_fix: quote a value", "the file then loads"], render: () => { page({ problems: true }); fixDialog("auto"); } },
    "fix-chain": { label: "Fix…: two fixes in a row, one problem left", sel: true, covers: ["chained fixes (up to 5)", "the next problem shown"], render: () => { page({ problems: true }); fixDialog("chain"); } },
    "fix-ask": { label: "Fix…: no fix of its own, ask the default tool", sel: true, covers: ["the indentation case", "cost shown first"], render: () => { page({ problems: true }); fixDialog("ask"); } },
    "fix-asking": { label: "Fix…: asking", sel: true, render: () => { page({ problems: true }); fixDialog("asking"); } },
    "fix-answer": { label: "Fix…: the tool's fix, checked by Hangar", sel: true, covers: ["POST /definitions/fix/ask", "syntax and window checks"], render: () => { page({ problems: true }); fixDialog("answer"); } },
    "fix-access": { label: "Fix…: a fix that touches capabilities is named", sel: true, covers: ["access sections flagged"], render: () => { page({ problems: true }); fixDialog("access"); } },
    "fix-refused": { label: "Fix…: the tool's answer changed too much", sel: true, covers: ["refused answers", "nothing written"], render: () => { page({ problems: true }); fixDialog("refused"); } },
    "fix-changed": { label: "Fix…: the file changed since the preview", sel: true, covers: ["hash check"], render: () => { page({ problems: true }); fixDialog("changed"); } },
    fixed: { label: "Fixed: the file loads, audited", sel: true, render: () => { page({ allGood: true }); toasts([[html`Fixed · automations/release-notes/automation.yaml loads again`, "ok"]]); } },
    healthy: { label: "All healthy", badges: { health: 0 }, render: () => page({ allGood: true, checked: true }) },
    checking: { label: "Re-checking", render: () => page({ loading: true }) },
  },
});
