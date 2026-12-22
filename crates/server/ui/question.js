// A question Hangar asks, with its recommended answer, the reason and the effect (#46). One block
// for every page that asks something: the Inbox, a run, an automation, Health. It only draws what
// the engine decided (`question` in the API: the choices, `recommended`, `reason`, and per choice
// the `effect` and whether it `widens`); nothing is computed here. Imports only components.js, so
// the mockups use this very file. Answering is `question-bind.js`.

import { html, btn, pill } from "./components.js";

/**
 * The block for `question`: the recommendation and why, what it does, one button per choice (the
 * recommended one first and primary), and what each other choice does. Only the choices in `has`
 * (the page's handlers) are drawn; a recommendation for a choice the page cannot do is dropped.
 * `compact` (a row among several, on an automation's page) leaves the other choices' effects to
 * their buttons' tooltips. `suspended` (a sentence) says the recommendation does not apply to what is on
 * screen now (a rule being edited): nothing is recommended, no key is offered, the choices stay clickable.
 */
export function questionBlock(q, has = null, { compact = false, suspended = "" } = {}) {
  if (!q) return "";
  const choices = q.choices.filter((c) => !has || has.includes(c.id));
  if (!choices.length) return "";
  const rec = suspended ? undefined : choices.find((c) => c.id === q.recommended);
  const others = choices.filter((c) => c !== rec);
  const widens = (c) => (c.widens ? html`${pill("widens", "warn")} ` : "");
  return html`<section class="q${rec ? " has-rec" : ""}${compact ? " compact" : ""}" data-q-kind="${q.kind}" aria-label="Question and recommended answer">
    <div class="q-head">${rec ? html`<span class="q-tag">Recommended</span><b>${rec.label}</b>${q.reason ? html`<span class="q-why">${q.reason}</span>` : ""}` : suspended ? html`<span class="q-tag none">Not recommended</span><span class="q-why">${suspended}</span>` : html`<span class="q-tag none">No recommendation</span><span class="q-why">Hangar has nothing to base one on: nothing is chosen for you.</span>`}</div>
    ${rec ? html`<div class="q-effect">${widens(rec)}${rec.effect}</div>` : ""}
    <div class="q-btns">${choices.map((c) => btn(c.label, { kind: c === rec ? "primary" : "", cls: compact ? "sm" : "", title: compact ? c.effect : "", data: { q: c.id }, kbd: suspended ? "" : c === rec ? "⏎" : String(choices.indexOf(c) + 1) }))}</div>
    ${others.length && !compact ? html`<ul class="q-others">${others.map((c) => html`<li><b>${c.label}</b> ${widens(c)}${c.effect}</li>`)}</ul>` : ""}
  </section>`;
}

/** The block for the choices `handlers` can carry out. */
export const questionOf = (q, handlers, opts) => questionBlock(q, Object.keys(handlers), opts);
