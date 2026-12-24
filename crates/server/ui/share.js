// Share a general instruction (#87): one guideline for many automations. The offer inside Change…'s proposal, the
// preview that names every automation and file, the card with Undo, and the dialog of the merge suggestion. Hangar's
// server decides every rule (what is general, who may be ticked, the preview's hash, the exact undo): this draws what it
// says and carries the owner's ticks and clicks.

import { api, post } from "./api.js";
import { html, v, btn, alert, pill, tbl, check, diff, ic, grid, kv, raw } from "./components.js";
import { dialog, toast, ago } from "./page.js";

const mono = (t) => html`<span class="mono">${t}</span>`;
const plural = (n, one, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** The start of a rule, as a title: "Share one rule: “Keep replies short, with no emoj…”". */
export const shareTitle = (x) => {
  const rule = (x.share?.rule || x.from_words || "").trim();
  return rule ? `Share one rule: “${rule.length > 40 ? `${rule.slice(0, 40).trimEnd()}…` : rule}”` : `Share one rule across ${x.runs} automations`;
};

/** #87: a rule several automations repeat, offered as one shared guideline. */
export const isShare = (x) => x.facet === "guideline.merge";

/** When, in words: "just now" until a minute has passed (a fresh share is not "now ago"). */
export const when = (iso) => (Date.now() - Date.parse(iso) < 60000 ? html`just now` : html`${ago(iso)} ago`);

const STATE_TONE = { held: "bad", paused: "warn", disabled: "warn" };

/** One automation a rule could be shared with: a tick (never for the origin, never for one that cannot be ticked). */
export const candRow = (c, { editable = true, prefix = "share-" } = {}) => html`<div class="share-row is-${c.state}" data-cand="${c.id}">
  ${c.origin ? html`<span class="check on"><i></i></span>` : check("", c.ticked, { name: `${prefix}${c.id}`, a: c.tickable && editable ? {} : { disabled: true } })}
  <div class="share-who"><b>${c.name}</b> <span class="muted mono">${c.id}</span>${c.state !== "ok" ? pill(c.state, STATE_TONE[c.state] || "") : ""}${c.origin ? pill("always", "") : ""}
    <div class="sub2 muted">${c.why || (c.origin ? "this automation" : `uses ${plural(c.uses, "guideline")}`)}</div></div></div>`;

const extendBox = (e, keep = null) => html`<div class="share-extend" data-extend>
  <div class="share-ext-h">${pill(e.same ? "already says it" : "close match", "info")} <b>${e.name}</b> ${mono(e.file)} <span class="muted">${e.same ? "holds this very rule:" : "already says something close:"}</span></div>
  <div class="share-rule quiet">${e.line || "Its name and description are about the same thing."}</div>
  <div class="share-modes tight">
    <label class="radio${keep?.extend === false ? "" : " on"}"><input type="radio" name="share-ext" value="extend"${raw(keep?.extend === false ? "" : " checked")}><i></i><span><b>${e.same ? "Use it" : `Extend ${e.name}`}</b> ${pill("recommended", "ok")}<div class="sub2 muted">${e.same ? "Only a link is written; the shared file is not touched." : "Adds one line to the end of it. No near-duplicate is made."}</div></span></label>
    <label class="radio${keep?.extend === false ? " on" : ""}"><input type="radio" name="share-ext" value="new"${raw(keep?.extend === false ? " checked" : "")}><i></i><span><b>Make a new guideline instead</b></span></label>
  </div>
  <div class="sub2 muted">${e.users.length ? html`It is used today by ${e.users.map((u, i) => html`${i ? ", " : ""}<b>${u.name}</b>`)}. ${e.same ? "" : "All of them will read the added line."}` : "No automation uses it yet."}</div>
</div>`;

/** The offer inside Change…'s proposal: "just this automation" first and the default. */
export const offerBox = (s, keep = null) => html`<div class="share-offer" id="share-offer">
  <div class="share-q"><b>This sounds like how you want every reply written.</b> Use it for other automations too?</div>
  <div class="share-rule">${s.rule}</div>
  <div class="share-modes">
    <label class="radio${keep?.mode === "shared" ? "" : " on"}"><input type="radio" name="share-mode" value="local"${raw(keep?.mode === "shared" ? "" : " checked")}><i></i><span><b>Just this automation</b> ${pill("default", "")}<div class="sub2 muted">Adds the line to ${mono("guidelines/learned.md")} here, as Change… does today. Nothing else is touched.</div></span></label>
    <label class="radio${keep?.mode === "shared" ? " on" : ""}"><input type="radio" name="share-mode" value="shared"${raw(keep?.mode === "shared" ? " checked" : "")}><i></i><span><b>Make it a shared guideline</b><div class="sub2 muted">${s.extend ? "Use a shared guideline that already says something close, and tick who uses it." : html`One new ${mono(`guidelines/${s.new_id}.md`)}; each automation you tick gets a link to it.`}</div></span></label>
  </div>
  <div class="share-body"${raw(keep?.mode === "shared" ? "" : " hidden")}>
    ${s.extend_note ? html`<div class="muted share-note">${s.extend_note}</div>` : ""}
    ${s.extend ? extendBox(s.extend, keep) : ""}
    <div class="share-list-h"><b>Who uses it</b> <span class="muted">· ${s.extend ? "automations that already use it are not listed" : "tick the automations that should get the link"}</span></div>
    <div class="share-list">${s.automations.map((c) => candRow(keep?.ticks && !c.origin && c.tickable ? { ...c, ticked: keep.ticks.has(c.id) } : c))}</div>
    ${alert("A shared guideline changes how other automations write.", "It is a widening: the preview names every automation and every file before anything is written. Held automations cannot be ticked; paused ones are listed, not ticked.", "warn")}
  </div></div>`;

/** Wire the offer in an open proposal dialog: what is chosen is kept in `state`; the buttons follow it. */
export function wireOffer(dlg, state, after = () => {}) {
  const sync = () => {
    state.mode = dlg.querySelector('[name="share-mode"]:checked')?.value || "local";
    state.extend = (dlg.querySelector('[name="share-ext"]:checked')?.value || "extend") === "extend";
    dlg.querySelectorAll("#share-offer .radio").forEach((l) => l.classList.toggle("on", !!l.querySelector("input")?.checked));
    dlg.querySelector(".share-body").hidden = state.mode !== "shared";
    const shared = state.mode === "shared";
    const tb = dlg.querySelector("#try-btn");
    if (tb) tb.hidden = shared;
    const sb = dlg.querySelector("#share-btn");
    if (sb) sb.hidden = !shared;
    // The summary line follows the choice: the owner's dialog says what the write will be, not what it was.
    after();
  };
  dlg.querySelector("#share-offer").addEventListener("change", sync);
  sync();
}

const WHAT = { new: ["new", "ok"], link: ["link added", "info"], line: ["one line added", "info"], removed: ["local copy removed", "warn"] };

/** The exact change: every file, its diff, and every automation. `editable`: the ticks can be changed and previewed again. */
export function previewBody(pv, { merge = false, editable = false } = {}) {
  const n = pv.files.length;
  const lead = merge ? "Hangar will move one rule into a shared guideline." : "A shared guideline changes other automations.";
  const text = merge
    ? "It says the same thing in the local guidelines of several automations. After this it is written once, and each of them links it."
    : "Every automation and file below is named. Nothing is written until you click, and Undo puts every file back byte for byte.";
  return html`<div class="stack">
    ${alert(lead, text, "warn")}
    <div class="share-rule">${pv.rule}</div>
    <div class="share-files">
      <div><b>${plural(n, "file")} change${n === 1 ? "s" : ""}</b> <span class="muted">· previewed as ${mono(pv.hash.slice(0, 8))}${pv.same ? " · the guideline already says it: only links are written" : ""}</span></div>
      ${tbl(["File", "What happens", "Affects"], pv.files.map((f) => [mono(f.file), pill(...(WHAT[f.what] || [f.what, ""])), f.line ? html`${pv.automations.find((c) => c.id === f.automation)?.name || f.automation}<div class="sub2 muted">removes “${f.line}”, as written there</div>` : f.automation ? (pv.automations.find((c) => c.id === f.automation)?.name || f.automation) : pv.users.length ? html`${pv.automations.filter((c) => c.ticked).map((c) => c.name).join(", ")} and ${pv.users.map((u) => u.name).join(", ")} (already use it)` : pv.automations.filter((c) => c.ticked).map((c) => c.name).join(", ")]))}
    </div>
    ${pv.files.map((f) => diff(f.diff))}
    <div class="share-list-h"><b>Automations</b> <span class="muted">· ${editable ? "tick or untick, then preview again" : "who gets the link"}</span></div>
    <div class="share-list">${pv.automations.map((c) => candRow(c, { editable, prefix: "tick-" }))}</div>
    <div class="muted">${merge ? "Anything not named here is not touched. A held automation is never changed. " : "The text passed the same checks as a learned rule: no links, addresses, hidden characters or Markdown structure. "}The edit is journalled first, so a stop in the middle is settled from the files at the next start.</div>
    <div data-ticknote class="warn" role="status" hidden>The ticks changed: preview again to see the exact files.</div>
  </div>`;
}

const toastShared = (r, undo) => toast(
  `Shared ${r.extended ? `with ${plural(r.automations.length, "automation")} by adding to` : "as"} ${r.guideline}: ${plural(r.automations.length, "automation")}${r.removed ? `, ${plural(r.removed, "local copy", "local copies")} removed` : ""}.`,
  "ok", { label: "Undo", onClick: undo });

/** Undo a share by its change id. Resolves true when every file went back; a refusal is said, and the page is drawn again so
 *  it shows what the server now says (not offered, and why). */
export async function undoShare(id, after) {
  try { await post(`/share/${id}/undo`); } catch (e) { toast(`Not undone: ${e.message}`, "bad"); after?.(); return false; }
  toast("Undid the share: every file is as before.", "ok");
  after?.();
  return true;
}

/** A refusal of the write, said where the owner is looking. A stale one offers to preview again; resolves "again" when taken. */
async function refusal(e, title) {
  const stale = e.kind === "stale";
  const d = await dialog(title, html`<div class="stack">${alert(stale ? "The files changed after this preview, so nothing was written." : "Not written.", e.message, stale ? "warn" : "bad")}
    <div class="muted">Nothing was changed. Preview again to base it on the files as they are now.</div></div>`,
  html`${btn("Close", { kind: "quiet", data: { act: "no" } })}${stale ? btn("Preview again", { kind: "primary", icon: "refresh", data: { act: "again" } }) : ""}`, { icon: "sparkle", wide: true });
  return d?.act === "again" ? "again" : "";
}

const seenOf = (pv) => Object.fromEntries(pv.files.map((f) => [f.file, f.was]));

/** Change…'s "make it a shared guideline": preview the exact files, then write them, instead of the local line. `keep` is what
 *  was chosen (mode, ticks, extend), given back to the proposal by "Back to the change". */
export async function shareChange(p, pick, { done, back }) {
  for (;;) {
    const body = { automations: pick.ticks, extend: pick.extend && p.share.extend ? p.share.extend.id : null };
    let pv;
    try { pv = await post(`/change/${p.id}/share/preview`, body); } catch (e) { await refusal(e, `Share: ${p.name}`); back?.(); return; }
    const d = await dialog("Share this guideline?", previewBody(pv),
      html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Back to the change", { kind: "quiet", data: { act: "back" } })}${btn("Write it", { kind: "primary", icon: "check", data: { act: "write" } })}`,
      { icon: "sparkle", wide: true });
    if (d?.act === "back") { back?.(); return; }
    if (d?.act !== "write") return;
    try {
      const r = await post(`/change/${p.id}/share/apply`, { ...body, hash: pv.hash, seen: seenOf(pv) });
      toastShared(r, () => undoShare(r.change_id, done));
      done?.();
      return;
    } catch (e) { if ((await refusal(e, "Share this guideline?")) !== "again") return; }
  }
}

/** The merge suggestion's Change…: the preview with the owner's ticks, written only for the ticks it was previewed with. */
export async function changeMerge(x) {
  let ticked = null;
  for (;;) {
    let pv;
    try { pv = await post(`/suggestions/${x.id}/share/preview`, ticked ? { ticked } : {}); } catch (e) { toast(`Not changed: ${e.message}`, "bad"); return false; }
    const was = pv.automations.filter((c) => c.ticked).map((c) => c.id).sort().join(",");
    const d = await dialog(`Share one rule across ${plural(pv.automations.filter((c) => c.ticked).length, "automation")}?`, previewBody(pv, { merge: true, editable: true }),
      html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Preview again", { icon: "refresh", data: { act: "again" }, id: "again-btn" })}${btn("Write the shared guideline", { kind: "primary", icon: "check", data: { act: "write" }, id: "write-btn" })}`,
      { icon: "sparkle", wide: true, onOpen: (dlg) => {
        const now = () => [...dlg.querySelectorAll('[name^="tick-"]')].filter((i) => i.checked).map((i) => i.name.slice(5)).sort().join(",");
        const sync = () => {
          const same = now() === was;
          dlg.querySelector("#write-btn").disabled = !same || !was;
          // Previewing again is for changed ticks only: with the same ticks the preview on the screen is the preview.
          dlg.querySelector("#again-btn").disabled = same;
          dlg.querySelector("[data-ticknote]").hidden = same;
        };
        dlg.addEventListener("change", sync);
        sync();
      } });
    if (!d || d.act === "no") return false;
    const t = pv.automations.filter((c) => d.values[`tick-${c.id}`] === true).map((c) => c.id);
    if (d.act === "again") { ticked = t; continue; }
    try {
      const r = await post(`/suggestions/${x.id}/share/apply`, { ticked: t, hash: pv.hash, seen: seenOf(pv) }, x.seen);
      toastShared(r, () => undoShare(r.change_id));
      return true;
    } catch (e) {
      if ((await refusal(e, "Share this guideline?")) !== "again") return false;
      ticked = t;
    }
  }
}

/** The automation's latest share: what it wrote, with Undo while every file is as the share left it. */
export function shareCard(c) {
  if (!c) return "";
  const undone = c.state === "reverted";
  return html`<div class="card" id="share-card"><div class="h">${ic("sparkle")}<b>${undone ? "Share undone" : "Shared guideline"}</b><span class="muted">${when(undone ? c.reverted_at : c.applied_at)}</span></div>
    <div class="pad stack"><div class="share-rule">${c.rule}</div>
      ${grid(3, [
        kv("Guideline", mono(c.guideline), c.extended ? "extended" : "new"),
        kv("Automations", String(c.automations.length), c.automations.map((a) => a.name).join(", ")),
        kv("Local copies", c.removed ? "removed" : "none", c.removed ? plural(c.removed, "file") : ""),
      ])}
      ${undone ? html`<div class="muted">Every file is as it was before the share.</div>`
        : c.can_undo ? html`<div class="row-actions">${btn("Undo", { icon: "refresh", kind: "primary", data: { undoshare: c.change_id } })}${btn("View the diff", { kind: "quiet", data: { viewshare: "1" } })}</div>`
        : alert("Undo is not offered.", html`${c.blocker || "A file was edited since it was shared"}, so Hangar will not guess what to put back. Undo is offered again when every file is as the share left it.`, "warn")}</div>
    <div class="note">Undo puts every file back byte for byte, and is refused if any was edited since. It is audited and shown in History.</div></div>`;
}

/** Wire the card's buttons. */
export function wireShare(root, c, done) {
  root.querySelectorAll("[data-undoshare]").forEach((b) => (b.onclick = () => undoShare(b.dataset.undoshare, done)));
  root.querySelectorAll("[data-viewshare]").forEach((b) => (b.onclick = () => dialog("The share as written", html`<div class="stack"><div class="share-rule">${c.rule}</div>${diff(c.diff)}</div>`, btn("Close", { kind: "quiet", data: { act: "no" } }), { icon: "sparkle", wide: true })));
}

/** The automation page's slot: the latest share it took part in. */
export async function showShare(slot, id, done) {
  if (!slot) return;
  let c;
  try { c = await api(`/automations/${id}/share/last`); } catch { return; }
  if (!c) return;
  slot.innerHTML = v(shareCard(c));
  wireShare(slot, c, done);
}

/** A pending or decided merge on an automation's Learning card. */
export const shareRow = (x) => html`<div class="pad stack" data-share="${x.id}">
  <div><b>${shareTitle(x)}?</b> ${x.status !== "pending" ? pill(x.status, x.status === "applied" ? "ok" : "") : ""}</div>
  <div class="share-rule">${x.share?.rule || x.from_words}</div>
  <div class="sub2 muted">${x.share?.copies?.length ? html`It is in ${x.share.copies.map(([id, n, f], i) => html`${i ? ", " : ""}<a class="lnk" href="#/automations/${id}">${n}</a> (${mono(f)})`)}. ` : ""}Hangar would write it once in ${mono(x.file)}, link it from each, and remove the local copies.</div></div>`;
