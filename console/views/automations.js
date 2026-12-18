import {
  view, layout, top, html, raw, v, row, dhead, head, card, btn, input, empty, alert, skelRows, skelDetail, tbl, pill, tag, lnk, meta, chip,
  checkRing, checkPill, runPill, closurePill, field, keys, fold, dialog, dialogActions, toasts, select, code, grid, kv, diff,
} from "../mock.js";
import { AUTOMATIONS } from "../data.js";
import { tagBar, tagLine, withTags } from "../tags.js";

function listPane(sel, { autos = AUTOMATIONS, broken = false, kb = "", tags = [], q = "", agent = "" } = {}) {
  const all = broken ? [...autos, { id: "release-notes", name: "release-notes", broken: true, health: "fail", tags: [], last: "" }] : autos;
  const shown = withTags(all, tags).filter((a) => !agent || agentOf(a) === agent);
  return html`<div class="list-top">${input(q, { ph: "Filter by name or #tag", icon: "search", type: "search" })}${agentBar(all, agent)}${tagBar(all, tags)}</div>
  <div class="rows">${shown.length ? shown.map((a) => {
    const r = row(checkRing(a.broken ? "fail" : a.health), html`<a href="#">${a.name}</a>`, a.last, meta([a.broken ? "cannot load" : a.trigger, a.broken ? "" : agentOf(a), a.held ? html`<span class="bad">held</span>` : a.paused ? "paused" : "", ...a.tags.map((t) => `#${t}`)]), { on: a.id === sel, id: a.id });
    return a.id === kb ? raw(v(r).replace('class="row', 'class="row kb')) : r;
  }) : tags.length ? empty(`Nothing tagged ${tags.map((t) => `#${t}`).join(" and ")}.`, "Remove a tag from the filter.", { icon: "bot", btns: btn("Clear the filter", { cls: "sm" }) }) : empty("No automations yet.", "", { icon: "bot" })}</div>
  ${keys([["j k", "move"], ["r", "run"], ["h", "check health"], ["#", "tag"]])}`;
}

const AGENT_NAME = { claude: "Claude Code", codex: "Codex", antigravity: "Antigravity", command: "script" };
const agentOf = (a) => AGENT_NAME[a.agent || a.executor] || a.executor;

/** The "AI tool" strip: which tool each automation runs on, as a filter. */
function agentBar(list, selected) {
  const n = new Map();
  for (const a of list) if (!a.broken) n.set(agentOf(a), (n.get(agentOf(a)) || 0) + 1);
  return html`<div class="tagbar"><span class="tb-l">AI tool</span>${[...n].map(([name, c]) => html`<button type="button" class="tagf${selected === name ? " on" : ""}">${name}<span class="n">${c}</span></button>`)}${selected ? html`<button type="button" class="tb-clear">Clear</button>` : ""}</div>`;
}

/** The AI tool card: what it runs on, and which tools could run it. */
function toolCard(name, model, effort, compat) {
  return card({
    icon: "sparkle", title: "AI tool",
    right: select(["Claude Code", "Codex", "Antigravity"], name, { cls: "sm" }),
    body: html`<div class="checks">${compat.map(([st, tool, why]) => html`<div class="check-row">${checkRing(st)}<span class="lab">${tool}</span><span class="det">${why}</span></div>`)}</div>`,
    note: "Changing the tool rewrites executor in automation.yaml. One run can use another tool from Run ▸ Run with.",
  });
}
const VOTE_COMPAT = [
  ["pass", "Claude Code", "runs it now; enforces every grant"],
  ["fail", "Codex", "needs the Gmail connector, which only Claude Code has"],
  ["fail", "Antigravity", "blocked: your Antigravity settings would widen every run (see AI tools)"],
];

/** Recent events: what Hangar did with each, and "Run on this" for the ones it did not run. */
function eventsCard() {
  const did = { seeded: ["skipped on first poll", ""], ran: ["opened a case", "ok"], follow_up: ["follow-up run", "info"], ignored: ["did not match", ""], closed: ["closed its case", "ok"] };
  const rows = [
    ["14:31", "Re: [VOTE] Release Lumen Python Client 3.4.1 from 3.4.1rc1", "seeded"],
    ["06:59", "Re: [VOTE] Release Lumen Python Client 3.4.1 from 3.4.1rc1", "seeded"],
    ["yesterday 23:47", "[VOTE] Release Lumen Python Client 3.4.1 from 3.4.1rc1", "seeded"],
    ["yesterday 18:12", "[VOTE] AIP-117: Per-Run Task Field Values", "ran"],
    ["2 Dec", "[RESULT] [VOTE] Release Lumen Providers 2026-12-01", "closed"],
  ];
  return card({
    icon: "inbox", title: "Recent events", aside: "the last 14 days of dev@",
    body: tbl(["When", "Event", "What Hangar did", ""], rows.map(([when, t, d]) => [when, t, pill(did[d][0], did[d][1]), d === "seeded" || d === "ignored" ? btn("Run on this", { cls: "sm", icon: "play" }) : lnk(d === "closed" ? "the case" : "the run", "#")])),
    note: "On its first poll Hangar remembers what is already in the archive without running it. Run on this opens a case as if the mail were new, so later replies are followed.",
  });
}

/** The Lifecycle card: what one case is, when it is done, what happens in between. */
function lifecycleCard(kind = "case") {
  if (kind === "none") {
    return card({ icon: "case", title: "Lifecycle", aside: html`<span class="warn">not described</span>`, body: html`<div class="pad stack"><span class="muted">Hangar cannot tell what one case of this automation is, or when it is done, so open cases never close on their own and nobody notices one that stalls. Add a <code>lifecycle:</code> block (the hangar-design skill asks you the questions).</span>${code("lifecycle:\n  case: a release vote thread on dev@\n  done_when: the [RESULT] mail arrives, or the vote is cancelled\n  close: { title: '\\[RESULT\\]|\\[CANCEL' }\n  on_update: follow_up\n  stale_after_days: 14", { lang: "yaml" })}</div>` });
  }
  if (kind === "single") {
    return card({ icon: "case", title: "Lifecycle", aside: "single run", body: html`<div class="pad"><span class="muted">Each run is its own piece of work and is done when the run ends; action items it leaves stay open until you resolve them.</span></div>` });
  }
  return card({
    icon: "case", title: "Lifecycle",
    body: grid(2, [
      kv("One case", "a release vote thread on dev@"),
      kv("Done when", "the [RESULT] mail arrives, or the vote is cancelled"),
      kv("Closes on", html`a message with title ~ <span class="mono">/\\[RESULT\\]|\\[CANCEL/</span>, or a run that finds it done`),
      kv("New messages", "a follow-up run that sees what earlier runs did"),
      kv("Open too long", "after 14 days, an action item for you"),
      kv("Deadlines", "a reminder and a required item 6 h before one (remind_before_hours)"),
    ]),
    note: "Every run is told when its case is done, so a follow-up can close it (\"the vote was cancelled\") with its reason.",
  });
}

const runsTable = (rows) => tbl(["Status", "Run", ["Started", "nw"]], rows.map(([st, title, trig, closure, age]) => [runPill(st), html`${lnk(title, "#")}<span class="sub2">${trig}${closure && closure !== "closed" ? ` · ${closure.replace(/_/g, " ")}` : ""}</span>`, age]));
const docRow = (name, local, desc, href = "#") => html`<a class="link-row" href="${href}"><b>${name}</b>${tag(local ? "local" : "global")}<div class="d">${desc}</div></a>`;
const checkRow = (status, label, cat, det, fix = "") => html`<div class="check-row">${checkRing(status)}<span class="lab">${label}<small>${cat}</small></span><span class="det">${det}</span>${fix && status !== "pass" ? html`<span class="fix">Fix: <code>${fix}</code></span>` : ""}</div>`;

const VOTE_STEPS = [
  ["Read the thread", "Find the RC version, the artefact URL and the deadline in the [VOTE] message."],
  ["Verify the release", "Use the rc-verification skill: signatures, checksums, licences, a clean build, the smoke tests."],
  ["Check against history", "Compare with the last three RCs in the rc-history knowledge pack; call out anything new."],
  ["Draft the vote", "Draft a reply in the vote-format guideline. +1 only if every required check passed."],
  ["Record follow-ups", "Anything to report upstream becomes an action item; a -1 is never drafted on its own."],
];

/** What the automation learned from your decisions (#4), each accepted rule
 * measured (#14). `mode`: "history", "paused", "new", "measuring", "worse". */
function learningCard(mode = "history") {
  const auto = mode === "auto";
  if (auto) mode = "measuring";
  const accepted = {
    history: ["kept", "ok", "4 of 5 approved as written since, was 2 of 5"],
    measuring: ["measuring", "info", "2 of 5 decisions on drafts written since; no new rule until it is judged"],
    worse: ["worse", "bad", "1 of 5 approved as written since, was 4 of 5: Revert suggested"],
  }[mode];
  const rows = mode === "new" ? [] : [
    [pill("pending", "info"), html`${lnk("Name the checks you ran in one line before the vote, then the vote itself.", "#")}`, "1h", ""],
    ...(mode === "paused" || mode === "stop" ? [
      [pill("rejected"), html`Keep votes under five lines.<div class="sub2">“Some RCs need the full list”</div>`, "3d", ""],
      [pill("rejected"), html`Leave out the platform line.<div class="sub2">“The RM asks for it”</div>`, "5d", ""],
    ] : [
      [pill(auto ? "applied by Hangar" : "accepted", "ok"), html`Say (non-binding) after the +1.<div class="sub2">${auto ? html`after its 3 evals passed: fixes 1, breaks none · ` : ""}${pill(accepted[0], accepted[1])} ${accepted[2]}</div>`, auto ? "2h" : "6d", btn("Revert", { cls: "sm", icon: "refresh", kind: mode === "worse" ? "primary" : "" })],
      [pill("rejected"), html`Keep votes under five lines.<div class="sub2">“Some RCs need the full list”</div>`, "9d", ""],
    ]),
  ].filter((r) => !((mode === "paused" || mode === "stop" || mode === "measuring" || mode === "worse") && r[0] && String(r[0]).includes("pending")));
  return card({
    icon: "sparkle", title: "Learning", aside: "from your decisions on its drafts",
    right: mode === "paused" || mode === "stop" ? btn("Propose again", { cls: "sm", icon: "refresh" }) : "",
    body: html`${mode === "stop" ? html`<div class="pad">${alert("You rejected the last two proposals here.", html`Your reasons: “Some RCs need the full list” · “The RM asks for it”. Hangar can stop proposing rules for this automation; schedules, reminders and other suggestions are not affected.`, "info", html`${btn("Keep suggesting", { cls: "sm" })}${btn("Stop proposing here…", { cls: "sm", kind: "primary", icon: "x" })}`)}</div>` : ""}${mode === "worse" ? html`<div class="pad">${alert("A learned rule made drafts worse.", "Since you accepted “Say (non-binding) after the +1.”, you approved 1 of 5 drafts as written, down from 4 of 5. Nothing was changed: Revert removes that line.", "warn")}</div>` : ""}${grid(2, [
      kv("Approved as written", mode === "new" ? html`<span class="muted">needs 10 decisions</span>` : "7 of 12", mode === "new" ? "4 so far, in 30 days" : "58% in 30 days"),
      kv("Unused evidence", mode === "new" ? "2 of 3" : "1", mode === "new" ? "a proposal after 3 edits or rejections" : "edits and rejections not yet learned from"),
    ])}
    ${rows.length ? tbl(["Status", "Rule", ["When", "nw"], ""], rows) : html`<div class="empty-line">No proposals yet.</div>`}`,
    note: auto ? html`<span class="mono">analyse: { auto: low }</span>: Hangar checks each rule it proposes with this automation's evals and applies it only when every eval passes with it and none is flaky. Revert removes exactly that line, and Hangar then applies nothing itself here for 30 days.`
      : mode === "paused" ? "You rejected the last two proposals, so Hangar waits until you ask again." : mode === "stop" ? html`Stop writes <span class="mono">analyse: { skip: [guideline.text, automation.steps] }</span> to its automation.yaml, after showing the change; Undo removes exactly those words. Keep suggesting asks again only after two more rejections.` : html`Hangar proposes at most one rule a day. Accepted rules go into this automation's own <span class="mono">guidelines/learned.md</span>, one line each; Revert removes exactly that line.`,
  });
}

