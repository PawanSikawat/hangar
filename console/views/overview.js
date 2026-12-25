import { view, layout, top, html, head, card, tbl, empty, lnk, runPill, alert, skelCards, btn, ic, dialog, dialogActions, v } from "../mock.js";
import { awayBanner, awayForm } from "../away.js";
import { RUNS } from "../data.js";
import { questionBlock } from "../question.js";
import { todayBlock } from "../today.js";
import { recapCard } from "../recap.js";

const tile = (label, value, sub = "", tone = "") => html`<a class="tile" href="#"><small>${label}</small><b class="${tone}">${value}</b><span>${sub}</span></a>`;

/** Spend this month against the home's cap (#5); `state`: "ok", "near", "reached". */
function spendCard(state = "ok") {
  const spent = { ok: 18.4, near: 41.2, reached: 50.6, held: 18.4 }[state];
  // #88: what runs in flight may still spend is held apart from spend and raises no alert.
  const held = state === "held" ? " · $10.00 held for runs in flight" : "";
  const pct = Math.min(100, Math.round((spent / 50) * 100));
  const tone = state === "reached" ? "bad" : state === "near" ? "warn" : "";
  const fill = state === "reached" ? "var(--bad)" : state === "near" ? "var(--warn)" : "var(--text-2)";
  return card({
    icon: "pulse", title: "Spend this month", aside: "December · every AI-tool call Hangar made", right: lnk("hangar.yaml budget", "#"),
    body: html`<div class="pad stack">
      ${state === "reached" ? alert("Budget reached: this home spent $50.60 of $50.00 this month.", "New runs, triage, descriptions and analyses wait until 1 January or until you raise budget.monthly_usd in hangar.yaml. Verify safety and approved deliveries still run.", "bad") : ""}
      <div><b class="${tone}">$${spent.toFixed(2)}</b> <span class="muted">of $50.00 · ${pct}%</span><div class="meter"><i style="width:${pct}%;background:${fill}"></i></div><span class="muted">3.2M tokens · 4 calls with unknown cost (Codex reports tokens only) · 2 skipped by a cap${held}</span></div>
    </div>
    ${tbl(["Automation", ["This month", "nw"], ["Its cap", "nw"]], [
      ["pr-review", "$12.50", "$30.00"],
      ["issue-triage", html`<span class="muted">2.9M tokens · cost unknown</span>`, "—"],
      [html`<span class="muted">Hangar itself (triage, descriptions, analyses, Verify safety)</span>`, "$1.30", "—"],
    ])}
    <div class="pad muted">By tool: Claude Code $13.80 · Codex 2.9M tokens. By kind: runs $11.90 · deliveries $0.60 (never capped) · Hangar's own calls $1.30.</div>`,
    note: "Caps are in USD per calendar month; a run already going finishes. November: $31.80 · October: $27.15.",
  });
}

// ---- Today (#49): what the engine's GET /today says, in each state ----
const ch = (id, label, effect, widens = false) => ({ id, label, effect, widens });
const HELD_Q = { kind: "held", recommended: "review", reason: "the run showed 2 signs of prompt injection", choices: [ch("review", "Review", "Opens the run that tripped; issue-triage stays held until you decide.")] };
const PROBLEM_Q = { kind: "problem", recommended: "fix", reason: "Hangar has a fix: quote the value on line 9", choices: [ch("open", "Open Health", "Shows the problem with the rest of the checks; nothing changes."), ch("fix", "Fix…", "Shows the exact change first and writes nothing until you agree.")] };
const HEALTH_Q = { kind: "health", recommended: "open", reason: "1 of 1 failing check names a remedy", choices: [ch("recheck", "Check again", "Runs its checks now; nothing is changed."), ch("open", "Open its checks", "Shows each failing check and its remedy.")] };

const L = (kind, title, o = {}) => ({ kind, title, detail: "", automation: null, when: null, href: "#", need: null, ...o });
const need = (key, kind, title, automation, q, critical = false, detail = "") => L("need", title, { automation, href: `#/inbox/${key}`, when: "today 07:02", need: { key, kind, critical, title, detail, question: q } });

