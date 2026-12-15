# Architecture

## Crates

| Crate | Owns | Depends on |
|---|---|---|
| `hangar-core` | Definition specs and validation, the registry loader and link resolution, runtime record types, closure rules, the executor result contract | — |
| `hangar-store` | Runtime records in SQLite: runs, cases, action items, drafts, the audit log, trigger and knowledge state | core |
| `hangar-engine` | Behaviour: runs, executors, confinement, prompts, health checks, the scheduler, drafts and actions, items and triage, the change bus | core, store |
| `hangar-server` | The HTTP API, server-sent events, the embedded web UI, the localhost guard | core, store, engine |
| `hangar` (cli) | `serve`, `init`, `check`, `run`, `test` (the offline demo, with a built-in fake `claude`), `docs` and `skills` (reference text and authoring skills built into the binary); the starter and demo homes | all |

The dependency direction is strict: core is pure (no I/O apart from reading definitions), the store knows nothing of behaviour, the server only adapts HTTP to the engine. The CLI and the server are two front ends on the same `Engine`.

## Data

- **Definitions** are files, loaded into an immutable `Registry` snapshot (`Arc<Registry>`). A reload swaps the snapshot; work in flight keeps the one it started with. The scheduler reloads when a fingerprint of the definition files (path, size, mtime) changes.
- **Runtime records** are in `state/hangar.db` (SQLite, WAL), with schema migrations tracked by `user_version`. Every store call runs on tokio's blocking pool. Enum columns store the same spelling as YAML and JSON (one `str_enum!` declaration each).
- **Run directories** (`runs/<id>/`) hold the prompts as sent, the transcript (`transcript.jsonl`) and the workspace with a copy of every linked skill, so each run records the exact versions it used.

## The run lifecycle

```text
start_run ─► queued ─► (a slot frees) ─► running ─► preflight health checks
                                              │           │ fail ─► blocked + a required "fix" item per failing check
                                              │           ▼
                                              │       executor ─► ingest result ─► succeeded | failed
                                              └─ cancel ─────────────────────────────► cancelled
```

- **Slots**: a semaphore bounds concurrent runs (`max_concurrent_runs`).
- **Ingest**: action items are saved; each draft gets its automation's policy for its action. `never` is rejected at once, `auto` is carried out at once, `approve` waits in the inbox and notifies. Tools the agent was denied become an optional review item.
- **Closure** is derived from items whenever one changes (`hangar_core::closure`).
- **Failures** get a required "investigate" item. When a retry succeeds, the engine-created items (tag `hangar`) of the original run are resolved.
- **Restart**: runs that were queued or running when Hangar stopped are marked failed on startup, with an investigate item.

## Confinement

`hangar_engine::confinement` turns an automation's capabilities into Claude Code permission rules, and the executor runs Claude with:

- `--permission-mode dontAsk`: anything not pre-approved is denied rather than prompted for.
- `--settings {"permissions": {"allow": […], "deny": […]}}`: the rules, and
- `--setting-sources project`: your own user-level allow-lists cannot widen them.
- `--add-dir` for each granted path and knowledge source; read-only paths also get explicit `Edit`/`Write` deny rules.

What a run may do: read and search its directories, use skills, edit its workspace and granted write paths, run the listed programs (and the baseline read-only ones), fetch the listed hosts, and use the connector tools up to the granted level. Claude Code also allows its own built-in set of read-only commands (such as `whoami`); writing, network access and connector tools are limited to what is listed. Outward actions are never in an agent's reach; they run only through approved drafts.

## Triggers

One scheduler loop (`tick_secs`):

1. reloads changed definitions;
2. does nothing else while everything is paused;
3. fires due schedules (`catch_up` decides what happens to missed ticks; the first sighting of a schedule only records a starting point);
4. polls due event sources (never two polls of one source at once), dedups events by id, and routes each one: close its case, follow up on it, or open a new case;
5. refreshes due knowledge packs.

## Drafts and actions

A draft moves out of `pending` exactly once (an atomic `UPDATE … WHERE status = 'pending'`), so it can never be acted on twice. An approved draft is carried out by its action: `manual` is marked sent, and `command` runs a program with placeholders as single arguments. Everything is audited with the final text.

## The API

JSON under `/api`, plus `GET /api/events` (server-sent `{kind, id}` change notifications that the UI uses to refetch). The guard in `crates/server/src/guard.rs` keeps it local: only loopback `Host` headers are accepted (against DNS rebinding), and every changing request must carry `X-Hangar: 1` (a custom header a cross-site page cannot send without a CORS preflight, which is never answered).

| Area | Routes |
|---|---|
| App | `GET meta`, `GET overview`, `GET events`, `GET/POST health`, `GET audit`, `POST reload`, `POST pause` |
| Automations | `GET automations`, `GET automations/{id}`, `POST automations/{id}/runs`, `POST …/health`, `POST …/pause`, `POST …/poll` |
| Library | `GET skills[/{id}]`, `GET guidelines[/{id}]` (`?automation=` for local ones), `GET knowledge[/{id}]`, `POST knowledge/{id}/refresh`, `GET connectors`, `GET actions` |
| Runs | `GET runs`, `GET runs/{id}`, `GET runs/{id}/transcript?from=`, `GET runs/{id}/prompt`, `POST runs/{id}/cancel`, `POST runs/{id}/retry`, `GET cases[/{id}]` |
| Items | `GET/POST items`, `GET items/tags`, `POST items/capture`, `POST items/bulk`, `GET/PATCH/DELETE items/{id}`, `POST items/{id}/triage` |
| Drafts | `GET drafts`, `POST drafts/{id}/approve`, `POST drafts/{id}/reject` |

## Tests

- `hangar-core`: unit tests per spec, the registry (loading, problems, links, fingerprints), closure, patches, the result contract.
- `hangar-store`: integration tests against an in-memory database.
- `hangar-engine`: unit tests (process, confinement, executors, prompts, health, schedules) and `tests/flows.rs`, the end-to-end flows with a scripted executor.
- `hangar-server`: `tests/api.rs`, the API through the router (guard, automations, runs and drafts, items, health, UI).
- `hangar`: the starter home loads cleanly and its script example runs end to end offline.
- UI: `scripts/ui-smoke.mjs` opens routes in headless Chrome in both themes and fails on any JS error.
