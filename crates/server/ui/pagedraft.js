// A draft for a page action (#90): where it writes, what it changes, and Undo. Drawn from `draft.page`, which the
// server builds (`engine/src/pages.rs`, `PageView`); nothing here decides anything.

import { html, v, card, btn, alert, pill, kv, grid, tbl, diff, tabs, lnk, checkRing, ticks, chip } from "./components.js";
import { md } from "./md.js";

const WIKI = { notion: "Notion", confluence: "Confluence" };
const day = (iso) => new Date(iso).toLocaleDateString(undefined, { day: "numeric", month: "short" });
const clock = (iso) => new Date(iso).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
const mono = (t) => html`<span class="mono">${t}</span>`;

/** A page draft: the action writes a page. */
export const isPage = (d) => d.action_kind === "page" && !!d.page;

const wiki = (d) => WIKI[d.page.provider] || d.page.provider;
const create = (d) => d.page.mode === "create";
const places = (d) => (create(d) ? "the parent" : "the page");

/** The title of the place it goes, for the line under the header. */
export const whereLine = (d) => {
  const p = d.page;
  const name = p.title || "…";
  return [create(d) ? html`<b>a new page under ${p.checking ? "…" : name}</b>` : html`<b>${p.mode === "append" ? "adds to" : "replaces"} “${name}”</b>`];
};

/** What the primary button says, or null when Send is not offered. */
export const sendLabel = (d) => {
  const p = d.page;
  if (p.checking) return { text: "Checking…", disabled: true };
  if (!p.approvable) return { text: "Send", disabled: true, title: "The page could not be read, so there is no diff to approve" };
  if (create(d)) {
    if (p.provider === "confluence") return { text: p.as_draft ? "Create draft in Confluence" : "Publish", icon: p.as_draft ? "edit" : "send" };
    return { text: "Create page" };
  }
  return { text: p.mode === "append" ? "Add to page" : "Replace page" };
};

const hostWords = (d) => `${wiki(d)} through Claude Code`;

/** The changes card: the diff, an append's new part, or a new page's whole text. Tabs only for a change to a page. */
export function bodyCard(d, tab = "changes") {
  const p = d.page;
  if (create(d)) {
    return card({ title: "New page", right: btn("Copy", { icon: "copy", cls: "sm", data: { copy: d.body } }),
      body: html`<div class="pad stack"><div class="kv"><small>Title</small><b>${d.subject || "(no title)"}</b></div><div class="draft-text md" id="page-md">${md(d.body)}</div></div>`,
      note: "Shown as it will be written: Hangar escapes every tag, so nothing notifies anyone, and images are refused." });
  }
  const append = p.mode === "append";
  const noBase = p.current_text == null;
  const folded = (s) => (s.folded ? [["", `… ${s.folded} line${s.folded === 1 ? "" : "s"} unchanged`]] : []);
  const changes = p.diff
    ? p.diff.sections.flatMap((s) => [
      ...(s.heading ? [["@", s.heading]] : []),
      ...(s.lines.length ? s.lines.map((l) => [{ added: "+", removed: "-", same: "" }[l.kind], l.text]) : folded(s)),
      ...(s.lines.length && s.folded ? [["", `… ${s.folded} more unchanged`]] : []),
    ])
    : p.appended ? [["@", "end of the page"], ...p.appended.context.map((t) => ["", t]), ...p.appended.added.map((t) => ["+", t])] : [];
  const lines = (t) => String(t ?? "").split("\n").map((l) => ["", l]);
  const body = tab === "now" ? diff(lines(p.current_text)) : tab === "whole" ? diff(lines(p.new_text)) : diff(changes);
  const aside = append ? `+${p.appended?.added.length ?? 0} lines` : p.diff ? (p.diff.replaced_whole ? "replaced whole" : `+${p.diff.added} −${p.diff.removed} lines`) : "";
  return card({ title: append ? "Added to the end" : "Changes to the page", aside,
    right: p.read_at ? html`<span class="muted">read at ${clock(p.read_at)}</span>` : "",
    body: noBase ? html`<div class="pad"><div class="draft-text">${d.body}</div></div>`
      : html`${tabs([["Changes", null, "changes"], ["Whole new page", null, "whole"], ["Page as it is now", null, "now"]], tab)}<div class="pad" id="page-diff">${body}</div>${tab === "changes" && !append ? html`<div class="pad muted">Unchanged sections are folded.</div>` : ""}`,
    note: p.diff?.replaced_whole ? "Too long to compare line by line: every old line is shown removed and every new line added." : "Both versions are Hangar's own plain-Markdown reading of the page, so the diff is exact." });
}