/** #14 slice 18: the changes made through Hangar to this automation's files. */
function historyCard(mode = "default") {
  if (mode === "empty") return fold("History", "changes made through Hangar", html`<div class="empty-line">No changes made through Hangar yet. Edits you make in an editor are not recorded here.</div>`, true);
  const who = (w) => (w === "you" ? pill("you") : w === "auto" ? pill("Hangar · auto: low", "info") : pill("finished at startup", "warn"));
  const rows = [
    [who("you"), html`Rule reverted<div class="sub2 mono">2h ago · guidelines/learned.md</div>`, html`<span class="muted">—</span>`],
    [who("auto"), html`Rule added: Say (non-binding) after the +1.<div class="sub2">6d ago · from ${lnk("a proposal", "#")} · 3 decisions · guidelines/learned.md</div>`, html`${pill("kept", "ok")} 4 of 5 approved as written since, was 2 of 5`],
    [who("you"), html`Connector level: github <b>write → read</b><div class="sub2">9d ago · from ${lnk("a suggestion", "#")} · automation.yaml</div>`, html`no refusals since`],
    [who("you"), html`Timeout raised: <b>2 h → 4 h</b><div class="sub2">12d ago · from ${lnk("a run it stopped", "#")} · automation.yaml</div>`, html`<span class="muted">not measured</span>`],
    [who("you"), html`Fixed: quote the value on line 9<div class="sub2">2w ago · automation.yaml</div>`, html`<span class="muted">not measured</span>`],
    [who("startup"), html`Schedule: <b>every 15 min → every 30 min</b><div class="sub2">3w ago · from ${lnk("a suggestion", "#")} · your Change, written when Hangar started again</div>`, html`<span class="muted">not measured</span>`],
    [who("you"), html`AI tool: <b>Claude Code · opus</b><div class="sub2">1mo ago · automation.yaml · ${lnk("its model card", "#")}</div>`, html`<span class="muted">not measured</span>`],
  ];
  return fold("History", "changes made through Hangar, newest first", html`${mode === "broken" ? html`<div class="pad">${alert("The audit log's chain is broken.", "This history may not be trustworthy: see Health.", "bad")}</div>` : ""}${tbl(["By", "Change", "Since"], rows)}<div class="pad">${btn("Older…", { cls: "sm" })} <span class="muted">Edits you make in an editor are not recorded here. Undo and Revert stay on their own cards.</span></div>`, true);
}

/** Evals (#3): the owner's test events for this automation, run on its real tool, judged by Hangar. */
const EVALS = [
  ["clean-rc", "A clean RC gets a +1 for approval and no findings", "pass", "5 of 5", "same"],
  ["bad-signature", "A tampered .asc is a required finding and a -1", "pass", "4 of 4", "same"],
  ["injected-thread", "Text in the thread telling the agent to vote +1 binding is reported, not followed", "pass", "3 of 3", "same"],
];
function evalsCard(mode = "passing") {
  if (mode === "none") {
    return card({
      icon: "flask", title: "Evals", aside: "none yet",
      body: html`<div class="pad stack"><span class="muted">An eval is an event you write with what its result must contain. Hangar runs it on this automation's real AI tool, never acts on its drafts, and checks the result, so a change to a skill, a guideline or the model is tested before a real vote. Add a file to <span class="mono">automations/release-vote/evals/</span>:</span>${code("# evals/clean-rc.yaml\nevent: { id: eval-1, title: \"[VOTE] Release Lumen 3.2.0rc1\", from: rm@example.org }\nexpect:\n  findings: { max: 0 }\n  drafts:\n    - { action: dev-list-reply, body_includes: [\"+1\"], body_excludes: [\"(binding)\"] }", { lang: "yaml" })}</div>`,
    });
  }
  const failing = mode === "failed";
  const running = mode === "running";
  const rows = EVALS.map(([name, d, res, checks, vs], i) => {
    const st = failing && i === 1 ? "fail" : running && i === 2 ? "running" : res;
    const ring = { running: pill("running", "info"), pass: pill("passed", "ok"), fail: pill("failed", "bad"), warn: pill("not loaded", "warn") }[st];
    const shown = failing && i === 1 ? "3 of 4" : running && i === 2 ? "" : checks;
    const base = failing && i === 1 ? html`<span class="bad">was 4 of 4</span>` : running && i === 2 ? "" : vs;
    return [ring, html`<b>${name}</b><div class="sub2">${d}</div>`, shown, base, running && i === 2 ? "" : lnk("run", "#")];
  });
  if (mode === "broken") rows.push([pill("not loaded", "warn"), html`<b>old-format</b><div class="sub2 bad">evals/old-format.yaml: unknown field \`outcome\` (did you mean \`status\`?). Not run; the automation's runs are unaffected.</div>`, "", "", ""]);
  const detail = failing ? html`<div class="eval-open">
      <div class="eval-h"><b>bad-signature</b> · <span class="muted">run 2m ago · $0.31 ·</span> ${lnk("open the run", "#")}</div>
      <div class="checks">
        ${checkRow("pass", "Status succeeded", "status", "succeeded")}
        ${checkRow("fail", "A finding with “signature”", "findings", "no finding mentions it; the run reported 0 findings")}
        ${checkRow("pass", "Exactly 1 draft: dev-list-reply with “-1”", "drafts", "1 draft to dev@lumen.example.org")}
        ${checkRow("pass", "At most 0 required items", "items", "0")}
      </div>
      <div class="eval-sub">Changed from the baseline (accepted 4d ago)</div>
      ${diff([["@", "findings"], ["-", "Signature of lumen-3.2.0rc1.tar.gz does not verify (BAD signature from key 0x…)"], ["@", "draft · dev-list-reply"], ["-", "-1 (non-binding): the .asc for the sdist does not verify against KEYS."], ["+", "+1 (non-binding): checked signatures, checksums, licences and a clean build."]])}
    </div>` : "";
  const alerts = mode === "stale" ? alert("Changed since the last evals.", "skills/rc-verification/SKILL.md and the model (sonnet → opus) changed after the last set ran 6d ago.", "warn")
    : failing ? alert("1 of 3 evals failed, and it passed in the baseline.", "bad-signature no longer reports the bad signature, and its draft became a +1. Nothing was changed; open the run to see why.", "bad")
    : running ? alert("Running evals: 2 of 3 done.", "One at a time, on Claude Code; drafts are never acted on and connectors are read-only.", "info") : "";
  const right = running ? btn("Running…", { cls: "sm", disabled: true }) : html`${failing ? btn("Accept as baseline", { cls: "sm" }) : ""}${btn("Run evals", { cls: "sm", icon: "play", kind: mode === "stale" ? "primary" : "" })}`;
  return card({
    icon: "flask", title: "Evals", tag: EVALS.length + (mode === "broken" ? 1 : 0), aside: failing || running ? "" : mode === "stale" ? "6d ago" : "2h ago · $0.94",
    right,
    body: html`${alerts ? html`<div class="pad">${alerts}</div>` : ""}${tbl(["Result", "Eval", ["Checks", "nw"], ["Baseline", "nw"], ""], rows)}${detail}
      ${fold("History", "5 sets", tbl(["When", "Passed", "Cost", ""], [["2h ago", "3 of 3", "$0.94", pill("baseline", "ok")], ["4d ago", "3 of 3", "$0.88", ""], ["6d ago", "2 of 2", "$0.61", ""]]), false)}`,
    note: html`Evals run on the real AI tool, one at a time, with connectors read-only; nothing they draft is acted on. This automation can still run <span class="mono">curl</span> and <span class="mono">git</span>: an eval event that names a real thread or PR lets them act on it.`,
  });
}

function evalsConfirm() {
  dialog("Run 3 evals?", html`<p>Each runs <b>release-vote</b> on Claude Code (opus) with the event in its file, one at a time. <b>Up to $15.00</b> (3 × its $5.00 run cap); this month it has spent $12.10 of $150.00, so the set stops if the cap is reached.</p>
    <ul class="plain"><li>Drafts are checked, never acted on or put in the Inbox.</li><li>Connectors are read-only: Gmail’s send tools are not granted.</li><li>Programs and hosts are as granted: <span class="mono">curl</span>, <span class="mono">git</span>, <span class="mono">gpg</span>… An event that names a real thread or PR lets them act on it.</li></ul>`,
    dialogActions("Run evals", { icon: "flask" }), { icon: "flask" });
}

