import { view, layout, top, html, head, card, tbl, empty } from "../mock.js";

const ACTIONS = [
  { id: "dev-list-reply", name: "Reply on the dev list", desc: "A reply in the thread through Gmail; Send waits a minute so you can undo.", kind: "agent", cmd: null, delivery: "Claude Code sends it through Gmail with mcp__claude_ai_Gmail__reply, or a draft with mcp__claude_ai_Gmail__create_draft; 60 s to undo", pol: { "release-vote": "approve", "lumen-discuss": "approve" }, contract: ["recipients only dev@lumen.example.org", "links only to github.com, example.org, *.example.org", "at most 4000 characters", "never contains “(binding)”"] },
  { id: "github-comment", name: "Comment on a GitHub PR", desc: "Posts the body as a PR comment with gh.", kind: "command", cmd: "gh pr comment {target} --body {body}", pol: { "release-vote": "never", "lumen-discuss": "approve" }, contract: ["only for lumen-discuss", "no links"] },
  { id: "reply-by-hand", name: "Reply by hand", desc: "Anything you carry out yourself.", kind: "manual", cmd: null, pol: { "example-script": "approve" } },
];

function page(list = ACTIONS) {
  top(["Govern", "Actions"]);
  layout("canvas").detail(html`
    ${head("Actions", [html`defined in <span class="mono">actions.yaml</span>`], "Automations never act outward themselves. They propose drafts naming one of these actions; each automation's permissions decide whether it runs automatically, waits for approval, or is refused. A contract is checked by Hangar on every draft: one that breaks it is refused, whatever the policy.")}
    ${list.length ? card({ icon: "send", title: "Actions", body: tbl(["Action", "Kind", "Runs", "Contract", "Policy per automation"], list.map((a) => [
      html`<b>${a.name}</b> <span class="muted mono">${a.id}</span><div class="muted">${a.desc}</div>`,
      a.kind,
      a.cmd ? html`<span class="mono">${a.cmd}</span>` : a.delivery || "you, by hand",
      a.contract ? html`<span class="chipset">${a.contract.map((r) => html`<span class="chip">${r}</span>`)}</span>` : html`<span class="muted">none</span>`,
      html`<span class="chipset">${Object.entries(a.pol).map(([au, p]) => html`<span class="chip">${au}: <b class="${p === "auto" ? "warn" : ""}">${p}</b></span>`)}</span>`,
    ])) }) : empty("No actions.", "Define outward actions in actions.yaml.", { icon: "send" })}`);
}

view("actions", {
  label: "Actions", icon: "send", shape: "canvas", summary: "Outward actions an approved draft can carry out, and each automation's policy.",
  states: {
    default: { label: "Actions", covers: ["GET /actions", "policies", "contracts"], render: () => page() },
    empty: { label: "Empty", render: () => page([]) },
  },
});
