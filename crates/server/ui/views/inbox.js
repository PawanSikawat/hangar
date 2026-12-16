// The inbox: outward actions automations proposed, waiting for a decision.
// Nothing leaves Hangar without passing through here (unless an automation's
// permissions say `auto`). Edit the text, then approve (a) or reject (r).

import { api, post } from "../api.js";
import { html, v, row, tabs, dhead, head, card, kv, grid, btn, input, empty, skelRows, skelDetail, pill, lnk, label, meta, runRing, alert, ticks, checkRing } from "../components.js";
import { layout, load, patch, hashFor, ago, dialog, toast, pageKeys } from "../page.js";
import { onChange } from "../live.js";
import { setCrumbs } from "../shell.js";
import { copyText } from "../utils.js";

/** The action's contract, each rule ticked against the draft's text (Hangar checks it, not the agent). */
const contractCard = (d) => {
  const broken = d.contract.filter((r) => r.broken);
  return card({
    icon: "shield",
    title: "Contract",
    aside: broken.length ? html`<span class="bad">${broken.length} of ${d.contract.length} broken</span>` : html`<span class="muted">all ${d.contract.length} rules pass</span>`,
    body: html`<div class="checks rules">${d.contract.map((r) => html`<div class="check-row">${checkRing(r.broken ? "fail" : "pass")}<span class="lab">${r.rule}</span><span class="det">${r.broken || "passes"}</span></div>`)}</div>`,
    note: html`Checked by Hangar from <span class="mono">actions.yaml</span> when the draft was proposed, when you send it${d.action_kind === "agent" ? html`, and on the call to ${d.via}` : ""}; the agent cannot change it.`,
  });
};

const STATUS_TONE = { pending: "warn", sent: "ok", approved: "info", rejected: "", failed: "bad", sending: "info", drafted: "ok", superseded: "" };
const RING = { pending: "queued", sending: "running", approved: "running", sent: "succeeded", drafted: "succeeded", failed: "failed" };
let countdown = null;

