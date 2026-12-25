// #75 Send unless you stop it: a delayed send between approval and autopilot.
//
// The action's policy stays `approve`; the automation's file gains `send_after:` for the action. A waiting
// draft of such an action carries a countdown, which starts only when a notification reached the owner, does
// not run in quiet hours or away time, and ends in one of: sent, stopped, approved, rejected, or waits (the draft
// stays an ordinary waiting draft, with the reason). Stop, Approve and Undo are the owner's; nothing here sends
// without passing the same gate as an Inbox approval, against the text that was shown.
//
// This file draws the Inbox states of the feature (they sit beside the Inbox's own states, which live in
// views/inbox.js), the Actions note, Today's line, the chat messages and the friction measure.
import { view, layout, top, html, head, card, kv, grid, btn, empty, pill, lnk, meta, runRing, keys, dialog, dialogActions, toasts, checkRing, ring, tbl, row, dhead, tabs, alert, diff, spark } from "../mock.js";
import { questionBlock } from "../question.js";

const mono = (t) => html`<span class="mono">${t}</span>`;
const SUBJECT = "Team note: 7 open PRs, 3 waiting on review";
const BODY = `7 open PRs on example/lumen, 3 waiting on review.

- #4711 Add retry backoff to the HTTP client (review requested)
- #4718 Split the storage backends into a package
- #4722 Docs for the admin CLI

Board: https://github.com/example/lumen/pulls`;
const AUTO = "pr-digest";
const ACTION = "team-note";

// ---- the list -------------------------------------------------------------------------------------------------

const tag = (state) => ({
  running: html`<span class="info">sends 14:30 unless stopped</span>`,
  waiting: html`<span class="warn">countdown not started</span>`,
  paused: html`<span class="warn">paused until 07:00</span>`,
  away: html`<span class="warn">paused until Fri 18:00</span>`,
  stopped: html`<span class="muted">stopped by you</span>`,
  ended: html`<span class="warn">countdown ended: waiting</span>`,
  sending: html`<span class="info">sending</span>`,
  none: "",
}[state]);

function draftRow(id, subject, age, state, on) {
  const ring = state === "sending" ? "running" : "queued";
  return row(runRing(ring), html`<a href="#">${subject}</a>`, age, meta([tag(state), "Team note", "Weekly PR digest · 15 Dec"]), { on, id });
}

function list(sel, rows, show = "pending") {
  return html`<div class="list-top">${tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], show, "", { hrefFor: () => "#" })}</div>
    <div class="rows">${rows.map(([id, subject, age, state]) => draftRow(id, subject, age, state, id === sel))}</div>
    ${keys([["j k", "move"], ["a", "approve"], ["s", "stop the countdown"], ["r", "reject"]])}`;
}

const OTHERS = [
  ["o1", "Re: [DISCUSS] Deprecate the legacy plugin API", "2h", "none"],
  ["o2", "Comment on example/lumen#4711", "2h", "none"],
];

// ---- the draft detail -----------------------------------------------------------------------------------------

/** The countdown card: where it is, what it is counting, through what, and what ends it. */
function countdownCard({ bar = 0.2, left = "24 min", sendsAt = "14:30", since = "14:00", via = "Telegram", paused = "" }) {
  const pct = Math.round(bar * 100);
  return card({
    icon: "clock", title: "Countdown", aside: paused ? html`<span class="warn">paused</span>` : "send unless you stop it · 30 minutes",
    body: html`<div class="pad stack">
      <div class="meter"><i style="width:${pct}%;background:${paused ? "var(--warn)" : "var(--text-2)"}"></i></div>
      ${grid(3, [
        kv(paused ? "Time left (kept)" : "Time left", left, paused ? paused : `sends at ${sendsAt}`),
        kv("Counting since", since, via === "the Inbox" ? "you opened it here" : `${via} showed it with Stop`),
        kv("It goes", "as Send does", "the same check as Approve, against exactly this text"),
      ])}
    </div>`,
    note: html`The countdown runs only while you could have seen the draft with a way to stop it: it starts when you open the draft here, or when Slack or Telegram shows it with Stop. It does not run during quiet hours or away time. A change to the text, the recipients or the action ends it: the draft then waits for you.`,
  });
}

function textCard() {
  return card({ title: "Text", right: btn("Copy", { icon: "copy", cls: "sm" }), body: html`<div class="draft-text">${BODY}</div>` });
}

function deliveryCard() {
  return card({ icon: "send", title: "Delivery", body: grid(3, [
    kv("Via", "Gmail, through Claude Code", "no tools to read mail; Hangar approves the one call, with your text"),
    kv("Where", "a new message", SUBJECT),
    kv("To", "team@example.org", "sent here before, 9 times"),
  ]), note: "Send waits 60 s so you can undo." });
}

function decisionCard({ policy, decided = "—", from = "", outcome = "—" }) {
  return card({ title: "Decision", body: grid(3, [kv("Policy", policy), kv("Decided", decided, from), kv("Outcome", outcome)]) });
}
const POLICY = html`approve <span class="muted">· send unless you stop it, 30 min · since 18 Dec</span>`;

