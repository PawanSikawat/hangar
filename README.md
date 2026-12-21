<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.svg">
  <img alt="Hangar: a local-first control plane for your agentic automations" src="docs/assets/banner-light.svg" width="100%">
</picture>

# Hangar

**Let AI agents do recurring work unattended, and still trust what they do.**

Hangar is a local-first control plane for agentic automations, running on your Mac. It schedules and follows runs of the AI tools you already use (Claude Code, Codex, Antigravity). It confines each run to exactly what its definition allows, holds every outward action for your decision, and gets better from how you decide.

Scheduled agents are now built into the coding tools themselves. Hangar is the layer around them for work that reads untrusted input and touches the outside world: mailing lists, pull requests, inboxes, shared docs.

## A new automation in one sentence

Open **Automations**, click **New…** and say what you want done, in your own words:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/new-automation-dark.png">
  <img alt="The New automation dialog with the sentence: Every Monday at 9, summarise my open pull requests and post a team note." src="docs/assets/screens/new-automation-light.png" width="100%">
</picture>

Your AI tool drafts the automation and you see the exact file Hangar will write. Hangar, not the AI tool, decides what it may do. Every new automation starts safe: nothing sent without your approval, read-only connectors, no programs, hosts or write access, at most 15 minutes a run and $5 a month, and paused. Anything more it would need is listed for you to add yourself.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/new-automation-drafted-dark.png">
  <img alt="The drafted automation.yaml: a Monday 9:00 schedule, two steps, read-only GitHub access, nothing sent without approval." src="docs/assets/screens/new-automation-drafted-light.png" width="100%">
</picture>

Click **Save**, then **Run** (or resume it to run on its schedule). What it wants to send waits in your **Inbox**: read it, edit it, press `a` to send or `r` to reject. When a run looks like it was steered by what it read, Hangar holds its drafts and says why.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/inbox-draft-dark.png">
  <img alt="A reply waiting in the Inbox with Send, Reject and Create draft buttons, flagged because the run tripped a prompt-injection check." src="docs/assets/screens/inbox-draft-light.png" width="100%">
</picture>

