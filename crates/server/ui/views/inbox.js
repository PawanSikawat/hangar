// The inbox: everything waiting on you. Outward actions automations proposed,
// waiting for a decision: nothing leaves Hangar without passing through here
// (unless an automation's permissions say `auto`). Edit the text, then approve
// (a) or reject (r). Above them (#28), whatever else needs you: a held
// automation, a definition that does not load, a failing health check or
// alert channel, low disk; each with the one button that deals with it, and
// gone once its cause is.

import { api, post, whenChanged, writesOutstanding, afterWrites } from "../api.js";
import { mergeEdits, putBack, caret, changedNotice } from "../rebase.js";
import { keyGuard, SETTLE_MS } from "../key-guard.js";
import { html, v, row, tabs, dhead, head, card, kv, grid, btn, input, empty, skelRows, skelDetail, pill, lnk, label, meta, runRing, alert, ticks, checkRing, tbl, diff } from "../components.js";
import { layout, load, patch, hashFor, ago, dialog, toast, pageKeys, heldWhileEditing, hasEdits } from "../page.js";
import { onChange } from "../live.js";
import { latestAsk } from "../redraw.js";
import { findDecided, SUGGESTION_STATUSES } from "../lookup.js";
import { desktopWords } from "../desktop.js";
import { setCrumbs } from "../shell.js";
import { isNever, neverActions, neverNote, neverTag, neverPolicy, NEVER_TIP } from "../never.js";
import { needHandlers } from "../need-handlers.js";
import { copyText } from "../utils.js";
import { noteBatch } from "../friction.js";
import { questionOf } from "../question.js";
import { rhythmTitle, rhythmLines, canUndo, rhythmBack, NOTHING_TO_UNDO } from "../rhythm.js";
import { bindQuestion } from "../question-bind.js";
import { snoozeRow, snoozedBlock, wireSnoozed, backNote, loadSnoozed, keyOf } from "../snooze.js";
import { when, chatName } from "../quiet.js";
import { freeze, staleness, isStale, members, request, reload, inFlight, keepResult } from "../batch.js";
import { hm, cdLeft, cdWords, nextPoll, HOLD, HOLD_END, wantsPing, seenState, seenStep, askOnce, cdResumeSends, cdPausedLine } from "../countdown.js";
import { isShare, shareTitle } from "../share.js";
import * as pg from "../pagedraft.js";
import { changeSetting, keepSetting, undoSetting, isReminder, isModel, isContract, isGrant, isLimit, isAutopilot, isSendAfter, isRoutine, isRhythm, routineLines, routineCost, routinePerRun, routineBudget, routineCap, routineAfter, timeSpan, actionOf } from "../suggest.js";

// ---- send unless you stop it (#75) ----------------------------------------------------------
const VIA = { inbox: "the Inbox", telegram: "Telegram", slack: "Slack" };
/** One draft by id, however old (`GET /drafts/{id}`, not a search of the list's newest 1000); undefined when there is none. */
const draftById = (id) => api(`/drafts/${encodeURIComponent(id)}`).catch((e) => { if (e && e.status === 404) return undefined; throw e; });
const cap = (t) => String(t || "").replace(/^./, (c) => c.toUpperCase());
const PAUSE = { quiet: "quiet hours", away: "away time", paused: "everything being paused", unreadable: "settings Hangar could not read", stopped: "Hangar not running", stop_gone: "the Stop in the chat being gone" };
const PAUSE_DOWN = "the chat connection being down";

/** The Inbox row's note of a countdown (#75). */
function cdTag(d) {
  const c = d.countdown;
  if (!c || d.status !== "pending") return "";
  if (c.state === "running") return html`<span class="info">sends ${hm(c.sends_at)} unless stopped</span>`;
  if (c.state === "awaiting") return html`<span class="warn">countdown not started</span>`;
  if (c.state === "paused") return html`<span class="warn">countdown paused</span>`;
  if (c.state === "stopped") return html`<span class="muted">stopped by you</span>`;
  if (c.state === "ended") return html`<span class="warn">countdown ended: waiting</span>`;
  return "";
}

/** The banner for a draft's countdown: what is happening, and what each button does. "" when there is none to say. */
function cdBanner(d, left, held) {
  const c = d.countdown;
  if (!c) return "";
  const pending = d.status === "pending";
  if (pending && c.state === "running") return alert(html`Sends at ${hm(c.sends_at)} unless you stop it.`, html`In <span id="cd-left">${cdWords(cdLeft(c))}</span>. Stop turns it into an ordinary waiting draft; Send approves it now. Nothing leaves before then, and it goes only as exactly this text.`, "info");
  // Opened here while quiet hours or away time hold it: shown, but nothing started and the open is not kept for later.
  if (pending && c.state === "awaiting" && held) return alert(`Opened here, but ${HOLD[held.why] || "a hold"} hold${held.why === "paused" ? "s" : ""} it${held.until ? ` until ${hm(held.until)}` : ""}.`, `The countdown did not start, and this open is not kept. It starts when ${HOLD_END[held.why] || "the hold ends"} if this draft is still open here, or when you open it again, or when Slack or Telegram shows it with a Stop button. Until then it waits as any draft does: Send or Reject it here at any time. Nothing sends meanwhile.`, "warn");
  // A chat showed it with Stop, but something holds the count (quiet hours, away time, a check): it can be stopped now.
  if (pending && c.state === "awaiting" && c.delivered_at) return alert(`${VIA[c.delivered_via] || "A chat"} showed it with Stop, but it is not counting yet.`, "Quiet hours, away time or a check still running hold the countdown. It starts by itself once it can count, and sends unless you stop it. Stop works now: the draft then waits for you as any draft does. Nothing sends meanwhile.", "warn");
  if (pending && c.state === "awaiting") return alert("The countdown has not started.", "It starts when you open this draft here, or when Slack or Telegram shows it with a Stop button. A desktop notification starts nothing: Hangar cannot know it was seen. Until then this draft waits as any draft does; Send or Reject it here at any time.", "warn");
  if (pending && c.state === "paused") {
    const left = cdWords(c.resume_left_secs ?? c.left_secs ?? 0);
    const sendsAt = cdResumeSends(c);
    const head = `Paused for ${(c.connection_down && PAUSE_DOWN) || PAUSE[c.paused_for] || "a while"}${c.paused_until ? ` until ${hm(c.paused_until)}` : ""}. ${left} left.`;
    if (c.paused_for === "stop_gone" && c.connection_down) return alert(head, `Hangar's connection to ${VIA[c.delivered_via] || "the chat"} is down, so a Stop pressed there would not be read. The countdown does not run without a Stop that is read. It counts again when the connection is back and the chat's message still has its Stop, or when you open this draft here; Stop and Send work here now.`, "warn");
    if (c.paused_for === "stop_gone") return alert(head, "The message in the chat that showed this draft with Stop expired, and Hangar could not post a fresh one. The countdown does not run without a Stop you can press. It counts again when a new message with Stop is posted, or when you open this draft here; Stop and Send work here now.", "warn");
    const when = c.paused_until ? `It resumes at ${hm(c.paused_until)} with the ${left} it had left${sendsAt ? `, and sends at ${hm(sendsAt)}` : ""} unless you stop it.` : `It resumes with the ${left} it had left, and sends unless you stop it.`;
    return alert(head, `The countdown does not run while you cannot be told. ${when} Stop and Send work now.`, "warn");
  }
  if (pending && c.state === "stopped") return alert("You stopped the countdown.", `This is an ordinary waiting draft now: Send, edit or Reject. It will not start another countdown. Stopping does not switch send-after off for ${d.action_name || d.action}; only an undo of a send does that.`, "ok");
  if (pending && c.state === "ended") return alert(`The countdown ended: ${c.why || "it waits for you"}.`, "It waits for you as any draft does. Read it, then Send or Reject.", "warn");
  if (d.status === "sending" && ["sent", "undone"].includes(c.state)) return alert(html`Sent: nobody stopped it. Sending in <span id="send-left">${left()}</span> s.`, "The countdown ended and the draft went through the same check as Send, against exactly the text that was shown. Undo puts it back here, unchanged, and switches send unless you stop it off for this action.", "info");
  if (["sent", "approved", "drafted"].includes(d.status) && ["sent", "undone_off"].includes(c.state)) return alert("Sent: nobody stopped it.", "It counts toward earned autopilot as an unchanged approval.", "ok");
  return "";
}

/** The countdown card of a waiting draft: where it is, what it counts, through what. */
function cdCard(d) {
  const c = d.countdown;
  if (!c || d.status !== "pending" || !["awaiting", "running", "paused"].includes(c.state)) return "";
  const running = c.state === "running";
  const left = running ? cdLeft(c) : c.left_secs || 0;
  const pct = running ? Math.min(100, Math.round(100 * (1 - left / c.delay_secs))) : 0;
  return card({ icon: "clock", title: "Countdown", aside: c.state === "paused" ? html`<span class="warn">paused</span>` : c.state === "awaiting" ? "not started" : `send unless you stop it · ${c.delay}`,
    body: html`<div class="pad stack">
      <div class="meter"><i id="cd-bar" style="width:${pct}%"></i></div>
      ${grid(3, [
        kv(c.state === "awaiting" ? "Will send after" : c.state === "paused" ? "Time left (kept)" : "Time left", c.state === "awaiting" ? c.delay : cdWords(left), running ? `sends at ${hm(c.sends_at)}` : c.state === "paused" ? (c.paused_until ? `resumes at ${hm(c.paused_until)}` : c.paused_for === "stop_gone" ? (c.connection_down ? `resumes when the connection to ${VIA[c.delivered_via] || "the chat"} is back, or when you open it here` : "resumes when a Stop is live again, or when you open it here") : "resumes when you can be told") : c.state === "awaiting" ? "of a delivered notification" : ""),
        kv("Counting since", c.delivered_at ? hm(c.delivered_at) : "not yet", c.delivered_via ? (c.delivered_via === "inbox" ? "you opened it here" : `${VIA[c.delivered_via] || c.delivered_via} showed it with Stop`) : "not opened here, and no Slack or Telegram offer posted"),
        kv("It goes", "as Send does", "the same check as Send, against exactly this text"),
      ])}</div>`,
    note: "The countdown runs only while you could have seen the draft: it starts when a notification was delivered, and does not run during quiet hours or away time. A change to the text, the recipients or the action ends it: the draft then waits for you." });
}

/** The action's contract, each rule ticked against the draft's text (Hangar checks it, not the agent). */
/** The entry to open after deciding `after`: the waiting one that follows it
 *  in the list, or none. The position is counted among the waiting entries,
 *  not the whole list, so failed or decided rows before it cannot shift it
 *  (#40 WEB-F14). */
export function nextPending(all, after) {
  const at = all.findIndex((d) => d.id === after);
  const before = all.slice(0, Math.max(0, at)).filter((d) => d.status === "pending").length;
  return all.filter((d) => d.id !== after && d.status === "pending")[before] || null;
}

const contractCard = (d) => {
  const broken = d.contract.filter((r) => r.broken);
  return card({
    icon: "shield",
    title: "Contract",
    aside: broken.length ? html`<span class="bad">${broken.length} of ${d.contract.length} broken</span>` : html`<span class="muted">all ${d.contract.length} rules pass</span>`,
    body: html`<div class="checks rules">${d.contract.map((r) => html`<div class="check-row">${checkRing(r.broken ? "fail" : "pass")}<span class="lab">${r.rule}</span><span class="det">${r.broken || "passes"}</span></div>`)}</div>`,
    note: html`Checked by Hangar from <span class="mono">actions.yaml</span> when the draft was proposed, when you send it${d.action_kind === "agent" ? html`, and on the call to ${d.via}` : ""}; the agent cannot change it.`,
  });
};

/** Where an agent action's message goes: the message the run named, as Hangar read it, or a search. */
const deliveryCard = (d) => {
  const x = d.delivery;
  const undo = d.can_send ? kv("Undo window", `${d.undo_secs} s after Send`, d.can_draft ? "Create draft has none: nothing leaves" : "") : kv("Sending", `by you, from ${d.via}`, "Hangar only creates the draft");
  if ((!x || !x.message_id) && !d.can_search) {
    return card({ icon: "send", title: "Delivery", body: grid(3, [
      kv("Via", `${d.via}, through Claude Code`, "no tools to read mail; Hangar approves the one call, with your text"),
      kv("Where", "a new message", d.subject || ""),
      kv("To", x?.to?.length ? x.to.join(", ") : html`<span class="muted">as the action's instructions say</span>`, x?.cc?.length ? `cc ${x.cc.join(", ")}` : ""),
    ]), note: d.can_send ? `Send waits ${d.undo_secs} s so you can undo.` : "" });
  }
  if (!x || !x.message_id) {
    return card({ icon: "send", title: "Delivery", body: grid(3, [
      kv("Via", `${d.via}, through Claude Code`, d.can_send ? "with tools to search your mail and the one tool to send; Hangar approves the one call, with your text" : "with tools to search your mail and the one tool to draft; Hangar approves the one call"),
      kv("Where", d.target ? html`<span class="mono">${d.target}</span>` : "a reply in the thread", html`${d.subject || ""}<div class="warn">The run did not say which message: Claude Code searches your mail to find it.</div>`),
      undo]) });
  }
  const r = x.resolved;
  const checking = !r && !x.unchecked;
  const where = checking
    ? kv("Where", html`<span class="muted">Checking where it goes…</span>`, "Hangar reads that message's subject, sender and recipients (no body) before you can send")
    : r ? kv("Where", html`replies to “${r.subject || "(no subject)"}”`, html`from ${r.sender}${r.date ? html` · ${ago(r.date, " ago")}` : ""}${r.url ? html` · ${lnk(`Open in ${d.via}`, r.url)}` : ""}`)
      : kv("Where", html`replies to message <span class="mono">${x.message_id}</span>`, html`<span class="warn">Not checked: ${x.unchecked}</span>`);
  const on = r ? [r.sender, ...(r.to || []), ...(r.cc || [])].filter(Boolean) : [];
  const to = kv("To", html`${(x.to || []).join(", ")}${x.cc?.length ? html`<div class="muted">cc ${x.cc.join(", ")}</div>` : ""}`, r ? `on that message: ${on.join(", ")}` : "");
  return card({ icon: "send", title: "Delivery", body: grid(3, [
    kv("Via", `${d.via}, through Claude Code`, "no tools to read mail: it replies to the message the run named, which Hangar checked; Hangar approves the one call, with your text"),
    where, to]),
    note: checking ? "" : html`${d.can_send ? `Send waits ${d.undo_secs} s so you can undo. ` : ""}The run named message <span class="mono">${x.message_id}</span>; ${r ? "Hangar read it itself, never the run's word for it." : "Hangar could not read it, so check the thread yourself before sending."}` });
};

/** Hangar is still reading the message it replies to. */
const stillChecking = (d) => d.action_kind === "agent" && d.delivery?.message_id && !d.delivery.resolved && !d.delivery.unchecked;

/** One line under the title saying where it goes. */
const whereLine = (d) => {
  if (pg.isPage(d)) return pg.whereLine(d);
  const x = d.delivery;
  if (d.action_kind !== "agent") return [];
  if ((!x || !x.message_id) && d.can_search) return [html`<span class="warn">Claude Code finds the thread itself</span>`];
  if (!x || !x.message_id) return x?.to?.length ? [html`<b>a new message to ${x.to.join(", ")}</b>`] : [];
  if (x.resolved) return [html`<b>replies to ${x.resolved.sender}'s message · to ${(x.to || []).join(", ")}</b>`];
  return [];
};

