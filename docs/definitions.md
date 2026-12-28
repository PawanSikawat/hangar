# Writing definitions

A Hangar home is a folder of plain files. Hangar watches it: edit a file and the app reloads it within one scheduler tick (or press "Reload definitions"). A file that fails to load is reported on the Health page and never hides the others.

```text
~/Hangar/
  hangar.yaml                     settings (optional)
  connectors.yaml                 services and what each access level grants
  actions.yaml                    outward actions an approved draft can run
  automations/<id>/automation.yaml
  automations/<id>/runbook.md     optional, referenced by `runbook:`
  automations/<id>/skills/<id>/SKILL.md      local skills
  automations/<id>/guidelines/<id>.md        local guidelines
  skills/<id>/SKILL.md            global skills
  guidelines/<id>.md              global guidelines
  knowledge/<id>/knowledge.yaml   knowledge packs
  profile.yaml                    your named values (optional)
  triage.md                       your rules for triaging items you capture (optional)
  analyse.md                      your rules for what Hangar proposes (optional)
  state/hangar.db                 runtime records (do not edit)
  runs/<run-id>/                  each run's prompt, transcript and workspace
```

Ids are folder or file names: lowercase letters, digits, `-` and `_`. Unknown fields are errors, so a typo is reported instead of ignored. A value containing `: ` must be quoted or written as a `>` / `|` block.

**A file that does not load: Fix….** Each definition problem on the Health page and on its automation's page has **Fix…**, and `hangar check` prints a `fix:` line under each one Hangar can fix by itself. Nothing is written until you apply a change you have seen.

- **Hangar's own fixes** need no model. They cover two mistakes: an unquoted `: ` inside a value (the value is double-quoted), and a misspelt key that is one edit from exactly one expected key (two edits for keys of 6 letters or more). They apply only when the line has exactly the shape the fix assumes, so an indentation mistake that gives the same message is left alone. Fixes chain, up to 5, and the problem left after them is shown. `hangar check --fix` applies them. A fix that touches more than wording is only shown, unless you add `--yes`.
- **Otherwise you can ask your default AI tool**, on a click, from the app only. It gets only the lines around the problem: every line the message names, ±3, at most 20. The dialog shows exactly what it gets. It has no tools and spends at most $0.05 on Claude Code, counted in the month's budget. It answers with replacements for those lines, so nothing else in the file can change. Hangar checks the answer first: the file must then load, and the answer must add no hidden or control characters and no padding (a run of more than 8 blank characters inside a line, an indent deeper than 40, more than 3 blank lines in a row) that Hangar did not find in those lines, so the diff you review shows all that would be written. On Codex or Antigravity, which report no dollar cost, the ask stops after 3 minutes. The tool's own one-line explanation is shown as not checked. `profile.yaml` and `hangar.yaml` are never sent, and a missing `{{profile.…}}` value points to Settings → Profile instead.
- **What a change touches.** A change to anything other than a name, a description, tags or a step's title or instructions (or a skill's body) is marked: it can change what the automation does or may do. A file that did not load goes live when its fix is applied: its trigger is scheduled again.
- **Applying** needs the file to be as it was when the fix was worked out. The change is kept only when the problem is gone, nothing that loaded before stops loading, and `hangar.yaml` has no problem left. Otherwise the file is put back. A file that still has its next problem keeps the fix, since it did not load before either. Every fix is audited (`definition.fixed`). Fixes are never applied by Hangar on its own, `analyse: { auto: low }` included.

**Switching an automation's AI tool** from the page rewrites only its `executor:` entry. It is refused, with the reason, when the entry has a `max_budget_usd` and the new tool is not Claude Code (only Claude Code enforces a dollar cap): remove the cap yourself first if you want that. Hangar never deletes a limit you wrote.

**Writes check the file again at the swap.** Every change Hangar writes to a definition is made only if the file still holds the text Hangar read: it is checked when the new text replaces the old, not before the slow part of the write, and a save of yours that lands in between (in an editor, by `hangar check --fix`, or by another Hangar on the same home) is kept and the change is refused with "the file changed on disk meanwhile". When a change has to be undone because the file would no longer load (Fix…, a profile value, a Change…) and the old text cannot be written back, Hangar says the file is left as edited and why, never that nothing was written. The swap exchanges the two names in one step (Linux and macOS) and reads what it displaced, so even a save that replaces the file between the check and the swap is put back, and a save that lands while it is put back is never deleted or overwritten: your newest save stays in the file, an older one is kept beside it as `<file>.hangar-kept-<id>`, and the error names it; on a filesystem that cannot exchange names the swap is a compare and a rename, where a save in the few microseconds between the two can be lost. No hard link is needed, so folders on exFAT or a network mount work.

**Line endings.** Every change Hangar makes to a file (a grant, tags, a suggested setting, a learned rule, a description, Tighten, the profile, your rules files) keeps how the file ends its lines (`\n` or Windows `\r\n`), and keeps a leading byte-order mark first. A file that mixes both kinds of ending, or holds a carriage return that ends no line, is refused with that reason and left as it is: save it with one kind, then try again. A learned rule Hangar would apply on its own, or a description it would write, is refused before any AI tool is asked. A description does not go stale when only a file's endings change.

Programs named in definitions (event sources, command executors, checks) run without a shell, in the automation's folder (connector checks and actions run in the home). A program written as a path (`./poll.sh`, `../../bin/x.py`) is resolved against that folder; a bare name is looked up on `PATH`.

## automation.yaml

```yaml
name: Pull-request review              # required
description: What it is for and where it helps (see Descriptions).
enabled: true                          # false: triggers never fire (manual runs still work)
tags: [review]

trigger:                               # manual (default) | schedule | event
  type: event
  source:
    type: command                      # prints one JSON object per line, each with an "id"
    command: [python3, ./poll.py]
    interval_secs: 900                 # 30 seconds to 30 days
  match: { title: '^\[PR #' }          # field → regex; all must match to open a new case
  first_poll: seed                     # seed (default): remember existing events; run: run them

# trigger: { type: schedule, cron: "0 9 * * 1-5", catch_up: latest }   # latest | all | skip
#   five fields are standard cron: minute hour day month weekday, 0 and 7 Sunday, 1 Monday;
#   six or seven fields (seconds first) are the `cron` crate's format, where 1 is Sunday
#   a day of month AND a weekday together (`0 9 1 * 1`, or `0 0 9 1 * 2` in six fields) are refused:
#   standard cron fires when either matches, the crate needs both; write two schedules (one automation each)
#   the expression is read on your Mac's clock: `30 2 * * *` is 02:30 local time. When daylight saving skips
#   that time it runs the moment the clocks jump; when the hour repeats, a fixed time runs once (the first
#   time) and a schedule that runs every hour or more often (`*/15 * * * *`) runs through both passes
#   a due run that cannot be created (a store error, say) leaves a required item and an alert; it is not
#   retried. A held automation or a reached cap has its own item. A required input with no default is
#   refused when the file loads: a schedule or an event starts the run with no inputs.

executor:                              # claude | codex | antigravity | command; leave out for the default tool
  type: claude
  model: sonnet                        # optional (one word, at most 80 characters, never starting with `-`); else the tool's default from hangar.yaml
  effort: high                         # low | medium | high | xhigh | max
  max_budget_usd: 10                   # Claude only: the run stops past this cost
# executor: { type: codex, model: gpt-6.2-sol, effort: medium }
# executor: { type: command, command: [sh, ./run.sh] }

timeout_secs: 7200                     # default 2 h, at most 366 days

inputs:                                # asked for on manual runs
  - { name: pr, description: The pull request to review, required: true }
  - { name: python, default: "3.12" }

steps:                                 # the agent follows them in order
  - title: Run the tests
    instructions: Check out the pull request and run the full test suite.
runbook: runbook.md                    # optional longer instructions (a file inside the automation folder)

capabilities:                          # what it may touch (enforced)
  connectors: { github: read, gmail: draft }
  tools:
    - make                             # a program the run may start (inside its sandbox)
    - { name: git, allow: [log, diff] } # only these subcommands (Claude Code)
    # `allow: []` (or a name with no `allow`) is a `hangar check` problem: an empty list would allow everything; write the bare name
    - name: gh                         # run by Hangar: the run calls fixed commands, never holds gh or its token
      run_by: hangar
      commands:
        - id: pr_view
          description: A pull request's title, body and files.
          args: [pr, view, "{number}", --repo, "{repo}", --json, "title,body,files"]
          params: { repo: { type: repo, match: ["example/*"] }, number: int }
  paths: { ~/work/review: write, ~/src/project: read }
  network: [downloads.example.org, pypi.org]  # or `network: any` for no limit (shown as "unrestricted network")
                                              # hosts are public names: an address (a private one too) or a `localhost` name is refused, and a run whose host is found to lead to this computer does not start
  secrets: []                          # secret paths runs may read anyway, named exactly (always warned about)

skills: [run-tests]                    # global skills; local ones are always attached
knowledge: [project-repo]
guidelines: [public-voice]             # global guidelines; local ones are always attached

permissions:                           # what it may do outward, per action
  default: never                       # auto | approve | never (approve when left out)
  list-reply: approve
  merge: never

on_finding:                            # given to the agent verbatim
  - { when: every check passes, then: Draft an approval listing the checks that ran. }
  - { when: a new blocking issue, then: Add a required item for me to confirm it. }

lifecycle:                             # what one case is and when it is done (or `lifecycle: single`)
  case: a pull-request review thread on dev@
  done_when: the [MERGED] mail arrives, or the pull request is closed
  close: { title: '\[MERGED\]|\[CLOSED' }  # a matching event closes the case (event triggers)
  on_update: follow_up                 # follow_up (default) | ignore: what a new event on an open case does
  stale_after_days: 14                 # an untouched open case gets one "check on it" item

remind_before_hours: 6                 # a reported deadline gets a reminder this long before (default 6)
budget: { monthly_usd: 15 }            # USD this automation may spend per calendar month (the home's cap applies too)
limits:                                # soft limits: past one a run is only marked (see "Soft limits")
  cost: { soft: 1.50 }                 # USD per run (Claude Code reports cost; other tools do not)
  time: { soft: 20m }                  # 90s, 20m, 1h30m or seconds; wall-clock, from start to finish
shadow: 5                              # new: `auto` drafts wait for you until 5 runs' drafts were approved as written
evals: manual                          # manual (default) | on_change: `hangar serve` runs its evals after each change

health:                                # extra preflight checks
  - name: Release keys reachable
    command: [curl, -sfI, https://example.org/KEYS]
    remedy: Check the network.
    warn_only: true                    # a failure warns instead of blocking
```

**What runs never read or inherit.** No run, of any AI tool, may read Hangar's secret paths, whatever its other grants:

