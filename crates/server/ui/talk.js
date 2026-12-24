// Talk it through (#86): New… when the owner has only a rough idea. Describe it's one entry point: a sentence goes to
// the server, which drafts at once when nothing important is missing and otherwise starts a conversation. Every turn is
// a no-tools call; what the AI tool says is shown here as text, never run. The checklist beside the chat is Hangar's own
// judgement of the seven parts of a job (clear, assumed, open). Nothing is written until Save, and Save writes it paused.
//
// `h` is what Describe it's dialogs share: `actionTicks(draft)` and `saveDescribed(draft, answer, flow)`.

import { api, post, del } from "./api.js";
import { record } from "./friction.js";
import { html, btn, input, alert, pill, check, code, skelCards, ic } from "./components.js";
import { dialog, toast } from "./page.js";
import { keepSentence } from "./change.js";

const SAY_CANCEL = html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}`;
const money = (x) => `$${x.toFixed(2)}`;
const TONE = { clear: "ok", assumed: "warn", open: "bad" };

/** The cap line, in dollars or in minutes, as the server judged it. */
export function capLine(v) {
  const c = v.cap;
  const used = c.kind === "dollars" ? `${money(c.used)} of ${money(c.limit)}` : `${Math.floor(c.used / 60)} of ${Math.round(c.limit / 60)} minutes`;
  const what = c.kind === "dollars"
    ? html`<b>${used}</b> for the questions · ${v.tool}. The draft adds at most ${money(c.draft_limit)}.`
    : html`<b>${used}</b> of the AI tool's time · ${v.tool} reports no cost, so time bounds it. The draft adds at most ${Math.round(c.draft_limit / 60)} minutes.`;
  return html`<div class="cap-line${c.reached ? " reached" : ""}" data-capline><span>${what}</span><span class="muted">turn ${c.turns} of ${c.turns_max}</span></div>`;
}

const checklist = (v) => html`<div class="checklist" aria-label="What is settled">
  <div class="cl-head"><b>What is settled</b><span class="muted">${v.parts.filter((p) => p.state === "clear").length} of ${v.parts.length} clear</span></div>
  ${v.parts.map((p) => html`<div class="cl-row ${p.state}" data-part="${p.key}"><div class="cl-top">${pill(p.state, TONE[p.state])}<b>${p.label}</b></div>${p.note ? html`<div class="cl-note">${p.note}</div>` : ""}</div>`)}
</div>`;

const bubble = (l) => html`<div class="bubble ${l.who === "you" ? "me" : "hg"}"><div class="who">${l.who === "you" ? "You" : "Hangar"}</div>${l.text.split("\n").map((t) => html`<p>${t}</p>`)}</div>`;

const grounded = (v) => v.grounded.length ? html`<div class="grounded">${v.grounded.map((g) => html`<span class="${g.state === "ready" ? "" : "bad"}" data-grounded="${g.kind}:${g.id}">${ic(g.state === "ready" ? "check" : "alert")} ${g.note}</span>`)}</div>` : "";

/** The latest turn: what Hangar understood, the batch to confirm, the questions, each with its suggested answer. */
function turnBlock(v) {
  const ext = v.extends;
  return html`
    ${v.held_back ? html`<div class="muted" data-heldback>I held back ${v.held_back} ${v.held_back === 1 ? "line" : "lines"} of my own reply because ${v.held_back === 1 ? "it" : "they"} used the tool's internal wording instead of plain words.</div>` : ""}
    ${grounded(v)}
    ${ext ? html`<div class="extends" data-extends="${ext.id}"><div>You already have <b>${ext.name}</b>. This sounds like one more thing for it to do, not a second automation.</div><div class="muted">Hangar would change it with this sentence. You see the exact edit before anything is written:</div><div class="sentence-echo">${ext.change}</div><div class="btns">${btn("Change that automation instead", { kind: "primary", icon: "sparkle", data: { act: "extend-yes" } })}${btn("No, make a new one", { icon: "plus", data: { act: "extend-no" } })}</div></div>` : ""}
    ${v.confirm.length ? html`<div class="confirm" data-confirm><div class="muted">Right so far? Tell me if any of it is off.</div><ul class="tight">${v.confirm.map((c) => html`<li>${c}</li>`)}</ul>${check("Yes, all of that is right", true, { name: "confirm" })}</div>` : ""}
    ${v.questions.map((q, i) => html`<div class="ask"><label>${q.ask}</label>${input(q.suggested, { name: `q${i}`, a: { maxlength: 1000 } })}<div class="help">${q.suggested ? "Suggested: change it, or leave it." : "Your answer."}</div></div>`)}
    ${ext ? "" : html`<div class="ask"><label>${v.questions.length || v.confirm.length ? "Anything else?" : "What would you like to add or change?"}</label>${input("", { name: "say", ph: v.questions.length || v.confirm.length ? "Optional" : "", a: { maxlength: 1000 } })}</div>`}`;
}

/** A dialog with nothing to press but Cancel while a request runs; closing it is the caller's. */
async function working(text) {
  const w = dialog("New automation", html`<div class="stack"><div class="hd">${pill("working", "info")} ${text}</div>${skelCards(1)}</div>`, SAY_CANCEL, { icon: "plus", wide: true });
  const mine = [...document.querySelectorAll(".scrim")].at(-1);
  let ours = false, cancelled = false;
  w.then(() => { if (!ours) cancelled = true; });
  return { cancelled: () => cancelled, close: () => { ours = true; mine?.querySelector('[data-act="no"]')?.click(); } };
}

/** The conversation, one turn at a time. Returns when the owner leaves it (kept), saves, hands off or discards. */
export async function conversation(v, flow, h) {
  for (;;) {
    if (v.status === "drafted" && v.draft) return draftStep(v, flow, h);
    const reached = v.cap.reached;
    const r = await dialog("New automation: talk it through", html`<div class="talk" data-talk="${v.id}">
      <div class="talk-main"><div class="talk-scroll">
        ${v.transcript.map(bubble)}
        ${turnBlock(v)}
        ${v.problem ? alert("The last step did not finish. Nothing was lost.", v.problem, "bad") : ""}
      </div>${capLine(v)}</div>
      <div class="talk-side">${checklist(v)}</div>
    </div>`, html`${btn("Discard", { kind: "quiet", data: { act: "discard" } })}${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Draft it now", { icon: "sparkle", data: { act: "draft" } })}${reached || v.extends ? "" : btn("Send my answers", { kind: "primary", icon: "check", data: { act: "send" } })}`, { icon: "plus", wide: true });
    if (!r || r.act === "no") { toast("The conversation is kept: pick it up from New….", "info"); return; }
    if (r.act === "discard") { await del(`/automations/talk/${v.id}`).catch(() => {}); record("new.abandoned", { entity: flow }); return; }
    if (r.act === "extend-yes") { await handoff(v); return; }
    const w = await working(r.act === "draft" ? "Drafting from what is known" : "Reading your answers");
    try {
      if (r.act === "draft") v = await post(`/automations/talk/${v.id}/draft`, {});
      else if (r.act === "extend-no") v = await post(`/automations/talk/${v.id}/reply`, { decline_extends: true });
      else v = await post(`/automations/talk/${v.id}/reply`, { answers: v.questions.map((_, i) => r.values[`q${i}`] || ""), confirmed: r.values.confirm === true, say: r.values.say || "" });
    } catch (e) {
      w.close();
      toast(`Not sent: ${e.message}`, "bad");
      try { v = await api(`/automations/talk/${v.id}`); } catch { return; }
      continue;
    }
    w.close();
    if (w.cancelled()) { toast("The conversation is kept: pick it up from New….", "info"); return; }
  }
}

