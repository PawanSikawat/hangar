# Find out why an automation is blocked, and fix it

Before a run starts, Hangar checks that it can work: the definition loads, the AI tool is ready, the programs and folders it names exist, the services it uses answer. This page shows how to read those checks with `hangar check`, what each failure means and how to fix it, and how to add checks of your own. It is for anyone whose automation says "blocked", or who wants to know it will work before the first run.

## Run the checks

```sh
hangar check
```

It validates every definition in the home, then runs the health checks of the app and of each automation. Each line starts with a mark:

| Mark | Status | Effect |
|---|---|---|
| `✓` | pass | none |
| `–` | skip | none: nothing could be checked (a connector with no `check`, for example) |
| `!` | warn | the run still starts; something deserves a look |
| `✗` | fail | **runs are blocked** until it passes |

A line that is a warning or failure is followed by its `fix:`. `hangar check` exits with status 1 when any check fails or any definition has a problem, so you can use it in a script. In the app, **Health** shows the same, and **Check health** on an automation's page re-checks that one.

```text
automation:health-demo — fail
  ✗ Claude Code: Claude Code 2.1.352 has not passed a safety check on this machine
      fix: Press Verify safety on the AI tools page (or run `hangar verify`)
  ✓ Definition: valid
  ✓ Drafts only for its own actions: only the actions its permissions name
  ✓ Lifecycle: each run is its own case
  ✗ GitHub login works: You are not logged into any GitHub hosts. To log in, run: gh auth login
      fix: Run `gh auth login`.
  ✓ Release keys reachable: passed
```