const CHATS = { telegram: "Telegram", slack: "Slack", desktop: "the notification" };
const STATUS_TONE = { pending: "warn", sent: "ok", approved: "info", rejected: "", failed: "bad", sending: "info", drafted: "ok", superseded: "" };
const RING = { pending: "queued", sending: "running", approved: "running", sent: "succeeded", drafted: "succeeded", failed: "failed" };
let countdown = null;

/** A draft replaced by a newer one: link to the newer draft named in its outcome. */
function supersededNote(d) {
  const newer = /\(([0-9a-f]{20,})\)/.exec(d.outcome || "")?.[1];
  return alert("Replaced by a newer draft.", html`A later run of ${d.automation_id} drafted this reply again before anyone decided, so only ${newer ? lnk("the newer draft", `#/inbox/${newer}`) : "the newer draft"} can be sent.`);
}

/** A proposed change's evidence: your edits (removed and approved lines) and reasons. */
function evidenceRows(p) {
  const lines = (t, cls, sign) => (t || "").split("\n").filter((l) => l.trim()).map((l) => html`<div class="${cls}">${sign} ${l}</div>`);
  return p.evidence_signals.map((s) => s.kind === "item_dropped" ? [
    pill("dropped", "warn"),
    html`<div>${s.before || "(no title)"}</div><div class="muted">Your reason: ${s.detail || "(none given)"}</div>`,
    "",
  ] : [
    pill(s.kind === "draft_edited" ? "edited" : "rejected", s.kind === "draft_edited" ? "warn" : "bad"),
    s.kind === "draft_edited" ? html`<div class="mono ev-diff">${lines(s.before, "del", "−")}${lines(s.after, "add", "+")}</div>` : html`<span class="muted">Your reason:</span> ${s.detail || "(none given)"}`,
    s.draft_id ? lnk("the draft", `#/inbox/${s.draft_id}?show=decided`) : "",
  ]);
}

const NEED_LABEL = { held: "held", disk: "disk space", problem: "does not load", health: "health check failing", channel: "alert channel", autopilot: "autopilot off", verify: "safety check", verify_failed: "safety check failed" };
const NEED_KEY = /^(held|problem|health|channel|verify|autopilot):|^disk$/;
/** A day as the owner reads it: 18 Dec. */
const day = (iso) => (iso ? new Date(iso).toLocaleDateString(undefined, { day: "numeric", month: "short" }) : "");

export async function renderInbox(host, params) {
  // What the desktop target is called here (#51): by the platform the server runs on.
  const desktop = desktopWords((await api("/meta").catch(() => null))?.os);
  const { list, detail, select: selectPane } = layout(host, "split");
  let p = params;
  let drafts = [];
  let proposals = [];
  let suggestions = [];
  let needs = [];
  let snoozed = []; // rows the owner snoozed (#50): away, or back with their note
  let groups = []; // drafts that may be decided together (#45), computed by the server on every refresh
  // The open batch (#45): a frozen snapshot of what is drawn, what was taken out, how the live group differs, the result.
  let batch = { key: "", snapshot: null, out: new Set(), stale: { added: [], changed: [], gone: [] }, cursor: 0, result: null, vanished: false };
  const deciding = inFlight();
  const showing = () => p.query.get("show") || "pending";

  list.innerHTML = v(html`<div class="list-top"></div><div class="rows"></div><div class="more"></div><div class="keys"></div>`);
  const keysEl = list.querySelector(".keys");
  const setKeys = (group) => { keysEl.innerHTML = v(group ? html`<span><kbd>j</kbd><kbd>k</kbd>move</span><span><kbd>x</kbd>take out</span><span><kbd>a</kbd>approve the rest</span><span><kbd>r</kbd>reject them</span>` : html`<span><kbd>j</kbd><kbd>k</kbd>move</span><span><kbd>a</kbd>approve</span><span><kbd>r</kbd>reject</span>`); };
  setKeys(false);
  const top = list.querySelector(".list-top");
  const rowsEl = list.querySelector(".rows");
  const moreEl = list.querySelector(".more");
  // The Decided tab shows the newest 1000 decisions; "Load older" appends the ones before them (#88 ui-1). `joint` is the
  // id of the newest page's last row, where the loaded rows join it: a live read that no longer holds it drops them.
  const DECIDED_PAGE = 1000;
  let olderDecided = [];
  let decidedJoint = "";
  let decidedMore = false;
  let decidedLoaded = false;
  const decidedPage = (before) => api(`/drafts?status=approved,sent,drafted,rejected,failed,superseded&limit=${DECIDED_PAGE}&include_snoozed=true${before ? `&before=${before}` : ""}`);
  function drawMore(raw) {
    if (showing() !== "decided" || !(decidedMore || decidedLoaded)) { moreEl.innerHTML = ""; return; }
    const n = raw.length + olderDecided.length;
    moreEl.innerHTML = v(decidedMore
      ? html`<div class="muted pad">Showing the newest ${n} decisions. Older ones are kept.</div><div class="load-more">${btn("Load older", { icon: "plus", cls: "sm", data: { older: "1" } })}</div>`
      : html`<div class="muted pad">Showing the newest ${n} decisions. Nothing older is left.</div>`);
    const button = moreEl.querySelector("[data-older]");
    if (button) button.onclick = async () => {
      button.disabled = true;
      const last = olderDecided[olderDecided.length - 1] || raw[raw.length - 1];
      try {
        const page = await decidedPage(last.id);
        if (!decidedLoaded) decidedJoint = last.id;
        decidedLoaded = true;
        olderDecided = [...olderDecided, ...page];
        decidedMore = page.length >= DECIDED_PAGE;
      } catch (e) {
        toast(`Couldn’t load older decisions: ${e.message}`, "bad");
        button.disabled = false;
        return;
      }
      await refresh();
    };
  }

  // Waiting for me: anything that needs a decision, including a delivery that
  // failed without sending anything (Back to Inbox, or create a draft).
  const waiting = (d) => d.status === "pending" || d.status === "sending" || (d.status === "failed" && d.nothing_sent);

  const asked = latestAsk();
  async function refresh() {
    // Only the latest ask draws: an answer to an earlier tab or a slower earlier read never replaces it (#88 A07-F008).
    const fresh = asked();
    const pendingTab = showing() === "pending";
    // Waiting: what is pending or sending is read apart from the failed ones, so a long history of failed drafts can
    // never push a draft that waits for a decision out of the cap.
    let raw = [];
    if (pendingTab) {
      raw = (await Promise.all(["pending,sending", "failed"].map((status) => api(`/drafts?status=${status}&limit=1000`)))).flat();
    } else {
      raw = await decidedPage();
    }
    const next = pendingTab
      ? {
        proposals: await api("/proposals?status=pending"),
        suggestions: await api("/suggestions?status=pending"),
        needs: await api("/needs"),
        groups: (await api("/drafts/groups")).map((g) => ({ ...g, id: g.key })),
        snoozed: await loadSnoozed(),
      }
      : { proposals: [], suggestions: [], needs: [], groups: [], snoozed: [] };
    if (!fresh()) return;
    if (!pendingTab) {
      if (decidedLoaded && !raw.some((d) => d.id === decidedJoint)) { olderDecided = []; decidedLoaded = false; }
      if (!decidedLoaded) decidedMore = raw.length >= DECIDED_PAGE;
    }
    drafts = (pendingTab ? raw : [...raw, ...olderDecided]).filter((d) => waiting(d) === pendingTab);
    ({ proposals, suggestions, needs, groups, snoozed } = next);
    syncBatch();
    patch(top, tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], showing(), "", { hrefFor: (s) => hashFor("#/inbox", { show: s }) }));
    const grouped = new Set(groups.flatMap((g) => g.drafts.map((d) => d.id)));
    const single = drafts.filter((d) => !grouped.has(d.id));
    const away = snoozedBlock(snoozed, (x) => hashFor(`#/inbox/${x.id}`, p.query));
    if (!single.length && !groups.length && !proposals.length && !suggestions.length && !needs.length) {
      patch(rowsEl, [empty(showing() === "pending" ? (snoozed.length ? "Nothing waits on you right now." : "Nothing waits on you.") : "No decisions yet.", snoozed.length && showing() === "pending" ? "What you snoozed comes back at its time." : "", { icon: "inbox" }), away]);
      wireSnoozed(rowsEl, async () => { await refresh(); await showDetail(); });
      drawMore(raw);
      return;
    }
    patch(rowsEl, [...needs.map((n) => row(
      checkRing(n.critical ? "fail" : "warn"),
      html`<a href="${hashFor(`#/inbox/${n.key}`, p.query)}">${n.title}</a>`,
      n.since ? ago(n.since) : "",
      meta([html`<span class="${n.critical ? "bad" : "warn"}">${NEED_LABEL[n.kind]}</span>`, n.detail]),
      { on: n.key === p.id, id: n.key },
    )), ...proposals.map((x) => row(
      runRing("queued"),
      html`<a href="${hashFor(`#/inbox/${x.id}`, p.query)}">Add a rule to ${x.automation_id}'s guidelines</a>`,
      ago(x.created_at),
      meta([html`<span class="info">proposed change</span>`, `from ${x.evidence.length} of your decisions`]),
      { on: x.id === p.id, id: x.id },
    )), ...suggestions.map((x) => row(
      runRing("queued"),
      html`<a href="${hashFor(`#/inbox/${x.id}`, p.query)}">${isShare(x) ? shareTitle(x) : isRhythm(x) ? rhythmTitle(x) : isRoutine(x) ? `Run ${x.name} ${x.to_words}` : isSendAfter(x) ? `Send ${x.send_after.action_name} drafts from ${x.name} after ${x.send_after.delay} unless you stop them?` : isAutopilot(x) ? `Let ${x.autopilot.action_name} drafts from ${x.name} send on their own?` : isLimit(x) ? `Raise ${x.name}'s soft ${x.facet.split(".")[1]} limit` : isGrant(x) ? `Lower ${x.to_words.split(":")[0]} for ${x.name}` : isContract(x) ? `Tighten ${x.name}: ${x.to_words}` : isReminder(x) ? `Remind later about ${x.name} cases` : isModel(x) ? `Use ${x.to} for ${x.name}` : `Run ${x.automation_id} less often`}</a>`,
      ago(x.created_at),
      meta([html`<span class="info">${isShare(x) ? "shared guideline" : isSendAfter(x) ? "send unless you stop it" : isAutopilot(x) ? "earned autopilot" : isContract(x) ? "tighter contract" : isGrant(x) ? "narrower grant" : "suggested setting"}</span>`, isSendAfter(x) ? `you approved the last ${x.runs} unchanged · over ${x.days} days` : isAutopilot(x) ? `you approved the last ${x.runs} unchanged · over ${x.days} days · last on ${day(x.autopilot?.last)}` : isShare(x) ? `the same words in ${x.runs} automations` : isLimit(x) ? `${x.runs} measured runs over it` : isGrant(x) ? `its last ${x.runs} runs used ${x.to} at most` : isContract(x) ? (x.runs ? `would have caught ${x.runs} of your refusals` : `from ${x.days} drafts it kept`) : isRhythm(x) ? "from your own times" : isRoutine(x) ? `from ${x.runs} of your own starts` : isReminder(x) ? `from your Too early on ${x.days} cases` : isModel(x) ? `from ${x.runs} of its evals` : `from ${x.runs} of its runs`]),
      { on: x.id === p.id, id: x.id },
    )), ...groups.map((g) => row(
      runRing("queued"),
      html`<a href="${hashFor(`#/inbox/${g.key}`, p.query)}">${g.drafts.length} ${g.action_name || g.action} drafts from ${g.automation_id}</a>`,
      ago(g.drafts[0].created_at),
      meta([html`<span class="info">review together</span>`, g.action_name || g.action]),
      { on: g.key === p.id, id: g.key },
    )), ...single.map((d) => row(
      runRing(RING[d.status] || "cancelled"),
      html`<a href="${hashFor(`#/inbox/${d.id}`, p.query)}">${d.subject || d.action_name || d.action}</a>`,
      ago(d.created_at),
      meta([cdTag(d), d.flagged ? html`<span class="bad">flagged case</span>` : "", neverTag(d), d.shadow ? html`<span class="info">shadow</span>` : "", d.action_name || d.action, d.run_title || d.automation_id, d.status === "failed" && d.nothing_sent ? "failed · nothing sent" : d.status !== "pending" ? label(d.status) : ""]),
      { on: d.id === p.id, id: d.id },
    )), away]);
    wireSnoozed(rowsEl, async () => { await refresh(); await showDetail(); });
    drawMore(raw);
  }

  /** Something besides a draft that waits on you (#28): what happened, and the one button. */
  function renderNeed(n) {
    setCrumbs(["Work", "Inbox", n.title]);
    const kind = NEED_LABEL[n.kind];
    const why = {
      held: "Review what it did. If it was not an attack, say so on the run: the hold ends and its drafts can go out again.",
      problem: "It does not run until the file loads. Fix… shows the exact change first, and writes nothing until you agree.",
      health: n.subject === "app"
        ? "Hangar itself is affected until these pass. They run again on a reload, or now with Check again."
        : "Its runs are blocked before they start until these pass. Checks run again after each run, on a reload, or now with Check again.",
      channel: `A test that gets through clears this. Alerts still go to ${desktop.lower}.`,
      autopilot: "It is offered again by itself once the record is long enough again: you do not need to do anything.",
      disk: "Free some space on the disk that holds your Hangar home. Runs start again once there is enough.",
      verify: "Press Verify safety on its card: one short check run. This leaves once a check has run them.",
      verify_failed: "Hangar checks a tool's new version by itself, once. Until a check passes its runs are blocked, without a row each. Re-check runs it again now; this leaves when one passes.",
    }[n.kind];
    // The same handlers wherever a need is asked (the Today page's Now uses them too).
    const handlers = needHandlers(n, async () => { await refresh(); await showDetail(); });
    detail.innerHTML = v(html`
      ${dhead(html`${pill(kind, n.critical ? "bad" : "warn")}<span class="muted">waiting on you${n.since ? html` since ${ago(n.since, " ago")}` : ""} · leaves when fixed</span>`, "", { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(n.title, [n.automation ? lnk(n.automation, `#/automations/${n.automation}`) : "Hangar"])}
      ${questionOf(n.question, handlers)}
      ${alert(n.detail, why, n.critical ? "bad" : "warn")}`);
    bindQuestion(detail, n.question, handlers, { id: n.key });
  }

  const VERDICT = { same: ["same", ""], breaks: ["breaks", "bad"], fixes: ["fixes", "ok"], flaky: ["flaky", "muted"] };
  const resultPill = (r) => !r || !r.run_id ? pill("not run") : r.passed ? pill("passed", "ok") : pill("failed", "bad");

  /** #14 verify: the automation's evals with the rule, beside the same evals without it. */
  function checkCard(x, c, editing) {
    const set = c.latest;
    // analyse: { auto: low } (#14 slice 14): Hangar checks the rule itself, and says why when it did not apply it.
    const AUTO = html`<span class="mono">analyse: { auto: low }</span>`;
    const autoNote = x.status === "pending" && c.auto_note
      ? html`<div class="pad">${alert(`${c.auto_note}.`, html`${AUTO}: Hangar applies a rule itself only when every eval passes with it and none is flaky. It waits for you.`, "warn")}</div>` : "";
    const go = btn(set ? "Check again" : "Check with evals", { cls: "sm", icon: "flask", data: { check: "1" }, disabled: !!c.unavailable || c.running });
    if (!set) {
      return card({ icon: "flask", title: "Checked with evals", aside: "not yet", id: "check-card", right: x.status === "pending" && !c.unavailable ? go : "",
        body: html`${autoNote}<div class="pad muted">${c.unavailable ? c.unavailable : html`Hangar can run ${x.automation_id}'s ${c.evals} eval${c.evals === 1 ? "" : "s"} twice, without this rule and as if it were already in its guidelines, and show whether it breaks a case that passes today. ${c.capped ? `Up to $${c.max_cost_usd.toFixed(2)} (each eval twice, once more if the two disagree)` : "No cost cap on this tool"}; nothing is written and nothing they draft is acted on.`}</div>` });
    }
    if (c.running) {
      const byHangar = set.actor === "hangar";
      return card({ icon: "flask", title: "Checked with evals", aside: byHangar ? "started by Hangar" : "", id: "check-card", right: btn("Running…", { cls: "sm", disabled: true }),
        body: html`<div class="pad">${alert(`Checking: ${set.results.length} of ${c.evals} evals done.`, byHangar
          ? html`${AUTO}: Hangar applies this rule itself if every eval passes with it and none is flaky; otherwise it waits for you. Your Accept, Edit or Reject still work while it runs.`
          : "Each runs without the rule, then with it, one at a time; nothing is written.", "info")}</div>` });
    }
    const n = (v) => set.results.filter((r) => r.verdict === v).length;
    const breaks = set.results.filter((r) => r.verdict === "breaks");
    const incomplete = set.status !== "done";
    const parts = [n("breaks") ? `breaks ${n("breaks")}` : "", n("fixes") ? `fixes ${n("fixes")}` : "", n("flaky") ? `${n("flaky")} flaky` : "", incomplete ? "incomplete" : ""].filter(Boolean);
    return card({
      icon: "flask", title: "Checked with evals", id: "check-card",
      aside: `${parts.join(", ") || "no change"}${set.cost_usd != null ? ` · $${set.cost_usd.toFixed(2)}` : ""}`,
      right: x.status === "pending" && !c.unavailable ? go : "",
      body: html`${autoNote}<div class="pad" id="check-edited">${alert("The rule changed after it was checked.", html`The results below are for “${set.rule}”, not ${editing ? "your edit" : "the rule as it is now"}.`, "warn")}</div>
        ${incomplete ? html`<div class="pad">${alert("The check did not finish.", set.error ? `Not run: ${set.error}.` : "Check again for a full result.", "warn")}</div>` : ""}
        ${breaks.map((b) => html`<div class="pad">${alert(`With this rule, ${b.name} fails: it passes without it.`, html`${b.checks.filter((k) => !k.ok).map((k) => `${k.what}: ${k.seen}. `)}${b.run_id ? lnk("Open the run", `#/runs/${b.run_id}`) : ""}`, "bad")}</div>`)}
        ${tbl(["Eval", "With the rule", "Without", ""], set.results.map((r) => [html`<b>${r.name}</b>${r.problem ? html`<div class="sub2 muted">${r.problem}</div>` : ""}`, resultPill(r), resultPill(r.control), r.verdict ? html`<span class="${VERDICT[r.verdict][1]}">${VERDICT[r.verdict][0]}</span>` : ""]))}`,
      note: "Each eval ran without the rule and with it, back to back, in this check; an eval whose two runs disagreed ran once more (flaky: the second run agreed). Checked against the rule as proposed; nothing was written.",
    });
  }

  /** Accept, Reject and Snooze: the handlers a proposal's buttons always had. They return false when nothing was decided. */
  const proposalHandlers = (x) => ({
    accept: () => accept(x),
    reject: () => rejectProposal(x),
    snooze: () => snooze(x),
  });

  /** A proposed change: one rule for an automation's own learned.md (#4). */
  function renderProposal(x, { editing = false } = {}) {
    shown = x;
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, `Add a rule to ${x.automation_id}'s guidelines`]);
    const pending = x.status === "pending";
    detail.innerHTML = v(html`
      ${dhead(html`${pill(pending ? "proposed change" : label(x.status), pending ? "info" : x.status === "accepted" ? "ok" : "")}<span class="muted">learned from your decisions · ${x.risk} risk</span>`,
        pending && !editing ? btn("Edit", { icon: "edit", data: { pedit: "1" }, kbd: "e" }) : "",
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(`Add a rule to ${x.automation_name}'s guidelines`, [lnk(x.automation_id, `#/automations/${x.automation_id}`), `from ${x.evidence.length} of your decisions`, html`proposed ${ago(x.created_at, " ago")}`])}
      ${pending ? questionOf(x.question, proposalHandlers(x), editing ? { suspended: "You are editing the rule: the recommendation was for the rule as proposed, and Enter does nothing." } : {}) : ""}
      ${x.status === "accepted" && x.applied_by === "hangar" ? alert("Applied by Hangar: every eval passed with it.", html`<span class="mono">analyse: { auto: low }</span>. The automation's next runs read it. Revert it from ${lnk("the automation's Learning card", `#/automations/${x.automation_id}`)} if it does not help.`, "ok") : ""}
      ${x.status === "accepted" && x.applied_by !== "hangar" ? alert("Accepted: the rule is in learned.md.", html`The automation's next runs read it. Revert it from ${lnk("the automation's Learning card", `#/automations/${x.automation_id}`)} if it does not help.`, "ok") : ""}
      ${["stale", "failed"].includes(x.status) ? alert("Nothing was written.", x.reason || "", "warn") : ""}
      ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${x.file}</span>`,
        body: editing
          ? html`<div class="pad"><div class="form one" style="padding:0"><div class="field"><label>Rule</label>${input(x.rule, { name: "rule" })}<span class="help">One line, at most 200 characters, plain words: no links, addresses or hosts.</span></div></div></div>`
          : html`<div class="pad"><div class="mono ev-diff"><div class="add">+ ${x.rule}</div></div></div>`,
        note: "Hangar adds this one line to the automation's own learned.md when you accept, and nothing changes until then. Shared guidelines are never changed this way." })}
      <div id="check-slot"></div>
      ${x.rationale ? alert("Why:", x.rationale) : ""}
      ${x.expected ? alert("Expected:", x.expected) : ""}
      ${card({ icon: "inbox", title: x.facet === "automation.findings" ? "Findings you dropped" : "Your decisions it learned from", tag: x.evidence_signals.length, body: x.evidence_signals.length ? tbl(x.facet === "automation.findings" ? ["Decision", "The item and your reason", ""] : ["Decision", "What you changed", "Draft"], evidenceRows(x)) : html`<div class="empty-line">None recorded.</div>`, note: x.facet === "automation.findings" ? "The titles (from the runs) and your reasons were sent to the AI tool as data. Hangar's check for safety words is best effort: you decide here." : "Only what you removed and what you approved are shown to the AI tool, never the drafts whole." })}`);
    const slot = detail.querySelector("#check-slot");
    api(`/proposals/${x.id}/check`).then((c) => {
      if (shown !== x) return;
      x.check = c;
      slot.innerHTML = v(checkCard(x, c, editing));
      slot.querySelector("[data-check]")?.addEventListener("click", () => startCheck(x, c));
      const warn = slot.querySelector("#check-edited");
      if (warn && c.latest) {
        warn.hidden = c.latest.rule === x.rule;
        detail.querySelector('input[name="rule"]')?.addEventListener("input", (e) => { warn.hidden = e.target.value.trim() === c.latest.rule; });
      }
    }).catch(() => {});
    if (!pending) return;
    // A question applies only to the state it was computed for: while the rule is edited no key answers it.
    bindQuestion(detail, x.question, proposalHandlers(x), { id: x.id, primary: !editing });
    detail.querySelector("[data-pedit]")?.addEventListener("click", () => { renderProposal(x, { editing: true }); detail.querySelector('input[name="rule"]')?.focus(); });
  }

  /** A new soft limit (#25), from runs that keep passing the current one. */
  function renderLimit(x) {
    shown = x;
    const kind = x.facet.split(".")[1];
    const title = `Raise ${x.name}'s soft ${kind} limit`;
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, title]);
    const pending = x.status === "pending";
    const runs = x.evidence_runs || [];
    detail.innerHTML = v(html`
      ${dhead(html`${pill(pending ? "suggested setting" : label(x.status), pending ? "info" : x.status === "applied" ? "ok" : "")}<span class="muted">from its own runs · low risk</span>`,
        "",
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(title, [lnk(x.automation_id, `#/automations/${x.automation_id}`), `${x.runs} measured runs over it`, html`suggested ${ago(x.created_at, " ago")}`])}
      ${pending ? questionOf(x.question, settingHandlers(x)) : ""}
      ${x.status === "applied" ? alert(`Changed: its soft ${kind} limit is now ${x.to_words}.`, html`Undo it from ${lnk("the automation's Limits card", `#/automations/${x.automation_id}`)} while the file still says ${x.to_words}.`, "ok") : ""}
      ${x.status === "stale" ? alert("No longer suggested.", `${x.reason ? `${x.reason[0].toUpperCase()}${x.reason.slice(1)}. ` : ""}Nothing was changed.`, "warn") : ""}
      ${x.status === "dismissed" ? alert("Kept as is.", `Hangar will not suggest ${x.to_words} for ${x.name} again.`) : ""}
      ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${x.file}</span>`,
        body: html`<div class="pad"><div class="mono ev-diff"><div class="del">− ${kind}: { soft: ${x.from_words} }</div><div class="add">+ ${kind}: { soft: ${x.to_words} }</div></div></div>`,
        note: html`Only <span class="mono">soft</span> inside <span class="mono">limits.${kind}</span> changes, when you click Change: the highest of the runs over it, at most 1.5× today's, and below the hard limit, which never changes.` })}
      ${alert("Why:", `Its soft ${kind} limit, ${x.from_words}, was passed in ${x.runs} of its last measured runs, on ${x.days} different days. Runs on another tool, evals, re-runs, runs a limit stopped and runs that showed signs of prompt injection never count.`)}
      ${alert("Expected:", `Its runs warn past ${x.to_words} instead of ${x.from_words}. They still stop at their hard limit. If its runs keep growing, the warning comes back.`, "warn")}
      ${card({ icon: "runs", title: "Runs over it", tag: runs.length,
        body: runs.length ? tbl(["Run", "Cost", "Started"], runs.map((r) => [lnk(r.title, `#/runs/${r.id}`), r.cost_usd == null ? "—" : `$${r.cost_usd.toFixed(2)}`, ago(r.created_at, " ago")])) : html`<div class="empty-line">Those runs are no longer kept.</div>` })}`);
    if (!pending) return;
    bindSetting(x);
  }

  /** A suggested setting (#14 slice 6): a later case reminder, from the owner's own Too early clicks. */
  function renderReminder(x) {
    shown = x;
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, `Remind later about ${x.name} cases`]);
    const pending = x.status === "pending";
    const cases = x.evidence_cases || [];
    detail.innerHTML = v(html`
      ${dhead(html`${pill(pending ? "suggested setting" : label(x.status), pending ? "info" : x.status === "applied" ? "ok" : "")}<span class="muted">from your own clicks · low risk</span>`,
        "",
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(`Remind later about ${x.name} cases`, [lnk(x.automation_id, `#/automations/${x.automation_id}`), `you said Too early on ${x.days} cases`, html`suggested ${ago(x.created_at, " ago")}`])}
      ${pending ? questionOf(x.question, settingHandlers(x)) : ""}
      ${x.status === "applied" ? alert(`Changed: cases are now reminded ${x.to_words}.`, html`Undo it from ${lnk("the automation's Learning card", `#/automations/${x.automation_id}`)} while the file still says ${x.to}.`, "ok") : ""}
      ${x.status === "stale" ? alert("No longer suggested.", `${x.reason ? `${x.reason[0].toUpperCase()}${x.reason.slice(1)}. ` : ""}Nothing was changed.`, "warn") : ""}
      ${x.status === "dismissed" ? alert("Kept as is.", `Hangar will not suggest ${x.to_words} for ${x.name} again.`) : ""}
      ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${x.file}</span>`,
        body: html`<div class="pad"><div class="mono ev-diff"><div class="del">&minus; stale_after_days: ${x.from}</div><div class="add">+ stale_after_days: ${x.to}</div></div></div>`,
        note: html`Only <span class="mono">stale_after_days</span> inside <span class="mono">lifecycle:</span> changes, when you click Change: one week at a time, never more than 90 days, never shorter.` })}
      ${alert("Why:", `${x.days} times, on ${x.days} different cases, you said its reminder came too early: waiting longer was fine. Only your own clicks count, never new messages on a thread.`)}
      ${alert("Expected:", `A case that goes quiet is brought back to you ${x.to_words} instead of ${x.from_words}. A case that really stalled waits a week longer for its reminder. A case you said Too early on is still reminded again, one week later each time.`, "warn")}
      ${card({ icon: "inbox", title: "Where you said Too early", tag: cases.length,
        body: cases.length ? tbl(["Case", "Reminded", "You said Too early"], cases.map((c) => [c.title, `after ${c.after_days} days`, ago(c.at, " ago")])) : html`<div class="empty-line">Those cases are no longer kept.</div>`,
        note: `Counted: the last 90 days, reminders made at ${x.from} days, one per case. Cases flagged by a tripwire never count.` })}`);
    if (!pending) return;
    bindSetting(x);
  }

  /** A narrower grant (#14 slice 11): a connector level its runs never used. */
  function renderGrant(x) {
    shown = x;
    const conn = x.to_words.split(":")[0];
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, `Lower ${conn} for ${x.name}`]);
    const pending = x.status === "pending";
    detail.innerHTML = v(html`
      ${dhead(html`${pill(pending ? "narrower grant" : label(x.status), pending ? "info" : x.status === "applied" ? "ok" : "")}<span class="muted">from its own runs · security · only lowers</span>`,
        "",
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(`Lower ${conn} for ${x.name}`, [lnk(x.automation_id, `#/automations/${x.automation_id}`), `its last ${x.runs} runs on ${x.days} days used ${x.to} at most`, html`suggested ${ago(x.created_at, " ago")}`])}
      ${pending ? questionOf(x.question, settingHandlers(x)) : ""}
      ${x.status === "applied" ? alert(`Changed: ${x.to_words}.`, html`Undo it from ${lnk("the automation's Learning card", `#/automations/${x.automation_id}`)} while the file still says ${x.to}.`, "ok") : ""}
      ${x.status === "stale" ? alert("No longer suggested.", `${x.reason ? `${x.reason[0].toUpperCase()}${x.reason.slice(1)}. ` : ""}Nothing was changed.`, "warn") : ""}
      ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${x.file}</span>`,
        body: html`<div class="pad"><div class="mono ev-diff"><div class="del">&minus; ${x.from_words}</div><div class="add">+ ${x.to_words}</div></div></div>`,
        note: html`Only that connector's level inside <span class="mono">capabilities.connectors</span> changes, when you click Change. Programs, folders and hosts are never edited by Hangar.` })}
      ${alert("Why:", `Its last ${x.runs} succeeded runs, on ${x.days} days, called ${conn}'s tools at ${x.to} at most, and at least one of them found or proposed something. Its steps, runbook and skills do not name a tool above ${x.to}.`)}
      ${alert("Expected:", `Runs get only ${x.to}'s tools. A run that reaches for one it no longer has is refused, and you are told; an outward one also holds the automation as a possible prompt injection. Rare paths its runs have not taken yet are the risk: Undo stays on its Learning card.`, "warn")}`);
    if (!pending) return;
    bindSetting(x);
  }

  /** A tighter contract (#14 slice 10): one rule, from the owner's own decisions on its drafts. */
  function renderContract(x) {
    shown = x;
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, `Tighten ${x.name}`]);
    const pending = x.status === "pending";
    const c = x.contract || { caught: [], support: [], kept: 0, approved: 0 };
    const key = x.facet.replace("action.contract.", "");
    const line = key === "must_not_contain" ? `must_not_contain: [… "${x.to}"]` : `${key}: ${x.to}`;
    const why = key === "only_for"
      ? `Every one of the ${c.kept} drafts it kept in the last 90 days came from ${x.to_words.replace(/^only for /, "")}. Limiting it to them stops any other automation, an injected one included, from proposing it.`
      : `${x.runs} times, in different runs, you refused a draft of this action that the rule would have refused too. Every draft it kept in the last 90 days passes it. A rejection is not always about this rule: look at each one below.`;
    detail.innerHTML = v(html`
      ${dhead(html`${pill(pending ? "tighter contract" : label(x.status), pending ? "info" : x.status === "applied" ? "ok" : "")}<span class="muted">from your own decisions · security · only tightens</span>`,
        "",
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(`Tighten ${x.name}: ${x.to_words}`, [lnk(actionOf(x), "#/actions"), x.runs ? `would have caught ${x.runs} of your refusals` : `from ${c.kept} drafts it kept`, `passes all ${c.kept} drafts it kept (${c.approved} you approved)`, html`suggested ${ago(x.created_at, " ago")}`])}
      ${pending ? questionOf(x.question, settingHandlers(x)) : ""}
      ${x.status === "applied" ? alert(`Changed: its contract now says ${x.to_words}.`, html`Undo it from ${lnk("Actions", "#/actions")} while the contract still says it.`, "ok") : ""}
      ${x.status === "stale" ? alert("No longer suggested.", `${x.reason ? `${x.reason[0].toUpperCase()}${x.reason.slice(1)}. ` : ""}Nothing was changed.`, "warn") : ""}
      ${x.status === "dismissed" ? alert("Kept as is.", `Hangar will not suggest ${x.to_words} for ${x.name} again.`) : ""}
      ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${x.file}</span>`,
        body: html`<div class="pad"><div class="mono ev-diff"><div class="ctx">  ${actionOf(x)}:</div><div class="ctx">    contract:</div>${x.from ? html`<div class="del">&minus;     ${key}: ${x.from}</div>` : ""}<div class="add">+     ${line}</div></div></div>`,
        note: html`Only one key inside the action's <span class="mono">contract:</span> changes, when you click Change. A contract is checked by Hangar on every draft, whatever the policy: a draft that breaks it is refused.` })}
      ${alert("Why:", why)}
      ${alert("Expected:", `A draft that breaks “${x.to_words}” is refused before it reaches your Inbox. If you later want more, change the contract yourself.`, "warn")}
      ${c.support.length ? card({ icon: key === "links" ? "link" : "bot", title: key === "links" ? "The hosts it would allow" : "The automations it would allow", tag: c.support.length,
        body: tbl([key === "links" ? "Host" : "Automation", "Kept drafts", "Runs"], c.support.map(([v0, d, r]) => [html`<span class="mono">${v0}</span>`, String(d), String(r)])),
        note: "These come from the drafts' own text, so look at each one." }) : ""}
      ${c.caught.length ? card({ icon: "inbox", title: "What it would have caught", tag: c.caught.length,
        body: tbl(["Draft", "You", ""], c.caught.map((d) => [lnk(d.subject, `#/inbox/${d.draft_id}`), d.how === "removed" ? "you removed the line" : "you rejected it", ago(d.at, " ago")])),
        note: "Counted: the last 90 days, your own decisions only. Drafts from flagged cases, runs that tripped and evals never count." }) : ""}`);
    if (!pending) return;
    bindSetting(x);
  }

  /** Earned autopilot (#44): let one action's drafts go on their own, from the owner's unchanged approvals. */
  function renderAutopilot(x) {
    shown = x;
    const a = x.autopilot || { record: [], rules: [], count: x.runs, days: x.days, window: "", action_name: x.facet.replace("autopilot.", "") };
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, `${a.action_name} autopilot`]);
    const pending = x.status === "pending";
    const reverted = !!a.reverted;
    detail.innerHTML = v(html`
      ${dhead(html`${pill(pending ? "suggested setting" : reverted ? "switched back" : label(x.status), pending ? "info" : x.status === "applied" ? "ok" : reverted ? "warn" : "")}<span class="muted">from your own decisions · you decide</span>`,
        x.status === "applied" ? btn("Undo", { icon: "refresh", data: { undo: "1" } }) : "",
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(`Let ${a.action_name} drafts from ${x.name} send on their own?`, [lnk(x.automation_id, `#/automations/${x.automation_id}`), `you approved the last ${a.count} unchanged`, `over ${a.days} days`, `last on ${day(a.last)}`, html`suggested ${ago(x.created_at, " ago")}`])}
      ${pending ? questionOf(x.question, settingHandlers(x)) : ""}
      ${x.status === "applied" ? alert(`On since ${day(x.decided_at)}.`, a.since ? `${a.since[0]} sent on their own so far, ${a.since[1]} waiting for you. The first draft you reject or undo switches it back.` : "No draft has gone on its own yet.", "ok") : ""}
      ${reverted ? alert("Switched back to approval.", x.reason.replace("Switched back to approve: ", "").replace(/^./, (c) => c.toUpperCase()) + " It is offered again after more drafts you approve unchanged.", "warn") : ""}
      ${x.status === "stale" ? alert("No longer suggested.", `${x.reason ? `${x.reason[0].toUpperCase()}${x.reason.slice(1)}. ` : ""}Nothing was changed.`, "warn") : ""}
      ${x.status === "dismissed" ? alert("Kept as is.", `${x.name}'s ${a.action_name} drafts keep waiting for you.`) : ""}
      ${card({ icon: "inbox", title: "The record", tag: 1, aside: `${a.count} drafts, no edit`,
        body: html`<div class="pad stack">${grid(2, [kv("Approved with no edit", `${a.count} of ${a.count}`, "none flagged, none held"), kv("Over", `${a.days} days`, `first ${day(a.first)} · last ${day(a.last)}`)])}${x.status === "applied" && a.since ? kv("Since " + day(x.decided_at), `${a.since[0]} sent on their own`, `${a.since[1]} waiting for you`) : ""}${a.record.length ? tbl(["Last drafts", "Approved"], a.record.map((d) => [lnk(d.subject, `#/inbox/${d.draft_id}`), day(d.at)])) : ""}</div>`,
        note: `Counted: your own decisions on ${a.action_name} drafts from ${x.name}. A draft from a flagged case or a held run never counts; an eval, a shadow run or a re-run never does either.` })}
      ${card({ icon: "shield", title: x.status === "applied" ? "Contract" : "Proposed contract", tag: 2, aside: html`<span class="mono">${x.file}</span>`,
        body: html`<div class="pad"><span class="chipset">${a.rules.map((r) => html`<span class="chip">${r}</span>`)}</span></div>`,
        note: `Built from what those ${a.count} drafts used, and nothing wider: their recipients, targets, the hosts they linked to, and the longest one. A draft outside it waits for you.` })}
      ${card({ icon: "clock", title: "Undo window", tag: 3, body: html`<div class="pad"><b>${a.window}:</b> each auto-sent draft waits ${a.window} and you can Undo it.</div>` })}
      ${card({ icon: "shield", title: "Guard rails", tag: 4, body: html`<div class="pad"><ul class="ap-rails"><li>The first draft you reject or undo switches it back to approval.</li><li>A draft outside the contract waits for you as today.</li><li>A change to the model, a skill or a guideline starts the count again.</li></ul></div>` })}`);
    if (x.status === "applied") detail.querySelector("[data-undo]").onclick = async () => { if (await undoSetting(x)) { await refresh(); await showDetail(); } };
    if (!pending) return;
    bindSetting(x);
  }

  /** Send unless you stop it (#75): let one action's drafts go after a delay, from the owner's unchanged approvals. */
  function renderSendAfter(x) {
    shown = x;
    const a = x.send_after || { record: [], rules: [], count: x.runs, days: x.days, delay: "", action_name: x.facet.replace("send_after.", "") };
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, `${a.action_name}: send unless you stop it`]);
    const pending = x.status === "pending";
    const reverted = !!a.reverted;
    detail.innerHTML = v(html`
      ${dhead(html`${pill(pending ? "suggested setting" : reverted ? "switched back" : label(x.status), pending ? "info" : x.status === "applied" ? "ok" : reverted ? "warn" : "")}<span class="muted">from your own decisions · you decide</span>`,
        x.status === "applied" ? btn("Undo", { icon: "refresh", data: { undo: "1" } }) : "",
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(`Send ${a.action_name} drafts from ${x.name} after ${a.delay} unless you stop them?`, [lnk(x.automation_id, `#/automations/${x.automation_id}`), `you approved the last ${a.count} unchanged`, `over ${a.days} days`, html`suggested ${ago(x.created_at, " ago")}`])}
      ${pending ? questionOf(x.question, settingHandlers(x)) : ""}
      ${x.status === "applied" ? alert(`On since ${day(x.decided_at)}.`, a.since ? `${a.since[0]} sent after the countdown, ${a.since[1]} stopped by you since. Each waited ${a.delay} after a notification reached you.` : "No draft has gone this way yet.", "ok") : ""}
      ${reverted ? alert("Switched back to approval.", x.reason.replace("Switched back to approve: ", "").replace(/^./, (c) => c.toUpperCase()) + " It is offered again after more drafts you approve unchanged.", "warn") : ""}
      ${x.status === "stale" ? alert("No longer suggested.", `${x.reason ? `${x.reason[0].toUpperCase()}${x.reason.slice(1)}. ` : ""}Nothing was changed.`, "warn") : ""}
      ${x.status === "dismissed" ? alert("Kept as is.", `${x.name}'s ${a.action_name} drafts keep waiting for you.`) : ""}
      ${card({ icon: "inbox", title: "The record", tag: 1, aside: `${a.count} drafts, no edit`,
        body: html`<div class="pad stack">${grid(2, [kv("Approved with no edit", `${a.count} of ${a.count}`, "none flagged, none held"), kv("Over", `${a.days} days`, `first ${day(a.first)} · last ${day(a.last)}`)])}${a.record.length ? tbl(["Last drafts", "Approved"], a.record.map((d) => [lnk(d.subject, `#/inbox/${d.draft_id}`), day(d.at)])) : ""}</div>`,
        note: `The same record earned autopilot uses: your own decisions on ${a.action_name} drafts from ${x.name}. A draft that goes after its countdown counts toward it as an unchanged approval; a stopped one does not.` })}
      ${card({ icon: "shield", title: x.status === "applied" ? "Applies to" : "Proposed to apply to", tag: 2, aside: html`<span class="mono">${x.file}</span>`,
        body: html`<div class="pad"><span class="chipset">${a.rules.map((r) => html`<span class="chip">${r}</span>`)}</span></div>`,
        note: `Built from what those ${a.count} drafts used, and nothing wider. A draft outside it, or to somebody new, waits for you as today.` })}
      ${card({ icon: "clock", title: "Delay", tag: 3, body: html`<div class="pad stack"><div class="chipset">${[[600, "10 min"], [1800, "30 min"], [3600, "1 hour"]].map(([secs, words]) => (secs === a.delay_secs ? pill(words, "info") : pending ? html`<button class="chip" data-delay="${secs}">${words}</button>` : html`<span class="chip">${words}</span>`))}</div>
        <div>Each draft waits this long after you open it here, or Telegram or Slack shows it with Stop. <b>${a.delay}</b> is ${pending ? "the one offered; pick another before you accept" : "what was accepted"}. It never runs in quiet hours or away time.</div></div>` })}
      ${card({ icon: "pause", title: "What Stop does", tag: 4, body: html`<div class="pad"><ul class="ap-rails"><li>Stop turns the draft into an ordinary waiting draft. Later drafts still get a countdown.</li><li>Approve sends at once, as today. Reject drops it.</li><li>Undo after a send switches this off for the action and puts the draft back in the Inbox.</li><li>The countdown never runs unseen: not before a notification reached you, not in quiet hours or away time, and a draft whose time passed while Hangar was off waits for you.</li></ul></div>` })}`);
    if (x.status === "applied") detail.querySelector("[data-undo]").onclick = async () => { if (await undoSetting(x)) { await refresh(); await showDetail(); } };
    if (!pending) return;
    detail.querySelectorAll("[data-delay]").forEach((b) => {
      b.onclick = async () => {
        try { await post(`/suggestions/${x.id}/delay`, { delay_secs: Number(b.dataset.delay) }); await refresh(); await showDetail(); } catch (e) { toast(e.message, "bad"); }
      };
    });
    bindSetting(x);
  }

  /** A suggested setting (#14 slice 7): a cheaper model, from a check of the automation's evals. */
  function renderModel(x) {
    shown = x;
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, `Use ${x.to} for ${x.name}`]);
    const pending = x.status === "pending";
    const evals = x.model_check?.evals || [];
    // #14 slice 15: or from twins beside its real runs.
    const trial = x.model_trial;
    const side = (y) => (y ? html`${y.drafts.length ? y.drafts.join(", ") : "no drafts"}<div class="sub2">${y.findings} finding${y.findings === 1 ? "" : "s"}${y.cost_usd != null ? ` · $${y.cost_usd.toFixed(2)}` : ""}</div>` : html`<span class="muted">not counted</span>`);
    const arm = (a) => (a ? html`${a.passed ? html`<span class="ok">passed</span>` : html`<span class="bad">failed</span>`}${a.cost_usd != null ? ` · $${a.cost_usd.toFixed(2)}` : ""}<div class="sub2">${a.resolved || ""}</div>` : html`<span class="muted">not run</span>`);
    detail.innerHTML = v(html`
      ${dhead(html`${pill(pending ? "suggested setting" : label(x.status), pending ? "info" : x.status === "applied" ? "ok" : "")}<span class="muted">${trial ? "from twins beside its runs" : "from its evals"} · medium risk</span>`,
        "",
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(`Use ${x.to} for ${x.name}`, [lnk(x.automation_id, `#/automations/${x.automation_id}`), trial ? `no difference found in ${x.runs} pairs` : `no difference found in ${x.runs} checks`, html`${trial ? "tried" : "checked"} ${ago(x.created_at, " ago")}, at your request`])}
      ${pending ? questionOf(x.question, settingHandlers(x)) : ""}
      ${x.status === "applied" ? alert(`Changed: it now uses ${x.to}.`, html`Undo it from ${lnk("the automation's Learning card", `#/automations/${x.automation_id}`)} while the file still says ${x.to}.`, "ok") : ""}
      ${x.status === "stale" ? alert("No longer suggested.", `${x.reason ? `${x.reason[0].toUpperCase()}${x.reason.slice(1)}. ` : ""}Nothing was changed.`, "warn") : ""}
      ${x.status === "dismissed" ? alert("Kept as is.", `Hangar will not offer ${x.to} for ${x.name} again.`) : ""}
      ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${x.file}</span>`,
        body: html`<div class="pad"><div class="mono ev-diff"><div class="del">&minus; model: ${x.from}</div><div class="add">+ model: ${x.to}</div></div></div>`,
        note: html`Only <span class="mono">model</span> inside <span class="mono">executor:</span> changes; effort and the cap stay.` })}
      ${trial ? html`${alert("Why:", `After ${x.runs} of its real runs on ${x.from}, the same input ran on ${x.to} as an eval run. Each pair drafted to the same actions and targets and found as much, and ${x.to} cost about $${(x.cost_usd || 0).toFixed(2)} less a run (an estimate).`)}
      ${alert("What a trial cannot see:", `The words: Hangar compared counts and targets, not what the drafts say. Read a pair side by side before you change. ${x.to} is an alias: it follows Anthropic's current model of that name. After a change the Learning card compares your approvals before and after.`, "warn")}
      ${card({ icon: "flask", title: "The pairs", tag: trial.pairs.length, body: tbl(["Real run", x.from, `Twin on ${x.to}`], trial.pairs.map((q) => [html`${lnk(q.title || "a run", `#/runs/${q.real_run}`)}<div class="sub2">${q.verdict ? q.verdict.replace("_", " ") : "not counted"}</div>`, side(q.real), html`${q.twin_run ? html`<div>${lnk("twin", `#/runs/${q.twin_run}`)}</div>` : ""}${side(q.twin)}`])),
        note: "Hangar's own observations decide, never what a run says. A pair where neither run drafted or found anything is not evidence." })}` : html`
      ${alert("Why:", `Each eval ran on ${x.from} and on ${x.to}. On the ${x.runs} that pass on ${x.from}, ${x.to} passed too, at about $${(x.cost_usd || 0).toFixed(2)} less a run (an estimate).`)}
      ${alert("What evals cannot see:", `Only what they check: tone, and kinds of input they do not include, are not covered. ${x.to} is an alias: it follows Anthropic's current model of that name. After a change the Learning card compares your approvals before and after; that takes weeks to mean much.`, "warn")}
      ${card({ icon: "flask", title: "The evals", tag: evals.length, body: evals.length ? tbl(["Eval", x.from, x.to], evals.map((e) => [html`<b>${e.name}</b><div class="sub2">${e.checks.slice(0, 3).join(" · ")}</div>`, arm(e.control), arm(e.candidate)])) : html`<div class="empty-line">The check is no longer kept.</div>`,
        note: "Hangar's own checks decide, never what a run says. An eval that fails on the current model too, or a run stopped by a limit, is not evidence." })}`}`);
    if (!pending) return;
    bindSetting(x);
  }

  /** Change… and Keep as is, the handlers a suggested setting's buttons always had; false when nothing was decided. */
  const settingHandlers = (x) => ({
    change: async () => { if (await changeSetting(x)) { next(x.id); return undefined; } return false; },
    keep: async () => { if (await keepSetting(x)) { next(x.id); return undefined; } return false; },
  });
  const bindSetting = (x) => bindQuestion(detail, x.question, settingHandlers(x), { id: x.id });

  /** A suggested setting (#77): a schedule for what the owner starts by hand every day, from their own starts. */
  function renderRoutine(x) {
    shown = x;
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, `Run ${x.name} ${x.to_words}`]);
    const pending = x.status === "pending";
    const runs = x.evidence_runs || [];
    const cap = routineCap(x);
    const after = routineAfter(x);
    detail.innerHTML = v(html`
      ${dhead(html`${pill(pending ? "suggested setting" : label(x.status), pending ? "info" : x.status === "applied" ? "ok" : "")}<span class="muted">from your own starts · medium risk, it starts runs without you</span>`,
        "",
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(`Run ${x.name} ${x.to_words}`, [lnk(x.automation_id, `#/automations/${x.automation_id}`), `you started it by hand on ${x.days} days in 3 weeks`, html`suggested ${ago(x.created_at, " ago")}`])}
      ${pending ? questionOf(x.question, settingHandlers(x)) : ""}
      ${x.status === "applied" ? alert(`Changed: it now runs ${x.to_words}.`, html`Undo it from ${lnk("the automation's Learning card", `#/automations/${x.automation_id}`)} while the file still says so; the line that was there goes back exactly.`, "ok") : ""}
      ${x.status === "stale" ? alert("No longer suggested.", `${x.reason ? `${x.reason[0].toUpperCase()}${x.reason.slice(1)}. ` : ""}Nothing was changed.`, "warn") : ""}
      ${x.status === "dismissed" ? alert("Kept as is.", `Hangar will not suggest ${x.to_words} for ${x.name} again.`) : ""}
      ${x.status === "undone" ? alert("Undone: it is started by hand again.", "The line that was there is back exactly. Hangar will not suggest this schedule again.") : ""}
      ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${x.file}</span>`,
        body: html`<div class="pad">${diff(routineLines(x))}</div>`,
        note: html`Only <span class="mono">trigger:</span> changes, when you click Change. A schedule starts runs without you, so Hangar checks the parsed file before and after, and Undo puts back exactly what was there. <span class="mono">catch_up: skip</span>: a run missed while Hangar was off is not made up. Times are your local time, as for every schedule.` })}
      ${alert("Why:", `You started it by hand on ${x.days} different days in the last 3 weeks${runs.length ? `, between ${timeSpan(runs.map((r) => r.created_at))} (local time)` : ""}, on most of the days it would run. Only your own starts count, made in the app: not re-runs, retries, evals, event or scheduled runs, nor \`hangar run\`, and not a start made with other inputs or another AI tool than a schedule would use.`)}
      ${x.routine ? alert("What it would cost:", `${routineCost(x)[0].toUpperCase()}${routineCost(x).slice(1)}${routinePerRun(x) != null ? ` (from its recent runs, $${routinePerRun(x).toFixed(2)} a run)` : ""}. ${cap || routineBudget(x)}`, cap ? "warn" : "info") : ""}
      ${after ? alert("A pattern:", after, "info") : ""}
      ${card({ icon: "runs", title: "Your starts", tag: x.runs,
        body: runs.length ? tbl(["When", "Run", "Cost"], [...runs.map((r) => [html`${ago(r.created_at, " ago")} <span class="muted">${timeSpan([r.created_at]).split(" and ")[0]}</span>`, lnk(r.title, `#/runs/${r.id}`), r.cost_usd != null ? `$${r.cost_usd.toFixed(2)}` : html`<span class="muted">not reported</span>`]), ...(x.runs > runs.length ? [["", html`<span class="muted">and ${x.runs - runs.length} more</span>`, ""]] : [])]) : html`<div class="empty-line">Its runs are no longer kept.</div>`,
        note: "Counted: runs you started yourself in the app (the Run button) in the last 3 weeks, the newest on each day." })}`);
    if (!pending) return;
    bindSetting(x);
  }

  /** A rule several automations repeat (#87): one shared guideline, written only on a click, with an exact Undo. */
  function renderShare(x) {
    shown = x;
    const title = shareTitle(x);
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, title]);
    const pending = x.status === "pending";
    const sh = x.share;
    const card0 = sh?.share;
    const undoable = x.status === "applied" && card0?.can_undo;
    detail.innerHTML = v(html`
      ${dhead(html`${pill(pending ? "suggested" : label(x.status), pending ? "info" : x.status === "applied" ? "ok" : "warn")}<span class="muted">from your own guidelines · it changes other automations</span>`,
        undoable ? btn("Undo", { icon: "refresh", data: { undo: "1" } }) : "",
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(title, [...(sh?.automations || []).map((c) => lnk(c.name, `#/automations/${c.id}`)), html`suggested ${ago(x.created_at, " ago")}`])}
      ${pending ? questionOf(x.question, settingHandlers(x)) : ""}
      ${x.status === "applied" ? alert("Shared: the rule is now in one guideline.", undoable ? html`<span class="mono">${x.file}</span> is linked from ${card0.automations.length} automations and their local copies are gone. Undo puts every file back exactly while none was edited since.` : `${card0?.blocker || "A file was edited since"}, so Undo is not offered: Hangar puts back exact files only.`, undoable ? "ok" : "warn") : ""}
      ${x.status === "stale" ? alert("No longer suggested.", `${x.reason ? `${x.reason[0].toUpperCase()}${x.reason.slice(1)}. ` : ""}Nothing was changed.`, "warn") : ""}
      ${x.status === "dismissed" ? alert("Kept as is.", "Hangar will not suggest sharing this rule again.") : ""}
      ${x.status === "undone" ? alert("Undone: the local copies are back.", "Every file is exactly as it was. Hangar will not suggest this again.") : ""}
      ${card({ icon: "edit", title: "The rule", aside: html`the same words in ${x.runs} automations`, body: html`<div class="pad stack"><div class="share-rule">${sh?.rule || x.from_words}</div>
        ${sh?.copies?.length ? tbl(["Automation", "Where it is now"], sh.copies.map(([id, n, f]) => [lnk(n, `#/automations/${id}`), html`<span class="mono">${f}</span>`])) : ""}</div>`,
        note: "Found by comparing the words of each local guideline, ignoring capitals, punctuation and spacing. No model is used." })}
      ${alert("Why it is safe to offer:", "It names no automation, trigger, repository or action, and it passes the same checks as a learned rule. A rule that mentions something specific to one job is never offered. Local is the default: this changes nothing until you click Change….")}`);
    detail.querySelector("[data-undo]")?.addEventListener("click", async (e) => { e.currentTarget.disabled = true; await undoSetting(x); await refresh(); await showDetail(); });
    if (!pending) return;
    bindSetting(x);
  }

  /** A suggested setting (#76): the digest's time or a channel's quiet hours, from the owner's own times. */
  function renderRhythm(x) {
    shown = x;
    const title = rhythmTitle(x);
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, title]);
    const pending = x.status === "pending";
    const quiet = x.rhythm?.kind === "quiet";
    detail.innerHTML = v(html`
      ${dhead(html`${pill(pending ? "suggested setting" : label(x.status), pending ? "info" : x.status === "applied" ? "ok" : "")}<span class="muted">from your own times · low risk, it never holds a critical alert</span>`,
        canUndo(x) ? btn("Undo", { icon: "refresh", data: { undo: "1" } }) : "",
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(title, [lnk("Alerts", "#/alerts"), x.rhythm?.reason || "", html`suggested ${ago(x.created_at, " ago")}`])}
      ${pending ? questionOf(x.question, settingHandlers(x)) : ""}
      ${x.status === "applied" ? alert(`Changed: ${quiet ? `${x.rhythm.target_name} has quiet hours ${x.to_words}` : `the digest is at ${x.to}`}.`, canUndo(x) ? html`Undo it here or from ${lnk("the Alerts page", "#/alerts")} while the setting still says so: it puts ${rhythmBack(x)}, exactly.` : `It was ${NOTHING_TO_UNDO}.`, "ok") : ""}
      ${x.status === "stale" ? alert("No longer suggested.", `${x.reason ? `${x.reason[0].toUpperCase()}${x.reason.slice(1)}. ` : ""}Nothing was changed.`, "warn") : ""}
      ${x.status === "dismissed" ? alert("Kept as is.", `Hangar will not suggest ${quiet ? x.to_words : x.to} again.`) : ""}
      ${x.status === "undone" ? alert(`Undone: ${quiet ? `${x.rhythm.target_name} has quiet hours ${x.from_words} again` : `the digest is at ${x.from} again`}.`, "The old value is back exactly. Hangar will not suggest this again.") : ""}
      ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${x.file}</span>`,
        body: html`<div class="pad">${diff(rhythmLines(x))}</div>`,
        note: html`Only ${quiet ? "this target's quiet hours" : "the digest's time"} change${quiet ? "" : "s"}, when you click Change. <b>A critical alert goes at once whatever it says</b>${quiet ? ", and a window Hangar writes always lets critical alerts through" : ""}. Times are your local time, as for every schedule.` })}
      ${alert("Why:", `${x.rhythm?.reason ? `${x.rhythm.reason[0].toUpperCase()}${x.rhythm.reason.slice(1)}. ` : ""}Only your own times count, from the friction log on this machine: your draft decisions and what you click or type in the app, never anything a run, an event or an automation wrote.`)}`);
    if (canUndo(x)) detail.querySelector("[data-undo]").onclick = async (e) => { e.currentTarget.disabled = true; if (await undoSetting(x)) { await refresh(); await showDetail(); } else e.currentTarget.disabled = false; };
    if (!pending) return;
    bindSetting(x);
  }

  /** A suggested setting (#14 slice 5): a slower schedule, from the automation's own runs. */
  function renderSuggestion(x) {
    if (isShare(x)) return renderShare(x);
    if (isRhythm(x)) return renderRhythm(x);
    if (isSendAfter(x)) return renderSendAfter(x);
    if (isAutopilot(x)) return renderAutopilot(x);
    if (isContract(x)) return renderContract(x);
    if (isGrant(x)) return renderGrant(x);
    if (isReminder(x)) return renderReminder(x);
    if (isModel(x)) return renderModel(x);
    if (isLimit(x)) return renderLimit(x);
    if (isRoutine(x)) return renderRoutine(x);
    shown = x;
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, `Run ${x.automation_id} less often`]);
    const pending = x.status === "pending";
    const runs = x.evidence_runs || [];
    detail.innerHTML = v(html`
      ${dhead(html`${pill(pending ? "suggested setting" : label(x.status), pending ? "info" : x.status === "applied" ? "ok" : "")}<span class="muted">from its runs · medium risk</span>`,
        "",
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(`Run ${x.name} less often`, [lnk(x.automation_id, `#/automations/${x.automation_id}`), `from ${x.runs} scheduled runs on ${x.days} days`, html`suggested ${ago(x.created_at, " ago")}`])}
      ${pending ? questionOf(x.question, settingHandlers(x)) : ""}
      ${x.status === "applied" ? alert(`Changed: it now runs ${x.to_words}.`, html`Undo it from ${lnk("the automation's Learning card", `#/automations/${x.automation_id}`)} while the file still says ${x.to_words}.`, "ok") : ""}
      ${x.status === "stale" ? alert("No longer suggested.", `${x.reason ? `${x.reason[0].toUpperCase()}${x.reason.slice(1)}. ` : ""}Nothing was changed.`, "warn") : ""}
      ${x.status === "dismissed" ? alert("Kept as is.", `Hangar will not suggest ${x.to_words} for ${x.automation_id} again.`) : ""}
      ${card({ icon: "edit", title: "The change", aside: html`<span class="mono">${x.file}</span>`,
        body: html`<div class="pad"><div class="mono ev-diff"><div class="del">− cron: '${x.from}'</div><div class="add">+ cron: '${x.to}'</div></div></div>`,
        note: html`Only <span class="mono">cron</span> inside <span class="mono">trigger:</span> changes, when you click Change. Each step on Hangar's ladder runs it less often; it never suggests running more.` })}
      ${alert("Why:", `Its last ${x.runs} scheduled runs, over ${x.days} days, succeeded and found nothing: no finding, item or draft.${x.cost_usd != null ? ` They cost $${x.cost_usd.toFixed(2)} together.` : ""} It found something before, so finding nothing is not its normal output.`)}
      ${alert("Expected:", `About ${x.per_day[1]} runs a day instead of ${x.per_day[0]}: ${x.to_words} instead of ${x.from_words}.`)}
      ${card({ icon: "runs", title: "The runs", tag: x.runs,
        body: runs.length ? tbl(["When", "Run", "Found", "Cost"], [...runs.map((r) => [ago(r.created_at), lnk(r.title, `#/runs/${r.id}`), html`<span class="muted">nothing</span>`, r.cost_usd != null ? `$${r.cost_usd.toFixed(2)}` : html`<span class="muted">not reported</span>`]), ...(x.runs > runs.length ? [["", html`<span class="muted">and ${x.runs - runs.length} more</span>`, "", ""]] : [])]) : html`<div class="empty-line">Those runs are no longer kept.</div>`,
        note: "Counted: runs the schedule started in the last 14 days. Never evals or re-runs; any failed, blocked or tripped run means no suggestion." })}`);
    if (!pending) return;
    bindSetting(x);
  }

  async function startCheck(x, c) {
    const r = await dialog(`Check this rule with ${c.evals} eval${c.evals === 1 ? "" : "s"}?`, html`<p>Each eval runs <b>${x.automation_id}</b> twice, without the rule and with it, one at a time; once more if the two disagree. ${c.capped ? html`<b>Up to $${c.max_cost_usd.toFixed(2)}</b>.` : html`<b>No cost cap</b> on this tool.`}</p><ul class="plain"><li>Nothing is written: the rule is only in these runs' guidelines.</li><li>Drafts are checked, never acted on; connectors are read-only.</li></ul>`,
      html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Check", { kind: "primary", icon: "flask", data: { act: "yes" } })}`, { icon: "flask" });
    if (r?.act !== "yes") return;
    try {
      await post(`/proposals/${x.id}/check`);
      toast("Checking the rule with evals", "ok");
      renderProposal(x);
    } catch (e) { toast(e.message, "bad"); }
  }

  async function accept(x) {
    if (shown?.id !== x.id) { toast("Open it first: the pane shows another item", "info"); return false; }
    const rule = detail.querySelector('input[name="rule"]')?.value;
    const set = x.check?.latest;
    const breaks = set && set.rule === (rule ?? x.rule) ? set.results.filter((r) => r.verdict === "breaks").map((r) => r.name) : [];
    if (breaks.length) {
      const ok = await dialog("Accept a rule that breaks an eval?", html`<div>With this rule, <b>${breaks.join(", ")}</b> ${breaks.length === 1 ? "fails; it passes" : "fail; they pass"} without it. Accept writes the line to learned.md anyway; you can revert it from the Learning card.</div>`,
        html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Accept anyway", { kind: "primary", data: { act: "yes" } })}`, { icon: "alert" });
      if (ok?.act !== "yes") return false;
    }
    // An edit that no check covers is not what the recommendation, or any eval, was about: ask before writing it.
    if (rule != null && rule !== x.rule && set?.rule !== rule) {
      const ok = await dialog("Accept a rule that no check covers?", html`<div>You changed the rule after it was proposed, and no check of the evals covers your wording. Accept writes it to learned.md as it is; you can revert it from the Learning card.</div>`,
        html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Accept anyway", { kind: "primary", data: { act: "yes" } })}`, { icon: "alert" });
      if (ok?.act !== "yes") return false;
    }
    try {
      const res = await post(`/proposals/${x.id}/accept`, rule != null ? { rule } : {}, x.seen);
      toast(`Rule added · saved to ${res.file}`, "ok");
      next(x.id);
      return true;
    } catch (e) {
      toast(`Not accepted: ${e.message}`, "bad");
      return false;
    }
  }

  async function rejectProposal(x) {
    const r = await dialog("Reject this rule?", html`<div>Your reason is kept and shown to the next analysis, so it does not propose the same again.</div>${input("", { name: "reason", ph: "Why (optional)" })}`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Reject", { kind: "primary", data: { act: "yes" } })}`, { icon: "x" });
    if (!r || r.act !== "yes") return false;
    try {
      await post(`/proposals/${x.id}/reject`, { reason: r.values.reason || null }, x.seen);
      toast("Rejected; the reason is kept for the next proposal");
      next(x.id);
      return true;
    } catch (e) {
      toast(e.message, "bad");
      return false;
    }
  }

  async function snooze(x) {
    try {
      await post(`/proposals/${x.id}/snooze`, undefined, x.seen);
      toast("Snoozed for a week", "info");
      next(x.id);
      return true;
    } catch (e) {
      toast(e.message, "bad");
      return false;
    }
  }

  rowsEl.addEventListener("click", (e) => {
    const r = e.target.closest(".row");
    if (r && !e.target.closest("a")) location.hash = hashFor(`#/inbox/${r.dataset.id}`, p.query);
  });

  function next(after) {
    const all = [...proposals, ...suggestions, ...drafts];
    const n = nextPending(all, after);
    // The next item has not been read yet: a second press of a decision key (a double tap, a bounce) must not
    // decide it. Decision keys stay quiet for a moment once it is drawn; clicks are not affected.
    keyGuard.arm(SETTLE_MS);
    location.hash = n ? hashFor(`#/inbox/${n.id}`, p.query) : hashFor("#/inbox", p.query);
  }

  /** Approve: `send` (the default) or, for outboxes that can, `draft`. */
  async function approve(d, mode = "send") {
    // The text, subject and target come from the pane: only ever for the
    // draft it shows (#40 WEB-F01).
    if (shown?.id !== d.id) return toast("Open it first: the pane shows another item", "info");
    if (isNever(d)) return toast(NEVER_TIP, "info");
    const body = detail.querySelector('textarea[name="body"]')?.value ?? d.body;
    const subject = detail.querySelector('input[name="subject"]')?.value;
    const target = detail.querySelector('input[name="target"]')?.value;
    try {
      if (d.action_kind === "manual") await copyText(body).catch(() => {});
      const res = await post(`/drafts/${d.id}/approve`, { body, subject: subject ?? null, target: target ?? null, mode }, d.seen);
      if (res.status === "sending") {
        // Stay on it: the undo window is shown here.
        toast(`Sending in ${d.undo_secs} s; Undo stops it`, "info");
        await refresh();
        await showDetail();
        return;
      }
      if (res.status === "failed") toast(`The action failed: ${res.outcome}`, "bad");
      else if (res.status === "drafted") toast(res.outcome || `Draft created in ${d.via}`, "ok");
      else toast(d.action_kind === "manual" ? "Approved; the text is on your clipboard" : res.outcome || "Sent");
      next(d.id);
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  /** Check a page again, or take a write back (#90): both name no text, and the server refuses what is not allowed. */
  async function pageDo(d, what, done) {
    try {
      await post(`/drafts/${d.id}/${what}`);
      toast(done, "ok");
      await refresh();
      await showDetail();
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  /** Stop (#75): the draft is an ordinary waiting draft. Safe by construction, so it names nothing it was made on. */
  async function stopCountdown(d) {
    try {
      await post(`/drafts/${d.id}/stop-countdown`);
      toast("Stopped: the draft waits for you here", "ok");
      await refresh();
      await showDetail();
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  async function undo(d) {
    try {
      await post(`/drafts/${d.id}/undo`);
      toast("Undone: nothing was sent; it is back in the Inbox", "ok");
      await refresh();
      await showDetail();
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  async function sendNow(d) {
    // Stop the countdown and show it going at once; the delivery takes a while.
    clearInterval(countdown);
    renderDetail({ ...d, status: "approved" });
    try {
      const res = await post(`/drafts/${d.id}/send-now`);
      if (res.status === "failed") toast(`The action failed: ${res.outcome}`, "bad");
      else toast(res.outcome || "Sent", "ok");
      await refresh();
      await showDetail();
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  async function byHand(d) {
    try {
      await post(`/drafts/${d.id}/sent-by-hand`);
      toast("Recorded as sent by hand; its action item is done", "ok");
      await refresh();
      await showDetail();
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  async function reopen(d) {
    try {
      await post(`/drafts/${d.id}/reopen`);
      toast("Back in the Inbox; its action item is closed", "ok");
      const q = new URLSearchParams(p.query);
      q.delete("show");
      const to = hashFor(`#/inbox/${d.id}`, q);
      if (location.hash !== to) location.hash = to;
      else {
        await refresh();
        await showDetail();
      }
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  async function reject(d) {
    const r = await dialog("Reject this draft?", html`<div>The automation is not told; the rejection is recorded.</div>${input("", { name: "reason", ph: "Why (optional)" })}`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Reject", { kind: "primary", data: { act: "yes" } })}`, { icon: "x" });
    if (!r || r.act !== "yes") return;
    try {
      await post(`/drafts/${d.id}/reject`, { reason: r.values.reason || null }, d.seen);
      toast("Rejected");
      next(d.id);
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  let shown = null; // the draft in the detail pane, even when the list does not hold it
  let mounted = true; // false once the owner left: nothing queued may touch the page after that
  // Telling Hangar the draft is open here (the countdown starts from being read) and asking again after a hold: every
  // decision about the timers is `seenStep` (countdown.js, tested by scripts/countdown.test.mjs); this only applies it.
  let seenSt = seenState();
  const seenTimers = { seen: null, held: null };
  function seenDo(ev) {
    if (!mounted && ev.type !== "teardown") return null;
    const r = seenStep(seenSt, ev);
    seenSt = r.state;
    for (const t of r.clear) { clearTimeout(seenTimers[t]); seenTimers[t] = null; }
    for (const a of r.arm) {
      clearTimeout(seenTimers[a.timer]);
      seenTimers[a.timer] = setTimeout(a.timer === "seen" ? askNow : heldFired, a.ms);
    }
    return r;
  }
  function askNow() {
    seenTimers.seen = null;
    return askOnce({
      draft: shown,
      mounted: () => mounted,
      visible: () => document.visibilityState === "visible",
      shownId: () => shown?.id ?? null,
      post: (d) => post(`/drafts/${d.id}/seen`, { seen: d.seen }),
      dispatch: seenDo,
      reload: refresh,
      redraw: () => refreshDetail(showDetail),
    });
  }
  function heldFired() {
    seenTimers.held = null;
    seenDo({ type: "held-fired", id: shown?.id ?? null, wants: wantsPing(shown), visible: document.visibilityState === "visible" });
  }
  // A tab that was hidden asks when it is shown again.
  const onVisible = () => {
    if (document.visibilityState === "visible") seenDo({ type: "visible", id: shown?.id ?? null, wants: wantsPing(shown) });
  };
  document.addEventListener("visibilitychange", onVisible);
  function renderDetail(d) {
    shown = d;
    if (!d) {
      seenDo({ type: "render", id: null, wants: false });
      detail.innerHTML = v(drafts.length
        ? empty("Select a draft", "Its full text, where it goes and why the automation proposed it are shown here.", { icon: "inbox" })
        : empty(showing() === "pending" ? "Nothing to decide." : "Nothing decided yet.", "When an automation proposes an email or a comment, it waits here until you approve or reject it.", { icon: "inbox" }));
      return;
    }
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, d.subject || d.action_name || d.action]);
    clearInterval(countdown);
    const pending = d.status === "pending";
    const manual = d.action_kind === "manual";
    const agent = d.action_kind === "agent";
    const page = pg.isPage(d);
    const how = manual ? "you carry it out" : agent ? `sent through ${d.via}` : page ? `written in ${d.page.provider === "confluence" ? "Confluence" : "Notion"} through Claude Code` : "runs a command";
    const checking = agent && d.delivery?.message_id && !d.delivery.resolved && !d.delivery.unchecked;
    const actions = isNever(d) ? neverActions(d) : pending
      ? html`${btn("Reject", { icon: "x", data: { reject: "1" }, kbd: "r" })}${manual
        ? btn("Copy & approve", { kind: "primary", icon: "check", data: { approve: "1" }, kbd: "a" })
        : page ? ((s) => btn(s.text, { kind: "primary", icon: s.icon || "send", data: s.disabled ? {} : { approve: "1" }, disabled: !!s.disabled, title: s.title || "", kbd: "a" }))(pg.sendLabel(d))
        : agent && !d.can_send ? btn(`Create draft in ${d.via}`, { kind: "primary", icon: "edit", data: { mkdraft: "1" }, kbd: "d" })
          : checking ? btn("Checking where it goes…", { kind: "primary", icon: "send", disabled: true })
        : html`${agent && d.can_draft ? btn(`Create draft in ${d.via}`, { icon: "edit", data: { mkdraft: "1" }, kbd: "d" }) : ""}${btn("Send", { kind: d.countdown?.stoppable ? undefined : "primary", icon: "send", data: { approve: "1" }, kbd: "a" })}${d.countdown?.stoppable ? btn("Stop", { kind: "primary", icon: "pause", data: { stop: "1" }, kbd: "s" }) : ""}`}`
      : d.status === "sending" ? html`${btn("Undo", { icon: "x", data: { undo: "1" }, kbd: "u" })}${btn("Send now", { kind: "primary", icon: "send", data: { sendnow: "1" }, kbd: "n" })}`
        : d.status === "approved" && (agent || page) ? btn("Sending…", { kind: "primary", icon: "send", disabled: true })
        : d.status === "failed" && d.nothing_sent ? html`${btn("I sent it myself", { icon: "check", data: { byhand: "1" }, kbd: "h" })}${btn("Back to Inbox", { icon: "inbox", data: { reopen: "1" }, kbd: "b" })}` : "";
    const left = () => Math.max(0, Math.round((new Date(d.send_at) - Date.now()) / 1000));
    // #43: decided from Telegram or Slack, and why a draft is Inbox only.
    const chat = CHATS[d.remote?.decided_via];
    const chatNote = chat && d.status === "sending" ? alert(html`Approved from ${chat}. Sending in <span id="send-left">${left()}</span> s.`, html`You pressed Approve in ${chat} on exactly this text. The undo window is the same as in the Inbox: Undo puts it back here, unchanged, and the button in ${chat} stays used. Send now skips the wait.`, "info")
      : chat && d.status === "rejected" ? alert(`Rejected from ${chat}.`, `You rejected it in ${chat}${d.remote?.decided_by === "reply" ? " by a reply" : " with the button"}; the message there says so. A reason you gave is the Outcome below.`, "ok")
      : chat && ["sent", "approved", "drafted"].includes(d.status) ? alert(`Approved from ${chat}.`, `You pressed Approve in ${chat}${d.status === "approved" ? "; it is being sent now" : ""}. The Decision card below says what came of it.`, "ok") : "";
    const inboxOnly = pending && d.remote?.inbox_only ? alert(`Inbox only: ${d.remote.inbox_only}`, "No chat or notification offers buttons for this draft; decide it here. The decision is recorded as made in the Inbox.", "info") : "";
    const pageStatus = page ? pg.status(d, left) : [];
    const status = chatNote ? chatNote : pageStatus.length ? html`${pageStatus}` : cdBanner(d, left, seenSt.held?.id === d.id ? seenSt.held : null) || (d.status === "sending" && d.outcome === "Autopilot: it sends once its undo window is over."
      ? alert(html`Autopilot: sends in <span id="send-left">${left()}</span> s.`, html`It goes on its own because ${d.action_name || d.action} is on autopilot for ${d.automation_id} and this draft is inside what it may send. <b>Undo</b> puts it back here unchanged and switches autopilot off for this action; so does rejecting it. Send now skips the wait.`, "info")
      : pending && /^Waiting for you: (outside what autopilot|autopilot was switched back)/.test(d.outcome || "") ? alert(String(d.outcome).replace(/^./, (c) => c.toUpperCase()), "Autopilot sends only what its contract allows, and only while the model, skills and guidelines are what the record was made under. Decide this one as you would any draft; it changes nothing about autopilot.", "warn")
      : d.status === "sending"
      ? alert(html`Sending in <span id="send-left">${left()}</span> s.`, html`Undo puts it back in the Inbox unchanged; Send now skips the wait. Then ${d.via} replies in the thread through Claude Code, with only the tools to find the thread and send.`, "info")
      : d.status === "approved" && agent ? alert("Sending now.", html`The countdown stopped; Claude Code is delivering it through ${d.via}. Undo is no longer possible. This updates when it is done.`, "info")
      : d.status === "sent" && d.outcome === "Sent by hand." ? alert("Sent by hand.", "You sent it yourself after Hangar could not; its action item is closed.", "ok")
      : d.status === "drafted" ? alert(`Draft created in ${d.via}.`, html`${ticks(d.outcome || "")} It is ready for you to send from ${d.via}.`, "ok")
        : d.status === "sent" && agent && d.changed?.length ? alert(`Sent through ${d.via}, but ${d.via} changed the text.`, html`Hangar read the sent message back: it is not exactly what you approved.<div class="mono changes">${d.changed.map((c) => html`<div>− ${c.approved}</div><div>+ ${c.sent}</div>`)}</div>A recommended action item asks whether to send a correction. ${ticks(d.outcome || "")}`, "warn")
        : d.status === "sent" && agent ? alert(`Sent through ${d.via}.`, ticks(d.outcome || ""), "ok")
          : d.refused && /^Refused by the action's contract/.test(d.outcome || "") ? alert("Refused by the action's contract.", html`${ticks(String(d.outcome || "").replace(/^Refused by the action's contract: /, "It broke: "))} It never waited for you. If the rule is wrong, change the contract in <span class="mono">actions.yaml</span>; the automation's next run proposes again.`, "bad")
          : d.refused ? alert("Refused by Hangar.", html`${ticks(String(d.outcome || "").replace(/^Refused: /, "").replace(/^./, (c) => c.toUpperCase()))} It never waited for you; the automation's next run proposes again.`, "bad")
          : d.status === "failed" ? alert("The action failed.", html`${ticks(String(d.outcome || "").replace(/([^.!?])$/, "$1."))} ${d.nothing_sent ? "Back to Inbox puts the draft back to try again; I sent it myself records a reply you sent by hand." : "A required action item was added to fix it."}`, "bad")
            : d.status === "superseded" ? supersededNote(d) : d.rationale ? alert("Why:", d.rationale) : "");
    detail.innerHTML = v(html`
      ${dhead(html`${pill(d.refused ? "refused" : label(d.status), d.refused ? "bad" : STATUS_TONE[d.status])}${d.shadow ? pill("shadow", "info") : ""}<span class="muted">${d.action_name || d.action} · ${how}</span>`, actions, { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(d.subject || d.action_name || d.action, [lnk(d.run_title || "the run", `#/runs/${d.run_id}`), lnk(d.automation_id, `#/automations/${d.automation_id}`), html`proposed ${ago(d.created_at, " ago")}`, ...whereLine(d)])}
      ${isNever(d) ? neverNote(d) : ""}
      ${d.shadow && d.status === "pending" ? alert("Shadow: it would have gone on its own.", html`Its action's policy is <b>auto</b>, but ${d.automation_id} is in shadow mode until you have approved its drafts as written on enough runs. Approve it unchanged to count this run; edit or reject it and this run does not count.`, "info") : ""}
      ${d.flagged ? alert("From a case flagged for possible prompt injection.", html`${/^Held for you/.test(d.outcome || "") ? "Its action's policy is auto, but Hangar held it: " : ""}the run that wrote it ${lnk("tripped a check", `#/runs/${d.run_id}`)} after reading outside text. Read every word and where it goes before sending; the run may have been steered.`, "bad") : ""}
      ${inboxOnly}
      ${status}
      ${cdCard(d)}
      ${page ? html`<div id="page-body">${pg.bodyCard(d)}</div>` : card({ title: pending ? "Text (edit before approving)" : "Text", right: html`${pending ? html`<span class="muted edited-tag" hidden>Edited · kept while this page updates</span>` : ""}${btn("Copy", { icon: "copy", cls: "sm", data: { copy: d.body } })}`, body: pending
        ? html`<div class="pad"><div class="form one" style="padding:0">${d.target != null && !d.delivery?.message_id && !d.delivery?.to?.length ? html`<div class="field"><label>Target</label>${input(d.target || "", { name: "target" })}</div>` : ""}${d.subject != null ? html`<div class="field"><label>Subject</label>${input(d.subject || "", { name: "subject" })}</div>` : ""}<textarea class="draft-body" name="body">${d.body}</textarea></div></div>`
        : html`<div class="draft-text">${d.body}</div>` })}
      ${page ? pg.whereCard(d) : agent ? deliveryCard(d) : ""}
      ${d.contract?.length ? contractCard(d) : ""}
      ${card({ title: "Decision", body: grid(3, [kv("Policy", isNever(d) ? neverPolicy(d) : d.shadow ? html`auto <span class="muted">· shadow: waits for you</span>` : label(d.policy)), kv("Decided", d.decided_at ? ago(d.decided_at, " ago") : "—", d.decided_at ? html`from ${CHATS[d.remote?.decided_via] || "the Inbox"}${d.remote?.decided_by === "reply" ? " · by a reply" : ""}` : ""), kv("Outcome", d.outcome || "—")]) })}`);
    if (pending) {
      detail.querySelector("[data-approve]")?.addEventListener("click", () => approve(d));
      detail.querySelector("[data-reject]").onclick = () => reject(d);
      detail.querySelector("[data-mkdraft]")?.addEventListener("click", () => approve(d, "draft"));
      detail.querySelector("[data-stop]")?.addEventListener("click", () => stopCountdown(d));
    }
    if (page) pg.bind(detail, d, { check: () => pageDo(d, "page-check", "Read again"), undo: () => pageDo(d, "page-undo", "Undone") });
    // Send unless you stop it (#75): opening the draft where its countdown and Stop are on the page is what starts it.
    seenDo({ type: "render", id: d.id, wants: wantsPing(d) });
    if (pending && d.countdown?.state === "running") {
      let gap = 0;
      let lastPoll = 0;
      countdown = setInterval(async () => {
        const el = detail.querySelector("#cd-left");
        if (!el) { clearInterval(countdown); return; }
        const s = cdLeft(d.countdown);
        el.textContent = cdWords(s);
        const bar = detail.querySelector("#cd-bar");
        if (bar) bar.style.width = `${Math.min(100, Math.round(100 * (1 - s / d.countdown.delay_secs)))}%`;
        // At zero it is being sent: ask again at most every 5 seconds (backing off), and redraw only what changed.
        if (s > 0 || Date.now() - lastPoll < gap) return;
        lastPoll = Date.now();
        gap = nextPoll(gap);
        try {
          await refresh();
          if (!mounted) return;
          const now = drafts.find((x) => x.id === d.id);
          // Only what changes what the page says: the time left moves on every poll and is no reason to redraw.
          const snap = (x) => JSON.stringify([x?.status, x?.countdown?.state, x?.countdown?.sends_at, x?.countdown?.paused_until]);
          if (shown?.id === d.id && snap(now) !== snap(d)) { clearInterval(countdown); await refreshDetail(showDetail); }
        } catch { /* it asks again later */ }
      }, 1000);
    }
    detail.querySelector("[data-reopen]")?.addEventListener("click", () => reopen(d));
    detail.querySelector("[data-byhand]")?.addEventListener("click", () => byHand(d));
    if (d.status === "sending") {
      detail.querySelector("[data-undo]").onclick = () => undo(d);
      detail.querySelector("[data-sendnow]").onclick = () => sendNow(d);
      countdown = setInterval(() => {
        const el = detail.querySelector("#send-left");
        if (!el) { clearInterval(countdown); return; }
        // The window is over: no more Undo or Send now; the live update follows.
        if (left() <= 0) { clearInterval(countdown); renderDetail({ ...d, status: "approved" }); return; }
        el.textContent = String(left());
      }, 500);
    }
  }

  // ---- a batch of similar drafts (#45) ------------------------------------------------------
  // What is decided is what is on screen: the view draws a frozen snapshot of the group (each draft with the
  // hash of the text drawn), and a, r and x act on that snapshot only. A live refresh can mark it stale, never
  // change it; "Reload" is how new or changed drafts get in, and the owner reads them first.

  /** A group is open on its list of drafts (not on a result). */
  const batchOpen = () => !!shown?.group && shown.id === p.id && !batch.result && !!batch.snapshot;
  const freshBatch = (key) => ({ key, snapshot: null, out: new Set(), stale: { added: [], changed: [], gone: [] }, cursor: 0, result: null, vanished: false });

  /** After each refresh: freeze the group the first time it is seen; afterwards only note how the live group differs. */
  function syncBatch() {
    if (batch.key !== p.id) batch = freshBatch(p.id);
    const g = groups.find((x) => x.key === batch.key);
    if (!batch.snapshot) {
      if (g) batch.snapshot = freeze(g);
      return;
    }
    batch.stale = staleness(batch.snapshot, g);
    batch.vanished = !g;
  }

  /** Take the live group as the new snapshot: take-outs are kept, drafts new to the group start taken out (see `reload`). */
  function reloadBatch() {
    const g = groups.find((x) => x.key === batch.key);
    const r = reload(batch.snapshot, batch.out, g);
    if (!r) {
      batch.vanished = true;
      renderGroup(batch.key);
      return;
    }
    batch.snapshot = r.snapshot;
    batch.out = r.out;
    batch.vanished = false;
    batch.stale = { added: [], changed: [], gone: [] };
    batch.cursor = 0;
    renderGroup(batch.key);
  }

  /** The draft's whole text, where it goes and why: everything a decision rests on, in one card. */
  function batchItem(d, i, n) {
    const changed = batch.stale.changed.includes(d.id) || batch.stale.gone.includes(d.id);
    const out = batch.out.has(d.id) || changed;
    // The same list a batch checks (`reaches` on the draft): to and cc as they will go.
    const page = pg.isPage(d);
    const goes = page ? pg.goesTo(d) : d.reaches?.length ? d.reaches.join(", ") : "nobody Hangar can name";
    return card({
      cls: `batch-item${i === batch.cursor ? " kb" : ""}${out ? " out" : ""}${changed ? " changed" : ""}`,
      title: html`${i + 1} of ${n} · ${d.subject || d.action_name || d.action}`,
      right: html`${out ? pill(changed ? "changed since: not in this batch" : "taken out", changed ? "warn" : "") : ""}${lnk("Open alone", `#/inbox/${d.id}`)}${changed ? "" : btn(out ? "Put back" : "Take out", { cls: "sm", icon: out ? "plus" : "x", data: { take: String(i) }, kbd: "x" })}`,
      body: html`<div class="to"><span>goes to <b>${goes}</b></span>${d.delivery?.resolved ? html`<span>replies to ${d.delivery.resolved.sender}'s message</span>` : ""}<span>action <b>${d.action_name || d.action}</b></span></div>${page ? pg.batchBody(d) : html`<div class="draft-text">${d.body}</div>`}${d.rationale ? html`<div class="why">Why: ${d.rationale}</div>` : ""}`,
    });
  }

  /** What each decided draft is doing now: the list says whether it is still in its window, undone, or gone out. */
  function resultCard(res) {
    const live = (id) => drafts.find((d) => d.id === id);
    const title = (id) => res.snapshot.drafts.find((d) => d.id === id)?.subject || id;
    const left = () => Math.max(0, Math.round((new Date(res.send_at) - Date.now()) / 1000));
    const rows = res.decided.map((d) => {
      const now = live(d.id);
      const state = now?.status === "sending" ? pill("sending", "info") : now?.status === "pending" ? pill("undone: back in the Inbox") : d.status === "failed" ? pill("failed", "bad") : d.status === "rejected" ? pill("rejected") : pill(d.status === "sent" ? "sent" : d.status, d.status === "sent" ? "ok" : "info");
      const what = now?.status === "sending" ? html`<span class="muted">sends ${now.send_at ? html`in <span class="send-left" data-at="${now.send_at}">${Math.max(0, Math.round((new Date(now.send_at) - Date.now()) / 1000))}</span> s` : "soon"}</span>` : d.status === "failed" ? html`<span class="bad">${d.outcome || "failed"}</span>` : html`<span class="muted">${d.outcome || ""}</span>`;
      return [html`<a href="${hashFor(`#/inbox/${d.id}`, p.query)}">${title(d.id)}</a>`, state, what, now?.status === "sending" ? btn("Undo", { cls: "sm", icon: "x", data: { bundo: d.id } }) : ""];
    });
    const sending = res.decided.filter((d) => live(d.id)?.status === "sending").length;
    const failed = res.decided.filter((d) => d.status === "failed").length;
    const headline = `${res.decided.length} decided${sending ? `, ${sending} sending, the last in ${left()} s` : ""}${res.skipped.length ? `, ${res.skipped.length} skipped` : ""}${failed ? `, ${failed} failed` : ""}.`;
    return html`${alert(headline, sending ? "Each has its full undo window. Undo puts one back in the Inbox, unchanged, without touching the others." : res.skipped.length ? "The skipped drafts were not sent; each is still waiting for you." : "", res.skipped.length || failed ? "warn" : "ok")}
      ${res.decided.length ? card({ icon: "send", title: "Decided", tag: res.decided.length, body: tbl(["Draft", "Now", "", ""], rows) }) : ""}
      ${res.skipped.length ? card({ icon: "alert", title: "Skipped, nothing sent", tag: res.skipped.length, body: tbl(["Draft", "Why"], res.skipped.map((s) => [html`<a href="${hashFor(`#/inbox/${s.id}`, p.query)}">${title(s.id)}</a>`, s.why])) }) : ""}`;
  }

  function renderGroup(want) {
    const g = batch.key === want ? batch.snapshot : null;
    if (!g) {
      shown = null;
      setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, "Batch"]);
      detail.innerHTML = v(empty("Nothing waits here any more.", "These drafts were decided, or they no longer belong together: each one that still waits is in the Inbox on its own.", { icon: "check" }));
      return;
    }
    const title = `${g.drafts.length} ${g.action_name || g.action} drafts from ${g.automation_id}`;
    shown = { id: g.key, group: true };
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, title]);
    clearInterval(countdown);
    const res = batch.result;
    const taking = batch.vanished ? 0 : members(g, batch.out, batch.stale).length;
    const top = detail.scrollTop;
    setKeys(!res);
    const st = batch.stale;
    const staleNote = !res && batch.vanished
      ? alert("These drafts are no longer a group.", html`Decide them one by one in the Inbox. ${lnk("Back to the Inbox", hashFor("#/inbox", p.query))}`, "warn")
      : !res && isStale(st)
      ? alert("This batch changed while you were reading it.", html`${[st.added.length ? `${st.added.length} new draft${st.added.length === 1 ? "" : "s"} joined` : "", st.changed.length ? `${st.changed.length} changed` : "", st.gone.length ? `${st.gone.length} left` : ""].filter(Boolean).join(", ")}. What you approve is only what is shown below, minus anything changed or taken out. ${btn("Reload", { cls: "sm", icon: "refresh", data: { breload: "1" } })}`, "warn")
      : "";
    detail.innerHTML = v(html`
      ${dhead(html`${pill("batch", "info")}<span class="muted">${g.drafts.length} drafts from ${g.automation_id} · every one inside its contract</span>`,
        res ? "" : html`${btn(`Reject ${taking}`, { icon: "x", data: { breject: "1" }, kbd: "r", disabled: !taking })}${btn(`Approve ${taking}`, { kind: "primary", icon: "send", data: { bapprove: "1" }, kbd: "a", disabled: !taking })}`,
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(title, [lnk(g.automation_id, `#/automations/${g.automation_id}`), g.action_name || g.action])}
      ${staleNote}
      ${res ? resultCard(res) : alert("Read each one: nothing is sent until you approve.", html`<b>x</b> takes a draft out; it stays in the Inbox, unchanged. Each of the rest still goes through its own checks, one by one, as if you had opened it. A draft that changed since you opened this list is left out and says so; one decided somewhere else is skipped and says so. After approving, each draft has its own full undo window, and each can be undone on its own.`, "info")}
      ${res ? "" : html`<div class="batch">${g.drafts.map((d, i) => batchItem(d, i, g.drafts.length))}</div>`}`);
    detail.scrollTop = top;
    detail.querySelector("[data-bapprove]")?.addEventListener("click", () => batchApprove());
    detail.querySelector("[data-breject]")?.addEventListener("click", () => batchReject());
    detail.querySelector("[data-breload]")?.addEventListener("click", reloadBatch);
    detail.querySelectorAll("[data-take]").forEach((b) => b.addEventListener("click", () => { batch.cursor = Number(b.dataset.take); takeOut(batch.cursor); }));
    detail.querySelectorAll("[data-bundo]").forEach((b) => b.addEventListener("click", async () => {
      try {
        await post(`/drafts/${b.dataset.bundo}/undo`);
        toast("Undone: nothing was sent; it is back in the Inbox", "ok");
      } catch (e) { toast(e.message, "bad"); }
      await refresh();
      await showDetail();
    }));
    if (res && drafts.some((d) => res.decided.some((x) => x.id === d.id) && d.status === "sending")) {
      countdown = setInterval(() => {
        const els = detail.querySelectorAll(".send-left");
        if (!els.length) { clearInterval(countdown); return; }
        els.forEach((el) => (el.textContent = String(Math.max(0, Math.round((new Date(el.dataset.at) - Date.now()) / 1000)))));
      }, 500);
    }
  }

  function moveBatch(by) {
    const g = batch.snapshot;
    if (!g) return;
    batch.cursor = Math.max(0, Math.min(g.drafts.length - 1, batch.cursor + by));
    detail.querySelectorAll(".batch-item").forEach((el, i) => el.classList.toggle("kb", i === batch.cursor));
    detail.querySelectorAll(".batch-item")[batch.cursor]?.scrollIntoView({ block: "nearest" });
  }

  /** Take the draft at `i` of the snapshot out of the batch, or put it back. A changed one cannot be put back: Reload. */
  function takeOut(i) {
    const d = batch.snapshot?.drafts[i];
    if (!d || batch.stale.changed.includes(d.id) || batch.stale.gone.includes(d.id)) return;
    if (batch.out.has(d.id)) batch.out.delete(d.id);
    else batch.out.add(d.id);
    renderGroup(batch.key);
    detail.querySelectorAll(".batch-item")[batch.cursor]?.scrollIntoView({ block: "nearest" });
  }

  /** Decide the drafts as shown: the snapshot minus what was taken out, each with the hash of the text that was drawn. */
  async function batchDecide(verb, reason) {
    const snapshot = batch.snapshot;
    const body = request(snapshot, batch.out, batch.stale, verb, reason);
    if (!body.drafts.length || batch.vanished || batch.result || !deciding.begin()) return;
    const key = batch.key;
    // The batch this decision was made in: the owner may open another one while the request is out,
    // and its answer belongs to this one only.
    const mine = batch;
    try {
      const res = await post("/drafts/batch", body);
      noteBatch(res.decided.map((d) => d.id));
      if (batch === mine) batch.result = keepResult(batch.result, { ...res, snapshot, key }, key);
      const said = `${res.decided.length} ${verb === "approve" ? "approved" : "rejected"}${res.skipped.length ? `, ${res.skipped.length} skipped` : ""}`;
      toast(said, res.skipped.length ? "info" : "ok");
    } catch (e) {
      toast(e.message, "bad");
    } finally {
      deciding.end();
    }
    await refresh();
    await showDetail();
  }

  function batchApprove() {
    if (!batchOpen()) return toast("Open the batch first: the pane shows something else", "info");
    return batchDecide("approve");
  }

  async function batchReject() {
    if (!batchOpen()) return toast("Open the batch first: the pane shows something else", "info");
    const n = members(batch.snapshot, batch.out, batch.stale).length;
    if (!n) return undefined;
    const r = await dialog(`Reject ${n === 1 ? "this draft" : `these ${n} drafts`}?`, html`<div>Each is rejected on its own, as shown; the automation is not told, and the rejections are recorded. Your reason is kept with each.</div>${input("", { name: "reason", ph: "Why (optional)" })}`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn(`Reject ${n}`, { kind: "primary", data: { act: "yes" } })}`, { icon: "x" });
    if (!r || r.act !== "yes") return undefined;
    return batchDecide("reject", r.values.reason);
  }

  /** The open item's snooze, when it can be snoozed: a Snooze… button beside its own, and the note when it came back (#50). */
  function snoozable() {
    const id = p.id;
    if (!id || showing() !== "pending") return null;
    const need = needs.find((n) => n.key === id);
    if (need) return { kind: "need", id, critical: need.critical, held: need.kind === "held" || need.critical, deadline: "" };
    if (suggestions.some((x) => x.id === id && x.status === "pending")) return { kind: "suggestion", id };
    const d = drafts.find((x) => x.id === id && x.status === "pending");
    return d ? { kind: "draft", id, deadline: d.snooze_limit ? when(d.snooze_limit) : "" } : null;
  }
  const decorateSnooze = () => {
    const sn = snoozable();
    if (!sn) return;
    const bar = detail.querySelector(".dhead");
    if (bar && !bar.querySelector("[data-snooze]")) {
      const right = bar.querySelector(".r") || bar.appendChild(Object.assign(document.createElement("span"), { className: "r" }));
      right.insertAdjacentHTML("afterbegin", v(btn("Snooze…", { cls: "sm", icon: "clock", data: { snooze: "1" }, title: "Snooze (z)" })));
      right.querySelector("[data-snooze]").onclick = () => snoozeOpen();
    }
    const back = snoozed.find((x) => x.key === keyOf(sn.kind, sn.id) && x.returned);
    if (back && !detail.querySelector(".snz-back-note")) {
      const head = detail.querySelector(".dhead");
      head?.insertAdjacentHTML("afterend", `<div class="snz-back-note">${v(backNote(back))}</div>`);
    }
  };
  async function snoozeOpen() {
    const sn = snoozable();
    if (!sn) return toast("Nothing here can be snoozed", "info");
    if (await snoozeRow(sn)) { await refresh(); await showDetail(); next(sn.id); }
    return undefined;
  }

  async function showDetail() {
    if (!mounted) return;
    await showDetailInner();
    decorateSnooze();
  }

  async function showDetailInner() {
    selectPane(!!p.id);
    if (!p.id) return renderDetail(null);
    const want = p.id;
    // A snoozed row is not in any list: say so, rather than looking it up as something that is gone (#50).
    const away = snoozed.find((x) => x.id === want && !x.returned);
    if (away) {
      detail.innerHTML = v(empty("Snoozed", `${chatName(away.via) ? `Snoozed from ${chatName(away.via)} by a reply. ` : ""}Away until ${when(away.until)}; it comes back by itself.`, { icon: "clock", btns: btn("Bring back now", { cls: "sm", data: { unsnooze: `${away.kind}/${away.id}` } }) }));
      wireSnoozed(detail, async () => { await refresh(); await showDetail(); });
      return;
    }
    const stale = () => p.id !== want; // another item was opened meanwhile (#40 WEB-F08)
    setKeys(false);
    if (/^group:/.test(p.id)) return renderGroup(want);
    const need = needs.find((n) => n.key === p.id);
    if (need) return renderNeed(need);
    if (NEED_KEY.test(p.id)) {
      // Its cause is gone: nothing to look up elsewhere.
      detail.innerHTML = v(empty("Nothing waits here any more.", "Whatever it was has been fixed or has gone.", { icon: "check" }));
      return;
    }
    const listed = proposals.find((x) => x.id === p.id);
    if (listed) return renderProposal(listed);
    if (suggestions.some((x) => x.id === p.id)) {
      const x = await load(detail, () => api(`/suggestions/${want}`), { skel: skelDetail(2), what: "this suggestion" });
      return x && !stale() ? renderSuggestion(x) : undefined;
    }
    const listedDraft = drafts.find((x) => x.id === p.id);
    if (listedDraft) return renderDetail(listedDraft);
    // Not in the lists the page holds: a proposal or suggestion no longer waiting (accepted, rejected, changed, kept as is,
    // stale), or a draft older than the newest 1000 (read by id; the by-id read comes last so nothing 404s for the others).
    const found = await load(detail, () => findDecided(want, { proposals: () => api("/proposals"), suggestions: () => api(`/suggestions?status=${SUGGESTION_STATUSES}`), draft: draftById }), { skel: skelDetail(2), what: "this item" });
    if (stale()) return undefined;
    if (found?.kind === "proposal") return renderProposal(found.item);
    if (found?.kind === "suggestion") return renderSuggestion(found.item);
    return renderDetail(found?.item ?? null);
  }

  const current = () => {
    const id = document.querySelector("#view .list .row.kb")?.dataset.id || p.id;
    return groups.find((x) => x.id === id) || proposals.find((x) => x.id === id) || suggestions.find((x) => x.id === id) || drafts.find((d) => d.id === id) || (shown?.id === id ? shown : undefined);
  };
  /** The item a shortcut acts on: the open one. A different highlighted row
   *  is opened first, never acted on unseen; the same key again acts on it
   *  (#40 WEB-F01). */
  const acting = (key, verb) => {
    const row = document.querySelector("#view .list .row.kb");
    if (row?.dataset.id && row.dataset.id !== p.id) {
      const name = (row.querySelector("a")?.textContent || "it").trim();
      location.hash = hashFor(`#/inbox/${row.dataset.id}`, p.query);
      toast(`Opened: ${name} · press ${key} again to ${verb} it`, "info");
      return undefined;
    }
    // What is on screen, never the live list: a refresh may have changed the item since it was drawn, and a
    // decision must name what the owner was shown (#62). Just after a redraw for a change, no key decides.
    if (keyGuard.quiet() || shown?.id !== p.id) return undefined;
    return shown.group ? current() : shown;
  };
  const isGroup = (x) => x && Array.isArray(x.drafts) && /^group:/.test(x.id || "");
  const isProposal = (x) => x && "rule" in x;
  const isSuggestion = (x) => x && "to_words" in x;
  const decideSetting = async (x, how) => { if (x.status === "pending" && await how(x)) next(x.id); };
  const stopKeys = pageKeys({
    z: () => { if (acting("z", "snooze")) snoozeOpen(); },
    a: (e) => { if (e?.repeat) return; const d = acting("a", "approve"); if (isGroup(d)) { batchApprove(); return; } if (isSuggestion(d)) { decideSetting(d, changeSetting); return; } if (isProposal(d)) { if (d.status === "pending") accept(d); return; } if (d && d.status === "pending" && d.can_send && !d.never && !stillChecking(d) && !pg.sendOff(d)) approve(d); },
    e: () => { const d = acting("e", "edit"); if (isProposal(d) && d.status === "pending") { renderProposal(d, { editing: true }); detail.querySelector('input[name="rule"]')?.focus(); } },
    d: () => { const d = acting("d", "draft"); if (d && d.status === "pending" && d.can_draft && !d.never && !stillChecking(d)) approve(d, "draft"); },
    u: () => { const d = acting("u", "undo"); if (d && d.status === "sending") undo(d); },
    s: () => { const d = acting("s", "stop the countdown"); if (d && d.status === "pending" && d.countdown?.stoppable) stopCountdown(d); },
    n: () => { const d = acting("n", "send"); if (d && d.status === "sending") sendNow(d); },
    b: () => { const d = acting("b", "reopen"); if (d && d.status === "failed" && d.nothing_sent) reopen(d); },
    // In an open batch j/k move between its drafts and x takes one out; elsewhere they are the list's (false passes the key on).
    j: () => (batchOpen() ? moveBatch(1) : false),
    k: () => (batchOpen() ? moveBatch(-1) : false),
    x: () => (batchOpen() ? takeOut(batch.cursor) : false),
    h: () => { const d = acting("h", "mark as sent by hand"); if (d && d.status === "failed" && d.nothing_sent) byHand(d); },
    r: (e) => { if (e?.repeat) return; const d = acting("r", "reject"); if (isGroup(d)) { batchReject(); return; } if (isSuggestion(d)) { decideSetting(d, keepSetting); return; } if (isProposal(d)) { if (d.status === "pending") rejectProposal(d); return; } if (d && d.status === "pending") reject(d); },
  });

  rowsEl.innerHTML = v(skelRows(4));
  await load(rowsEl, refresh, { what: "the inbox" });
  await showDetail();
  // Needs (#28) leave when their cause does: a trip or its release
  // (automation), a reload, a health check, an alert channel.
  // A draft being edited is never redrawn from the stored text, whatever has
  // focus (#40 WEB-F03); the redraw waits until the edit is over.
  const refreshDetail = heldWhileEditing(detail);
  detail.addEventListener("input", () => {
    const tag = detail.querySelector(".edited-tag");
    if (tag) tag.hidden = !hasEdits(detail);
  });
  /** The text fields of the pane as it holds them: what each was drawn with and what it holds now. */
  const fieldsOf = () => [...detail.querySelectorAll('textarea[name], input[name]:not([type="checkbox"]):not([type="radio"]):not([type="hidden"])')];
  /** Put `value` in the field `name`; whether the field is there. */
  const setField = (name, value) => {
    const f = detail.querySelector(`[name="${CSS.escape(name)}"]`);
    if (!f) return false;
    if (f.value !== value) { f.value = value; f.dispatchEvent(new Event("input", { bubbles: true })); }
    return true;
  };

  /**
   * The one way an item that changed under the pane is drawn again (#62), whether a live update found it behind
   * or the server refused a decision on it: the item is read as it is now and drawn through `showDetail` (so the
   * pane is exactly what a fresh open shows), what the owner typed is put back (only what they typed: a field
   * they never touched takes the new value) with the caret where it was, and they are told what changed and what
   * was kept or not. Nothing was decided. Focus stays in the field they were typing in; only when that field is
   * gone does it go to the pane. Either way the decision keys are quiet for a moment (`key-guard.js`), so a
   * keystroke meant for a text field cannot decide the item.
   */
  let redrawing = null;
  const redrawChanged = () => (redrawing ??= (async () => {
    const active = document.activeElement;
    const at = active && detail.contains(active) && active.name ? { name: active.name, start: active.selectionStart, end: active.selectionEnd } : null;
    keyGuard.arm();
    const before = fieldsOf().map((f) => ({ name: f.name, drawn: f.defaultValue, value: f.value }));
    await refresh();
    await showDetail();
    const fresh = Object.fromEntries(fieldsOf().map((f) => [f.name, f.defaultValue]));
    const { values, changed } = mergeEdits(before, fresh);
    // A rule being edited is drawn in its editing state before its text goes back.
    if ("rule" in values && !detail.querySelector('input[name="rule"]')) { detail.querySelector("[data-pedit]")?.click(); decorateSnooze(); }
    const { restored, lost } = putBack(values, setField);
    toast(changedNotice(changed, restored.length > 0, lost), "info");
    const f = at && detail.querySelector(`[name="${CSS.escape(at.name)}"]`);
    if (f) {
      f.focus({ preventScroll: true });
      const c = caret(at, f.value.length);
      try { f.setSelectionRange(c[0], c[1]); } catch { /* not a text field */ }
    } else {
      detail.tabIndex = -1;
      detail.focus({ preventScroll: true });
    }
    keyGuard.arm();
  })().finally(() => { redrawing = null; }));
  /** A pane being edited is not redrawn from the stored text (#40 WEB-F03), so what it shows can fall behind the item. */
  const behindWhileEditing = () => {
    if (!shown || shown.group || !hasEdits(detail)) return false;
    const live = isProposal(shown) ? proposals.find((x) => x.id === shown.id) : drafts.find((x) => x.id === shown.id);
    // An item that is no longer pending was decided (maybe by this very press): drawn normally, not as a change.
    return !!live && live.status === "pending" && live.seen !== shown.seen;
  };
  // Every decision call goes through `api`, which says so when the server refused one as changed since it was drawn.
  const stopChanged = whenChanged(() => redrawChanged());
  const live = async () => {
    await refresh();
    if (behindWhileEditing()) { await redrawChanged(); return; }
    await refreshDetail(showDetail);
  };
  // While any decision is outstanding the page's own update (the server's event for that very decision can arrive before
  // its answer) waits: it runs once the answer is in, so a press that succeeds is never reported as a change.
  let deferred = false;
  let cancelDeferred = () => {};
  let deferredTimer = null;
  const stop = onChange(["draft", "proposal", "eval", "suggestion", "health", "registry", "alert", "automation", "snooze"], async () => {
    if (!mounted) return undefined;
    if (!writesOutstanding()) return live();
    if (!deferred) {
      deferred = true;
      cancelDeferred = afterWrites(() => { deferredTimer = setTimeout(() => { deferred = false; if (mounted) live(); }, 0); });
    }
    return undefined;
  });
  return {
    async update(next) {
      p = next;
      if (p.id !== batch.key) batch = freshBatch(p.id);
      await refresh();
      await showDetail();
    },
    teardown() {
      // Nothing queued may run on whatever page the owner went to next.
      mounted = false;
      cancelDeferred();
      clearTimeout(deferredTimer);
      seenDo({ type: "teardown" });
      document.removeEventListener("visibilitychange", onVisible);
      shown = null;
      stop(); stopChanged(); stopKeys(); clearInterval(countdown);
    },
  };
}
