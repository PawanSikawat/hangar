// Why an automation does (not) run (#29): one line under its title, from
// Hangar's own records. The first reason it will not fire on its own (or
// that Run is refused), or when it runs next and whether that run will be
// blocked; the last run beside it; the other reasons on request.

import { api, post } from "./api.js";
import { html, v, ic, btn, lnk, label } from "./components.js";
import { ago, toast } from "./page.js";

const ICON = { ok: "clock", plain: "play", warn: "pause", bad: "alert" };
// The last line drawn per automation: a page redraw shows it at once, so the
// line never blinks out while the fresh one loads.
const lastDrawn = new Map();
// One refresh a minute while its page is open: the disk and budgets change
// without a live event.
let timer = null;

const ACT = { resume: ["Resume", "play"], resume_all: ["Resume all", "play"], check: ["Check again", "refresh"], poll: ["Poll now", "refresh"] };

/** Fill `host` with the line for automation `id`; `changed` redraws the page. */
export async function showWhy(host, id, changed) {
  if (!host) return;
  if (lastDrawn.has(id)) host.innerHTML = lastDrawn.get(id);
  clearTimeout(timer);
  timer = setTimeout(() => { if (host.isConnected) showWhy(host, id, changed); }, 60000);
  let w;
  try {
    w = await api(`/automations/${id}/why`);
  } catch (e) {
    host.innerHTML = v(html`<div class="why-line why-bad">${ic("alert")}<span>Hangar could not tell why: ${e.message}</span></div>`);
    return;
  }
  if (!host.isConnected) return;
  const last = w.last_run && !(w.href || "").endsWith(w.last_run.id)
    ? html` <span class="muted">· ${lnk(html`Last run ${ago(w.last_run.at, " ago")}: ${label(w.last_run.status)}`, `#/runs/${w.last_run.id}`)}</span>` : "";
  const more = w.more.length ? html` <button type="button" class="linkish muted" data-why-more>and ${w.more.length} more</button>` : "";
  const action = w.act ? btn(ACT[w.act][0], { cls: "sm", icon: ACT[w.act][1], data: { whyact: w.act } })
    : w.href ? lnk(w.href.startsWith("#/runs/") ? "Open the run" : "Open Health", w.href) : "";
  host.innerHTML = v(html`<div class="why-line why-${w.tone}" id="why-line">${ic(ICON[w.tone])}<span>${w.line}${last}${more}</span>${action ? html`<span class="why-act">${action}</span>` : ""}</div><ul class="why-more" hidden>${w.more.map((m) => html`<li>${m}</li>`)}</ul>`);
  lastDrawn.set(id, host.innerHTML);
  host.querySelector("[data-why-more]")?.addEventListener("click", (e) => {
    const list = host.querySelector(".why-more");
    list.hidden = !list.hidden;
    e.currentTarget.textContent = list.hidden ? `and ${w.more.length} more` : "fewer";
  });
  host.querySelector("[data-whyact]")?.addEventListener("click", async () => {
    try {
      if (w.act === "resume") { await post(`/automations/${id}/pause`, { paused: false }); toast("Resumed", "ok"); }
      if (w.act === "resume_all") { await post("/pause", { paused: false }); toast("Resumed everything", "ok"); }
      if (w.act === "check") { await post(`/automations/${id}/health`); toast("Checked again", "ok"); }
      if (w.act === "poll") { const runs = await post(`/automations/${id}/poll`); toast(runs.length ? `${runs.length} new run(s)` : "No new events", "info"); }
    } catch (e) { toast(e.message, "bad"); }
    changed();
  });
}
