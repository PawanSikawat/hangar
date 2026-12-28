---
name: hangar-knowledge
description: >-
  Use when giving Hangar automations deep, changing context: writing a
  knowledge pack (knowledge/<id>/knowledge.yaml) over a git clone, a folder
  or a URL, choosing its trust level, refresh schedule and staleness
  limit, linking it from automations, and checking it stays fresh.
---

# Writing a Hangar knowledge pack

A knowledge pack is context an agent can consult: a codebase, a project's
decisions, past verification notes. Its sources are **read-only** to agents.
Hangar can refresh git sources on a schedule and warns (in health checks)
when a pack is older than its limit. Knowledge holds **facts**; how to do a
task is a skill, how to behave is a guideline.

Format facts come from the binary: `hangar docs knowledge`.

## Step 1: choose the sources

- `git`: a clone. `pull: true` lets Hangar fast-forward it on refresh; use
  `pull: false` for a working clone you change by hand.
- `dir`: a folder of notes; a relative path is inside the pack's folder.
- `url`: an https page Hangar fetches and indexes itself when the owner clicks
  Reindex; runs reach its text through `lookup` (`access: lookup` or `both`),
  so the automation needs no `network` grant for it.
- Prefer one pack per body of knowledge, shared by every automation that needs
  it, over copies per automation.

## Step 2: write it

- `name`, a `description` that says what the pack is for and where it helps
  (Hangar writes one if you leave it out), and a `purpose` that says *when* an agent should
  consult it ("before giving an opinion on a design change").
- `trust`: `high` for a source of truth (the code), `medium` for discussion,
  `low` for notes that may be wrong. Agents weigh it accordingly.
- `refresh` (cron) and `max_staleness_hours` when the content changes and
  stale answers would mislead.
- `tags`, so it can be found with the automations that use it.
- `access`: `paths` (runs read the folders), `lookup` (runs search and read
  sections through Hangar's knowledge tools, with no folder grant), or `both`.
  Prefer `lookup` for large sources: a run reads only what it needs, and a
  follow-up asks for what changed since its last generation. It needs Claude
  Code or Codex. A pack an automation may write is never indexed. Markdown
  is split by heading; Rust, Python, Go and JS/TS files by top-level symbol,
  so a code repository under `lookup` lets a run find and read one function,
  and ask where a name its code declares is defined and mentioned
  (`knowledge_entity`).
- Remote sources: `{ type: url, url: https://… }` (indexed by Hangar: https,
  public hosts only) and `{ type: github, repo: o/r, path: docs, ref: main }`
  (read with the owner's `gh` login; needs `access: lookup` or `both`). Hangar
  fetches a new or changed remote source only after the owner clicks Reindex.
- Google Docs and Drive folders: `{ type: gdoc, connector: gdrive, file: <id> }`
  and `{ type: gdrive, connector: gdrive, folder: <id> }`, read through the
  owner's Drive connector (its `read` level must list `get_file_metadata`,
  `search_files` and `read_file_content`); `access: lookup` or `both`. A
  folder's documents are served at trust low.
- Confluence: `{ type: confluence, connector: atlassian, site: <name>.atlassian.net, page: "<id>" }`,
  with `tree: true` for the page and the pages under it, read through the
  owner's Atlassian connector (its `read` level must list `getConfluencePage`,
  and `getConfluencePageDescendants` for a tree); `access: lookup` or `both`.
  A tree's pages are served at trust low, and hold whatever the owner can see.
- Notion: `{ type: notion, connector: notion, page: "<id or address>" }`, with `tree: true`
  for the page and the pages under it (read in turn, 25 a refresh) and `workspace: <id>` when
  the sign-in covers several; read through the owner's Notion connector (its `read` level
  must list `notion-fetch`); `access: lookup` or `both`. A tree's pages are served at trust low.
- `derive` (optional): one value per document (a summary) by the default AI
  tool, with `max_usd_per_month` and `max_values`. Nothing is made until the
  owner clicks Derive now on the Knowledge page; then only changed documents
  cost anything. Runs read values as low-trust data (`knowledge_derived`).

## Step 3: link and check

1. Add its id to the automations' `knowledge:` lists.
2. `hangar check`: no problem for the file; every source present (a missing
   path fails the health of every automation that links the pack).
3. In the app, open Knowledge → the pack → "Refresh now", and confirm it
   reports fresh.