/** The buttons in the header for a waiting draft. `stop`: the countdown is live and Stop is offered. */
function waitingButtons({ stop = false } = {}) {
  return html`${btn("Reject", { icon: "x", kbd: "r" })}${stop ? btn("Approve", { icon: "send", kbd: "a" }) : ""}${stop ? btn("Stop", { kind: "primary", icon: "pause", kbd: "s" }) : btn("Approve", { kind: "primary", icon: "send", kbd: "a" })}`;
}

function detail({ pillText = "waiting", tone = "warn", buttons, sub = "Team note · sent through Gmail", banner = "", cards = "", decision, proposed = "6m" }) {
  return html`
    ${dhead(html`${pill(pillText, tone)}<span class="muted">${sub}</span>`, buttons, { href: "#", label: "Inbox" })}
    ${head(SUBJECT, [lnk("Weekly PR digest", "#"), lnk(AUTO, "#"), html`proposed ${proposed} ago`, html`<b>a new message to team@example.org</b>`])}
    ${banner}
    ${cards}
    ${textCard()}
    ${deliveryCard()}
    ${decision || decisionCard({ policy: POLICY })}`;
}

const running = () => detail({
  pillText: "sends 14:30", tone: "info", buttons: waitingButtons({ stop: true }),
  banner: alert("Sends at 14:30 unless you stop it.", html`In 24 min. Stop turns it into an ordinary waiting draft; Approve sends it now. Nothing leaves before then, and it goes only as exactly this text.`, "info"),
  cards: countdownCard({ bar: 0.2 }), proposed: "6m",
});

const notStarted = () => detail({
  buttons: waitingButtons(), proposed: "3m",
  banner: alert("The countdown has not started.", html`It starts when you open this draft here, or when Slack or Telegram shows it with a Stop button. A desktop notification starts nothing: Hangar cannot know it was seen. Until then this draft waits as any draft does. Approve or Reject it here at any time.`, "warn"),
  cards: card({ icon: "clock", title: "Countdown", aside: "not started", body: html`<div class="pad stack">${grid(3, [
    kv("Will send after", "30 minutes", "from when you open it or a chat shows it with Stop"),
    kv("Shown with Stop", html`<span class="warn">not yet</span>`, "not opened here · no Telegram or Slack offer posted"),
    kv("It goes", "only if you do not stop it", "and every check still passes")])}</div>`,
    note: "Opening the draft during quiet hours or away time does not count; neither does a plain alert, a folded summary, a desktop notification, Teams or a webhook." }),
});

// Opened here while quiet hours hold it: it was shown, but nothing started and nothing is kept, so there is no Stop yet.
const notStartedHeld = () => detail({
  buttons: waitingButtons({ stop: false }), proposed: "3m",
  banner: alert("Opened here, but quiet hours hold it until 07:00.", html`This computer is in quiet hours, so the countdown did not start, and this open is not kept. It starts when quiet hours end if this draft is still open here, or when you open it again, or when Slack or Telegram shows it with Stop. Until then it waits as any draft does: Send or Reject it here at any time. Nothing sends meanwhile.`, "warn"),
  cards: card({ icon: "clock", title: "Countdown", aside: "not started", body: html`<div class="pad stack">${grid(3, [
    kv("Will send after", "30 minutes", "from when you open it again, or a chat shows it with Stop"),
    kv("Shown with Stop", html`<span class="warn">held</span>`, "quiet hours until 07:00"),
    kv("It goes", "only if you do not stop it", "and every check still passes")])}</div>` ,
    note: "Opening the draft during quiet hours or away time never starts it later by itself." }),
});

// A chat showed it with Stop while this computer's quiet hours hold it: told, so Stop works, but not counting yet.
const toldHeld = () => detail({
  buttons: waitingButtons({ stop: true }), proposed: "3m",
  banner: alert("Telegram showed it with Stop, but it is not counting yet.", html`This computer is in quiet hours until 07:00, so the countdown waits. It starts by itself once it can count, and sends unless you stop it. Stop works now: the draft then waits for you as any draft does. Nothing sends meanwhile.`, "warn"),
  cards: card({ icon: "clock", title: "Countdown", aside: "not started", body: html`<div class="pad stack">${grid(3, [
    kv("Will send after", "30 minutes", "from when it can count"),
    kv("Shown with Stop", "Telegram", "quiet hours hold the count until 07:00"),
    kv("It goes", "only if you do not stop it", "and every check still passes")])}</div>` ,
    note: "A countdown that was told but could not count yet can still be stopped, and then never starts." }),
});

// Its Telegram message with Stop could not be replaced: the countdown waits until a Stop is live again.
const pausedNoStop = () => detail({
  pillText: "paused", tone: "warn", buttons: waitingButtons({ stop: true }), proposed: "23h",
  banner: alert("Paused: the Stop in Telegram is gone. 6 min left.", html`The Telegram message that showed this draft with Stop expired, and Hangar could not post a fresh one. The countdown does not run without a Stop you can press. It counts again when a new message with Stop is posted, or when you open this draft here; Stop and Send work here now.`, "warn"),
  cards: countdownCard({ bar: 0.9, left: "6 min", sendsAt: "6 min after a Stop is live again", since: "yesterday 14:00", via: "Telegram", paused: "resumes when a Stop is live again, or when you open it here" }),
});

