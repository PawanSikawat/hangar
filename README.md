<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.svg">
  <img alt="Hangar: a local-first control plane for your agentic automations" src="docs/assets/banner-light.svg" width="100%">
</picture>

# Hangar

**Let AI agents do recurring work unattended, and still trust what they do.**

Hangar is a local-first control plane for agentic automations, running on your Mac. It schedules and follows runs of the AI tools you already use (Claude Code, Codex, Antigravity). It confines each run to exactly what its definition allows, holds every outward action for your decision, and gets better from how you decide.

Scheduled agents are now built into the coding tools themselves. Hangar is the layer around them for work that reads untrusted input and touches the outside world: mailing lists, pull requests, inboxes, shared docs.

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

## Principles

- **Local first.** Your definitions are plain files in a folder you own (`~/Hangar` by default); runtime records live in one SQLite file next to them. Nothing is uploaded anywhere. This repository holds only the app.
- **Permissions are hard, guidelines are soft.** Guidelines go into the agent's prompt. Anything that must never happen is a permission the AI tool enforces (Claude Code, Codex or Antigravity, each in its own sandbox): an automation can only use the tools, paths, hosts and connector levels it declares, and a tool that cannot enforce them does not get the run.
- **Nothing outward without a decision.** Agents never send or post. They propose drafts, and each automation's permissions decide whether a draft runs on its own (`auto`), waits for you (`approve`) or is refused (`never`). Every decision is in the audit log, with the exact text.
- **Few clicks.** Keyboard-first lists, editing in place, one-key status changes, quick capture from anywhere (`c`), and Claude triaging new action items for you.

## Concepts

| Concept | What it is | Where it lives |
|---|---|---|
| **Automation** | A trigger, steps, an executor, capabilities, linked skills, knowledge and guidelines, permissions, and rules for findings | `automations/<id>/automation.yaml` |
| **Trigger** | `manual`, `schedule` (cron) or `event` (a program that reports new events) | in the automation |
| **Skill** | How to do a task. Global skills are shared; local skills belong to one automation. Each is a Claude Code skill. | `skills/<id>/SKILL.md`, `automations/<id>/skills/<id>/SKILL.md` |
| **Knowledge** | Deep, changing context (a codebase, notes, a mailing list), read-only to agents, with freshness tracking | `knowledge/<id>/knowledge.yaml` |
| **Guideline** | How an automation must behave (tone, format, conventions) | `guidelines/<id>.md`, `automations/<id>/guidelines/<id>.md` |
| **Connector** | A service (GitHub, Gmail…) and the tools each access level grants (`read` < `draft` < `write` < `destructive`) | `connectors.yaml` |
| **Action** | An outward action an approved draft carries out: by hand (`manual`) or by a program (`command`) | `actions.yaml` |
| **Run** | One execution: its prompt, transcript, result, items and drafts | `state/hangar.db`, `runs/<id>/` |
| **Case** | A thread of related runs (one mailing-list thread, one PR); follow-up runs see what earlier runs did | `state/hangar.db` |
| **Action item** | Something to do: priority `required` / `recommended` / `optional`; owner `me` / `claude` / `automation` / `someone`; status `open` → `in_progress` / `blocked` → `done` / `dropped` | `state/hangar.db` |
| **Health check** | Derived from what an automation declares (executor, tools, paths, connectors, knowledge) plus extra checks; a failure blocks runs and comes with a fix | computed |

A run's **closure** follows from its items: it stays `open` while a required item is unresolved, becomes `closed_with_open_items` when only recommended items remain, and is `closed` otherwise. Failed and blocked runs get a required "investigate" item, so they never silently disappear.

## Install

