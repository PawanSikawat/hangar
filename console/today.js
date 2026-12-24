// The Today timeline (#49): now, since you were last here, next. It only draws what the engine decided
// (`GET /today`): which lines, in which order, whether the page is quiet. Every line has one action, a
// link to an existing page; a need also carries the Inbox's question with its recommendation (#46), drawn
// by the page through `question`. Imports only components.js and question.js, so the mockups use this very
// file. Text from runs, cases and items reaches the page through `html`, which escapes it.

import { html, card, ring, btn, lnk } from "./components.js";
import { backNote } from "./away.js";
import { cdPausedLine } from "./countdown.js";

const KIND = {
  need: "Inbox", draft: "Draft", item: "Action item", suggestions: "Suggestions",
  run: "Run", auto_sent: "Sent on its own", case_closed: "Case closed",
  schedule: "Scheduled run", due: "Due", stale: "Going stale", deadline: "Deadline",
};
const ACTION = {
  need: "Open", draft: "Review", item: "Open", suggestions: "Open the Inbox", run: "Open run",
  auto_sent: "See the draft", case_closed: "Open case", schedule: "Open", due: "Open", stale: "Open case", deadline: "Open case",
};
const TONE = { need: "warn", draft: "warn", item: "bad", suggestions: "info", run: "", auto_sent: "ok", case_closed: "ok", schedule: "info", due: "warn", stale: "warn", deadline: "warn" };
const RUN_TONE = { succeeded: "ok", failed: "bad", blocked: "bad", cancelled: "" };

/** One line: when, what and where from, and the one action. `question` draws a need's Inbox question. */
export function line(l, { question = () => "" } = {}) {
  const tone = l.kind === "need" ? (l.need?.critical ? "bad" : "warn") : l.kind === "run" ? RUN_TONE[l.detail] ?? "" : TONE[l.kind] ?? "";
  const c = l.countdown;
  const hm = (iso) => new Date(iso).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  // A waiting draft with a countdown (#75) says when it sends unless stopped, or why it does not count now.
  const cd = c && c.state === "running" ? `sends at ${hm(c.sends_at)} unless you stop it` : c && c.state === "paused" ? cdPausedLine(c) : c && c.state === "awaiting" ? "countdown not started" : "";
  const sub = [KIND[l.kind] || l.kind, l.kind === "need" || l.kind === "schedule" ? "" : l.detail, cd].filter(Boolean).join(" · ");
  // On the return list (#71) a draft with a deadline says when it is, which is what puts it first.
  const when = l.deadline_when ? `deadline ${l.deadline_when}` : l.when || "";
  const q = l.kind === "need" && l.need ? question(l.need) : "";
  return html`<div class="tl-line" data-kind="${l.kind}">
    <span class="tl-ring">${ring(tone)}</span>
    <span class="tl-what"><span class="tl-title">${l.title}</span><span class="tl-sub">${sub}${l.automation ? html` · ${lnk(l.automation, `#/automations/${l.automation}`)}` : ""}</span></span>
    <span class="tl-when${l.deadline_when ? " dl" : ""}">${when}</span>
    ${q ? html`<span class="tl-go"></span>${q}` : c && c.stoppable ? html`<span class="tl-go">${btn("Stop", { cls: "sm", kind: c.state === "running" ? "primary" : undefined, icon: "pause", data: { stop: l.href.replace("#/inbox/", "") } })} <a href="${l.href}">${ACTION[l.kind]}</a></span>` : html`<a class="tl-go" href="${l.href}">${ACTION[l.kind] || "Open"}</a>`}
  </div>`;
}

/** A source that could not be read: its own line, with the one thing to do about it. */
const unreadable = (text) => html`<div class="tl-line" data-kind="unreadable">
  <span class="tl-ring">${ring("bad")}</span>
  <span class="tl-what"><span class="tl-title bad">${text}</span><span class="tl-sub">This part of the page is not shown, and is not "all quiet".</span></span>
  <span class="tl-when"></span>
  <span class="tl-go">${btn("Try again", { cls: "sm", icon: "refresh", data: { retry: "1" } })}</span>
</div>`;

const more = (n, what, href) => (n > 0 ? html`<div class="tl-more">and ${n} more ${what}${href ? html` · ${lnk("open", href)}` : ""}</div>` : "");

