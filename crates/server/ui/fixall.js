// Fix all safe on Health (#74): every fix Hangar makes without a model and that can never widen, shown together with
// the exact combined change, and applied on one confirm. Each fix is applied on its own (a stale one, or one that
// would not load, writes nothing and is named), has its own History row, and the result offers Undo all or one by one.
// Nothing is written before Apply. The mockups are console/views/fixall.js on `designs`.

import { api, post } from "./api.js";
import { html, v, raw, btn, card, tbl, tag, pill, diff, alert, ic, lnk } from "./components.js";
import { dialog, toast } from "./page.js";

const FOLD = raw('<svg class="i" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>');
const mono = (t) => html`<span class="mono">${t}</span>`;
const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;
const fold = (title, aside, body, open = false) => html`<details class="card fold"${raw(open ? " open" : "")}><summary class="h">${FOLD}<b>${title}</b><span class="muted">${aside}</span></summary>${body}</details>`;

/** What the last apply or undo said, kept for this page's session: the refused ones and what an undo kept (the server keeps only what is applied). */
export const memo = { batch: null, refused: [], notes: {}, undone: null };

const REFUSAL = { stale: "the file changed since the preview", no_load: "it would not load", unsafe: "it is not safe", gone: "it is not there any more", failed: "it failed" };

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

/** The Safe fixes card. */
export function safeCard(s) {
  const n = s.fixes.length;
  if (!n && !s.left_out.length) {
    return card({ icon: "check", title: "Safe fixes", aside: "none waiting", id: "fixall-card",
      body: html`<div class="pad muted">Nothing Hangar can fix by itself right now. It looks again after each re-check.</div>`,
      note: "A fix is safe when no AI tool is asked, it can never widen what a run may do, and the file then loads." });
  }
  return card({
    icon: "check", title: "Safe fixes", tag: n, id: "fixall-card", aside: n ? counts(s.fixes) : "none that Hangar may apply together",
    right: btn(`Fix all safe (${n})`, { kind: "primary", icon: "check", disabled: !n, kbd: n ? "A" : "", data: { fixall: "1" } }),
    body: html`<div class="pad stack">
      ${n ? tbl(["Fix", "Where", "Kind"], s.fixes.map((f) => [f.words, mono(f.who), tag(f.kind === "level" ? "Connector level" : f.kind === "reindex" ? "Reindex" : "Definition")])) : ""}
      ${fold("What counts as safe", "all three, or it is left out", html`<div class="pad stack">
        <div>${ic("check")} <b>No AI tool.</b> Hangar's own deterministic fixes only.</div>
        <div>${ic("check")} <b>It can never widen.</b> The same list that marks a widening in Change… runs on the file before and after; anything it does not know to be harmless counts as widening, and the fix is left out.</div>
        <div>${ic("check")} <b>The file then loads.</b> A fix that would break it is refused with nothing written.</div>
        <div class="muted">Never in: one-click grants, a new host, anything a model suggests, a held automation, remote packs, Tighten….</div></div>`)}
      ${s.left_out.length ? fold(`Left out (${s.left_out.length})`, "each with why", leftOutTable(s.left_out), !n) : ""}
    </div>`,
    note: n ? "Fix all safe shows the exact combined change first and writes nothing until you confirm." : "Fix… on a definition problem still works one at a time.",
  });
}

/** The result card: the last batch still open, with what was refused beside it, or what an Undo did. */
export function resultCard(s) {
  const last = s.last;
  if (!last && memo.undone) {
    return card({ icon: "check", title: "Fix all safe undone", aside: "just now", id: "fixall-result",
      body: html`<div class="pad stack">${alert("Every file is as it was before.", "Each undo was exact.", "ok")}${undoneTable(memo.undone)}</div>`,
      note: "Audited per fix, shown in each automation's History." });
  }
  if (!last) return "";
  const refused = memo.batch === last.batch ? memo.refused : [];
  const open = last.fixes.filter((f) => f.state === "applied");
  const rows = [
    ...last.fixes.map((f) => [f.words, mono(f.who), f.state === "applied" ? pill("applied", "ok", "check") : pill("undone"),
      f.state === "applied" ? html`${memo.notes[f.id] ? html`<span class="warn">${memo.notes[f.id]}</span> ` : ""}${f.kind === "reindex" ? html`<span class="muted">nothing to undo: reindex again to go back</span>` : btn("Undo", { cls: "sm", icon: "refresh", data: { "fixall-undo-one": f.id, "fixall-batch": last.batch } })}` : "file as before"]),
    ...refused.map((r) => [r.words, mono(r.who), pill("not applied", "bad"), html`${REFUSAL[r.refusal] || "it was refused"}: ${r.why}. Nothing was written.`]),
  ];
  const total = last.fixes.length + refused.length;
  const title = refused.length ? `Fix all safe: ${last.fixes.length} of ${total} applied` : `Fix all safe: ${plural(last.fixes.length, "fix", "fixes")} applied`;
  return card({
    icon: refused.length ? "alert" : "check", title, aside: "just now", id: "fixall-result",
    right: open.length ? btn(refused.length ? `Undo the ${open.length} applied` : "Undo all", { icon: "refresh", kind: "primary", data: { "fixall-undo": last.batch } }) : "",
    body: html`<div class="pad stack">
      ${refused.length ? alert(`${plural(refused.length, "fix was", "fixes were")} not applied.`, "A fix that is stale or would not load writes nothing. The others are in and each has its own History row.", "warn") : ""}
      ${tbl(["Fix", "Where", "Result", "Detail"], rows)}
    </div>`,
    note: "Undo puts each file back, exactly, and only while it is as the fix left it. A file you changed since is left alone and named.",
  });
}

