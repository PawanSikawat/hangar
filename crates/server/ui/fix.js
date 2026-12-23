// Fix… on a definition that does not load (#14 slice 16): Hangar's own fix as
// the exact change first; else the default AI tool, asked only on a click,
// sees only the lines shown and answers replacements Hangar checks. Nothing
// is written until Apply, and Apply is refused if the file changed since.

import { api, post } from "./api.js";
import { html, btn, diff, alert } from "./components.js";
import { dialog, toast } from "./page.js";

const owner = (file) => (file.split("/")[0] === "automations" ? file.split("/")[1] : file);
const problemLine = (v) => html`<div><span class="mono">${v.file}</span> does not load:</div><div class="muted">${v.problem}</div>`;
const live = (v) => (v.goes_live && v.file.endsWith("automation.yaml") ? html`<div class="muted">${owner(v.file)} has not been running while its file did not load. Applying makes it live again on its trigger.</div>` : "");
const accessNote = (v) => (v.access ? alert(v.file.endsWith("automation.yaml") ? `This can change what ${owner(v.file)} does or may do.` : "This changes more than wording.", "A changed line is outside names, descriptions, tags and step text. Read it before you apply.", "warn") : "");
// What the whole file would bring live (#74): front matter keys beyond name, description and tags, a linked pack's sources.
const bringsNote = (v) => (v.warning ? alert(v.warning, "Nothing of it was loaded while the file did not load. It is your choice: read the file before you apply.", "warn") : "");
const cancel = (label = "Cancel") => btn(label, { kind: "quiet", data: { act: "no" } });

/** Open Fix… for one problem (`{file, key}`); `done()` runs after a change is kept. */
export async function fixProblem(p, done = () => {}) {
  let v;
  try {
    v = await api(`/definitions/fix?file=${encodeURIComponent(p.file)}&key=${encodeURIComponent(p.key)}`);
  } catch (e) { toast(e.message, "bad"); return; }
  const title = `Fix ${owner(v.file)}'s definition?`;
  const askBtn = (label) => btn(label, { kind: v.fixes.length ? "quiet" : "primary", icon: "sparkle", data: { act: "ask" } });
  let d;
  if (v.fixes.length) {
    d = await dialog(title, html`<div class="stack">${problemLine(v)}
      <div>Hangar's fix${v.fixes.length > 1 ? `, ${v.fixes.length} changes` : ""}: ${v.fixes.join(", then ")}.</div>
      ${diff(v.diff)}
      ${v.loads ? html`<div class="sub2 ok">The file then loads.</div>` : alert("Then one problem is left, which Hangar cannot fix by itself:", html`<span class="mono">${v.left || ""}</span>`, "warn")}
      ${accessNote(v)}${bringsNote(v)}${live(v)}
      <div class="muted">Hangar checks it again when you apply. If the file changed since, nothing is written.</div></div>`,
    html`${cancel()}${btn(v.fixes.length > 1 ? `Apply ${v.fixes.length} changes` : "Apply", { kind: "primary", icon: "check", data: { act: "apply" } })}`, { icon: "check", wide: true });
  } else if (v.ask.possible) {
    const [lo, hi] = v.ask.lines;
    d = await dialog(title, html`<div class="stack">${problemLine(v)}
      <div>Hangar has no fix of its own for this one.</div>
      <div>${v.ask.tool} (your default tool) can suggest one. It gets only these lines, with no tools, and answers with replacements for them:</div>
      ${diff([["@", `lines ${lo}–${hi}, sent as they are`], ...v.ask.sent.map((l) => ["", l])])}
      <div class="muted">${v.ask.max_usd != null ? `At most $${v.ask.max_usd.toFixed(2)}, counted in this month's budget.` : `${v.ask.tool} reports no dollar cost; the ask stops after 3 minutes.`} Nothing is written until you apply its change.</div></div>`,
    html`${cancel()}${askBtn(`Ask ${v.ask.tool}`)}`, { icon: "check", wide: true });
  } else {
    d = await dialog(title, html`<div class="stack">${problemLine(v)}<div>Hangar has no fix for this one, and does not ask an AI tool: ${v.ask.why_not}.</div><div class="muted">Fix the file yourself; Hangar reloads definitions on its own.</div></div>`, cancel("Close"), { icon: "check", wide: true });
  }
  if (d?.act === "apply") return apply(v, done);
  if (d?.act === "ask") return ask(v, done);
}

async function ask(v, done) {
  toast(`Asking ${v.ask.tool}… (up to 3 minutes)`, "info");
  let a;
  try {
    a = await post("/definitions/fix/ask", { file: v.file, key: v.key });
  } catch (e) {
    const d = await dialog(`Fix ${owner(v.file)}'s definition?`, html`<div class="stack">${problemLine(v)}${alert(`${v.ask.tool}'s suggestion was not offered.`, e.message, "bad")}<div class="muted">You can ask again, or fix the file yourself.</div></div>`,
      html`${cancel("Close")}${btn("Ask again", { kind: "primary", icon: "sparkle", data: { act: "ask" } })}`, { icon: "check", wide: true });
    if (d?.act === "ask") return ask(v, done);
    return;
  }
  const d = await dialog(`Fix ${owner(a.file)}'s definition?`, html`<div class="stack">${problemLine(a)}
    ${diff(a.diff)}
    <div class="muted">The tool's description, not checked: “${a.summary || ""}”</div>
    <div class="sub2 ok">Hangar checked it: the file then loads. Only lines ${a.ask.lines[0]}–${a.ask.lines[1]} can change.</div>
    ${accessNote(a)}${bringsNote(a)}${live(a)}</div>`,
  html`${cancel()}${btn("Apply", { kind: "primary", icon: "check", data: { act: "apply" } })}`, { icon: "check", wide: true });
  if (d?.act === "apply") return apply(a, done);
}

async function apply(v, done) {
  try {
    const r = await post("/definitions/fix/apply", { file: v.file, key: v.key, hash: v.hash, fix_id: v.fix_id || null });
    if (r.loads) toast(`Fixed · ${r.file} loads again`, "ok");
    else toast(`Applied · ${r.file} still has a problem: ${r.left || ""}`, "warn");
    done(r);
  } catch (e) { toast(`Not changed: ${e.message}`, "bad"); }
}
