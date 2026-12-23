// Change… (#83): one sentence in the automation's Definition card; the default AI tool proposes the exact edit to
// the automation's own files. The box, the proposal (a reason per change, widening marked with its own tick,
// suggestions apart), the try (the evals, or one shadow try), Apply and Undo. Hangar's server decides every rule:
// this draws what it says, and mirrors its arithmetic (`change-select.js`) so the summary follows a tick at once.

import { api, post } from "./api.js";
import { record } from "./friction.js";
import { html, v, btn, alert, pill, tbl, check, field, diff, ic, raw } from "./components.js";
import { dialog, toast, ago } from "./page.js";
import { select, summaryLine, wideningLink, firstUnticked, costLine, againLabel, anywayOffered } from "./change-select.js";

const mono = (t) => html`<span class="mono">${t}</span>`;
const flowId = () => `chg-${[...crypto.getRandomValues(new Uint8Array(6))].map((b) => b.toString(16).padStart(2, "0")).join("")}`;
const echo = (s) => html`<div class="sentence-echo">${s}</div>`;
const cancel = () => btn("Cancel", { kind: "quiet", data: { act: "no" } });
const money = (n) => (n != null ? `$${n.toFixed(2)}` : "");

const evidenceLine = (e) => html`<b>${e.runs} run${e.runs === 1 ? "" : "s"}</b> from the last ${e.days} days: your decisions on them first (${e.edited} draft${e.edited === 1 ? "" : "s"} edited, ${e.rejected} rejected with a reason, ${e.dropped} finding${e.dropped === 1 ? "" : "s"} dropped, ${e.rerun_notes} re-run${e.rerun_notes === 1 ? "" : "s"} with a note), then ${e.failures + e.refused} failure${e.failures + e.refused === 1 ? "" : "s"} and refused command${e.refused === 1 ? "" : "s"}, then their summaries as outside data.`;

