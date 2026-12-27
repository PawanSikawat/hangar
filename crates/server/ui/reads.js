// What a run may read (#69): the card on Health (what recent runs read outside their grants, the offer to
// grant it, the switch) and the dialogs behind its buttons. Every change shows its exact lines first.

import { api, post } from "./api.js";
import { html, btn, card, tbl, pill, diff, alert } from "./components.js";
import { dialog, toast } from "./page.js";
import { ONCE_NOTE, hasOnce, onceList, onceSwitch } from "./reads-once.js";

const TOOL_WHY = (t) => (t.verified ? pill("verified") : html`<span class="warn">not yet</span> <span class="muted">${t.why || ""}</span>`);

/** The server's change text (`- old` / `+ new` lines) as the diff component takes it. */
export const diffLines = (text) => String(text).split("\n").filter(Boolean).map((l) => (/^[+-] /.test(l) ? [l[0], l.slice(2)] : ["", l]));

/** The card; `report` is GET /health/reads, or `{ error }` when it could not be made. */
export function readsCard(report) {
  if (report.error) {
    return card({
      icon: "shield", title: "What a run may read", id: "reads-card",
      body: html`<div class="pad">${alert("What recent runs read could not be worked out.", report.error, "bad", btn("Try again", { cls: "sm", icon: "refresh", data: { "reads-retry": "1" } }))}</div>`,
    });
  }
  const granted = report.reads === "granted";
  const rows = report.automations.map((a) => {
    const none = a.runs_looked_at === 0;
    const gone = a.unreadable ? ` · ${a.unreadable} run${a.unreadable === 1 ? "" : "s"} could not be read` : "";
    return [
      html`<b>${a.id}</b><div class="sub2">${none ? "no runs to look at" : `${a.runs_looked_at} recent run${a.runs_looked_at === 1 ? "" : "s"} looked at`}${gone}</div>`,
      none
        ? html`<span class="muted">${a.unreadable ? "No run could be read" : "No runs yet"}: nothing is known about what it reads.</span>`
        : a.outside.length || a.stays_denied.length || (a.named_once || []).length
          ? html`<div class="rd-list">${a.outside.map((o) => html`<div><span class="mono">${o.path}</span> <span class="muted">${o.folder ? "folder" : "file"} · ${o.runs} of ${a.runs_looked_at} runs</span></div>`)}${a.more ? html`<div class="muted">and ${a.more} more, offered once these are granted</div>` : ""}${a.stays_denied.length ? html`<div class="muted">Also tried ${a.stays_denied.map((d) => html`<span class="mono">${d}</span> `)}: refused whatever is granted (secrets, Hangar's state).</div>` : ""}${(a.named_once || []).length ? onceList(a.named_once) : ""}</div>`
          : html`<span class="muted">nothing outside its grants</span>`,
      a.outside.length ? btn("Add these read grants…", { cls: "sm", icon: "plus", data: { "read-grants": a.id } }) : "",
    ];
  });
  const tools = report.tools.length ? html`<div class="pad"><b>AI tools</b> ${tbl(["Tool", "Used by", "Can run on granted"], report.tools.map((t) => [t.name, t.used_by.length ? t.used_by.join(", ") : html`<span class="muted">none</span>`, TOOL_WHY(t)]))}</div>` : "";
  return card({
    icon: "shield", title: "What a run may read", id: "reads-card",
    right: html`${pill(granted ? "granted" : "open")}${btn(granted ? "Switch back to open…" : "Switch to granted…", { cls: "sm", data: { "reads-switch": granted ? "open" : "granted" } })}`,
    body: html`<div class="pad">${granted
      ? html`<b>Granted:</b> a run reads only its workspace, its grants, the knowledge it links, its automation folder and what its tool needs. The autopilot print covers what a run is given; the contents of writable grants, the programs and the AI tool's own process are left out on purpose.`
      : html`<b>Open:</b> a run reads anything Hangar does not deny, so a file no grant names can change what it does without changing the autopilot print. <b>Granted</b> closes that.`}</div>
      ${rows.length ? tbl(["Automation", granted ? "Read recently, now refused" : "Read recently, outside its grants", ""], rows) : ""}${hasOnce(report.automations) ? html`<div class="pad muted rd-once-note">${ONCE_NOTE}</div>` : ""}${tools}`,
    note: report.caveat,
  });
}

/** Wire the card's buttons inside `root`; `refresh` redraws after a change. */
export function bindReads(root, report, refresh) {
  root.querySelectorAll("[data-reads-retry]").forEach((b) => { b.onclick = () => refresh(); });
  if (report.error) return;
  root.querySelectorAll("[data-read-grants]").forEach((b) => { b.onclick = () => offerGrants(b.dataset.readGrants, report, refresh); });
  root.querySelectorAll("[data-reads-switch]").forEach((b) => { b.onclick = () => switchReads(b.dataset.readsSwitch, refresh); });
}

/** "Add these read grants": the exact lines, then write them, with Undo for the change. */
export async function offerGrants(id, report, refresh) {
  const a = report.automations.find((x) => x.id === id);
  if (!a) return false;
  const paths = a.outside.map((o) => o.path);
  let preview;
  try {
    preview = await post(`/automations/${id}/read-grants`, { paths, dry_run: true });
  } catch (e) {
    toast(`No change made: ${e.message}`, "bad");
    return false;
  }
  const seen = a.outside.map((o) => html`<div><span class="mono">${o.path}</span> <span class="muted">· it read this in ${o.runs} of its last ${a.runs_looked_at} runs</span></div>`);
  const ok = await dialog(`Add these read grants to ${id}?`, html`<div class="stack"><span>This changes <span class="mono">${preview.file}</span>. Each line lets its runs read that path, read-only:</span>${diff(diffLines(preview.diff))}<div class="stack">${seen}</div><span class="muted">Undo is offered right after.</span></div>`,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn(`Add ${paths.length} read grant${paths.length === 1 ? "" : "s"}`, { kind: "primary", icon: "plus", data: { act: "yes" } })}`, { icon: "shield", wide: true });
  if (!ok || ok.act !== "yes") return false;
  try {
    const done = await post(`/automations/${id}/read-grants`, { paths }, preview.seen);
    const undo = done.audit ? { label: "Undo", onClick: async () => { try { await post(`/automations/${id}/read-grants/undo`, { audit: done.audit }); toast("Put back", "ok"); await refresh(); } catch (e) { toast(`Not undone: ${e.message}`, "bad"); } } } : null;
    toast(`Saved to ${done.file}; the next run can read ${paths.length === 1 ? "it" : "them"}`, "ok", undo);
    await refresh();
    return true;
  } catch (e) {
    toast(`No change made: ${e.message}`, "bad");
    return false;
  }
}

/** The switch: who would lose what, which tools cannot run on it yet, the exact line. */
export async function switchReads(to, refresh) {
  let p;
  try {
    p = await post("/settings/reads", { to, dry_run: true });
  } catch (e) {
    toast(`No change made: ${e.message}`, "bad");
    return false;
  }
  const lose = p.would_lose.length
    ? alert(`${p.would_lose.length} automation${p.would_lose.length === 1 ? "" : "s"} would lose access to what they read recently:`, html`${p.would_lose.map((a) => html`<div><b>${a.id}</b>: ${a.outside.map((o) => o.path).join(", ")}</div>`)}`, "warn")
    : "";
  const blocked = p.blocked_tools.length
    ? alert(`${p.blocked_tools.map((t) => t.name).join(", ")} cannot run on granted yet:`, html`${p.blocked_tools.map((t) => html`<div>${t.name}: ${t.why || "not verified"}</div>`)}<div>Its automations are blocked until it has passed (AI tools, Verify safety); nothing runs with less confinement.</div>`, "warn")
    : "";
  const unknown = (p.no_runs || []).length
    ? alert(`${p.no_runs.join(", ")} ${p.no_runs.length === 1 ? "has" : "have"} not run yet:`, "nothing is known about what they read, so this cannot say what they would lose.", "warn")
    : "";
  const once = onceSwitch(p.named_once);
  const clean = !p.would_lose.length && !p.blocked_tools.length && !(p.no_runs || []).length && !(p.named_once || []).length;
  const note = to === "granted"
    ? (p.would_lose.length ? html`<span class="muted">Grant them first (Add these read grants), or accept that their next runs are refused these files. Reads Hangar cannot see (what a program opens itself) are not in this list.</span>`
      : clean ? html`<div class="sub2 ok">No recent run read anything outside its grants, and every AI tool in use passed Verify safety's reads line.</div><span class="muted">Reads Hangar cannot see (what a program opens itself) are not in this check.</span>`
        : html`<span class="muted">No automation with runs loses a read Hangar can see. Reads Hangar cannot see (what a program opens itself) are not in this check.</span>`)
    : html`<span class="muted">Runs read anything not denied again, as before.</span>`;
  const ok = await dialog(to === "granted" ? "Switch this home to reads: granted?" : "Switch this home back to reads: open?", html`<div class="stack"><span>This changes <span class="mono">${p.file}</span>:</span>${diff(diffLines(p.diff))}${lose}${blocked}${unknown}${once}${note}</div>`,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn(to === "granted" ? "Switch to granted" : "Switch to open", { kind: "primary", icon: "shield", data: { act: "yes" } })}`, { icon: "shield", wide: true });
  if (!ok || ok.act !== "yes") return false;
  try {
    await post("/settings/reads", { to }, p.seen);
    toast(to === "granted" ? "Reads are granted: runs read only what they are given" : "Reads are open again", "ok");
    await refresh();
    return true;
  } catch (e) {
    toast(`No change made: ${e.message}`, "bad");
    return false;
  }
}

export const loadReads = () => api("/health/reads").catch((e) => ({ error: e.message || String(e) }));
