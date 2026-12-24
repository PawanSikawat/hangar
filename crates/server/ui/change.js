// Change… (#83): one sentence in the automation's Definition card; the default AI tool proposes the exact edit to
// the automation's own files. The box, the proposal (a reason per change, widening marked with its own tick,
// suggestions apart), the try (the evals, or one shadow try), Apply and Undo. Hangar's server decides every rule:
// this draws what it says, and mirrors its arithmetic (`change-select.js`) so the summary follows a tick at once.
//
// A flow belongs to the page it was started on: while the tool is asked or a try runs, the box is locked and a modal
// says so; when the owner has gone to another page meanwhile, nothing opens over it and nothing redraws it.

import { api, post } from "./api.js";
import { record } from "./friction.js";
import { html, v, btn, alert, pill, tbl, check, field, diff, ic, raw, grid, kv } from "./components.js";
import { dialog, toast, ago } from "./page.js";
import { offerBox, wireOffer, shareChange } from "./share.js";
import { select, summaryLine, wideningLink, firstUnticked, costLine, againLabel, anywayOffered, refusalPlan } from "./change-select.js";

const mono = (t) => html`<span class="mono">${t}</span>`;
const flowId = () => `chg-${[...crypto.getRandomValues(new Uint8Array(6))].map((b) => b.toString(16).padStart(2, "0")).join("")}`;
const echo = (s) => html`<div class="sentence-echo">${s}</div>`;
const cancel = () => btn("Cancel", { kind: "quiet", data: { act: "no" } });
const money = (n) => (n != null ? `$${n.toFixed(2)}` : "");
const plural = (n, one, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

const evidenceLine = (e) => html`<b>${plural(e.runs, "run")}</b> from the last ${e.days} days: your decisions on them first (${plural(e.edited, "draft")} edited, ${e.rejected} rejected with a reason, ${plural(e.dropped, "finding")} dropped, ${plural(e.rerun_notes, "re-run")} with a note), then ${plural(e.failures + e.refused, "failure")} and refused command${e.refused === 1 ? "" : "s"}, then their summaries as outside data.`;

/** The page instance a flow started on: the view's own `.detail` host (drawn anew each time the page is entered, so a
 *  page that was left and entered again is another one) and the address it showed (selecting another automation in
 *  the same list is another page too). A live redraw of the same page keeps both, so the flow goes on; one that was
 *  left opens nothing over whatever is there now, and the old page is never redrawn by it. */
const here = (el) => {
  const host = el.closest(".detail");
  const at = location.hash.split("?")[0];
  return () => !!host?.isConnected && location.hash.split("?")[0] === at;
};

/** How long a locked "working" modal waits for the server before it offers the way out: longer than the server's own
 *  3-minute tool timeout, so an answer or an error always comes first. */
const STILL_WAITING_MS = 4 * 60 * 1000;
const waitMs = () => (Number.isFinite(globalThis.HANGAR_STILL_WAITING_MS) ? globalThis.HANGAR_STILL_WAITING_MS : STILL_WAITING_MS);

/** The sentence of each automation's Change… box, kept for the tab (sessionStorage, per automation) so that neither a
 *  live redraw nor a reload loses it (#85). Without storage the page works the same and just forgets. */
const KEEP = "hangar.change-sentence.";
const kept = {
  get(id) { try { return sessionStorage.getItem(KEEP + id) || null; } catch { return null; } },
  set(id, text) { try { sessionStorage.setItem(KEEP + id, text); return true; } catch { return false; } },
  del(id) { try { sessionStorage.removeItem(KEEP + id); } catch { /* nothing kept */ } },
};
/** Put a sentence in an automation's Change… box before its page opens (a conversation, #86, hands off with one): the page
 *  restores it as it does a half-typed one. */
export const keepSentence = (id, text) => kept.set(id, text);
/** Whether focus was in an automation's box when it was drawn last: a redraw only puts focus back where it was. */
const focused = new Set();

const waitWords = () => { const ms = waitMs(); return ms >= 60000 ? `${Math.round(ms / 60000)} minute${Math.round(ms / 60000) === 1 ? "" : "s"}` : `${Math.max(1, Math.round(ms / 1000))} seconds`; };

/** A modal that says what is happening, with nothing to click; `close()` ends it. If the server never answers, it
 *  says so after a generous wait and offers a reload: the owner is never stuck behind a locked modal (#85).
 *  `written`: this step writes files, so the answer to "was it written?" is "it may be"; `id` and `sentence` are what a
 *  reload brings back into the box, and the text only says so when storage took it. */
function working(title, body, { id = "", sentence = "", written = false } = {}) {
  let close = () => {};
  let timer = null;
  const before = id ? kept.get(id) : null;
  const saved = !!id && !!sentence && kept.set(id, sentence);
  const restore = () => { if (saved) { if (before == null) kept.del(id); else kept.set(id, before); } };
  // The one hidden button is how it ends, so the dialog's own listeners are released the way every dialog's are.
  dialog(title, body, html`<span hidden><button type="button" data-act="done"></button></span>`, { icon: "sparkle", wide: true, locked: true, onOpen: (dlg) => {
    close = () => { clearTimeout(timer); restore(); dlg.querySelector('[data-act="done"]')?.click(); };
    timer = setTimeout(() => {
      const state = written ? "It may already be written: open the automation's Definition and History before trying again." : "Nothing has been written.";
      const sentenceNote = saved ? " Your sentence is kept: it is in the Change… box when the page is back." : "";
      dlg.querySelector(".db").innerHTML = v(html`<div class="stack" data-stillwaiting>${alert("Still waiting for the tool…", `It has not answered in ${waitWords()}. ${state}${sentenceNote}`, "warn")}</div>`);
      dlg.querySelector(".actions").innerHTML = v(btn("Reload the page", { kind: "primary", icon: "refresh", data: { reload: "1" } }));
      dlg.querySelector("[data-reload]").onclick = () => location.reload();
    }, waitMs());
  } });
  return () => close();
}

/** After a redraw (or a reload): open the box again, with its sentence, when one was being written. Nothing is asked
 *  of the server when nothing is kept, and focus comes back only where it was. */
export async function restoreChangeBox(slot, a, done) {
  const text = kept.get(a.id);
  if (!slot || !text || slot.innerHTML.trim()) return;
  await openChangeBox(slot, a, done, { focus: focused.has(a.id) });
  const area = slot.querySelector("textarea");
  if (area) { area.value = text; if (focused.has(a.id)) area.setSelectionRange(text.length, text.length); }
}

/** The Change… box inside the Definition card: one sentence, what the tool is given, and what it costs. */
export async function openChangeBox(slot, a, done, { focus = true } = {}) {
  if (!slot) return;
  // One opening at a time: a click that comes while a redraw's restore is already opening the box must not close it.
  if (slot.dataset.opening) return;
  if (slot.innerHTML.trim()) { slot.innerHTML = ""; kept.del(a.id); focused.delete(a.id); return; }
  let b;
  slot.dataset.opening = "1";
  try { b = await api(`/automations/${a.id}/change`); } catch (e) { toast(e.message, "bad"); return; } finally { delete slot.dataset.opening; }
  const flow = flowId();
  record("change.opened", { entity: flow });
  slot.innerHTML = v(html`<div class="changebox stack">
    ${field("What should change?", html`<textarea class="area sans" rows="3" name="sentence" maxlength="1000" placeholder="Also post a short summary to the team channel."></textarea>`, {
      help: html`Hangar asks your default AI tool, <b>${b.tool}</b>, with no tools: ${costLine(b)}. It reads only this automation's own files and a summary of recent runs. Nothing is written until you apply.`,
    })}
    <div class="muted">It is given ${evidenceLine(b.evidence)}</div>
    <div class="row-actions">${btn("Propose the change", { kind: "primary", icon: "sparkle", data: { propose: "1" } })}${btn("Cancel", { kind: "quiet", data: { cancelbox: "1" } })}</div>
    <div class="muted" data-running hidden></div>
  </div>`);
  const area = slot.querySelector("textarea");
  area.addEventListener("input", () => { if (area.value) kept.set(a.id, area.value); else kept.del(a.id); });
  area.addEventListener("focus", () => focused.add(a.id));
  area.addEventListener("blur", () => { if (area.isConnected) focused.delete(a.id); });
  if (focus) area.focus();
  const [go, stop, note] = ["[data-propose]", "[data-cancelbox]", "[data-running]"].map((q) => slot.querySelector(q));
  stop.onclick = () => { slot.innerHTML = ""; kept.del(a.id); focused.delete(a.id); };
  go.onclick = async () => {
    if (go.disabled) return;
    const sentence = area.value.trim();
    if (!sentence) { toast("Say what should change in a sentence first.", "warn"); return; }
    // Locked while the tool is asked: no second ask, no edit of the sentence it was given.
    go.disabled = stop.disabled = area.disabled = true;
    go.lastChild.textContent = ` Asking ${b.tool}…`;
    note.hidden = false;
    note.textContent = "Asking… up to 3 minutes. The box stays as it is until the answer comes; nothing is written.";
    const unlock = () => { go.disabled = stop.disabled = area.disabled = false; go.lastChild.textContent = " Propose the change"; note.hidden = true; };
    const stillHere = here(slot);
    await propose(a, sentence, flow, done, stillHere, () => { slot.innerHTML = ""; kept.del(a.id); focused.delete(a.id); }, unlock);
  };
}

async function propose(a, sentence, flow, done, stillHere, closeBox, unlock) {
  let p;
  try {
    p = await post(`/automations/${a.id}/change`, { sentence, flow });
  } catch (e) {
    unlock?.();
    if (stillHere()) await failed(a, e.message, sentence, flow, done, stillHere);
    return;
  }
  if (!stillHere()) { toast(`A change for ${a.name} is proposed; open its page and propose again to see it.`, "info"); return; }
  closeBox?.();
  await review(a, p, new Set(), flow, done, stillHere);
}

async function failed(a, message, sentence, flow, done, stillHere) {
  const empty = message.startsWith("Nothing to change");
  const d = await dialog("Change", html`<div class="stack">${alert(empty ? "Nothing to change." : "Couldn't propose a change.", message.replace(/^Nothing to change: /, ""), empty ? "warn" : "bad")}${echo(sentence)}</div>`,
    html`${cancel()}${btn("Try again", { kind: "primary", icon: "refresh", data: { act: "again" } })}`, { icon: "sparkle", wide: true });
  if (d?.act !== "again" || !stillHere()) return;
  const w = working(`Change: ${a.name}`, html`<div class="stack">${alert("Asking again.", "Up to 3 minutes. Nothing is written.", "info")}${echo(sentence)}</div>`, { id: a.id, sentence: sentence });
  try {
    const p = await post(`/automations/${a.id}/change`, { sentence, flow });
    w();
    if (stillHere()) await review(a, p, new Set(), flow, done, stillHere);
  } catch (e) { w(); if (stillHere()) await failed(a, e.message, sentence, flow, done, stillHere); }
}

const SHARE_SUMMARY = "Share instead of apply. The line is then not added to learned.md here; it lives in the shared guideline, and this automation links it.";
const FOLD = raw('<svg class="i" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>');
const evidenceFold = (e, files, isNew) => html`<details class="card fold"><summary class="h">${FOLD}<b>What Hangar looked at</b><span class="muted">${e.runs} runs · ${e.days} days</span></summary><div class="pad stack">
  ${tbl(["Order", "Evidence", "Count"], e.rows.map(([o, w, n]) => [o, w, String(n)]))}
  <div class="muted">Sent to the tool as one prompt; the call has no tools and cannot read anything else. Run summaries and event text may be cited as a reason; never as the cause of a change.</div>
  <div><b>Files it was given</b> <span class="muted">· this automation's own files, nothing else</span></div>
  <div class="muted">${files.map((f, i) => html`${i ? ", " : ""}${mono(f)}${isNew.includes(f) ? " (does not exist yet: it may create it)" : ""}`)}</div></div></details>`;

/** The header's pill for a change: widening always, and "left out" for one left out with another. */
const pillFor = (c, left) => html`${c.widening.length ? pill("widening", "warn") : ""}${left?.why === "needs" ? pill("left out", "") : ""}`;
const needsLine = (c, left) => (left?.why === "needs" ? html`<div class="why warn">Left out with change ${left.needs}: it only makes sense with it. The model marked it ${mono(`depends_on: [${c.depends_on.join(", ")}]`)}.</div>` : "");

function changeCard(c, ticked, left, readonly = false) {
  return html`<div class="chg${c.widening.length ? " widening" : ""}${left?.why === "needs" ? " out" : ""}" data-chg="${c.id}"${c.widening.length ? raw(` id="widen-${c.id}"`) : ""}>
    <div class="hd"><b>${c.id}. ${c.title}</b><span data-pillbox>${pillFor(c, left)}</span></div>
    ${diff(c.diff)}
    <div class="why"><b>Why</b> ${c.why || "—"}${c.evidence.length ? html` <span class="muted">· ${c.evidence.map((e) => (e === "S" ? "your sentence" : e)).join(" · ")}</span>` : ""}</div>
    <div data-needs>${needsLine(c, left)}</div>
    ${c.widening.map((w) => (readonly ? html`<div class="widen-tick"><b>${ticked.has(c.id) ? "You allowed this" : "Not allowed"}:</b> ${w.words}</div>` : html`<div class="widen-tick">${check(html`<b>I allow this:</b> ${w.words}`, ticked.has(c.id), { name: `tick-${c.id}`, a: { "data-tick": c.id } })}</div>`))}
  </div>`;
}

const suggestionRow = (s) => s.by_hand
  ? html`<div class="sugg by-hand"><div><b>${s.text}</b> ${pill("by hand", "warn")}</div><div class="sub2 muted">${s.why} <span class="warn">· edit this in the file yourself: Change… never writes a program Hangar runs (${s.by_hand_what})</span></div></div>`
  : html`<div class="sugg">${check(s.text, false, { name: `sugg-${s.index}`, a: { "data-sugg": String(s.index) } })}<div class="sub2 muted">${s.why}${s.run_text_only ? html` <span class="warn">· from run text only: never in the diff</span>` : ""}</div></div>`;

function proposalBody(p, ticked, keep = null) {
  const sel = select(p.changes, ticked);
  const leftOf = (id) => sel.left_out.find((l) => l.id === id);
  const anyWiden = p.changes.some((c) => c.widening.length);
  return html`<div class="stack">
    <div class="muted">Proposed by ${p.tool}${p.cost_usd != null ? ` for ${money(p.cost_usd)}` : ""} from your sentence and your recent runs. This is the exact edit to <b>this automation's own files</b>. Hangar has changed nothing yet.</div>
    ${echo(p.sentence)}
    ${p.added.length ? html`<div class="muted">Added from the suggestions you ticked (they came from the runs, so they cannot widen anything on their own): ${p.added.join("; ")}.</div>` : ""}
    ${p.changes.length ? p.changes.map((c) => changeCard(c, ticked, leftOf(c.id))) : alert("No change in the diff.", "Everything the tool noticed is a suggestion below.", "info")}
    ${p.share ? offerBox(p.share, keep) : p.share_note ? html`<div class="muted share-note" id="share-note">${p.share_note}</div>` : ""}
    ${p.notes.length ? alert("Hangar did not offer some of what the tool proposed.", html`<ul class="tight">${p.notes.map((n) => html`<li>${n}</li>`)}</ul>`, "warn") : ""}
    ${p.changes.length ? html`<div id="summary" class="apply-sum">${ic("info")}<span>${summaryLine(sel)} The write still has to load, or nothing is written.</span></div>` : ""}
    ${anyWiden ? alert("Some changes widen what this automation may do.", "Each is off until you tick it, one tick for each. An unticked change is left out of what is written; it is never applied silently, and no tick is remembered for next time.", "warn") : ""}
    <div class="stack"><div><b>Suggestions</b> <span class="muted">· noticed, not asked for. Never part of the diff above. Tick one and Hangar asks again with it added.</span></div>
      ${p.suggestions.length ? p.suggestions.map(suggestionRow) : html`<div class="muted">None.</div>`}
    </div>
    ${evidenceFold(p.evidence, p.files, p.files_new)}
    <div class="muted">${p.check.kind === "evals" ? html`Before it is applied, its <b>${plural(p.check.evals, "eval")}</b> run on the changed files${p.check.max_usd != null ? ` (at most ${money(p.check.max_usd)} on ${p.tool})` : ""}.`
      : p.check.event ? html`It has <b>no evals</b>. Before it is applied, Hangar tries the change once on a recent real event: <b>${p.check.event}</b>. It only drafts; nothing is sent.`
      : html`It has <b>no evals</b> and no recent run to try the change on, so applying it will be untried, and only after you confirm.`} Preview ${mono(p.hash.slice(0, 8))} of the files as they are now.</div>
  </div>`;
}

/** The proposal dialog: ticks update the summary, the pills and the footer at once; the server works them out again at every step. */
async function review(a, p, ticked, flow, done, stillHere, keep = null) {
  const ticks = () => new Set([...document.querySelectorAll("[data-tick]")].filter((x) => x.checked).map((x) => x.dataset.tick));
  const suggs = () => [...document.querySelectorAll("[data-sugg]")].filter((x) => x.checked).map((x) => Number(x.dataset.sugg));
  const sel0 = select(p.changes, ticked);
  // What the owner chose in the offer to share (#87): kept here because a radio group is not a value of the dialog.
  const pick = { mode: keep?.mode || "local", extend: keep?.extend !== false };
  const r = await dialog(`Change: ${p.name}`, proposalBody(p, ticked, keep),
    html`${p.changes.length ? html`<a class="lnk apply-link" href="#" id="widen-link">${wideningLink(sel0)}</a>` : ""}${cancel()}${btn("Propose again", { icon: "refresh", data: { act: "again" }, id: "again-btn" })}${p.changes.length ? btn(p.check.kind === "evals" ? "Run the evals, then apply" : "Try it, then apply", { kind: "primary", icon: "check", data: { act: "try" }, id: "try-btn" }) : ""}${p.share ? btn("Preview the shared change", { kind: "primary", icon: "check", data: { act: "share" }, id: "share-btn" }) : ""}`,
    { icon: "sparkle", wide: true, onOpen: (dlg) => {
      const sync = () => {
        const t = ticks();
        const sel = select(p.changes, t);
        const sum = dlg.querySelector("#summary span:last-child");
        if (sum) sum.textContent = pick.mode === "shared" ? SHARE_SUMMARY : `${summaryLine(sel)} The write still has to load, or nothing is written.`;
        const link = dlg.querySelector("#widen-link");
        if (link) link.textContent = wideningLink(sel);
        // A card is "left out" only when it is left out with another change; an unticked widening card is just unticked.
        for (const c of p.changes) {
          const el = dlg.querySelector(`[data-chg="${c.id}"]`);
          const left = sel.left_out.find((x) => x.id === c.id);
          el.classList.toggle("out", left?.why === "needs");
          el.querySelector("[data-pillbox]").innerHTML = v(pillFor(c, left));
          el.querySelector("[data-needs]").innerHTML = v(needsLine(c, left));
        }
        const tb = dlg.querySelector("#try-btn");
        if (tb) tb.disabled = sel.applying === 0;
        const ab = dlg.querySelector("#again-btn");
        if (ab) ab.lastChild.textContent = ` ${againLabel(p, suggs().length)}`;
      };
      dlg.addEventListener("change", sync);
      dlg.querySelector("#widen-link")?.addEventListener("click", (ev) => {
        ev.preventDefault();
        const id = firstUnticked(p.changes, ticks());
        dlg.querySelector(`#widen-${id ?? p.changes.find((c) => c.widening.length)?.id}`)?.scrollIntoView({ block: "center" });
      });
      sync();
      if (p.share) wireOffer(dlg, pick, sync);
    } });
  if (!r || r.act === "no" || !stillHere()) return;
  if (r.act === "share") {
    const ticks = p.share.automations.filter((c) => !c.origin && r.values[`share-${c.id}`] === true).map((c) => c.id);
    const kept = { mode: "shared", extend: pick.extend, ticks: new Set(ticks) };
    await shareChange(p, { ticks, extend: pick.extend }, { done, back: () => review(a, p, ticked, flow, done, stillHere, kept) });
    return;
  }
  const t = new Set(p.changes.filter((c) => r.values[`tick-${c.id}`] === true).map((c) => c.id));
  if (r.act === "again") {
    const picked = p.suggestions.filter((s) => r.values[`sugg-${s.index}`] === true).map((s) => s.index);
    const w = working(`Change: ${p.name}`, html`<div class="stack">${alert(`Asking ${p.tool} again…`, `Up to 3 minutes${p.max_usd != null ? `, at most ${money(p.max_usd)}` : ""}. Nothing is written.`, "info")}${echo(p.sentence)}</div>`, { id: a.id, sentence: p.sentence });
    try {
      const next = picked.length ? await post(`/change/${p.id}/refine`, { suggestions: picked }) : await post(`/automations/${a.id}/change`, { sentence: p.sentence, flow });
      w();
      if (stillHere()) await review(a, next, new Set(), flow, done, stillHere);
    } catch (e) { w(); if (stillHere()) await failed(a, e.message, p.sentence, flow, done, stillHere); }
    return;
  }
  await tryStep(a, p, t, flow, done, stillHere);
}

