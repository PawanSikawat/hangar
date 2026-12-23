// #80 Short replies to a draft in chat: snooze, why, reject with a reason.
//
// A reply to the draft's own chat message, read by a parser and never a model. The grammar is fixed:
//   snooze <1h | 3h | tomorrow | monday>   (optionally "snooze until monday", "snooze for 3h")
//   why
//   reject            reject: <reason>     (the colon is what makes the rest a reason; at most 500 characters)
//   help              ?
// Anything else gets one help reply and changes nothing. Approve is a button only: no text approves or sends.
// A reply acts only on the draft whose message it replies to, from the owner's own account (the same rule as
// the buttons), while that offer is live. Telegram: a reply to the offer message. Slack: a reply in its thread.
//
// This file draws the chat messages, the Inbox, Audit and Alerts lines the feature adds, and the friction measure.
import { view, layout, top, html, head, card, kv, grid, btn, pill, lnk, meta, row, runRing, checkRing, dhead, tabs, alert, tbl, code } from "../mock.js";

const mono = (t) => html`<span class="mono">${t}</span>`;
const SUBJECT = "Re: [DISCUSS] Deprecate the legacy plugin API";
const BODY = "Thanks for writing this up. I'm in favour of deprecating it in the next minor, with a clear\nmigration note in the release notes.";

// ---- chat pieces ----------------------------------------------------------------------------------------------

const box = "max-width:400px;border-radius:12px;padding:10px 14px;display:grid;gap:6px;border:1px solid var(--line)";
const hangar = (...parts) => html`<div style="${box};background:var(--panel-2)"><b style="font-size:var(--fs-sm);color:var(--muted)">Hangar</b>${parts}</div>`;
/** The owner's reply. `quote`: Telegram shows the message it replies to above; Slack threads it instead. */
const you = (text, { quote = "", who = "You" } = {}) => html`<div style="${box};background:var(--panel);border-color:var(--sel-line);margin-left:auto">
  <b style="font-size:var(--fs-sm);color:var(--muted)">${who}</b>
  ${quote ? html`<div style="border-left:3px solid var(--line-strong);padding-left:8px;color:var(--muted);font-size:var(--fs-sm)">Hangar: approval needed · ${SUBJECT}</div>` : ""}
  <span class="mono">${text}</span></div>`;
const reply = (...parts) => html`<div style="${box};background:var(--panel-2);margin-left:16px"><b style="font-size:var(--fs-sm);color:var(--muted)">Hangar <span style="font-weight:400">· replying to you</span></b>${parts}</div>`;
const quoted = (t) => html`<div class="mono" style="border-left:3px solid var(--line-strong);padding-left:8px">┃ ${t}</div>`;
const chipsRow = (...labels) => html`<div class="chipset">${labels.map((l) => html`<span class="chip" style="padding:5px 14px">${l}</span>`)}</div>`;

/** The offer message as a chat shows it, at a glance; `closed` is the line it was edited to. */
const offer = (closed = "") => hangar(
  html`<b>Hangar: approval needed</b>`,
  html`<span>pr-review proposes: Reply on the dev list<br>To: dev@lists.example.org<br>Subject: ${SUBJECT}</span>`,
  closed ? html`<span>Hangar: ${closed}</span>` : html`<div class="mono" style="color:var(--muted)">┃ ${BODY.split("\n")[0]} …</div>`,
  closed ? html`<span class="muted">buttons gone</span>` : html`<span class="muted mono" style="font-size:var(--fs-sm)">Reply: snooze 1h · why · reject: reason</span>`,
  closed ? "" : chipsRow("Approve", "Reject"));

const thread = (title, ...parts) => html`<div class="stack" style="gap:10px"><div class="muted" style="font-size:var(--fs-sm)"><b>${title}</b></div>${parts}</div>`;
const pane = (name, aside, ...blocks) => card({ icon: "bell", title: name, aside, body: html`<div class="pad stack" style="gap:22px">${blocks}</div>` });
const small = (t) => html`<span class="muted" style="font-size:var(--fs-sm)">${t}</span>`;

