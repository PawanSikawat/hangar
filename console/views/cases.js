import { view, layout, top, html, head, card, tbl, pill, lnk, pri, own, itemStatus, runPill, at, skelDetail, alert, btn, checkRing, dialog, dialogActions, field, input, toasts } from "../mock.js";

const row = (st, label, det) => html`<div class="check-row">${checkRing(st)}<span class="lab">${label}</span><span class="det">${det}</span></div>`;

const CLOSED_BY = {
  event: ["a matching message", html`${lnk("[MERGED] [PR #405] Split the storage backends into a package", "#")} matched <span class="mono">/\\[MERGED\\]/</span>`],
  agent: ["Claude Code, in a follow-up run", html`“The author closed the pull request in favour of #420.” · ${lnk("the run", "#")}`],
  me: ["you", "“Superseded by PR #420.”"],
};

/** Where the case stands in its automation's lifecycle. */
function lifecycle({ closed = "", stale = false } = {}) {
  const rows = [
    row("pass", "Opened", html`by ${lnk("[PR #412] Add retry backoff to the HTTP client", "#")} · ${closed ? "4d" : stale ? "16d" : "14m"} ago`),
    row(closed ? "pass" : "skip", "Follow-ups", closed ? "2 replies, each ran a follow-up with what earlier runs did" : "none yet; each reply on the thread runs one"),
    row(closed ? "pass" : stale ? "warn" : "skip", "Done when", html`the [MERGED] mail arrives, or the pull request is closed${stale ? html` · <span class="warn">open 16 days; the lifecycle says 14</span>` : ""}`),
  ];
  if (closed) rows.push(row("pass", "Closed", html`1d ago by ${CLOSED_BY[closed][0]}: ${CLOSED_BY[closed][1]}`));
  return card({ icon: "case", title: "Lifecycle", aside: lnk("pr-review's lifecycle", "#"), body: html`<div class="checks">${rows}</div>` });
}

/** A case whose run tripped a prompt-injection check. */
function flaggedCase() {
  const title = "[DISCUSS] Rename the default queue";
  top(["Work", "Runs", title]);
  layout("canvas").detail(html`
    ${head(title, [pill("flagged", "bad"), pill("active", "info"), lnk("issue-triage", "#"), lnk("source", "#"), "opened 9m ago", btn("Close case", { icon: "check", cls: "sm" })], "A case follows one piece of work (a thread, a PR) across runs, from the message that opens it until its lifecycle says it is done.")}
    ${alert("Flagged: possible prompt injection.", html`${lnk("Its run", "#")} tripped a check after reading this thread, so issue-triage is held. Drafts from this case never go out on their own while the flag is up, and the Inbox marks them. Decide on the run page.`, "bad")}
    ${card({ icon: "runs", title: "Runs", tag: 1, body: tbl(["Status", "Run", "Trigger", ["Started", "nw"], "Summary"], [[runPill("succeeded"), lnk(title, "#"), "event", at("2026-12-16 15:02"), html`<span class="bad">possible injection</span> · a reply drafted, held`]]) })}
    ${card({ icon: "todo", title: "Action items", tag: 1, body: tbl(["Priority", "Item", "Owner", "Status"], [[pri("required"), lnk(`Check run ${title} for possible prompt injection`, "#"), own("me"), itemStatus("open")]]) })}`);
}

