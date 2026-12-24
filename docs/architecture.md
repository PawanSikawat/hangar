# Architecture

## Crates

| Crate | Owns | Depends on |
|---|---|---|
| `hangar-core` | Definition specs and validation, the registry loader and link resolution, runtime record types, closure rules, the executor result contract | — |
| `hangar-confine` | Everything that confines a run, small enough to review line by line (#6): the tool-neutral grants and denials, each AI tool's executor, child processes, the delivery approver, Hangar-run tools and their MCP loop, Verify safety's probe | core |
| `hangar-store` | Runtime records in SQLite: runs, cases, action items, drafts, the audit log, trigger and knowledge state; the knowledge index | core |
| `hangar-engine` | Behaviour: runs, prompts, health checks, the scheduler, drafts and actions, items and triage, the change bus. Time is read only through its `Clock`, which tests replace with one they advance. It re-exports `hangar-confine`'s modules under its old paths (`hangar_engine::executor`, …) | core, confine, store |
| `hangar-server` | The HTTP API, server-sent events, the embedded web UI, the localhost guard | core, store, engine |
| `hangar` (cli) | `serve`, `init`, `check`, `run`, `test` (the offline demo, with built-in fake `claude`, `codex` and `agy`), `docs` and `skills` (reference text and authoring skills built into the binary); the starter and demo homes | all |

The dependency direction is strict: core is pure (no I/O apart from reading definitions), the confinement crate never touches the store, the store knows nothing of behaviour, the server only adapts HTTP to the engine. The CLI and the server are two front ends on the same `Engine`.

## Data

- **Definitions** are files, loaded into an immutable `Registry` snapshot (`Arc<Registry>`). A reload swaps the snapshot; work in flight keeps the one it started with. The scheduler reloads when a fingerprint of the definition files (path, size, mtime) changes.
- **Edits to definitions** (`definitions::edit_definition`, the profile, triage rules, a first `learned.md`) run one at a time under `Inner.edits`, from reading the file to keeping or undoing the change. Without it, two edits at once both answered 200 while one silently undid the other. Each is written atomically, only if the file is still what was read (`write_atomic`); a change made outside Hangar meanwhile is a 409 and nothing is written.
- **Runtime records** are in `state/hangar.db` (SQLite, WAL), with schema migrations tracked by `user_version`. Every store call runs on tokio's blocking pool. Enum columns store the same spelling as YAML and JSON (one `str_enum!` declaration each).
- **Run directories** (`runs/<id>/`) hold the prompts as sent, the transcript (`transcript.jsonl`) and the workspace with a copy of every linked skill, so each run records the exact versions it used. Each executor writes the transcript in one shape: Claude Code's, which Codex and Antigravity calls are put into (`Shell {command}`, `Read`/`Write {file_path}`, `WebFetch {url}`, refused calls kept and listed in the last line's `permission_denials`). So tripwires, the run page and grant usage read every tool alike. The tool's own stream stays in `transcript.raw.jsonl`.

## The run lifecycle

```text
start_run ─► queued ─► (a slot frees) ─► running ─► preflight health checks
                                              │           │ fail ─► blocked + a required "fix" item per failing check
                                              │           ▼
                                              │       executor ─► ingest result ─► succeeded | failed
                                              └─ cancel ─────────────────────────────► cancelled
```

