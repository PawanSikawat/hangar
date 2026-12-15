// Entry point: the shell, live updates and the routes.
//
// To add a page: write views/<page>.js exporting a render function, register its
// routes here (split pages share a `group` so the list keeps its place), and add
// it to NAV in shell.js.

import { route, startRouter } from "./router.js";
import { installGlobalBehaviours } from "./page.js";
import { installPalette } from "./palette.js";
import { installShell, syncShell, refreshBadges } from "./shell.js";
import { startLive, onChange } from "./live.js";
import { renderOverview } from "./views/overview.js";
import { renderInbox } from "./views/inbox.js";
import { renderItems } from "./views/items.js";
import { renderRuns, renderCase } from "./views/runs.js";
import { renderAutomations } from "./views/automations.js";
import { renderDocs, renderKnowledge, renderConnectors, renderActions } from "./views/library.js";
import { renderHealth } from "./views/health.js";
import { renderAudit } from "./views/audit.js";
import { renderSettings } from "./views/settings.js";
import { renderAgents } from "./views/agents.js";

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
route("#/agents", renderAgents);
route("#/settings", renderSettings);

await installShell();
installGlobalBehaviours();
installPalette();
window.addEventListener("hashchange", syncShell);
syncShell();
startLive();
refreshBadges();
onChange(null, refreshBadges, 800);
startRouter(document.getElementById("view"));