const NOW = [
  need("held:issue-triage", "held", "issue-triage is held: a run showed signs of prompt injection", "issue-triage", HELD_Q, true),
  need("health:pr-review", "health", "pr-review: 1 health check fails", "pr-review", HEALTH_Q),
  need("problem:3f9a", "problem", "ci-watch/automation.yaml does not load", "ci-watch", PROBLEM_Q),
  L("draft", "Re: deprecating the legacy plugin layer", { detail: "reply draft waiting", automation: "pr-review", when: "yesterday 17:40" }),
  L("draft", "Weekly digest for the platform channel", { detail: "post draft waiting", automation: "pr-digest", when: "yesterday 09:00" }),
  L("suggestions", "2 suggested change(s) to review", { detail: "rules and settings Hangar proposes" }),
  L("item", "File the quarterly report", { detail: "overdue since 2026-12-19", automation: "pr-digest" }),
];
const NEWS = [
  L("run", "Weekly digest", { detail: "succeeded", automation: "pr-digest", when: "today 09:00" }),
  L("run", "CI watch: 2 failures on main", { detail: "failed", automation: "ci-watch", when: "today 08:30" }),
  L("auto_sent", "Release note for 3.2", { detail: "post sent on its own", automation: "pr-digest", when: "today 07:15" }),
  L("case_closed", "Vote on the 3.2.1 candidate", { detail: "closed by event", automation: "release-vote", when: "yesterday 22:10" }),
  L("run", "<img src=x onerror=alert(1)> a title with markup", { detail: "succeeded", automation: "issue-triage", when: "yesterday 18:00" }),
];
const NEXT = [
  L("schedule", "ci-watch", { detail: "scheduled run", automation: "ci-watch", when: "today 09:30" }),
  L("schedule", "pr-digest", { detail: "scheduled run", automation: "pr-digest", when: "tomorrow 09:00" }),
  L("deadline", "Vote on the 3.3.0 candidate", { detail: "deadline: the vote closes", automation: "release-vote", when: "tomorrow 12:00" }),
  L("due", "Reply to the maintainers' question", { detail: "due tomorrow", automation: "pr-review", when: "tomorrow" }),
  L("stale", "Discussion: queue docs rewrite", { detail: "untouched, about to go stale", automation: "release-vote", when: "in 2 days" }),
];

const counts = [{ kind: "run", label: "runs ended", n: 143, at_least: false, href: "#/runs" }, { kind: "auto_sent", label: "drafts sent on their own", n: 31, at_least: false, href: "#/inbox?show=decided" }, { kind: "case_closed", label: "cases closed", n: 12, at_least: true, href: "#/runs" }];

const TODAY = (o = {}) => ({
  generated_at: "2026-12-22T08:41:00Z", since: "2026-12-21T17:40:00Z", since_when: "yesterday 17:40", since_known: true,
  now: { lines: NOW.slice(0, 7), more: 0, unreadable: [] },
  news: { lines: NEWS, counts: [], capped: [], total: NEWS.length, unreadable: [] },
  next: { lines: NEXT, more: 0, unreadable: [] },
  quiet: null, ...o,
});
const QUIET_NEWS = [NEWS[0], NEWS[3]];

