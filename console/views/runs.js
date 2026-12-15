import {
  view, layout, top, html, v, row, tabs, dhead, head, card, btn, empty, alert, skelRows, skelDetail, tbl, code, pill, lnk, meta, label,
  runRing, runPill, closurePill, pri, own, itemStatus, fold, toasts,
} from "../mock.js";
import { RUNS } from "../data.js";

const FILTERS = [["All", "all"], ["Active", "active"], ["Needs attention", "open"], ["Failed", "failed"]];
const PICK = {
  all: () => true,
  active: (r) => ["queued", "running"].includes(r.status),
  open: (r) => r.closure === "open" && !["queued", "running"].includes(r.status),
  failed: (r) => ["failed", "blocked"].includes(r.status),
};

function listPane(show, sel, runs = RUNS) {
  const rows = runs.filter(PICK[show]);
  return html`<div class="list-top">${tabs(FILTERS.map(([l, k]) => [l, null, k]), show, "", { hrefFor: () => "#" })}</div>
    <div class="rows">${rows.length ? rows.map((r) => row(runRing(r.status), html`<a href="#">${r.title}</a>`, r.age,
      meta([label(r.status), r.auto, label(r.trigger), !["queued", "running"].includes(r.status) && r.closure !== "closed" ? label(r.closure) : ""]), { on: r.id === sel, id: r.id })) : empty("No runs here.", "Start one from an automation's page.", { icon: "runs" })}</div>`;
}

const tx = (lines) => html`<div class="tx">${lines.map(([k, c, t, mono]) => html`<div class="ln"><span class="k ${c}">${k}</span><span class="v${mono ? " mono" : ""}">${t}</span></div>`)}</div>`;
const TX_RUNNING = [
  ["start", "", "claude-opus-5-5 · 23 tools available", false],
  ["Claude", "", "I'll verify 3.2.0rc2 with the rc-verification skill, starting with signatures and checksums.", false],
  ["tool", "tool", "Skill: rc-verification", true],
  ["tool", "tool", "Bash: svn co https://dist.example.org/repos/dist/dev/lumen/3.2.0rc2 rc", true],
  ["result", "res", "A    rc/example_lumen-3.2.0rc2.tar.gz\nA    rc/example_lumen-3.2.0rc2.tar.gz.asc\nA    rc/example_lumen-3.2.0rc2.tar.gz.sha512\nChecked out revision 78211.", true],
  ["tool", "tool", "Bash: gpg --verify rc/example_lumen-3.2.0rc2.tar.gz.asc", true],
  ["result", "res", "gpg: Good signature from \"Release Manager <rm@example.org>\" [full]", true],
  ["Claude", "", "Signatures and checksums are good for all 14 artefacts. Next: licences with RAT.", false],
  ["tool", "tool", "Bash: java -jar rat-0.16.1.jar -d rc/src", true],
];
const TX_DONE = [
  ["start", "", "claude-opus-5-5 · 19 tools available", false],
  ["Claude", "", "I'll read the thread and the PR, then compare the proposal with the TaskGroup docs.", false],
  ["tool", "tool", "Skill: summarize-thread", true],
  ["tool", "tool", "WebFetch: https://lists.example.org/thread/k2m…", true],
  ["tool", "tool", "Grep: SubDagOperator", true],
  ["result", "res", "lumen-core/src/lumen/operators/subdag.py\ntests/system/example_subdag_operator.py\n… (6 more)", true],
  ["error", "err", "Permission denied: Bash(gh pr checkout 4711) is not allowed for this automation.", true],
  ["done", "res", "success · 31 turns · $1.84 · 1 permission denial", false],
];