/** What waits on the owner, or why nothing does. Once they are back from being away (#71) it is "Waiting for you",
 *  soonest deadline first; the "Away…" switch is here, on the page the owner leaves from. */
export function nowCard(t, opts) {
  const lines = t.now.lines.map((l) => line(l, opts));
  const back = t.away?.state === "back";
  const body = t.quiet
    ? html`<div class="tl-quiet">${ring("ok")}<span><b>${t.quiet}</b></span></div>`
    : html`${t.now.unreadable.map(unreadable)}${lines}${more(t.now.more, "in the Inbox", "#/inbox")}`;
  const aside = t.quiet || !t.now.lines.length ? "" : `${t.now.lines.length + t.now.more} waiting on you${back ? ", soonest deadline first" : ""}`;
  const away = t.away?.state === "on" ? "" : btn("Away…", { cls: "sm", icon: "clock", data: { away: "start" } });
  return card({ icon: "inbox", title: back ? "Waiting for you" : "Now", aside, right: html`${away}${lnk("open the inbox", "#/inbox")}`, body: html`<div class="tl">${body}</div>` });
}

/** What happened while the owner was away: lines, or counts with links once there are too many. After being away
 *  (#71) it is the first card, "While you were away": what went out on its own, then what ended. */
export function newsCard(t) {
  const n = t.news;
  const back = t.away?.state === "back";
  const aside = back ? `from ${t.away.started_when} to ${t.away.over_when}` : t.since_known ? `since you were last here, ${t.since_when}` : `the last day: this browser has not looked yet`;
  const counted = n.counts.length
    ? html`<div class="tl-line" data-kind="summary"><span class="tl-ring"></span><span class="tl-what"><span class="tl-title">${n.total} things happened: too many to list</span><span class="tl-sub">Counts by kind, each with its page.</span></span><span class="tl-when"></span><span class="tl-go"></span></div>
      ${n.counts.map((c) => html`<div class="tl-line" data-kind="count"><span class="tl-ring"></span><span class="tl-what"><span class="tl-title">${c.at_least ? "at least " : ""}${c.n} ${c.label}</span></span><span class="tl-when"></span><a class="tl-go" href="${c.href}">Open</a></div>`)}`
    : "";
  // A source that hit its query's cap is "at least", in both modes, with where to see the rest.
  const capped = n.counts.length ? "" : n.capped.map((c) => html`<div class="tl-line" data-kind="capped"><span class="tl-ring">${ring("warn")}</span><span class="tl-what"><span class="tl-title">at least ${c.n} ${c.label}</span><span class="tl-sub">only the newest are listed here; the rest are on their page</span></span><span class="tl-when"></span><a class="tl-go" href="${c.href}">Open</a></div>`);
  const empty = !n.lines.length && !n.counts.length && !n.capped.length && !n.unreadable.length ? html`<div class="empty-line">Nothing ran, went out or closed on its own ${back ? "while you were away" : t.since_known ? "since you were last here" : "in the last day"}.</div>` : "";
  return card({ icon: back ? "clock" : "runs", title: back ? "While you were away" : "Since you were last here", aside, body: html`<div class="tl">${n.unreadable.map(unreadable)}${n.lines.map((l) => line(l))}${capped}${counted}${empty}</div>` });
}

/** What comes next: scheduled runs, what is due, what is about to go stale. */
export function nextCard(t) {
  const n = t.next;
  const empty = !n.lines.length && !n.unreadable.length ? html`<div class="empty-line">No run is scheduled in the next day and nothing is due soon.</div>` : "";
  return card({ icon: "clock", title: "Next", aside: "the next day, and due within 3 days", body: html`<div class="tl">${n.unreadable.map(unreadable)}${n.lines.map((l) => line(l))}${more(n.more, "later", "")}${empty}</div>` });
}

/** The whole timeline. Once the owner is back from being away (#71) it is one list: what went out and ended while
 *  they were gone, then what waits. */
export function todayBlock(t, opts) {
  if (t.away?.state === "back") return html`<div class="today">${backNote(t.away, t.now.lines.length + t.now.more)}${newsCard(t)}${nowCard(t, opts)}${nextCard(t)}</div>`;
  return html`<div class="today">${nowCard(t, opts)}${newsCard(t)}${nextCard(t)}</div>`;
}
