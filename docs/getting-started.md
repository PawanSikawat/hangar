# Getting started

Installing Hangar, trying it offline, starting your own home, the command line, and writing definitions with your AI tool. What Hangar is: the [README](../README.md).

## Install

One command installs the release binary for your Mac (Apple silicon or Intel) or Linux (x86_64, and ARM64 from v0.1.2 on) into `~/.local/bin`. The Linux builds need glibc 2.35 or newer (Ubuntu 22.04, Debian 12 and later; not Alpine/musl): the installer checks this before it downloads anything and, on an older system, points to the source install. Linux ARM64 (such as a Raspberry Pi 4 or 5 on a 64-bit system) has a release build from v0.1.2 on; v0.1.1 and earlier have none, so for those versions use the source install below:

```sh
curl -fsSL https://github.com/hangar-ops/hangar/releases/latest/download/install.sh | sh
```

To read the script first: `curl -fsSLO https://github.com/hangar-ops/hangar/releases/latest/download/install.sh`, then `sh install.sh`. It needs the [GitHub CLI](https://cli.github.com) installed (not signed in) to check the binary's attestation.

`install.sh` picks the binary for your machine, checks its SHA-256 and where it was built (the release's attestation must say this exact file came from this repository's release workflow, for that release's tag; releases up to v0.1.2 were signed under the repository's earlier names and are also pinned by checksum), and installs it (`HANGAR_VERSION=v0.2.0` for a specific release, `HANGAR_INSTALL_DIR` for another folder; a relative one means the folder you run it from). The check needs the GitHub CLI installed (a version with `gh attestation verify --source-ref`), not signed in. Without the GitHub CLI `install.sh` refuses unless you set `HANGAR_ALLOW_UNVERIFIED=1`, which checks the SHA-256 only; with it, a failed check always refuses.

32-bit ARM (`armv7`, `armhf`) has no release binary: `install.sh` says so and points here. An AI tool that has no Linux ARM64 build shows on the AI tools page as not installed, with the reason, not as a failure; Verify safety runs on ARM like anywhere else, so a tool whose sandbox does not hold there is blocked.

Hangar looks for processes a run left running by reading `/proc` on Linux and by the `ps` and `lsof` programs on macOS, and stops a run's processes itself, so a minimal Linux image needs no `procps`, `lsof` or `kill` package. Where it cannot look (no readable `/proc` and no `ps` or `lsof`), Health shows a failing row that names the packages (`apt install procps lsof`).

From source (Rust 1.89 or newer; CI builds with exactly 1.89): `cargo install --git https://github.com/hangar-ops/hangar hangar`, or `cargo build --release` in a clone.

Runs need an AI tool signed in: [Claude Code](https://claude.com/claude-code) (`claude`), [Codex](https://github.com/openai/codex) (`codex`) or Antigravity (`agy`). Each must pass `hangar verify <tool>` (or Verify safety on the AI tools page) once per installed version before it runs anything. The demo below needs none of them. A knowledge pack that pulls a git clone needs git 2.32 or newer, the first that lets Hangar keep your global git settings away from the clone.

Alerts (a draft waiting, a failed run) show as desktop notifications on macOS and on a Linux desktop (any notification service on the session D-Bus: GNOME, KDE and others). On a Linux server, over SSH or anywhere without a desktop session there are none, and Health says so; route alerts to Slack, Telegram or another chat on the Alerts page instead. On Linux a notification can also carry Approve, Reject and Open (Alerts → Approve from notifications).

## Windows (WSL2)

**Not yet checked on a real Windows machine.** Hangar's WSL2 support is built and tested with WSL simulated on macOS and Linux (detection, the browser opener's arguments, the denied Windows folders, the Health text and the Verify safety line). Nobody has yet run it on Windows, so none of the steps below is a record of a run: they are what to try, and the first person to try them is asked to say what happened (open an issue and pick "Windows (WSL2)" as the platform). The open questions are in [the roadmap](roadmap.md) under #81.

Hangar, your AI tools and their sandboxes all run inside a WSL2 Linux distribution; you use the app from the Windows browser. **WSL1 is not supported**: it has no Linux kernel, so no Linux sandbox, and Verify safety fails there and says so. In Windows, `wsl -l -v` shows each distribution's version; `wsl --set-version <distribution> 2` converts one.

Steps to try, inside the distribution:

1. **Install** with the same `install.sh` as on Linux (above). Keep the Hangar home in the Linux file system (the default, `~/Hangar`), not under `/mnt/c`: Windows drives do not keep the owner-only file permissions Hangar's private files rely on.
2. **Sign in your AI tools inside the distribution** (`claude`, `codex` or `agy` installed and signed in there, not the Windows ones), then `hangar verify <tool>` for each. On WSL it has one more line, "A run cannot start a Windows program": the check's shell tries to start `cmd.exe` from a Windows drive, and a copy of it in the run's own folder. It passes when WSL's interop is off (nothing can be started, and the line says so), or when the tool's sandbox refuses both and Hangar itself could start the same programs; anything else fails the tool and blocks it until you verify it again. With interop on and no Windows drive with a `cmd.exe` mounted, Hangar has nothing to try: the line is a warning (the tool stays usable) that says how to clear it, by turning interop off or mounting the drive that holds `Windows\System32\cmd.exe`. If it fails, please tell us which tool and what the line said: the per-tool facts are what the roadmap still lacks.
3. **Start Hangar and open it**: `hangar serve --open`, or `hangar open` when it is already running. The sign-in page is handed to the Windows default browser by `wslview` (from the `wslu` package, `sudo apt install wslu` on Ubuntu) or, when that fails, by `explorer.exe`. Either gets only the path of a private page that forwards to the sign-in link; the link itself is on no command line, Linux or Windows. The page is removed after 30 seconds. After `explorer.exe`, which cannot say whether a browser opened, Hangar tells you to run `hangar open --print` and paste the link into the Windows browser if none did; it says the same when nothing could be started.
4. **If the browser cannot connect** to `http://127.0.0.1:7878`: first `curl http://127.0.0.1:7878/api/meta` inside the distribution (Hangar must be running). WSL2 is meant to forward `localhost` from Windows to the distribution; in its default NAT networking mode that forwarding can be turned off in `%UserProfile%\.wslconfig`, and in the mirrored mode (`networkingMode=mirrored`) Windows and the distribution share `127.0.0.1`. Hangar listens on loopback only, which is what both need. Neither mode has been tried with Hangar yet.
5. **Alerts**: WSL has no desktop session bus, so there are no desktop notifications, and Health says so ("WSL has no desktop session bus…"). Route alerts to Slack, Telegram or another chat on the Alerts page. The desktop target is still called "This computer".

**What a run cannot reach of Windows.** WSL lets Linux programs start Windows programs and read the Windows drives under `/mnt/c` (and other letters). Hangar denies every run the secret folders of every Windows user profile on the mounted drives (found from the mount table and `/mnt/<letter>`; a Windows partition mounted on any Linux gets the same denials; `/mnt/<letter>/Users/<name>/`): browser profiles, Windows credential stores, password-manager, chat and editor data and everything in `AppData/Local/Packages`, `NTUSER.DAT`, and the credential dotfiles (`.ssh`, `.aws`, `.npmrc` and the others of the built-in list). The same rule as everywhere lifts one only when the automation names it exactly in `capabilities.secrets`. Health's "Windows folders" row says how many profiles are covered, warns when no Windows drive was found or the drives hold no user profile, and names a `Users` folder it could not list (denied whole). **These denials are best effort until they are checked per AI tool on a real machine**: the Windows drives ignore letter case, which a deny rule may not, so a differently-cased spelling of a path may get past one. Whether each tool's sandbox also stops a run from starting Windows programs is what Verify safety's new line finds out for your tool.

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

The home is plain files you can keep in git: `hangar init` writes a `.gitignore` that leaves out `state/`, `runs/`, `live/` and `exports/`, which hold the database, alert tokens and run records.

The example `example-script` automation runs offline and shows the whole flow: a summary, action items and a draft in the inbox. `example-review` has your default AI tool review a GitHub PR. `hangar-tour` runs on your default AI tool over your own home, read-only: it suggests tags and drafts a note to self, so a first run is safe and cheap.

### Find, check and try: the two-minute first run

In a terminal, `hangar init` goes on from the files (`hangar init --yes` also when there is no terminal, `--no-setup` to write only the files). The app's first-run page (`#/start`, offered on the first visit to a home that has never run anything, and again for a setup left half-done) does the same:

1. **Find.** It looks at which of Claude Code, Codex and Antigravity are installed and signed in, whether the GitHub CLI is signed in (`gh auth status`; only its exit status is read, and no token is ever stored), and which connectors of your Claude account (`claude mcp list`) your home defines. It shows what it found and proposes the default tool and up to three starters that fit. Finding changes nothing: no file, no setting.
2. **Confirm once.** This is the only step that writes. Hangar first runs Verify safety on the chosen tool, and only if it passes writes the default tool (when it changes) and the starters, each paused, read-only, capped at $5 a month on Claude Code (Codex and Antigravity runs are bounded by their timeout, as their spend never moves a dollar cap) and drafting only a note to yourself. A tool that fails its check (or does not run it) is passed over with the reason and the next one is offered; with no usable tool the offline demo (`hangar test`) is offered.
3. **Try.** Each starter is tried once, one at a time, on your real data as a shadow run: the same private copy and eval run as New… from an example, so nothing it drafts is saved and nothing is sent. Its first draft is shown.
4. **Switch on.** A starter stays paused until you switch it on (the button, or the question in the terminal; `--yes` never switches anything on).

The starters are `first-pr-digest`, `first-review-queue` and `first-issue-digest` (they need `gh`), and `first-mail-digest` (needs the Gmail connector in your Claude account, so Claude Code). Setup's progress is kept in Hangar's state, so a restart offers it again from the step where it stopped. `hangar check` validates the starters like any definition.

What to do in the app: [Using the app](using-the-app.md).

## Commands

```sh
hangar open [--print] [--rotate] [--page inbox|items|settings]  # open the running app signed in (at a page); print the link; sign every browser out
hangar app install|remove|status        # macOS: the menu bar app and its capture shortcut, built on this Mac (needs the Command Line Tools)
hangar run <automation> -i name=value   # run one automation in the foreground
hangar eval <automation> [--name N] [--list] [--accept]  # run its evals (evals/*.yaml) on its real tool and judge them; nothing is acted on
hangar profile [set|unset|suggest]      # your named values (address, name, handles), used as {{profile.key}}
hangar friction export --csv|--json [--out FILE]  # the friction log (time, clicks, waits; never text) as a local file
hangar export <automation> [--out FILE] [--with-evals]  # one automation as one file for another home (never a secret, run record or profile value)
hangar import <file> [--as ID] [--accept KEY]...  # read it back: paused, every grant its own tick (a dry run outside a terminal)
hangar docs [topic]                     # the format of automations, skills, knowledge, … for this version
hangar verify [tool]                    # what each AI tool enforces; with a tool, its safety check
hangar catalog [--json]                 # every definition with what it is for (to see what to reuse)
hangar check [--fix [--yes]]            # validate the home; apply Hangar's own fixes (--yes: also those beyond wording)
hangar skills list                      # the skills this binary ships
hangar skills install                   # agent skills for writing definitions, for every AI tool
HANGAR_HOME=/path/to/home hangar serve  # use another home
```

## Writing definitions with your AI tool

`hangar skills install` adds five agent skills, which Claude Code, Codex and Antigravity all load: `hangar-design`, `hangar-automation`, `hangar-skill`, `hangar-guideline` and `hangar-knowledge`.

- Describe a job you repeat ("every Monday I go through new issues, reply to the ones I own, and follow up when people answer") and `hangar-design` maps it onto Hangar, reuses what your home already has (from `hangar catalog`), asks about the parts people forget (replies, feedback, when it is done), and writes or edits the files.
- Ask for "a Hangar automation that …" and `hangar-automation` follows the procedure: pin down the job, grant the least it needs, write the files, validate with `hangar check`, and try one cheap run.

The skills hold only procedure; every format detail comes from `hangar docs`, so they stay in step with your binary. Writing them by hand: [Writing definitions](definitions.md).