- **Slots**: a semaphore bounds concurrent runs (`max_concurrent_runs`). Each permit also holds one numbered folder, `live/slot-<n>` (`engine::RunSlot`), freed when the run ends: every slot exists before a run starts, so a run is denied every slot but its own, which covers runs that start after it (#40 CONF-F04). A slot is also an exclusive `flock` on `state/slot-<n>.lock` for the life of its run, so a foreground `hangar run` beside `serve` never shares one and the cap counts both processes; a run with no free slot is `blocked` with a required item (#40 Y4-F01).
- **Ingest**: action items are saved; each draft gets its automation's policy for its action. `never` is rejected at once, `auto` is carried out at once, `approve` waits in the inbox and notifies. Tools the agent was denied become an optional review item.
- **Closure** is derived from items whenever one changes (`hangar_core::closure`).
- **Failures** get a required "investigate" item. When a retry succeeds, the engine-created items (tag `hangar`) of the original run are resolved.
- **Stop**: `hangar serve` stops on Ctrl+C or SIGTERM. `hangar_server::serve_until` publishes a `shutdown` bus event first, which ends every open live feed (a browser tab's stream would otherwise hold the graceful stop for ever), and returns after 10 seconds regardless; then running runs are asked to stop (`Engine::stop_all_runs`) and end `cancelled` rather than being left for `recover` (#40 X1-F08). From that moment no run starts (`stopping`, set under the lock runs are registered in; a tick or poll at that moment gets a refusal). A second Ctrl+C or SIGTERM ends Hangar at once, and the next start recovers what it left.
- **One Hangar per home**: `hangar serve` locks `state/hangar.lock` (`authority::lock_home`, `flock`, released by the system however the process ends) before it builds the engine; a second one stops with "already running" before `recover` can fail the first one's live runs or move their folders (#40 X1-F03). `serve` also holds `state/foreground.lock` exclusively while it recovers (`authority::recovery_gate`); a foreground `hangar run` or `hangar eval` holds it shared (`authority::hold_foreground`) while it works, so `serve` refuses to start rather than fail that run and move its folder (#40 Y4-F02). Ctrl+C or SIGTERM on a foreground run or eval stops its runs like `serve` does (`stop_all_runs`), and cancelling from the UI a run that belongs to such a process says so (#40 Y4-F03).
- **Restart**: runs that were queued or running when Hangar stopped are marked failed on startup, with an investigate item; an item whose triage was still pending is marked failed too (press Triage to retry, #40 X1-F09). Before that, `recover` stops what the dead Hangar left running (#21), and removes what it left on disk for those runs: the tool spec and knowledge copies in `state/tools/<run>/`, and the contents of `state/scratch/` and `state/checks/` (#40 X1-F10). `serve` and a foreground `run` record every program they start in `state/children/` (`process::record_children_in`), and `process::reap_orphans` kills the group of each recorded program whose Hangar is dead, after checking with `ps` that it started when recorded and leads its group. Without this, an agent kept working after a `kill -9`, unsupervised and with no timeout.
- **A full disk** (#18):
  - Ingest saves every draft before carrying any out. An `auto` draft is saved `pending` and approved by compare-and-set only once the whole result is recorded.
  - If an item or draft cannot be saved, the run fails with an error saying what was not recorded. Nothing is sent on its own, and a case the run found done stays open.
  - A run whose start cannot be recorded fails without running.
  - When a run's end cannot be recorded (its status, or the move of its workspace out of `live/`), `finish_later` keeps trying with backoff for a day. It adds the required item a failed run could not save, and notifies the owner at most every ten minutes. The status is written with `Store::save_run_if_open`, so it never overwrites one a restart or the owner set meanwhile.
  - Edits to definitions and the profile are refused and leave the file as it was.
- **Free disk** (#19, `disk.rs`):
  - The scheduler's 15-minute pass (`check_disk`) refreshes only the app report's Free disk row. The owner is notified when it turns low or worse; a repeat of the same level is notified at most once a day.
  - In engines built with `watch_disk(true)` (`hangar serve`, a foreground `hangar run`; never tests, tools or the demo), below a fifth of `min_free_disk_gb`, `disk_refusal` stops runs, as with a reached budget cap: `start_run` refuses the owner's starts, `execute` blocks a queued run when its slot frees, and the scheduler (`disk_waits`, logged on change) fires no trigger and refreshes no pack.
  - The measurement (`df -Pk`) is reused for ten seconds. A refusal is always measured fresh, and an unmeasured disk never refuses.

## Confinement

`hangar_engine::confinement` turns an automation's capabilities (plus its knowledge sources and connectors) into a tool-neutral `Grants` plan: programs, folders with read or write access, hosts (or any), connector tools. Each AI tool's executor turns the plan into that tool's own controls:

- **Claude Code** (`executor/claude.rs`): `--permission-mode dontAsk`, `--setting-sources project` (your own allow-lists cannot widen a run), `--settings` with allow/deny rules and the OS sandbox (`sandbox.enabled`, no unsandboxed fallback, `network.allowedDomains`), and `--add-dir` per granted folder. File tools are allowed only by path (`Edit(//workspace/**)` and write grants; the workspace's `.claude/` is denied); read-only folders get `Edit` deny rules, which the sandbox applies to shell commands too.
- **Codex** (`executor/codex.rs`): `codex exec` with an explicit permission profile (everything readable except denials, only the workspace and write grants writable, never one extending a built-in), the network proxy's domain list (`"*"` for `network: any`: the proxy is what keeps loopback out), `shell_environment_policy` without secrets, `--ignore-user-config --ignore-rules`, and a strict `--output-schema`.

- **Antigravity** (`executor/antigravity.rs`): `agy -p --sandbox` with `read_file`/`write_file`/`read_url` rules in `--settings`, `toolPermission: proceed-in-sandbox`, `allowNonWorkspaceAccess: false` and a pinned mode; never `command(…)` rules, which run outside the sandbox. Every run denies `mcp(*)` (the owner's own MCP servers), `execute_url(*)` (its browser) and writes to `.agents` in the workspace and write grants (a hook planted there would run outside the sandbox in a later session, #36). Every executor denies all AI tools' config (`confinement::TOOL_CONFIG`) in the workspace and write grants, and `hold::config_before`/`config_tripwires` compare each write grant before and after every run (#37). The owner's own settings are merged in, so Antigravity is blocked while they hold any allow rule.

Every AI tool also gets the run's read denials (`confinement::denials`: secret paths from `hangar_core::secrets`, Hangar's state, other runs' records and workspaces) and starts from a cleared environment with only its own variables. Runs work in `live/slot-<n>/<id>` and their folder moves to `runs/<id>/workspace` when they end. The prompt, the system prompt and the event never go on a command line, which other processes can read: Claude Code reads its system prompt from `runs/<id>/system-prompt.md` (`--append-system-prompt-file`), Codex and Antigravity read the whole prompt on stdin, and only a command executor gets `HANGAR_INPUTS` and an inline `HANGAR_EVENT` (#40 CONF-F05).

Programs that need the owner's credentials (`gh`, `aws`) are never granted to a run. An automation lists them as **tools Hangar runs** (`hangar_core::hangar_tool`): fixed, typed, read-only commands. For each run with any, `hangar_engine::tools::prepare` writes a private spec under `state/tools/<run>/`, and the executor registers `hangar tools-mcp <spec>` as an MCP server with a random name (Claude Code: `--mcp-config` plus one exact allow rule per command; Codex: `mcp_servers.<name>`). The server runs outside the sandbox: it checks each call's values, renders the arguments, runs the program in an empty folder with only its own variables, redacts them from the output, and logs every call to `calls.jsonl`. When the run ends, `runner::finish` removes the spec and audits each call (`tool.ran`), and the run's API detail lists them.

Codex and Antigravity cannot limit programs, so `hangar_core::compat` keeps automations with connectors or limited tools on Claude Code, and those with tools Hangar runs off Antigravity. Before any run, `Engine::agent_preflight` checks that the tool can confine the automation, is installed, and passed "Verify safety" for its installed version (`hangar_engine::agents`: a probe run whose files Hangar checks itself).

After every run, however it ended, `tripwire::scan` reads its transcript for signs of prompt injection: Hangar's records, loopback, a refused outward tool. Ingest then classifies every draft (action, policy, contract, recipients) before acting on any. A sign that trips holds the automation (`hold.rs`: `tripped_by` in `trigger_state`, a flag on the case), and while it is held no `auto` draft is carried out and no run starts, until the owner says "Not an attack" on the run page.

Before a finished run's workspace is settled, `Engine::stop_survivors` kills what the run left running (a helper that left its process group; found by `HANGAR_RUN_ID` in its environment or by its working directory in the workspace, `crates/confine/src/survivors.rs`) and refuses to settle while any remains. Settling itself works through open directories and never follows a link (`crates/confine/src/tree.rs`), so even a survivor that was missed cannot redirect it (#40 Z3-F01).

A second look, independent of what each tool enforced (`crates/confine/src/links.rs`, #40 Y5-F01): `Engine::links_before` and `link_tripwires` (`hold.rs`) walk the workspace and every write grant before and after a run, without following links and within an entry and time bound, and a symlink out of its folder or a file with another name outside it (a hard link) that is new or changed trips as `LinkedOut`. `RunDir::settle_capped` first cuts a workspace over `max_workspace_gb` down by removing its largest files (`workspace::trim`, reported by `report_trimmed` as a required item; a re-run's `copy_dir` fails past the same cap) and `Engine::prune_workspaces` (`disk.rs`, from the 15-minute pass) removes workspaces older than `workspace_keep_days` (#40 Y5-F05). `RunDir::settle` turns a workspace's symlinks out into note files (`links::neutralize`), and a re-run's copy does the same (`copy_note`). Before Codex or Antigravity starts, the same walk (`links::hard_links_out`, in `executor::refuse_linked_out`) refuses a run while a hard link to a file outside is in the workspace or a write grant (`ExecError::LinkedOut`), since their file tools write through one in place.

Each tool's transcript is rewritten into Claude Code's `stream-json` shape (`executor/transcript.rs`), so the run page reads one format; the tool's own lines stay in `transcript.raw.jsonl`. Outward actions are never in an agent's reach; they run only through approved drafts.

## Cases and lifecycles

An automation's `lifecycle:` says what one case is and when it is done. `triggers.rs` opens cases from events and routes follow-ups (or ignores them, `on_update: ignore`); `cases.rs` closes a case (a matching event, a run whose result says `case.done`, or the owner with a reason), reopens it, and gives a stalled case one "check on it" item (checked every 15 minutes by the scheduler). `lifecycle: single` closes a run's case when the run ends.

## Run overviews, re-runs, deadlines and events

`overview_run.rs` builds a run's overview from its record and transcript: step states, what it missed, warnings, errors, and refused commands grouped by cause (`Cause`) with a one-click `Fix` where one exists; `definitions::add_grant` makes that fix (a dry run first) with the usual atomic, undo-on-break edit. `Engine::rerun` continues a run on its case with a focus, a note and a cost cap, giving the agent the earlier run's step states and read access to its workspace. `cases::check_deadlines` (with the stalled-case check, every 15 minutes) reminds about reported deadlines whose work is unfinished. `triggers.rs` records what happened to each event (`EventRecord`), and `Engine::run_event` runs a remembered one. Each run records the knowledge versions it read (`knowledge::version`).

## Descriptions and the catalog

`describe.rs` keeps every definition's description honest: it records who wrote it and a hash of the file without it (`descriptions` table). In `hangar serve`, after each reload, missing descriptions and ones Hangar wrote for older content are (re)written by the default AI tool with no tools, and saved into the file through the same atomic, undo-on-break edit as tags. `catalog.rs` lists every definition with its description, users and (for automations) trigger, tool and lifecycle.

## Triggers

One scheduler loop (`tick_secs`):

1. reloads changed definitions;
2. does nothing else while everything is paused;
3. fires due schedules (`catch_up` decides what happens to missed ticks; the first sighting of a schedule only records a starting point);
4. polls due event sources (never two polls of one source at once), dedups events by id, and routes each one: close its case, follow up on it, or open a new case. A poll writes only what it owns (`Store::record_poll`: last poll, last error, `failing_since`), so a pause set while it runs stands. A source that keeps failing (#22, `sources.rs`, migration 26) is raised once per spell of failing after `SOURCE_FAILING_AFTER` (30 minutes): one required item and one notification, claimed by compare-and-set (`claim_failing_raised`), whatever the owner did with the item. A gap in polling longer than the larger of 30 minutes and two intervals starts a new spell. A poll that works closes the item first, then clears the failing (`clear_failing`);
5. starts automatic retries that are due (below), after the schedules, so a run due on a schedule goes first and a retry gives way to it;
6. refreshes due knowledge packs.

### Automatic retries (#73)

A run that failed for a passing reason is retried by Hangar, up to twice (`crates/engine/src/autoretry.rs`). The cause is a typed value, `ExecError::Temporary { cause: Passing }`, that an executor returns only from structured fields its tool reports: today Claude Code's result line (`api_error_status`, `api_error_type`, `api_error`, `executor/claude.rs::passing_cause`); a timeout before any tool call is read from the run's own transcript blocks (`made_a_tool_call`). `execute_started` asks `plan_auto_retry` after a failure: the waits are `auto_retry_waits_secs`; the run must act through drafts alone (`Engine::acts_beyond_drafts`, the model trial's rule, one function for both) and be neither held, flagged, tripped nor over a budget. A planned retry is a row in `auto_retries` (migration 43): the primary key allows one retry per failed run, `(root_id, attempt)` is unique, and `pending -> started` and `-> dropped` are compare-and-set updates the caller acts on only when its own update took the row. A run's code cannot start another run (`RunContext` has no `start_run`), so the scheduler's `tick_auto_retries` on the live engine claims due rows and starts them as ordinary runs (`retry_of`, trigger `retry`, actor `hangar`, `RunContext.auto_retry` for the attempt's place); a start that is refused drops the row. Only the last attempt announces its failure (`announce_failure`: the item and the alert naming the retries). `start_run_as` calls `auto_retry_give_way` for any real run that is not a retry: pending rows are dropped and announced, a running retry is cancelled, and the owner's own Retry of the failed run takes its row over silently. Rows due over an hour ago, and claimed rows that never became a run, are dropped and announced at the next tick. `GET /runs/:id` carries `auto_retry` (`AutoRetryView`: the attempts, the retry that waits, why none follows), and the friction log records `alert.run_failed`, `run.auto_retry` and `run.auto_recovered`.

## Budgets and the spend ledger

Every call to an AI tool goes through `Engine::metered` (`budget.rs`). It reserves the call's own bound and checks the home's and the automation's monthly USD caps in one SQLite transaction (`Store::reserve`). It then makes the call with a tap on its transcript that keeps the final `result` line's cost and tokens, and settles the ledger row (`spend` table) on every outcome. Runs and background calls are stopped by a cap; Verify safety, delivery checks and deliveries are only counted. `start_run` and the scheduler check the caps first, so a reached cap refuses starts rather than creating blocked runs.

## Evals and shadow mode

`evals.rs` reads `automations/<id>/evals/*.yaml` (`hangar_core::eval`: the format, `judge`, `changes`). It runs a set one eval at a time through `start_run_as` with the set's id, so each is a real run under the automation's own confinement, with `confinement::read_only_connectors` applied.

`Run::is_eval()` cuts an eval run off structurally:
- `Store::list_runs` leaves it out unless `include_evals`;
- ingest stops after the status and keeps the proposed drafts and items in `runs/<id>/eval.json`;
- the blocked, failed and `recover` paths add no items and send no notifications;
- `trip()` records its signals in the result and holds nothing;
- Retry and Re-run refuse it.

A check of a proposed rule (#14, `check_proposal`) is a set with `proposal` and `rule` set. Each eval runs without the rule, then with it (`RunContext.candidate_rule`; `invoke` swaps in `candidate_learned`, built by `analyse::learned_text`, the accept's own code, so nothing is written and the shared registry is untouched). A disagreement is repeated once, and `eval::verdict` gives same, breaks, fixes or flaky. Before each eval the set checks that the proposal, its rule and `learned.md` are unchanged. Check sets are left out of `list_eval_sets` and the baseline (in SQL), and every set's end re-runs the `on_change` check.

Sets live in `eval_sets`, where a unique index allows one `running` set per automation. `recover` interrupts a set left running.

`eval_fingerprint` hashes everything the runs see. Engines built with `evals_on_change(true)` (`hangar serve`) run `evals: on_change` automations after a reload. Shadow mode is decided in ingest (`in_shadow`, counted by `Store::shadow_confirmed` from the owner's as-written approvals): an `auto` draft is saved `pending` with `shadow` set.

## Limits that stopped a run

`ExecError::TimedOut` and `ExecError::BudgetStopped` (Claude's `error_max_budget_usd` result subtype, never parsed from text) become `Run.stop`. `Engine::metered` adds the cap that applied and its source (`own`, `per_run`, `month`, `run`). `Engine::raise_limit` (`definitions.rs`) turns an own limit into a one-key edit: `set_top_entry` for `timeout_secs`, `tag_edit::set_entry_key` for `executor.max_budget_usd`. It always shows the change first.

Fix… (#14 slice 16, `engine/src/fix.rs`) repairs a definition that does not load. Hangar's own fixes are pure (`core::yaml_fix`). A model's fix sees only a window of lines (`core::deffix::window`) and answers replacements that Hangar splices in. `core::deffix::syntax_problem` re-checks a text as its file's real type. `apply_fix` writes under the edits lock and puts the old text back unless the clicked problem is gone and nothing that loaded before stops loading.

## Describe it (#32)

`hangar_core::compose` turns the AI tool's typed answer (`Answer`) into the YAML Hangar writes. It applies the defaults after the model and lists what it left out. `verify` reads the text back and refuses anything wider (the drift guard).

`Engine::describe_automation`:
- asks the default AI tool with no tools (capped at $0.10 on Claude Code, by its timeout on Codex and Antigravity), metered as Analyse;
- keeps the answer (8, 30 minutes).

`save_described`:
- composes again against the home as it is now, and refuses a change since the preview;
- pauses the id in the store before the file exists;
- writes with `create_dir` and `create_new`, and reloads;
- undoes only what it made if anything stops loading.

## Talk it through (#86)

`hangar_core::talk` is the typed turn (`Turn`) and what Hangar makes of it (`check_turn`): the seven parts, the bounded questions, the plain-talk check (`internal_terms`), the grounding of what the job needs against the catalog, and the offer to extend. `Engine::talk_start`, `talk_reply`, `talk_draft_now`, `talk_get`, `talk_list` and `talk_discard` (`engine/src/talk.rs`) run it:
- every turn is a no-tools call to the default AI tool, metered as Analyse, with the transcript and the home fenced as data;
- the conversation is one JSON row in `conversations` (`store/src/conversations.rs`); a step claims it with `swap_conversation`, a compare-and-set on the whole state (an UPDATE only, so a discarded conversation is never brought back and a second answer in flight is refused), every call counts toward the cap, and rows older than a week are pruned;
- one cap: 5 turn calls, $0.30 (Claude Code) or 12 minutes of the tool's time (the others), each call capped by what is left, then the draft call (`ask_draft`, Describe it's own cap) which is always allowed;
- the end is `ask_draft` over a description of what was settled (or the draft the first turn carried when Hangar's checklist has nothing open), kept with `keep_draft_with`: the open parts and assumptions are `extra` lines, composed again at Save with the rest, and Save forgets the conversation;
- the draft's id is the conversation's: reading a conversation changes nothing, and `save_described` keeps the draft again from the stored answer (`rekeep_talk`) only if the home still composes it as it was shown;
- nothing is written to the home before Save, which is Describe it's `save_described`.

## Fix all safe (#74)

`hangar_core::fixall` is the pure part: `definition_safe` (wording lines only, same line count, no hidden character, the result loads) for a file that did not load, `level_safe` (both files load, `change::widening` and `change::by_hand_only` find nothing) for a connector level, `Left` (why a fix stays out), and the journal's arithmetic: `make_patch` (the window of changed lines), `restore` (the text before, rebuilt from the text after and the patch, only when the hashes match exactly) and `text_hash`. `Engine::safe_fixes` (`crates/engine/src/fixall.rs`) works the list out from the files and the store on every call: Hangar's own fixes (`fix::chain`) of knowledge, skill and guideline files (never an automation's own file, which would start it), the pending connector-level suggestions of each automation as one fix, and local packs whose index label differs from `knowledge::version`; the rest it names with why. A definition fix is judged in a dry run (`dry_load`: the definition files copied into a private temporary folder, `Registry::load` there) before anything live is touched.

`apply_safe_fixes` applies each pick on its own under the edits lock: previewed hash, safety proved again, dry run, then the journal: `write_journalled` inserts the `batch_fixes` row `pending` (migration 48: kind, the changed lines, the hash before and after, the suggestion ids of a level fix), writes the file atomically, reloads and judges, puts the file back (dropping the row) when it would not load, and `finish_row` flips the row to `applied` by compare-and-set. `settle_pending_batch_fixes` (hooked in `Engine::recover`, before the suggestions settle) finishes a row whose file is at the text the fix left and drops any other. A level fix claims its suggestions (`pending` to `applying`) first and marks them applied after the write. Holds fail closed (`hold_reason`: a store error counts as held). The audit entries are the existing `definition.fixed` and `definition.tuned` with `batch`, `batch_n`, `batch_of` and `fix` (the row, so History can offer Undo); one `health.fix_all` entry of counts only is written when something was applied; refused fixes are kept as `refused` rows only beside a batch that applied something. `undo_safe_fixes` rebuilds the text from the patch only while the file hashes to what the fix left, writes it, then flips the row (a stop in between is settled by trying again), and keeps and names a file changed since. Routes: `/api/health/fix-all` (list), `/preview`, `/apply`, `/undo`; History rows carry `undo: [batch, fix]` while a fix can still be undone.


## Change… (#83)

`hangar_core::change` is the pure part: what the AI tool answers (`Answer`) becomes `Proposal`s only after Hangar's checks (`build`): own files, exact edits, never a program Hangar runs (`widen::by_hand_only`), the widening allow-list (`widen::widening`), only the owner's words widen (`widen::owner_covers`), run text to suggestions. `select` leaves out what is unticked and what depends on it; `verify` checks the whole result again against the ticks.

`Engine::propose_change`:
- asks the default AI tool with no tools (capped at $0.15 on Claude Code, by its timeout on Codex and Antigravity), metered as Analyse, given the sentence, the automation's own files and the evidence in capped classes;
- keeps the proposal (8, 30 minutes) bound to the hash of the files it was made on.

`try_change` runs the evals, or one shadow try, on a candidate automation built from the changed files (`shadow_trial_of`). `apply_change`:
- holds the edits lock and checks the previewed hash and the ticks again;
- writes a `changes` row `applying` with every file's before and after text, then the files, then reloads and checks that nothing it touched has a new problem;
- puts everything back if it does (the row becomes `rolled_back`, or stays `applying` when a put-back fails, so the next start retries);
- otherwise flips the row to `applied` and audits `change.applied`.

`revert_change` is idempotent and resumable; `settle_applying_changes` (in `recover`) settles a row a stop caught from the files.

## First-run setup (#47)

`Engine::setup_detect` (`engine/src/setup.rs`) finds and proposes, and writes nothing. `Engine::setup_start` is the one confirmation: Verify safety on the chosen tool, then (only if trusted) the default tool and the fixed starters of `hangar_core::setup`, written paused through `write_paused` (the writer Describe it's Save uses), each checked by `verify_starter` and its health, then tried through `shadow_trial_of`, the shared shadow try also used by an example's draft (#48). A try needs `agent_ready` for the tool that would run it before any run exists. Progress (`Progress`) is an `app_state` value, so setup resumes after a restart; what a try drafted stays in memory.

## A new automation from an example (#48)

`Engine::describe_from_example` (`engine/src/example.rs`) is Describe it with an example:
- **One path for the drafts.** `Engine::ask_draft` is the call Describe it also makes, so `compose_with` and `verify_with` (nothing sent, read-only, paused, capped) apply to both. A draft from an example also declares one input, `example`.
- **The example is outside text.** It reaches the drafting prompt only inside a data fence (and the owner's "Not quite" note likewise), and the run as the value of that input, which `prompt::task_prompt` shows as a fenced data block (every text input is). Pasted text is cleaned and cut by `core::example::clean_example`; a GitHub address is parsed by a strict grammar (`parse_github_url`) and read with one fixed `gh api` GET (`kremote::fetch_gh_item`), the owner's own `gh` login; without it the owner is told so. There is no email capture in Hangar yet, so forwarding is not offered.
- **Run kinds and the run's context (#64).** Every run has a `kind`, written into its row by the code that creates it (`start_run_as` takes a `NewRun`, so a kind that needs an eval set or a private snapshot cannot be named without one): `real` (a run of a saved automation: `start_run`, schedules, events, retries and re-runs), `eval` (`evals.rs`: eval sets and checks of a proposed rule or a cheaper model), `shadow` (`example.rs`: the try of a draft from an example or a first-run starter) and `trial` (`modeltrial.rs`: the twin of a real run on another model). `Run::is_eval()` means "not `real`" and is the only test the engine, the lists and the autopilot use; the `eval` column is only the name of the set to look the run up in, and nothing decides from it or from its prefix (`example-`, `trial:`). Migration 41 adds the column and fills old rows once from the signals there were then. The engine is `Engine<S>`, and `Engine` alone is the live engine (`Engine<Live>`): the only handle that holds the live registry, `reload`, the scheduler and `start_run`. The run lifecycle (`execute_run`, `invoke`, `ingest`, `finish`, the tripwire checks, the settle and report steps) is written on `Engine<RunContext>` (`RunEngine`), made for one run by `Engine::scope_of`; its `RunContext` holds the run's registry snapshot, its resolved executor and its kind and has no path to the live registry, so `registry()` there can only give the snapshot, and calling anything that lives on the live engine does not compile (`compile_fail` doctests in `context.rs`). Work a run's end starts on the live engine goes through two named doors, each use listed at its definition in `engine.rs`: `OwnerFiles` (the autopilot gate switching a draft's autopilot back in the owner's file) and `LiveWork` (a detached task: the check of the tool a run waited for, a model trial's twin, the timer of an automatic send, the analysis an outcome calls for). A re-run reads the live definitions because it starts a new real run, and is on the live engine.
- **What a run executes from, and what may leave (#64).** A run executes from a snapshot taken when it starts executing (after the Verify-safety hold and its slot, with the run Running, never when it was queued): prompt, skills, knowledge, executor, confinement and grants. Every decision about what may leave or how it is sent reads the owner's current definitions at the moment of the decision, through `OwnerPolicy` / `CurrentPolicy` (`engine.rs`): a draft's policy, the contract, recipients and target checks, an action's kind and connector at send time, chat-offer eligibility, shadow mode and the autopilot gate. The helpers that decide take a `CurrentPolicy`, so passing a run's snapshot to them does not compile.
- **The shadow run is an eval run (#3).** The draft is never written into the live registry: the run gets its own snapshot (the live registry plus the draft, with a manual trigger) through `start_run_as` (`NewRun::Shadow`), so Save, reload, schedules and lists see only disk. The run's kind is `shadow` (#64), set where it is created, and its row keeps a placeholder instead of the example, and its folders and any text the model wrote from it are removed when the try ends (with the owner's access given back first, as for an old workspace). Startup (`recover`) removes what a crash left of a shadow run (`sweep_example_runs`, by the run's kind, never by the name of its set), and a late settle of one never moves anything into `runs/`. Everything a run does reads its own registry: the run's code works through an `Engine<RunContext>` (see "Run kinds and the run's context" below), which does not hold the live registry. A task owns the run and the gate; if the request is dropped, the run is cancelled and the gate is released only once it has ended. Ingest stops after the status, so no draft, item, case or notification is written and nothing can be sent. What it would have proposed (`Observed.drafts`) is shown as shadow drafts. One at a time (`trial_gate`). A redraft is claimed before any paid work (`claim_redraft`), so parallel requests cannot pass the bound. A failed or empty run says why (`TrialView.why`); Save still works.
- **Redrafts** (`previous` and a note) use the kept example and intent, at most `MAX_REDRAFTS` (3); each draft and run shows its cost, with the running total.
- **Save** (`save_described`) also writes `evals/example.yaml` in the existing eval format: the example as `inputs.example`, the intent as the description, `max_drafts` as the first run proposed. Nothing else keeps the text: the audit row and the friction log hold counts and ids.
- **The friction funnel** records the same `new.*` steps with `how` set to `from_sentence` or `from_example`; the page counts them side by side.

## Daily alert summaries (#31)

A channel's `when` (`now`, or `{daily: "HH:MM"}`) and `macos_when` live in `state/alerts.json`. An alert a daily channel takes (not critical) is saved as a `digest` delivery, carrying its automation. `Engine::send_digests_at(now)` runs from the start of `tick`, at most one pass at a time.
- **Claim:** it moves a channel's waiting rows to `digesting` under a batch, and records the local day (`claim_digest`).
- **Send and settle:** one summary goes (`Secret::digest_request`), then the batch is settled (`finish_digest`). A failure waits again with a retry time.
- **Startup:** `resume_alerts` puts `digesting` rows back (`reset_digesting`).
- **This Mac:** its summary counts the alerts kept with `macos (summary)` since the last one.

## Urgency, quiet hours and snooze (#50)

- **Every alert declares itself; cleanup only reads it.** `Alert::new(kind, Rules)` is the only way to make an alert, and `Rules` has no default, so a call site cannot be written without choosing, next to the code that knows what the alert is about. The rules are stored with the alert (`alerts.rules`, JSON, in migration 38) and are: an **urgency rule** (`Fixed` critical, normal or low, or `CriticalWithin` a deadline, a rule and not a frozen answer, because a held alert can become critical while it waits), **when it lapses** (`Never` is the default of every constructor but two: `approval` lapses when its draft leaves pending, `learning_suggestion` / `learning_proposal` when it is decided) and whether **a snooze of its item may hold it back** (never for a critical alert, unless the owner's snooze said `silence_critical`), with the item it is about (`about`). `urgency(&Alert, now)` reads the rule; `route(urgency, when, quiet, through, digest)` stays the single decision of where an alert goes for one target. Release, the digest and the Mac read only the stored rules (`lapsed`, `held_applies`, `promote_critical`): an alert that became critical while held goes out as critical, on its own, even in quiet hours (unless the channel opted out); a read that fails means it still applies; an alert stored without rules is normal, never lapses and is never held back by a snooze, so it is always delivered. There is no per-kind decision after the alert is raised. A test (`every_alert_raising_site_declares_the_rules_its_kind_expects`) reads the sources and checks every site against the table in the user docs.
- **Nothing is lost.** What waits is a delivery row (`alert_deliveries.state`: `digest`, `low`, `quiet`; `held_as` remembers which, so a claim that is undone puts it back) or, for this Mac, an alert row tagged `macos (summary|low|quiet)` after a marker in `alert_channels`. `Engine::send_digests_at` (from `tick`) claims, sends one folded message and settles; `reset_digesting` at startup undoes a claim that was cut off. Quiet hours release at the first pass after they end, so a Hangar stopped through their end delivers at its next start.
- **Quiet hours** are read by `quiet::quiet_end_in`, which uses `triggers::instant_of`, the function schedules use, so daylight-saving changes behave the same.
- **One digest.** The pass reads `Store::digest_union` once and sends every channel the same counts. `Settings::digest_at` overrides each daily channel's time; low alerts go at once until it is set.
- **Chat buttons.** `offer_remote` refuses to mint a button while the channel's route for a normal alert is `Quiet`; `send_digests_at` calls `reoffer` for a held approval (one live offer per draft, as `offer_remote` already guarantees) and leaves it out of the folded counts.
- **Claim, send, settle.** A pass claims rows (`digesting`, under a batch named `day:` when it used up the summary's day, `nod:` when it only released quiet hours), checks each against the rules it declared (`held_applies`), builds the counts from exactly what it claimed, sends one message per channel, then settles. A stop between the send and the settling puts the rows back at the next start (`reset_digesting`, which reopens the day only for a `day:` batch), so a message can arrive twice but one is never lost. This Mac's held alerts are shown first and then released by id (`alerts.released_at`, `Store::mac_shown`), the same at-least-once order.
- **Snooze** (`snooze.rs`, table `snoozes`, migration 38): hidden is `until > now` at read time (`Engine::needs` leaves snoozed needs out, `awake_drafts` drafts, the suggestions route suggestions, `draft_groups` groups). One function decides whether a snooze still covers its item (`snooze_valid`, reached through `snoozed_with`, `snoozed_keys`, `is_snoozed` and `alert_silenced`): a pending draft or suggestion, a need still waiting for the same cause (`snoozes.cause`, a hold's run). Needs, drafts, batch groups, Today, the Overview counts, `offer_remote` and the digests all go through it, and one that no longer covers is removed. Whoever writes the authoritative state ends the episode (#50): `cache_health` when a report passes, the registry load for a problem that is gone or an automation that was deleted (`end_gone_episodes`), the disk check when it passes, a successful read of an unreadable source. Reads never end an episode (a reload empties the health cache, and a need that is absent from a read is simply not covered, its snooze kept), and one that was not hiding its need when it expired (a different cause) is removed quietly, not reported "back". Only proof ends an episode: an automation is gone only when it has no definition, no problem naming it and no folder (a file that does not load, mid-edit, is still its definition), and only a complete health report (`HealthReport::partial` is false) can end one, never a cold-cache stand-in. A snooze that expires while its need is absent from a read (a cold cache) is neither deleted nor reported: it is reported back once, when the need is seen again. It is not kept for ever: one that stays absent as long as a returned note is kept (7 days) is removed. A health report asked for while the definition does not load is partial too, and a source that reads clear ends its needs (a hold that is no longer one, a channel that works). Nothing a gate reads consults it. `snooze_limit` caps a hold or full disk at `HOLD_SNOOZE_MAX` and a draft at its deadline. `alert_silenced` lets a critical alert through unless the snooze says `silence_critical`.
- **Friction:** `notification.held` (all three holds), `notification.folded` (`count`), `snooze.set`, `snooze.returned`; counts and ids only.

## The weekly recap (#79)

- **Pure rules** in `hangar_core::recap`: the week (`weeks`: local dates turned into instants by a closure, so a daylight-saving change is the caller's zone and the tests' own), `Figures`, the owner's time (`sitting_secs`: sittings of the app's own friction events), the ranking (`pick`, over `Candidate { measure }`: decisions before runs, only for `autopilot.`, `send_after.` and `trigger.schedule`), `in_grace` (a first send only on the pick day) and `text`, the only words that leave. `Settings.recap` lives in `state/alerts.json` with the other alert settings; `Kind::Recap` is only this computer's mute and the alert row's kind, never routed by a channel's kinds.
- **Records.** `Store::week_counts` counts runs, drafts (by the owner, or on their own: an earned auto policy, or a countdown nobody stopped) and cases for a range, and the ledger's reported spend, by range predicates over indexes (migration 53: `runs(created_at)`, `drafts(decided_at)`, `spend(at)`). `friction_times_between` reads only the page's kinds and the week's bounds. Migration 53 adds `recaps (week, target, state, tries)`: the primary key is the "once", `claim_recap` is an insert that does nothing when the row is there (or a compare-and-set from `held`, or from `retry` after the wait and while `tries` is under the cap), `hold_recap` records that quiet hours or away mode owe it, `finish_recap` settles it (`failed` after the last try), `reset_recaps` (at start, `prepare_alerts`) puts back a `sending` a crash cut off, and `skip_recap` marks the week a day was picked in.
- **Engine** (`engine/src/recap.rs`): `recap_view` (what `GET /api/recap` and the Today card read; it reads and writes nothing, and builds the example message), `set_recap` (`PUT /api/alerts/recap`, audited; the week is marked before the settings are saved), and `send_recap_at`, called from the same tick as the digests (`spawn_digests`). It sends nothing while `hold_for(quiet, now)` holds the target (it records `held` instead), claims the week, builds the message from `week_counts` alone, sends it through `Secret::recap_request` (a Slack, Teams, Telegram or webhook body, or this Mac's notification), keeps an alert row and settles the claim. It records a `notification.sent` friction event (`<target>.recap`, no entity) and the audit entry `recap.sent`.
- **The next step** is read from the pending suggestions the Inbox lists, without judging them anew (`no_longer` is a read; snoozed ones are left out); its `SuggestionView` travels with it, and the page's Accept calls `changeSetting`, the suggestion's own preview-and-Change flow. The recap writes nothing a suggestion does.
- **UI:** `ui/recap.js` (the card, the settings and the fallback when the recap cannot be read, shared with the mockups), wired in `views/overview.js` and `views/alerts.js`.

## Away mode (#71)

- **State.** One period in `state/away.json` (`hangar_core::away::Away`, `engine/src/away.rs`), written atomically from the app (`set_away`, `end_away`, audited) and read like the alert settings, synchronously, so `alert()` can ask it. `Away::is_on` reads the engine's `Clock`: a restart keeps it and the clock ends it. An unreadable file is reported (`AwayView.error`), never overwritten, and holds nothing.
- **One holding rule.** `Engine::hold_for(quiet, now)` answers "held?" and "may critical go through?" for a target from its quiet hours and from away mode together. `route_for` (the raise), `promote_critical`, `send_digests_at` and `read_mac_held` (the releases) all ask it, so an alert is held as a `quiet` delivery whichever holds it and is released by the one pass when neither does. There is no second holding mechanism, and the urgency, lapse and snooze rules apply unchanged.
- **The return.** `away_upkeep` (at the start of each `send_digests_at` pass) records the return once (`away_returns`: how many rows waited, how long the owner was away), makes the "welcome back" due for the channels set up at that moment and this Mac (`away_back (episode, target, state)`) and publishes `away`. A pass takes a target's message with a compare-and-set from `due` to `sending` (rule 8), marks it `sent` after a good or refused post, and puts it back to `due` after a failed one; `prepare_alerts` (awaited by `serve` before the scheduler starts, so no pass holds a row it flips) puts back what a stopped process was sending, so it is at least once like the digests. The return and its greetings are written in one transaction. It replaces the folded quiet message of that pass, so there is one message per target. `set_away` and `end_away` take the episode the page was drawn from and refuse another with a conflict (rule 6); `set_away` over an ended period records its return first without greeting anyone. The Mac's is shown by `show_mac_digests`. `away_note_inbox` (called from `overview`) notes the moment the Inbox is empty and records the time to clear.
- **Today.** `today_from` counts from the start of the period once it is over and the owner has not looked since (`away.state = back`), orders what waits by deadline (`Sources.deadlines`) and then criticality, and tells what went out on its own first. While away `Overview.away` feeds the banner every page shows.
- **Not touched:** runs, events, autopilot, holds and decisions never read away mode; `check_stale_cases` is the one scheduled check that skips while away.

## Why it does (not) run (#29)

`hangar_core::why::explain` turns facts into one line, in the order `tick` and `start_run` apply them:
- does not load;
- everything paused;
- the disk;
- `enabled: false`;
- held;
- paused;
- a budget.

Two questions stay apart: what stops it firing on its own (`enabled`, pauses) and what also refuses Run (a hold, a budget, the disk). Failing health checks stop neither: the run is made, then blocked, so the line names the next tick and says so. `Engine::why` gathers the facts from reads Hangar already makes, and runs no check.

## One Inbox (#28)

Verify safety runs itself (`autoverify.rs`, #42): the scheduler's tick (and each run) notices a changed tool version from `--version` (cached by the binary's modified time), one background worker per tool runs the same probe once per version, and `execute` holds a run that needs the tool, queued and slot-free, until the gate (`agent_ready`, read again at start) is clear, a check ended without a pass, or 45 minutes passed. A failure is one `verify_failed` row in `needs`, not one item per run.

`Engine::needs` (`needs.rs`) lists what waits on the owner besides drafts and suggestions. It is built from what Hangar already records, cheaply enough for every live event:
- held automations (`Store::held_automations`);
- the registry's problems;
- each automation's cached health report (Fail checks outside `definition`, by label);
- the app report (its `disk` row as its own need);
- failing alert channels (`Store::failing_channels`);
- an AI tool in use whose installed version failed Verify safety, or whose automatic check could not run (#42), from the stored check and the cached `--version` only (`verify_failed`, key `verify:<tool>`);
- an AI tool in use whose passed check for its version lacks a check in `probe::later_checks` (#39), from the stored verification and the cached detection only (a day old at most): `needs` never starts a tool.

Kinds, keys and the order are `hangar_core::needs`. `Engine::overview` counts the Inbox with the same functions the page lists it with (`wake_snoozed`, `stale_skipped_proposals`, `Engine::suggestions`, `needs`), so the sidebar, the Overview and the list agree.

## The friction log (#41)

How much effort Hangar asks of the owner, measured on this machine and never sent anywhere. `hangar_core::friction` is the vocabulary and the maths: `Event` has a closed set of fields (kinds, `Tag` ids that cannot hold a sentence, counts, durations, size buckets, a session id, a monotonic and a wall time), `Incoming` is the subset a page may send, `summarise` computes p50/p90 per measure, a weekly trend, rates, the five slowest decision kinds and each automation's decisions. The `friction` table (migration 34, no text column) and its prune (180 days) and cap (200,000 events) are `hangar_store::friction`. `Engine::friction` (`crates/engine/src/friction.rs`) records an engine moment in its own task, so a failed write drops the event and never delays a decision; the sites are `runner.rs` (draft ready, run waiting, first runs), `drafts.rs` (decided, rejected, undone, auto-sent, refused), `alerts.rs` (notification sent or held), `hold.rs`, `compose.rs`/`triggers.rs` (the New… funnel), `fix.rs`, and `tune.rs`/`analyse.rs`/`answers.rs`/`steps.rs` (suggestions). The 15-minute pass samples the Inbox and prunes. `POST /api/friction/events` takes a tab's batch (at most 100 events, the page's own kinds only), `GET /api/friction` the summaries, `POST /api/friction/export` and `hangar friction export` write a new local file, `DELETE /api/friction` empties it and `PUT /api/friction/setting` writes `friction_log`. The page side is `ui/friction.js` (one listener for clicks and keys, view timers; it imports only `api.js`) and `ui/views/friction.js`. `crates/server/tests/friction_offline.rs` fails if any of these sources gains a network or program path.

## Alerts (#26)

`Engine::alert(Alert, title, body)` is the one way Hangar tells the owner anything. The title and body go to this Mac's notifier only; the alert is kept (`alerts` table) in Hangar's own words (`hangar_core::alerts::outward`, from typed fields), and each channel routed its kind gets a delivery (`alert_deliveries`, resumed at `serve` start). A sender (`alerts::AlertSender`) does the HTTP: `CurlSender` in Hangar, `RecordingSender` in tests and the demo. Settings and secrets are in `state/alerts.json`.

## Approve where you are (#43)

A waiting draft can be decided from Telegram or Slack. `hangar_core::remote` is the pure part (the chat message from a draft, the token's shape, `action_refusal`); `hangar_store::remote` keeps offers and the hashed one-time tokens (`remote_offers`, `remote_tokens`, migration 35; `use_token` consumes in one transaction); `hangar_engine::chat` holds the outbound connections (`ChatHttp`: `curl` in Hangar, loopback and recording stand-ins in tests and the demo; `Dialer`: Slack's Socket Mode WebSocket over rustls, `wss` on `slack.com` only); `hangar_engine::remote` is the logic: `offer_remote` (from `Engine::alert` for `approval` alerts, and after a reply's delivery has been checked), `remote_press` (owner check, token, hash, `remote_refusal`, then `decide_draft_via` / `reject_draft_via`, the Inbox's own gate), `close_remote` (a decision anywhere edits the other messages), `spawn_chat` (the supervisor `serve` starts: one listener per interactive channel, Telegram `getUpdates` long polling or Slack Socket Mode, reconnecting with backoff, status in memory for the page), and `remote_upkeep` (expired buttons say so; old offers are pruned). The audit rows of a decision carry `channel`; the friction event's element is the channel. `GET /drafts` adds `remote` (why a draft is Inbox only, where it was decided); `PUT/DELETE /alerts/channels/:ch/interactive` and `POST …/interactive/test` set it up.

## Decide from the desktop notification (#72)

On Linux, where the notification server lists `actions` and `body`, a waiting draft's notification carries Approve, Reject and Open. It reuses the chats' machinery: `offer_gate` (still waiting, not snoozed, not in quiet hours, not offered already, allowed outside the Inbox) and `press_offer` (token, `seen`, exclusions, the Inbox's own decision) in `remote.rs`, the same `remote_offers` and `remote_tokens` tables (the offer's channel is `desktop`, its `chat` is `desktop` and its `config` hashes the bus name of the notification service it was made to, its `message_ref` is the notification's id). `hangar_core::remote::notice` builds the text (the chats' message, at most 1000 characters; Approve only when all of it is sent unaltered and the draft text is at most 400 characters and 8 lines within a notification of at most 900 characters and 20 lines). `Notifier` gained `actions_status`, `show_offer`, `close_notification`, `open_link` and `events`; `LinuxNotifier` (`notify_dbus.rs`) listens to the service's signals and passes on only those whose sender is the bus name that owns `org.freedesktop.Notifications`; `RecordingNotifier::with_actions` stands in for a service in tests. `desktop.rs` offers (`offer_desktop`, called from `alert` for a waiting draft's alert when `macos_decide` is on, and from `offer_checked`), handles what the notifier reports (`desktop_event`) and holds the switch (`set_desktop_decide`, `desktop_decide_view`). macOS notifications stay plain (`MacNotifier::actions_status` is `Unsupported`). Verify safety gained a check that a run cannot reach the session bus (`probe::judge_session_bus`, `agents::StandInBus`).

## Short replies in chat (#80)

A reply to a draft's offer message in Telegram or Slack can snooze it, ask why, or reject it with a reason. `hangar_core::reply` is the whole grammar (`parse`, the help and `why` texts, `with_hint`, `REASON_MAX`) and has no approve verb. `hangar_engine::remote::reply` decides whether a reply acts: `remote_reply` takes a `Said` (the channel, sender, chat, the message replied to, its own id, the text) and returns the line to answer, or nothing. The checks run in the order the buttons use (channel set up to decide, the offer found by channel, chat and message id through `Store::offer_by_message`, the owner's account and chat, the offer live), then the text is read, then the draft is checked against `offer.text_hash` as a press is. A snooze ends the offer first (`finish_offer`) and snoozes through `snooze_in` (the snooze row keeps `via`, migration 47); a rejection is `reject_draft_via` with the owner's reason. The listeners read a Telegram `message` update (`reply_to_message`) and a Slack `events_api` `message` event (a human's reply in the offer's thread) and hand them to `spawn_reply`, which shares the press slots; `say_in_reply` posts the answer under the message (Telegram `reply_parameters`) or in the thread (Slack `thread_ts`). The status the Alerts page shows gains `last_reply`, the last message the connection heard, so the page can say when Slack is not sending message events. The friction kind is `chat.reply` (`element`: snooze, why, reject, help or unknown), and the audit lines are `remote.reply` and `remote.refused` with `by: reply`. The offer message ends with `reply::HINT` when it is whole and has room.

## Soft limits (#25)

A run stops at its hard limits (`max_budget_usd`, `per_run_usd`, `timeout_secs`). `limits:` adds soft ones that only warn. `hangar_core::limits` parses them and judges a window of measured runs; `hangar_engine::limits` picks those runs (succeeded, not stopped, not evals, twins, re-runs or suspect, on the current tool), adds Health checks, tells the owner once (`limit.passed`/`limit.cleared` audit rows, after each run and from `check_suggestions`), and suggests a new soft limit through `tune.rs` (Change, Keep as is, Undo). The automation page shows them on its Limits card (`ui/limits.js`).

## Learning from decisions (Analyse)

`hangar_engine::analyse` records each of the owner's decisions on a draft as a signal (`signals` table): approved as written, edited (the removed lines and the approved text) or rejected (the reason). After enough of them, the default AI tool, with no tools, proposes one rule. Hangar checks it (`hangar_core::analyse::check_rule`) and keeps it as a proposal (`proposals` table) in the Inbox. Accepting appends the rule to the automation's own `guidelines/learned.md` through the same atomic, undo-on-break edit as other definition changes. Facets and risk levels (`hangar_core::analyse::Facet`) describe what may evolve, so more kinds of change can plug into the same loop (#14).

Batch approvals (#45) are computed, never stored. `hangar_core::batch` holds the one rule for what must stay alone (`alone` over `Facts`) and who a send reaches (`reaches`), the irreversible-send check and the group key; `hangar_engine::batch` gathers the facts (`batch_alone`), lists the groups (`draft_groups`, behind `GET /drafts/groups`) and decides a batch (`decide_batch`, behind `POST /drafts/batch`): each named draft, with the hash of the text the owner saw, goes through the same `decide_draft_in` or `reject_draft_in` as a single decision, after the rule is asked again for that id. Each batched draft keeps its own full undo window and is marked in the friction log (`draft.decided` with `flag` and the batch size as `count`).

Send unless you stop it (#75, `hangar_core::send_after`, `hangar_engine::send_after`, `hangar_store` `send_countdowns`) is an overlay on an `approve` draft, not a policy: one countdown row per draft (primary key), moved only by compare-and-set (`awaiting -> running <-> paused -> firing -> sent`, or out to `stopped`, `approved`, `ended`, `undone`). `Engine::pass_countdowns` (the scheduler's tick) reads stored times on the `Clock`; `note_delivered` is called where a notification reached the owner (`alerts.rs` desktop shown, a channel post accepted, a folded message sent; `remote.rs` a chat offer posted); the send is `decide_draft_in` with `Origin::countdown(seen)`, so it is the Inbox approval's path, audited as Hangar's. Eligibility is `batch_alone` plus the countdown's own checks (`countdown_can`), made at start, on every pass and again after the claim. A pass that finds a running countdown unseen for longer than three ticks treats the gap as Hangar not running.

Earned autopilot (#44) is a suggestion family (`autopilot.<action>` on the automation, `hangar_engine::autopilot`). `hangar_core::autopilot` is the pure part: it walks the owner's decisions on one action of one automation newest first (`streak`: only unchanged, sent approvals count; evals, shadow runs, re-runs and automatic sends are skipped; an edit, rejection, undo, changed text, flagged or tripped run, or another `autopilot_print` ends the record; the print is the hash of the run's manifest, `engine/src/manifest.rs` (#65): every file copied into its workspace with its content hash and mode, recorded by the one staging that copies them (`workspace::stage_skills`, `copy_dir`), its reach (`manifest::reach_of`: what it may read in place, derived from its grants: the automation's folder without `evals/`, every read-only path grant and folder knowledge pack, each file a command executor names outside the folder; links are followed, files hashed whole, a repository by its refs, config, hooks and info (also through a worktree's pointer); a folder it may write is no input; every process Hangar starts is told `PYTHONDONTWRITEBYTECODE=1` (`process::NO_BYTECODE`); only `.DS_Store` and Hangar's own temporaries are left out; what cannot be fingerprinted in full leaves no print, with the reason, and stops an earned autopilot with that reason, except what is only transient (a file changing while it is read), which holds the draft and leaves the autopilot on), the definitions it executed from in its registry snapshot, and the tool's version; the manifest is kept as `manifest.json` in the run's records, and `autopilot_print` runs the same staging with nowhere to write), decides the offer (`offer`: enough drafts over 7 days, a contract built from what was used and checked against every draft) and edits the automation's file (`set_policy`, `add_entry`, `remove_entry`). The engine judges after each owner send and from `check_suggestions`, applies it through `tune.rs` (one atomic edit of the policy and the `autopilot:` entry), and at run time `autopilot_gate` decides each `auto` draft: inside the contract it waits out its undo window (`begin_auto_window`, then `send_after_undo_window` as the automation's own send), outside it waits for the owner, and `revert_autopilot` switches the action back to `approve` at the first rejection or undo, or when the print changed.

Settings tuned from records (#14 slice 5) need no model. `hangar_engine::tune` judges a scheduled automation's own runs (`Store::scheduled_yields`: each run with its item and draft counts). When they are all empty, on enough days, it stores a suggestion (`suggestions` table) for the next step of `hangar_core::tune::slower_cron`. Pending suggestions are checked again on every read and go stale when the file or the evidence changes. Change rewrites only `cron` inside `trigger:` (`tag_edit::set_entry_key`), with the file hash from the preview, by compare-and-set (`pending → applying → applied`); a stop while applying is settled from the file at startup. It is judged after each scheduled run and with the periodic stale-case check.

Slice 8 (`hangar_engine::triage`, `hangar_core::triage`):
- Triage reads `triage.md` at triage time into its system prompt, and fails loudly when the file cannot be used.
- It records what it set and the rules' version in `Triage`, and saves with `Store::modify_item`, which reads, changes and writes the item in one transaction. `patch_item` does too, so neither overwrites the other.
- `patch_item_by_owner` (the item PATCH, never bulk) records `triage_corrections` (migration 21): values only, within 48 hours, on owner-captured items.

Slice 9, knowledge gaps (`hangar_engine::gaps`, `hangar_core::kgap`):
- The lookup server writes each `knowledge_search` that found nothing, over packs that are indexed, to the run's `gaps.jsonl`. It keeps only the searched words (`kgap::miss_terms`, the same split as `fts_query`), or none when the query held a link or an address.
- `finish` calls `record_gaps`, which reads and removes the file for every run. It drops misses a later search in the run answered (`kgap::settle`) and keeps the rest in `knowledge_gaps` (migration 22), except for eval runs and re-runs.
- `knowledge_gaps` groups misses by their words in any order. It leaves out runs a tripwire tripped or flagged and flagged cases, and shows a group once it missed in two cases.
- `check_gaps` searches the current index of the packs the automation still looks up. Only packs served above trust low can answer.
- `dismiss_gap` needs the case count the owner saw. Marks are kept in `gap_marks`.

Slice 10, a tighter action contract (`hangar_engine::contract_tune`, `hangar_core::contract_tune`):
- Evidence is the action's drafts (`Store::action_drafts`) joined to the owner's decision signals.
- `candidates` computes `links`, `max_chars`, `must_not_contain` and `only_for`, each checked with `ContractSpec::violations` against every kept draft.
- A suggestion's element is `action:<id>`. `tune.rs` branches on it for file, view, stale check, rewrite and settle.
- The edit is `tag_edit::set_nested_key` / `remove_nested_key` in `actions.yaml`.

Slice 11, grants its runs never used (`hangar_engine::cap_tune`, `hangar_core::cap_tune`):
- `finish` records `RunContext.usage` from the transcript once.
- `judge` finds connector levels above what runs used (a suggestion, facet `capabilities.connectors.<id>`) and unused programs (notes only, `GET /automations/:id/grants`).
- After a change, `after_run_grants` tells the owner once when a run was refused a tool it lost.

Slice 12, steps you keep re-running (`hangar_engine::steps`):
- `step_hints` reads the owner's re-runs with a step in focus and a note.
- `propose_step` (the owner's click) asks the default AI tool through `ask_rule`, the call shared with slice 1. It saves a slice 1 proposal (facet `automation.steps`) whose rule Hangar prefixes with the step's title (`analyse::step_rule`).

Slice 12b, findings you keep dropping (#78, `hangar_engine::drops`):
- `record_drop` (from `patch_item_seen`, the owner's edit only) stores an `item_dropped` signal (item id in `draft_id`, no migration); `counted_drops` reads the unused ones through `trusted` (tripped runs, flagged cases) and skips reopened items.
- `trusted` asks the audit for the evidence's runs by name (`suspect_among`, no time window) and fails closed on a run it cannot read; `begin_analysing` is the one-slot RAII guard shared by all three proposal makers.
- `propose_drops` (the owner's click) asks through `ask_rule` and saves a slice 1 proposal (facet `automation.findings`), so accept, evals, revert and the proposal pause are the shared code. `after_proposed` never starts `auto: low` for this facet.
- `measured` judges it with `by_hand` (owner-created items of the kind, `core::kind_words`/`is_kind`) and `judge_drops`; `create_item` without a run calls `check_drop_measures`, which reuses the one-time `rule.worse` notice.

Slice 14, a rule applied after its evals pass (`hangar_engine::auto`):
- `after_proposed` (from `analyse_locked` and `propose_step_locked`) starts `check_proposal` as actor `hangar` when the automation has `analyse: { auto: low }` and the facet is Low risk, and only when the cost is capped and fits `month_left`. When it does not start, the reason is audited (`proposal.auto_skipped`).
- At the end of `run_check_set`, `auto_finish` judges the set with `hangar_core::eval::auto_apply_refusal`, then compares the fingerprint, `learned.md`, the hold, the opt-in and `auto_paused`.
- It accepts through `Store::start_applying_checked` (compare-and-set on the rule as checked, `applied_by = 'hangar'`, migration 23) and `write_accepted`, the owner's accept path, with actor `hangar`. Otherwise it audits `proposal.auto_held`.

Slice 15, a cheaper model tried beside the next real runs (`hangar_engine::modeltrial`, `hangar_core::trial`):
- `start_trial` (the owner's click) needs `trial_eligible`, which reads the resolved `confinement::grants`, and slice 7's `model_gates`. It stores a `Trial` (migration 24) with `trial_print`, a narrow fingerprint (the automation's files, linked skills and guidelines, tool, model, effort and versions).
- `ingest` records a real run's observations (`note_eval`) while its automation has a running trial.
- `finish` calls `after_real_run`. That checks the trial is still valid and the run counts, claims a pair (`Store::claim_pair`, one in flight, at most 6), and spawns the twin.
- The twin goes through `start_run_as` (`NewRun::Trial`, kind `trial`) with the real run's trigger, inputs, event, case and title, `model: sonnet`, `RunContext.history_before` and the set `trial:<id>`. A twin over a cap never raises `budget_reached`.
- `judge_trial` compares `Side`s (counts and draft targets) and ends the trial. A clean result stores slice 7's suggestion with evidence `trial:<id>`, and `tune.rs`'s stale check reads it against `trial_print`.
- `recover` discards pairs a stop caught. `start_eval_set` refuses while a twin is in flight.

Slice 7 adds `executor.model` (`hangar_engine::modelcheck`). An owner-started eval set with `candidate_model` (migration 20) is never the latest set, the baseline or the on-change set. Each eval runs its control and candidate arms in alternating order, the candidate with `StartRun.model = "sonnet"`. `hangar_core::eval::judge_model` decides from Hangar's checks, `Run.stop` and costs, and a clean result stores a suggestion before the set is marked done. Apply and undo rewrite `model` inside `executor:`. `model_measure` and `check_model_measures` measure afterwards.

#76 adds `alerts.digest` and `alerts.quiet.<target>` (`hangar_core::rhythm`, `hangar_engine::rhythm`), the one family that belongs to the home, not to an automation: its suggestions have `automation_id` `home:alerts`, the settings it changes are in `state/alerts.json` (compare-and-set under the edit lock, `swap_rhythm`), its skip list is `analyse:` in `hangar.yaml` and its History is `/api/alerts/history`. The evidence is the owner's acts in the friction log (`ACTIVITY`, and `draft.decided` for the digest); the pure rules take a closure from an instant to local date and time, so they read the wall clock. No migration.

#77 adds `trigger.routine` (`hangar_core::routine`, `hangar_engine::routine`). The evidence is `Store::manual_starts`: real runs of the manual trigger with no case or event whose `run.queued` audit entry has the actor `me`, which only the Run button and `hangar run` write; re-runs and retries have another trigger, and Hangar's own starts (a change's try, setup, evals, twins) another actor. `routine::judge` is pure (the starts in, a cron out, in local time). The suggestion's `from` is the file's `trigger:` entry as written and `to` the schedule line, so Undo restores the file byte for byte; `routine::widening_check` parses the file before and after and refuses anything but the trigger.

Slice 6 adds the facet `lifecycle.stale_after_days`. Its only evidence is `reminder_feedback` (migration 19): one row per owner "Too early" click on a case reminder, written by `Store::record_too_early` in the same transaction that drops the item (compare-and-set on its status). `hangar_core::tune::judge_too_early` needs three distinct cases at the value now in the file, none flagged, and the engine skips held automations. The same suggestion, apply and undo path writes `stale_after_days` inside `lifecycle:`.

## The knowledge index

`hangar_engine::kindex` indexes `git` and `dir` packs into `state/knowledge.db` (`hangar_store::KnowledgeIndex`). The database is separate from `hangar.db` because it can be rebuilt; a schema change drops it, except a migration written in place (version 2 to 3), which keeps the owner's approvals of remote sources.

**The walk:**
- It uses `symlink_metadata` only, reads regular files, and skips what `confinement::denials` covers and files named like secrets (`core::kindex::secret_name`, a broad name rule shared with the remote walkers).
- It refuses a pack that holds the home or a secret path, or that an automation may write.
- It compares size, mtime (in nanoseconds) and inode, and re-reads only what changed.

**Storing:**
- `hangar_core::kindex::sections` splits Markdown into heading sections, with fences and setext headings handled.
- `hangar_core::ksplit::code_sections` splits Rust, Python, Go and JS/TS files at column-0 declarations, losslessly (#15 slice 5). `hangar_core::kindex::nodes` picks the splitter from the file's path.
- **Node order:** each node keeps its place in the file (`kn_nodes.ord`).
- **Split version:** each document records the splitter version (`kn_docs.split`). A local file split by an older version is split again as `DocChange::Resplit`, which writes no history and no changed generation, for at most `MAX_RESPLIT` files per refresh.
- **Migrations:** schema version 3 migrates in place from 2. Only older versions are dropped.
- Changes are written 200 files per transaction at the next generation. Removals are tombstoned only after the full walk.
- The pack row records the generation, the skipped files and any refusal.

**Lookup:**
- At run start, `prepare_lookup` copies only the automation's `lookup` and `both` packs into `state/tools/<run>/knowledge.db` and writes a spec.
- The AI tool starts `hangar knowledge-mcp <spec>`, which opens that snapshot read-only and answers `knowledge_search`, `knowledge_get`, `knowledge_outline`, `knowledge_changed_since`, `knowledge_derived`, `knowledge_links`, `knowledge_entity` and `knowledge_entities`, fencing every answer as data.
- `knowledge_links` (`hangar_engine::klinks`, the parsing in `hangar_core::klinks`) computes a key's links when asked. Nothing about links is stored.
  - **Links to:** read from the key's own text.
  - **Linked from:** a full-text prefilter on the document's file name finds at most 200 candidate sections, which are parsed and kept only when a link resolves to the key.
  - Only Markdown documents of file-tree sources are read. The spec lists them as `LookupPack.linkable`.
- `knowledge_entity` and `knowledge_entities` (`hangar_engine::kentity`, the reading in `hangar_core::kentity`) answer names declared at the top level of code files when asked; nothing about entities is stored.
  - **Names:** `declared_name` reads the lines the splitter's `is_decl` accepts. The server builds a pack's name map once per run, streaming code nodes under a budget.
  - **Mentions:** `mention_candidates` takes at most 2,000 full-text hits, each confirmed in its text (Markdown only in code), and keeps at most 50, three per document.
- It logs calls to `knowledge.jsonl`: keys, counts, and a query's length and hash only.
- A search that found nothing also goes to `gaps.jsonl`, with its words; the run's end moves it into the store and removes the file (#14 slice 9).
- The snapshot is removed when the run ends.

**Remote sources (`hangar_engine::kremote`):**
- Before the blocking index job, `fetch_remote` fetches the pack's remote sources, only if the owner's Reindex approved their signature (stored in the pack row).
- `url`: resolved and checked (`kindex::public_ip`), pinned, and fetched by `curl` through `process::run_capped`.
- `github`: the ref's commit, the folder's tree SHA (unchanged means nothing to do), the recursive listing, and only the changed blobs, through three fixed `gh api` GET calls.
- Their documents join the same diff. A source not fully fetched keeps its documents.

**Google Docs and Drive (`hangar_engine::kdrive`, pure parts in `hangar_core::kdrive`):**
- `fetch_remote` calls `fetch_drive` for `gdoc` and `gdrive` sources, with the connector's three Drive tools from its `read` level.
- `pinned_session` runs one Claude Code session with no allow rule and Hangar's approver given a plan (`approver::Expect.plan`): the exact calls, each once. `planned_answers` reads the answers from the transcript by `tool_use_id`. The session's folder, transcript included, is removed once read.
- Metadata (and a folder's listing) in one session; each changed document in its own. A removal of most of a folder waits for the owner's Reindex.
- Lookup serves a folder's documents at trust low (`LookupPack.low`).
- Read failures are `ReadError::Fixed` (remembered at that version) or `Transient` (tried again at the next refresh).

**Confluence (`hangar_engine::kconfluence`, pure parts in `hangar_core::kconfluence`):**
- `fetch_remote` calls `fetch_confluence` for `confluence` sources, with `getConfluencePage` (and `getConfluencePageDescendants` for a tree) from the connector's `read` level.
- It uses the same `pinned_session`. A tree's listing follows `_links.next` up to four answers, with the cursor validated. Then each changed page is read in its own session.
- Every answer's `_links.base` must be the source's site.
- `adf_markdown` writes the Markdown from ADF. Outside text cannot start a block, a heading or a fence.
- Versions: `a1:<lastModified>` for listed pages, `a1:<sha256>` for the root and single pages. `a1` is the converter's version.
- Lookup serves a tree's pages at trust low (`SourceSpec::shared`).

**Derived values (`hangar_engine::derive`):**
- They are stored in `state/derived.db` (`hangar_store::DerivedStore`), keyed by pack, derivation and document, with the hash of the inputs each was made from.
- A derive job (one per pack, owner-approved spec hash) computes each document's inputs hash and calls the default tool with no tools through `Engine::metered` (`budget::Kind::Knowledge`) for the stale ones only. It writes a value compare-and-set against the document's current hash.
- The pack's `max_usd_per_month` and the home's caps leave the rest waiting.
- A run's snapshot copies the current values (`knowledge-derived.db`), served by `knowledge_derived` as trust low.
- The index owns deletion too: `index_blocking` calls `DerivedStore::forget` for documents it tombstones (and ones tombstoned before) and for a refused pack, and `DerivedStore::drop` (values and approval) when the pack's sources change. Best-effort: a failure is logged, and `knowledge_derived` refuses a refused pack and any document the snapshot's index does not serve.

## The profile

`hangar_core::profile` holds the owner's named values (`profile.yaml`). `profile::apply` runs during `Registry::load`, after every definition is parsed: it fills `{{profile.<key>}}` into the parsed strings of the owner-written fields, never into raw file text, so YAML structure can never change. It records each use (`Registry.profile_uses`) and turns a missing key, a wrong type or a reference in a field that takes none into a problem on the definition that uses it. Every consumer, from prompts to contracts and the approver, therefore sees filled values with no plumbing of its own. The raw files keep the references, and editors work on them. The agent reads skills from disk, so `RunDir::prepare` fills `SKILL.md` and top-level `*.md` in the run's copy. `confinement::denials` denies `profile.yaml` to runs. `hangar_engine::profile` edits one entry at a time and undoes the edit if any definition gains a problem.

## Drafts and actions

An automation whose `permissions.default` is `approve` or `auto` may draft for every action in `actions.yaml`. `hangar_core::scope` names the actions it leaves unnamed (Health's "Drafts only for its own actions" warning) and rewrites `permissions:` to `default: never` plus the kept actions, refusing any result that does more than narrow. `hangar_engine::scope` counts what its runs drafted (`Store::automation_action_counts`, which leaves out evals, suspect runs, flagged cases and refusals) and applies Tighten with the previewed hash under the edits lock (#23).

**Once is the database's (#63).** A rule that must hold across two processes on one home is a unique index and an idempotent insert, never a set or lock in memory: one open chat offer per draft and channel (`remote_offers_open`; `Store::add_offer` returns whether this call took the claim, and only that call posts; a failed post drops the row so the next caller can try, and an offer past its expiry, made for another chat, or claimed but never posted for `CLAIM_GRACE_MINUTES` is retired first by `retire_stale_offers`); the one-time friction steps `new.enabled`, `new.first_run`, `setup.first_good_try` and `setup.first_good_run` (`friction_once`: one row per kind and entity, written by an awaited insert that reports whether it was the one); one telling per failing alert channel (`claim_channel_told`); one report per switch-back error (`note_autopilot_error`). Migration 42 keeps the earliest of any duplicates a home already holds. What stays in memory is only ordering, not "once": the per-draft chat-edit locks keep edits of one message in the order they were queued.

A draft moves out of `pending` exactly once (an atomic `UPDATE … WHERE status = 'pending'`), so it can never be acted on twice. When a run names the message an agent action replies to, `resolve.rs` reads that message's metadata itself (only the action's `verify` tool, the tool's raw answer) before Send is possible, and refuses a draft that points elsewhere; the delivery then has no tools to read mail and the approver pins the ids and recipients. An action's contract (`hangar_core::contract`) is checked when a run proposes a draft (a breaking draft is refused whatever the policy), when the owner decides (with any edits), in `carry_out` before anything runs, and by the approver on an agent action's outward call. An approved draft is carried out by its action: `manual` is marked sent, `command` runs a program with placeholders as single arguments, and `agent` is delivered by Claude Code (`deliver.rs`) with only the action's find tools and its one send or draft tool. Hangar judges the delivery from its transcript (exactly one call, no error). Tools that ask for approval on each call ask Hangar's approver (`approver.rs`, run by Claude Code as the MCP server `hangar approve-mcp` through `--permission-prompt-tool`), which approves only the approved text through the one tool, once. An agent Send first waits in `sending` for the action's undo window; Undo returns it to `pending` and Send now claims it at once (both atomic, so only one wins); the window's timer claims it only for its own `send_at` (`Store::claim_send`), so an Undo and a new approval are never cut short, a failed delivery that certainly sent nothing can go back to `pending` (`reopen_draft`), and a stop during the window returns it to `pending` at the next start (`restore_sending_drafts`). Everything is audited with the final text.

## The API

JSON under `/api`, plus `GET /api/events` (server-sent `{kind, id}` change notifications that the UI uses to refetch). The guard in `crates/server/src/guard.rs` keeps it local: only loopback `Host` headers are accepted (against DNS rebinding), every changing request must carry `X-Hangar: 1` (a custom header a cross-site page cannot send without a CORS preflight, which is never answered), and every response carries a content security policy (only the app's own scripts, no framing) with `X-Frame-Options: DENY`, `nosniff` and `no-referrer` (a refusal carries them too, #40 X3-F04); every `/api` response adds `Cache-Control: no-store` (#40 Z4-F08). The header is not a secret, so the API also needs a session (#10, `crates/engine/src/authority.rs`): `hangar open` writes a one-time code to `state/auth-code` (0600, 30 seconds) and opens `http://127.0.0.1:PORT/#auth=<code>` through a private redirect page in `state/open/` opened in the default browser, so the code is never in a process's arguments (#40 Z2-F02); the page trades it (`POST /api/session`, read, compared and removed under a lock so it works once, and a wrong guess spends nothing: #40 Z2-F05) for a random token, keeps it in its origin's `localStorage` and sends it as `X-Hangar-Token` (the live feed, which cannot send headers, as `?token=`). Only `sha256(token)` is stored, in `state/authority`; a session unused for 30 days ends. Every `/api` route needs one except `GET /api/meta` (only `{version}` without a session, the home path and settings with one; #40 Y4-F06) and `GET`/`POST /api/session`, and changing requests must also come from this server's own page (`Origin`, `Sec-Fetch-Site`). No cookie: a cookie would go to every local port. Runs never reach loopback anyway (see Confinement and Verify safety), and they cannot read `state/` or run `hangar open`; a program running as the owner outside any sandbox can, and the session does not claim otherwise.

The audit log is hash-chained (`crates/store/src/audit.rs`): each row stores SHA-256 over the previous hash and its own length-prefixed stored fields, written in the same transaction; rows from before the chain are chained once when the store opens. `GET /api/audit/verify` and the app's Health report (`Audit log`) recompute it. Whoever can write the database can rebuild the chain or cut its tail; it shows edits in the middle, nothing more.

| Area | Routes |
|---|---|
| App | `GET meta`, `GET overview`, `GET needs`, `GET today` (`?since=` keeps a page's starting point), `POST today/seen`, `GET events`, `GET/POST health`, `GET audit`, `POST reload`, `POST pause` |
| Automations | `GET automations`, `GET automations/{id}`, `POST automations/{id}/runs`, `POST …/health`, `POST …/pause`, `POST …/poll` |
| Library | `GET skills[/{id}]`, `GET guidelines[/{id}]` (`?automation=` for local ones), `GET knowledge[/{id}]`, `POST knowledge/{id}/refresh`, `GET connectors`, `GET actions` |
| Runs | `GET runs`, `GET runs/{id}`, `GET runs/{id}/transcript?from=`, `GET runs/{id}/prompt`, `POST runs/{id}/cancel`, `POST runs/{id}/retry`, `GET cases[/{id}]` |
| New automation from an example (#48) | `POST automations/describe/example` (then `describe/save`) |
| New automation by conversation (#86) | `GET/POST automations/talk`, `GET/DELETE automations/talk/{id}`, `POST automations/talk/{id}/reply`, `POST automations/talk/{id}/draft` (then `describe/save`) |
| Items | `GET/POST items`, `GET items/tags`, `POST items/capture`, `POST items/bulk`, `GET/PATCH/DELETE items/{id}`, `POST items/{id}/triage` |
| Profile | `GET/POST profile`, `PUT/DELETE profile/{key}` |
| Friction | `GET friction`, `DELETE friction`, `POST friction/events` (a tab's batch), `POST friction/export` (`format`), `PUT friction/setting` (`on`) |
| Suggestions | `GET suggestions` (`?status=`), `GET suggestions/{id}`, `POST suggestions/{id}/apply` (`dry_run`, `hash`), `POST suggestions/{id}/dismiss`, `POST suggestions/{id}/undo` |
| Drafts | `GET drafts`, `POST drafts/{id}/approve` (`mode: send | draft`), `POST drafts/{id}/undo`, `POST drafts/{id}/send-now`, `POST drafts/{id}/reopen`, `POST drafts/{id}/sent-by-hand`, `POST drafts/{id}/reject` |

## Tests

- `hangar-core`: unit tests per spec, the registry (loading, problems, links, fingerprints), closure, patches, the result contract.
- `hangar-store`: integration tests against an in-memory database.
- `hangar-engine`: unit tests (process, confinement, executors, prompts, health, schedules) and `tests/flows.rs`, the end-to-end flows with a scripted executor.
- `hangar-server`: `tests/api.rs`, the API through the router (guard, automations, runs and drafts, items, health, UI).
- `hangar`: the starter home loads cleanly and its script example runs end to end offline.
- UI: `scripts/ui-smoke.mjs` opens routes in headless Chrome in both themes and fails on any JS error; `scripts/ui-walk.mjs` drives the demo in headless Chrome through every view and state, in both themes, and fails on any JS error.
- End to end: `scripts/scenarios.mjs` runs ten scenarios against the release binary (CLI, definition checks, the server guard, the approver over stdio, runs and cancel, events and cases, draft policies, agent deliveries, a crash in the undo window, and a real delivery when `HANGAR_SCENARIO_MAIL` is set).
