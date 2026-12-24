// Health: can each automation run right now? Every check comes with its fix.

import { api, post } from "../api.js";
import { html, v, head, card, btn, empty, skelDetail, tbl, lnk, checkPill, checkRows, stats, ticks } from "../components.js";
import { layout, load, setQuery, toast, pageKeys } from "../page.js";
import { onChange } from "../live.js";
import { fixProblem } from "../fix.js";
import { questionOf } from "../question.js";
import { bindQuestion } from "../question-bind.js";
import { readsCard, bindReads, loadReads } from "../reads.js";
import { safeCard, resultCards, bindFixAll, openFixAll, loadFixAll, adopt as adoptList } from "../fixall.js";

function checksHtml(report) {
  return checkRows(report.checks);
}

export async function renderHealth(host, params) {
  const { detail } = layout(host, "canvas");
  // Fix all safe (#74): what it would apply, drawn with the page and worked out again on every draw.
  let safe = null;
  const adopt = (next, retry = false) => { safe = adoptList(safe, next, retry); };
  // What a run may read (#69): what recent runs read outside their grants, the offer, the switch.
  let reads = null;
  const fetchReads = async () => { reads = await loadReads().catch(() => null); };
  const refresh = async (retry = false) => {
    const [d, f] = await Promise.all([api("/health"), loadFixAll()]);
    adopt(f, retry === true);
    await fetchReads();
    await draw(d);
  };
  const draw = async (data) => {
    const reports = data.reports;
    const count = (s) => reports.filter((r) => r.status === s).length;
    const sorted = [...reports].sort((a, b) => (a.subject === "app" ? -1 : b.subject === "app" ? 1 : ["fail", "warn", "skip", "pass"].indexOf(a.status) - ["fail", "warn", "skip", "pass"].indexOf(b.status)));
    detail.innerHTML = v(html`
      ${head("Health", ["Checks are derived from each automation's definition: its executor, tools, paths, connectors, knowledge and extra checks. A failing check blocks runs."], "")}
      <div class="note-act">${stats([["Healthy", count("pass"), "ok"], ["Warnings", count("warn"), count("warn") ? "warn" : ""], ["Failing", count("fail"), count("fail") ? "bad" : ""], ["Definition problems", data.problems.length, data.problems.length ? "bad" : ""]])}${btn("Re-check everything", { icon: "refresh", data: { recheck: "1" } })}</div>
      ${reads ? readsCard(reads) : ""}
      ${safe ? html`${safe.error ? "" : resultCards(safe)}${safeCard(safe)}` : ""}
      ${data.problems.length ? card({ icon: "alert", title: "Definition problems", tag: data.problems.length, body: tbl(["File", "Problem", ""], data.problems.map((p, i) => [html`<span class="mono">${p.file}</span>`, html`${ticks(p.message)}${p.fix ? html`<div class="sub2 ok">Hangar can fix this: ${p.fix}.</div>` : ""}`, p.fixable ? questionOf(p.question, { fix: null }, { compact: true }) : ""])), note: "Fix… shows the exact change before anything is written. Or fix the file yourself; Hangar reloads definitions on its own." }) : ""}
      ${sorted.map((r) => {
        const id = r.subject.replace(/^automation:/, "");
        return card({ icon: r.subject === "app" ? "server" : "bot", title: r.subject === "app" ? "Hangar" : id, right: html`${checkPill(r.status)}${r.subject !== "app" ? lnk("open", `#/automations/${id}`) : ""}`, body: checksHtml(r) });
      })}
      ${!reports.length ? empty("Nothing to check yet.", "", { icon: "pulse" }) : ""}`);
    detail.querySelector("[data-recheck]").onclick = recheck;
    bindFixAll(detail, refresh);
    if (reads) bindReads(detail, reads, refresh);
    // Fix… is the question's choice; the first problem takes Enter.
    const fixable = data.problems.filter((p) => p.fixable);
    detail.querySelectorAll(".q").forEach((block, k) => {
      const p = fixable[k];
      bindQuestion(block, p.question, { fix: async () => { await fixProblem(p); return undefined; } }, { id: p.key, primary: k === 0 });
    });
  };
  const recheck = async () => {
    toast("Re-checking…", "info");
    const data = await post("/health").catch((e) => { toast(e.message, "bad"); return null; });
    if (data) { adopt(await loadFixAll()); await fetchReads(); await draw(data); toast("Checked"); }
  };
  if (params.query.get("recheck")) {
    setQuery({ recheck: "" }, { replace: true });
    const data = await load(detail, () => post("/health"), { skel: skelDetail(3), what: "health" });
    adopt(await loadFixAll());
    await fetchReads();
    if (data) await draw(data);
  } else {
    const data = await load(detail, () => api("/health"), { skel: skelDetail(3), what: "health" });
    adopt(await loadFixAll());
    await fetchReads();
    if (data) await draw(data);
  }
  // Shift+A opens Fix all safe: the exact combined change, and nothing is written until Apply.
  const stopKeys = pageKeys({ A: () => { if (!safe?.fixes?.length) return false; openFixAll(refresh); return undefined; } });
  const stopLive = onChange(["health", "registry", "suggestion", "knowledge"], async () => {
    const [d, f] = await Promise.all([api("/health").catch(() => null), loadFixAll()]);
    adopt(f);
    await fetchReads();
    if (d) draw(d);
  }, 800);
  return () => { stopKeys(); stopLive(); };
}
