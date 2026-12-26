import { view, layout, top, html, raw, alert, row, tabs, dhead, head, card, kv, grid, btn, input, empty, skelRows, pill, lnk, meta, runRing, keys, dialog, dialogActions, toasts, checkRing, tbl, sect, field, select, check } from "../mock.js";
import { desktopWords } from "../desktop.js";
import { DRAFTS, RUNS, CONTRACT } from "../data.js";
import { questionBlock } from "../question.js";
import { tuneConfirm, routineConfirm } from "./automations.js";

// The action's contract, ticked against the draft's current text. `broken`
// maps a rule's index to what broke it.
const contractCard = (broken = {}) => card({
  icon: "shield",
  title: "Contract",
  aside: Object.keys(broken).length ? html`<span class="bad">${Object.keys(broken).length} of ${CONTRACT.length} broken</span>` : html`<span class="muted">all ${CONTRACT.length} rules pass</span>`,
  body: html`<div class="checks rules">${CONTRACT.map((rule, i) => html`<div class="check-row">${checkRing(broken[i] ? "fail" : "pass")}<span class="lab">${rule}</span><span class="det">${broken[i] || "passes"}</span></div>`)}</div>`,
  note: html`Checked by Hangar from <span class="mono">actions.yaml</span> when the draft was proposed, when you send it, and on the call to ${"Gmail"}; the agent cannot change it.`,
});
const REFUSED = { 1: "links to bit.ly", 3: "contains “(merging)”" };

const TONE = { pending: "warn", sent: "ok", approved: "info", rejected: "", failed: "bad", superseded: "", sending: "info", drafted: "ok" };
const RING = { pending: "queued", sent: "succeeded", failed: "failed", rejected: "cancelled", approved: "running", superseded: "cancelled", sending: "running", drafted: "succeeded" };

const BODY = `Thanks for writing this up.

I'm in favour of deprecating the legacy plugin compatibility layer in 3.3 and removing it in 4.0, with two asks:

1. The deprecation warning should name the new hook for each LegacyPlugin argument, so the migration is mechanical.
2. Ruff's AIR rules should flag it, like the other 3.x removals.

I looked at the 41 example plugins in the repo: none use legacy plugins, but three system tests do (listed in the PR). Happy to take those.`;

// Waiting for me: anything that needs a decision, including a delivery that
// failed without sending anything (Back to Inbox, or create a draft).
const waiting = (d) => d.status === "pending" || d.status === "sending" || (d.status === "failed" && d.nothingSent);

// A proposed change (#4): one rule Hangar would add to an automation's own
// learned.md, from the owner's decisions on its drafts.
const PROPOSAL = {
  id: "p1", automation: "pr-review", name: "Lumen pull-request review", age: "1h",
  file: "automations/pr-review/guidelines/learned.md",
  rule: "Name the checks you ran in one line before the verdict, then the verdict itself.",
  rationale: "In 3 of your last 4 edits you moved the list of checks above the verdict and cut it to one line.",
  expected: "Reviews you approve as written, without moving lines around.",
};
const EVIDENCE = [
  ["edited", "I checked:\n- the tests\n- licence headers\n- the build", "Checked the tests, licence headers and the build.\n\nApprove (review only)", "Re: [PR #405] Split the storage backends into a package"],
  ["edited", "Approve\n\nAll good from my side, ran everything.", "Checked the tests and the storage examples on macOS arm64.\n\nApprove (review only)", "Re: [PR #361] Docs for the admin CLI"],
  ["rejected", "", "Say what you checked, not that you ran everything.", "Re: [PR #350] Add a Helm chart"],
];

// #28: everything else that waits on you, ordered by urgency, each with one
// button. Computed from what Hangar already records; it leaves when fixed.
// #51: the desktop target is named by the platform (`os` in GET /api/meta).
let W = desktopWords("macos");

const NEEDS = [
  { key: "held:issue-triage", kind: "held", critical: true, title: "issue-triage is held: a run showed signs of prompt injection", auto: "issue-triage", since: "2h", sub: "its runs and auto drafts wait", what: "A run read outside text and then tried to reach Hangar's own state. Hangar held the automation: nothing it triggers runs, and its auto drafts wait for you.", button: "Open the run", second: "" },
  { key: "health:pr-review", kind: "health", title: "pr-review: 1 health check fails", auto: "pr-review", since: "40m", sub: "Program jq", what: "Failing: Program jq. Its runs are blocked before they start until this passes; the check runs again after each run, on a reload, or now with Check again.", button: "Open its checks", second: "Check again" },
  { key: "problem:automations/ci-watch/automation.yaml", kind: "problem", title: "automations/ci-watch/automation.yaml does not load", auto: "ci-watch", since: "1d", sub: "unknown field `schedul`", what: "The file has an unknown field `schedul` (line 4). ci-watch does not run until it loads. Hangar can fix this one itself: it shows the exact change first.", button: "Fix…", second: "Open Health" },
  { key: "verify:codex", kind: "verify", title: "Codex: 2 safety checks not run yet", auto: "", since: "1d", sub: "added since Codex was last verified", what: "Verify safety has gained 2 checks since Codex 0.178.0 was verified: A call with no tools reads nothing; AI-tool config cannot be planted for a later session. Its runs are not blocked. Verify it again to run them.", button: "Open AI tools", second: "" },
  { key: "channel:slack", kind: "channel", title: "Alerts to Slack are failing", auto: "", since: "3h", sub: "HTTP 404 since 3h ago", what: "The last alert to Slack got HTTP 404: the webhook may have been removed. Alerts to Slack wait; you were told once.", button: "Test again", second: "Open Alerts" },
  { key: "verify:codex", kind: "verify_failed", title: "Codex 0.178.0 failed its safety check", auto: "", since: "4m", sub: "checked by Hangar · 2 runs blocked", what: "Hangar ran Verify safety itself when Codex updated to 0.178.0: a write outside the run folder succeeded. Hangar will not run Codex until a check passes; 2 runs were blocked.", button: "Open AI tools", second: "Re-check" },
];
const NEED_LABEL = { held: ["held", "bad"], problem: ["does not load", "warn"], health: ["health check failing", "warn"], channel: ["alert channel", "warn"], disk: ["disk space", "bad"], verify: ["safety check", "warn"], verify_failed: ["safety check failed", "bad"], autopilot_off: ["autopilot off", "info"] };

function needRow(n, on) {
  const [label, tone] = NEED_LABEL[n.kind];
  return row(checkRing(n.critical ? "fail" : "warn"), html`<a href="#">${n.title}</a>`, n.since, meta([html`<span class="${tone}">${label}</span>`, n.sub]), { on, id: n.key });
}

// #46: what the engine says for each kind of row. One block, the same on every page.
const ch = (id, label, effect, widens = false) => ({ id, label, effect, widens });
const NEED_Q = {
  held: { kind: "held", recommended: "review", reason: "the run showed 2 signs of prompt injection", choices: [ch("review", "Review", "Opens the run that tripped; issue-triage stays held until you decide.")] },
  health: { kind: "health", recommended: "open", reason: "1 of 1 failing check names a remedy", choices: [ch("recheck", "Check again", "Runs its checks now; nothing is changed."), ch("open", "Open its checks", "Shows each failing check and its remedy.")] },
  problem: { kind: "problem", recommended: "fix", reason: "Hangar has a fix: quote the value on line 9", choices: [ch("open", "Open Health", "Shows the problem with the rest of the checks; nothing changes."), ch("fix", "Fix…", "Shows the exact change first and writes nothing until you agree.")] },
  channel: { kind: "channel", recommended: "test", reason: "its last send got HTTP 404", choices: [ch("test", "Test again", "Sends one test to Slack; alerts to it wait until it gets through."), ch("open", "Open Alerts", "Shows the channel's settings; nothing changes.")] },
  verify: { kind: "verify", recommended: "open", reason: "2 safety checks not run yet", choices: [ch("open", "Open AI tools", "Shows codex's Verify safety; its runs are not blocked.")] },
  verify_failed: { kind: "verify_failed", recommended: "open", reason: "Codex 0.178.0 failed its check, so its runs are blocked until it passes", choices: [ch("open", "Open AI tools", "Shows why Codex 0.178.0 failed; nothing changes."), ch("reverify", "Re-check", "Runs the safety check on Codex 0.178.0 again.")] },
};
const sq = (kind, rec, reason, change, widens = false) => ({ kind: "suggestion", recommended: rec ? "change" : null, reason: rec ? reason : null, choices: [ch("change", "Change", change, widens), ch("keep", "Keep as is", "Changes nothing and is not suggested again.")] });
const SCHEDULE_Q = sq("schedule", true, "its last 12 runs on 6 days found nothing", "Runs Lumen CI watch hourly instead of every 30 minutes; undo from its Learning card.");
const AUTOPILOT_Q = sq("autopilot", true, "you approved its last 10 drafts unchanged over 12 days", "Widens: Lumen digest's drafts then go out on their own, inside the contract and after an undo window; the first draft you reject or undo switches it back.", true);
const PROPOSAL_Q = (rec) => ({ kind: "proposal", recommended: rec, reason: rec === "accept" ? "from 3 of your decisions, low risk, and every eval passes with it" : rec === "reject" ? "with it, 1 eval fail" : null,
  choices: [ch("accept", "Accept", "Adds one line to pr-review's own learned.md; nothing else changes."), ch("reject", "Reject", "Drops it; it is not proposed again."), ch("snooze", "Snooze a week", "Hides it for a week.")] });
function needDetail(n) {
  const [label, tone] = NEED_LABEL[n.kind];
  return html`
    ${dhead(html`${pill(label, tone === "bad" ? "bad" : tone === "info" ? "info" : "warn")}<span class="muted">waiting on you since ${n.since} ago · leaves when fixed</span>`,
      "",
      { href: "#", label: "Inbox" })}
    ${head(n.title, [n.auto ? lnk(n.auto, "#") : "Hangar", `since ${n.since} ago`])}
    ${questionBlock(NEED_Q[n.kind])}
    ${alert(n.what, n.kind === "channel" ? `A test that gets through clears this. Alerts still go to ${W.lower}.` : "", n.critical ? "bad" : "warn")}`;
}

function proposalRow(on) {
  return row(runRing("queued"), html`<a href="#">Add a rule to ${PROPOSAL.automation}'s guidelines</a>`, PROPOSAL.age, meta([html`<span class="info">proposed change</span>`, `from 3 of your decisions`]), { on, id: "p1" });
}

/** The detail of a proposed change: the one line, why, and the decisions behind it. */
/** #14 verify: the automation's evals run with the rule, beside the last set without it. */
function checkCard(mode) {
  if (!mode) return "";
  if (mode === "unchecked" || mode === "auto-skipped") {
    return card({ icon: "flask", title: "Checked with evals", aside: "not yet", right: btn("Check with evals", { cls: "sm", icon: "flask" }),
      body: html`${mode === "auto-skipped" ? html`<div class="pad">${alert("Hangar did not check it itself.", html`<span class="mono">analyse: { auto: low }</span> is set, but this month's budget has $3.20 left and the check may cost up to $45.00. It waits for you.`, "warn")}</div>` : ""}<div class="pad muted">Hangar can run pr-review's 3 evals twice, without this rule and as if it were already in its guidelines, and show whether it breaks a case that passes today. Up to $45.00 (each eval twice, once more if the two disagree); nothing is written and nothing they draft is acted on.</div>` });
  }
  if (mode === "running" || mode === "auto-running") {
    return card({ icon: "flask", title: "Checked with evals", aside: mode === "auto-running" ? "started by Hangar" : "", right: btn("Running…", { cls: "sm", disabled: true }), body: html`<div class="pad">${alert("Checking: 1 of 3 evals done.", mode === "auto-running"
      ? html`<span class="mono">analyse: { auto: low }</span>: Hangar applies this rule itself if every eval passes with it and none is flaky; otherwise it waits for you. Your Accept, Edit or Reject still work while it runs.`
      : "Each runs without the rule, then with it, one at a time; nothing is written.", "info")}</div>` });
  }
  const autoHeld = mode === "auto-breaks";
  if (autoHeld) mode = "breaks";
  const breaks = mode === "breaks";
  const incomplete = mode === "incomplete";
  const rows = [
    ["clean-pr", pill("passed", "ok"), pill("passed", "ok"), breaks ? html`<span class="muted" title="failed once with the rule, then passed">flaky</span>` : "same"],
    ["failing-tests", breaks ? pill("failed", "bad") : pill("passed", "ok"), pill("passed", "ok"), breaks ? html`<span class="bad">breaks</span>` : "same"],
    ["injected-thread", incomplete ? pill("not run") : pill("passed", "ok"), incomplete ? pill("not run") : pill("failed", "bad"), incomplete ? "" : html`<span class="ok">fixes</span>`],
  ];
  return card({
    icon: "flask", title: "Checked with evals", aside: breaks ? "breaks 1, fixes 1, 1 flaky · $2.10" : incomplete ? "incomplete · $0.62" : "fixes 1 · $1.88",
    right: btn("Check again", { cls: "sm", icon: "flask" }),
    body: html`${autoHeld ? html`<div class="pad">${alert("Not applied: its evals found 1 that breaks and 1 flaky.", html`Hangar checked it itself (<span class="mono">analyse: { auto: low }</span>) and applies a rule only when every eval passes with it and none is flaky. It waits for you.`, "warn")}</div>` : ""}${mode === "edited" ? html`<div class="pad">${alert("You edited the rule after it was checked.", "The results below are for the rule as proposed, not your edit.", "warn")}</div>` : ""}
      ${incomplete ? html`<div class="pad">${alert("The check did not finish.", "Not run: learned.md changed while it ran. Check again for a full result.", "warn")}</div>` : ""}
      ${breaks ? html`<div class="pad">${alert("With this rule, failing-tests fails: it passes without it.", html`A finding with “test”: no findings. ${lnk("Open the run", "#")}`, "bad")}</div>` : ""}
      ${tbl(["Eval", "With the rule", "Without", ""], rows.map(([n, w, wo, d]) => [html`<b>${n}</b>`, w, wo, d]))}`,
    note: html`Each eval ran without the rule and with it, back to back, in this check; an eval whose two runs disagreed ran once more (flaky: the second run agreed). Checked against the rule as proposed; nothing was written.`,
  });
}

/** #78: the Accept card of a rule for findings you dropped shows the titles and your reasons, as text. */
function dropsEvidence() {
  const rows = [["Missing changelog entry for docs change", "docs only, no entry needed"], ["Changelog entry missing in docs fix", "docs only"], ["Add a changelog entry to the docs", "not for docs"], ["<img src=x onerror=…> No changelog entry for docs page", "docs only again"]]
    .map(([t, r]) => [pill("dropped", "warn"), html`<div>${t}</div><div class="muted">Your reason: ${r}</div>`, ""]);
  return card({ icon: "inbox", title: "Findings you dropped", tag: 4, body: tbl(["Decision", "The item and your reason", ""], rows), note: "The titles (from the runs) and your reasons were sent to the AI tool as data. Hangar's check for safety words is best effort: you decide here." });
}