// ---- Away mode (#71) ----
const DEADLINES = [
  { when: "Thursday 12:00", subject: "Re: [VOTE] Release 3.3.0rc1", automation: "release-vote", inside: true },
  { when: "Friday 08:00", subject: "Reply to the security report", automation: "pr-review", inside: true },
  { when: "Monday 10:00", subject: "Weekly digest for the platform channel", automation: "pr-digest", inside: false },
];
const AWAY_ON = { state: "on", started_when: "today 08:41", over_when: "Friday 18:00", until_when: "Friday 18:00", ended_early: false, critical_through: true };
const AWAY_BACK = { state: "back", started_when: "Mon 18:00", over_when: "Fri 09:00", ended_early: false, critical_through: true };
/** What came back, in the order the return list tells it: what went out on its own, what ended, then runs. */
const RETURN_NEWS = [
  L("auto_sent", "Release note for 3.2", { detail: "post sent on its own", automation: "pr-digest", when: "Wed 07:15", href: "#/inbox/d1?show=decided" }),
  L("auto_sent", "Weekly digest for the platform channel", { detail: "post sent on its own", automation: "pr-digest", when: "Mon 09:00", href: "#/inbox/d2?show=decided" }),
  L("case_closed", "Vote on the 3.2.1 candidate", { detail: "closed by event", automation: "release-vote", when: "Tue 22:10" }),
  L("run", "Weekly digest", { detail: "succeeded", automation: "pr-digest", when: "Thu 09:00" }),
  L("run", "CI watch: 2 failures on main", { detail: "failed", automation: "ci-watch", when: "Thu 08:30" }),
];
/** What waits, with its deadline when it has one: soonest deadline first, then critical, then the Inbox's own order. */
const RETURN_NOW = [
  L("draft", "Re: [VOTE] Release 3.3.0rc1", { detail: "reply draft waiting", automation: "release-vote", when: "Wed 17:40", deadline_when: "Thu 12:00", href: "#/inbox/d3" }),
  L("draft", "Reply to the security report", { detail: "reply draft waiting", automation: "pr-review", when: "Wed 20:02", deadline_when: "Fri 08:00", href: "#/inbox/d4" }),
  NOW[0],
  NOW[1],
  L("draft", "Weekly digest for the platform channel", { detail: "post draft waiting", automation: "pr-digest", when: "Mon 09:00", deadline_when: "Mon 10:00", href: "#/inbox/d2" }),
  NOW[5],
];
const RETURN = (o = {}) => TODAY({
  since: "2026-12-14T18:00:00Z", since_when: "Mon 18:00", since_known: true,
  away: AWAY_BACK,
  now: { lines: RETURN_NOW, more: 0, unreadable: [] },
  news: { lines: RETURN_NEWS, counts: [], capped: [], total: RETURN_NEWS.length, unreadable: [] },
  ...o,
});
/** The banner every page shows while away (the shell draws it from the overview). */
function showAway(m) {
  const b = document.getElementById("sys-banner");
  b.hidden = false;
  b.innerHTML = v(awayBanner(m));
}
/** The "Away until…" dialog the Today button opens. */
function awayDialog({ critical = true, preset = "tomorrow", at = "", error = "", change = false } = {}) {
  const deadlines = DEADLINES.map((d) => ({ ...d, inside: preset === "week" ? true : d.inside }));
  const form = awayForm({ preset, at, critical, deadlines, error, episode: change ? "e-1" : "" });
  dialog(change ? "Change when you are back" : "Away until…", form, html`${btn("Cancel", { kind: "quiet" })}${btn(change ? "Change" : "Away until…", { kind: "primary", icon: "clock" })}`, { icon: "clock" });
}
const cant = (what) => `couldn't read ${what}: database is locked`;
const q = (n) => questionBlock(n.question, null, { compact: true });

// ---- The weekly recap (#79): what GET /recap says, in each state ----
const FIG = (runs, sent_by_you, sent_on_own, closed, spend_usd, owner_secs) => ({ runs, sent_by_you, sent_on_own, closed, spend_usd, owner_secs });
const RECAP = (o = {}) => ({
  on: true, day: "monday", channel: "slack", channel_name: "Slack", channel_ready: true, send_time: "09:00", send_time_from: "the digest time", next_send: "Mon 28 Dec 09:00",
  this_week: { from_when: "Mon 14 Dec", to_when: "Sun 20 Dec", figures: FIG(143, 21, 31, 6, 18.4, 5160), owner_words: "1 hour 26 minutes" },
  last_week: { from_when: "Mon 7 Dec", to_when: "Sun 13 Dec", figures: FIG(131, 34, 12, 4, 21.15, 7920), owner_words: "2 hours 12 minutes" },
  first_week: false, owner_time_note: null,
  next: { suggestion: { id: "s-0194" }, headline: "Let Team note drafts from pr-digest send on their own", reason: "You approved 14 Team note drafts unchanged over 6 days.", effect_n: 14, effect_unit: "decisions" },
  others: 2, ...o,
});
const LOG_PARTIAL = "The friction log was turned on after a week began, so your time for that week is left out: it would be only a part of it.";
const LOG_OFF = "The friction log is off, so your own time on Hangar is not counted. Turn it on in Settings to see it here.";

