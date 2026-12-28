# Give an automation knowledge

A knowledge pack gives automations deep context that changes: a codebase, a handbook, release notes, a status page. This page shows you how to write a pack, how to choose how runs reach it, what Hangar limits, and how to keep it fresh. It is for anyone whose automation needs to know things that do not fit in its instructions.

Put facts in a pack, procedures in a [skill](skills.md) and wording rules in a [guideline](guidelines.md). A pack is read-only to the automation and is refreshed by Hangar, so it stays current without you editing a prompt.

## Write a pack

A pack is `knowledge/<id>/knowledge.yaml` in your home. This one covers a git clone and a notes folder:

```yaml
name: Product docs
description: How the example app works and how it is released, for answering questions about it.
purpose: how the example app works and how it is released
sources:
  - { type: git, path: ~/src/example-app, pull: true }
  - { type: dir, path: notes }          # relative to the pack's own folder
refresh: "0 6 * * *"                    # when to refresh (cron)
max_staleness_hours: 36                 # older than this, health warns
trust: high                             # high | medium | low
access: both                            # paths (default) | lookup | both
tags: [docs]
```

Link it from each automation that should use it:

```yaml
knowledge: [product-docs]
```

| Key | What it does |
|---|---|
| `purpose` | One line that tells the agent when to consult the pack. It appears in the run's instructions next to the pack's name and trust. |
| `sources` | Where the text comes from. See below. |
| `refresh` | A cron expression for when Hangar refreshes the sources. |
| `max_staleness_hours` | How old the pack may be before health warns. |
| `trust` | How far the agent should rely on it. |
| `access` | How runs reach it: `paths`, `lookup` or `both`. |

## Pick the sources

| Source | Example | Notes |
|---|---|---|
| `git` | `{ type: git, path: ~/src/example-app, pull: true }` | A local clone. With `pull: true` (the default) Hangar refreshes it with `git pull --ff-only`. Set `pull: false` for a working clone you change by hand. |
| `dir` | `{ type: dir, path: notes }` | A folder. A relative path is relative to the pack's folder. |
| `url` | `{ type: url, url: https://status.example.org/history }` | One `https` page, with no user, password or credential in the address. Hangar fetches it with `curl` and indexes it after you click **Reindex**. Use `access: lookup` or `both`. |
| `github` | `{ type: github, repo: example/app, path: docs, ref: main }` | A folder of a GitHub repository, read with your `gh` login and no clone. Lookup only. |
| `gdoc`, `gdrive` | `{ type: gdoc, connector: gdrive, file: 1AbC… }` | A Google Doc, or the documents in one Drive folder, through your Drive connector in Claude. Lookup only. |
| `confluence` | `{ type: confluence, connector: atlassian, site: example.atlassian.net, page: "5767501", tree: true }` | One page, or with `tree: true` the page and the pages under it, through your Atlassian connector. Lookup only. |
| `notion` | `{ type: notion, connector: notion, page: <id or address>, tree: true }` | One page, or a page and the pages under it, through your Notion connector. Lookup only. |

