import { view, layout, top, html, head, card, tbl, empty, pill, lnk, btn, alert, dialog, dialogActions, diff, fold } from "../mock.js";

const ACTIONS = [
  { id: "list-reply", name: "Reply on the dev list", desc: "A reply in the thread through Gmail; Send waits a minute so you can undo.", kind: "agent", cmd: null, delivery: "Claude Code sends it through Gmail with mcp__claude_ai_Gmail__reply, or a draft with mcp__claude_ai_Gmail__create_draft; 60 s to undo", pol: { "pr-review": "approve", "issue-triage": "approve" }, contract: ["recipients only dev@lists.example.org", "links only to github.com, example.org, *.example.org", "at most 4000 characters", "never contains “(merging)”"] },
  { id: "github-comment", name: "Comment on a GitHub PR", desc: "Posts the body as a PR comment with gh.", kind: "command", cmd: "gh pr comment {target} --body {body}", pol: { "pr-review": "never", "issue-triage": "approve" }, contract: ["only for issue-triage", "no links"] },
  { id: "reply-by-hand", name: "Reply by hand", desc: "Anything you carry out yourself.", kind: "manual", cmd: null, pol: { "example-script": "approve" } },
];

// #44 Earned autopilot: team-note runs on its own for pr-digest, inside its contract, after a 10 minute undo window.
const AP_NOTE = "auto since 18 Dec · undo window 10 min";
const TEAM_NOTE = { id: "team-note", name: "Team note", desc: "A note to the team through Gmail; Send waits a minute so you can undo.", kind: "agent", cmd: null, delivery: "Claude Code sends it through Gmail with mcp__claude_ai_Gmail__send_message; 60 s to undo, 10 minutes under autopilot", pol: { "pr-digest": "auto", "pr-review": "approve" }, ap: { "pr-digest": AP_NOTE }, contract: ["to team@example.org", "links only to github.com", "at most 600 characters"] };
const LONG_NOTE = { ...TEAM_NOTE, id: "team-note-weekly-digest-for-the-platform-and-docs-working-group", name: "Weekly digest for the platform and docs working group", pol: { "pr-digest-for-the-platform-and-docs-working-group": "auto" }, ap: { "pr-digest-for-the-platform-and-docs-working-group": AP_NOTE } };

function historyCard() {
  const rows = [
    [pill("you"), html`<b>Team note</b>: contract rule <b>links only to github.com</b> added<div class="sub2">6d ago · from ${lnk("a suggestion", "#")}</div>`, "6 drafts since, 1 refused by it"],
    [pill("you"), html`<b>Team note</b>: Hangar stops suggesting contract rules<div class="sub2">2d ago · analyse: skip · from ${lnk("its offer", "#")}</div>`, html`<span class="muted">not measured</span>`],
    [pill("you"), html`<b>Reply on the dev list</b>: tags set<div class="sub2">3w ago · #lumen, #oss</div>`, html`<span class="muted">not measured</span>`],
  ];
  return fold("History", "changes made through Hangar to actions.yaml", html`${tbl(["By", "Change", "Since"], rows)}<div class="pad muted">Edits you make in an editor are not recorded here.</div>`, true);
}

function page(list = ACTIONS, learning = "", history = false) {
  top(["Govern", "Actions"]);
  layout("canvas").detail(html`
    ${head("Actions", [html`defined in <span class="mono">actions.yaml</span>`], "Automations never act outward themselves. They propose drafts naming one of these actions; each automation's permissions decide whether it runs automatically, waits for approval, or is refused. A contract is checked by Hangar on every draft: one that breaks it is refused, whatever the policy.")}
    ${list.length ? card({ icon: "send", title: "Actions", body: tbl(["Action", "Kind", "Runs", "Contract", "Policy per automation"], list.map((a) => [
      html`<b>${a.name}</b> <span class="muted mono">${a.id}</span><div class="muted">${a.desc}</div>`,
      a.kind,
      a.cmd ? html`<span class="mono">${a.cmd}</span>` : a.delivery || "you, by hand",
      a.contract ? html`<span class="chipset">${a.contract.map((r) => html`<span class="chip">${r}</span>`)}</span>` : html`<span class="muted">none</span>`,
      html`<span class="chipset">${Object.entries(a.pol).map(([au, p]) => html`<span class="chip">${au}: <b class="${p === "auto" ? "warn" : ""}">${p}</b></span>${a.ap?.[au] ? html`<span class="ap-tag">${a.ap[au]}</span>` : ""}`)}</span>`,
    ])) }) : empty("No actions.", "Define outward actions in actions.yaml.", { icon: "send" })}
    ${learning ? learningCard(learning) : ""}
    ${history ? historyCard() : ""}`);
}