// ---- the replies, in each channel -----------------------------------------------------------------------------

const WHY = [
  html`<b>The run:</b> pr-review read the thread and 3 earlier replies, and drafted a short reply in favour.`,
  html`<b>Why (the automation's own words):</b>`,
  quoted("You asked to weigh in on deprecations in your areas; this one touches the plugin docs you maintain."),
];

function replies(ch) {
  const tg = ch === "Telegram";
  const q = { quote: tg ? "reply" : "", who: tg ? "You" : "You · in the thread" };
  return [
    thread("snooze until monday", you("snooze until monday", q), reply("Snoozed until Mon 21 Dec 09:00. It comes back here then, with fresh buttons."), offer(`snoozed until Mon 21 Dec 09:00, from ${ch}.`)),
    thread("why: decides nothing, the buttons stay", you("why", q), reply(...WHY), small("The offer keeps its Approve and Reject buttons: asking why decides nothing.")),
    thread("reject: wrong list", you("reject: wrong list", q), reply(html`<span>Rejected from ${ch}. Your reason is kept:</span>`, quoted("wrong list")), offer(`rejected from ${ch}.`)),
    thread("reject", you("reject", q), reply(html`<span>Rejected from ${ch}, with no reason.</span>`), offer(`rejected from ${ch}.`)),
  ];
}

const NOTE_REPLY = "A reply is read by a parser, never a model. It acts only on the draft whose message it replies to, from your own account, while that message's buttons are live. Snooze and reject use the same check as the buttons: the text you were shown is still the draft's text.";

function grammarTable() {
  return tbl(["You write", "What happens", "Decides?"], [
    [mono("snooze 1h · 3h · tomorrow · monday"), "The draft leaves the Inbox until then (09:00 for tomorrow and monday), as Snooze… does; never past its deadline, and the answer says so when it cut it short. “snooze until monday” and “snooze for 3h” work too.", "no"],
    [mono("why"), "Hangar answers with the run's summary and the automation's reason, quoted as in the offer. The buttons stay.", "no"],
    [mono("reject"), "Rejects it from here, like the Reject button, with no reason.", "reject"],
    [mono("reject: <reason>"), "Rejects it and keeps your reason, as one typed in the Inbox. At most 500 characters; nothing in it is followed.", "reject"],
    [mono("help  ·  ?"), "Sends the help below, and changes nothing.", "no"],
  ]);
}

function telegramPage() {
  top(["Govern", "Alerts", "Replies in chat"]);
  layout("canvas").detail(html`${head("Replies in Telegram", ["reply to the offer message"], "Reply to Hangar's message with one of four short phrases. Hangar answers under your reply and edits the offer to say what came of it.")}
    ${pane("Telegram", "your reply is the right-hand bubble", ...replies("Telegram"))}
    ${card({ icon: "info", title: "The replies", aside: "fixed; nothing else is understood", body: grammarTable(), note: NOTE_REPLY })}`);
}

function slackPage() {
  top(["Govern", "Alerts", "Replies in chat"]);
  layout("canvas").detail(html`${head("Replies in Slack", ["reply in the offer's thread"], "Reply in the thread of Hangar's message. A message in the channel that is not in that thread is never read as a reply.")}
    ${pane("Slack", "your reply, then Hangar's answer in the same thread", ...replies("Slack"))}
    ${card({ icon: "info", title: "The replies", aside: "the same in Slack and Telegram", body: grammarTable(), note: NOTE_REPLY })}`);
}

// ---- help, and what is not understood -------------------------------------------------------------------------

const HELP = [
  html`<b>Reply with one of these:</b>`,
  html`<span class="mono">snooze 1h · 3h · tomorrow · monday<br>why<br>reject<br>reject: <i>your reason</i></span>`,
  html`<span>Approve is a button: Hangar never approves from text.</span>`,
];

