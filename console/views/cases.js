import { view, layout, top, html, head, card, tbl, pill, lnk, pri, own, itemStatus, runPill, at, skelDetail, alert, btn } from "../mock.js";

function caseView({ closed = false } = {}) {
  const title = closed ? "[VOTE] Release Lumen Providers 2026-12-10" : "[VOTE] Release Lumen 3.2.0 from 3.2.0rc2";
  top(["Work", "Runs", title]);
  const runs = closed
    ? [[runPill("succeeded"), lnk(title, "#"), "event", at("2026-12-11 09:15"), "+1 drafted; all checks passed on macOS arm64."], [runPill("succeeded"), lnk(`Re: ${title}`, "#"), "follow up", at("2026-12-12 18:40"), "The RM asked about the NOTICE file; drafted an answer."], [runPill("succeeded"), lnk(`[RESULT] ${title}`, "#"), "follow up", at("2026-12-14 08:02"), "Vote passed (5 binding +1). Case closed."]]
    : [[runPill("running"), lnk(title, "#"), "event", at("2026-12-15 13:51"), ""]];
  layout("canvas").detail(html`
    ${head(title, [pill(closed ? "closed" : "active", closed ? "" : "info"), lnk("release-vote", "#"), lnk("source", "#"), `opened ${closed ? "4d" : "14m"} ago`], "A case follows one thread across runs: the first message starts it, every reply runs a follow-up with what earlier runs did, and a matching message closes it.")}
    ${closed ? alert("This case is closed.", "Later messages on its thread are ignored.", "ok") : ""}
    ${card({ icon: "runs", title: "Runs", tag: runs.length, body: tbl(["Status", "Run", "Trigger", ["Started", "nw"], "Summary"], runs) })}
    ${card({ icon: "todo", title: "Action items", tag: 2, body: tbl(["Priority", "Item", "Owner", "Status"], closed
      ? [[pri("recommended"), lnk("Verify signatures for providers 2026-12-10", "#"), own("me"), itemStatus("done")], [pri("recommended"), lnk("Open a follow-up PR adding the missing NOTICE entry", "#"), own("claude"), itemStatus("open")]]
      : [[pri("required"), lnk("Re-run the RC check on Java 21 before voting", "#"), own("me"), itemStatus("open")], [pri("optional"), lnk("Wait for the [RESULT] of the 3.2.0 vote", "#"), own("someone"), itemStatus("blocked")]]) })}`);
}

view("cases", {
  label: "Cases", icon: "case", nav: "runs", shape: "canvas", summary: "One thread followed across runs, from the first message to the closing one.",
  states: {
    active: { label: "Active case", covers: ["GET /cases/:id"], render: () => caseView() },
    closed: { label: "Closed by a matching message", covers: ["closes_case"], render: () => caseView({ closed: true }) },
    missing: { label: "Not found", render: () => { top(["Work", "Runs", "Case"]); layout("canvas").detail(alert("Couldn’t load this case.", "The server answered 404: case 0193c… not found.", "bad", btn("Retry", { icon: "refresh", cls: "sm" }))); } },
    loading: { label: "Loading", render: () => { top(["Work", "Runs"]); layout("canvas").detail(skelDetail(2)); } },
  },
});
