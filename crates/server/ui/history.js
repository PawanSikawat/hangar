// History (#14 slice 18): the changes made through Hangar to an automation's
// files, or to actions.yaml, newest first: who, the change in words (plain
// text), where it came from, and how it did where Hangar measures it.

import { api, post } from "./api.js";
import { html, v, raw, tbl, pill, lnk, btn, alert } from "./components.js";
import { ago, toast } from "./page.js";
import { once } from "./fixall.js";

const FOLD = raw('<svg class="i" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>');
const WHO = { you: () => pill("you"), auto: () => pill("Hangar · auto: low", "info"), startup: () => pill("finished at startup", "warn"), hangar: () => pill("Hangar") };
const FROM = { proposal: (id) => lnk("a proposal", `#/inbox/${id}`), suggestion: (id) => lnk("a suggestion", `#/inbox/${id}`), run: (id) => lnk("a run it stopped", `#/runs/${id}`) };

function rowsOf(h, named) {
  return h.rows.map((r) => [
    (WHO[r.by] || WHO.hangar)(),
    html`${named ? html`<b>${r.name}</b>: ` : ""}${r.what}${r.undo ? html` ${btn("Undo", { cls: "sm", icon: "refresh", data: { "fixall-hist": r.undo[1], "fixall-batch": r.undo[0] } })}` : ""}<div class="sub2">${ago(r.at)} ago${r.from ? html` · from ${FROM[r.from[0]](r.from[1])}` : ""}${r.file ? html` · <span class="mono">${r.file}</span>` : ""}</div>`,
    r.since ? html`<span class="${r.since[1]}">${r.since[0]}</span>` : html`<span class="muted">not measured</span>`,
  ]);
}

/** Fill `slot` with the History fold for `path` (`/automations/<id>/history` or `/actions/history`). */
export async function showHistory(slot, path, { named = false, aside = "changes made through Hangar, newest first", open = false } = {}) {
  if (!slot) return;
  let h;
  try { h = await api(path); } catch (e) {
    slot.innerHTML = v(html`<details class="card fold" id="history-card" open><summary class="h">${FOLD}<b>History</b><span class="muted">${aside}</span></summary><div class="pad">${alert("The history could not be loaded.", e.message, "bad")}</div></details>`);
    return;
  }
  const rows = rowsOf(h, named);
  const body = h.rows.length
    ? html`${h.chain_broken ? html`<div class="pad">${alert("The audit log's chain is broken.", "This history may not be trustworthy: see Health.", "bad")}</div>` : ""}${tbl(["By", "Change", "Since"], rows)}<div class="pad">${h.more ? btn("Older…", { cls: "sm", data: { older: "1" } }) : ""} <span class="muted">Edits you make in an editor are not recorded here. Undo and Revert stay on their own cards.</span></div>`
    : html`<div class="empty-line">No changes made through Hangar yet. Edits you make in an editor are not recorded here.</div>`;
  slot.innerHTML = v(html`<details class="card fold" id="history-card" ${open ? "open" : ""}><summary class="h">${FOLD}<b>History</b><span class="muted">${aside}</span></summary>${body}</details>`);
  // A fix of Fix all safe (#74) can be undone from its row while it is still applied: the file goes back exactly, or is kept and named.
  // Delegated, so rows added by "Older…" work too; `onclick` is replaced on each draw, never stacked.
  slot.onclick = async (e) => {
    const b = e.target.closest("[data-fixall-hist]");
    if (!b || b.disabled) return;
    // The same one-request-at-a-time guard as the Health card: every Undo button, here and there, is locked while one runs.
    // The server announces the change, so an open Health page draws its card again by itself.
    await once(async () => {
      try {
        const u = await post("/health/fix-all/undo", { batch: b.dataset.fixallBatch, fix: b.dataset.fixallHist });
        if (u.kept) toast(`Kept as it is: ${u.results.find((r) => !r.undone)?.why || "the file changed since the fix"}`, "warn");
        else toast("Undone: the file is as before", "ok");
      } catch (e) { toast(e.status ? `Not undone: ${e.message}` : "Could not confirm what was undone: the row below shows where it stands.", e.status ? "bad" : "warn"); }
      await showHistory(slot, path, { named, aside, open: slot.querySelector("details")?.open });
    });
  };
  const older = slot.querySelector("[data-older]");
  let last = h.rows[h.rows.length - 1];
  if (older) older.onclick = async () => {
    let more;
    try { more = await api(`${path}?before=${encodeURIComponent(last.id)}`); } catch (e) { toast(`Older changes could not be loaded: ${e.message}`, "bad"); return; }
    const tbody = slot.querySelector("tbody");
    tbody?.insertAdjacentHTML("beforeend", v(html`${rowsOf(more, named).map((cells) => html`<tr>${cells.map((c) => html`<td>${c}</td>`)}</tr>`)}`));
    last = more.rows[more.rows.length - 1] || last;
    if (!more.more) older.remove();
  };
}