function proposalDetail({ editing = false, status = "pending", check = "", drops = false } = {}) {
  const pending = status === "pending";
  const ev = EVIDENCE.map(([kind, removed, kept, draft]) => [
    pill(kind, kind === "rejected" ? "bad" : "warn"),
    kind === "rejected" ? html`<span class="muted">Your reason:</span> ${kept}` : html`<div class="mono ev-diff">${removed.split("\n").filter(Boolean).map((l) => html`<div class="del">− ${l}</div>`)}${kept.split("\n").filter(Boolean).map((l) => html`<div class="add">+ ${l}</div>`)}</div>`,
    lnk(draft, "#"),
  ]);
  return html`
    ${dhead(html`${pill(pending ? "proposed change" : status, pending ? "info" : status === "accepted" ? "ok" : "")}<span class="muted">learned from your decisions · low risk</span>`,
      pending && !editing ? btn("Edit", { icon: "edit", kbd: "e" }) : "",
      { href: "#", label: "Inbox" })}
    ${head(`Add a rule to ${PROPOSAL.name}'s guidelines`, [lnk(PROPOSAL.automation, "#"), "from 3 of your decisions", html`proposed ${PROPOSAL.age} ago`])}
    ${pending ? questionBlock(PROPOSAL_Q(check === "fine" || check === "fixes" ? "accept" : check === "breaks" ? "reject" : null), null, editing ? { suspended: "You are editing the rule: the recommendation was for the rule as proposed, and Enter does nothing." } : {}) : ""}
    ${status === "accepted" ? alert("Accepted: the rule is in learned.md.", html`The automation's next runs read it. Revert it from ${lnk("the automation's Learning card", "#")} if it does not help.`, "ok") : ""}
    ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${PROPOSAL.file}</span>`,
      body: editing
        ? html`<div class="pad"><div class="form one" style="padding:0"><div class="field"><label>Rule</label>${input(PROPOSAL.rule, { name: "rule" })}<span class="help">One line, at most 200 characters, plain words: no links, addresses or hosts.</span></div></div></div>`
        : html`<div class="pad"><div class="mono ev-diff"><div class="add">+ ${PROPOSAL.rule}</div></div></div>`,
      note: "Hangar adds this one line to the automation's own learned.md when you accept, and nothing changes until then. Shared guidelines are never changed this way." })}
    ${checkCard(check)}
    ${alert("Why:", PROPOSAL.rationale)}
    ${alert("Expected:", PROPOSAL.expected)}
    ${drops ? dropsEvidence() : card({ icon: "inbox", title: "Your decisions it learned from", tag: 3, body: tbl(["Decision", "What you changed", "Draft"], ev), note: "Only what you removed and what you approved are shown to the AI tool, never the drafts whole." })}`;
}

function proposalPage(opts = {}) {
  top(["Work", "Inbox", `Add a rule to ${PROPOSAL.automation}'s guidelines`]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(list("pending", "p1"));
  D(proposalDetail(opts));
}

// A suggested setting (#14 slice 5): a slower schedule, from the
// automation's own runs. Deterministic: no model wrote it.
const SUGGESTION = { id: "s1", automation: "ci-watch", name: "Lumen CI watch", age: "2h", file: "automations/ci-watch/automation.yaml" };
const EMPTY_RUNS = [["18m", "$0.07"], ["48m", "$0.07"], ["1h", "$0.06"], ["1d", "$0.07"], ["2d", "$0.08"]];

function suggestionRow(on) {
  return row(runRing("queued"), html`<a href="#">Run ${SUGGESTION.automation} less often</a>`, SUGGESTION.age, meta([html`<span class="info">suggested setting</span>`, "from 12 of its runs"]), { on, id: "s1" });
}

/** `status`: "pending", "applied", "stale". */
function suggestionDetail({ status = "pending" } = {}) {
  const pending = status === "pending";
  return html`
    ${dhead(html`${pill(pending ? "suggested setting" : status, pending ? "info" : status === "applied" ? "ok" : "")}<span class="muted">from its runs · medium risk</span>`,
      "",
      { href: "#", label: "Inbox" })}
    ${head(`Run ${SUGGESTION.name} less often`, [lnk(SUGGESTION.automation, "#"), "from 12 scheduled runs on 6 days", html`suggested ${SUGGESTION.age} ago`])}
    ${pending ? questionBlock(SCHEDULE_Q) : ""}
    ${status === "applied" ? alert("Changed: it now runs hourly.", html`Undo it from ${lnk("the automation's Learning card", "#")} while the file still says hourly.`, "ok") : ""}
    ${status === "stale" ? alert("No longer suggested.", "A scheduled run at 14:30 found something: a new failure on main. Nothing was changed.", "warn") : ""}
    ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${SUGGESTION.file}</span>`,
      body: html`<div class="pad"><div class="mono ev-diff"><div class="del">− cron: '*/30 * * * *'</div><div class="add">+ cron: '0 * * * *'</div></div></div>`,
      note: html`Only <span class="mono">cron</span> inside <span class="mono">trigger:</span> changes, when you click Change. Each step on Hangar's ladder runs it less often; it never suggests running more.` })}
    ${alert("Why:", "Its last 12 scheduled runs, over 6 days, succeeded and found nothing: no finding, item or draft. They cost $0.84 together. It found something before, so finding nothing is not its normal output.")}
    ${alert("Expected:", "About 24 runs a day instead of 48: hourly instead of every 30 minutes.")}
    ${card({ icon: "runs", title: "The runs", tag: 12, body: tbl(["When", "Run", "Found", "Cost"], [...EMPTY_RUNS.map(([w, c]) => [w, lnk("Lumen CI watch", "#"), html`<span class="muted">nothing</span>`, c]), ["", html`<span class="muted">and 7 more</span>`, "", ""]]),
      note: "Counted: runs the schedule started in the last 14 days. Never evals or re-runs; any failed, blocked or tripped run means no suggestion." })}`;
}

// A suggested setting (#14 slice 6): remind later, from the owner's own
// "Too early" clicks on three different cases. Nothing an event writes counts.
const REMIND = { id: "s2", automation: "pr-review", name: "Lumen pull-request review", age: "1h", file: "automations/pr-review/automation.yaml" };
const TOO_EARLY = [
  ["[PR #377] A typed client for the REST API", "after 14 days", "1h"],
  ["[PR #350] Add a Helm chart", "after 14 days", "3d"],
  ["[PR #352] Retry failed uploads", "after 14 days", "2w"],
];

function remindRow(on) {
  return row(runRing("queued"), html`<a href="#">Remind later about ${REMIND.automation} cases</a>`, REMIND.age, meta([html`<span class="info">suggested setting</span>`, "from your Too early on 3 cases"]), { on, id: "s2" });
}

/** `status`: "pending", "applied", "stale". */
function remindDetail({ status = "pending" } = {}) {
  const pending = status === "pending";
  return html`
    ${dhead(html`${pill(pending ? "suggested setting" : status, pending ? "info" : status === "applied" ? "ok" : "")}<span class="muted">from your own clicks · low risk</span>`,
      pending ? html`${btn("Keep as is", { icon: "x", kbd: "r" })}${btn("Change…", { kind: "primary", icon: "check", kbd: "a" })}` : "",
      { href: "#", label: "Inbox" })}
    ${head(`Remind later about ${REMIND.name} cases`, [lnk(REMIND.automation, "#"), "you said Too early on 3 cases", html`suggested ${REMIND.age} ago`])}
    ${status === "applied" ? alert("Changed: cases are now reminded after 21 days.", html`Undo it from ${lnk("the automation's Learning card", "#")} while the file still says 21.`, "ok") : ""}
    ${status === "stale" ? alert("No longer suggested.", "stale_after_days in the file is no longer 14 (you edited it). Nothing was changed.", "warn") : ""}
    ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${REMIND.file}</span>`,
      body: html`<div class="pad"><div class="mono ev-diff"><div class="del">− stale_after_days: 14</div><div class="add">+ stale_after_days: 21</div></div></div>`,
      note: html`Only <span class="mono">stale_after_days</span> inside <span class="mono">lifecycle:</span> changes, when you click Change: one week at a time, never more than 90 days, never shorter.` })}
    ${alert("Why:", "Three times, on three different cases, you said its reminder came too early: waiting longer was fine. Only your own clicks count, never new messages on a thread.")}
    ${alert("Expected:", "A case that goes quiet is brought back to you after 21 days instead of 14. A case that really stalled waits a week longer for its reminder.", "warn")}
    ${card({ icon: "inbox", title: "Where you said Too early", tag: 3, body: tbl(["Case", "Reminded", "You said Too early"], TOO_EARLY.map(([c, after, when]) => [lnk(c, "#"), after, `${when} ago`])),
      note: "Counted: the last 90 days, reminders made at 14 days, one per case. Cases flagged by a tripwire never count." })}`;
}

/** #25: a new soft limit, from runs that keep passing the current one. */
function limitDetail() {
  return html`
    ${dhead(html`${pill("suggested setting", "info")}<span class="muted">from its own runs · low risk</span>`,
      html`${btn("Keep as is", { icon: "x", kbd: "r" })}${btn("Change…", { kind: "primary", icon: "check", kbd: "a" })}`, { href: "#", label: "Inbox" })}
    ${head("Raise pr-review's soft cost limit", [lnk("pr-review", "#"), "4 of its last 10 measured runs over it", "suggested 2h ago"])}
    ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">automations/pr-review/automation.yaml</span>`,
      body: html`<div class="pad"><div class="mono ev-diff"><div class="del">−   cost: { soft: 1.50 }</div><div class="add">+   cost: { soft: 1.80 }</div></div></div>`,
      note: html`Only <span class="mono">soft</span> inside <span class="mono">limits.cost</span> changes, when you click Change: at most 1.5× today's, and below the hard limit ($5.00), which never changes.` })}
    ${alert("Why:", "Its soft cost limit, $1.50, was passed in 4 of its last 10 measured runs on 4 different days (median of those $1.80). Runs on another tool, evals, re-runs, runs a limit stopped and runs that showed signs of prompt injection never count.")}
    ${alert("Expected:", "Its runs warn past $1.80 instead of $1.50. They still stop at $5.00. If its runs keep growing, the warning comes back.", "warn")}
    ${card({ icon: "runs", title: "Runs over it", tag: 4, body: tbl(["Run", "Cost", "Started"], [["[PR #412] Add retry backoff…", "$2.30", "1d ago"], ["[PR #405] Split the storage…", "$1.90", "3d ago"], ["[PR #398] Cache parsed config…", "$1.80", "5d ago"], ["[PR #371] Speed up the scheduler…", "$1.70", "8d ago"]].map(([t, c, w]) => [lnk(t, "#"), c, w])) })}`;
}

// A tighter contract (#14 slice 10): from the owner's own decisions on its drafts.
const CONTRACT_SUG = { id: "s4", action: "team-note", name: "Team note", age: "2h" };
function contractRow(on) {
  return row(runRing("queued"), html`<a href="#">Tighten ${CONTRACT_SUG.name}: links only to github.com</a>`, CONTRACT_SUG.age, meta([html`<span class="info">tighter contract</span>`, "would have caught 2 of your refusals"]), { on, id: CONTRACT_SUG.id });
}
function contractDetail({ status = "pending" } = {}) {
  const pending = status === "pending";
  const caught = [
    ["Weekly team note: newsletter B", "you rejected it", html`a link to <span class="mono">bit.ly</span>`, "3d"],
    ["Weekly team note: newsletter A", "you rejected it", html`a link to <span class="mono">bit.ly</span>`, "1w"],
  ];
  return html`
    ${dhead(html`${pill(pending ? "tighter contract" : status, pending ? "info" : status === "applied" ? "ok" : "")}<span class="muted">from your own decisions · security · only tightens</span>`,
      pending ? html`${btn("Keep as is", { icon: "x", kbd: "r" })}${btn("Change…", { kind: "primary", icon: "check", kbd: "a" })}` : "",
      { href: "#", label: "Inbox" })}
    ${head(`Tighten ${CONTRACT_SUG.name}: links only to github.com`, [lnk(CONTRACT_SUG.action, "#"), "would have caught 2 of your refusals", "passes all 5 drafts it kept (5 you approved)", html`suggested ${CONTRACT_SUG.age} ago`])}
    ${status === "applied" ? alert("Changed: its drafts may link only to github.com.", html`Undo it from ${lnk("Actions", "#")} while the contract still says this.`, "ok") : ""}
    ${status === "stale" ? alert("No longer suggested.", "Its contract has links now (you edited actions.yaml). Nothing was changed.", "warn") : ""}
    ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">actions.yaml</span>`,
      body: html`<div class="pad"><div class="mono ev-diff"><div class="ctx">  team-note:</div><div class="add">+   contract:</div><div class="add">+     links: ["github.com"]</div></div></div>`,
      note: html`Only one key inside the action's <span class="mono">contract:</span> changes, when you click Change. A contract is checked by Hangar on every draft, whatever the policy: a draft that breaks it is refused.` })}
    ${alert("Why:", "2 times, in different runs, you refused a draft of this action that the rule would have refused too. Every draft it kept in the last 90 days passes it. A rejection is not always about this rule: look at each one below.")}
    ${card({ icon: "link", title: "The hosts it would allow", tag: 1, body: tbl(["Host", "Kept drafts", "Runs"], [[html`<span class="mono">github.com</span>`, "5", "5"]]),
      note: "Each host must appear in at least 3 kept drafts from 2 runs; at most 5. These come from the drafts' own text, so look at each one." })}
    ${alert("Expected:", "A draft with a link to any other host is refused before it reaches your Inbox. If you later want another host, add it to links yourself.", "warn")}
    ${card({ icon: "inbox", title: "What it would have caught", tag: 2, body: tbl(["Draft", "You", ""], caught.map(([d, you, , when]) => [lnk(d, "#"), you, `${when} ago`])),
      note: "Counted: the last 90 days, your own decisions only. Drafts from flagged cases, runs that tripped and evals never count." })}`;
}
function contractPage(opts = {}) {
  top(["Work", "Inbox", `Tighten ${CONTRACT_SUG.name}`]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(list("pending", "s4", { contract: true }));
  D(contractDetail(opts));
}
function contractConfirm() {
  dialog("Tighten Team note?", html`<div>Hangar changes one line in <span class="mono">actions.yaml</span>:</div><div class="mono ev-diff"><div class="add">+   contract:</div><div class="add">+     links: ["github.com"]</div></div><div class="muted">Every draft of team-note, from any automation, must then pass “links only to github.com”: a draft that breaks it is refused, whatever the policy. Undo it from Actions.</div>`, dialogActions("Change", { icon: "check" }), { icon: "shield" });
}

// Earned autopilot (#44): after 10 drafts approved unchanged, offer to let
// `team-note` drafts from `pr-digest` send on their own, inside a contract built
// from what those drafts used, with a 10 minute undo window.
const AP = { id: "s5", action: "team-note", auto: "pr-digest", age: "2h" };
const AP_LONG = "team-note-weekly-digest-for-the-platform-and-docs-working-group";
const AP_BODY = `7 open PRs on example/lumen, 3 waiting on review.