const filesChecked = html`<div class="hd">${pill("done", "ok")} Files checked <span class="muted">· unchanged since the preview · they load with the change</span></div>`;

async function tryStep(a, p, ticked, flow, done, stillHere) {
  const evals = p.check.kind === "evals";
  const w = working(`Change: ${p.name}`, html`<div class="stack"><div class="muted">${evals ? "Running the evals on the changed files, before anything is written." : "It has no evals, so one shadow try on a recent real event, before anything is written."}</div>
    <div class="trial">${filesChecked}<div class="hd">${pill("working", "info")} ${evals ? html`Evals on the changed files <span class="muted">· ${plural(p.check.evals, "eval")}</span>` : html`One shadow try${p.check.event ? html` on <b>${p.check.event}</b>` : ""} <span class="muted">· a real event · nothing is sent</span>`}</div></div></div>`, { id: a.id, sentence: p.sentence });
  let t;
  try { t = await post(`/change/${p.id}/try`, { ticked: [...ticked] }); } catch (e) { w(); if (stillHere()) await refused(a, p, ticked, flow, done, stillHere, e); return; }
  w();
  if (!stillHere()) { toast(`The try ${t.passed ? "passed" : "did not pass"}; open ${a.name} and propose again to go on.`, "info"); return; }
  const sel = select(p.changes, ticked);
  const offered = anywayOffered(t, sel);
  const lead = t.kind === "evals" ? "The evals ran on the changed files, before anything is written." : "It has no evals, so one shadow try on a recent real event ran before anything is written.";
  const status = t.passed ? pill(t.kind === "evals" ? "passed" : "succeeded", "ok") : pill("failed", "bad");
  const body = html`<div class="stack"><div class="muted">${lead}</div><div class="trial">
    ${filesChecked}
    <div class="hd">${status} ${t.kind === "evals" ? html`Evals on the changed files <span class="muted">· ${t.after_passed} of ${t.evals.length} passed · was ${t.before_passed}${t.cost_usd != null ? ` · ${money(t.cost_usd)}` : ""}</span>`
      : html`One shadow try${t.event ? html` on <b>${t.event}</b>` : ""} <span class="muted">· a real event · nothing is sent</span>`}</div>
    ${t.kind === "evals" ? tbl(["Eval", "What it checks", "Before", "After", ["Cost", "num"]], t.evals.map((r) => [mono(r.name), r.problem || r.what, r.before == null ? pill("not run", "") : pill(r.before ? "pass" : "fail", r.before ? "ok" : "bad"), pill(r.after ? "pass" : "fail", r.after ? "ok" : "bad"), money(r.cost_usd)])) : ""}
    ${t.shadow?.summary ? html`<div class="pad">${t.shadow.summary}</div>` : ""}
    ${(t.shadow?.drafts || []).map((d) => html`<div class="shadow-draft"><div class="tag-line">${mono(d.action)} · shadow draft${d.to?.length ? ` · to ${d.to.join(", ")}` : ""}</div><div>${d.body}</div></div>`)}
    ${t.kind === "shadow" && t.shadow?.drafts ? html`<div class="muted">Never saved, never sent. The try appears in Runs, marked ${mono("shadow")}.</div>` : ""}
    ${t.passed ? alert("Nothing is written yet.", "Apply writes the exact edit shown, if the files are still as previewed. Undo puts them back.", "info")
      : alert("The try did not pass.", html`${t.why || "At least one eval failed."} The change is not applied.${offered ? " Try again, or apply it without the result; that is recorded as untried." : ""}`, "bad")}
    ${!t.passed && sel.widening_ticked > 0 ? alert("Apply is not offered.", "A widening change is ticked. A widening change must have a passing try, or passing evals. Untick it, or try again.", "warn") : ""}
    ${offered ? check(html`<b>Apply without a passing try.</b> It is recorded as untried in History.`, false, { name: "anyway", a: { "data-anyway": "1" } }) : ""}
  </div></div>`;
  const d = await dialog(`Change: ${p.name}`, body,
    html`${cancel()}${btn("Back to the change", { kind: "quiet", data: { act: "back" } })}${btn("Try again", { icon: "refresh", data: { act: "retry" } })}${t.passed ? btn("Apply", { kind: "primary", icon: "check", data: { act: "apply" } }) : offered ? btn("Apply anyway", { icon: "check", data: { act: "anyway" }, disabled: true, id: "anyway-btn" }) : ""}`,
    { icon: "sparkle", wide: true, onOpen: (dlg) => {
      dlg.querySelector("[data-anyway]")?.addEventListener("change", (e) => { dlg.querySelector("#anyway-btn").disabled = !e.target.checked; });
    } });
  if (!d || d.act === "no" || !stillHere()) return;
  if (d.act === "back") { await review(a, p, ticked, flow, done, stillHere); return; }
  if (d.act === "retry") { await tryStep(a, p, ticked, flow, done, stillHere); return; }
  if (d.act === "anyway" && d.values.anyway !== true) return;
  await applyStep(a, p, ticked, flow, done, stillHere, d.act === "anyway");
}

