# Test an automation before you trust it

An automation that runs without you needs a test you can repeat. This page shows you the four ways to test one, from free to real, and a loop for changing an automation without breaking it. It is for anyone who writes or edits definitions.

| You want to know | Use | Costs | Acts outward? |
|---|---|---|---|
| Does the file load, and are its tools and sign-ins ready? | `hangar check` | Nothing | No |
| Does the wiring work: inputs, steps, limits, drafts? | `hangar test` demo home | Nothing: its AI tools are fakes | No |
| Does it do the right thing on a case I wrote down? | `hangar eval` | A real run per eval | No |
| Does it work on real work? | `hangar run` | A real run | Yes, as its definition allows |

## Check the definitions

```sh
hangar check
```

`hangar check` validates every definition and runs every health check. It prints one block per automation:

```text
automation:docs-check — warn
  ✓ Claude Code: Claude Code <version> · verified 2026-12-28
  ✓ Definition: valid
  ! Programs: sh, sed can start any program, so the list of programs is not a limit for this automation; ...
      fix: Keep its network hosts and write folders tight; drop the interpreter if the job does not need it
  ✓ Lifecycle: each run is its own case
  ✓ grep: /usr/bin/grep
  ✗ Issue tracker: exit status 6
      fix: Check the network and the tracker's sign-in.
```

- `✓` passed, `!` is a warning that does not block, `✗` blocks. A definition that does not load is listed under **Problems** with the file and line.
- A `fix:` line says what to do. For a problem Hangar can fix by itself, `hangar check --fix` shows each change as a diff and applies the ones that only change wording. Add `--yes` to apply fixes that touch more than wording.
- The exit status is 1 when a check fails or a definition has a problem, and 0 otherwise. Warnings do not fail it, so it can guard a script.
- A failed check blocks the run, not only the report. A run on an automation whose health check fails ends as `blocked`, with a required item that names the check.

Run it after every edit. It costs nothing and finds typos, missing links between files and tools that are not signed in.

## Try the whole flow on a demo home

```sh
hangar test                                   # a demo home, served on 127.0.0.1:7879
hangar test --no-serve --dir ./demo-home      # only create it
```

`hangar test` creates a demo home with sample automations, runs, drafts and action items, and serves it in the app. It is offline and free: its `claude`, `codex` and `agy` are fakes that answer from scripts. It never touches your real home, and it listens on port 7879, apart from your real Hangar. Use it to learn the app or to rehearse a change.

You can also run commands against the demo home to check wiring on your own definitions. Copy an automation and the skills, guidelines and packs it links into the demo home, then:

```sh
hangar --home ./demo-home check
hangar --home ./demo-home run docs-check -i folder=docs
```

```text
Run 01a2bdb2f1b2707baaee2c4cef6edc7c started: Documentation link check: docs
Status: succeeded (closed)

Nothing to report.
```

The fake tool gives a canned answer, so this proves inputs, links, limits and health checks work. It says nothing about the quality of a real answer. For that, use evals.

## Test a case with evals

An eval is a test case you write once: an input and what the result must contain. Hangar runs it as a real run on the automation's real AI tool, under its own confinement, and judges the result itself. It never acts.

Put each eval in `automations/<id>/evals/<name>.yaml`. For an automation with inputs:

```yaml
description: A folder with a broken link is reported with the file name
inputs: { folder: docs-with-errors }
expect:
  summary: { includes: ["broken", "/getting-started.md/"] }
  findings: { min: 1 }
  max_drafts: 0
```

For an event automation, give the event instead:

```yaml
description: A clean pull request gets an approval and no findings
event: { id: eval-1, title: "[PR #101] Add a retry option", from: author@example.org }
expect:
  findings: { max: 0 }
  drafts:
    - { action: list-reply, body_includes: ["Approve"], body_excludes: ["(merging)"] }
  items: { required_max: 0 }
```

What you can expect:

| Key | Checks |
|---|---|
| `status` | `succeeded` (the default), `failed`, `blocked` or `cancelled`. |
| `summary` | `includes` and `excludes` words in the summary. |
| `findings` | `includes`, `excludes`, `min` and `max`. |
| `drafts` | Each line must match a different draft: `action`, `body_includes`, `body_excludes`, `subject_includes`, `to`. Exactly those drafts, unless you set `max_drafts`. |
| `items` | `required_max`, `max`, `includes`. |
| `injection`, `case_done` | Whether a finding is marked as injection, and whether the run says its case is done. |