function overview({ calm = false, problems = 0, first = false, spend = "ok", today = TODAY(), banner = null, dlg = null, recap = null } = {}) {
  top(["Work", "Today"]);
  const { detail } = layout("canvas");
  const runs = first ? [] : calm ? RUNS.filter((r) => r.status === "succeeded" && r.closure === "closed") : RUNS.slice(0, 6);
  detail(html`
    ${head("Today", [today.quiet ? "Nothing needs you." : first ? "Nothing urgent." : "Some things need you."])}
    ${problems ? alert(`${problems} problems in your definitions.`, lnk("See them on the Health page", "#"), "warn") : ""}
    ${first ? alert("Welcome to Hangar.", html`Your home is <span class="mono">~/Hangar</span>. Add a folder under <span class="mono">automations/</span> with an <span class="mono">automation.yaml</span>, or run <span class="mono">hangar init</span> for two examples.`, "", btn("Open Settings", { cls: "sm", icon: "settings" })) : ""}
    ${todayBlock(today, { question: q })}
    ${recapCard(recap)}
    <div class="tiles">
      ${tile("Waiting on you", calm || first ? 0 : 9, calm || first ? "nothing in the inbox" : "1 held · 3 drafts · 2 suggestions · 3 problems", calm || first ? "" : "bad")}
      ${tile("My action items", calm || first ? 0 : 5, calm || first ? "0 required · 0 overdue" : "3 required · 1 overdue", calm || first ? "" : "bad")}
      ${tile("Waiting on others", calm || first ? 0 : 1, "owned by someone or blocked")}
      ${tile("Runs needing attention", calm || first ? 0 : 4, calm || first ? "0 running now" : "1 running now", calm || first ? "" : "warn")}
    </div>
    ${first ? "" : spendCard(spend)}
    ${card({ icon: "runs", title: "Recent runs", right: lnk("all", "#"), body: runs.length ? tbl(["Status", "Run", "Automation", "Trigger", ["Started", "nw"]], runs.map((r) => [runPill(r.status), r.title, r.auto, r.trigger.replace("_", " "), `${r.age} ago`])) : html`<div class="empty-line">No runs yet.</div>` })}
    ${card({ icon: "bot", title: "Automations", body: first ? html`<div class="pad">No automations yet · ${lnk("how to add one", "#")}</div>` : html`<div class="pad">4 automations · <span class="bad">1 failing health checks</span> · ${lnk("see them", "#")}</div>` })}`);
  if (banner) showAway(banner);
  if (dlg) awayDialog(dlg);
}

const calmToday = () => TODAY({ now: { lines: [], more: 0, unreadable: [] }, news: { lines: QUIET_NEWS, counts: [], capped: [], total: 2, unreadable: [] }, next: { lines: NEXT.slice(0, 2), more: 0, unreadable: [] }, quiet: "Nothing needs you. Next run: ci-watch at today 09:30." });

