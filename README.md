<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.svg">
  <img alt="Hangar: a local-first control plane for your agentic automations" src="docs/assets/banner-light.svg" width="100%">
</picture>

# Hangar

**Let AI agents do recurring work unattended, and still trust what they do.**

Hangar is a local-first control plane for agentic automations, running on your Mac or Linux machine. It schedules and follows runs of the AI tools you already use (Claude Code, Codex, Antigravity). It confines each run to exactly what its definition allows, holds every outward action for your decision, and gets better from how you decide.

Scheduled agents are now built into the coding tools themselves. Hangar is the layer around them for work that reads untrusted input and touches the outside world: mailing lists, pull requests, inboxes, shared docs.

## A new automation in one sentence

Open **Automations**, click **New…** and say what you want done, in your own words:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/new-automation-dark.png">
  <img alt="The New automation dialog with the sentence: Every Monday at 9, summarise my open pull requests and post a team note." src="docs/assets/screens/new-automation-light.png" width="100%">
</picture>

Your AI tool drafts the automation; Hangar, not the AI tool, decides what it may do, and every new automation starts paused, read-only and with nothing sent without your approval. What it wants to send waits in your **Inbox**: read it, edit it, press `a` to send or `r` to reject.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/inbox-draft-dark.png">
  <img alt="A reply waiting in the Inbox with Send, Reject and Create draft buttons, flagged because the run tripped a prompt-injection check." src="docs/assets/screens/inbox-draft-light.png" width="100%">
</picture>

## What it does

- **Confinement it checks rather than assumes:** each run gets only the programs, folders, hosts and connector levels its definition declares, and *Verify safety* probes each tool's sandbox for real before it runs anything.
- **Nothing leaves without you:** agents propose drafts; each action has a policy and an optional contract, and an approved draft goes out once, with exactly the text you approved.
- **Built for untrusted input:** tripwires judge what a run *did*, not what it said, and hold the automation when one trips.
- **Improves from your decisions:** rules learned from your edits and rejections, checked against your evals, applied only when you accept them.
- **Repairs what it safely can:** one-click raises, *Fix…* for a definition that does not load, and failures reported once.
- **Work that carries on:** cases follow a thread across replies, and action items have owners, deadlines and reminders.
- **Knowledge that stays current:** repositories, folders, web pages, Google Docs and Confluence, indexed incrementally and looked up with their source.
- **Yours, in plain files:** definitions in a folder you own ([every field](docs/definitions.md)); runs, costs and decisions stay on your machine, in a hash-chained audit log.

```text
trigger ──► run ──► AI tool (confined) ──► result
(schedule,                                      ├─ summary and findings
 event,                                         ├─ action items ──► Action items (yours, your agent's, waiting on others)
 by hand)                                       └─ drafts ────────► Inbox ──► approve / reject ──► outward action
```

## Get started

```sh
curl -fsSL https://github.com/PawanSikawat/hangar/releases/latest/download/install.sh | sh   # needs the GitHub CLI (gh) to verify the build
hangar test            # an offline demo with sample data, opened in your browser
hangar init            # example definitions in ~/Hangar
hangar serve --open    # the app, at http://127.0.0.1:7878
```

Runs need a signed-in AI tool (Claude Code, Codex or Antigravity); the demo needs none. More in [Getting started](docs/getting-started.md), [Using the app](docs/using-the-app.md), [Writing definitions](docs/definitions.md) and [Architecture](docs/architecture.md).

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