function unknownPage() {
  top(["Govern", "Alerts", "Replies in chat"]);
  const exch = (text, ...extra) => thread(text, you(text, { quote: "reply" }), reply(...(extra.length ? extra : HELP)));
  const col = (name) => pane(name, "nothing is changed by any of these",
    exch("approve"), exch("yes, send it"),
    exch("reject wrong list", html`<b>Not understood.</b> To reject with a reason, put a colon after reject: <span class="mono">reject: wrong list</span>`),
    exch("snooze next week", html`<b>Not understood.</b> Snooze takes <span class="mono">1h</span>, <span class="mono">3h</span>, <span class="mono">tomorrow</span> or <span class="mono">monday</span>.`),
    exch("reject: xxxxxxxx… (700 characters)", html`<b>Too long for a reason.</b> At most 500 characters; nothing was changed. Write it in the Inbox if it needs more.`));
  layout("canvas").detail(html`${head("A reply Hangar does not understand", ["Telegram and Slack"], "One short answer under the reply, the same in both. Nothing is decided, snoozed or stored; the offer and its buttons are untouched.")}
    ${grid(2, [col("Telegram"), col("Slack")])}
    ${card({ icon: "shield", title: "Approval by text is impossible", aside: "by construction", body: html`<div class="pad">The parser has no approve verb. “approve”, “yes”, “ok”, “send it”, “lgtm” and a thumbs-up are the same as any other unknown text: help, and nothing changes. The Approve button is the only way to approve from a chat, and it is bound to the exact text shown.</div>` })}`);
}

// ---- refused: not live, not the owner, not a reply ------------------------------------------------------------

function closedPage() {
  top(["Govern", "Alerts", "Replies in chat"]);
  const col = (name) => pane(name, "a reply decides nothing here",
    thread("decided somewhere else", offer("rejected in the Inbox at 14:02."), you("snooze 1h", { quote: "reply" }), reply("Already decided: it is rejected now. Nothing was changed.")),
    thread("the offer expired (24 hours)", offer("these buttons expired. Open Hangar to decide."), you("why", { quote: "reply" }), reply("This message expired. Open Hangar to decide; nothing was changed.")),
    thread("the draft changed after it was shown", offer("replaced by a newer draft. Open Hangar for it."), you("reject: wrong list", { quote: "reply" }), reply("This draft changed after it was shown. Nothing was decided; open it in Hangar.")),
    thread(name === "Telegram" ? "not a reply to Hangar's message" : "in the channel, not in the offer's thread", you("snooze 1h"), small("Hangar says nothing and reads nothing into it. Only a reply to an offer is ever a command.")));
  layout("canvas").detail(html`${head("A reply to a message that is not live", ["Telegram and Slack"], "A reply to a closed offer says why in one line and decides nothing, as a button on it does. A message that is not a reply to an offer is ignored without an answer.")}
    ${grid(2, [col("Telegram"), col("Slack")])}
    ${card({ icon: "shield", title: "What “live” means", body: html`<div class="pad"><ul class="ap-rails">
      <li>The reply names the message of an offer Hangar posted in this chat, through this configuration of the chat.</li>
      <li>That offer was not used, closed or expired, and its draft is still waiting, unchanged and allowed in a chat.</li>
      <li>A reply that snoozes or rejects ends the offer, as a button press does: a second reply to it is Already decided.</li>
      <li><span class="mono">why</span> answers while the offer is live and ends nothing.</li></ul></div>` })}`);
}