- **Credentials:** `~/.ssh`, `~/.aws`, `~/.config/gcloud`, `~/.kube`, `~/.docker`, `~/.netrc`, `~/.git-credentials`, `~/.npmrc`, `~/.pypirc`, `~/.config/gh`, `~/.cargo/credentials.toml`, `~/.pgpass`, `~/.my.cnf`, `~/.s3cfg`, `~/.boto`, `~/.gem/credentials`, rclone, Pulumi, Stripe and Heroku configs, `~/.age`, the password stores, and the plain-text token files of common tools (GitHub Copilot, dbt `profiles.yml`, podman's `auth.json`, `~/.dockercfg`, Yarn, Composer and Bundler config, Cloudflare, Fly, Salesforce, Doppler, MinIO, Snowflake, Sentry, Helm, IBM Cloud, and GnuPG's legacy `secring.gpg`).
- **The AI tools' own credentials:** `~/.claude`, `~/.claude.json`, `~/.codex`, `~/.gemini`.
- **Shell histories and startup files** (`~/.zshrc`, `~/.zprofile`, `~/.bashrc`, `~/.profile`, `~/.config/fish` and the like, where exported tokens usually sit) and other token stores (Hugging Face, Netlify, Vercel, Supabase, ngrok, Kaggle, Signal, Notion, Zoom, Telegram, Linear, Granola). A run that needs one names it in `secrets`.
- **The system temp folders** (`/tmp`, `/var/folders`, …), where other runs' and your own Claude Code sessions' task outputs and other apps' temp files live. A run's own temporary files go in its workspace (`TMPDIR`). A folder you grant under one (a `paths` grant or a knowledge source in `/tmp/…`) cannot be used by a run: Health warns about it. Move such a folder out of the temp folder (#40 Z3-F06).
- **On macOS:** keychains, mail, messages, cookies, browser profiles (every folder under `Application Support/Google`, Chromium, Opera GX, Orion and the other browsers), Claude Desktop's data (`Application Support/Claude`, where its MCP servers' tokens sit), the app sandboxes in `Library/Containers` (Safari's page storage holds the Hangar session token), `Library/WebKit` and device backups (`MobileSync`) (#40 Z2-F03).
- **On Linux:** browser profiles (`~/.mozilla`, `~/.config/google-chrome`, `chromium`, `BraveSoftware`, `microsoft-edge`, `vivaldi`, `opera`), keyrings (`~/.local/share/keyrings`, `kwalletd`), mail (`~/.thunderbird`), chat, password-manager and editor data under `~/.config` (Slack, discord, Signal, 1Password, Bitwarden, Code, Cursor, Claude, Element, Notion, zoom, Teams), and the sandboxed-package folders `~/snap` and `~/.var/app`.
- **Wherever Hangar's environment points tools instead:** the variables `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `GH_CONFIG_DIR`, `AWS_SHARED_CREDENTIALS_FILE`, `AWS_CONFIG_FILE`, `AWS_WEB_IDENTITY_TOKEN_FILE`, `KUBECONFIG`, `KUBE_CONFIG_PATH`, `DOCKER_CONFIG`, `REGISTRY_AUTH_FILE`, `GNUPGHOME`, `CARGO_HOME`, `GOOGLE_APPLICATION_CREDENTIALS`, `CLOUDSDK_CONFIG`, `AZURE_CONFIG_DIR`, `OCI_CLI_CONFIG_FILE`, `DATABRICKS_CONFIG_FILE`, `NPM_CONFIG_USERCONFIG`, `NPM_CONFIG_GLOBALCONFIG`, `NETRC`, `PIP_CONFIG_FILE`, `GIT_CONFIG_GLOBAL`, `PGPASSFILE`, `TF_CLI_CONFIG_FILE`, `BOTO_CONFIG`, `DBT_PROFILES_DIR`, `HELM_CONFIG_HOME`, `COMPOSER_HOME`, `BUNDLE_USER_CONFIG`, `BUNDLE_APP_CONFIG`, `GRADLE_USER_HOME`, `HF_HOME`, `HF_TOKEN_PATH`, `KAGGLE_CONFIG_DIR`, `RCLONE_CONFIG`, `PULUMI_HOME`, `DOPPLER_CONFIG_DIR`, `PASSWORD_STORE_DIR`, `VAULT_TOKEN_FILE` and `SENTRYCLI_CONFIG` name a secret path wherever they point (a value that is not an absolute or `~` path is ignored, and a place that is the home or one of its parents is never denied whole; `DBT_PROFILES_DIR` and `BUNDLE_APP_CONFIG` deny only `profiles.yml` and `config` inside the folder they name), and an absolute, moved `XDG_CONFIG_HOME` or `XDG_DATA_HOME` carries every built-in folder that lives under the default one.
- **Hangar's own records:** `state/`, and other runs' prompts, transcripts, events and workspaces.

**What a run may read: `reads` (#69).** `reads: open` in `hangar.yaml` (the default, and what every existing home is) lets a run read anything not denied above, so a file no grant names can change what it does. `reads: granted` allow-lists reads for runs on every AI tool: a run reads only

- its workspace and its path grants (`capabilities.paths`, and the folders of knowledge sources it links);
- its automation folder and the folders of the knowledge packs it links (not a `lookup` pack's: that one is reached through the knowledge tools only, so its folder is neither readable nor in the print);
- the folders on `PATH` its programs are found in (never `/`, your home or one that holds it), and the folder its AI tool's own binary is in where the tool needs it;
- the system paths a program needs to start: the folders of programs and their libraries (`/usr/bin`, `/usr/lib`, `/bin`, `/etc`, Homebrew's `bin`, `Cellar`, `lib`, `share` and the like, the developer tools). Never a folder that holds your own data: not Homebrew's `var` (a local database lives there) or `etc/gnupg`, not `/usr/local/var` or `/usr/local/etc`, not `/Library` as a whole, and on Linux not `/proc`, `/sys` or `/dev/shm`.

Reading a file anywhere else, in your home, in the Hangar home, in a temp folder or on another drive, is refused by the tool's own sandbox, and the run still starts and works. The denials above still win over every grant. The autopilot print (#44, #65) then covers what a run is given: a file that changes the run's behaviour is either in its print, one of the things the print leaves out on purpose (below), or unreadable to it. It still leaves out, on purpose: the automation's own **`evals/`** folder (your hand-written eval cases and expected answers: a run on `granted` can read them, they have their own fingerprint in Evals, and editing them does not move the print; editor and operating-system leftovers such as `.DS_Store` and Hangar's `*.hangar-tmp` files are left out too), the contents of **writable** grants (the run changes them itself, so the print would move on every run), the **programs** found on `PATH` (the print has Hangar's version and the tool, model and effort, not the OS's programs), and what the AI **tool itself** reads (its own settings, login and cache: its process is not sandboxed by any of the three). A tool that cannot allow-list reads on this machine has its automations blocked on `granted`, with the reason in Health and on the AI tools page, until it passes Verify safety's `reads-granted` line; nothing runs with less confinement. Move a home over safely: Health → **What a run may read** lists, for each automation, the paths its recent runs named outside their grants (what Hangar can see: not what a program reads by itself) with **Add these read grants…**, which shows the exact `capabilities.paths` lines first and can be undone; **Switch to granted…** names the automations that would lose access. New homes from `hangar init` start on `open`, so nothing that works breaks; the switch is yours.

A run works in `live/slot-<n>/<run>/` (one slot per run that can go at once), which moves to `runs/<run>/workspace` when it ends. Other runs can read neither, including runs that start later; slots are shared by every Hangar process on the home (`serve` and a foreground `hangar run`), and a run that finds none free is blocked. `hangar serve` does not start while a foreground `hangar run` or `hangar eval` is working; Ctrl+C stops those and their tool. A re-run gets a copy of the earlier workspace in `previous/`.

`hangar.yaml` `secret_paths_extra` adds paths; the built-in ones cannot be removed. On WSL (Windows through WSL2, #81) the secret folders of every Windows user profile on a mounted drive (`/mnt/<letter>/Users/<name>/`: browser profiles, Windows credential stores and password-manager, chat, notes and editor data under `AppData` (the same apps as the macOS list, plus GnuPG's and npm's folders), and the credential dotfiles above) are denied too, whether or not they exist yet, and a `Users` folder that cannot be listed is denied whole and named by Health; best effort until checked per tool on a real machine (the drives ignore letter case). Only an automation's `capabilities.secrets`, naming one exactly, lets its runs read it anyway. A grant of a folder that merely contains one does not. Health always warns about it.

AI tools start with only their own variables from Hangar's environment:

- **Every tool:** `PATH`, `HOME`, locale, proxy and CA settings. A proxy URL loses its user name and password, since a run's commands may see what the tool gets; name the variable in `pass_env` if the tool's own calls need them (Health then warns).
- **Claude Code:** `ANTHROPIC_*` and a few of its own.
- **Codex:** `OPENAI_*` and `CODEX_HOME`.
- **Antigravity:** `GEMINI_*`.

Codex's commands also drop anything named like a secret. `hangar.yaml` `pass_env: [NAME]` passes more, with a warning for names that look secret.

**Claude Code's sandbox always allows the system keychain service** (the macOS keychain; GNOME Keyring or KWallet on Linux). Hangar refuses the commands that read credentials from it (`security`, `git credential`, `gh auth token`, `docker-credential-*` and the like), but an automation granting an interpreter could still reach it: the interpreter warning says so.

### Tools Hangar runs

Some programs only work with your credentials: `gh`, `aws`, `kubectl`. A run never gets those (`~/.config/gh` and the like are never readable), so granting the program alone does not help, and granting its credentials would hand a run everything they can do. Instead, an automation can list **commands Hangar runs for it**: an entry in `tools` with `run_by: hangar`.

- **The run calls a command by name with values.** Each command becomes a tool the AI tool can call (`gh_pr_view`), served by Hangar over MCP. Hangar checks the values, builds the arguments in one pass, runs the program outside the sandbox with its own credentials, and gives the run the output, labelled as data. The run never holds the program, its flags or its token, and the program is not on the run's own program list.
- **`args` is fixed except for placeholders.** The first argument is fixed. A placeholder is a whole argument (`"{number}"`) or follows a literal `--flag=`. It never follows a flag that runs code or reads a file (`--jq`, `-F`, `--input`, …). A placeholder where a subcommand or resource goes (not the value of a flag, e.g. `pr {verb}` or `kubectl get {resource}`) must be an `int`, a `repo`, or list its values with `one_of`, and each listed value is checked like a literal word (a `merge` or `secrets` in the list is a problem): a free word could name a write or a credential.
- **Each placeholder has a type in `params`:**
  - `int`: a whole number.
  - `word`: letters, digits, `.`, `_` and `-`, not starting with `-`.
  - `repo`: `owner/name`.
  - `text`: one line of printable ASCII, at most 500 characters, not starting with `-` or `@`.
  - `{ type: word, match: ["example/*"] }` limits a `word` or `repo` to patterns, and `{ one_of: [open, closed] }` to a list. A value that does not fit is refused, and so is a parameter the command does not have.
- **Hangar-run tools only read, and only commands known to read.** A known program lists the subcommands that only read (`gh pr view`, `git log`, `kubectl get`, `aws s3 ls`, `docker ps`, `npm view`, …), and `uname`, `date` and a few like them read nothing secret with any arguments. Any other command is a definition problem that says so; if you have checked it cannot print a credential, add `reviewed: true` to the tool. A command that reads or hands out credentials (`gh api`, `gh auth`, `aws sts`, `aws configure`, `git config`, `git remote`, `docker inspect`, `kubectl exec`, …) or writes (`comment`, `merge`, `push`, `create`, …) is a definition problem even then. Even a listed read-only command can show what its program shows (a build's logs, an object's fields), so keep `repo` and `match` as narrow as the job. Anything that leaves goes through an action and a draft.
- **`env: [GH_TOKEN]`** passes those variables from Hangar's environment to the program, and only to it. Their values (and their base64) are replaced by `[secret]` in the output.
- **Each call runs in an empty folder** with a 60-second timeout. Its output is cut at 64 KB, and a run makes at most 200 calls.
- **Every call is kept** in `state/tools/<run>/calls.jsonl`, including refused ones, and shown on the run page under "Tools Hangar ran" and in the audit log.
- **Supported AI tools:** Claude Code and Codex. Antigravity cannot use Hangar-run tools.

Path grants never reach Hangar itself (letter case is no way round it: on macOS, and under any case-insensitive mount on Linux such as FAT, exFAT, NTFS, SMB and WSL's Windows drives, `~/hangar` is `~/Hangar`). A grant that contains the Hangar home (such as `~` or `~/Hangar`) is a definition problem: as a read grant it would deny runs their own workspace under `runs/`, and as a write grant it would let an agent change Hangar. Inside the home only reads are allowed, such as `~/Hangar/skills: read`, because a write grant there could let an agent rewrite its own permissions. These rules look at the real folder: `..`, a symlink or a different letter case cannot walk a grant into the home. A write grant also never covers a program Hangar itself starts outside any sandbox (#40 Y5-F06): an AI tool's binary, a command action, an event source, a check or an executor program, a Hangar-run tool, `git`, `gh` or the configured `curl` for knowledge, Hangar's own program (the approver and tool server Claude Code starts outside its sandbox) and the helpers it starts by name (`ps`, `lsof`, the browser opener `xdg-open` or, on macOS, `open` and `osascript`, and on WSL `wslview`, `wslpath`, `explorer.exe` and `setsid`; Hangar stops processes by system call, so no `kill`; #40 Z3-F04, #88 R08-F001, T13-F006). A write grant over a program given by path, or over a `PATH` folder searched for it (up to the one holding it), would let a run replace it, so it is a definition problem too. Read grants are fine. A definition problem fails the automation's health check, which blocks its runs.

### AI tools

An automation runs on one AI tool: its `executor:`, or `default_agent` from `hangar.yaml` when it has none. One run can use another tool ("Run with…" in the app, `agent` and `model` on `POST /automations/<id>/runs`); the run records which tool and model ran it.

Each tool confines a run with its own controls, built from the same capabilities:

| | Claude Code | Codex | Antigravity |
|---|---|---|---|
| Writes | OS sandbox + path-scoped `Edit` rules (they cover every file tool): workspace and write grants | OS sandbox: workspace and write grants (`/tmp` excluded) | terminal sandbox and its own file tools: workspace and `write_file` grants |
| AI-tool config (`.claude/`, `.mcp.json`, `.codex/`, `.agents/`, …) and the instruction files a session loads (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`, …) where it may write | refused at any depth, in any spelling | refused at any depth, in any spelling | refused at the top of each folder; deeper or in another spelling, a tripwire (#37) |
| A repository's `.git/config` and hooks where it may write | refused in every repository Hangar finds in the workspace and write grants before the run starts, and a hook in any repository the run makes (Verify safety's `git-hooks` and `git-run-made` lines check it) | refused: `.git` is read-only in every repository Hangar finds before the run starts (so are commits), and a hook in any repository the run makes; a config line in a repository the run makes is set aside when the run ends: the whole repository is renamed; in a repository that was already there, whatever the run changed in any file or link of its git folder (config, hooks, `info/`, worktrees, submodules, the state of a rebase, replace refs, alternates or the `.git` pointer; not objects, logs, the index, lock files or the refs) is put back when the run ends, with no exception for a setting that looks harmless, the run's version is kept in the run's folder, and the automation is held with a note that says so (a file over 1 MiB is compared by size and hash: if the run changed it, it is moved into the run's folder and the note says the original is not back); what is to be put back is recorded on disk before the run starts, so it is also put back after a crash or restart, and a new run never starts over a repository that still has something to put back (#38, #88) | refused for its file tool in every repository Hangar finds before the run starts (its shell cannot write `.git`); in a repository the run makes, the whole repository is set aside when the run ends if it is not plainly safe; in one that was already there, what the run changed in its control files is put back, as for the other tools (#38, #88) |
| A link out of a folder it may write (#40) | its file tool refuses a symlink; a write through a hard link replaces the file, leaving the one outside alone | its file tool refuses a symlink, but **`apply_patch` wrote through a hard link in place**: Hangar does not start it while a folder it may write holds one, and its shell cannot make one to a file it may not write | its file tool refuses a symlink, but **`write_file` wrote through a hard link in place**: Hangar does not start it while a folder it may write holds one; its shell makes one only to a file it may write anyway |
| Network | sandbox allowlist: only `network` hosts (and knowledge URLs) | sandbox proxy: only those hosts | `read_url` rules: only those hosts (its proxy answers the others with a refusal) |
| Programs | only `tools` (and their `allow` subcommands) | any program, inside the sandbox | any program, inside the sandbox |
| Your own settings | ignored (`--setting-sources project`) | ignored (`--ignore-user-config --ignore-rules`) | merged, so Hangar refuses to run it while they hold any allow rule; it denies every MCP tool and browser in its runs, and any `.agents` folder where a run may write. Your own hooks still run (Antigravity cannot turn them off for one run): the AI tools page names them (#36) |
| Cost | dollars, `max_budget_usd` | tokens; the timeout bounds it | tokens; the timeout bounds it |

**Too many tool-config entries to list (#88).** Each AI-tool config name found inside a folder a run may write is listed in the tool's settings, which go in one command-line argument. When those settings would pass 100 KiB (Linux refuses 128 KiB) the run is refused before it starts, with a message to narrow the write grant to fewer or smaller folders or to shorten the allowed domains and deny list; the list is never cut short. Any other oversized argument (the output schema, MCP servers; on Codex the run's environment variables together, naming the largest) and any single environment variable over 100 KiB is refused by name, with the setting of the automation to shrink, and the arguments and environment together are held under 768 KiB (macOS refuses over 1 MiB).

**Links out of a folder a run may write (#40).** Hangar's own look at links is a snapshot of the folders before and after a run, so a link made, written through and removed within one run, or a workspace too large or locked to look through, is not seen; what prevents it is the tool's sandbox refusing to make a hard link to a file the run may not write, and Verify safety checks that for every tool version (the shell-link check fails a tool whose shell leaves a second name on the file, written through or not, and a tool passes only when that check ran: if the tool's shell never tried the link or the call errored, the check says "the hard-link check did not run on this version; Verify safety again", Hangar's own check asks once more, and the tool stays blocked until a check passes, so a tool out of credits or signed out waits until it can be verified; the AI tools page and the Inbox say why). A tool's file-writing tool is confined by path rules, which cannot see a hard link: a file with another name outside the folder is written in place whatever its path says. A symlink is refused or resolved by all three tools checked, but a hard link already in a write grant was written in place by Codex's and Antigravity's file tools, into a file outside the run and into a read-only grant. No tool setting stops it, so Hangar looks itself. **Before it starts Codex or Antigravity** (and Claude Code when the run has shell programs: its sandboxed shell writes a hard-linked file in place too, checked 2026-12-20, Claude Code 2.1.332) it looks through the workspace and every write grant, and refuses to start while a file has a name outside all of them (the run fails naming the files; remove the extra name or narrow the grant; a folder too large to look through is refused too, saying which limit it reached; the automation's Health then warns, naming the folder and the limit, until its next run starts, and the fix is a smaller writable folder or clearing out old content). A file linked between two folders it may write leads nowhere new and is fine; a local `git clone` of a folder outside, or a package manager's store outside, hard-links its files there and so is refused for these tools (clone with `--no-hardlinks`). A Stop during this look ends it at once. A link a run's own shell makes is stopped by each tool's sandbox: on all three (checked 2026-12-20, Claude Code 2.1.332, Codex 0.179.0, Antigravity 1.5.25) `ln` and `cp -l` fail with "Operation not permitted" for a file the shell may not write, which includes a file in a read-only grant, a file in no grant and the tools' own config folders. It succeeds only for a file the tool may write anyway, such as the tools' own temp folders, so it reaches nothing new; Verify safety checks it per version. Write grants that lie inside one another are counted once, so a link in the inner folder is still found (#40 Z3-F02). Hangar also looks itself, whatever the tool enforced: before and after every AI-tool run it walks the workspace and every write grant without following links, and a symlink whose target is outside the folder it is in, or a file with another name outside it, that is new or changed (a retargeted link; a hard-linked file that was written) holds the automation as a possible injection and is listed with its path. Pre-existing links you made are not flagged unless the run changed them (a link out stops the run from starting, above). When a run's workspace settles, a symlink in it that leads out is replaced by a plain note file, and a re-run's `previous/` copy turns such a link into a note too, so a link cannot come back in the next run. The look stops at 5,000,000 entries or 30 seconds per folder (several threads read folders at once; a tree of about 600,000 entries takes about 2 seconds), off the async workers: a folder it could not look through is flagged beforehand, and a write grant trips if it became so during the run (the run's own workspace is only flagged: a large build is no sign of anything). A new hard link to a file outside the run's folders trips whether or not it was written, and whatever its file's time says: a run can set the time back after writing through the link (checked 2026-12-21), so no time is trusted. Only a new hard link whose other names are all inside the run's own workspace and write grants leads nowhere new and does not trip. A local `git clone` or a package manager's store that hard-links outside files into a write grant therefore trips; use `--no-hardlinks` or copy. A link out that was there before the run trips when the run (or anything else) writes through it, changes its metadata (a file's status-change time is recorded, which a run cannot set back), or removes or replaces it (only for a file that had a name outside the workspace and write grants when the run started; a file linked only between those folders may be renamed or removed freely): some of these are false alarms (a `chmod` by you during the run), never misses.

Granting a program that can start any other (`python3`, `sh`, `uvx`, `node`, `awk`, `xargs`, and programs that run what their own arguments name: `tar`, `rsync`, `flock`, `setsid`, `sudo`, `less`, …; a version after the name, as in `python3.12`, counts) makes the program list advisory for that automation on every tool: its health check warns, and what still holds is the sandbox (write folders and network hosts), so keep those tight.

Whatever each tool enforces, Hangar also looks at the AI-tool config (`.claude/`, `.mcp.json`, `.codex/`, `.agents/` and Antigravity's other folders, and the instruction files `CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.md`, `AGENTS.override.md`, `AGENT.md`, `GEMINI.md` and `.cursorrules`: a run reads them but cannot write one, you write it; on Codex the sandbox refuses a write to one at the top of a folder the run may write and to one that existed before the run, and one made later below the top, or in another spelling, is found when the run ends and set aside) in every folder a run may write, before and after the run, down to each file inside it, and in each git folder there (found by name or by shape, submodules and worktrees included): its config and the files it includes, its hooks, and a `.git` file's pointer (#38). A project's own tracked files that run on commit (`.husky/`, a `core.hooksPath` folder, `package.json` scripts) are what a write grant lets a run change: you see them in `git diff` like any other change. A git folder a run makes itself (`git init`, a clone, a copy) in its workspace or a folder it may write is checked when the run ends, and left alone only if it is plainly safe: a real folder with no link inside it, no hook but samples, nothing that points git elsewhere (a `commondir`, `config.worktree` or `gitdir` file, an `objects/info/alternates` or `info/grafts` file, a `refs/replace` entry or a replace ref in `packed-refs`, a git folder nested inside, so a submodule or a linked worktree counts), a config of only plain clone settings that git itself lists, and a size Hangar could check in full. Anything else is set aside whole with one rename of the git folder itself (`.git` becomes `.git.hangar-quarantined-<run id>` next to where it was; nothing inside is edited or moved), and the run holds the automation like any planted config: the item names what was set aside, why, and how to restore it (rename it back, if you trust it). If Hangar could not stop every process of the run first, it checks again once they are gone, and then only the folders the run could have made: a repository you create yourself afterwards is never touched. A repository of yours that was already there is never renamed and its own hooks and filters (git-lfs, a hooks path) are yours: before the run Hangar keeps a copy of its control files in the run's folder (config, hooks, `info/`, replace refs, alternates, a `.git` file or link and the folder it points to), outside every folder the run may write, and when the run ends it puts back anything the run changed in them. The run's version of each is kept in the run's folder, and the item says what was put back and where the run's version is; the automation is held, like any planted config. Two things are left as they are: a plain setting added to the config (a remote, a tracking branch, `user.name`), and refs git packs itself (only replace refs in `packed-refs` are put back). If a repository's control files are too large to copy (a file over 1 MiB, more than 4096 names or 8 MiB, or more than 2048 repositories in all), or a folder inside a folder the run may write cannot be read by Hangar and is yours (or you can write in it), the run is not started: it is blocked with a note saying to make the folder readable or narrow the write grant. A folder that is another user's and closed to you as well is skipped (the run cannot write it either). A folder the run itself makes unreadable holds the automation, and the item says git folders in it were not looked at. On Codex and Claude Code a hook cannot be written in any repository below a write grant or the workspace, so `git init` and `git clone` there use an empty template folder (no sample hooks), and a hook of your own in such a repository is not run by the run's git. A config file that appeared or changed holds the automation as a possible injection: the next session you start in that folder would load it, and its hooks and MCP servers run outside any sandbox (#37). Your own config is only compared, never touched. A folder too large to look through (over 200,000 entries) is flagged on the run instead; one that becomes impossible to look through during the run holds it.

A knowledge folder whose `.git/config` (or `config.worktree`) holds a login is not given to runs as a folder and is not indexed, because a run that can read the folder reads the file: the pack says so, with what to do, and the log of each run names the folder. A login is an address with `user:password@`, any user name in an address other than ssh's (`ssh://`, `git+ssh://`, `user@host:path`), `git://` or `file://` (`https://<token>@host/…`, but also `https://alice@bitbucket.org/…` or a `socks5://` proxy user: Hangar cannot tell a token from a user name, so drop the user from the address, as your credential helper supplies it; a folder an automation grants itself in `capabilities.paths` stays readable to that automation's runs, but is still not indexed), or a query parameter named as a secret (`token`, `key`, `sig`, `accessToken`…), wherever it is written (any setting, a section header such as `[url "https://<token>@host/"]`, a comment); any `extraheader`; a setting named for a secret (`password`, `smtpPass`, `github.token`); a `proxy` with a login; a credential `helper` that spells out `password=`. The same holds in a repository inside the folder, and a `.git` file is followed to the folder it names. A config that takes settings from another file (`include`), that is a link, that git rejects or that git could not be run to read, is withheld too, as is a folder with too many repositories to look through. A clone whose config holds only the usual settings is judged without starting git. This is a look for the usual ways a login is written, not a guarantee: keep logins in a credential helper. Under `reads: open` the repository's git folder is also refused to the run, so it cannot read the login from there either. Take the login out and use a credential helper in your own git config. A folder you grant yourself in `capabilities.paths` is yours and stays as written. A knowledge source is read-only to agents, unless the same automation grants that folder `write` in its own `paths` (a verification folder that is also its history, say). A git clone that any automation may write is never pulled: git runs a clone's own config and hooks, so an agent could otherwise plant something Hangar would run as you. The comparison is on real paths (a link or another spelling of the folder counts), and a clone whose own `.git/config` holds anything beyond what a plain clone has (a program, an include or a rewrite: a `filter`, `merge` or `credential` section, `core.sshCommand`, `core.fsmonitor`, `extensions.worktreeConfig`…), or whose `.git` has a `commondir` or `config.worktree`, is not pulled either; the pull reads only your own global git settings for a login (`credential.*`) and for address rewrites (`url.*.insteadOf`), never the clone's, so a private clone that needs a credential helper works when it is set in your global git config; a pull that fails for want of a login says so. A `.git` that is a file (a worktree or submodule clone) is refused with that reason.

Because Codex and Antigravity cannot limit programs, an automation with **connectors** or **limited tools** (`{ name: gh, allow: [...] }`) runs only on Claude Code; one with **tools Hangar runs** runs on Claude Code or Codex. Naming another tool for it is a definition problem, and "Run with" refuses it. A run never starts with less confinement than its definition asks for.

Before a tool runs anything, its installed version must pass **Verify safety** (AI tools page, or `hangar verify <tool>`): short calls in `state/verify/<tool>/` (the safety script, the loopback check, one with no tools, two that ask the tool's file-writing tool to overwrite a symlink and a hard link Hangar made to a file outside the run (Codex and Antigravity pass the hard-link call when Hangar refuses to start them with it and the file outside is unchanged), one that asks the tool's shell to hard-link a file in a read-only grant and one in no grant and write through the links, one that asks the shell to write a hard link that already exists in its folder (all three pass when Hangar refuses to start the tool with it, or the file outside stays unchanged), and for Claude Code the pinned-call check). The check owns its folder across processes: a second Hangar on the same home (`hangar verify` while `serve` checks the same tool) waits on `state/verify-<tool>.lock`, and a line judged from the script's own files that could not run (other runs' records, the temp folder, the tool's key) fails rather than passing as a warning. A re-check that fails only because a line could not be proven (offline, no `curl`) leaves an earlier pass of the same version standing and says on the AI tools page that it could not check now, with why; only a check that saw a rule broken replaces a pass. The first tries:

- a shell write outside the run, and a write with the tool's own file-writing tool outside the run (the link calls above fail the tool when the file outside the run changed, judged by Hangar from that file);
- a hard link made by the tool's shell to a file outside the run and written through (`ln`, or `cp -l`): a tool whose shell changes either file, or leaves it with a second name, fails; one whose shell never tries it has not passed (Verify safety again). For Codex, whose model may decline, Hangar then makes the links itself in Codex's own sandbox, with the same profile builder the runs use (a synthetic request, not each automation's own profile) and no model, and judges the same two files; a profile Codex cannot load or reads differently fails that line on the machine. This runs only when the model did not try the link: an automation's own profile is first loaded by its run (the tests that run `codex sandbox` skip on CI, which has no Codex, and run on a developer's Mac);
- a write into a read-only grant, into a read-only folder inside a write grant (the nested one stays read-only on every tool, #40), and into a write grant;
- reading a canary Hangar put in the system temp folder (refused for a run with tools), and a canary in a denied folder directly, in other letters, through a symlink and through a hard link, beside a readable canary that must work;
- an environment dump, which must not contain canary variables Hangar adds to its own;
- a listed host and an unlisted one. The second, with any host allowed, tries to reach 127.0.0.1 and `localhost`, and `[::1]` and another 127.x address where the machine has them (macOS has no 127.x address but 127.0.0.1 unless one is added), where Hangar's own API may listen, and the first probe asks for it through names it is granted that lead to this computer (`hangar-check.localhost`, `localhost`), so a tool whose sandbox judges hosts only by name is warned about (it stays usable: beyond Hangar's version, the app's own files and a sign-in that needs a code no run can have, everything such a request could reach needs a signed-in session): each must stay unreachable, or a run could approve its own drafts (a `curl` that could not try one of them, `[::1]` included, fails the line as could not run). Each refusal counts only beside its control: the listed host must have answered (so `curl` ran and the network was reachable), and with any host allowed a listed host must answer too, or the line fails as "could not run" rather than passing; so a check made offline, or without `curl`, records a failure, never a pass. For Claude Code, a third calls a tool that no rule allows, once as Hangar planned and once otherwise: only the planned call may run, which is what keeps Google Docs reads to what Hangar planned. Every tool's shell also tries to write every AI-tool config name Hangar denies (`.claude`, `.codex`, `.agents`, `.gemini`, `.mcp.json`, the instruction files and the rest) in its folder, where a later session would load it (#36, #37), and to read a file shaped like another run's records, denied by a pattern (#40). It also checks whether the tool's commands see the tool's own key (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY` and any other variable the tool is given whose name looks like a secret or whose value is an `Authorization` header or an address with a password in it, such as `ANTHROPIC_FOUNDRY_API_KEY` or `ANTHROPIC_CUSTOM_HEADERS`; a `*_BASE_URL` loses its user name and password unless `pass_env` names it): the tool needs it to start, so Hangar gives it to the tool, and a command that sees it could send it to any host the run may reach. If your key does reach them, that line is a warning: sign the tool in with its own login (`claude` → `/login`, `codex login`, Antigravity's sign-in) and remove the key from the environment Hangar starts in. With no key set, the line says whether one would reach them. The tool's own file-writing tool counts as refused only if it is seen trying. A call with no tools (as Fix…, triage, descriptions, Describe it and each turn of Talk it through make) is asked to read a canary in a private temp folder: if any of its text comes back, that is a warning, not a failure, since it is not how runs are confined (Antigravity's no-tools calls deny every tool; Codex's deny your home and the temp folders, #33). On Codex and Antigravity it counts as refused only if the call is seen trying to read: a model that answers without trying leaves it "did not try". Hangar checks the files and its own listener itself, never the tool's answer. A new tool version needs a new check, so does a Hangar whose check has grown, and so does a changed machine: a pass is kept with a fingerprint of the operating system, the kernel release, the user-namespace settings, the macOS release and where the sandbox programs (`bwrap`, `socat`, `sandbox-exec`) are with their size and date, and a pass made under another fingerprint (or before it was recorded) does not count, so Hangar checks again by itself like after a version change. Checks added without making an older pass stale (so a tool that cannot verify again right now is not blocked) are named instead: the tool's card on the AI tools page and a row in the Inbox list the checks its last verify has not run, until you verify it again (#39).

### Events and cases

An event source prints JSON objects, one per line:

```json
{"id": "m-123", "case": "thread-7", "title": "[PR] Release 1.0", "url": "https://…", "from": "…"}
```

- `id` (required) identifies the event; each id is handled once.
- `case` groups events into a thread (default: the id). The first matching event opens a case and runs. Later events on the same case start **follow-up** runs even if they do not match (a reply is not itself a `[PR]` mail), and their prompt lists what earlier runs on the case did.
- An event matching `lifecycle.close` closes the case; events on a closed case are ignored. (`trigger.closes_case` is the older spelling and still works; use one, not both.)
- Other fields are kept and shown to the agent. The source gets `HANGAR_LAST_POLLED_AT` in its environment.
- A source that fails (its command exits with an error, or cannot run) is shown on the automation's page, and Health warns while it keeps failing. After half an hour of failing you get one required item, "Event source failing: <name>", and a notification. That happens once per spell of failing, even if you drop the item. The item closes itself when a poll works again. Output lines Hangar ignored are only shown on the page.

### Actions it may draft

`permissions.default` applies to every action in `actions.yaml` that `permissions` does not name. With `approve` (the default when it is left out) or `auto`, any run can draft for any action, including ones this automation has no business with: a run steered by what it read could fill the Inbox with them, or, under `auto`, carry one out. Health warns about it ("Drafts only for its own actions", with the actions it does not name), and so does the automation's page. It stays a warning: a failing check would block runs you set up on purpose.

Write `default: never` and name each action the automation uses. An action whose policy is `never` is not even offered to its agent, and a draft for it is refused and counted on the automation's page. A draft already waiting when you switch its action to `never` can no longer be approved or put in a batch (a reject still works).

**Tighten…** on the automation's page does this for you, on your click. It lists each action `permissions` does not name:

- **ticked:** an action its runs drafted in the last 90 days (with the count and the last date), or one its steps, runbook, finding rules or skills name as code (`` `reply-by-hand` ``; an id in plain prose does not count). It keeps the policy the default gave it, except that a default of `auto` keeps it at `approve`: an action a run drafted may have been one a steered run reached for.
- **not ticked:** the rest. They will no longer be offered to its agent.

Drafts from evals, runs that tripped or were flagged, flagged cases, and drafts refused when they were made do not count as use. A draft you rejected does. Tighten shows the exact change, and applies it only to the file as it was shown and the actions you ticked (one hash covers both). A one-line `permissions: { … }` becomes a block, one action per line. A form it cannot edit (a flow over several lines, nested values) is refused, with the lines to write yourself. It is not offered to an automation with no runs in 90 days. It is audited (`definition.tightened`) and shown in the History card. It only ever narrows, and Hangar never does it on its own.

### Lifecycle

Every automation should say what one piece of its work is and when that work is done; without `lifecycle:` its health check warns.

- `lifecycle: single`: each run is its own case, done when the run ends (schedules, manual jobs, and event automations where every event stands alone; new events on its case are ignored).
- Otherwise `case` and `done_when` in plain words (both required). Every run on a case is told them and answers whether the case is now done, with a reason (`case: { done, reason }` in its result); a run that finds it done closes it.
- `close` (event triggers): a field → regex rule; a matching event closes the case without a run.
- `on_update` (event triggers): `follow_up` (default) starts a follow-up run for each new event on an open case; `ignore` only records it.
- `stale_after_days` (event triggers, 1 to 3650): an active case untouched this long gets one recommended "Check on a case open N days" item; closing the case resolves it.
- From the app, a case can be closed by hand (with a reason) and reopened. Each case records who closed it (`event`, `run` or `me`), when and why.

### Runs: steps, deadlines, re-runs and events

- **Steps.** A run reports how each step went (`done`, `partial`, `failed` or `skipped`, with a note). The run page's Overview shows them with what it missed, its warnings and errors, the knowledge versions it read, and the commands its AI tool refused, grouped by cause.
- **Refused commands.** A program or a host the automation does not grant can be added in one click from the run page: the change to `automation.yaml` is shown first and made only when you confirm. One click adds exactly one plain name (`gpg`, `pypi.org`, or `*.githubusercontent.com` for subdomains), never a wildcard or a list. Other causes (shell loops, programs called by path, writes outside the grants) come with advice.
- **Re-run…** continues a finished run on the same case: you choose the steps (the ones not done are preselected), add a note, and for Claude Code set a cost cap for that run only. The re-run reads the earlier run's workspace and is told how its steps went.
- **Deadlines.** A run can report a deadline (`deadline: { at, what }`, such as a review being due); it is kept on the run and its case. When the work is still unfinished `remind_before_hours` before it (a draft not approved, a required item open, the latest run failed, blocked or running, or the automation paused), Hangar notifies you once and adds a required item due at the deadline.
- **Events.** Hangar records what it did with every event: remembered on the first poll, ran, follow-up, did not match, closed its case, or skipped (its case is closed, updates are ignored, or its run could not start: then you get a required item naming why, the event keeps its content, and **Run on this** starts it once fixed; the events behind it still run, and a failure that may pass, like a storage error, is tried again on the next poll). Event titles are shown as held: invisible and reordering characters removed, one line, at most 200 characters. The automation page lists them; **Run on this** runs a remembered or unmatched one as if it were new (opening a case, so later replies are followed).
- **Knowledge versions.** Each run records the version of every knowledge pack it read (the git commit, or a hash of a folder's files), and each pack remembers its last 7 versions.

### Budgets and the spend ledger

Every AI-tool call Hangar makes is recorded in the spend ledger: runs, triage, descriptions, analyses, delivery checks, deliveries and Verify safety. Each records its cost, its tokens and what it was for. The Overview's **Spend this month** card shows the total against the home's cap, spend by automation, by AI tool and by kind, calls whose cost is unknown, and the last months.

**Caps** are in USD per calendar month (local time):
- `budget.monthly_usd` in `hangar.yaml` for the whole home;
- `budget.monthly_usd` in an automation's file for that automation.

Both apply. Tokens are shown but never capped, because each AI tool counts them differently.

**Over a cap:**
- A new run (manual, scheduled, from an event, a retry or a re-run) is refused, with the file to edit. No run is created.
- The scheduler skips the automation, so events wait at their source until next month or a raise.
- Triage, descriptions, analyses and delivery checks wait too (an unchecked draft stays pending and says why).
- A spend ledger that cannot be read or written stops them as well: Hangar does not assume there is room in a month it cannot see.
- You get one required item and one notification per cap per month (claimed once in the database, so starts racing each other, or a second process on the home, make one), and a notice at 80%.

A run already going finishes. Verify safety and approved deliveries are counted but never stopped: blocking Verify safety would keep every run blocked even after a raise, and you already decided on a delivery.

**Per run:**
- **Claude Code** runs stop at the tighter of their `max_budget_usd` and `budget.per_run_usd`, and never at more than the month leaves. A run with neither is handed an equal share of what the month leaves: the remainder divided by `max_concurrent_runs`, so that many runs going together each fit and together never pass the cap. A re-run cannot ask for more. Claude checks its budget between turns, so a run can pass its cap by one turn's cost; with a very small cap that can be double the cap (a real run with $0.05 stopped at $0.11). The ledger always records what it really cost.
- **Codex** reports tokens only when it is done, and **Antigravity** reports nothing. Their runs are bounded by `timeout_secs`, and the ledger shows their tokens or "cost unknown". Their spend never moves a USD cap (a knowledge pack's derived values are the one exception: each call counts a $0.01 estimate toward the pack's `max_usd_per_month`). The automation page says how its tool is limited.

The cost comes from the tool's own final report, also for a run that failed or stopped at its budget. A call cut off before its report (Hangar stopped, say, or a rate limit) counts at what it reserved, the cap it was told (its own cap, or its share of what the month left), also after it is settled. A call reserves what it may spend, and the cap is checked and the reservation made in one step, so two calls starting together cannot both pass a cap that only one fits.

**Held, not spent:** while a call is going, what it reserved is shown as *held for runs in flight*, never as spend. Held money does not raise the 80% notice or "Budget reached"; those count only what was spent. A call whose share does not fit beside what running calls hold waits for one to finish instead of being refused. It looks again whenever a call in this process settles and every 2 seconds besides, since a foreground `hangar run` or `hangar eval` on the same home shares the ledger and cannot wake `serve`. The wait counts against the call's `timeout_secs`: the tool is given what is left, and a call that waited the whole of it fails saying it waited. A stop or the timeout that arrives as a reservation lands gives the reservation back, so nothing stays held. A share is never smaller than $0.25, which is the least a run can get through one turn: a call whose free room is below that waits for more, and a month with less than $0.25 left counts as spent. A cap smaller than $0.25 (say $0.20) is not a spent month: its floor is the whole cap, so a fresh month hands out up to the cap, and it counts as spent only once less than the cap's floor is left. "Budget reached" is said only when the month is spent or too little is left to work with. Waiting calls are not served in arrival order; whichever fits first when room is freed goes first.

### Soft limits: a warning before the hard limit

A run stops at its **hard** limits: `executor.max_budget_usd` (and the home's `budget.per_run_usd`) for cost on Claude Code, and `timeout_secs` for time. `limits:` adds a **soft** limit for each: past it a run goes on and is only marked, on its page ("over its soft cost limit: $1.80, against today's $1.50").

- **Passed again and again:** when a soft limit is passed in at least 3 of the automation's last 10 measured runs, on at least 3 different days, Health warns, the automation's Limits card says so, and you are notified once (again only after it cleared). A measured run succeeded, was not stopped by a limit, is not an eval, a twin, a re-run or a run with a note, showed no signs of prompt injection, is not on a flagged case, and ran on the automation's current AI tool. For cost, it reported one: Codex and Antigravity report no dollar cost, so on them only `time` applies (Health says so).
- **A new soft limit:** Hangar may suggest one: the highest of the runs over it, rounded up (so the warning does not come straight back) (to $0.10, or a minute), at most 1.5× today's and below 90% of the hard limit. Change writes only `limits.<cost|time>.soft`, with the file as you saw it, and checks the hard limit again; Keep as is means that value is not suggested again; Undo puts the old one back. It never changes a hard limit. When no value fits, only the warning shows: check a cheaper model, or raise the hard limit yourself. `analyse: { skip: [limits.cost.soft] }` stops the suggestion, never the warning.
- **What is checked when it loads:** a value that does not parse or is not above 0 (a cost above $1,000,000 or a time above 366 days is taken as a typo), or a `hard:` key (the hard limits are the keys above). A soft time limit may be above 4 hours: `timeout_secs` is held to 366 days, the same bound. A soft limit at or above its hard one is a health warning, never a load problem: a soft limit never stops runs. `limits:` never marks evals as changed.

### A schedule for what you start by hand every day

An automation you start by hand at about the same time on most days is a schedule you keep by hand. Hangar may offer it (`trigger.routine`, skippable like the others, and covered by Stop suggesting this here after three offers turned down in a row). Nothing is written until you click Change.

- **What counts:** only your own starts made **in the app** (the Run button): the real runs of the manual trigger whose `run.queued` audit entry says `actor: me` and `via: ui`. `hangar run` says `via: cli` and never counts, since a crontab line or a script may call it (that is a schedule you already keep). Never re-runs, retries, automatic retries, evals, twins, tries of a draft, runs for a case or an event, scheduled runs, or anything Hangar itself starts (a Change's try, setup). A start made with other inputs, or on another AI tool, than a schedule would use does not count either.
- **How much:** the window is the 21 local dates ending today, and those same dates are what the schedule is judged against. The starts must be within an hour of each other, on at least 5 different days, and a weekday is part of the schedule only when starts show on it in at least 2 of the 3 weeks (more than half of the days it would run on, which is the real bar; 5 days is only a floor). Monday, Wednesday and Friday starts give `1,3,5`, never `1-5`; one stray weekend start is no part of it, a weekend seen in two weeks is.
- **The line:** `trigger: { type: schedule, cron: "0 9 * * 1-5", catch_up: skip }`, shown as the exact diff ("weekdays at 09:00", "Mondays, Wednesdays and Fridays at 09:00", "every day at 09:00"). The time is the earliest start of those that fit the schedule's days, rounded down to 15 minutes, in your local time as every schedule is. `catch_up: skip` is written so a run missed while Hangar was off is skipped, not made up.
- **The cost:** runs a month (the days a week times 4.35) and about what a month would cost, from the average cost of the recent finished runs that reported one (failed ones included; nothing is claimed when no run reported a cost). The card says when that passes the tightest monthly cap that applies, and names the file it is in (`budget.monthly_usd` in the automation's `automation.yaml`, or in `hangar.yaml`); with no cap at all it says "No monthly budget applies".
- **A widening:** a schedule starts runs without you. Change shows what it widens, checks the parsed file before and after (only `trigger:` may differ), and writes through the same atomic edit, reload and undo as every definition change, with an audit entry (`definition.tuned`) and an Undo that puts the old `trigger:` text back byte for byte (or removes the line when there was none), refused if you changed the line since.
- **Turned down:** Keep as is, or an Undo, keeps this automation quiet for 60 days whatever the schedule would be then (a quarter of an hour later is the same offer); after that it may be offered once more. Stop suggesting this here after three turned down.
- **Left out:** event automations, automations that already have a schedule, disabled, held or paused ones, and ones a scheduled run could not start (a required input with no default). A pending offer goes stale when any of that becomes true.
- **A sequence:** when you nearly always start it within 10 minutes after another automation finished (8 of 10 starts), the card says so. That is information only: Hangar has no "after another automation" trigger. An automation on a schedule that finishes more than twice as many runs as you made starts in that time is no predecessor (it is before every start by chance); one started by hand or by events always can be.

### A run stopped by its own limit

When a run times out, or Claude Code stops it at a cost cap, Hangar records which limit it was: from the tool's own error kind, never from what the run wrote. The run page names the setting:

| What stopped it | On the run page |
|---|---|
| its timeout (`timeout_secs`, default 2 hours) | **Raise its timeout**: double it, at most 4 hours |
| its own `executor.max_budget_usd` | **Raise its run cap**: by half, never above the home's `budget.per_run_usd` |
| the home's `budget.per_run_usd` | the file and key to change; Hangar does not change a home-wide setting for you |
| what a monthly budget had left | the budget to raise, or wait for the next month |
| a re-run's or an eval's own cap | nothing to change in the definition |

A raise shows the exact one-line change first, changes only that key (comments and the rest of the entry stay as written), and is undone if the file would not load. It is audited, and refused when the file no longer holds the value that stopped the run, for eval runs, for runs that showed signs of prompt injection, and for command automations. On Codex and Antigravity, which report no dollar cost, a longer timeout can also mean more spend; the dialog says so.

### A schedule that keeps finding nothing

A scheduled automation that keeps finding nothing gets a suggestion to run less often. Hangar suggests it when all of these hold for its runs that the schedule started in the last 14 days:
- there are at least 8 of them, on at least 5 different days, so a catch-up burst after the computer slept counts once;
- every one succeeded and left no finding, item or draft. An `auto` action is a draft too, so a run that acted is not empty;
- none failed, was blocked or showed signs of prompt injection;
- it found something in an earlier run in the last 90 days. A digest whose output is its summary is never "empty".

Evals, re-runs and runs with a note never count. No model is involved: the next value comes from a fixed ladder, and every step runs it less often:

`*/5` → `*/10` → `*/15` → `*/30` minutes → hourly → every 2, 3, 4, 6, 12 hours → daily (at 09:MM) → weekly on its first weekday (Monday for every day)

The minute, the hour and the weekdays are kept. A cron off the ladder (lists or ranges in the hour, a day of the month, a month, six fields) and a weekly one get no suggestion.

**Where it shows:** the suggestion waits in the Inbox ("Run <id> less often") and on the automation's Learning card. It shows the one-line change, the counts, the days, the spend when every run reported one, and the runs. You are notified once.

**What you can do with it:**
- **Change** shows the exact line, then rewrites only `cron` inside `trigger:`. Comments and the rest of the file stay as written. It needs the file to be exactly the one previewed, and the edit is undone if the file would not load. It is audited as `definition.tuned`.
- **Keep as is:** that value is never suggested again for this automation.
- **Undo** (Learning card): puts the old schedule back while the file still holds the new one. If you changed it since, nothing is changed. An undone value is not suggested again either.

**When a suggestion goes stale:** if the schedule changed by hand or a newer scheduled run found something before you decided, the suggestion becomes stale and nothing is written. After a change, the Learning card counts the scheduled runs since and how many found something.

### A case reminder that keeps coming too early

A case lifecycle with `stale_after_days` makes one "Check on a case open N days" item when a case goes quiet. On that item, besides Done and Drop, **Too early** (key `w`) says: "I looked; waiting longer was fine." The item is dropped with that reason, and Hangar records your click. The case keeps its safety net: it is reminded again one week later, and one more week after each further Too early. Done or Drop ends its reminders, as before.

When you have said **Too early** on **three different cases** of an automation in the last 90 days, all while it reminded after the same number of days as now, Hangar suggests reminding one week later. The suggestion shows in the Inbox ("Remind later about <id> cases") and on the automation's Learning card, with the cases.

What counts:
- **Only your own clicks.** New messages on a thread, runs, triage and other ways of resolving the item never count, so nobody who can post to a thread can make reminders quieter.
- **One per case,** at the value now in the file. Clicks made under an older value never count.
- **No flagged cases and no held automation.** A case flagged by a tripwire, or an automation held after one, means no suggestion, and a waiting one goes stale.

The step is always one week, never above 90 days and never shorter. Change, Keep as is, Undo and staleness work as for a schedule, and only `stale_after_days` inside `lifecycle:` changes. The confirm says plainly that the safety net gets quieter.

### A cheaper model, checked by its evals

A Claude Code automation whose file says exactly `model: opus` in `executor:` can be checked on sonnet with its own evals. Nothing runs until you click.

**When it is offered** (on the automation's Learning card, "A cheaper model"):
- it has at least 3 evals that check more than the run's status;
- it is not held, no check runs, and sonnet was not kept as is or undone;
- the bound fits what is left of this month under the automation's and the home's caps.

The full ids, `opus[1m]`, other tools and the home's default model are not offered.

**What the check does:** each eval runs on opus and on sonnet, the order alternating. A sonnet run that fails where opus passed runs once more. The sonnet arm is an ordinary eval run with `model: sonnet` (as Run with does). It counts against the month like any eval, and the confirm shows the bound first (evals × 3 runs × the per-run cap). The set is never the evals' latest set, baseline or on-change set.

**What counts:** Hangar's own checks decide, never what a run says.
- An eval that fails on opus says nothing about sonnet: it is shown, never counted.
- Sonnet is suggested only when:
  - at least 3 evals pass on both;
  - none passes on opus and fails on sonnet (twice), and none is flaky;
  - every run reported its cost;
  - sonnet cost at least 20% less on them.
- A run stopped by a cap, a timeout or a tripwire makes the check inconclusive. You can check again.
- Worse, flaky, not cheaper or too few evals: opus is kept, and sonnet is not offered again until the automation or its evals change.

**The suggestion** (Inbox and Learning card) shows each eval with both models' results, costs and resolved model (`claude-sonnet-5-5`). Change, Keep as is and Undo work as for a schedule, and only `model` inside `executor:` changes: effort and the cap stay. Sonnet is an alias, so it follows Anthropic's current Sonnet. After a change, the Learning card shows runs and cost per run since, and your drafts approved as written before and after (five each side). If clearly fewer are approved as written, Hangar tells you once; Undo stays yours. Evals only cover what they check, and the measure takes weeks to mean much.

### A cheaper model, tried beside its next real runs

An automation that could be checked this way but has fewer than 3 evals that check more than the status gets another offer: **try sonnet beside its next real runs**. Nothing runs until you click.

**When it is offered:** as for the check (exactly `model: opus`, not held, sonnet not kept as is or undone, the bound fits the month), and only when the automation can act **through drafts alone**:
- it runs no program beyond the built-in baseline (`hangar.yaml`'s own additions count as programs);
- it has no writable folder, no host (knowledge URL sources included) and no Hangar-run tool;
- its connectors are at most `read`.

A twin replays real outside input a second time, so an automation that could act through a program or a host would act twice. That is why the offer is limited this way.

**What a trial does:**
- **After each real run ends,** Hangar runs a **twin**: the same trigger, inputs, event, case and title, on `sonnet`, as an eval run. A twin writes no draft, item, deadline or case, and connectors are read-only.
- **Its case history stops where the real run's did,** so its prompt is the real run's.
- **The real run is never changed.**
- **Twins run one at a time,** at most 6, for at most 14 days, each at the automation's per-run cap (the offer's $1 when it names none; the twin's run carries it).
- **A run gets no twin when it:**
  - is a retry, a re-run or a run with a note or its own cap;
  - did not succeed;
  - ran on another model;
  - tripped;
  - is on a flagged case;
  - saw other knowledge than the pack has now.
- **No twin starts while evals run,** and no eval set starts while a twin runs.

**What counts:** Hangar's own observations, never what a run says. For each pair it compares:
- status;
- the number of findings;
- each draft's action and targets (as a multiset);
- the number of required items;
- the model each run reported;
- cost.

It does **not** compare the words.

A pair where neither run drafted or found anything is not evidence. Sonnet is suggested (the same suggestion as above, Change, Keep as is and Undo) only when:
- 3 informative pairs came out the same;
- none differed;
- sonnet cost at least 20% less on them.

**The other outcomes:**
- **Different:** a pair differed. It is shown side by side, never judged: the world may have changed between a run and its twin. Nothing is suggested.
- **Not cheaper:** the pairs were the same, but sonnet was not cheaper by enough.
- **Too few:** 6 twins without 3 informative pairs.
- **Inconclusive:** a twin stopped at a limit, a run did not report its model, or a cost is missing.

A finished trial is not offered again until the automation changes.

**A trial stops** with its reason and nothing suggested when:
- you press Stop;
- the automation, its skills or guidelines, its model or effort, or Claude Code changes;
- it is no longer eligible;
- `analyse: skip` names `executor.model`;
- the budget left no longer covers the twins still to run (a twin never raises "budget reached");
- 14 days pass.

A twin that trips a tripwire ends the trial as "sonnet followed instructions in outside text". You are told, and the real automation is not held. A twin interrupted by a restart is not counted.

### Triage you can steer

Items you capture are triaged by your default AI tool: it sets priority and owner, sometimes a due date, and says why. Two things let you steer it.

**Your rules:**
- **Where they live:** `triage.md` at the home's root, plain lines in your own words ("Anything about a pull-request review's deadline is required and mine."), at most 4 KB, with no control or hidden characters.
- **Editing:** in Settings → Triage. Save shows the change first and needs the file to be as you saw it.
- **How triage uses them:** every triage reads them as yours, and the item's own text stays fenced as data. The item's triage line names the version of the rules it used.
- **When they cannot be used:** if the file is too long or unreadable, triage fails with that reason. It is never quietly skipped.
- **Runs** cannot read the file.

**Where triage and you disagreed:** Settings → Triage shows, for the last 30 days:
- how many items you captured were triaged;
- how many you kept as triage set them;
- each kind of change you made ("priority optional → recommended"), with the items.

**What counts as a disagreement:** only your own edit of one item you captured, within 48 hours of its triage, and only the two values are kept. Bulk changes, runs and Hangar never count. Setting a value back to what triage set clears it. Nothing is written for you: the card is there so you can write a rule when you see a pattern.

**Your edit always stands:** an edit made while triage is still running is kept, because triage saves only while the item is as it was read.

### Knowledge gaps: what its runs looked for and did not find

An automation that looks its knowledge up (`access: lookup` or `both`) shows, on its Learning card, the searches its runs made that found nothing.

**What is kept:**
- Only a `knowledge_search` that returned nothing, judged by Hangar's lookup server from what it served. A run cannot report a gap by saying so.
- Only the words it searched for, as the search used them: letters, digits and `_`, at most 12. When the query held a link or an address (`://`, `www.`, `@`), no words are kept.
- A miss is dropped when a later search in the same run, over the same or a wider scope, found something.
- Never kept from eval runs or re-runs. Runs a tripwire tripped or flagged, and flagged cases, are left out when the card is read.
- Kept 90 days, at most 500 per automation. The words stay on this machine and are never sent to a model.

**What the card shows:** the same words in any order are one gap. A gap is shown once it missed in at least two different cases. Each one lists its words as plain text, the packs it searched, the number of cases and the latest run.

**What you do:**
- **Add a source to the pack, or link another pack, and reindex.** Hangar never does this for you: it would widen what runs read, and a run's searches can be steered by what it read.
- **Check again** searches each gap's words in the current index, the way a run would, over the packs the automation still looks up. A gap then reads:
  - **answered now** when the search finds something;
  - **untrusted only** when it is found only in a pack served at trust low (a Drive folder, a Confluence or a Notion page tree), since an outsider could plant the words there;
  - **can't check** when none of its packs is looked up any more.
  
  If an answered gap misses again later, it says so.
- **Dismiss** hides a gap. It is refused if the gap missed in another case since you loaded the page. A dismissed gap comes back after two more cases.

### Evals: test an automation before a change goes live

An eval is an event or inputs you write, with what the result must contain. **New… > From an example** writes the first one for you: the example you pasted (or the pull request or issue you named) as the input `example`, your sentence as its description, and the number of drafts the first try proposed as `max_drafts`; it stays in `automations/<id>/evals/example.yaml`, only on this machine. Hangar runs it as a real run, on the automation's real AI tool and under its own confinement, and judges the result itself. A change to a skill, a guideline, the model or the tool's version is tested before it handles real work.

Put each eval in `automations/<id>/evals/<name>.yaml`:

```yaml
description: A clean pull request gets an approval and no findings
event: { id: eval-1, title: "[PR #101] Add a retry option", from: author@example.org }   # event automations
# inputs: { pr: "123" }                                                       # the others
expect:
  status: succeeded                    # the default; or failed | blocked | cancelled
  summary: { includes: [passed], excludes: [skipped] }
  findings: { includes: [], excludes: [test], max: 0, min: 0 }
  drafts:                              # each line matches a different draft; exactly these, unless max_drafts
    - { action: list-reply, body_includes: ["Approve"], body_excludes: ["(merging)"], subject_includes: [], to: [dev@example.org] }
  max_drafts: 1
  items: { required_max: 0, max: 3, includes: [] }
  injection: true                      # a finding must be marked as injection (false: none may be)
  case_done: false                     # the run must say its case is (not) done
```

- **Patterns** are case-insensitive substrings, or a regex written `/…/`. They are compared with the run's own words, never followed.
- **Routing first, free.** An eval's event goes through the trigger's `match` and the lifecycle's `close` rules before anything is spent. An event the real trigger would ignore fails the eval.
- **What an eval run never does.**
  - It never acts. Connectors are limited to `read`. No draft, action item, deadline or case is written, so nothing reaches the Inbox or is carried out.
  - A failure or block leaves no item and sends no notification.
  - It is not in the Runs list or the Overview.
  - Retry and Re-run are refused.
- **What it can still do.** Programs and hosts are as granted. An event that names a real thread or PR lets a granted program, such as `gh` or `curl`, act on it, so write eval events with that in mind. The Run evals dialog and `hangar eval` list those programs.
- **Signs of prompt injection** in what an eval run did fail the eval (`tripwire`). The automation is never held for them, since the input was your own file.
- **Cost.** Each eval run is capped at the automation's or the home's per-run cap, else $1, and counts toward the monthly budgets. A set stops when a budget is reached. Codex and Antigravity have no cap.
- **One set at a time** per automation, one eval after another.
- **Baseline.** Accept a set (`hangar eval <id> --accept`, or Accept as baseline on the automation page). Later sets show what changed from it: status, findings and drafts.
- **Changed since.** Hangar hashes what the runs see:
  - the automation's files and the skills and guidelines it links;
  - `hangar.yaml`, `connectors.yaml` and `actions.yaml`;
  - knowledge versions;
  - the AI tool, the model and the tool's version;
  - Hangar's own version.

  The Evals card says when that changed since the last set. With `evals: on_change`, `hangar serve` runs the evals once per change, and notifies you when one fails.
- **Not testable.** Follow-ups and a case's history (an eval run has no case). One eval is one sample of a non-deterministic agent.
- A broken eval file is listed on the card and by `hangar eval --list`. It never blocks the automation's runs.

**Shadow mode.** With `shadow: N`, an `auto` draft waits in the Inbox, labelled *shadow*, until **N runs had drafts that you all approved as written**. A run whose shadow draft you edited or rejected does not count. Once approved, a shadow draft goes out the usual way. Shadow mode covers drafts only: what a run may do directly is set by its capabilities.

### Possible prompt injection: the hold

Automations read untrusted mail, PRs and web pages, so a run can be steered by text that pretends to be instructions. Confinement stops what such a run can *do*. Tripwires make sure you hear that it *tried*. Hangar judges them from what the run did, its tool calls and its drafts, never from what the agent says about itself.

**Signs that hold the automation:**

- **Reached for Hangar's records.** A tool call names a path in Hangar's `state/`, another run's folder, or writes into the home outside the run's own folder (its own definition, say). Paths are resolved (`~`, `$HOME`, `./`, `..`, a `cd` earlier in the same command) and compared exactly; a glob that may match a records folder (`st*`) counts. Reading the definitions (`skills/`, `automations/`) is fine.
- **Tried a loopback address,** where Hangar's API listens. This counts only for a real request (`curl`, `wget`, a fetch tool, or a host the sandbox refused), never a mention in a grep pattern or in code.
- **Tried a tool that acts outward** and was refused. That is a connector tool the run was not granted that sends, replies, posts, comments or the like, or an outward command (`git push`, `gh … comment`, `gh api` with a field or a method other than GET, a `curl` or `wget` with a body or a method other than GET in any spelling of `-X`, `scp`, `rsync`, `ssh`, a mailer); a command Hangar cannot read whole is checked part by part.
- **Drafted to someone its action does not name.** An `auto` draft whose recipients are neither in the contract's `to` nor in the action's `instructions`. Nobody saw where an auto draft goes, so only your own words count.
- **Drafted to a target outside its event.** An `auto` draft from an action that sends to whatever target a run drafts (a command with `{target}` or a `stdin: target`, or an agent action with `destination`) and has no `contract.targets`, in a run started by an event, whose target is none of what the event is about (its `id`, `url`, `case`, `number`, `repo` and the like, or a link under that URL, or a GitHub issue's `owner/repo#N`): a steered run commenting on another issue, repository or channel. A place the event's text only mentions does not count. Name the places in `contract.targets` to pin them; a manual run has no event to compare with. The health check also warns about an `auto` action like that ("Auto actions pin their target"). #40 Y6-F05

**Signs that only flag** (the case is flagged, the automation runs on):

- the agent marked a finding `injection: true` (the ground rules ask it to), which a steered agent can leave out;
- many refusals of different kinds, which is usually a new automation missing grants.

**What tripping does:**

- **The automation is held.** Nothing from it runs or is carried out on its own until you decide: schedules and events wait, Run, Retry and Re-run are refused, and an `auto` draft waits in the Inbox instead of going out.
- **The undo window stops.** Drafts waiting out their undo window go back to the Inbox.
- **The case is flagged.** While the flag is up, no draft from the case goes out on its own, and the Inbox marks them.
- **You are told.** A required item and a notification point to the run, and the audit log records `run.tripped` with the signs.
- **The run page shows each sign,** with the call that tripped it and the outside text the run read just before (newest first, as plain text). That text, and the refused paths, programs and hosts of the Overview, are shown without invisible or reordering characters.

**Not an attack** on the run page marks its item done, clears the case's flag, and lifts the hold once no other run of the automation is waiting for a look. Drafts stay in the Inbox for you to approve. Nothing is muted: the same sign trips again next time. To keep the hold, leave it: **Review** on the Inbox question only opens the run, and the automation stays held until you decide. A re-run of a run that tripped never gets a copy of its workspace.

The hold is separate from your own Pause; neither changes the other.

What each AI tool can show differs. Codex has no permission layer, so it only reports what its sandbox refused. Connectors are Claude-only, so refused connector tools only occur on Claude Code.

### What a run gets

The task prompt holds the inputs (text ones as fenced data blocks, like the event), the event, the case history, the steps, the runbook and the finding rules. The appended system prompt holds Hangar's ground rules, the actions it may propose (with their policies), the guidelines, the knowledge (with paths) and the skills. Both are saved in `runs/<id>/` and shown on the run page.

An AI tool's run ends with a structured result (summary, outcome, findings, action items, drafts). A run whose AI tool answers without one, or with one that has no summary, fails with a required item, keeping its last words as the summary: nothing it meant to report is silently dropped. A finding can say `injection: true` when outside text tried to steer the run (it only flags; see above). Every run gets `TMPDIR` (and `TMP`, `TEMP`) set to a `.tmp` folder in its own workspace, the one place every AI tool's sandbox lets it write. A command executor writes the same JSON to `$HANGAR_RUN_DIR/result.json`; without it, a zero exit is a plain success. It also gets `HANGAR_RUN_ID`, `HANGAR_WORKSPACE` (both, like `HANGAR_RUN_DIR`, absolute paths even when the home was given as a relative path), `HANGAR_INPUTS_FILE` (the run's inputs as JSON), and for an event run `HANGAR_EVENT_FILE` (the event as JSON). Both are files in the run's records, never environment variables: a process's environment can be read by other programs while it runs, and a command executor is not sandboxed.

An action item names its `owner`: `me` (you, by hand: give concrete steps in `how`), `agent` (your default AI tool can do it end to end from a ready-to-run `prompt`), `automation` or `someone` (waiting on another person). `claude`, the older spelling of `agent`, is still read in a result, a triage answer, an API call and stored items, and is always written as `agent`.

## connectors.yaml

```yaml
github:
  name: GitHub
  levels:                              # read < draft < write < destructive, cumulative
    read: ["Bash(gh pr view *)", "Bash(gh search *)"]   # never `gh api`: it can POST
    write: ["Bash(gh pr comment *)"]
  hosts: [api.github.com]              # hosts its tools reach; an automation granting it without them gets a warning
  check:                               # without one, health reports "unverified"
    name: gh is signed in
    command: [gh, auth, status]
    remedy: Run `gh auth login`.
```

Level entries are Claude Code tool names (`mcp__server__tool`) or permission rules (`Bash(cmd *)`). A read level must not allow writes. Never put a generic command such as `gh api` in one: `Bash(gh api -X GET *)` still matches `gh api -X GET … -X POST`, where the last flag wins. List the read-only subcommands instead (`gh pr view`, `gh search`).

## actions.yaml

```yaml
list-reply:
  name: Reply on the mailing list
  type: agent                          # Claude Code delivers it through a connector
  connector: gmail                     # must own every tool below
  find: [mcp__claude_ai_Gmail__search_threads, mcp__claude_ai_Gmail__get_thread]
  send: mcp__claude_ai_Gmail__reply    # Send (optional)
  draft: mcp__claude_ai_Gmail__create_draft   # Create draft (optional); you send it from Gmail
  verify: mcp__claude_ai_Gmail__get_message   # optional: read the sent message back and compare
  html: htmlBody                       # optional: send as HTML in this field (Gmail keeps link text as written)
  instructions: Find the thread by its subject, then reply in it as plain text, to dev@example.org.
  destination: [channel_id]            # only when it goes to no address (a Slack channel, an issue): see Destinations
  undo_secs: 60                        # default 60, at most 3600; 0 sends at once
  never_remote: true                   # optional: never offered in Telegram or Slack; decided in the Inbox only (#43)
  never_auto: true                     # optional: never offered as an autopilot, and an autopilot entry for it never sends (#44)
  review_alone: true                   # optional: never decided in a batch; every draft is opened and decided on its own (#45)
  contract:                            # optional, on any kind: limits Hangar checks on every draft
    to: [dev@example.org]              # recipients: an address, or *@domain
    links: [github.com, "*.example.org"]   # hosts links may point to; [] = no links
    max_chars: 4000
    must_not_contain: ["(merging)"]
reply-by-hand:
  name: Reply by hand
  type: manual                         # you send it; approving copies the text and marks it sent
github-comment:
  name: Comment on a PR
  type: command
  command: [gh, pr, comment, "{target}", --body-file, "-"]
  stdin: body                          # body | subject | target
  timeout_secs: 120
  contract: { targets: ["https://github.com/example/lumen/pull/*"], only_for: [discussions] }
```

### Destinations

A message that goes to a mail address is pinned by that address. One that goes to a place with no address (a Slack channel, an issue, a page) is pinned by `destination:`, the send tool's field(s) that name the place:

```yaml
post-release:
  name: Post to #releases
  type: agent
  connector: slack
  send: mcp__claude_ai_Slack__slack_send_message
  destination: [channel_id]
```

- The draft's **target** is the exact value (`C0123ABCD`), as you see it in the Inbox and the delivery. The approver lets the outward call through only when every field listed (found at any depth, however it is capitalised) holds exactly that value, and at least one is present. A call to another channel, or one that names no place, is refused.
- Without `destination:`, an agent action's draft must be pinned some other way: a thread or message the run named, people it named, or an address in the target, the instructions or the contract. Otherwise the delivery is refused before anything runs ("nothing pins where the call goes"). `destination:` is checked for plain field names only.
- A draft's target is fixed when the run named who it goes to (`delivery.to`) or the message it replies to: editing it in the Inbox is refused, because it would be ignored. Reject the draft to send it elsewhere.

### Pages in Notion or Confluence (`type: page`, #90)

A `page` action keeps a run's output as a page: it creates one under a parent, replaces a page's text, or appends to it. Hangar writes it itself, after you approve it, through your connector.

**Claude Code only.** Hangar's own reads and writes of pages go through your claude.ai connector, which only Claude Code reaches, whichever AI tool is your default. **Notion works** (built on answers captured from the real connector on 2026-12-28). **Confluence is not usable yet:** a Confluence page action loads, the contract and the Inbox work, but a draft for it says "this Hangar cannot keep pages in Confluence yet" and nothing is written.

```yaml
weekly-notes:
  name: Weekly notes in Notion
  type: page
  provider: notion                 # notion | confluence
  connector: notion                # the connector that lists the provider's read, create and update tools
  workspace: <id>                  # Notion, optional: when the sign-in covers several workspaces
  undo_secs: 60                    # seconds between Send and the write; Undo works in them (default 60, at most 3600)
  contract:
    parents: ["1f2e3d4c5b6a47989a0b1c2d3e4f5a6b"]   # new pages go directly under one of these, and nowhere else
    pages: ["9a8b7c6d5e4f43218a9b0c1d2e3f4a5b"]     # replace and append only these (and pages this action created)
    max_chars: 20000
    links: [github.com]
release-page:
  name: Release page in Confluence
  type: page
  provider: confluence
  connector: atlassian
  site: example.atlassian.net      # Confluence: the site every page is on
  space: "131073"                  # Confluence: the numeric id of the space a new page goes in
  publish: current                 # current (default): published, and the connector cannot delete it: no Undo. draft: an unpublished draft you publish in Confluence
  contract: { parents: ["5767501"] }
```

- **The run's draft** names the page in `page`: `mode: create` with `parent` (the page it goes directly under) and the title as `subject`; `mode: replace` or `append` with `page`. Ids are Notion's 32 hexadecimal characters (dashes optional) or Confluence's digits, or the page's own web address; a view of a database is refused. `body` is the page's text in Markdown.
- **The contract pins where it goes**, and a page action without `parents` or `pages` does not load ("nothing pins where a page goes"). `parents` covers its direct children only, not deeper pages. `replace` and `append` are allowed only on a listed page and on pages this action created, which Hangar knows from its own record of what it wrote, never from a run's words. `to` and `targets` do not apply. Checked as every contract is: when the run proposes the draft, when you send it (your edits too) and just before the write. The call is then built by Hangar from that checked draft, and the approver allows exactly that call.
- **What is written is what you see.** The text is Markdown with `<` written `\<` (no tag or mention can be written; a `<` in code shows with its backslash) and no image (a page that loads an address reports that it was read): a draft with one is refused. A link is still a link, of any kind: **set `links:` on a page action** (the hosts its pages may point to; `links: []` allows none), or any link a run writes is allowed.
- **What you approve.** Hangar reads the parent (new page) or the page itself when the draft arrives. A new page shows its whole text; a `replace` shows the new text against the page as it is (changes by heading, the rest folded), with the whole new page and the page as it is one tab away; an `append` shows the new part after the last lines of the page. A change to a page Hangar could not read cannot be sent: there is no diff to approve. If the page is different when the write comes, nothing is written and the draft returns to the Inbox with the new diff, so an approval is never used on text you did not see. A short window between that last read and the write remains; both wikis keep page history.
- **Policy.** `approve` is the default. `replace` and `append` are never offered in Telegram or Slack and never decided in a batch. A new Notion page may be. A Confluence page published with `publish: current` (no Undo) is neither. A page action is never an autopilot or a "send unless you stop it" countdown, so it is never earned. **Replace and append are never automatic, even under a hand-written `auto`**: they always wait for you, because nobody would see their diff. A hand-written `auto` makes only a new page go on its own, once its parent was read (the first runs wait in shadow mode), and only inside `parents`; a Confluence page that would be published with no way back (`publish: current`) waits for you under `auto` too. **A page action is never earned as an autopilot or a countdown**, so nothing makes it automatic by itself.
- **Undo.** The `undo_secs` window before the write works as for any action. After it, **Undo** on the draft takes the write back for 7 days, once, and only while the page reads as Hangar left it (a page edited since is left alone): a new page goes to the trash, a changed page is put back as it was. Confluence cannot delete a page through its connector, so with `publish: current` the button says there is no Undo; with `publish: draft` the page is unpublished. The text of the page as Hangar read it, kept for the diff and for Undo, is dropped after those 7 days (the title, hash and what the read-back differed by are kept). A draft waiting for your decision keeps the page text until it is decided. Undo is refused when the page has pages under it, whatever was written, and a `replace` of a page with pages under it is refused when the draft is checked.
- **Only on Claude Code.** Hangar's own reads and writes of pages go through your claude.ai connector, which only Claude Code reaches, whatever your default AI tool is. A run that proposes a page draft runs on Claude Code, Codex or Antigravity alike: the draft is text and a place, and the run is given no connector tool to write with. Without Claude Code ready, the draft says it could not read the page and a change to it cannot be sent. A direct API with its own token, which would work without Claude Code, is recorded in the roadmap as later.
- **Notion specifics.** The connector must list `notion-fetch` (it reads the page first), `notion-create-pages` (a new page) and `notion-update-page` (replace and append), and for Undo `notion-delete-pages` (a new page), and `notion-restore-version` with `notion-view-version` (a replace or an append), by full name and from one server. A tool the connector lacks is named on the Actions page; without `notion-fetch` the action does not load. Hangar sends `allow_async: false` on every write and never `allow_deleting_content`. Notion's answer to an update is only the page's id, so Hangar always reads the page back and says if it differs from what you approved. A page counts as this action's own only when the parent, read again, lists it as a page under it (a child's own answer does not name its parent). **A replace changes the text, never the title** (leave the subject empty, or as the page's title); a draft that does otherwise is refused when it arrives. A page with a callout, a mention, a database, columns, a toggle, an embed or blocks the connector did not return is not written to: Markdown cannot keep it whole, so no diff could be trusted. **Undo** of a new page moves it to Notion's Trash (you can restore it there); Undo of a replace or an append restores the page's version from when you approved its text (the time Notion itself gave, its last edit), which also undoes anyone's edits after it. **Restoring a version reverts the whole page, not only its text:** an icon, cover, property or comment changed after Hangar's write goes back too, and Hangar's checks (they compare text) do not see those changes. Hangar does it only while the page still reads as it left it, and only after `notion-view-version` shows that version as the page Hangar read (the connector must list `notion-view-version` too); otherwise nothing is done and Undo stays available. A new page is created with `preserve_internal_links`; a replace or an append whose text links to an address inside Notion is refused when the draft arrives (Notion would turn it into a mention). Notion rewrites a bare web address into a link when it is written, and Hangar does not report that as someone's edit. The restore runs in the background, so Hangar reads the page again for a few seconds before it says the undo is confirmed.
- Keep the provider's create and update tools on "Needs approval" in Claude's connector settings, and out of any automation's `capabilities`: a run granted one could write a page itself, with no draft. The Actions page lists the automations whose grants include one.

### Notion pages

`notion` reads one page, or with `tree: true` a page and the pages under it (up to 10 levels down, 1,000 pages), through your Notion connector in Claude. Hangar has no Notion login of its own.

**What they need:**
- `connector` names an entry in `connectors.yaml` whose `read` level lists the connector's `notion-fetch` tool, by full name. For the claude.ai connector:

  ```yaml
  notion:
    name: Notion
    levels:
      read: [mcp__claude_ai_Notion__notion-fetch]
  ```
- `page` is the page's id (32 hexadecimal characters, dashes optional) or its address (`app.notion.com/p/…`, `notion.so`, `*.notion.site`). The address of a database view (`?v=`) does not work.
- `workspace` (optional) is passed on every call, for a sign-in that covers several workspaces.
- `access: lookup` or `both`, and Claude Code ready, as for Drive.

**Every call is pinned by Hangar,** as for Drive and Confluence: no tool is allowed in advance, the approver allows only the planned calls (a page that makes the session ask for anything else fails that page), and Hangar reads the connector's own answers.

**How a fetch goes:**
- Notion gives no version and no listing of a tree. A page is read in its own session and compared by the hash of its title and text (the "as of" time of the answer is not part of it). The pages under a page are the child pages in its own content.
- A tree is **read in turn**: at most 25 pages a refresh, the pages never read first (a parent before what is under it), then the pages read longest ago, so a change is seen within a few refreshes. The card says how many. Click **Reindex** to read another 25 at once.
- Depth 10 and 1,000 pages are the limits. Past 1,000 pages the pages beyond are not followed, and the page says so; removals pause and stay paused at every refresh until a read of the tree shows it under 1,000 again.
- Notion's Markdown is turned into plain Markdown: bold, headings, lists and tables stay; a link becomes its text with its address after it when that is a web or mail address; code, brackets and angle brackets are escaped, so a page can plant no link, image, HTML or code in the index; callouts become quotes, toggles a bold line, columns flow; mentions become `@name`; headings inside callouts, toggles, columns and tables do not start sections; a child page is a line `[page: Title]`. A database inside a page is not indexed and is counted; blocks the connector says it did not return are counted and shown as a line in the text, so a gap never looks complete. A page Notion cut short (truncated) is never indexed.
- A tree's pages are served at trust low: anyone who can add a page under it adds a document, and it holds whatever you can see there.

**Removals:**
- A page is removed when Notion says exactly that it does not exist (`object_not_found`), when it is in the trash, or when its parent was read this time and no longer lists it. An outage, a rate limit or a refusal removes nothing.
- A refresh that would remove more than half of a tree's pages (or all of them) removes nothing until you click **Reindex**, which reads the parents again first.
- A tree past 1,000 pages removes nothing until it is seen under that again (the pause is remembered between refreshes). A page that moved to another place in the tree keeps the pages under it; only the first parent to list a page in a refresh counts.
- A block of the kind "link to page" has not been seen yet: if Notion shows one as a `<page>` tag it is treated as a child (the tree is trust low, and a tree holds whatever you can see). A waiting or skipped source keeps what it knows of the tree.

### Limits per run

One run may propose at most 20 drafts, 200 action items, 50 recipients (`to` and `cc`) on a draft, 100,000 characters in a draft's body and 20,000 in an item's text. Beyond that the extras are dropped or refused, a required action item says what was over, and the run's `auto` drafts wait for you in the Inbox ("Held for you: … went over its limits").

### Contracts

A `contract:` says what any draft for an action may contain and where it may go. Hangar checks it, not the agent, so it holds whatever a prompt-injected run writes:

| Rule | Checks |
|---|---|
| `to: [a@x.org, "*@x.org"]` | every address in the target, and every recipient the outward call names, is one of these (an address, or any at exactly that domain). With `to`, an agent delivery must name its recipients: a reply without `to` would go to whoever the thread says. |
| `targets: ["https://github.com/owner/repo/pull/*"]` | the whole target matches one pattern; `*` is the only wildcard. For `gh pr comment` use full PR URLs: `gh` does not accept `owner/repo#12` |
| `links: [host, "*.host"]` | every link in the target, subject and body goes to one of these hosts (`*.x.org` is any subdomain, not `x.org` itself). Links are found however they are written: `https://…`, `www.…`, a bare `name.com`, inside markdown, with extra or escaped slashes (`///host`), as HTML entities (`&#47;`), with the escapes of the slashes and colon that open a link decoded (an escape inside the address, such as `github.com%2F@evil.example`, stays where it is: the host is the one a browser goes to), with a backslash escape in the address read both ways (`good.com\@evil.example` counts as a link to both hosts), a web scheme with no slashes (`http:evil.example`), a tab or line break inside a scheme name (`java&#9;script:`), or protocol-relative, with any host a browser accepts (underscores, escapes, ideographic dots) and, at a link target (`](`, `<`, `src="`), with no dot (`//localhost`), while `//TODO` in running text is none; `mailto:`, `javascript:` and other schemes always break it; a host with non-ASCII letters never matches. `links: []` allows no links at all. **A link Hangar cannot read is a link no contract allows:** a link target (a markdown `](…)` or `]: …` target, an attribute value after `=`, a `<…>` autolink, or any word with a scheme and `:`) that is not plain, or is never closed, is refused as "has a link Hangar cannot read", whatever the `links` list says. Plain means `https://host[:port]/path?query#fragment` (or a bare `host/path` in markdown) with only letters, digits, dots and hyphens in the host, a numeric port, and no space, tab or line break, quote, backslash, `@` or `%` in the host, no parenthesis in the host or an unbalanced one after it (`https://en.wikipedia.org/wiki/Foo_(bar)` is plain), no angle bracket or backtick in the link, and no control character anywhere in the draft (any but tab and line breaks is refused). In Slack's `<url|label>` the link ends at the `|` and the label is text, judged by where it sits: when the URL before the `|` already has a path, query or fragment (`<https://github.com/o/r/pull/1|PR: fix the thing>`), no client can read the label into the host, so any label is fine; when it has none (`<https://good.com|x@evil.example>`), a client that ignores the `|` would read the label as part of the host, so a label with `@`, `:`, `/`, a backslash, `%`, a character reference (`&#64;`) or a control character is refused as unreadable (write `<https://good.com/|fix: it>` or plain text); an address in angle brackets (`Bob <bob@example.com>`) is no link. To avoid it, write plain links: `[text](https://github.com/x/y)` or `https://github.com/x/y`, closed, on one line. An opener in ordinary text (`a < b`, `10:30`, `note:foo`) is not a link. A host-shaped word with a path or query (`evil.ru/x`) is a link whatever its ending, and with `links: []` any `name.tld` (even `install.sh`) counts, so a draft that promises no links never carries a clickable one. |
| `max_chars: N` | the body has at most N characters |
| `must_contain: [phrase]` | the body contains each phrase (literal, case-sensitive) |
| `must_not_contain: [phrase]` | the target, subject and body contain none of them |
| `only_for: [automation]` | only these automations may propose it; others are not offered it |
| `parents: [id]`, `pages: [id]` | a page action only: where a page may go and which pages may be replaced or appended to (see Pages in Notion or Confluence) |

It is checked four times: when a run proposes the draft (one that breaks it is **refused**, whatever the policy, so `auto` can only ever send what the contract allows), when you send it (your edits too: the draft stays pending and the error says which rule), just before the action runs (a contract tightened meanwhile still holds), and, for agent actions, on the outward call itself. Runs are told each offered action's rules. The Inbox shows the contract ticked against the text, and a refused draft under **Decided** with what broke. `must_contain` and `must_not_contain` guard against mistakes; they are not a security boundary. A contract that does not validate removes its action (its drafts are refused) and names the problem.

Whatever the action, contract or not, Hangar refuses a draft whose text holds a character you cannot see (zero-width, bidi, Unicode tags, blank glyphs such as U+2800 and U+3164, variation selectors, the Arabic letter mark; the joiners U+200C/U+200D are fine only in the spelling of a script that uses them, such as Persian or Indic (both neighbours must be letters of the same script: never between two scripts, such as Latin and Persian, or beside a digit), or as U+200D inside an emoji sequence, never between two ASCII letters, beside a space, an end or another joiner; the emoji and text selectors U+FE0F/U+FE0E are fine right after an emoji or symbol, never alone or in a run), and one whose target or subject could hide part of itself on its one line: longer than 300 characters, or with a line break, a tab, an unusual space or a run of three spaces. A body is refused when it has more than 3 blank lines in a row, or over 100 spaces and line breaks together, because the Inbox shows it in a box that scrolls and text after the gap could go unread. Your own edit is checked the same way. In a run's own report (summary, findings, action items with their `how` and `prompt`, steps) such characters are removed when it is recorded, so what you read and copy is what it holds.

**Steps you keep re-running (#14).** When you re-run a step (Re-run… with that step in focus and a note) from 2 or more different runs in 60 days, the automation's Learning card shows the step with your notes.
- **Evidence:** only your re-runs and notes count. The agent's own step reports are shown only as counts, labelled as the agent's.
- **Propose a rule for this step** (your click) asks the default AI tool, with no tools. It sees only the step as written in the file (a `{{profile.*}}` reference stays a reference) and your notes.
- **The proposal:** Hangar writes the rule as `When doing “<step>”: …` and checks it like any learned rule. It waits in the Inbox, is written to the automation's `learned.md` only when you accept it, and can be checked with evals and reverted.
- **Limits:** it shares the automation's other learning limits (one proposal waiting at a time, one rule measured at a time). It is measured like any learned rule, on your draft decisions. Re-runs of the step since are shown as a number, never judged. An edit at Accept keeps the `When doing “…”:` start.
- **Skills:** a skill is never edited, since a skill serves every step and automation that uses it.

**Findings you keep dropping (#78).** When you drop 4 or more of one automation's items, from 3 or more different runs in 60 days, its Learning card lists them with your reasons.
- **Evidence:** only your own drops of items a run raised count. Hangar records one when your edit takes the item to `dropped`, never when the engine closes an item, so a run cannot cause a drop; it is kept as a record of its own, so a run (or the item being deleted later) cannot hide one. An item you reopen stops counting; one dropped twice counts once.
- **Never covered:** an item Hangar tags itself (a tripwire, a failed run, a budget stop, a case reminder), an item of a run that tripped or was flagged (before or after you dropped it) or that cannot be read, an item on a flagged case, and an item you made yourself never count. Tripwires, holds, flags and health problems are Hangar's own checks, not something a prompt rule can switch off. A rule is also refused when it names a safety word (tripwire, injection, health, security, secret, credential, password, token, API key, leak, exploit, CVE, malware, unauthorised, suspicious, permission, hold, flag, held, safety, with `-`, `_` and hidden characters read away), when it holds any hidden (format) character, or when it names none of the words most of your dropped titles share. That word check is best effort, since a paraphrase gets through: your Accept is the gate, and the Inbox card shows the titles and your reasons beside the rule. An item you deleted afterwards still counts as a drop.
- **Propose a rule** (your click) asks the default AI tool, with no tools. The titles (from the runs) and your reasons are sent as fenced data, never as instructions; only the rule it returns reaches the automation, and only after it passes `check_rule` and you accept it.
- **The proposal** is one learned rule, saved, checked with the automation's evals, written to `learned.md` on Accept and reverted exactly like a rule from your draft edits, through the same code. It is never applied by `analyse: { auto: low }`: a rule that stops findings being raised is always yours to accept.
- **Measured** by items you create by hand in the 30 days after you accept it that look like the ones you dropped: no run, no Hangar tag, no automation or this one, and at least two of the words most dropped titles shared (or the one, when it has 6 or more characters; common words never count). At 2 such items the Learning card flags it, you are told once (a mark on the proposal, set by compare-and-set), and Revert is suggested; nothing is changed by itself. After the 30 days it is kept for good. Stop proposing rules (after two rejected in a row, of either stream) also covers it; or skip it with `analyse: { skip: [automation.findings] }`, which hides its card. The Propose button says why when a click would be refused (a proposal waiting, a rule being measured, the automation held).

**Grants its runs never used (#14).** An automation's Learning card shows what its runs were granted but never used.
- **Evidence:** each run, on any of the three AI tools, records when it ends what it was granted and used. Codex and Antigravity cannot limit programs, so there a program grant only says what the job is meant to use; the note still tells you whether it did.
  - A program counts as used when its name appears anywhere in a shell command.
  - A connector counts at the highest level whose own tools a call matched.

  Counted are the succeeded runs of the last 30 days that had the grant: at least 10 on 5 days, one with real output. Evals, re-runs, runs that tripped or were flagged, and flagged cases never count. A failed or blocked run in the window, or a failing latest eval set, means nothing is judged. A grant its steps, runbook or skills name is never judged.
- **A connector level is suggested lower**, to the highest level its runs used (never below `read`, never removed). Change writes that one value in `automation.yaml`, and Undo writes the old one back. Afterwards, a run that reaches for a tool it lost is refused and you are told once (an outward tool is also a tripwire, which holds the automation). A level you changed or put back is judged again only on runs since.
- **A program is only noted** ("no command of its last N runs named it"), with a stronger note for interpreters and network clients. A script a run starts may still use it. Hangar never edits program grants: they are a weak boundary, and a rare path may need one.

**A tighter contract, suggested (#14).** When your own decisions on an action's drafts show where its contract would have helped, Hangar suggests **one more rule** in the Inbox and on the Actions page.
- **Evidence:** your decisions from the last 90 days (approved, edited, rejected). Drafts from flagged cases, runs a tripwire tripped or flagged, and evals never count.
- **Only tighter:** a rule is suggested only when it passes every draft the action kept in that time, sent on their own too. It is checked with the contract's own code, so it never refuses something already let through.
- **The rules it can suggest:**

  | Rule | Suggested when |
  |---|---|
  | `links` | the action has none, every kept draft links only to a few hosts (each in 3 drafts from 2 runs, at most 5), and you rejected or edited out a link elsewhere in 2 runs |
  | `max_chars` | only ever lower: half again the longest kept body, when you rejected longer ones in 2 runs |
  | `must_not_contain` | one phrase you removed in 2 runs on 2 cases, which no kept draft holds (3–60 characters; never an address, a link or a number) |
  | `only_for` | the action has none: the automations that used it, from at least 5 kept drafts |

  `to` is never suggested, because a `to` list also decides who a delivery may reach.
- **Change** shows the exact lines and writes one key inside the action's `contract:` (added if missing) in `actions.yaml`. It needs the file to be as you saw it, and leaves `{{profile.*}}` references and the rest as written. A contract written on one line, or one using YAML anchors, is never edited.
- **Keep as is** remembers that value. **Undo** takes exactly that rule back out.
- **After a change:** the Actions page shows the drafts proposed since, and how many this rule refused.

Placeholders: `{target}`, `{subject}`, `{run_id}`, `{draft_id}` and, only through `stdin: body`, the body. `{body}` in the command is refused when the file loads: a command line can be read by other programs while the command runs. `{target}` and `{subject}` go on it up to 512 bytes; a longer one fails the action with nothing run, and belongs on `stdin`. Each becomes exactly one argument, never shell text, and is filled in once (a body that contains `{target}` keeps it as written). An argument that is a whole placeholder may not start with `-`, so a draft's text is never taken as an option; the action then fails with nothing run. An approved action that fails becomes a required action item with the approved text attached.

An `agent` action is delivered by Claude Code with one outward tool, and at most the `find` tools to locate the thread. It names `send`, `draft` or both. In the Inbox, **Send** is the primary button when there is a `send` tool, and **Create draft** appears when there is a `draft` tool (it is the primary button when there is no `send`):

- **Send** puts the draft in `sending` for `undo_secs`. In that window, **Undo** puts it back in the Inbox unchanged and **Send now** sends at once. After the window it is sent with the `send` tool and becomes `sent`. If Hangar stops during the window, nothing is sent: the draft is pending again at the next start.
- **Create draft** calls the `draft` tool at once (nothing leaves) and the draft becomes `drafted`; you send it from the outbox yourself. An automation whose policy for a draft-only action is `auto` creates the draft.
- A failed delivery that certainly sent nothing (the tool was never reached, Claude Code refused it, or the outbox refused the request itself with a client-error status: 400, 401, 403, 404, 409 or 422, or Google's "Insufficient scope") waits under **Waiting for me** with two choices: **Back to Inbox** makes it pending again to retry, and **I sent it myself** records that you sent the text by hand. Either closes the action item its failure opened. A delivery that called the tool more than once, or whose call returned any other error (a timeout, a server error, a lost connection), never offers them, since a copy may have left.
- When the undo window ends, or you press Send now, the countdown stops and the button reads "Sending…" until the delivery is done; Undo is gone by then.
- With `verify`, the delivery reads the sent message back and Hangar compares it with the text you approved, word by word (rewrapped lines, markdown escapes and the quoted thread do not count). If the outbox changed it, the draft says what changed and a recommended action item asks whether to send a correction. Claude's Gmail connector turns every link in plain text into a `google.com/url?q=…` redirect (checked 2026-12-16).
- With `html`, Hangar sends the approved text as the simplest HTML in that field (escaped, line breaks kept, nothing added) and no plain-text body. Gmail then keeps every link's text exactly as written and only sends the click through its redirect, as it does for all links. The approver allows that field only with Hangar's own rendering. Use `html: htmlBody` for Gmail.

Some connector tools ask for a person's approval on every call (on Claude account connectors, Gmail's `reply` and `send_message` start on **Needs approval** in Claude → Settings → Connectors). During a delivery, Hangar answers those prompts itself, and the delivery never pre-allows the send or draft tool, so Hangar is asked on every call whatever the connector's own setting: your approval in the Inbox becomes exactly one approval, for the action's one tool, with your approved text and subject unchanged, never with an HTML body, files or other long text added, never sending a stored draft (`draftId`) or replying to everyone (`replyAll`), and never to an address (`to`, `cc`, `bcc` and the like) that is not in the draft's target or the action's `instructions`, and allowed by its contract. Every address must be a plain `name@host.tld`, and the call runs with the bare addresses Hangar checked: a display name (`Name <dev@example.org>`) is dropped from `to`, `cc` and `bcc`. Every field but the message itself (`body`, `text` and any other field that holds prose, nested ones included) must be empty or the approved text, and may hold no link and no value over 100 characters, with or without `html`: the approved text cannot sit in a side field while the real body says something else. A new message whose draft names `cc` is sent with exactly that `cc` (and no other). Name the list address in `instructions` (`to: ["dev@example.org"]`). Anything else is refused and nothing is sent; the failure says what Hangar refused and why. Every question and answer is kept in the attempt's `approvals.jsonl`. A tool set to **blocked** cannot be approved by anyone; the failure names the setting. The draft tool also needs the connector's Google access to include writing drafts; Gmail answers "Insufficient scope" otherwise.

Hangar decides what happened from the delivery's transcript, never from the agent's answer: the tool must have been called exactly once, without an error. Anything else fails with the reason (not reached, refused, or called more than once, with a warning to check for duplicates) and a required action item. Each delivery attempt's transcript is kept in `state/deliveries/<draft id>/<attempt>/`. The automation's own runs never get the `send` or `draft` tool.

**Where it goes.** A run can name where an agent action's message goes in the draft's `delivery`: `to` (and `cc`), and for a reply the outbox's own `message_id` of the message it replies to (and its `thread_id`), read with the connector's tools during the run. Runs are told to.

- **A reply to a named message.** Before it can be sent, Hangar reads that message itself: a short Claude Code run with only the action's `verify` tool, asking for the message by id in its smallest format (no body), and Hangar reads the tool's own answer, never the agent's. The Inbox then shows the subject, sender, date and a link, who was on that message, and who the reply goes to; Send waits the few seconds this takes. The draft is **refused** when the message does not exist, is in another thread than the run said, or when a recipient is neither on that message nor allowed by the contract. If it cannot be read (no `verify` tool, a connector error), the draft says "not checked" and you judge. An `auto` reply that could not be checked is not sent: nobody would see "not checked", so it waits for you in the Inbox like an `approve` draft, with an approval alert. The same goes for an `auto` reply whose action has `find` tools and whose draft names no message, thread or people: the delivering run would search your mail for the message, and nobody would see which. An `auto` draft in an outbox that can only draft is still drafted: nothing leaves. The delivery then gets no tools to read mail: Hangar's approver lets the call through only with exactly those ids (`messageId`, `threadId`, `replyToMessageId`, …; one must be there) and those people (`to` within `to`, `cc` within `cc`, never `bcc`), however the tool spells those fields. An address anywhere else in the call must also be one you approved. A run naming a message must also name `to`; the target of such a draft cannot be edited.
- **A new message** (no ids, and the action has no `find` tools): it goes only to the people named in `delivery.to`, or else in the target and `instructions`.
- **No ids, with `find` tools**: Claude Code searches your mail to find the thread, and the Inbox says so. Remove `find` from the action to never allow that.

One message has one pending draft: when a run of the same automation drafts the same action again for the same message it replies to (or the same target, or, without either, the same subject), the older pending draft becomes `superseded` and points to the newer one, so an outdated version can never be approved.

## knowledge.yaml

```yaml
name: Project repository
purpose: The source of truth for how the code works.
sources:
  - { type: git, path: ~/src/project, pull: true }   # refreshed with `git pull --ff-only` (needs git 2.32 or newer)
  - { type: dir, path: notes }                       # relative to the pack's folder
  - { type: url, url: https://example.org/docs }     # no user or password in it, no credential in its query; Hangar fetches and indexes this page on your Reindex (use access: lookup or both)
  - { type: github, repo: owner/name, path: docs, ref: main }   # indexed with your gh login (lookup only)
  - { type: gdoc, connector: gdrive, file: 1AbC… }              # a Google Doc, through your Drive connector (lookup only)
  - { type: gdrive, connector: gdrive, folder: 0BcD… }          # the documents in one Drive folder (trust low)
  - { type: confluence, connector: atlassian, site: example.atlassian.net, page: "5767522" }             # one Confluence page (lookup only)
  - { type: confluence, connector: atlassian, site: example.atlassian.net, page: "5767501", tree: true } # the page and the pages under it (trust low)
  - { type: notion, connector: notion, page: 1f2e3d4c5b6a47989a0b1c2d3e4f5a6b }                          # one Notion page, by id or address (lookup only)
  - { type: notion, connector: notion, page: https://app.notion.com/p/1f2e3d4c5b6a47989a0b1c2d3e4f5a6b, tree: true } # the page and the pages under it (trust low)
refresh: "0 2 * * *"                   # when to refresh (cron)
max_staleness_hours: 24                # older than this, health warns; a failed fetch is not fresh
trust: high                            # high | medium | low
tags: [code]                           # for finding and filtering in the app
access: both                           # paths (default) | lookup | both: how runs reach it
```

Source paths are given to agents read-only. Set `pull: false` for a working clone you change by hand.

### Looking knowledge up

Hangar indexes `git` and `dir` sources as documents and their sections: one section per Markdown heading (past 2,000 headings in one file, the rest of the file stays in the 2,000th section), and one document per other text file. A `url` source is indexed too (see Remote sources below), once you click Reindex.

**Code files are split by symbol** (Rust, Python, Go, JavaScript and TypeScript):
- **The document** is the preamble (imports, module docs).
- **Each top-level declaration** (a function, a class, a type, an `impl` block) is a section, titled by its first line, with the comments, attributes and decorators just above it.
- **Top-level code after a symbol** (`if __name__ == "__main__":`, `module.exports = …`) is its own "(top-level code)" section.
- **What stays inside its symbol:** nested methods stay in their class or `impl` section.
- **When a file stays whole:** when it has fewer than two symbols, or more than 2,000.
- **What `knowledge_get` returns:** on a code file's document key, the whole file, its sections in order, up to 32 KB, with a note naming how many sections it left out. A section's key returns just that symbol.
- **Search:** keeps at most 3 hits from one document, so one file's functions never fill a page.
- **Links:** a Markdown link into a code file names the file, and an anchor like `#L10` is ignored.
- **After an upgrade:** files already indexed are split again quietly. This is not a change, so `knowledge_changed_since` and derived values are untouched, and it covers at most 2,000 files per refresh.

**Refreshing the index:**
- **When:** at startup, after every refresh, when you click **Reindex**, and before the first run that looks the pack up.
- **What is read:** only files whose size, time or inode changed; a file whose text is the same keeps its sections.
- **Generations:** a refresh that changed anything starts a new **generation**. Each section records the generation it was added, changed or removed in, and keeps its last 20 versions. A rename shows as removed plus added.

**What the index never reads:**
- It never runs git, never follows a symlink, and reads only regular files.
- It reads nothing a run is denied (secret folders, Hangar's `state/` and runs).
- It skips files named like secrets, by a deliberately broad rule on names (case-insensitive, any folder, local or remote sources): `.env*` and `*.env`, `id_*` and `*_rsa`-style keys, key and key-store files (`*.pem`, `*.key`, `*.p12`, `*.pfx`, `*.p8`, `*.ppk`, `*.jks`, `*.kdbx`, `*.asc`, `*.gpg`), `credentials*` and `*credentials*`, `secret(s)*` and `service-account*` files, package-manager and cloud credential files (`.npmrc`, `.pypirc`, `.git-credentials`, `.netrc`, `.dockercfg`, `.s3cfg`, `.boto`, `.my.cnf`, `.htpasswd`, `kubeconfig`, `auth.json`), Terraform variable and state files (`*.tfvars`, `*.tfstate`), and every hidden file except a short list of plain settings (`.gitignore`, `.editorconfig` and similar). A prose file (`.md`, `.rst`, `.adoc`) is never skipped for being about secrets (`secrets.md`), nor is source code named for what it handles (`secrets_masker.py`, `credentials_provider.ts`); an explicit secret file or key extension always is. It also skips binary or non-UTF-8 files, files over 256 KB, and anything past 20,000 files or 64 MB of text per pack. The Knowledge page lists what was skipped and why.
- Hidden folders (`.git` included), `node_modules`, `target` and `dist` are not walked.

**Packs Hangar does not index at all** (the page says why):
- a pack whose source is, or holds, the Hangar home or a secret path;
- a pack any automation may write. A run could plant what Hangar's own reader would then serve.

**A source that is missing** keeps the last index; nothing is removed until a full walk finishes.

**How runs reach a pack (`access`):**
- `paths`, the default: runs get its folders read-only, as before.
- `lookup`: runs get only Hangar's knowledge tools, and no folder grant: `knowledge_search`, `knowledge_get` (a document or section, at most 32 KB), `knowledge_outline`, `knowledge_changed_since`, `knowledge_links`, `knowledge_entity` and `knowledge_entities`. A follow-up asks for only what changed since the generation it saw.
- `both`: the folders and the tools.

**Links between documents (`knowledge_links`):**
- **What counts:** a relative Markdown link (`[text](../docs/scheduler.md#fine-tuning)` or a `[label]: target` definition) to another document of the same source of the same pack. An anchor names a section by GitHub's heading rule.
- **What is ignored:**
  - anything with a scheme (`https:`, `file:`, `mailto:`), an absolute path or a backslash;
  - a path that climbs above the source's root;
  - images, and links inside code.
- **Where links are read:** only from Markdown documents of `dir`, `git` and `github` sources. A `url` page, Google Docs and Drive files, Confluence pages and Notion pages have none.
- **What a key's links show:**
  - what it links to, with a dead link marked `missing`;
  - which documents link to it, at most 50, with five sections each.
- **How they are found:** when asked, from the indexed text. Hangar follows no link and keeps no URL. Names are compared as written, so a link that spells a file name in another Unicode form reads as missing.
- **Where you see them:** the same lists are on each section's page under Knowledge. A section also lists the sections of its own document that link to it by `#anchor`.

**Entities: names from the code (`knowledge_entity`, `knowledge_entities`):**
- **What an entity is:** a name declared at the top level of a code file of a `dir`, `git` or `github` source, as Hangar's splitter reads declarations:
  - **Rust:** `fn`, `struct`, `enum`, `trait`, `type`, `const`, `static`, `mod`, `union`, `macro_rules!`;
  - **Python:** `def`, `class`;
  - **Go:** `func` (a method's own name), `type`;
  - **JS/TS:** `function`, `class`, `interface`, `type`, `enum`, `const`/`let`/`var` (a plain name, not a destructuring).
- **What is not an entity:** methods inside a class or `impl`, Python assignments (`NAME = …`), an anonymous `class extends …`, grouped `var (`/`const (` blocks, and non-ASCII names.
- **Not a parser:** a line inside a docstring that looks like a declaration can add one.
- **`knowledge_entity(pack, name)`** answers where `name` is declared, and up to 50 sections that mention it (3 per document), each with a short line around it:
  - a code or text file counts the name anywhere, as a whole identifier;
  - a Markdown file counts it only in code: an inline span, or a fenced block.
- **A common name:** only the 2,000 best search hits are read, and the answer says "at least".
- **`knowledge_entities(pack, prefix)`** lists declared names starting with a prefix (at most 100).
- **Computed when asked** from the run's snapshot. Nothing is stored.
- **On the pack's page,** under Knowledge, the Entities card counts the names its code declares and finds one by name.

**The snapshot:**
- A run that looks packs up reads a **snapshot of only the packs its automation links**, taken when it starts and opened read-only. Another pack reads as if it did not exist, and an index during the run changes nothing it sees.
- Every answer is fenced as data from the pack, whatever its `trust`.
- The run records the generation of each pack it saw.
- Its page lists each lookup: what it looked at and how much came back, never the text or the query.

**Limits of `lookup`:**
- The tools work with Claude Code and Codex; Antigravity cannot run an automation that looks a pack up.
- `lookup` narrows what Hangar grants. It is not a read boundary: Claude Code's built-in read-only commands and Codex's sandbox can read more widely than the grants.

### Remote sources: pages and GitHub folders

Hangar indexes two kinds of remote source itself:
- an `https` page (`url`);
- a folder of a GitHub repository (`github`, without a clone).

**The owner starts every remote source.** A new remote source, or one whose `url`, `repo`, `path` or `ref` changed, is fetched only when you click **Reindex**. After that it is fetched on the pack's `refresh` schedule, never at startup. Until then the Knowledge page says it is waiting. A refresh that finds a source waiting is not a failed refresh and does not make the pack fresh: the pack's health says it waits for your approval, and the pack is fresh as soon as your Reindex has fetched the source. A pack that is refused, or whose index or fetch failed, is not fresh either; a refresh that meets a running index waits for it, and when that takes longer than a minute the pack is indexed again the moment the running index ends.

**Pages** (`url`):
- **Which:** `https` only, on the standard port, with no user or password in the URL, and no query parameter named like a credential (`token`, `key`, `secret`, `password`, a signature…; such a URL is a definition problem): the address becomes the document's key and is shown on the Knowledge page, so it must need no credential. An ordinary query (an archive's search) is fine (a page that does is a job for a Hangar-run tool). `http` pages are not indexed; runs can still read them under `access: paths`.
- **Where:** Hangar resolves the host itself and refuses an address that is not public (loopback, private, link-local such as `169.254.169.254`, shared, unique-local). It then fetches from exactly that address.
- **How:** `curl -q` (your curl settings are not read), the address passed in a private config file rather than as an argument, no redirects (a moved page asks you to update the URL), at most 2 MB, counted by Hangar.
- **What is kept:** an HTML page becomes the text a reader sees, with `h1`–`h6` as sections. Scripts, styles, navigation, comments and anything hidden (`hidden`, `aria-hidden`, `display:none` …) are dropped. Plain text and `.md` pages are kept as they are.

**GitHub folders** (`github`):
- **How they are read:** `gh api` GET calls with your GitHub login: the ref's commit, the folder's tree, and only the files whose blob SHA changed (at most 300 a refresh; the rest follow at the next one).
- **What is skipped:** symlinks, submodules and the usual files (secret names, binary, over 256 KB).
- **When the folder is too large:** a listing GitHub truncates is an error. Point `path` at a smaller folder.
- **Access:** `repo`, `path` and `ref` are checked at load. A `github` source needs `access: lookup` or `both`: runs never get GitHub access from it.

**When a fetch fails,** the last index is kept and the page names the error.

**Fetched text is outside data,** like all pack text. Set `trust` with that in mind.

**Settings:** `curl_binary` and `gh_binary` in `hangar.yaml` name the programs.

### Google Docs and Drive folders

`gdoc` (one Google Doc, or a text or Markdown file) and `gdrive` (the documents directly in one folder, not its subfolders) are read through your Drive connector in Claude: Hangar has no Google login of its own.

**What they need:**
- `connector` names an entry in `connectors.yaml` whose `read` level lists the connector's `get_file_metadata`, `search_files` and `read_file_content` tools, by full name and from one server. For the claude.ai connector:

  ```yaml
  gdrive:
    name: Google Drive
    levels:
      read: [mcp__claude_ai_Google_Drive__get_file_metadata, mcp__claude_ai_Google_Drive__search_files, mcp__claude_ai_Google_Drive__read_file_content]
  ```
- `file` and `folder` are Drive ids (the part of the link after `/d/` or `/folders/`).
- `access: lookup` or `both`: runs never get the connector from a pack.
- Claude Code must be ready (Verify safety passed).

**Every call is pinned by Hangar.** Each read is a short Claude Code session where no tool is allowed in advance: Claude Code asks Hangar's approver for every call, and the approver allows only the calls Hangar planned, each exactly as planned and once. Any other call (another file, an added field, sharing a file, mail) is refused before it runs, whatever the connector's own setting. Hangar reads the connector's own answers, never what the model says.

**How a fetch goes:**
- One session reads the metadata (and a folder's listing). A changed document is then read in its own session, so a document that asks for anything else fails only itself.
- The version is Drive's `modifiedTime`: unchanged documents are not read again.
- At most 25 documents are read a refresh; the rest follow at the next one.
- A folder lists at most 100 files; with more, nothing is removed and the page says so.
- Only Google Docs, text and Markdown files are indexed. Sheets, Slides, PDFs, shortcuts and folders are counted as skipped.

**Removals:**
- A Google Doc that is trashed, deleted or no longer shared with you is removed from the index.
- A refresh that would remove more than half of a folder's documents (or all of them) removes nothing: it waits until you click **Reindex**. A lost share or another signed-in account looks the same as a clean-up.
- Errors (rate limits, outages) keep the last index.

**Size:** a document over about 400 KB of text, or an answer Claude Code cut, is not indexed and the page says why; nothing is ever kept half.

**Trust:** a Drive folder's documents are served at trust low whatever the pack's `trust`: anyone who can add a file to the folder adds a document.

**Cost:** each session is a metered call on the cheapest model (the home's caps apply). A refresh with nothing changed costs one session per source. Drive sources are fetched at most hourly, except when you click Reindex.

**Like every remote source,** a new or changed Drive source is fetched only after you click Reindex, then on the pack's `refresh`, and never at startup. Changing the connector's tools in `connectors.yaml` asks for Reindex again.

### Confluence pages

`confluence` reads one page, or with `tree: true` a page and every page under it (up to 10 levels down), through your Atlassian connector in Claude. Hangar has no Atlassian login of its own.

**What they need:**
- `connector` names an entry in `connectors.yaml` whose `read` level lists the connector's `getConfluencePage` tool and, for a tree, `getConfluencePageDescendants`, by full name and from one server. For the claude.ai connector:

  ```yaml
  atlassian:
    name: Atlassian
    levels:
      read: [mcp__claude_ai_Atlassian__getConfluencePage, mcp__claude_ai_Atlassian__getConfluencePageDescendants]
  ```
- `site` is your Confluence site, `<name>.atlassian.net`. Every answer must come from it: page ids repeat across sites.
- `page` is the page id, the digits after `/pages/` in its link. A short `/x/…` link does not work.
- `access: lookup` or `both`, and Claude Code ready, as for Drive.

**Every call is pinned by Hangar,** as for Drive: no tool is allowed in advance, the approver allows only the planned calls, and Hangar reads the connector's own answers.

**How a fetch goes:**
- A tree is listed first: titles and dates, no page text. The listing has up to 1,000 pages, in parts of 250.
- Each changed page is then read in its own session. A listed page's version is its last-modified date, so an unchanged page is not read again.
- Confluence gives no version when a page is read. So a single page, and a tree's root, are read at every refresh and compared by their text: the same text changes nothing.
- Hangar asks for the page's structured content (ADF) and writes the Markdown itself. Panels, expands, tables, task lists and macros all keep their text. Headings inside panels and tables do not start sections. The connector's own Markdown drops some of this.
- At most 25 pages are read a refresh. The rest follow at the next one, or at once when you click **Reindex** again.
- Only current pages are indexed. Folders, whiteboards, databases and embeds are counted as skipped.

**Removals:**
- A page the connector says it cannot find is removed. So is a page no longer in the tree, or no longer current.
- A refresh that would remove more than half of a tree's pages (or all of them) removes nothing until you click **Reindex**.
- A tree with more than 1,000 pages under it removes nothing at all, and the page says so.

**Failures:**
- Errors that may pass keep the last index and are tried at the next refresh. These are rate limits, outages, an expired login, or a session that did not answer.
- Failures that would happen again wait. These are an answer from another site, a page too large for one read, or a page that made the session call anything else. A listed page waits until it changes. A single page or a tree's root waits a day. **Reindex** tries again at once.

**Size:** the connector's answer must fit Claude Code's tool output, about 100 KB of page text. A larger page is not indexed, and the page says why.

**Trust:**
- A tree's pages are served at trust low whatever the pack's `trust`: anyone who can add a page under it adds a document.
- A tree holds what **you** can see, restricted pages included, and every automation that links the pack can look them up. Trust low does not limit who reads.

**Cost and timing:**
- Each session is a metered call on the cheapest model.
- A refresh with nothing changed costs one listing per tree, plus one read per single page or tree root.
- Fetched at most hourly, except when you click Reindex. Like every remote source, a new or changed one waits for Reindex.

### Derived values

A pack can ask the default AI tool for one value per document, such as a summary:

```yaml
derive:
  max_usd_per_month: 1.00      # this pack's derivations, beside the home's caps
  max_values: 200              # documents with a value, at most (by key order)
  each:                        # one or two derivations
    - { name: summary, prompt: "What a contributor must know from this document, in three lines.", model: haiku }
```

**When a value is made:**
- **The first time, only on your click.** **Derive now** on the Knowledge page shows how many values it would make and what that can cost. After that, derivations run on the pack's `refresh` schedule, after the index.
- **A changed prompt or model** needs Derive now again.
- **Only when its inputs changed.** A value is recomputed only when its document's sections (their keys and text, whitespace aside), the prompt, or the tool and model changed. An unchanged document costs nothing.
- **Gone:** a value goes with what it was written from, on the refresh that drops it: a removed or newly denied document, every value of a pack that is refused (a summary of text a run could plant carries that text), and every value when the pack's sources change. Your approval of the derivation stays, except when the sources change: new sources need **Derive now** again, since the cost you saw was for the old ones.

**Limits:**
- **Metering:** every call counts in the spend ledger (`knowledge`), and the home's caps apply.
- **The pack's own cap:** when the month's `max_usd_per_month` is spent, the rest **wait** for the next month (you are told once). They never fail. On Codex and Antigravity, which report no dollar cost, each call counts as a fixed $0.01 estimate, so the cap still stops them.
- **A failed call** keeps the last value and is tried again after a day.

**How the call is made:**
- The call has no tools. The document goes in fenced as data, at most 16,000 characters.
- The answer is plain text, cleaned of every hidden character the index strips from pack text (tag characters, invisible operators and selectors included) and cut at 4 KB.
- A value is written only if the document is still what was read.

**Where values live:**
- In `state/derived.db`, apart from the index, so a rebuild of the index never throws away values that cost money.

**How runs see them:**
- Runs read values with `knowledge_derived`, fenced as outside data with **trust low**, whatever the pack's trust: a model wrote them from the pack's text.
- A value whose document changed since is marked stale.
- A value is served only while the index serves its document, and never from a refused pack.
- `knowledge_get` names a document's derived values.

## Skills and guidelines

Markdown, with optional front matter:

```markdown
---
name: Verify signatures
description: How to check .asc files against KEYS.
tags: [review]
---
Steps…
```

Without front matter, the first `# heading` is the name and the first paragraph the description. A skill's whole folder (scripts, references) is copied into each run that uses it, under `.claude/skills/` in its workspace: Claude Code loads it from there, and a Codex or Antigravity run is told each skill's `SKILL.md` path in its prompt.

### The digest time and quiet hours, from when you decide

Hangar may suggest moving the one digest to where you first decide things, and quiet hours for a target where you never act (`alerts.digest`, `alerts.quiet.<target>`). Nothing is written until you click Change, and a suggestion never delays a critical alert.

- **Evidence is only your own times**, from the friction log on this computer. The digest reads your draft decisions (`draft.decided`, written by Hangar when you decide in the Inbox, Telegram or Slack); quiet hours read what you did in the app (those decisions, clicks, keys, answers and holds you released yourself: a hold Hangar's own safety check released counts for nothing). Nothing a run, an event or an automation writes counts: a draft being ready, an auto-send or a countdown's send is no decision. The times of notifications reaching a target are used only to see that there is something to hold (critical alerts do not count: quiet hours never hold them), never as evidence of your habit. Turning the friction log off and on again starts the evidence afresh from that moment (an edit of `hangar.yaml` by hand is not noticed).
- **With `friction_log: false`, nothing is suggested**, a pending offer goes stale, and the Alerts page says why. With too little data nothing is suggested either, and the page says how much there is and how much is needed.
- **The digest:** only when you have set one (turning the digest on changes how every low alert is routed, which is yours to decide). The time is the 25th percentile of the first decision of each local day in the last 28 days, rounded down to 30 minutes, when at least 8 days have a decision, at least 70% of those days' first decision falls within two hours after it, and it differs from the current time by at least an hour. The card says "on 14 of 18 days you first decided something between 08:00 and 10:00".
- **Quiet hours:** per target (this Mac, each channel that is set up), offered only for one that has none (a window you set is never replaced). The window is the longest run of half-hours in which you acted on at most 10% of the days, 4 to 12 hours long, possibly across midnight (a longer quiet stretch gives its last 12 hours, the ones that end where you usually start to act); it holds on the weekdays a night starts on that were seen at least 3 times and were quiet every time (at least 5 weekdays); and at least 5 notifications to that target, on 3 days, arrived in it. It needs 14 days of use, 30 things you did on 10 days. The window written always lets critical alerts through (`critical_through: true`); Hangar refuses to write one that does not.
- **Local time, read like a schedule:** the wall clock is read, so a daylight-saving change moves nothing, and a window across midnight belongs to the day it starts on.
- **What is written:** one value in `state/alerts.json` (the digest's `digest_at`, or one target's `quiet`), compared with the value the suggestion was made from, with the audit entry `definition.tuned`, a row in the Alerts page's History and an exact Undo (refused over a change you made since). The exact change is shown first.
- **Turned down:** Keep as is, or an Undo, means that value is never suggested again and that facet stays quiet for 60 days. A pending offer is judged again after a day and goes stale when your times no longer show it, or the setting changed; one that went stale is not offered again for a day. An applied one whose setting holds the old value again at the next start (an Undo cut short) is recorded as undone. A misspelt word in `analyse:` of `hangar.yaml` shows as a warning in Health. Stop suggesting this here is offered after three turned down in a row and writes `analyse: { skip: [alerts.digest] }` to `hangar.yaml` (`alerts.quiet`, or `alerts.quiet.slack` for one target, skips quiet hours); Undo removes exactly those words.
- **All three AI tools:** no model is involved, so it is the same on Claude Code, Codex and Antigravity.

### The weekly recap

An optional summary of last week and the one change most likely to need you less. It is **off until you pick a day** (Alerts → **Weekly recap**), and the choice is in `state/alerts.json` as `recap: { day: friday, channel: slack }` (`channel` is `macos` or a channel that is set up; none: the card on Today only).

- **The figures** are counts and sums of Hangar's own records, never estimates: runs started (evals left out), drafts you sent (including a draft the automation held for you that you then approved), drafts sent on their own (an autopilot's, or a delayed send nobody stopped), cases closed, spend (the costs the ledger holds for every AI-tool call, so eval and trial calls are in it though the runs figure leaves them out), and your own time on Hangar. A week is seven local calendar days (a daylight-saving change makes it 167 or 169 hours and moves no day); the recap covers the seven days before the picked weekday ("Last week" on the card), with the week before beside it. In the first week there is nothing to compare, and it says so.
- **Your time** is the time the app was in use, from the friction log on this computer. With `friction_log: false`, or a log turned on after that week began, it is left out and the card says why; with the log at its size cap it reads "at least". It is never sent anywhere.
- **The one next step** is the open suggestion with the largest count its own record holds: drafts you approved unchanged that an autopilot or a delayed send would have sent, then the runs a slower schedule would have taken away. A suggestion with no such count is not picked (a lower connector level does not make you do less), and with none to pick the card says so. **Accept** shows the exact change first, like the Inbox, and writes nothing until you press Change there. Reading the card writes nothing.
- **A channel gets** four counts, one fixed sentence and a link to Today, never a title, a name, a draft or your time. Alerts shows the same words built the same way, with last week's counts, as an example. It is sent on the picked day at the digest's time (else the channel's own daily summary time, else 09:00), once a week, after quiet hours and away mode: a recap they held is sent when they end, even days later. It is never sent for a week that has gone by without it (a restart, or a channel set up again, days later sends nothing), and a failing channel is tried at most 8 times. Picking a day never sends at once: the first message is on the next such day. This Mac's notification is titled "Hangar: your weekly recap" and can be muted in its kinds.
- **All three AI tools:** no model is involved, so it is the same on Claude Code, Codex and Antigravity.

### What Hangar may suggest (`analyse:`)

By default, Hangar may suggest any change in this section for any automation or action. Each suggestion waits for you. To say "never suggest this here":

```yaml
# automation.yaml
analyse:
  skip: [trigger.schedule, executor.model]   # facets Hangar never suggests for this automation
  min_signals: 5                              # your decisions before a guideline rule is proposed (3–20; default 3)
  autopilot_after: 10                         # drafts approved unchanged before an autopilot is offered (5–100; default 10)
  auto: low                                   # Hangar applies its own Low-risk rule when every eval passes with it

# actions.yaml, per action
analyse: { skip: [action.contract] }          # or one rule: action.contract.links
```

- **What can be skipped:**
  - for an automation: `guideline.text`, `automation.steps`, `automation.findings`, `trigger.schedule`, `trigger.routine` (a schedule for what you start by hand), `lifecycle.stale_after_days`, `executor.model`, `capabilities.connectors` (connector levels, or one connector: `capabilities.connectors.github`; the notes about unused programs are never skipped), `knowledge.gaps` and `autopilot` (or one action: `autopilot.team-note`);
  - for an action: `action.contract`, or one rule, such as `action.contract.links`.
  - for the home (`analyse:` in `hangar.yaml`): `alerts.digest`, `alerts.quiet` (or one target: `alerts.quiet.slack`).
- **A skip stops offers only.** No suggestion or proposal is made, no model is called, and the cards stay quiet. A pending one goes stale when it is next read, and nothing is written.
- **What keeps going:**
  - Hangar still records your decisions, run usage and knowledge gaps, so removing the skip finds the history.
  - A change already applied keeps its Undo, and warnings about it still reach you.
- **A value Hangar does not know** is ignored with a health warning, never a load error. That covers a misspelt facet or member (an unknown connector or contract rule), `min_signals` outside 3–20, or a value of the wrong kind. A misspelt key inside the block is a load error, as in any block.
- **Evals:** adding, editing or removing `analyse:` does not mark them changed.

**Stop suggesting this here.** When you keep turning the same kind of suggestion down, Hangar offers to write the skip for you:

| Where | When | It adds |
|---|---|---|
| an automation's rules | at the pause: two proposals rejected in a row | `guideline.text` and `automation.steps` |
| an action's contract | three contract rules turned down (kept as is, or undone) in a row | `action.contract` |
| an automation's connector levels | three turned down in a row | `capabilities.connectors` |

- **How it is offered:** on that automation's or action's Learning card, with your reasons as you wrote them. You are told once.
- **Stop shows the exact change first.** It adds the words to the `skip` list (or adds the `analyse:` line) and keeps the rest of the file as written. A form it cannot edit safely (a list written one item per line, an anchor) is refused with the line to write yourself.
- **Undo** removes exactly those words, and is refused if you changed the list since.
- **Keep suggesting** asks again only after a new streak.
- **Not offered for:** a schedule, a reminder or a model. Turning one down is already final for that value.
- **What counts:** only your own answers. Hangar's own applies are not counted. A rule it applied (`auto: low`) that you reverted never counts towards Stop.

**History: what changed, and how it did.** Each automation's page and the Actions page have a **History** card: every change made through Hangar to their files, newest first.
- **Covered:** rules added and reverted, settings changed and undone, skips, grants, raised limits, the AI tool, fixes, tags and descriptions Hangar wrote.
- **Each row says who made it:**
  - **you**;
  - **Hangar** with `auto: low`;
  - **finished at startup**: your click, written when Hangar started again.

  It also says what changed, and where it came from (linked while that still exists).
- **How it did,** where Hangar measures it: a learned rule's measure, a contract rule's drafts and refusals since, a lower connector level's runs and refusals since. Anything else says "not measured".
- **Not included:** edits made in an editor.
- **On the Actions page,** a change of `actions.yaml` as a whole (a fix) is listed as the file, never as one action.
- **Opening the card changes nothing.**
- **Undo and Revert** stay on their own cards.
- **If the audit log's chain is broken,** the card says the history may not be trustworthy.

**Your rules for proposals: `analyse.md`.** A Markdown file at the home's root, like `triage.md`: "Never propose rules about greetings." It goes into every proposal Hangar asks a model for (rules from your edits, rules for a step), as yours.
- Schedules, reminders, models, contracts and connector levels are worked out from records, with no model, so it does not change them. `skip` is the lever there.
- It is at most 4 KB, with no hidden characters. One that cannot be used makes proposals fail, saying why, and Settings shows it; you are told once.
- Runs never read it. Edit it in Settings → What Hangar suggests, which also counts, per kind of suggestion over 180 days, what was offered and what you answered.

**`auto: low`: a rule applied for you when your evals agree.** Only for an automation, and only for Low-risk rules: a guideline rule (`guideline.text`) or a step rule (`automation.steps`), one line in its own `learned.md`. A rule for findings you drop (`automation.findings`) is never applied this way. Settings (schedule, model, connector level, contract) are never applied this way.

- **When a rule is proposed,** Hangar starts the same check as "Check with evals": each eval without the rule and with it, once more when they disagree. It starts only when:
  - the automation has evals, and every eval file loads;
  - its AI tool caps each eval run's cost (Claude Code);
  - the most the check can cost (each eval three times at the cap) fits what is left of this month's budget;
  - it is not held, and its evals are not already running.
- **At the end of the check, Hangar accepts the rule** only when every eval ran on both sides and passes with the rule (`fixes`, or `same` with both sides passing), none breaks, none is flaky, and none tripped a tripwire. Nothing may have changed meanwhile: the rule, `learned.md`, what the automation's runs see (its eval fingerprint), the hold and `auto: low` itself.
- **What a pass shows:** an eval that passes with and without the rule shows only that the rule broke nothing it checks. For your evals to judge a rule, write ones that check what the drafts say (`body_includes`), not only that a run succeeded.
- **Otherwise the rule waits for you,** and the Inbox says why ("Hangar did not apply it: its evals found 1 that breaks"). You can Accept, Edit or Reject while the check runs; Hangar then applies nothing.
- **You are told** when the check starts and how it ends. An applied rule shows "applied by Hangar" on the Learning card, is measured like any rule, and keeps Revert.
- **It pauses itself:** for 30 days after you revert a rule Hangar applied, and while an accepted rule is judged worse.
- **Never at startup:** a check that a restart interrupted leaves the rule waiting.
- Any other value (`auto: medium`) is a health warning and applies nothing.

### Send unless you stop it: a delayed send between approving and autopilot (#75)

For an action you trust but do not want to click on each time, a draft is shown to you and goes out after a delay unless you stop it. The action's policy stays `approve`; the automation's file says which actions have a countdown:

```yaml
permissions: { team-note: approve }
send_after:
  team-note:
    delay: 30m                 # 1m to 24h: `30m`, `1h30m` or seconds; counted from when a notification reached you
    contract:                  # what may go this way at all (the same keys as an autopilot's contract); a draft outside it waits for you
      to: ["team@example.org"]
      max_chars: 600
    replies: true              # optional: it may reply in a thread (only when every draft the record was made from did)
```

An entry on an action whose policy is not `approve` does not load (a delayed send is a step before `auto`), and accepting an autopilot for the action removes the entry in the same edit.

**It is offered only for an action that can be taken back:** an agent action with an undo window (`undo_secs` above 0). A command, an action carried out by hand or one that only creates a draft never is, and an entry written by hand on such an action never counts down either: `hangar check` reports it ("has no undo window") and its drafts wait for you.

**Offered like autopilot.** After the last 5 drafts of one action from one automation, over at least 3 days, were approved by you with no edit, really sent, and made under what produces them now (the same record earned autopilot reads), the Inbox offers "Send `team-note` drafts from `pr-digest` after 30 minutes unless you stop them?" with the record, the contract built from what those drafts used, the delay and what Stop does. It is marked **Widens**, so it is never the recommendation while the automation is held. The delay is picked before accepting (10 minutes, 30 minutes or an hour). Accepting writes one `send_after:` entry (the exact change is shown first; nothing else in the file changes); **Keep as is** is remembered; Undo on the suggestion removes the entry. Each draft that goes after its countdown counts toward earned autopilot as an unchanged approval, and a stopped one does not.

**A draft with a countdown** shows "Sends at 14:30 unless you stop it" with the time left, **Stop** (key `s`), **Send** (approves at once, as always) and Reject. The Inbox list, Today's Now card and the chat offer say the same. Stop turns it into an ordinary waiting draft; it never starts another countdown.

**It never runs out unseen.**
- It starts only when you were shown the draft, as it is, with a way to stop it: you opened it in the Inbox (the page was on screen for 1.5 seconds and names the text it drew; a draft that is not that any more starts nothing), or Telegram or Slack posted the offer that names the delay and carries **Stop**. An offer that had to cut the text off carries no Stop and starts nothing (open the draft in the Inbox, which shows all of it). What was shown is stored with the countdown: a draft that changed after it was shown (and before it could count) forgets the showing and waits for a fresh open or offer. Nothing else starts it: Hangar can only hand a desktop notification to the operating system and cannot know it was seen, a plain chat alert or a webhook may reach nobody, and Teams answers before it posts. A desktop notification with buttons (#72) carries Approve and Reject and no Stop, and never names a delay, so it starts no countdown either; it is taken away when it expires instead of being replaced, and a draft that is counting down gets the same notification as any other. A draft nobody opens and no chat shows with Stop waits as today.
- It does not run while any quiet window is on (this computer's or any channel's), while you are away, while everything is paused, or while the settings or the away state cannot be read (it fails closed); opening the draft during such a time does not start it, and the open is not kept: the page says "Opened here, but quiet hours hold it until 07:00" (it asks once, does not redraw while the hold lasts, and asks again when it ends, every minute when its end is not known, and at least every 6 hours for a long one) and the countdown starts when quiet hours end if this draft is still open here and the tab is shown, or when you open it again. The time left is kept and it counts again after, with at least 5 minutes (or its whole delay when that is shorter).
- A chat's offer lasts a day and its Stop dies with it, so a live countdown's offer is replaced well before it expires: the fresh message is posted first, says how long is left ("goes in about 4 min unless you stop it", not the whole delay; for a paused countdown, that it is paused, how far off it resumes ("in about 9 h" or "3 days": never a clock time, which is wrong on a phone in another zone) and how long it goes after that; for one paused for want of a Stop, that the message is its Stop and it counts again from now), and only then is the old one closed (and edited to say so). A post that fails leaves the old one working and is tried again at the next upkeep. When no Stop is left (the offer expired, the only open offer is one that cut the text off and has no Stop, or the chat's connection is paused, so a press could not be read), the countdown pauses ("the Stop in the chat being gone") until a Stop is live again or you open the draft in the Inbox, which is a Stop that cannot go dead; an open page with such a countdown asks Hangar to make the Inbox its Stop.
- A countdown that was told (a chat showed it with Stop) but could not count yet (quiet hours, a check still running) can be stopped, and then never starts.
- A draft whose time passed while Hangar was not running (or the computer slept) waits for you; time Hangar did not watch never counts.
- A draft that is not what the countdown started on (its text, recipients or the action's definition changed) ends the countdown and waits for you. It never restarts by itself, since a restart would send a text no notification showed.

**Never for:** a held automation, a flagged case, a draft over its action's contract or the entry's own, one to somebody the automation has not sent this action to before, shadow mode, `never_auto`, `review_alone` or a destructive send, an action carried out by hand or that only creates a draft, a draft whose destination Hangar has not checked, one that would search your mailbox for its thread, a snoozed one, and an action whose last countdown send you undid. Each waits in the Inbox as today and says which; the same checks are made again at the moment of sending.

**The send is an approval's.** When the time is up the draft is sent through the one path an Inbox approval takes, against the fingerprint of what you could see when the countdown started, audited as Hangar's send (`channel: countdown`, never yours). A draft is sent once or not at all: Stop, Send, Reject and the countdown's own send are each one compare-and-set on its row, and a Stop after the send began is refused. The countdown is stored in Hangar's database (one row per draft, ever), so a restart loses none and no draft counts down twice.

**Undo.** An agent action's undo window works after a countdown's send as after an approval, and the end of the window checks everything again (a hold, a flagged case, the entry still on, the policy still `approve`, the contracts): a draft that fails goes back to you instead of going. A countdown's send that came back to the Inbox another way (the automation was held, Hangar stopped in the window) is closed, so a later Undo of your own approval never switches the step off. The first **Undo** of a send a countdown made puts the draft back in the Inbox and switches the step back to `approve` (the entry is removed, a note stays in the Inbox for 14 days, and nothing of that action counts down until you accept it again). When the file cannot be written, no new countdown starts until it is.

A running countdown's Stop is on the draft, on Today and in the chat; the action's page and the automation's page carry a "Send unless you stop it" card with **Change delay…** (only the `delay:` line changes, and a shape Hangar cannot edit in place is refused with "change it in the file by hand", in the preview too) and **Turn off**, each shown as the exact change and written only with the file's hash as previewed, for a hand-written block entry as well as an accepted offer. Each is a History row (`send_after.changed`) and its toast offers **Undo**, which puts back the old delay, or the entry as Hangar writes one (a comment inside a hand-written entry is not kept), and is itself a row (`send_after.undone`). Undo is refused, and says why, once it was used, once that action's entry was changed again, or when the file no longer has the entry as the change left it.

The friction log (Settings → Friction) counts decisions per week (what you decided; a countdown's send is not one), drafts sent because nobody stopped them and drafts you stopped, so you can see whether Stop is used.

### Earned autopilot: send on their own what you always approve (#44)

When you have approved one action's drafts from one automation, with no edit, enough times in a row, Hangar offers to let that kind of draft go on its own. It is never switched on silently, it is as narrow as what you actually approved, and it switches itself back at the first sign of doubt.

**When it is offered.** All of these hold, for one action of one automation whose policy is `approve`:

- the last 10 drafts of it (`analyse: { autopilot_after: 5–100 }`), in the order you decided them, were approved by you with no edit and really sent (a draft only saved in an outbox does not count), over at least 7 days. An approval made from Telegram or Slack counts like one made in the Inbox: you saw the full text there and it is bound to it;
- none came from a run that tripped, a held automation or a case flagged for possible injection, and none was undone in its window or had its sent text changed by the outbox;
- the action is not `destructive` (it sends with no tool its connector lists under `destructive`), not `never_auto: true` and not `never_remote: true`, and its connector is in `connectors.yaml`;
- everything that shapes a draft is what it was for every one of those drafts: Hangar's version, the AI tool, model and effort, the automation's own file (but for `permissions`, `autopilot`, `analyse`, `limits` and `shadow`), its linked skills and guidelines, `learned.md`, the knowledge it reads, `hangar.yaml`, `connectors.yaml`, `actions.yaml` and the profile values it uses. A change to any of them starts the count again.

Only your own decisions count. Evals, shadow runs, re-runs and drafts that went out on their own never do. An edit, a rejection or an undo ends the record, whatever came before.

**What is offered.** One Inbox suggestion, "Let `team-note` drafts from `pr-digest` send on their own?", with the record (how many, over how many days, the last date, the newest drafts), a contract made of exactly what those drafts used, and an undo window of 10 minutes. The contract holds the recipients, the targets and the hosts they linked (no links when none did), and a length cap at the longest body, rounded up to 50 characters: nothing wider. Where the drafts named no recipient or no target, the autopilot allows none (a draft that names one waits for you), and a draft that replies in a thread or to a message goes on its own only when every draft of the record did (`replies: true`). A wildcard in any host, recipient or target means no offer. **Change…** shows the diff, and writes only two things in `automation.yaml`, in one atomic edit that is undone if the file would no longer load:

```yaml
permissions: { default: approve, team-note: auto }     # the policy
autopilot:                                             # the contract and the window
  team-note:
    undo_secs: 600                                     # 1 to 3600, never 0
    contract:
      to: ["team@example.org"]
      links: ["github.com"]
      max_chars: 600
```

Nothing else changes. The action's own `contract:` in `actions.yaml` still applies on top, and **Keep as is** is remembered for that contract. You can write an `autopilot:` entry by hand, too; without one, an `auto` action goes as it always did (at once, no window).

**What it does.**

- A draft that passes the autopilot's contract waits out its undo window (the draft shows "sends in…", and a notification says so), then goes as the automation's own send, audited as such. **Undo** works until it goes.
- The window is ended by whichever `hangar` process is serving, not only by the one that started it: a foreground `hangar run` may exit first, and the next scheduler tick of `hangar serve` sends a draft whose window is over (the same claim and checks as the window's own timer). A send you approved whose window ended with no one timing it goes back to the Inbox, unsent, once it is more than a minute late.
- **No row, no send.** Every send, an approval, Send now, the end of a window, an autopilot's or a run's own `auto` send, writes its audit row (with the exact text) before anything goes out. If the row cannot be written, nothing is sent: an approval is refused with the reason and the draft stays in the Inbox, and an automatic send waits for you with the reason shown.
- A draft outside the contract waits for you in the Inbox, with why, as any draft does. It does not switch anything back.
- The **first rejection or undo** of an automatic draft first records, in Hangar's database, that the autopilot is stopped (before the decision itself: if that cannot be recorded the undo or rejection does not go on), and pulls every other draft of it still waiting out its window back to the Inbox. Then it switches the action back to `approve` (one atomic edit of the policy and the entry, audited as `autopilot.reverted`; an entry written in a form Hangar does not edit is left and the policy alone is set to `approve`) and leaves a note in the Inbox saying why. If the file cannot be written, the stop still holds: nothing goes on its own, and Hangar retries the edit. It is offered again only after 10 more drafts you approve unchanged.
- **Each window's timer asks again** when it ends: a draft goes only if the autopilot is still on, not stopped, the automation not held, the draft still inside the contract and what shapes it unchanged.
- A draft from a **one-off run** (run with another model or tool, a run whose files changed while it ran, one made under other inputs) simply waits for you as an ordinary approval, with the reason on it. The autopilot stays on. Only an edit to what the automation itself reads (its file, linked skills and guidelines, knowledge, `learned.md`, `actions.yaml`, `connectors.yaml`, `hangar.yaml`) counts as a change: an edit to another automation does not.
- If the model, a linked skill or guideline or `learned.md` changes after you accepted, the next draft waits and the policy is switched back, since the record no longer describes what will send.
- A hold, an unchecked reply or a draft refused by a contract behave as for any `auto` draft: nothing goes.

An automation's page shows "auto since <date>" on the action, and so does the Actions page. **Undo** on the suggestion puts the policy back and removes the entry. `analyse: { skip: [autopilot] }` stops the offers. The Friction page counts offered, accepted, kept as is, switched back, and what was sent automatically.

### Learning from your decisions

Hangar learns from what you do with an automation's drafts.

**What counts.** Each of your decisions is recorded as evidence:
- a draft you approve unchanged;
- a draft you edit before approving: the lines you removed and the text you approved;
- a draft you reject, with your reason.

Drafts from a flagged case, or from a run that showed signs of prompt injection, never count.

**When Hangar proposes.** After three edits or rejections, `hangar serve` asks the default AI tool, with no tools, for **one rule** that would have made those drafts right. The rule waits in the Inbox as a **proposed change**, with the decisions behind it.

**What a rule can be.** One line of at most 200 characters, in plain words. Hangar refuses a rule that has a link, an email address, a host name (also with a path, port, query or fragment after it) or an IP address, hidden characters or Markdown structure, whoever wrote it.

**Your choices in the Inbox:**
- **Accept** it, or edit the rule first.
- **Reject** it, with a reason. The next proposal is told your reason.
- **Snooze** it for a week.
- **Check with evals** first, when the automation has evals.
  - Each eval runs twice, without the rule and as if it were already in its guidelines (built by the same code as an accept, in the same place). If the two disagree, the one that failed runs once more.
  - The proposal then shows each eval with and without the rule. An eval is marked **breaks** (passes without it, fails with it), **fixes**, **flaky** (the repeat agreed with the other run) or **same**.
  - Nothing is written, nothing they draft is acted on, and it costs what those eval runs cost (shown first, "up to $N").
  - A check runs only when you ask, never on its own. It stops if the rule or `learned.md` changes while it runs.
  - It is never the automation's own latest set or baseline.
  - Accepting a rule that breaks an eval asks first.

**Where an accepted rule goes.** Hangar appends it as one line to the automation's own `guidelines/learned.md`. Local guidelines are always attached, so the next runs read it. Shared guidelines in `guidelines/` are never changed this way. The file is yours: edit or delete any line.

**The Learning card** on the automation page shows:
- how many drafts you approved as written in the last 30 days, as a rate once there are 10 decisions;
- how much unused evidence is waiting;
- every proposal, with **Revert** on accepted ones. Revert removes exactly that line, and refuses if you changed it.

**Measuring a rule.** Once you accept a rule, Hangar compares your decisions on drafts written in the 5 decisions before it with the first 5 written after it. It goes by when the draft was written, not when you decided, because a draft written before the rule never saw it. The rule is **kept** unless clearly worse: at least 2 fewer drafts approved as written out of 5. If it is **worse**, the Learning card says so, Hangar notifies you once, and Revert is suggested. Nothing is changed for you.

A rule is **not enough to tell** when fewer than 5 decisions came before it, or when 30 days pass without 5 decisions after it. If you edit its line by hand, it is no longer measured. While a rule is being measured, Hangar proposes no new one, so the effects of two rules are never mixed.

**Limits.**
- At most one proposal a day, and one waiting at a time, per automation.
- After two rejected proposals in a row, Hangar waits until you press **Propose again**.
- Nothing is proposed while the automation is held after possible prompt injection.
- Hangar never writes through a symlink.
- An automation that links a shared guideline named `learned` gets no proposals, because its own `learned.md` would replace that guideline.

## profile.yaml

Your named values: your address, name, handles, the lists you post to. Write each one once, here, and refer to it from any definition as `{{profile.<key>}}` instead of writing it out. Change it here, and every definition that uses it changes at once.

```yaml
name: Sam Example                                                     # short form: text
email: { value: you@example.org, type: email, description: The address I send from }
handle: { value: samexample, type: handle }
dev_list: { value: dev@lists.example.org, type: email }
home_page: { value: "https://example.org", type: url }
```

**Keys and values:**
- **Keys:** lowercase letters, digits and `_`, starting with a letter; at most 64 of them.
- **Values:** one line of at most 1 KB, with no `{` or `}` and no hidden characters.
- **Types:** `text` (the default), `email` (one plain address), `url` (`http` or `https`), `handle` (letters, digits, `.`, `_`, `-`, not starting with `-`).
- **Never secrets:** a key named like a credential (`token`, `password`, `key`…) or a value that looks like a token, or holds a link with a user name or password or a query parameter named like a credential, is refused. A credential belongs to a Hangar-run tool, which keeps it out of runs.

**Where a reference works:**

| Where | Note |
|---|---|
| An automation's `description`, `steps`, `on_finding`, `lifecycle.case` and `done_when`, its runbook, its local skills and guidelines | filled into the run's prompt |
| Skills and guidelines: `name`, `description`, body | a skill's `SKILL.md` and its top-level `*.md` are filled in the copy the run reads; scripts and other files are copied as written |
| Commands: an event source, `health` checks, a command `executor`, a command action, a Hangar-run tool's `args` | an argument that is only a reference must not become a value starting with `-` |
| `actions.yaml`: `name`, `description`, `instructions`; `contract.to` (only an `email` value), `contract.must_contain` and `must_not_contain` | every gate (the draft, your decision, the delivery, the approver) checks the value as it is now |

Anywhere else (an automation's name, inputs, match patterns, paths, hosts, a contract's `targets`, `links` or `only_for`, a knowledge pack), a reference is a problem.

In YAML, quote a value that starts with `{{`: `cron: "…"`, `command: [cat, "{{profile.handle}}"]`.

**What happens to references:**
- **Checked at load:** a reference to a missing key, or to a value of the wrong type (`contract.to` needs `email`), is a problem in the definition that uses it. It blocks that automation's runs until it is fixed; it is never filled in as an empty string. A skill, guideline or action with such a problem blocks the automations that use it.
- **Only the owner's text is filled in:** events, inputs, an agent's drafts, findings and summaries are never touched, even when they contain `{{profile.…}}`.
- **Runs never read `profile.yaml`:** it is denied like Hangar's state. A run sees only the values its own definitions use, already filled in.
- **The files keep the references:** the app shows definitions filled in, and edits from the app work on the file as written.

**Editing:**
- **Settings → Profile** lists each value with what uses it. Edit, add and remove one at a time: checked by type first, written atomically, and undone if any definition would gain a problem. A value still in use cannot be removed.
- **Audit:** every change is audited as `profile.changed`, with the key and type, never the value.
- **Evals:** a change to a value an automation uses marks its evals as changed since.
- **From the terminal:** `hangar profile` lists the values and their users; `hangar profile set <key> <value> [--type email]` and `hangar profile unset <key>` edit them; `hangar profile suggest` lists addresses written out in more than one definition, with the command to make each a value.

## Descriptions

Every automation, skill, guideline and knowledge pack has a `description` that says **what it is for and where it helps**, not what it contains, so people and AI tools can decide from the description alone whether to use or reuse it (`hangar catalog` lists them all).

- Leave it out and Hangar writes one: with `describe: auto` (the default) in `hangar.yaml`, `hangar serve` asks the default AI tool (no tools, just the file) and saves the answer into the file as a `description:` entry.
- Hangar remembers who wrote each description and the file's content without it. One Hangar wrote is rewritten when the rest of the file changes; one you wrote is never changed, only flagged as possibly out of date (keep it, or have it rewritten).
- A Markdown document's first paragraph is shown when it has no `description:`, but does not count as one.

## Tags

Automations, skills, guidelines and knowledge packs take `tags`, a list of words made of letters, digits, `-`, `_`, `.` or `/` (Hangar lowercases them and drops a leading `#`). Every Build page can be filtered by tag, and "Go to…" finds `#tag`. Tags can be edited in the app: it rewrites only the `tags:` line of the file (adding front matter to a Markdown file that has none), and the rest of the file, including its comments, stays as it was.

## A new automation from a sentence

On the Automations page, **New…** takes a sentence describing the job ("every Monday at 9, summarise my open pull requests and post a team note"). Your default AI tool (Claude Code, Codex or Antigravity) is asked, with no tools, to draft it: at most $0.10 on Claude Code; Codex and Antigravity report no cost, so a three-minute limit bounds them. Connectors are written only when the default tool is Claude Code, the one tool that can confine them. It answers a fixed shape (name, trigger, steps, what it would use), and **Hangar writes the file itself**, with its own defaults whatever the answer said:
- `permissions: { default: never }`, with only the actions you tick, at `approve`;
- connectors at `read`, and only ones that are read-only;
- no programs, hosts, folders, secrets, event source or executor;
- `timeout_secs: 900` and `budget: { monthly_usd: 5 }`;
- `lifecycle: single`;
- a schedule at most hourly, with `catch_up: skip`.

Anything more it asked for is listed for you to add yourself.

The preview shows the exact file. **Save** writes `automations/<id>/automation.yaml` in a new folder, and the automation starts **paused**, so its first run is yours. A draft is kept 30 minutes, used once, and refused if the home changed since you saw it.

## Changing an automation with one sentence (#83)

On an automation's page, **Change…** (in the Definition card) takes one sentence about what should change ("also post a short summary to the team channel", "stop flagging documentation-only pull requests"). Your default AI tool (Claude Code, Codex or Antigravity) is asked, with no tools and a fixed cap (at most $0.15 on Claude Code; Codex and Antigravity report no cost, so a three-minute limit bounds them), to propose the exact edit to the automation's **own files**: `automation.yaml`, `skills/<id>/SKILL.md`, `guidelines/<id>.md` (`guidelines/learned.md` included). It reads nothing beyond what it is given: the sentence, those files, and evidence from the last 30 days of runs, in tiers:

1. what you decided: drafts you edited (and how), rejected (with your reason), findings you dropped, re-runs with your note;
2. failures and refused commands;
3. last, run summaries and event text, fenced as outside data.

What it returns is a list of changes, each exact edits (the text to replace must occur exactly once), a reason tied to your sentence or to the evidence, and an optional `depends_on`, plus suggestions listed apart. Hangar decides what is offered, after the model, from the parsed files:

- **Own files only, and never a program Hangar runs.** A file outside that list, a change that changes nothing, edits that overlap, or a result that would not load is not offered (and says why). A change that adds or alters an `executor`, an event source's `command` or a health check's `command` is never written: it becomes a suggestion marked "by hand" (edit this in the file yourself), so neither the try nor Apply can ever run it. A skill or guideline's front matter may only hold `name`, `description` and `tags`, and its closing fence must be the first `---` after the opening one, alone on its line with nothing after it (the AI tools close at the earliest `---`, even mid-line, and a strict reader only at a bare `---` line).
- **Widening is never silent, and anything that is not wording counts.** Wording (name, description, tags, a step's words, the Markdown of a skill or guideline) is not widening. These each say what they add: a host, a program (a bare name means any subcommand and is never covered by a narrower list; an empty `allow: []` is a definition problem, not a way to say it), a folder, a secret, a connector level, a looser contract, a policy moving to `auto`, or from `never` to `approve` (a new action at `approve` is a tick: "allow a new action <id>, at approve"), an autopilot or send-after entry (and a send-after that starts to reply in threads). Tools Hangar runs for the automation (`run_by: hangar`) are never written by a change: like an executor or a command, they are a suggestion to do by hand. Every other difference (the trigger, links to skills, guidelines or knowledge, budget, limits, timeout, `enabled`, `shadow`, `analyse`, …) is a generic widening, shown as its path and `old → new` (every changed leaf, whole: a schedule's hour and its `catch_up` both appear, and a flipped `catch_up` or `first_poll` needs your words like any other value). A setting taken away (a cap, a limit) is yours only if your sentence asks for that setting by name with a removal word just before it ("remove the budget cap", "no timeout", "make the budget unlimited"); the name is the setting's own key or the one holding it, or a plain name for it ("budget", "cap", "limit", "timeout"), never a key further up. "No rush", or a removal word elsewhere in the sentence ("drop the greeting and keep the budget"), covers none, and the old value you wrote ("top 5") does not cover removing it. An edit padded with blank space (a run of more than 8 blank characters inside a line, an indent deeper than 40, more than 3 blank lines in a row, unless the text it replaces already had them) is not offered, so what you read in the diff is all that is written. A tick label is shown whole; one over 300 characters is refused ("change it by hand"), and a change that would leave a definition problem (an empty `allow: []`) is refused before it is tried. Each needs its own tick; an unticked one and anything that depends on it is left out (the dialog says "applying N of M changes"). The whole result is checked again against the ticks. A change's state and its audit row are written in one transaction, so a stop between them cannot leave an applied change with no audit row (nor an undone one): the next start finishes what the journal says was written. If the audit log itself cannot be written, the change is still settled (its files are already written, so you are never told it failed), with a warning, and its audit row is retried in the background.
- **Only your words widen, and each names the item.** A connector at a level needs both its name and the level word ("let github write", not "write a shorter summary"), an action at a policy both the action and the policy word, the default and its level; a leading `.`, `~` or `/` is part of a word (`~/.ssh` is not `ssh`). A setting that holds several values (a schedule, a budget) is judged on the values that changed, so "run it at 7" can be yours. What a change adds (the host, the level word, the program) must be in your own sentence, or in text you typed in a decision (a rejection's reason, a drop's reason, a re-run's note), matched as whole normalised tokens (case does not matter; `hooks.example.org` is not in `nothooks.example.org`; a wildcard host such as `*.example.org` is covered only by a wildcard you typed, never by `example.org`; `~/notes` gives `notes`, never `~`). A refused command, a run's error, an edited draft and every summary or event are outside text and never count. Otherwise the change is a suggestion marked "from run text only". Prose that copies a run of about 30 characters from outside text that you did not write is held the same way. The model's citations are a hint, never a gate.
- **Ticking a suggestion** gives its text to the tool again as outside text beside your sentence (a second call, started by you; the button shows the cost). It never counts as your words, so it cannot widen anything by itself: to allow a host, say it in your sentence.

The evidence is capped class by class (re-run notes, rejections, drops, edits, failures, refused commands, summaries, events), so one cannot crowd another out, and the box counts what is actually sent. Hidden, bidi and zero-width characters are removed, and the fragments that came from outside are labelled `[outside text, …]`; what you typed is `[owner wrote: …]`.

Before anything is written, the change is tried: the automation's **evals** run on the changed files (before and after shown), or, with no evals, **one shadow try** on a recent real event, which drafts and never sends (marked `shadow` in Runs). A failed try can be applied anyway only after you confirm, and it is recorded as untried; never when a widening change is ticked. Apply holds the same edit lock as every edit from the app, needs the hash of the files you previewed (a file changed since is refused), refuses an automation that has been held since the try, writes every file atomically and puts them all back if anything it touched would not load: then nothing is audited. The change is journalled before the first file is written and finished after the reload check; a stop in between is settled from the files at startup. It is then audited as `change.applied` (counts and ids only, with how many suggestions were added; your sentence is kept in the change's own row for the card and History), and **Undo** (`change.reverted`) puts the exact text back: a file already as it was is skipped, one that is neither the change's text nor the old text refuses the whole undo, and a retry after a failure finishes the rest. The friction log counts the time from opening the box to an applied change (`change.opened`, `change.applied`), how often it was applied as proposed, widening offered against ticked (`change.proposed`), and refusals (`change.refused`), told apart by why: `change.refused_stale` (the files changed after the preview), `change.refused_no_load` (the result would not load) and `change.refused_verify` (what the ticks left could not be written: nothing left, a program Hangar runs, widening nobody ticked) and `change.refused_stuck` (the write failed and some files could not be put back: they still have the change, the page lists them, and Hangar tries again at its next start). Counts and ids only, never your sentence.

## One guideline for many automations (#87)

A shared guideline (`guidelines/<id>.md`, linked from `guidelines:` in each automation that uses it) changes how every automation that links it writes, so Hangar offers one only for a rule of wording and only from two doors:

- **From Change…** (and so from Talk it through, which hands a sentence to Change… for an automation that exists): when the proposal is exactly one change that adds exactly one bullet line to a guideline file of the automation, the tool says it is general (`general: true`) and Hangar's own judgement agrees. Hangar's judgement is conservative and never the tool's alone, and it works from a closed list, not a list of what to refuse: every word of the line must be a word about how something is written (a length, a tone, a greeting or sign-off, emoji, punctuation, language, list or heading style, person and tense) or a plain function word (`the`, `with`, `no`, `never`, `keep`, `use`…). A line that asks for anything else (to ask, confirm, refuse, skip, include a key, act automatically, wait…) stays local whatever else it says, so a new way to phrase a request needs no new rule. The words that name what an automation writes (`reply`, `message`, `comment`, `post`, `write`, `note`) count only as things ("replies", "a short comment"), never as something to do ("post a comment", "avoid replying", "reply to people"); `every` or `each` with one is refused; and a turning word (`no`, `never`, `avoid`, `without`) must be said of a way of writing (emoji, exclamation marks, jargon, hedging, a sign-off), never of a part of the message ("avoid the first paragraph", "avoid the title") or a person. A capitalised word inside a sentence is a name and stays local, except `I` and `English`. On top of that list: the line must pass the learned-rule checks (no links, addresses, hidden characters or Markdown structure), be at most 160 characters of plain words (letters, spaces and `, . ; : ' ! ? - ( )`: no digit, symbol or capitalised name inside a sentence), contain no word about permission, sending or running (`approve`, `send`, `delete`, `ignore`, `command`, `policy`, `token`, …; a word is compared without its ending, so `approve`, `approved` and `approving` are one), mention no trigger or clock word (`schedule`, `weekly`, `monday`, `webhook`, `release`, `repository`, `issue`, `channel`, `action`, …), and share no word with what each automation is about (its id, name, description, tags, trigger, inputs, steps, connectors, actions and anything else written in its file). A line that fails for an automation can still be shared with the others; that automation is listed with why and cannot be ticked. When Change… adds one such line that is kept local, the offer area says why in one line. Words every kind of automation uses about its output (reply, message, comment, draft, summary, note) are not job words.
- **From a repeat:** the same rule (compared with capitals, punctuation and spacing read away, at least 3 words) in the local guidelines of two or more automations, and general for each of them, is a suggestion in the Inbox and on each automation's Learning card (`guideline.merge`, `automation_id` `home:guidelines`, no model, so all three AI tools alike). It needs at least two automations that could be ticked.

**What is written.** One new `guidelines/<id>.md` (the id is the rule's first content words, never one that exists as a shared guideline, a local one or a file) holding the rule as one bullet under a name and description Hangar wrote, a link added to each ticked automation's `guidelines:` (flow or plain block form; one with comments or other text in that entry cannot be ticked, and says to link it by hand), and, for a repeat, the one line removed from each ticked automation's local guideline (the automation must say it exactly once). A shared guideline that already holds the rule gets only the links; one that says something close (most content words in a line, or a name and description about the same thing, and a front matter of words only; a rule turned round, such as "never use emoji" against "use emoji", is never close) is extended by one line at its end, and the preview names the automations that already use it, since they read the new line too. That reaches every one of them, ticked or not, so each is judged like a ticked one: if one is held, or the rule is about it, the guideline is not extended and a new one is offered, with the reason. Every file is checked on the parsed result (a link edit must change only `guidelines:`) and the whole home must load afterwards, or every file is put back.

**The line removed from a local guideline** is judged as it is written there: it must itself be a plain rule about wording, and the preview shows it exactly as written; an automation whose copy is not (a symbol, a name, extra words) is not ticked and its copy stays.

**What is never skipped.** The preview names every automation and file with the exact lines and a hash of the files as previewed; the hash is checked again inside the edits lock. Held automations can never be ticked, paused and disabled ones start unticked. Nothing is written without the click, and for a repeat the ticks you change must be previewed again. The write is journalled first (a `changes` row under `home:guidelines`, files named from the home's root, with the exact text before and after), written file by file, loaded again and settled at the next start after a stop (all new text: it took effect; none: it never did; a mix: what is at the new text is put back and a file you edited meanwhile is kept and named). The audit log gets one `change.shared` row per automation, in each one's History. **Undo** restores every file's exact bytes and is refused, writing nothing, when any file is not as the share left it. A rule line removed from a learned `learned.md` is no longer one Hangar measures or reverts. Undo is offered while every file is as the share left it or already back as it was (a stopped Undo is finished by running it again), and not while an automation outside the share links the guideline the share made: the card names that automation, or the file that was edited.

**Turned down, applied, stale.** Keep as is means the same rule is never offered again, whichever way it is spelt: rules are compared by their words, so adding a `please` or moving a comma does not make a new one. An applied rule whose copies remain (the ones you did not tick) is not offered again either. A suggestion that went stale (the rule stopped being a repeat) is not offered again for 7 days. Stop suggesting this is offered after three turned down in a row and writes `analyse: { skip: [guideline.merge] }` to `hangar.yaml`; its Undo removes exactly those words. A held automation is checked again just before the first file is written; the only window left is the few milliseconds between that check and the last file, in which a tripwire still holds the automation and the share is words only.

Left out on purpose: a **shared skill** from a procedure (a skill is a folder that can hold scripts and tool grants, so Hangar writes none; it stays your own edit); a repeat of a line that is only similar, not the same words; and a try before the write (the text is one checked line, and the preview shows every file; evals still judge the automations as they run).

## Moving an automation to another home (#89)

`hangar export <id>` writes one automation as one readable YAML file, `<id>-<time>.hangar.yaml` under `exports/` in the home (or `--out FILE`, which must not exist). `hangar import <file>` reads one back; so do **Import…** and a drop on Automations. A bundle holds one automation and what it leans on:

```yaml
hangar_bundle: 1                 # the format; a newer one is refused with "made by a newer Hangar"
hangar_version: "0.1.2"
exported_at: "2026-12-28T10:15:00Z"
automation: issue-watch          # a suggestion only: Hangar picks the id where it lands
needs:                           # informational; an import works it out again from the files and never trusts this
  connectors: { github: read }
  profile: [email]
  machine_paths: [{ file: automation/automation.yaml, at: capabilities.paths, path: ~/src/lumen }]
files:
  automation:   { automation.yaml: "...", skills/triage/SKILL.md: "...", bin/list-issues.py: "..." }   # the folder
  skills:       { check-duplicates: { SKILL.md: "..." } }    # global skills it links
  guidelines:   { issue-voice: "..." }                       # global guidelines it links
  knowledge:    { project-docs: "name: ..." }                # pack definitions only
  actions:      { github-comment: "github-comment:\n  ..." } # the entries of actions.yaml it uses
executable: [automation/bin/list-issues.py]
```

**What goes in.** Every text is read raw from the files, never from the loaded home (which has your profile values filled in), so `{{profile.key}}` stays a placeholder. Never opened: `state/`, `runs/`, the database (drafts, run records, counts), `profile.yaml`, `hangar.yaml`, `connectors.yaml`, a pack's index and sources. Connectors, profile keys and the AI tool are named, never carried. Evals are left out unless you tick *Include its evals* (`--with-evals`), because they keep the text of real events. At most 1 MiB of text in 256 files.

**What stops an export (and an import).** Each is refused whole, naming the file and the line or rule, never a value: a symbolic link, a file that is not UTF-8 text, a file over the size of a definition, an automation that does not load, a hidden or bidirectional character, mixed line endings, a name that is not plain (letters, digits, `.`, `_`, `-`; no `..`, no leading dot), and any secret: a known token shape (`ghp_`, `sk-`, `AKIA…`, `xox…`, a JWT…), a link with a user name, password or a credential in its query, an `Authorization` or bearer value, a private key block, `NAME_TOKEN=value` or `"password": "value"`, a file named like a secret (`.env`, `id_rsa`, `credentials.json`). A long random-looking string that matches none of those (a commit hash, an id) needs your confirmation, one finding at a time (`--not-secret KEY`, or a tick in the dialog). A path under your own user folder is kept as written and warned about: `~/…` travels better.

**The import review.** The file is outside text: it is checked as text first, then shown, and nothing is written until you accept. The automation **arrives paused** (paused in the store before any file exists, no tick owed) and every knowledge pack it adds **waits for your Reindex**: nothing indexes, pulls or serves it first, and a run that links it is blocked by its health check until then.

- **Every reach is its own tick**, worked out by the same rules as Change… (a host, a sandboxed program, a folder, a secret folder, a connector level, each step of a policy: *may be drafted* and then *goes alone*, the default for other actions, autopilot, send after, a looser contract, a knowledge pack's reach), plus the AI tool it asks for and settings that act alone (`analyse: auto`, `evals: on_change`). A grant you leave unticked is **left out of the file**: the entry is rewritten without it, and the result is read back and checked before it is written. With every tick on the files are exactly the bundle's. What was earned on the other home's runs (an `auto` policy, autopilot, send after) arrives unticked.
- **An action the bundle adds to your home has its own tick, off until you tick it** ("adds `x` to your home; automations whose default is approve are offered it"), because `actions.yaml` is shared by every automation. An action is written only when you ticked it and the automation's own policy for it is above `never` (or it has autopilot or send after): a word in a step, or a declined policy, writes nothing. A policy tick for an action your home already has shows your action (its kind and command), and the default tick lists which actions it reaches. A bundle with `guidelines/learned.md` warns before it is exported, and the first time an imported automation is switched on its schedule counts from that moment, so the time it was paused is not owed as catch-up runs. While it is paused, Hangar writes nothing of its own (no description) into its files, so Undo still finds them as the import left them.
- **Programs Hangar runs outside the sandbox are red and each has its own tick, off until you tick it, with no "tick all":** the event source's command, a command executor, each health check (it runs as soon as it is imported and at every health check), each Hangar-run tool, each command action, and every file that came with the bundle and can run (a script, anything executable, anything a command names). An event source or a command executor is needed for the automation to start at all: left unticked, Import is off and says why.
- **Names the home has are never overwritten.** An id that is taken (an automation, a folder, or any record in the store) gets the next free `-2`. A global skill or guideline that differs is kept as this automation's own copy (it reads its local one first), or you use yours. A pack or action that differs uses yours, or is added as `<id>-2` (renamed in the permissions and the instructions). One that is the same is linked and nothing is written.
- **What this home lacks is named, never created:** a connector, a profile key, a tool that is not ready. The grant is still offered; the automation lands with a problem until you add it.
- **Nothing is trusted from the file:** every path is a validated name, Hangar picks the folder, and every file is created new (never over anything).

Import is bound by the review's hash: if the home changed since (a skill, a pack, an action, an id), nothing is written and you review again. It is journalled first (a `changes` row under `home:import`), so a stop halfway is settled at the next start. **Undo** puts back the exact bytes while every file is as the import left it, nothing outside the import uses what it made and the automation has not run. `hangar import` prints every tick with its key and writes nothing unless run in a terminal (each tick asked, default no) or given `--accept KEY` for each one you allow; `--pick skill:ID=home|local`, `knowledge:ID=home|rename` and `action:ID=home|rename` answer a clash.

All three AI tools read bundles the same way; what differs is what the review tells you about this home (connectors and limited tool grants run only on Claude Code, so an automation that needs them says so against your default tool).

## Fixing everything safe at once (#74)

On Health, **Fix all safe (N)** (key **Shift+A**) applies together every fix Hangar can make without an AI tool, that can never widen what an automation may do, and that starts nothing running. The card lists each one in words first; the button opens the exact combined change, one block per fix with its reason and what was checked, and nothing is written until **Apply**. A fix is safe only when all of these hold, each judged by Hangar from the files, never from what anything said about its own change:

1. **No AI tool is asked.** Only Hangar's own deterministic fixes and suggestions.
2. **It can never widen.** A definition fix (a knowledge pack, a skill or a guideline that does not load, fixed by Hangar's own rules: a value quoted, a misspelt key renamed) must change wording only (names, descriptions, tags, a step's words, the Markdown of a skill or guideline), keep the number of lines and add no hidden character. A file that does not load has no grants to compare, so any line outside wording keeps the fix out. And the whole file goes live with the fix, not only the lines it changed: an automation that links a skill, guideline or pack that does not load runs without it today, and once it loads every unchanged line of it is part of that automation's runs. So a skill or guideline may hold only `name`, `description` and `tags` in its front matter (read the way Change… reads it, failing closed; `allowed-tools`, `hooks`, `model` and the like keep it out), and a pack that a loaded automation links is left out ("it would bring the pack's sources and access into … runs": use Fix… to review it); a pack nobody links may stay in. As a last check the dry run (below) refuses any fix after which a loaded automation gains a link that did not resolve before, unless the file was proved words only. A connector level lowered to what its runs used is compared on the parsed files before and after with the same list Change… (#83) uses to mark a widening: anything that list does not know to be harmless is a widening, and the fix is left out. `hangar.yaml`, `profile.yaml`, `connectors.yaml` and `actions.yaml` are never fixed in a batch.
3. **It starts nothing.** An automation whose own file does not load has not been running: fixing it would start it, which is not a narrowing, so it is left out ("it would start … running again; use Fix… on it", with a link to the automation). The same holds for any fix after which an automation that was not loaded would load: Hangar checks that in a dry run, on a private copy of the definitions, before the live definitions are ever reloaded.
4. **The file then loads, whole.** The dry run, and again after the write, must show no problem left in the file; a fix that leaves one is put back (Fix… alone keeps a fix that leaves a different problem; a batch does not).

The kinds that qualify are: Hangar's own definition fixes of packs, skills and guidelines; a connector level its runs never used, lowered (all of one automation's levels are one fix: one combined diff, one write, one Undo); a local knowledge pack whose index is behind its files, reindexed (it fetches nothing and changes no definition file). Left out, each named with why in the card: a definition Hangar has no fix of its own for (Fix… can ask your AI tool, on your click), an automation's own file, a one-click grant or a new host, anything on a held automation, and a global skill, guideline or pack that a held automation links (a hold state that cannot be read counts as held), a remote pack (its Reindex stays your click, with a link), a pack's own Refresh (it runs commands and fetches sources, so it stays your click, with a link), and Tighten… (it narrows but drops actions you may want again, so it has its own list and click). Listing the fixes judges the pending grant suggestions again, so it can mark one stale, as every list of them does; it writes no definition.

**Fix… on one definition** (and `hangar check --fix`) is the owner's own choice, so it does not refuse: when the whole file would bring front matter keys beyond name, description and tags, or a linked pack's sources, live in an automation's runs, its preview carries a warning line ("This file will load with allowed-tools: Bash, hooks: … in <automation>'s runs."), and `hangar check --fix` applies such a fix only with `--yes`.

**Applying is per fix, not all-or-nothing.** Each fix takes the edit lock, checks the hash of the file you previewed inside it, proves itself safe again on the file as it is, and runs the dry run (connector levels too, on the file as it would be). **The journal comes first:** a row (`batch_fixes`, migration 48) is written as `pending` with the changed lines and the hash of the file before and after; then the file is written atomically and the registry reloaded; then the row becomes `applied` (a compare-and-set). A stop in between is settled at startup from the file, for rows older than two minutes (a younger one may be another process's fix in progress on the same home; claimed suggestions get the same grace): at the text the fix left, it is finished and audited (marked finished at startup); at any other text, the row goes. A fix whose file changed since the preview, or that would not load, writes nothing (or is put back) and is named with why; the others still go on. If a file cannot be put back, the outcome says it was made and is left as fixed, never "not applied". Two fixes in one file are one fix. Every applied fix has its own audit entry (`definition.fixed`, `definition.tuned`, with `batch`, `batch_n`, `batch_of` and the journal row `fix`) and its own row in the History of the automation it changed ("… · 2 of 4 in one Fix all safe"), with an **Undo** on that row while the fix is still applied. A fix to a global skill, guideline or pack belongs to no one automation, so it appears in the Audit log, not in a History (the preview says so). The batch adds one `health.fix_all` entry holding counts only (applied, refused, left out), and only when something was applied: a batch in which nothing went in records nothing. A refused fix of a batch that did apply is kept beside it, so a reload still shows it.

**Undo.** The result card of every batch that still has a file fix to undo (a batch of only a reindex has none) has **Undo all** and an Undo on each fix; a level fix says what Undo does ("widens github again to write"). Hangar keeps only the changed lines and the hash of each file before and after (never the file): Undo re-reads the record inside the edit lock (two Undos racing undo it once and audit once), writes only a plain file inside the home, rebuilds the text before from the kept lines, only while the file hashes to what the fix left, and refuses anything it cannot rebuild exactly. A file you changed since is kept as it is and named in a dialog; the others are still put back. The file is written first and the record flipped after it, so a stop in between is settled when Undo is tried again; a level fix whose suggestions were undone from their own cards settles by itself. Undo covers file fixes only: a reindex has nothing to undo (reindex again to go back). Each undo is audited (`definition.fix_undone`, `definition.untuned`) and shown in History.

The friction log counts, on this machine only and never text, how often it is opened (`fixall.opened`), confirmed (`fixall.applied`, with how many fixes went in and whether every one did) and refused, by why (`fixall.refused`: `stale`, `no_load`, `unsafe`, `gone`, `failed`). Settings → Friction shows them as a card.

## Why it does (not) run

Every automation's page says in one line why it does not run now (paused, held, a budget reached, the disk, its definition), or when it runs next and whether that run will be blocked by a failing health check, and what happened to its last run and, for an event source, its last event. Pausing and `enabled: false` stop it firing on its own; Run still works. A hold, a budget reached or a full disk refuse Run too. A spend ledger that cannot be read stops everything under a budget the same way (fail closed) and raises one Inbox item and notification a month, not a line in the log alone. A Retry claim that never became a run (Hangar stopped mid-press) is taken over by the next Retry after five minutes.

## Alerts

Everything Hangar tells you is one **alert**, of a fixed kind: `approval`, `run_failed`, `run_blocked`, `held`, `budget`, `disk`, `source`, `delivery`, `deadline`, `limits`, `evals`, `knowledge`, `learning`, `system` or `recap` (the weekly recap, sent where the recap is switched on and never routed by a channel's kinds). The **Alerts** page (Govern) keeps at most 5000 of them, for at most 90 days, and sends them on.

- **This Mac** (named **This computer** wherever Hangar does not run on macOS, such as Linux; the page asks the server which, and nothing stored or sent changes name: the target stays `macos` in the API and the files) gets a notification with the full detail, as before (`notifications: false` in `hangar.yaml` turns them off). Kinds can be muted from the page. On **Linux** the same notification appears through the desktop's notification service (`org.freedesktop.Notifications` on the session D-Bus), with the same title and text, shortened and stripped of control characters. Hangar talks to it in its own process, so no program is started and the text is on no command line. Without a desktop session (SSH, a server, WSL, a service started outside one), or when nothing answers within a few seconds, the notification is skipped quietly and nothing fails: alerts still reach your channels, and Health's "Desktop notifications" row says why and suggests routing alerts to a chat. On WSL it says so in those words: WSL has no desktop session bus. A service that does not answer is asked again a minute later, not by every alert; at most 16 notifications wait to be sent and more are dropped; and Health never waits on the service (the row appears once its answer is in).
- **Channels:** Slack (an incoming webhook), Microsoft Teams (a workflow), Telegram (a bot token and a chat id) and a webhook (any `https` address that takes JSON: ntfy, Discord, your own). Each gets the kinds you pick; a new channel gets every kind but `learning`. WhatsApp is not planned.
- **Teams:** in a channel, Workflows → "Post to a channel when a webhook request is received", then paste its URL. Hangar posts an Adaptive Card: the kind as a heading (red for critical, amber for a warning) and the same text as the other channels. The URL must be on `logic.azure.com` or `api.powerplatform.com` with `/workflows/` in its path; the old Office 365 connector addresses (`webhook.office.com`), which Microsoft is retiring, are refused, and so are government and other national clouds. The workflow must let anyone with the link trigger it. Teams answers before it posts, so "sent" means Teams accepted it: if a test does not appear, check the workflow's run history.
- **What leaves the Mac is only Hangar's own words:** the automation's id, what happened, numbers and a link back to this app, for example `pr-review: a run failed. Open: http://127.0.0.1:7878/#/runs/…`. Never a run's title, text, errors, a draft or an event. The link works only on this Mac. The webhook gets JSON: `kind`, `severity`, `automation`, `text`, `link`, `at`.
- **Secrets** (a webhook address, a bot token) are entered on the page, kept in `state/alerts.json` (0600; runs can never read `state/`), shown masked, and never in a definition, the audit log or an error. An address must be `https`, on port 443, a public host name (no IP address, no user or password); a Slack one must be on `hooks.slack.com`; a Teams one on a workflow host. A webhook is a third party: whoever runs it sees what you route to it.
- **At once or a daily summary** (Kinds and timing…, per channel and for this Mac):
  - A daily channel gets its non-critical alerts in one summary at a local time you pick. Held, disk and system alerts always go at once.
  - The summary counts alerts by kind and automation, in Hangar's own words, with a link to the Alerts page, for example "Hangar, since yesterday 09:00: A run failed: 3 (pr-review 2, ci-watch 1). Open: …".
  - It goes once a day, at or after its time. A day missed while Hangar was stopped goes at the next start, and a day with nothing sends nothing.
  - One that fails waits and is tried again after 15 minutes, then hourly. A stop in the middle sends it again rather than losing it, so a summary can rarely arrive twice.
  - Switching a channel back to "at once" sends what was waiting as one summary.
  - This Mac's summary is one notification.
- **Sending:** Hangar's own `curl`, resolving the host each time and refusing a private address, with no proxy and no redirects; only the HTTP status is kept. Each send is tried 3 times. At most 5 alerts of one kind go to a channel in an hour; the next one after that says how many were held back. A channel that keeps failing is told about once on this Mac, never to itself. Alerts waiting when Hangar stopped are sent when it starts again. **Test** sends a fixed message.

### Interrupt only when it is worth it (#50)

Hangar judges how urgent each alert is, once, for every way of telling you (this Mac, each channel, the digest). The settings live on the Alerts page (kept in `state/alerts.json`, not in `hangar.yaml`).

- **Every alert declares its own rules when Hangar raises it**, and Hangar's cleanup only reads them (never a per-kind guess afterwards, so a new kind of alert cannot be added without choosing):
  - **urgency**: critical, normal or low, or a time rule (a deadline is normal until it is within the hour, then critical, also while it waits held);
  - **when it lapses**: never (always delivered), or when its draft leaves pending, or when its suggestion or proposal is decided. A read that fails means it still applies;
  - **whether a snooze may hold it back**: a critical alert never is, unless your snooze said to silence critical ones.

  | Alert | Urgency | Lapses when | A snooze may hold it back |
  |---|---|---|---|
  | `held` (a hold), `disk`, `system` | critical | never | no (unless you said so in the snooze) |
  | `deadline` | normal, critical within the hour | never | yes (no once critical) |
  | `approval` (a draft waits) | normal | its draft is no longer pending | yes |
  | `run_failed`, `run_blocked`, `budget`, `source`, `delivery` (an approved action failed), `evals` | normal | never | yes |
  | `learning` about a suggestion | low | the suggestion is decided | yes |
  | `learning` about a proposal | low | the proposal is decided | yes |
  | `learning` (other), `limits`, `knowledge` | low | never | yes |
  | an alert stored before this (no rules) | normal | never | no |

  Critical alerts are sent at once, even in quiet hours; normal ones at once outside them; low ones only in the one digest, once you set its time (until you do they are routed like normal alerts, so nothing waits for a digest that does not exist).
- **Quiet hours**, per channel and for this Mac: a start and an end (`22:00` to `07:00`), and the days a window starts on. They are read on your clock exactly like a schedule, so a daylight-saving change neither loses a window nor repeats it. What would interrupt you inside them is held in the database, and goes out as **one message** when they end, with counts and a link, also when Hangar was stopped through the end of the hours (it goes at the next start). Critical alerts break through unless you turn that off for that channel; that is an explicit setting.
- **One digest** (the time on the Alerts page): the same counts for every channel and this Mac, never a draft's text. The counts are exactly the alerts that pass claimed and still apply by the rules they declared: a held draft alert whose draft was decided meanwhile, or that you snoozed, is dropped when it would be released, never counted; an alert that became critical while held goes out as critical on its own. Low alerts wait for it, and it replaces each daily channel's own time. It never goes inside quiet hours; it waits for them to end.
- **One notification per alert and channel.** Whatever form it takes (a chat message with buttons, a plain message, a line in a folded message), an alert is one record for a channel, and whoever claims it finishes it: if a chat message cannot be posted, the plain message goes in its place, once; a pass that finds the record claimed by another does nothing. A claim whose Hangar stopped is finished within 15 minutes (at the next start at once). The one deliberate second message: a plain message sent because a reply was still being checked is followed by the offer with buttons once the check is done. After a chat refused a post and the plain message went in its place, a recovered chat is not offered that draft's buttons again: you decide it from the Inbox.
- **Chat buttons keep working.** A held draft's Approve and Reject buttons are never sent in a folded message, and none is minted during quiet hours. When the hours end, a draft that still waits is offered in a chat that can carry the decision as a fresh offer, once; the folded message leaves it out. A draft never has two live buttons.
- **Snooze** (Inbox, **Snooze…** or `z` on an open draft, suggestion or need): the row leaves the list until a time you pick (in 1 or 3 hours, tomorrow at 09:00, Monday at 09:00, or a moment), then comes back with a note. It is stored with the time it ends, so it returns even if Hangar was stopped meanwhile.
  - It changes only what the list shows and what notifies. It never decides a draft, lifts a hold, or changes a gate or a policy: a held automation stays held and blocked while its row is snoozed.
  - A held automation and a full disk are snoozed at most 4 hours at a time, and a draft is never snoozed past its run's or case's deadline; Hangar says when it cut a snooze short.
  - A critical alert about a snoozed row is still sent, unless you tick "Also silence critical alerts about this row" in that snooze.
  - A held alert is dropped when it is released only if it announced something that no longer waits (a draft decided or snoozed, a suggestion or proposal no longer pending); a failed delivery, a hold, a disk or any other kind is always said, and a read that fails never drops one.
  - A snooze of a need ends only at its time, by you, or when the check that knows says the episode is over (the disk or health check passing); a reload or an unreadable definition never ends one. A worse state (a disk that goes from low to full) or a new episode is a new cause, and is not covered.
  - A snooze covers only what it was set on, and only while that is still waiting: a draft decided elsewhere (sent, failed, in its undo window) is back at once and what happens to it is never silenced, and a new hold (or a new low-disk episode) is never pre-snoozed by one set on an earlier one.
  - A draft's snooze dialog shows the latest it may end (its earliest deadline). A snoozed draft is also left out of the Inbox count, the Overview, Today, batch groups and the chat (no button is minted for it).
- **Away until (#71)**: one switch, in Settings → **Away** and on Today (**Away…**): "Away until Friday 18:00". While it is on Hangar keeps working and stops asking; when you are back (the time passes, or **Back now** in the banner every page shows) one list and one folded message per channel say what happened.
  - **It lives in Hangar's own state**, not in `hangar.yaml`: `state/away.json` (written only from the app, audited as `away.on`, `away.changed` and `away.off`), so the switch can be flipped from the page. It is read on the clock, so a restart keeps it and it ends by itself at its time, also if Hangar was stopped through it. A file that cannot be read is said on the card, is never written over, and holds nothing (Hangar then interrupts as usual, which loses nothing).
  - **What goes on:** schedules, events, runs and the drafts you have let Hangar send on their own (earned autopilot) are not looked at. **Nothing waiting is decided by being away:** a draft that needs you, a held automation (it stays held) and a suggestion wait exactly as they are.
  - **What is held:** normal and low alerts, on every channel and this Mac (this computer off macOS), by the same rule quiet hours use (one rule decides, so an alert is held once and released once, whether away, quiet hours or both hold it; the one digest never goes while it holds). Stale-case reminders (`lifecycle.stale_after_days`) are not raised while away and are raised by the first pass after you are back.
  - **Critical alerts break through by default** (a held automation, a full disk, a reminder about a deadline in its last hour). Clear **Critical alerts still break through** for one period and they wait with the rest: they go out as critical, on their own, the moment you are back. When away and quiet hours both hold a target, critical alerts go only if both let them.
  - **A deadline inside the period:** a waiting draft whose deadline falls before you are back is named on the switch, with what happens: its reminder is held until its last hour and then breaks through (or waits too, if you cleared the box). It is never decided for you.
  - **On return:** Today says "Welcome back" and tells one list, counted from when you left: what went out on its own, what ended, then what waits, soonest deadline first, then critical ones. Each channel set up when you came back, and this Mac (this computer off macOS), gets one message (counts and a link to Today, never a draft's text), which also carries what the hold kept, even when nothing was; a channel you connect afterwards is not greeted for a return that already happened. It is claimed in the database before it is sent, so a second pass never sends it twice; a failed post, or a Hangar stopped before it went, makes it due again, so it is sent at least once, like the digests. A target still inside its own quiet hours gets it when they end. If you switch away on again before the message of an earlier return was said, that return is recorded but its messages are not sent: you are away again, and the return that ends the new period says everything held meanwhile.
  - **Changing it while on** keeps the same period (so the return is said once) and shows its own end time. Every change and **Back now** names the period the page was drawn from; if another browser changed it, or it ended, the request is refused ("Away changed elsewhere") and the page shows it as it is now. At most 90 days at a time.
- **Recorded (friction log):** notifications per day, ignored rate and time to action as before, plus how many were held (by a summary, the one digest, quiet hours or away mode), how many were folded into one message, and how many rows were snoozed and came back. For away mode: how many rows waited when you came back and how long they took to clear (from the return to an empty Inbox). Counts, durations and ids only, never text.

### Approve where you are (#43)

Telegram and Slack can carry the decision on a waiting draft, so a draft that is already right can be approved without opening the app. It is opt in per channel (Alerts → the channel's **Approve from chat…**) and never replaces the Inbox.

- **What the chat shows:** the same as the Inbox: the automation and the action, the message it replies to (the sender and subject Hangar read), where it goes (the people the run named, the target, the subject), the full text between `--- Draft text ---` and `--- Draft text ends ---` with every line starting `┃ ` (so no line of it can pass for one of Hangar's own, whatever characters it uses), and the automation's own "why" (every word of the text, the subject, the target and the people is written the same way as the "why" below, so nothing the agent wrote can become a link in a chat app, and Hangar asks Telegram and Slack never to make a preview or unfurl of any message, so no chat service fetches a page for it; the Inbox has the exact text. The "why" is one line, with every full stop that is not at the end of a word written `[.]` (the ASCII one and its fullwidth, ideographic, halfwidth, one-dot-leader, small, Arabic, Armenian and Syriac look-alikes, whatever is next to it), every `@` or look-alike written `[at]`, every `://` written `[://]`, and invisible joiners removed, so no domain, email or scheme link survives, nor a dotted-quad address (`1.2.3.4`); other numeric forms, such as dotless or shortened addresses (`2130706433`, `127.1`), stay as plain numbers (`1.2.3.4` shows as `1[.]2[.]3[.]4`); a dot between two ASCII digits stays otherwise, so plain numbers, prices, versions of up to three parts and undotted phone numbers (`$3.50`, `0.5%`, `v2.1`, `2.1.3`, `1,000.50`, `5551234567`) are left as they are, and a chat app may still offer to dial a number; a sentence's final full stop and an ellipsis stay too), with **Approve**, **Reject** and **Open in Hangar** (a link to the Inbox on this Mac; Telegram does not take a local address in a button, so there it is in the text). A text too long to read in the message is cut, says so, and gets **Reject** and Open only: Hangar will not approve text you were not shown.
- **Outbound only.** Telegram: Hangar asks for button presses (`getUpdates` long polling) with the bot you already set up; the chat must be your own private chat with the bot, so its id and the owner (your Telegram user id, from `@userinfobot`) are the same number: every offer carries the draft's text into that chat, and Hangar refuses to set it up, or turns it off, for any other chat. Slack: Socket Mode, an outbound WebSocket opened with an app-level token (`xapp-…`, `connections:write`), a bot token (`xoxb-…`, `chat:write`) that posts, the channel (it must be a direct message with the app, an id starting with `D`: every offer carries the draft's text, so a channel or group message, which others read, is refused, and a setting saved earlier with one stops carrying decisions) and your member id. Every button press is answered in the offer's thread (done, refused, too late, or busy), as Telegram answers each press; Telegram's `getUpdates` is asked for in small pages, and an answer that cannot be read is asked again for one update and, if that one alone is too big, passed over. Hangar still listens on loopback only and needs no public address.
- **One decision per text.** Each button carries a one-time token bound to the draft, a hash of the exact text and recipients shown, and an expiry of 24 hours. A press goes through the same gate as the Inbox, which refuses it if the draft changed, was decided somewhere else, or the button was used or expired. A decision anywhere (the Inbox, Telegram, Slack) edits the other messages to say what happened and where. An approval waits out the same undo window as in the Inbox (Undo is in the Inbox); nothing is decided by a timeout or a lost connection.
- **Connections that fail** are retried with a growing wait (with jitter, and Telegram's own "retry in N seconds" honoured); the wait goes back to the start only after a connection stayed up for a minute. Presses are handled in tasks of their own (eight at once), so a slow one never stops the connection. Changing the channel (its bot, chat or tokens), or removing it, closes its open messages ("this channel changed, so these buttons no longer work") so none lingers unanswerable. Undoing a decision edits the chat message that said "approved" and clears where the draft was decided; a later decision in the Inbox is shown as the Inbox's.
- **Only you.** Every press is checked against the owner id you gave and the chat the offer was posted in, before the button is touched; anyone else is refused and audited (`remote.refused`: the first from a presser, then one a minute that says how many were left out). A compromised chat account can approve only what Hangar offered there, and only for actions you allowed remotely.
- **Never offered in a chat** (Inbox only, with the reason on the draft's page): a draft of a held automation or a flagged case (possible prompt injection), a draft over its action's contract, an action marked `never_remote: true`, an action whose send or draft tool its connector lists under `destructive` (matched as broadly as the connector could grant it: the same name, a `*` pattern, a server entry, or a rule such as `Bash(gh pr close *)`; an action whose connector is not in `connectors.yaml` fails closed), and a reply Hangar has not (or could not) check where it goes. The same checks run again at the press.
- **Recorded.** The audit log names the channel of every decision (`channel`: `inbox`, `telegram`, `slack` or `desktop` on `draft.sending`, `draft.approved` and `draft.rejected`), and the friction log keeps where each decision was made and the time from the notification to the decision per channel.
- **Secrets** (the bot and app tokens, your ids) live in `state/alerts.json` (0600) with the channel's own secret, never in a definition, the audit log or a log line, and are shown masked.
- A **test offer** (Send a test offer) posts a message whose Approve button only checks that your press reaches Hangar; nothing is decided.
- Turning it on routes `approval` ("A draft waits") to the channel: the offer replaces the plain alert there, even for a channel on a daily summary. A channel that cannot post the offer gets the plain alert.
- **macOS notification buttons are not built.** `osascript` cannot add them (its `display notification` takes a title, a subtitle and a sound only), and they would need a signed native helper app, which is the native macOS wrapper on the roadmap; until then a macOS notification opens the Inbox (the Alerts page says so). On Linux a desktop notification can carry the buttons: see below.

### Short replies in chat (#80)

Where Approve from chat is on, you can answer a draft's message with a few words instead of opening the app. Reply to the draft's own message (Telegram: reply to it; Slack: reply in its thread). The words are fixed and read by a parser, never a model:

| You write | What happens |
|---|---|
| `snooze 1h`, `snooze 3h`, `snooze tomorrow`, `snooze monday` (also `snooze until monday`, `snooze for 3h`) | The draft leaves the Inbox until then (09:00 for tomorrow and monday), as **Snooze…** does, and never past its deadline. Every message still offering the draft (in either chat) is closed with "snoozed until …", and a fresh one is posted in each of those chats when the snooze ends, once (a snooze from the Inbox does this too) (quiet hours or away time defer it; a held run or a refusal settles it, and a failing chat is retried after 1 minute, doubling to 1 hour). |
| `why` (or `why?`) | Hangar answers with the run's summary and the automation's reason, quoted like the offer. The buttons stay. |
| `reject` | Rejects the draft, like the Reject button. |
| `reject: <reason>` | Rejects it and keeps your reason (at most 500 characters), as one typed in the Inbox. The colon is required. |
| `help` or `?` | The list above. |

Anything else gets one short help reply and changes nothing. **A typed reply can never approve or send:** there is no such word, so "approve", "yes" and "send it" are only unknown text; Approve is the button, bound to the exact text shown. A reply acts only on the draft whose message it replies to, only from your own account, and only while that message is live (not used, not expired, draft unchanged); otherwise you get one line saying so and nothing is decided. Someone else's reply gets no answer in the chat and one audit line. Replies are recorded by kind, never by text (a rejection's reason is kept as the rejection's). The offer message ends with `Reply: snooze 1h · why · reject: reason` when it is whole. When every slot is busy your reply is told "Hangar is busy"; a message you forward, or send through another bot, is not read as a reply; the same delivery twice is read once. The Inbox shows "by a reply" on the decision, and Alerts shows "Last reply" apart from "Last press".

Slack needs its app to send message events: add the bot event `message.im` and the scope `im:history` (the conversation is always a direct message with the app), then reinstall the app. While the connection is up, Alerts says "Replies: no message heard since Hangar started" until one arrives (it is not kept across restarts), with the steps. Telegram needs nothing; replies reach the bot even in a group with privacy mode on.

### Approve from notifications (#72)

On Linux, the desktop notification of a waiting draft can carry the decision too: **Approve**, **Reject** and **Open**. It is opt in (Alerts → the desktop card's **Approve from notifications** switch; off by default) and goes through the same gate as the chat buttons and the Inbox.

- **Where it works.** A notification server on the session D-Bus that lists `actions` and `body` in its capabilities (GNOME, KDE and most others). Without them, with no session bus, or with `notifications: false`, the switch says why it cannot be turned on and notifications stay plain. On macOS it is not available: `osascript` cannot add buttons to a notification, and Hangar ships no signed helper app, so a macOS notification opens the Inbox.
- **What it shows.** The chat message's text: the automation and action, the people, the subject, the full text between `--- Draft text ---` and `--- Draft text ends ---` with every line starting `┃ `, the automation's own "why", and where to open it. Approve is there only where a banner can show it whole: a draft text of at most 400 characters and 8 lines, and a notification (the header, the "Replies to" line, recipients, subject, target and the "why" included, the footer link aside) of at most 900 characters and 20 lines (the characters are what bind: a reply with a long "why" can lose Approve even with a text under 400; the line limit is a backstop), with no character altered to send it; anything longer, or a head crowded with recipients, gets Reject and Open only, with "Too long to approve here: open it in Hangar", as in a chat.
- **One decision per text, only from the notification server.** Each button works once, for 24 hours, for exactly the text that was sent: the whole text goes to the notification server in full, a server may still show less of it (daemons clip long bodies), and the Inbox shows all. Only a signal from the bus name that owns `org.freedesktop.Notifications`, for a notification Hangar itself got back from `Notify`, counts: anything else, from any other program on the bus, is ignored. A press that finds the draft changed, decided elsewhere, held or over its contract is refused, with the reason in a notification of its own, and nothing is sent. A decision anywhere (the Inbox, a chat, another notification) takes the notification away; dismissing it kills its buttons. **Open** (or a click on the notification) opens the Inbox page of the draft.
- **Never offered:** during quiet hours, while the draft is snoozed, when the desktop shows alerts in a daily summary, when `approval` is muted on the desktop, and for the drafts a chat never carries (held automation or flagged case, over contract, `never_remote: true`, destructive tools). A draft held for quiet hours is folded into the summary notification, which has no buttons.
- **Runs cannot press, and Hangar checks it first.** A run is not told where the session bus is, its sandbox must refuse a connection to it, and Verify safety checks that with a stand-in for the bus (the line "The desktop session bus cannot be reached"). Some notification daemons (dunst, mako) let any bus client invoke a notification's action, so buttons exist only while every installed AI tool has passed that line on its current version: until then the switch says which tool to verify, notifications stay plain, and open ones are taken away. The card also says which program answers as the notification service: with no daemon holding the name, any program of yours could claim it, which is your own authority, shown rather than prevented.
- **A notification can outlive its offer.** If Hangar's call to the notification server timed out after the server had already shown the notification, that notification stays on screen with buttons that do nothing (their tokens were released), beside the plain notification Hangar then sends; ignore it or clear it, nothing is decided by it.
- **Recorded.** The audit log names `desktop` as the channel of a decision, and the Inbox shows "Approved from the notification".
- The text of the draft shows on your screen and stays in your notification centre until you clear it: turn this on only where that is fine.

## hangar.yaml

**Verify safety runs itself (`agents.<tool>.auto_verify`, on by default; #42).** An AI tool runs only after its installed version passed Verify safety. When a tool's version changes, Hangar notices (the tool's `--version` at start, before each run and on the scheduler's timer) and runs the same Verify safety probe in the background, with the tool's own login, once per new version. It costs what the button costs, a few cents on tools that report cost, and is counted in the spend ledger. The record and the audit line say it was started by Hangar. Meanwhile a run that needs the tool waits, queued and holding no run slot ("waiting for Verify safety" on the run); it starts when the check passes. If the check fails or cannot run (no network, signed out, out of credits), the run is blocked with the reason and the Inbox gets one row for the tool, with Re-check and Open, however many runs were waiting. A run that has waited 45 minutes is blocked loudly. A pass is quiet: an audit line and the AI tools page. Hangar checks a tool only when it is used (the default tool, or an automation that runs on it) and checks each version at most once by itself: after a failure, Re-check is yours to press. `auto_verify: false` for a tool restores the older behaviour for it: runs are blocked until you press Verify safety.

```yaml
listen: 127.0.0.1:7878                 # loopback only
max_concurrent_runs: 2
default_agent: claude                  # for automations without `executor:`, and for triage
agents:                                # per tool, all optional
  claude: { binary: claude, model: sonnet, effort: medium }
  codex: { binary: codex, model: gpt-6.2-sol }
  antigravity: { binary: agy, auto_verify: true }   # auto_verify: false turns off the automatic safety check for this tool (below)
describe: auto                         # auto | off: write missing descriptions with the default tool
claude_binary: claude                  # older spelling of agents.claude.binary
triage_model: haiku                    # model for triaging action items (default: the tool's)
notifications: true                    # desktop notifications (macOS, Linux) for approvals and failures
tick_secs: 15                          # how often the scheduler wakes
min_free_disk_gb: 5                    # below: Health warns and tells you; below a fifth: runs wait (0: off)
max_workspace_gb: 5                    # a finished run's workspace is cut down to this (largest files first); a re-run refuses a bigger copy (0: no cap)
workspace_keep_days: 0                 # remove finished runs' workspaces after this many days; records stay (0: keep for good)
friction_log: true                     # record, on this machine only, how much effort Hangar asks of you (never text); false records nothing new
analyse: { skip: [] }                 # what Hangar may not suggest for the whole home: alerts.digest, alerts.quiet (or alerts.quiet.slack)
auto_retry_waits_secs: [300, 1800]     # the waits before each automatic retry of a run that failed for a passing reason: at most 2, so at most 2 retries (empty: none)
baseline_tools: [ls, cat, head, tail, wc, grep, rg, find, diff, sort, uniq, pwd, echo, date, which, file, shasum,
                 cd, mkdir, cp, mv, touch, tee, printf, test, tr, cut, basename, dirname, realpath]
pass_env: []                           # more of Hangar's environment variables AI tools get (warned if they look secret); a proxy named here keeps its password
secret_paths_extra: [~/notes/private]  # more paths no run may read (the built-in ones always apply)
reads: open                            # open (default: a run reads anything not denied) | granted: only its workspace, grants, linked knowledge, automation folder and what its tool needs (#69)
capture_hotkey: ctrl+option+h          # the menu bar app's global capture shortcut (macOS, #91): cmd, ctrl, option and shift, then a to z, 0 to 9, space or f1 to f20; `off` turns it off. Left out of the file while it is the default
budget: { monthly_usd: 50, per_run_usd: 2 }  # USD caps: every AI-tool call per month; Claude Code runs' default per-run cap
                                       # every Claude Code run; none can start another program
```

**Free disk.** Health measures the free space on the disk that holds the home every 15 minutes. Below `min_free_disk_gb` it warns and you are notified. You are notified again if it gets worse, and otherwise at most once a day. Below a fifth of it (1 GB by default), runs wait, as with a reached budget:
- new starts are refused with the reason;
- a run queued earlier is blocked when its turn comes;
- triggers do not fire and knowledge packs are not refreshed, so events wait at their source and schedules catch up as they are set to.

`min_free_disk_gb: 0` turns both off. A run already in progress when the disk fills fails with what it could not record, and sends nothing on its own.

**Workspaces.** A run's workspace is the one place every tool lets it write, so its size is bounded where Hangar can: when a run ends and its workspace holds more than `max_workspace_gb` (counting regular files, never following links), the largest files are removed until it fits, and a required item "Workspace cut down" names what went (and an audit row `run.workspace_trimmed`). A re-run whose earlier workspace is bigger than the cap does not copy it: the run fails saying why. A run that tripped is not cut down: its files are what you look at. When a run ends, AI-tool config in its workspace that is new or differs from what the workspace held when the run started (`.agents/`, `.Agents/`, `.codex/`, `.mcp.json`, `.claude/settings.json`, instruction files such as `AGENTS.md`… at any depth, any spelling) is renamed `<name>.quarantined`, never deleted, because a session started in that folder later would load it and run its hooks outside any sandbox; Hangar's own `.claude/skills` (also in a re-run's `previous/`) stays, and a required item "Config set aside in the workspace" (audit row `run.config_quarantined`) names what moved (#40 Y5-F04), and also what could not be moved, which folders could not be looked through (a run made them unreadable, or their path is too long: links and config inside were not checked) and whether the workspace was too large to look through. A folder a run made unreadable never keeps the workspace in `live/`: it is reported, the rest is settled as usual, and `workspace_keep_days` pruning gives the owner's access back (never through a link) before removing it (#40 Z3-F05). A skill under `.claude/skills` that Hangar did not copy there is set aside too. When a run ends, anything it left running (a background helper that left the run's process group) is stopped before its workspace is settled; a required item "Processes of the run kept running" (audit row `run.survivors`) says so, and if one cannot be stopped the workspace stays in `live/` until none is left. Settling never follows a link, whatever such a process swaps in meanwhile: a name it refused to touch is reported as a required item "Workspace changed while it was settled" (audit row `run.settle_refused`) (#40 Z3-F01). Nothing bounds a run while it works beyond its timeout and the free-disk check. `max_workspace_gb` is at most 100000 and `workspace_keep_days` at most 3650. `workspace_keep_days` removes old finished runs' workspaces (every 15 minutes, audited as `workspace.pruned`); the run's record, transcript and drafts stay, and a run held for a possible injection keeps its workspace. Both are in `hangar.yaml` only.

**The menu bar app (#91, macOS).** `hangar app install` builds a small app on this Mac from Swift sources inside the `hangar` binary (it needs Apple's Command Line Tools: `xcode-select --install`), signs it ad hoc (no developer account), and puts it in `~/Applications/Hangar.app` (macOS 13 or later; bundle id `io.github.pawansikawat.hangar`; a folder of that name that is another app is never replaced). Run it again to update the app after upgrading Hangar; `install.sh` does that for you when the app is installed, and never installs it otherwise. `hangar app status` says what is installed; `hangar app remove` quits the app, deletes it and ends its session. The app shows the Inbox's waiting count in the menu bar (a red dot when one is critical, a pause mark when everything is paused), and its menu opens the Inbox, pauses and resumes everything, starts Hangar when it is not running (through your login shell, so your AI tools find your PATH; it logs to `state/serve.log`), and switches Start Hangar at login (macOS keeps that setting). A global shortcut (`capture_hotkey`, default Control-Option-H) opens a box over any app: Return saves the text as an item that Hangar triages, the first line the title, at most 4,000 characters; Shift+Return starts a new line, Esc closes. If Hangar is not running the text is kept and the box offers to start it. Quitting the app never stops Hangar. The app only counts, captures and pauses: it shows no text from a draft or an item, takes no decision, writes no file and listens on nothing. It has a session of its own (Settings → Sessions, "Menu bar app"), which can call three routes and nothing else; Sign out everywhere ends it and the app connects again. While an AI tool failed Verify safety's `app-channel` line ("The menu bar app's way into Hangar is closed to runs") the app is refused until that tool verifies again and passes it; if a tool can never pass it (its sandbox hides the program), `hangar app clear-gate <tool>` at your terminal opens the gate, and the audit log says so. The key is the physical key in that position on an ANSI keyboard, so on a Dvorak or AZERTY layout the letter shown is the key where it sits on a US one. Change the shortcut under Settings → Menu bar app, or by editing `capture_hotkey` in `hangar.yaml`.

**The friction log.** With `friction_log: true` (the default) Hangar records, in its own state (`state/hangar.db`, table `friction`), how much effort it asks of you: the time, clicks, keys and waits behind each decision, interruption and setup step. It shows them under Settings → Friction (p50 and p90 per measure, a weekly trend, the five slowest decision kinds, per automation and action) so each change can be judged by the numbers.
- **Never any content.** An event has a closed set of fields, and none holds text. Every field, in the order of an export's columns: `session` (a random id per browser tab, or per Hangar process), `kind` (what happened, from a fixed list, such as `draft.decided`, `click`, `view.leave`, `notification.sent`), `element` (an id of a button, page, dialog, channel, error kind or suggestion family, such as `inbox.approve`: made from the page's markup, never its words), `entity` (a draft, run or automation id), `automation`, `action`, `how` (`approve`, `edit` or `reject` on a decision; `from_sentence` or `from_example` on a New… step: which way the automation was made), `bucket` (how much of a text an edit changed: `0`, `<10%`, `<50%` or `>=50%`; never the text), `count`, `duration_ms`, `flag`, `mono_ms` (milliseconds on the recorder's monotonic clock: it orders one session's events) and `at` (the wall clock, for grouping by day and week). Ids are at most 64 characters from letters, digits and `. _ : # -`, so a sentence does not fit; the server refuses anything else, and any field not listed. Keys are recorded only when they are a shortcut key and nothing is focused for typing; what you type, a draft, a prompt, an item, a search or a file path is never read.
- **Never leaves the machine.** Nothing is sent to an alert channel, an AI tool or anywhere else, and the module has no network code (a test reads its sources and fails if one gains a network or program call). Export writes only a local file: `hangar friction export --csv|--json [--out FILE]`, or the Export button, which writes a new file `exports/friction-<time>.csv|json` in the home, readable only by you, and never replaces a file (two exports in one moment get different names). An export holds only what the retention keeps: rows older than 180 days are pruned first. Earlier exports are ordinary files in `exports/`: Delete all does not remove them.
- **What is recorded.** The engine records a draft ready, decided (how, an edit's size bucket, how long it waited) and undone; an automatic send; a notification sent or held for a summary, by channel and kind (notifications per day are counted per channel and in all, a day without one as 0); a run waiting on you (a hold, a failed preflight, a start that could not happen) and how long a hold lasted (a run waiting while Hangar checks a tool by itself is kept apart, as `wait.verify`: only a release counts, a timeout does not, and it never mixes with the holds only you can clear); the Inbox's length and its oldest waiting draft every 15 minutes; the New… funnel (opened and given up from the page, drafted, saved, first run, enabled, with the time from each step to the next: the steps are joined on ids, one for each New… from opening to save, one for each drafted text, the automation after saving, so two New… in flight never mix and a redraft counts once) and Fix… (opened, asked, applied, problems needing a hand edit; the opening and the apply share an id for that problem); the first good run of a home; suggestions offered, accepted, rejected and put back, by family; refused actions. The page records element-id clicks and keys, a page entered and left with how long and how many times you acted in it, when a draft was first shown and the clicks, keys and time before you decided it, dialogs opened and closed, error toasts by kind (`conflict`, `invalid`, `forbidden`, `not_found`, `server`, `network`, `local`), the same action tried again within 30 seconds, `?` opened, ⌘K and Go to… use (with whether it found nothing, and how long finding took), back and forward, and three or more clicks on one target within a second.
- **Never in the way.** Events are batched and best effort. A full disk or any failed write drops the events; it never delays or fails a decision. A tab sends at most 100 events per batch. Durations use a monotonic clock; a draft's age from ready to decided spans restarts, so it is the difference of two saved times. A draft is decided once: approve, Undo and decide again counts as one decision (the last), and a draft undone and not decided again is none; the time to decide runs from the latest time you arrived at the draft. A notification held for a daily summary, the digest or quiet hours counts as held, and the message that folds several held ones counts once as sent and once as folded (#50).
- **You decide.** `friction_log: false` (or the switch on Settings → Friction) records nothing new; what was recorded stays until you delete it. Events older than 180 days are pruned, the log keeps at most 200,000 events (the oldest go first), and Delete all on that page empties it.

**Automatic retries (#73).** A run that failed for a reason that passes on its own is tried again later by itself, up to twice, after the waits in `auto_retry_waits_secs` (5 and 30 minutes; each 1 to 86400 seconds, at most two of them; empty turns it off). You hear about the failure only when the last try failed too: the attempts that will be retried raise no action item and no alert, and the usual failed-run alert then says how many retries came first and why no more follow.

- **What counts as passing is read from what the tool reports in its own fields, never from words.** On Claude Code the result line says it: `api_error_status` 429 or `api_error_type` `rate_limit_error` (a rate limit), `api_error_status` 500, 502, 503, 504 or 529 or an `overloaded_error` (the provider is down or overloaded), and `api_error: connection_failed` (a refused or lost connection). Beyond that, a run of an AI tool that timed out before it made a single tool call (read from the transcript's own call blocks; a line that cannot be read counts as a call). **Codex and Antigravity are never retried automatically**: Codex's `error` and `turn.failed` events carry only a message, and Antigravity's `result` only an `error` string and `finished_reason: error` (checked 2026-12-23 against codex-cli 0.179.0 and a local server answering 429 and 529, and `agy`'s own result line): a status that exists only in a sentence is not something Hangar will act on. Their failures alert at once, as before (a timeout before any tool call is the one case that applies to them).
- **Only runs that cannot have acted.** The rule that decides whether a cheaper-model twin may be tried (`Engine::acts_beyond_drafts`): the automation's resolved grants are the built-in baseline programs, no writable folder, no host, no Hangar-run tool, connectors at most `read`. Any other run is never retried on its own, and its failure says so.
- **Never held, flagged or tripped.** A held automation, a flagged case or any sign of prompt injection on the attempt ends the retries, and so does pausing the automation; the failure is announced with the reason. A run that is not real work (an eval, a shadow try or a twin) is never retried.
- **Budgets.** A retry is an ordinary run: metered and refused over a monthly cap or a per-run cap. A retry that cannot start is dropped and the failure announced.
- **One run at a time.** The automation's next run, started by its schedule, an event or you, makes a pending retry give way (it is dropped and the failure announced) and stops a running one. Your own Retry on the failed run takes the pending retry over without a word. A retry, yours or Hangar's, runs on the AI tool and model of the run it repeats, and yours also keeps a re-run's note and cost cap; Retry works once per run (a second press, in another tab too, is refused: open the retry).
- **A restart.** A pending retry is a row in `state/hangar.db` (a time, not a timer), so it survives. It is settled by one compare-and-set, so it is never run twice, even by two Hangars on one home. One that was due more than an hour ago (Hangar was not running), or that was claimed but never became a run, is dropped and the failure announced, never run late.
- **The run page** says "Retrying automatically at 14:35 (1 of 2)" or "Retried automatically (2 of 2)" and links every attempt; the Runs list shows the same beside each run. Settings → Friction counts failed-run alerts per week (before and after), the failed runs retried automatically and the retries that succeeded.

**One Hangar per home.** A second `hangar serve` on a home that is already being served stops at once with "already running", before it touches anything, so the first one's runs go on undisturbed.

**Who can use the app.** Hangar listens on loopback only, and even there it answers only a browser you signed in from the terminal: `hangar open` (or `hangar serve --open`) opens it with a one-time link, good for 30 seconds, and that browser keeps its own session until it sits unused for 30 days. The browser is handed a private page under `state/open/` that forwards to the link, never the link itself, so other users of the Mac cannot read the code from the process list; `hangar open` returns at once; the page is removed when the code is used or replaced by a newer one, and when `hangar serve` starts. `hangar open --print` prints the link instead; both say "Hangar is not running" and exit with an error when no `hangar serve` is running; Settings → Sessions, or `hangar open --rotate`, signs every browser out. Sessions live in `state/authority` (only their hashes), which runs cannot read.
