// Away mode (#71), the page side: the "Away until…" dialog, "Back now", and the model the Settings card draws.
// The markup and the pure parts are in away.js; this file talks to the server and the page. One delegated
// handler (`wireAway`) serves every `[data-away]` button on a page, the shell's banner included, so there is one
// way to switch it on and one to end it. The Settings card holds the form itself; Today's button and "Change…"
// open the same form in a dialog. Every request names the period the form was drawn from (a hidden `episode`), and
// the server refuses one that is not the live period, so a stale form never overwrites another browser's change.

import { api, put, del } from "./api.js";
import { html, v, btn } from "./components.js";
import { dialog, toast } from "./page.js";
import { awayForm, awayBody, deadlineList, insideAway, whenText, localInput } from "./away.js";
import { desktopWords } from "./desktop.js";

/** The waiting drafts with a deadline, as the server last said (the forms mark which fall inside the period). */
let waiting = [];

/** What the card draws from `GET /away`, with times as the owner reads them; `os` is `GET /meta`'s. */
export function awayModel(view, os = "macos") {
  waiting = view.deadlines || [];
  const a = view.away;
  const on = !!view.on && !!a;
  const critical = a ? a.critical_through : true;
  return {
    on,
    episode: on ? a.episode : "",
    critical,
    critical_through: critical,
    until_when: on ? whenText(a.until) : "",
    started_when: on ? whenText(a.started_at) : "",
    held: view.held ? `${view.held} alert${view.held === 1 ? " is" : "s are"}` : "",
    error: view.error || "",
    deadlines: marked(awayBody({ until: "tomorrow" })),
    unread: view.unread || [],
    preset: "tomorrow",
    words: desktopWords(os),
  };
}

/** The deadlines, each marked when it falls before the period's end in `req` (a request body). */
function marked(req) {
  return waiting.map((d) => ({ ...d, when: whenText(d.at), inside: !req.error && insideAway([d], req.until).length > 0 }));
}

/** A form's values, by input name. */
const valuesOf = (root) => Object.fromEntries([...root.querySelectorAll("input, select")].filter((el) => el.name).map((el) => [el.name, el.type === "checkbox" ? el.checked : el.value]));

/** The deadline list of the form in `form` follows the time and the critical box the owner chose. */
function refresh(form) {
  const slot = form.querySelector(".away-deadlines");
  const req = awayBody(valuesOf(form));
  if (!slot || req.error) return;
  const wrap = document.createElement("div");
  wrap.innerHTML = v(deadlineList(marked(req), req.critical_through));
  slot.replaceWith(wrap.firstElementChild);
}

/** Check the form's values before anything is sent or closed: the request, or null with the problem said in the form's
 *  own error line, where the owner is looking. */
function problem(form) {
  const req = awayBody(valuesOf(form));
  const slot = form.querySelector("[data-away-error]");
  if (slot) slot.textContent = req.error || "";
  return req.error ? null : req;
}

/** The owner is typing again: what was said about the last attempt no longer applies. */
const clearError = (form) => { const slot = form.querySelector("[data-away-error]"); if (slot) slot.textContent = ""; };

/** Send the form's values: switch it on, or change the running period. True when it went through; "conflict" when the
 *  live period is not the one the form was drawn from (the page redraws from the server). */
async function send(values) {
  const req = awayBody(values);
  if (req.error) return false;
  try {
    const out = await put("/away", { ...req, episode: values.episode || null });
    toast(`Away until ${whenText(out.away.until)}. Hangar keeps working and holds what would interrupt you.`, "ok");
    return true;
  } catch (e) {
    return failed(e, "Not set");
  }
}

/** What a failed request says; a conflict is another change we must look at again. */
function failed(e, what) {
  if (e.status === 409) {
    toast("Away changed elsewhere: showing it as it is now.", "warn");
    return "conflict";
  }
  toast(`${what}: ${e.message}`, "bad");
  return false;
}

/** Ask when the owner is back and whether critical alerts break through, in a dialog, then send it. Change… shows the
 *  running period's own end. A time that cannot be sent keeps the dialog open with the problem in the form. */
export async function openAway({ change = false } = {}) {
  const [view, meta] = await Promise.all([api("/away"), api("/meta")]);
  const m = awayModel(view, meta.os);
  const running = change && m.on ? view.away : null;
  const form = awayForm({ preset: running ? "pick" : "tomorrow", at: running ? localInput(running.until) : "", critical: m.critical, deadlines: m.deadlines, unread: m.unread, episode: m.episode, words: m.words });
  const r = await dialog(change ? "Change when you are back" : "Away until…", form,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn(change ? "Change" : "Away until…", { kind: "primary", icon: "clock", data: { act: "yes" } })}`,
    {
      icon: "clock",
      onOpen: (el) => {
        for (const ev of ["input", "change"]) el.addEventListener(ev, () => { refresh(el); clearError(el); });
        // Capture phase, before the dialog's own handler closes it: a time that cannot be sent never closes the dialog.
        el.addEventListener("click", (e) => { if (e.target.closest('[data-act="yes"]') && !problem(el)) e.stopPropagation(); }, true);
      },
    });
  return !!r && r.act === "yes" && send(r.values);
}

/** Back now: ends the period the page showed. */
export async function endAway(episode = "") {
  // A button that does not know which period it ends was drawn from nothing: it has not looked, so it asks nothing of
  // the server and the page shows what is there.
  if (!episode) return failed({ status: 409 }, "Not ended");
  try {
    const out = await del(`/away?episode=${encodeURIComponent(episode)}`);
    const held = out.held || 0;
    toast(held ? `Welcome back. ${held} held alert${held === 1 ? "" : "s"} go out as one message on each channel.` : "Welcome back.", "ok", { href: "#/overview", label: "Open Today" });
    return true;
  } catch (e) {
    return failed(e, "Not ended");
  }
}

/** Make every `[data-away]` button under `root` work, and keep a form on the page in step; `after()` redraws once
 *  something changed. A button inside a form that is on the page sends that form; any other opens the dialog. */
export function wireAway(root, after) {
  for (const ev of ["input", "change"]) {
    root.addEventListener(ev, (e) => {
      const form = e.target.closest?.(".away-form");
      if (form && root.contains(form)) { refresh(form); clearError(form); }
    });
  }
  root.addEventListener("click", async (e) => {
    const b = e.target.closest("[data-away]");
    if (!b || !root.contains(b)) return;
    e.preventDefault();
    const act = b.dataset.away;
    const card = b.closest("#away-card");
    let done;
    if (act === "end") done = await endAway(b.dataset.episode || "");
    else if (act === "start" && card) done = problem(card) ? await send(valuesOf(card)) : false;
    else done = await openAway({ change: act === "change" });
    if (done) await after();
  });
}