async function applyStep(a, p, ticked, flow, done, stillHere, anyway) {
  const w = working(`Change: ${p.name}`, html`<div class="stack"><div class="muted">Writing the change: the files are checked once more, written together, and put back if anything would not load.</div></div>`, { id: a.id, sentence: p.sentence, written: true });
  let r;
  try {
    r = await post(`/change/${p.id}/apply`, { ticked: [...ticked], hash: p.hash, anyway });
  } catch (e) { w(); if (stillHere()) await refused(a, p, ticked, flow, done, stillHere, e); return; }
  w();
  // What follows the write is never a reason to say the change was not applied.
  toast(`Changed ${p.name}: ${plural(r.files.length, "file")}. ${r.checked === "untried" ? "Applied untried." : r.checked}`, "ok", { label: "Undo", onClick: () => undo(r.change_id, stillHere, done) });
  if (stillHere()) done?.();
}

/** Undo a change: only the request is inside the try. */
async function undo(id, stillHere, done) {
  try { await post(`/change/${id}/undo`); } catch (e) { toast(`Not undone: ${e.message}`, "bad"); return; }
  toast("Undid the change: the files are as before.", "ok");
  if (stillHere()) done?.();
}

/** A refusal, with its reason from the server's kind (see `refusalPlan`): the files changed (which, and the hashes), the
 *  result would not load, some files could not be put back, or anything else. */