The first line of each block is the worst status of its checks. `hangar check --fix` applies the definition fixes Hangar can make itself, each shown as a diff; fixes that go beyond rewording (capabilities, triggers, permissions) are only shown unless you add `--yes`. On Health, **Fix all safe** applies the ones that can never widen what an automation may do (see [Fixing everything safe at once](../definitions.md#fixing-everything-safe-at-once-74)).

## What is checked

Most checks come from what an automation declares, so they never drift from the definition:

| You declared | Hangar checks |
|---|---|
| the file itself | it loads ("Definition: valid"), including every `{{profile.<key>}}` ([Profile](profile.md)) |
| the AI tool | it is installed and its version passed **Verify safety** |
| `trigger` of type `event` | the source's program can be found, and a source that keeps failing is reported |
| `executor` of type `command` | the program can be found |
| `capabilities.tools` | each program is on `PATH` |
| `capabilities.paths` | each folder exists, and is writable when granted `write` |
| `capabilities.connectors` | the connector's own `check` passes, its hosts are granted, and a `read` level holds no generic client that can write |
| `knowledge` | each source exists and is fresh enough |
| `permissions` | the automation names the actions it uses ("Drafts only for its own actions") |
| `lifecycle` | it is described |
| `health` | each extra command passes |

The app has its own checks too (shown as `app`): the default AI tool, free disk, desktop notifications, the audit log and the definitions as a whole.

## Read a failure

| What you see | What it means | How to fix it |
|---|---|---|
| `✗ Claude Code: … has not passed a safety check on this machine` | An AI tool runs only after its installed version passed Verify safety | AI tools page, **Verify safety**, or `hangar verify <tool>` (one short run, about a cent) |
| `✗ Definition: …` | The file does not load; the message names the field. Examples: a bad regular expression in `match`, `interval_secs` under 30, a day of the month and a weekday together in `cron`, a name in `permissions` that is not in `actions.yaml` | Edit the file; `hangar check --fix` fixes the ones Hangar can |
| `✗ Definition: … {{profile.x}} is not in profile.yaml` | A profile value is missing or used where none is allowed | [Profile](profile.md) |
| `✗ <program>: x was not found` | A granted program is not on `PATH` | Install it; the `fix:` line says how on your system |
| `✗ <path>: … does not exist` | A granted folder is missing | `mkdir -p` it (the `fix:` line has the command) or correct the path |
| `✗ <path>: not writable` | Granted `write`, but you cannot write there | `chmod u+w` it, or grant `read` |
| `✗ Event source: <program>: … was not found` | The event source's program is missing | Fix `trigger.source.command` |
| `! Event source: failing since …` | The source's last polls failed | Run the command from the automation's folder to see why |
| `✗ <connector>: …` | The connector's own check failed, such as a missing login | Do what its `fix:` says |
| `✗ <connector>: not defined in connectors.yaml` | The automation grants a connector that does not exist | Add it to `connectors.yaml`, or correct the name |
| `✗ <your check>` | One of your `health` commands exited with an error | The `fix:` is your `remedy` |
| `! Lifecycle: not described` | Hangar cannot tell what one case is or when it is done | Add `lifecycle: single`, or `case` and `done_when` ([Cases and lifecycle](cases-and-lifecycle.md)) |
| `! Drafts only for its own actions` | `permissions.default` is `approve` or `auto`, so any action could be drafted | Set `default: never` and name the actions, or click **Tighten…** ([Actions and permissions](actions-and-permissions.md)) |
| `! Auto actions pin their target` | An `auto` action goes to whatever target a run drafts | Add `contract: { targets: [...] }`, or make it `approve` |
| `! Programs: python3 can start any program …` | An interpreter is granted, so the program list is not a limit | Keep `network` hosts and `write` folders tight; drop it if the job does not need it |
| `! <path>: inside a system temp folder …` | Runs cannot use a folder under `/tmp`, `/var/folders` and the like | Move the folder and grant it there |
| `! <connector>: host …` | The connector needs a host the automation does not grant | Add the host to `capabilities.network` |
| `! <pack>: 30 h old (limit 24 h)`, `never refreshed` or `last refresh failed: …` | A knowledge pack is older than its `max_staleness_hours`, was never refreshed, or its last refresh failed | Refresh it from the Knowledge page |
| `✗ <pack>: <path> does not exist` | A local source of a knowledge pack is missing | Clone or create it, or fix the path |

Only a `✗` blocks. A `!` is advice: act on it when it tells you something you did not intend.

## Add a check of your own

`health` on an automation lists extra commands. A check passes when its command exits with 0.

```yaml
health:
  - name: GitHub login works
    command: [gh, auth, status]
    remedy: Run `gh auth login`.
  - name: Release keys reachable
    command: [curl, -sfI, "https://example.org"]
    remedy: Check the network.
    timeout_secs: 10
    warn_only: true
```

| Field | Meaning |
|---|---|
| `name` | what is shown in Health |
| `command` | a program and its arguments, run without a shell, from the automation's folder. `~` is not expanded in the arguments: use a path relative to the folder, or an absolute one. The program itself may start with `~/` |
| `remedy` | what to do when it fails; shown as `fix:` |
| `timeout_secs` | how long it may take (default 20) |
| `warn_only` | a failure warns and does not block |

The file above is `automations/health-demo/automation.yaml` in the examples; with `gh` signed out it fails exactly as shown earlier, and everything else passes. Use `warn_only: true` for things that matter but should not stop the job (a slow network, an optional service). Use a blocking check for what makes a run pointless: a login, a database that must be up. A check should only read. Commands, like event sources and executors, are Hangar-run programs outside any sandbox, so write them as you would a script you trust.

## Why it does (not) run

Every automation's page says, in one line, why it does not run now, or when it runs next and whether that run will be blocked. Two questions are kept apart: whether it fires **on its own**, and whether **Run** works. The reasons, in the order Hangar checks them:

| The line says | Fires on its own | **Run** |
|---|---|---|
| "Next run: tomorrow 08:30 (…)" or "It checks its source every 5 minutes." | yes | works |
| "It runs only when you press Run." (manual) | n/a | works |
| "Its definition does not load" | no | refused |
| "Everything is paused" (the app-wide pause) | no | works |
| a full disk | no | refused |
| "It is turned off (`enabled: false`)" | no | works |
| "It is held: a run showed signs of prompt injection" | no | refused |
| "You paused it" | no | works |
| a budget reached | no | refused |
| "Next run: …, but it will be blocked before it starts: <failing checks>" | yes, then blocked | blocked |
| "Run will be blocked before it starts: <failing checks>" (manual) | n/a | blocked |
| "Its event source has failed since …; Hangar keeps trying" | no events arrive | works |

A failing health check does not stop a schedule or an event from firing: the run is created, then blocked, and you get a required item. The line names the failing checks so you do not have to guess. A missed schedule tick is handled by `catch_up` ([Triggers](triggers.md)). See [Why it does (not) run](../definitions.md#why-it-does-not-run) and, for a hold, [Held runs](../use/held-runs.md).

## Next steps

- [Triggers](triggers.md): the event-source and schedule lines in the check.
- [Capabilities](capabilities.md): the program, folder and network checks.
- [Troubleshooting](../operate/troubleshooting.md): when a run starts and then fails.
- [Reference: automation.yaml](../definitions.md#automationyaml) (`health:`).
