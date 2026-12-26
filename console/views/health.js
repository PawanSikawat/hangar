import { questionBlock } from "../question.js";
import { keychainLower, programRemedy } from "../oswords.js";
import { view, layout, top, html, head, card, btn, tbl, lnk, checkRing, checkPill, stats, skelDetail, toasts, dialog, dialogActions, diff, alert, pill } from "../mock.js";

// #46: a definition problem asks Fix… or Open Health; Hangar's own fix is recommended, a fix it would have to ask a tool for is not.
const PQ = (rec) => ({ kind: "problem", recommended: rec ? "fix" : null, reason: rec ? "Hangar has a fix: quote the value on line 9" : null,
  choices: [{ id: "open", label: "Open Health", effect: "Shows the problem with the rest of the checks; nothing changes.", widens: false },
    { id: "fix", label: "Fix…", effect: "Shows the exact change first and writes nothing until you agree.", widens: false }] });
const row = (status, label, cat, det, fix = "") => html`<div class="check-row">${checkRing(status)}<span class="lab">${label}<small>${cat}</small></span><span class="det">${det}</span>${fix && status !== "pass" ? html`<span class="fix">Fix: <code>${fix}</code></span>` : ""}</div>`;
const checks = (rows) => html`<div class="checks">${rows}</div>`;

const appRows = (os = "macos") => [row("pass", "Claude Code", "app", `claude 2.3.1 at ${os === "linux" ? "/usr/local/bin" : "/opt/homebrew/bin"}/claude`), row("pass", "Free disk", "app", "212 GB free (warn below 10 GB)"), row("pass", "Home folder", "app", "~/Hangar is writable")];
const APP = appRows();
const reportsFor = (os) => ({
  "pr-digest": ["fail", [row("pass", "Executor: claude", "executor", "claude 2.3.1"), row("fail", "Tool: jq", "tool", "not found on PATH", programRemedy(os, "jq")), row("fail", "Connector: github", "connector", "gh auth status: You are not logged into any GitHub hosts.", "gh auth login")]],
  "issue-triage": ["warn", [row("pass", "Executor: claude", "executor", "claude 2.3.1"), row("warn", "Any program may run", "permissions", `issue-triage can start any program, so the list of programs is not a limit for this automation; writes, network and the secret folders stay confined by the sandbox, but on Claude Code it could read ${keychainLower(os)} through a credential helper`, "Tighten… on the automation"), row("warn", "Drafts only for its own actions", "permissions", "default approve: it may also draft github-comment, reply-by-hand and team-note, which its permissions never name", "Tighten… on the automation"), row("warn", "Knowledge: lumen-list", "knowledge", "stale: last fresh 3d ago (limit 48 h); last refresh timed out", "open Knowledge and press Refresh now"), row("skip", "Connector: gmail", "connector", "account connectors can only be checked from inside Claude")]],
  "pr-review": ["pass", [row("pass", "Executor: claude", "executor", "claude 2.3.1"), row("pass", "Tool: make", "tool", "GNU Make 4.4.1"), row("pass", "Tool: git", "tool", "git 2.47.1"), row("pass", "Tool: python3", "tool", "Python 3.12.8"), row("pass", "Path: ~/pr-checks", "path", "exists, writable"), row("skip", "Connector: gmail", "connector", "account connectors can only be checked from inside Claude")]],
  "example-script": ["pass", [row("pass", "Executor: sh", "executor", "/bin/sh")]],
});