const pausedConnectionDown = () => detail({
  pillText: "paused", tone: "warn", buttons: waitingButtons({ stop: true }), proposed: "23h",
  banner: alert("Paused for the chat connection being down. 6 min left.", html`Hangar's connection to Telegram is down, so a Stop pressed there would not be read. The countdown does not run without a Stop that is read. It counts again when the connection is back and the chat's message still has its Stop, or when you open this draft here; Stop and Send work here now.`, "warn"),
  cards: countdownCard({ bar: 0.9, left: "6 min", sendsAt: "6 min after the connection is back", since: "yesterday 14:00", via: "Telegram", paused: "resumes when the connection to Telegram is back, or when you open it here" }),
});

const pausedQuiet = () => detail({
  pillText: "paused", tone: "warn", buttons: waitingButtons({ stop: true }), proposed: "8h",
  banner: alert("Paused for quiet hours until 07:00. 12 min left.", html`The countdown does not run while you cannot be told. It resumes at 07:00 with the 12 minutes it had left, and sends at 07:12 unless you stop it. Stop and Approve work now.`, "warn"),
  cards: countdownCard({ bar: 0.6, left: "12 min", sendsAt: "07:12", since: "21:30", via: "Telegram", paused: "resumes 07:00 (quiet hours 22:00 to 07:00)" }),
});

const pausedAway = () => detail({
  pillText: "paused", tone: "warn", buttons: waitingButtons({ stop: true }), proposed: "1d",
  banner: alert("Paused while you are away, until Fri 18:00. 18 min left.", html`Away mode holds the countdown. When you are back (Fri 18:00, or Back now) it resumes with its 18 minutes and the draft is among what waits on the return list. Nothing sends while you are away.`, "warn"),
  cards: countdownCard({ bar: 0.4, left: "18 min", sendsAt: "18 min after you are back", since: "Tue 14:00", via: "the Inbox", paused: "resumes when you are back" }),
});

const stopped = () => detail({
  buttons: waitingButtons(), proposed: "31m",
  banner: alert("You stopped the countdown at 14:12.", html`This is an ordinary waiting draft now: Approve, edit or Reject. It will not start another countdown. Stopping does not switch send-after off for ${mono(ACTION)}; only an undo of a send does that.`, "ok"),
  decision: decisionCard({ policy: POLICY, decided: "—", from: "stopped at 14:12 from Telegram", outcome: "waiting for you" }),
});

const REASONS = {
  changed: ["The countdown ended: this draft changed after it started.", "Its text was replaced by a newer version of the run's draft at 14:21, so what would go is no longer what the notification showed. Read it again, then Approve or Reject. A changed draft is never sent on a countdown that was started for the old text."],
  offline: ["The countdown ended while Hangar was not running.", "Its time came at 14:30, and Hangar was stopped from 14:18 to 14:41. A draft whose time passed while Hangar was off is never sent when it starts again: it waits for you."],
  refused: ["The countdown ended: it is not allowed any more.", html`Its recipient ${mono("ops@example.org")} is new: this automation has not sent ${mono(ACTION)} there before. Send-after covers only people already sent to. It waits for you, as a draft with no countdown does.`],
};
const ended = (why) => detail({
  buttons: waitingButtons(), proposed: "25m",
  banner: alert(REASONS[why][0], REASONS[why][1], "warn"),
  decision: decisionCard({ policy: POLICY, outcome: "waiting for you" }),
});

const sentUndo = () => detail({
  pillText: "sending", tone: "info", proposed: "31m",
  buttons: html`${btn("Undo", { icon: "x", kbd: "u" })}${btn("Send now", { kind: "primary", icon: "send", kbd: "n" })}`,
  banner: alert("Sent at 14:30: nobody stopped it. Sending in 42 s.", html`The countdown ended and the draft went through the same check as Approve, against exactly the text you were shown. Undo puts it back here, unchanged. It also switches send-after off for ${mono(ACTION)} (a note stays for 14 days), and nothing of this action goes unattended until you turn it on again.`, "info", btn("Undo", { cls: "sm", icon: "x" })),
  decision: decisionCard({ policy: POLICY, decided: "14:30", from: "Hangar, after the countdown", outcome: "—" }),
});

const sent = () => detail({
  pillText: "sent", tone: "ok", buttons: "", proposed: "40m",
  banner: alert("Sent at 14:31: nobody stopped it.", html`Replied through Gmail 31 minutes after a notification reached you. It counts toward ${lnk("earned autopilot", "#")} as an unchanged approval (4 of 10).`, "ok"),
  decision: decisionCard({ policy: POLICY, decided: "14:30", from: "Hangar, after the countdown", outcome: "sent; read back, text unchanged" }),
});

const noCountdown = () => detail({
  buttons: waitingButtons(), proposed: "6m",
  banner: alert("No countdown: it goes to somebody new.", html`${mono("ops@example.org")} has not had a ${mono(ACTION)} from this automation before. Send-after covers only people it has already sent this action to. Decide it as you do today.`, "info"),
  cards: card({ icon: "shield", title: "When a draft never gets a countdown", aside: "it waits here as it does today", body: html`<div class="pad"><ul class="ap-rails">
    <li>Its automation is held after a possible prompt injection, or its case is flagged.</li>
    <li>It is over its action's contract, or the action changed since it was proposed.</li>
    <li>It goes to somebody the automation has not sent this action to before.</li>
    <li>Its automation is in shadow mode, or its action says ${mono("never_auto")}, ${mono("review_alone")} or sends something destructive.</li>
    <li>Hangar has not checked where it goes, or the run would search your mail for the thread.</li>
  </ul></div>`, note: "Each is checked again when the time comes, by the same rule the batch list uses. A draft with no countdown says which one it was." }),
});