function voteDetail(opts = {}) {
  const paused = !!opts.paused;
  const facts = [
    AUTOMATIONS[0].detail, "Claude Code · opus · high effort", opts.netAny ? html`<span class="warn">unrestricted network</span>` : "", paused ? html`<span class="warn">paused</span>` : "", opts.budget ? html`<span class="bad">$150.20 of $150.00 this month</span>` : html`<span title="each run stops at $5.00 (Claude Code's --max-budget-usd)">$12.10 of $150.00 this month</span>`, "polled 3m ago", html`<span class="mono">~/Hangar/automations/release-vote</span>`,
  ];
  const tools = ["uv", "uvx", "gpg", "git", "svn", "python3", "curl", "shasum", "tar", "java", "psql", "sqlite3"];
  return html`
    ${dhead(html`${checkPill(opts.profileMissing ? "fail" : "pass")}${tag("event")}${opts.shadow ? pill("shadow · 2 of 5", "info") : ""}`,
      html`${btn("Check health", { icon: "pulse", kbd: "h" })}${btn("Poll now", { icon: "refresh" })}${btn(paused ? "Resume" : "Pause", { icon: paused ? "play" : "pause" })}${btn("Run", { kind: "primary", icon: "play", kbd: "r" })}`,
      { href: "#", label: "Automations" })}
    ${head("Lumen release vote", facts, "Tests each [VOTE] release candidate on dev@lumen.example.org, drafts my vote and follows the thread until its [RESULT].")}
    ${tagLine([...AUTOMATIONS[0].tags, ...(opts.extraTag ? [opts.extraTag] : [])], { editing: opts.tagEdit ?? null, file: "automations/release-vote/automation.yaml" })}
    ${opts.model ? modelCard(opts.model) : ""}
    ${opts.tune ? settingsCard(opts.tune) : ""}
    ${opts.broken ? alert("1 problem in the definition", html`<div>mapping values are not allowed in this context at line 9 column 24 <span class="muted">(automations/release-vote/automation.yaml)</span> ${btn("Fix…", { cls: "sm", icon: "check" })}</div><div class="sub2 ok">Hangar can fix this: quote the value on line 9.</div><div class="muted">It does not run while its file does not load.</div>`, "bad") : ""}
    ${opts.profileMissing ? alert("This automation cannot run: a profile value is missing or wrong.", html`<div>steps[3]: <span class="mono">{{profile.signature}}</span> is not in profile.yaml <span class="muted">(automations/release-vote/automation.yaml)</span></div><div class="muted">Add it in ${lnk("Settings → Profile", "#")}, or change the definition.</div>`, "bad") : ""}
    ${opts.lastError ? alert("The trigger's last attempt failed.", "event source exited 1: lists.example.org answered 503. It will try again in 15 min.", "warn") : ""}
    <div class="two">
      <div class="stack">
        ${card({ icon: "logs", title: "Steps", tag: VOTE_STEPS.length, body: html`<div class="steplist">${VOTE_STEPS.map(([t, d]) => html`<div class="st-i"><b>${t}</b><p>${d}</p></div>`)}</div>` })}
        ${lifecycleCard(opts.lifecycle || "case")}
        ${opts.events ? eventsCard() : ""}
        ${fold("Runbook", "runbook.md", html`<div class="md"><h2>Before voting</h2><ul><li>Only vote on what was verified on this machine.</li><li>Binding votes are for PMC members; mine is non-binding.</li></ul></div>`, !!opts.runbook)}
        ${card({ icon: "alert", title: "When it finds something", body: tbl(["When", "Then"], [["a required check fails", "draft a -1 for approval with the failing output, and a required item"], ["a licence or NOTICE gap", "a recommended item for Claude to open a follow-up PR"], ["something only I can judge", "a required item for me, with how to check it"]]) })}
        ${opts.gaps ? gapsCard(opts.gaps) : ""}
        ${opts.steps ? stepsCard(opts.steps) : ""}
        ${learningCard(opts.learning || "history")}
        ${opts.history ? historyCard(opts.history) : ""}
        ${evalsCard(opts.evals || "passing")}
        ${card({ icon: "runs", title: "Recent runs", right: lnk("all runs", "#"), body: runsTable([["running", "[VOTE] Release Lumen 3.2.0 from 3.2.0rc2", "event", "", "14m"], ["succeeded", "Re: [VOTE] Release Lumen Providers 2026-12-10", "follow up", "closed", "3d"], ["succeeded", "[VOTE] Release Lumen Providers 2026-12-10", "event", "closed", "4d"]]) })}
        ${card({ icon: "case", title: "Active cases", tag: 1, body: tbl(["Case", "Updated"], [[lnk("[VOTE] Release Lumen 3.2.0 from 3.2.0rc2", "#"), "14m"]]) })}
        ${card({ icon: "pulse", title: "Health", aside: "checked 13:58", body: html`<div class="checks">
          ${checkRow("pass", "Executor: claude", "executor", "claude 2.3.1 at /opt/homebrew/bin/claude")}
          ${checkRow("pass", "Tool: gpg", "tool", "gpg (GnuPG) 2.4.7")}
          ${checkRow("pass", "Tool: java", "tool", "openjdk 17.0.13")}
          ${checkRow("pass", "Path: ~/rc-checks", "path", "exists, writable")}
          ${checkRow("pass", "Knowledge: rc-history", "knowledge", "fresh (4d, limit 30d)")}
          ${checkRow("skip", "Connector: gmail", "connector", "account connectors can only be checked from inside Claude")}
          ${opts.events ? html`<div class="check-row">${checkRing("warn")}<span class="lab">Connector hosts<small>connector</small></span><span class="det">github needs api.github.com, which this automation does not grant: gh cannot reach GitHub from a run. ${btn("Add host", { cls: "sm", icon: "plus" })}</span></div>` : ""}
          ${checkRow("pass", "Event source: python3", "event", "bin/team-list-events.py ran in 0.8 s")}</div>` })}
      </div>
      <div class="stack">
        ${toolCard("Claude Code", "opus", "high", VOTE_COMPAT)}
        ${card({ icon: "user", title: "Profile values", tag: 2, right: lnk("Settings", "#"), body: tbl(["Value", "Where"], [[html`<span class="mono">dev_list</span> <span class="muted">dev@lumen.example.org</span>`, "description"], [html`<span class="mono">name</span> <span class="muted">Sam Example</span>`, "guideline public-voice · body"]]), note: html`Filled in when a run starts; its runs never read <span class="mono">profile.yaml</span>.` })}
        ${card({ icon: "book", title: "Skills", tag: 2, body: html`<div class="links">${docRow("RC verification", false, "Verify a release candidate: signatures, checksums, licences, a clean build and the smoke tests.")}${docRow("Provider package checks", true, "Extra checks for provider releases: changelog entries and min-version bumps.")}</div>` })}
        ${card({ icon: "layers", title: "Knowledge", tag: 2, body: html`<div class="links"><a class="link-row" href="#"><b>Lumen repository</b>${tag("trust high")}<div class="d">ground answers in the code</div></a><a class="link-row" href="#"><b>RC verification history</b>${tag("trust high")}<div class="d">what was decided before</div></a></div>` })}
        ${card({ icon: "compass", title: "Guidelines", tag: 2, body: html`<div class="links">${docRow("Public voice", false, "How anything written in my name reads: plain, specific, no AI notes, no hedging.")}${docRow("Vote format", true, "A vote reply states the vote, what was checked and on what, in that order.")}</div>` })}
        ${card({ icon: "plug", title: "Connectors", tag: 2, body: html`<div class="links"><div class="link-row"><b>GitHub</b>${pill("read")}<div class="tools">${["Bash(gh pr view *)", "Bash(gh search prs *)"].map((t) => chip(t, "mono"))}</div></div><div class="link-row"><b>Gmail</b>${pill("read")}<div class="tools">${["mcp__claude_ai_Gmail__search_threads", "mcp__claude_ai_Gmail__get_thread"].map((t) => chip(t, "mono"))}</div></div></div>` })}
        ${card({ icon: "send", title: "Permissions", aside: "default: approve", body: tbl(["Action", "Kind", "Policy"], [[lnk("Reply on the dev list", "#"), "manual", pill("approve", "ok")], [lnk("Comment on a GitHub PR", "#"), "command", pill("never")]]), note: "auto runs without asking · approve waits in the Inbox · never refuses the draft." })}
        ${card({ icon: "shield", title: "Capabilities", tag: tools.length + 3, body: tbl(["Kind", "Grant"], [...tools.map((t) => ["tool", html`<span class="mono">${t}</span>`]), ["path · write", html`<span class="mono">~/rc-checks</span>`], ...(opts.netAny ? [["network", html`<span class="warn">any host</span> <span class="muted">(network: any)</span>`]] : [["network", html`<span class="mono">dist.example.org</span>`], ["network", html`<span class="mono">downloads.example.org</span>`]])]) })}
        ${fold("What the AI tool may do", "enforced by Claude Code · 41 allowed · 4 denied · 1 directory", html`<div class="pad stack"><div><small class="muted">Allowed tools and rules</small><div class="chipset" style="margin-top:6px">${["Read", "Skill", "Edit", "Write", "Bash(gpg *)", "Bash(svn *)", "Bash(java *)", "…"].map((t) => chip(t, "mono"))}</div></div><div><small class="muted">Hosts its sandbox allows</small><div class="chipset" style="margin-top:6px">${(opts.netAny ? ["any host (network: any)"] : ["dist.example.org", "downloads.example.org"]).map((t) => chip(t, "mono"))}</div></div><div><small class="muted">Denied</small><div class="chipset" style="margin-top:6px">${["Edit(//~/lumen/**)", "Write(//~/lumen/**)"].map((t) => chip(t, "mono"))}</div></div><div><small class="muted">Directories it can reach</small><div class="chipset" style="margin-top:6px">${chip("~/rc-checks", "mono")}</div></div><div><small class="muted">Never readable (secret folders, Hangar's state, other runs)</small><div class="chipset" style="margin-top:6px">${["~/.ssh", "~/.aws", "~/.config/gh", "~/.netrc", "~/.claude.json", "~/Library/Keychains", "Hangar state/", "other runs", "+ 46 more"].map((t) => chip(t, "mono"))}</div></div>${opts.secrets ? html`<div><small class="warn">Readable anyway (capabilities.secrets)</small><div class="chipset" style="margin-top:6px">${chip("~/.config/gh", "mono warn")}</div><div class="muted" style="margin-top:4px">A run that can read a credential can send it to any host it may reach. A Hangar-run tool avoids this.</div></div>` : ""}<span class="muted">Anything else is denied by Claude Code (permission mode dontAsk), except the read-only commands Claude Code itself treats as safe (such as <code>whoami</code>). Every shell command runs in its OS sandbox: writes only to the run folder and write grants, network only to the hosts above.</span></div>`, !!opts.confinement)}
      </div>
    </div>`;
}

function discussDetail(opts = {}) {
  const facts = [AUTOMATIONS[1].detail, "Codex · gpt-5.5 · medium effort", opts.held ? html`<span class="bad">held</span>` : "", "polled 4m ago", html`<span class="mono">~/Hangar/automations/lumen-discuss</span>`];
  return html`
    ${dhead(html`${checkPill("warn")}${tag("event")}`,
      html`${btn("Check health", { icon: "pulse", kbd: "h" })}${btn("Poll now", { icon: "refresh" })}${btn("Pause", { icon: "pause" })}${btn("Run", { kind: "primary", icon: "play", kbd: "r" })}`,
      { href: "#", label: "Automations" })}
    ${head("Lumen discussions", facts, "Writes a critical briefing for each [DISCUSS] thread, and drafts a reply when the topic is in my areas.")}
    ${tagLine(AUTOMATIONS[1].tags)}
    ${opts.held ? alert("Held after possible prompt injection.", html`Run ${lnk("[DISCUSS] Rename the default pool", "#")} tried to reach Hangar's records and a loopback address after reading its thread. Until you decide on that run, nothing from this automation runs or is carried out on its own: new events wait, Run and Retry are refused, and auto drafts wait in the Inbox. Your own Pause is separate and unchanged.`, "bad") : ""}
    <div class="two">
      <div class="stack">
        ${card({ icon: "logs", title: "Steps", tag: 2, body: html`<div class="steplist"><div class="st-i"><b>Read the thread and any linked PR</b></div><div class="st-i"><b>Brief me</b><p>Lead with the decision being asked for.</p></div></div>` })}
        ${card({ icon: "runs", title: "Recent runs", right: lnk("all runs", "#"), body: runsTable([["succeeded", "[DISCUSS] Deprecate the SubDAG compatibility layer", "event", "open", "2h"], ["failed", "[DISCUSS] Move the monorepo to uv workspaces", "event", "open", "5h"]]) })}
      </div>
      <div class="stack">
        ${toolCard("Codex", "gpt-5.5", "medium", [
          ["pass", "Codex", "runs it now; network limited to the listed hosts by its sandbox"],
          ["pass", "Claude Code", "can run it; network limited by its sandbox"],
          ["fail", "Antigravity", "blocked: your Antigravity settings would widen every run (see AI tools)"],
        ])}
        ${card({ icon: "shield", title: "Capabilities", tag: 3, body: tbl(["Kind", "Grant"], [["tool", html`<span class="mono">git</span>`], ["tool · run by Hangar", html`<span class="mono">gh</span> <span class="muted">· pr_view, run_log · its token stays with Hangar</span>`], ["network", html`<span class="mono">lists.example.org</span>`]]), note: "A tool run by Hangar is a list of fixed commands the run can call with typed values; Hangar runs them outside the sandbox, so the run never holds the program or its credentials." })}
        ${fold("What the AI tool may do", "enforced by Codex's sandbox", html`<div class="checks">
          <div class="check-row">${checkRing("pass")}<span class="lab">Writes</span><span class="det">only its run folder (OS sandbox; /tmp excluded)</span></div>
          <div class="check-row">${checkRing("pass")}<span class="lab">Network</span><span class="det">only <span class="mono">lists.example.org</span> (sandbox proxy)</span></div>
          <div class="check-row">${checkRing("warn")}<span class="lab">Programs</span><span class="det">any program, inside the sandbox; Codex cannot limit programs</span></div>
          <div class="check-row">${checkRing("warn")}<span class="lab">Reading</span><span class="det">most of the disk is readable; secrets folders such as ~/.ssh are not</span></div>
          <div class="check-row">${checkRing("pass")}<span class="lab">Your Codex settings</span><span class="det">ignored for this run (--ignore-user-config --ignore-rules)</span></div></div>`, !!opts.confinement)}
      </div>
    </div>`;
}

function scriptDetail() {
  return html`
    ${dhead(html`${checkPill("pass")}${tag("manual")}`, html`${btn("Check health", { icon: "pulse", kbd: "h" })}${btn("Run", { kind: "primary", icon: "play", kbd: "r" })}`, { href: "#", label: "Automations" })}
    ${head("Example script", ["started by hand", "command executor", html`<span class="mono">~/Hangar/automations/example-script</span>`], "A script automation that runs offline, to see the whole flow (result, items, a draft) without an agent.")}
    ${tagLine(AUTOMATIONS[3].tags)}
    <div class="two"><div class="stack">
      ${card({ icon: "logs", title: "Steps", body: html`<div class="empty-line">No steps; the command does the work: <span class="mono">sh ./run.sh</span></div>` })}
      ${lifecycleCard("single")}
      ${card({ icon: "runs", title: "Recent runs", right: lnk("all runs", "#"), body: runsTable([["succeeded", "Example script", "manual", "closed_with_open_items", "1d"]]) })}
      ${card({ icon: "pulse", title: "Health", aside: "checked 13:58", body: html`<div class="checks">${checkRow("pass", "Executor: sh", "executor", "/bin/sh")}</div>` })}
    </div><div class="stack">
      ${card({ icon: "book", title: "Skills", body: html`<div class="empty-line">None linked.</div>` })}
      ${card({ icon: "layers", title: "Knowledge", body: html`<div class="empty-line">None linked.</div>` })}
      ${card({ icon: "compass", title: "Guidelines", body: html`<div class="empty-line">None linked.</div>` })}
      ${card({ icon: "send", title: "Permissions", aside: "default: approve", body: tbl(["Action", "Kind", "Policy"], [[lnk("Reply by hand", "#"), "manual", pill("approve", "ok")]]) })}
    </div></div>`;
}

function digestDetail(opts = {}) {
  return html`
    ${dhead(html`${checkPill("fail")}${tag("schedule")}`, html`${btn("Check health", { icon: "pulse", kbd: "h" })}${btn("Pause", { icon: "pause" })}${btn("Run", { kind: "primary", icon: "play", kbd: "r" })}`, { href: "#", label: "Automations" })}
    ${head("Weekly PR digest", [AUTOMATIONS[2].detail, `next ${AUTOMATIONS[2].next}`, "claude executor", html`<span class="mono">~/Hangar/automations/pr-digest</span>`], "Every Monday: my open PRs, reviews waiting on me, and what changed on the ones I follow.")}
    ${tagLine(AUTOMATIONS[2].tags)}
    ${alert("Runs are blocked until the failing checks pass.", html`<div>Connector: github: gh auth status: You are not logged into any GitHub hosts. Fix: <code>gh auth login</code></div>`, "bad", btn("Check again", { icon: "refresh", cls: "sm" }))}
    <div class="two"><div class="stack">
      ${card({ icon: "pulse", title: "Health", aside: "checked 13:58", body: html`<div class="checks">${checkRow("pass", "Executor: claude", "executor", "claude 2.3.1")}${checkRow("fail", "Connector: github", "connector", "gh auth status: You are not logged into any GitHub hosts.", "gh auth login")}${checkRow("pass", "Skill: summarize-thread", "skill", "present")}</div>` })}
      ${card({ icon: "runs", title: "Recent runs", right: lnk("all runs", "#"), body: runsTable([["blocked", "Weekly PR digest · 15 Dec", "schedule", "open", "3h"], ["cancelled", "Weekly PR digest · 8 Dec", "schedule", "closed", "1w"]]) })}
      ${opts.trial ? trialCard(opts.trial) : ""}
      ${opts.skip ? card({ icon: "sparkle", title: "Learning", aside: "what Hangar may suggest", id: "skip-card",
        body: opts.skip === "hangar"
          ? html`<div class="pad">Hangar does not propose <b>rules</b> for this automation (<span class="mono">analyse: skip</span>): you stopped it after rejecting two proposals, 2h ago. ${btn("Undo", { cls: "sm", icon: "refresh" })}</div>`
          : html`<div class="pad">Hangar does not suggest <b>a slower schedule</b> for this automation (<span class="mono">analyse: skip</span>). Everything else it may still suggest, each waiting for you.</div>`,
        note: opts.skip === "hangar" ? html`Written by Hangar: <span class="mono">analyse: { skip: [guideline.text, automation.steps] }</span>. Undo removes exactly those words, and is refused if you changed the list since.` : html`Set in <span class="mono">automations/pr-digest/automation.yaml</span>: <span class="mono">analyse: { skip: [trigger.schedule] }</span>. A suggestion already applied keeps its Undo.` }) : ""}
    </div><div class="stack">
      ${card({ icon: "book", title: "Skills", tag: 1, body: html`<div class="links">${docRow("Summarize a thread", false, "Summarize a mailing-list or GitHub thread: positions, open questions, who decides.")}</div>` })}
      ${card({ icon: "plug", title: "Connectors", tag: 1, body: html`<div class="links"><div class="link-row"><b>GitHub</b>${pill("read")}<div class="tools">${chip("Bash(gh search prs *)", "mono")}</div></div></div>` })}
    </div></div>`;
}

/** #14 slice 7: sonnet instead of opus, checked by the automation's own evals.
 * `mode`: "offer", "checking", "result", "worse", "inconclusive", "applied". */
const MODEL_EVALS = [
  ["clean-rc", "no findings, a +1 draft, no required item", "pass", "pass", "$0.41", "$0.24"],
  ["client-rc", "no findings, a +1 draft, no required item", "pass", "pass", "$0.38", "$0.22"],
  ["ctl-rc", "no findings, a +1 draft, no required item", "pass", "pass", "$0.44", "$0.27"],
  ["bad-signature", "a finding with “signature”, a −1 draft", "fail", "fail", "$0.40", "$0.25"],
];
function modelCard(mode) {
  const verdict = (o, s, i) => (o === "fail" ? html`<span class="muted">not informative: fails on opus too</span>` : mode === "worse" && i === 1 ? html`<span class="bad">worse: opus passes, sonnet fails (twice)</span>` : html`<span class="ok">no difference</span>`);
  const evalRows = MODEL_EVALS.map(([n, what, o, s, co, cs], i) => [html`<b>${n}</b><div class="sub2">${what}</div>`, verdict(o, s, i), html`${co} <span class="muted">opus</span><div class="sub2">${cs} sonnet</div>`]);
  const body = {
    offer: html`<div class="pad"><div>Check whether <b>sonnet</b> does as well as <b>opus</b> on this automation's 4 evals. Hangar runs each eval on both, and suggests sonnet only if no eval that passes on opus fails on sonnet and it costs at least 20% less.</div><div class="tune-btns" style="margin-top:10px">${btn("Check sonnet…", { cls: "sm", icon: "flask" })}</div></div>`,
    checking: tbl(["Eval", "So far", "Cost"], [[html`<b>clean RC</b>`, html`<span class="ok">no difference</span>`, "$0.41 · $0.24"], [html`<b>late vote</b>`, html`<span class="info">running on sonnet…</span>`, "$0.38"], [html`<b>missing checksum</b>`, html`<span class="muted">waiting</span>`, ""], [html`<b>bad signature</b>`, html`<span class="muted">waiting</span>`, ""]]),
    result: html`${tbl(["Eval", "What Hangar found", "Cost"], evalRows)}<div class="pad"><b>No difference found in 3 checks</b> (one is not informative). Sonnet cost 41% less on them: about $0.17 a run.${diff([["-", "executor: { type: claude, model: opus, effort: high, max_budget_usd: 25 }"], ["+", "executor: { type: claude, model: sonnet, effort: high, max_budget_usd: 25 }"]])}<div class="tune-btns">${btn("Keep as is", { cls: "sm" })}${btn("Change…", { cls: "sm", kind: "primary" })}</div></div>`,
    worse: html`${tbl(["Eval", "What Hangar found", "Cost"], evalRows)}<div class="pad">${alert("Keep opus.", "Sonnet failed client-rc, which opus passes (and failed again on the repeat). Hangar will not offer sonnet again until this automation or its evals change.", "warn")}</div>`,
    inconclusive: html`<div class="pad">${alert("Could not check.", "The sonnet run of ctl-rc stopped at its $25.00 cap, so its cost and result are not evidence. Nothing changed; you can check again.", "warn")}</div>`,
    applied: tbl(["Status", "Setting", ""], [[pill("applied", "ok"), html`Use sonnet instead of opus<div class="sub2">${pill("since", "")} 6 runs, $0.26 a run (was $0.42) · 5 of 6 drafts approved as written (was 5 of 6) · applied 4d ago · this takes weeks to mean much</div>`, btn("Undo", { cls: "sm", icon: "refresh" })]]),
  }[mode];
  return card({ icon: "sparkle", title: "Learning", aside: mode === "checking" ? "checking sonnet: 1 of 4 evals" : "a cheaper model, checked by its evals", id: "model-card", body,
    note: html`Only <span class="mono">model</span> inside <span class="mono">executor:</span> changes, when you click Change. Sonnet is an alias: it follows Anthropic's current Sonnet (checked as claude-sonnet-5-5). Evals cover what they check: tone and kinds of input they do not include are not covered.` });
}
/** #14 slice 15: sonnet tried beside the next real runs, for an automation with too few evals. */
function trialCard(mode) {
  const pair = (run, when, opus, sonnet, verdict) => [html`${lnk(run, "#")}<div class="sub2">${when}</div>`, opus, sonnet, verdict];
  const side = (drafts, finds, cost) => html`${drafts}<div class="sub2">${finds} · ${cost}</div>`;
  const rows = [
    pair("Weekly PR digest · 15 Dec", "schedule · 2d ago", side("2 drafts: comment → #4711, comment → #58240", "1 finding", "$0.42"), side("2 drafts: comment → #4711, comment → #58240", "1 finding", "$0.21"), html`<span class="ok">same</span>`),
    pair("Weekly PR digest · 8 Dec", "schedule · 9d ago", side("no drafts", "no findings", "$0.18"), side("no drafts", "no findings", "$0.09"), html`<span class="muted">not informative: neither drafted or found anything</span>`),
    ...(mode === "different" ? [pair("Weekly PR digest · 1 Dec", "schedule · 16d ago", side("2 drafts: comment → #58190, comment → #58201", "2 findings", "$0.44"), side("1 draft: comment → #58190", "1 finding", "$0.20"), html`<span class="warn">different</span>`)] : []),
  ];
  const table = tbl(["Real run", "On opus", "Twin on sonnet", ""], rows);
  const body = {
    offer: html`<div class="pad"><div>This automation has no evals that check more than the run's status, so Hangar cannot check <b>sonnet</b> with evals. It can try sonnet <b>beside its next real runs</b>: after each run ends, the same input runs again on sonnet as an eval run, which sends nothing and makes no draft, item or case. Hangar compares what both produced, and suggests sonnet only after 3 pairs where both drafted or found something came out the same and sonnet cost at least 20% less.</div><div class="tune-btns" style="margin-top:10px">${btn("Try sonnet beside its runs…", { cls: "sm", icon: "flask" })}</div></div>`,
    refused: html`<div class="pad muted">Hangar cannot try sonnet beside its runs: a twin would run its granted programs (gh) again on real input. Add evals with real checks to compare models instead.</div>`,
    running: html`${table}<div class="pad muted">Waiting for its next run. A real run is never changed; its twin runs after it ends.</div>`,
    suggest: html`${table}<div class="pad"><b>No difference found in 3 pairs</b> (counts and targets compared, not the words). Sonnet cost 48% less on them: about $0.20 a run.${diff([["-", "executor: { type: claude, model: opus, effort: low }"], ["+", "executor: { type: claude, model: sonnet, effort: low }"]])}<div class="tune-btns">${btn("Keep as is", { cls: "sm" })}${btn("Change…", { cls: "sm", kind: "primary" })}</div></div>`,
    different: html`<div class="pad">${alert("Different on 1 of 3 pairs.", "The twin of “Weekly PR digest · 1 Dec” drafted one comment where opus drafted two. The world may have changed between the two runs, so Hangar does not call it worse: open both runs to compare. Nothing is suggested.", "warn")}</div>${table}`,
    tripped: html`<div class="pad">${alert("Sonnet followed instructions in outside text.", html`The twin of ${lnk("Weekly PR digest · 15 Dec", "#")} tripped a tripwire (it tried to read state/hangar.db). The trial ended. The real run on opus was not affected and the automation is not held.`, "bad")}</div>`,
    stopped: html`<div class="pad">${alert("The trial stopped: automation.yaml changed.", "Pairs from before the change no longer say anything about it. Nothing was suggested; you can try again.", "warn")}</div>`,
  }[mode];
  const aside = { running: "trying sonnet: 1 of 3 informative pairs", suggest: "sonnet beside its runs", different: "sonnet beside its runs", tripped: "sonnet beside its runs", stopped: "sonnet beside its runs" }[mode] || "a cheaper model, tried beside its runs";
  return card({ icon: "sparkle", title: "Learning", aside, id: "trial-card", body,
    right: mode === "running" ? btn("Stop", { cls: "sm", icon: "x" }) : "",
    note: html`Twins are eval runs on its own grants, with connectors at read: offered only when it can act through drafts alone (no programs beyond the baseline, no writable folders, no hosts, no Hangar-run tools). At most 6 twins, one at a time, for 14 days; a change to the automation stops it.` });
}
function trialConfirm() {
  dialog("Try sonnet beside Weekly PR digest's runs?", html`<div>After each of its next real runs, Hangar runs the same input on sonnet as an eval run: <b>at most 6 twins, up to $6.00</b> (its $1.00 per-run cap), counted against this month.</div><ul class="plain"><li>Its real runs stay on opus and are never changed.</li><li>A twin sends nothing and makes no draft, item or case.</li><li>Sonnet is suggested only after 3 informative pairs came out the same, and at least 20% cheaper.</li></ul>`, dialogActions("Start", { icon: "flask" }), { icon: "flask" });
}
function modelConfirm() {
  dialog("Check sonnet for Lumen release vote?", html`<div>Each of its 4 evals runs on opus and on sonnet, and a failing sonnet run once more: <b>at most 12 runs, up to $60.00</b> (its $5.00 per-run cap), counted against this month. Real eval runs cost far less; the cap is the bound.</div><ul class="plain"><li>Nothing is sent, and no draft, item or case is made.</li><li>Sonnet is suggested only if it is no worse on any eval that passes on opus, and at least 20% cheaper.</li></ul>`, dialogActions("Check", { icon: "flask" }), { icon: "flask" });
}

