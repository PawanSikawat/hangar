# Make your first automation

By the end of this page you will have made an automation two ways (from one sentence in the app, and by writing the file yourself), checked it, run it, read what it did and approved a draft. It is for someone who has installed Hangar and never written an automation. The by-hand version runs offline and costs nothing, so start there if you want to see the whole loop first.

You need Hangar installed ([Getting started](../getting-started.md#install)) and a home. If you have none yet:

```sh
hangar init --no-setup     # example files in ~/Hangar; --no-setup writes only the files
hangar serve --open        # the app, at http://127.0.0.1:7878
```

`hangar init` without `--no-setup` also finds your AI tools and offers starter automations: see [the two-minute first run](../getting-started.md#find-check-and-try-the-two-minute-first-run). The words used below (run, draft, policy) are explained in [How Hangar works](concepts.md).

## Way 1: from one sentence, in the app

This way uses your default AI tool to write the file, so it needs one installed, signed in and verified ([Choose an AI tool](choose-ai-tool.md)).

1. Open **Automations** and click **New…**.
2. Under **Describe the job**, write what you want in your own words, for example: *Every Monday at 9, summarise my open pull requests and write a note to myself.*
3. Click **Draft it**. If you are unsure what you want, click **Talk it through** instead: Hangar asks a few questions first. If you only have a message or a pull request as an example, switch to **From an example**: paste the message, or give a GitHub pull request or issue link, say what to do with every item like it, and click **Draft and try it**. Hangar drafts the file, tries it once on your example with nothing sent, and shows what it did before the file. **Not quite, try again** drafts again from your note; **Save paused** keeps it, with your example as its first eval.
4. Read the preview. It shows the exact `automation.yaml` Hangar will write. Under **Actions it may draft for**, tick only the actions you want it to propose (none are ticked by default).
5. Click **Save**. The automation is saved **paused**, so its first run is yours.

Whatever the AI tool answered, Hangar writes the file with its own safe defaults: nothing sent without your approval (`permissions: { default: never }` plus the actions you ticked at `approve`), connectors read-only, no programs, no network hosts, no folders to write, a 15-minute timeout and a $5 monthly budget. Anything more the tool asked for is listed for you to add yourself. The details are in [A new automation from a sentence](../definitions.md#a-new-automation-from-a-sentence).

**What it costs.** The draft step asks your AI tool, with no tools, to write the file: at most $0.10 on Claude Code; Codex and Antigravity report no cost, so a three-minute limit bounds them. A conversation ("Talk it through") has one limit for all its turns: $0.40 on Claude Code, 15 minutes on Codex and Antigravity. Nothing is written until you click Save.

## Way 2: by hand, offline and free

The file below runs a small script instead of an AI tool, so it costs nothing and needs nothing signed in. It does what a real automation does: reports a summary and proposes one draft.

Create two files in your home:

`~/Hangar/automations/hello-note/automation.yaml`

```yaml
name: Hello note
description: A first automation that runs offline, writes a short summary and drafts a note to yourself.
trigger: { type: manual }
executor: { type: command, command: [sh, ./run.sh] }
inputs:
  - { name: topic, description: What the note is about, default: my week }
permissions:
  default: never
  note-to-self: approve
lifecycle: single
```

`~/Hangar/automations/hello-note/run.sh`

```sh
#!/bin/sh
topic=$(sed -nE 's/.*"topic":"(([^"\\]|\\.)*)".*/\1/p' "$HANGAR_INPUTS_FILE")
cat > "$HANGAR_RUN_DIR/result.json" <<JSON
{
  "summary": "Thought about ${topic:-nothing} and drafted a note.",
  "outcome": "ok",
  "findings": [],
  "action_items": [],
  "drafts": [
    { "action": "note-to-self", "subject": "A note about ${topic:-nothing}", "body": "Remember to look at ${topic:-nothing} on Friday.", "rationale": "A first draft to approve." }
  ]
}
JSON
```

What each part does:

| Line | Meaning |
|---|---|
| `trigger: { type: manual }` | Starts only when you press Run. |
| `executor: { type: command, … }` | Runs `run.sh` in the automation's folder instead of an AI tool. The script gets its inputs in the file `$HANGAR_INPUTS_FILE` and reports by writing `result.json` into `$HANGAR_RUN_DIR`. |
| `inputs` | A value asked for on a manual run, with a default. |
| `permissions` | `default: never` refuses every action the automation does not name. `note-to-self: approve` lets it propose that action, and every such draft waits for you. `note-to-self` is one of the actions `hangar init` writes into `actions.yaml`. |
| `lifecycle: single` | Each run is its own piece of work and is done when it ends. |

> **Note:** a value containing a colon followed by a space must be quoted. `description: Runs offline: no AI` fails to load. `hangar check --fix` quotes it for you and prints the change.

### Check it

```sh
hangar check
```

```text
automation:hello-note — pass
  ✓ Definition: valid
  ✓ Drafts only for its own actions: only the actions its permissions name
  ✓ Lifecycle: each run is its own case
  ✓ Executor: sh: /bin/sh
```

`hangar check` validates every definition and runs every health check. A line starting with `✗` blocks runs and names its fix. If you mistype a key, it says so and often shows the fix.

### Run it

In the app, open **Automations**, click **Hello note**, and click **Run**. Hangar asks for the input `topic`; change it or accept the default, then click **Run**. (New files load within a scheduler tick; **Reload definitions** on Settings does it at once.)

Or from the terminal:

```sh
hangar run hello-note -i topic="the release"
```

```text
Run <run id> started: Hello note: the release
Status: succeeded (closed)

Thought about the release and drafted a note.
```

The run and its draft are recorded in the home like any other, so the app shows them. `hangar serve` will not start while a foreground run is still working, so let it finish first.

## Read the result

Open **Runs** in the app and click the run. From the top:

- **Overview**: the outcome, how many steps were done, the cost (here none), anything refused.
- **Summary**: what the run says it did.
- **Drafts**: the proposed note and its status, `pending`.
- **Transcript**: everything the run did, live while it runs.

Details of every card: [A day with the app](../use/daily-use.md#read-a-run).

## Approve a draft

1. Open the **Inbox**. Your draft is under **Waiting for me**.
2. Click it. You see its subject, the text (editable), the action it uses and why the automation proposed it.
3. Change a word if you like, then click **Copy & approve** (`a`). `note-to-self` is a manual action: approving copies the text to your clipboard and marks the draft **sent**. Nothing else is sent anywhere.

To see the other choice, click **Reject** (`r`), which asks for an optional reason. More in [Drafts and approvals](../use/drafts-and-approvals.md).

## Then use a real AI tool

To have an AI tool do the work, drop `executor:` and `run.sh`, add steps, and verify the tool once. This file also passes `hangar check`:

```yaml
name: Week plan
description: Turns a few words about your week into a short plan and drafts it as a note to yourself.
trigger: { type: manual }
inputs:
  - { name: focus, description: What the week is about, default: planning }
steps:
  - title: Write the plan
    instructions: >
      Write a plan for the week with at most five bullet points, based on the
      input "focus". Draft it as a note to myself.
permissions:
  default: never
  note-to-self: approve
lifecycle: single
timeout_secs: 600
budget: { monthly_usd: 2 }
executor: { type: claude, max_budget_usd: 1 }
```

Before its first run, the tool must pass a safety check once per installed version (`hangar verify claude`; about a cent, a few at most). Until it does, `hangar check` shows `✗ Claude Code … has not passed a safety check` for this automation, and Hangar starts no run on that tool.

**What a real run costs.** Claude Code reports a cost in dollars on the run page. `max_budget_usd: 1` stops the run past a dollar, and `budget.monthly_usd: 2` refuses new runs once this automation has spent two dollars in the month. Codex and Antigravity report tokens, not dollars, so for them `timeout_secs` is the limit. Lower the numbers once you have seen a run's cost. See [Budgets and the spend ledger](../definitions.md#budgets-and-the-spend-ledger).

## Next steps

- [Choose an AI tool](choose-ai-tool.md): install, sign in, verify and switch tools.
- [Drafts and approvals](../use/drafts-and-approvals.md): editing, rejecting and the three policies.
- [Writing definitions](../definitions.md): every field of `automation.yaml`.
- [Frequently asked questions](faq.md).
