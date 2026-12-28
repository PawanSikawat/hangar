# Follow one piece of work from first run to done

Some work is more than one run: a pull request you review, then re-check after each push, until it is merged. Hangar calls one such piece of work a **case**. This page shows how to tell Hangar what a case is, when it is done, and how later events on it become follow-up runs. It is for anyone writing an automation that follows work over days.

## Decide: one run, or one case

Every automation should answer two questions: what is one piece of its work, and when is it done. You answer in `lifecycle:`. Without it, `hangar check` warns ("Lifecycle: not described").

| Your work | Write | Why |
|---|---|---|
| Each run stands alone: a weekly digest, a manual job, an event that never needs a second look | `lifecycle: single` | each run is its own case, done when the run ends. New events on the same case are ignored. |
| Work that continues: a thread, a ticket, a pull request, a vote | `lifecycle:` with `case` and `done_when` | later events on the same thing become follow-up runs on one case |

For a case, both `case` and `done_when` are plain words, and both are required. Every run on the case is told them and must answer whether the case is now done, with a reason. A run that finds it done closes the case.

## Follow a pull request until it is merged

The automation below is the one from [Choose how an automation starts](triggers.md#run-an-automation-when-something-new-arrives). Its source prints one event per change to a pull request, with the same `case` each time.

```yaml
name: Pull-request follow-up
description: "Opens a case for each new pull request in example/app, re-checks it when it changes and closes the case when it is merged or closed."
trigger:
  type: event
  source:
    type: command
    command: [sh, ./poll.sh]
    interval_secs: 300
  match: { state: '^OPEN$' }
  first_poll: seed
steps:
  - title: Read the change
    instructions: Read the pull request named in the event and what changed since the earlier runs on this case.
  - title: Review it
    instructions: List what still blocks it. Draft one `pr-comment` for the author when something does.
capabilities:
  network: [github.com, api.github.com]
permissions:
  default: never
  pr-comment: approve
lifecycle:
  case: one pull request in example/app, from opening to merge
  done_when: the pull request is merged or closed
  close: { state: '^(MERGED|CLOSED)$' }
  on_update: follow_up
  stale_after_days: 14
```

Here is what happens to one pull request, `#12`:

1. **Before anything.** On its first poll Hangar remembers the pull requests that already exist without running them (`first_poll: seed`).
2. **It opens.** The source prints an event with `"case": "pr-12"` and `"state": "OPEN"`. It matches `match`, so Hangar opens a case titled with the event's `title`, linked to its `url`, and starts a run.
3. **It changes.** The author pushes. The pull request's `updatedAt` moved, so the source prints a new event (a new `id`) with the same `case`. Hangar does not need it to match: any later event on an open case starts a **follow-up run** titled `Follow-up: <title>`. Its prompt lists what the earlier runs on the case did, so the agent continues instead of starting over.
4. **The agent answers.** Each run reports `case: { done, reason }`. While the pull request is open it says `done: false`.
5. **It merges.** The source prints an event with `"state": "MERGED"`. It matches `close`, so Hangar closes the case at once, with no run, and records who closed it: `event`.
6. **Afterwards.** Events on a closed case are ignored (shown as skipped on the automation's page).

Two other endings are just as normal. If a run reports `done: true` (it finds the pull request was closed, say), it closes the case: the closer is `run`. And you can close it yourself: the case's page has **Close case**, which asks "Why is it done?" and keeps your answer with the case. **Reopen** brings it back so later events are followed again.

> **Note:** For this to work, the event `id` must change when the thing changes, and the `case` must stay the same. The first gives you a new event; the second makes it a follow-up instead of a new case. See [what the source prints](triggers.md#run-an-automation-when-something-new-arrives).

## Say when a case closes without a run

`close` is a field → regular-expression rule on an event. A matching event closes the case without starting a run: it is the cheapest way to end a case, because it costs nothing.

```yaml
lifecycle:
  case: a review thread on the dev list
  done_when: the [MERGED] mail arrives, or the pull request is closed
  close: { title: '\[MERGED\]|\[CLOSED' }
```

- Rules are checked on the event's fields, exactly like `match`. All fields you list must match.
- `close` works only with an event trigger. A schedule or manual automation uses `lifecycle: single`; Hangar reports `close`, `on_update` and `stale_after_days` on such an automation as a problem.
- `trigger.closes_case` is the older spelling and still works. Use one of the two, not both.
- Use `done_when` for what the agent has to judge, and `close` for what the event says plainly. Most automations want both.

## Choose what a new event on an open case does

`on_update` decides what happens to each new event on a case that is open.

| Value | What happens |
|---|---|
| `follow_up` (default) | a follow-up run for each new event |
| `ignore` | the event is only recorded; no run |

Use `ignore` when the first run is the only one that matters, but you still want the case to stay open until a `close` event, a run or you end it.

## Get a nudge for cases nobody touches

```yaml
lifecycle:
  case: one pull request in example/app, from opening to merge
  done_when: the pull request is merged or closed
  stale_after_days: 14
```

An open case that has had no event or run for `stale_after_days` days (1 to 3650) gets one **recommended** action item, `Check on a case open N days: <title>`, asking you to close the case if it is done or leave it open. Closing the case resolves the item. Cases are checked every 15 minutes. While you are **Away**, no reminder is raised; the first check after you return raises them.

If reminders keep coming too early, Hangar can suggest a longer period: see [a case reminder that keeps coming too early](../definitions.md#a-case-reminder-that-keeps-coming-too-early).

## Deadlines inside a case

A run reports a deadline in its result as `deadline: { at, what }` (for example, a review that is due; `at` is a time with its time zone). Hangar keeps it on the run and its case. If the work is still unfinished `remind_before_hours` before it (default 6: a draft not approved, a required item open, the latest run failed, blocked or still running, or the automation paused), you get one notification and a required item due at the deadline.

```yaml
remind_before_hours: 12
```

## See what happened

- The automation's page lists its recent events and what Hangar did with each: "skipped on first poll", "opened a case", "follow-up run", "did not match", "closed its case" or "case closed or ignored".
- A run that could not start (for example, because of a storage error) leaves a required item naming why; the event keeps its content and **Run on this** starts it once fixed.
- The case page (open it from a run or the event list) shows the case's runs and action items, and a Lifecycle card with what it is done when, and, once closed, who closed it (an event, a run or you), when and why.

## Next steps

- [Choose how an automation starts](triggers.md): events, `match` and the source's output.
- [Findings, action items and alerts](findings-and-items.md): what a run reports, and how required items keep a run open.
- [Health checks](health-checks.md): "Lifecycle" and "Event source" lines in `hangar check`.
- [Reference: lifecycle](../definitions.md#lifecycle).