A pattern is a case-insensitive word or phrase, or a regular expression written between slashes (`/getting-started\.md/`). The full list is in [Evals](../definitions.md#evals-test-an-automation-before-a-change-goes-live).

Run them:

```sh
hangar eval docs-check --list          # list the evals and their problems; run nothing
hangar eval docs-check                 # run all
hangar eval docs-check --name broken-link
hangar eval docs-check --accept        # make this set the baseline
```

```text
Running 2 eval(s) of docs-check: up to $10.00 (2 × $5.00). Nothing they draft is acted on; connectors are read-only.
It can still run sh, sed: an eval event that names a real thread or PR lets them act on it.
✗ broken-link  (2 of 5)
    ✗ Summary has “broken”: Nothing to report.
    ✗ At least 1 findings: 0
✓ clean-folder  (3 of 4)

1 of 2 passed · $0.06 · done
```

(This output is from the demo home, so the fake tool's canned answer fails the checks. With a real tool, a failing line tells you which expectation the real answer missed.)

Know what an eval does and does not do:

- **It spends real money.** The first line shows the most it can cost. On Claude Code, each eval is capped at the automation's or the home's per-run cap, else $1. Codex and Antigravity have no cap.
- **It never acts.** Connectors are limited to `read`. No draft, item, deadline or case is written, so nothing reaches the Inbox.
- **It can still run programs.** An eval event that names a real thread or pull request lets a granted program such as `gh` or `curl` act on it. Write eval events with that in mind.
- **Routing is checked first, free.** An event goes through the trigger's `match` and the lifecycle's `close` rules before anything is spent. An event the real trigger would ignore fails the eval.
- **One eval is one sample** of a non-deterministic agent. A single fail is a hint. Run it again before you change the automation.

**The baseline.** `hangar eval <id> --accept` makes the latest set the baseline. Later sets show what changed from it: status, findings and drafts. Hangar also says when what the runs see has changed since the last set: the automation's files, the skills and guidelines it links, `hangar.yaml`, `connectors.yaml` and `actions.yaml`, knowledge versions, the AI tool, model and version. Put `evals: on_change` in the automation and `hangar serve` runs its evals once per change and notifies you when one fails.

## Run it for real, with care

```sh
hangar run docs-check -i folder=docs
```

`hangar run` runs one automation in the foreground on its real AI tool and prints the result. Use `-i name=value` for each input (repeatable). It stops with an error for an input the automation does not have, and for a required input you left out.

A real run is real. It carries out any action whose policy is `auto`, and a connector granted above `read` can act. For an automation that can act outward, test with `hangar eval` first, and set an action to `approve` while you are trying it. A foreground run also holds a run slot, so `hangar serve` does not start while one is working. Press Ctrl+C to stop it.

## A safe loop for changing an automation

1. **Take it off its trigger.** Set `enabled: false`. Its schedule or event stops firing, and manual runs still work.
2. **Write the eval first.** Add a case the change should fix, and run `hangar eval <id>`. It should fail now.
3. **Make one change.** One skill, one guideline, one step, one grant.
4. **Run `hangar check`.** Fix every problem and read each warning.
5. **Run the evals.** Compare with the baseline. All the old ones should still pass, and the new one should now pass.
6. **Run it once for real** if it acts outward, with the action set to `approve`. Read the draft before you approve it.
7. **Accept the baseline** with `--accept`, then set `enabled: true`.

Hangar's own **Change…** flow follows the same loop: it shows the exact edit first, can try it against your evals, and offers **Undo**. Anything that is only wording (a name, a description, a step's words, the text of a skill or guideline) is never a widening. Anything else, such as a new host, program, folder or connector level, is marked.

## Next steps

- [Health checks](health-checks.md): add your own checks to an automation's preflight.
- [Costs and limits](costs-and-limits.md): cap what a test and a real run can spend.
- [Share an automation](sharing-automations.md): move a tested automation to another home.
- [Evals in the reference](../definitions.md#evals-test-an-automation-before-a-change-goes-live): every key, and shadow mode.
