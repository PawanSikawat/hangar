---
name: hangar-guideline
description: >-
  Use when writing or tightening a Hangar guideline: the soft behaviour rules
  put into an automation's system prompt (tone of public replies, naming
  conventions, briefing format), global under guidelines/<id>.md or local to
  one automation, as opposed to hard limits, which belong in capabilities and
  permissions.
---

# Writing a Hangar guideline

A guideline tells an agent **how to behave**: how its writing reads, what it
prefers, what it avoids. Hangar puts every linked guideline (and every local
one) into the run's system prompt. Guidelines are requests, not enforcement:
anything that must never happen belongs in the automation's `capabilities`
or `permissions` (`never`), where Hangar enforces it.

Format facts come from the binary: `hangar docs guidelines`.

## Step 1: is it a guideline?

- "Never post publicly" → a permission (`never`), not a guideline.
- "Only touch ~/work" → a path grant, not a guideline.
- "Replies are plain, specific and never mention AI" → a guideline.
- A procedure ("first run the tests, then…") → a skill.

## Step 2: write it

```markdown
---
name: <Readable name>
description: <what it governs and where it helps; Hangar writes one if you leave it out>
tags: [<topic>, ...]
---
- <rule>
- <rule>
```

- 3–10 rules, each one line, each checkable by reading the output
  ("Lead with the decision being asked for", not "Be clear").
- Show, don't describe, where it helps: one short good example beats a
  paragraph of adjectives.
- No contradictions with other guidelines the automation links; if two
  automations need different tones, make one local.
- Global (`guidelines/<id>.md`) when shared; local
  (`automations/<id>/guidelines/<id>.md`) when it is about one automation's
  output format.
- `automations/<id>/guidelines/learned.md` holds rules the owner accepted from
  Hangar's proposals (learned from their edits and rejections). Fold a learned
  rule into the main guideline when tidying, and never name another guideline
  `learned`.

Never write the owner's address, name or handles out: use `{{profile.<key>}}`
(`hangar profile` lists the keys). Hangar fills the value in what the run reads.

## Step 3: check it

1. `hangar check`: no problem for the file.
2. Try an automation that links it with `hangar eval <id>`, or run it for
   real only when the owner agrees (a real run carries out `auto` drafts and
   lets a connector above `read` act). Read the drafts and summary against
   each rule. A rule the output keeps breaking is too vague: rewrite it as
   something observable, or move it to a permission if it must not happen.