/** #14 slice 10: tighter contracts suggested from the owner's own decisions. */
function learningCard(mode) {
  const rows = {
    pending: [[pill("suggested", "info"), html`${lnk("Team note: links only to github.com", "#")}<div class="sub2">would have caught 2 of your refusals · passes all 5 drafts it kept · 2h ago</div>`, html`<div class="tune-btns">${btn("Keep as is", { cls: "sm" })}${btn("Change…", { cls: "sm", kind: "primary" })}</div>`]],
    applied: [
      [pill("applied", "ok"), html`Team note: links only to github.com<div class="sub2">since: 6 drafts, 1 refused by this rule · applied 5d ago</div>`, btn("Undo", { cls: "sm", icon: "refresh" })],
      [pill("kept as is"), html`Team note: only for team-note<div class="sub2">kept as is 2w ago: not suggested again until its evidence or contract changes</div>`, ""],
    ],
    stop: [
      [pill("kept as is"), html`Team note: no longer than 1,200 characters<div class="sub2">kept as is 1d ago</div>`, ""],
      [pill("undone"), html`Team note: links only to github.com<div class="sub2">applied 6d ago, undone 3d ago</div>`, ""],
      [pill("kept as is"), html`Team note: only for team-note<div class="sub2">kept as is 2w ago</div>`, ""],
    ],
  }[mode];
  const offer = mode === "stop" ? html`<div class="pad">${alert("You turned down the last three contract suggestions for Team note.", "Hangar can stop suggesting contract rules for this action. Other actions, and everything else, are not affected.", "info", html`${btn("Keep suggesting", { cls: "sm" })}${btn("Stop suggesting here…", { cls: "sm", kind: "primary", icon: "x" })}`)}</div>` : "";
  return card({ icon: "sparkle", title: "Learning", aside: "tighter contracts, from your decisions", body: html`${offer}${tbl(["Status", "Contract", ""], rows)}`,
    note: html`When you reject or edit out what a contract rule would have refused, in at least two runs, and the rule passes every draft the action kept in 90 days (sent on their own too), Hangar suggests it. It only ever tightens, and only one key inside <span class="mono">contract:</span> changes, when you click Change.` });
}

view("actions", {
  label: "Actions", icon: "send", shape: "canvas", summary: "Outward actions an approved draft can carry out, and each automation's policy.",
  states: {
    default: { label: "Actions", covers: ["GET /actions", "policies", "contracts"], render: () => page() },
    empty: { label: "Empty", render: () => page([]) },
    learning: { label: "A tighter contract suggested", covers: ["action.contract.* suggestions", "Change, Keep as is"], render: () => page(ACTIONS, "pending") },
    "learning-stop": { label: "Three contract suggestions turned down: Stop suggesting here", covers: ["action.contract family, per action", "kept as is and undone count; applied breaks it"], render: () => page(ACTIONS, "stop") },
    "learning-stop-confirm": { label: "Stop suggesting contract rules: the exact change first", covers: ["<action>: analyse: skip in actions.yaml"], render: () => { page(ACTIONS, "stop"); dialog("Stop suggesting contract rules for Team note?", html`<div>Hangar adds one line to <span class="mono">team-note</span> in <span class="mono">actions.yaml</span>:</div>${diff([["@", "team-note:"], ["+", "  analyse: { skip: [action.contract] }"]])}<div class="muted">A rule already applied keeps its Undo. Undo removes exactly this line.</div>`, dialogActions("Stop suggesting", { icon: "x" }), { icon: "sparkle" }); } },
    history: { label: "History of actions.yaml, per action", covers: ["GET /actions/history", "owner from the row, never from the file alone"], render: () => page(ACTIONS, "applied", true) },
    autopilot: { tall: true, narrow: true, label: "Autopilot on: auto since 18 Dec, undo window 10 min (#44)", covers: ["policy auto", "the note beside the action", "autopilot.undo_secs"], render: () => page([...ACTIONS, TEAM_NOTE]) },
    "autopilot-long": { tall: true, narrow: true, label: "Edge: a very long action and automation name (#44)", covers: ["chips wrap, nothing overflows"], render: () => page([...ACTIONS, LONG_NOTE]) },
    "learning-applied": { label: "A tighter contract, applied and measured", covers: ["drafts since, refused by the rule", "Undo"], render: () => page(ACTIONS, "applied") },
  },
});
