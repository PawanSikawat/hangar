# Decide what a run reports and what needs your attention

A run ends with a structured result: a summary, **findings** (what it noticed), **action items** (what someone must do) and drafts (what it would send). This page shows how to tell an automation which findings matter and what to do about each, how action items keep work open until it is handled, and how Hangar's own **alerts** decide when to interrupt you. It is for anyone writing an automation that should report only what is worth reading.

## Say what to do about each finding

`on_finding` is a list of `when` / `then` pairs. Hangar puts them in the run's prompt word for word; the agent decides which one applies. Hangar does not evaluate `when`, so write it as something the agent can judge.

```yaml
on_finding:
  - when: a dependency has a known vulnerability
    then: Report a blocker finding and add a required item for me with the fix version and the first step in `how`.
  - when: a major update is available and the change looks breaking
    then: Add a recommended item for me, due in two weeks, with what it would touch.
  - when: only patch updates are available
    then: Add one optional item listing them; do not report a finding.
  - when: nothing is outdated
    then: Report outcome ok and add no items.
```

This is part of a weekly "Dependency check" automation (a `schedule` trigger and a read grant on the checkout); the whole file passes the definition check. The rules tell the agent which severity and priority to use, so you do not have to hope it guesses the way you would.

Good rules name the **outcome**, not only the topic: a severity, a priority, who owns the item, a due date, whether to draft. A rule such as "tell me about problems" leaves all of that to the agent.

## What a run can report

| Part | Fields | Notes |
|---|---|---|
| Result | `summary`, `outcome` | `outcome` is `ok`, `findings` (something needs attention) or `failed` |
| Finding | `title`, `severity`, `detail` | `severity` is `info`, `issue` or `blocker`. A finding can carry `injection: true` when outside text tried to steer the run; that only flags it. |
| Action item | `title`, `detail`, `priority`, `owner`, `due`, `how`, `prompt`, `tags`, `source_url` | below |
| Draft | `action`, `target`, `subject`, `body`, `rationale` | `rationale` is one sentence on why; see [Actions and permissions](actions-and-permissions.md) |
| Case | `done`, `reason` | see [Cases and lifecycle](cases-and-lifecycle.md) |
| Steps | `steps`: one entry per step with `title`, `status`, `note` | when the automation has `steps`; `status` is `done`, `partial`, `failed` or `skipped`, and the note says why unless it is done |
| Deadline | `deadline: { at, what }` | a time the work must meet, such as a review due; see [Deadlines inside a case](cases-and-lifecycle.md#deadlines-inside-a-case) |

**Priority** is what keeps work open:

| `priority` | Meaning |
|---|---|
| `required` | the run stays open until this is done or dropped |
| `recommended` (default) | the run closes "with open items" while it waits |
| `optional` | never affects whether the run is closed |

A run's **closure** follows from its items, never from what the agent says: `open` while a required item is unresolved, `closed_with_open_items` when only recommended ones remain, and `closed` otherwise. A failed or blocked run gets a required "investigate" item from Hangar itself, so it stays open until someone looks.

**Owner** says who does the item:

| `owner` | Meaning |
|---|---|
| `me` (default) | you, by hand: the item gives concrete steps in `how` |
| `agent` | your default AI tool can do it end to end from a ready-to-run `prompt` |
| `automation` | another Hangar automation |
| `someone` | waiting on another person |

Give an item an owner and the right field for it: `how` for work you do, `prompt` for work an AI tool can do (you can paste it into a tool), `due` as `YYYY-MM-DD` for a date.

An item's status is `open`, `in_progress`, `blocked`, `done` or `dropped`. Dropping one asks for a reason.

## Work through the items

Open **Action items**: tabs for mine, agent, waiting, all open and resolved. On a selected row, `d` marks it done, `s` moves it to the next status, `1` `2` `3` set the priority, `x` drops it with a reason, `b` blocks it, `e` edits and `o` opens its source. (Press `?` in the app for the full list.) Each item links to its run and its case.

Two details help you keep the list honest:

- **Limits.** A run may add at most 200 action items, each text at most 20,000 characters. Beyond that the extras are dropped, and a required item says what was over.
- **Text is cleaned.** Invisible and reordering characters are removed from a result's text before you read it.

If you keep dropping the same kind of item, the automation's Learning card lists them with your reasons and can propose a rule that stops raising them. You accept or reject it. The conditions are under "Findings you keep dropping" in the [reference](../definitions.md#contracts).

## Alerts: how Hangar decides when to interrupt you

An **alert** is Hangar's own message about what happened: a draft waits, a run failed or was blocked, a hold, a budget, a full disk, an event source failing, a deadline, a delivery that failed. It is separate from findings and items, which come from a run. Alerts have a fixed list of kinds (`approval`, `run_failed`, `run_blocked`, `held`, `budget`, `disk`, `source`, `delivery`, `deadline`, `limits`, `evals`, `knowledge`, `learning`, `system` and `recap`). You route them on the **Alerts** page: this Mac, Slack, Microsoft Teams, Telegram or a webhook, at once or in a daily summary, with quiet hours.

What makes this tidy is that **every alert declares its own rules when Hangar raises it**, and cleanup only reads them. Each alert states:

- its **urgency**: critical, normal or low (a deadline is normal until it is within the hour, then critical);
- **when it lapses**: never, or when what it announced is decided (a draft that leaves pending, a suggestion that is decided). An alert about a draft you already decided stops counting;
- whether a **snooze** may hold it back: a critical alert never is, unless your snooze says to silence critical ones.

| Alert | Urgency | Lapses when | A snooze may hold it back |
|---|---|---|---|
| `held`, `disk`, `system` | critical | never | no, unless you said so in the snooze |
| `deadline` | normal, critical within the hour | never | yes (no once critical) |
| `approval` (a draft waits) | normal | its draft is no longer pending | yes |
| `run_failed`, `run_blocked`, `budget`, `source`, `delivery`, `evals` | normal | never | yes |
| `learning` about a suggestion or proposal | low | it is decided | yes |
| `learning` (other), `limits`, `knowledge` | low | never | yes |

Critical alerts go at once, even in quiet hours. Normal ones go at once outside them. Low ones wait for the one daily digest, once you set its time.

What you can do about it:

- **Snooze** an open draft, suggestion or need (Inbox, **Snooze…** or `z`): it leaves the list until a time you pick and comes back with a note. A snooze never decides a draft or lifts a hold, and a draft is never snoozed past its run's or case's deadline.
- **Away until** (Settings → **Away**) holds normal and low alerts while you are gone and sends one summary when you are back. Nothing waiting is decided for you.
- What leaves your Mac in an alert is only Hangar's own words: the automation's id, what happened, numbers and a local link. Never a run's title, text, an error, a draft or an event.

## Next steps

- [Cases and lifecycle](cases-and-lifecycle.md): required items and the "Check on a case" reminder.
- [Actions and permissions](actions-and-permissions.md): turning a finding into a draft you approve.
- [Notifications](../use/notifications.md): channels, quiet hours and digests.
- [Reference: Alerts](../definitions.md#alerts), [What a run gets](../definitions.md#what-a-run-gets).
