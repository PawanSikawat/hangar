// Fix all safe on Health (#74): every fix Hangar makes without a model and that can never widen, shown together with
// the exact combined change, and applied on one confirm. Each fix is applied on its own (a stale one, or one that
// would not load, writes nothing and is named), has its own History row, and the result offers Undo all or one by one,
// for every batch that still has something to undo. Nothing is written before Apply. The mockups are
// console/views/fixall.js on `designs`.

import { api, post } from "./api.js";
import { html, raw, btn, card, tbl, tag, pill, diff, alert, ic, lnk } from "./components.js";
import { dialog, toast, ago } from "./page.js";

const FOLD = raw('<svg class="i" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>');
const mono = (t) => html`<span class="mono">${t}</span>`;
const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;
const fold = (title, aside, body, open = false) => html`<details class="card fold"${raw(open ? " open" : "")}><summary class="h">${FOLD}<b>${title}</b><span class="muted">${aside}</span></summary>${body}</details>`;
const KIND = { definition: "Definition", level: "Connector level", reindex: "Reindex" };
/** What was checked, in a word: a definition changes wording only, a level only narrows, a reindex changes no file. */
const PROOF = { definition: "wording only", level: "narrows only", reindex: "neutral" };

/** The last undo's result, kept for this page's session: what an Undo kept (the server keeps only what is applied). */
export const memo = { notes: {}, finished: null };

/** One request at a time: a second click while one runs does nothing, and every button says so. */
let busy = false;
// A button drawn disabled on purpose (Fix all safe (0)) is never enabled again by a request ending: only what a request disabled is.
export const lock = (on) => document.querySelectorAll("[data-fixall], [data-fixall-undo], [data-fixall-undo-one], [data-fixall-hist]").forEach((b) => { if (on) b.disabled = true; else if (!b.classList.contains("dis")) b.disabled = false; });
export async function once(fn) {
  if (busy) return;
  busy = true;
  lock(true);
  try { await fn(); } finally { busy = false; lock(false); }
}

function leftOutTable(rows) {
  return tbl(["Left out", "Why it is not in", ""], rows.map((o) => [
    o.what,
    html`${o.why}${o.link ? html` ${lnk("Open", o.link)}` : ""}`,
    tag(o.tag, o.kind === "widens" ? "warn" : ""),
  ]));
}

function counts(fixes) {
  const files = new Set(fixes.filter((f) => f.file).map((f) => f.file)).size;
  const packs = fixes.filter((f) => f.kind === "reindex").length;
  const n = fixes.length;
  return [plural(n, "fix", "fixes"), files ? `in ${plural(files, "file", "files")}` : "", packs ? `${files ? "and " : "in "}${plural(packs, "index", "indexes")}` : ""].filter(Boolean).join(" ");
}

