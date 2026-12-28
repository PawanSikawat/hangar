# Choose how an automation starts

A trigger says when an automation runs: when you press Run, on a clock, or when something new shows up. This page helps you pick the right one and write it, with one working example of each. It is for anyone writing or editing an `automation.yaml`.

Every automation has one `trigger:`. Leave it out and the automation is `manual`. The full list of fields is in the [reference](../definitions.md#automationyaml); this page explains when to use which.

| You want | Use | Starts a run when |
|---|---|---|
| A job you start yourself, with a question or two | `manual` | you press **Run** (or run `hangar run`) |
| The same job at set times | `schedule` | a cron time arrives |
| Work that arrives from outside: a new pull request, a new mail, a new ticket | `event` | the event source reports something new |

## Run a job by hand, with inputs

Use a manual trigger for work that needs you to name the thing: one issue, one pull request, one date. Declare what it needs as `inputs`.

```yaml
name: Summarize an issue
description: "Reads one GitHub issue you name and drafts a short summary for you, so you can triage it without opening the thread."
trigger: { type: manual }
inputs:
  - { name: issue, required: true, description: "The issue URL, for example https://github.com/example/app/issues/42" }
  - { name: audience, default: maintainers, description: Who the summary is for }
steps:
  - title: Read the issue
    instructions: Read the issue named in the `issue` input and its comments.
  - title: Summarize
    instructions: Write five lines for the `audience` input, then propose one `note-to-self` draft with them.
capabilities:
  network: [github.com, api.github.com]
permissions:
  default: never
  note-to-self: approve
lifecycle: single
```

Save it as `automations/summarize-issue/automation.yaml` in your home and run `hangar check`. The definition passes; the check then reports on the machine (for example, that your AI tool has not passed its safety check yet), which [Health checks](health-checks.md) explains.

- `inputs` are asked for when you press **Run**. Each has a `name`, an optional `description`, `required` (default `false`) and an optional `default`. The run's prompt holds them as data.
- From the terminal, pass them with `-i name=value`:

  ```sh
  hangar run summarize-issue -i issue=https://github.com/example/app/issues/42
  ```

  A foreground run uses your AI tool and costs what that tool costs.
- A manual automation never fires on its own. `enabled: false` and pausing do not stop it: **Run** still works.

> **Note:** Only a manual run can ask you for inputs. A schedule or an event starts the run with none, so Hangar refuses to load an automation whose trigger is `schedule` or `event` and which has a `required` input with no `default`.

## Run an automation every weekday morning

Use a schedule for a job that has the same shape every time: a brief, a digest, a sweep.

```yaml
name: Weekday brief
description: "Every weekday at 08:30, lists the open pull requests waiting on you so you start the day knowing what is blocked."
trigger:
  type: schedule
  cron: "30 8 * * 1-5"
  catch_up: skip
steps:
  - title: List what waits
    instructions: Read the notes in the `~/notes/work` folder and list every pull request that waits on me.
  - title: Brief me
    instructions: Propose one `note-to-self` draft with the list, oldest first.
capabilities:
  paths: { ~/notes/work: read }
permissions:
  default: never
  note-to-self: approve
lifecycle: single
```

This passes the definition check as written (the `~/notes/work` folder must exist on your Mac, or Health reports it as a failed path).

**The `cron` expression.** There are no words like "every weekday"; a schedule is a cron expression.

| Fields | Form | Example |
|---|---|---|
| Five | minute hour day-of-month month weekday | `30 8 * * 1-5`: 08:30, Monday to Friday |
| Six or seven | seconds first, then the same fields | `0 30 8 * * 2-6` |

- In five fields, weekdays are standard cron: `0` and `7` are Sunday, `1` is Monday. In six or seven fields (the Rust `cron` crate's own format) `1` is Sunday, so the same schedule reads `2-6`. Prefer five fields.
- The time is on your computer's clock: `30 2 * * *` is 02:30 local time. When daylight saving skips a time, the run happens the moment the clocks jump. When an hour repeats, a fixed time runs once (the first pass) and a schedule that runs every hour or more often (`*/15 * * * *`) runs through both passes.
- A day of the month and a weekday together (`0 9 1 * 1`) are refused: standard cron fires when either matches, and Hangar cannot do that. Write two automations, one per rule.
- Quote the expression in YAML.

**`catch_up`** says what happens when Hangar was not running at a scheduled time:

| Value | What happens |
|---|---|
| `latest` (default) | one run for all the ticks you missed |
| `all` | one run per missed tick, at most 10 |
| `skip` | nothing for ticks that are long past; a tick that has just happened (within two scheduler ticks, at least 2 minutes) still fires; then wait for the next tick |

Choose `skip` for a brief that is worthless late, `latest` for a sweep that only needs to happen once, and `all` when each tick covers its own slice of work.

A schedule needs `hangar serve` running (see [Always on](../operate/always-on.md)). A run that is due but cannot be created, for example because of a storage error, leaves a required item and an alert; that tick is not retried, so start the run by hand once you have fixed the cause. Event sources differ (see below).

## Run an automation when something new arrives

Use an event trigger when the work starts outside Hangar. Hangar runs a small program of yours on an interval; the program prints what is new; each new event can open a run.

The one event source Hangar has today is `command`: a program that prints one JSON object per line. Its path is relative to the automation's folder.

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

Save it as `automations/pr-follow/automation.yaml`, with this script beside it as `automations/pr-follow/poll.sh`:

```sh
#!/bin/sh
# One JSON object per line. The id changes whenever the pull request does,
# so every change is a new event; the case stays the same.
gh pr list --repo example/app --state all --limit 30 \
  --json number,title,url,state,updatedAt \
  --jq '.[] | {id: "\(.number)-\(.updatedAt)", case: "pr-\(.number)", title: .title, url: .url, state: .state}'
```

It uses a `pr-comment` action; [Actions and permissions](actions-and-permissions.md) defines it. With that action in `actions.yaml`, the definition and the event-source check (`sh` found) pass. The same example is followed from the first run to a closed case in [Cases and lifecycle](cases-and-lifecycle.md).

**What the program prints.** Each line is a JSON object:

```json
{"id": "12-2026-12-01T10:00:00Z", "case": "pr-12", "title": "Fix the parser", "url": "https://github.com/example/app/pull/12", "state": "OPEN"}
```

- `id` is required (text or a number). Hangar handles each `id` once, ever, so an id that never changes means a change to the same thing is never seen again. Put the thing's last-updated time in the id if you want updates.
- `case` groups events into one piece of work. Without it, the `id` is the case.
- `title` and `url` are shown on the case. Every other field is kept and shown to the agent, and `match` can test any of them.
- A line that is not a JSON object, or has no `id`, is ignored and shown on the automation's page.
- The program gets `HANGAR_AUTOMATION` and, after the first poll, `HANGAR_LAST_POLLED_AT` in its environment. A poll that runs longer than two minutes, or exits with an error, counts as failing.

**`interval_secs`** is how often Hangar polls: 30 seconds to 30 days, 600 (ten minutes) when you leave it out.

**`match`** maps a field to a regular expression; every one must match for an event to open a new case. A missing field never matches. In the example, only `OPEN` pull requests open a case. Events on a case that is already open are followed even when they do not match: a reply is not itself a new pull request.

**`first_poll`** decides what the very first poll does with what already exists:

| Value | What happens |
|---|---|
| `seed` (default) | remember the existing events without running them, so only new events start runs |
| `run` | run every matching event found |

Start with `seed` unless you want a backlog processed. On the automation's page, **Poll now** polls the source at once, and **Run on this** runs an event that Hangar remembered or did not match, as if it were new. An event whose run cannot start is not lost: for a storage or file error the next poll tries it again; for other causes it is recorded as skipped, you get a required item naming why, and **Run on this** starts it once fixed. A refusal such as a hold or a budget stops the poll, and the same events are met again later.

**If the source breaks.** The automation's page shows the failure and Health warns while it lasts. After it has been failing for half an hour (at the first failed poll past that point) you get one required item, "Event source failing: <name>", and a notification; the item closes itself when a poll works again.

## Pause one without deleting it

- `enabled: false` in the file, or **Pause** on the automation's page (schedules and event sources only), stops it from firing on its own. **Run** still works.
- A held automation (after a possible prompt injection) or a reached budget refuses **Run** too.
- Every automation's page says in one line why it does or does not run now, and when it next runs. See [Health checks](health-checks.md#why-it-does-not-run).

## Next steps

- [Cases and lifecycle](cases-and-lifecycle.md): what one event becomes, follow-up runs and when a case is done.
- [Actions and permissions](actions-and-permissions.md): what an automation may propose once it runs.
- [Health checks](health-checks.md): why an automation is blocked, and how to fix it.
- [Reference: automation.yaml](../definitions.md#automationyaml), [events and cases](../definitions.md#events-and-cases).
