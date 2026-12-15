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
  state/hangar.db                 runtime records (do not edit)
  runs/<run-id>/                  each run's prompt, transcript and workspace
```

Ids are folder or file names: lowercase letters, digits, `-` and `_`. Unknown fields are errors, so a typo is reported instead of ignored. A value containing `: ` must be quoted or written as a `>` / `|` block.

Programs named in definitions (event sources, command executors, checks) run without a shell, in the automation's folder (connector checks and actions run in the home). A program written as a path (`./poll.sh`, `../../bin/x.py`) is resolved against that folder; a bare name is looked up on `PATH`.

## automation.yaml

```yaml
name: Release vote                     # required
description: What it does, in a sentence or two.
enabled: true                          # false: triggers never fire (manual runs still work)
tags: [release]

trigger:                               # manual (default) | schedule | event
  type: event
  source:
    type: command                      # prints one JSON object per line, each with an "id"
    command: [python3, ./poll.py]
    interval_secs: 900                 # at least 30
  match: { title: '^\[VOTE\]' }        # field → regex; all must match to open a new case
  closes_case: { title: '\[RESULT\]' } # a matching event closes its case instead of running
  first_poll: seed                     # seed (default): remember existing events; run: run them

# trigger: { type: schedule, cron: "0 9 * * 1-5", catch_up: latest }   # latest | all | skip

executor:                              # claude (default) | command
  type: claude
  model: sonnet                        # optional
  effort: high                         # low | medium | high | xhigh | max
  max_budget_usd: 10                   # the run stops past this cost
# executor: { type: command, command: [sh, ./run.sh] }

timeout_secs: 7200                     # default 2 h

inputs:                                # asked for on manual runs
  - { name: rc, description: The RC to test, required: true }
  - { name: python, default: "3.12" }

steps:                                 # the agent follows them in order
  - title: Verify signatures
    instructions: Check every .asc against KEYS.
runbook: runbook.md                    # optional longer instructions

capabilities:                          # what it may touch (enforced)
  connectors: { github: read, gmail: draft }
  tools: [gpg, uv, { name: gh, allow: [pr view, pr diff] }]
  paths: { ~/work/rc: write, ~/src/project: read }
  network: [dist.example.org, pypi.org]

skills: [gpg-verify]                   # global skills; local ones are always attached
knowledge: [project-repo]
guidelines: [public-voice]             # global guidelines; local ones are always attached

permissions:                           # what it may do outward, per action
  default: approve                     # auto | approve | never
  dev-list-reply: approve
  vote-minus-one: never

on_finding:                            # given to the agent verbatim
  - { when: every check passes, then: Draft a +1 listing the checks that ran. }
  - { when: a new blocking issue, then: Add a required item for me to confirm it. }

health:                                # extra preflight checks
  - name: Release keys reachable
    command: [curl, -sfI, https://example.org/KEYS]
    remedy: Check the network.
    warn_only: true                    # a failure warns instead of blocking
```

Path grants never reach Hangar itself. A grant that contains the Hangar home (such as `~` or `~/Hangar`) is a definition problem: as a read grant it would deny runs their own workspace under `runs/`, and as a write grant it would let an agent change Hangar. Inside the home only reads are allowed, such as `~/Hangar/skills: read`, because a write grant there could let an agent rewrite its own permissions. A definition problem fails the automation's health check, which blocks its runs.

### Events and cases

An event source prints JSON objects, one per line:

```json
{"id": "m-123", "case": "thread-7", "title": "[VOTE] Release 1.0", "url": "https://…", "from": "…"}
```

- `id` (required) identifies the event; each id is handled once.
- `case` groups events into a thread (default: the id). The first matching event opens a case and runs. Later events on the same case start **follow-up** runs even if they do not match (a reply is not itself a `[VOTE]` mail), and their prompt lists what earlier runs on the case did.
- An event matching `closes_case` closes the case; events on a closed case are ignored.
- Other fields are kept and shown to the agent. The source gets `HANGAR_LAST_POLLED_AT` in its environment.

### What a run gets

The task prompt holds the inputs, the event, the case history, the steps, the runbook and the finding rules. The appended system prompt holds Hangar's ground rules, the actions it may propose (with their policies), the guidelines, the knowledge (with paths) and the skills. Both are saved in `runs/<id>/` and shown on the run page.

A Claude run ends with a structured result (summary, outcome, findings, action items, drafts). A command executor writes the same JSON to `$HANGAR_RUN_DIR/result.json`; without it, a zero exit is a plain success. It also gets `HANGAR_RUN_ID`, `HANGAR_WORKSPACE`, `HANGAR_INPUTS` and `HANGAR_EVENT`.

## connectors.yaml

```yaml
github:
  name: GitHub
  levels:                              # read < draft < write < destructive, cumulative
    read: ["Bash(gh pr view *)", "Bash(gh api *)"]
    write: ["Bash(gh pr comment *)"]
  check:                               # without one, health reports "unverified"
    name: gh is signed in
    command: [gh, auth, status]
    remedy: Run `gh auth login`.
```

Level entries are Claude Code tool names (`mcp__server__tool`) or permission rules (`Bash(cmd *)`).

## actions.yaml

```yaml
dev-list-reply:
  name: Reply on the mailing list
  type: manual                         # you send it; approving copies the text and marks it sent
github-comment:
  name: Comment on a PR
  type: command
  command: [gh, pr, comment, "{target}", --body-file, "-"]
  stdin: body                          # body | subject | target
  timeout_secs: 120
```

Placeholders: `{target}`, `{subject}`, `{body}`, `{run_id}`, `{draft_id}`. Each becomes exactly one argument, never shell text. An approved action that fails becomes a required action item with the approved text attached.

## knowledge.yaml

```yaml
name: Project repository
purpose: The source of truth for how the code works.
sources:
  - { type: git, path: ~/src/project, pull: true }   # refreshed with `git pull --ff-only`
  - { type: dir, path: notes }                       # relative to the pack's folder
  - { type: url, url: https://example.org/docs }     # the agent may fetch this host
refresh: "0 2 * * *"                   # when to refresh (cron)
max_staleness_hours: 24                # older than this, health warns
trust: high                            # high | medium | low
tags: [code]                           # for finding and filtering in the app
```

Source paths are given to agents read-only. Set `pull: false` for a working clone you change by hand.

## Skills and guidelines

Markdown, with optional front matter:

```markdown
---
name: Verify signatures
description: How to check .asc files against KEYS.
tags: [release]
---
Steps…
```

Without front matter, the first `# heading` is the name and the first paragraph the description. A skill's whole folder (scripts, references) is copied into each run that uses it.

## Tags

Automations, skills, guidelines and knowledge packs take `tags`, a list of words made of letters, digits, `-`, `_`, `.` or `/` (Hangar lowercases them and drops a leading `#`). Every Build page can be filtered by tag, and "Go to…" finds `#tag`. Tags can be edited in the app: it rewrites only the `tags:` line of the file (adding front matter to a Markdown file that has none), and the rest of the file, including its comments, stays as it was.

## hangar.yaml

```yaml
listen: 127.0.0.1:7878                 # loopback only
max_concurrent_runs: 2
claude_binary: claude
triage_model: haiku                    # model for triaging action items
notifications: true                    # macOS notifications for approvals and failures
tick_secs: 15                          # how often the scheduler wakes
min_free_disk_gb: 5
baseline_tools: [ls, cat, head, tail, wc, grep, rg, find, diff, sort, uniq, pwd, echo, date, which, file, shasum]
```
