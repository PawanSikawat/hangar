# Write a skill

A skill teaches an automation's AI tool how to do one task: check a pull request, summarise a thread, find broken links. This page shows you how to write one, where to keep it, when a skill is the right piece and when a guideline or a step is, and how to test it. It is for anyone who writes automations and keeps repeating the same instructions.

A skill is a folder with a `SKILL.md` file, the same format Claude Code, Codex and Antigravity share. Hangar copies the whole folder into every run that uses it.

## Choose: a skill, a guideline or a step

Each piece answers a different question. Put an instruction where it belongs and the automation stays short.

| You want to say | Use | Why |
|---|---|---|
| "To check links, do 1, 2, 3, 4" | a **skill** | A procedure the agent follows and checks off. It can come with scripts. |
| "Replies are short and never use emoji" | a [guideline](guidelines.md) | A rule about how it writes or behaves. It goes into every run's instructions. |
| "In this automation, first list the links, then report" | a **step** | The order of work for this one automation. |
| "Never post a comment" | a [permission](actions-and-permissions.md) | A request is not enforcement. Use `never`, and Hangar refuses it. |
| "The release process changed in version 3" | a [knowledge pack](knowledge.md) | A fact that changes. A skill that holds it goes out of date. |

Two quick tests:

- If two automations would do the same task the same way, write one skill and link it from both.
- If you would write "always" or "never" about wording, it is a guideline. If you would write "first, then", it is a skill or a step.

## Write your first skill

Put a global skill in `skills/<id>/SKILL.md` in your home. This one checks the relative links in a folder of Markdown files:

```text
skills/check-links/
  SKILL.md
  scripts/list-links.sh
```

```markdown
---
name: check-links
description: Use when a task asks to check the links in a folder of Markdown files, or to find broken relative links in documentation.
tags: [docs]
---
# Check the links in a docs folder

1. List every relative Markdown link: run `sh .claude/skills/check-links/scripts/list-links.sh <folder>`.
   It prints one `file:line: target` per line.
2. For each target, check that the file exists. Ignore links that start with
   `http`, `https` or `mailto`.
3. For a target with an `#anchor`, open the file and check that a heading
   produces that anchor (lowercase, spaces to `-`).
4. Report each broken link as `file:line: target (why)`. Report the count of
   links checked, even when none are broken.

If the script prints nothing, say that no relative links were found. Do not
guess: when a file cannot be read, report it as skipped.
```

The front matter has three keys:

| Key | What it does |
|---|---|
| `name` | The readable name. Without front matter, the first `# heading` is the name. |
| `description` | What the skill is for and where it helps. The agent reads it to decide whether to use the skill, so write it as "Use when ..." with the words a task would contain. Leave it out and Hangar writes one for you. |
| `tags` | Words for finding and filtering in the app. Letters, digits, `-`, `_`, `.` or `/`. |

> **Note:** A value that contains a colon followed by a space, such as `description: Use for this: that`, is not valid YAML. Quote it, rewrite it, or write it as a `>` block. `hangar check` shows a `fix:` line for it, and `hangar check --fix` applies it.

The body is the procedure. Write it so an agent can follow it and check its own work:

- Number the steps. Each one says what to run or read and what to look for in the output.
- Write commands exactly as they should be typed. Read anything version-specific at run time (`--version`, a config file) instead of writing it down.
- Say what "done" means and what to report.
- Say what to do when a step fails, and when to stop and report.
- Keep it near 200 lines. Move long references into files beside `SKILL.md` and say when to read each one.

Never write your own address, name or handles into a skill. Use `{{profile.<key>}}` and Hangar fills in the value when the run reads it. `hangar profile` lists your keys; see [your profile](profile.md). The examples on this page use `{{profile.name}}`: set it first with `hangar profile set name "Alex Example"`, or `hangar check` reports the missing key.

## Put scripts and references beside it

A skill's whole folder is copied into each run that uses it, under `.claude/skills/<id>/` in the run's workspace, whichever AI tool runs. Anything beside `SKILL.md` goes with it: scripts, templates, reference notes. A run starts in the workspace, not in the skill's folder, so write paths to a skill's files from the workspace, as in `.claude/skills/check-links/scripts/list-links.sh`.