function page({ allGood = false, problems = false, loading = false, checked = false, os = "macos" } = {}) {
  const REPORTS = reportsFor(os);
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
    ${card({ icon: "server", title: "Hangar", right: checkPill("pass"), body: checks(appRows(os)) })}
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


/* #69 reads: granted. What a run may read, what recent runs read outside their grants, the offer to grant it, the switch.
   Aligned with crates/server/ui/reads.js: the diff shows only the changed lines (what the server's line diff gives), a refused
   offer is a toast, the tables are what the real card draws. */
const RD = {
  "pr-review": { runs: 12, outside: [["~/src/lumen/CONTRIBUTING.md", 11, false], ["~/notes/review-style.md", 9, false]], denied: [] },
  "issue-triage": { runs: 20, outside: [["~/work/shared-templates", 18, true]], denied: ["~/.ssh/config"] },
  "pr-digest": { runs: 9, outside: [], denied: [] },
};
const TOOLS = [["Claude Code", "pr-review, issue-triage", true, ""], ["Codex", "pr-digest", true, ""], ["Antigravity", "", false, "this version has not passed Verify safety on this machine yet"]];
const CAVEAT = "Hangar sees the files and folders a run's calls named. It cannot see what a program reads by itself (git reading ~/.gitconfig, a script reading its config), a path built while it runs, or anything a run never tried. A clean list does not prove a switch is safe.";
// named_once (#88): paths a run named in one run only. They come from what the run did, so text it read could have steered
// them: shown apart and muted, never offered as a grant (no Add button), and never counted as "read recently".
const ONCE = { "issue-triage": [["~/Downloads/call-notes.md", false]], "pr-digest": [["~/work/release-notes-draft.md", false], ["~/scratch/exports", true]] };
const ONCE_NOTE = "Named in one run only: these names come from what the run did and may have been steered by text it read, so Hangar does not offer them as grants. A path read in two runs moves up to the list above.";
const onceList = (list) => html`<div class="rd-once"><div class="muted">Named in one run only</div>${list.map(([path, folder]) => html`<div><span class="mono">${path}</span> <span class="muted">${folder ? "folder" : "file"}</span></div>`)}</div>`;
function readsCard({ once = "", mode = "open", none = false, noRuns = false, error = false, empty = false, more = false, onlyDenied = false, unreadable = false } = {}) {
  if (error) {
    return card({ icon: "shield", title: "What a run may read", body: html`<div class="pad">${alert("What recent runs read could not be worked out.", "storage: database is locked", "bad", btn("Try again", { cls: "sm", icon: "refresh" }))}</div>` });
  }
  const granted = mode === "granted";
  let data = empty ? {} : noRuns ? { ...RD, "new-digest": { runs: 0, outside: [], denied: [] } } : unreadable ? { ...RD, "gone-digest": { runs: 0, gone: 3, outside: [], denied: [] } } : RD;
  if (onlyDenied) data = { ...data, "docs-sync": { runs: 6, outside: [], denied: ["~/.aws/credentials"] } };
  if (more) data = { ...data, "issue-triage": { ...data["issue-triage"], more: 3 } };
  const rows = Object.entries(data).map(([id, r]) => {
    const out = none ? [] : r.outside;
    const gone = r.gone ? ` · ${r.gone} runs could not be read` : "";
    return [html`<b>${id}</b><div class="sub2">${r.runs ? `${r.runs} recent runs looked at` : "no runs to look at"}${gone}</div>`,
      !r.runs ? html`<span class="muted">${r.gone ? "No run could be read" : "No runs yet"}: nothing is known about what it reads.</span>`
        : out.length || (r.denied.length && !none) || (once && ONCE[id]) ? html`<div class="rd-list">${r.more ? "" : ""}${out.map(([path, n, folder]) => html`<div><span class="mono">${path}</span> <span class="muted">${folder ? "folder" : "file"} · ${n} of ${r.runs} runs</span></div>`)}${r.more ? html`<div class="muted">and ${r.more} more, offered once these are granted</div>` : ""}${r.denied.length && !none ? html`<div class="muted">Also tried ${r.denied.map((d) => html`<span class="mono">${d}</span> `)}: refused whatever is granted (secrets, Hangar's state).</div>` : ""}${once && ONCE[id] ? onceList(ONCE[id]) : ""}</div>` : html`<span class="muted">nothing outside its grants</span>`,
      out.length ? btn("Add these read grants…", { cls: "sm", icon: "plus" }) : ""];
  });
  return card({ icon: "shield", title: "What a run may read", right: html`${pill(granted ? "granted" : "open")}${btn(granted ? "Switch back to open…" : "Switch to granted…", { cls: "sm" })}`,
    body: html`<div class="pad">${granted
      ? html`<b>Granted:</b> a run reads only its workspace, its grants, the knowledge it links, its automation folder and what its tool needs. The autopilot print covers what a run is given; the contents of writable grants, the programs and the AI tool's own process are left out on purpose.`
      : html`<b>Open:</b> a run reads anything Hangar does not deny, so a file no grant names can change what it does without changing the autopilot print. <b>Granted</b> closes that.`}</div>
      ${rows.length ? tbl(["Automation", granted ? "Read recently, now refused" : "Read recently, outside its grants", ""], rows) : ""}
      ${once ? html`<div class="pad muted rd-once-note">${ONCE_NOTE}</div>` : ""}
      <div class="pad"><b>AI tools</b> ${tbl(["Tool", "Used by", "Can run on granted"], TOOLS.map(([n, u, ok, why]) => [n, u || html`<span class="muted">none</span>`, ok ? pill("verified") : html`<span class="warn">not yet</span> <span class="muted">${why}</span>`]))}</div>`,
    note: CAVEAT });
}
function readsPage(opts) {
  top(["Govern", "Health"]);
  const { detail } = layout("canvas");
  detail(html`${head("Health", ["Checks come from each automation's definition: its executor, tools, paths, connectors, knowledge and extra checks. A failing check blocks runs."])}
    ${readsCard(opts)}
    ${card({ icon: "server", title: "Hangar", right: checkPill("pass"), body: checks(APP) })}`);
}
function readsDialog(kind) {
  const ran = (n, m) => html`<div><span class="mono">${n[0]}</span> <span class="muted">· it read this in ${n[1]} of its last ${m} runs</span></div>`;
  if (kind === "offer") {
    dialog("Add these read grants to issue-triage?", html`<div class="stack"><span>This changes <span class="mono">automations/issue-triage/automation.yaml</span>. Each line lets its runs read that path, read-only:</span>
      ${diff([["+", "    ~/work/shared-templates: read"]])}
      <div class="stack">${ran(RD["issue-triage"].outside[0], 20)}</div><span class="muted">Undo is offered right after.</span></div>`, dialogActions("Add 1 read grant", { icon: "plus" }), { icon: "shield", wide: true });
  } else if (kind === "offer-two") {
    dialog("Add these read grants to pr-review?", html`<div class="stack"><span>This changes <span class="mono">automations/pr-review/automation.yaml</span>. Each line lets its runs read that path, read-only:</span>
      ${diff([["+", "    ~/src/lumen/CONTRIBUTING.md: read"], ["+", "    ~/notes/review-style.md: read"]])}
      <div class="stack">${RD["pr-review"].outside.map((o) => ran(o, 12))}</div><span class="muted">Undo is offered right after.</span></div>`, dialogActions("Add 2 read grants", { icon: "plus" }), { icon: "shield", wide: true });
  } else if (kind === "switch") {
    dialog("Switch this home to reads: granted?", html`<div class="stack"><span>This changes <span class="mono">hangar.yaml</span>:</span>
      ${diff([["+", "reads: granted"]])}
      ${alert("2 automations would lose access to what they read recently:", html`<div><b>pr-review</b>: ~/src/lumen/CONTRIBUTING.md, ~/notes/review-style.md</div><div><b>issue-triage</b>: ~/work/shared-templates</div>`, "warn")}
      <span class="muted">Grant them first (Add these read grants), or accept that their next runs are refused these files. Reads Hangar cannot see (what a program opens itself) are not in this list.</span></div>`, dialogActions("Switch to granted", { icon: "shield" }), { icon: "shield", wide: true });
  } else if (kind === "switch-blocked") {
    dialog("Switch this home to reads: granted?", html`<div class="stack"><span>This changes <span class="mono">hangar.yaml</span>:</span>
      ${diff([["+", "reads: granted"]])}
      ${alert("Antigravity cannot run on granted yet:", html`<div>Antigravity: this version has not passed Verify safety on this machine yet</div><div>Its automations are blocked until it has passed (AI tools, Verify safety); nothing runs with less confinement.</div>`, "warn")}
      <span class="muted">No automation with runs loses a read Hangar can see. Reads Hangar cannot see (what a program opens itself) are not in this check.</span></div>`, dialogActions("Switch to granted", { icon: "shield" }), { icon: "shield", wide: true });
  } else if (kind === "switch-named-once") {
    dialog("Switch this home to reads: granted?", html`<div class="stack"><span>This changes <span class="mono">hangar.yaml</span>:</span>
      ${diff([["+", "reads: granted"]])}
      ${alert("1 automation would lose access to what it read recently:", html`<div><b>issue-triage</b>: ~/work/shared-templates</div>`, "warn")}
      <div class="rd-once"><div class="muted">Also named in one run only, not counted above:</div><div><b>issue-triage</b>: <span class="mono">~/Downloads/call-notes.md</span></div><div><b>pr-digest</b>: <span class="mono">~/work/release-notes-draft.md</span>, <span class="mono">~/scratch/exports</span></div><div class="muted">${ONCE_NOTE}</div></div>
      <span class="muted">Grant them first (Add these read grants), or accept that their next runs are refused these files. Reads Hangar cannot see (what a program opens itself) are not in this list.</span></div>`, dialogActions("Switch to granted", { icon: "shield" }), { icon: "shield", wide: true });
  } else if (kind === "switch-clean") {
    dialog("Switch this home to reads: granted?", html`<div class="stack"><span>This changes <span class="mono">hangar.yaml</span>:</span>
      ${diff([["+", "reads: granted"]])}
      <div class="sub2 ok">No recent run read anything outside its grants, and every AI tool in use passed Verify safety's reads line.</div>
      <span class="muted">Reads Hangar cannot see (what a program opens itself) are not in this check.</span></div>`, dialogActions("Switch to granted", { icon: "shield" }), { icon: "shield", wide: true });
  } else if (kind === "switch-norun") {
    dialog("Switch this home to reads: granted?", html`<div class="stack"><span>This changes <span class="mono">hangar.yaml</span>:</span>
      ${diff([["+", "reads: granted"]])}
      ${alert("new-digest has not run yet:", "nothing is known about what they read, so this cannot say what they would lose.", "warn")}
      <span class="muted">No automation with runs loses a read Hangar can see. Reads Hangar cannot see (what a program opens itself) are not in this check.</span></div>`, dialogActions("Switch to granted", { icon: "shield" }), { icon: "shield", wide: true });
  } else if (kind === "switch-everything") {
    dialog("Switch this home to reads: granted?", html`<div class="stack"><span>This changes <span class="mono">hangar.yaml</span>:</span>
      ${diff([["+", "reads: granted"]])}
      ${alert("1 automation would lose access to what they read recently:", html`<div><b>issue-triage</b>: ~/work/shared-templates</div>`, "warn")}
      ${alert("Antigravity cannot run on granted yet:", html`<div>Antigravity: this version has not passed Verify safety on this machine yet</div><div>Its automations are blocked until it has passed (AI tools, Verify safety); nothing runs with less confinement.</div>`, "warn")}
      ${alert("new-digest has not run yet:", "nothing is known about what they read, so this cannot say what they would lose.", "warn")}
      <span class="muted">Grant them first (Add these read grants), or accept that their next runs are refused these files. Reads Hangar cannot see (what a program opens itself) are not in this list.</span></div>`, dialogActions("Switch to granted", { icon: "shield" }), { icon: "shield", wide: true });
  } else if (kind === "switch-back") {
    dialog("Switch this home back to reads: open?", html`<div class="stack"><span>This changes <span class="mono">hangar.yaml</span>:</span>
      ${diff([["-", "reads: granted"]])}
      <span class="muted">Runs read anything not denied again, as before.</span></div>`, dialogActions("Switch to open", { icon: "shield" }), { icon: "shield", wide: true });
  }
}

view("health", {
  label: "Health", icon: "pulse", shape: "canvas", summary: "Can each automation run right now? Every failing check comes with its fix.",
  states: {
    failing: { label: "Failing and warnings", covers: ["GET /health", "remedies", "skip is neutral"], render: () => page() },
    "failing-linux": { tall: true, os: "linux", label: "Failing and warnings on Linux: a missing program says to use the package manager, the keychain is named for Linux (T13-F009)", covers: ["GET /meta os", "remedy: install <program> with your package manager", "system keychain wording"], render: () => page({ os: "linux" }) },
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
    "reads": { label: "#69 What a run may read: open, with the offers", sel: true, covers: ["GET /health/reads", "per-automation reads outside grants", "per-tool standing"], render: () => readsPage({}) },
    "reads-named-once": { label: "#88 What a run may read: grants to add, and apart from them paths named in one run only, with no Add", sel: true, tall: true, covers: ["AutomationReads.named_once", "no Add button on those rows", "may have been steered by text the run read"], render: () => readsPage({ once: "both" }) },
    "reads-named-once-only": { label: "#88 Only named-once paths: nothing to grant, the note says why", sel: true, tall: true, covers: ["named_once with outside empty", "no button"], render: () => readsPage({ none: true, once: "only" }) },
    "reads-switch-named-once": { label: "#88 Switch to granted: paths named in one run only are listed apart, not counted as lost", sel: true, covers: ["POST /settings/reads dry run", "named_once"], render: () => { readsPage({ once: "both" }); readsDialog("switch-named-once"); } },
    "reads-none": { label: "#69 Open, nothing read outside grants", render: () => readsPage({ none: true }) },
    "reads-norun": { label: "#69 An automation with no runs yet: nothing known", render: () => readsPage({ noRuns: true }) },
    "reads-more": { label: "#69 More than twelve paths: the rest wait", render: () => readsPage({ more: true }) },
    "reads-only-denied": { label: "#69 Nothing to grant, but a refused path was tried", covers: ["stays_denied"], render: () => readsPage({ onlyDenied: true }) },
    "reads-unreadable": { label: "#69 Runs whose transcript could not be read", covers: ["unreadable"], render: () => readsPage({ unreadable: true }) },
    "reads-granted-norun": { label: "#69 Granted: an automation with no runs", render: () => readsPage({ mode: "granted", noRuns: true }) },
    "reads-switch-everything": { label: "#69 Switch to granted: who loses what, a blocked tool and an automation with no runs", sel: true, render: () => { readsPage({ noRuns: true }); readsDialog("switch-everything"); } },
    "reads-empty": { label: "#69 No AI-tool automation: no rows", render: () => readsPage({ empty: true }) },
    "reads-error": { label: "#69 The report could not be made: said, with Try again", sel: true, covers: ["GET /health/reads fails"], render: () => readsPage({ error: true }) },
    "reads-granted": { label: "#69 Granted: what is refused now", covers: ["reads: granted"], render: () => readsPage({ mode: "granted" }) },
    "reads-offer": { label: "#69 Add these read grants: the exact line", sel: true, covers: ["POST /automations/{id}/read-grants dry run"], render: () => { readsPage({}); readsDialog("offer"); } },
    "reads-offer-two": { label: "#69 Add these read grants: two files", sel: true, render: () => { readsPage({}); readsDialog("offer-two"); } },
    "reads-offer-done": { label: "#69 Added, with Undo", sel: true, covers: ["audit row", "Undo"], render: () => { readsPage({ none: true }); toasts([[html`Saved to automations/issue-triage/automation.yaml; the next run can read it`, "ok", "Undo"]]); } },
    "reads-offer-changed": { label: "#69 The file changed since it was shown: a toast, nothing written", sel: true, render: () => { readsPage({}); toasts([["No change made: The file or its problem changed since this was shown.", "bad"]]); } },
    "reads-undo-failed": { label: "#69 Undo refused: the file was edited since", sel: true, covers: ["POST .../undo 409"], render: () => { readsPage({ none: true }); toasts([["Not undone: automations/issue-triage/automation.yaml is no longer as that change left it (it was edited since), so nothing was undone", "bad"]]); } },
    "reads-switch": { label: "#69 Switch to granted: who loses what", sel: true, covers: ["POST /settings/reads dry run", "would_lose"], render: () => { readsPage({}); readsDialog("switch"); } },
    "reads-switch-blocked": { label: "#69 Switch to granted: a tool cannot run on it yet", sel: true, covers: ["blocked_tools"], render: () => { readsPage({ none: true }); readsDialog("switch-blocked"); } },
    "reads-switch-norun": { label: "#69 Switch to granted: an automation has no runs, so no green line", sel: true, covers: ["no_runs"], render: () => { readsPage({ none: true, noRuns: true }); readsDialog("switch-norun"); } },
    "reads-switch-clean": { label: "#69 Switch to granted: nothing to lose", sel: true, render: () => { readsPage({ none: true }); readsDialog("switch-clean"); } },
    "reads-switch-back": { label: "#69 Switch back to open", sel: true, render: () => { readsPage({ mode: "granted" }); readsDialog("switch-back"); } },
    healthy: { label: "All healthy", badges: { health: 0 }, render: () => page({ allGood: true, checked: true }) },
    checking: { label: "Re-checking", render: () => page({ loading: true }) },
  },
});
