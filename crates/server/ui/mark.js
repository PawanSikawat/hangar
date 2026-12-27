// The palette's search highlight. Pure (no DOM), so a test runs it.

import { esc } from "./components.js";

/** The words typed in the box, lowercased and raw: `mark` escapes each piece it writes, so a term is never escaped here. */
export const queryTerms = (q) => q.toLowerCase().split(/\s+/).filter(Boolean);

/** The title with every match of a term marked. Matches are found in the raw
 *  title as index ranges (overlaps merged) and each piece is escaped on its
 *  own, so a term never lands inside a tag or an entity (#40 WEB-F11). */
export function mark(title, terms) {
  // Lowercased letter by letter, keeping a letter whose lowercase is longer
  // (`İ`), so every index in `low` is the same place in `title`.
  const low = Array.from(title, (c) => { const l = c.toLowerCase(); return l.length === c.length ? l : c; }).join("");
  const ranges = [];
  for (const t of terms) {
    if (!t) continue;
    const needle = t.toLowerCase();
    for (let at = low.indexOf(needle); at >= 0; at = low.indexOf(needle, at + needle.length)) ranges.push([at, at + needle.length]);
  }
  ranges.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const merged = [];
  for (const r of ranges) {
    const last = merged[merged.length - 1];
    if (last && r[0] <= last[1]) last[1] = Math.max(last[1], r[1]);
    else merged.push([...r]);
  }
  let out = "";
  let pos = 0;
  for (const [s, e] of merged) {
    out += esc(title.slice(pos, s)) + `<mark>${esc(title.slice(s, e))}</mark>`;
    pos = e;
  }
  return out + esc(title.slice(pos));
}