/** The Change… box inside the Definition card: one sentence, what the tool is given, and what it costs. */
export async function openChangeBox(slot, a, done) {
  if (!slot) return;
  if (slot.innerHTML.trim()) { slot.innerHTML = ""; return; }
  let b;
  try { b = await api(`/automations/${a.id}/change`); } catch (e) { toast(e.message, "bad"); return; }
  const flow = flowId();
  record("change.opened", { entity: flow });
  slot.innerHTML = v(html`<div class="changebox stack">
    ${field("What should change?", html`<textarea class="area sans" rows="3" name="sentence" maxlength="1000" placeholder="Also post a short summary to the team channel."></textarea>`, {
      help: html`Hangar asks your default AI tool, <b>${b.tool}</b>, with no tools: ${costLine(b)}. It reads only this automation's own files and a summary of recent runs. Nothing is written until you apply.`,
    })}
    <div class="muted">It is given ${evidenceLine(b.evidence)}</div>
    <div class="row-actions">${btn("Propose the change", { kind: "primary", icon: "sparkle", data: { propose: "1" } })}${btn("Cancel", { kind: "quiet", data: { cancelbox: "1" } })}</div>
  </div>`);
  const area = slot.querySelector("textarea");
  area.focus();
  slot.querySelector("[data-cancelbox]").onclick = () => { slot.innerHTML = ""; };
  slot.querySelector("[data-propose]").onclick = async () => {
    const sentence = area.value.trim();
    if (!sentence) { toast("Say what should change in a sentence first.", "warn"); return; }
    await propose(a, sentence, flow, done, () => { slot.innerHTML = ""; });
  };
}

async function propose(a, sentence, flow, done, closeBox) {
  let p;
  try {
    toast(`Asking for a proposal… (up to 3 minutes)`, "info");
    p = await post(`/automations/${a.id}/change`, { sentence, flow });
  } catch (e) {
    await failed(e.message, sentence);
    return;
  }
  closeBox?.();
  await review(a, p, new Set(), flow, done);
}

async function failed(message, sentence) {
  const empty = message.startsWith("Nothing to change");
  const d = await dialog("Change", html`<div class="stack">${alert(empty ? "Nothing to change." : "Couldn't propose a change.", message.replace(/^Nothing to change: /, ""), empty ? "warn" : "bad")}${echo(sentence)}</div>`,
    html`${cancel()}`, { icon: "sparkle", wide: true });
  return d;
}

const FOLD = raw('<svg class="i" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>');
const evidenceFold = (e) => html`<details class="card fold"><summary class="h">${FOLD}<b>What Hangar looked at</b><span class="muted">${e.runs} runs · ${e.days} days</span></summary><div class="pad stack">
  ${tbl(["Order", "Evidence", "Count"], e.rows.map(([o, w, n]) => [o, w, String(n)]))}
  <div class="muted">Sent to the tool as one prompt; the call has no tools and cannot read anything else. Run summaries and event text may be cited as a reason; never as the cause of a change.</div></div></details>`;

function changeCard(c, ticked, left) {
  const wide = c.widening.length > 0;
  return html`<div class="chg${wide ? " widening" : ""}${left ? " out" : ""}" data-chg="${c.id}"${wide ? raw(` id="widen-${c.id}"`) : ""}>
    <div class="hd"><b>${c.id}. ${c.title}</b>${wide ? pill("widening", "warn") : left ? pill("left out", "") : ""}</div>
    ${diff(c.diff)}
    <div class="why"><b>Why</b> ${c.why || "—"}${c.evidence.length ? html` <span class="muted">· ${c.evidence.map((e) => (e === "S" ? "your sentence" : e)).join(" · ")}</span>` : ""}</div>
    ${left?.why === "needs" ? html`<div class="why warn">Left out with change ${left.needs}: it only makes sense with it.</div>` : ""}
    ${c.widening.map((w, i) => html`<div class="widen-tick">${check(html`<b>I allow this:</b> ${w.words}`, ticked.has(c.id), { name: `tick-${c.id}`, a: { "data-tick": c.id } })}</div>`)}
  </div>`;
}

function proposalBody(p, ticked) {
  const sel = select(p.changes, ticked);
  const leftOf = (id) => sel.left_out.find((l) => l.id === id);
  const anyWiden = p.changes.some((c) => c.widening.length);
  return html`<div class="stack">
    <div class="muted">Proposed by ${p.tool}${p.cost_usd != null ? ` for ${money(p.cost_usd)}` : ""} from your sentence and your recent runs. This is the exact edit to <b>this automation's own files</b>. Hangar has changed nothing yet.</div>
    ${echo(p.sentence)}
    ${p.changes.length ? p.changes.map((c) => changeCard(c, ticked, leftOf(c.id))) : alert("No change in the diff.", "Everything the tool noticed is a suggestion below.", "info")}
    ${p.notes.length ? alert("Hangar did not offer some of what the tool proposed.", html`<ul class="tight">${p.notes.map((n) => html`<li>${n}</li>`)}</ul>`, "warn") : ""}
    ${p.changes.length ? html`<div id="summary" class="apply-sum">${ic("info")}<span>${summaryLine(sel)} The write still has to load, or nothing is written.</span></div>` : ""}
    ${anyWiden ? alert("Some changes widen what this automation may do.", "Each is off until you tick it, one tick for each. An unticked change is left out of what is written; it is never applied silently, and no tick is remembered for next time.", "warn") : ""}
    <div class="stack"><div><b>Suggestions</b> <span class="muted">· noticed, not asked for. Never part of the diff above. Tick one and Hangar asks again with it added to your sentence.</span></div>
      ${p.suggestions.length ? p.suggestions.map((s) => html`<div class="sugg">${check(s.text, false, { name: `sugg-${s.index}`, a: { "data-sugg": String(s.index) } })}<div class="sub2 muted">${s.why}${s.run_text_only ? html` <span class="warn">· from run text only: never in the diff</span>` : ""}</div></div>`) : html`<div class="muted">None.</div>`}
    </div>
    ${evidenceFold(p.evidence)}
    <div class="muted">${p.check.kind === "evals" ? html`Before it is applied, its <b>${p.check.evals} eval${p.check.evals === 1 ? "" : "s"}</b> run on the changed files${p.check.max_usd != null ? ` (at most ${money(p.check.max_usd)} on ${p.tool})` : ""}.`
      : p.check.event ? html`It has <b>no evals</b>. Before it is applied, Hangar tries the change once on a recent real event: <b>${p.check.event}</b>. It only drafts; nothing is sent.`
      : html`It has <b>no evals</b> and no recent run to try the change on, so applying it will be untried, and only after you confirm.`} Preview ${mono(p.hash.slice(0, 8))} of the files as they are now.</div>
  </div>`;
}

/** The proposal dialog: ticks update the summary at once; the server works them out again on every step. */
async function review(a, p, ticked, flow, done) {
  const ticks = () => new Set([...document.querySelectorAll("[data-tick]")].filter((x) => x.checked).map((x) => x.dataset.tick));
  const suggs = () => [...document.querySelectorAll("[data-sugg]")].filter((x) => x.checked).map((x) => Number(x.dataset.sugg));
  const sel0 = select(p.changes, ticked);
  const r = await dialog(`Change: ${p.name}`, proposalBody(p, ticked),
    html`${p.changes.length ? html`<a class="lnk apply-link" href="#" id="widen-link">${wideningLink(sel0)}</a>` : ""}${cancel()}${btn("Propose again", { icon: "refresh", data: { act: "again" }, id: "again-btn" })}${p.changes.length ? btn(p.check.kind === "evals" ? "Run the evals, then apply" : "Try it, then apply", { kind: "primary", icon: "check", data: { act: "try" }, id: "try-btn" }) : ""}`,
    { icon: "sparkle", wide: true, onOpen: (dlg) => {
      const sync = () => {
        const t = ticks();
        const sel = select(p.changes, t);
        const sum = dlg.querySelector("#summary span:last-child");
        if (sum) sum.textContent = `${summaryLine(sel)} The write still has to load, or nothing is written.`;
        const link = dlg.querySelector("#widen-link");
        if (link) link.textContent = wideningLink(sel);
        dlg.querySelectorAll("[data-chg]").forEach((el) => {
          const l = sel.left_out.find((x) => x.id === el.dataset.chg);
          el.classList.toggle("out", !!l && !el.classList.contains("widening-ticked"));
        });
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
    } });
  if (!r || r.act === "no") return;
  const t = new Set(p.changes.filter((c) => r.values[`tick-${c.id}`] === true).map((c) => c.id));
  if (r.act === "again") {
    const picked = p.suggestions.filter((s) => r.values[`sugg-${s.index}`] === true).map((s) => s.index);
    try {
      toast("Asking again… (up to 3 minutes)", "info");
      const next = picked.length ? await post(`/change/${p.id}/refine`, { suggestions: picked }) : await post(`/automations/${a.id}/change`, { sentence: p.sentence, flow });
      await review(a, next, new Set(), flow, done);
    } catch (e) { await failed(e.message, p.sentence); }
    return;
  }
  await tryStep(a, p, t, flow, done);
}

async function tryStep(a, p, ticked, flow, done) {
  toast(p.check.kind === "evals" ? "Running the evals on the changed files…" : "Trying the change on a recent real event…", "info");
  let t;
  try { t = await post(`/change/${p.id}/try`, { ticked: [...ticked] }); } catch (e) { await refused(a, p, ticked, flow, done, e); return; }
  const sel = select(p.changes, ticked);
  const offered = anywayOffered(t, sel);
  const lead = t.kind === "evals" ? "The evals ran on the changed files, before anything is written." : "It has no evals, so one shadow try on a recent real event ran before anything is written.";
  const status = t.passed ? pill(t.kind === "evals" ? "passed" : "succeeded", "ok") : pill("failed", "bad");
  const body = html`<div class="stack"><div class="muted">${lead}</div><div class="trial">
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
    html`${cancel()}${btn("Back to the change", { kind: "quiet", data: { act: "back" } })}${t.passed ? btn("Apply", { kind: "primary", icon: "check", data: { act: "apply" } }) : offered ? btn("Apply anyway", { icon: "check", data: { act: "anyway" }, disabled: true, id: "anyway-btn" }) : ""}`,
    { icon: "sparkle", wide: true, onOpen: (dlg) => {
      dlg.querySelector("[data-anyway]")?.addEventListener("change", (e) => { dlg.querySelector("#anyway-btn").disabled = !e.target.checked; });
    } });
  if (!d || d.act === "no") return;
  if (d.act === "back") { await review(a, p, ticked, flow, done); return; }
  if (d.act === "anyway" && d.values.anyway !== true) return;
  await applyStep(a, p, ticked, flow, done, d.act === "anyway");
}

