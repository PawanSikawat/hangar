import { view, layout, top, html, ic, join, input, row, dhead, head, card, empty, tag, lnk, meta, skelRows, skelDetail } from "../mock.js";
import { SKILLS, GUIDELINES } from "../data.js";
import { tagBar, tagLine, withTags } from "../tags.js";
import { descLine } from "../describe.js";

const TEXT = {
  skill: ["Skills", "book", "How to do a task. Global skills are shared; local skills belong to one automation (in its skills/ folder). Each is a Claude Code skill, copied into every run that links it.", "Add skills/<id>/SKILL.md to your Hangar home."],
  guideline: ["Guidelines", "compass", "How an automation must behave. They go into the agent's system prompt. Hard limits belong in an automation's capabilities and permissions, not here.", "Add guidelines/<id>.md to your Hangar home."],
};
const BODY = {
  "pr-checks": html`<h1>PR checks</h1><p>Check a pull request before approving it. Work in <code>~/pr-checks/&lt;pr-number&gt;</code>.</p><h2>1. Fetch</h2><pre><code>git fetch origin pull/&lt;pr-number&gt;/head:pr</code></pre><h2>2. Tests and lint</h2><ul><li><code>make test</code> must pass</li><li><code>make lint</code> must be clean</li></ul><h2>3. Licences</h2><p>Check licence headers on every changed file; a missing header is a blocker.</p><h2>4. Build and smoke-test</h2><p>Build with <code>make build</code>, install it in a fresh venv and run one of the storage examples.</p>`,
  "review-format": html`<p>A review reply has three parts, in this order:</p><ol><li><b>The verdict</b> on its own line: <code>Approve (review only)</code>.</li><li><b>What was checked</b>, as a short list.</li><li><b>On what</b>: OS, architecture, Python version.</li></ol><blockquote>Never explain an Approve at length. Request changes states the failing check and the exact output.</blockquote>`,
};

function listPane(kind, sel, all, tags = []) {
  const docs = withTags(all, tags);
  return html`<div class="list-top">${input("", { ph: "Filter by name or #tag", icon: "search", type: "search" })}${tagBar(all, tags)}</div><div class="rows">${docs.length ? docs.map((d) => row(ic(TEXT[kind][1], "i ri"), html`<a href="#">${d.name}</a>`, "", meta([d.local ? `local to ${d.auto}` : "global", ...(d.tags || []).map((t) => `#${t}`), d.desc]), { on: d.id === sel, id: d.id }))
    : empty(`No ${kind}s yet.`, "", { icon: TEXT[kind][1] })}</div>`;
}

export function docsPage(kind, sel, { docs = null, loading = false, tags = [], tagEdit = null, desc = "generated", descText = null } = {}) {
  const all = docs ?? (kind === "skill" ? SKILLS : GUIDELINES);
  const [title, icon, lede] = TEXT[kind];
  const d = all.find((x) => x.id === sel);
  top(d ? ["Build", title, d.name] : ["Build", title]);
  const { list, detail } = layout("split", { sel: !!d || loading });
  if (loading) { list(html`<div class="rows">${skelRows(4)}</div>`); detail(skelDetail(2)); return; }
  list(listPane(kind, sel, all, tags));
  if (!d) { detail(html`${head(title, [], lede)}${empty(all.length ? `Select a ${kind}` : `No ${kind}s yet`, all.length ? "" : TEXT[kind][3], { icon })}`); return; }
  const path = d.local ? `~/Hangar/automations/${d.auto}/${kind}s/${d.id}${kind === "skill" ? "/SKILL.md" : ".md"}` : `~/Hangar/${kind}s/${d.id}${kind === "skill" ? "/SKILL.md" : ".md"}`;
  detail(html`
    ${dhead(tag(d.local ? `local to ${d.auto}` : "global"), "", { href: "#", label: title })}
    ${head(d.name, [html`<span class="mono">${path}</span>`, html`<span>used by ${join(d.used.map((a) => lnk(a, "#")), ", ")}</span>`], descText ?? d.desc)}
    ${descLine(desc)}
    ${tagLine(d.tags || [], { editing: tagEdit, file: path.replace("~/Hangar/", "") })}
    ${card({ icon, title: kind === "skill" ? "SKILL.md" : "Guideline", body: html`<div class="md">${BODY[d.id] || html`<p>${d.desc}</p><ul><li>Lead with the point.</li><li>Name the thing; avoid “this” without a noun.</li><li>No sign-offs, no AI disclaimers.</li></ul>`}</div>` })}`);
}

view("skills", {
  label: "Skills", icon: "book", summary: "How to do a task. Global, or local to one automation.",
  states: {
    index: { label: "Index", covers: ["GET /skills"], render: () => docsPage("skill", "") },
    global: { label: "Global skill", sel: true, covers: ["SKILL.md rendered", "used by"], render: () => docsPage("skill", "pr-checks") },
    local: { label: "Local skill", sel: true, render: () => docsPage("skill", "api-checks") },
    empty: { label: "Empty", render: () => docsPage("skill", "", { docs: [] }) },
    loading: { label: "Loading", sel: true, render: () => docsPage("skill", "", { loading: true }) },
    "tag-filter": { label: "Filtered by #review", covers: ["tag strip", "?tag=review"], render: () => docsPage("skill", "", { tags: ["review"] }) },
    "desc-yours": { label: "Description written by you", sel: true, covers: ["never overwritten"], render: () => docsPage("skill", "pr-checks", { desc: "yours" }) },
    "desc-updating": { label: "File changed: description updating", sel: true, covers: ["regenerated on content change"], render: () => docsPage("skill", "pr-checks", { desc: "updating" }) },
    "desc-stale": { label: "Your description may be stale", sel: true, covers: ["Describe it for me", "Keep mine"], render: () => docsPage("skill", "pr-checks", { desc: "yours-stale" }) },
    "desc-missing": { label: "No description yet: being written", sel: true, render: () => docsPage("skill", "api-checks", { desc: "missing", descText: "" }) },
    "desc-failed": { label: "Writing one failed", sel: true, covers: ["error shown", "Try again"], render: () => docsPage("skill", "api-checks", { desc: "failed", descText: "" }) },
    "desc-no-tool": { label: "No description, no AI tool ready", sel: true, render: () => docsPage("skill", "api-checks", { desc: "no-tool", descText: "" }) },
    "tag-add": { label: "Tagging a local skill", sel: true, covers: ["front matter tags", "PUT /skills/:id/tags?automation="], render: () => docsPage("skill", "api-checks", { tagEdit: "" }) },
  },
});
