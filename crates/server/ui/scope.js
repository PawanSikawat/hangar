// Drafts only for its own actions (#23): the automation page's card, and
// Tighten…, which sets `permissions.default` to never and names what the owner
// keeps. The change is previewed (a dry run) for exactly the ticked actions
// and applied with that preview's hash, so what is written is what was shown.

import { api, post } from "./api.js";
import { html, v, card, btn, alert, code, diff, check, checkPill, lnk } from "./components.js";
import { dialog, toast, ago } from "./page.js";

const mono = (s) => html`<span class="mono">${s}</span>`;
const list = (ids) => ids.map((id, i) => html`${i ? (i === ids.length - 1 ? " and " : ", ") : ""}${mono(id)}`);
/** Up to five ids, then "and N more", as Health words it. */
const some = (ids) => (ids.length <= 5 ? list(ids) : html`${ids.slice(0, 5).map((id, i) => html`${i ? ", " : ""}${mono(id)}`)} and ${ids.length - 5} more`);
const diffLines = (text) => diff(text.split("\n").map((l) => [l[0] === "+" || l[0] === "-" ? l[0] : "", l.slice(2)]));

/** The card's body from `GET /automations/:id/scope`. */
export function scopeCard(view) {
  const unnamed = view.actions.map((x) => x.id);
  const refused = view.refused
    ? html`<div class="warn">In the last 90 days: ${view.refused} draft${view.refused === 1 ? "" : "s"} for actions it may not use ${view.refused === 1 ? "was" : "were"} refused${view.last_refused_run ? html` · ${lnk("the latest run", `#/runs/${view.last_refused_run}`)}` : ""}</div>`
    : "";
  if (!unnamed.length) {
    const named = view.named.map((n, i) => html`${i ? ", " : ""}${mono(n.id)} (${n.policy})`);
    const what = view.default === "never"
      ? html`Only the actions its ${mono("permissions")} name${named.length ? html`: ${named}` : ": none"}. Every other action is refused.`
      : html`Its ${mono("permissions")} name every action in actions.yaml.`;
    return card({ icon: "shield", title: "Actions it may draft", aside: checkPill("pass"), id: "scope-card", body: html`<div class="pad stack"><div>${what}</div>${refused}</div>`,
      note: view.refused ? "A run that drafts for an action it may not use may have been steered by what it read; the refused draft is kept on its run." : "" });
  }
  const auto = view.default === "auto";
  const head = auto
    ? html`Its default ${mono("auto")} lets any run carry out ${some(unnamed)} without you.`
    : html`Its default ${mono("approve")} lets any run draft for ${some(unnamed)}, which its permissions never name.`;
  const why = auto ? "A run steered by what it read could act in your name through an action this automation has no business with." : "A draft still waits for you, but a run steered by what it read could fill the Inbox with them.";
  const body = view.offered
    ? html`<div class="pad stack">${alert(head, why, auto ? "bad" : "warn")}${refused}<div class="tune-btns">${btn("Tighten…", { cls: "sm", kind: "primary", icon: "shield", data: { tighten: "1" } })}</div></div>`
    : html`<div class="pad stack">${alert(head, why, auto ? "bad" : "warn")}${refused}<div>Hangar does not offer to change it: ${view.why_not}. To allow only what it names, write:</div>${code(view.write)}</div>`;
  return card({ icon: "shield", title: "Actions it may draft", aside: checkPill("warn"), id: "scope-card", body,
    note: auto
      ? "Tighten sets its default to never and keeps each action you tick at approve, never auto: one a run drafted may have been steered. It only ever narrows; nothing changes until you apply it."
      : "Tighten sets its default to never and keeps each action you tick, with the policy it has now. It only ever narrows; nothing changes until you apply it." });
}

function why(a) {
  if (a.used) return html`its runs drafted it ${a.used} time${a.used === 1 ? "" : "s"}${a.last_used ? html` · last ${ago(a.last_used)}` : ""}`;
  if (a.named_in) return html`named in its ${a.named_in}`;
  return html`<span class="warn">no draft, not named: it will no longer be offered to its agent</span>`;
}

/** Tighten…: tick what to keep, see the exact change, apply it. Resolves to whether it was applied. */
export async function tighten(automation, view) {
  const ticked = (box) => [...box.querySelectorAll("input[type=checkbox]")].filter((c) => c.checked).map((c) => c.name).sort();
  let preview = null;
  const named = view.named.length ? html`<div class="muted">${list(view.named.map((n) => n.id))} ${view.named.length === 1 ? "is" : "are"} named already and keep${view.named.length === 1 ? "s" : ""} ${view.named.length === 1 ? "its policy" : "their policies"}.</div>` : "";
  const body = html`<div class="stack">
    <div>Its default becomes ${mono("never")}. Keep these actions it does not name yet:</div>
    <div class="stack">${view.actions.map((a) => check(html`${mono(a.id)} <span class="muted">· ${why(a)}${a.used || a.named_in ? html` · keeps ${mono(view.kept_policy)}` : ""}</span>`, a.keep, { name: a.id }))}</div>
    ${named}
    <div id="tighten-change" class="stack"><span class="muted">Working out the change…</span></div>
    <div class="muted">Counted from its runs in the last 90 days, never evals, runs that tripped or were flagged, or flagged cases. Audited, and shown in its History.</div></div>`;
  const show = async (box) => {
    const slot = box.querySelector("#tighten-change");
    const go = box.querySelector('[data-act="yes"]');
    go.disabled = true;
    const keep = ticked(box);
    try {
      const p = await post(`/automations/${automation.id}/tighten`, { keep, dry_run: true });
      if (keep.join() !== ticked(box).join()) return; // a newer tick is on its way
      preview = p;
      slot.innerHTML = "";
      slot.insertAdjacentHTML("beforeend", v(html`<div>Hangar rewrites the ${mono("permissions")} of ${mono(p.file)}, one action per line:</div>${diffLines(p.diff)}`));
      go.disabled = false;
    } catch (e) {
      if (keep.join() !== ticked(box).join()) return; // a newer tick is on its way
      preview = null;
      slot.innerHTML = "";
      slot.insertAdjacentHTML("beforeend", v(html`${alert("Hangar cannot make this change.", e.message, "warn")}<div>To allow only what you ticked, write it yourself:</div>${code(view.write)}`));
    }
  };
  const r = await dialog(`Tighten ${automation.name}?`, body,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Tighten", { kind: "primary", icon: "shield", data: { act: "yes" } })}`,
    { icon: "shield", wide: true, onOpen: (box) => { box.addEventListener("change", () => show(box)); show(box); } });
  if (!r || r.act !== "yes" || !preview) return false;
  const keep = Object.entries(r.values).filter(([, on]) => on === true).map(([id]) => id).sort();
  if (keep.join() !== preview.keep.join()) {
    toast("The change shown was for other actions: open Tighten… again", "bad");
    return false;
  }
  try {
    await post(`/automations/${automation.id}/tighten`, { keep, hash: preview.hash });
    toast(`Tightened · ${automation.name} drafts only for its own actions`, "ok");
    return true;
  } catch (e) {
    toast(`No change made: ${e.message}`, "bad");
    return false;
  }
}

/** Fill `slot` with the card and wire Tighten…; `refresh` redraws the page. */
export async function showScope(slot, automation, refresh) {
  if (!slot) return;
  const view = await api(`/automations/${automation.id}/scope`).catch(() => null);
  if (!view) return;
  slot.innerHTML = v(scopeCard(view));
  slot.querySelector("[data-tighten]")?.addEventListener("click", async () => { if (await tighten(automation, view)) refresh(); });
}
