import { view, layout, top, html, head, card, tbl, empty } from "../mock.js";

const ACTIONS = [
  { id: "dev-list-reply", name: "Reply on the dev list", desc: "You send it from your mail client; approving copies the text.", kind: "manual", cmd: null, pol: { "release-vote": "approve", "lumen-discuss": "approve" } },
  { id: "github-comment", name: "Comment on a GitHub PR", desc: "Posts the body as a PR comment with gh.", kind: "command", cmd: "gh pr comment {target} --body {body}", pol: { "release-vote": "never", "lumen-discuss": "approve" } },
  { id: "reply-by-hand", name: "Reply by hand", desc: "Anything you carry out yourself.", kind: "manual", cmd: null, pol: { "example-script": "approve" } },
];

function page(list = ACTIONS) {
  top(["Govern", "Actions"]);
  layout("canvas").detail(html`
    ${head("Actions", [html`defined in <span class="mono">actions.yaml</span>`], "Automations never act outward themselves. They propose drafts naming one of these actions; each automation's permissions decide whether it runs automatically, waits for approval, or is refused.")}
    ${list.length ? card({ icon: "send", title: "Actions", body: tbl(["Action", "Kind", "Runs", "Policy per automation"], list.map((a) => [
      html`<b>${a.name}</b> <span class="muted mono">${a.id}</span><div class="muted">${a.desc}</div>`,
      a.kind,
      a.cmd ? html`<span class="mono">${a.cmd}</span>` : "you, by hand",
      html`<span class="chipset">${Object.entries(a.pol).map(([au, p]) => html`<span class="chip">${au}: <b class="${p === "auto" ? "warn" : ""}">${p}</b></span>`)}</span>`,
    ])) }) : empty("No actions.", "Define outward actions in actions.yaml.", { icon: "send" })}`);
}

view("actions", {
  label: "Actions", icon: "send", shape: "canvas", summary: "Outward actions an approved draft can carry out, and each automation's policy.",
  states: {
    default: { label: "Actions", covers: ["GET /actions", "policies"], render: () => page() },
    empty: { label: "Empty", render: () => page([]) },
  },
});
