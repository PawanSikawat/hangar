import {
  view, layout, top, html, raw, v, ic, row, stats, tabs, dhead, head, card, kv, grid, btn, ibtn, input, select, empty, skelRows, skelDetail,
  pri, own, itemStatus, lnk, meta, chip, tag, PRIORITIES, OWNERS, ITEM_STATUSES, label, keys, dialog, dialogActions, toasts,
} from "../mock.js";
import { ITEMS } from "../data.js";

const TABS = [["Mine", "mine"], ["Agent", "agent"], ["Waiting", "waiting"], ["All open", "open"], ["Resolved", "resolved"]];
const OPEN = (i) => !["done", "dropped"].includes(i.status);
const FILTER = {
  mine: (i) => i.owner === "me" && OPEN(i),
  agent: (i) => i.owner === "agent" && OPEN(i),
  waiting: (i) => i.owner === "someone" && OPEN(i),
  open: OPEN,
  resolved: (i) => !OPEN(i),
};

function rowFor(i, on, kb) {
  const resolved = !OPEN(i);
  const lead = html`<button type="button" class="lead-btn" title="${resolved ? "Reopen" : "Mark done (d)"}">${ic(i.status === "dropped" ? "x" : "check")}</button>`;
  const facts = [pri(i.priority), own(i.owner), i.status !== "open" ? label(i.status) : "", i.triaging ? "triaging…" : "", ...i.tags.slice(0, 3).map((t) => `#${t}`)];
  const r = row(lead, html`<a href="#">${i.title}</a>`, i.due ? html`<span class="${i.due.includes("late") ? "bad" : ""}">${i.due}</span>` : i.age, meta(facts.filter(Boolean)), { on, id: i.id });
  return raw(v(r).replace('class="row', `class="row item${resolved ? " done" : ""}${i.status === "dropped" ? " dropped" : ""}${kb ? " kb" : ""}`));
}

function listPane(tab, { sel = "", kb = "", q = "", priority = "", tag = "", items = null, triaging = "" } = {}) {
  let rows = (items || ITEMS).filter(FILTER[tab]).map((i) => (i.id === triaging ? { ...i, triaging: true } : i));
  if (priority) rows = rows.filter((i) => i.priority === priority);
  if (tag) rows = rows.filter((i) => i.tags.includes(tag));
  if (q) rows = rows.filter((i) => i.title.toLowerCase().includes(q.toLowerCase()));
  const counts = PRIORITIES.map((p) => rows.filter((i) => i.priority === p).length);
  const msg = { mine: "Nothing on your plate.", agent: "Nothing waiting for the agent.", waiting: "Not waiting on anyone.", open: "No open action items.", resolved: "Nothing resolved yet." }[tab];
  return html`
    <div class="list-top">${tabs(TABS.map(([l, k]) => [l, null, k]), tab, ibtn("plus", { title: "Capture an item (c)" }), { hrefFor: () => "#" })}
      ${stats(PRIORITIES.map((p, n) => [label(p), counts[n], p === "required" && counts[n] ? "bad" : "", p]), PRIORITIES.indexOf(priority))}</div>
    <div class="list-search">${input(q, { ph: "Search titles and detail", icon: "search", type: "search" })}${tag ? html`<div class="active-f" style="margin-top:8px">${chip(`#${tag}`, "x")}</div>` : ""}</div>
    <div class="rows" role="list">${rows.length ? rows.map((i) => rowFor(i, i.id === sel, i.id === kb)) : empty(q || tag || priority ? "No items match." : msg, q || tag || priority ? "Clear the search or the filter." : tab === "resolved" ? "" : "Capture one with c, or let an automation propose them.", { icon: "todo" })}</div>
    ${keys([["j k", "move"], ["d", "done"], ["s", "next status"], ["1 2 3", "priority"], ["x", "drop"], ["t", "triage"]])}`;
}