// ---- the offer ------------------------------------------------------------------------------------------------

const ch = (id, label, effect, widens = false) => ({ id, label, effect, widens });
const OFFER_Q = { kind: "suggestion", recommended: "change", reason: "you approved its last 10 drafts unchanged over 12 days", choices: [
  ch("change", "Accept…", "Widens: Weekly PR digest's team notes then go out after 30 minutes unless you stop one; Stop, Approve and Undo all work, and the first undo switches it off.", true),
  ch("keep", "Keep approving", "Changes nothing and is not offered again.")] };
const OFFER_DRAFTS = [
  ["Team note: 7 open PRs, 3 waiting on review", "18 Dec"], ["Team note: 6 open PRs, 2 waiting on review", "15 Dec"],
  ["Team note: 8 open PRs, 4 waiting on review", "13 Dec"], ["Team note: 5 open PRs, 1 waiting on review", "10 Dec"],
  ["Team note: 5 open PRs, none waiting on review", "8 Dec"],
];
const contract = () => html`<span class="chipset"><span class="chip">to: team@example.org</span><span class="chip">links only to github.com</span><span class="chip">at most 600 characters</span></span>`;
const offerTitle = html`Send ${mono(ACTION)} drafts from ${mono(AUTO)} after 30 minutes unless you stop them?`;

function delayCard(on = "30 min") {
  return card({ icon: "clock", title: "Delay", tag: 3, body: html`<div class="pad stack"><div class="chipset">${["10 min", "30 min", "1 hour"].map((o) => o === on ? pill(o, "info") : html`<span class="chip">${o}</span>`)}</div>
    <div>Each draft waits this long after a notification reached you. <b>${on}</b> is the one offered; pick another before you accept. It never runs in quiet hours or away time.</div></div>` });
}

function offerDetail(status = "pending") {
  const pending = status === "pending";
  return html`
    ${dhead(html`${pill(pending ? "suggested setting" : status, pending ? "info" : "ok")}<span class="muted">from your own decisions · you decide</span>`,
      pending ? html`${btn("Keep approving", { icon: "x", kbd: "r" })}${btn("Accept…", { kind: "primary", icon: "check", kbd: "a" })}` : btn("Undo", { icon: "refresh" }), { href: "#", label: "Inbox" })}
    ${head(offerTitle, [lnk(ACTION, "#"), lnk(AUTO, "#"), "you approved the last 10 unchanged", "suggested 2h ago"])}
    ${pending ? questionBlock(OFFER_Q) : alert("On since 18 Dec.", "14 sent after the countdown, 3 stopped by you, 0 undone. Each waited 30 minutes after a notification reached you.", "ok")}
    ${card({ icon: "inbox", title: "The record", tag: 1, aside: "10 drafts, no edit", body: html`<div class="pad stack">${grid(2, [kv("Approved with no edit", "10 of 10", "none flagged, none held"), kv("Over", "12 days", "first 6 Dec · last 18 Dec")])}
      ${tbl(["Last drafts", "Approved"], OFFER_DRAFTS.map(([s, w]) => [lnk(s, "#"), w]))}</div>`,
      note: html`The same record earned autopilot uses: your own decisions on ${mono(ACTION)} drafts from ${mono(AUTO)}. A draft that goes after its countdown counts toward it as an unchanged approval; a stopped one does not.` })}
    ${card({ icon: "shield", title: "Applies to", tag: 2, body: html`<div class="pad">${contract()}</div>`, note: "Built from what those 10 drafts used, and nothing wider: the same recipients only. A draft outside it, or to somebody new, waits for you as today." })}
    ${delayCard()}
    ${card({ icon: "pause", title: "What Stop does", tag: 4, body: html`<div class="pad"><ul class="ap-rails">
      <li>Stop turns the draft into an ordinary waiting draft. Nothing else changes: later drafts still get a countdown.</li>
      <li>Approve sends at once, as today. Reject drops it.</li>
      <li>Undo after a send switches send-after off for this action and puts the draft back in the Inbox.</li>
      <li>The countdown never runs unseen: not before a notification reached you, not in quiet hours or away time, and a draft whose time passed while Hangar was off waits for you.</li></ul></div>` })}`;
}