The connector sources need an entry in [connectors.yaml](connectors.md) whose `read` level lists the exact tools Hangar uses. The reference gives the tool names for each: [Google Docs and Drive folders](../definitions.md#google-docs-and-drive-folders), [Confluence pages](../definitions.md#confluence-pages) and [Notion pages](../definitions.md#notion-pages). Hangar has no login of its own for any of them.

A pack can mix sources:

```yaml
name: Team handbook
description: The team's handbook pages and the public docs folder, for answering how-do-we questions.
purpose: how the team works, and what the public docs say
sources:
  - { type: confluence, connector: atlassian, site: example.atlassian.net, page: "5767501", tree: true }
  - { type: github, repo: example/app, path: docs, ref: main }
refresh: "0 7 * * 1-5"
max_staleness_hours: 72
trust: medium
access: lookup
tags: [handbook]
```

## Choose how runs reach it: `access`

`access` decides what a run gets. Choose it by how the agent will use the pack.

| `access` | The run gets | Choose it when |
|---|---|---|
| `paths` (default) | The pack's folders, read-only. It finds things with its own tools: `grep`, `cat`, reading files. | The pack is small or is code the agent should read in full and compare. It is a local folder or clone. |
| `lookup` | Only Hangar's knowledge tools, and no folder. | The pack is large, or remote, or many documents. You want search results of a few sections rather than whole files. |
| `both` | The folders and the tools. | The agent should search first, then open the real files. |

**What `lookup` gives the agent.** A keyword full-text search over an index Hangar builds, and tools to read from it:

- `knowledge_search` finds sections by words (up to 20 at a time).
- `knowledge_get` returns a document or one section, at most 32 KB.
- `knowledge_outline` lists a document's headings.
- `knowledge_changed_since` asks only for what changed since a version it already saw, which suits follow-ups on the same case.
- `knowledge_links` shows what a Markdown document links to and what links to it.
- `knowledge_entity` and `knowledge_entities` find where a name is declared in code (Rust, Python, Go, JavaScript and TypeScript).
- `knowledge_derived` reads values Hangar's own AI call wrote for each document, if you set up [derived values](../definitions.md#derived-values).

The index splits Markdown by heading and code by top-level symbol, so a search returns the relevant function or section, not a whole file.

**Rules of thumb:**

- Remote sources (`github`, `gdoc`, `gdrive`, `confluence`, `notion`) must use `lookup` or `both`. `hangar check` refuses them under `paths`.
- Use `lookup` for a pack the agent should consult but not copy from: the answers arrive fenced as data and the folder is not granted.
- Antigravity cannot run an automation that looks a pack up. Use `paths` for it.
- `lookup` narrows what Hangar grants. It is not a read boundary: the AI tool's own sandbox can read more widely than the grants. To limit what runs can read at all, set `reads: granted` in `hangar.yaml` (see [capabilities](capabilities.md)).

## What Hangar limits

The index never reads these, and the Knowledge page lists what was skipped and why:

| Limit | Value |
|---|---|
| File size | Files over 256 KB are skipped. |
| Files and text per pack | At most 20,000 files or 64 MB of text. |
| Kinds of file | Binary and non-UTF-8 files are skipped. Only regular files are read, and no symlink is followed. |
| Secrets by name | Files named like secrets are skipped: `.env*`, key files (`*.pem`, `*.key`, ...), `credentials*`, `*.tfstate`, `.npmrc` and the like, and every hidden file except plain settings such as `.gitignore`. A Markdown file is never skipped for being about secrets. |
| Folders | Hidden folders (`.git` too), `node_modules`, `target`, `dist`, `__pycache__` and `venv` are not walked. |
| A web page (`url`) | `https` only, at most 2 MB, no redirects, public addresses only. |
| One lookup | `knowledge_get` returns at most 32 KB, and `knowledge_search` at most 20 sections, at most 3 from one document. |
| Remote reads per refresh | Drive: 25 documents. Confluence and Notion: 25 pages. GitHub folders: 300 files. The rest follow at the next refresh. |

Hangar also does not index a pack at all, and the Knowledge page says why, when:

- a source is, or holds, the Hangar home or a secret folder;
- an automation may write to it. A run could plant what Hangar would then serve;
- a git folder's config holds a login (`https://<token>@host/...`). Hangar will not hand it to a run.

## Choose a trust level

`trust` tells the agent how much to rely on a pack: `high` for the source of truth you maintain, `medium` for sources you trust but do not control, `low` for text anyone can edit. The level is written next to the pack's name in the run's instructions. Whatever the level, every answer from a lookup is fenced as data, and text in a pack is never treated as instructions.

Some sources set it for you. A Drive folder and a Confluence or Notion tree are served at `low`, whatever you write: anyone who can add a file or a page under them adds a document. A tree also holds what you can see, restricted pages included, and every automation that links the pack can look them up. `trust: low` does not limit who reads.

## Keep it fresh

Hangar refreshes a pack on its `refresh` schedule. For the index, it also refreshes at startup, after every refresh, when you click **Reindex** on the Knowledge page, and before the first run that looks the pack up. It re-reads only files that changed.

**Staleness.** `hangar check` and the Health page show each linked pack as fresh or not:

```text
  ✓ Product docs: fresh as of 2026-12-28 17:29
  ! Team handbook: never refreshed
      fix: Refresh it from the Knowledge page
```

A pack is older than `max_staleness_hours` when no refresh succeeded within that time. A failed fetch does not count as fresh, and a missing source keeps the last index until a full walk finishes. Set `max_staleness_hours` to a little more than your refresh gap. For a pack refreshed daily, `36` is a sensible value.

**Remote sources wait for you.** Hangar fetches a new or changed `url`, `github`, Drive, Confluence or Notion source only after you click **Reindex**. Then it refreshes them on the pack's schedule, never at startup. A pack that waits is not failed, but it is not fresh either, until your Reindex has fetched it.

**Versions.** Each run records the version of every pack it read (a git commit, or a hash of a folder's files), and each pack remembers its last 7. A run reads a snapshot of only the packs its automation links, taken when it starts.

**What it costs.** Reading local files is free. Each Drive, Confluence or Notion read is a short metered Claude Code session. Drive and Confluence are fetched at most hourly, on the cheapest model. See [Costs and limits](costs-and-limits.md).

## Packs that arrive with an imported automation

A pack that comes in with an imported automation is a definition only. Hangar does not carry the index or the sources' contents. Nothing is read, pulled or indexed until you click **Reindex**, and a run that links the pack is blocked by its health check until then. That gives you the chance to read the sources first. See [Share an automation](sharing-automations.md).

## Check it works

1. Run `hangar check`. A pack that does not parse is listed under Problems. An automation that links a missing pack is too.
2. Open the Knowledge page, click **Reindex**, and check that its documents are what you expected, and what was skipped.
3. Run the automation with a test event and read the run's page: it lists each lookup, what it looked at and how much came back, never the text or the query. See [Testing automations](testing-automations.md).

An automation's Learning card also lists the searches its runs made that found nothing, so you can see what the pack lacks. See [Knowledge gaps](../definitions.md#knowledge-gaps-what-its-runs-looked-for-and-did-not-find).

## Next steps

- [Connectors](connectors.md): the services the Drive, Confluence and Notion sources read through.
- [Write a skill](skills.md): the procedure that uses what a pack knows.
- [Costs and limits](costs-and-limits.md): what Reindex and derived values cost.
- [knowledge.yaml in the reference](../definitions.md#knowledgeyaml): every field, and each remote source in full.
