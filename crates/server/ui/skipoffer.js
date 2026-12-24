// "Stop suggesting this here" (#14 slice 17): offered after you turned the
// same kind of suggestion down in a row; Stop shows the exact change first,
// Keep suggesting waits for a new streak, and Undo removes exactly what Stop
// wrote. Shared by the automation page and the Actions page.

import { api, post } from "./api.js";
import { html, btn, alert, diff } from "./components.js";
import { dialog, toast } from "./page.js";

const WHAT = {
  proposals: ["proposing rules", "rules from your edits and rules for steps", "You rejected the last two proposals here."],
  "action.contract": ["suggesting contract rules", "tighter contracts", "You turned down the last three contract suggestions here."],
  "trigger.routine": ["suggesting schedules", "schedule suggestions", "You turned down the last three schedules here."],
  "alerts.digest": ["suggesting digest times", "digest time suggestions", "You turned down the last three digest times."],
  "alerts.quiet": ["suggesting quiet hours", "quiet hours suggestions", "You turned down the last three quiet hours suggestions."],
  "capabilities.connectors": ["suggesting lower connector levels", "lower connector levels", "You turned down the last three connector-level suggestions here."],
};
const what = (o) => WHAT[o.family] || [`suggesting ${o.family}`, o.family, "You turned these down several times in a row."];
const lines = (d) => d.split("\n").filter(Boolean).map((l) => [l[0] === "+" || l[0] === "-" ? l[0] : "", l.replace(/^[+-] ?/, "")]);

/** The offers on one element (`automation:<id>`, `action:<id>`), or [] when none or unreachable. */
export const loadOffers = (element) => api(`/skip-offers?element=${encodeURIComponent(element)}`).catch(() => []);

/** Pending offers as alerts with Stop / Keep suggesting; applied ones with Undo. */
export function offersBlock(offers) {
  return html`${offers.map((o) => o.status === "pending"
    ? html`<div class="pad">${alert(what(o)[2], html`${o.reasons.length ? html`Your reasons: ${o.reasons.map((r, i) => html`${i ? " · " : ""}“${r}”`)}. ` : ""}Hangar can stop ${what(o)[0]} here; everything else it may still suggest.`, "info",
      html`${btn("Keep suggesting", { cls: "sm", data: { skipkeep: o.id } })}${btn(`Stop ${what(o)[0]}…`, { cls: "sm", kind: "primary", icon: "x", data: { skipstop: o.id } })}`)}</div>`
    : html`<div class="pad">Hangar stopped ${what(o)[0]} here after you turned them down (<span class="mono">analyse: skip</span>). ${btn("Undo", { cls: "sm", icon: "refresh", data: { skipundo: o.id } })}</div>`)}`;
}

/** Wire the buttons in `el`; `after()` runs once something changed. */
export function wireOffers(el, offers, after) {
  const byId = (id) => offers.find((o) => o.id === id);
  el.querySelectorAll("[data-skipstop]").forEach((b) => (b.onclick = async () => {
    const o = byId(b.dataset.skipstop);
    try {
      const dry = await post(`/skip-offers/${o.id}/apply`, { dry_run: true });
      const d = await dialog(`Stop ${what(o)[0]} here?`, html`<div>Hangar changes <span class="mono">${dry.file}</span>:</div>${diff(lines(dry.diff))}<div class="muted">Its evidence is still recorded, and anything already applied keeps its Undo. Undo removes exactly ${dry.words.length === 1 ? "this word" : "these words"}.</div>`,
        html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn(`Stop ${what(o)[0]}`, { kind: "primary", icon: "x", data: { act: "yes" } })}`, { icon: "sparkle", wide: true });
      if (d?.act !== "yes") return;
      await post(`/skip-offers/${o.id}/apply`, { hash: dry.hash });
      toast(`Stopped ${what(o)[1]} · saved to ${dry.file}`, "ok");
      after();
    } catch (e) { toast(`Not changed: ${e.message}`, "bad"); after(); }
  }));
  el.querySelectorAll("[data-skipkeep]").forEach((b) => (b.onclick = async () => {
    try { await post(`/skip-offers/${b.dataset.skipkeep}/keep`); toast("Hangar keeps suggesting; it asks again only after a new streak", "ok"); after(); } catch (e) { toast(e.message, "bad"); }
  }));
  el.querySelectorAll("[data-skipundo]").forEach((b) => (b.onclick = async () => {
    try {
      const done = await post(`/skip-offers/${b.dataset.skipundo}/undo`);
      toast(`Undone · ${done.file}`, "ok");
      after();
    } catch (e) { toast(`Not undone: ${e.message}`, "bad"); }
  }));
}
