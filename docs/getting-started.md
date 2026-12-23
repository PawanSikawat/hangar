# Getting started

Installing Hangar, trying it offline, starting your own home, the command line, and writing definitions with your AI tool. What Hangar is: the [README](../README.md).

## Install

One command installs the release binary for your Mac (Apple silicon or Intel) or Linux (x86_64 or ARM64, such as a Raspberry Pi 4 or 5 on a 64-bit system) into `~/.local/bin`:

```sh
curl -fsSL https://github.com/PawanSikawat/hangar/releases/latest/download/install.sh | sh
```

To read the script first: `curl -fsSLO https://github.com/PawanSikawat/hangar/releases/latest/download/install.sh`, then `sh install.sh`. It needs the [GitHub CLI](https://cli.github.com) installed (not signed in) to check the binary's attestation.

`install.sh` picks the binary for your machine, checks its SHA-256 and where it was built (the release's attestation must say this exact file came from this repository's release workflow, for that release's tag), and installs it (`HANGAR_VERSION=v0.2.0` for a specific release, `HANGAR_INSTALL_DIR` for another folder). The check needs the GitHub CLI installed (a version with `gh attestation verify --source-ref`), not signed in. Without the GitHub CLI `install.sh` refuses unless you set `HANGAR_ALLOW_UNVERIFIED=1`, which checks the SHA-256 only; with it, a failed check always refuses.

32-bit ARM (`armv7`, `armhf`) has no release binary: `install.sh` says so and points here. An AI tool that has no Linux ARM64 build shows on the AI tools page as not installed, with the reason, not as a failure; Verify safety runs on ARM like anywhere else, so a tool whose sandbox does not hold there is blocked.

From source: `cargo install --git https://github.com/PawanSikawat/hangar hangar`, or `cargo build --release` in a clone.

Runs need an AI tool signed in: [Claude Code](https://claude.com/claude-code) (`claude`), [Codex](https://github.com/openai/codex) (`codex`) or Antigravity (`agy`). Each must pass `hangar verify <tool>` (or Verify safety on the AI tools page) once per installed version before it runs anything. The demo below needs none of them.

Alerts (a draft waiting, a failed run) show as desktop notifications on macOS and on a Linux desktop (any notification service on the session D-Bus: GNOME, KDE and others). On a Linux server, over SSH or anywhere without a desktop session there are none, and Health says so; route alerts to Slack, Telegram or another chat on the Alerts page instead. On Linux a notification can also carry Approve, Reject and Open (Alerts → Approve from notifications).

## Try it: `hangar test`

```sh
hangar test        # a demo home with sample data, served at http://127.0.0.1:7879 and opened in your browser
```

It creates a demo home in a new temporary folder and plays a whole story through the real engine: mailing-list events become runs and cases, a reply becomes a follow-up, a `[MERGED]` mail closes a case, one run fails, one is blocked by a health check, one keeps running, drafts wait in the inbox and Claude triages a captured item. It is offline and free: the demo's `claude`, `codex` and `agy` are built-in fakes, and your real Hangar is untouched. Its Docs link check runs on Antigravity: start it from its page. Like a real Antigravity, the fake is refused while your own Antigravity settings allow commands outside its sandbox. `--dir` picks the folder, `--listen` the address, `--no-open` keeps the browser closed, and `--no-serve` seeds and exits.

## Your own home

```sh
hangar init            # example definitions in ~/Hangar (keeps existing files), then find, check and try (below)
hangar check           # validate definitions and run every health check (--fix applies Hangar's own fixes)
hangar serve --open    # the app, at http://127.0.0.1:7878
```

The app answers only a browser you opened from the terminal: `hangar serve --open` signs it in, and `hangar open` signs in another browser or tab later (a one-time link, good for 30 seconds). Each browser keeps its session until it sits unused for 30 days; Settings → Sessions, or `hangar open --rotate`, signs every browser out.

The example `example-script` automation runs offline and shows the whole flow: a summary, action items and a draft in the inbox. `example-review` has your default AI tool review a GitHub PR. `hangar-tour` runs on your default AI tool over your own home, read-only: it suggests tags and drafts a note to self, so a first run is safe and cheap.

### Find, check and try: the two-minute first run

In a terminal, `hangar init` goes on from the files (`hangar init --yes` also when there is no terminal, `--no-setup` to write only the files). The app's first-run page (`#/start`, offered on the first visit to a home that has never run anything, and again for a setup left half-done) does the same:

1. **Find.** It looks at which of Claude Code, Codex and Antigravity are installed and signed in, whether the GitHub CLI is signed in (`gh auth status`; only its exit status is read, and no token is ever stored), and which connectors of your Claude account (`claude mcp list`) your home defines. It shows what it found and proposes the default tool and up to three starters that fit. Finding changes nothing: no file, no setting.
2. **Confirm once.** This is the only step that writes. Hangar first runs Verify safety on the chosen tool, and only if it passes writes the default tool (when it changes) and the starters, each paused, read-only, capped at $5 a month and drafting only a note to yourself. A tool that fails its check (or does not run it) is passed over with the reason and the next one is offered; with no usable tool the offline demo (`hangar test`) is offered.
3. **Try.** Each starter is tried once, one at a time, on your real data as a shadow run: the same private copy and eval run as New… from an example, so nothing it drafts is saved and nothing is sent. Its first draft is shown.
4. **Switch on.** A starter stays paused until you switch it on (the button, or the question in the terminal; `--yes` never switches anything on).

The starters are `first-pr-digest`, `first-review-queue` and `first-issue-digest` (they need `gh`), and `first-mail-digest` (needs the Gmail connector in your Claude account, so Claude Code). Setup's progress is kept in Hangar's state, so a restart offers it again from the step where it stopped. `hangar check` validates the starters like any definition.

What to do in the app: [Using the app](using-the-app.md).

## Commands

```sh
hangar open [--print] [--rotate]        # open the running app signed in; print the link; sign every browser out
hangar run <automation> -i name=value   # run one automation in the foreground
hangar eval <automation> [--accept]     # run its evals (evals/*.yaml) on its real tool and judge them; nothing is acted on
hangar profile [set|unset|suggest]      # your named values (address, name, handles), used as {{profile.key}}
hangar friction export --csv|--json [--out FILE]  # the friction log (time, clicks, waits; never text) as a local file
hangar docs [topic]                     # the format of automations, skills, knowledge, … for this version
hangar verify [tool]                    # what each AI tool enforces; with a tool, its safety check
hangar catalog [--json]                 # every definition with what it is for (to see what to reuse)
hangar skills install                   # agent skills for writing definitions, for every AI tool
HANGAR_HOME=/path/to/home hangar serve  # use another home
```

## Writing definitions with your AI tool

`hangar skills install` adds five agent skills, which Claude Code, Codex and Antigravity all load: `hangar-design`, `hangar-automation`, `hangar-skill`, `hangar-guideline` and `hangar-knowledge`.

- Describe a job you repeat ("every Monday I go through new issues, reply to the ones I own, and follow up when people answer") and `hangar-design` maps it onto Hangar, reuses what your home already has (from `hangar catalog`), asks about the parts people forget (replies, feedback, when it is done), and writes or edits the files.
- Ask for "a Hangar automation that …" and `hangar-automation` follows the procedure: pin down the job, grant the least it needs, write the files, validate with `hangar check`, and try one cheap run.

The skills hold only procedure; every format detail comes from `hangar docs`, so they stay in step with your binary. Writing them by hand: [Writing definitions](definitions.md).
