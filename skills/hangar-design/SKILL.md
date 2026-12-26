---
name: hangar-design
description: >-
  Use when someone describes work they repeat ("every time a new issue
  comes in I reproduce it and reply", "each Monday I go through open PRs", "when
  someone reviews my PR I fix and push again") and wants Hangar to take it
  over, or wants an existing automation to handle more of it. Maps the problem
  onto Hangar's pieces (automation, trigger, steps, skills, knowledge,
  guidelines, connectors, actions, lifecycle), reuses or extends what the home
  already has, asks only the questions that close real gaps, then writes or
  edits the files and validates them.
---

# Designing Hangar automations from a problem

The person describes a job, not a YAML file. Your work is to understand the
whole life of that job, find what Hangar already has for it, ask about the
gaps, and leave behind definitions that pass `hangar check`. Format facts come
from the binary (`hangar docs automation`, `hangar docs home`), never from memory.

## Step 0: what exists

1. `hangar --version`; the home is `$HANGAR_HOME`, else `~/Hangar` (offer
   `hangar init` if it is missing).
2. `hangar catalog --json`: every automation, skill, guideline and knowledge
   pack **with what it is for** (its description), what uses it, each
   automation's trigger, AI tool and lifecycle. Read it before proposing
   anything. Descriptions say where something helps; judge reuse by them, and
   open a file only when a description looks like a match.
3. `hangar verify` shows which AI tools are ready and what each enforces.

## Step 1: restate the job as a lifecycle

Write back, in the person's words, one short paragraph and this table. Every
row is either known from what they said, or a question for Step 3.

| Stage | Question |
|---|---|
| **Starts** | What starts one piece of work? A message, a PR, a date, a person asking? (trigger: `event`, `schedule`, `manual`) |
| **One case** | What is one piece of work? One thread, one PR, one week? |
| **First pass** | What should the first run do and leave behind (summary, findings, items, drafts)? |
| **Updates** | What new things arrive while it is open (replies, review comments, CI results, feedback on your draft), and what should happen for each? |
| **Outward** | What does it say or do in the world, where, and who approves it? |
| **Done** | When is it finished (merged, `[MERGED]` posted, decision made)? Who can tell: a message that matches a pattern, the agent on a later run, or you? |
| **Stalls** | What if nothing happens for days? After how long should you be asked? |

The **Updates** and **Done** rows are the ones people forget: an issue automation
written for the first message is useless when the reporter replies to
your answer; a PR automation that stops at the first push misses every review
round. Always ask about them unless the person already answered.

## Step 2: map stages to Hangar

- **Starts / One case** → `trigger` (+ `match`), and the event's `case` field
  (an id that stays the same for every message about that piece of work).
- **First pass** → `steps` (3–7, each saying what to produce), `on_finding`.
- **Updates** → `lifecycle.on_update: follow_up` (a follow-up run sees what
  earlier runs did); steps that say what a follow-up does differently
  ("on a reply to your answer, answer the question or draft a correction").
- **Outward** → drafts through `actions.yaml` actions, each with a policy in
  `permissions` (`default: never`, each action it drafts named, usually
  `approve`; `never` for what must never be proposed;
  an `auto` policy on a new automation comes with `shadow: 5`),
  and a `contract:` on the action for what must always hold (who it goes to,
  which links, `only_for`). Messaging apps (Slack, GitHub comments, mail) are
  `command` or `agent` actions.
- **Done** → `lifecycle.done_when` in plain words (every run is told it and can
  close the case with a reason) and `lifecycle.close` when a message pattern
  says it (`{ title: '\[MERGED\]' }`). One-shot jobs (a weekly digest) are
  `lifecycle: single`.
- **Stalls** → `lifecycle.stale_after_days`.
- **What Hangar may suggest** → `analyse: { skip: [...] }` in the file, and the
  home's own `analyse.md` for rules about what it proposes (both the owner's).
- **How-to knowledge** → a skill (reuse one whose description fits); **rules of
  tone or format** → a guideline; **big changing context** (a repository, an
  archive) → a knowledge pack.
- **What it may touch** → least-privilege `capabilities` (see the
  hangar-automation skill, Step 2). **Which AI tool** → leave `executor` out to
  use the default; automations with connectors or limited tools need Claude Code.
- **How it may improve itself** → `analyse:` (`hangar docs automation`, "What
  Hangar may suggest"). By default Hangar may suggest anything for it: a rule
  learned from your edits, a slower schedule, a cheaper model, a lower
  connector level, a tighter contract, and each suggestion waits for you. Ask
  only when the person has a firm view:
  - "Is there anything Hangar must never suggest here?" → `skip:` (for example
    `trigger.schedule` when the cadence is fixed by someone else);
  - "Should a rule wait for more of your decisions?" → `min_signals:` (3–20);
  - "May Hangar apply its own wording rules once its evals all pass?" →
    `auto: low`, which needs evals that check what the drafts say, not only
    that a run succeeded. Never set it without evals.

## Step 3: reuse first, then ask about the gaps

1. For each piece, say whether it **reuses** an existing definition (name it,
   quote its description), **extends** one, or is **new**.
2. If an existing automation already covers the start of this job, propose
   **editing it** (a new follow-up step, a lifecycle, a new action) instead of
   a second automation. Show the change as a diff of its `automation.yaml`.
3. Ask only the questions you could not answer, together, each with a
   suggested answer the person can accept:
   - "How often should this run?" (schedule) or "Where do the messages come
     from?" (event source)
   - "When someone replies to your draft, should it answer, or just tell you?"
   - "When is one of these done, and can a message tell (for example a
     `[MERGED]` subject)?"
   - "After how many quiet days should Hangar ask you to check on it?"
   - "Which of these may it post on its own, and which wait for you?"
4. Wait for answers. Do not invent a schedule, a channel or a policy.

## Step 4: write or edit

- New definitions: follow hangar-automation, hangar-skill, hangar-guideline and
  hangar-knowledge for each kind.
- Edits to existing files: change only what the plan says; keep comments and
  order. Never rewrite a whole file to change one block.
- Every definition gets a `description` that says **what it is for and where
  it helps**, not what it contains ("Catches failing tests and missing licence
  headers in a pull request before you review it", not "Runs make test and a
  header check").
  Leave it out only if the person prefers: Hangar then writes one itself.
- Every automation gets a `lifecycle`.
- Addresses, names and handles go in the profile, never in a definition: when
  the job mentions one, propose a `{{profile.<key>}}` (reuse a key from
  `hangar profile`, or add one with `hangar profile set`). `hangar profile
  suggest` finds ones already written out more than once.

## Step 5: validate and show

1. `hangar check`: nothing may mention the new or edited files; fix and re-run.
   A `fix:` line under a problem is a fix Hangar can make itself (`hangar check --fix`
   applies it; read a fix that touches more than wording before adding `--yes`).
2. `hangar catalog` to confirm the new pieces read well next to the old ones.
3. Offer one cheap run (`hangar run <id>`), say what it will cost, and say what it can send: a real run carries out `auto` drafts and lets a connector above `read` act, so for those prefer `hangar eval <id>`. Never run it without the owner's go-ahead.
4. Report: the lifecycle table filled in, each file created or changed (with
   the diff for edits), what it may do outward with which policy, and what is
   still a known gap the person chose to leave.