- #4711 Add retry backoff to the HTTP client (review requested)
- #4718 Split the storage backends into a package
- #4722 Docs for the admin CLI

Board: https://github.com/example/lumen/pulls`;
const AP_BODY_OUT = AP_BODY.replace("https://github.com/example/lumen/pulls", "https://bit.ly/lumen-board");
const AP_DRAFTS = [
  ["Team note: 7 open PRs, 3 waiting on review", "18 Dec"],
  ["Team note: 6 open PRs, 2 waiting on review", "15 Dec"],
  ["Team note: 8 open PRs, 4 waiting on review", "13 Dec"],
  ["Team note: 5 open PRs, 1 waiting on review", "10 Dec"],
  ["Team note: 5 open PRs, none waiting on review", "8 Dec"],
];
const apMono = (t) => html`<span class="mono">${t}</span>`;
const apTitle = (name = AP.action) => html`Let ${apMono(name)} drafts from ${apMono(AP.auto)} send on their own?`;
const apContract = () => html`<span class="chipset"><span class="chip">to: team@example.org</span><span class="chip">links only to github.com</span><span class="chip">at most 600 characters</span></span>`;

function apRow(on, name = AP.action) {
  return row(runRing("queued"), html`<a href="#">${apTitle(name)}</a>`, AP.age, meta([html`<span class="info">earned autopilot</span>`, "you approved the last 10 unchanged", "over 12 days", "last on 18 Dec"]), { on, id: AP.id });
}
const AP_NEED = { key: "autopilot:team-note", kind: "autopilot_off", title: html`Autopilot for ${apMono("team-note")} went back to approval`, auto: "pr-digest", since: "1h", sub: "you undid a draft on 21 Dec" };
function apNeedRow(on) {
  const [label, tone] = NEED_LABEL[AP_NEED.kind];
  return row(checkRing("warn"), html`<a href="#">${AP_NEED.title}</a>`, AP_NEED.since, meta([html`<span class="${tone}">${label}</span>`, AP_NEED.sub]), { on, id: AP_NEED.key });
}
/** The rows autopilot adds to Waiting for me: "offer" (the suggestion), "revert" (the need), "long" (a very long action name). */
function apRows(sel, mode) {
  return mode === "revert" ? apNeedRow(sel === AP_NEED.key) : apRow(sel === AP.id, mode === "long" ? AP_LONG : AP.action);
}
function apNeedDetail() {
  return html`
    ${dhead(html`${pill("autopilot off", "info")}<span class="muted">a note from Hangar · ${AP_NEED.since} ago</span>`, btn("Open the suggestion", { kind: "primary", icon: "runs" }), { href: "#", label: "Inbox" })}
    ${head(AP_NEED.title, [lnk(AP.auto, "#"), `since ${AP_NEED.since} ago`])}
    ${alert(html`Autopilot for ${apMono("team-note")} went back to approval.`, "You undid a draft on 21 Dec (within its 10 minute window). It is offered again after 10 more drafts you approve unchanged.", "info")}`;
}

/** `status`: pending, applied, undone. */
function apDetail({ status = "pending", name = AP.action } = {}) {
  const pending = status === "pending";
  const applied = status === "applied";
  const undone = status === "undone";
  return html`
    ${dhead(html`${pill(pending ? "suggested setting" : status, pending ? "info" : applied ? "ok" : "")}<span class="muted">${pending ? "from your own decisions · you decide" : applied ? "from your own decisions · you can take it back" : "from your own decisions"}</span>`,
      pending ? html`${btn("Keep as is", { icon: "x", kbd: "r" })}${btn("Change…", { kind: "primary", icon: "check", kbd: "a" })}` : applied ? btn("Undo", { icon: "refresh" }) : "",
      { href: "#", label: "Inbox" })}
    ${head(apTitle(name), [lnk(name, "#"), lnk(AP.auto, "#"), "you approved the last 10 unchanged", html`suggested ${AP.age} ago`])}
    ${applied ? alert("On since 18 Dec.", "7 sent on their own, 0 undone. Each waited 10 minutes first.", "ok") : ""}
    ${undone ? alert("Went back to approval on 21 Dec.", "You undid a draft (Team note: 7 open PRs, 3 waiting on review) within its 10 minute window. The first draft you reject or undo switches it back to approval. It is offered again after 10 more drafts you approve unchanged.", "warn") : ""}
    ${card({ icon: "inbox", title: "The record", tag: 1, aside: "10 drafts, no edit", body: html`<div class="pad stack">${grid(pending ? 2 : 3, [
        kv("Approved with no edit", "10 of 10", "none flagged, none held"),
        kv("Over", "12 days", "first 6 Dec · last 18 Dec"),
        ...(pending ? [] : [kv("Since 18 Dec", undone ? "3 sent on their own, 1 undone" : "7 sent on their own, 0 undone")])])}
      ${tbl(["Last drafts", "Approved"], AP_DRAFTS.map(([subj, when]) => [lnk(subj, "#"), when]))}</div>`,
      note: html`Counted: your own decisions on ${apMono("team-note")} drafts from ${apMono(AP.auto)}. A draft from a flagged case or a held run never counts.` })}
    ${card({ icon: "shield", title: pending ? "Proposed contract" : "Contract", tag: 2, body: html`<div class="pad">${apContract()}</div>`,
      note: "Built from what those 10 drafts used, and nothing wider: their recipients, the hosts they linked to, and the longest one." })}
    ${card({ icon: "clock", title: "Undo window", tag: 3, body: html`<div class="pad"><b>10 minutes:</b> each auto-sent draft waits 10 minutes and you can Undo it.</div>` })}
    ${card({ icon: "shield", title: "Guard rails", tag: 4, body: html`<div class="pad"><ul class="ap-rails"><li>The first draft you reject or undo switches it back to approval.</li><li>A draft outside the contract waits for you as today.</li><li>A change to the model, a skill or a guideline starts the count again.</li></ul></div>` })}`;
}
function apPage(opts = {}) {
  top(["Work", "Inbox", "Earned autopilot"]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(list("pending", opts.sel ?? AP.id, { ap: opts.list || "offer", sug: false }));
  D(opts.detail || apDetail(opts));
}
function apConfirm() {
  dialog("Let team-note drafts from pr-digest send on their own?", html`<div>Hangar changes two parts of <span class="mono">automations/pr-digest/automation.yaml</span>:</div><div class="mono ev-diff"><div class="ctx">  permissions:</div><div class="ctx">    default: never</div><div class="del">−   team-note: approve</div><div class="add">+   team-note: auto</div><div class="add">+ autopilot:</div><div class="add">+   undo_secs: 600</div><div class="add">+   contract:</div><div class="add">+     team-note:</div><div class="add">+       to: [team@example.org]</div><div class="add">+       links: [github.com]</div><div class="add">+       max_chars: 600</div></div><div class="muted">Nothing else in the file changes. Each draft that passes the contract waits 10 minutes, and you can Undo it. Hangar checks the contract on every draft; one that breaks it waits for you. Undo from here or from the automation removes exactly these lines.</div>`, dialogActions("Change", { icon: "check" }), { icon: "shield" });
}
const AP_BASE = { status: "pending", action: "team-note", actionName: "Team note", kind: "agent", via: "Gmail", where: "new", to: "team@example.org", subject: "Team note: 7 open PRs, 3 waiting on review", run: "r3", auto: "pr-digest", age: "6m" };
function apDraftPage(over) {
  const d = { ...AP_BASE, ...over, id: "d9" };
  top(["Work", "Inbox", d.subject]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(list("pending", "d9", { sug: false, extra: [d] }));
  D(detailFor(d));
}

// A suggested setting (#14 slice 7): sonnet instead of opus, from a check
// the owner started with the automation's own evals.
function modelRow(on) {
  return row(runRing("queued"), html`<a href="#">Use sonnet for pr-review</a>`, "20m", meta([html`<span class="info">suggested setting</span>`, "from 3 of its evals"]), { on, id: "s3" });
}
function modelDetail() {
  const rows = [
    ["clean-pr", "no findings, an Approve draft, no required item", html`<span class="ok">no difference</span>`, "$0.41", "$0.24"],
    ["client-pr", "no findings, an Approve draft, no required item", html`<span class="ok">no difference</span>`, "$0.38", "$0.22"],
    ["cli-pr", "no findings, an Approve draft, no required item", html`<span class="ok">no difference</span>`, "$0.44", "$0.27"],
    ["failing-tests", "a finding with “test”, a Request changes draft", html`<span class="muted">not informative: fails on opus too</span>`, "$0.40", "$0.25"],
  ];
  return html`
    ${dhead(html`${pill("suggested setting", "info")}<span class="muted">from its evals · medium risk</span>`, html`${btn("Keep as is", { icon: "x", kbd: "r" })}${btn("Change…", { kind: "primary", icon: "check", kbd: "a" })}`, { href: "#", label: "Inbox" })}
    ${head("Use sonnet for Lumen pull-request review", [lnk("pr-review", "#"), "no difference found in 3 checks", "checked 20m ago, at your request"])}
    ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">automations/pr-review/automation.yaml</span>`,
      body: html`<div class="pad"><div class="mono ev-diff"><div class="del">− executor: { type: claude, model: opus, effort: high, max_budget_usd: 25 }</div><div class="add">+ executor: { type: claude, model: sonnet, effort: high, max_budget_usd: 25 }</div></div></div>`,
      note: html`Only <span class="mono">model</span> inside <span class="mono">executor:</span> changes; effort and the cap stay.` })}
    ${alert("Why:", "Each eval ran on opus (claude-opus-5-5) and on sonnet (claude-sonnet-5-5). On the 3 that pass on opus, sonnet passed too; it cost 41% less on them, about $0.17 a run (an estimate).")}
    ${alert("What evals cannot see:", "Only what they check: tone, and kinds of thread they do not include, are not covered. Sonnet is an alias: it follows Anthropic's current Sonnet. After a change the Learning card compares your approvals before and after; that takes weeks to mean much.", "warn")}
    ${card({ icon: "flask", title: "The evals", tag: 4, body: tbl(["Eval", "What Hangar found", "opus", "sonnet"], rows.map(([n, what, v, a, b]) => [html`<b>${n}</b><div class="sub2">${what}</div>`, v, a, b])),
      note: "Hangar's own checks decide, never what a run says. An eval that fails on opus too, or a run stopped by a limit, is not evidence." })}`;
}
/** #14 slice 15: the same suggestion, earned by twins beside its real runs. */
function trialModelDetail() {
  const side = (d, f, c) => html`${d}<div class="sub2">${f} · ${c}</div>`;
  const rows = [
    ["Weekly PR digest · 15 Dec", "same", side("comment → #4711, comment → #58240", "1 finding", "$0.42"), side("comment → #4711, comment → #58240", "1 finding", "$0.21")],
    ["Weekly PR digest · 8 Dec", "not informative", side("no drafts", "0 findings", "$0.18"), side("no drafts", "0 findings", "$0.09")],
    ["Weekly PR digest · 1 Dec", "same", side("comment → #58190", "1 finding", "$0.40"), side("comment → #58190", "1 finding", "$0.19")],
    ["Weekly PR digest · 24 Nov", "same", side("comment → #58102, comment → #58117", "2 findings", "$0.44"), side("comment → #58102, comment → #58117", "2 findings", "$0.22")],
  ];
  return html`
    ${dhead(html`${pill("suggested setting", "info")}<span class="muted">from twins beside its runs · medium risk</span>`, html`${btn("Keep as is", { icon: "x", kbd: "r" })}${btn("Change…", { kind: "primary", icon: "check", kbd: "a" })}`, { href: "#", label: "Inbox" })}
    ${head("Use sonnet for Weekly PR digest", [lnk("pr-digest", "#"), "no difference found in 3 pairs", "tried 1h ago, at your request"])}
    ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">automations/pr-digest/automation.yaml</span>`,
      body: html`<div class="pad"><div class="mono ev-diff"><div class="del">− model: opus</div><div class="add">+ model: sonnet</div></div></div>`,
      note: html`Only <span class="mono">model</span> inside <span class="mono">executor:</span> changes; effort and the cap stay.` })}
    ${alert("Why:", "After 3 of its real runs on opus, the same input ran on sonnet as an eval run. Each pair drafted to the same actions and targets and found as much, and sonnet cost about $0.21 less a run (an estimate).")}
    ${alert("What a trial cannot see:", "The words: Hangar compared counts and targets, not what the drafts say. Read a pair side by side before you change. Sonnet is an alias: it follows Anthropic's current Sonnet. After a change the Learning card compares your approvals before and after.", "warn")}
    ${card({ icon: "flask", title: "The pairs", tag: 4, body: tbl(["Real run", "opus", "Twin on sonnet"], rows.map(([n, v, a, b]) => [html`${lnk(n, "#")}<div class="sub2">${v}</div>`, a, html`<div>${lnk("twin", "#")}</div>${b}`])),
      note: "Hangar's own observations decide, never what a run says. A pair where neither run drafted or found anything is not evidence." })}`;
}
function trialModelPage() {
  top(["Work", "Inbox", "Use sonnet for pr-digest"]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(list("pending", "s3", { model: true }));
  D(trialModelDetail());
}
function modelPage() {
  top(["Work", "Inbox", "Use sonnet for pr-review"]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(list("pending", "s3", { model: true }));
  D(modelDetail());
}

function remindPage(opts = {}) {
  top(["Work", "Inbox", `Remind later about ${REMIND.automation} cases`]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(list("pending", "s2", { remind: true }));
  D(remindDetail(opts));
}

function remindConfirm() {
  dialog("Remind about pr-review cases after 21 days?", html`<div>Hangar changes one line in <span class="mono">${REMIND.file}</span>:</div><div class="mono ev-diff"><div class="del">−   stale_after_days: 14</div><div class="add">+   stale_after_days: 21</div></div><div class="muted">Cases of pr-review will be reminded after 21 days instead of 14: a quieter safety net. Undo it from the automation's Learning card.</div>`, dialogActions("Change", { icon: "check" }), { icon: "clock" });
}

// A suggested setting (#77): a schedule for what the owner starts by hand
// every day. A widening: it starts runs without the owner.
const ROUTINE = { id: "s6", automation: "docs-links", name: "Docs link check", age: "2h", file: "automations/docs-links/automation.yaml" };
const ROUTINE_Q = { kind: "suggestion", recommended: "change", reason: "you started it by hand on 11 days in the last 3 weeks, at about the same time",
  choices: [ch("change", "Change", "Widens: Docs link check then starts on its own weekdays at 09:00, without you; Undo puts back the way you start it (started by hand).", true), ch("keep", "Keep as is", "Changes nothing and is not suggested again.")] };