async function applyStep(a, p, ticked, flow, done, anyway) {
  try {
    const r = await post(`/change/${p.id}/apply`, { ticked: [...ticked], hash: p.hash, anyway });
    toast(`Changed ${p.name}: ${r.files.length} file${r.files.length === 1 ? "" : "s"}. ${r.checked === "untried" ? "Applied untried." : r.checked}`, "ok");
    done?.();
  } catch (e) { await refused(a, p, ticked, flow, done, e); }
}

/** A refusal, with its reason: the files changed, the result would not load, or the server said no. */
async function refused(a, p, ticked, flow, done, e) {
  const stale = e.status === 409 && /changed after/.test(e.message);
  const noLoad = /would not load/.test(e.message);
  const title = stale ? "The files changed after this preview, so nothing was applied." : noLoad ? "With this change the automation would not load, so nothing was written." : "Not applied.";
  const d = await dialog(`Change: ${p.name}`, html`<div class="stack">
    ${alert(title, html`${stale ? "" : e.message}${noLoad ? html`<div class="muted">The files on disk are exactly as before. No audit entry, no History row.</div>` : ""}`, noLoad ? "bad" : "warn")}
    ${stale ? html`<div class="muted">Propose again to base the change on the files as they are now. Your sentence is kept.</div>` : ""}
    ${echo(p.sentence)}</div>`,
    html`${cancel()}${stale || noLoad ? btn("Propose again", { kind: "primary", icon: "refresh", data: { act: "again" } }) : btn("Back to the change", { kind: "quiet", data: { act: "back" } })}`, { icon: "sparkle", wide: true });
  if (d?.act === "again") { try { await review(a, await post(`/automations/${a.id}/change`, { sentence: p.sentence, flow }), new Set(), flow, done); } catch (err) { await failed(err.message, p.sentence); } }
  if (d?.act === "back") await review(a, p, ticked, flow, done);
}