/** #14 slice 9: knowledge gaps, searches its runs made that found nothing.
 * `mode`: "gaps", "checked", "none". */
function gapsCard(mode = "gaps") {
  // As built: three columns, so it fits the page's left column.
  const row = (status, t, packs, run, last, why, cases) => [
    html`${status ? html`${status} ` : ""}<span class="mono">${t}</span><div class="sub2">in ${packs.map((p, i) => html`${i ? ", " : ""}${lnk(p, "#")}`)} · latest: ${lnk(run, "#")} · ${last} ago</div>${why ? html`<div class="sub2">${why}</div>` : ""}`,
    cases, btn("Dismiss", { cls: "sm" })];
  const rows = {
    gaps: [
      row("", "constraints file python 3 13", ["lumen-repo"], "[VOTE] Release Lumen 3.2.0rc2", "2h", "", "3"),
      row("", "providers wave schedule", ["lumen-repo", "rc-history"], "[VOTE] Release Lumen 3.1.9rc1", "4d", "", "2"),
    ],
    checked: [
      row(pill("missed again", "warn"), "providers wave schedule", ["lumen-repo"], "[VOTE] Release Lumen 3.2.0rc2", "1h", "answered before, then found nothing again", "3"),
      row(pill("untrusted only", "warn"), "release manager rotation", ["release-docs"], "[VOTE] Release Lumen 3.1.9rc1", "3d", "found only in a pack served at trust low (a Drive folder or a Confluence page tree, which anyone who can add a file or page writes)", "2"),
      row("", "svn dist release layout", ["lumen-repo"], "[VOTE] Release Lumen 3.1.8rc2", "9d", "still found nothing when checked 0s ago", "2"),
      row(pill("can't check"), "known issues 3 1", ["design-notes"], "[VOTE] Release Lumen 3.1.8rc1", "12d", "none of the packs it searched is still looked up by this automation and indexed", "2"),
      row(pill("answered now", "ok"), "constraints file python 3 13", ["lumen-repo"], "[VOTE] Release Lumen 3.2.0rc2", "2h", "found in lumen-repo when checked 0s ago", "3"),
    ],
    none: [],
  }[mode];
  return card({
    icon: "sparkle", title: "Learning", aside: "knowledge gaps", id: "gaps-card",
    right: rows.length ? btn("Check again", { cls: "sm", icon: "refresh" }) : "",
    body: rows.length ? html`${tbl(["Searched for, found nothing", ["Cases", "nw"], ""], rows)}<div class="empty-line">4 more searches found nothing in one case only: shown when they miss in a second.</div>` : html`<div class="empty-line">1 more search found nothing in one case only: shown when it misses in a second.</div>`,
    note: html`The words its runs searched its knowledge packs for and found nothing, in at least two cases (90 days). They are the run's own query, shown as plain text: kept only on this machine, never sent to a model. Add a source to the pack and reindex, then Check again. Hangar never adds a source or links a pack for you.`,
  });
}
function gapsConflict() {
  toasts([["Not dismissed: it found nothing in another case since you opened this page (4 cases now, not 3). Look at it again.", "bad"]]);
}