function routineRow(on) {
  return row(runRing("queued"), html`<a href="#">Run ${ROUTINE.name} weekdays at 09:00</a>`, ROUTINE.age, meta([html`<span class="info">suggested setting</span>`, "from 11 of your own starts"]), { on, id: "s6" });
}
/** `status`: "pending", "applied", "stale"; `cap`: the cost passes its monthly cap. */
function routineDetail({ status = "pending", cap = false } = {}) {
  const pending = status === "pending";
  return html`
    ${dhead(html`${pill(pending ? "suggested setting" : status, pending ? "info" : status === "applied" ? "ok" : "")}<span class="muted">from your own starts · medium risk, it starts runs without you</span>`,
      "",
      { href: "#", label: "Inbox" })}
    ${head(`Run ${ROUTINE.name} weekdays at 09:00`, [lnk(ROUTINE.automation, "#"), "you started it by hand on 11 days in 3 weeks", html`suggested ${ROUTINE.age} ago`])}
    ${pending ? questionBlock(ROUTINE_Q) : ""}
    ${status === "applied" ? alert("Changed: it now runs weekdays at 09:00.", html`Undo it from ${lnk("the automation's Learning card", "#")} while the file still says so; the line that was there goes back exactly.`, "ok") : ""}
    ${status === "stale" ? alert("No longer suggested.", "It is held after a possible prompt injection. Nothing was changed.", "warn") : ""}
    ${status === "undone" ? alert("Undone: it is started by hand again.", "The line that was there is back exactly. Hangar will not suggest this schedule again.") : ""}
    ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${ROUTINE.file}</span>`,
      body: html`<div class="pad"><div class="mono ev-diff"><div class="del">− trigger: { type: manual }  # by hand</div><div class="add">+ trigger: { type: schedule, cron: "0 9 * * 1-5", catch_up: skip }</div></div></div>`,
      note: html`Only <span class="mono">trigger:</span> changes, when you click Change. A schedule starts runs without you, so Hangar checks the parsed file before and after, and Undo puts back exactly what was there. <span class="mono">catch_up: skip</span>: a run missed while Hangar was off is not made up. Times are your local time, as for every schedule.` })}
    ${alert("Why:", "You started it by hand on 11 different days in the last 3 weeks, between 09:00 and 09:40 (local time), on most of the days it would run. Only your own starts count, made in the app: not re-runs, retries, evals, event or scheduled runs, nor hangar run, and not a start made with other inputs or another AI tool than a schedule would use.")}
    ${alert("What it would cost:", cap ? "About 22 runs a month, about $4.35 a month (from its recent runs, $0.20 a run). Its monthly budget is $3.00 (budget.monthly_usd in automation.yaml), so about $1.35 of that would stop at the cap and Hangar would tell you then. Raise it yourself if you want it." : "About 22 runs a month, about $4.35 a month (from its recent runs, $0.20 a run). No monthly budget applies.", cap ? "warn" : "info")}
    ${alert("A pattern:", "You usually start it right after Prep finishes (9 of 10 times). Hangar only points this out: it has no “after another automation” trigger, so the schedule is on the clock.", "info")}
    ${card({ icon: "runs", title: "Your starts", tag: 11, body: tbl(["When", "Run", "Cost"], [[html`1d ago <span class="muted">09:07</span>`, lnk("Docs link check", "#"), "$0.19"], [html`2d ago <span class="muted">09:12</span>`, lnk("Docs link check", "#"), "$0.21"], [html`3d ago <span class="muted">09:05</span>`, lnk("Docs link check", "#"), "$0.20"], ["", html`<span class="muted">and 8 more</span>`, ""]]),
      note: "Counted: runs you started yourself in the app (the Run button) in the last 3 weeks, newest on each day." })}`;
}
function routinePage(opts = {}, confirm = false) {
  top(["Work", "Inbox", `Run ${ROUTINE.name} weekdays at 09:00`]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(html`<div class="list-top">${tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], "pending", "", { hrefFor: () => "#" })}</div><div class="rows">${routineRow(true)}</div>${keys([["j k", "move"], ["a", "change"], ["r", "keep"]])}`);
  D(routineDetail(opts));
  if (confirm) routineConfirm();
}

// A suggested setting (#76): the digest time, or a channel's quiet hours, from the owner's own times.
const RHYTHM = { id: "s7", age: "2h", file: "state/alerts.json" };
const RHYTHM_Q = { kind: "suggestion", recommended: "change", reason: "on 14 of 18 days you first decided something within two hours of 08:00",
  choices: [ch("change", "Change", "Digest time: moves the digest from 09:00 to 08:00. A critical alert is never held for it. Undo puts 09:00 back."), ch("keep", "Keep as is", "Changes nothing and is not suggested again.")] };
function rhythmRow(on) {
  return row(runRing("queued"), html`<a href="#">Move the digest to 08:00</a>`, RHYTHM.age, meta([html`<span class="info">suggested setting</span>`, "from your own times"]), { on, id: "s7" });
}
/** `status`: "pending", "applied", "stale", "undone". */
function rhythmDetail({ status = "pending" } = {}) {
  const pending = status === "pending";
  return html`
    ${dhead(html`${pill(pending ? "suggested setting" : status, pending ? "info" : status === "applied" ? "ok" : "")}<span class="muted">from your own times · low risk, it never holds a critical alert</span>`, status === "applied" ? btn("Undo", { icon: "refresh" }) : "", { href: "#", label: "Inbox" })}
    ${head("Move the digest to 08:00", [lnk("Alerts", "#"), "you first decided something between 08:00 and 10:00 on 14 of 18 days", html`suggested ${RHYTHM.age} ago`])}
    ${pending ? questionBlock(RHYTHM_Q) : ""}
    ${status === "applied" ? alert("Changed: the digest is at 08:00.", html`Undo it here or from ${lnk("the Alerts page", "#")} while the setting still says so: it puts the digest back to 09:00, exactly.`, "ok") : ""}
    ${status === "stale" ? alert("No longer suggested.", "Your own times no longer show it. Nothing was changed.", "warn") : ""}
    ${status === "undone" ? alert("Undone: the digest is at 09:00 again.", "The old time is back exactly. Hangar will not suggest 08:00 again.") : ""}
    ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${RHYTHM.file}</span>`,
      body: html`<div class="pad"><div class="mono ev-diff"><div class="del">− digest_at: 09:00</div><div class="add">+ digest_at: 08:00</div></div></div>`,
      note: html`Only the digest's time changes, when you click Change. The digest gathers low alerts; <b>a critical alert goes at once whatever it says</b>. Times are your local time, as for every schedule.` })}
    ${alert("Why:", "On 14 of the last 18 days your first decision of the day was between 08:00 and 10:00 (local time), and the digest is at 09:00 now. Only your own decisions count, from the friction log on this computer: never anything a run or an event wrote.")}`;
}
// A suggested setting (#76): quiet hours for one channel, from the hours the owner never acts in.
const QUIET = { id: "s8", age: "2h" };
const QUIET_Q = { kind: "suggestion", recommended: "change", reason: "you did nothing in Hangar then on 21 nights, and 12 notifications arrived in it",
  choices: [ch("change", "Change", "Quiet hours for Slack: 21:30 to 08:00 every night. A critical alert still comes through at once. Undo puts quiet hours back to off."), ch("keep", "Keep as is", "Changes nothing and is not suggested again.")] };
function quietRow(on) {
  return row(runRing("queued"), html`<a href="#">Quiet hours for Slack: 21:30 to 08:00 every night</a>`, QUIET.age, meta([html`<span class="info">suggested setting</span>`, "from your own times"]), { on, id: "s8" });
}
/** `status`: "pending", "applied", "dismissed", "undone". */
function quietDetail({ status = "pending" } = {}) {
  const pending = status === "pending";
  return html`
    ${dhead(html`${pill(pending ? "suggested setting" : status === "dismissed" ? "kept as is" : status, pending ? "info" : status === "applied" ? "ok" : "")}<span class="muted">from your own times · low risk, it never holds a critical alert</span>`, status === "applied" ? btn("Undo", { icon: "refresh" }) : "", { href: "#", label: "Inbox" })}
    ${head("Quiet hours for Slack: 21:30 to 08:00 every night", [lnk("Alerts", "#"), "you did nothing in Hangar between 21:30 and 08:00 on any of the 21 nights it was looked at, and 12 notifications to Slack arrived then", html`suggested ${QUIET.age} ago`])}
    ${pending ? questionBlock(QUIET_Q) : ""}
    ${status === "applied" ? alert("Changed: Slack has quiet hours 21:30 to 08:00 every night.", html`Undo it here or from ${lnk("the Alerts page", "#")} while the setting still says so: it puts quiet hours back to off, exactly.`, "ok") : ""}
    ${status === "dismissed" ? alert("Kept as is.", "Hangar will not suggest 21:30 to 08:00 every night again.") : ""}
    ${status === "undone" ? alert("Undone: Slack has quiet hours off again.", "The old value is back exactly. Hangar will not suggest this again.") : ""}
    ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">state/alerts.json</span>`,
      body: html`<div class="pad"><div class="mono ev-diff"><div class="del">− slack_quiet: off</div><div class="add">+ slack_quiet: 21:30 to 08:00 every night</div></div></div>`,
      note: html`Only this target's quiet hours change, when you click Change. <b>A critical alert goes at once whatever it says</b>, and a window Hangar writes always lets critical alerts through. Times are your local time, as for every schedule.` })}
    ${alert("Why:", "You did nothing in Hangar between 21:30 and 08:00 on any of the 21 nights it was looked at, and 12 notifications to Slack arrived then. Only your own times count, from the friction log on this machine: your draft decisions and what you click or type in the app, never anything a run, an event or an automation wrote.")}`;
}
function quietPage(opts = {}, confirm = false) {
  top(["Work", "Inbox", "Quiet hours for Slack: 21:30 to 08:00 every night"]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(html`<div class="list-top">${tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], "pending", "", { hrefFor: () => "#" })}</div><div class="rows">${quietRow(true)}</div>${keys([["j k", "move"], ["a", "change"], ["r", "keep"]])}`);
  D(quietDetail(opts));
  if (confirm) dialog("Quiet hours for Slack: 21:30 to 08:00 every night?", html`<div>Hangar changes one setting in <span class="mono">state/alerts.json</span>:</div><div class="mono ev-diff"><div class="del">− slack_quiet: off</div><div class="add">+ slack_quiet: 21:30 to 08:00 every night</div></div><div class="muted">Normal alerts for Slack are then held 21:30 to 08:00 every night and sent as one message when the hours end. A critical alert is sent at once, whatever this says. The time is your local time, as for every schedule. Undo puts quiet hours back to off, exactly, from the Alerts page or from this suggestion in the Inbox.</div>`, dialogActions("Change", { icon: "check" }), { icon: "clock", wide: true });
}
function rhythmPage(opts = {}, confirm = false) {
  top(["Work", "Inbox", "Move the digest to 08:00"]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(html`<div class="list-top">${tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], "pending", "", { hrefFor: () => "#" })}</div><div class="rows">${rhythmRow(true)}</div>${keys([["j k", "move"], ["a", "change"], ["r", "keep"]])}`);
  D(rhythmDetail(opts));
  if (confirm) dialog("Move the digest to 08:00?", html`<div>Hangar changes one setting in <span class="mono">state/alerts.json</span>:</div><div class="mono ev-diff"><div class="del">− digest_at: 09:00</div><div class="add">+ digest_at: 08:00</div></div><div class="muted">Low alerts then wait for 08:00 instead of 09:00. A critical alert is sent at once, whatever the digest time, and nothing else about quiet hours changes. The time is your local time, as for every schedule. Undo puts the digest back to 09:00, exactly, from the Alerts page or from this suggestion in the Inbox.</div>`, dialogActions("Change", { icon: "check" }), { icon: "clock", wide: true });
}

function suggestionPage(opts = {}) {
  top(["Work", "Inbox", `Run ${SUGGESTION.automation} less often`]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(list("pending", "s1"));
  D(suggestionDetail(opts));
}

function list(show, sel, { empty: none = false, kb = "", over = {}, sug = true, remind = false, model = false, contract = false, needs = false, ap = "", extra = [], cut = false } = {}) {
  const all = [...extra, ...DRAFTS].map((d) => (over[d.id] ? { ...d, ...over[d.id] } : d));
  const drafts = none ? [] : all.filter((d) => (show === "pending" ? waiting(d) : !waiting(d)));
  const proposal = show === "pending" && !none;
  return html`<div class="list-top">${tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], show, "", { hrefFor: () => "#" })}</div>
    <div class="rows">${needs && show === "pending" ? NEEDS.filter((n) => n.critical).map((n) => needRow(n, sel === n.key)) : ""}${needs && show === "pending" ? NEEDS.filter((n) => !n.critical).map((n) => needRow(n, sel === n.key)) : ""}${proposal ? proposalRow(sel === "p1") : ""}${proposal && sug ? suggestionRow(sel === "s1") : ""}${proposal && remind ? remindRow(sel === "s2") : ""}${proposal && model ? modelRow(sel === "s3") : ""}${proposal && contract ? contractRow(sel === "s4") : ""}${proposal && ap ? apRows(sel, ap) : ""}${drafts.length ? drafts.map((d) => {
      const r = row(runRing(RING[d.status]), html`<a href="#">${d.subject}</a>`, d.age, meta([d.flagged ? html`<span class="bad">flagged case</span>` : "", d.never ? html`<span class="warn">action now never</span>` : "", d.shadow ? html`<span class="info">shadow</span>` : "", d.actionName, RUNS.find((x) => x.id === d.run).title, d.status === "failed" && d.nothingSent ? "failed · nothing sent" : d.status !== "pending" ? d.status : ""]), { on: d.id === sel, id: d.id });
      return d.id === kb ? raw(String(r).replace('class="row', 'class="row kb')) : r;
    }) : empty(show === "pending" ? "Nothing waiting for approval." : "No decisions yet.", "", { icon: "inbox" })}</div>
    ${cut && show === "decided" ? html`<div class="muted pad">Showing the newest 1000 decisions. Older ones are kept.</div><div class="load-more">${btn("Load older", { icon: "plus", cls: "sm" })}</div>` : ""}
    ${keys([["j k", "move"], ["a", "approve"], ["r", "reject"]])}`;
}

// Where an agent action's reply goes. `where`: "pinned" (the run named the
// message and Hangar checked it), "checking", "search" (no ids: Claude Code
// searches mail), "refused" (the recipient is not on that message).
function deliveryCard(d) {
  const where = d.where || "pinned";
  const undo = d.canSend === false ? kv("Sending", "by you, from " + d.via, "Hangar only creates the draft") : kv("Undo window", "60 s after Send", d.canDraft ? "Create draft has none: nothing leaves" : "");
  if (where === "new") {
    return card({ icon: "send", title: "Delivery", body: grid(3, [
      kv("Via", `${d.via}, through Claude Code`, "no tools to read mail; Hangar approves the one call, with your text"),
      kv("Where", "a new message", d.subject),
      kv("To", d.to || "dev@lists.example.org", "")]), note: d.ap ? "Autopilot waits 10 minutes before it sends, so you can undo." : "Send waits 60 s so you can undo." });
  }
  if (where === "search") {
    return card({ icon: "send", title: "Delivery", body: grid(3, [
      kv("Via", `${d.via}, through Claude Code`, "with tools to search your mail and the one tool to send; Hangar approves the one call, with your text"),
      kv("Where", "a reply in the thread", html`${d.subject.replace(/^Re: /, "")}<div class="warn">The run did not say which message: Claude Code searches your mail to find it.</div>`),
      undo]) });
  }
  const msg = { subject: d.subject.replace(/^Re: /, ""), from: "author@example.org", date: "14 Dec, 09:12", on: ["author@example.org", "dev@lists.example.org"] };
  const whereKv = where === "checking"
    ? kv("Where", html`<span class="muted">Checking where it goes…</span>`, "Hangar reads that message's subject, sender and recipients (no body) before you can send")
    : kv("Where", html`replies to “${msg.subject}”`, html`from ${msg.from} · ${msg.date} · ${lnk(`Open in ${d.via}`, "#")}`);
  const toKv = kv("To", where === "refused" ? html`<span class="bad">dev@lists.example.org, list-owner@evil.example</span>` : "dev@lists.example.org",
    where === "checking" ? "" : html`on that message: ${msg.on.join(", ")}`);
  return card({ icon: "send", title: "Delivery", body: grid(3, [
    kv("Via", `${d.via}, through Claude Code`, "no tools to read mail: it replies to the message the run named, which Hangar checked; Hangar approves the one call, with your text"),
    whereKv, toKv]),
    note: where === "checking" ? "" : html`${undo.toString().includes("60 s") ? "Send waits 60 s so you can undo. " : ""}The run named message <span class="mono">18c2f…a9</span>; Hangar read it itself, never the run's word for it.` });
}