const TRIAGE = {
  done: html`<div><span class="muted">Triaged (85% sure) with your rules (3a9f): you are the reviewer of record and only you can re-run the tests on your machine.</span></div>`,
  corrected: html`<div><span class="muted">Triaged (70% sure) with your rules (3a9f): set priority required. You changed it to optional: noted under Settings → Triage.</span></div>`,
  pending: html`<div><span class="muted">${ic("sparkle")} Triaging…</span></div>`,
  failed: html`<div><span class="bad">Triage failed: claude exited 1 (not logged in). Set owner and priority yourself, or retry with t.</span></div>`,
};

/** A case reminder (#14 slice 6): Too early tells Hangar the wait was fine. */
function reminderPane(i) {
  return html`
    ${dhead(html`<span class="chipset">${btn("Done", { icon: "check", cls: "sm", kbd: "d" })}${btn("Too early", { icon: "clock", cls: "sm", kbd: "w" })}</span>`,
      html`${btn("Open the case", { icon: "ext", cls: "sm", kbd: "o" })}${btn("Drop", { icon: "x", cls: "sm", kbd: "x" })}`, { href: "#", label: "Items" })}
    ${head(i.title, [pri(i.priority), own(i.owner), itemStatus(i.status), `created ${i.age} ago`, tag("from the lifecycle")])}
    ${card({ title: "Detail", body: html`<div class="md"><p>Its lifecycle says it is done when the [MERGED] is posted or the pull request is closed; nothing has happened on it for 15 days (the limit is 14).</p></div>` })}
    ${card({ icon: "user", title: "How to do it", body: html`<div class="md"><p>Close the case if it is done (with why), or leave it open to keep following it.</p></div>` })}
    ${card({ icon: "clock", title: "Was this reminder too early?", body: html`<div class="pad">If waiting longer was fine, click <b>Too early</b>. When you say so for three different cases of <span class="mono">pr-review</span> while it reminds after 14 days, Hangar suggests 21 days in the Inbox; nothing changes until you click Change there. This case is reminded again one week later.</div>`,
      note: "Only your own click counts: new messages on the thread, runs and triage never do." })}`;
}

function detailPane(i, { triage = "done", typing = "", tool = "claude -p" } = {}) {
  if (i.reminder) return reminderPane(i);
  const seg = (vals, cur, key) => html`<span class="seg" role="group">${vals.map((s, n) => html`<span class="${s === cur ? "on" : ""}" role="button" title="${key === "priority" ? n + 1 : ""}">${label(s)}</span>`)}</span>`;
  const prompt = "Re-run PR #412's tests with Python 3.13 using the pr-checks skill; report only what differs from the Python 3.12 run.";
  return html`
    ${dhead(html`<span class="chipset">${btn("Edit", { icon: "edit", cls: "sm", kbd: "e" })}${btn("Triage", { icon: "sparkle", cls: "sm", kbd: "t" })}</span>`,
      html`${btn("Source", { icon: "ext", cls: "sm", kbd: "o" })}${btn("Drop", { icon: "x", cls: "sm", kbd: "x" })}${btn("", { icon: "trash", cls: "sm quiet", title: "Delete" })}`,
      { href: "#", label: "Items" })}
    ${head(i.title, [pri(i.priority), own(i.owner), itemStatus(i.status), i.due || "", `created ${i.age || "3h"} ago`])}
    ${TRIAGE[triage]}
    ${card({ title: "Status and priority", body: html`<div class="pad chipset">${seg(ITEM_STATUSES, i.status, "status")}${seg(PRIORITIES, i.priority, "priority")}${i.status === "blocked" ? html`<span class="muted">blocked on the author's reply</span>` : ""}</div>` })}
    ${card({ title: "Owner, due date and tags", body: grid(3, [
      kv("Owner", select(OWNERS.map((o) => [o, { me: "Me", agent: "Agent", automation: "An automation", someone: "Someone else" }[o]]), i.owner)),
      kv("Due", html`<input class="input" type="date" value="2026-12-15">`),
      kv("Tags", html`<span class="chipset">${i.tags.map((t) => html`<a class="chip" href="#">#${t}</a>`)}${input(typing, { ph: "add ↵" })}</span>`),
    ]) })}
    ${card({ title: "Detail", body: html`<div class="md"><p>The run passed on Python 3.12. The PR description says Python 3.13 is now supported, and nobody on the thread has checked it yet.</p></div>` })}
    ${card({ icon: "user", title: "How to do it", body: html`<div class="md"><ol><li>Install Python 3.13: <code>uv python install 3.13</code></li><li>Re-run the tests with <code>--python 3.13</code>.</li><li>Add the result to the review draft.</li></ol></div>` })}
    ${card({ icon: "terminal", title: "Prompt for the AI tool", right: tool ? btn(`Copy as a ${tool} command`, { icon: "copy", cls: "sm" }) : "", body: html`<div class="code box" style="margin:12px 16px;white-space:pre-wrap">${prompt}</div>` })}
    ${card({ title: "Where it came from", body: grid(3, [kv("Run", lnk("open the run", "#")), kv("Automation", lnk(i.auto, "#")), kv("Source", lnk("lists.example.org/thread/7k2…", "#"))]) })}`;
}

