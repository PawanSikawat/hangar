// Small shared helpers.

/** How long ago an RFC 3339 instant was, compactly: `12s`, `14m`, `3h`, `2d`, `5w`. */
export function fmtAge(iso, now = Date.now()) {
  const t = Date.parse(iso);
  if (!Number.isFinite(t)) return "";
  const s = Math.max(0, Math.round((now - t) / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h`;
  if (s < 86400 * 14) return `${Math.floor(s / 86400)}d`;
  return `${Math.floor(s / (86400 * 7))}w`;
}

/** How far ahead a future instant is: `in 40s`, `in 12m`, `in 3h`, `in 6d 21h`. */
export function fmtIn(iso, now = Date.now()) {
  const t = Date.parse(iso);
  if (!Number.isFinite(t)) return "";
  const s = Math.max(0, Math.round((t - now) / 1000));
  if (s < 60) return `in ${s}s`;
  if (s < 3600) return `in ${Math.floor(s / 60)}m`;
  if (s < 86400) return `in ${Math.floor(s / 3600)}h ${String(Math.floor((s % 3600) / 60)).padStart(2, "0")}m`;
  return `in ${Math.floor(s / 86400)}d ${Math.floor((s % 86400) / 3600)}h`;
}

/** An instant in local time: `2026-12-15 14:05`. */
export function formatTs(iso) {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  const p = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

/** A duration between two instants: `42s`, `3m 05s`, `1h 12m`. */
export function fmtDuration(fromIso, toIso) {
  const a = Date.parse(fromIso);
  const b = toIso ? Date.parse(toIso) : Date.now();
  if (!Number.isFinite(a) || !Number.isFinite(b)) return "";
  const s = Math.max(0, Math.round((b - a) / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, "0")}s`;
  return `${Math.floor(s / 3600)}h ${String(Math.floor((s % 3600) / 60)).padStart(2, "0")}m`;
}

/** Today as `YYYY-MM-DD` in local time. */
export function today() {
  const d = new Date();
  const p = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

/** A due date relative to today: `today`, `in 3d`, `2d late`. */
export function fmtDue(day) {
  if (!day) return "";
  const ms = Date.parse(`${day}T00:00:00`) - Date.parse(`${today()}T00:00:00`);
  const d = Math.round(ms / 86400000);
  if (d === 0) return "due today";
  if (d === 1) return "due tomorrow";
  return d > 0 ? `due in ${d}d` : `${-d}d late`;
}

export const usd = (n) => (n == null ? "" : `$${Number(n).toFixed(n < 1 ? 3 : 2)}`);

export async function copyText(text) {
  await navigator.clipboard.writeText(text);
}

/** Read and write a remembered preference; storage may be unavailable. */
export const pref = {
  get(key, fallback) {
    try { return JSON.parse(localStorage.getItem(`hangar.${key}`)) ?? fallback; } catch { return fallback; }
  },
  set(key, value) {
    try { localStorage.setItem(`hangar.${key}`, JSON.stringify(value)); } catch { /* this session only */ }
  },
};
