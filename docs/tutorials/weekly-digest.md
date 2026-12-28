# Tutorial: a weekly digest of open issues and pull requests

You will build an automation that runs by itself every Monday morning, reads what is open on a GitHub repository, and leaves a short summary in your Inbox. It is for anyone who wants one calm overview a week instead of watching the repository all day.

The example uses a repository called `example/app`. Replace it with yours. The automation is a **single** job: each run stands alone, with no case that stays open from week to week.

## Before you start

- Hangar is installed and you have a home: `hangar init` (see [Getting started](../getting-started.md)).
- The GitHub CLI `gh` is installed and signed in (`gh auth status`).
- An AI tool has passed `hangar verify <tool>`. Until then `hangar check` shows a failing "has not passed a safety check" line for an automation that uses it. The definition is still reported as valid. You can skip the manual check: while `hangar serve` runs, Hangar verifies each new version of a tool you use by itself (`agents.<tool>.auto_verify`, on by default), and a run waits until that check passes.

## The automation

Create `~/Hangar/automations/weekly-digest/automation.yaml`:

```yaml
name: Weekly digest
description: Every Monday morning, summarises the open issues and pull requests on example/app as a note for you.
trigger: { type: schedule, cron: "0 9 * * MON", catch_up: latest }
executor: { type: claude, model: sonnet, effort: low, max_budget_usd: 1 }
steps:
  - title: Collect
    instructions: Call `gh_issue_list` and `gh_pr_list` for repo `example/app` to see what is open.
  - title: Summarise
    instructions: Group the pull requests into waiting for review, waiting for the author and stale (no update in 14 days). Group the issues into new this week, still open and quiet for 30 days. One line each, with its number.
  - title: Write the note
    instructions: Draft one `note-to-self` with the summary, starting with the counts.
capabilities:
  tools:
    - name: gh
      run_by: hangar
      commands:
        - id: issue_list
          description: The open issues.
          args: [issue, list, --repo, "{repo}", --state, open, --limit, "100", --json, "number,title,author,createdAt,updatedAt,labels"]
          params: { repo: { type: repo, match: ["example/app"] } }
        - id: pr_list
          description: The open pull requests.
          args: [pr, list, --repo, "{repo}", --state, open, --limit, "100", --json, "number,title,author,createdAt,updatedAt,isDraft,reviewDecision"]
          params: { repo: { type: repo, match: ["example/app"] } }
permissions:
  default: never
  note-to-self: approve
budget: { monthly_usd: 5 }
limits:
  cost: { soft: 0.50 }
  time: { soft: 10m }
health:
  - name: GitHub login
    command: [gh, auth, status]
    remedy: Run `gh auth login`.
lifecycle: single
analyse: { skip: [trigger.schedule] }
```

Check it:

```sh
hangar check
```

Look for `✓ Definition: valid` under `automation:weekly-digest`. Then try it once without waiting for Monday. This starts one real run on your AI tool, which spends a little of your budget:

```sh
hangar run weekly-digest
```

The summary appears as a draft in the **Inbox** (`hangar serve --open`). Read it, edit it if you want, and approve it. The `note-to-self` action is one of the starters `hangar init` wrote: approving it marks the note done, and nothing leaves your computer.

## What each part does

| Part | What it does |
|---|---|
| `trigger: schedule` | Runs at the time in `cron`. Five fields: minute, hour, day of month, month, weekday. `0 9 * * MON` is Mondays at 09:00 on your computer's clock. Use `0 9 * * 1-5` for every weekday. |
| `catch_up: latest` | If Hangar was not running at 09:00 (your laptop was closed), it runs once when it starts again. `all` runs once for each missed time and `skip` waits for the next one. `latest` is the default. |
| `executor` | A cheap, quick setup: low effort, and a run stops past 1 US dollar. Only Claude Code enforces a dollar cap. For Codex or Antigravity leave out `max_budget_usd`; the automation's `timeout_secs` (2 hours when you leave it out) still bounds a run. Leave `executor` out to use your default tool. |
| `capabilities.tools` | The run may call exactly two commands, `gh issue list` and `gh pr list`, and only for `example/app`. Hangar runs `gh` with your login, so the run never holds your token. See [Tools Hangar runs](../definitions.md#tools-hangar-runs). |
| `permissions` | The automation may draft a note to yourself and nothing else. |
| `budget` and `limits` | A monthly cap of 5 dollars. The soft limits only mark a run that went over 50 cents or 10 minutes, so you notice a digest that has grown expensive. See [Budgets and the spend ledger](../definitions.md#budgets-and-the-spend-ledger). |
| `health` | An extra check before every run. If `gh` is signed out, the run does not start and Health says why. |
| `lifecycle: single` | Each digest is its own piece of work, done when the run ends. See [Lifecycle](../definitions.md#lifecycle). |
| `analyse` | Hangar may suggest changes to an automation from how you use it. This line tells it not to suggest changes to this automation's schedule. |

> **Note:** `gh` returns at most the 100 most recent items per list here (`--limit 100`). If the repository has more open issues than that, raise the number, or ask for a narrower list, for example by adding `--label bug` to the arguments.

## Make it yours

- **Other times.** Change `cron`. A day of the month and a weekday in the same expression (`0 9 1 * 1`) is refused; write two automations instead. The page [Triggers](../guides/triggers.md) lists the other trigger types.
- **Another place for the digest.** The note stays in your Inbox. A `page` action can keep it as a Notion page instead: see [Pages in Notion or Confluence](../definitions.md#pages-in-notion-or-confluence-type-page-90) and [Actions and permissions](../guides/actions-and-permissions.md).
- **Several repositories.** Widen `match` in both commands (`match: ["example/app", "example/docs"]`) and name the repositories in the first step.
- **A different tool.** Switch the `executor`, or leave it out for your default. Codex and Antigravity do not report a dollar cost, so their runs are bounded by `timeout_secs` (2 hours by default) and show tokens or "cost unknown".

## Next steps

- [Review every new pull request](review-pull-requests.md): an event-driven automation with a case per pull request.
- [Triggers](../guides/triggers.md): schedules, events and manual runs.
- [Costs and limits](../guides/costs-and-limits.md): caps and soft limits in full.
- [Notifications](../use/notifications.md): how to hear about a draft waiting for you.
