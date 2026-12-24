// #86: Talk it through. Describe it (#32) gains a conversation for a rough idea.
//
// Rules the states below show:
//  - every turn is a no-tools call on the default AI tool, and what it says is only ever shown;
//  - a checklist beside the chat: the seven parts of a job, each clear, assumed or open;
//  - the obvious is confirmed in one batch; at most 3 questions per turn, each with a suggested answer;
//  - the chat speaks plainly: no field names (they appear only in the file preview);
//  - one cap for the whole conversation, shown before it starts: dollars on Claude Code, time on the others;
//  - the end: a short summary in words, the file as it will be written, Describe it's checks after;
//  - nothing is written until Save, and it is saved paused; a half-finished conversation is kept.
import { view, layout, top, html, btn, alert, pill, check, code, dialog, toasts, input, empty, ic } from "../mock.js";

const IDEA = "Check my PR reviews every day and send me a report on Slack.";

const PARTS = [
  ["starts", "What starts it"],
  ["case", "One piece of work"],
  ["first", "The first run"],
  ["updates", "New things arriving"],
  ["outward", "What it may say or do"],
  ["done", "When one is finished"],
  ["stalls", "If nothing moves"],
];
const TONE = { clear: "ok", assumed: "warn", open: "bad" };

function page() {
  top(["Build", "Automations"]);
  const { list, detail } = layout("split", { sel: false });
  list(html`<div class="list-head">${btn("New…", { icon: "plus", cls: "sm" })}</div><div class="rows"><div class="row"><span class="ring ok"></span><a href="#">Weekly PR digest</a><span class="age">3h</span></div><div class="row"><span class="ring ok"></span><a href="#">Lumen CI watch</a><span class="age">18m</span></div></div>`);
  detail(empty("Select an automation", "You will see its trigger, steps, what it may do, its health and its runs.", { icon: "bot" }));
}

const checklist = (states, notes = {}) => html`<div class="checklist" aria-label="What is settled">
  <div class="cl-head"><b>What is settled</b><span class="muted">${Object.values(states).filter((s) => s === "clear").length} of 7 clear</span></div>
  ${PARTS.map(([k, label]) => html`<div class="cl-row ${states[k]}"><div class="cl-top">${pill(states[k], TONE[states[k]])}<b>${label}</b></div>${notes[k] ? html`<div class="cl-note">${notes[k]}</div>` : ""}</div>`)}
</div>`;

const me = (t) => html`<div class="bubble me"><div class="who">You</div>${t}</div>`;
const hg = (body) => html`<div class="bubble hg"><div class="who">Hangar</div>${body}</div>`;