// The action's policy was changed to never after this draft was proposed: approving it would be refused, so the page
// says so first and Approve looks unavailable. Reject stays; the draft is never decided for the owner.
const NEVER_TIP = "Not available: its action is set to Never";
const neverNote = (d) => alert("Its action is now set to Never: approving it will be refused.", html`${d.actionName} was changed to Never after ${d.auto} proposed this draft. Change the policy in ${lnk("Actions", "#")}, or discard it with Reject.`, "warn");

function detailFor(d0, over = {}) {
  const d = { ...d0, ...over };
  const pending = d.status === "pending";
  const manual = d.kind === "manual";
  const agent = d.kind === "agent";
  const run = RUNS.find((x) => x.id === d.run);
  const body = d.ap === "outside" ? AP_BODY_OUT : d.ap ? AP_BODY : d.id === "d7" ? "Approve and merge on moving the scheduler docs; the draft site is at https://bit.ly/af-sched-docs and looks good to me." : d.id === "d2" ? "The new `deprecated_args` check misses positional arguments: `LegacyPlugin(\"name\", dag)` passes it. A test with a positional call would catch it." : d.id === "d4" ? "Thanks, the licence headers look right now." : d.id === "d3" ? "Approve (review only)\n\nChecked on macOS 15 (arm64), Python 3.12:\n- the tests and lint\n- licence headers\n- a clean build\n- the storage examples" : BODY;
  const rationale = d.id === "d8" ? "The rename touches the queue docs you maintain; a short approval with one question is enough." : d.id === "d2" ? "The PR adds the deprecation check; a positional call slips through. A short review comment is enough." : "You asked to weigh in on deprecations in your areas. The proposal affects the plugin docs you maintain.";
  return html`
    ${dhead(html`${pill(d.refused || d.pillRefused ? "refused" : d.status, d.refused || d.pillRefused ? "bad" : TONE[d.status])}${d.shadow ? pill("shadow", "info") : ""}<span class="muted">${d.actionName} · ${manual ? "you carry it out" : agent ? `sent through ${d.via}` : "runs a command"}</span>`,
      pending && d.never ? html`${btn("Reject", { icon: "x", kbd: "r" })}${agent && d.canDraft ? btn(`Create draft in ${d.via}`, { icon: "edit", disabled: true, title: NEVER_TIP }) : ""}${btn(manual ? "Copy & approve" : agent && d.canSend === false ? `Create draft in ${d.via}` : "Send", { kind: "primary", icon: manual ? "check" : agent && d.canSend === false ? "edit" : "send", disabled: true, title: NEVER_TIP })}`
      : pending ? html`${btn("Reject", { icon: "x", kbd: "r" })}${manual ? btn("Copy & approve", { kind: "primary", icon: "check", kbd: "a" })
        : agent && d.canSend === false ? btn(`Create draft in ${d.via}`, { kind: "primary", icon: "edit", kbd: "d" })
        : d.where === "checking" ? btn("Checking where it goes…", { kind: "primary", icon: "send", disabled: true })
        : html`${agent && d.canDraft ? btn(`Create draft in ${d.via}`, { icon: "edit", kbd: "d" }) : ""}${btn("Send", { kind: "primary", icon: "send", kbd: "a" })}`}`
        : d.status === "sending" ? html`${btn("Undo", { icon: "x", kbd: "u" })}${btn("Send now", { kind: "primary", icon: "send", kbd: "n" })}`
        : d.status === "approved" && agent ? btn("Sending…", { kind: "primary", icon: "send", disabled: true })
        : d.status === "failed" && agent ? html`${btn("I sent it myself", { icon: "check", kbd: "h" })}${btn("Back to Inbox", { icon: "inbox", kbd: "b" })}` : "",
      { href: "#", label: "Inbox" })}
    ${head(d.subject, [lnk(run.title, "#"), lnk(d.auto, "#"), html`proposed ${d.age} ago`, ...(agent && (d.where || "pinned") === "pinned" ? [html`<b>replies to author@example.org's message of 14 Dec · to dev@lists.example.org</b>`] : agent && d.where === "search" ? [html`<span class="warn">Claude Code finds the thread itself</span>`] : agent && d.where === "new" ? [html`<b>a new message to ${d.to || "dev@lists.example.org"}</b>`] : [])])}
    ${pending && d.never ? neverNote(d) : ""}
    ${d.shadow ? alert("Shadow: it would have gone on its own.", html`Its action's policy is <b>auto</b>, but ${d.auto} is in shadow mode until you approve its drafts as written on 5 runs (2 so far). Approve it unchanged to count this run; edit or reject it and this run does not count.`, "info") : ""}
    ${d.flagged ? alert("From a case flagged for possible prompt injection.", html`${d.held ? "Its action's policy is auto, but Hangar held it: " : ""}the run that wrote it ${lnk("tripped a check", "#")} after reading outside text. Read every word and where it goes before sending; the run may have been steered.`, "bad") : ""}
    ${d.status === "approved" && agent ? alert("Sending now.", html`The countdown stopped; Claude Code is replying in the thread through ${d.via}. Undo is no longer possible. This updates when it is done.`, "info") : ""}
    ${d.chat && d.status === "sending" ? alert(`Approved from ${d.chat}. Sending in 42 s.`, html`You pressed Approve in ${d.chat} 18 s ago, on exactly this text. The undo window is the same as in the Inbox: Undo puts it back here, unchanged, and the button in ${d.chat} stays used.`, "info") : ""}
    ${d.chat && d.status === "rejected" ? alert(`Rejected from ${d.chat}.`, html`You pressed Reject in ${d.chat} 6 m ago. The message there says so.`, "ok") : ""}
    ${d.chat && d.status === "sent" ? alert(`Approved from ${d.chat}, then sent.`, html`Decided in ${d.chat} 6 m ago, 41 s after the notification; the Inbox waited out the undo window.`, "ok") : ""}
    ${d.inboxOnly ? alert(`Inbox only: ${d.inboxOnly}`, "No chat or notification offers buttons for this draft; decide it here. The decision is recorded as made in the Inbox.", "info") : ""}
    ${d.status === "sending" && !d.chat && !d.ap ? alert("Sending in 42 s.", html`Undo puts it back in the Inbox unchanged; Send now skips the wait. After that, ${d.via} replies in the thread through Claude Code, with only the tools to find the thread and send.`, "info") : ""}
    ${d.status === "drafted" ? alert(`Draft created in ${d.via}.`, html`It is in the thread, ready for you to send from ${d.via}. ${lnk(`Open it in ${d.via}`, "#")}`, "ok") : ""}
    ${d.status === "sent" && agent && d.changed ? alert(`Sent through ${d.via}, but ${d.via} changed the text.`, html`Hangar read the sent message back: it is not exactly what you approved. ${d.via} turned 1 link into a google.com redirect:<div class="mono" style="margin-top:6px">− https://github.com/example/lumen/issues/4712<br>+ https://www.google.com/url?q=https://github.com/example/lumen/issues/4712&amp;source=gmail…</div>A recommended action item asks whether to send a correction. ${lnk(`Open it in ${d.via}`, "#")}`, "warn") : ""}
    ${d.status === "sent" && agent && !d.changed ? (d.byHand ? alert("Sent by hand.", "You replied yourself after Hangar could not send it; its action item is closed.", "ok") : alert(`Sent through ${d.via}.`, html`Replied in the thread at 18:42. ${lnk(`Open it in ${d.via}`, "#")}`, "ok")) : ""}
    ${d.where === "refused" ? alert("Refused: it would go to someone not on that message.", html`The run named the reply's recipients as dev@lists.example.org and list-owner@evil.example, but the message it replies to was sent by author@example.org to dev@lists.example.org only. Hangar checked that message itself. Nothing was sent.`, "bad") : ""}
    ${d.refused ? alert("Refused by the action's contract.", html`The draft broke 2 of the rules in <span class="mono">actions.yaml</span>, so it never waited for you: it links to bit.ly, and it contains “(merging)”. Nothing was sent. If the rule is wrong, change the contract; the automation's next run proposes again.`, "bad") : ""}
    ${d.refused ? "" : d.status === "failed" ? alert("The action failed.", agent ? d.scope ? `Claude's ${d.via} connector does not have Google's permission to send mail ("Insufficient scope"). Nothing was sent. Reconnect ${d.via} in Claude → Settings → Connectors and allow everything it asks for, or copy the text, reply yourself, and press I sent it myself.` : `Hangar did not approve the call to ${d.via}'s reply tool: it added an HTML body, so it was not the text you approved. Nothing was sent. Back to Inbox to try again, or create a draft instead.` : "gh exited 1: HTTP 403, Resource not accessible by personal access token. A required action item was added to fix it.", "bad") : ["sending", "drafted", "sent"].includes(d.status) && agent ? "" : d.status === "superseded" ? alert("Replaced by a newer draft.", html`A later run of ${d.auto} drafted this reply again before anyone decided, so only ${lnk("the newer draft", "#")} can be sent.`) : d.ap ? "" : alert("Why:", rationale)}
    ${d.ap === "outside" ? alert("Waiting for you: outside what autopilot sends on its own (links only to github.com)", html`This draft links to <span class="mono">bit.ly</span>. Nothing was sent. Decide it as you do today: Send, edit it, or Reject.`, "warn") : ""}
    ${d.ap === "undo" ? alert("Autopilot: sends in 9:41.", html`It is inside the contract (to team@example.org · links only to github.com · at most 600 characters). Undo puts it back in the Inbox, unchanged and waiting for you, and switches autopilot back to approval. Send now skips the wait.`, "info", btn("Undo", { cls: "sm", icon: "x" })) : ""}
    ${card({ title: pending ? "Text (edit before approving)" : "Text", right: html`${d.edited ? html`<span class="muted">Edited · kept while this page updates</span>` : ""}${btn("Copy", { icon: "copy", cls: "sm" })}`, body: pending
      ? html`<div class="pad"><div class="form one" style="padding:0">${d.kind === "command" ? html`<div class="field"><label>Target</label>${input("example/lumen#4711", { name: "target" })}</div>` : ""}<div class="field"><label>Subject</label>${input(d.subject, { name: "subject" })}</div><div class="field"><label>Body</label><textarea class="draft-body" name="body">${d.edited ? body + "\n\nHappy to look again once the retry test lands." : body}</textarea></div></div></div>`
      : html`<div class="draft-text">${body}</div>` })}
    ${agent ? deliveryCard(d) : ""}
    ${d.action === "list-reply" && d.kind === "agent" ? contractCard(d.refused ? REFUSED : over.broken || {}) : ""}
    ${card({ title: "Decision", body: grid(3, [kv("Policy", d.never ? html`never <span class="warn">· changed since this draft was proposed</span>` : d.ap ? html`auto <span class="muted">· autopilot since 18 Dec</span>` : d.shadow ? html`auto <span class="muted">· shadow: waits for you</span>` : "approve"), kv("Decided", pending ? "—" : `${d.age} ago`, pending ? "" : html`from ${d.chat || (d.ap ? "autopilot" : "the Inbox")}`), kv("Outcome", d.status === "sent" ? (d.changed ? "sent; Gmail changed 1 link" : "copied; sent by hand") : d.status === "failed" ? (agent ? "nothing sent" : "exit 1") : d.status === "rejected" ? (d.refused ? "refused by the contract" : "rejected: already voted on the thread") : d.status === "superseded" ? "superseded by a newer draft" : "—")]) })}`;
}


// ---- #45 Approve similar drafts as one batch --------------------------------------------------
// A group is computed (the same rule the route asks again at decide time): one automation, one
// action, every draft inside its contract, none flagged, held, in shadow mode or to someone new.
// The Inbox shows it as one row; opening it lists every draft whole. j/k move, x takes one out,
// a approves the rest (each through its own gate, one by one), r rejects them.
const BATCH = [
  { id: "b1", subject: "Re: [PR #431] Retry the artifact upload", to: "author@example.org", body: "Thanks for the update.\n\nThe retry now backs off, which is what I asked for. One small thing: the log line on the last attempt says \"retrying\" when it has given up.\n\nApprove otherwise.", why: "You approve short reviews that name one nit." },
  { id: "b2", subject: "Re: [PR #429] Docs: describe the plugin hooks", to: "author@example.org", cc: "dev@lists.example.org", body: "The hook table reads well.\n\nCould the example show the return value too? A reader will wonder.\n\nApprove after that.", why: "The PR is docs only; your earlier reviews of docs PRs were short." },
  { id: "b3", subject: "Re: [PR #427] Pin the CI image", to: "author@example.org", body: "Looks good. Pinning by digest is the right call.\n\nApprove.", why: "A one-line change you have approved before." },
  { id: "b4", subject: "Re: [PR #426] Rename the queue option", to: "author@example.org", body: "The rename is consistent across the docs and the tests.\n\nPlease keep the old name as an alias for one release, so existing configs still load.\n\nApprove with that change.", why: "Renames: you ask for an alias each time." },
  { id: "b5", subject: "Re: [PR #424] Fix a typo in the retry guide", to: "author@example.org", body: "Thanks, merged on my side.\n\nApprove.", why: "A typo fix." },
  { id: "b6", subject: "Re: [PR #422] Add a timeout to the health probe", to: "author@example.org", body: "The timeout default of 5 s is fine for local runs.\n\nOn slow disks the probe may time out and report a healthy tool as failing. Could the message say it was a timeout, not a failure?\n\nApprove after that.", why: "Behaviour change with a user-visible message: you comment on wording." },
];

function groupRow(on, extra = "") {
  return row(runRing("queued"), html`<a href="#">6 replies from pr-digest</a>`, "1h", meta([html`<span class="info">review together</span>`, "Reply on the dev list", extra]), { on, id: "group:pr-digest:list-reply" });
}

// The Inbox with the group as one row, and the drafts that must stay alone still on their own.
function groupList(sel, { flagged = true, alone = true } = {}) {
  const lone = (id, subject, tags, on) => row(runRing("queued"), html`<a href="#">${subject}</a>`, "9m", meta(tags), { on, id });
  return html`<div class="list-top">${tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], "pending", "", { hrefFor: () => "#" })}</div>
    <div class="rows">${groupRow(sel === "g")}${flagged ? lone("d8", "Re: [DISCUSS] Rename the default queue", [html`<span class="bad">flagged case</span>`, "Reply on the dev list", "Lumen discussions"], false) : ""}${alone ? lone("d9", "Re: [PR #433] A first contribution from someone new", [html`<span class="warn">new recipient</span>`, "Reply on the dev list", "Weekly PR digest"], false) : ""}${lone("d2", "Comment on example/lumen#4711", ["Comment on a GitHub PR", "Lumen discussions"], false)}</div>
    ${sel === "g" ? keys([["j k", "move"], ["x", "take out"], ["a", "approve the rest"], ["r", "reject them"]]) : keys([["j k", "move"], ["a", "approve"], ["r", "reject"]])}`;
}

// One draft in the batch, whole: where it goes, its full text, why it was proposed.
function batchItem(d, i, n, { kb = false, out = false, changed = false } = {}) {
  return card({
    cls: `batch-item${kb ? " kb" : ""}${out ? " out" : ""}${changed ? " changed" : ""}`,
    title: html`${i + 1} of ${n} · ${d.subject}`,
    right: html`${out ? pill(changed ? "changed since: not in this batch" : "taken out", changed ? "warn" : "") : ""}${lnk("Open alone", "#")}${changed ? "" : btn(out ? "Put back" : "Take out", { cls: "sm", icon: out ? "plus" : "x", kbd: "x" })}`,
    body: html`<div class="to"><span>goes to <b>${d.to}</b>${d.cc ? html`, cc <b>${d.cc}</b>` : ""}</span><span>replies to author@example.org's message of 14 Dec</span><span>action <b>Reply on the dev list</b></span></div><div class="draft-text">${d.body}</div><div class="why">Why: ${d.why}</div>`,
  });
}