/** Where it goes: the place Hangar read, and what happens after Send. */
export function whereCard(d) {
  const p = d.page;
  const place = create(d) ? "a new page under the parent" : p.mode === "append" ? `the end of “${p.title || "the page"}”` : `“${p.title || "the page"}”, replaced`;
  const read = p.checking ? html`<span class="muted">Checking ${places(d)}…</span>`
    : p.unchecked ? html`<span class="warn">Could not read ${places(d)}</span>`
      : html`${p.title ? html`“${p.title}”` : mono(p.page)}${p.url ? html` · ${lnk("Open", p.url)}` : ""}`;
  const readNote = p.checking ? "Hangar reads it before you can send: nothing is written yet"
    : p.unchecked ? (create(d) ? "not checked, so an automatic write would wait for you" : "no diff to approve, so Send is off")
      : create(d) ? "read by Hangar itself, never from the run's word" : `read at ${p.read_at ? clock(p.read_at) : "?"}`;
  const publish = p.provider === "confluence" && create(d);
  const third = publish
    ? kv("Publish", p.as_draft ? "draft: you publish it" : html`<span class="warn">current: published at once</span>`, p.as_draft ? "an unpublished draft in Confluence" : "no Undo through the connector: delete it in Confluence")
    : kv("Undo", `${7} days, while the page is as Hangar left it`, `after the ${d.undo_secs ?? 60} s window`);
  return card({ icon: "send", title: "Where it goes", body: grid(3, [
    kv("Page", place, `${wiki(d)}${p.own ? " · created by this action" : ""}`),
    kv(create(d) ? "Parent" : "Page now", read, readNote),
    third]),
    note: create(d) ? "Send waits for the undo window. After the write Hangar reads the page back and says if it differs from what you approved."
      : "Send waits for the undo window. After it, Hangar reads the page again: if it changed since the diff, nothing is written and the draft comes back here." });
}

/** Undo after the write, and the other states a page draft is in. `left` is the seconds an undo window has left. */
export function status(d, left) {
  const p = d.page;
  const w = wiki(d);
  const out = [];
  const outcome = String(d.outcome || "");
  if (d.status === "pending") {
    if (p.unchecked && !create(d)) out.push(alert("The page could not be read.", "Hangar will not ask you to approve a change it cannot show you. Send is off. Try again, or reject the draft.", "warn", btn("Check again", { cls: "sm", icon: "refresh", data: { pagecheck: "1" } })));
    if (p.unchecked && create(d)) out.push(alert("The parent could not be read, so it was not checked.", "You can still send it: the contract is checked again right before the write. An automatic send would wait for you instead.", "warn", btn("Check again", { cls: "sm", icon: "refresh", data: { pagecheck: "1" } })));
    if (/^The page changed since Hangar read it/.test(outcome)) out.push(alert("The page changed since Hangar read it.", "Nothing was written, and your earlier approval no longer counts. This is the new diff: look at it, then send again.", "warn"));
    return out;
  }
  if (d.status === "sending") {
    out.push(alert(html`Sending in <span id="send-left">${left()}</span> s.`, html`Undo puts it back here, unchanged. Send now skips the wait. After that Claude Code ${create(d) ? "creates" : "writes"} the page through ${w}, with one planned call.`, "info"));
    return out;
  }
  if (d.status === "failed") {
    const unsure = !d.nothing_sent;
    out.push(alert(unsure ? "The write may or may not have happened." : "The write failed, and nothing was written.", html`${ticks(outcome)} ${unsure ? "Hangar will not retry, so a page is never made twice. Open the page to see." : "You can put it back in the Inbox and try again."}${p.url ? html` ${lnk("Open page", p.url)}` : ""}`, "bad"));
    return out;
  }
  if (d.status !== "sent") return out;
  const written = p.written;
  const url = written?.url || p.url;
  if (d.changed?.length) {
    out.push(alert(`Sent, but ${w} changed the text.`, html`Hangar read the page back and it is not exactly what you approved.<div class="mono changes">${d.changed.map((c) => html`<div>− ${c.approved}</div><div>+ ${c.sent}</div>`)}</div>A recommended action item asks whether to correct it. ${url ? lnk("Open page", url) : ""}`, "warn"));
  } else {
    out.push(alert(`Sent through ${w}.`, html`${ticks(outcome)} ${url ? lnk("Open page", url) : ""}`, "ok"));
  }
  const u = p.undo;
  if (u?.done) out.push(alert("Undone.", create(d) ? `The page is in ${w}'s trash. Restore it there if you change your mind.` : "The page is back as it was before the write.", "ok"));
  else if (u?.available) out.push(alert(`Undo is available until ${day(u.until)}.`, `The page is as Hangar left it, so Undo can ${create(d) ? "take it back" : "put it back as it was"}. If someone edits the page first, Undo refuses.`, "info", btn("Undo", { icon: "refresh", cls: "sm", data: { pageundo: "1" } })));
  else if (u) out.push(alert(create(d) && p.no_undo_on_publish ? "No Undo for this one." : "Undo is not available.", u.reason ? `${String(u.reason).replace(/^./, (c) => c.toUpperCase())}.` : "", "warn"));
  return out;
}

