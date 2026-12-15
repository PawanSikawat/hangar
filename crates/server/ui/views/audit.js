// The audit log: every outward action, decision and important change.

import { api } from "../api.js";
import { html, v, head, card, tbl, tabs, empty, skelDetail, lnk, code, shortId } from "../components.js";
import { layout, load, hashFor, ago } from "../page.js";
import { onChange } from "../live.js";

const FILTERS = [["Everything", ""], ["Drafts", "draft:"], ["Runs", "run:"], ["Items", "item:"], ["Triggers", "automation:"], ["Knowledge", "knowledge:"]];

function subjectLink(s) {
  const [kind, id] = s.split(":");
  const href = { run: `#/runs/${id}`, item: `#/items/${id}`, draft: `#/inbox/${id}`, automation: `#/automations/${id}`, knowledge: `#/knowledge/${id}`, case: `#/cases/${id}` }[kind];
  const shown = `${kind}:${shortId(id)}`;
  return href ? lnk(shown, href, true, s) : html`<span class="mono" title="${s}">${shown}</span>`;
}

export async function renderAudit(host, params) {
  const { detail } = layout(host, "canvas");
  const subject = params.query.get("subject") || "";
  const draw = async () => {
    const q = new URLSearchParams({ limit: "500" });
    if (subject) q.set("subject", subject);
    const rows = await load(detail, () => api(`/audit?${q}`), { skel: skelDetail(2), what: "the audit log" });
    if (!rows) return;
    detail.innerHTML = v(html`
      ${head("Audit log", ["append-only", "stored locally"], "What happened and who did it: runs, proposed and decided drafts (with the exact approved text), item changes, pauses and refreshes.")}
      ${tabs(FILTERS.map(([l, s]) => [l, null, s]), subject, "", { hrefFor: (s) => hashFor("#/audit", { subject: s }) })}
      ${rows.length ? card({ body: tbl([["When", "nw"], "Who", "What", "Subject", "Detail"], rows.map((e) => [
        ago(e.at, " ago"), e.actor, html`<span class="mono">${e.action}</span>`, subjectLink(e.subject),
        Object.keys(e.detail || {}).length ? html`<details><summary class="muted">detail</summary>${code(JSON.stringify(e.detail, null, 2), { lang: "json", box: false })}</details>` : "",
      ])) }) : empty("Nothing recorded yet.", "", { icon: "audit" })}`);
  };
  await draw();
  return onChange(["run", "draft", "item", "trigger", "knowledge"], draw, 1500);
}