const capLine = (o = {}) => html`<div class="cap-line ${o.reached ? "reached" : ""}">${o.time
  ? html`<span><b>${o.used ?? "2 of 12 minutes"}</b> of the AI tool's time · Codex reports no cost, so time bounds it. The draft adds at most 3 minutes.</span>`
  : html`<span><b>${o.used ?? "$0.06 of $0.30"}</b> for the questions · Claude Code. The draft adds at most $0.10.</span>`}<span class="muted">turn ${o.turn ?? 2} of 5</span></div>`;

function convo(body, side, actions, o = {}) {
  dialog("New automation: talk it through", html`<div class="talk">
    <div class="talk-main">
      <div class="talk-scroll">${body}</div>
      ${capLine(o.cap)}
    </div>
    <div class="talk-side">${side}</div>
  </div>`, actions, { icon: "plus", wide: true });
}

const ASK = (o) => html`<div class="ask"><label>${o.q}</label>${input(o.a, { name: "q" })}<div class="help">Suggested: ${o.a}. Change it, or leave it.</div></div>`;

const turnBody = () => html`
  ${me(IDEA)}
  ${hg(html`<p>Got it. Here is what I understood. Tell me if any of it is off.</p>
    <div class="confirm">
      <div class="muted">Clear from what you said</div>
      <ul class="tight"><li>Checks your GitHub PR reviews every day.</li><li>Sends you a report on Slack.</li></ul>
      <div class="muted">Obvious, so just confirm</div>
      <ul class="tight"><li>It needs GitHub, and that is already connected.</li><li>It will use the PR review skill you already have.</li><li>It only reads. Anything it posts waits for you to approve it.</li></ul>
      ${check("Yes, all of that is right", true, { name: "confirm" })}
    </div>
    <p>Three things I need from you:</p>
    ${ASK({ q: "Which Slack channel or person should get the report?", a: "A direct message to you" })}
    ${ASK({ q: "What should happen when someone replies to a review you posted?", a: "Tell me, and draft an answer for me to approve" })}
    ${ASK({ q: "When is one of these finished, and who can tell?", a: "When the PR is merged or closed; Hangar can tell on its next look" })}`)}`;

const ACTIONS = html`<div class="talk-actions">${btn("Discard", { kind: "quiet" })}${btn("Cancel", { kind: "quiet" })}${btn("Draft it now", { icon: "sparkle" })}${btn("Send my answers", { kind: "primary", icon: "check" })}</div>`;

function entry(o = {}) {
  dialog("New automation", html`<div class="stack">
    <div class="seg wide" role="tablist"><span role="tab" class="on">From a sentence</span><span role="tab">From an example</span></div>
    ${o.resume ? alert("You have a conversation you did not finish.", html`<div class="resume"><div><b>“Check my PR reviews every day…”</b> <span class="muted">· turn 2 · 3 of 7 clear · yesterday</span></div><div class="btns">${btn("Pick it up", { kind: "primary", cls: "sm", icon: "refresh" })}${btn("Discard", { kind: "quiet", cls: "sm" })}</div></div>`, "info") : ""}
    <div class="field"><label>Describe the job</label><textarea class="area sans" rows="4" name="sentence">${o.text ?? IDEA}</textarea>
    <div class="help">If nothing important is missing, Hangar drafts it at once. If something is, it talks it through with you first, and says so. Nothing is written until you save.</div></div>
    ${alert("A conversation has one limit, set before it starts.", o.time ? "Codex reports no cost, so the whole conversation is bounded by 15 minutes of the AI tool's time. Reaching it ends the questions and Hangar drafts from what is known." : "At most $0.40 on Claude Code for the whole conversation, the draft included. Reaching it ends the questions and Hangar drafts from what is known.", "info")}
  </div>`, html`${btn("Cancel", { kind: "quiet" })}${btn("Talk it through", { icon: "bot" })}${btn("Draft it", { kind: "primary", icon: "sparkle" })}`, { icon: "plus", wide: true });
}

function first() {
  convo(turnBody(), checklist({ starts: "clear", case: "assumed", first: "clear", updates: "open", outward: "open", done: "open", stalls: "assumed" }, {
    starts: "Every day.", case: "Assumed: one pull request.", first: "A report of your PR reviews.", updates: "Replies to your reviews.", outward: "Where the report goes.", done: "When a pull request is closed.", stalls: "Assumed: ask you after 7 quiet days.",
  }), ACTIONS, {});
}

function checklistState() {
  convo(html`
    ${me(IDEA)}
    ${hg(html`<p>Thanks. Last one: after how many quiet days should Hangar ask you to look at a stuck review?</p>${ASK({ q: "How long is too quiet?", a: "7 days" })}
    <div class="grounded"><span>${ic("check")} GitHub: already connected</span><span>${ic("check")} PR review skill: you have it</span><span class="bad">${ic("alert")} There is no Slack connection yet. I will draft it anyway, and Health will say what is missing.</span></div>`)}`,
    checklist({ starts: "clear", case: "clear", first: "clear", updates: "clear", outward: "clear", done: "clear", stalls: "open" }, { stalls: "Asked just now." }), ACTIONS, { cap: { used: "$0.13 of $0.30", turn: 3 } });
}

function capped() {
  convo(html`
    ${hg(html`<p>That was the limit for this conversation, so I will ask nothing more. I drafted from what we settled. These parts were still open, and the draft lists them for you:</p>
    <ul class="tight"><li>What happens when someone replies to a review.</li><li>After how many quiet days to ask you.</li></ul>`)}`,
    checklist({ starts: "clear", case: "clear", first: "clear", updates: "open", outward: "clear", done: "clear", stalls: "open" }), html`<div class="talk-actions">${btn("Cancel", { kind: "quiet" })}${btn("See the draft", { kind: "primary", icon: "sparkle", data: { act: "see" } })}</div>`,
    { cap: { used: "$0.30 of $0.30", turn: 4, reached: true } });
}

function timeCapped() {
  convo(html`${hg(html`<p>The 12 minutes for the questions are used up, so I will ask nothing more and draft from what we settled.</p>`)}`,
    checklist({ starts: "clear", case: "clear", first: "clear", updates: "open", outward: "clear", done: "assumed", stalls: "open" }), html`<div class="talk-actions">${btn("Cancel", { kind: "quiet" })}${btn("See the draft", { kind: "primary", icon: "sparkle" })}</div>`,
    { cap: { time: true, used: "12 of 12 minutes", turn: 4, reached: true } });
}

function extendsOne() {
  convo(html`
    ${me("When someone reviews my PR I want the fixes pushed again.")}
    ${hg(html`<p>You already have <b>Lumen pull-request review</b>, which starts when a pull request is opened. This sounds like one more thing for it to do, not a second automation.</p>
    <div class="extends"><div class="muted">Hangar would change that automation with this sentence. You see the exact edit before anything is written:</div><div class="sentence-echo">When a reviewer asks for changes, fix them and push again, and tell me.</div></div>
    <div class="btns">${btn("Change that automation instead", { kind: "primary", icon: "sparkle" })}${btn("No, make a new one", { icon: "plus" })}</div>`)}`,
    checklist({ starts: "clear", case: "clear", first: "assumed", updates: "clear", outward: "open", done: "assumed", stalls: "open" }), html`<div class="talk-actions">${btn("Discard", { kind: "quiet" })}${btn("Cancel", { kind: "quiet" })}</div>`, { cap: { used: "$0.04 of $0.30", turn: 1 } });
}

const FILE = `name: PR review report
description: Every day, a report on the reviews waiting on my pull requests, sent to me on Slack.
trigger:
  type: schedule
  cron: 0 8 * * *
  catch_up: skip
