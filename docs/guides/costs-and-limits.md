# Keep costs and limits under control

Every run of an automation calls an AI tool, and the tool charges for it. This page shows you what Hangar counts, which settings cap the spend and the time, and how to keep a bill small without making an automation worse. It is for anyone who is about to put an automation on a schedule or an event, where runs start without you.

## What costs money

Hangar records every AI-tool call it makes in a spend ledger, with its cost, its tokens and what it was for:

| Call | Made when |
|---|---|
| A run | An automation runs: by hand, on a schedule, on an event, as a retry or a re-run. |
| Evals | You run `hangar eval`, or an automation has `evals: on_change`. |
| Triage, descriptions, analyses | Hangar sorts a captured item, writes a missing `description:`, or looks for a suggestion. |
| Delivery checks and deliveries | You approve a draft that goes out through a connector. |
| Derived values | A knowledge pack asks for a summary per document. |
| Verify safety | An AI tool's version changes, or you press the button. About a cent on tools that report a cost. |

Reading definitions, the scheduler, polling an event source and `hangar check` are free: Hangar's own code and your own programs, no AI tool.

How a cost is reported depends on the tool:

| Tool | What Hangar sees | What caps it |
|---|---|---|
| Claude Code | Dollars | `max_budget_usd`, the home's `budget.per_run_usd`, and the monthly caps |
| Codex | Tokens, when the run ends | `timeout_secs`. Its spend never moves a USD cap. |
| Antigravity | Nothing | `timeout_secs` |

Tokens are shown but never capped, because each tool counts them differently. Find the numbers on the Overview page's **Spend this month** card: by automation, by tool and by kind, and the calls whose cost is unknown. Each run's page shows what it cost, and an automation's page shows what it has spent this month against its cap.

## Cap one automation

Here is a weekly digest with every limit that matters, checked with `hangar check`:

```yaml
name: Weekly digest
description: Summarises last week's merged pull requests into a short note for the team.
trigger: { type: schedule, cron: "0 9 * * 1", catch_up: skip }
executor:
  type: claude
  model: sonnet            # a cheaper model first; raise it only if the output needs it
  effort: low              # low | medium | high | xhigh | max
  max_budget_usd: 1.50     # this run stops past this cost (Claude Code only)
timeout_secs: 1200         # 20 minutes, instead of the 2 hour default
budget: { monthly_usd: 10 }
limits:
  cost: { soft: 0.50 }     # past this a run is only marked, so the warning comes before the stop
  time: { soft: 5m }
steps:
  - { title: Summarise, instructions: "Summarise the pull requests merged last week in five lines." }
permissions: { default: never }
lifecycle: single
```

| Setting | What it does |
|---|---|
| `executor.max_budget_usd` | The run stops past this cost. Claude Code only: no other tool reports dollars, and switching an automation to another tool is refused while the cap is there. |
| `timeout_secs` | The run stops after this many seconds. The default is 2 hours, the most is 366 days. It is the only cap on Codex and Antigravity. |
| `budget.monthly_usd` | The most this automation may spend per calendar month, counted in local time. |
| `limits.cost.soft`, `limits.time.soft` | Warnings, not stops. A run past one goes on and is marked. See below. |
| `executor.effort` | How hard the tool thinks: `low`, `medium`, `high`, `xhigh` or `max`. Lower is cheaper and faster. |
| `executor.model` | The model. Leave it out for the tool's default from `hangar.yaml`. |

Claude Code checks its budget between turns, so a run can pass its cap by one turn's cost. With a very small cap that can be double. The ledger always records what it really cost.

## Cap the whole home

`hangar.yaml` sets caps for everything, and they apply beside each automation's own:

```yaml
max_concurrent_runs: 2          # the default
default_agent: claude
agents:
  claude: { binary: claude, model: sonnet, effort: medium }
triage_model: haiku             # the model for sorting captured items
budget: { monthly_usd: 50, per_run_usd: 2 }
```

| Setting | What it does |
|---|---|
| `budget.monthly_usd` | USD per calendar month for every AI-tool call. |
| `budget.per_run_usd` | The default per-run cap for every Claude Code run. An automation's own `max_budget_usd` can only tighten it. |
| `max_concurrent_runs` | How many runs go at once, counted across `hangar serve` and a foreground `hangar run`. A run that finds no free slot is blocked, with a required item. |
| `describe: off` | Stops Hangar writing missing descriptions with the default tool. |
| `agents.<tool>.model`, `.effort` | The default model and effort for automations that name none. |