/** A draft replaced by a newer one: link to the newer draft named in its outcome. */
function supersededNote(d) {
  const newer = /\(([0-9a-f]{20,})\)/.exec(d.outcome || "")?.[1];
  return alert("Replaced by a newer draft.", html`A later run of ${d.automation_id} drafted this reply again before anyone decided, so only ${newer ? lnk("the newer draft", `#/inbox/${newer}`) : "the newer draft"} can be sent.`);
}

export async function renderInbox(host, params) {
  const { list, detail, select: selectPane } = layout(host, "split");
  let p = params;
  let drafts = [];
  const showing = () => p.query.get("show") || "pending";

  list.innerHTML = v(html`<div class="list-top"></div><div class="rows"></div><div class="keys"><span><kbd>j</kbd><kbd>k</kbd>move</span><span><kbd>a</kbd>approve</span><span><kbd>r</kbd>reject</span></div>`);
  const top = list.querySelector(".list-top");
  const rowsEl = list.querySelector(".rows");

  // Waiting for me: anything that needs a decision, including a delivery that
  // failed without sending anything (Back to Inbox, or create a draft).
  const waiting = (d) => d.status === "pending" || d.status === "sending" || (d.status === "failed" && d.nothing_sent);

  async function refresh() {
    const status = showing() === "pending" ? "pending,sending,failed" : "approved,sent,drafted,rejected,failed,superseded";
    drafts = (await api(`/drafts?status=${status}&limit=300`)).filter((d) => waiting(d) === (showing() === "pending"));
    patch(top, tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], showing(), "", { hrefFor: (s) => hashFor("#/inbox", { show: s }) }));
    if (!drafts.length) {
      patch(rowsEl, empty(showing() === "pending" ? "Nothing waiting for approval." : "No decisions yet.", "", { icon: "inbox" }));
      return;
    }
    patch(rowsEl, drafts.map((d) => row(
      runRing(RING[d.status] || "cancelled"),
      html`<a href="${hashFor(`#/inbox/${d.id}`, p.query)}">${d.subject || d.action_name || d.action}</a>`,
      ago(d.created_at),
      meta([d.action_name || d.action, d.run_title || d.automation_id, d.status === "failed" && d.nothing_sent ? "failed · nothing sent" : d.status !== "pending" ? label(d.status) : ""]),
      { on: d.id === p.id, id: d.id },
    )));
  }

  rowsEl.addEventListener("click", (e) => {
    const r = e.target.closest(".row");
    if (r && !e.target.closest("a")) location.hash = hashFor(`#/inbox/${r.dataset.id}`, p.query);
  });

  function next(after) {
    const i = drafts.findIndex((d) => d.id === after);
    const n = drafts.filter((d) => d.id !== after && d.status === "pending")[Math.max(0, i)] || null;
    location.hash = n ? hashFor(`#/inbox/${n.id}`, p.query) : hashFor("#/inbox", p.query);
  }

  /** Approve: `send` (the default) or, for outboxes that can, `draft`. */
  async function approve(d, mode = "send") {
    const body = detail.querySelector('textarea[name="body"]')?.value ?? d.body;
    const subject = detail.querySelector('input[name="subject"]')?.value;
    const target = detail.querySelector('input[name="target"]')?.value;
    try {
      if (d.action_kind === "manual") await copyText(body).catch(() => {});
      const res = await post(`/drafts/${d.id}/approve`, { body, subject: subject ?? null, target: target ?? null, mode });
      if (res.status === "sending") {
        // Stay on it: the undo window is shown here.
        toast(`Sending in ${d.undo_secs} s; Undo stops it`, "info");
        await refresh();
        await showDetail();
        return;
      }
      if (res.status === "failed") toast(`The action failed: ${res.outcome}`, "bad");
      else if (res.status === "drafted") toast(res.outcome || `Draft created in ${d.via}`, "ok");
      else toast(d.action_kind === "manual" ? "Approved; the text is on your clipboard" : res.outcome || "Sent");
      next(d.id);
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  async function undo(d) {
    try {
      await post(`/drafts/${d.id}/undo`);
      toast("Undone: nothing was sent; it is back in the Inbox", "ok");
      await refresh();
      await showDetail();
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  async function sendNow(d) {
    // Stop the countdown and show it going at once; the delivery takes a while.
    clearInterval(countdown);
    renderDetail({ ...d, status: "approved" });
    try {
      const res = await post(`/drafts/${d.id}/send-now`);
      if (res.status === "failed") toast(`The action failed: ${res.outcome}`, "bad");
      else toast(res.outcome || "Sent", "ok");
      await refresh();
      await showDetail();
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  async function byHand(d) {
    try {
      await post(`/drafts/${d.id}/sent-by-hand`);
      toast("Recorded as sent by hand; its action item is done", "ok");
      await refresh();
      await showDetail();
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  async function reopen(d) {
    try {
      await post(`/drafts/${d.id}/reopen`);
      toast("Back in the Inbox; its action item is closed", "ok");
      const q = new URLSearchParams(p.query);
      q.delete("show");
      const to = hashFor(`#/inbox/${d.id}`, q);
      if (location.hash !== to) location.hash = to;
      else {
        await refresh();
        await showDetail();
      }
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  async function reject(d) {
    const r = await dialog("Reject this draft?", html`<div>The automation is not told; the rejection is recorded.</div>${input("", { name: "reason", ph: "Why (optional)" })}`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Reject", { kind: "primary", data: { act: "yes" } })}`, { icon: "x" });
    if (!r || r.act !== "yes") return;
    try {
      await post(`/drafts/${d.id}/reject`, { reason: r.values.reason || null });
      toast("Rejected");
      next(d.id);
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  let shown = null; // the draft in the detail pane, even when the list does not hold it
  function renderDetail(d) {
    shown = d;
    if (!d) {
      detail.innerHTML = v(drafts.length
        ? empty("Select a draft", "Its full text, where it goes and why the automation proposed it are shown here.", { icon: "inbox" })
        : empty(showing() === "pending" ? "Nothing to decide." : "Nothing decided yet.", "When an automation proposes an email or a comment, it waits here until you approve or reject it.", { icon: "inbox" }));
      return;
    }
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, d.subject || d.action_name || d.action]);
    clearInterval(countdown);
    const pending = d.status === "pending";
    const manual = d.action_kind === "manual";
    const agent = d.action_kind === "agent";
    const how = manual ? "you carry it out" : agent ? `sent through ${d.via}` : "runs a command";
    const actions = pending
      ? html`${btn("Reject", { icon: "x", data: { reject: "1" }, kbd: "r" })}${manual
        ? btn("Copy & approve", { kind: "primary", icon: "check", data: { approve: "1" }, kbd: "a" })
        : agent && !d.can_send ? btn(`Create draft in ${d.via}`, { kind: "primary", icon: "edit", data: { mkdraft: "1" }, kbd: "d" })
        : html`${agent && d.can_draft ? btn(`Create draft in ${d.via}`, { icon: "edit", data: { mkdraft: "1" }, kbd: "d" }) : ""}${btn("Send", { kind: "primary", icon: "send", data: { approve: "1" }, kbd: "a" })}`}`
      : d.status === "sending" ? html`${btn("Undo", { icon: "x", data: { undo: "1" }, kbd: "u" })}${btn("Send now", { kind: "primary", icon: "send", data: { sendnow: "1" }, kbd: "n" })}`
        : d.status === "approved" && agent ? btn("Sending…", { kind: "primary", icon: "send", disabled: true })
        : d.status === "failed" && d.nothing_sent ? html`${btn("I sent it myself", { icon: "check", data: { byhand: "1" }, kbd: "h" })}${btn("Back to Inbox", { icon: "inbox", data: { reopen: "1" }, kbd: "b" })}` : "";
    const left = () => Math.max(0, Math.round((new Date(d.send_at) - Date.now()) / 1000));
    const status = d.status === "sending"
      ? alert(html`Sending in <span id="send-left">${left()}</span> s.`, html`Undo puts it back in the Inbox unchanged; Send now skips the wait. Then ${d.via} replies in the thread through Claude Code, with only the tools to find the thread and send.`, "info")
      : d.status === "approved" && agent ? alert("Sending now.", html`The countdown stopped; Claude Code is delivering it through ${d.via}. Undo is no longer possible. This updates when it is done.`, "info")
      : d.status === "sent" && d.outcome === "Sent by hand." ? alert("Sent by hand.", "You sent it yourself after Hangar could not; its action item is closed.", "ok")
      : d.status === "drafted" ? alert(`Draft created in ${d.via}.`, html`${ticks(d.outcome || "")} It is ready for you to send from ${d.via}.`, "ok")
        : d.status === "sent" && agent && d.changed?.length ? alert(`Sent through ${d.via}, but ${d.via} changed the text.`, html`Hangar read the sent message back: it is not exactly what you approved.<div class="mono changes">${d.changed.map((c) => html`<div>− ${c.approved}</div><div>+ ${c.sent}</div>`)}</div>A recommended action item asks whether to send a correction. ${ticks(d.outcome || "")}`, "warn")
        : d.status === "sent" && agent ? alert(`Sent through ${d.via}.`, ticks(d.outcome || ""), "ok")
          : d.refused ? alert("Refused by the action's contract.", html`${ticks(String(d.outcome || "").replace(/^Refused by the action's contract: /, "It broke: "))} It never waited for you. If the rule is wrong, change the contract in <span class="mono">actions.yaml</span>; the automation's next run proposes again.`, "bad")
          : d.status === "failed" ? alert("The action failed.", html`${ticks(String(d.outcome || "").replace(/([^.!?])$/, "$1."))} ${d.nothing_sent ? "Back to Inbox puts the draft back to try again; I sent it myself records a reply you sent by hand." : "A required action item was added to fix it."}`, "bad")
            : d.status === "superseded" ? supersededNote(d) : d.rationale ? alert("Why:", d.rationale) : "";
    detail.innerHTML = v(html`
      ${dhead(html`${pill(d.refused ? "refused" : label(d.status), d.refused ? "bad" : STATUS_TONE[d.status])}<span class="muted">${d.action_name || d.action} · ${how}</span>`, actions, { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(d.subject || d.action_name || d.action, [lnk(d.run_title || "the run", `#/runs/${d.run_id}`), lnk(d.automation_id, `#/automations/${d.automation_id}`), html`proposed ${ago(d.created_at, " ago")}`])}
      ${status}
      ${card({ title: pending ? "Text (edit before approving)" : "Text", right: btn("Copy", { icon: "copy", cls: "sm", data: { copy: d.body } }), body: pending
        ? html`<div class="pad"><div class="form one" style="padding:0">${d.target != null ? html`<div class="field"><label>Target</label>${input(d.target || "", { name: "target" })}</div>` : ""}${d.subject != null ? html`<div class="field"><label>Subject</label>${input(d.subject || "", { name: "subject" })}</div>` : ""}<textarea class="draft-body" name="body">${d.body}</textarea></div></div>`
        : html`<div class="draft-text">${d.body}</div>` })}
      ${d.contract?.length ? contractCard(d) : ""}
      ${agent ? card({ icon: "send", title: "Delivery", body: grid(3, [
        kv("Via", `${d.via}, through Claude Code`, d.can_send ? "only the tools to find the thread and send; Hangar approves the one call, with your text" : "only the tools to find the thread and draft; Hangar approves the one call"),
        kv("Where", d.target ? html`<span class="mono">${d.target}</span>` : "a reply in the thread", d.subject || ""),
        d.can_send ? kv("Undo window", `${d.undo_secs} s after Send`, d.can_draft ? "Create draft has none: nothing leaves" : "") : kv("Sending", `by you, from ${d.via}`, "Hangar only creates the draft"),
      ]) }) : ""}
      ${card({ title: "Decision", body: grid(3, [kv("Policy", label(d.policy)), kv("Decided", d.decided_at ? ago(d.decided_at, " ago") : "—"), kv("Outcome", d.outcome || "—")]) })}`);
    if (pending) {
      detail.querySelector("[data-approve]")?.addEventListener("click", () => approve(d));
      detail.querySelector("[data-reject]").onclick = () => reject(d);
      detail.querySelector("[data-mkdraft]")?.addEventListener("click", () => approve(d, "draft"));
    }
    detail.querySelector("[data-reopen]")?.addEventListener("click", () => reopen(d));
    detail.querySelector("[data-byhand]")?.addEventListener("click", () => byHand(d));
    if (d.status === "sending") {
      detail.querySelector("[data-undo]").onclick = () => undo(d);
      detail.querySelector("[data-sendnow]").onclick = () => sendNow(d);
      countdown = setInterval(() => {
        const el = detail.querySelector("#send-left");
        if (!el) { clearInterval(countdown); return; }
        // The window is over: no more Undo or Send now; the live update follows.
        if (left() <= 0) { clearInterval(countdown); renderDetail({ ...d, status: "approved" }); return; }
        el.textContent = String(left());
      }, 500);
    }
  }

  async function showDetail() {
    selectPane(!!p.id);
    if (!p.id) return renderDetail(null);
    const d = drafts.find((x) => x.id === p.id) || (await load(detail, async () => (await api("/drafts?limit=1000")).find((x) => x.id === p.id), { skel: skelDetail(2), what: "this draft" }));
    renderDetail(d || null);
  }

  const current = () => {
    const id = document.querySelector("#view .list .row.kb")?.dataset.id || p.id;
    return drafts.find((d) => d.id === id) || (shown?.id === id ? shown : undefined);
  };
  const stopKeys = pageKeys({
    a: () => { const d = current(); if (d && d.status === "pending" && d.can_send) approve(d); },
    d: () => { const d = current(); if (d && d.status === "pending" && d.can_draft) approve(d, "draft"); },
    u: () => { const d = current(); if (d && d.status === "sending") undo(d); },
    n: () => { const d = current(); if (d && d.status === "sending") sendNow(d); },
    b: () => { const d = current(); if (d && d.status === "failed" && d.nothing_sent) reopen(d); },
    h: () => { const d = current(); if (d && d.status === "failed" && d.nothing_sent) byHand(d); },
    r: () => { const d = current(); if (d && d.status === "pending") reject(d); },
  });

  rowsEl.innerHTML = v(skelRows(4));
  await load(rowsEl, refresh, { what: "the inbox" });
  await showDetail();
  const stop = onChange(["draft"], async () => {
    const editing = document.activeElement && detail.contains(document.activeElement);
    await refresh();
    if (!editing) await showDetail();
  });
  return {
    async update(next) {
      p = next;
      await refresh();
      await showDetail();
    },
    teardown() { stop(); stopKeys(); clearInterval(countdown); },
  };
}
