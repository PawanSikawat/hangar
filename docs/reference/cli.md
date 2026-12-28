# Command line reference

Every `hangar` command, with its flags and one example. Use it to look up a flag, or to script Hangar. The text matches `hangar --help` and `hangar <command> --help` of the same version.

Most work happens in the app. The command line starts the app, checks your files, and runs things without a browser.

## Options every command takes

| Option | What it does |
|---|---|
| `--home <HOME>` | The [home folder](../operate/home-folder.md) to use. Also read from `HANGAR_HOME`. Without either, `~/Hangar`. |
| `-h`, `--help` | Print help for the command. |
| `-V`, `--version` | Print the version (on `hangar` itself). |

`hangar help <command>` prints the same help as `hangar <command> --help`. Every command below also takes `--home`; it is left out of the tables.

> **Note:** a few more commands exist for Hangar's own use: they are started by an AI tool or by `hangar test` (an approver, tool servers and the demo's stand-in AI tools) and are not meant to be typed. They are not listed here.

## Start and open the app

### `hangar serve`

Starts the app: the scheduler, the API and the web UI. It runs until you stop it with Ctrl+C. See [Keeping Hangar running](../operate/always-on.md).

| Flag | What it does |
|---|---|
| `--listen <LISTEN>` | The address to listen on, for example `127.0.0.1:7900`. Without it, `listen` in `hangar.yaml` (default `127.0.0.1:7878`). Only loopback addresses are accepted. |
| `--open` | Open the app in your browser, signed in, once it is up. |

```sh
hangar serve --open
```

### `hangar open`

Opens the running app in your browser, signed in. It makes a one-time link, good for 30 seconds, that gives that browser a session.

| Flag | What it does |
|---|---|
| `--print` | Print the link instead of opening it (for scripts, or a browser that did not open). |
| `--rotate` | Sign every browser out instead. Each needs `hangar open` again. |
| `--page <PAGE>` | Open this page: `inbox`, `items` or `settings`. |

```sh
hangar open --page inbox
```

### `hangar app`

The macOS menu bar app: a status item and a global capture shortcut that talk to the running Hangar. See the [menu bar app](../use/menu-bar-app.md).

| Command | What it does |
|---|---|
| `hangar app install` | Build the app on this Mac from the sources inside the program, sign it and put it in `~/Applications`. Needs Apple's Command Line Tools. Run it again to update. `--if-installed` does so only when the app is already installed (what `install.sh` runs on an upgrade). |
| `hangar app remove` | Quit the app, delete it and end its session. Hangar itself keeps running. |
| `hangar app status` | Whether the app is installed, its version, and when it last talked to Hangar. |
| `hangar app clear-gate <TOOL>` | Open the gate that refuses the app while an AI tool failed the `app-channel` line of Verify safety and cannot pass it. `<TOOL>` is `claude`, `codex` or `antigravity`. Audited, and only for you at a terminal. |

```sh
hangar app install
hangar app status
```

## Set up and check

### `hangar init`

Creates a home with example definitions (existing files are kept), then finds your AI tools and GitHub login, checks them and tries a few starters on your real data. You confirm once; nothing is switched on or sent.

| Flag | What it does |
|---|---|
| `--yes` | Confirm setup without asking. It still never switches anything on. |
| `--no-setup` | Only write the files; skip finding and trying. |

```sh
hangar init --no-setup
```

### `hangar check`

Validates the definitions and runs every health check. Each definition problem Hangar can fix by itself shows its fix. Exit status is non-zero when something fails.

| Flag | What it does |
|---|---|
| `--fix` | Apply Hangar's own fixes, each shown as a diff. Fixes that touch more than wording (capabilities, triggers, permissions) are only shown, unless `--yes` is also given. |
| `--yes` | With `--fix`: also apply the fixes that touch more than wording. |

```sh
hangar check --fix
```

### `hangar verify [TOOL]`

Without a tool, shows the AI tools and what each enforces. With `claude`, `codex` or `antigravity`, runs that tool's safety check: one short run in a scratch folder, about a cent.

```sh
hangar verify
hangar verify claude
```

### `hangar test`

Tries the whole flow on a demo home with sample data: runs, cases, drafts, action items, health. Offline and free: its AI tool is a fake.

| Flag | What it does |
|---|---|
| `--dir <DIR>` | Where to create the demo home. It must be missing or empty. Default: a new temporary folder. |
| `--listen <LISTEN>` | The address to serve the demo on, kept apart from your real Hangar. Default `127.0.0.1:7879`. |
| `--no-open` | Do not open the browser. |
| `--no-serve` | Seed the demo and exit instead of serving it. |

```sh
hangar test --no-open
```

## Run and test automations

### `hangar run <AUTOMATION>`

Runs one automation in the foreground and prints its result.