/** The Safe fixes card. `s.error` (the list could not be read) is a card of its own, never a page without it. */
export function safeCard(s) {
  if (s.error) {
    return card({ icon: "alert", title: "Safe fixes", id: "fixall-card", body: html`<div class="pad">${alert("Fix all safe could not be listed.", s.error, "bad", btn("Retry", { icon: "refresh", cls: "sm", data: { fixall: "retry" } }))}</div>` });
  }
  const n = s.fixes.length;
  if (!n && !s.left_out.length) {
    return card({ icon: "check", title: "Safe fixes", aside: "none waiting", id: "fixall-card",
      body: html`<div class="pad muted">Nothing Hangar can fix by itself right now. It looks again after each re-check.</div>`,
      note: "A fix is safe when no AI tool is asked, it can never widen what a run may do, and the file then loads." });
  }
  return card({
    icon: "check", title: "Safe fixes", tag: n, id: "fixall-card", aside: n ? counts(s.fixes) : "none that Hangar may apply together",
    right: btn(`Fix all safe (${n})`, { kind: "primary", icon: "check", disabled: !n, kbd: n ? "⇧A" : "", data: { fixall: "1" } }),
    body: html`<div class="pad stack">
      ${n ? tbl(["Fix", "Where", "Kind"], s.fixes.map((f) => [f.words, mono(f.who), tag(KIND[f.kind])])) : ""}
      ${fold("What counts as safe", "all three, or it is left out", html`<div class="pad stack">
        <div>${ic("check")} <b>No AI tool.</b> Hangar's own deterministic fixes only.</div>
        <div>${ic("check")} <b>It can never widen, and starts nothing.</b> The same list that marks a widening in Change… runs on the file before and after; anything it does not know to be harmless counts as widening, and the fix is left out. A fix that would make an automation run again that has not been running is left out too: that is Fix…'s click.</div>
        <div>${ic("check")} <b>The file then loads.</b> A fix that would break it is refused with nothing written.</div>
        <div class="muted">Never in: one-click grants, a new host, anything a model suggests, an automation's own file that does not load, a held automation, remote packs, Tighten….</div></div>`)}
      ${s.left_out.length ? fold(`Left out (${s.left_out.length})`, "each with why", leftOutTable(s.left_out), !n) : ""}
    </div>`,
    note: n ? "Fix all safe shows the exact combined change first and writes nothing until you confirm." : "Fix… on a definition problem still works one at a time.",
  });
}

function rowOf(f, batch) {
  const detail = f.state === "applied"
    ? html`${memo.notes[f.id] ? html`<div class="sub2 warn">${memo.notes[f.id]}</div>` : ""}${f.kind === "reindex" ? html`<span class="muted">nothing to undo: reindex again to go back</span>` : html`${btn("Undo", { cls: "sm", icon: "refresh", title: f.note || "", data: { "fixall-undo-one": f.id, "fixall-batch": batch } })}${f.note ? html`<div class="sub2 muted">${f.note}</div>` : ""}`}`
    : f.state === "reverted" ? "file as before" : html`${f.why || "it was refused"}`;
  const result = f.state === "applied" ? pill("applied", "ok", "check") : f.state === "reverted" ? pill("undone") : pill("not applied", "bad");
  return [f.words, mono(f.who), result, detail];
}

/** A batch's card: what went in (each with its Undo), what was refused and why, and Undo all. */
export function batchCard(b, { done = false } = {}) {
  const applied = b.fixes.filter((f) => f.state === "applied");
  const refused = b.fixes.filter((f) => f.state === "refused");
  const made = b.fixes.length - refused.length;
  const undoable = applied.filter((f) => f.kind !== "reindex");
  const title = done ? "Fix all safe undone" : refused.length ? `Fix all safe: ${made} of ${b.fixes.length} applied` : `Fix all safe: ${plural(made, "fix", "fixes")} applied`;
  return card({
    icon: refused.length ? "alert" : "check", title, aside: ago(b.at, " ago"), id: "fixall-result",
    right: undoable.length ? btn(refused.length || applied.length > undoable.length ? `Undo the ${undoable.length} applied` : "Undo all", { icon: "refresh", kind: "primary", data: { "fixall-undo": b.batch } }) : "",
    body: html`<div class="pad stack">
      ${refused.length ? alert(`${plural(refused.length, "fix was", "fixes were")} not applied.`, "A fix that is stale or would not load writes nothing. The others are in and each has its own History row.", "warn") : ""}
      ${done && !undoable.length ? alert("Every file is as it was before.", "Each undo was exact.", "ok") : ""}
      ${tbl(["Fix", "Where", "Result", "Detail"], b.fixes.map((f) => rowOf(f, b.batch)))}
    </div>`,
    note: "Undo puts each file back, exactly, and only while it is as the fix left it. A file you changed since is left alone and named.",
  });
}

/** Every open batch, newest first, or the one an Undo just finished. */
export function resultCards(s) {
  const open = s.batches || [];
  const finished = memo.finished && !open.some((b) => b.batch === memo.finished.batch) ? batchCard(memo.finished, { done: true }) : "";
  return html`${finished}${open.map((b) => batchCard(b))}`;
}

function fixBlock(f) {
  return html`<div class="stack">
    <div class="row-actions"><b>${f.words}</b>${tag(KIND[f.kind])}${mono(f.who)}${pill(PROOF[f.kind], "ok", "check")}</div>
    <div class="muted">${f.reason}</div>
    ${f.diff.length ? html`${mono(f.file)}${diff(f.diff)}` : html`<div class="sub2">No file changes: the index is rebuilt from the pack's files. Reindexing again is the way back, so there is no Undo.</div>`}
    <div class="sub2 ok">Checked: ${f.proof}${f.kind === "reindex" ? "" : "; the file then loads"}.</div>
    ${f.kind === "definition" && !f.history ? html`<div class="sub2 muted">It belongs to no one automation, so it appears in the Audit log, not in a History.</div>` : ""}</div>`;
}

/** A dialog of what was not applied, for a batch in which nothing went in (nothing is recorded for it). */
function refusedDialog(results) {
  return dialog("Fix all safe: nothing was applied", html`<div class="stack">
    ${alert("Nothing was written.", "Each fix was refused on its own; the page lists them again as they are now.", "warn")}
    ${tbl(["Fix", "Where", "Why"], results.map((r) => [r.words, mono(r.who), r.why]))}</div>`, btn("Close", { kind: "quiet", data: { act: "no" } }), { icon: "alert", wide: true });
}

/** Open the preview (the same list, worked out again now), and apply it on the owner's confirm. `refresh` draws the page again. */
export const openFixAll = (refresh) => once(async () => {
  let s;
  try { s = await post("/health/fix-all/preview"); } catch (e) { toast(e.message, "bad"); return; }
  const n = s.fixes.length;
  if (!n) { toast("Nothing to fix any more", "info"); await refresh(); return; }
  const d = await dialog(`Fix all safe: ${plural(n, "change", "changes")}?`, html`<div class="stack">
    <div>${counts(s.fixes)}. No AI tool is asked, none can widen what a run may do or start anything running, and each file loads afterwards. Hangar proved it again just now.</div>
    ${s.fixes.map(fixBlock)}
    ${s.left_out.length ? fold(`Left out (${s.left_out.length})`, "not in this confirm", leftOutTable(s.left_out)) : ""}
    <div class="muted">Each fix is applied on its own, checked against the file you see here. If a file changed since, or would not load, that fix writes nothing and the others still go on. Each applied fix has its own History row and its own Undo.</div></div>`,
  html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn(`Apply ${plural(n, "fix", "fixes")}`, { kind: "primary", icon: "check", data: { act: "apply" } })}`, { icon: "check", wide: true });
  if (d?.act !== "apply") return;
  let a;
  try { a = await post("/health/fix-all/apply", { fixes: s.fixes.map((f) => ({ id: f.id, hash: f.hash })) }); } catch (e) {
    // Only an answer from the server says nothing was written: a dropped connection or a timeout says nothing, so the page looks again.
    toast(e.status ? `Not changed: ${e.message}` : "Could not confirm what was applied: see the result card.", e.status ? "bad" : "warn");
    await refresh();
    return;
  }
  memo.notes = {};
  memo.finished = null;
  const warned = a.results.filter((r) => r.applied && r.why);
  if (!a.applied) { await refresh(); await refusedDialog(a.results); return; }
  const text = a.refused ? `Fix all safe: ${a.applied} of ${a.applied + a.refused} applied; ${a.refused} not applied` : `Fix all safe: ${plural(a.applied, "fix", "fixes")} applied`;
  toast(warned.length ? `${text}. ${warned[0].why}` : text, a.refused || warned.length ? "warn" : "ok", { label: "Undo all", onClick: () => undoFixAll(a.batch, null, refresh) });
  await refresh();
});