function offerPage(status = "pending") {
  top(["Work", "Inbox", "Send unless you stop it"]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(html`<div class="list-top">${tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], "pending", "", { hrefFor: () => "#" })}</div>
    <div class="rows">${row(runRing("queued"), html`<a href="#">${offerTitle}</a>`, "2h", meta([html`<span class="info">send unless you stop it</span>`, "you approved the last 10 unchanged", "over 12 days"]), { on: true, id: "s6" })}${OTHERS.map(([id, s, a, st]) => draftRow(id, s, a, st, false))}</div>${keys([["j k", "move"], ["a", "accept"], ["r", "keep approving"]])}`);
  D(offerDetail(status));
}

function offerConfirm() {
  dialog("Send team-note drafts from pr-digest after 30 minutes unless you stop them?", html`<div>Hangar adds one part to <span class="mono">automations/pr-digest/automation.yaml</span>:</div>
    ${diff([["", "permissions:"], ["", "  default: never"], ["", "  team-note: approve"], ["+", "send_after:"], ["+", "  team-note:"], ["+", "    delay_secs: 1800"], ["+", "    contract:"], ["+", "      to: [team@example.org]"], ["+", "      links: [github.com]"], ["+", "      max_chars: 600"]])}
    <div class="muted">The policy stays <span class="mono">approve</span>; nothing else in the file changes. A draft inside that contract, to somebody sent to before, is sent 30 minutes after a notification reached you unless you press Stop, and you can Undo it after. Undo from here or from the automation removes exactly these lines.</div>`,
    dialogActions("Change", { icon: "check" }), { icon: "clock" });
}

function revertedNote() {
  top(["Work", "Inbox", "Send unless you stop it went back to approval"]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(html`<div class="list-top">${tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], "pending", "", { hrefFor: () => "#" })}</div>
    <div class="rows">${row(checkRing("warn"), html`<a href="#">Send unless you stop it for ${mono(ACTION)} went back to approval</a>`, "1h", meta([html`<span class="info">send unless you stop it off</span>`, "you undid a send on 22 Dec"]), { on: true, id: "n1" })}${OTHERS.map(([id, s, a, st]) => draftRow(id, s, a, st, false))}</div>`);
  D(html`
    ${dhead(html`${pill("send unless you stop it off", "info")}<span class="muted">a note from Hangar · 1h ago · leaves in 14 days</span>`, btn("Open the draft", { kind: "primary", icon: "inbox" }), { href: "#", label: "Inbox" })}
    ${head(html`Send unless you stop it for ${mono(ACTION)} went back to approval`, [lnk(AUTO, "#"), "since 1h ago"])}
    ${alert(html`${mono(ACTION)} drafts from ${mono(AUTO)} wait for you again.`, "You undid a send on 22 Dec (Team note: 7 open PRs, 3 waiting on review, sent at 14:30, undone at 14:31). That draft is back in the Inbox, unchanged, and is never sent unattended. It is offered again after 10 more drafts you approve unchanged.", "info")}`);
}

// ---- Actions, Today, chat, friction ---------------------------------------------------------------------------

function actionsPage() {
  top(["Govern", "Actions"]);
  layout("canvas").detail(html`
    ${head("Actions", [html`defined in <span class="mono">actions.yaml</span>`], "Automations never act outward themselves. They propose drafts naming one of these actions; each automation's permissions decide whether it runs automatically, waits for approval, or is refused.")}
    ${card({ icon: "send", title: "Actions", body: tbl(["Action", "Kind", "Runs", "Contract", "Policy per automation"], [[
      html`<b>Team note</b> ${mono(ACTION)}<div class="muted">A note to the team through Gmail; Send waits a minute so you can undo.</div>`, "agent", "Claude Code sends it through Gmail; 60 s to undo",
      html`<span class="chipset"><span class="chip">to team@example.org</span><span class="chip">links only to github.com</span><span class="chip">at most 600 characters</span></span>`,
      html`<span class="chipset"><span class="chip">pr-digest: <b>approve</b></span><span class="ap-tag">send unless you stop it · 30 min · since 18 Dec</span></span><span class="chipset" style="margin-top:6px"><span class="chip">pr-review: <b>approve</b></span></span>`]]) })}
    ${card({ icon: "clock", title: "Send unless you stop it", aside: "from your file's send_after:", body: tbl(["Action in automation", "Delay", "Since", "Sent", "Stopped", ""], [[
      html`<b>Team note</b> in ${lnk("Weekly PR digest", "#")}`, "30 min", "18 Dec", html`<b>14</b> <span class="muted">after the countdown</span>`, html`<b>3</b> <span class="muted">by you (18%)</span>`,
      html`<div class="tune-btns">${btn("Change delay…", { cls: "sm" })}${btn("Turn off", { cls: "sm", icon: "x" })}</div>`]]),
      note: "The policy stays approve. Turning it off, or an undo of a send, removes the send_after entry; drafts then wait for you as before. Each draft sent this way counts toward earned autopilot as an unchanged approval." })}`);
}

/** #85: a changed delay and a turn-off say so in History, and the toast offers Undo; Undo is one more row. */
function entryHistoryPage(kind) {
  top(["Govern", "Actions"]);
  const rows = {
    changed: [[html`<b>you</b>`, html`Send unless you stop it, delay of ${ACTION}: 30 min → 10 min`, "just now"]],
    off: [[html`<b>you</b>`, html`Send unless you stop it turned off for ${ACTION}: its drafts wait for you again`, "just now"]],
    undone: [
      [html`<b>you</b>`, html`Send unless you stop it turned back on for ${ACTION}, after 30 min`, "just now"],
      [html`<b>you</b>`, html`Send unless you stop it turned off for ${ACTION}: its drafts wait for you again`, "1m"],
    ],
    "undone-delay": [
      [html`<b>you</b>`, html`Send unless you stop it, delay of ${ACTION} put back to 30 min`, "just now"],
      [html`<b>you</b>`, html`Send unless you stop it, delay of ${ACTION}: 30 min → 10 min`, "1m"],
    ],
  }[kind];
  layout("canvas").detail(html`
    ${head("Weekly PR digest", ["History"])}
    ${card({ icon: "clock", title: "History", aside: "changes made through Hangar, newest first", body: html`${tbl(["By", "Change", "Since"], [...rows, [html`<b>you</b>`, "Tags set: reports", "6d"]])}<div class="pad muted">Edits you make in an editor are not recorded here. Undo and Revert stay on their own cards.</div>` })}`);
  if (kind === "changed") toasts([["Delay changed", "ok", "Undo"]]);
  if (kind === "off") toasts([["Turned off: its drafts wait for you again", "ok", "Undo"]]);
  if (kind === "undone") toasts([["Put back: the entry is as it was", "ok"]]);
  if (kind === "undone-delay") toasts([["Put back: the entry is as it was", "ok"], ["Not undone: This setting was changed again since, so it cannot be undone from here.", "bad"]]);
}

function todayLine({ title, sub, when, go }) {
  return html`<div class="tl-line"><span class="tl-ring">${ring("warn")}</span><span class="tl-what"><span class="tl-title">${title}</span><span class="tl-sub">${sub}</span></span><span class="tl-when">${when}</span><span class="tl-go" style="display:flex;gap:12px;align-items:center">${go}</span></div>`;
}
function todayPage() {
  top(["Work", "Today"]);
  layout("canvas").detail(html`
    ${head("Today", ["Some things need you."])}
    ${card({ icon: "inbox", title: "Now", aside: "3 waiting on you", right: lnk("open the inbox", "#/inbox"), body: html`<div class="tl">
      ${todayLine({ title: SUBJECT, sub: html`Draft · sends at 14:30 unless you stop it · ${lnk(AUTO, "#")}`, when: "in 24 min", go: html`${btn("Stop", { cls: "sm", kind: "primary", icon: "pause" })}${lnk("Review", "#")}` })}
      ${todayLine({ title: "Weekly digest for the platform channel", sub: html`Draft · countdown paused until 07:00, 12 min left · ${lnk("pr-digest", "#")}`, when: "yesterday 21:30", go: html`${btn("Stop", { cls: "sm", icon: "pause" })}${lnk("Review", "#")}` })}
      ${todayLine({ title: "Re: deprecating the legacy plugin layer", sub: html`Draft · reply draft waiting · ${lnk("pr-review", "#")}`, when: "yesterday 17:40", go: lnk("Review", "#") })}
    </div>` })}`);
}

const bubble = (who, ...parts) => html`<div style="max-width:380px;background:var(--panel-2);border:1px solid var(--line);border-radius:12px;padding:12px 14px;display:grid;gap:8px"><b style="font-size:var(--fs-sm);color:var(--muted)">${who}</b>${parts}</div>`;
const chatBtns = (...labels) => html`<div class="chipset">${labels.map((l, i) => html`<span class="chip" style="padding:5px 14px${i === 0 ? ";border-color:var(--sel-line);color:var(--sel-ink)" : ""}">${l}</span>`)}</div>`;
function chatPage() {
  top(["Govern", "Alerts", "Send unless you stop it in chat"]);
  const col = (name) => card({ icon: "bell", title: name, aside: "what the message says", body: html`<div class="pad stack">
    ${bubble("Hangar", html`<b>Team note: 7 open PRs, 3 waiting on review</b>`, html`<span>To team@example.org · a new message · 7 open PRs on example/lumen, 3 waiting on review.</span>`, html`<span>Sends at 14:30 unless you stop it.</span>`, chatBtns("Stop", "Approve", "Reject"))}
    ${bubble("Hangar", html`<b>Team note: 7 open PRs, 3 waiting on review</b>`, html`<span>Hangar: these buttons are about to expire; a fresh message follows.</span>`)}
    ${bubble("Hangar", html`<b>Team note: 7 open PRs, 3 waiting on review</b>`, html`<span>To team@example.org · a new message · 7 open PRs on example/lumen, 3 waiting on review.</span>`, html`<span>Send unless you stop it: it is counting, and goes in about 4 min unless you stop it. Press Stop to keep it waiting.</span>`, chatBtns("Stop", "Approve", "Reject"))}
    ${bubble("Hangar", html`<b>Team note: 7 open PRs, 3 waiting on review</b>`, html`<span>Stopped at 14:12. It waits for you in Hangar.</span>`)}
    ${bubble("Hangar", html`<b>Team note: 7 open PRs, 3 waiting on review</b>`, html`<span>Sent at 14:30: nobody stopped it. Undo in Hangar for the next 60 s.</span>`)}
  </div>`, note: "Each button works once and only for the text shown; one that no longer matches says so. The countdown starts when this message was posted, not before; a message whose Stop is about to expire is replaced by a fresh one, posted before the old one is closed, that says how long is left." });
  layout("canvas").detail(html`${head("Send unless you stop it in chat", ["Telegram and Slack"], "The offer message names the delay and carries Stop: the countdown starts once it was posted. A stopped or sent draft edits the message to say so, and its buttons stop working.")}
    ${grid(2, [col("Telegram"), col("Slack")])}
    ${card({ icon: "bell", title: "This Mac", aside: "desktop notification", body: html`<div class="pad stack">
      ${bubble("Hangar · This Mac", html`<b>Approval needed: Weekly PR digest</b>`, html`<span>Team note draft. Open Hangar to read it; it counts down once you open it there.</span>`)}
      ${bubble("Hangar · Linux desktop, with Approve from notifications on (#72)", html`<b>Sends at 14:30 unless you stop it</b>`, html`<span>Team note: 7 open PRs, 3 waiting on review.</span>`, chatBtns("Stop", "Approve"))}
    </div>`, note: "A desktop notification starts nothing: Hangar can only hand it to the system. It starts when you open the draft in Hangar, or when Telegram or Slack shows it with Stop. (With #72, a notification that carries Stop may count too.)" })}`);
}

function frictionPage() {
  top(["App", "Settings", "Friction"]);
  layout("canvas").detail(html`
    ${head("Friction log", ["this machine only", "12,408 events", "kept 180 days"], "How much effort Hangar asks of you.")}
    ${grid(4, [kv("Decisions per week", "27", "you decided; a send after a countdown is not one"), kv("Sent unless stopped", "14", "last 8 weeks"), kv("Stopped", "3", "18% of countdowns that ended"), kv("Time to decide", "38 s", "p50 · p90 4m 10s")])}
    ${card({ icon: "clock", title: "Send unless you stop it", aside: "last 8 weeks; the line is each week", body: tbl(["Measure", ["Value", "num"], "Detail", "Weekly trend"], [
      ["Decisions per week", html`<b>27</b>`, "p50; before send-after on 18 Dec: 41", spark([41, 40, 39, 36, 31, 29, 28, 27], "var(--text-2)", 96, 24)],
      ["Sent unless stopped", html`<b>14</b>`, "after the countdown, nobody stopped it", spark([0, 0, 0, 2, 3, 3, 3, 3], "var(--text-2)", 96, 24)],
      ["Stopped", html`<b>3</b>`, "18% of countdowns that ended; 2 from Telegram, 1 in the Inbox", spark([0, 0, 0, 1, 0, 1, 0, 1], "var(--text-2)", 96, 24)],
      ["Approved before the time", html`<b>2</b>`, "Approve pressed while it counted", spark([0, 0, 0, 0, 1, 0, 1, 0], "var(--text-2)", 96, 24)],
      ["Ended and waited for you", html`<b>1</b>`, "changed 1 · Hangar not running 0 · no longer allowed 0", spark([0, 0, 0, 0, 0, 1, 0, 0], "var(--text-2)", 96, 24)],
      ["Undone after a send", html`<b>0</b>`, "an undo switches send-after off", spark([0, 0, 0, 0, 0, 0, 0, 0], "var(--text-2)", 96, 24)],
    ]), note: "Counts only: kinds, ids and numbers, never text. Stop is a decision about not sending; if its share rises, the delay or the action is wrong for you." })}`);
}

// ---- states ---------------------------------------------------------------------------------------------------

const page = (sel, rows, d) => () => {
  top(["Work", "Inbox", SUBJECT]);
  const { list: L, detail: D } = layout("split", { sel: true });
  L(list(sel, rows));
  D(d());
};
const row1 = (state, age = "6m") => [["d9", SUBJECT, age, state], ...OTHERS];

view("sendafter", {
  label: "Send unless you stop it", icon: "inbox", nav: "inbox", summary: "A delayed send between approval and autopilot (#75).",
  states: {
    running: { label: "Countdown running: sends at 14:30 unless you stop it", sel: true, tall: true, covers: ["countdown row running", "Stop key s, Approve key a", "counting since the delivery"], render: page("d9", row1("running"), running) },
    "not-started": { label: "The countdown has not started: no notification has reached you", sel: true, tall: true, covers: ["countdown row waiting_delivery", "starts on a delivered notification only"], render: page("d9", row1("waiting", "3m"), notStarted) },
    "not-started-held": { label: "Opened during quiet hours: held until they end, not kept, nothing to stop yet", sel: true, tall: true, covers: ["/seen answers started: false, why: quiet", "an open in a quiet window is not kept"], render: page("d9", row1("waiting", "3m"), notStartedHeld) },
    "told-held": { label: "A chat showed it with Stop during quiet hours: not counting yet, Stop works", sel: true, tall: true, covers: ["Stop on an awaiting row with a delivery"], render: page("d9", row1("waiting", "3m"), toldHeld) },
    "paused-no-stop": { label: "Paused: the chat's Stop is gone and could not be replaced", sel: true, tall: true, covers: ["paused_for: stop_gone", "replaced before expiry"], render: page("d9", row1("paused", "23h"), pausedNoStop) },
    "paused-connection-down": { label: "Paused: the chat connection is down, so a Stop there would not be read", sel: true, tall: true, covers: ["paused_for: stop_gone", "connection_down"], render: page("d9", row1("paused", "23h"), pausedConnectionDown) },
    "paused-quiet": { label: "Paused for quiet hours: the time left is kept", sel: true, tall: true, covers: ["paused, resumes with the time left"], render: page("d9", row1("paused", "8h"), pausedQuiet) },
    "paused-away": { label: "Paused while away: resumes when you are back", sel: true, tall: true, covers: ["away mode (#71) holds the countdown"], render: page("d9", row1("away", "1d"), pausedAway) },
    stopped: { label: "Stopped by you: an ordinary waiting draft", sel: true, tall: true, covers: ["POST /drafts/:id/stop", "compare-and-set once", "no second countdown"], render: page("d9", row1("stopped", "31m"), stopped) },
    "ended-changed": { label: "Ended: the draft changed, so it waits for you", sel: true, tall: true, covers: ["a changed draft ends the countdown", "the seen fingerprint differs"], render: page("d9", row1("ended", "25m"), () => ended("changed")) },
    "ended-offline": { label: "Ended: its time passed while Hangar was not running", sel: true, tall: true, covers: ["recovery at start: overdue waits for the owner"], render: page("d9", row1("ended", "25m"), () => ended("offline")) },
    "ended-refused": { label: "Ended: it is not allowed any more (a new recipient)", sel: true, tall: true, covers: ["exclusions checked again at fire time"], render: page("d9", row1("ended", "25m"), () => ended("refused")) },
    "sent-undo": { label: "Sent unless stopped: inside its undo window", sel: true, tall: true, covers: ["status sending", "Undo switches send-after off", "same window as an approval"], render: page("d9", row1("sending", "31m"), sentUndo) },
    sent: { label: "Sent unless stopped: sent, and counted toward autopilot", sel: true, tall: true, covers: ["approved by the countdown", "counts as an unchanged approval"], render: () => { top(["Work", "Inbox", SUBJECT]); const { list: L, detail: D } = layout("split", { sel: true }); L(list("d9", [["d9", SUBJECT, "40m", "none"]], "decided")); D(sent()); } },
    list: { label: "The Inbox list: sends 14:30, paused, not started, and a plain draft", sel: true, covers: ["row tags from the countdown row"], render: () => { top(["Work", "Inbox"]); const { list: L, detail: D } = layout("split", { sel: false }); L(list("", [["d9", SUBJECT, "6m", "running"], ["d10", "Team note: 6 open PRs, 2 waiting on review", "8h", "paused"], ["d11", "Team note: 5 open PRs, 1 waiting on review", "3m", "waiting"], ...OTHERS])); D(empty("Select a draft", "Its full text, where it goes and why the automation proposed it are shown here.", { icon: "inbox" })); } },
    "no-countdown": { label: "No countdown: it goes to somebody new, and every other exclusion", sel: true, tall: true, covers: ["batch exclusions: held, flagged, over contract, new recipient, shadow, never_auto, review_alone, destructive, unchecked"], render: page("d9", row1("none"), noCountdown) },
    offer: { label: "The offer: send unless you stop it, from your own decisions", sel: true, tall: true, covers: ["suggestion facet send_after.<action>", "10 approved unchanged", "delay 30 min"], render: () => offerPage() },
    "offer-confirm": { label: "Accept: the exact change to automation.yaml first", sel: true, tall: true, covers: ["POST /suggestions/:id/apply {dry_run, hash}", "send_after: {delay_secs, contract}", "policy stays approve"], render: () => { offerPage(); offerConfirm(); } },
    "offer-applied": { label: "Applied: on since 18 Dec, with Undo", sel: true, tall: true, covers: ["counts sent and stopped since", "Undo"], render: () => { offerPage("applied"); toasts([["Send unless you stop it is on for team-note. Each draft waits 30 minutes after a notification reached you.", "ok"]]); } },
    "reverted-note": { label: "A note: send unless you stop it went back to approval after an undo", sel: true, covers: ["need kind send_after_off", "14 days", "audit send_after.reverted"], render: revertedNote },
    actions: { label: "Actions: the note beside the policy, and the entry with its counts", shape: "canvas", nav: "actions", tall: true, covers: ["send_after entries", "sent and stopped counts", "Change delay…, Turn off"], render: actionsPage },
    "entry-changed": { label: "Delay changed: a History row, and Undo in the toast", sel: true, covers: ["send_after.changed in History", "Undo puts the old delay back"], render: () => entryHistoryPage("changed") },
    "entry-off": { label: "Turned off: a History row, and Undo in the toast", sel: true, covers: ["send_after.changed in History", "Undo puts the entry back"], render: () => entryHistoryPage("off") },
    "entry-undone-delay": { label: "A delay put back; a later change blocks an older one's Undo, in plain words", sel: true, covers: ["send_after.undone for a delay", "refusals in words, no ids"], render: () => entryHistoryPage("undone-delay") },
    "entry-undone": { label: "Undone: the entry is back, and History says so", sel: true, covers: ["send_after.undone in History", "once, and only while nothing changed it"], render: () => entryHistoryPage("undone") },
    today: { label: "Today: the countdown line with Stop", shape: "canvas", nav: "overview", covers: ["GET /today draft lines carry the countdown", "Stop on the line"], render: todayPage },
    chat: { label: "Telegram, Slack and the desktop notification: the offer, after Stop, after sent", shape: "canvas", nav: "alerts", tall: true, covers: ["the offer message is the notification", "button once, exact text"], render: chatPage },
    friction: { label: "Friction log: decisions per week, sent unless stopped, stopped", shape: "canvas", nav: "settings", tall: true, covers: ["friction kinds countdown.sent, countdown.stopped", "decisions per week before and after"], render: frictionPage },
  },
});
