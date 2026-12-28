# Write a guideline

A guideline tells an automation's AI tool how to write and behave: the tone of public replies, how a briefing is laid out, which names to use. This page shows you how to write one, when to keep it global or local to one automation, and how to share one guideline across many automations. It is for anyone who is tired of repeating "keep it short, no emoji" in every automation.

Hangar puts the full text of every guideline an automation uses into the run's instructions, under "Guidelines (follow them)". The run's page shows the exact text.

## Know what a guideline can and cannot do

A guideline is a request. The agent usually follows it, and Hangar does not enforce it. Anything that must never happen belongs somewhere Hangar enforces:

| It must hold | Put it in |
|---|---|
| "Never post publicly" | [permissions](actions-and-permissions.md): set the action to `never` |
| "Only touch `~/work`" | a path grant in [capabilities](capabilities.md) |
| "Replies are plain, specific and never mention AI" | a **guideline** |
| "First run the tests, then ..." | a [skill](skills.md) or a step |

Use a guideline for wording and habits. If you find the output keeps breaking a rule, the rule is probably too vague (rewrite it so you can see whether it was followed) or it is not a wording rule at all (move it to a permission).

## Write your first guideline

A global guideline is one file, `guidelines/<id>.md`, in your home:

```markdown
---
name: Public voice
description: The tone of anything posted where other people read it. Use for replies, comments and announcements.
tags: [writing]
---
- Write in the first person, in plain words, with no marketing language.
- Thank people only when they did something specific, and say what.
- When you are not sure, say what you checked and what you did not.
- No emoji. At most one exclamation mark, and only in a thank-you.
- Sign off with {{profile.name}}.
```

This guideline uses `{{profile.name}}`, so set that key first with `hangar profile set name "Alex Example"`. Without it, `hangar check` reports the missing key.

Link it from every automation that should follow it:

```yaml
guidelines: [public-voice]
```

What to put in it:

- **Three to ten rules, one line each.** A short list is read; a page of prose is skimmed.
- **Rules you can check by reading the output.** "Lead with the decision being asked for" is checkable. "Be clear" is not.
- **One short example** where a rule is hard to describe. A good sentence beats a paragraph of adjectives.
- **No contradictions** with the other guidelines the automation links. If two automations need different tones, make one of the guidelines local.
- **Your own details as placeholders.** Write `{{profile.name}}`, not your name. Hangar fills in the value when the run reads it. `hangar profile` lists your keys and where each is used. See [your profile](profile.md).

Front matter is optional. Without it, the first `# heading` is the name and the first paragraph the description. Leave `description` out and Hangar writes one, saying what the guideline is for and where it helps. `tags` let you filter in the app.

> **Note:** A front matter value that contains a colon followed by a space is not valid YAML. Quote it or rewrite it. `hangar check` shows the `fix:` line and `hangar check --fix` applies it.

## Global or local

| | Global | Local |
|---|---|---|
| Where | `guidelines/<id>.md` | `automations/<id>/guidelines/<id>.md` |
| Linked how | `guidelines: [public-voice]` | Automatically, always attached |
| Use when | Several automations should write or behave the same way | It describes one automation's own output |

A local guideline for the link-check automation might fix the shape of its report:

```markdown
---
name: Report format
description: The layout of the link report, for readers who scan it before a release.
---
- Start with `N links checked, M broken`.
- Group broken links by file, files in alphabetical order.
- Show the target exactly as written in the source, in backticks.
```

Saved as `automations/docs-check/guidelines/report-format.md`, it needs no entry in `guidelines:`. A local guideline with the same id as a global one wins for that automation.

An automation that links two global guidelines and has one local guideline gets all three:

```yaml
guidelines: [plain-reports, public-voice]   # global; its local report-format is attached on its own
```

## Use one guideline for many automations

When the same wording rule sits in the local guidelines of several automations, you maintain it several times. Move it to a global guideline, link it from each automation, and delete the copies.

Hangar can do this for you in two cases, and writes nothing until you click:

- **When you ask for a change in words.** If you ask an automation to change how it writes and the change is one new bullet about wording (a length, a tone, a sign-off, emoji, punctuation, language), Hangar can offer to put it in a shared guideline that the automations you tick link to.
- **When it sees a repeat.** The same rule in the local guidelines of two or more automations becomes a suggestion in the Inbox.

Hangar offers this only for rules about how something is written, never for a rule about what to do (to ask, confirm, skip, send), because a shared guideline changes every automation that links it. It shows every file it would touch first, and **Undo** puts the files back as they were. See [One guideline for many automations](../definitions.md#one-guideline-for-many-automations-87) for the exact rules.

## Rules Hangar learns from your edits

When you edit or reject drafts the same way again and again, Hangar may propose a rule. If you accept it, Hangar adds it as one line to the automation's own `guidelines/learned.md`. That file is a local guideline, so the next runs read it.

- The file is yours: edit it or delete any line.
- Shared guidelines are never changed this way.
- Do not name a shared guideline `learned`: it would replace the automation's own `learned.md`, and that automation would get no proposals.
- When you tidy up, fold the learned rules into the main guideline.

See [Learning from your decisions](../definitions.md#learning-from-your-decisions) for how proposals are made and judged.

## Check a guideline

1. Run `hangar check`. A guideline that does not parse, or an automation that links one that does not exist, is listed under Problems with the file name.
2. Run the automation on a test event with `hangar eval <id>` and read the drafts and summary against each rule. An eval never acts outward; see [Testing automations](testing-automations.md). An eval can check wording: `body_includes`, `body_excludes` and `summary: { includes, excludes }` take a word or a `/regex/`.
3. When you change a shared guideline, remember it changes every automation that links it. `hangar catalog` shows which automations use each guideline.

```sh
hangar check
hangar catalog
```

Hangar notices when a linked guideline changes: the Evals card says the automation changed since its last set, and an automation on `evals: on_change` runs its evals again.

## Have your AI tool write it

`hangar skills install` gives Claude Code, Codex and Antigravity a `hangar-guideline` skill that knows this format. Ask in plain words: "write a Hangar guideline for how my replies read." See [Write a skill](skills.md#have-your-ai-tool-write-it-for-you) for what it installs.

## Next steps

- [Write a skill](skills.md): a procedure rather than a rule.
- [Actions and permissions](actions-and-permissions.md): what must be enforced, not requested.
- [Testing automations](testing-automations.md): check that the output follows the rules.
- [Skills and guidelines in the reference](../definitions.md#skills-and-guidelines): the file format.