async function refused(a, p, ticked, flow, done, stillHere, e) {
  const plan = refusalPlan(e.kind);
  const sel = select(p.changes, ticked);
  const named = e.message.split(" changed after")[0];
  const [title, text] = e.kind === "stale" ? ["The files changed after this preview, so nothing was applied.", html`${named}: the proposal was made against the first, and the file is now the second. Nothing was written.`]
    : e.kind === "no_load" ? [e.message.replace(/\.? ?Nothing was written\.?$/, "").replace(/, so nothing was written$/, "") + ", so nothing was written.", "The files on disk are exactly as before. No audit entry, no History row."]
    : e.kind === "stuck" ? ["The change was not completed, and some files could not be put back.", e.message]
    : ["Not applied.", e.message];
  const d = await dialog(`Change: ${p.name}`, html`<div class="stack">
    ${alert(title, text, plan.tone)}
    ${plan.again && e.kind === "stale" ? html`<div class="muted">Propose again to base the change on the files as they are now. Your sentence is kept.</div>` : ""}
    ${plan.cards ? html`${p.changes.filter((c) => sel.included.includes(c.id)).map((c) => changeCard(c, ticked, null, true))}<div class="muted">Propose again with a sentence that names something that exists, or add it first (an action under Actions).</div>` : ""}
    ${echo(p.sentence)}</div>`,
    html`${cancel()}${plan.cards ? btn("Actions", { icon: "send", href: "#/actions", data: { act: "no" } }) : ""}${plan.again ? btn("Propose again", { kind: "primary", icon: "refresh", data: { act: "again" } }) : plan.back ? btn("Back to the change", { kind: "quiet", data: { act: "back" } }) : ""}`, { icon: "sparkle", wide: true });
  if (!stillHere()) return;
  if (d?.act === "again") {
    const w = working(`Change: ${p.name}`, html`<div class="stack">${alert(`Asking ${p.tool} again…`, "Up to 3 minutes. Nothing is written.", "info")}${echo(p.sentence)}</div>`, { id: a.id, sentence: p.sentence });
    try { const next = await post(`/automations/${a.id}/change`, { sentence: p.sentence, flow }); w(); if (stillHere()) await review(a, next, new Set(), flow, done, stillHere); } catch (err) { w(); if (stillHere()) await failed(a, err.message, p.sentence, flow, done, stillHere); }
  }
  if (d?.act === "back") await review(a, p, ticked, flow, done, stillHere);
}

