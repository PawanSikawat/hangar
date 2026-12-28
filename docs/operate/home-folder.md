# The home folder

Everything Hangar knows lives in one folder, its **home**. This page lists each file and folder in it: which ones you write, which ones Hangar writes, which hold secrets, and which belong in git. It is for anyone who wants to back up, move, version or clean up a Hangar setup.

## Where the home is

The home is `~/Hangar` unless you say otherwise. Two ways to pick another one, for every command including `serve`:

```sh
HANGAR_HOME=/path/to/home hangar serve
hangar --home /path/to/home serve
```

`hangar init` creates a home and fills it with examples. It keeps any file that already exists. `hangar test` creates a separate demo home in a new temporary folder (or the folder you name with `--dir`), so your real home is never touched.

## What is inside

This is what `hangar init` writes, plus the folders Hangar adds once it runs:

```text
~/Hangar/
  hangar.yaml                     settings (every field has a default)
  connectors.yaml                 services and what each access level grants
  actions.yaml                    outward actions an approved draft can carry out
  profile.yaml                    your named values, such as your address (optional)
  triage.md                       your rules for triaging items you capture (optional)
  analyse.md                      your rules for what Hangar proposes (optional)
  automations/<id>/
    automation.yaml               the automation
    runbook.md                    longer instructions (optional)
    skills/<id>/SKILL.md          skills only this automation uses
    guidelines/<id>.md            guidelines only this automation uses
    evals/*.yaml                  its test events (optional)
    poll.sh, run.sh, ...          scripts the automation names
  skills/<id>/SKILL.md            skills any automation can use
  guidelines/<id>.md              guidelines any automation can use
  knowledge/<id>/knowledge.yaml   knowledge packs (and any notes kept beside it)
  .gitignore                      keeps the four runtime folders out of git
  state/                          Hangar's databases and bookkeeping
  runs/<run-id>/                  each run's prompt, transcript and workspace
  live/slot-<n>/                  working folders of runs in progress
  exports/                        files Hangar writes for you to take away
```

The definitions are plain text. Hangar watches the folder: edit a file and the app reloads it within one scheduler tick (or press **Reload definitions**). A file that does not load is reported on the Health page and never hides the others. The format of every file is in [Writing definitions](../definitions.md).

## What you edit

