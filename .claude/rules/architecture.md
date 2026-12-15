# Architecture map

> Reference file, read on demand. **Read when:** you need to know where something lives, how a run flows, or where a new kind of thing plugs in. The full picture is `docs/architecture.md`; extension recipes are `docs/extending.md`.

## Where things live

| Need | Look in |
|---|---|
| A definition's fields and validation | `crates/core/src/spec/` (one file per kind); link checks and path-grant rules in `crates/core/src/registry.rs` (`check_links`) |
| Rewriting part of a definition file (tags) | `crates/core/src/tag_edit.rs` (pure text edits), `crates/engine/src/definitions.rs` (write, reload, undo) |
| Runtime records | `crates/store/src/` (one file per table; migrations in `schema.rs`) |
| Starting, running, ingesting a run | `crates/engine/src/runner.rs`; executors in `executor/` |
| What an agent may do | `crates/engine/src/confinement.rs` |
| Triggers, events, cases, knowledge refresh | `crates/engine/src/triggers.rs` |
| Health checks | `crates/engine/src/health.rs` |
| HTTP routes | `crates/server/src/api/mod.rs` (one module per area); view shapes in `views.rs` |
| CLI commands | `crates/cli/src/main.rs`; the demo (`hangar test`) in `demo.rs` + `crates/cli/demo/`, its offline Claude in `fake_claude.rs`; `hangar docs`/`skills` in `docs.rs` |
| Skills shipped to users | `skills/<name>/SKILL.md` (embedded in the binary) |

## Invariants that are easy to break

- Core is pure (no I/O except reading definitions); the store knows no behaviour; the server only adapts HTTP to the engine.
- Every enum has one spelling across YAML, JSON and SQLite (`str_enum!` in `core/src/enums.rs`).
- A registry reload clears and then recomputes health in the background; only definition files trigger a reload (`registry::fingerprint`).
- Crash recovery (`Engine::recover`) runs only in `hangar serve`, before anything starts; never after work has begun in the same process.