function caseView({ closed = "", stale = false } = {}) {
  const title = closed === "event" ? "[PR #405] Split the storage backends into a package" : "[PR #412] Add retry backoff to the HTTP client";
  top(["Work", "Runs", title]);
  const runs = closed === "event"
    ? [[runPill("succeeded"), lnk(title, "#"), "event", at("2026-12-11 09:15"), "Approve drafted; all checks passed on macOS arm64."], [runPill("succeeded"), lnk(`Re: ${title}`, "#"), "follow up", at("2026-12-12 18:40"), "The author asked about the NOTICE file; drafted an answer."], [runPill("succeeded"), lnk(`[MERGED] ${title}`, "#"), "follow up", at("2026-12-14 08:02"), "Merged after three approvals. Case closed."]]
    : closed === "agent"
      ? [[runPill("succeeded"), lnk(title, "#"), "event", at("2026-12-11 09:15"), "Approve drafted."], [runPill("succeeded"), lnk(`Re: ${title}`, "#"), "follow up", at("2026-12-14 10:02"), "The author closed the pull request in favour of #420; closed the case."]]
      : [[runPill(stale ? "succeeded" : "running"), lnk(title, "#"), "event", at(stale ? "2026-11-29 13:51" : "2026-12-15 13:51"), stale ? "Approve drafted; waiting for the merge." : ""]];
  const actions = closed ? btn("Reopen", { icon: "refresh", cls: "sm" }) : btn("Close case", { icon: "check", cls: "sm" });
  layout("canvas").detail(html`
    ${head(title, [pill(closed ? "closed" : "active", closed ? "" : "info"), lnk("pr-review", "#"), lnk("source", "#"), `opened ${closed ? "4d" : stale ? "16d" : "14m"} ago`, actions], "A case follows one piece of work (a thread, a PR) across runs, from the message that opens it until its lifecycle says it is done.")}
    ${closed ? alert("This case is closed.", "Later messages on its thread are ignored. Reopen it to follow them again.", "ok") : ""}
    ${stale ? alert("Open longer than its lifecycle expects.", "An action item asks you to check on it: close it, or let it run.", "warn") : ""}
    ${lifecycle({ closed, stale })}
    ${card({ icon: "runs", title: "Runs", tag: runs.length, body: tbl(["Status", "Run", "Trigger", ["Started", "nw"], "Summary"], runs) })}
    ${card({ icon: "todo", title: "Action items", tag: 2, body: tbl(["Priority", "Item", "Owner", "Status"], closed
      ? [[pri("recommended"), lnk("Run the tests for PR #371", "#"), own("me"), itemStatus("done")], [pri("recommended"), lnk("Open a follow-up PR adding the missing NOTICE entry", "#"), own("claude"), itemStatus("open")]]
      : stale ? [[pri("recommended"), lnk("Check on a case open 16 days: [PR #412] Add retry backoff to the HTTP client", "#"), own("me"), itemStatus("open")], [pri("optional"), lnk("Wait for the storage split to be [MERGED]", "#"), own("someone"), itemStatus("blocked")]]
        : [[pri("required"), lnk("Re-run the tests on Python 3.13 before approving", "#"), own("me"), itemStatus("open")], [pri("optional"), lnk("Wait for the storage split to be [MERGED]", "#"), own("someone"), itemStatus("blocked")]]) })}`);
}

view("cases", {
  label: "Cases", icon: "case", nav: "runs", shape: "canvas", summary: "One piece of work followed across runs, from the message that opens it until its lifecycle says it is done.",
  states: {
    active: { label: "Active case", covers: ["GET /cases/:id", "lifecycle stages", "Close case"], render: () => caseView() },
    closed: { label: "Closed by a matching message", covers: ["lifecycle.close"], render: () => caseView({ closed: "event" }) },
    "closed-by-agent": { label: "Closed by a run that found it done", covers: ["result.case.done + reason"], render: () => caseView({ closed: "agent" }) },
    "closed-by-you": { label: "Closed by you, with a reason", covers: ["POST /cases/:id/close", "Reopen"], render: () => caseView({ closed: "me" }) },
    "close-dialog": {
      label: "Closing a case", covers: ["reason required"],
      render: () => { caseView(); dialog("Close this case?", html`<div class="form one" style="padding:0">${field("Why is it done?", input("Superseded by PR #420", { ph: "One line, kept with the case" }), { req: true, help: "Later messages on the thread are ignored until you reopen it." })}</div>`, dialogActions("Close case", { icon: "check" }), { icon: "case" }); },
    },
    flagged: { label: "Flagged: a run tripped a prompt-injection check", covers: ["cases.flag", "drafts held", "link to decide"], render: () => flaggedCase() },
    stale: { label: "Open longer than its lifecycle expects", covers: ["stale_after_days", "check-on item"], render: () => caseView({ stale: true }) },
    missing: { label: "Not found", render: () => { top(["Work", "Runs", "Case"]); layout("canvas").detail(alert("Couldn’t load this case.", "The server answered 404: case 0193c… not found.", "bad", btn("Retry", { icon: "refresh", cls: "sm" }))); } },
    loading: { label: "Loading", render: () => { top(["Work", "Runs"]); layout("canvas").detail(skelDetail(2)); } },
  },
});
