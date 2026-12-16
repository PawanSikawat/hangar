// App-wide overlays and shell states, drawn over the Overview.
import { view, VIEWS, html, palette, dialog, dialogActions, toasts, top, layout, alert, code } from "../mock.js";

const under = (ctx) => VIEWS.overview.states.default.render(ctx);

/** No session: the one thing the page can do is say how to get one (#10). */
function locked({ expired = false } = {}) {
  top(["Hangar"]);
  layout("canvas").detail(html`<div class="locked">
    ${expired ? alert("That link was used or has expired.", "Each link works once, for 30 seconds. Run it again.", "warn") : ""}
    <div class="card"><div class="pad stack">
      <h2>Open Hangar from your terminal</h2>
      <p>This page has no session yet. Hangar answers only a page opened with <span class="mono">hangar open</span>, so a program that can reach this address cannot read your drafts or act as you.</p>
      ${code("hangar open", { lang: "text" })}
      <p class="muted">It opens this page signed in. Each browser keeps its own session until it is idle for 30 days, or you sign out everywhere (Settings, or <span class="mono">hangar open --rotate</span>).</p>
    </div></div>
  </div>`);
}

view("shell", {
  label: "Shell and overlays", icon: "layers", nav: "overview", shape: "canvas", summary: "The palette, quick capture, toasts and connection states, on any page.",
  states: {
    palette: {
      label: "Go to… (⌘K), no query", covers: ["pages", "actions", "my open items"],
      render: (c) => { under(c); palette("", [["Pages", "home", "Overview", "Work"], ["Pages", "inbox", "Inbox", "Work"], ["Pages", "todo", "Action items", "Work"], ["Pages", "runs", "Runs", "Work"], ["Pages", "bot", "Automations", "Build"], ["Actions", "plus", "Capture an action item", "c"], ["Actions", "pause", "Pause every trigger", ""], ["Actions", "refresh", "Reload definitions from disk", ""], ["Action items", "todo", "Re-run the RC check on Java 21 before voting", "required · me"]]); },
    },
    "palette-search": {
      label: "Go to… with a query", covers: ["automations", "runs", "skills", "knowledge"],
      render: (c) => { under(c); palette("vote", [["Automations", "bot", "Lumen release vote", "event · release-vote"], ["Runs", "runs", "[VOTE] Release Lumen 3.2.0 from 3.2.0rc2", "running · 14m ago"], ["Runs", "runs", "[VOTE] Release Lumen Providers 2026-12-10", "succeeded · 4d ago"], ["Guidelines", "compass", "Vote format", "local to release-vote"], ["Action items", "todo", "Wait for the [RESULT] of the 3.2.0 vote", "optional · someone"]]); },
    },
    "palette-tag": {
      label: "Go to… #lumen, everything with a tag", covers: ["#tag matches tags across Build"],
      render: (c) => { under(c); palette("#lumen", [["Automations", "bot", "Lumen release vote", "#lumen #team #release"], ["Automations", "bot", "Lumen discussions", "#lumen"], ["Skills", "book", "RC verification", "global · #lumen #release"], ["Skills", "book", "Provider package checks", "local to release-vote · #lumen #release"], ["Guidelines", "compass", "Lumen naming", "global · #lumen #writing"], ["Knowledge", "layers", "Lumen repository", "#lumen #code"], ["Knowledge", "layers", "Lumen dev list", "#lumen #mail"]]); },
    },
    "palette-none": { label: "Go to… nothing matches", render: (c) => { under(c); palette("kubernetes", []); document.querySelector(".pal .pl").innerHTML = '<div class="empty"><b>Nothing matches.</b><span>Try an automation, an item or a page name.</span></div>'; } },
    capture: {
      label: "Quick capture (c)", covers: ["POST /items/capture", "⌘↵ saves"],
      render: (c) => { under(c); dialog("Capture an action item", html`<div class="capture"><textarea>Tell the release manager the NOTICE fix is merged, by Friday</textarea></div><div class="muted">The first line is the title; anything after is detail. Claude suggests the owner, priority, tags and a plan. <kbd>⌘</kbd><kbd>↵</kbd> to save.</div>`, dialogActions("Capture"), { icon: "plus" }); },
    },
    toasts: { label: "Toasts", covers: ["ok", "info", "warn", "bad", "with a link"], render: (c) => { under(c); toasts([["Run started", "ok", "Watch it"], ["Claude is triaging it", "info"], ["Paused", "warn"], ["The action failed: gh exited 1", "bad"]]); } },
    help: { label: "Keyboard help (?)", render: (c) => { under(c); toasts([["j/k move · ↵ open · c capture · ⌘K go to · on items: d done, s status, 1–3 priority, x drop, t triage", "info"]]); } },
    offline: { label: "Reconnecting", offline: true, render: (c) => under(c) },
    locked: { label: "No session: open Hangar from the terminal", locked: true, covers: ["every /api call needs a session (#10)", "hangar open", "copy"], render: () => locked() },
    "locked-expired": { label: "The sign-in link was used or expired", locked: true, covers: ["one-time, 30 seconds"], render: () => locked({ expired: true }) },
    collapsed: { label: "Navigation group collapsed", collapsed: ["Govern"], render: (c) => under(c) },
  },
});