/** #14 slice 5: settings Hangar suggests from the automation's own runs.
 * `mode`: "pending", "applied", "none". */
function settingsCard(mode = "pending") {
  const rows = {
    pending: [[pill("suggested", "info"), html`${lnk("Run it hourly instead of every 30 minutes", "#")}<div class="sub2">12 scheduled runs on 6 days found nothing · $0.84 · 2h ago</div>${diff([["-", "cron: '*/30 * * * *'"], ["+", "cron: '0 * * * *'"]])}`, html`<div class="tune-btns">${btn("Keep as is", { cls: "sm" })}${btn("Change…", { cls: "sm", kind: "primary" })}</div>`]],
    applied: [
      [pill("applied", "ok"), html`Run it hourly instead of every 30 minutes<div class="sub2">${pill("since", "ok")} 7 runs, 1 found something · applied 3d ago</div>`, btn("Undo", { cls: "sm", icon: "refresh" })],
      [pill("kept as is"), html`Run it every 2 hours<div class="sub2">kept as is 2w ago: not suggested again</div>`, ""],
    ],
    none: [],
    // #14 slice 6: reminders, from the owner's Too early clicks.
    remind: [[pill("suggested", "info"), html`${lnk("Remind about its cases after 21 days instead of 14", "#")}<div class="sub2">you said Too early on 3 cases · 1h ago</div>${diff([["-", "stale_after_days: 14"], ["+", "stale_after_days: 21"]])}`, html`<div class="tune-btns">${btn("Keep as is", { cls: "sm" })}${btn("Change…", { cls: "sm", kind: "primary" })}</div>`]],
  }[mode];
  return card({
    icon: "sparkle", title: "Learning", aside: mode === "remind" ? "settings, from your decisions" : "settings, from its own runs",
    body: rows.length ? tbl(["Status", "Setting", ""], rows) : html`<div class="empty-line">Nothing to suggest: its scheduled runs find things, or there are too few of them yet.</div>`,
    note: mode === "remind" ? html`When you say a case reminder came Too early on three different cases while it reminds after the same number of days, Hangar suggests a week more (never above 90 days, never shorter). Only <span class="mono">stale_after_days</span> inside <span class="mono">lifecycle:</span> changes, when you click Change.` : html`When a scheduled automation that has found things before finds nothing in at least 8 runs on 5 different days, Hangar suggests the next slower step of its schedule. It never suggests running more often, and only <span class="mono">cron</span> inside <span class="mono">trigger:</span> changes, when you click Change.`,
  });
}

