# Extending Hangar

Hangar is built so that new kinds of things plug in at one well-defined seam each. Most extensions need no Rust at all.

## Without code

| You want | Do |
|---|---|
| A new automation | Add `automations/<id>/automation.yaml` |
| A new event source | Write a program that prints JSON events, one per line, and use `trigger: { type: event, source: { type: command, command: [...] } }` |
| A script automation | `executor: { type: command, command: [...] }`; write `result.json` to `$HANGAR_RUN_DIR` |
| A new outward action | Add it to `actions.yaml` (`manual`, or `command` with placeholders) |
| A new service | Add it to `connectors.yaml` with the tools each level grants and a `check` |
| A health check | Add it to an automation's `health:` list (or to a connector's `check`) |

## In Rust

### A new executor

1. Implement `hangar_engine::executor::Executor` (one async `execute` returning `ExecOutput { structured, text, cost_usd, tokens, denials }`). Stream transcript lines to the `LineSink`, in the shapes of `executor::transcript`, and keep the tool's own lines in `transcript.raw.jsonl`.
2. Add an `ExecutorSpec` variant in `hangar-core/src/spec/automation.rs` (tagged by `type`, `deny_unknown_fields`, with `validate`). A new AI tool also gets an `Agent` variant (`core/src/enums.rs`).
3. Turn `ExecRequest.grants` into the tool's own controls, and say in `hangar_core::compat` what it cannot enforce, and in `agents::enforcement` how it enforces the rest.
4. Register it in `Executors::default()` under that type name; return `true` from `needs_verification` so it runs only after "Verify safety" passed. Add its detection (version, sign-in, models) to `agents::detect` and an offline fake to `crates/cli/src/fake_agent.rs` for the demo.

Tests use `ScriptedExecutor`, which returns queued answers and records requests.

### A new kind of event source

Add an `EventSourceSpec` variant, poll it in `Engine::poll`, and give it a health check. Everything after "here are the new events" (dedup, matching, cases, follow-ups) is shared.

### A new action kind

Add an `ActionKind` variant with its validation, and carry it out in `Engine::carry_out` (`crates/engine/src/drafts.rs`). Keep it deterministic: the agent never runs it.

### A new knowledge source

Add a `SourceSpec` variant, its freshness in `hangar_engine::knowledge::last_fresh`, its refresh in `knowledge::refresh`, and its confinement in `confinement::confine` (paths become read-only `--add-dir`s; URLs under `access: paths` become hosts).

A source Hangar fetches itself (no folder on disk) is a remote source: mark it in `SourceSpec::remote`, so it waits for the owner's Reindex and its fields join `kremote::remote_signature`. Write its fetch in `hangar_engine::kremote` as a function that returns `Fetched`: `Docs` with the documents it read (`text: None` for one whose version did not change; `complete: false` when it stopped early, so the rest is kept), or `Keep` with the reason when it could not read. Call it from `fetch_remote` in `kindex.rs`. Validate its fields at load in `spec/knowledge.rs`, and run any program through `process::run_capped` from a cleared environment.

### A new runtime record or field

Add the type to `hangar_core::model`, a migration to `crates/store/src/schema.rs` (append only, never edit a shipped one), its module in the store, and its engine behaviour. Publish a change on the bus (`bus.publish(kind, id)`) so live views refresh.

### A new API route

Add the handler to the module for its area under `crates/server/src/api/` and register it in `api/mod.rs`. Return `ApiResult<T>`; engine errors map to statuses (`NotFound` 404, `Invalid` 422, `Conflict` 409). Cover it in `crates/server/tests/api.rs`.

### A new page

1. Write `crates/server/ui/views/<page>.js` exporting `render<Page>(host, params)`: call `layout(host, "split" | "canvas")`, render a skeleton, load, render; return `{ update, teardown }` for split pages.
2. Register its routes in `app.js` (a `group` for split pages, so the list keeps its place).
3. Add it to `NAV` in `shell.js`.
4. Subscribe to the change kinds it shows with `onChange([...], refresh)`.
5. Register single-key shortcuts with `pageKeys({...})` and show them in the list footer.
6. Follow [the design rules](design.md), then run `node scripts/ui-smoke.mjs` over its routes in both themes.