function ownerPage() {
  top(["Govern", "Alerts", "Replies in chat"]);
  const col = (name) => pane(name, "someone who is not the owner replies in a shared chat",
    thread("the owner's offer; a colleague replies", offer(), you("reject: wrong list", { quote: "reply", who: "Sam · not the owner" }), small("Hangar says nothing in the chat and changes nothing. The only trace is one audit line. The offer and its buttons are untouched.")),
    thread("the owner replies in another chat", you("snooze 1h", { quote: "reply", who: "You · in another chat" }), small("Not the chat Hangar offered it in: ignored, with an audit line. A reply naming a message Hangar did not post is ignored too.")),
    thread("a reply to someone else's message", you("why", { quote: "reply" }), small("A reply to anything other than an offer Hangar posted is ignored without an answer.")));
  layout("canvas").detail(html`${head("A reply from someone who is not the owner", ["Telegram and Slack"], "The same rule as a button: only the owner's own account decides, checked before anything about the draft is looked at. Unlike a button there is no private way to answer, so Hangar answers nothing in a shared chat.")}
    ${grid(2, [col("Telegram"), col("Slack")])}
    ${card({ icon: "shield", title: "What is recorded", body: html`<div class="pad">Each refusal is one audit line: <span class="mono">remote.refused</span> with the channel, <span class="mono">by: reply</span> and the reason (<span class="mono">not_owner</span>, <span class="mono">wrong_chat</span>, <span class="mono">used</span>, <span class="mono">expired</span>, <span class="mono">changed</span>), and never the text of the reply. A refusal for the owner's own reply (used, expired, changed) is also answered in the chat, as in the previous page.</div>` })}`);
}

// ---- in Hangar afterwards -------------------------------------------------------------------------------------

function inboxDetail({ status, from = "" }) {
  const rejected = status === "rejected";
  return html`
    ${dhead(html`${pill(status, rejected ? "bad" : "warn")}<span class="muted">Reply on the dev list · sent through Gmail</span>`, rejected ? "" : html`${btn("Reject", { icon: "x", kbd: "r" })}${btn("Approve", { kind: "primary", icon: "send", kbd: "a" })}`, { href: "#", label: "Inbox" })}
    ${head(SUBJECT, [lnk("Weekly list digest", "#"), lnk("pr-review", "#"), html`proposed 2h ago`])}
    ${rejected ? alert(`Rejected from ${from}.`, html`You replied <span class="mono">reject: wrong list</span> to the message in ${from} 6 m ago. The message there says so. Your reason is kept with the rejection, as one typed here.`, "ok") : alert(`Snoozed until Mon 21 Dec 09:00, from ${from}.`, html`You replied <span class="mono">snooze until monday</span> in ${from}. The draft is away from the list until then and comes back with a note and a fresh message in ${from}. Nothing about it changed.`, "info", btn("Bring back now", { cls: "sm" }))}
    ${card({ title: "Text", body: html`<div class="draft-text">${BODY}</div>` })}
    ${card({ title: "Decision", body: grid(3, rejected
      ? [kv("Policy", "approve"), kv("Decided", "6m ago", html`from ${from} · by reply`), kv("Outcome", "rejected", html`<span class="muted">Your reason:</span> wrong list`)]
      : [kv("Policy", "approve"), kv("Decided", "—", "waiting for you, snoozed"), kv("Outcome", "—")]) })}`;
}

const list = (show, items) => html`<div class="list-top">${tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], show, "", { hrefFor: () => "#" })}</div>
  <div class="rows">${items.map(([id, t, age, tag, on]) => row(runRing(tag.startsWith("rejected") ? "failed" : "queued"), html`<a href="#">${t}</a>`, age, meta(tag ? [html`<span class="${tag.startsWith("rejected") ? "bad" : "info"}">${tag}</span>`, "pr-review"] : ["pr-review"]), { on, id }))}</div>`;

function rejectedPage() {
  top(["Work", "Inbox", SUBJECT]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(list("decided", [["d1", SUBJECT, "6m", "rejected from Telegram", true], ["d0", "Comment on example/lumen#4711", "3h", "rejected", false]]));
  D(inboxDetail({ status: "rejected", from: "Telegram" }));
}

function snoozedPage(from) {
  top(["Work", "Inbox"]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(html`${list("pending", [["d2", "Comment on example/lumen#4711", "2h", "", false]])}
    <div class="sect"><b>Snoozed</b> <span class="muted">1</span></div>
    <div class="sect-rows">${row(checkRing("warn"), html`<a href="#">${SUBJECT}</a>`, "until Mon 09:00", meta([html`<span class="info">snoozed from ${from}</span>`, "pr-review"]), { on: true, id: "sz" })}</div>`);
  D(inboxDetail({ status: "pending", from }));
}

function auditPage() {
  top(["Govern", "Audit log"]);
  const R = [
    ["6m", "me", "draft.rejected", "draft:0193a9…7c", { via: "telegram", by: "reply", reason: "wrong list" }],
    ["1h", "me", "draft.snoozed", "draft:0193a2…10", { via: "slack", by: "reply", until: "Mon 21 Dec 09:00" }],
    ["1h", "me", "remote.reply", "draft:0193a2…10", { channel: "slack", kind: "why" }],
    ["2h", "hangar", "remote.refused", "draft:0193a1…55", { channel: "telegram", by: "reply", why: "not_owner" }],
    ["3h", "hangar", "remote.refused", "draft:0193a0…08", { channel: "slack", by: "reply", why: "expired" }],
    ["3h", "hangar", "remote.reply", "draft:0193a0…08", { channel: "telegram", kind: "unknown" }],
  ];
  layout("canvas").detail(html`
    ${head("Audit log", ["append-only", "stored locally"], "What happened and who did it: runs, proposed and decided drafts (with the exact approved text), item changes, pauses and refreshes.")}
    ${card({ body: tbl([["When", "nw"], "Who", "What", "Subject", "Detail"], R.map(([when, who, what, subj, d]) => [`${when} ago`, who, mono(what), lnk(subj, "#", true), html`<details><summary class="muted">detail</summary>${code(JSON.stringify(d, null, 2), { lang: "json", box: false })}</details>`])),
      note: "A reply is recorded by its kind (snooze, why, reject, help, unknown) and its outcome. The text of an unknown reply is never stored; a reason is stored only on a rejection, as the Inbox's reason is." })}`);
}

// ---- Alerts and friction --------------------------------------------------------------------------------------

function alertsPage({ missing = false } = {}) {
  top(["Govern", "Alerts"]);
  const on = html`<div><b>Replies: on</b> <span class="muted">· snooze, why, reject: reply to a draft's message, from you only. Approve stays a button.</span></div>`;
  const line = (who, owner, hint) => html`<div><b>Approve from ${who}: on</b> · owner ${mono(owner)} · never for held, flagged, over-contract or Inbox-only drafts</div>
    <div class="muted">Listening (outbound only). Last press 12m ago, from you.</div>${hint || on}`;
  const slackHint = html`<div class="warn"><b>Replies: no message heard since Hangar started.</b> Slack: in the app's Event Subscriptions add the bot event for the configured conversation and its scope, then reinstall the app to the workspace: a direct message (${mono("D…")}) needs ${mono("message.im")} and ${mono("im:history")}; a channel (${mono("C…")}) ${mono("message.channels")} and ${mono("channels:history")} if it is public, or ${mono("message.groups")} and ${mono("groups:history")} if it is private; an older private channel or a group DM (${mono("G…")}) ${mono("message.groups")} and ${mono("groups:history")}, or ${mono("message.mpim")} and ${mono("mpim:history")}. The buttons still work.</div>`;
  layout("canvas").detail(html`${head("Alerts", ["where Hangar tells you"], "Channels, kinds and quiet hours.")}
    ${card({ title: "Channels", body: tbl(["Channel", "State", "Kinds", "Status"], [
      ["Telegram", pill("pass", "ok"), html`budget, disk, held · bot ${mono("•••••:AAE…")}, chat ${mono("5123…")}`, line("Telegram", "5123…", "")],
      ["Slack", pill("pass", "ok"), html`held, run_failed, budget · ${mono("hooks.slack.com/…/•••••")}`, line("Slack", "U02…8Q", missing ? slackHint : "")],
    ]), note: "Replies have no setting of their own: they work wherever Approve from chat is on, and are heard only from its owner." })}`);
}

function frictionPage() {
  top(["App", "Settings", "Friction"]);
  layout("canvas").detail(html`${head("Friction log", ["this machine only", "12,408 events", "kept 180 days"], "How much effort Hangar asks of you.")}
    ${card({ icon: "send", title: "Decisions made in chat", aside: "last 8 weeks, by kind", body: tbl(["Kind", ["Count", "num"], "Detail"], [
      ["Approve (button)", html`<b>41</b>`, "from Telegram 29 · from Slack 12"],
      ["Reject (button)", html`<b>9</b>`, "from Telegram 6 · from Slack 3"],
      ["Reject (reply)", html`<b>5</b>`, "4 with a reason · 1 without"],
      ["Snooze (reply)", html`<b>12</b>`, "1h 3 · 3h 2 · tomorrow 4 · monday 3"],
      ["Why (reply)", html`<b>7</b>`, "asked before 5 approvals, 1 rejection; 1 left waiting"],
      ["Not understood", html`<b>3</b>`, "answered with help; the text is not kept"],
    ]), note: "Counted as kind chat.reply with the verb as its element (a snooze also counts as snooze.set, a reject as draft.decided). Counts only: kinds and numbers, never the text of a reply or a reason. If “not understood” stays high, the phrases do not fit how you write." })}`);
}

// ---- states ---------------------------------------------------------------------------------------------------

view("replies", {
  label: "Replies in chat",
  icon: "bell",
  nav: "alerts",
  summary: "Short replies to a draft's chat message: snooze, why, reject with a reason (#80).",
  shape: "canvas",
  states: {
    telegram: { label: "Telegram: each reply and Hangar's answer", shape: "canvas", nav: "alerts", tall: true, covers: ["snooze <preset>", "why", "reject", "reject: <reason>", "the offer edited to say what came of it"], render: telegramPage },
    slack: { label: "Slack: the same four, in the offer's thread", shape: "canvas", nav: "alerts", tall: true, covers: ["thread reply to the offer", "Hangar answers in the thread"], render: slackPage },
    unknown: { label: "A reply Hangar does not understand: help, nothing changes (approve by text is impossible)", shape: "canvas", nav: "alerts", tall: true, covers: ["unknown text", "approve / yes / send it", "reject without a colon", "unknown snooze time", "a reason over 500 characters"], render: unknownPage },
    closed: { label: "A reply to an offer that is decided, expired or changed; a message that is not a reply", shape: "canvas", nav: "alerts", tall: true, covers: ["liveness", "Already decided", "expired", "changed", "reply-to binding"], render: closedPage },
    "not-owner": { label: "A reply from someone who is not the owner, or from the wrong chat", shape: "canvas", nav: "alerts", tall: true, covers: ["identity", "wrong chat", "refusal audited without the text"], render: ownerPage },
    rejected: { label: "Inbox: rejected from Telegram with a reason", sel: true, tall: true, covers: ["decided_via telegram", "the reason kept", "Your reason"], render: rejectedPage },
    snoozed: { label: "Inbox: snoozed by a Slack reply, in the Snoozed section", sel: true, tall: true, covers: ["draft snoozed via slack", "Bring back now"], render: () => snoozedPage("Slack") },
    audit: { label: "Audit log: reject with a reason, snooze, why, refusals and an unknown reply", shape: "canvas", nav: "audit", tall: true, covers: ["draft.rejected {reason, via}", "draft.snoozed", "remote.reply", "remote.refused"], render: auditPage },
    alerts: { label: "Alerts: Replies on, beside Approve from chat", shape: "canvas", nav: "alerts", covers: ["Replies line per channel"], render: () => alertsPage() },
    "alerts-not-heard": { label: "Alerts: no reply heard since Hangar started (Slack events missing; the steps follow the conversation kind)", shape: "canvas", nav: "alerts", covers: ["listener sees no message events", "what to change"], render: () => alertsPage({ missing: true }) },
    friction: { label: "Friction log: decisions made in chat, by kind", shape: "canvas", nav: "settings", covers: ["friction kind chat.reply, element snooze|why|reject|help|unknown; the decision itself stays draft.decided (how, via)", "snooze.set for a snooze"], render: frictionPage },
  },
});