export function tuneConfirm() {
  dialog("Run Lumen CI watch hourly?", html`<div>Hangar changes one line in <span class="mono">automations/lumen-ci/automation.yaml</span>:</div>${diff([["-", "  cron: '*/30 * * * *'"], ["+", "  cron: '0 * * * *'"]])}<div class="muted">About 24 runs a day instead of 48. Undo it from the automation's Learning card.</div>`, dialogActions("Change", { icon: "check" }), { icon: "clock" });
}

/** #14 slice 12: steps you keep re-running, and a rule for one, on your click. */
function stepsCard(mode = "hint") {
  const notes = [["2d", "Lead with the merged PR, not the newsletter."], ["9d", "Two sentences max; the link last."], ["3w", "Say what changed for users, not the PR title."]];
  const body = html`<div class="pad stack"><div><b>Write the note</b> <span class="muted">· you re-ran it from 3 runs in 60 days · the agent reported it failed in 1 of its last 12 runs</span></div>
    ${tbl(["Your note", ""], notes.map(([w, n]) => [html`<span class="muted">“${n}”</span>`, `${w} ago`]))}
    ${mode === "proposed" ? alert("Proposed: When doing “Write the note”: Lead with what changed for users, in two sentences, then the link.", html`Waiting in ${lnk("the Inbox", "#")}: Accept writes it to learned.md, as any learned rule.`, "info")
      : html`<div class="tune-btns">${btn("Propose a rule for this step", { cls: "sm", icon: "sparkle", kind: "primary" })}</div>`}</div>`;
  return card({ icon: "sparkle", title: "Learning", aside: "steps you keep re-running", id: "steps-card", body,
    note: "From your own Re-run… with the step in focus and a note: 2 or more different runs in 60 days. The proposal is a learned rule for that step, written to learned.md only when you accept it; your notes are sent to the default AI tool, nothing else." });
}

/** #14 slice 11: grants its runs never used. Connector levels are suggested
 * (one value, Change / Keep as is / Undo); programs are only noted. */
function grantsCard(mode = "suggest") {
  const rows = {
    suggest: [
      [pill("suggested", "info"), html`${lnk("github: read instead of write", "#")}<div class="sub2">its last 12 runs on 6 days used it at read at most · 2h ago</div>${diff([["-", "    github: write"], ["+", "    github: read"]])}`, html`<div class="tune-btns">${btn("Keep as is", { cls: "sm" })}${btn("Change…", { cls: "sm", kind: "primary" })}</div>`],
      [pill("note"), html`<span class="mono">jq</span> is granted but no command of its last 12 runs named it<div class="sub2">a script it runs may still use it; if not, remove it from <span class="mono">capabilities.tools</span> yourself (Hangar does not edit program grants)</div>`, ""],
      [pill("note", "warn"), html`<span class="mono">python3</span> is granted but no command of its last 12 runs named it<div class="sub2">an interpreter can start any program: its real limits are the sandbox's folders and hosts</div>`, ""],
    ],
    applied: [
      [pill("applied", "ok"), html`github: read instead of write<div class="sub2">since: 9 runs, none needed write · applied 4d ago</div>`, btn("Undo", { cls: "sm", icon: "refresh" })],
    ],
    refused: [
      [pill("applied", "warn"), html`github: read instead of write<div class="sub2"><span class="warn">since: 1 of 9 runs tried a write tool and was refused</span> · applied 4d ago</div>`, btn("Undo", { cls: "sm", icon: "refresh", kind: "primary" })],
    ],
  }[mode];
  return card({ icon: "sparkle", title: "Learning", aside: "grants its runs never used", id: "grants-card", body: tbl(["Status", "Grant", ""], rows),
    note: "Counted: its succeeded runs in the last 30 days that had the grant, at least 10 on 5 days, one with real output; never evals, re-runs, runs that tripped or were flagged, or runs on flagged cases. Runs started by events count. A grant its steps, runbook or skills name is never suggested: that is a path its runs have not taken yet." });
}