/** The dialog after an Undo that kept something: every file named, with why. */
function keptDialog(u) {
  return dialog(`Undo: ${u.undone} of ${u.undone + u.kept} could be put back`, html`<div class="stack">
    ${alert(`${plural(u.kept, "fix was", "fixes were")} kept as ${u.kept === 1 ? "it is" : "they are"}.`, "A file changed since the fix would lose your later edit, so it was left alone.", "warn")}
    ${tbl(["Fix", "Where", "Result"], u.results.map((r) => [r.words, mono(r.who), r.undone ? pill(r.why ? "left as is" : "undone", "ok", "check") : html`${pill("kept", "warn")} <span class="muted">${r.why}</span>`]))}</div>`,
  btn("Close", { kind: "quiet", data: { act: "no" } }), { icon: "refresh", wide: true });
}

/** Undo a batch, or one fix of it. */
export const undoFixAll = (batch, fix, refresh) => once(async () => {
  let u;
  try { u = await post("/health/fix-all/undo", fix ? { batch, fix } : { batch }); } catch (e) {
    toast(e.status ? `Not undone: ${e.message}` : "Could not confirm what was undone: see the result card.", e.status ? "bad" : "warn");
    await refresh();
    return;
  }
  for (const r of u.results) if (!r.undone && r.why) memo.notes[r.id] = r.why;
  memo.finished = u.batches.some((b) => b.batch === u.batch.batch) ? null : u.batch;
  if (u.kept) { await refresh(); await keptDialog(u); return; }
  toast("Undone: every file is as before", "ok");
  await refresh();
});

/** Wire the card's buttons; `refresh` fetches and draws the page again. */
export function bindFixAll(root, refresh) {
  // Drawn while a request runs (a live refresh, say): the new buttons are locked too, until it ends.
  if (busy) lock(true);
  root.querySelector("[data-fixall]")?.addEventListener("click", (e) => (e.currentTarget.dataset.fixall === "retry" ? refresh(true) : openFixAll(refresh)));
  root.querySelectorAll("[data-fixall-undo]").forEach((b) => b.addEventListener("click", () => undoFixAll(b.dataset.fixallUndo, null, refresh)));
  root.querySelectorAll("[data-fixall-undo-one]").forEach((b) => b.addEventListener("click", () => undoFixAll(b.dataset.fixallBatch, b.dataset.fixallUndoOne, refresh)));
}

export const loadFixAll = () => api("/health/fix-all").catch((e) => ({ error: e.message || "the list could not be read" }));

/** Which list the page keeps: a list that cannot be read replaces a good one only on the first load or on Retry; otherwise the
 *  last good card (and its Undo) stays and a toast says it could not be refreshed. */
export function adopt(prev, next, retry = false) {
  if (!next.error || retry || !prev || prev.error) return next;
  toast(`Fix all safe could not be refreshed: ${next.error}. It shows what it knew.`, "warn");
  return prev;
}