| Path | What it is | Notes |
|---|---|---|
| `hangar.yaml` | Settings: the address, concurrency, default AI tool, budget caps, disk limits, `reads`, `pass_env` and more. | Every field is optional. See [hangar.yaml](../definitions.md#hangaryaml). |
| `connectors.yaml` | The services automations may use, and the tools each access level grants. | |
| `actions.yaml` | What an approved draft may do: post a comment, send a reply, keep a note. Each action can carry a `contract` that limits it. | The file that decides what can leave your computer. |
| `automations/<id>/automation.yaml` | One automation: trigger, steps, capabilities, permissions, lifecycle. | The folder name is its id: lowercase letters, digits, `-` and `_`. |
| `skills/`, `guidelines/`, `knowledge/` | Reusable instructions, wording rules and documents. | Local ones live inside an automation's folder. |
| `profile.yaml` | Named values (`name`, `email`, handles) that definitions use as `{{profile.<key>}}`. `hangar profile` lists and changes them. | Personal. Keep it out of public repositories. |
| `triage.md`, `analyse.md` | Plain-language rules for how Hangar triages and what it proposes. | Optional. |
| `automations/<id>/evals/` | Test events for `hangar eval`. | They can hold real event text from your runs. |

Unknown fields are errors, so a typo is reported and not ignored. `hangar check` validates everything; `hangar check --fix` applies the wording fixes Hangar can make by itself; a fix that changes capabilities, triggers or permissions is only shown, unless you add `--yes`.

## What Hangar writes among your definitions

Hangar edits a definition only when you ask it to (for example **Change…**, **Tighten…** or **Fix…** in the app, or `hangar check --fix`), and each edit is shown first. Some of those edits leave files you did not write:

- `automations/<id>/guidelines/learned.md`: rules Hangar proposed from your decisions, once you accepted them.
- `<file>.hangar-kept-<id>`: when you save a file at the same moment Hangar writes to it, your save wins and the other version is kept beside it under this name. The message names it. Delete it when you have looked.
- `.<file>.<id>.hangar-tmp`: a temporary file used while a change is written. It disappears when the write finishes. Add `*.hangar-tmp` to your `.gitignore` if you keep the home in git.
- `exports/<id>.hangar.yaml`: a bundle made by `hangar export` when you do not give `--out`.

## What Hangar owns: `state/`, `runs/`, `live/`, `exports/`

Never edit these by hand. They are what the home's `.gitignore` leaves out.

| Path | What it holds |
|---|---|
| `state/hangar.db` | The main database: runs, drafts, action items, cases, events, the audit log, the spend ledger and the friction log. SQLite in WAL mode, so a running Hangar also has `hangar.db-wal` and `hangar.db-shm` beside it. |
| `state/knowledge.db` | The index of your knowledge packs: sections, search, and the last versions of each section. |
| `state/derived.db` | Values Hangar derived from knowledge packs. |
| `state/alerts.json` | Your alert settings: digest time, quiet hours, and the tokens of chat channels such as Telegram and Slack. |
| `state/authority` | The hashes of signed-in browser sessions (not the sessions themselves). |
| `state/auth-code`, `state/serve.json`, `state/open/` | The one-time sign-in code, the address the running app listens on, and the page that hands a browser its sign-in link. |
| `state/*.lock` | Locks, so that two Hangar processes never work on one home at once. |
| `state/away.json` | Your Away setting, when you use it. |
| `state/tools/<run>/`, `state/deliveries/<draft>/`, `state/checks/` | Records of the commands Hangar ran for a run, of each delivery attempt, and of health checks. |
| `state/serve.log` | The output of `hangar serve` when the menu bar app started it. |
| `state/scratch/`, `state/children/`, `state/verify/`, `state/app-build/` | Working space: scratch files, process bookkeeping, the AI tools' safety checks, and the menu bar app's build. |
| `runs/<run-id>/` | One run: `prompt.md`, `system-prompt.md`, `transcript.jsonl`, `manifest.json`, the event that started it, and its `workspace/`. |
| `live/slot-<n>/` | A run's working folder while it runs. It moves to `runs/<run-id>/workspace` when the run ends. |
| `exports/` | Friction exports (`hangar friction export`) and bundles from `hangar export`. |

Two things grow: `runs/` (every run keeps its record) and `state/hangar.db`. Two settings in `hangar.yaml` keep `runs/` small: `max_workspace_gb` cuts a finished run's workspace down to a size (largest files first), and `workspace_keep_days` removes finished runs' workspaces after that many days. The run records themselves stay.

## What is secret

Hangar creates `state/` and `runs/` readable only by you (mode `0700` for the folders, `0600` for the databases). Treat all of it as private:

| Where | Why |
|---|---|
| `state/alerts.json` | Holds the tokens of chat channels, and for Slack the tokens used to approve from chat. |
| `state/hangar.db`, `runs/` | Hold drafts, event text, prompts and transcripts: the mail, issues and work your automations handled. |
| `state/authority`, `state/auth-code` | Decide who may act as you in the app. |
| `automations/<id>/evals/` | Real event text from your runs. |
| `profile.yaml`, `triage.md`, `analyse.md` | Personal details and rules. Not secrets in the strict sense, but not for a public repository. |

Your definitions hold no credentials. Hangar does not store your GitHub login, your AI tools' sign-ins or a password: those stay with `gh`, `claude`, `codex` and `agy`, and a run cannot read their folders (the list is under "What runs never read or inherit" in [automation.yaml](../definitions.md#automationyaml)).

`hangar export` writes one automation as one readable file and never includes a secret, a run record, a draft or a profile value.

## What to keep in git

The home is made to be kept in a git repository. `hangar init` writes a `.gitignore` that leaves out the four runtime folders:

```text
state/
runs/
live/
exports/
```

Commit everything else: `hangar.yaml`, `connectors.yaml`, `actions.yaml`, `automations/`, `skills/`, `guidelines/`, `knowledge/` and the `.gitignore`. Your setup then has a history, a change to an automation can be reviewed like any other change, and a new machine starts from a clone.

If the repository will be public, first add the personal files to `.gitignore` (see the list below):

```sh
cd ~/Hangar
printf 'profile.yaml\ntriage.md\nanalyse.md\nautomations/*/evals/\n' >> .gitignore   # only for a public repository
git init
git add .
git status        # read the list: nothing personal or secret should be in it
git commit -m "My Hangar setup"
```

Before you push anywhere:

- Make the repository private, or leave out `profile.yaml`, `triage.md`, `analyse.md` and `automations/*/evals/`.
- Remember that a `knowledge/` folder may hold copies of your own notes.

Hangar never commits for you. Git holds the definitions only. The history of your runs, drafts and decisions is in `state/` and `runs/`; see [Backup and restore](backup-and-restore.md).

## Next steps

- [Backup and restore](backup-and-restore.md): what to copy, and how to do it while Hangar runs.
- [Upgrading](upgrading.md): what happens to the home when you install a new version.
- [Security model](security-model.md): why `state/` and your credentials stay out of a run's reach.
- [Uninstall](uninstall.md): removing the home and everything else Hangar made.