function page(tab, opts = {}) {
  const i = ITEMS.find((x) => x.id === opts.sel);
  top(i ? ["Work", "Action items", i.title] : ["Work", "Action items"]);
  const { list, detail } = layout("split", { sel: !!i });
  list(listPane(tab, opts));
  detail(i ? detailPane(i, opts) : empty("Select an item", "Or press c to capture a new one.", { icon: "todo" }));
}

const BLOCKED = () => dialog("What is it blocked on?", input("The author's reply", { name: "blocked_on", ph: "A maintainer's reply, a merge, …" }), dialogActions("Mark blocked"), { icon: "pause" });

view("items", {
  label: "Action items", icon: "todo", nav: "items", summary: "Everything someone has to do: from runs, or captured by hand. Keyboard-first.",
  states: {
    mine: { label: "Mine", covers: ["GET /items?owner=me", "priority stats", "check to complete"], render: () => page("mine", { kb: "i3" }) },
    selected: { label: "Item open", sel: true, covers: ["status and priority segments", "owner, due, tags", "how", "prompt"], render: () => page("mine", { sel: "i3" }) },
    triaging: { label: "Captured, triaging", sel: true, covers: ["POST /items/capture", "triage pending"], render: () => { const items = [{ id: "c1", priority: "recommended", owner: "me", status: "open", title: "Tell the author the NOTICE fix is merged", age: "0s", tags: [], auto: "—" }, ...ITEMS]; top(["Work", "Action items", items[0].title]); const { list, detail } = layout("split", { sel: true }); list(listPane("mine", { sel: "c1", items, triaging: "c1" })); detail(detailPane(items[0], { triage: "pending" })); toasts([["Captured; triaging it", "ok", "Open"]]); } },
    "typing-kept": { label: "Typing a tag while triage finishes: the box keeps its text and focus (#40 WEB-F04)", sel: true, covers: ["live refresh skips the pane while a field holds text or focus", "redraws once you leave it"], render: () => { page("mine", { sel: "i3", typing: "py31", triage: "done" }); toasts([["Triage finished", "info"]]); } },
    "triage-corrected": { label: "You changed what triage set: noted", sel: true, covers: ["triage_corrections", "within 48 hours, your own edit"], render: () => page("mine", { sel: "i6", triage: "corrected" }) },
    "triage-failed": { label: "Triage failed", sel: true, render: () => page("mine", { sel: "i6", triage: "failed" }) },
    filtered: { label: "Filtered: required, #lumen, search", covers: ["stat filter", "tag chip", "search"], render: () => page("open", { priority: "required", tag: "lumen", q: "tests" }) },
    "no-match": { label: "Filter matches nothing", render: () => page("mine", { q: "kubernetes" }) },
    agent: { label: "The agent's items", render: () => page("agent", { kb: "i7" }) },
    "agent-codex": { label: "Agent item, Codex is the default tool: the prompt copies as a codex exec command", sel: true, covers: ["default tool from /api/meta", "codex exec"], render: () => page("agent", { sel: "i7", tool: "codex exec" }) },
    "agent-unknown": { label: "Agent item, default tool unknown: no command button, the prompt still copies", sel: true, covers: ["/api/meta unavailable"], render: () => page("agent", { sel: "i7", tool: "" }) },
    waiting: { label: "Waiting on someone", render: () => page("waiting", {}) },
    resolved: { label: "Resolved", covers: ["done and dropped", "reopen"], render: () => page("resolved", {}) },
    blocked: { label: "Mark blocked (b)", sel: true, covers: ["blocked_on"], render: () => { page("mine", { sel: "i4" }); BLOCKED(); } },
    drop: { label: "Drop (x), reason required", sel: true, render: () => { page("mine", { sel: "i6" }); dialog("Drop this item?", html`<div>Dropping records that you decided not to do it. Say why, for later.</div>${input("", { name: "reason", ph: "Reported upstream already, not worth it, …" })}`, dialogActions("Drop", { kind: "danger" }), { icon: "x" }); } },
    edit: { label: "Edit (e)", sel: true, covers: ["title", "detail", "how", "prompt", "source link"], render: () => { page("mine", { sel: "i3" }); dialog("Edit item", html`<div class="form one" style="padding:0">
        <div class="field"><label>Title</label>${input("Re-run the tests on Python 3.13 before approving")}</div>
        <div class="field"><label>Detail</label><textarea class="area sans" rows="4">The run passed on Python 3.12. The PR description says Python 3.13 is now supported.</textarea></div>
        <div class="field"><label>How (for a person)</label><textarea class="area sans" rows="3">1. Install Python 3.13\n2. Re-run the tests with --python 3.13</textarea></div>
        <div class="field"><label>Prompt (for the AI tool)</label><textarea class="area sans" rows="3">Re-run PR #412's tests with Python 3.13 using the pr-checks skill.</textarea></div>
        <div class="field"><label>Source link</label>${input("https://lists.example.org/thread/7k2…")}</div></div>`, dialogActions("Save"), { icon: "edit", wide: true }); } },
    delete: { label: "Delete confirmation", sel: true, render: () => { page("mine", { sel: "i6" }); dialog("Delete this item?", html`<div>It is removed for good. To keep a record, drop it instead.</div>`, dialogActions("Delete", { kind: "danger" }), { icon: "alert" }); } },
    reminder: { label: "A case reminder: Done, Too early (w) or Drop", sel: true, covers: ["engine reminder item", "POST /items/:id/too-early"], render: () => page("mine", { sel: "i12" }) },
    "too-early": { label: "Too early: recorded, the item is dropped", covers: ["reminder.too_early", "dropped: Too early: reminded after 14 days"], render: () => { page("mine", { kb: "i4", items: ITEMS.filter((x) => x.id !== "i12") }); toasts([["Noted: too early. 2 of 3 cases so far; at 3, Hangar suggests reminding after 21 days.", "ok"]]); } },
    done: { label: "Marked done (d)", covers: ["toast", "row leaves the tab"], render: () => { page("mine", { kb: "i4", items: ITEMS.filter((x) => x.id !== "i3") }); toasts([["Done"]]); } },
    empty: { label: "Empty", badges: { items: 0 }, render: () => page("mine", { items: [] }) },
    loading: { label: "Loading", render: () => { top(["Work", "Action items"]); const { list, detail } = layout("split", { sel: true }); list(html`<div class="rows">${skelRows(6)}</div>`); detail(skelDetail(3)); } },
  },
});