timeout_secs: 900
budget:
  monthly_usd: 5.0
steps:
- title: Find the reviews
  instructions: List my open pull requests and what each review says.
- title: Write the report
  instructions: One line per pull request; the ones waiting on me first.
capabilities:
  connectors:
    github: read
permissions:
  default: never
  post-slack: approve
lifecycle: single
`;

function summary() {
  dialog("New automation: pr-review-report", html`<div class="stack">
    <div class="summary"><b>In short</b><p>Every day at 8, Hangar looks at the reviews on your open pull requests and drafts a report to you on Slack. You approve it before it is sent. It tells you if a pull request is quiet for 7 days.</p></div>
    <div class="muted">Settled in the conversation: 5 clear, 2 assumed. Drafted by Claude Code, $0.27 in all. This is the file Hangar will write, as it will load:</div>
    ${code(FILE, { copy: false })}
    <div><b>Actions it may draft for</b> <span class="muted">· each waits for your approval; none unless you tick it</span></div>
    ${check(html`<span class="mono">post-slack</span> · Post to Slack <span class="warn">· no contract</span>`, false)}
    ${alert("Hangar left these out; add them yourself if you want them:", html`<ul class="tight"><li>Connector <span class="mono">slack</span>: there is no such connector.</li></ul>`, "warn")}
    ${alert("The conversation left these:", html`<div>Left open, and not in the file: <ul class="tight"><li>What happens when someone replies</li></ul></div><div>Assumed, not said: <ul class="tight"><li>One piece of work: one pull request</li></ul></div>`, "warn")}
    <div class="muted">It loads. It is saved <b>paused</b>, at most 15 minutes a run and $5 a month: its first run is yours.</div>
  </div>`, html`<div class="talk-actions">${btn("Cancel", { kind: "quiet" })}${btn("Draft again", { icon: "refresh" })}${btn("Talk more", { icon: "bot" })}${btn("Save", { kind: "primary", icon: "check" })}</div>`, { icon: "plus", wide: true });
}

function saved() {
  page();
  toasts([["Saved pr-review-report, paused · automations/pr-review-report/automation.yaml", "ok"]]);
}

function failed(kind) {
  convo(html`${me(IDEA)}${hg(html`${alert(kind === "tool" ? "Claude Code could not answer." : "Hangar could not read that answer.", kind === "tool" ? "It is not signed in. Sign in on the AI tools page, then send again. Your conversation is kept, and nothing was written." : "The AI tool answered something Hangar cannot read. Nothing was written and your conversation is kept. Send again, or draft from what is known.", "bad")}`)}`,
    checklist({ starts: "clear", case: "open", first: "open", updates: "open", outward: "open", done: "open", stalls: "open" }), ACTIONS, { cap: { used: "$0.00 of $0.30", turn: 1 } });
}

function heldBack() {
  convo(html`${me(IDEA)}${hg(html`<p>I left out 2 lines that used Hangar's internal names. Ask me again if something is unclear.</p>`)}`,
    checklist({ starts: "clear", case: "open", first: "open", updates: "open", outward: "open", done: "open", stalls: "open" }), ACTIONS, { cap: { used: "$0.04 of $0.30", turn: 1 } });
}

view("talk", {
  label: "Talk it through", icon: "bot", nav: "automations", summary: "A new automation from a rough idea, by conversation: confirm the obvious, ask the gaps, cover the forgotten parts (#86).",
  states: {
    entry: { label: "New…: the sentence, Talk it through or Draft it, the cap set before it starts", sel: true, covers: ["one entry point", "Talk it through starts it either way", "cap shown before"], render: () => { page(); entry(); } },
    "entry-time": { label: "New…: on Codex or Antigravity the cap is time, and says so", sel: true, covers: ["no cost reported: time cap, stated"], render: () => { page(); entry({ time: true }); } },
    resume: { label: "New…: a kept conversation to pick up", sel: true, covers: ["half-finished kept", "pick up or discard"], render: () => { page(); entry({ resume: true, text: "" }); } },
    turn: { label: "A turn: the obvious confirmed in one batch, three questions with suggested answers", sel: true, tall: true, covers: ["confirm batch", "at most 3 questions", "suggested answers", "plain words"], render: () => { page(); first(); } },
    checklist: { label: "The checklist beside the chat: clear, assumed and open; a missing connector said plainly", sel: true, tall: true, covers: ["clear, assumed, open", "grounded in the home", "missing named"], render: () => { page(); checklistState(); } },
    capped: { label: "The dollar cap reached: no more questions, drafted from what is known, open parts listed", sel: true, covers: ["cap enforced", "open parts listed"], render: () => { page(); capped(); } },
    "capped-time": { label: "The time cap reached (no cost reported)", sel: true, covers: ["time cap on Codex and Antigravity"], render: () => { page(); timeCapped(); } },
    extends: { label: "This extends Lumen pull-request review: a one-sentence Change, or a new one", sel: true, tall: true, covers: ["reuse before creating", "hands off to Change…"], render: () => { page(); extendsOne(); } },
    summary: { label: "The end: a summary in words, then the file as it will be written", sel: true, tall: true, covers: ["summary", "file preview", "Describe it's checks and defaults", "open parts listed"], render: () => { page(); summary(); } },
    saved: { label: "Saved paused", sel: true, covers: ["written only at Save", "paused"], render: saved },
    error: { label: "An error: the tool could not answer; the conversation is kept", sel: true, covers: ["nothing written", "kept"], render: () => { page(); failed("tool"); } },
    unreadable: { label: "An unreadable answer", sel: true, covers: ["typed answer or nothing"], render: () => { page(); failed("read"); } },
    "held-back": { label: "A reply held back for internal wording", sel: true, covers: ["plain talk check"], render: () => { page(); heldBack(); } },
  },
});