/** "View the diff" of a written change. */
async function viewDiff(c) {
  await dialog("The change as written", html`<div class="stack">${echo(c.sentence)}${diff(c.diff)}</div>`, btn("Close", { kind: "quiet", data: { act: "no" } }), { icon: "sparkle", wide: true });
}

/** The card for the automation's last change, with Undo while it is applied. */
export function lastChangeCard(c) {
  if (!c) return "";
  const undone = c.state === "reverted";
  return html`<div class="card" id="change-card"><div class="h">${ic("sparkle")}<b>${undone ? "Change undone" : "Change applied"}</b><span class="muted">${ago(undone ? c.reverted_at : c.applied_at)} ago</span></div>
    <div class="pad stack"><div>${c.sentence}</div>
      ${grid(3, [
        kv("Files", String(c.files.length), c.files.join(", ")),
        kv("Checked first", c.checked === "untried" ? "applied untried" : c.checked, c.cost_usd != null ? money(c.cost_usd) : ""),
        kv("Widening ticked", c.widening_ticked ? String(c.widening_ticked) : "none", `${c.widening_offered} offered${c.widening_offered - c.widening_ticked > 0 ? ", left out" : ""}`),
      ])}
      ${undone ? html`<div class="muted">The files are as they were before the change.</div>` : html`<div class="row-actions">${btn("Undo", { icon: "refresh", kind: "primary", data: { undochange: c.id } })}${btn("View the diff", { kind: "quiet", data: { viewdiff: c.id } })}</div>`}</div>
    <div class="note">Undo puts exactly those lines back, and is refused if the files changed since. It is audited and shown in History.</div></div>`;
}

/** Wire the buttons of [`lastChangeCard`]. */
export function wireUndo(root, c, done) {
  const live = here(root);
  root.querySelectorAll("[data-undochange]").forEach((b) => (b.onclick = () => undo(b.dataset.undochange, live, done)));
  root.querySelectorAll("[data-viewdiff]").forEach((b) => (b.onclick = () => viewDiff(c)));
}
