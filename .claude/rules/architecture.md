# Architecture map

> Reference file, read on demand. **Read when:** you need to know where something lives, how a run flows, or where a new kind of thing plugs in. The full picture is `docs/architecture.md`; extension recipes are `docs/extending.md`.

## Where things live

| Need | Look in |
|---|---|
| A definition's fields and validation | `crates/core/src/spec/` (one file per kind); link checks and path-grant rules in `crates/core/src/registry.rs` (`check_links`) |
| Rewriting part of a definition file (tags) | `crates/core/src/tag_edit.rs` (pure text edits), `crates/engine/src/definitions.rs` (write, reload, undo) |
| Runtime records | `crates/store/src/` (one file per table; migrations in `schema.rs`) |
| The confinement crate (#6): everything a run may do and how each tool enforces it | `crates/confine/` (`hangar-confine`, depends on `hangar-core` only): `confinement.rs`, `executor/`, `process.rs`, `approver.rs`, `tools.rs`, `probe.rs` (Verify safety's script and judging). The engine re-exports these modules under their old paths (`hangar_engine::confinement`, …) |
| Starting, running, ingesting a run | `crates/engine/src/runner.rs`; executors in `crates/confine/src/executor/` |
| What an agent may do | `crates/confine/src/confinement.rs` (the tool-neutral plan); each tool's controls in `crates/confine/src/executor/{claude,codex,antigravity}.rs`; which tool can run what in `crates/core/src/compat.rs` |
| AI tools: detection, Verify safety, preflight | `crates/engine/src/agents.rs` (the probe itself in `crates/confine/src/probe.rs`); editing `executor:` and `hangar.yaml` in `definitions.rs` |
| Triggers, events, cases, knowledge refresh | `crates/engine/src/triggers.rs`; closing, reopening and stalled cases (the lifecycle) in `cases.rs` |
| Run overview, refused commands by cause, one-click grants, re-runs, deadlines, event records | `crates/engine/src/overview_run.rs`, `definitions.rs` (`add_grant`), `runner.rs` (`rerun`), `cases.rs` (`check_deadlines`), `triggers.rs` (`run_event`) |
| Descriptions (who wrote them, writing missing ones) and the catalog | `crates/engine/src/describe.rs`, `catalog.rs`; records in `crates/store/src/descriptions.rs` |
| Delivering an approved draft through an agent action (Send, Create draft, Undo window) | `crates/engine/src/deliver.rs`, `drafts.rs` (`decide_draft`, `send_now`, `undo_send`, `reopen_draft`, `sent_by_hand`, `restore_sending_drafts`); Hangar answering the delivery's permission prompts in `approver.rs` (`hangar approve-mcp`) |
| Action contracts (what any draft for an action may contain), name and address rules | `crates/core/src/contract.rs`, `crates/core/src/names.rs`; checked in `runner.rs` (ingest), `drafts.rs` (`decide_draft`, `carry_out`, `contract_violations`) and `approver.rs` |
| Where an agent reply goes (the run names it, Hangar reads it before Send) | `crates/core/src/model.rs` (`DeliveryTarget`, `ResolvedMessage`), `crates/engine/src/resolve.rs`; delivery and approver pinning in `deliver.rs`, `approver.rs` |
| Hangar-run tools (fixed commands a run calls; Hangar runs them with the owner's credentials) | definition and checks in `crates/core/src/hangar_tool.rs`; the per-run MCP server, call log and redaction in `crates/confine/src/tools.rs` (`hangar tools-mcp`); wired in `runner.rs` and each executor |
| Injection tripwires and the hold (signs from tool calls and drafts; holding, checking, "Not an attack") | pure signals in `crates/engine/src/tripwire.rs`; the engine side in `hold.rs`; wired in `runner.rs` (`execute`, `ingest`, `start_run`) and `triggers.rs` |
| Analyse: evidence from the owner's decisions, proposed rules, the Learning card (#4, first slice of #14) | vocabulary, facets and `check_rule` in `crates/core/src/analyse.rs`; signals and proposals in `crates/store/src/analyse.rs`; recording, asking, accept/reject/snooze/revert in `crates/engine/src/analyse.rs` (`record_decision` is called from `drafts.rs`); HTTP in `crates/server/src/api/proposals.rs` |
| Settings tuned from records (#14 slice 5): a quiet schedule suggested slower, Change / Keep as is / Undo | the ladder and `describe_cron` in `crates/core/src/tune.rs`; suggestions and run yields in `crates/store/src/tune.rs`; judging, re-checking, applying in `crates/engine/src/tune.rs` (called from `runner.rs` `finish` and the stale-case tick in `triggers.rs`); HTTP in `crates/server/src/api/suggestions.rs`; the UI's shared actions in `ui/suggest.js`. Slice 6, a case reminder later: `TooEarly`, `judge_too_early` and `later_reminder` in `core/src/tune.rs`; `reminder_feedback` (`record_too_early`, `too_early`) in `store/src/tune.rs`; `reminder_too_early` and `suggest_reminder` in `engine/src/tune.rs`; `POST /items/:id/too-early` in `api/items.rs`. Slice 7, a cheaper model checked by evals: `ModelEval`, `judge_model` in `core/src/eval.rs`; `EvalSet.candidate_model` and `model_eval_sets` in `store/src/evals.rs`; the offer, check, views and measure in `engine/src/modelcheck.rs`; `GET /automations/:id/model` and `POST …/model/check` in `api/automations.rs` |
| The knowledge index and lookup (#15): incremental indexing, generations, `hangar knowledge-mcp` | sectioning, skip rules, the FTS query in `crates/core/src/kindex.rs`; the index database (`KnowledgeIndex`, snapshots) in `crates/store/src/kindex.rs`; walking, refusals, the run snapshot and the MCP tools in `crates/engine/src/kindex.rs`; remote sources (`url`, `github`: fetching, the owner's approval) in `crates/engine/src/kremote.rs`, called from `kindex.rs` (`fetch_remote`); Google Docs and Drive folders through the connector (pinned sessions, answers by `tool_use_id`, held removals) in `crates/engine/src/kdrive.rs`, pure parts in `crates/core/src/kdrive.rs`, the plan in `approver.rs` (`Planned`, `decide_plan`); wired in `runner.rs` (`prepare_lookup`, `record_knowledge`), `confinement.rs` (no folder grant under `lookup`), `prompt.rs`, `compat.rs`; HTTP in `api/library.rs` |
| The owner's profile (#17): named values used as `{{profile.key}}` | values, types and filling (`apply`, called from `Registry::load`) in `crates/core/src/profile.rs`; the skill copy in `workspace.rs` (`prepare`); the denial in `confinement.rs`; edits and `hangar profile suggest` in `crates/engine/src/profile.rs`; HTTP in `api/profile.rs`; the Settings card in `ui/views/settings.js` |
| Budgets and the spend ledger: every AI-tool call metered, monthly USD caps (#5) | `crates/engine/src/budget.rs` (`Engine::metered` is the only way to call an executor); the ledger in `crates/store/src/spend.rs`; caps in `HomeBudget` (`spec/settings.rs`) and `AutomationBudget` (`spec/automation.rs`) |
| Outside text and its validators (`Outside<T>`, `WebUrl`, `ProgramName`, `HostName`, `ModelName`) (#8) | `crates/core/src/outside.rs`; fenced into prompts by `prompt::outside`; raw reads listed by `grep -rn disallowed_methods crates` |
| Evals and shadow mode (#3): eval files, judging, sets, the baseline, "changed since", shadow drafts | the format and `judge` in `crates/core/src/eval.rs`; running, fingerprint, `note_eval` (ingest's cut-off) and `in_shadow` in `crates/engine/src/evals.rs`; sets and `shadow_confirmed` in `crates/store/src/evals.rs`; HTTP in `api/automations.rs`; `hangar eval` in `main.rs` |
| Health checks | `crates/engine/src/health.rs` |
| Who may use the API: `hangar open` codes, browser sessions, Sign out everywhere (#10) | `crates/engine/src/authority.rs`; the check in `crates/server/src/guard.rs`; the page side in `ui/api.js` (`signIn`, `whenLocked`) and `ui/views/locked.js`; the CLI in `main.rs` (`open`) |
| The audit log's hash chain | `crates/store/src/audit.rs` (`link`, `verify_audit`); the Health check `health::audit_chain` |
| HTTP routes | `crates/server/src/api/mod.rs` (one module per area); view shapes in `views.rs` |
| CLI commands | `crates/cli/src/main.rs`; the demo (`hangar test`) in `demo.rs` + `crates/cli/demo/`, its offline Claude and Codex in `fake_agent.rs`; `hangar docs`/`skills` in `docs.rs` |
| Skills shipped to users | `skills/<name>/SKILL.md` (embedded in the binary) |

## Invariants that are easy to break

- Core is pure (no I/O except reading definitions); the store knows no behaviour; the server only adapts HTTP to the engine.
- Every enum has one spelling across YAML, JSON and SQLite (`str_enum!` in `core/src/enums.rs`).
- A registry reload clears and then recomputes health in the background; only definition files trigger a reload (`registry::fingerprint`).
- Crash recovery (`Engine::recover`) runs only in `hangar serve`, before anything starts; never after work has begun in the same process.
- Descriptions are written only by engines built with `auto_describe(true)` (`hangar serve`, the served demo), never by tests or one-off commands; a description you wrote is never changed.
- All Hangar tabs share one live connection (`ui/live.js`: a Web Lock picks the tab that holds the EventSource, a BroadcastChannel passes events on). Never open an EventSource elsewhere.
- The demo's fake tools pick a scenario from the run's title (the prompt's first `# ` line), never from the whole prompt.
- Every AI-tool call goes through `Engine::metered` (`budget.rs`), never `Executor::execute` directly: a direct call is spend the ledger and the caps never see.
- An eval run (`Run::is_eval()`) must never touch real state. Anything new that reacts to a run (an item, a notification, a case, a draft, a hold, a list of runs) checks it, and gets a test in `crates/engine/tests/evals.rs`. Lists go through `Store::list_runs`, which leaves eval runs out by default.