/** The contract card needs nothing page-specific: its rules come from the server. This is the one card all kinds share. */
export const refusedLine = (d) => (d.refused ? "Refused" : "");

/** Wire the tabs and the page buttons of a drawn page draft. */
export function bind(root, d, { check, undo }) {
  const host = root.querySelector("#page-body");
  if (host && d.page.current_text != null) {
    host.addEventListener("click", (e) => {
      const t = e.target.closest("[data-tab]");
      if (!t) return;
      host.innerHTML = v(bodyCard(d, t.dataset.tab));
    });
  }
  root.querySelector("[data-pagecheck]")?.addEventListener("click", check);
  root.querySelector("[data-pageundo]")?.addEventListener("click", undo);
}

// ---- the Actions page ------------------------------------------------------------------------------------------------

/** The card under the table for a page action: where it writes, its tools, the pages it made. */
export function actionCard(a) {
  const p = a.page;
  const w = WIKI[p.provider] || p.provider;
  const conf = p.provider === "confluence";
  const toolRows = p.tools.map((t) => [html`<span class="mono">${t.name}</span>`, pill("found", "ok"), t.used_for]);
  const made = p.made.map((m) => [m.url ? lnk(m.title || "page", m.url) : (m.title || "page"), day(m.at), m.undo.startsWith("no Undo") ? html`<span class="warn">${m.undo}</span>` : html`<span class="muted">${m.undo}</span>`]);
  return html`
    ${p.problem ? alert("This action cannot write pages now.", p.problem, "bad") : ""}
    ${p.wide_grants.length ? alert(`${p.wide_grants.join(", ")} can write pages without a draft.`, html`Its connector is granted a level that includes this action's create or update tools. A run could write a page itself, with no draft to approve. Grant it the read level only, and let this action write.`, "warn") : ""}
    ${card({ icon: "send", title: a.name, aside: `a page action · ${w}`, body: html`
      ${grid(3, conf
        ? [kv("Where", p.site || "—", p.space ? `space ${p.space}` : ""), kv("Publish", p.publish, p.publish === "current" ? "Publish: no Undo through the connector" : "Create draft in Confluence: the owner publishes"), kv("Pages it may touch", a.contract.filter((r) => /^(new pages|changes|creates)/.test(r)).join("; ") || "—", "direct children only")]
        : [kv("Where", w, p.workspace ? `workspace ${p.workspace}` : "the connector's one workspace"), kv("Pages it may touch", a.contract.filter((r) => /^(new pages|changes|creates)/.test(r)).join("; ") || "—", "direct children only"), kv("Undo", "7 days", "while the page is as Hangar left it")])}
      ${p.tools.length ? tbl(["Tool", "Found", "Used for"], toolRows) : html`<div class="pad muted">No tools found.</div>`}`,
      note: "Hangar looks the tools up by their names in the connector's levels. A draft is checked against the contract when it is proposed, when you send it, and again before the call." })}
    ${card({ icon: "layers", title: "Pages this action created", aside: "kept by Hangar, never taken from a run's text", body: p.made.length ? tbl(["Page", "Written", "Undo"], made) : html`<div class="pad muted">None yet.</div>` })}`;
}
