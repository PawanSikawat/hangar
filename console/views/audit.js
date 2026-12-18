import { view, layout, top, html, raw, head, card, tbl, tabs, empty, lnk, code, skelDetail } from "../mock.js";

const FILTERS = [["Everything", ""], ["Drafts", "draft:"], ["Runs", "run:"], ["Items", "item:"], ["Triggers", "automation:"], ["Knowledge", "knowledge:"]];
const ROWS = [
  ["2m", "hangar", "run.started", "run:0193b4…e1", {}],
  ["14m", "trigger", "event.received", "automation:pr-review", { case: "[PR #412] Add retry backoff to the HTTP client", id: "<CAF…@mail.gmail.com>" }],
  ["2h", "me", "draft.approved", "draft:0193a9…7c", { action: "list-reply", body: "Thanks for writing this up.\n\nI'm in favour of deprecating …" }],
  ["2h", "me", "item.updated", "item:0193a9…02", { priority: ["recommended", "required"] }],
  ["3h", "hangar", "run.blocked", "run:0193a1…44", { check: "Connector: github", detail: "gh is not authenticated" }],
  ["5h", "hangar", "run.failed", "run:01939f…b0", { error: "claude exited 1: reached max_budget_usd 6.00" }],
  ["6h", "hangar", "knowledge.refreshed", "knowledge:lumen-repo", { commits: 14 }],
  ["4d", "me", "draft.rejected", "draft:01937c…19", { reason: "Already said this on the thread" }],
  ["1w", "me", "automation.paused", "automation:pr-digest", {}],
];

function page(subject = "", { open = -1, none = false, loading = false } = {}) {
  top(["Govern", "Audit log"]);
  const { detail } = layout("canvas");
  if (loading) { detail(skelDetail(2)); return; }
  const rows = none ? [] : ROWS.filter((r) => !subject || r[3].startsWith(subject));
  detail(html`
    ${head("Audit log", ["append-only", "stored locally"], "What happened and who did it: runs, proposed and decided drafts (with the exact approved text), item changes, pauses and refreshes.")}
    ${tabs(FILTERS.map(([l, s]) => [l, null, s]), subject, "", { hrefFor: () => "#" })}
    ${rows.length ? card({ body: tbl([["When", "nw"], "Who", "What", "Subject", "Detail"], rows.map(([when, who, what, subj, d], i) => [
      `${when} ago`, who, html`<span class="mono">${what}</span>`, lnk(subj, "#", true),
      Object.keys(d).length ? html`<details${raw(i === open ? " open" : "")}><summary class="muted">detail</summary>${code(JSON.stringify(d, null, 2), { lang: "json", box: false })}</details>` : "",
    ])) }) : empty("Nothing recorded yet.", "Runs, drafts, item changes and pauses are recorded here as they happen.", { icon: "audit" })}`);
}

view("audit", {
  label: "Audit log", icon: "audit", shape: "canvas", summary: "Append-only record of runs, decisions and changes.",
  states: {
    everything: { label: "Everything", covers: ["GET /audit"], render: () => page() },
    drafts: { label: "Drafts, detail open", covers: ["subject filter", "exact approved text"], render: () => page("draft:", { open: 0 }) },
    empty: { label: "Empty", render: () => page("", { none: true }) },
    loading: { label: "Loading", render: () => page("", { loading: true }) },
  },
});
