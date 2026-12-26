---
name: hangar-automation
description: >-
  Use when creating or changing a Hangar automation: turning a recurring job
  ("review every pull request", "brief me on each [DISCUSS] thread",
  "weekly PR digest") into an automations/<id>/automation.yaml with the right
  trigger (manual, schedule, event), steps, linked skills, knowledge and
  guidelines, least-privilege capabilities, per-action permissions, finding
  rules and health checks; then validating it with `hangar check` and trying
  it with a cheap run.
---

# Writing a Hangar automation

An automation is a folder in the Hangar home: `automations/<id>/automation.yaml`,
plus optional `runbook.md`, local `skills/` and local `guidelines/`. Hangar runs
it on its trigger, confines what the agent may touch, and turns its result into
findings, action items and drafts. Nothing outward happens without the
automation's permission for that action.

This skill is procedure. **Every format fact comes from the installed binary**,
never from memory: run `hangar docs automation` (and `hangar docs home`,
`hangar docs connectors`, `hangar docs actions`) before writing YAML.

## Step 0: find the binary and the home

1. `hangar --version`. If it is missing, stop and say how to install it
   (the repository's `install.sh`, or `cargo install --git <repo> hangar`).
2. The home is `$HANGAR_HOME`, else `~/Hangar`. If it does not exist, offer
   `hangar init` (it writes examples and keeps existing files).
3. Read what is already there before adding anything: `ls automations skills
   guidelines knowledge`, `connectors.yaml`, `actions.yaml`. Reuse a global
   skill, guideline or knowledge pack instead of writing a near-copy.

## Step 1: pin down the job (ask only what you cannot infer)

- **Outcome**: what does a good run leave behind? (a summary, findings, action
  items with owners, drafts of outward messages)
- **Trigger**: started by hand (`manual`), on a clock (`schedule`, cron), or by
  new things somewhere (`event`: a command that prints one JSON object per
  line with `id`, `case`, `title`, `url`; `match` filters new cases). One
  thread = one case; replies become follow-ups.
- **Lifecycle**: what one case is, when it is done (`done_when`; a message
  pattern in `close` when one says so), what new events on an open case do
  (`on_update`), and after how many quiet days you want to be asked
  (`stale_after_days`). One-shot jobs: `lifecycle: single`. Ask about replies
  and feedback explicitly; they are what a first draft forgets.
- **Inputs**: what varies between runs (a PR, a version)? Declare them
  with descriptions and defaults; event runs get the event instead.
- **What it reads and runs**: connectors (and the lowest level that works),
  local programs, folders, hosts.
- **What it may do outward**: which actions in `actions.yaml`, and for each:
  `auto`, `approve` or `never`. Give an action a `contract:` (recipients,
  targets, link hosts, length, phrases, `only_for`) for what must hold on every
  draft, whoever approves it; `auto` is only reasonable behind one. A new
  automation with any `auto` action needs `shadow: 5` written into it (nothing
  adds it for you): its auto drafts then wait for the owner until five runs'
  drafts were approved as written.
- **AI tool and budget**: leave `executor` out for the home's default tool, or
  `claude` / `codex` / `antigravity` with model and effort (`max_budget_usd`
  is Claude only), and a `timeout_secs`; or `command` for a script that writes
  `result.json`. Connectors and limited tools need Claude Code (`hangar docs
  automation`, "AI tools").

## Step 2: least privilege, always

- **Paths**: grant only the folders the job needs. `write` only for a work
  folder. Never a grant that contains the Hangar home, and never `write`
  inside it (Hangar refuses both: the agent could change its own
  permissions). Read definitions folders (`~/Hangar/skills: read`) if needed.
- **Tools**: name each program; for risky ones, allow only subcommands
  (`{ name: git, allow: [log, diff] }`), never a bare shell.
- **Programs that need your login** (`gh`, `aws`, `kubectl`): runs never read
  credentials, so list the read-only commands the job needs as a tool Hangar
  runs (`run_by: hangar`, typed `params`, `match` to limit repositories). The
  run calls them and never holds the token. See `hangar docs automation`.
- **Connectors**: the lowest level (`read` before `draft` before `write`).
- **Network**: only the hosts the job fetches from (each AI tool's sandbox
  enforces the list); `network: any` only when it truly needs the open web.
- **Permissions**: `default: never`, then name each action it drafts:
  `approve` for most, `auto` only for internal, reversible actions. With
  `default: approve`, any run could draft for every action in `actions.yaml`,
  and Health warns. Name `never` for anything irreversible or public that the
  automation should not even propose (for example a merge or a public comment).
- **Knowledge** sources are read-only to agents; keep big context there,
  not in the prompt.

## Step 3: write it

- `name`, a `description` that says what it is for and where it helps (not
  what its steps are), and `tags`. Without one, Hangar writes one.
- A `lifecycle` (Step 1).
- `steps`: 3–7 short, checkable steps, each with `instructions` that say what
  to produce, not how to think. Long procedures go in `runbook.md`
  (`runbook: runbook.md`) or a skill.
- `on_finding`: one rule per kind of outcome (`when` → `then`), saying which
  item (priority, owner) or which draft to propose.
- `health`: a check for anything the run cannot work without (a login, a
  service), with a `remedy` that is a command when it can be.
- Link `skills`, `knowledge`, `guidelines` by id; local ones (in the
  automation's folder) are attached automatically.
- The owner's address, name, handles and the lists they post to are never
  written out: use `{{profile.<key>}}` (`hangar profile` lists the keys;
  `hangar profile set <key> <value> --type email` adds one). Quote a YAML value
  that starts with `{{`. `hangar docs profile` says where references work.
- `analyse:` only when the person asked for it: `skip:` facets Hangar must
  never suggest, `min_signals:` for guideline rules, `auto: low` to let Hangar
  apply its own wording rules once every eval passes with them (only with
  evals that check the drafts). `hangar docs automation` lists the facets;
  an unknown one is a health warning, not a load error.
- YAML traps: quote a value containing `: `, or use a `>` block; quote
  regexes (`match: { title: '^\[PR #' }`).

## Step 4: validate, then try it cheaply

1. `hangar check`: no problem may mention the new file, and its health must
   not fail. Fix and re-run until clean.
2. Try it with `hangar eval <id>` (its drafts are never acted on). A real run
   (`hangar run <id> -i name=value`, or the Run button) can send for real: it
   carries out `auto` drafts and lets a connector above `read` act. Never do
   a real run of an automation that has an `auto` policy, a connector above
   `read` or a command executor unless the owner has said to; offer it, say
   what it can send, and otherwise try a `read`-only or `approve` copy. When a
   real run is agreed, use a small budget (lower `max_budget_usd`, a cheaper
   `model`) and an input that names nothing real you could not afford to touch.
3. Read the run page: the transcript (did it use the skill? any permission
   denials?), findings, items and drafts. Tighten the steps, guidelines or
   grants, then raise the budget back.
4. Write two or three evals in `automations/<id>/evals/<name>.yaml` (`hangar
   docs automation`, "Evals"): the typical case, and the case that must go
   the other way (a failing check that must be a finding and no +1). Run them
   with `hangar eval <id>`, and once they pass, `hangar eval <id> --accept`
   makes that set the baseline. Eval events must not name real threads or PRs
   the automation's programs could act on.

## Done means

- `hangar check` is clean for the automation.
- One trial (an eval, or a real run the owner agreed to) produced the expected
  kind of result, and every denial in it is
  understood (either the grant was missing on purpose, or it was added).
- The report to the user names the file, the trigger, what it may do outward
  and with which policy, and what the trial cost.
