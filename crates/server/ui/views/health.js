// Health: can each automation run right now? Every check comes with its fix.

import { api, post } from "../api.js";
import { html, v, head, card, btn, empty, skelDetail, tbl, lnk, checkPill, checkRows, stats, ticks } from "../components.js";
import { layout, load, setQuery, toast } from "../page.js";
import { onChange } from "../live.js";
import { fixProblem } from "../fix.js";

function checksHtml(report) {
  return checkRows(report.checks);
}

export async function renderHealth(host, params) {
  const { detail } = layout(host, "canvas");
  const draw = async (data) => {
    const reports = data.reports;
    const count = (s) => reports.filter((r) => r.status === s).length;
    const sorted = [...reports].sort((a, b) => (a.subject === "app" ? -1 : b.subject === "app" ? 1 : ["fail", "warn", "skip", "pass"].indexOf(a.status) - ["fail", "warn", "skip", "pass"].indexOf(b.status)));
    detail.innerHTML = v(html`
      ${head("Health", ["Checks are derived from each automation's definition: its executor, tools, paths, connectors, knowledge and extra checks. A failing check blocks runs."], "")}
      <div class="note-act">${stats([["Healthy", count("pass"), "ok"], ["Warnings", count("warn"), count("warn") ? "warn" : ""], ["Failing", count("fail"), count("fail") ? "bad" : ""], ["Definition problems", data.problems.length, data.problems.length ? "bad" : ""]])}${btn("Re-check everything", { icon: "refresh", data: { recheck: "1" } })}</div>
      ${data.problems.length ? card({ icon: "alert", title: "Definition problems", tag: data.problems.length, body: tbl(["File", "Problem", ""], data.problems.map((p, i) => [html`<span class="mono">${p.file}</span>`, html`${ticks(p.message)}${p.fix ? html`<div class="sub2 ok">Hangar can fix this: ${p.fix}.</div>` : ""}`, p.fixable ? btn("Fix…", { cls: "sm", icon: p.fix ? "check" : "", data: { fix: String(i) } }) : ""])), note: "Fix… shows the exact change before anything is written. Or fix the file yourself; Hangar reloads definitions on its own." }) : ""}
      ${sorted.map((r) => {
        const id = r.subject.replace(/^automation:/, "");
        return card({ icon: r.subject === "app" ? "server" : "bot", title: r.subject === "app" ? "Hangar" : id, right: html`${checkPill(r.status)}${r.subject !== "app" ? lnk("open", `#/automations/${id}`) : ""}`, body: checksHtml(r) });
      })}
      ${!reports.length ? empty("Nothing to check yet.", "", { icon: "pulse" }) : ""}`);
    detail.querySelector("[data-recheck]").onclick = recheck;
    detail.querySelectorAll("[data-fix]").forEach((b) => { b.onclick = () => fixProblem(data.problems[Number(b.dataset.fix)]); });
  };
  const recheck = async () => {
    toast("Re-checking…", "info");
    const data = await post("/health").catch((e) => { toast(e.message, "bad"); return null; });
    if (data) { await draw(data); toast("Checked"); }
  };
  if (params.query.get("recheck")) {
    setQuery({ recheck: "" }, { replace: true });
    const data = await load(detail, () => post("/health"), { skel: skelDetail(3), what: "health" });
    if (data) await draw(data);
  } else {
    const data = await load(detail, () => api("/health"), { skel: skelDetail(3), what: "health" });
    if (data) await draw(data);
  }
  return onChange(["health", "registry"], async () => { const d = await api("/health").catch(() => null); if (d) draw(d); }, 800);
}
