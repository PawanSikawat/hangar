---
name: hangar-skill
description: >-
  Use when writing or improving a skill for Hangar automations: a SKILL.md
  (global under skills/<id>/, or local to one automation under
  automations/<id>/skills/<id>/) that teaches an agent how to do one task
  (check a pull request, summarise a thread, triage an issue), with scripts
  or references beside it, tags, and a test through a real run.
---

# Writing a Hangar skill

A Hangar skill is an agent skill (the `SKILL.md` format Claude Code, Codex and Antigravity share): a folder with a `SKILL.md`, copied into
every run of every automation that links it (global skills by id; local
skills automatically). It holds **how to do one task**. Behaviour rules belong
in guidelines, hard limits in the automation's capabilities and permissions,
and changing facts in a knowledge pack.

Format facts come from the binary: `hangar docs skills`.

## Step 1: decide its place

- **Global** (`skills/<id>/`) when more than one automation could use it.
- **Local** (`automations/<id>/skills/<id>/`) when it only makes sense for one.
- Look for an existing skill first; extend it rather than adding a near-copy.

## Step 2: write the front matter

```markdown
---
name: <id>
description: <when to use it, in the words a task would contain>
tags: [<topic>, ...]
---
```

The description decides when the agent picks the skill: start with "Use when",
name the concrete situations and objects (file names, commands, systems).

Never write the owner's address, name or handles out: use `{{profile.<key>}}`
(`hangar profile` lists the keys). Hangar fills the value in what the run reads.

## Step 3: write the body as a procedure

- Numbered steps an agent can follow and check, in order. Each step says what
  to run or read, and what to look at in the output.
- Commands exact and copyable; anything version-specific is read at run time
  (`--version`, a config file), not written in the skill.
- What "done" means, and what to report (with evidence: commands run, outputs).
- Failure handling: what to do when a step fails, and when to stop and ask.
- Keep it under ~200 lines. Move long references into files beside `SKILL.md`
  (`reference/…md`, `scripts/…`) and say when to read or run each.
- Scripts must be safe to rerun and must not need write access outside the
  run's workspace.

## Step 4: check it in a run

1. Link it from an automation (`skills: [<id>]`) if it is global.
2. `hangar check` must report no problem for the skill's file.
3. Offer to run the automation once, and run it only when the owner agrees
   (a real run carries out `auto` drafts and lets a connector above `read`
   act; for such an automation prefer `hangar eval <id>`). With a small budget,
   read the transcript: the
   agent should load the skill (`Skill: <id>`) and follow its steps. If it
   skipped or misread a step, sharpen that step, not the automation.

## Done means

The skill loads without problems, one run used it as intended, and it holds
procedure only (no secrets, no facts that change between releases).
