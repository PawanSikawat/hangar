# Choose an AI tool

Hangar does not think for itself: every run is a session of an AI tool on your computer. This page shows how to install and sign in one of the three Hangar supports (Claude Code, Codex, Antigravity), check it with `hangar verify`, set the default, and give one automation a different tool. It is for anyone setting Hangar up or wondering which tool a given feature needs.

## The three tools

| | Claude Code | Codex | Antigravity |
|---|---|---|---|
| Program Hangar looks for | `claude` | `codex` | `agy` |
| Install (as the app suggests) | `npm install -g @anthropic-ai/claude-code` | `brew install codex` on a Mac, `npm install -g @openai/codex` elsewhere | `curl -fsSL https://antigravity.google/install.sh \| sh` |
| Sign in, once, in a terminal | `claude auth login` | `codex login` | `agy` |
| What a run's cost shows as | dollars | tokens | tokens |
| What bounds a run | `max_budget_usd`, `timeout_secs` | `timeout_secs` | `timeout_secs` |

Any one is enough. You can install all three and choose per automation. If a program is not on your `PATH`, set `agents.<tool>.binary` in `hangar.yaml` (reference: [hangar.yaml](../definitions.md#hangaryaml)).

## See what you have

Open **AI tools** in the app (App group). Each tool has a card with a status:

| Status | Meaning |
|---|---|
| ready | Installed, signed in, and its installed version passed Verify safety. |
| not verified | Installed and signed in, but this version has not passed Verify safety on this machine yet. |
| blocked | Verify safety failed, or something Hangar refuses to run with (the card says what). |
| not installed | Hangar did not find the program. The card shows the install command; press **Check again** afterwards. |
| not signed in | Sign in with the command above, then press **Check again**. |

The card also shows the binary and version, the account, which automations use the tool, its default model and effort, and when it was last verified.

From the terminal, `hangar verify` with no argument lists the same thing and runs nothing:

```sh
hangar verify
```

```text
Claude Code (default): unverified · version x.y.z
  Claude Code has not passed a safety check for this version
  ✓ Only listed programs run: permission rules (Bash)
  ✓ Budget cap: --max-budget-usd, cost in dollars
  …
```

Each line says what the tool enforces and whether Hangar has verified it on this machine yet.

## Verify the tool

Hangar starts a run only on a tool whose installed version passed **Verify safety**. It is one short run in a scratch folder (`state/verify/<tool>/`) that tries real things: a write outside the run, a write into a read-only folder, a listed network host and an unlisted one, reading a protected file, and the environment the tool gets. Hangar judges the result from the files itself.

```sh
hangar verify claude        # or codex, or antigravity
```

It uses your own login and costs about a cent (a few cents at most; the AI tools page says "a minute or two"). It is needed once per installed version. When a tool's version changes, Hangar runs it by itself in the background and holds runs that need the tool until it passes ("waiting for Verify safety" on the run); `agents.<tool>.auto_verify: false` in `hangar.yaml` turns that off for a tool, and then only your own **Verify safety** button runs it.

> **Note:** until a tool passes, `hangar check` and the Health page show a failing row for every automation that uses it. That is expected on a fresh install, not a broken definition.

## Pick the default tool

The default tool is the one an automation uses when it has no `executor:`. It also does the thinking for Hangar's own small jobs: drafting a new automation from a sentence, triaging captured items and writing descriptions.

- In the app: on the AI tools page, press **Make default** on a tool's card. Hangar saves it to `hangar.yaml`.
- By hand, in `hangar.yaml`:

```yaml
default_agent: codex          # claude | codex | antigravity
agents:                       # per tool, all optional
  claude: { model: sonnet, effort: medium }
  codex: { effort: medium }
```

The model and effort selects on each card write the same `agents:` entries. Leave them out and the tool's own default applies.

## Give one automation a different tool

Put `executor:` in its `automation.yaml`:

```yaml
name: Codex example
description: The same job on Codex instead of the default tool.
trigger: { type: manual }
executor: { type: codex }
steps:
  - title: Do it
    instructions: Write a one-line greeting and draft it as a note to myself.
permissions: { default: never, note-to-self: approve }
lifecycle: single
```

`type` is `claude`, `codex` or `antigravity` (or `command`, for a script that runs no AI tool: see [Make your first automation](first-automation.md)). `model` and `effort` (`low`, `medium`, `high`, `xhigh` or `max`) are optional.

Two ways to change a tool without editing the file:

- **Run with…** on an automation's page runs it once on another tool and model. The run page records which tool ran it.
- The **AI tool** card on the automation's page switches its tool by rewriting only the `executor:` entry. Hangar refuses if the entry has a `max_budget_usd` and the new tool is not Claude Code, because only Claude Code enforces a dollar cap. It never deletes a limit you wrote.

## What works with which tool

Hangar confines each run with the tool's own controls, built from the same capabilities. A run never starts with less confinement than its automation asks for, so an automation that needs something one tool cannot enforce runs only on the tools that can.

| Feature | Claude Code | Codex | Antigravity |
|---|---|---|---|
| Write folders and network hosts limited to what the automation lists | yes | yes | yes |
| Only listed programs may run | yes | no: any program runs inside the sandbox | no: any program runs inside the sandbox |
| Connectors (`capabilities.connectors`) | yes | no | no |
| Tools Hangar runs for the automation (`run_by: hangar`) | yes | yes | no |
| Dollar cap per run (`max_budget_usd`) | yes | no | no |
| Retried by Hangar after a rate limit or outage | yes | no | no |

Reading the table:

- An automation with connectors or with a program list such as `{ name: git, allow: [log, diff] }` runs only on Claude Code. One with tools Hangar runs works on Claude Code or Codex. Naming another tool for it is a definition problem, and **Run with…** refuses it.
- Codex and Antigravity report usage as tokens, so their spend never moves a dollar budget; their runs are bounded by `timeout_secs`. See [Budgets and the spend ledger](../definitions.md#budgets-and-the-spend-ledger).
- A `page` action (a draft that writes a Notion page) is carried out through your Claude account's connector, so it needs Claude Code installed whichever tool is your default.
- For Antigravity, Hangar refuses to run it while your own Antigravity settings hold any allow rule; the AI tools page says so when that is the case.

The full comparison, with each tool's controls, is in [AI tools](../definitions.md#ai-tools).

## Next steps

- [Make your first automation](first-automation.md).
- [Frequently asked questions](faq.md): cost and privacy questions that depend on the tool.
- [AI tools reference](../definitions.md#ai-tools): the controls each tool uses and the checks Verify safety runs.
- [Getting started](../getting-started.md): install and the first-run page.
