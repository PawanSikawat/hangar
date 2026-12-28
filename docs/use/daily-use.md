# A day with the app

How to use Hangar's app once automations exist: where to look first, what needs you, and how to read a run. It is for the person who reads the results and approves the drafts, whether or not they wrote the automations. For the full list of pages and keys, see [Using the app](../using-the-app.md).

## Open it

Start Hangar once, from a terminal, and it keeps running:

```sh
hangar serve --open      # the app, at http://127.0.0.1:7878
hangar open              # later: sign another browser or tab in (a one-time link, good for 30 seconds)
```

The app answers only a browser you opened from the terminal. A browser stays signed in until it sits unused for 30 days. On a Mac with the [menu bar app](menu-bar-app.md), **Open Inbox** in its menu opens the app for you.

## The map

The left bar groups the pages:

| Group | Pages | For |
|---|---|---|
| **Work** | Overview, Inbox, Action items, Runs | Your daily use. |
| **Build** | Automations, Library | What exists and what it may do. Library has tabs for Skills, Knowledge, Guidelines, Actions and Connectors. |
| **Govern** | Health, Audit log, Alerts | Whether it is safe and working, what happened, and how Hangar reaches you. |
| **App** | AI tools, Settings | The tools behind the runs, and the app's switches. |

Small numbers show beside some pages: Inbox and Action items count what waits for you (Action items counts only your own), Runs counts runs running now, and Health counts automations that are unhealthy. **Capture** (`c`) saves an action item from anywhere, and **Go to…** (`⌘K`, `Ctrl K` on Linux) finds any page, automation, run or item. `?` lists the keys.

## Start at Overview

The first page, **Overview**, is titled **Today**. Its header says **Nothing needs you.** or **Some things need you.** Below it:

- **Now**: the top of your Inbox, each row with Hangar's recommended answer and one key to take it.
- **Since you were last here**: runs that ended, drafts sent on their own, cases closed. It moves forward only after you have looked at the page for a few seconds, never because it refreshed in the background.
- **Next**: scheduled runs in the next day, deadlines, cases about to go stale.
- Four tiles: **Waiting on you**, **My action items**, **Waiting on others**, **Runs needing attention**.
- **Spend this month**, against your cap, and **Recent runs**.

When everything is read and nothing waits, the page says so and tells you the next scheduled run.

## Deal with what needs you

Open the **Inbox**. Its tabs are **Waiting for me** and **Decided**. The Waiting list holds, in this order:

1. **Problems that block something**: an automation held after possible prompt injection, a definition that does not load, a failing health check, a broken alert channel, low disk, a tool that needs its safety check. Each has its fix next to it.
2. **Suggestions**: settings Hangar proposes from how you work, each showing the exact change before anything is written.
3. **Drafts**: what automations want to send. Reading, editing and deciding is the next page: [Drafts and approvals](drafts-and-approvals.md).

Every question comes with a recommended answer and why ("refused in 3 of its last 5 runs"). The recommended button is focused, so **Enter** takes it, and the number keys `1` to `9` take a choice by its place in the list, recommended or not. A held automation always recommends **Review**, never "Not an attack". When Hangar has no basis for a recommendation it recommends nothing, and Enter does nothing.

If you cannot deal with a row now, press **Snooze…** (`z`): it leaves the list until later today, tomorrow or a time you pick, then comes back. Snoozing never decides anything.

## Check your action items

**Action items** are to-dos that runs leave behind, and ones you capture. Tabs:

| Tab | Shows |
|---|---|
| **Mine** | Items you own. Start here. |
| **Agent** | Items your AI tool can do from a ready-made prompt. |
| **Waiting** | Items owned by someone else or blocked. |
| **All open** | Everything not done or dropped. |
| **Resolved** | Done and dropped items. |

Keys on an item: `d` done, `s` next status, `1` `2` `3` priority (required, recommended, optional), `x` drop (asks why), `b` blocked, `t` triage again, `e` edit, `o` open the source.

## Read a run

**Runs** lists every run, filtered by **All**, **Active**, **Needs attention** and **Failed**. Click one. The status pill says succeeded, failed, blocked or cancelled; the second pill, its **closure**, says whether the work is done: `open` while a required action item is unresolved, `closed_with_open_items` when only recommended ones remain, `closed` otherwise. Failed and blocked runs get a required "investigate" item, so they never vanish.

The run page, top to bottom:

| Card | What it tells you |
|---|---|
| **Possible prompt injection** | Only when the run tripped a check, above the Overview: [Held runs](held-runs.md). |
| **Overview** | Outcome, how many steps were done, cost, knowledge versions read, any deadline, a row per step, and **Missed**, **Warnings** or **Errors**. A clean run says **Clean**. |
| **Refused commands** | Only when the AI tool refused something: programs or hosts the automation does not grant, grouped by cause, with a one-click grant where one exists. |
| **Banner** (a failed or blocked run) | A failure or block, in words, or that the run is waiting for Verify safety or a slot. |
| **Summary** | What the run says it did. |
| **Case** | The thread this run belongs to, with a link. |
| **Findings** | What it noticed, by severity: `info`, `issue` or `blocker`. |
| **Action items** | What it left to do, with priority and owner. |
| **Drafts** | What it proposed, with each draft's status. Click one to open it in the Inbox. |
| **Inputs and event** | What started it. |
| **Transcript** | Everything it did, live while it runs. |
| **Prompt sent** | The exact task and system prompt, folded away. |

In the header: **Cancel** while it runs; **Retry** and **Re-run…** once it ended. **Re-run…** continues on the same case with the steps you choose.

> **Note:** on Claude Code, a run that failed because the provider rate-limited it or was down is retried automatically, up to twice (after 5 and 30 minutes), and you hear about it only if the last try fails. Its page says "Retrying automatically at …". Only runs that could not have acted yet are retried: drafts only, no folder it may write, no host, no program Hangar runs, connectors at most read.

## When something looks wrong

- A run is red or **Needs attention**: open it and read the banner and the **Overview**.
- An automation does not run: open it on **Automations**. A line near the top says why (paused, held, a budget reached, the disk, its definition) or when it runs next.
- **Health** lists every check with its fix. **Fix all safe** applies the fixes that need no AI tool and can never widen access, after showing the exact change.
- **Audit log** shows every run, decision and change, newest first.

## Capture and step away

- Press `c` to save something you thought of as an action item. Your AI tool suggests its owner, priority and steps.
- **Away…** on Today holds alerts until a time you pick; schedules and runs go on, and nothing is decided for you. **Back now** ends it, and Today tells what happened meanwhile. See [Notifications](notifications.md).
- Nothing else needs closing. Hangar keeps running in its terminal; stop it with `Ctrl+C` there.

## Next steps

- [Drafts and approvals](drafts-and-approvals.md): the decision you will make most.
- [Notifications](notifications.md): what interrupts you and what waits.
- [Using the app](../using-the-app.md): every page and key.
- [Held runs](held-runs.md).