Download a release binary (macOS on Apple silicon or Intel, Linux x86_64). Releases are attested, which GitHub does only for public repositories, so while this one is private there are none: build from source (below). Once public, with the [GitHub CLI](https://cli.github.com) installed:

```sh
gh release download -R pecsorabs/hangar -p install.sh && sh install.sh    # read it first; installs to ~/.local/bin
```

`install.sh` picks the binary for your machine, checks its SHA-256 and where it was built (the release's attestation must say this exact file came from this repository's release workflow, for that release's tag), and installs it (`HANGAR_VERSION=v0.2.0` for a specific release, `HANGAR_INSTALL_DIR` for another folder). The check needs the GitHub CLI installed (a version with `gh attestation verify --source-ref`), not signed in. Without the GitHub CLI `install.sh` refuses unless you set `HANGAR_ALLOW_UNVERIFIED=1`, which checks the SHA-256 only; with it, a failed check always refuses. From source: `cargo install --git https://github.com/pecsorabs/hangar hangar`, or `cargo build --release` in a clone. Runs need an AI tool signed in: [Claude Code](https://claude.com/claude-code) (`claude`), [Codex](https://github.com/openai/codex) (`codex`) or Antigravity (`agy`). Each must pass `hangar verify <tool>` (or Verify safety on the AI tools page) once per installed version before it runs anything. The demo below needs none of them.

## Try it: `hangar test`

```sh
hangar test        # a demo home with sample data, served at http://127.0.0.1:7879 and opened in your browser
```

It creates a demo home in a new temporary folder and plays a whole story through the real engine: mailing-list events become runs and cases, a reply becomes a follow-up, a `[MERGED]` mail closes a case, one run fails, one is blocked by a health check, one keeps running, drafts wait in the inbox and Claude triages a captured item. It is offline and free: the demo's `claude`, `codex` and `agy` are built-in fakes, and your real Hangar is untouched. Its Docs link check runs on Antigravity: start it from its page. Like a real Antigravity, the fake is refused while your own Antigravity settings allow commands outside its sandbox. `--dir` picks the folder, `--listen` the address, `--no-open` keeps the browser closed, and `--no-serve` seeds and exits.

## Quick start

```sh
hangar init            # example definitions in ~/Hangar (keeps existing files)
hangar check           # validate definitions and run every health check (--fix applies Hangar's own fixes)
hangar serve --open    # the app, at http://127.0.0.1:7878
```

The app answers only a browser you opened from the terminal: `hangar serve --open` signs it in, and `hangar open` signs in another browser or tab later (a one-time link, good for 30 seconds). Each browser keeps its session until it sits unused for 30 days; Settings → Sessions, or `hangar open --rotate`, signs every browser out.

The example `example-script` automation runs offline and shows the whole flow: a summary, action items and a draft in the inbox. `example-review` uses Claude to review a GitHub PR. `hangar-tour` runs on your default AI tool over your own home, read-only: it suggests tags and drafts a note to self, so a first run is safe and cheap.

Other commands:

```sh
hangar open [--print] [--rotate]        # open the running app signed in; print the link; sign every browser out
hangar run <automation> -i name=value   # run one automation in the foreground
hangar eval <automation> [--accept]     # run its evals (evals/*.yaml) on its real tool and judge them; nothing is acted on
hangar profile [set|unset|suggest]      # your named values (address, name, handles), used as {{profile.key}}
hangar docs [topic]                     # the format of automations, skills, knowledge, … for this version
hangar verify [tool]                    # what each AI tool enforces; with a tool, its safety check
hangar catalog [--json]                 # every definition with what it is for (to see what to reuse)
hangar skills install                   # Claude Code skills for writing definitions (into ~/.claude/skills)
HANGAR_HOME=/path/to/home hangar serve  # use another home
```

## Writing definitions with Claude

`hangar skills install` adds five Claude Code skills: `hangar-design`, `hangar-automation`, `hangar-skill`, `hangar-guideline` and `hangar-knowledge`. Describe a job you repeat ("every Monday I go through new issues, reply to the ones I own, and follow up when people answer") and `hangar-design` maps it onto Hangar, reuses what your home already has (from `hangar catalog`), asks about the parts people forget (replies, feedback, when it is done), and writes or edits the files. Ask for "a Hangar automation that …" and `hangar-automation` follows the procedure: pin down the job, grant the least it needs, write the files, validate with `hangar check`, and try one cheap run. The skills hold only procedure; every format detail comes from `hangar docs`, so they stay in step with your binary.

## Using the app

| Page | For |
|---|---|
| Overview | What needs you now: what waits on you, your items, runs needing attention |
| Inbox | Everything waiting on you: held automations, broken definitions, failing checks or alert channels, low disk (each with its fix), then suggestions and drafts. Edit a draft, then `a` approve or `r` reject |
| Action items | Tabs for mine / Claude / waiting / all open / resolved. `d` done, `s` next status, `1` `2` `3` priority, `x` drop (with a reason), `b` blocked, `t` re-triage, `e` edit, `o` open the source |
| Runs | Every run with its summary, findings, items, drafts, prompt and live transcript; retry or cancel |
| Automations | Everything one automation links and may do, why it does or does not run, its health, runs and active cases; `r` run, `h` check health. **New…** drafts one from a sentence: Hangar writes the file with safe defaults and saves it paused |
| Library | Tabs for Skills, Knowledge, Guidelines (who uses what; refresh knowledge), Actions (each automation's policy per action) and Connectors (what each access level grants) |
| Health | Every check, with its fix |
| Audit log | Every run, decision and change |

Everywhere: `⌘K` go to anything, `c` capture an action item, `j` / `k` move, `↵` open, `/` search, `?` shortcuts.

## Documentation

- [Writing definitions](docs/definitions.md): every field of every file, with examples.
- [Architecture](docs/architecture.md): crates, the run lifecycle, confinement, storage, the API.
- [Extending Hangar](docs/extending.md): new executors, event sources, actions, health checks and pages.
- [UI design rules](docs/design.md): the design system the web UI follows.
- [Releasing](docs/releasing.md): CI, cutting a release, installing.

## Status

Built and tested: definitions and validation, the scheduler (cron and event sources with cases and follow-ups), the Claude Code, Codex, Antigravity and command executors with per-tool confinement and a safety check, preflight health checks, the inbox and outward actions, action items with triage, knowledge refresh, the audit log, the web UI and the CLI.

Not built yet: export and import of automations, storage providers (Notion, Confluence), and a native macOS wrapper (menu bar, global capture hotkey).

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
pre-commit install                      # secret, private-key and personal-info checks
node scripts/ui-smoke.mjs --base http://127.0.0.1:7878 overview items runs   # JS errors + screenshots
cargo build --release && node scripts/ui-walk.mjs --out /tmp/walk            # every screen, driven like a person
node scripts/scenarios.mjs                                                    # end-to-end scenarios against throwaway homes
```

`scripts/ui-walk.mjs` starts `hangar test` and walks through every screen with clicks and keys. It checks that shortcuts act on the right item and that edits land in the definition files, fails on any JavaScript error, and saves each screen in both themes (and 1000 px wide), named like the mockups on the `designs` branch. `scripts/scenarios.mjs` drives the release binary end to end against throwaway homes: the command line, definition checks, the server guard, the approver, runs, events and cases, draft policies, Inbox delivery, a run on each AI tool and a crash during the undo window; with `HANGAR_SCENARIO_MAIL` set to your own address it also sends one real email through Claude Code and Gmail. CI runs all of the above on every push; tagging `vX.Y.Z` publishes a release ([docs/releasing.md](docs/releasing.md)). Working rules for contributors and agents are in [CLAUDE.md](CLAUDE.md).

In debug builds the UI is served from `crates/server/ui/` on every request: edit, refresh, no rebuild.
