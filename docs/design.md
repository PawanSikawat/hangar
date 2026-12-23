# UI design rules

The web UI (`crates/server/ui/`) is plain JavaScript modules with no build step. Its design system follows the faucet console's (structure, components, page shapes), with Hangar's own colours.

## Principles

- **Quiet surfaces, one accent.** Violet means *selected*, *active* or *the primary action*, nothing else. Status colours (`ok`, `warn`, `bad`, `info`) mean status, nothing else. The vocabulary chips have fixed colours: priority `required` red, `recommended` amber, `optional` grey.
- **Sans for language, mono for code.** Labels, names and numbers are sans. Mono only for literal code: commands, paths, tool names, ids.
- **Every name goes somewhere.** An automation, run, item, draft, skill or knowledge pack shown anywhere links to its page.
- **Every state is designed.** Empty states say what to do next; loading shows a skeleton shaped like the content; errors are a quiet alert with Retry.
- **The URL is the state.** Tabs, filters and selection live in the hash, so every screen is linkable and Back works.
- **Read it all, then decide many (#45).** A batch of similar drafts lists each one whole (nothing scrolls or is cut), the key cursor is the one violet thing, a draft taken out is struck through and dimmed, and one that changed while the page was open is taken out and marked in amber until it is read again. Approve and Reject say how many.
- **Few clicks.** Anything done often has a single key, shown next to its button (`kbd`) or in the list footer. Fields edit in place; dialogs only for what needs a sentence (a drop reason, a block reason, a run's inputs).

## Tokens

All colours, sizes, spaces and radii are custom properties in `styles.css`. Dark is the default; light (`data-theme="light"`, or `auto` with a light OS) redefines the same names. Nothing outside the token blocks uses a literal colour.

| Group | Tokens |
|---|---|
| Surfaces | `--bg` → `--chrome` → `--panel` → `--panel-2`, `--hover`, `--pill` |
| Lines | `--line-soft`, `--line`, `--line-strong` |
| Text | `--text`, `--text-2`, `--muted`, `--faint` |
| Status | `--ok`, `--warn`, `--bad`, `--info` |
| Selection | `--accent`, `--accent-hover`, `--accent-ink`, `--sel-fill`, `--sel-line`, `--sel-ink`, `--sel-badge` |

## Page shapes

- **Split** for anything you browse: a list (tabs, stats, search, rows, key hints) beside a detail (header with actions, title and facts, cards).
- **Canvas** for overviews, reports and settings.

**Navigation** (#30): the sidebar has Work (Overview, Inbox, Action items, Runs), Build (Automations, Library), Govern (Health, Audit log, Alerts) and App (AI tools, Settings).
- **Library** is Skills, Knowledge, Guidelines, Actions and Connectors, each its own page at its own route (`#/skills`, …).
- **Settings → Friction** (#41) is a canvas page at `#/settings/friction`, reached from a card on Settings: the switch, Export… and Delete all, headline numbers, measures with p50, p90 and a weekly line (notifications per day for each channel, the time between the steps of the New… funnel, and the waits of Hangar's own safety checks kept apart from the ones only you can clear), rates, the five slowest decision kinds, per automation, and what is recorded. Its states are mocked as `friction-*` and walked as `friction-*`.
- **A tab strip under the top bar** (`#subnav`, from `shell.js` `LIBRARY`) switches between them, with counts from `Overview.library`.
- **The sidebar's Library** reopens the last tab used (`#/library` redirects to it), and the crumbs read "Build / Library / <tab>".

Without a session (a browser not opened with `hangar open`, a used link, or after Sign out everywhere) every page shows one card instead: "Open Hangar from your terminal", with `hangar open` to copy. The sidebar says "signed out".

At 1100 px and below, the sidebar becomes icons and a split page shows one pane at a time.

## Components

`components.js` has one function per component (`row`, `card`, `tbl`, `stats`, `tabs`, `dhead`, `head`, `kv`, `grid`, `btn`, `ibtn`, `input`, `select`, `pill`, `chip`, `tag`, `alert`, `empty`, skeletons, `code`, `menu`), plus Hangar's vocabulary chips (`pri`, `own`, `itemStatus`, `runPill`, `closurePill`, `checkRing`). Every argument is escaped unless it is markup from `html\`…\``; never build markup by concatenating strings with data in them. Page-level CSS goes in `views.css`, using tokens only.

**The Inbox** (`views/inbox.js`) is everything waiting on you (#28). On top, from `GET /needs`, are the things besides drafts, critical first:
- a held automation;
- low disk;
- a definition that does not load;
- a failing health check (its labels, never its output);
- a failing alert channel;
- an AI tool in use with safety checks its last verify has not run (#39).
- an AI tool whose installed version failed Verify safety, or whose check could not run (#42): one row per tool, with Re-check and Open AI tools, however many runs it blocked.

When an AI tool's version changes, Hangar runs Verify safety itself in the background (the AI tools page says "started by Hangar"); runs that need the tool wait ("waiting for Verify safety" on the run) and start when it passes, so a pass asks nothing of you. `agents.<tool>.auto_verify: false` in `hangar.yaml` turns it off for a tool.

Each one's detail says what happened and has the one button that deals with it (Open the run, Fix…, Check again, Test again, Open Health, Open AI tools). It leaves when its cause does, and cannot be dismissed. A switched-back autopilot (#44) has such a row for 14 days ("Autopilot for … went back to approval", with why; it leaves by itself). Below them come the proposals, suggestions and drafts. The sidebar's Inbox count, the Overview's "Waiting on you" tile and the list count the same things (`Overview.inbox`).

**Every question has a recommended answer** (#46; `ui/question.js`, `question-bind.js`, `question-keys.js`). Wherever Hangar asks the owner something (an Inbox row, a refused command, a held or blocked run, a definition problem, a suggestion or proposal, on the Inbox, run, automation and Health pages) one block draws it: "Recommended: <choice>", why in one line quoting numbers from the store ("its last 11 runs needed only read"), what it does, one button per choice (the recommended one primary and focused) and what each other choice does. The engine decides all of it in `hangar_core::question::ask`; the page draws it and computes nothing.
- A choice that widens what a run may do (a grant, host, program, write folder, connector, a policy toward auto) is marked `widens` and its effect starts "Widens:". It is never the recommendation while the automation is held or a tripwire fired on the run; a held automation always recommends Review, never "Not an attack". The Inbox's held row offers Review only: releasing is decided on the run.
- With nothing to base a recommendation on (a refusal seen once, a check not run, an interpreter such as `bash`, an unknown kind) nothing is chosen: the block says so, the choices stay, and Enter does nothing.
- Enter presses the recommended button, a digit presses the nth: the button's own handler, so the route, checks, preview dialog, atomic edit, undo and audit are exactly the click's. Keys do not fire while typing, with a dialog open, or when a highlighted list row should open first, and a held key never decides: its repeats are swallowed, and no dialog (`page.js` `dialog()`) takes the Enter that opened it, so a held Enter cannot confirm a widening change it only meant to show. A recommendation applies only to the state it was computed for: while a proposed rule is being edited it is withdrawn and no key answers it, and Accept for an edit no check covers asks first. An automation's Learning card holds several suggestions, so there the block is click-only.
- Friction (#41): `question.resolved` (time open, whether a recommendation was shown, whether it was taken) and `question.left` (opened, then left unanswered), by kind. Settings → Friction shows the times for taken, other and no recommendation, and the weekly trend compares before and after.
Mocked as `question-*` on the inbox, runs, health and automations pages; walked the same.

**Automatic retries on the run page and in the list** (#73; `ui/views/runs.js`, `retryBlock` and `retryTag`). A run that will be retried says so in an info alert ("Retrying automatically at 14:35 (1 of 2)") above an "Automatic retries" card that lists each try (the first, retry 1 of 2, retry 2 of 2) with its result and a link, `this run` marking the page's own; a retry says "Retried automatically (n of 2)". Nothing is asked of the owner while one is coming, so there is no action item and no question. The last attempt's failure is the usual red alert, saying how many retries came first and, when none follows, why not (it may have acted, the automation's next run started, a hold). The list shows "retried automatically (n of 2)", "retrying at 14:35" or "not retried" in each row's meta line. Mocked as `retry-*` on the runs page; walked the same.

**New… on Automations** (#32): a sentence, then the file Hangar would write, the actions to tick (none by default, each with or without a contract), what was left out, and Save, which opens the new automation paused.

**Why it does (not) run** (`ui/why.js`, #29): one line under every automation's title, built only from Hangar's own records (`GET /automations/:id/why`):
- the first reason it will not fire on its own, in the scheduler's order, or that Run is refused (held, a budget, the disk), with its button (Resume, Resume all, Check again, Poll now) or link;
- otherwise when it runs next, and whether that run will be blocked by failing checks (as of the last check);
- for an event source, how often it looks and what happened to the last event;
- the last run beside it, and "and N more" for the other reasons.

It never shows a program's output or an event's text.

**Today** (`views/overview.js`, drawn by `ui/today.js`, #49): the page's three sections come from one engine call (`GET /today`), and the page decides nothing.

- **Now** is the Inbox's own rows: needs with their question block (#46, compact) answered by the same handlers as the Inbox (`ui/need-handlers.js`), then waiting drafts, a line for pending suggestions and overdue items of mine. At most 8 lines, then "and N more in the Inbox". Enter acts only on the first need (the server refuses a decision on a row that changed since it was drawn, #62; this wait is only about the owner having seen it), and only once that need (with its recommended answer) has been on screen unchanged for 1.5 seconds (`ui/first-need.js`): a live redraw that puts another need first takes Enter away until the owner has had the new one in front of them, so Enter never presses an answer nobody saw. One answer is carried out at a time per question, even across a redraw (`guarded` in `ui/question-keys.js`, for the Inbox too).
- **Since you were last here**: runs that ended, drafts that went out on their own (policy `auto`), cases closed, newest first. Each source is queried by the time the news happened (finished, decided, closed after "since"), newest first, capped at 200, so an old run that only just finished is never cut. Past 20 lines it is counts per kind with a link to each page. A source that hit its cap is always shown as "at least N" with where to see the rest, in both modes, even when it matched nothing. A browser that has never looked gets the last day, and its wording ("the last day" or "since you were last here") is decided once, by the first draw (whether its starting point was a stored last-seen), and the page passes that back as `known` with `since`, so it does not flip when the stored last-seen moves mid-visit. Drafts that went out on their own are selected in the store query (policy `auto`, not shadow), so hand-approved and shadow drafts never fill the cap.
- **Next**: scheduled runs in the next 24 hours (not paused, in the zone schedules fire in), deadlines in 48 hours, items of mine due within 3 days, cases that go stale (`lifecycle.stale_after_days`) within 3 days; at most 12 lines.
- **Every line has one action**: a link to the page that already exists, or a need's question. No new route decides anything.
- **Never silence**: each source is read on its own. One that cannot be read is a line ("couldn't read cases: ...", with Try again) in each section it feeds. The quiet state is only said when every source was read and nothing waits, and names the next run.
- **Marked seen** (`ui/seen.js`): last-seen advances only when the page was visible for 4 seconds with a draw on screen, or on leaving after 1.5 seconds visible. A background refresh, a hidden tab or a page left at once never counts; the page keeps its own starting point across refreshes so news does not vanish while it is open. It is also never marked when a "since" source could not be read: the page does not send it, and the server (`Engine::mark_today_seen`) re-reads the sources and refuses (409) while one cannot be read, so news the page could not show is never swallowed. Last-seen is stored per browser session (`state/authority`), so one browser never hides another's news.
- Text from runs, cases and items is one plain line of at most 160 characters, escaped by `html`.

The tiles, spend, recent runs and automations stay below it.

**AI tools** (`views/agents.js`, and the first-run page `views/start.js`): a tool built for another CPU reads "not installed" with the engine's reason beside it (`AgentStatus.problem`, `ToolFinding.reason`, shown without its code quotes and escaped like all outside text); a tool that is only absent keeps the plain install hint. Mocked as `agents-foreign-cpu` and `start-foreign-cpu`.

**Alerts** (`views/alerts.js`): the desktop target and each channel as a card (the target reads "This Mac" and "macOS notifications" on macOS and "This computer" and "Desktop notifications" elsewhere, chosen by `os` in `GET /api/meta` in `desktop.js`; its stored key stays `macos`, and the same word is used in the Inbox, the quiet hours table and the history; mocked as `linux-desktop`, `linux-quiet` and the Inbox's `need-channel-linux`) (configured or not, at once or daily with what waits, last sent or failing, Test, Kinds and timing…, Remove), then the history in Hangar's own words. A secret is typed once in the Set up dialog and only ever shown masked. Telegram and Slack cards also say whether approving from the chat is on (**Approve from chat…**: your account id, for Slack the two tokens and the channel, what the message will look like, what is never offered; **Send a test offer**), with its connection (listening, or paused with why and when it retries) and the last press (#43). The Inbox says when a draft was decided from Telegram, Slack or the desktop notification ("Approved from Telegram", the Decision card's "from"), and why a draft is Inbox only ("Inbox only: …") when a chat is set up. The desktop card carries **Approve from notifications** (#72, Linux): a switch with its state (available; the server has no buttons; no session bus), **What you will see…** (the notification's text and buttons, and that a long draft gets Reject and Open only), and on macOS a line saying a notification from a script cannot carry buttons and opens the Inbox; mocked as `desktop-decide-off`, `-on`, `-no-actions`, `-no-bus`, `-macos`, `-preview`, `-long`, `-refused`, `-verify` (an installed tool has not passed the session bus line) and `-on-unverified` (a new version took the buttons away); the Inbox says "Approved from the notification" (`via-notification-sending`, `via-notification-sent`).

**Send unless you stop it** (#75, `views/inbox.js` `cdTag`, `cdBanner`, `cdCard`; Today's line in `today.js`; mocked as `sendafter-*`): a waiting draft with a countdown has a row tag ("sends 14:30 unless stopped", "countdown not started", "countdown paused", "stopped by you", "countdown ended: waiting"), a banner saying what happens and what each button does, and a Countdown card (time left with a meter, since when and through what the owner was shown it with a way to stop it: "you opened it here" or a chat's offer with Stop, "as Send does"). A draft nobody has opened shows "The countdown has not started" with no Stop; the page tells Hangar it was opened (`POST /drafts/:id/seen` with the `seen` it drew, answered `{started, why, until}`) after 1.5 s on screen, never from a hidden tab; the timer dies with the page, is armed again when a hidden tab is shown (`visibilitychange`) and when a hold it was told about ends. An open that quiet hours or away time hold says "Opened here, but quiet hours hold it until 07:00" and is not kept (the page asks once and is not redrawn while the hold lasts; a timer asks again when it ends, if the draft is still open and the tab shown); a chat-told countdown that cannot count yet says "Telegram showed it with Stop, but it is not counting yet" and has Stop; a chat-started countdown whose Stop is gone says it is paused for that and counts again when a Stop is live or the draft is opened here (`stop_gone`). The time left is `any moment now` at zero, and the page asks again at most every 5 s, backing off, and redraws only when something changed. The offer's delay chips (10 min, 30 min, 1 hour) are picked before Change; the "Send unless you stop it" card on Actions and on an automation's page has Change delay… and Turn off. **Stop** is the primary button while it counts, Send is then plain, and `s` presses it; the countdown is not part of the draft's `seen`, so it moving never makes a decision look stale. A send after a countdown says "Sent: nobody stopped it" (and "Sending in N s" inside its undo window). The offer is a suggestion page like the autopilot's (record, contract, delay, what Stop does), marked Widens; an action's page and Actions carry "send unless you stop it · 30 min · last 30 days: N sent, M stopped" beside the policy.

**Short replies in chat** (#80, `views/alerts.js` `repliesLine`, `snooze.js` `snoozedWord`, `views/inbox.js`; mocked as `replies-*` on `designs`): each interactive channel's card gains a line under its connection line, "Replies: on" with what they are (snooze, why, reject: reply to a draft's message, from you only; Approve stays a button) and the last message the connection heard; Slack shows "Replies: no message heard since Hangar started" with the exact app steps for the configured conversation (`message.im`/`im:history` for a direct message; for a `C` channel `message.channels`/`channels:history` or `message.groups`/`groups:history`, since a private channel can have a `C` id; for a `G` id `message.groups` or `message.mpim`/`mpim:history`; then reinstall) until a message has arrived. A draft rejected by a reply reads "Rejected from Telegram" with the reason as the Outcome in the Decision card; a draft snoozed by a reply is listed as "snoozed from Slack" in the Snoozed section, and the open pane says "Snoozed from Slack by a reply".


**Away mode** (#71, `away.js`, `away-actions.js`, Settings and Today; mocked as `settings-away*` and `overview-away*`): the Settings page opens with an **Away** card (the form when off: when you are back, a "Critical alerts still break through" box, the waiting drafts whose deadline falls inside the period with what happens to them, and a plain note that nothing is decided; when on: until when, since when, what is held, **Change…** and **Back now**; and always a sample of what each place says on return). Today's Now card has **Away…** (the same dialog). While away a banner under the top bar on every page says "Away until Fri 18:00" with **Change…** and **Back now**; after the return Today opens with "Welcome back" and the one list: **While you were away** (sent on its own, ended), then **Waiting for you** with each deadline in amber, soonest first. The pure parts (presets, the request, the words) are in `away.js` (shared with the mockups, tested by `scripts/away.test.mjs`); the rest of the page is one delegated handler for every `[data-away]` button.

**Urgency, quiet hours and snooze** (#50, `views/alerts.js`, `views/inbox.js`, `snooze.js`, `quiet.js`): the Alerts page gains **What interrupts you** (the three classes, one table for every channel, and the one digest's time) and **Quiet hours** (a table per channel and this Mac: window, days, whether critical alerts break through, what is held now; **Edit…** opens a dialog with the times, the seven days and the explicit critical opt-out). The Inbox's open item gets **Snooze…** (key `z`) beside its own button: a dialog with the presets (1 or 3 hours, tomorrow or Monday at 09:00, a picked time), a note when a hold or a deadline limits it, and an unticked "Also silence critical alerts" box. Away rows sit in a **Snoozed** section under the list with **Bring back**; one that returned says "snoozed until 13:00, back now" and keeps a note until dismissed. Pure parts (requests, words, checks) are in `quiet.js`, tested by `scripts/quiet.test.mjs`.

**Limits** (`ui/limits.js`): each soft limit beside its hard one, with how many of the last measured runs passed it; a run over one says so on its page, against today's limit.

**A change to a definition file is shown before it is written.** Raising a limit, a one-click grant, a suggested setting, Tighten… (`ui/scope.js`: every tick asks for a new preview, so the diff is always for what is ticked) and Fix… on a broken definition all open a dialog with the exact line diff (`diff`). Apply sends the hash the owner saw, so a file changed since is refused, not overwritten. Fix… (`ui/fix.js`) also shows:

- the tool's own explanation, labelled as not checked;
- a warning when a changed line is outside plain wording.

**Change… (`ui/change.js`, #83)** is the same rule for a change in a sentence: the box sits in the automation's Definition card; the proposal is one diff per change with its reason, `widening` changes drawn with a warning border and their own tick (`.chg.widening`, `.widen-tick`), the summary line "Applying N of M changes" and the footer link following each tick at once (`ui/change-select.js` mirrors the server's arithmetic; the server works it out again at every step), suggestions apart, then the try (evals before and after, or one shadow try with its dashed drafts), and Apply (or, only after a confirm and never with a widening change in, Apply anyway). A refusal (the files changed, the result would not load) is a dialog with its reason. The last change is a card with Undo. A flow belongs to the page it started on: while the tool is asked or a try runs the box is locked and a modal says so, and a flow the owner has left opens nothing over another page. A suggestion Change… never writes (a program Hangar runs) has no tick: it says to edit the file yourself. Any setting that is not wording is a widening, shown as its path and `old → new`.

## Checking a change

Mockups come first. Every page and state is drawn on the `designs` branch (`console/`), with this design system's own components. See that branch's README for how to render and review them.

Then check the change in the app:

- `node scripts/ui-smoke.mjs --auth "$(hangar open --print)"` over every affected route. It signs in with the one-time link (every page needs a session), opens each route in headless Chrome in both themes, fails on any JavaScript error or a page stuck loading, and saves screenshots.
- `node scripts/ui-walk.mjs` walks the whole app against an offline demo home, the way a person uses it. It saves every screen under the same name as its mockup, so the two can be compared side by side.
