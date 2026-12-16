// The page without a session (#10): the one thing it can do is say how to get one.

import { html, v, alert, code } from "../components.js";
import { layout } from "../page.js";
import { setCrumbs } from "../shell.js";

export function renderLocked(host, { expired = false } = {}) {
  setCrumbs(["Hangar"]);
  document.body.dataset.locked = "1";
  // No live feed without a session: say so rather than "reconnecting".
  document.getElementById("conn").innerHTML = v(html`<span class="dot muted"></span><span class="lbl">signed out</span>`);
  const { detail } = layout(host, "canvas");
  detail.innerHTML = v(html`<div class="locked">
    ${expired ? alert("That link was used or has expired.", "Each link works once, for 30 seconds. Run it again.", "warn") : ""}
    <div class="card"><div class="pad stack">
      <h2>Open Hangar from your terminal</h2>
      <p>This page has no session yet. Hangar answers only a page opened with <span class="mono">hangar open</span>, so a program that can reach this address cannot read your drafts or act as you.</p>
      ${code("hangar open", { lang: "text" })}
      <p class="muted">It opens this page signed in. Each browser keeps its own session until it is idle for 30 days, or you sign out everywhere (Settings, or <span class="mono">hangar open --rotate</span>).</p>
    </div></div>
  </div>`);
}