Prefer your terminal? `hangar skills install` adds agent skills, for Claude Code, Codex and Antigravity alike, that design an automation with you from a description of the job ([Getting started](docs/getting-started.md#writing-definitions-with-your-ai-tool)).

## What it does

- **Confinement it checks rather than assumes.**
  - Each run gets only the programs, folders, hosts and connector levels its definition declares, enforced by the AI tool's own sandbox.
  - Before a tool version runs anything, *Verify safety* probes that sandbox for real: a write outside the run, a secret folder, an unlisted host, Hangar's own API on loopback. Hangar judges the result itself, not by what the tool reports.
- **Nothing leaves without you.**
  - Agents never send or post; they propose drafts.
  - Each action has a policy (`auto`, `approve`, `never`) and an optional contract that Hangar checks on every draft.
  - A gate lets the outward tool fire once, with exactly the text you approved.
  - Credentials stay out of runs: commands that need your login run inside Hangar, typed and read-only.
- **Built for untrusted input.** Tripwires judge what a run *did*, not what it said. When one trips, Hangar holds the automation and keeps its drafts waiting for you.
- **Improves from your decisions, with you in charge.**
  - Hangar learns rules from how you edit and reject drafts, checks them against your evals before you accept, measures them afterwards, and flags one that made things worse.
  - It suggests slower schedules, cheaper models, tighter contracts and narrower grants. Each is a one-line change you see first, with its history kept.
  - You can let it apply low-risk wording on its own, only when every eval passes.
- **Repairs what it safely can.**
  - A run that hit its own limit gets a one-click raise, and a definition that does not load gets *Fix…*.
  - An event source that keeps failing is reported once, and its open problem closes when it recovers.
  - A full disk, a killed process and two edits racing each other are all handled and tested.
- **Work that carries on.** Cases follow a thread across replies, and each follow-up run sees what earlier runs did. Action items have owners, deadlines and reminders.
- **Knowledge that stays current.**
  - Repositories, folders, web pages, Google Docs and Confluence are indexed incrementally.
  - Runs look things up instead of reading whole folders.
  - Answers carry their source and version.
- **Yours, in plain files.** Definitions are files in a folder you own (keep it in git). Runs, costs and decisions stay on your machine, in a hash-chained audit log. Each automation's page shows what it is made of and everything that changed it.

```text
trigger ──► run ──► AI tool (confined) ──► result
(schedule,                                      ├─ summary and findings
 event,                                         ├─ action items ──► Action items (yours, Claude's, waiting on others)
 by hand)                                       └─ drafts ────────► Inbox ──► approve / reject ──► outward action
```

## Components

What a Hangar home is made of. Every field of every file: [Writing definitions](docs/definitions.md).

| Component | What it is | Where it lives |
|---|---|---|
| **Automation** | A trigger, steps, an executor, capabilities, linked skills, knowledge and guidelines, permissions, and rules for findings | `automations/<id>/automation.yaml` |
| **Trigger** | `manual`, `schedule` (cron) or `event` (a program that reports new events) | in the automation |
| **Skill** | How to do a task. Global skills are shared; local skills belong to one automation. Each is an agent skill: a folder with a `SKILL.md`, the format Claude Code, Codex and Antigravity share. | `skills/<id>/SKILL.md`, `automations/<id>/skills/<id>/SKILL.md` |
| **Knowledge** | Deep, changing context (a codebase, notes, a mailing list), read-only to agents, with freshness tracking | `knowledge/<id>/knowledge.yaml` |
| **Guideline** | How an automation must behave (tone, format, conventions) | `guidelines/<id>.md`, `automations/<id>/guidelines/<id>.md` |
| **Connector** | A service (GitHub, Gmail…) and the tools each access level grants (`read` < `draft` < `write` < `destructive`) | `connectors.yaml` |
| **Action** | An outward action an approved draft carries out: by hand (`manual`) or by a program (`command`) | `actions.yaml` |
| **Run** | One execution: its prompt, transcript, result, items and drafts | `state/hangar.db`, `runs/<id>/` |
| **Case** | A thread of related runs (one mailing-list thread, one PR); follow-up runs see what earlier runs did | `state/hangar.db` |
| **Action item** | Something to do: priority `required` / `recommended` / `optional`; owner `me` / `claude` / `automation` / `someone`; status `open` → `in_progress` / `blocked` → `done` / `dropped` | `state/hangar.db` |
| **Health check** | Derived from what an automation declares (executor, tools, paths, connectors, knowledge) plus extra checks; a failure blocks runs and comes with a fix | computed |

## Get started

```sh
curl -fsSL https://github.com/pecsorabs/hangar/releases/latest/download/install.sh | sh   # needs the GitHub CLI (gh) to verify the build
hangar test            # an offline demo with sample data, opened in your browser
hangar init            # example definitions in ~/Hangar
hangar serve --open    # the app, at http://127.0.0.1:7878
```

Runs need an AI tool signed in (Claude Code, Codex or Antigravity) that has passed Hangar's safety check; the demo needs none. Installing from source, what the demo shows, signing in, and every command: [Getting started](docs/getting-started.md).

## Documentation

| File | For |
|---|---|
| [Getting started](docs/getting-started.md) | Installing, the offline demo, your own home, every command, writing definitions with your AI tool |
| [Using the app](docs/using-the-app.md) | The pages of the web app, their keys, and when a run counts as closed |
| [Writing definitions](docs/definitions.md) | Every field of every file (automations, skills, knowledge, guidelines, connectors, actions), with examples |
| [Principles](docs/principles.md) | The rules Hangar is built on |
| [Architecture](docs/architecture.md) | Crates, the run lifecycle, confinement, storage, the API |
| [Extending Hangar](docs/extending.md) | New executors, event sources, actions, health checks and pages |
| [UI design rules](docs/design.md) | The design system the web UI follows |
| [Roadmap](docs/roadmap.md) | What comes next, and why |
| [Releasing](docs/releasing.md) | CI, cutting a release, checking one |
| [Contributing](CONTRIBUTING.md) | Building and testing Hangar, and the working rules |
| [Security](SECURITY.md) | How to report a security hole |

## Status

Built and tested: definitions and validation, the scheduler (cron and event sources with cases and follow-ups), the Claude Code, Codex, Antigravity and command executors with per-tool confinement and a safety check, preflight health checks, the inbox and outward actions, action items with triage, knowledge refresh, the audit log, the web UI and the CLI.

Not built yet: export and import of automations, storage providers (Notion, Confluence), and a native macOS wrapper (menu bar, global capture hotkey). Plans: [Roadmap](docs/roadmap.md).

## License

[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)

Hangar is licensed under the [MIT + No Claude License (`MITNC-1.0`)](LICENSE), from [the-shop/mitnc](https://github.com/the-shop/mitnc): MIT terms for everyone except Anthropic, PBC, its affiliates and the systems it operates, to which no rights are granted. You remain free to use Hangar with any AI tool you choose, Claude Code included (section 2(c)). `MITNC-1.0` is source-available, not an OSI open-source license, so GitHub shows it as "Other".

Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion in Hangar is licensed as above, without any additional terms or conditions.