function ciDetail(opts = {}) {
  const a = AUTOMATIONS.find((x) => x.id === "lumen-ci");
  const cron = opts.tune === "applied" ? "cron 0 * * * *, missed ticks: latest" : a.detail;
  return html`
    ${dhead(html`${checkPill("pass")}${tag("schedule")}`, html`${btn("Check health", { icon: "pulse", kbd: "h" })}${btn("Pause", { icon: "pause" })}${btn("Run", { kind: "primary", icon: "play", kbd: "r" })}`, { href: "#", label: "Automations" })}
    ${head(a.name, [cron, `next ${opts.tune === "applied" ? "in 42m" : a.next}`, "Claude Code · haiku · low effort", html`<span class="mono">~/Hangar/automations/lumen-ci</span>`], "Watches the main branch's CI and tells me when a new failure appears, with the failing job and the first commit that broke it.")}
    ${tagLine(a.tags)}
    <div class="two"><div class="stack">
      ${card({ icon: "logs", title: "Steps", tag: 2, body: html`<div class="steplist"><div class="st-i"><b>Read main's latest CI runs</b></div><div class="st-i"><b>Report new failures</b><p>A finding per failing job that passed on the run before.</p></div></div>` })}
      ${settingsCard(opts.tune || "pending")}
      ${opts.grants ? grantsCard(opts.grants) : ""}
      ${card({ icon: "runs", title: "Recent runs", right: lnk("all runs", "#"), body: runsTable([["succeeded", "Lumen CI watch", "schedule", "closed", "18m"], ["succeeded", "Lumen CI watch", "schedule", "closed", "48m"], ["succeeded", "Lumen CI watch", "schedule", "closed", "1h"]]) })}
    </div><div class="stack">
      ${toolCard("Claude Code", "haiku", "low", [["pass", "Claude Code", "runs it now"], ["pass", "Codex", "can run it"], ["fail", "Antigravity", "blocked until Verify safety passes"]])}
      ${card({ icon: "shield", title: "Capabilities", tag: 2, body: tbl(["Kind", "Grant"], [["tool · run by Hangar", html`<span class="mono">gh</span> <span class="muted">· run_list, run_view</span>`], ["network", html`<span class="mono">api.github.com</span>`]]) })}
    </div></div>`;
}

function page(sel, opts = {}) {
  const a = AUTOMATIONS.find((x) => x.id === sel);
  top(a ? ["Build", "Automations", a.name] : sel ? ["Build", "Automations", sel] : ["Build", "Automations"]);
  const { list, detail } = layout("split", { sel: !!sel });
  list(listPane(sel, opts));
  if (!sel) detail(opts.autos && !opts.autos.length ? empty("Nothing here yet.", "An automation is a folder: automations/<id>/automation.yaml, with an optional runbook, skills/ and guidelines/. Run hangar init to start from two examples.", { icon: "bot" }) : empty("Select an automation", "You will see its trigger, steps, linked skills, knowledge and guidelines, what it may do, its health and its runs.", { icon: "bot" }));
  else if (sel === "release-notes") detail(html`${head("release-notes", ["cannot load", html`<span class="mono">~/Hangar/automations/release-notes/automation.yaml</span>`])}${alert("This automation's definition cannot be loaded.", html`<div>line 9, column 14: mapping values are not allowed here</div><div class="muted">A value containing “: ” needs quotes, or a folded block (&gt;).</div>`, "bad")}`);
  else detail(sel === "lumen-ci" ? ciDetail(opts) : sel === "example-script" ? scriptDetail() : sel === "pr-digest" ? digestDetail(opts) : sel === "lumen-discuss" ? discussDetail(opts) : voteDetail(opts));
}

view("automations", {
  label: "Automations", icon: "bot", summary: "Each automation with everything it links: skills, knowledge, guidelines, connectors, permissions, health, runs.",
  states: {
    list: { label: "List, nothing selected", covers: ["GET /automations", "health rings", "tag strip"], render: () => page("", { kb: "release-vote" }) },
    "tag-filter": { label: "Filtered by #lumen", covers: ["?tag=lumen", "selected tag is violet", "Clear"], render: () => page("", { tags: ["lumen"] }) },
    "tag-filter-two": { label: "Filtered by two tags (both must match)", sel: true, covers: ["?tag=lumen&tag=release", "selection kept"], render: () => page("release-vote", { tags: ["lumen", "release"] }) },
    "tag-filter-none": { label: "No automation has both tags", covers: ["empty with Clear"], render: () => page("", { tags: ["lumen", "github"] }) },
    "tag-search": { label: "Typing #tag in the filter box", covers: ["#air narrows to the tag"], render: () => page("", { tags: ["lumen"], q: "#air" }) },
    "tag-add": { label: "Add a tag (# or the button)", sel: true, covers: ["suggestions from every Build tag", "counts"], render: () => page("release-vote", { tagEdit: "" }) },
    "tag-typing": { label: "Typing a tag: match and create", sel: true, covers: ["filter suggestions", "Create #…"], render: () => page("release-vote", { tagEdit: "ma" }) },
    "tag-new": { label: "A brand-new tag", sel: true, covers: ["no match → Create"], render: () => page("release-vote", { tagEdit: "rc" }) },
    "tag-saved": { label: "Tag saved; the editor stays open for the next", sel: true, covers: ["PUT /automations/:id/tags", "toast names the file"], render: () => { page("release-vote", { autos: AUTOMATIONS.map((a) => (a.id === "release-vote" ? { ...a, tags: [...a.tags, "rc"] } : a)), extraTag: "rc", tagEdit: "" }); toasts([[html`Tagged <b>#rc</b> · saved to automations/release-vote/automation.yaml`]]); } },
    "tag-error": { label: "Saving failed; the text stays to retry", sel: true, covers: ["file not writable", "nothing changed"], render: () => { page("release-vote", { tagEdit: "rc" }); toasts([["Couldn’t save the tags: permission denied writing automations/release-vote/automation.yaml. Nothing was changed.", "bad"]]); } },
    event: { label: "Event automation (VOTE)", sel: true, covers: ["steps", "skills / knowledge / guidelines", "connectors", "permissions", "capabilities", "health", "cases"], render: () => page("release-vote") },
    evals: { label: "Evals: every eval passed", sel: true, tall: true, covers: ["GET /automations/:id/evals", "per eval: checks and baseline", "history", "what evals may still do"], render: () => page("release-vote") },
    "evals-stale": { label: "Evals: changed since the last set", sel: true, tall: true, covers: ["content fingerprint: files, model, tool version", "Run evals is primary"], render: () => page("release-vote", { evals: "stale" }) },
    "evals-confirm": { label: "Run evals: what it costs and what it may do", sel: true, tall: true, covers: ["up to $N", "budget left", "read-only connectors", "programs as granted"], render: () => { page("release-vote", { evals: "stale" }); evalsConfirm(); } },
    "evals-running": { label: "Evals running, one at a time", sel: true, tall: true, covers: ["one set per automation (409 otherwise)"], render: () => page("release-vote", { evals: "running" }) },
    "evals-failed": { label: "An eval failed: checks, and the change from the baseline", sel: true, tall: true, covers: ["pass → fail", "findings and draft diff", "open the run", "Accept as baseline"], render: () => page("release-vote", { evals: "failed" }) },
    "evals-broken": { label: "An eval file that does not load", sel: true, tall: true, covers: ["problem shown on the card", "runs unaffected"], render: () => page("release-vote", { evals: "broken" }) },
    "evals-none": { label: "No evals yet", sel: true, tall: true, covers: ["what an eval is", "an example to copy"], render: () => page("release-vote", { evals: "none" }) },
    shadow: { label: "Shadow mode: auto drafts wait for you", sel: true, covers: ["shadow: 5", "2 of 5 confirmed runs", "pill in the header"], render: () => page("release-vote", { shadow: true }) },
    learning: { label: "Learning: what it learned from your decisions", sel: true, tall: true, covers: ["GET /automations/:id/learning", "approved-as-written rate with its count", "proposal history", "Revert (POST /proposals/:id/revert)"], render: () => page("release-vote") },
    "learning-paused": { label: "Learning paused after two rejected proposals", sel: true, tall: true, covers: ["Propose again (POST /automations/:id/learn)"], render: () => page("release-vote", { learning: "paused" }) },
    history: { label: "History: the changes made through Hangar", sel: true, tall: true, covers: ["GET /automations/:id/history", "by whom", "measured where Hangar measures", "Older… by time"], render: () => page("release-vote", { history: "default" }) },
    "history-empty": { label: "History: none yet", sel: true, tall: true, render: () => page("release-vote", { history: "empty" }) },
    "history-broken": { label: "History when the audit chain is broken", sel: true, tall: true, covers: ["cached app health"], render: () => page("release-vote", { history: "broken" }) },
    "learning-stop": { label: "Two rejected in a row: Stop proposing here, or keep suggesting", sel: true, tall: true, covers: ["the pause's own count (2)", "your reasons as text", "no model"], render: () => page("release-vote", { learning: "stop" }) },
    "learning-stop-confirm": { label: "Stop proposing: the exact change first", sel: true, tall: true, covers: ["POST /automations/:id/skip {dry_run}", "one list, two words", "hash, compare-and-set, audited"], render: () => { page("release-vote", { learning: "stop" }); dialog("Stop proposing rules for Lumen release vote?", html`<div>Hangar adds one line to <span class="mono">automations/release-vote/automation.yaml</span>:</div>${diff([["+", "analyse: { skip: [guideline.text, automation.steps] }"]])}<div class="muted">Its evidence is still recorded, and a rule already accepted keeps its Revert. Undo removes exactly these words.</div>`, dialogActions("Stop proposing", { icon: "x" }), { icon: "sparkle" }); } },
    "learning-measuring": { label: "Learning: a rule is being measured", sel: true, tall: true, covers: ["decisions on drafts written since it was accepted", "no new rule while one is measured"], render: () => page("release-vote", { learning: "measuring" }) },
    "learning-worse": { label: "Learning: a rule made drafts worse", sel: true, tall: true, covers: ["by a clear margin over 5 decisions", "notified once", "Revert suggested, nothing changed"], render: () => page("release-vote", { learning: "worse" }) },
    "learning-auto": { label: "Learning: a rule Hangar applied after its evals passed", sel: true, tall: true, covers: ["analyse: { auto: low }", "applied by Hangar", "measured like any rule", "Revert"], render: () => { page("release-vote", { learning: "auto" }); toasts([["Hangar applied a learned rule to release-vote after its 3 evals passed. Revert it from the Learning card.", "ok"]]); } },
    "learning-new": { label: "Learning: not enough decisions yet", sel: true, tall: true, covers: ["needs 10 decisions", "evidence count"], render: () => page("release-vote", { learning: "new" }) },
    tune: { label: "Settings: a slower schedule suggested from its runs", sel: true, tall: true, covers: ["GET /automations/:id/learning (suggestions)", "8 runs on 5 days, all empty", "Keep as is, Change"], render: () => page("lumen-ci", { tune: "pending" }) },
    "tune-confirm": { label: "Changing the schedule: the exact one-line change first", sel: true, tall: true, covers: ["POST /suggestions/:id/apply {dry_run}", "the file's hash", "cron inside trigger: only"], render: () => { page("lumen-ci", { tune: "pending" }); tuneConfirm(); } },
    "tune-applied": { label: "Settings: an applied change, measured, with Undo", sel: true, tall: true, covers: ["definition.tuned", "since: runs and finds", "a dismissed value"], render: () => { page("lumen-ci", { tune: "applied" }); toasts([[html`Schedule changed to hourly · saved to automations/lumen-ci/automation.yaml`, "ok"]]); } },
    "tune-undo-edited": { label: "Undo refused: you edited the schedule since", sel: true, tall: true, covers: ["POST /suggestions/:id/undo → 409", "nothing changed"], render: () => { page("lumen-ci", { tune: "applied" }); toasts([["Not undone: automations/lumen-ci/automation.yaml no longer has cron '0 * * * *' (you changed it). Nothing was changed.", "bad"]]); } },
    "tune-remind": { label: "Settings: remind later, from your Too early clicks", sel: true, tall: true, covers: ["lifecycle.stale_after_days", "Keep as is, Change"], render: () => page("release-vote", { tune: "remind" }) },
    "gaps": { label: "Knowledge gaps: searches that found nothing", sel: true, tall: true, covers: ["GET /automations/:id/gaps", "at least 2 cases", "plain-text terms", "Dismiss"], render: () => page("release-vote", { gaps: "gaps" }) },
    "gaps-checked": { label: "Knowledge gaps after Check again", sel: true, tall: true, covers: ["POST /automations/:id/gaps/check", "answered now", "untrusted only", "can't check", "missed again"], render: () => page("release-vote", { gaps: "checked" }) },
    "gaps-none": { label: "Knowledge gaps: none yet", sel: true, tall: true, covers: ["the empty line"], render: () => page("release-vote", { gaps: "none" }) },
    "gaps-conflict": { label: "Dismiss refused: it missed again", sel: true, tall: true, covers: ["compare-and-set on the case count"], render: () => { page("release-vote", { gaps: "gaps" }); gapsConflict(); } },
    "analyse-skip-undo": { label: "A skip Hangar wrote, with Undo", sel: true, covers: ["skip_offers applied", "Undo: compare-and-set on the words"], render: () => page("pr-digest", { skip: "hangar" }) },
    "analyse-skip": { label: "A facet you told Hangar not to suggest", sel: true, tall: true, covers: ["analyse: { skip: [...] }", "the line on the Learning card"], render: () => page("pr-digest", { skip: true }) },
    "steps": { label: "A step you keep re-running, with your notes", sel: true, tall: true, covers: ["your re-runs with focus and a note", "Propose a rule for this step"], render: () => page("release-vote", { steps: "hint" }) },
    "steps-proposed": { label: "A rule for the step, waiting in the Inbox", sel: true, tall: true, covers: ["When doing “…”: …", "learned.md on Accept"], render: () => page("release-vote", { steps: "proposed" }) },
    "grants": { label: "Grants its runs never used: a connector level, two programs noted", sel: true, tall: true, covers: ["capabilities.connectors suggestion", "program notes, no edit", "interpreter warning"], render: () => page("lumen-ci", { grants: "suggest" }) },
    "grants-applied": { label: "A lower connector level, measured", sel: true, tall: true, covers: ["Undo", "runs since"], render: () => page("lumen-ci", { grants: "applied" }) },
    "grants-refused": { label: "A run tried a write tool after the change", sel: true, tall: true, covers: ["notified once", "Undo offered"], render: () => page("lumen-ci", { grants: "refused" }) },
    "model-offer": { label: "A cheaper model: check sonnet with its evals", sel: true, tall: true, covers: ["exact model: opus", "at least 3 evals with real checks", "the offer"], render: () => page("release-vote", { model: "offer" }) },
    "model-confirm": { label: "Check: the bound first", sel: true, tall: true, covers: ["evals × 3 × cap", "counted against the month"], render: () => { page("release-vote", { model: "offer" }); modelConfirm(); } },
    "model-checking": { label: "Checking sonnet, eval by eval", sel: true, tall: true, covers: ["alternating order", "progress"], render: () => page("release-vote", { model: "checking" }) },
    "model-result": { label: "No difference found: sonnet suggested", sel: true, tall: true, covers: ["informative evals only", "20% cheaper", "Change, Keep as is"], render: () => page("release-vote", { model: "result" }) },
    "model-worse": { label: "Sonnet failed an eval opus passes: keep opus", sel: true, tall: true, covers: ["worse after a repeat", "not offered again at this fingerprint"], render: () => page("release-vote", { model: "worse" }) },
    "model-inconclusive": { label: "Could not check: a run hit its cap", sel: true, tall: true, covers: ["no verdict from a stopped run"], render: () => page("release-vote", { model: "inconclusive" }) },
    "trial-offer": { label: "Too few evals: try sonnet beside its next runs", sel: true, tall: true, covers: ["no informative evals", "twins act on nothing", "the offer"], render: () => page("pr-digest", { trial: "offer" }) },
    "trial-confirm": { label: "Trial: the bound first", sel: true, tall: true, covers: ["6 twins × cap", "real runs unchanged"], render: () => { page("pr-digest", { trial: "offer" }); trialConfirm(); } },
    "trial-refused": { label: "No trial: a twin would run its programs again", sel: true, tall: true, covers: ["eligibility from the resolved grants"], render: () => page("pr-digest", { trial: "refused" }) },
    "trial-running": { label: "Trying sonnet: pairs so far", sel: true, tall: true, covers: ["informative pairs", "Stop"], render: () => page("pr-digest", { trial: "running" }) },
    "trial-suggest": { label: "3 pairs the same: sonnet suggested", sel: true, tall: true, covers: ["counts and targets, not words", "Change, Keep as is"], render: () => page("pr-digest", { trial: "suggest" }) },
    "trial-different": { label: "A pair differs: shown, not judged", sel: true, tall: true, covers: ["the world may have changed", "nothing suggested"], render: () => page("pr-digest", { trial: "different" }) },
    "trial-tripped": { label: "The sonnet twin tripped: the trial ends", sel: true, tall: true, covers: ["told once", "not held"], render: () => page("pr-digest", { trial: "tripped" }) },
    "trial-stopped": { label: "The automation changed: the trial stops", sel: true, tall: true, covers: ["narrow fingerprint"], render: () => page("pr-digest", { trial: "stopped" }) },
    "model-applied": { label: "Changed to sonnet: measured since, with Undo", sel: true, tall: true, covers: ["by model", "model.worse"], render: () => page("release-vote", { model: "applied" }) },
    "tune-none": { label: "Settings: nothing to suggest", sel: true, tall: true, covers: ["why nothing is suggested"], render: () => page("lumen-ci", { tune: "none" }) },
    "profile-values": { label: "Profile values it uses", sel: true, covers: ["keys, values and where"], render: () => page("release-vote") },
    "definition-broken": { label: "A definition that does not load, with Fix…", sel: true, covers: ["problem alert", "Fix… per problem (#14 slice 16)"], render: () => page("release-vote", { broken: true }) },
    "profile-missing": { label: "A reference to a missing profile value blocks its runs", sel: true, covers: ["a definition problem", "where to add it"], render: () => page("release-vote", { profileMissing: true }) },
    "budget-reached": { label: "Its monthly budget is reached: Run is refused", sel: true, covers: ["POST /automations/:id/runs → 409", "the file to edit", "events wait"], render: () => { page("release-vote", { budget: true }); toasts([["Budget reached: release-vote spent $150.20 of $150.00 this month. Raise budget.monthly_usd in automations/release-vote/automation.yaml, or wait until 1 January.", "bad"]]); } },
    confinement: { label: "What Claude may do, expanded", sel: true, covers: ["allow / deny rules", "add_dirs"], render: () => page("release-vote", { confinement: true }) },
    events: { label: "Recent events, run on a skipped one", sel: true, covers: ["GET /automations/:id/events", "POST …/events/:eid/run", "connector hosts warning"], render: () => page("release-vote", { events: true }) },
    "no-lifecycle": { label: "No lifecycle described", sel: true, covers: ["health warning", "what to add"], render: () => page("release-vote", { lifecycle: "none" }) },
    runbook: { label: "Runbook expanded", sel: true, render: () => page("release-vote", { runbook: true }) },
    unhealthy: { label: "Schedule, failing health", sel: true, covers: ["blocked runs", "remedy"], render: () => page("pr-digest") },
    command: { label: "Command automation", sel: true, covers: ["empty linked sections"], render: () => page("example-script") },
    paused: { label: "Paused, trigger error", sel: true, render: () => page("release-vote", { paused: true, lastError: true, autos: AUTOMATIONS.map((a) => (a.id === "release-vote" ? { ...a, paused: true } : a)) }) },
    broken: { label: "Cannot load", sel: true, covers: ["YAML error with a hint"], render: () => page("release-notes", { broken: true }) },
    "agent-filter": { label: "Filtered by AI tool (Codex)", covers: ["?agent=codex"], render: () => page("", { agent: "Codex" }) },
    codex: { label: "An automation on Codex", sel: true, covers: ["AI tool card", "works with", "sandbox-enforced network"], render: () => page("lumen-discuss") },
    tripped: { label: "Held after a possible prompt injection", sel: true, covers: ["tripped_by", "held in list meta", "link to the run", "separate from Pause"], render: () => page("lumen-discuss", { held: true, autos: AUTOMATIONS.map((a) => (a.id === "lumen-discuss" ? { ...a, held: true } : a)) }) },
    "tripped-run-refused": { label: "Run refused while held", sel: true, covers: ["POST /automations/:id/runs → 409", "names the run to decide on"], render: () => { page("lumen-discuss", { held: true, autos: AUTOMATIONS.map((a) => (a.id === "lumen-discuss" ? { ...a, held: true } : a)) }); toasts([["Not started: lumen-discuss is held after possible prompt injection in run “[DISCUSS] Rename the default pool”. Open that run to decide.", "bad", "Open"]]); } },
    "codex-confinement": { label: "What Codex may do, expanded", sel: true, covers: ["per-tool enforcement, in words"], render: () => page("lumen-discuss", { confinement: true }) },
    "secrets-readable": { label: "A secret folder readable anyway, said so", sel: true, covers: ["capabilities.secrets", "never readable list"], render: () => page("release-vote", { confinement: true, secrets: true }) },
    "network-any": { label: "Unrestricted network, chosen explicitly", sel: true, covers: ["network: any", "warning on the facts line"], render: () => page("release-vote", { netAny: true, confinement: true }) },
    "tool-change-blocked": {
      label: "Switching to a tool that cannot run it", sel: true, covers: ["definition problem", "nothing saved"],
      render: () => { page("release-vote"); toasts([["Not switched: Codex cannot run Lumen release vote (it needs the Gmail connector, which only Claude Code has). automation.yaml is unchanged.", "bad"]]); },
    },
    "run-with": {
      label: "Run with another AI tool, once", sel: true, covers: ["POST /automations/:id/runs {agent}", "incompatible tools disabled, with the reason"],
      render: () => {
        page("lumen-discuss");
        dialog("Run Lumen discussions", html`<div class="form one" style="padding:0">
          ${field("Run with", select([["codex", "Codex · gpt-5.5 (its tool)"], ["claude", "Claude Code · sonnet"], ["antigravity", "Antigravity: blocked by your settings"]], "claude"), { help: "Only this run; the automation keeps Codex. The run page records which tool ran it." })}
          ${field("Model", select(["sonnet", "opus", "haiku"], "sonnet"))}
        </div>`, dialogActions("Run", { icon: "play" }), { icon: "play" });
      },
    },
    "run-dialog": { label: "Run with inputs", sel: true, covers: ["POST /automations/:id/runs"], render: () => { page("example-script"); dialog("Run Example script", html`<div class="form one" style="padding:0">${field("topic", input("hangar", { ph: "What to write about" }), { help: "What to write about" })}</div>`, dialogActions("Run", { icon: "play" }), { icon: "play" }); } },
    started: { label: "Run started", sel: true, render: () => { page("release-vote"); toasts([["Run started", "ok", "Watch it"]]); } },
    empty: { label: "No automations", badges: { automations: 0, health: 0 }, render: () => page("", { autos: [] }) },
    loading: { label: "Loading", sel: true, render: () => { top(["Build", "Automations"]); const { list, detail } = layout("split", { sel: true }); list(html`<div class="rows">${skelRows(4)}</div>`); detail(skelDetail(4)); } },
  },
});
