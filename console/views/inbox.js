import { view, layout, top, html, raw, alert, row, tabs, dhead, head, card, kv, grid, btn, input, empty, skelRows, pill, lnk, meta, runRing, keys, dialog, dialogActions, toasts } from "../mock.js";
import { DRAFTS, RUNS } from "../data.js";

const TONE = { pending: "warn", sent: "ok", approved: "info", rejected: "", failed: "bad", superseded: "" };
const RING = { pending: "queued", sent: "succeeded", failed: "failed", rejected: "cancelled", approved: "running", superseded: "cancelled" };

const BODY = `Thanks for writing this up.

I'm +1 on deprecating the SubDAG compatibility layer in 3.3 and removing it in 4.0, with two asks:

1. The deprecation warning should name the TaskGroup equivalent for each SubDagOperator argument, so the migration is mechanical.
2. Ruff's AIR rules should flag it, like the other 3.x removals.

I looked at the 41 example DAGs in the repo: none use SubDAGs, but three system tests do (listed in the PR). Happy to take those.`;

function list(show, sel, { empty: none = false, kb = "" } = {}) {
  const drafts = none ? [] : DRAFTS.filter((d) => (show === "pending" ? d.status === "pending" : d.status !== "pending"));
  return html`<div class="list-top">${tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], show, "", { hrefFor: () => "#" })}</div>
    <div class="rows">${drafts.length ? drafts.map((d) => {
      const r = row(runRing(RING[d.status]), html`<a href="#">${d.subject}</a>`, d.age, meta([d.actionName, RUNS.find((x) => x.id === d.run).title, d.status !== "pending" ? d.status : ""]), { on: d.id === sel, id: d.id });
      return d.id === kb ? raw(String(r).replace('class="row', 'class="row kb')) : r;
    }) : empty(show === "pending" ? "Nothing waiting for approval." : "No decisions yet.", "", { icon: "inbox" })}</div>
    ${keys([["j k", "move"], ["a", "approve"], ["r", "reject"]])}`;
}

function detailFor(d) {
  const pending = d.status === "pending";
  const manual = d.kind === "manual";
  const run = RUNS.find((x) => x.id === d.run);
  const body = d.id === "d2" ? "The new `deprecated_args` check misses positional arguments: `SubDagOperator(\"name\", dag)` passes it. A test with a positional call would catch it." : d.id === "d4" ? "Thanks, the licence headers look right now." : d.id === "d3" ? "+1 (non-binding)\n\nChecked on macOS 15 (arm64), Python 3.12:\n- signatures and checksums\n- licences (RAT)\n- reproducible wheel build\n- the provider smoke tests" : BODY;
  const rationale = d.id === "d2" ? "The PR adds the deprecation check; a positional call slips through. A short review comment is enough." : "You asked to weigh in on deprecations in your areas. The proposal affects the TaskGroup docs you maintain.";
  return html`
    ${dhead(html`${pill(d.status, TONE[d.status])}<span class="muted">${d.actionName} · ${manual ? "you carry it out" : "runs a command"}</span>`,
      pending ? html`${btn("Reject", { icon: "x", kbd: "r" })}${btn(manual ? "Copy & approve" : "Approve & send", { kind: "primary", icon: "check", kbd: "a" })}` : "",
      { href: "#", label: "Inbox" })}
    ${head(d.subject, [lnk(run.title, "#"), lnk(d.auto, "#"), html`proposed ${d.age} ago`])}
    ${d.status === "failed" ? alert("The action failed.", "gh exited 1: HTTP 403, Resource not accessible by personal access token. A required action item was added to fix it.", "bad") : d.status === "superseded" ? alert("Replaced by a newer draft.", html`A later run of ${d.auto} drafted this reply again before anyone decided, so only ${lnk("the newer draft", "#")} can be sent.`) : alert("Why:", rationale)}
    ${card({ title: pending ? "Text (edit before approving)" : "Text", right: btn("Copy", { icon: "copy", cls: "sm" }), body: pending
      ? html`<div class="pad"><div class="form one" style="padding:0">${d.kind === "command" ? html`<div class="field"><label>Target</label>${input("example/lumen#4711", { name: "target" })}</div>` : ""}<div class="field"><label>Subject</label>${input(d.subject, { name: "subject" })}</div><div class="field"><label>Body</label><textarea class="draft-body" name="body">${body}</textarea></div></div></div>`
      : html`<div class="draft-text">${body}</div>` })}
    ${card({ title: "Decision", body: grid(3, [kv("Policy", "approve"), kv("Decided", pending ? "—" : `${d.age} ago`), kv("Outcome", d.status === "sent" ? "copied; sent by hand" : d.status === "failed" ? "exit 1" : d.status === "rejected" ? "rejected: already voted on the thread" : d.status === "superseded" ? "superseded by a newer draft" : "—")]) })}`;
}

function page(show, sel, opts = {}) {
  const d = DRAFTS.find((x) => x.id === sel);
  top(d ? ["Work", "Inbox", d.subject] : ["Work", "Inbox"]);
  const { list: L, detail: D } = layout("split", { sel: !!d });
  L(list(show, sel, opts));
  D(d ? detailFor(d) : empty(opts.empty ? "Nothing to decide." : "Select a draft", opts.empty ? "When an automation proposes an email or a comment, it waits here until you approve or reject it." : "Its full text, where it goes and why the automation proposed it are shown here.", { icon: "inbox" }));
}

view("inbox", {
  label: "Inbox", icon: "inbox", summary: "Outward actions automations proposed. Nothing leaves without passing through here.",
  states: {
    list: { label: "Waiting, nothing selected", covers: ["GET /drafts?status=pending"], render: () => page("pending", "", { kb: "d1" }) },
    manual: { label: "Manual draft (dev-list reply)", sel: true, covers: ["edit subject and body", "Copy & approve (a)", "Reject (r)"], render: () => page("pending", "d1") },
    command: { label: "Command draft (GitHub comment)", sel: true, covers: ["target field", "Approve & send"], render: () => page("pending", "d2") },
    reject: { label: "Reject dialog", sel: true, covers: ["POST /drafts/:id/reject", "reason"], render: () => { page("pending", "d1"); dialog("Reject this draft?", html`<div>The automation is not told; the rejection is recorded.</div>${input("Already said this on the thread", { name: "reason", ph: "Why (optional)" })}`, dialogActions("Reject", { kind: "danger" }), { icon: "x" }); } },
    approved: { label: "Approved, next draft opens", sel: true, covers: ["toast", "moves to the next pending"], render: () => { page("pending", "d2"); toasts([["Approved; the text is on your clipboard"]]); } },
    decided: { label: "Decided tab · sent", sel: true, render: () => page("decided", "d3") },
    superseded: { label: "Decided tab · superseded by a newer draft", sel: true, covers: ["one pending version per reply", "link to the newer draft"], render: () => page("decided", "d6") },
    failed: { label: "Decided tab · action failed", sel: true, covers: ["failed outcome", "required fix item"], render: () => page("decided", "d4") },
    empty: { label: "Empty", badges: { inbox: 0 }, render: () => page("pending", "", { empty: true }) },
    loading: { label: "Loading", render: () => { top(["Work", "Inbox"]); const { list: L, detail: D } = layout("split"); L(html`<div class="rows">${skelRows(4)}</div>`); D(""); } },
  },
});
