// The pure side of snooze and quiet hours (#50): requests, words and checks, with no DOM, so a
// test can run them (`node --test scripts/`).

export const PRESETS = [["1h", "In 1 hour"], ["3h", "In 3 hours"], ["tomorrow", "Tomorrow at 09:00"], ["monday", "Monday at 09:00"], ["pick", "At a time I pick…"]];

/** The chats a decision or a snooze can come from (#80): the stored `via` as a name; `null` for anything else (the Inbox). */
const CHAT_NAMES = { telegram: "Telegram", slack: "Slack" };
export const chatName = (via) => CHAT_NAMES[via] || null;

/** `snoozed`, or, for one asked for by a short reply in a chat, `snoozed from Slack`. */
export const snoozedWord = (s) => (chatName(s.via) ? `snoozed from ${chatName(s.via)}` : "snoozed");

/** The key the engine uses for a row. */
export const keyOf = (kind, id) => `${kind}:${id}`;

/** A moment as the owner reads it: Tue 14:10. */
export const when = (iso) => new Date(iso).toLocaleString([], { weekday: "short", hour: "2-digit", minute: "2-digit" });

/** The request body for a dialog's values: a preset, or a picked moment (local time, sent as UTC). */
export function snoozeBody(kind, id, values, now = new Date()) {
  const body = { kind, id, silence_critical: values.silence_critical === true };
  if (values.until === "pick") {
    const at = new Date(values.at || "");
    if (Number.isNaN(at.getTime())) return { error: "Pick a day and time, like 2026-12-23 14:00." };
    if (at <= now) return { error: "Pick a time in the future." };
    return { ...body, until: at.toISOString() };
  }
  return { ...body, preset: values.until || "3h" };
}

/** What the dialog says about the row's limits, in Hangar's words: [title, text, tone] or null. */
export function limitNote({ held, deadline }) {
  if (held) return ["A held automation is snoozed for at most 4 hours.", "It stays held and blocked while it is away: nothing it triggers runs, and its auto drafts still wait for you.", "warn"];
  if (deadline) return [`Not past ${deadline}.`, "The draft's deadline is when it returns at the latest.", "warn"];
  return null;
}

/** The text of the toast after a snooze: the engine's own note when it cut the time short. */
export function snoozedToast(out, at) {
  const base = `Snoozed until ${at}`;
  return out.clamped ? `${base} · ${out.clamped.replace(/\.$/, "")}` : base;
}

export const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/** "every day", "Mon to Fri", "Sat, Sun" for the days a window starts on (0 = Monday). */
export function daysText(days) {
  const d = [...new Set(days)].filter((x) => x >= 0 && x <= 6).sort((a, b) => a - b);
  if (!d.length) return "never";
  if (d.length === 7) return "every day";
  const run = d.every((x, i) => i === 0 || x === d[i - 1] + 1);
  return run && d.length > 2 ? `${DAYS[d[0]]} to ${DAYS[d[d.length - 1]]}` : d.map((x) => DAYS[x]).join(", ");
}

/** One line for a target's quiet hours: "22:00 to 07:00, every day", or "off". */
export const quietText = (q) => (q && q.days && q.days.length ? `${q.start} to ${q.end}, ${daysText(q.days)}` : "off");

/** Whether a time of day is `HH:MM` (24-hour), as the engine checks it. */
export const isTime = (t) => /^([01]\d|2[0-3]):[0-5]\d$/.test(t || "");

/** The body of PUT /alerts/quiet/:target from the dialog's values; `error` when it is not valid. */
export function quietBody(values) {
  const days = DAYS.map((_, i) => i).filter((i) => values[`day${i}`] === true);
  if (!days.length) return { days: [], start: "22:00", end: "07:00", critical_through: values.critical_through !== false };
  if (!isTime(values.start) || !isTime(values.end)) return { error: "Quiet hours look like 22:00 to 07:00 (24-hour, local)." };
  if (values.start === values.end) return { error: "Start and end must differ." };
  return { days, start: values.start, end: values.end, critical_through: values.critical_through !== false };
}

/** What a target's quiet hours hold right now, in words. */
export const heldText = (n) => (n ? `${n} held` : "nothing held");
