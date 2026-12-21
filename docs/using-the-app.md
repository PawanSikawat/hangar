# Using the app

The pages of Hangar's web app and their keys. Starting it: [Getting started](getting-started.md).

| Page | For |
|---|---|
| Overview | What needs you now: what waits on you, your items, runs needing attention |
| Inbox | Everything waiting on you: held automations, broken definitions, failing checks or alert channels, low disk (each with its fix), then suggestions and drafts. Edit a draft, then `a` approve or `r` reject |
| Action items | Tabs for mine / agent / waiting / all open / resolved. `d` done, `s` next status, `1` `2` `3` priority, `x` drop (with a reason), `b` blocked, `t` re-triage, `e` edit, `o` open the source |
| Runs | Every run with its summary, findings, items, drafts, prompt and live transcript; retry or cancel |
| Automations | Everything one automation links and may do, why it does or does not run, its health, runs and active cases; `r` run, `h` check health. **New…** drafts one from a sentence: Hangar writes the file with safe defaults and saves it paused |
| Library | Tabs for Skills, Knowledge, Guidelines (who uses what; refresh knowledge), Actions (each automation's policy per action) and Connectors (what each access level grants) |
| Health | Every check, with its fix |
| Audit log | Every run, decision and change |
| Settings → Friction | How much effort Hangar asks of you, as counts and times kept on this machine only (never text): p50 and p90 per measure with a weekly trend, rates, the five slowest decision kinds and each automation's decisions. A switch (`friction_log`), Export… (a CSV or JSON file in the home's `exports/`) and Delete all. Reached from the Friction log card on Settings |

**Approve where you are (#43):** on the Alerts page, Telegram and Slack cards have **Approve from chat…**. Once on, a draft that waits for you arrives in the chat with its target, subject, full text and why it was proposed, and **Approve** / **Reject** / **Open in Hangar**. Each button works once, for 24 hours, for exactly the text shown, and only from your own account; if the draft changed or was decided somewhere else, Hangar says so and decides nothing. A decision in the Inbox updates the chat message, and a decision from the chat shows in the Inbox ("Approved from Telegram") with the same undo window. Drafts from a held automation or a flagged case, over their contract, or of an action marked `never_remote: true` (or using a connector's `destructive` tools) are never offered: they wait in the Inbox, which says so. The draft's text is quoted line by line in the message, so nothing in it can pass for Hangar's own lines, and the "why" is written so that nothing in it can become a link (`evil.com` shows as `evil[.]com`, `a@b.c` as `a[at]b[.]c`, whichever full stop or at sign is used; a final "Done." stays; no domain, email or scheme link survives, nor a dotted-quad address like `1.2.3.4`; plain numbers, prices, versions up to three parts and undotted phone numbers are left as they are, so a chat app may still offer to dial a number, while a number with three or more dots between digits, like `1.800.555.1234` or `1.2.3.4.5`, is shown with `[.]`). Telegram's chat must be your own private chat with the bot (its id is your Telegram user id), because the text is posted into it. Undoing an approval, sending a failed one back to the Inbox, changing the channel or removing it all edit the chat message to say so, and a decision in the Inbox after an undo is shown as the Inbox's. A lost connection pauses the buttons (the Alerts page says why); the Inbox always works. macOS notification buttons are not built yet.

**AI tools:** when a tool's version changes, Hangar runs Verify safety itself in the background (its card says "started by Hangar"). Runs that need the tool wait, queued ("waiting for Verify safety" on the run, 45 minutes at most), and start when it passes. A failure blocks them with the reason and leaves one Inbox row for the tool (Re-check, Open AI tools). `agents.<tool>.auto_verify: false` in `hangar.yaml` turns it off for a tool.

Everywhere: `⌘K` go to anything, `c` capture an action item, `j` / `k` move, `↵` open, `/` search, `?` shortcuts.

A run's **closure** follows from its items: it stays `open` while a required item is unresolved, becomes `closed_with_open_items` when only recommended items remain, and is `closed` otherwise. Failed and blocked runs get a required "investigate" item, so they never silently disappear.
