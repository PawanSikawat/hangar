// The inbox: outward actions automations proposed, waiting for a decision.
// Nothing leaves Hangar without passing through here (unless an automation's
// permissions say `auto`). Edit the text, then approve (a) or reject (r).

import { api, post } from "../api.js";
import { html, v, row, tabs, dhead, head, card, kv, grid, btn, input, empty, skelRows, skelDetail, pill, lnk, label, meta, runRing, alert, ticks } from "../components.js";
import { layout, load, patch, hashFor, ago, dialog, toast, pageKeys } from "../page.js";
import { onChange } from "../live.js";
import { setCrumbs } from "../shell.js";
import { copyText } from "../utils.js";

const STATUS_TONE = { pending: "warn", sent: "ok", approved: "info", rejected: "", failed: "bad" };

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

  async function refresh() {
    const status = showing() === "pending" ? "pending" : "approved,sent,rejected,failed";
    drafts = await api(`/drafts?status=${status}&limit=300`);
    patch(top, tabs([["Waiting for me", null, "pending"], ["Decided", null, "decided"]], showing(), "", { hrefFor: (s) => hashFor("#/inbox", { show: s }) }));
    if (!drafts.length) {
      patch(rowsEl, empty(showing() === "pending" ? "Nothing waiting for approval." : "No decisions yet.", "", { icon: "inbox" }));
      return;
    }
    patch(rowsEl, drafts.map((d) => row(
      runRing(d.status === "pending" ? "queued" : d.status === "sent" ? "succeeded" : d.status === "failed" ? "failed" : "cancelled"),
      html`<a href="${hashFor(`#/inbox/${d.id}`, p.query)}">${d.subject || d.action_name || d.action}</a>`,
      ago(d.created_at),
      meta([d.action_name || d.action, d.run_title || d.automation_id, d.status !== "pending" ? label(d.status) : ""]),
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

  async function approve(d) {
    const body = detail.querySelector('textarea[name="body"]')?.value ?? d.body;
    const subject = detail.querySelector('input[name="subject"]')?.value;
    const target = detail.querySelector('input[name="target"]')?.value;
    try {
      if (d.action_kind === "manual") await copyText(body).catch(() => {});
      const res = await post(`/drafts/${d.id}/approve`, { body, subject: subject ?? null, target: target ?? null });
      if (res.status === "failed") toast(`The action failed: ${res.outcome}`, "bad");
      else toast(d.action_kind === "manual" ? "Approved; the text is on your clipboard" : "Approved and sent");
      next(d.id);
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

  function renderDetail(d) {
    if (!d) {
      detail.innerHTML = v(drafts.length
        ? empty("Select a draft", "Its full text, where it goes and why the automation proposed it are shown here.", { icon: "inbox" })
        : empty(showing() === "pending" ? "Nothing to decide." : "Nothing decided yet.", "When an automation proposes an email or a comment, it waits here until you approve or reject it.", { icon: "inbox" }));
      return;
    }
    setCrumbs(["Work", { label: "Inbox", href: "#/inbox" }, d.subject || d.action_name || d.action]);
    const pending = d.status === "pending";
    const manual = d.action_kind === "manual";
    detail.innerHTML = v(html`
      ${dhead(html`${pill(label(d.status), STATUS_TONE[d.status])}<span class="muted">${d.action_name || d.action} · ${manual ? "you carry it out" : "runs a command"}</span>`,
        pending ? html`${btn("Reject", { icon: "x", data: { reject: "1" }, kbd: "r" })}${btn(manual ? "Copy & approve" : "Approve & send", { kind: "primary", icon: "check", data: { approve: "1" }, kbd: "a" })}` : "",
        { href: hashFor("#/inbox", p.query), label: "Inbox" })}
      ${head(d.subject || d.action_name || d.action, [lnk(d.run_title || "the run", `#/runs/${d.run_id}`), lnk(d.automation_id, `#/automations/${d.automation_id}`), html`proposed ${ago(d.created_at, " ago")}`])}
      ${d.status === "failed" ? alert("The action failed.", html`${ticks(String(d.outcome || "").replace(/([^.!?])$/, "$1."))} A required action item was added to fix it.`, "bad") : d.status === "superseded" ? supersededNote(d) : d.rationale ? alert("Why:", d.rationale) : ""}
      ${card({ title: pending ? "Text (edit before approving)" : "Text", right: btn("Copy", { icon: "copy", cls: "sm", data: { copy: d.body } }), body: pending
        ? html`<div class="pad"><div class="form one" style="padding:0">${d.target != null ? html`<div class="field"><label>Target</label>${input(d.target || "", { name: "target" })}</div>` : ""}${d.subject != null ? html`<div class="field"><label>Subject</label>${input(d.subject || "", { name: "subject" })}</div>` : ""}<textarea class="draft-body" name="body">${d.body}</textarea></div></div>`
        : html`<div class="draft-text">${d.body}</div>` })}
      ${card({ title: "Decision", body: grid(3, [kv("Policy", label(d.policy)), kv("Decided", d.decided_at ? ago(d.decided_at, " ago") : "—"), kv("Outcome", d.outcome || "—")]) })}`);
    if (pending) {
      detail.querySelector("[data-approve]").onclick = () => approve(d);
      detail.querySelector("[data-reject]").onclick = () => reject(d);
    }
  }

  async function showDetail() {
    selectPane(!!p.id);
    if (!p.id) return renderDetail(null);
    const d = drafts.find((x) => x.id === p.id) || (await load(detail, async () => (await api("/drafts?limit=1000")).find((x) => x.id === p.id), { skel: skelDetail(2), what: "this draft" }));
    renderDetail(d || null);
  }

  const current = () => drafts.find((d) => d.id === (document.querySelector("#view .list .row.kb")?.dataset.id || p.id));
  const stopKeys = pageKeys({
    a: () => { const d = current(); if (d && d.status === "pending") approve(d); },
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
    teardown() { stop(); stopKeys(); },
  };
}
