# Troubleshooting

Find your symptom, read the likely cause, and apply the fix. Messages are quoted as Hangar prints them, so you can search this page for the text you see. It is for anyone whose install, start, check or run did not go as expected.

If a symptom is not here, run `hangar check` first: most problems show up there with a `fix:` line.

## Install

### `the GitHub CLI (gh) is needed to check where this build came from`

**Cause.** `install.sh` checks where the binary was built, and that needs the GitHub CLI (`gh`). It does not need to be signed in.

**Fix.** Install `gh` from [cli.github.com](https://cli.github.com) and run the script again. If you accept a weaker check (the checksum only), set `HANGAR_ALLOW_UNVERIFIED=1`:

```sh
HANGAR_ALLOW_UNVERIFIED=1 sh install.sh
```

### `your GitHub CLI is too old to check where this build came from`

**Cause.** Your `gh` has no `attestation verify --source-ref`.

**Fix.** Upgrade `gh` (`gh --version` shows what you have), then run the script again.

### `the Linux release needs glibc 2.35 or newer`

**Cause.** The Linux builds link the system C library and need glibc 2.35 or newer (Ubuntu 22.04, Debian 12 and later). Alpine and other musl systems have none. The message shows what your machine has.

**Fix.** Use a newer distribution, or build from source: `cargo install --git https://github.com/hangar-ops/hangar hangar`.

### `no release binary for ...` or `32-bit ARM ... is not supported`

**Cause.** Releases exist for macOS (Apple silicon and Intel) and Linux (x86_64 and ARM64) only.

**Fix.** Build from source with the `cargo install` command above.

### `checksum mismatch; nothing was installed` or `could not verify that ... was built by ...`

**Cause.** The download is not the file the release published, or it did not come from the release workflow for that tag. The script installs nothing in either case.

**Fix.** Run the script again. If it repeats, do not work around it, and see [Report a vulnerability](security-model.md#report-a-vulnerability).

### `hangar: command not found` after installing

**Cause.** `~/.local/bin` is not on your `PATH`. The script prints `Add <folder> to your PATH, e.g.: export PATH="<folder>:$PATH"` when this is so.

**Fix.** Add that line to your shell's startup file, or install to a folder that is on `PATH` with `HANGAR_INSTALL_DIR`.

## Check

### `hangar check` prints `unknown field` and a `fix:` line

```text
Problems:
  ✗ automations/broken/automation.yaml: unknown field `descripton`, expected one of `name`, `description`, `enabled`, ... at line 2 column 1
      fix: rename `descripton` to `description` on line 2 (hangar check --fix applies it)
```

**Cause.** Unknown fields are errors, so a typo is reported instead of ignored. A value that holds `: ` must be quoted: `hangar check` then says `a value containing ": " must be quoted` and gives a fix line for it.

**Fix.** Run `hangar check --fix` to see Hangar's fix as a diff and apply it. Changes that touch more than wording (capabilities, triggers, permissions) are only shown, unless you add `--yes`. A file that does not load never hides the others.

### `<tool> ... has not passed a safety check on this machine`

**Cause.** A tool must pass Verify safety once per installed version before it runs anything. A tool that updated since its check shows `changed from <old> to <new> since its safety check`.

**Fix.** Run `hangar verify <tool>` (one short run, about a cent), or press **Verify safety** on the AI tools page. If it reports `failed its safety check`, the line that failed says why: a run on that tool is refused until a check passes.

### `` `<program>` was not found ``

**Cause.** An automation lists a program (under `capabilities.tools`, or in a check) that is not on your `PATH`. The `fix:` line suggests how to install it, for example `brew install <program>` on macOS.

**Fix.** Install the program, then run `hangar check` again.

### `inside a system temp folder, which runs are denied as a whole`

**Cause.** A folder an automation grants, or a knowledge source, sits under `/tmp` or another system temp folder. Runs are never allowed to read those, so the grant would not work.

**Fix.** Move the folder out of the temp folder and grant it there. This includes a home created under `/tmp`.

## AI tools

### A tool is `not installed`, or `` `claude` was not found ``

**Cause.** Hangar looks for `claude`, `codex` and `agy` on its `PATH`. When Hangar is started by the menu bar app or a login item, it gets your login shell's `PATH`; when you start it another way, it gets that one.

**Fix.** Install the tool, then open the AI tools page. If it is installed, start Hangar from a shell where the tool runs. A build for another CPU shows `cannot run on this machine` with the reason.

### `<tool> is not signed in`

**Cause.** The tool is installed but has no login.

**Fix.** Open the tool in a terminal and sign in there, then check the AI tools page.

### Check what each tool enforces

```sh
hangar verify
```

With no tool, it lists each tool with ✓, `!` and `–` lines for what it enforces. `hangar verify <tool>` runs the check on one.

## An automation does not run

Open the automation's page. It has one line that says why it does or does not run, in the order Hangar applies them. The same words, and what to do:

| Line | Meaning and fix |
|---|---|
| `It does not run: its definition does not load.` | Run `hangar check` and fix the file. |
| `Everything is paused: schedules and event sources do not fire. Run still works.` | You paused all of Hangar. Resume everything (the page's button, or the menu bar app). |
| `You paused it: it does not fire on its own. Run still works.` | Resume this automation. |
| `It is turned off (enabled: false in its file): ...` | Set `enabled: true` in its `automation.yaml`. |
| `It is held: a run showed signs of prompt injection. ...` | See [A run is held](#a-run-is-held). |
| A budget or disk reason, then `Nothing starts, Run included.` or `Until then it does not fire, and Run is refused.` | Raise the cap in `budget`, wait for the month to end, or free disk space. |
| `Run will be blocked before it starts: ...` | A health check fails. Run `hangar check` to see which one. |
| `Next run: <time> (<schedule>).` | Nothing is wrong: this is the next scheduled run. |
| `Its event source has failed since <time>; Hangar keeps trying.` | Run the source's command by hand in the automation's folder to see its error. |

If the line says it will run but nothing happened, Hangar was probably not running at that time. See [what happens while the computer sleeps](always-on.md#what-happens-while-the-computer-sleeps). The `catch_up` setting decides what happens to missed ticks.

## A run is held

**Cause.** A tripwire fired: the run reached for Hangar's own records, tried a loopback address, tried an outward tool it was not granted, or drafted to someone its action does not name. Hangar judged this from the run's own calls. While an automation is held, nothing it triggers runs, and Run, Retry and Re-run are refused.

**Fix.** Open the run from the Inbox item or the automation's page. It lists each sign, the call that tripped it and the outside text the run read just before. If it was a false alarm, press **Not an attack**. This lifts the hold once no other run of the automation is waiting for a look, and its drafts stay in the Inbox for you to approve. **Review** opens the run and changes nothing: the automation stays held until you decide. See [Held runs](../use/held-runs.md).

## A run is stuck

**Cause.** A run is `running` for much longer than usual.

**Fix.**

- Press **Cancel** on the run's page. The run ends as `cancelled`. (**Stop** in the timeline on Today stops a draft's send-after countdown; it does not stop a run.)
- A run stops by itself at its `timeout_secs` (2 hours by default) or at its cost cap on Claude Code. The run's page says which.
- A run that was going when Hangar crashed or the computer lost power is marked failed the next time you run `hangar serve`.
- A run that finds no free slot is blocked, and runs wait when the budget is reached or the disk is nearly full. The automation's page says so.

## The app

### `cannot listen on 127.0.0.1:7878` and `Address already in use`

**Cause.** Another program, or another Hangar with a different home, holds the port.

**Fix.** Choose another port, either for one start or in `hangar.yaml`:

```sh
hangar serve --listen 127.0.0.1:7900
```

```yaml
listen: 127.0.0.1:7900
```

### `another Hangar is already running on <home>`

**Cause.** One Hangar serves a home at a time. The message names the home and says its address is in `state/serve.json`.

**Fix.** Use the running one (`hangar open`), or stop it first.

### `Hangar only listens on a loopback address`

**Cause.** `--listen` or `listen` names an address that is not loopback, such as `0.0.0.0`.

**Fix.** Use an address that starts with `127.` or `[::1]`. This is a rule, not a setting. See [Keep Hangar running](always-on.md#why-it-stays-on-loopback).

### The browser shows `Open Hangar from your terminal`

**Cause.** This browser has no session: you opened the address directly, the session expired (30 days unused), or you signed out everywhere.

**Fix.**

```sh
hangar open
```

If the page says `That link was used or has expired`, run `hangar open` again: each link works once, for 30 seconds.

### Hangar is not running

```text
Error: Hangar is not running: start it with `hangar serve`
```

**Cause.** `hangar open` needs a running Hangar for the same home.

**Fix.** Start it with `hangar serve`. If it is running, check you used the same `--home` or `HANGAR_HOME`.

### Could not open a browser

```text
Could not open a browser: run `hangar open --print` and paste the link into one.
```

**Cause.** There is no browser or desktop session to hand the page to, such as over SSH.

**Fix.** Run `hangar open --print` and paste the link into a browser on that computer. On WSL2, see the steps in [Getting started](../getting-started.md#windows-wsl2).

### `Apple's Command Line Tools are needed to build the menu bar app`

**Cause.** `hangar app install` builds the app on your Mac.

**Fix.** Run `xcode-select --install`, then `hangar app install` again.

## Knowledge

### A file is not in the knowledge index

**Cause.** The index skips files over 256 KB, binary or non-UTF-8 files, files named like secrets (`.env`, `*.pem`, `credentials*` and so on), hidden files other than common tool settings (such as `.gitignore`), symlinks, files that runs are denied, anything past 20,000 files per pack and 64 MB of text per pack. The Knowledge page lists what was skipped and why: for a big file it says `over 256 KB`. A pack whose folder holds a git login is not indexed at all, and the page says so.

**Fix.** Split a large file, or point the pack at a smaller part of the source. Move a secret file out of the folder. Then press **Reindex** on the page. The limits are in [Knowledge](../definitions.md#knowledgeyaml).

## Next steps

- [Keep Hangar running](always-on.md): start, sleep, port and sign-in.
- [Security model](security-model.md): what each check protects.
- [Command line reference](../reference/cli.md): `check`, `verify` and `open`.
- [Environment variables](../reference/environment.md): `HANGAR_HOME` and installer settings.