function runDetail(r, { prompt = false } = {}) {
  const active = ["queued", "running"].includes(r.status);
  const codex = r.auto === "lumen-discuss";
  const tool = codex ? "Codex · gpt-5.5" : r.auto === "example-script" ? "script" : "Claude Code · opus";
  const usage = codex ? "62.7k tokens" : active ? "$0.92 so far" : "$1.84";
  const facts = [lnk(r.auto, "#"), `${label(r.trigger)} run`, tool, `started ${r.age} ago`, active ? "running for 14m 02s" : r.status === "blocked" ? "did not start" : "took 6m 41s", r.status === "blocked" ? "" : usage];
  const items = r.id === "r2"
    ? [[pri("recommended"), lnk("Reply on the SubDAG deprecation thread", "#"), own("me"), itemStatus("open")], [pri("optional"), lnk("Review: deny rule blocked gh pr checkout", "#"), own("me"), itemStatus("open")]]
    : r.status === "failed" ? [[pri("required"), lnk(`Investigate failed run: ${r.title}`, "#"), own("me"), itemStatus("in_progress")]]
      : r.status === "blocked" ? [[pri("required"), lnk("Fix health check: GitHub login", "#"), own("me"), itemStatus("open")]]
        : r.id === "r1" ? [[pri("optional"), lnk("Wait for the [RESULT] of the 3.2.0 vote", "#"), own("someone"), itemStatus("blocked")]] : [];
  return html`
    ${dhead(html`${runPill(r.status)}${active ? "" : closurePill(r.closure)}`, active ? btn("Cancel", { icon: "x" }) : btn("Retry", { icon: "refresh" }), { href: "#", label: "Runs" })}
    ${head(r.title, facts)}
    ${r.status === "failed" ? alert("The run failed.", "Claude stopped after 48 turns: it reached its budget (max_budget_usd)", "bad") : ""}
    ${r.status === "blocked" ? alert("Blocked before it started.", "Preflight checks failed: GitHub login (You are not logged into any GitHub hosts.)", "warn") : ""}
    ${r.id === "r2" ? card({ icon: "info", title: "Summary", body: html`<div class="md"><p>The proposal deprecates SubDAGs in 3.3 and removes them in 4.0. Consensus so far is positive (4 × +1, no objections). Two gaps: the warning does not name the TaskGroup equivalent per argument, and the new check misses positional calls.</p><p>Drafted a reply for the list and a review comment on #4711.</p></div>` })
      : active ? card({ title: "Summary", body: html`<div class="empty-line">Running… the transcript below updates live.</div>` }) : ""}
    ${r.id === "r2" || r.id === "r1" ? card({ icon: "case", title: "Case", aside: r.id === "r1" ? "[VOTE] Release Lumen 3.2.0 from 3.2.0rc2" : "[DISCUSS] Deprecate the SubDAG compatibility layer", right: html`${pill("active", "info")}${lnk("open the case", "#")}` }) : ""}
    ${r.id === "r2" ? card({ icon: "alert", title: "Findings", tag: 2, body: tbl(["Severity", "Finding", "Detail"], [[pill("issue", "warn"), "Positional SubDagOperator calls pass the check", "deprecated_args only inspects keyword arguments"], [pill("note"), "Three system tests still use SubDAGs", "tests/system/providers/… (listed in the reply)"]]) }) : ""}
    ${active ? "" : card({ icon: "todo", title: "Action items", tag: items.length || "", body: items.length ? tbl(["Priority", "Item", "Owner", "Status"], items) : html`<div class="empty-line">No action items.</div>`, note: r.closure === "open" ? "The run closes when its required items are done; recommended or optional items left open close it “with open items”." : "" })}
    ${r.id === "r2" ? card({ icon: "send", title: "Drafts", tag: 2, body: tbl(["Draft", "Action", "Status", "Outcome"], [[lnk("Re: [DISCUSS] Deprecate the SubDAG compatibility layer", "#"), "dev-list-reply", pill("pending", "warn"), ""], [lnk("Comment on example/lumen#4711", "#"), "github-comment", pill("pending", "warn"), ""]]) }) : ""}
    ${r.trigger === "event" ? card({ title: "Inputs and event", body: html`<div class="pad">${code(JSON.stringify({ inputs: {}, event: { id: "<CAF…@mail.gmail.com>", case: "deprecate the subdag compatibility layer", title: r.title, url: "https://lists.example.org/thread/k2m…" } }, null, 2), { lang: "json" })}</div>` }) : ""}
    ${fold("Prompt sent", "the task and the appended system prompt", html`<div class="pad stack">${code("# Task: Lumen discussions\n\nA new [DISCUSS] thread arrived …\n\n## Steps\n1. Read the thread and any linked PR\n2. …", { lang: "text" })}${code("You are running inside Hangar as the automation “Lumen discussions”.\nFollow the guidelines below. Hard limits are enforced by permissions …", { lang: "text" })}<span class="muted">Workspace: <span class="mono">~/Hangar/runs/0193b…/workspace</span></span></div>`, prompt)}
    ${card({ icon: "terminal", title: "Transcript", aside: active ? "live" : "", body: r.status === "blocked" ? html`<div class="empty-line">The run never started, so there is no transcript.</div>` : tx(active ? TX_RUNNING : r.status === "failed" ? [...TX_DONE.slice(0, 5), ["done", "err", "error_max_budget_usd · 48 turns · $6.00", false]] : TX_DONE) })}`;
}

function page(show, sel, opts = {}) {
  const r = RUNS.find((x) => x.id === sel);
  top(r ? ["Work", "Runs", r.title] : ["Work", "Runs"]);
  const { list, detail } = layout("split", { sel: !!r });
  list(listPane(show, sel, opts.runs));
  detail(r ? runDetail(r, opts) : empty("Select a run", "Its summary, findings, action items, drafts and transcript are shown here.", { icon: "runs" }));
}

view("runs", {
  label: "Runs", icon: "runs", summary: "Every execution: result, what it produced, the transcript.",
  states: {
    list: { label: "All runs", covers: ["GET /runs", "status rings", "closure in meta"], render: () => page("all", "") },
    running: { label: "Running, live transcript", sel: true, covers: ["SSE transcript", "Cancel"], render: () => page("all", "r1") },
    succeeded: { label: "Succeeded with findings, items, drafts", sel: true, covers: ["summary", "case", "findings", "items", "drafts", "event"], render: () => page("all", "r2") },
    failed: { label: "Failed", sel: true, covers: ["error", "investigate item", "Retry"], render: () => page("failed", "r4") },
    blocked: { label: "Blocked by a health check", sel: true, covers: ["preflight", "fix item"], render: () => page("failed", "r3") },
    prompt: { label: "Prompt sent, expanded", sel: true, covers: ["GET /runs/:id/prompt"], render: () => page("all", "r2", { prompt: true }) },
    attention: { label: "Needs attention", render: () => page("open", "") },
    retried: { label: "Retry started", sel: true, render: () => { page("failed", "r4"); toasts([["Retrying", "info", "Open"]]); } },
    empty: { label: "Empty", badges: { runs: 0 }, render: () => page("all", "", { runs: [] }) },
    loading: { label: "Loading", sel: true, render: () => { top(["Work", "Runs"]); const { list, detail } = layout("split", { sel: true }); list(html`<div class="rows">${skelRows(6)}</div>`); detail(skelDetail(3)); } },
  },
});