/** The card for the automation's last change, with Undo while it is applied. */
export function lastChangeCard(c, onUndo) {
  if (!c) return "";
  const undone = c.state === "reverted";
  return html`<div class="card" id="change-card"><div class="h">${ic("sparkle")}<b>${undone ? "Change undone" : "Change applied"}</b><span class="muted">${ago(undone ? c.reverted_at : c.applied_at)} ago</span></div>
    <div class="pad stack"><div>${c.sentence}</div>
      <div class="muted">${c.files.map((f) => mono(f))} · ${c.included === c.total ? "every change" : `${c.included} of ${c.total} changes`} · ${c.checked === "untried" ? "applied untried" : c.checked}${c.cost_usd != null ? ` · ${money(c.cost_usd)}` : ""} · widening offered ${c.widening_offered}, ticked ${c.widening_ticked}</div>
      ${undone ? html`<div class="muted">The files are as they were before the change.</div>` : html`<div class="row-actions">${btn("Undo", { icon: "refresh", kind: "primary", data: { undochange: c.id } })}</div>`}</div>
    <div class="note">Undo puts exactly those lines back, and is refused if the files changed since. It is audited and shown in History.</div></div>`;
}

/** Wire the Undo button of [`lastChangeCard`]. */
export function wireUndo(root, done) {
  root.querySelectorAll("[data-undochange]").forEach((b) => (b.onclick = async () => {
    try {
      await post(`/change/${b.dataset.undochange}/undo`);
      toast("Undid the change: the files are as before.", "ok");
      done?.();
    } catch (e) { toast(`Not undone: ${e.message}`, "bad"); }
  }));
}
