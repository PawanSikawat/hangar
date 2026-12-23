// Snooze (#50): "ask me after lunch". A row action beside the row's own button (key z), never a
// second way to decide: it only leaves the row out of the Inbox's list until its time, and the
// engine says when it cut the time short (a held automation, a draft's deadline). Snoozing never
// decides, approves or lifts a hold. The pure parts are in quiet.js.

import { api, post, del } from "./api.js";
import { html, btn, alert, field, select, check, sect, row, meta, checkRing, runRing } from "./components.js";
import { dialog, toast } from "./page.js";
import { PRESETS, keyOf, when, snoozeBody, limitNote, snoozedToast } from "./quiet.js";

export { keyOf };

/** `snoozed` or, for one asked for by a short reply in a chat (#80), `snoozed from Slack`. */
const CHATS = { telegram: "Telegram", slack: "Slack" };
export const snoozedWord = (s) => (CHATS[s.via] ? `snoozed from ${CHATS[s.via]}` : "snoozed");

/** Ask how long, then snooze. Resolves true when the row was snoozed. */
export async function snoozeRow({ kind, id, critical = false, held = false, deadline = "" }) {
  const note = limitNote({ held, deadline });
  const body = html`<div class="snz">
    ${field("Bring it back", select(PRESETS, "3h", { name: "until" }), { help: "Your local time. It comes back even if Hangar is stopped meanwhile." })}
    ${field("At", html`<input type="datetime-local" name="at" aria-label="Pick a time">`, { help: "Only for “At a time I pick”." })}
    ${note ? alert(note[0], note[1], note[2]) : ""}
    ${critical ? html`<div class="quiet-opt">${check("Also silence critical alerts about this row", false, { name: "silence_critical" })}<div class="snz-note">Off unless you tick it: a critical alert about a snoozed row is still sent, so snoozing never hides what is urgent.</div></div>` : ""}
    <div class="snz-note">Snoozing changes only what this list shows and what notifies. It never decides, approves or lifts a hold.</div></div>`;
  const r = await dialog("Snooze this row", body, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Snooze", { kind: "primary", icon: "clock", data: { act: "yes" } })}`, { icon: "clock" });
  if (!r || r.act !== "yes") return false;
  const req = snoozeBody(kind, id, r.values);
  if (req.error) { toast(req.error, "bad"); return false; }
  try {
    const out = await post("/snoozes", req);
    toast(snoozedToast(out, when(out.until)), "ok");
    return true;
  } catch (e) {
    toast(`Not snoozed: ${e.message}`, "bad");
    return false;
  }
}

/** The list's own section: what is away, soonest first, and what came back with its note. */
export function snoozedBlock(rows, hrefFor) {
  if (!rows.length) return "";
  const items = rows.map((s) => {
    const sub = s.returned
      ? html`<span class="snz-back">snoozed until ${when(s.until)}, back now</span>`
      : html`<span class="info">${snoozedWord(s)}</span>`;
    const button = btn(s.returned ? "Dismiss note" : "Bring back", { cls: "sm", data: { unsnooze: `${s.kind}/${s.id}` } });
    return row(s.returned ? runRing("queued") : checkRing("warn"), html`<a href="${hrefFor(s)}">${s.title}</a>`,
      s.returned ? "now" : `until ${when(s.until)}`, meta([sub, button]), { id: s.id });
  });
  return html`${sect("Snoozed", rows.length, { id: "snoozed" })}<div class="sect-rows">${items}</div>`;
}

/** Wire the Bring back buttons in `el`; `after()` runs once something changed. */
export function wireSnoozed(el, after) {
  el.querySelectorAll("[data-unsnooze]").forEach((b) => (b.onclick = async (e) => {
    e.preventDefault();
    const [kind, ...id] = b.dataset.unsnooze.split("/");
    try { await del(`/snoozes/${kind}/${encodeURIComponent(id.join("/"))}`); } catch (err) { toast(err.message, "bad"); }
    await after();
  }));
}

/** The note on a row that was away and is back. */
export const backNote = (s) => (s && s.returned
  ? alert(`Snoozed until ${when(s.until)}, back now.`, "Nothing about it changed while it was away.", "info")
  : "");

export const loadSnoozed = () => api("/snoozes").catch(() => []);