function undoneTable(results) {
  return tbl(["Fix", "Where", "Result"], results.map((r) => [r.words, mono(r.who), r.undone ? pill(r.why ? "left as is" : "undone", "ok", "check") : pill("kept", "warn")]));
}

function fixBlock(f) {
  return html`<div class="stack">
    <div class="row-actions"><b>${f.words}</b>${tag(f.kind === "level" ? "Connector level" : f.kind === "reindex" ? "Reindex" : "Definition")}${mono(f.who)}${pill(f.kind === "reindex" ? "neutral" : "narrows only", "ok", "check")}</div>
    <div class="muted">${f.reason}</div>
    ${f.diff.length ? html`${mono(f.file)}${diff(f.diff)}` : html`<div class="sub2">No file changes: the index is rebuilt from the pack's files. Reindexing again is the way back, so there is no Undo.</div>`}
    <div class="sub2 ok">Checked: ${f.proof}${f.kind === "reindex" ? "" : "; the file then loads"}.</div></div>`;
}

/** Open the preview (the same list, worked out again now), and apply it on the owner's confirm. `refresh` draws the page again. */
export async function openFixAll(refresh) {
  let s;
  try { s = await post("/health/fix-all/preview"); } catch (e) { toast(e.message, "bad"); return; }
  const n = s.fixes.length;
  if (!n) { toast("Nothing to fix any more", "info"); await refresh(); return; }
  const d = await dialog(`Fix all safe: ${plural(n, "change", "changes")}?`, html`<div class="stack">
    <div>${counts(s.fixes)}. No AI tool is asked, none can widen what a run may do, and each file loads afterwards. Hangar proved it again just now.</div>
    ${s.fixes.map(fixBlock)}
    ${s.left_out.length ? fold(`Left out (${s.left_out.length})`, "not in this confirm", leftOutTable(s.left_out)) : ""}
    <div class="muted">Each fix is applied on its own, checked against the file you see here. If a file changed since, or would not load, that fix writes nothing and the others still go on. Each applied fix has its own History row; one Undo puts every file back.</div></div>`,
  html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn(`Apply ${plural(n, "fix", "fixes")}`, { kind: "primary", icon: "check", data: { act: "apply" } })}`, { icon: "check", wide: true });
  if (d?.act !== "apply") return;
  let a;
  try { a = await post("/health/fix-all/apply", { fixes: s.fixes.map((f) => ({ id: f.id, hash: f.hash })) }); } catch (e) { toast(`Not changed: ${e.message}`, "bad"); return; }
  Object.assign(memo, { batch: a.batch, refused: a.results.filter((r) => !r.applied), notes: {}, undone: null });
  if (a.refused) toast(`Fix all safe: ${a.applied} of ${a.applied + a.refused} applied; ${a.refused} not applied`, "warn");
  else toast(`Fix all safe: ${plural(a.applied, "fix", "fixes")} applied`, "ok");
  await refresh();
}

/** Undo a batch, or one fix of it. */
export async function undoFixAll(batch, fix, refresh) {
  let u;
  try { u = await post("/health/fix-all/undo", fix ? { batch, fix } : { batch }); } catch (e) { toast(`Not undone: ${e.message}`, "bad"); return; }
  for (const r of u.results) if (!r.undone && r.why) memo.notes[r.id] = r.why;
  memo.undone = u.last ? null : u.results;
  if (u.kept) toast(`Undid ${u.undone}; kept ${u.kept}: ${u.results.find((r) => !r.undone)?.why || ""}`, "warn");
  else toast("Undone: every file is as before", "ok");
  await refresh();
}

/** Wire the card's buttons; `refresh` fetches and draws the page again. */
export function bindFixAll(root, refresh) {
  root.querySelector("[data-fixall]")?.addEventListener("click", () => openFixAll(refresh));
  root.querySelector("[data-fixall-undo]")?.addEventListener("click", (e) => undoFixAll(e.currentTarget.dataset.fixallUndo, null, refresh));
  root.querySelectorAll("[data-fixall-undo-one]").forEach((b) => b.addEventListener("click", () => undoFixAll(b.dataset.fixallBatch, b.dataset.fixallUndoOne, refresh)));
}

export const loadFixAll = () => api("/health/fix-all").catch(() => null);