| Flag | What it does |
|---|---|
| `-i`, `--input <INPUTS>` | An input as `name=value`. Repeat for more. |

```sh
hangar run example-script
hangar run pr-review -i pr=123
```

### `hangar eval <AUTOMATION>`

Runs an automation's evals (its test events in `evals/`) on its real AI tool, judges them and compares with the baseline. Nothing they draft is acted on.

| Flag | What it does |
|---|---|
| `--name <NAMES>` | Only this eval. Repeat for more. |
| `--accept` | Make this set the baseline later sets are compared with. |
| `--list` | List the evals and their problems; run nothing. |

```sh
hangar eval pr-review --list
```

## Look at what you have

### `hangar catalog`

Lists every automation, skill, guideline and knowledge pack with what it is for, to see what can be reused.

| Flag | What it does |
|---|---|
| `--json` | Print JSON, for AI tools and scripts. |

```sh
hangar catalog --json
```

### `hangar docs [TOPIC]`

Prints the reference for a kind of definition. Without a topic it lists them: `home`, `automation`, `connectors`, `actions`, `knowledge`, `skills`, `guidelines`, `descriptions`, `tags`, `profile`, `bundle`, `settings`, or `all`.

```sh
hangar docs automation
```

## Your profile

### `hangar profile`

Your profile holds named values (your address, name, handles) that definitions use as `{{profile.<key>}}`. With no subcommand it lists them and where each is used. See [profile](../guides/profile.md).

| Command | What it does |
|---|---|
| `hangar profile set <KEY> <VALUE>` | Add or change a value. It is checked by type and undone if a definition would break. `--type <TY>` is `text` (default), `email`, `url` or `handle`; `--description <DESCRIPTION>` says what it is for. |
| `hangar profile unset <KEY>` | Remove a value. Refused while a definition uses it. |
| `hangar profile suggest` | List addresses written out in more than one definition, or that a value already holds, with the key to use. Changes nothing. |

```sh
hangar profile set my_email alex@example.com --type email
```

## Share automations

### `hangar export <ID>`

Writes one automation, and what it leans on, as a single readable file, `<id>.hangar.yaml`. Never a secret, a run record, a draft or a value of your profile. See [sharing automations](../guides/sharing-automations.md).

| Flag | What it does |
|---|---|
| `--out <OUT>` | The file to write. It must not exist yet. Without it, a new file under `exports/` in the home. |
| `--with-evals` | Include the automation's evals (they hold real event text from your runs). |
| `--not-secret <KEY>` | Say that a finding (its key, printed by an export that stopped on it) is not a secret. |

```sh
hangar export pr-review --out ~/pr-review.hangar.yaml
```

### `hangar import <FILE>`

Reads a bundle made by `hangar export` and brings its automation in, paused. In a terminal each thing it asks for is asked, default no. Otherwise it prints every key and writes only the keys you give with `--accept`.

| Flag | What it does |
|---|---|
| `--as <ID>` | The id to give the automation (Hangar suggests one). |
| `--accept <KEY>` | Allow one thing it asks for, by its key (printed by a run without `--accept`). Repeat for each. |
| `--not-secret <KEY>` | Say that a finding (its key) is not a secret. |
| `--pick <KIND:ID=CHOICE>` | What to do with a name this home already has: `kind:id=home`, `local` or `rename`. The kind is `skill`, `guideline`, `knowledge` or `action`. |

```sh
hangar import ~/pr-review.hangar.yaml --as pr-review-copy
```

## Skills for your AI tool

### `hangar skills`

The agent skills for writing Hangar definitions, for Claude Code, Codex and Antigravity.

| Command | What it does |
|---|---|
| `hangar skills list` | List the skills this binary ships. |
| `hangar skills install` | Copy them where your AI tools load skills: `~/.agents/skills` (Codex, Antigravity) and `~/.claude/skills` (Claude Code). `--to <TO>` writes to one skills folder instead (a project's `.agents/skills` or `.claude/skills` works too). `--force` replaces skills you have edited. |

```sh
hangar skills install --to .claude/skills
```

## Effort log

### `hangar friction export`

The friction log records how much effort Hangar asks of you, on this machine only (`friction_log: false` in `hangar.yaml` turns it off). The export writes it to a new local file, never to a network.

| Flag | What it does |
|---|---|
| `--csv` or `--json` | The format. One of the two is required. |
| `--out <OUT>` | The file to write. It must not exist yet. Without it, a new file under `exports/` in the home. |

```sh
hangar friction export --csv
```

## Next steps

- [Environment variables](environment.md): `HANGAR_HOME` and the others.
- [Keeping Hangar running](../operate/always-on.md): `serve` and `open` in daily use.
- [Troubleshooting](../operate/troubleshooting.md): when a command fails.
