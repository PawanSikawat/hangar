// Action items: everything someone has to do, from runs or captured by hand.
//
// Built for few clicks: the check button completes an item, every field edits
// in place, and the keyboard covers the rest (shown under the list).

import { api, patchJson, post, del } from "../api.js";
import {
  html, raw, ic, v, row, stats, tabs, dhead, head, card, kv, grid, btn, ibtn, input, select, empty, skelRows, skelDetail,
  pri, own, itemStatus, cp, lnk, label, PRIORITIES, OWNERS, ITEM_STATUSES, meta, chip, ticks, safeHref,
} from "../components.js";
import { layout, load, patch, setQuery, hashFor, ago, dialog, confirmAction, toast, pageKeys, currentRow, heldWhileEditing } from "../page.js";
import { onChange } from "../live.js";
import { setCrumbs, capture } from "../shell.js";
import { fmtDue } from "../utils.js";
import { md } from "../md.js";
import { latestAsk } from "../redraw.js";

/** One POSIX shell argument that the shell passes as written: single-quoted,
 *  so `$(…)`, backticks and `$VAR` in agent-written text never run when the
 *  owner pastes it (#40 WEB-F02); control characters (but newlines and tabs)
 *  dropped, and a leading `-` kept from reading as an option. */
export function shellArg(text) {
  const clean = String(text).replace(/[\u0000-\u0008\u000b-\u001f\u007f]/g, "");
  const safe = clean.startsWith("-") ? ` ${clean}` : clean;
  return `'${safe.replaceAll("'", "'\\''")}'`;
}

const TABS = [
  ["Mine", "mine", { owner: "me", status: "open,in_progress,blocked" }],
  ["Agent", "agent", { owner: "agent", status: "open,in_progress,blocked" }],
  ["Waiting", "waiting", { owner: "someone", status: "open,in_progress,blocked" }],
  ["All open", "open", { status: "open,in_progress,blocked" }],
  ["Resolved", "resolved", { status: "done,dropped" }],
];
/** The command that runs a prompt non-interactively, per AI tool. */
const TOOL_CMD = { claude: "claude -p", codex: "codex exec", antigravity: "agy -p" };
/** The owner's default AI tool, from the settings; null when they cannot be read. */
const defaultTool = async () => (await api("/meta").catch(() => null))?.settings?.default_agent || null;
const NEXT_STATUS = { open: "in_progress", in_progress: "done", blocked: "in_progress", done: "open", dropped: "open" };