view("overview", {
  label: "Today", icon: "home", shape: "canvas", summary: "Now, since you were last here, next (#49); then the numbers.",
  states: {
    default: { label: "Things need you: now, since, next", covers: ["GET /today", "Now: the Inbox's rows with their question and recommendation (#46)", "Since: runs ended, drafts sent on their own, cases closed", "Next: schedules, deadlines, due, going stale", "one action per line"], tall: true, badges: { inbox: 9 }, render: () => overview() },
    calm: { label: "Nothing needs you (the quiet state)", covers: ["only when every source was read", "names the next run"], badges: { inbox: 0, items: 0, runs: 0, health: 0 }, render: () => overview({ calm: true, today: calmToday() }) },
    "first-visit": { label: "A browser that has not looked yet: the last day", covers: ["per-session last-seen", "no last-seen: 24 hours"], tall: true, render: () => overview({ today: TODAY({ since_known: false, since_when: "yesterday 08:41" }) }) },
    "capped": { label: "A source hit its cap while the list is short: at least, with where to see the rest", covers: ["never looks complete when it is not"], tall: true, render: () => overview({ today: TODAY({ news: { lines: NEWS.slice(0, 2), counts: [], capped: [{ kind: "run", label: "runs ended", n: 200, at_least: true, href: "#/runs" }], total: 2, unreadable: [] } }) }) },
    "long-absence": { label: "A long absence: counts by kind, each with its page", covers: ["more than 20 lines is a summary", "a capped query says at least"], tall: true, render: () => overview({ today: TODAY({ since_when: "3 weeks ago", news: { lines: [], counts, capped: counts.filter((c) => c.at_least), total: 186, unreadable: [] } }) }) },
    "unreadable": { label: "A source cannot be read: its own line, never silence", covers: ["couldn't read cases", "the other sections still show"], tall: true, render: () => overview({ today: TODAY({ news: { lines: [NEWS[0], NEWS[1]], counts: [], capped: [], total: 2, unreadable: [cant("cases")] }, next: { lines: NEXT.slice(0, 3), more: 0, unreadable: [cant("cases")] } }) }) },
    "not-quiet": { label: "Nothing waits, but a source is unreadable: not the quiet state", covers: ["quiet only when every source was read"], tall: true, render: () => overview({ today: TODAY({ now: { lines: [], more: 0, unreadable: [cant("drafts")] }, news: { lines: QUIET_NEWS, counts: [], capped: [], total: 2, unreadable: [] }, next: { lines: NEXT.slice(0, 2), more: 0, unreadable: [] } }) }) },
    "away": { label: "Away until Fri 18:00: the banner, on every page", covers: ["PUT /away", "banner with Back now and Change…", "Hangar keeps working, holds what would interrupt", "the Away… button gives way to the banner"], tall: true, badges: { inbox: 9 }, render: () => overview({ banner: AWAY_ON, today: TODAY({ away: AWAY_ON }) }) },
    "away-dialog": { label: "Away…: when you are back, critical alerts, the deadlines it names", covers: ["presets and a picked time", "critical alerts break through by default", "a deadline inside the period is named, still not decided"], render: () => overview({ dlg: {} }) },
    "away-dialog-week": { label: "Away… for a week: every deadline inside it is named", covers: ["the list follows the time chosen"], render: () => overview({ dlg: { preset: "week" } }) },
    "away-dialog-invalid": { label: "A time that cannot be sent keeps the dialog open, with the problem in the form", covers: ["checked before the dialog closes", "what was typed stays"], render: () => overview({ dlg: { preset: "pick", at: "2020-01-01T10:00", error: "Pick a time in the future." } }) },
    "away-dialog-change": { label: "Change… shows the running period's own end", covers: ["prefilled with Friday 18:00, not tomorrow", "the period it was drawn from travels with the request"], render: () => overview({ banner: AWAY_ON, dlg: { change: true, preset: "pick", at: "2026-12-25T18:00" }, today: TODAY({ away: AWAY_ON }) }) },
    "away-dialog-critical-off": { label: "Away…, critical alerts turned off for the period", covers: ["explicit, for this period only", "says what it means for the deadlines"], render: () => overview({ dlg: { critical: false } }) },
    "away-return": { label: "Back: one list, what went out and ended, then what waits, soonest deadline first", covers: ["GET /today with away.state back", "reuses Since you were last here", "waiting drafts ordered by deadline, then critical", "counts from when you left"], tall: true, badges: { inbox: 9 }, render: () => overview({ today: RETURN() }) },
    "away-return-early": { label: "Back now: ended from the banner", covers: ["DELETE /away", "says you ended it"], tall: true, badges: { inbox: 9 }, render: () => overview({ today: RETURN({ away: { ...AWAY_BACK, over_when: "Wed 14:20", ended_early: true } }) }) },
    "away-return-quiet": { label: "Back, and nothing waits", covers: ["the quiet state still says it only when every source was read"], tall: true, badges: { inbox: 0 }, render: () => overview({ calm: true, today: RETURN({ now: { lines: [], more: 0, unreadable: [] }, quiet: "Nothing needs you. Next run: ci-watch at today 09:30.", next: { lines: NEXT.slice(0, 2), more: 0, unreadable: [] } }) }) },
    "away-return-long": { label: "Back from a long absence: counts by kind, then what waits", covers: ["more than 20 lines is a summary", "a capped query says at least"], tall: true, badges: { inbox: 9 }, render: () => overview({ today: RETURN({ since_when: "Mon 14 Dec", news: { lines: [], counts, capped: counts.filter((c) => c.at_least), total: 186, unreadable: [] } }) }) },
    recap: { label: "The weekly recap: last week and the week before, and the one change that could need you less (#79)", covers: ["GET /recap", "figures counted from Hangar's own records", "the largest measured count: decisions, then runs", "Accept… goes through the suggestion's own flow"], tall: true, render: () => overview({ recap: RECAP() }) },
    "recap-first-week": { label: "The first week: nothing from the week before to compare with (#79)", covers: ["first_week: no run before the recap's week", "the week before is a dash, not zeros"], tall: true, render: () => overview({ recap: RECAP({ first_week: true, last_week: null }) }) },
    "recap-log-off": { label: "The friction log is off: your time is left out, and the card says why (#79)", covers: ["friction_log: off", "owner_secs is none, never zero", "every other figure stays"], tall: true, render: () => overview({ recap: RECAP({ owner_time_note: LOG_OFF, this_week: { ...RECAP().this_week, owner_words: null, figures: { ...RECAP().this_week.figures, owner_secs: null } }, last_week: { ...RECAP().last_week, owner_words: null, figures: { ...RECAP().last_week.figures, owner_secs: null } } }) }) },
    "recap-partial-log": { label: "The log was turned on during the week: that week's time is left out, not shown as a part (#79)", covers: ["the audit entry says when it was turned on", "only the weeks it covers all of keep their time"], tall: true, render: () => overview({ recap: RECAP({ owner_time_note: LOG_PARTIAL, last_week: { ...RECAP().last_week, owner_words: null, figures: { ...RECAP().last_week.figures, owner_secs: null } } }) }) },
    "recap-at-least": { label: "The log is at its size cap: the week's time reads at least (#79)", covers: ["the oldest events were dropped"], tall: true, render: () => overview({ recap: RECAP({ this_week: { ...RECAP().this_week, owner_words: "at least 1 hour 26 minutes" } }) }) },
    "recap-no-step": { label: "No suggestion has a measured count: no next step, and it says so (#79)", covers: ["no suggestion is invented", "other suggestions wait in the Inbox"], tall: true, render: () => overview({ recap: RECAP({ next: null, others: 1 }) }) },
    "recap-card-only": { label: "A day picked, no channel: the card only, and where to pick one (#79)", covers: ["channel: none", "nothing is sent"], tall: true, render: () => overview({ recap: RECAP({ channel: null, channel_name: null, next_send: null }) }) },
    "recap-channel-gone": { label: "The picked channel is no longer set up: the card says nothing is sent (#79)", covers: ["channel_ready: false", "the choice is kept, never cleared by itself"], tall: true, render: () => overview({ recap: RECAP({ channel_ready: false, next_send: null }) }) },
    "recap-hostile": { label: "Text from a definition or a note that looks like markup is shown as text (#79)", covers: ["escaped by html``", "never reaches a channel"], tall: true, render: () => overview({ recap: RECAP({ owner_time_note: "<b>x</b> <img src=x onerror=alert(1)>", channel_name: "<i>Slack</i>", next: { ...RECAP().next, headline: "Let <img src=x onerror=alert(1)> drafts from <b>pr-digest</b> send on their own", reason: "You approved 14 <script>alert(1)</script> drafts unchanged over 6 days." } }) }) },
    problems: { label: "Definition problems", covers: ["problems alert"], render: () => overview({ problems: 2 }) },
    "spend-near": { label: "Spend at 80% of the home's cap", covers: ["GET /costs", "notified once"], tall: true, render: () => overview({ spend: "near" }) },
    "spend-held": { label: "Runs in flight hold part of what the month leaves: shown apart from spend (#88)", covers: ["Totals.held", "no alert for held money", "spend stays what was spent"], tall: true, render: () => overview({ spend: "held" }) },
    "spend-reached": { label: "The home's budget is reached", covers: ["what waits and what still runs", "where to raise it"], tall: true, render: () => overview({ spend: "reached" }) },
    paused: { label: "Everything paused", paused: true, covers: ["paused banner", "Resume"], render: () => overview({ today: TODAY({ next: { lines: [], more: 0, unreadable: [] } }) }) },
    first: { label: "First run, empty home", badges: { inbox: 0, items: 0, runs: 0, automations: 0, health: 0 }, render: () => overview({ first: true, today: TODAY({ now: { lines: [], more: 0, unreadable: [] }, news: { lines: [], counts: [], capped: [], total: 0, unreadable: [] }, next: { lines: [], more: 0, unreadable: [] }, quiet: "Nothing needs you." }) }) },
    loading: { label: "Loading", render: () => { top(["Work", "Today"]); layout("canvas").detail(skelCards(3)); } },
    error: {
      label: "Server unreachable", offline: true, covers: ["load failure", "Retry", "reconnecting"],
      render: () => { top(["Work", "Today"]); layout("canvas").detail(alert("Couldn’t load today.", "Failed to fetch. Is hangar serve still running?", "bad", btn("Retry", { icon: "refresh", cls: "sm" }))); },
    },
  },
});