```sh
#!/bin/sh
# scripts/list-links.sh: print every relative Markdown link under a folder as file:line: target.
grep -rnoE --include='*.md' '\]\([^)]+\)' "${1:-.}" |
  sed -E 's/\]\(([^)]*)\)$/ \1/' |
  grep -vE ' (https?:|mailto:)'
```

A script is an instruction, not a permission. A run can start only the programs its automation grants in `capabilities.tools`, so grant what the script uses:

```yaml
capabilities:
  tools: [sh, grep, sed]
```

`sh` can start any other program, so `hangar check` warns that the programs list is then advisory for that automation. Writes, network hosts and secret folders stay confined by the sandbox. If you can write the task without an interpreter, do. See [capabilities](capabilities.md).

Make scripts safe to run twice and keep their writes inside the run's workspace. They run on the run's own copy, so editing the copy never changes your skill.

## Global or local

| | Global | Local |
|---|---|---|
| Where | `skills/<id>/SKILL.md` | `automations/<id>/skills/<id>/SKILL.md` |
| Linked how | `skills: [check-links]` in each automation that uses it | Automatically, always attached |
| Use when | More than one automation could use it | It only makes sense for one |

A local skill with the same id as a global one wins for that automation. Before you write a new global skill, run `hangar catalog`: it lists every skill with what it is for, so you can extend one that exists instead of adding a near-copy.

## Link it from an automation

```yaml
name: Documentation link check
description: Checks the relative links in a docs folder and reports the broken ones, for a docs team that wants them fixed before a release.
tags: [docs]
trigger: { type: manual }
inputs:
  - { name: folder, description: The docs folder to check, default: docs }
steps:
  - { title: List the links, instructions: "Use the check-links skill on the folder input." }
  - { title: Report, instructions: "Write the report in the shape the report-shape skill gives." }
skills: [check-links]            # global skills; the local report-shape skill is attached on its own
capabilities:
  tools: [sh, grep, sed]
  paths: { ~/src/example-app: read }
permissions: { default: never }
lifecycle: single
```

Here `report-shape` lives in `automations/docs-check/skills/report-shape/SKILL.md`. It needs no entry in `skills:`.

Name the skill in a step ("Use the check-links skill") when order matters. Claude Code is told each skill's id and description and loads one with its Skill tool. Codex and Antigravity are told the path of each `SKILL.md` and read it before the task it covers.

## Test a skill

1. **Check it loads.** Run `hangar check`. A skill that does not parse, or an automation that links a skill that does not exist, is listed under Problems with the file name.
2. **Try it on a cheap, safe run.** Run the automation once and read the transcript on the run's page. The agent should load the skill and follow its steps. If it skipped or misread a step, sharpen that step in the skill, not the automation.
3. **Keep the test.** Add an eval, a test event with what the result must contain, so the next change to the skill is tested before it handles real work. See [Testing automations](testing-automations.md).

Use `hangar eval` rather than a real run when the automation can act outward: a real run carries out `auto` drafts and lets a connector above `read` act, and an eval never acts.

## Have your AI tool write it for you

`hangar skills` ships agent skills that teach Claude Code, Codex and Antigravity how to write Hangar definitions. They are separate from the skills your automations use.

```sh
hangar skills list       # the skills this binary ships
hangar skills install    # copy them where your AI tools load skills
```

| Skill | Use it to |
|---|---|
| `hangar-design` | turn a job you repeat into a design, reusing what your home already has |
| `hangar-automation` | write or change an `automation.yaml` |
| `hangar-skill` | write or improve a `SKILL.md` |
| `hangar-guideline` | write or tighten a guideline |
| `hangar-knowledge` | write a knowledge pack |

`install` copies them to `~/.agents/skills` (Codex and Antigravity) and `~/.claude/skills` (Claude Code). Use `--to <folder>` for one folder instead, such as a project's `.claude/skills`, and `--force` to replace copies you edited. New sessions pick them up. They read the formats from `hangar docs`, so they stay in step with your version of Hangar.

Then ask your AI tool in plain words: "write a Hangar skill that checks the links in my docs folder." It asks the questions that matter, writes the file and runs `hangar check`.

## Next steps

- [Guidelines](guidelines.md): the rules about how an automation writes and behaves.
- [Knowledge packs](knowledge.md): the facts a skill should not hold.
- [Testing automations](testing-automations.md): evals and a safe loop for changes.
- [Skills and guidelines in the reference](../definitions.md#skills-and-guidelines): the file format.