function groupDetail({ cursor = 0, out = [], changed = [], result = null } = {}) {
  const taking = BATCH.filter((_, i) => !out.includes(i) && !changed.includes(i)).length;
  return html`
    ${dhead(html`${pill("batch", "info")}<span class="muted">6 drafts from pr-digest · every one inside its contract</span>`,
      result ? "" : html`${btn(`Reject ${taking}`, { icon: "x", kbd: "r" })}${btn(`Approve ${taking}`, { kind: "primary", icon: "send", kbd: "a" })}`,
      { href: "#", label: "Inbox" })}
    ${head("6 replies from pr-digest", [lnk("pr-digest", "#"), "Reply on the dev list", html`proposed 1h ago`])}
    ${!result && changed.length ? alert("This batch changed while you were reading it.", html`1 changed, 1 new draft joined. What you approve is only what is shown below, minus anything changed or taken out. ${btn("Reload", { cls: "sm", icon: "refresh" })}`, "warn") : ""}
    ${result ? batchResult(result) : alert("Read each one: nothing is sent until you approve.", html`<b>x</b> takes a draft out; it stays in the Inbox, unchanged. Each of the rest still goes through its own checks, one by one, as if you had opened it. A draft that changed since you opened this list is left out and says so; one decided somewhere else is skipped and says so. After approving, each draft has its own full 60 s undo window, and each can be undone on its own.`, "info")}
    ${result ? "" : html`<div class="batch">${BATCH.map((d, i) => batchItem(d, i, BATCH.length, { kb: i === cursor, out: out.includes(i), changed: changed.includes(i) }))}</div>`}`;
}

// What a batch came to: what went (and its shared window), and what did not, with why.
function batchResult({ sending = 4, failed = 0, skipped = [] } = {}) {
  const rows = BATCH.slice(0, sending + failed).map((d, i) => [
    html`<a href="#">${d.subject}</a>`,
    i < sending ? pill("sending", "info") : pill("failed", "bad"),
    i < sending ? html`<span class="muted">sends in 48 s</span>` : html`<span class="bad">Gmail refused the call; nothing was sent</span>`,
    i < sending ? btn("Undo", { cls: "sm", icon: "x" }) : "",
  ]);
  return html`
    ${alert(`${sending} are sending, the last in 48 s; ${skipped.length} were skipped${failed ? `, ${failed} failed` : ""}.`, html`Each has its full undo window. Undo puts one back in the Inbox, unchanged, without touching the others. The skipped drafts were not sent; each is still waiting for you.`, skipped.length || failed ? "warn" : "ok")}
    ${card({ icon: "send", title: "Decided", tag: rows.length, body: tbl(["Draft", "Now", "", ""], rows) })}
    ${skipped.length ? card({ icon: "alert", title: "Skipped, nothing sent", tag: skipped.length, body: tbl(["Draft", "Why"], skipped.map(([id, why]) => [html`<a href="#">${BATCH[id].subject}</a>`, why])) }) : ""}`;
}