A Claude Code run with neither cap is handed an equal share of what the month leaves: the remainder divided by `max_concurrent_runs`. That way every run that can go together fits, and together they never pass the cap.

## What happens at a cap

Over a monthly cap, a new run is refused with the file to edit, and no run is created. The scheduler skips the automation, so events wait at their source until next month or until you raise the cap. Triage, descriptions and analyses wait too. A run already going finishes. You get one required item and one notification per cap per month, and a notice at 80%.

When a run stops because of a limit, its page says which one and what to change:

| What stopped it | What you can do |
|---|---|
| `timeout_secs` | **Raise its timeout**: doubles it, at most 4 hours. |
| `executor.max_budget_usd` | **Raise its run cap**: by half, never above the home's `budget.per_run_usd`. |
| the home's `budget.per_run_usd` | Edit it in `hangar.yaml`; Hangar never changes a home-wide setting for you. |
| what the month had left | Raise the budget, or wait. |

## Warn before you stop

A hard limit stops a run halfway. A soft limit tells you first. Set `limits.cost.soft` a little under `max_budget_usd`, and `limits.time.soft` under `timeout_secs`. When a soft limit is passed in at least 3 of an automation's last 10 measured runs, on at least 3 different days, Health warns and you are notified once. Hangar may then suggest a new value, and you choose. Codex and Antigravity report no dollar cost, so only `time` applies to them. See [Soft limits](../definitions.md#soft-limits-a-warning-before-the-hard-limit) and [Budgets and the spend ledger](../definitions.md#budgets-and-the-spend-ledger).

## Keep costs down

Start with the settings that cost nothing to change.

- **Start on a cheaper model and a lower effort.** Try `sonnet` with `effort: low` or `medium` first. Raise it only when the output is worse in a way you can name. If an automation runs on `opus`, Hangar can check `sonnet` against its own evals, or try it beside its next real runs, and tells you what it saved. See [A cheaper model, checked by its evals](../definitions.md#a-cheaper-model-checked-by-its-evals).
- **Run it less often.** A schedule that finds nothing is a waste. `catch_up: skip` stops Hangar making up runs missed while it was off. Hangar notices a schedule that keeps finding nothing and offers a slower one.
- **Filter before the run starts.** On an event trigger, `match` is checked first and costs nothing. A narrow match runs only the events you care about. The default `first_poll: seed` remembers existing events without running them, so a new automation does not run once for each old event.
- **Give it a short, exact job.** Fewer steps and a narrower prompt mean fewer turns. Put long facts in a [knowledge pack](knowledge.md) the agent searches, not in the prompt.
- **Use `lookup` for large packs.** A search that returns three sections costs less than reading a folder of files. See [Knowledge packs](knowledge.md).
- **Cap every Claude Code automation.** Set `max_budget_usd` on each, and `budget.per_run_usd` for the home, so a single run that loops cannot spend the month.
- **Shorten the timeout.** On Codex and Antigravity, which report no dollars, the timeout is your cap.
- **Test with evals, not real runs.** An eval is capped at the automation's or the home's per-run cap, else $1, and never acts. See [Testing automations](testing-automations.md).
- **Mind the retries.** A Claude Code run that fails for a passing reason, such as a rate limit, is retried up to twice, after 5 and 30 minutes, but only when it cannot have acted: no writable folder, no network host, no tool Hangar runs for it, and connectors at most `read`. Codex and Antigravity runs are not retried, except after a timeout before any tool call. A retry is an ordinary metered run. `auto_retry_waits_secs: []` in `hangar.yaml` turns retries off.
- **Reindex remote sources on purpose.** A Drive, Confluence or Notion source is read through a metered session on the cheapest model, at most hourly, and a new or changed one waits until you click **Reindex**. See [Knowledge packs](knowledge.md).
- **Turn off what you do not use.** `describe: off` and a pack's `derive: { max_usd_per_month }` keep Hangar's own calls in check.

## Next steps

- [Testing automations](testing-automations.md): test a change on a cheap run.
- [Triggers](triggers.md): schedules, events and how often they fire.
- [Knowledge packs](knowledge.md): put facts where search is cheaper than a prompt.
- [hangar.yaml in the reference](../definitions.md#hangaryaml): every home-wide setting.
