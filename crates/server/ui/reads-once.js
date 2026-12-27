// Paths only one run named (#88, `named_once` of GET /health/reads): the pieces of the Health card and the switch dialog that
// show them apart from what can be granted. A name in one run's commands can come from text the run read, so such a path is
// listed muted, with no Add button and no count of reads, and the switch does not count it as lost. Imports only components.js.
import { html } from "./components.js";

export const ONCE_NOTE = "Named in one run only: these names come from what the run did and may have been steered by text it read, so Hangar does not offer them as grants. A path read in two runs moves up to the list above.";

/** Whether any automation of the report has such a path. */
export const hasOnce = (automations) => automations.some((a) => (a.named_once || []).length > 0);

/** One automation's paths, under its row: a muted heading and each path with whether it is a file or a folder. */
export const onceList = (list) => html`<div class="rd-once"><div class="muted">Named in one run only</div>${list.map((o) => html`<div><span class="mono">${o.path}</span> <span class="muted">${o.folder ? "folder" : "file"}</span></div>`)}</div>`;

/** The switch dialog's block: every automation's such paths, apart from what it would lose. Nothing when there are none. */
export const onceSwitch = (automations) => (automations || []).length
  ? html`<div class="rd-once"><div class="muted">Also named in one run only, not counted above:</div>${automations.map((a) => html`<div><b>${a.id}</b>: ${a.named_once.map((o, i) => html`${i ? ", " : ""}<span class="mono">${o.path}</span>`)}</div>`)}<div class="muted">${ONCE_NOTE}</div></div>`
  : "";
