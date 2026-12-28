// Export and import an automation as one file (#89). Hangar's server decides every rule (what goes in a bundle, what a
// tick means, that nothing lands live, the hash a review is good for); this draws what it says and carries the owner's
// ticks and choices. Everything a bundle says (names, texts, commands, ids) is outside text: it only goes through `html`,
// which escapes it.

import { api, post } from "./api.js";
import { html, v, btn, alert, pill, check, diff, ic, grid, kv, code, field, input, checkRing, skelRows, tbl } from "./components.js";
import { dialog, toast } from "./page.js";

const mono = (t) => html`<span class="mono">${t}</span>`;
/** Words from the server with `names` in backticks: the names in the mono face. */
const words = (t) => (typeof t === "string" ? t.split("`").map((p, i) => (i % 2 ? mono(p) : p)) : t);
const plural = (n, one, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
const kb = (n) => (n < 1024 ? `${n} B` : `${(n / 1024).toFixed(1)} KB`);

// ---- export --------------------------------------------------------------------------------------------------------------

const REFUSED = {
  secret: "A secret-like value stopped the export.",
  symlink: "A link in the folder stopped the export.",
  binary: "A file that is not text stopped the export.",
  size: "The bundle would be too big.",
  load: "This automation does not load, so it is not exported.",
  hidden: "A hidden character stopped the export.",
  path: "A name in the folder is not allowed in a bundle.",
};

/** The text of an export, per file group, for the "goes in" list. */
function goesIn(files) {
  const own = files.filter((f) => f.label.startsWith("automation/"));
  const shared = files.filter((f) => !f.label.startsWith("automation/") && !f.label.startsWith("actions/"));
  const actions = files.filter((f) => f.label.startsWith("actions/"));
  return html`<ul>${own.map((f) => html`<li>${mono(f.label.replace(/^automation\//, ""))} <span class="muted">${kb(f.bytes)}</span></li>`)}</ul>
    ${shared.length || actions.length ? html`<div class="muted">From the rest of the home:</div><ul>${shared.map((f) => html`<li>${mono(f.label)} <span class="muted">${kb(f.bytes)}</span></li>`)}${actions.map((f) => html`<li>Action ${mono(f.label.replace(/^actions\//, ""))} <span class="muted">its entry in actions.yaml</span></li>`)}</ul>` : ""}`;
}

function exportBody(r, opts) {
  const needs = r.needs || {};
  const conns = Object.entries(needs.connectors || {});
  return html`<div class="stack">
    <div class="muted">One file you can keep, send or import into another Hangar. It is made from the files as you wrote them.</div>
    <div class="exp-cols">
      <div class="exp-box"><b>Goes in</b>${goesIn(r.files)}</div>
      <div class="exp-box never"><b>Named, never included</b>
        <ul>${conns.map(([c, l]) => html`<li>Connector ${mono(c)} at level ${mono(l)}, by name only</li>`)}${(needs.profile || []).map((k) => html`<li>Profile key ${mono(k)}, never its value</li>`)}${!conns.length && !(needs.profile || []).length ? html`<li class="muted">Nothing</li>` : ""}</ul>
        <b>Never goes in</b><ul>${(r.never || []).map((n) => html`<li>${n}</li>`)}</ul>
      </div>
    </div>
    <div class="imp-row${opts.with_evals ? "" : " off"}">${check("", opts.with_evals, { name: "with_evals" })}<div class="imp-what"><b>Include its evals</b><div class="sub2">Left out by default: evals keep the text of real events. Tick this only if you have read them.</div></div></div>
    ${r.warnings.map((w) => alert("Look at this before you export.", w, "warn"))}
    ${r.findings.map((f) => html`<div class="imp-row">${check("", opts.not_secret.has(f.key), { name: `ns:${f.key}` })}<div class="imp-what"><b>This is not a secret</b><div class="sub2">${mono(f.file)}, line ${f.line}: ${f.rule}. Tick it only if you have looked; the value is never shown here.</div></div></div>`)}
    <div class="muted">${plural(r.files.length, "file")} · ${kb(r.files.reduce((n, f) => n + f.bytes, 0))} of 1 MiB · written to ${mono("exports/")} in your home. The text is checked for secrets first.</div>
  </div>`;
}

function refusedBody(r) {
  const { kind, message } = r.refused;
  return html`<div class="stack">${alert(REFUSED[kind] || "The export was stopped.", message, "bad")}<div class="muted">Nothing was written.</div></div>`;
}

/** Export…: what goes in, what never does, and the file written once the owner says so. */
export async function exportFlow(a) {
  const opts = { with_evals: false, not_secret: new Set() };
  for (;;) {
    let r;
    try {
      r = await api(`/automations/${encodeURIComponent(a.id)}/export/preview`, { method: "POST", body: { with_evals: opts.with_evals, not_secret: [...opts.not_secret] } });
    } catch (e) {
      if (e.status === 404) r = { refused: { kind: "load", message: `${e.message}. An export is imported the same way, so it has to load first: fix it in Health, then export again.` } };
      else {
        toast(`Not exported: ${e.message}`, "bad");
        return;
      }
    }
    if (r.refused) {
      await dialog(`Export ${a.name}`, refusedBody(r), html`${btn("Close", { kind: "quiet", data: { act: "no" } })}`, { icon: "ext", wide: true });
      return;
    }
    const open = r.findings.some((f) => !opts.not_secret.has(f.key));
    const out = await dialog(`Export ${a.name}`, exportBody(r, opts), html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn(r.warnings.length ? "Export anyway" : "Export", { kind: "primary", icon: "ext", data: { act: "go" }, disabled: open })}`, {
      icon: "ext",
      wide: true,
      onOpen: (dlg) => {
        // A tick of a finding or of the evals changes what the export would be: look again, with the ticks kept.
        dlg.querySelectorAll("input[type=checkbox]").forEach((c) => c.addEventListener("change", () => {
          if (c.name === "with_evals") opts.with_evals = c.checked;
          else if (c.name.startsWith("ns:")) (c.checked ? opts.not_secret.add(c.name.slice(3)) : opts.not_secret.delete(c.name.slice(3)));
          dlg.closest(".scrim").querySelector("[data-act='again']")?.click();
        }));
        const again = document.createElement("button");
        again.dataset.act = "again";
        again.hidden = true;
        dlg.appendChild(again);
      },
    });
    if (out?.act === "again") continue;
    if (out?.act !== "go") return;
    try {
      const done = await api(`/automations/${encodeURIComponent(a.id)}/export`, { method: "POST", body: { with_evals: opts.with_evals, not_secret: [...opts.not_secret] } });
      await exportDone(a, r, done);
    } catch (e) {
      toast(`Not exported: ${e.message}`, "bad");
    }
    return;
  }
}

async function exportDone(a, r, done) {
  const needs = r.needs || {};
  const conns = Object.keys(needs.connectors || {});
  const keys = needs.profile || [];
  const paths = needs.machine_paths || [];
  const out = await dialog("Exported", html`<div class="stack">
    ${alert("Saved, with no secret in it.", "The file is on this computer only. Nothing was sent anywhere.", "ok")}
    <div class="kv"><small>Written to</small><b class="mono">${done.path}</b></div>
    ${grid(3, [kv("Files", String(done.files), kb(r.files.reduce((n, f) => n + f.bytes, 0))), kv("Needs from the other home", `${plural(conns.length, "connector")}, ${plural(keys.length, "profile key")}`, [...conns, ...keys].join(", ")), kv("Paths only on this machine", String(paths.length), paths.map((p) => p.path).join(", "))])}
    <div class="muted">Import it on another Hangar with Import… on Automations, by dropping it on the list, or with ${mono(`hangar import ${done.path.split("/").pop()}`)}. Nothing runs there until it is accepted.</div>
  </div>`, html`${btn("Copy path", { kind: "quiet", icon: "copy", data: { act: "copy", keep: "1" } })}${btn("Done", { kind: "quiet", data: { act: "no" } })}${btn("Download", { kind: "primary", icon: "download", data: { act: "download" } })}`, {
    icon: "check",
    onOpen: (dlg) => dlg.querySelector("[data-act=copy]")?.addEventListener("click", async () => {
      try { await navigator.clipboard.writeText(done.path); toast("Path copied.", "ok"); } catch { toast(done.path, "info"); }
    }),
  });
  if (out?.act === "download") {
    const url = URL.createObjectURL(new Blob([done.text], { type: "text/yaml" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = done.path.split("/").pop();
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
}

// ---- import --------------------------------------------------------------------------------------------------------------

const REFUSALS = {
  not_a_bundle: "This is not a Hangar bundle.",
  newer: "It was made by a newer Hangar.",
  too_big: "The file is too big.",
  bad_path: "A file inside it has a name that is not allowed.",
  hidden: "It holds hidden characters.",
  does_not_load: "The automation in it does not load.",
  secret: "It holds what looks like a secret.",
};

function refusedDialog(name, e) {
  return dialog("Import an automation", html`<div class="stack">${alert(REFUSALS[e.kind] || "It cannot be imported.", e.message, "bad")}<div class="muted">File: ${mono(name)}. Nothing was imported.</div></div>`, html`${btn("Close", { kind: "quiet", data: { act: "no" } })}${btn("Choose another file", { kind: "primary", icon: "download", data: { act: "again" } })}`, { icon: "download" });
}

/** One thing to tick. */
const imp = (t, { disabled = false, on = true, right = "", sub = null } = {}) =>
  html`<div class="imp-row${on ? "" : " off"}${t?.required ? " need" : ""}">${check("", on, { name: `t:${t.id}`, a: disabled ? { disabled: "" } : {} })}<div class="imp-what"><b>${words(t.words)}</b>${sub ?? (t.detail?.length && t.tier !== "runs_as_you" ? html`<div class="sub2">${t.detail.map((l, i) => html`${i ? html`<br>` : ""}${l}`)}</div>` : "")}${t.note ? html`<div class="sub2">${t.note[0].toUpperCase() + t.note.slice(1)}.</div>` : ""}</div>${right}</div>`;

const sec = (title, note, body) => html`<div class="imp-sec"><h4>${title} <span class="muted">${note}</span></h4>${body}</div>`;

/** " · made by Hangar 0.1.2 on 28 Dec 2026, 10:15" from the file's own (outside) words; html escapes them. */
const madeBy = (view) => {
  if (!view.hangar_version) return "";
  const d = new Date(view.exported_at);
  const when = Number.isNaN(d.getTime()) ? view.exported_at : d.toLocaleString([], { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit" });
  return html` · made by Hangar ${view.hangar_version}${when ? html` on ${when}` : ""}`;
};

const choice = (name, opts) => html`<div class="imp-choice">${opts.map(([val, label, note, on]) => html`<label class="radio${on ? " on" : ""}"><input type="radio" name="${name}" value="${val}"${on ? html` checked` : ""}><i></i><span><b>${label}</b>${note ? html`<div class="sub2 muted">${note}</div>` : ""}</span></label>`)}</div>`;

const PICK_LABEL = {
  skill: { local: ["Keep the bundle's copy as this automation's own", "Default. It reads its local copy first; your global skill is not touched."], home: ["Use yours", "Your global skill applies."] },
  guideline: { local: ["Keep the bundle's copy as this automation's own", "Default. Your global guideline is not touched."], home: ["Use yours", ""] },
  knowledge: { home: ["Use yours", "Keep your pack. Usually the same project at a path on this machine."], rename: (c) => [`Add it as ${c.renamed}`, "Writes the bundle's definition under a new id and links it here."] },
  action: { home: ["Use yours", "Your command and contract apply."], rename: (c) => [`Add it as ${c.renamed}`, "Renames it in the permissions and the instructions."] },
};

function reviewBody(view, st) {
  const ticks = view.analysis.ticks;
  const on = (t) => st.ticked.has(t.id);
  const grants = ticks.filter((t) => t.tier === "grant" && t.kind !== "pack");
  const packs = ticks.filter((t) => t.kind === "pack");
  // What the automation cannot start without comes first.
  const runs = ticks.filter((t) => t.tier === "runs_as_you").sort((x, y) => !!y.required - !!x.required);
  const clashOf = (kind, id) => view.analysis.clashes.find((c) => c.kind === kind && c.id === id);
  const pickOf = (c) => st.choices[{ skill: "skills", guideline: "guidelines", knowledge: "knowledge", action: "actions" }[c.kind]]?.[c.id] || c.default;
  const clashBlock = (c) => {
    const labels = PICK_LABEL[c.kind];
    const cur = pickOf(c);
    return html`${imp({ id: `clash-${c.kind}-${c.id}`, words: html`${c.kind[0].toUpperCase() + c.kind.slice(1)} ${mono(c.id)} differs from yours`, detail: [] }, { disabled: true, sub: "" })}${choice(`pick:${c.kind}:${c.id}`, c.options.map((o) => { const l = typeof labels[o] === "function" ? labels[o](c) : labels[o]; return [o, l[0], l[1], o === cur]; }))}${diff(c.diff)}`;
  };
  const needsHome = view.needs_home.map((n) => html`<div class="imp-row">${checkRing("fail")}<div class="imp-what"><b>${n.kind === "connector" ? "Connector" : "Profile key"} ${mono(n.id)} is not set up here</b><div class="sub2">${n.message}. ${n.kind === "connector" ? "The grant above is still offered. The automation arrives with a problem until you add the connector in Connectors." : "Add it in Settings before it runs."}</div></div></div>`);
  const files = view.files.filter((f) => /SKILL\.md$|^guidelines\/|\/guidelines\/|runbook|automation\.yaml$/.test(f.label) || f.label.startsWith("automation/"));
  return html`<div class="stack">
    <div class="muted">From ${mono(st.name)}${madeBy(view)}. Nothing has been written.</div>
    <div class="imp-id">${field("Its id here", input(st.id, { mono: true, name: "id" }), { help: st.idTaken ? html`${mono(st.suggested)} was already used here, so Hangar suggests ${mono(st.id)}. Nothing is overwritten; you can change it.` : html`Hangar picks the folder: automations/${st.id}/. You can change the id.` })}</div>
    ${alert("It arrives paused. Nothing starts until you resume it.", html`${view.starts} Resuming is a separate click, after you have read this.`, "info")}
    ${sec("What it may reach", "tick each one; one left unticked is left out of the file", html`<div class="stack tight">${grants.map((t) => html`<div class="${t.needs.length ? "imp-rung" : ""}">${imp(t, { on: on(t) })}</div>`)}${grants.length ? "" : html`<div class="muted">Nothing: it only reads its own workspace.</div>`}</div>`)}
    ${packs.length ? sec("Knowledge", "a new pack waits for Reindex: nothing is read, pulled or indexed until you click it", html`<div class="stack tight">${packs.map((t) => html`${imp(t, { on: on(t), right: pill("waits for Reindex", "info"), sub: html`<div class="sub2">${t.detail.map((l, i) => html`${i ? html`<br>` : ""}${l}`)}</div>` })}${view.analysis.clashes.filter((c) => c.kind === "knowledge" && t.words.includes(c.id)).map((c) => choice(`pick:knowledge:${c.id}`, c.options.map((o) => { const l = typeof PICK_LABEL.knowledge[o] === "function" ? PICK_LABEL.knowledge[o](c) : PICK_LABEL.knowledge[o]; return [o, l[0], l[1], o === pickOf(c)]; })))}`)}</div>`) : ""}
    ${runs.length ? sec("Runs as you, outside the sandbox", "each has its own tick, off until you tick it; there is no tick for all", html`<div class="imp-run"><div class="muted">These are programs Hangar starts as you, with your files and your login. Read each one whole before you tick it.</div>${runs.map((t) => html`${imp(t, { on: on(t), sub: t.required ? html`<div class="sub2"><b class="bad">Needed:</b> ${t.required}.</div>` : "" })}${t.detail?.length ? code(t.detail.join("\n"), { lang: "text", copy: false }) : ""}`)}</div>`) : ""}
    ${sec("Needs from this home", "Hangar never creates these", html`<div class="stack tight">${needsHome.length ? needsHome : html`<div class="imp-row">${checkRing("pass")}<div class="imp-what"><b>Nothing is missing</b><div class="sub2">its connectors and profile keys are set up here</div></div></div>`}</div>`)}
    ${view.analysis.clashes.some((c) => c.kind === "skill" || c.kind === "guideline" || c.kind === "action") ? sec("Names you already have", "nothing is overwritten", html`<div class="stack tight">${view.analysis.clashes.filter((c) => c.kind !== "knowledge").map(clashBlock)}</div>`) : ""}
    ${view.analysis.notes.length ? html`<div class="stack tight">${view.analysis.notes.map((n) => html`<div class="muted">${n}</div>`)}</div>` : ""}
    ${sec("Instructions it brings", "shown whole; they steer drafts, never what it may do", html`<div class="stack tight">${files.map((f) => html`<details class="card fold"><summary class="h"><b>${f.label}</b><span class="muted">${f.text.split("\n").length} lines</span></summary><div class="pad">${code(f.text, { lang: "text", copy: false })}</div></details>`)}</div>`)}
    ${view.findings.map((f) => html`<div class="imp-row">${check("", st.notSecret.has(f.key), { name: `ns:${f.key}` })}<div class="imp-what"><b>This is not a secret</b><div class="sub2">${mono(f.file)}, line ${f.line}: ${f.rule}. Tick it only if you have looked; the value is never shown here.</div></div></div>`)}
    ${sec("Checked as it would load", "run on the files with nothing written", html`<div class="checks" data-imp-checks>${checksRows(view)}</div>`)}
    <div data-imp-sum>${summary(view, st)}</div>
  </div>`;
}

const checksRows = (view) => view.blocked && !view.checks.length
  ? html`<div class="check-row">${checkRing("fail")}<span class="lab">Import<small>blocked</small></span><span class="det">${view.blocked.message}</span></div>`
  : view.checks.length
    ? view.checks.map((c) => html`<div class="check-row">${checkRing("warn")}<span class="lab">Loads<small>after the write</small></span><span class="det">${c}</span></div>`)
    : html`<div class="check-row">${checkRing("pass")}<span class="lab">Loads<small>definition</small></span><span class="det">every definition loads, with nothing written</span></div>`;

function summary(view, st) {
  if (view.blocked) return html`<div class="imp-sum stop">${ic("alert")}<span><b>Import is off.</b> ${view.blocked.message}</span></div>`;
  const grants = view.analysis.ticks.filter((t) => t.tier === "grant");
  const runs = view.analysis.ticks.filter((t) => t.tier === "runs_as_you");
  const left = grants.filter((t) => !st.ticked.has(t.id)).length;
  return html`<div class="imp-sum">${ic("info")}<span><b>${grants.length - left} of ${grants.length} grants allowed</b>${left ? html` · ${left} left unticked: ${left === 1 ? "it is" : "they are"} left out of the file.` : ""} <b>${runs.filter((t) => st.ticked.has(t.id)).length} of ${runs.length} programs that run as you</b> ticked.</span></div>`;
}

const bodyOf = (a) => ({ id: a.id, ticked: a.ticked, choices: a.choices, not_secret: a.not_secret, pid: a.pid });

/** The dialog shown while a file is read: it is checked as text first, and nothing is written. */
export function showReading(name) {
  let cancelled = false;
  dialog("Import an automation", html`<div class="stack"><div class="muted">Reading ${mono(name)}… It is checked as text first. Nothing is written.</div>${skelRows(3)}</div>`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Import paused", { kind: "primary", icon: "check", disabled: true })}`, { icon: "download", wide: true }).then(() => { cancelled = true; });
  const scrim = [...document.querySelectorAll(".scrim")].pop();
  return { cancelled: () => cancelled, close: () => scrim?.remove() };
}

/** Review a bundle's text and import it for the ticks the owner gives. */
export async function importText(text, name, done = () => {}) {
  const st = { name, ticked: new Set(), choices: {}, notSecret: new Set(), id: "", suggested: "", idTaken: false, pid: null };
  let view;
  const ask = (more = {}) => api("/automations/import/preview", { method: "POST", body: { ...(st.pid ? { pid: st.pid } : { text }), ...(st.id ? { id: st.id } : {}), choices: st.choices, ticked: [...st.ticked], not_secret: [...st.notSecret], ...more } });
  const reading = showReading(name);
  try {
    view = await ask({ ticked: null });
    if (reading.cancelled()) return;
    reading.close();
  } catch (e) {
    reading.close();
    if (reading.cancelled()) return;
    if (e.kind) {
      const out = await refusedDialog(name, e);
      if (out?.act === "again") pickFile(done);
    } else toast(`Not read: ${e.message}`, "bad");
    return;
  }
  st.pid = view.pid;
  st.id = view.id;
  st.suggested = view.id;
  st.idTaken = false;
  // Reaches start ticked (but not what was earned elsewhere); of the programs that run as you, only those the automation
  // cannot start without.
  st.ticked = new Set(view.analysis.ticks.filter((t) => t.on_by_default || t.required).map((t) => t.id));
  // The first look had no ticks to judge by; look again with the ones that start on, so an import that can go ahead says so.
  try { view = await ask(); } catch { /* the first look stands */ }
  const keepTicks = () => { st.ticked = new Set([...st.ticked].filter((i) => view.analysis.ticks.some((t) => t.id === i))); };
  for (;;) {
    const out = await dialog(`Import: ${view.name}`, reviewBody(view, st),
      html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Import paused", { kind: "primary", icon: "check", data: { act: "import" }, disabled: !!view.blocked })}`,
      { icon: "download", wide: true, onOpen: (dlg) => wire(dlg, view, st, ask, (nv) => { view = nv; }) });
    if (out?.act === "redraw") { view = st.next || view; keepTicks(); continue; }
    if (out?.act !== "import") return;
    try {
      const res = await api(`/imports/${encodeURIComponent(st.pid)}/apply`, { method: "POST", body: { id: st.id, ticked: [...st.ticked], choices: st.choices, not_secret: [...st.notSecret], hash: view.hash } });
      toast(`Imported ${res.name}, paused: nothing runs until you resume it.`, "ok", { label: "Undo", onClick: () => undoImport(res.change, done) });
      done(res.id);
    } catch (e) {
      if (e.kind === "stale") {
        const again = await dialog(`Import: ${view.name}`, html`<div class="stack">${alert("Your home changed after this review, so nothing was written.", e.message, "warn")}<div class="muted">Review it again: the ticks you made are kept where they still apply.</div></div>`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Review again", { kind: "primary", icon: "refresh", data: { act: "again" } })}`, { icon: "download", wide: true });
        if (again?.act === "again") { try { view = await ask(); keepTicks(); continue; } catch (err) { toast(`Not read: ${err.message}`, "bad"); } }
      } else toast(`Not imported: ${e.message}`, "bad");
    }
    return;
  }
}

/** Keep the review's state in step with the owner's clicks, and look again at the server's answer. */
function wire(dlg, view, st, ask, setView) {
  const scrim = dlg.closest(".scrim");
  const redraw = () => { const b = document.createElement("button"); b.dataset.act = "redraw"; b.hidden = true; dlg.appendChild(b); b.click(); };
  let seq = 0;
  const look = async (full) => {
    const mine = ++seq;
    try {
      const nv = await ask();
      if (mine !== seq) return;
      setView(nv);
      st.next = nv;
      st.ticked = new Set([...st.ticked].filter((i) => nv.analysis.ticks.some((t) => t.id === i)));
      if (full) return redraw();
      dlg.querySelector("[data-imp-checks]").innerHTML = v(checksRows(nv));
      dlg.querySelector("[data-imp-sum]").innerHTML = v(summary(nv, st));
      dlg.querySelector("[data-act='import']").disabled = !!nv.blocked;
    } catch (e) {
      dlg.querySelector("[data-imp-sum]").innerHTML = v(html`<div class="imp-sum stop">${ic("alert")}<span>${e.message}</span></div>`);
      dlg.querySelector("[data-act='import']").disabled = true;
    }
  };
  dlg.querySelectorAll("input[type=checkbox]").forEach((c) => c.addEventListener("change", () => {
    if (c.name.startsWith("t:")) {
      const id = c.name.slice(2);
      if (c.checked) st.ticked.add(id); else st.ticked.delete(id);
      // A tick another one needs goes off with it.
      for (const t of view.analysis.ticks) if (!c.checked && t.needs.includes(id)) st.ticked.delete(t.id);
      for (const t of view.analysis.ticks) if (c.checked && t.id === id) t.needs.forEach((n) => st.ticked.add(n));
      look(true);
    } else if (c.name.startsWith("ns:")) {
      const k = c.name.slice(3);
      if (c.checked) st.notSecret.add(k); else st.notSecret.delete(k);
      look(true);
    }
  }));
  dlg.querySelectorAll("input[type=radio]").forEach((r) => r.addEventListener("change", () => {
    const [, kind, id] = r.name.split(":");
    const group = { skill: "skills", guideline: "guidelines", knowledge: "knowledge", action: "actions" }[kind];
    (st.choices[group] ||= {})[id] = r.value;
    look(true);
  }));
  dlg.querySelector("input[name=id]")?.addEventListener("change", (e) => { st.id = e.target.value.trim(); st.idTaken = false; look(true); });
  scrim.addEventListener("keydown", () => {}, true);
}

async function undoImport(change, done) {
  try {
    const card = await post(`/imports/${encodeURIComponent(change)}/undo`, {});
    toast(`Undone: ${card.id} and its files are gone.`, "ok");
    done(null);
  } catch (e) {
    toast(`Not undone: ${e.message}`, "bad");
  }
}

// ---- the file: a button, and a drop on the list ---------------------------------------------------------------------------

const MAX_FILE = 1_310_720;

async function readFile(file, done) {
  if (file.size > MAX_FILE) {
    const out = await refusedDialog(file.name, { kind: "too_big", message: `A bundle may hold at most 1 MiB; this file is ${(file.size / 1048576).toFixed(1)} MiB. It was not read.` });
    if (out?.act === "again") pickFile(done);
    return;
  }
  await importText(await file.text(), file.name, done);
}

/** Choose a file with the browser's own picker. */
export function pickFile(done) {
  const input = document.createElement("input");
  input.type = "file";
  input.accept = ".yaml,.yml,.hangar.yaml,text/yaml,text/plain";
  input.onchange = () => input.files[0] && readFile(input.files[0], done);
  input.click();
}

/** Let a file be dropped on `host` (the Automations page): an overlay says nothing is imported until accepted. */
export function wireDrop(host, done) {
  let depth = 0;
  const overlay = () => host.querySelector(".imp-drop");
  const show = () => {
    if (overlay()) return;
    host.style.position ||= "relative";
    host.insertAdjacentHTML("beforeend", v(html`<div class="imp-drop"><div>${ic("download")}<b>Drop the file to review it</b><span class="muted">Nothing is imported until you accept it. The automation arrives paused.</span></div></div>`));
  };
  const hide = () => { depth = 0; overlay()?.remove(); };
  const hasFile = (e) => [...(e.dataTransfer?.types || [])].includes("Files");
  host.addEventListener("dragenter", (e) => { if (hasFile(e)) { depth++; show(); } });
  host.addEventListener("dragover", (e) => { if (hasFile(e)) e.preventDefault(); });
  host.addEventListener("dragleave", () => { if (--depth <= 0) hide(); });
  host.addEventListener("drop", (e) => {
    if (!hasFile(e)) return;
    e.preventDefault();
    hide();
    const f = e.dataTransfer.files[0];
    if (f) readFile(f, done);
  });
}

// ---- the card on an imported automation -----------------------------------------------------------------------------------

/** "Imported … · Undo", and what is left to do before resuming it. */
export async function showImportCard(slot, id, rerender) {
  let c;
  try { c = await api(`/automations/${encodeURIComponent(id)}/import/last`); } catch { return; }
  if (!c || !slot) return;
  const when = new Date(c.at).toLocaleString([], { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
  if (c.state === "reverted") return;
  const undo = c.undo_refused
    ? alert("Not undone: nothing was changed.", c.undo_refused, "bad")
    : alert(`Imported ${when}.`, "Undo puts every file back as it was, and removes what the import added, while none was edited since.", "ok", btn("Undo", { icon: "refresh", data: { undo: "1" } }));
  const held = c.reindex.length
    ? html`<div class="card"><div class="h">${ic("check")}<b>Before you resume it</b><span class="muted">what is left to do</span></div><div class="checks">${c.reindex.map((k) => html`<div class="check-row">${checkRing("warn")}<span class="lab">${k}<small>knowledge</small></span><span class="det">waits for Reindex: not read, not pulled yet</span><span class="fix">${btn("Reindex", { icon: "refresh", cls: "sm", data: { reindex: k } })}</span></div>`)}</div><div class="note muted">Hangar never creates a connector or a profile value. Resume when the checks pass.</div></div>`
    : "";
  slot.innerHTML = v(html`${undo}${held}`);
  slot.querySelector("[data-undo]")?.addEventListener("click", () => undoImport(c.change, () => { location.hash = "#/automations"; rerender?.(); }));
  slot.querySelectorAll("[data-reindex]").forEach((b) => (b.onclick = async () => {
    b.disabled = true;
    try { await post(`/knowledge/${encodeURIComponent(b.dataset.reindex)}/reindex`, {}); toast(`Reindexed ${b.dataset.reindex}.`, "ok"); rerender?.(); } catch (e) { toast(`Not reindexed: ${e.message}`, "bad"); b.disabled = false; }
  }));
}