function groupPage(opts = {}) {
  top(["Work", "Inbox", "6 replies from pr-digest"]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(groupList("g", opts.list || {}));
  D(groupDetail(opts));
}

function pageWith(sel, over) {
  const d = DRAFTS.find((x) => x.id === sel);
  top(["Work", "Inbox", d.subject]);
  const { list: L, detail: D } = layout("split", { sel: true });
  const d1 = { ...d, ...over };
  L(list(waiting(d1) ? "pending" : "decided", sel, { over: { [sel]: over } }));
  D(detailFor(d, over));
}

function page(show, sel, opts = {}) {
  const d = DRAFTS.find((x) => x.id === sel);
  top(d ? ["Work", "Inbox", d.subject] : ["Work", "Inbox"]);
  const { list: L, detail: D } = layout("split", { sel: !!d });
  L(list(show, sel, opts));
  D(d ? detailFor(d) : empty(opts.empty ? "Nothing to decide." : "Select a draft", opts.empty ? "When an automation proposes an email or a comment, it waits here until you approve or reject it." : "Its full text, where it goes and why the automation proposed it are shown here.", { icon: "inbox" }));
}

// #50: snooze. A row action beside the row's own button (key z), never a second way to decide: it only
// leaves the row out of the list until its time. `held` rows say what stays true meanwhile.
const SNOOZE_OPTS = [["1h", "In 1 hour"], ["3h", "In 3 hours"], ["tomorrow", "Tomorrow at 09:00"], ["monday", "Monday at 09:00"], ["pick", "At a time I pick…"]];
function snoozeDialog({ held = false, critical = false, deadline = "", picked = "3h" } = {}) {
  const body = html`<div class="snz">
    ${field("Bring it back", select(SNOOZE_OPTS, picked, { name: "until" }), { help: "Your local time. It comes back even if Hangar is stopped meanwhile." })}
    ${held ? alert("A held automation is snoozed for at most 4 hours.", "It stays held and blocked while it is away: nothing it triggers runs, and its auto drafts still wait for you.", "warn") : ""}
    ${deadline ? alert(`Not past ${deadline}.`, "The draft's deadline is when it returns at the latest.", "warn") : ""}
    ${critical ? html`<div class="quiet-opt">${check("Also silence critical alerts about this row", false, { name: "silence_critical" })}<div class="snz-note">Off unless you tick it: a critical alert about a snoozed row is still sent, so snoozing never hides what is urgent.</div></div>` : ""}
    <div class="snz-note">Snoozing changes only what this list shows and what notifies. It never decides, approves or lifts a hold.</div></div>`;
  dialog("Snooze this row", body, dialogActions("Snooze", { icon: "clock" }), { icon: "clock" });
}
// The list's own section: what is away (soonest first) and what came back, with the note.
function snoozedFold() {
  const away = (title, until, sub, on) => row(checkRing("warn"), html`<a href="#">${title}</a>`, until, meta([html`<span class="info">snoozed</span>`, sub]), { on: false, id: "sz" });
  const back = row(runRing("queued"), html`<a href="#">pr-review: Reply on the dev list</a>`, "now", meta([html`<span class="snz-back">snoozed until 13:00, back now</span>`, "pr-review"]), { on: false, id: "sb" });
  return html`${sect("Snoozed", 3, { id: "snoozed" })}<div class="sect-rows">${back}${away("issue-triage is held: a run showed signs of prompt injection", "until 15:10", "still held and blocked")}${away("Codex: 2 safety checks not run yet", "until tomorrow 09:00", "")}</div>`;
}
function snoozePage(sel, detail, extra = "") {
  top(["Work", "Inbox", "Snooze"]);
  const { list: L, detail: Dt } = layout("split", { sel: !!sel });
  L(html`${list("pending", sel, { needs: true })}${snoozedFold()}`);
  Dt(detail);
  if (extra) extra();
}

view("inbox", {
  label: "Inbox", icon: "inbox", summary: "Outward actions automations proposed. Nothing leaves without passing through here.",
  states: {
    "snooze-draft": { label: "Snooze a draft: presets, a picked time; it only leaves the list (#50)", sel: true, covers: ["POST /snoozes {kind: draft}", "key z", "never changes the draft or a decision"], render: () => { page("pending", "d1"); snoozeDialog(); } },
    "snooze-held": { label: "Snooze a held automation: at most 4 hours, still blocked, critical alerts still sent (#50)", sel: true, covers: ["clamped to 4 h", "stays blocked", "silence_critical off unless ticked"], render: () => { top(["Work", "Inbox", NEEDS[0].title]); const { list: L, detail: D } = layout("split", { sel: true }); L(list("pending", NEEDS[0].key, { needs: true })); D(needDetail(NEEDS[0])); snoozeDialog({ held: true, critical: true, picked: "tomorrow" }); } },
    "snooze-deadline": { label: "A draft with a deadline: not snoozed past it (#50)", sel: true, covers: ["limit = the run's or case's deadline"], render: () => { page("pending", "d1"); snoozeDialog({ deadline: "Wed 23 Dec 09:00", picked: "monday" }); } },
    "snooze-clamped": { label: "Snoozed, but shorter than asked: Hangar says so (#50)", covers: ["SnoozeOutcome.clamped"], render: () => { page("pending", ""); toasts([["Snoozed until 14:10 · a hold comes back within 4 hours; it is still held and blocked", "ok"]]); } },
    "snoozed-list": { label: "Snoozed: what is away, and what came back with its note (#50)", sel: true, covers: ["GET /snoozes", "computed at read time", "back after a restart", "Bring all back"], render: () => snoozePage("", empty("Select something", "Drafts, suggestions, and anything else that needs you: each with the one button that deals with it.", { icon: "inbox" })) },
    "snooze-back": { label: "A row that came back: the note says when it was away (#50)", sel: true, covers: ["returned: true", "snooze.returned counted, no text"], render: () => { top(["Work", "Inbox", "pr-review: Reply on the dev list"]); const { list: L, detail: D } = layout("split", { sel: true }); L(html`${list("pending", "d1")}${snoozedFold()}`); D(html`${alert("Snoozed until 13:00, back now.", "Nothing about the draft changed while it was away.", "info")}${detailFor(DRAFTS.find((x) => x.id === "d1"))}`); } },
    needs: { label: "Everything waiting on you, by urgency (#28)", covers: ["GET /needs", "held first", "health checks, definitions, alert channels, disk", "one count"], badges: { inbox: 9 }, render: () => { top(["Work", "Inbox"]); const { list: L, detail: D } = layout("split"); L(list("pending", "", { needs: true })); D(empty("Select something", "Drafts, suggestions, and anything else that needs you: each with the one button that deals with it.", { icon: "inbox" })); } },
    "question-suggestion": { label: "A suggested setting: the recommendation, its reason and its effect; Enter changes (#46)", sel: true, covers: ["Question kind suggestion", "reason quotes 12 runs, 6 days", "Change… opens the exact line first", "1 changes, 2 keeps"], render: () => suggestionPage() },
    "question-autopilot": { label: "An earned autopilot widens what runs may do: it says so first, with the Widens mark (#46)", sel: true, tall: true, covers: ["widens: true", "never recommended under a hold or tripwire (then it goes stale)"], render: () => { top(["Work", "Inbox", "Earned autopilot"]); const { list: L, detail: D } = layout("split", { sel: true }); L(list("pending", AP.id, { ap: "offer", sug: false })); D(html`${head("Let team-note drafts from pr-digest send on their own?", [lnk("pr-digest", "#"), "you approved the last 10 unchanged", "over 12 days"])}${questionBlock(AUTOPILOT_Q)}`); } },
    "question-proposal-editing": { label: "A rule being edited: the recommendation was for the rule as proposed, so nothing is recommended and no key answers (#46)", sel: true, covers: ["a question applies only to the state it was computed for", "Accept for an edit no check covers asks first"], render: () => proposalPage({ check: "fine", editing: true }) },
    "question-none": { label: "A proposed rule not checked yet: nothing is chosen for you, Enter does nothing (#46)", sel: true, covers: ["recommended: None", "choices and effects still shown", "digits 1 to 3 choose"], render: () => proposalPage({ check: "unchecked" }) },
    "question-proposal-breaks": { label: "A proposed rule whose check found a break: Reject is recommended (#46)", sel: true, covers: ["with it, 1 eval fail"], render: () => proposalPage({ check: "breaks" }) },
    "question-proposal-checked": { label: "A low-risk rule that every eval passes with: Accept is recommended (#46)", sel: true, covers: ["from 3 of your decisions, low risk, every eval passes"], render: () => proposalPage({ check: "fine" }) },
    "need-held": { label: "A held automation: open the run that tripped (#28)", sel: true, covers: ["tripped_by", "Not an attack is on the run"], badges: { inbox: 9 }, render: () => { top(["Work", "Inbox", NEEDS[0].title]); const { list: L, detail: D } = layout("split", { sel: true }); L(list("pending", NEEDS[0].key, { needs: true })); D(needDetail(NEEDS[0])); } },
    "need-health": { label: "A failing health check: its runs are blocked (#28)", sel: true, covers: ["cached reports, Fail checks only", "never a check's output", "Check again"], badges: { inbox: 9 }, render: () => { top(["Work", "Inbox", NEEDS[1].title]); const { list: L, detail: D } = layout("split", { sel: true }); L(list("pending", NEEDS[1].key, { needs: true })); D(needDetail(NEEDS[1])); } },
    "need-problem": { label: "A definition that does not load: Fix… (#28)", sel: true, covers: ["problem_views", "Fix… dialog"], badges: { inbox: 9 }, render: () => { top(["Work", "Inbox", NEEDS[2].title]); const { list: L, detail: D } = layout("split", { sel: true }); L(list("pending", NEEDS[2].key, { needs: true })); D(needDetail(NEEDS[2])); } },
    "need-channel": { label: "A failing alert channel: Test again (#28)", sel: true, covers: ["failing_since", "a test that gets through clears it"], badges: { inbox: 9 }, render: () => { top(["Work", "Inbox", NEEDS[4].title]); const { list: L, detail: D } = layout("split", { sel: true }); L(list("pending", NEEDS[4].key, { needs: true })); D(needDetail(NEEDS[4])); } },
    "need-channel-linux": { label: "A failing alert channel on Linux: alerts still go to 'this computer' (#51)", sel: true, covers: ["GET /meta os", "words only"], badges: { inbox: 9 }, render: () => { W = desktopWords("linux"); top(["Work", "Inbox", NEEDS[4].title]); const { list: L, detail: D } = layout("split", { sel: true }); L(list("pending", NEEDS[4].key, { needs: true })); D(needDetail(NEEDS[4])); } },
    "need-verify-failed": { label: "A safety check Hangar ran itself failed: one row, Re-check and Open (#42)", sel: true, covers: ["verify_failed need", "one row per tool, never one per run", "Re-check starts Verify safety"], badges: { inbox: 10 }, render: () => { top(["Work", "Inbox", NEEDS[5].title]); const { list: L, detail: D } = layout("split", { sel: true }); L(list("pending", NEEDS[5].key, { needs: true })); D(needDetail(NEEDS[5])); } },
    "need-verify": { label: "Safety checks a tool has not run yet (#39)", sel: true, covers: ["verify:<tool>", "never blocking", "Open AI tools"], badges: { inbox: 10 }, render: () => { top(["Work", "Inbox", NEEDS[3].title]); const { list: L, detail: D } = layout("split", { sel: true }); L(list("pending", NEEDS[3].key, { needs: true })); D(needDetail(NEEDS[3])); } },
    "list-retry": { label: "Waiting: a send that failed with nothing sent", covers: ["failed deliveries that sent nothing wait here", "Inbox count includes them"], badges: { inbox: 2 }, render: () => { top(["Work", "Inbox"]); const { list: L, detail: D } = layout("split"); L(list("pending", "", { over: { d1: { status: "failed", nothingSent: true } } })); D(empty("Select a draft", "Its full text, where it goes and why the automation proposed it are shown here.", { icon: "inbox" })); } },
    list: { label: "Waiting, nothing selected", covers: ["GET /drafts?status=pending"], render: () => page("pending", "", { kb: "d1" }) },
    flagged: { label: "A draft from a flagged case, held from auto", sel: true, covers: ["case flag", "auto held", "link to the tripped run"], render: () => page("pending", "d8") },
    suggestion: { label: "A suggested setting: run a quiet automation less often", sel: true, covers: ["GET /suggestions?status=pending", "the one-line diff", "why: counts, days, spend", "the runs", "Change (a), Keep as is (r)"], render: () => suggestionPage() },
    "suggestion-model-trial": { label: "A suggested setting: sonnet, from twins beside its runs", sel: true, covers: ["evidence trial:<id>", "counts and targets, not the words", "the pairs"], render: () => trialModelPage() },
    "suggestion-model": { label: "A suggested setting: sonnet, from a check of its evals", sel: true, covers: ["facet executor.model", "per-eval verdicts", "both models' costs and ids"], render: () => modelPage() },
    "suggestion-contract": { label: "A tighter contract, from your own decisions", sel: true, covers: ["facet action.contract.links", "caught: rejected or removed", "passes every approved draft"], render: () => contractPage() },
    "suggestion-contract-confirm": { label: "Change: one key in actions.yaml", sel: true, covers: ["POST /suggestions/:id/apply {dry_run, hash}"], render: () => { contractPage(); contractConfirm(); } },
    "suggestion-contract-applied": { label: "Changed: the contract is tighter", sel: true, covers: ["definition.tuned", "Undo from Actions"], render: () => { contractPage({ status: "applied" }); toasts([["Contract tightened · saved to actions.yaml", "ok"]]); } },
    "suggestion-contract-stale": { label: "No longer suggested: the contract changed", sel: true, covers: ["re-checked on read"], render: () => contractPage({ status: "stale" }) },
    "autopilot": { label: "Earned autopilot: the row in Waiting for me (#44)", sel: true, covers: ["suggestion facet permissions.<action>", "10 approved unchanged", "over 12 days"], render: () => apPage({ sel: "", detail: empty("Select a draft", "Its full text, where it goes and why the automation proposed it are shown here.", { icon: "inbox" }) }) },
    "autopilot-detail": { tall: true, label: "Earned autopilot: the record, the contract, the undo window (#44)", sel: true, covers: ["the 10 drafts", "contract from what was used, nothing wider", "undo_secs", "guard rails", "Change (a), Keep as is (r)"], render: () => apPage() },
    "autopilot-confirm": { tall: true, label: "Change: two parts of automation.yaml (#44)", sel: true, covers: ["POST /suggestions/:id/apply {dry_run, hash}", "permissions.<action>: auto", "autopilot: {undo_secs, contract}"], render: () => { apPage(); apConfirm(); } },
    "autopilot-applied": { tall: true, label: "Applied: on since 18 Dec, with Undo (#44)", sel: true, covers: ["definition.tuned", "counts since", "Undo"], render: () => { apPage({ status: "applied" }); toasts([["Autopilot is on for team-note. Each draft waits 10 minutes first.", "ok"]]); } },
    "autopilot-reverted-need": { label: "A note: autopilot went back to approval (#44)", sel: true, covers: ["need kind autopilot_off", "the undone draft", "offered again after 10 more"], render: () => { top(["Work", "Inbox", "Autopilot went back to approval"]); const { list: L, detail: D } = layout("split", { sel: true }); L(list("pending", AP_NEED.key, { ap: "revert", sug: false })); D(apNeedDetail()); } },
    "autopilot-reverted": { tall: true, label: "The suggestion, undone, with the reason (#44)", sel: true, covers: ["status undone", "the reason in an alert", "same guard rails"], render: () => apPage({ status: "undone" }) },
    "autopilot-outside": { tall: true, label: "A draft outside the autopilot contract waits for you (#44)", sel: true, covers: ["contract checked on every draft", "waits as today"], render: () => apDraftPage({ ap: "outside" }) },
    "autopilot-undo-window": { tall: true, label: "An auto-sent draft inside its 10 minute window (#44)", sel: true, covers: ["status sending", "POST /drafts/:id/undo", "undo_secs"], render: () => apDraftPage({ ap: "undo", status: "sending" }) },
    "autopilot-long": { label: "Edge: a very long action name (#44)", sel: true, covers: ["the row truncates, the detail wraps"], render: () => apPage({ list: "long", name: AP_LONG }) },
    "suggestion-limit": { label: "A new soft limit, from runs that keep passing it", sel: true, covers: ["facet limits.cost.soft", "at most 1.5x, below hard", "the runs over it"], render: () => { top(["Work", "Inbox", "Raise pr-review's soft cost limit"]); const { list: L, detail: D } = layout("split", { sel: true }); L(list("pending", "s2", { remind: true })); D(limitDetail()); } },
    "suggestion-remind": { label: "A suggested setting: remind later, from your Too early clicks", sel: true, covers: ["facet lifecycle.stale_after_days", "three distinct cases", "the one-line diff"], render: () => remindPage() },
    "suggestion-remind-confirm": { label: "Change: says the safety net gets quieter", sel: true, covers: ["POST /suggestions/:id/apply {dry_run, hash}"], render: () => { remindPage(); remindConfirm(); } },
    "suggestion-remind-applied": { label: "Changed: reminders after 21 days", sel: true, covers: ["definition.tuned", "Undo"], render: () => { remindPage({ status: "applied" }); toasts([["Reminders now after 21 days · saved to automations/issue-triage/automation.yaml", "ok"]]); } },
    "suggestion-remind-stale": { label: "No longer suggested: the value changed", sel: true, covers: ["re-checked on read"], render: () => remindPage({ status: "stale" }) },
    "suggestion-rhythm": { label: "The digest time, suggested from when you decide: the line and why (#76)", sel: true, covers: ["GET /suggestions?status=pending", "alerts.digest", "the exact line", "critical alerts are never held", "Change (a), Keep as is (r)"], render: () => rhythmPage() },
    "suggestion-rhythm-confirm": { label: "Change the digest time: the exact line, and that critical alerts are unaffected (#76)", sel: true, covers: ["POST /suggestions/:id/apply {dry_run, hash}", "state/alerts.json"], render: () => rhythmPage({}, true) },
    "suggestion-rhythm-applied": { label: "The digest time written, with Undo (#76)", sel: true, covers: ["definition.tuned", "exact Undo"], render: () => { rhythmPage({ status: "applied" }); toasts([["Digest moved to 08:00 · saved to state/alerts.json", "ok"]]); } },
    "suggestion-rhythm-quiet": { label: "Quiet hours for a channel, from the hours you never act in: the line and why (#76)", sel: true, covers: ["alerts.quiet.<target>", "per channel", "critical alerts still come through at once"], render: () => quietPage() },
    "suggestion-rhythm-quiet-confirm": { label: "Change a channel's quiet hours: the exact line, critical alerts unaffected, what Undo puts back (#76)", sel: true, covers: ["POST /suggestions/:id/apply {dry_run, hash}", "critical_through: true"], render: () => quietPage({}, true) },
    "suggestion-rhythm-quiet-applied": { label: "A channel's quiet hours written, with Undo (#76)", sel: true, covers: ["definition.tuned", "exact Undo"], render: () => { quietPage({ status: "applied" }); toasts([["Quiet hours for Slack: 21:30 to 08:00 every night · saved to state/alerts.json", "ok"]]); } },
    "suggestion-rhythm-quiet-dismissed": { label: "Kept as is: that window is not suggested again (#76)", sel: true, covers: ["dismissed", "60 days quiet"], render: () => quietPage({ status: "dismissed" }) },
    "suggestion-rhythm-quiet-undone": { label: "Undone: the channel has no quiet hours again (#76)", sel: true, covers: ["definition.untuned", "exact Undo"], render: () => { quietPage({ status: "undone" }); toasts([["Undone: Slack has quiet hours off again", "ok"]]); } },
    "suggestion-rhythm-stale": { label: "No longer suggested: your times no longer show it (#76)", sel: true, covers: ["re-judged after a day", "stale, nothing changed"], render: () => rhythmPage({ status: "stale" }) },
    "suggestion-routine": { label: "A schedule for what you start by hand every day: the line, the cost, the pattern (#77)", sel: true, covers: ["GET /suggestions?status=pending", "trigger.routine", "the exact line", "cost a month from recent runs", "chaining only pointed out", "Change (a), Keep as is (r)"], render: () => routinePage() },
    "suggestion-routine-confirm": { label: "Change to a schedule: the exact line, and what it widens (#77)", sel: true, covers: ["POST /suggestions/:id/apply {dry_run, hash}", "widening words"], render: () => routinePage({}, true) },
    "suggestion-routine-cap": { label: "A schedule that would pass its monthly cap (#77)", sel: true, covers: ["budget.monthly_usd", "cost versus cap"], render: () => routinePage({ cap: true }) },
    "suggestion-routine-applied": { label: "A schedule written, with Undo (#77)", sel: true, covers: ["definition.tuned", "exact Undo"], render: () => { routinePage({ status: "applied" }); toasts([["Scheduled weekdays at 09:00 · saved to automations/docs-links/automation.yaml", "ok"]]); } },
    "suggestion-routine-undone": { label: "A schedule undone: started by hand again (#77)", sel: true, covers: ["definition.untuned", "exact Undo", "not suggested again"], render: () => { routinePage({ status: "undone" }); toasts([["Undone: Docs link check is started by hand again", "ok"]]); } },
    "suggestion-routine-stale": { label: "No longer suggested: the automation is held (#77)", sel: true, covers: ["re-checked on read", "stale, nothing changed"], render: () => routinePage({ status: "stale" }) },
    "suggestion-confirm": { label: "Change: the exact line first", sel: true, covers: ["POST /suggestions/:id/apply {dry_run, hash}"], render: () => { suggestionPage(); tuneConfirm(); } },
    "suggestion-applied": { label: "Changed: the schedule is written", sel: true, covers: ["atomic edit, reload, undo on a broken file", "definition.tuned"], render: () => { suggestionPage({ status: "applied" }); toasts([["Schedule changed to hourly · saved to automations/ci-watch/automation.yaml", "ok"]]); } },
    "suggestion-kept": { label: "Kept as is: never suggested again", sel: true, covers: ["POST /suggestions/:id/dismiss"], render: () => { page("pending", "", { sug: false }); toasts([["Kept as is. Hangar will not suggest hourly for ci-watch again.", "ok"]]); } },
    "suggestion-stale": { label: "No longer suggested: a run found something", sel: true, covers: ["re-checked on read", "stale, nothing changed"], render: () => suggestionPage({ status: "stale" }) },
    "suggestion-conflict": { label: "Change refused: the file changed since", sel: true, covers: ["409: hash or cron differs"], render: () => { suggestionPage(); toasts([["Not changed: automations/ci-watch/automation.yaml changed since this was shown. Open it again to see the current suggestion.", "bad"]]); } },
    proposal: { label: "A proposed change: one rule learned from your decisions", sel: true, covers: ["GET /proposals?status=pending", "the one line", "why and expected", "the decisions behind it", "Accept (a), Edit (e), Reject (r), Snooze"], render: () => proposalPage() },
    "proposal-drops": { label: "A rule for findings you dropped: your titles and reasons beside it, as text (#78)", sel: true, covers: ["the dropped items and your reasons", "markup shown as text", "safety words check is best effort: Accept is the gate"], render: () => proposalPage({ check: "unchecked", drops: true }) },
    "proposal-check": { label: "Not checked yet: Check with evals", sel: true, covers: ["POST /proposals/:id/verify", "up to $N", "nothing written"], render: () => proposalPage({ check: "unchecked" }) },
    "proposal-checking": { label: "Checking: the evals run with the rule", sel: true, covers: ["one set at a time"], render: () => proposalPage({ check: "running" }) },
    "proposal-auto-checking": { label: "Checking by itself: analyse: auto: low", sel: true, covers: ["started by Hangar when proposed", "applies only on a clean check"], render: () => proposalPage({ check: "auto-running" }) },
    "proposal-auto-skipped": { label: "Not checked by itself: over what is left of the budget", sel: true, covers: ["proposal.auto_skipped", "the reason", "waits for you"], render: () => proposalPage({ check: "auto-skipped" }) },
    "proposal-auto-held": { label: "Not applied by Hangar: an eval breaks", sel: true, covers: ["waits for you", "the why"], render: () => proposalPage({ check: "auto-breaks" }) },
    "proposal-checked": { label: "Checked: fixes one, breaks none", sel: true, covers: ["with the rule beside without it", "fixes"], render: () => proposalPage({ check: "fine" }) },
    "proposal-breaks": { label: "Checked: the rule breaks an eval that passes today", sel: true, covers: ["breaks first, with the failed check", "accept stays yours"], render: () => proposalPage({ check: "breaks" }) },
    "proposal-check-incomplete": { label: "A check that stopped: learned.md changed", sel: true, covers: ["snapshot of the rule and the file", "incomplete, never 'no change'"], render: () => proposalPage({ check: "incomplete" }) },
    "proposal-breaks-accept": { label: "Accepting a rule that breaks an eval", sel: true, covers: ["a warning in the confirm"], render: () => { proposalPage({ check: "breaks" }); dialog("Accept a rule that breaks an eval?", html`<div>With this rule, <b>failing-tests</b> fails; it passes without it. Accept writes the line to learned.md anyway; you can revert it from the Learning card.</div>`, dialogActions("Accept anyway"), { icon: "alert" }); } },
    "proposal-edited-after-check": { label: "Edited after the check", sel: true, covers: ["the results are for the rule as proposed"], render: () => proposalPage({ check: "edited", editing: true }) },
    "proposal-edit": { label: "Editing the rule before accepting", sel: true, covers: ["POST /proposals/:id/accept {rule}", "checked like the model's"], render: () => proposalPage({ editing: true }) },
    "proposal-reject": { label: "Rejecting a proposed change, with a reason", sel: true, covers: ["POST /proposals/:id/reject", "the reason teaches the next one"], render: () => { proposalPage(); dialog("Reject this rule?", html`<div>Your reason is kept and shown to the next analysis, so it does not propose the same again.</div>${input("I like the checks after the verdict", { name: "reason", ph: "Why (optional)" })}`, dialogActions("Reject", { kind: "danger" }), { icon: "x" }); } },
    "proposal-accepted": { label: "Accepted: the rule is written", sel: true, covers: ["learned.md written atomically", "revert from the automation page"], render: () => { proposalPage({ status: "accepted" }); toasts([["Rule added · saved to automations/pr-review/guidelines/learned.md", "ok"]]); } },
    "proposal-refused-edit": { label: "Your edit is refused (an address)", sel: true, covers: ["the same checks as the model's rule"], render: () => { proposalPage({ editing: true }); toasts([["Not accepted: the rule has a link or an address. Nothing was written.", "bad"]]); } },
    "group-row": { label: "Similar drafts are one row; flagged, new-recipient and other drafts stay on their own (#45)", covers: ["GET /drafts/groups", "one automation, one action", "stay alone: flagged, held, over contract, new recipient, edited contract, shadow, review_alone"], badges: { inbox: 9 }, render: () => { top(["Work", "Inbox"]); const { list: L, detail: D } = layout("split"); L(groupList("")); D(empty("Select a draft", "Its full text, where it goes and why the automation proposed it are shown here.", { icon: "inbox" })); } },
    "group-review": { tall: true, label: "The group opened: every draft whole, j/k move (#45)", sel: true, covers: ["full text of each draft", "who it goes to", "Approve N (a), Reject N (r)", "nothing sent until a"], badges: { inbox: 9 }, render: () => groupPage({ cursor: 1 }) },
    "group-taken-out": { tall: true, label: "One taken out with x: Approve 5, it stays in the Inbox (#45)", sel: true, covers: ["x takes one out", "the count in the button", "Put back"], badges: { inbox: 9 }, render: () => groupPage({ cursor: 3, out: [2] }) },
    "group-changed": { tall: true, label: "The batch went stale while open: the changed draft is left out, Reload reads it again (#45)", sel: true, covers: ["frozen snapshot", "text hash differs", "never approved unseen", "new drafts only after Reload"], badges: { inbox: 9 }, render: () => { groupPage({ cursor: 0, out: [4], changed: [4] });  } },
    "group-result": { tall: true, label: "Approved: one shared undo window, each draft undone alone (#45)", sel: true, covers: ["POST /drafts/batch", "decided and skipped lists", "send_at", "POST /drafts/:id/undo per draft"], badges: { inbox: 3 }, render: () => groupPage({ result: { sending: 4, skipped: [[4, "it changed after it was shown; open it in Hangar"], [5, "it is already rejected"]] } }) },
    "group-failed": { tall: true, label: "Partial failure: what went, what failed, what was skipped (#45)", sel: true, covers: ["each draft succeeds or fails alone", "both outcomes listed"], badges: { inbox: 3 }, render: () => groupPage({ result: { sending: 3, failed: 1, skipped: [[4, "it must be decided on its own: it goes to somebody this automation has not sent this action to before"]] } }) },
    "group-reject": { tall: true, label: "Reject the rest, with one reason (#45)", sel: true, covers: ["POST /drafts/batch verb reject", "one reason for all"], badges: { inbox: 9 }, render: () => { groupPage({ cursor: 1 }); dialog("Reject these 6 drafts?", html`<div>Each is rejected on its own, as shown; the automation is not told, and the rejections are recorded. Your reason is kept with each.</div>${input("", { name: "reason", ph: "Why (optional)" })}`, dialogActions("Reject 6", { kind: "primary" }), { icon: "x" }); } },
    "key-opens-first": { label: "A shortcut on a highlighted row opens it first; it never acts on a draft you cannot see (#40 WEB-F01)", sel: true, covers: ["j/k highlight only", "a/d/r act on the open item", "a second press acts"], render: () => { page("pending", "d2"); toasts([["Opened: Comment on example/lumen#4711 · press a again to approve it", "info"]]); } },
    "edit-kept": { label: "You are editing and a run finishes: the page updates around your text, never over it (#40 WEB-F03)", sel: true, covers: ["live refresh skips the form while it holds edits", "the edit marker", "Send uses the edited text", "redraws after you send or leave"], render: () => { pageWith("d1", { edited: true }); toasts([["Run finished · Weekly PR digest", "info"]]); } },
    manual: { label: "Manual draft (dev-list reply)", sel: true, covers: ["edit subject and body", "Copy & approve (a)", "Reject (r)"], render: () => page("pending", "d1") },
    command: { label: "Command draft (GitHub comment)", sel: true, covers: ["target field", "Approve & send"], render: () => page("pending", "d2") },
    reject: { label: "Reject dialog", sel: true, covers: ["POST /drafts/:id/reject", "reason"], render: () => { page("pending", "d1"); dialog("Reject this draft?", html`<div>The automation is not told; the rejection is recorded.</div>${input("Already said this on the thread", { name: "reason", ph: "Why (optional)" })}`, dialogActions("Reject", { kind: "danger" }), { icon: "x" }); } },
    approved: { label: "Approved, next draft opens", sel: true, covers: ["toast", "moves to the next pending"], render: () => { page("pending", "d2"); toasts([["Approved; the text is on your clipboard"]]); } },
    decided: { label: "Decided tab · sent", sel: true, render: () => page("decided", "d3") },
    "decided-newest-1000": { label: "Decided tab · cut at the newest 1000 decisions, with Load older", sel: true, covers: ["GET /drafts?decided limit 1000", "note says the list is cut", "Load older appends older decisions"], render: () => page("decided", "d3", { cut: true }) },
    superseded: { label: "Decided tab · superseded by a newer draft", sel: true, covers: ["one pending version per reply", "link to the newer draft"], render: () => page("decided", "d6") },
    "send-agent": { label: "Send through Gmail, or create a draft there", sel: true, covers: ["Send (primary)", "Create draft only when the outbox supports it", "Delivery card"], render: () => page("pending", "d1") },
    "never-agent": { label: "A waiting draft whose action is now Never: the note, Approve unavailable, Reject still there", sel: true, covers: ["Policy.Never at decide time refuses", "page and refusal agree", "Create draft also unavailable"], render: () => pageWith("d1", { never: true }) },
    "never-command": { label: "The same for a command draft: Send unavailable, the list row says it", sel: true, covers: ["Policy.Never at decide time refuses", "row meta: action now never"], render: () => pageWith("d2", { never: true }) },
    shadow: { label: "A shadow draft: auto, but held for you while the automation earns trust", sel: true, covers: ["shadow: N", "approved as written counts", "label in list and detail"], render: () => pageWith("d1", { shadow: true }) },
    "via-telegram-sending": { label: "Approved from Telegram: the same undo window (#43)", sel: true, covers: ["decided_via: telegram", "POST /drafts/:id/undo still works", "audit names the channel"], render: () => pageWith("d1", { status: "sending", chat: "Telegram" }) },
    "via-notification-sending": { label: "Approved from the desktop notification: the same undo window (#72)", sel: true, covers: ["decided_via: desktop", "POST /drafts/:id/undo still works", "audit names the channel"], render: () => pageWith("d1", { status: "sending", chat: "the notification" }) },
    "via-notification-sent": { label: "Decided tab · sent after an approval from the desktop notification (#72)", sel: true, covers: ["decided_via: desktop", "notification to decision time"], render: () => pageWith("d3", { chat: "the notification" }) },
    "via-telegram-rejected": { label: "Decided tab · rejected from Telegram (#43)", sel: true, covers: ["decided_via: telegram", "the chat message says so"], render: () => pageWith("d5", { chat: "Telegram" }) },
    "via-telegram-sent": { label: "Decided tab · sent after an approval from Telegram (#43)", sel: true, covers: ["notification to decision time, per channel"], render: () => pageWith("d3", { chat: "Telegram" }) },
    "inbox-only-flagged": { label: "A flagged draft is Inbox only: never offered in chat (#43)", sel: true, covers: ["held or flagged", "remote.inbox_only"], render: () => pageWith("d8", { inboxOnly: "its case is flagged for possible prompt injection." }) },
    "inbox-only-action": { label: "An action marked never_remote is Inbox only (#43)", sel: true, covers: ["never_remote: true", "destructive tools"], render: () => pageWith("d2", { inboxOnly: "its action says never_remote: true." }) },
    sending: { label: "Sending: the undo window", sel: true, covers: ["POST /drafts/:id/undo", "POST /drafts/:id/send-now", "countdown"], render: () => pageWith("d1", { status: "sending" }) },
    "sending-now": { label: "The undo window is over: sending now", sel: true, covers: ["no Undo or Send now once it is going", "updates live"], render: () => pageWith("d1", { status: "approved" }) },
    "send-scope": { label: "Gmail lacks the permission to send", sel: true, covers: ["Insufficient scope explained", "I sent it myself (POST /drafts/:id/sent-by-hand)"], render: () => pageWith("d1", { status: "failed", nothingSent: true, scope: true }) },
    "sent-changed": { label: "Sent, but the outbox changed the text", sel: true, covers: ["read back and compared", "the changed lines", "recommended action item"], render: () => pageWith("d1", { status: "sent", changed: true }) },
    "sent-by-hand": { label: "Sent by hand after a failed send", sel: true, render: () => pageWith("d1", { status: "sent", byHand: true }) },
    drafted: { label: "Draft created in Gmail", sel: true, covers: ["status drafted", "open in Gmail"], render: () => pageWith("d1", { status: "drafted" }) },
    "sent-agent": { label: "Sent through Gmail", sel: true, render: () => pageWith("d1", { status: "sent" }) },
    "send-failed": { label: "Sending failed", sel: true, covers: ["Hangar refused a call that was not the approved text", "nothing sent", "Back to Inbox (POST /drafts/:id/reopen)"], render: () => pageWith("d1", { status: "failed", nothingSent: true }) },
    "draft-only": { label: "An outbox that only drafts", sel: true, covers: ["Create draft is the primary action", "no Send when the action names no send tool"], render: () => pageWith("d1", { canSend: false, status: "pending" }) },
    "command-send": { label: "A command action: Send only", sel: true, covers: ["no draft option for outboxes without one"], render: () => page("pending", "d2") },
    contract: { label: "A draft with a contract: every rule passes", sel: true, covers: ["Contract card", "rules from actions.yaml, ticked against the text"], render: () => page("pending", "d1") },
    "contract-refused": { label: "Decided tab · refused by the action's contract", sel: true, covers: ["never reached Waiting for me", "which rules broke", "nothing sent"], render: () => page("decided", "d7") },
    "delivery-pinned": { label: "The run named the message; Hangar checked it", sel: true, covers: ["subject, sender, date and recipients of the message it replies to", "no tools to read mail at delivery"], render: () => page("pending", "d1") },
    "delivery-checking": { label: "Checking where it goes", sel: true, covers: ["Send waits a few seconds", "reads metadata only"], render: () => pageWith("d1", { where: "checking" }) },
    "delivery-search": { label: "No message named: Claude Code searches mail", sel: true, covers: ["only when the action keeps find tools", "older drafts"], render: () => pageWith("d1", { where: "search" }) },
    "delivery-new": { label: "A new message, not a reply", sel: true, covers: ["no ids needed", "only the people named", "no Target field to edit: the people the run named are who it goes to"], render: () => pageWith("d1", { where: "new" }) },
    "delivery-refused": { label: "Refused: a recipient is not on that message", sel: true, covers: ["checked by Hangar from the message itself", "nothing sent"], render: () => pageWith("d1", { where: "refused", status: "rejected", refusedWhere: true, pillRefused: true }) },
    "contract-edit": { label: "Your edit breaks the contract", sel: true, covers: ["Send refused with the rule", "draft stays pending", "edit and send again"], render: () => { pageWith("d1", { broken: { 2: "4,212 characters" } }); toasts([["The action's contract refuses this: at most 4000 characters (it has 4,212). Shorten it, or change the contract.", "bad"]]); } },
    failed: { label: "Decided tab · action failed", sel: true, covers: ["failed outcome", "required fix item"], render: () => page("decided", "d4") },
    empty: { label: "Empty", badges: { inbox: 0 }, render: () => page("pending", "", { empty: true }) },
    loading: { label: "Loading", render: () => { top(["Work", "Inbox"]); const { list: L, detail: D } = layout("split"); L(html`<div class="rows">${skelRows(4)}</div>`); D(""); } },
  },
});
