// Entry point: the shell, live updates and the routes.
//
// To add a page: write views/<page>.js exporting a render function, register its
// routes here (split pages share a `group` so the list keeps its place), and add
// it to NAV in shell.js.

import { route, startRouter } from "./router.js";
import { installGlobalBehaviours } from "./page.js";
import { installPalette } from "./palette.js";
import { installSecretToggle } from "./secret.js";
import { installShell, syncShell, refreshBadges, libraryHash } from "./shell.js";
import { startLive, onChange, resync } from "./live.js";
import { api, signIn, whenLocked, whenChanged } from "./api.js";
import { startFriction } from "./friction.js";
import { renderLocked } from "./views/locked.js";
import { renderOverview } from "./views/overview.js";
import { renderInbox } from "./views/inbox.js";
import { renderItems } from "./views/items.js";
import { renderRuns, renderCase } from "./views/runs.js";
import { renderAutomations } from "./views/automations.js";
import { renderDocs, renderKnowledge, renderConnectors, renderActions } from "./views/library.js";
import { renderHealth } from "./views/health.js";
import { renderAudit } from "./views/audit.js";
import { renderAlerts } from "./views/alerts.js";
import { renderSettings } from "./views/settings.js";
import { renderFriction } from "./views/friction.js";
import { renderAgents } from "./views/agents.js";
import { renderStart } from "./views/start.js";

route("#/overview", renderOverview);
route("#/inbox", renderInbox, { group: "inbox" });
route("#/inbox/:id", renderInbox, { group: "inbox" });
route("#/items", renderItems, { group: "items" });
route("#/items/:id", renderItems, { group: "items" });
route("#/runs", renderRuns, { group: "runs" });
route("#/runs/:id", renderRuns, { group: "runs" });
route("#/cases/:id", renderCase);
route("#/automations", renderAutomations, { group: "automations" });
route("#/automations/:id", renderAutomations, { group: "automations" });
// #30: the sidebar's Library opens the tab last used.
route("#/library", () => { location.replace(libraryHash()); });
route("#/skills", (h, p) => renderDocs(h, p, "skill"), { group: "skills" });
route("#/skills/:id", (h, p) => renderDocs(h, p, "skill"), { group: "skills" });
route("#/guidelines", (h, p) => renderDocs(h, p, "guideline"), { group: "guidelines" });
route("#/guidelines/:id", (h, p) => renderDocs(h, p, "guideline"), { group: "guidelines" });
route("#/knowledge", renderKnowledge, { group: "knowledge" });
route("#/knowledge/:id", renderKnowledge, { group: "knowledge" });
route("#/connectors", renderConnectors);
route("#/actions", renderActions);
route("#/health", renderHealth);
route("#/audit", renderAudit);
route("#/alerts", renderAlerts);
route("#/agents", renderAgents);
route("#/start", renderStart);
route("#/settings", renderSettings);
route("#/settings/friction", renderFriction);

// A session first (#10): without one every /api call but /meta is refused.
const session = await signIn();
await installShell();
installGlobalBehaviours();
installPalette();
installSecretToggle();
window.addEventListener("hashchange", syncShell);
syncShell();
const view = document.getElementById("view");
let locked = false;
const lock = (opts) => { locked = true; document.getElementById("subnav").hidden = true; renderLocked(view, opts); };
// Signed out while open (Sign out everywhere, a session that expired): every
// later call is refused, so the page says how to get back in.
whenLocked(() => lock());
whenChanged(resync);
// Signed in from another tab of this address: this one follows.
window.addEventListener("storage", (e) => { if (locked && e.key === "hangar.token" && e.newValue) location.reload(); });
if (session.authed) {
  startLive();
  startFriction();
  refreshBadges();
  // First visit (#47): a home that never ran anything, or a setup left half-done, opens the first-run page.
  if (!location.hash || location.hash === "#/overview") {
    const offered = await api("/setup").then((s) => s.offer, () => false);
    if (offered) location.hash = "#/start";
  }
  onChange(null, refreshBadges, 800);
  startRouter(view);
} else {
  lock({ expired: session.expired });
}
