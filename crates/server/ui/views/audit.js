// The audit log: every outward action, decision and important change.

import { api } from "../api.js";
import { html, v, head, card, tbl, tabs, empty, skelDetail, lnk, code, shortId, btn } from "../components.js";
import { layout, load, hashFor, ago, heldWhileEditing, toast } from "../page.js";
import { serialDraw } from "../redraw.js";
import { onChange } from "../live.js";

const FILTERS = [["Everything", ""], ["Drafts", "draft:"], ["Runs", "run:"], ["Items", "item:"], ["Triggers", "automation:"], ["Knowledge", "knowledge:"]];

function subjectLink(s) {
  const [kind, id] = s.split(":");
  const href = { run: `#/runs/${id}`, item: `#/items/${id}`, draft: `#/inbox/${id}`, automation: `#/automations/${id}`, knowledge: `#/knowledge/${id}`, case: `#/cases/${id}` }[kind];
  const shown = `${kind}:${shortId(id)}`;
  return href ? lnk(shown, href, true, s) : html`<span class="mono" title="${s}">${shown}</span>`;
}

/** One page of the log: the newest rows, then older ones on request. */
const PAGE = 500;

export async function renderAudit(host, params) {
  const { detail } = layout(host, "canvas");
  const subject = params.query.get("subject") || "";
  const url = (before) => {
    const q = new URLSearchParams({ limit: String(PAGE) });
    if (subject) q.set("subject", subject);
    if (before) q.set("before", before);
    return `/audit?${q}`;
  };
  // Rows added by "Load older" (appended below, never replacing), the id of the newest page's last row (where they join it), and whether more remain.
  let older = [];
  let joint = "";
  let more = false;
  let loaded = false;
  const tableRows = (rows) => rows.map((e) => [
    ago(e.at, " ago"), e.actor, html`<span class="mono">${e.action}</span>`, subjectLink(e.subject),
    Object.keys(e.detail || {}).length ? html`<details><summary class="muted">detail</summary>${code(JSON.stringify(e.detail, null, 2), { lang: "json", box: false })}</details>` : "",
  ]);
  // The skeleton is for the first draw only: a live change replaces the rows in place (scroll and open details stay).
  const draw = async (first) => {
    const rows = await load(detail, () => api(url()), { skel: first ? skelDetail(2) : "", what: "the audit log" });
    if (!rows) return;
    // A live redraw reads the newest page again. What was loaded below stays only while it still continues that page:
    // when new rows pushed its joint out, the owner presses Load older again rather than see a gap.
    if (loaded && !rows.some((e) => e.id === joint)) { older = []; loaded = false; }
    const shown = [...rows, ...older];
    if (!loaded) more = rows.length >= PAGE;
    const cut = more || loaded;
    const note = !cut ? "" : more
      ? `Showing the newest ${shown.length} rows. Older rows are kept; Load older adds them below.`
      : `Showing the newest ${shown.length} rows. Nothing older is left.`;
    detail.innerHTML = v(html`
      ${head("Audit log", ["append-only", "stored locally"], "What happened and who did it: runs, proposed and decided drafts (with the exact approved text), item changes, pauses and refreshes.")}
      ${tabs(FILTERS.map(([l, s]) => [l, null, s]), subject, "", { hrefFor: (s) => hashFor("#/audit", { subject: s }) })}
      ${note ? html`<div class="muted" data-cutnote="1">${note}</div>` : ""}
      ${shown.length ? card({ body: tbl([["When", "nw"], "Who", "What", "Subject", "Detail"], tableRows(shown)) }) : empty("Nothing recorded yet.", "", { icon: "audit" })}
      ${more ? html`<div class="row-actions">${btn("Load older", { icon: "plus", data: { older: "1" } })}</div>` : ""}`);
    const button = detail.querySelector("[data-older]");
    if (button) button.onclick = async () => {
      button.disabled = true;
      const last = shown[shown.length - 1];
      try {
        const page = await api(url(last.id));
        if (!loaded) joint = last.id;
        loaded = true;
        older = [...older, ...page];
        more = page.length >= PAGE;
      } catch (e) {
        toast(`Couldn’t load older rows: ${e.message}`, "bad");
        button.disabled = false;
        return;
      }
      await d.run();
    };
  };
  const d = serialDraw(draw, heldWhileEditing(detail));
  await d.run();
  return onChange(["run", "draft", "item", "trigger", "knowledge"], d.live, 1500);
}
