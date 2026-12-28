# AGENTS.md

Hangar is a local-first control plane for personal agentic automations: a Rust
workspace (`core`, `confine`, `store`, `engine`, `server`, `cli`) that runs automations
defined as plain files in a home folder (`~/Hangar`), confines what each agent
may touch, and turns runs into findings, action items and drafts that a person
approves. The UI is vanilla ES modules embedded in the binary.

These are the rules for any AI agent working on this repository (Claude Code, Codex, Antigravity or another), and for people. This file holds the **always-on rules**. Situational detail is in the on-demand
reference files below; read the matching one when its trigger applies.

## Reference files (`.agents/rules/`, read on demand)

| File | Read when… |
|---|---|
| `.agents/rules/architecture.md` | you need to know which crate or module holds something, how a run flows, or where a new kind of thing plugs in. |
| `.agents/rules/security.md` | touching confinement, path or network grants, permissions, drafts and actions, the server guard, or anything an agent could use to reach outside its job. |
| `.agents/rules/ui.md` | changing anything under `crates/server/ui/`, the mockups on the `designs` branch, or the UI walkthrough. |
| `.agents/rules/releasing.md` | cutting a release, changing CI, the release workflow, `install.sh`, or `hangar test`. |

`README.md` is for the public: what Hangar is, what it does, its components and the shortest start, linking to the rest. User docs live in `docs/` (`getting-started.md`, `using-the-app.md`, `definitions.md`, `principles.md`, `architecture.md`, `extending.md`, `design.md`, `releasing.md`); the docs site (`docs/site/`, published at https://hangar-ops.github.io/hangar/) is generated from those files at build time, so edit the Markdown in `docs/`, never `docs/site/src/content/docs/` (see `docs/site/README.md`); the website is in its own repository, hangar-ops/hangar-ops.github.io (https://hangar-ops.github.io/); building and testing is `CONTRIBUTING.md`. Where Hangar goes next, and why, is `docs/roadmap.md`: check it before starting a feature, and keep it current when one lands or a new idea is agreed.

## Primary goal: Hangar can be trusted blindly

An automation must never do anything its owner did not allow. Every decision ranks in this order:

1. **Nothing leaves without permission.** Outward actions go through drafts and the automation's per-action policy (`auto`, `approve`, `never`). A change that could let an agent act outward, widen its own grants, or reach Hangar itself is a bug of the worst class.
2. **Definitions are the source of truth.** They are the owner's hand-written files. Edits from the app change only the part edited, are written atomically, and are undone if the file would no longer load.
3. **Failures are loud and attributable.** A run that cannot do its job is `failed` or `blocked` with a reason and a required action item, never a silent success.
4. Then speed, polish and new features.

**Then effortless for the owner (2026-12-21).** Hangar must be as intuitive as possible, and every human-in-the-loop step as frictionless as possible: find rather than ask, recommend rather than question, and never ask twice. Friction is measured, not guessed (the friction log, #41), and that data never leaves the machine: no network path, no text, only counts, durations and ids.

When a choice trades the first three against convenience, the first three win. Do not hand the owner a safety-versus-convenience choice when a safe-by-construction option exists; take it and say so.

## All three AI tools, everywhere

Hangar supports Claude Code, Codex and Antigravity alike. Every feature uses the owner's default AI tool, whichever it is. A feature is limited to fewer tools only where a tool itself strictly cannot do it safely (connectors and limited tool grants can be confined only on Claude Code, `hangar_core::compat`), and then it says which limitation. Where a tool is weaker at something Hangar needs, close the gap in that tool's executor, verified for real, rather than leaving the tool out (owner, 2026-12-19).

## Security engineering rules

The 2026-12-16 review found that every serious hole was a guarantee assumed instead of checked (`docs/roadmap.md`). So:

1. **Verify, never assume, what an AI tool enforces.** Test it for real (a throwaway `claude -p`, `codex exec` or `agy -p` with the exact flags, started from a clean environment: one started inside another agent's session inherits its settings), record the dated fact in `.agents/rules/security.md`, and add a line to Verify safety that Hangar judges itself.
2. **Scope every rule.** No bare allow rule for a tool that takes a path, host or program; prefer a tool's own validation to a blanket rule that skips it.
3. **Outside text is data.** Anything from an agent, event, connector or file is validated at the engine boundary into a narrow form (an `http(s)` link, a plain name), escaped in the UI, fenced and labelled in prompts. Escaping is not validation. In code it is an `Outside<T>` (`hangar_core::outside`): out only through a validator (`WebUrl`, `ProgramName`, `HostName`, `ModelName`) or `prompt::outside`; a raw read is a function with `#[allow(clippy::disallowed_methods)]` and a reason.
4. **One gate per outward call**, checked against what the owner saw: text, recipients, count.
5. **Never run or load anything an agent can write** (a clone's git config, a workspace's `.claude/`, `.codex/` or `.agents/`, a shared temp folder).
6. **Decisions are compare-and-set.** Never read-modify-write a status.
7. **`crates/confine` is reviewed line by line.** It holds everything that confines a run (`hangar-confine`: grants, executors, processes, the approver, Hangar-run tools, Verify safety's probe) and depends on `hangar-core` only, never the store. A change there needs a probe line in Verify safety or a test for each guarantee it makes, and an independent high-effort code review before it is committed (`/code-review high` in Claude Code).
8. **"Once" is the database's, never a process's.** Every "exactly once" rule (one open offer per draft and channel, one one-time friction step per entity, one stop per autopilot) is a unique index plus an idempotent insert (`ON CONFLICT DO NOTHING`), and the code acts on whether its own insert took the row, never on an earlier read or an in-memory set or lock (#63): two processes on one home share no memory. A claim made before an outward post is released when the post fails. A notification is one row per alert and channel (#68, `hangar_store::delivery`): every path moves that row by compare-and-set, only its holder settles it, and a claim past its lease is finished by the sweep.

## Code quality standard

- Rust: no `unsafe`, no `unwrap`/`expect` outside tests, typed errors (`EngineError`, `StoreError`, `ApiError`), clippy clean with `-D warnings`. Small modules with a doc comment saying what they own.
- UI: markup only through `components.js` (`html\`…\``, which escapes); page CSS in `views.css` with tokens only; no new dependency or build step.
- Every behaviour has a test at the lowest layer that can show it (unit in the module, flows in `crates/engine/tests`, HTTP in `crates/server/tests`, the binary in `crates/cli/tests`). A changed assertion is a red flag: justify it or investigate the code.
- Tests never wait for time to pass, and never write a shell script as an AI tool (#66). The engine reads time only through its `Clock`: a test that needs an undo window, a deadline, a backoff or a timeout builds `Clock::manual()`, passes it with `EngineBuilder::clock` and advances it. A stand-in AI tool is a copy of `hangar-stand-in` (engine and server tests, `tests/common`) or `hangar fake-claude` / `fake-codex` / `fake-agy` (the binary's tests), so it behaves the same on macOS and Linux. A shell script is for a test of the shell feature itself (a command executor, an event source).
- Think through failure modes: an empty event source, a definition that fails to load, a run killed mid-way, two edits racing, a disk that is full.
- When you touch code that falls below this standard, fix it rather than flag it; call out anything large enough to need a conversation.

## Always complete a picked feature

A feature is done when its whole surface is: engine, API, UI (mockups first), docs (`docs/` and `hangar docs` text), the starter or demo home if it shows there, tests, and the walkthrough. No "known limitation" notes and no carving obvious edges into follow-ups. If scope is about to be cut, even by the owner, say what is being left out and why it matters before going on.

## UI changes: mockups first (hard rule)

Every UI design or change starts with mockups on the `designs` branch, before any code in `crates/server/ui/`, including small ones (a field, a filter, a dialog). Details and the checklist: `.agents/rules/ui.md`.

## Checks before a change is done

```sh
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo build --release && node scripts/ui-walk.mjs --out /tmp/walk     # any UI or flow change
node scripts/scenarios.mjs                                             # end to end: runs, events, drafts, delivery, guard, approver
cargo llvm-cov clean --workspace && cargo llvm-cov --workspace --lcov --output-path lcov.info && node scripts/patch-coverage.mjs --base origin/main --lcov lcov.info
```

**Coverage:** at least 95% of the Rust lines a change adds or edits (outside tests) must run in the tests; CI enforces it (`coverage` job). Cover a behaviour at the lowest layer that shows it; a line no test can reach is a design smell, not an exemption. Clean first: old test binaries left in the coverage folder report lines from earlier versions of a file as uncovered (comments included).

CI runs every job on every push (`.github/workflows/ci.yml`), on Linux (plus a macOS test job for the macOS-only branches and a build with the minimum Rust, 1.89), and is the gate: before pushing, run `cargo fmt --all`, clippy and the tests of what you changed; then watch CI to green and fix what fails. `sh scripts/ci-local.sh` runs every CI job locally (on macOS) when you want the full set before pushing.

## Commits and GitHub

- Never commit secrets or personal information; the `personal-info` hook reads its patterns from outside the repo. Sample data uses neutral names and paths.
- How this machine's owner commits and pushes (who commits, which account) is in `AGENTS.local.md`, which is not in the repo: read it when it exists. Without it, ask before committing or pushing.

## Self-learning

When the owner states something fundamental about how Hangar should work or how code here should be written, add it here at once (if always-on) or to the matching `.agents/rules/` file (if situational), so it never has to be said twice.

## Keeping docs in step

| When you change… | update… |
|---|---|
| a definition field or format | `docs/definitions.md` (it is also what `hangar docs` prints), the starter (`crates/cli/starter/`), the demo (`crates/cli/demo/`) if it shows there |
| a crate, module or extension point | `docs/architecture.md`, `docs/extending.md`, `.agents/rules/architecture.md` |
| the UI | the mockups on `designs`, `docs/design.md`, `docs/using-the-app.md`, the walkthrough, and the README's screenshots if they show it (`node scripts/readme-shots.mjs`) |
| a CLI command | `docs/getting-started.md` (and the README's Get started if one of its four commands), and `skills/` if a skill relies on it |
| the release process or CI | `docs/releasing.md`, `.agents/rules/releasing.md` |
| a docs heading or file name that other docs link to | the links to it (`npm test` in `docs/site` fails on a broken cross-reference or `#anchor`) |
| what a tool or the sandbox enforces | `.agents/rules/security.md` (dated fact), Verify safety's probe (`crates/confine/src/probe.rs`), `docs/definitions.md` |
| a roadmap item (started, landed, dropped) | `docs/roadmap.md` |