/** The end: a summary in words, the file as it will be written, Describe it's checks and what was left open. */
async function draftStep(v, flow, h) {
  const d = v.draft;
  const settled = v.parts.filter((p) => p.state === "clear").length, assumed = v.parts.filter((p) => p.state === "assumed").length;
  const p = await dialog(`New automation: ${d.id}`, html`<div class="stack" data-talk-draft="${v.id}">
    ${d.summary ? html`<div class="summary"><b>In short</b><p>${d.summary}</p></div>` : ""}
    <div class="muted">Settled in the conversation: ${settled} clear, ${assumed} assumed${v.cap.reached ? html`, <b>then the limit was reached</b>` : ""}. Drafted by ${d.tool}${v.cost_usd ? html`, ${money(v.cost_usd)} in all` : ""}. This is the file Hangar will write, as it will load:</div>
    ${code(d.text, { copy: false })}
    ${h.actionTicks(d)}
    ${d.dropped.length ? alert("Hangar left these out; add them yourself if you want them:", html`<ul class="tight">${d.dropped.map((x) => html`<li>${x}</li>`)}</ul>`, "warn") : ""}
    ${d.problem ? alert("This draft cannot be saved.", d.problem, "bad") : html`<div class="muted">It loads. It is saved <b>paused</b>: its first run is yours.</div>`}
  </div>`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${v.cap.reached ? "" : btn("Talk more", { icon: "chat", data: { act: "more" } })}${d.problem ? "" : btn("Save", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "plus", wide: true });
  if (!p || p.act === "no") { toast("The conversation is kept: pick it up from New….", "info"); return; }
  if (p.act === "more") {
    return conversation({ ...v, status: "asking", draft: null, questions: [], confirm: [] }, flow, h);
  }
  await h.saveDescribed(d, p, flow);
}

/** "This extends …": the conversation is over, and the one sentence is in that automation's Change… box. */
async function handoff(v) {
  const e = v.extends;
  await del(`/automations/talk/${v.id}`).catch(() => {});
  keepSentence(e.id, e.change);
  location.hash = `#/automations/${e.id}`;
  toast(`Change… on ${e.name} has your sentence. Look at the exact edit before it is written.`, "info");
}

/** One entry point for the sentence: Hangar drafts at once, or the conversation starts. `forced` is "Talk it through". */
export async function startTalk(text, forced, flow, h) {
  const w = await working(forced ? "Starting the conversation" : "Reading your description");
  let v;
  try {
    v = await post("/automations/talk", { text, talk: forced, flow });
  } catch (e) {
    w.close();
    if (!w.cancelled()) toast(`Not drafted: ${e.message}`, "bad");
    return { failed: true };
  }
  w.close();
  if (w.cancelled()) { record("new.abandoned", { entity: flow }); return { cancelled: true }; }
  await conversation(v, flow, h);
  return { done: true };
}

/** The conversations kept, for New…. */
export const keptTalks = () => api("/automations/talk").catch(() => []);

/** Pick one up. */
export async function pickUp(id, flow, h) {
  let v;
  try { v = await api(`/automations/talk/${id}`); } catch (e) { toast(`Not opened: ${e.message}`, "bad"); return; }
  await conversation(v, flow, h);
}

export const discardTalk = (id) => del(`/automations/talk/${id}`).catch(() => {});
