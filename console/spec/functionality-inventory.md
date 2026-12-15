# Functionality inventory

What every console page does, the endpoints behind it, and its keys. Each state in `views/<page>.js` lists what it covers; the gallery shows them under each screen.

All endpoints are under `/api`. Writes need the `X-Hangar: 1` header and a loopback `Host`.

## Shell (every page)

| Feature | How |
|---|---|
| Navigation with counts | `GET /overview` → inbox, my items, active runs, automations, failing health. Groups collapse; the state is remembered. |
| Go to… palette | `⌘K` or `g`. Pages, actions, automations, items, runs, skills, knowledge and guidelines from the list endpoints, cached for 20 s. |
| Quick capture | `c` anywhere, `⌘↵` to save → `POST /items/capture`. Claude triages it. |
| Live updates | `GET /events` (SSE `change {kind, id}`). The footer shows live / reconnecting. |
| Pause everything | Banner with Resume → `POST /pause`. |
| Theme | auto → light → dark, remembered. |
| Keyboard help | `?` |

## Overview

Tiles (waiting for approval, my items, waiting on others, runs needing attention), the inbox, my next items, recent runs, and automations with failing health. A first run shows a welcome; definition problems show an alert. `GET /overview`, `/drafts?status=pending`, `/items?owner=me`, `/runs`, `/meta`.

## Inbox

Drafts that automations proposed. Edit the target, subject and body, then approve or reject. A manual action copies the text; a command action runs it, and a failure adds a required item. `GET /drafts`, `POST /drafts/:id/approve`, `POST /drafts/:id/reject`. Keys: `j k`, `a` approve, `r` reject.

## Action items

Tabs: Mine, Claude, Waiting, All open, Resolved. Priority stats filter; search and `#tag` filter. Each item has status and priority segments, owner, due date, tags, detail, "how" for a person, a prompt for Claude (copied as a `claude` command), and its source. Dropping needs a reason; deleting asks first. Claude's triage shows its confidence and rationale. `GET /items`, `PATCH /items/:id`, `POST /items/:id/triage`, `DELETE /items/:id`, `POST /items/capture`. Keys: `j k`, `d` done, `s` next status, `1 2 3` priority, `x` drop, `b` blocked, `e` edit, `t` triage, `o` source, `c` capture. Shortcuts act on the open item, or on the highlighted row when none is open.

## Runs and cases

Filters: All, Active, Needs attention, Failed. A run shows its status and closure, timing and cost, the error (failed) or the failing preflight (blocked), summary, case, findings, action items, drafts, inputs and event, the prompt sent (folded), and the live transcript. Cancel or retry. A case lists the runs on one thread and its items, and says when a matching message closed it. `GET /runs`, `/runs/:id`, `/runs/:id/transcript`, `/runs/:id/prompt`, `POST /runs/:id/cancel`, `POST /runs/:id/retry`, `GET /cases/:id`.

## Tags (every Build page)

Automations, skills, guidelines and knowledge packs carry tags. The tags live in their definition files: `tags:` in `automation.yaml` and `knowledge.yaml`, and `tags:` in the front matter of `SKILL.md` and guideline files.

- **Filter:** each Build list has a filter box and a strip of the page's tags with counts. Selected tags are violet and combine (an item must have all of them). The filter is in the URL (`?tag=a&tag=b`). Typing `#air` in the box narrows by tag.
- **Edit:** the tag line on a definition shows its tags. Click one to filter by it; × removes it. `#`, or "Add tag", opens an input with suggestions from every Build tag. `↵` adds, `esc` cancels, and `⌫` on an empty input removes the last tag. Hangar rewrites only the `tags:` line of the file, then reloads. A save that fails leaves the file unchanged.
- **Go to…:** `#tag` finds everything with that tag, across all four kinds.
- Endpoints: `GET /tags`, and `PUT /automations/:id/tags`, `/skills/:id/tags[?automation=]`, `/guidelines/:id/tags[?automation=]`, `/knowledge/:id/tags`, each with body `{tags: [...]}`.

## Automations

A list with health rings. The detail shows the trigger (and a schedule's next time), executor, steps, runbook, rules for findings, recent runs, active cases, health with fixes, skills, knowledge, guidelines (global or local), connectors with the tools each level grants, permissions per action, capabilities, and what Claude may do (allow and deny rules, reachable folders). A definition that cannot load shows its error and a hint. Run (with an inputs dialog), check health, poll now, pause and resume. `GET /automations`, `/automations/:id`, `POST /automations/:id/runs|health|poll|pause`. Keys: `j k`, `r` run, `h` check health.

## Skills, guidelines, knowledge

Skills and guidelines: global ones, then each automation's local ones; the document rendered, its path, and who uses it. Knowledge: freshness (fresh, stale, never refreshed, source missing), sources and whether each is present, who uses it, the refresh history, and Refresh now. `GET /skills[/:id]`, `/guidelines[/:id]`, `/knowledge[/:id]`, `POST /knowledge/:id/refresh`.

## Connectors and actions

Connectors: each level and the tools it grants, how the connector is checked, and who uses it. Actions: kind, what runs, and each automation's policy (auto, approve, never). `GET /connectors`, `/actions`.

## Health

Healthy, warning, failing and definition-problem counts; Re-check everything. Hangar's own checks, then each automation's, failing first, each with its fix. `GET /health`, `POST /health`.

## Audit log

An append-only record, filtered by subject kind (drafts, runs, items, triggers, knowledge), with each entry's detail, including the exact approved text. `GET /audit`.

## Settings

Pause every trigger, reload definitions, the values in `hangar.yaml`, where things live, and the CLI commands. `GET /meta`, `POST /pause`, `POST /reload`.
