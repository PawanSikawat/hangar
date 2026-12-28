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

A source that is a git clone Hangar pulls goes through `gitguard` (the clone's config is judged by its allow-list; only the owner's global `credential.*` and `url.*.insteadOf` are passed to the pull), so a new git-backed source must use `knowledge::refresh`'s checks, not run git itself.

A source Hangar fetches itself (no folder on disk) is a remote source: mark it in `SourceSpec::remote`, so it waits for the owner's Reindex and its fields join `kremote::remote_signature`. Write its fetch in `hangar_engine::kremote` as a function that returns `Fetched`: `Docs` with the documents it read (`text: None` for one whose version did not change; `complete: false` when it stopped early, so the rest is kept), or `Keep` with the reason when it could not read. Call it from `fetch_remote` in `kindex.rs`. Validate its fields at load in `spec/knowledge.rs`, and run any program through `process::run_capped` from a cleared environment.

### A new runtime record or field

Add the type to `hangar_core::model`, a migration to `crates/store/src/schema.rs` (append only, never edit a shipped one), its module in the store, and its engine behaviour. Publish a change on the bus (`bus.publish(kind, id)`) so live views refresh.

### A new facet Hangar can tune (#14)

A facet is one part of a definition that Hangar may suggest changing from evidence.
1. **Decide what changes.** One value or one key in one file is a **suggestion** (`hangar_core::tune::Suggestion`: schedule, reminder, model, contract rule, connector level). A rule written to `learned.md` is a **proposal** (`hangar_core::analyse::Proposal`: guideline rule, step rule).
2. **Judge in core.** Put the judgement in a pure function in `hangar-core`, with no model unless the change is wording. Its tests show the thresholds and every refusal.
3. **Gather evidence in the engine.** It comes only from the owner's own decisions or Hangar's records, never from text a run or an event wrote. Leave out eval runs, re-runs where they would be steered, tripped or flagged runs, and flagged cases.
4. **Wire a suggestion into `crates/engine/src/tune.rs`.** Give it a facet id and, when it is not an automation, an element prefix (`action:<id>`). Add its branches to `rewrite_facet`, `value_in`, `words`, `no_longer`, the "what" labels of apply and undo, and `suggestion_file`. There is no fallback: a facet without its own branch is refused, never handled as a schedule (`limits.rs` shows a facet in its own module, #25). Change and Undo must write exactly one value, with the previewed hash.
5. **Make security facets only tighten.** Check that the new value allows nothing the old one refused.
6. **Do the rest of the surface:** the Inbox detail (`ui/suggest.js`, `ui/views/inbox.js`), a Learning card, `docs/definitions.md`, `.agents/rules/security.md`, the roadmap, the demo, an engine flow test, a walk state and a scenario.

### A new fix for a definition that does not load (#14 slice 16)

Hangar's own fixes live in `hangar_core::yaml_fix`. A new one is a pure function from the loader's message and the file's text to the fixed text.
1. **Match one message.** Match only a message that names its line (`yaml_fix::position`).
2. **Check the shape.** Return `None` unless the line has exactly the shape the fix assumes. A wrong guess is worse than none: the owner then asks their AI tool instead.
3. **Prove it in the tests.** Each test parses the fixed text with the file's real type, and covers every shape the fix refuses.

`deffix::syntax_problem` re-checks the result. `engine::fix::chain` keeps a fix only when its error goes away. Whether a changed line counts as plain wording comes from `deffix::plain_line`, an allow-list: a new wording field goes there, and everything else is marked as touching access.

### A new API route

Add the handler to the module for its area under `crates/server/src/api/` and register it in `api/mod.rs`. Return `ApiResult<T>`; engine errors map to statuses (`NotFound` 404, `Invalid` 422, `Conflict` 409). Cover it in `crates/server/tests/api.rs`.

### A new page

1. Write `crates/server/ui/views/<page>.js` exporting `render<Page>(host, params)`: call `layout(host, "split" | "canvas")`, render a skeleton, load, render; return `{ update, teardown }` for split pages.
2. Register its routes in `app.js` (a `group` for split pages, so the list keeps its place).
3. Add it to `NAV` in `shell.js`.
4. Subscribe to the change kinds it shows with `onChange([...], refresh)`.
5. Register single-key shortcuts with `pageKeys({...})` and show them in the list footer.
6. Follow [the design rules](design.md), then run `node scripts/ui-smoke.mjs` over its routes in both themes.

## A new wiki for page actions (#90)

A `page` action keeps pages through a `PageProvider` (`crates/engine/src/pages.rs`), registered with `EngineBuilder::page_providers`. A provider is pure: it finds its tools in the connector's levels by their own names, builds the exact call for a read, a write (`WriteOp`: create, replace, append) and Undo (`UndoOp`), and reads the connector's answers as a `PageRead` or a `Written`. It never talks to the connector: the engine plans each call and the approver allows exactly it (`pinned.rs`). Test it on answers captured from the real connector, as `engine/tests/pages.rs` does with a stand-in's own shapes; never invent an answer.