export async function renderItems(host, params) {
  const { list, detail, select: selectPane } = layout(host, "split");
  let p = params;
  let items = [];

  // Old links say `tab=claude`; the owner is `agent` now.
  const tab = () => TABS.find((t) => t[1] === ({ claude: "agent" }[p.query.get("tab")] || p.query.get("tab") || "mine")) || TABS[0];
  const cmd = TOOL_CMD[await defaultTool()] || "";
  const listQuery = () => {
    const q = new URLSearchParams(tab()[2]);
    for (const k of ["priority", "tag", "q"]) if (p.query.get(k)) q.set(k, p.query.get(k));
    q.set("limit", "500");
    return q;
  };
  const itemHref = (id) => hashFor(`#/items/${id}`, p.query);

  list.innerHTML = v(html`
    <div class="list-top"></div>
    <div class="list-search"></div>
    <div class="rows" role="list"></div>
    <div class="keys"><span><kbd>j</kbd><kbd>k</kbd>move</span><span><kbd>d</kbd>done</span><span><kbd>s</kbd>next status</span><span><kbd>1</kbd><kbd>2</kbd><kbd>3</kbd>priority</span><span><kbd>x</kbd>drop</span><span><kbd>t</kbd>triage</span><span><kbd>c</kbd>capture</span></div>`);
  const top = list.querySelector(".list-top");
  const search = list.querySelector(".list-search");
  const rowsEl = list.querySelector(".rows");

  function renderSearch() {
    search.innerHTML = v(html`${input(p.query.get("q") || "", { ph: "Search titles and detail", icon: "search", name: "q", type: "search" })}${p.query.get("tag") ? html`<div class="active-f" style="margin-top:8px">${chip(html`#${p.query.get("tag")}`, "x", { "data-remove": "tag", role: "button" })}</div>` : ""}`);
    const box = search.querySelector("input");
    box.oninput = () => setQuery({ q: box.value }, { replace: true });
    search.querySelectorAll("[data-remove]").forEach((c) => (c.onclick = () => setQuery({ [c.dataset.remove]: "" })));
  }

  function renderTop() {
    const t = tab();
    const counts = PRIORITIES.map((pr) => items.filter((i) => i.priority === pr).length);
    const on = PRIORITIES.indexOf(p.query.get("priority") || "");
    const pending = TABS.map(([l, key]) => [l, null, key]);
    patch(top, html`${tabs(pending, t[1], ibtn("plus", { title: "Capture an item (c)", data: { capture: "1" } }), { hrefFor: (key) => hashFor("#/items", { tab: key }) })}
      ${stats(PRIORITIES.map((pr, i) => [label(pr), counts[i], pr === "required" && counts[i] ? "bad" : "", pr]), on)}`);
    top.querySelector("[data-capture]").onclick = () => capture();
    top.querySelectorAll(".stats [data-q]").forEach((c) => (c.onclick = () => setQuery({ priority: p.query.get("priority") === c.dataset.q ? "" : c.dataset.q })));
  }

  function rowFor(i) {
    const resolved = i.status === "done" || i.status === "dropped";
    const lead = html`<button type="button" class="lead-btn" data-done="${i.id}" title="${resolved ? "Reopen" : "Mark done (d)"}" aria-label="${resolved ? "Reopen" : "Mark done"}">${ic(i.status === "dropped" ? "x" : "check")}</button>`;
    const due = i.due ? fmtDue(i.due) : "";
    const facts = [
      pri(i.priority),
      own(i.owner),
      i.status !== "open" ? label(i.status) : "",
      i.triage.state === "pending" ? "triaging…" : "",
      ...i.tags.slice(0, 3).map((t) => `#${t}`),
    ];
    const r = row(lead, raw(`<a href="${itemHref(i.id)}">${v(i.title)}</a>`), due ? html`<span class="${due.includes("late") ? "bad" : ""}">${due}</span>` : ago(i.created_at), meta(facts.filter(Boolean)), { on: i.id === p.id, id: i.id });
    return raw(v(r).replace('class="row', `class="row item${resolved ? " done" : ""}${i.status === "dropped" ? " dropped" : ""}`));
  }

  function renderRows() {
    if (!items.length) {
      const t = tab()[1];
      const msg = { mine: "Nothing on your plate.", agent: "Nothing waiting for the agent.", waiting: "Not waiting on anyone.", open: "No open action items.", resolved: "Nothing resolved yet." }[t];
      const filtered = ["q", "tag", "priority"].some((k) => p.query.get(k));
      patch(rowsEl, filtered
        ? empty("No items match.", "Clear the search or the filter.", { icon: "todo" })
        : empty(msg, t === "resolved" ? "" : "Capture one with c, or let an automation propose them.", { icon: "todo" }));
      return;
    }
    patch(rowsEl, items.map(rowFor));
  }

  const asked = latestAsk();
  async function refreshList() {
    const fresh = asked();
    const answer = await api(`/items?${listQuery()}`);
    if (!fresh()) return;
    items = answer;
    renderTop();
    renderRows();
  }

  rowsEl.addEventListener("click", async (e) => {
    const b = e.target.closest("[data-done]");
    if (b) {
      e.preventDefault();
      e.stopPropagation();
      const it = items.find((x) => x.id === b.dataset.done);
      if (it) await setStatus(it, it.status === "done" || it.status === "dropped" ? "open" : "done");
      return;
    }
    const r = e.target.closest(".row");
    if (r && !e.target.closest("a")) location.hash = itemHref(r.dataset.id);
  });
  rowsEl.addEventListener("dblclick", (e) => { const r = e.target.closest(".row"); if (r) location.hash = itemHref(r.dataset.id); });

  async function change(id, body, okText = "") {
    try {
      const updated = await patchJson(`/items/${id}`, body);
      items = items.map((x) => (x.id === id ? updated : x));
      renderRows();
      if (id === p.id) renderDetail(updated);
      if (okText) toast(okText);
      return updated;
    } catch (e) {
      toast(e.message, "bad");
      return null;
    }
  }

  async function setStatus(it, status) {
    if (status === "dropped") return drop(it);
    if (status === "blocked") {
      const r = await dialog("What is it blocked on?", html`${input(it.blocked_on || "", { name: "blocked_on", ph: "A maintainer's reply, a release, …" })}`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Mark blocked", { kind: "primary", data: { act: "yes" } })}`, { icon: "pause" });
      if (!r || r.act !== "yes") return;
      return change(it.id, { status, blocked_on: r.values.blocked_on || null });
    }
    return change(it.id, { status }, status === "done" ? "Done" : "");
  }

  async function drop(it) {
    const r = await dialog("Drop this item?", html`<div>Dropping records that you decided not to do it. Say why, for later.</div>${input("", { name: "reason", ph: "Reported upstream already, not worth it, …" })}`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Drop", { kind: "primary", data: { act: "yes" } })}`, { icon: "x" });
    if (!r || r.act !== "yes") return;
    if (!r.values.reason.trim()) return toast("A reason is needed to drop an item", "warn");
    return change(it.id, { status: "dropped", drop_reason: r.values.reason });
  }

  /** You changed what triage set on an item you captured (#14 slice 8). */
  const changedByYou = (it) => !it.run_id && !it.automation_id && ((it.triage?.set_priority && it.triage.set_priority !== it.priority) || (it.triage?.set_owner && it.triage.set_owner !== it.owner));

  /** A case reminder from a lifecycle (#14 slice 6): the engine's own item. */
  const isReminder = (it) => it.tags.includes("hangar") && it.title.startsWith("Check on a case open") && ["open", "in_progress", "blocked"].includes(it.status);

  async function tooEarly(it) {
    try {
      const r = await post(`/items/${it.id}/too-early`);
      toast(r.suggestion
        ? `Noted: too early on ${r.cases} cases. Hangar suggests reminding after ${r.suggestion.to} days: see the Inbox.`
        : r.cases < r.needed ? `Noted: too early. ${r.cases} of ${r.needed} cases so far.` : "Noted: too early.", "ok");
      renderDetail(r.item);
      await refreshList();
    } catch (e) { toast(e.message, "bad"); }
  }

  async function edit(it) {
    const r = await dialog("Edit item", html`<div class="form one" style="padding:0">
        <div class="field"><label>Title</label>${input(it.title, { name: "title" })}</div>
        <div class="field"><label>Detail</label><textarea class="area sans" name="detail" rows="5">${it.detail}</textarea></div>
        <div class="field"><label>How (for a person)</label><textarea class="area sans" name="how" rows="4">${it.how || ""}</textarea></div>
        <div class="field"><label>Prompt (for the AI tool)</label><textarea class="area sans" name="prompt" rows="4">${it.prompt || ""}</textarea></div>
        <div class="field"><label>Source link</label>${input(it.source_url || "", { name: "source_url", ph: "https://…" })}</div>
      </div>`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Save", { kind: "primary", data: { act: "yes" } })}`, { icon: "edit", wide: true });
    if (!r || r.act !== "yes") return;
    const val = (k) => (r.values[k].trim() ? r.values[k] : null);
    return change(it.id, { title: r.values.title, detail: r.values.detail, how: val("how"), prompt: val("prompt"), source_url: val("source_url") }, "Saved");
  }

  function renderDetail(it) {
    if (!it) {
      detail.innerHTML = v(empty("Select an item", "Or press c to capture a new one.", { icon: "todo" }));
      return;
    }
    setCrumbs(["Work", { label: "Action items", href: hashFor("#/items", { tab: p.query.get("tab") || "" }) }, it.title]);
    const statusSeg = html`<span class="seg" role="group" aria-label="Status">${ITEM_STATUSES.map((s) => html`<span class="${s === it.status ? "on" : ""}" data-status="${s}" role="button" tabindex="0">${label(s)}</span>`)}</span>`;
    const priSeg = html`<span class="seg" role="group" aria-label="Priority">${PRIORITIES.map((s, n) => html`<span class="${s === it.priority ? "on" : ""}" data-priority="${s}" role="button" tabindex="0" title="${n + 1}">${label(s)}</span>`)}</span>`;
    const triage = it.triage || {};
    const triageNote = triage.state === "pending" ? html`<span class="muted">Triaging…</span>`
      : triage.state === "done" ? html`<span class="muted">Triaged${triage.confidence != null ? ` (${Math.round(triage.confidence * 100)}% sure)` : ""}${triage.rules ? ` with your rules (${triage.rules})` : ""}: ${triage.rationale || ""}${changedByYou(it) ? html` <span class="info">You changed what it set (see ${lnk("Settings → Triage", "#/settings")}).</span>` : ""}</span>`
      : triage.state === "failed" ? html`<span class="bad">Triage failed: ${ticks(triage.error || "")}</span>` : "";
    const promptCmd = it.prompt && cmd ? `${cmd} ${shellArg(it.prompt)}` : "";
    detail.innerHTML = v(html`
      ${dhead(html`<span class="chipset">${btn("Edit", { icon: "edit", cls: "sm", data: { edit: "1" }, kbd: "e" })}${btn("Triage", { icon: "sparkle", cls: "sm", data: { triage: "1" }, kbd: "t" })}${isReminder(it) ? btn("Too early", { icon: "clock", cls: "sm", data: { early: "1" }, kbd: "w" }) : ""}</span>`,
        html`${it.source_url ? btn("Source", { icon: "ext", cls: "sm", href: it.source_url, kbd: "o" }) : ""}${btn("Drop", { icon: "x", cls: "sm", data: { drop: "1" }, kbd: "x" })}${btn("", { icon: "trash", cls: "sm quiet", data: { delete: "1" }, title: "Delete" })}`,
        { href: hashFor("#/items", p.query), label: "Items" })}
      ${head(it.title, [pri(it.priority), own(it.owner), itemStatus(it.status), it.due ? fmtDue(it.due) : "", html`created ${ago(it.created_at, " ago")}`], it.detail ? "" : "")}
      ${triageNote ? html`<div>${triageNote}</div>` : ""}
      ${card({ title: "Status and priority", body: html`<div class="pad chipset">${statusSeg}${priSeg}${it.status === "blocked" && it.blocked_on ? html`<span class="muted">blocked on ${it.blocked_on}</span>` : ""}${it.status === "dropped" && it.drop_reason ? html`<span class="muted">dropped: ${it.drop_reason}</span>` : ""}</div>` })}
      ${card({ title: "Owner, due date and tags", body: grid(3, [
        kv("Owner", select(OWNERS.map((o) => [o, { me: "Me", agent: "Agent", automation: "An automation", someone: "Someone else" }[o]]), it.owner, { name: "owner" })),
        kv("Due", html`<input class="input" type="date" name="due" value="${it.due || ""}">`),
        kv("Tags", html`<span class="chipset">${it.tags.map((t) => html`<a class="chip" href="${hashFor("#/items", { tab: "open", tag: t })}">#${t}</a>`)}${input("", { name: "tag", ph: "add ↵" })}</span>`),
      ]) })}
      ${it.detail ? card({ title: "Detail", body: html`<div class="md">${md(it.detail)}</div>` }) : ""}
      ${it.how ? card({ icon: "user", title: "How to do it", body: html`<div class="md">${md(it.how)}</div>` }) : ""}
      ${isReminder(it) ? card({ icon: "clock", title: "Was this reminder too early?", id: "too-early-card",
        body: html`<div class="pad">If waiting longer was fine, click <b>Too early</b>. When you say so for three different cases of <span class="mono">${it.automation_id || "its automation"}</span> while it reminds after the same number of days, Hangar suggests a week more in the Inbox; nothing changes until you click Change there. This case is reminded again one week later.</div>`,
        note: "Only your own click counts: new messages on the thread, runs and triage never do." }) : ""}
      ${it.prompt ? card({ icon: "terminal", title: "Prompt for the AI tool", right: promptCmd ? btn(`Copy as a ${cmd} command`, { icon: "copy", cls: "sm", data: { copy: promptCmd } }) : "", body: html`<div class="code box" style="margin:12px 16px;white-space:pre-wrap">${it.prompt}${cp(it.prompt)}</div>` }) : ""}
      ${card({ title: "Where it came from", body: grid(3, [
        kv("Run", it.run_id ? lnk("open the run", `#/runs/${it.run_id}`) : "captured by hand"),
        kv("Automation", it.automation_id ? lnk(it.automation_id, `#/automations/${it.automation_id}`) : "—"),
        kv("Source", it.source_url ? lnk(it.source_url, it.source_url) : "—"),
      ]) })}`);
    const tagBox = detail.querySelector('input[name="tag"]');
    tagBox.onkeydown = (e) => { if (e.key === "Enter" && tagBox.value.trim()) change(it.id, { add_tags: [tagBox.value] }); };
    detail.querySelectorAll("[data-status]").forEach((s) => (s.onclick = () => setStatus(it, s.dataset.status)));
    detail.querySelectorAll("[data-priority]").forEach((s) => (s.onclick = () => change(it.id, { priority: s.dataset.priority })));
    detail.querySelector('select[name="owner"]').onchange = (e) => change(it.id, { owner: e.target.value });
    detail.querySelector('input[name="due"]').onchange = (e) => change(it.id, { due: e.target.value || null });
    detail.querySelector("[data-edit]").onclick = () => edit(it);
    detail.querySelector("[data-triage]").onclick = () => retriage(it);
    detail.querySelector("[data-drop]").onclick = () => drop(it);
    const early = detail.querySelector("[data-early]");
    if (early) early.onclick = () => tooEarly(it);
    detail.querySelector("[data-delete]").onclick = async () => {
      if (!(await confirmAction("Delete this item?", "It is removed for good. To keep a record, drop it instead.", { label: "Delete", danger: true }))) return;
      await del(`/items/${it.id}`);
      toast("Deleted");
      location.hash = hashFor("#/items", p.query);
    };
  }

  async function retriage(it) {
    try { renderDetail(await post(`/items/${it.id}/triage`)); toast("Triaging it", "info"); } catch (e) { toast(e.message, "bad"); }
  }

  async function showDetail() {
    selectPane(!!p.id);
    if (!p.id) return renderDetail(null);
    const want = p.id;
    const it = await load(detail, () => api(`/items/${want}`), { skel: skelDetail(3), what: "this item" });
    // Another item was opened meanwhile: this answer is stale (#40 WEB-F08).
    if (it && p.id === want) renderDetail(it);
  }

  // Shortcuts act on the highlighted row, else the open item.
  const target = () => {
    const id = currentRow()?.dataset.id || p.id;
    return items.find((x) => x.id === id);
  };
  const stopKeys = pageKeys({
    d: () => { const it = target(); if (it) setStatus(it, it.status === "done" ? "open" : "done"); },
    s: () => { const it = target(); if (it) setStatus(it, NEXT_STATUS[it.status]); },
    1: () => { const it = target(); if (it) change(it.id, { priority: "required" }); },
    2: () => { const it = target(); if (it) change(it.id, { priority: "recommended" }); },
    3: () => { const it = target(); if (it) change(it.id, { priority: "optional" }); },
    x: () => { const it = target(); if (it) drop(it); },
    t: () => { const it = target(); if (it) retriage(it); },
    e: () => { const it = target(); if (it) edit(it); },
    o: () => { const it = target(); const u = it && safeHref(it.source_url); if (u && u !== "#") window.open(u, "_blank", "noopener"); },
    b: () => { const it = target(); if (it) setStatus(it, "blocked"); },
    w: () => { const it = target(); if (it && isReminder(it)) tooEarly(it); },
  });

  renderSearch();
  rowsEl.innerHTML = v(skelRows(6));
  await load(rowsEl, refreshList, { what: "action items" });
  await showDetail();
  // The open item is not redrawn under a tag, due date or owner being
  // edited (#40 WEB-F04); the redraw waits until the edit is over.
  const refreshDetail = heldWhileEditing(detail);
  const stopLive = onChange(["item"], async (c) => {
    await refreshList();
    if (p.id && (!c || !c.id || c.id === p.id)) {
      await refreshDetail(async () => {
        try { renderDetail(await api(`/items/${p.id}`)); } catch { /* deleted */ }
      });
    }
  });

  return {
    async update(next) {
      const listChanged = ["tab", "priority", "tag", "q"].some((k) => (next.query.get(k) || "") !== (p.query.get(k) || ""));
      p = next;
      if (listChanged) {
        if (document.activeElement?.name !== "q") renderSearch();
        await refreshList();
      } else renderRows();
      await showDetail();
    },
    teardown() { stopKeys(); stopLive(); },
  };
}

