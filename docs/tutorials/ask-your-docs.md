# Tutorial: ask a question of your docs

You will build an automation you start by hand with a question, which answers from a set of documents and names the pages it used. The documents come from a folder or a git clone, which Hangar calls a **knowledge pack**. This is for anyone who wants an AI tool to answer from their own documentation instead of from memory.

The example uses documentation for a project called `example/app`, kept in a git clone at `~/src/app-docs`. A folder of Markdown notes works the same way.

## Before you start

- Hangar is installed and you have a home: `hangar init` (see [Getting started](../getting-started.md)).
- Your documents are on your computer, in a git clone or a plain folder. Git 2.32 or newer is needed for a clone Hangar refreshes.
- An AI tool has passed `hangar verify <tool>`. Until then `hangar check` shows a failing "has not passed a safety check" line for an automation that uses it. The definition is still reported as valid. You can skip the manual check: while `hangar serve` runs, Hangar verifies each new version of a tool you use by itself (`agents.<tool>.auto_verify`, on by default), and a run waits until that check passes.

## Step 1: make a knowledge pack

A knowledge pack is a folder in your home with a `knowledge.yaml` that says where the documents are and how far to trust them. Create `~/Hangar/knowledge/app-docs/knowledge.yaml`:

```yaml
name: App documentation
description: The product documentation of example/app, read from a local clone.
purpose: The source of truth for how example/app is installed, configured and used.
sources:
  - { type: git, path: ~/src/app-docs, pull: true }
refresh: "0 2 * * *"
max_staleness_hours: 48
trust: high
access: lookup
```

What each part does:

| Part | What it does |
|---|---|
| `sources` | Where the documents are. A `git` source is a clone on your computer. With `pull: true` Hangar refreshes it with `git pull --ff-only`; set `pull: false` for a clone you change by hand. |
| `refresh` | When to refresh, as a cron expression: here every night at 02:00. |
| `max_staleness_hours` | If the pack is older than this, Health warns you. A refresh that failed does not count as fresh. |
| `trust` | `high`, `medium` or `low`: how far the agent should rely on this text as fact. |
| `access` | How runs reach the pack: `paths`, `lookup` or `both`. Step 3 explains the choice. |

For a plain folder, use a `dir` source instead. A relative `path` is relative to the pack's own folder, so you can also put the notes inside it:

```yaml
sources:
  - { type: dir, path: ~/Documents/app-notes }
```

Hangar reads Markdown and other text files, splitting each Markdown file into sections by heading. It skips binary files, files over 256 KB, and files named like secrets (`.env`, keys, credentials). The pack's page in the app (**Library**, then **Knowledge**) lists what was indexed and what was skipped and why. Press **Reindex** there after you change the source by hand.

## Step 2: the automation

Create `~/Hangar/automations/ask-docs/automation.yaml`:

```yaml
name: Ask the docs
description: Answers a question about example/app from its documentation, with the pages it used.
trigger: { type: manual }
executor: { type: claude, model: sonnet, effort: low, max_budget_usd: 0.5 }
inputs:
  - { name: question, required: true, description: What you want to know }
steps:
  - title: Search
    instructions: Use the knowledge tools on `app-docs` (search, then get the sections that look right) to find what answers the `question` input.
  - title: Answer
    instructions: Answer in a few sentences, then list the pages you used. If the documentation does not say, say so; do not guess.
knowledge: [app-docs]
permissions: { default: never }
lifecycle: single
```

Check it, and look for `✓ Definition: valid` under `automation:ask-docs`, and for the pack to be reported fresh:

```sh
hangar check
```

Then ask a question:

```sh
hangar run ask-docs -i question="How do I upgrade?"
```

The run's answer prints in the terminal when it ends, and is kept on the run's page in the app (**Runs**). The run page also lists each lookup it made: what it looked at and how much came back, never the text or the query.

What each part does:

- `inputs` makes a manual run ask for a `question`. In the app, the **Run** button on the automation's page asks for it.
- `knowledge: [app-docs]` links the pack. A run sees only the packs its automation links.
- `permissions: { default: never }` means this automation drafts nothing. It only answers, so there is nothing to approve. To keep an answer as a note, add `note-to-self: approve` to `permissions` and a step that drafts one.
- `lifecycle: single` makes each question its own piece of work.

## Step 3: choose `lookup` or `paths`

`access` decides how a run reaches the documents. This is the one real decision in this tutorial.

| | `lookup` | `paths` (the default) |
|---|---|---|
| What the run gets | Hangar's knowledge tools: `knowledge_search`, `knowledge_get`, `knowledge_outline`, `knowledge_changed_since`, `knowledge_links`, `knowledge_entity` and `knowledge_entities`. No folder. | The pack's folders, read-only. The AI tool reads them like any files. |
| Best for | Many or large documents, and questions that need the right few sections. A search returns sections, so the run reads little and costs less. | A small set of files, or a repository the run should read in full, search with its own tools, or run commands over. |
| Follow-ups | A follow-up run asks only for what changed since the last version it saw. | It sees the folder as it is. |
| Sources | All, including remote ones (web pages, GitHub folders, Google Docs and Drive, Notion and Confluence), which need `lookup` or `both`. | The folders of local sources (`git`, `dir`). |
| AI tools | Claude Code and Codex. Antigravity cannot run an automation that looks a pack up. | All three. |
| Reads | Every answer is marked as data from the pack. | The run reads files directly. |

`access: both` gives a run the tools and the folders. Use it when you want fast lookup and also need to open whole files.

A rule of thumb: start with `lookup` for documentation, since a question usually needs two or three sections out of hundreds. Use `paths` for code you want inspected, or when you use Antigravity.

> **Note:** The access mode only decides whether Hangar hands the run the pack's folders (`lookup` does not). What else a run may read is set by `reads` in `hangar.yaml` and by the automation's `capabilities.paths` grants. Keep the pack to documents you are happy for a run to see, and keep secrets out of it. Hangar already skips files named like secrets.

The full rules for indexing, links between documents and entities (names declared in code) are in [Looking knowledge up](../definitions.md#looking-knowledge-up).

## Keep it fresh

- A local `dir` or `git` pack is re-indexed at start, after each refresh, when you press **Reindex**, and before the first run that looks it up.
- Health warns when a pack is older than `max_staleness_hours`. A source that is missing keeps its last index.
- A pack whose source is the Hangar home itself, or a secret folder, is refused. So is a pack any automation may write: a run could plant text that Hangar would then serve back.

## Make it yours

- **Add a second source.** A pack can mix sources, for example the docs clone and a folder of internal notes. Or add a `github` source (`{ type: github, repo: example/app, path: docs, ref: main }`) to read the folder without a clone; it needs `access: lookup` or `both`, and Hangar fetches it when you press **Reindex** the first time. See [Remote sources](../definitions.md#remote-sources-pages-and-github-folders).
- **Use the pack elsewhere.** Link it from any automation with `knowledge: [app-docs]`. The [issue triage tutorial](triage-issues.md) can use it to link the right page in a reply.
- **See the version a run read.** Every run records the version of each pack it read, so an old answer can be traced to the text behind it.

## Next steps

- [Knowledge packs](../guides/knowledge.md): sources, trust, refresh and staleness in full.
- [Triage each new issue](triage-issues.md): a reply that can cite your docs.
- [Costs and limits](../guides/costs-and-limits.md): keeping a question-answering automation cheap.
- [Testing automations](../guides/testing-automations.md): checking answers with evals before you rely on them.
