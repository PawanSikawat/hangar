# Security model and known facts

> Reference file, read on demand. **Read when:** touching confinement, path or network grants, permissions, drafts and actions, the server guard, or anything an agent could use to reach outside its job.

## The model

- `confinement.rs` turns capabilities into a tool-neutral `Grants` plan; each executor (`executor/claude.rs`, `codex.rs`, `antigravity.rs`) turns it into its tool's controls. Claude Code: `--permission-mode dontAsk`, `--setting-sources project`, allow/deny rules, and the OS sandbox (`sandbox.enabled`, no unsandboxed fallback, `network.allowedDomains`). Codex: `workspace-write` sandbox with `/tmp` excluded, the network proxy's domain list, `--ignore-user-config --ignore-rules`. Antigravity: `read_file`/`write_file`/`read_url` rules in `--settings`, never `command(…)`.
- Codex and Antigravity cannot limit programs, so connectors and limited tool grants are Claude-only (`hangar_core::compat`); a run is refused rather than run with less confinement.
- The program allowlist is only as strong as its weakest entry: an interpreter, a shell, `awk`, `xargs` or `env` can start anything. Baseline programs must never include one; an automation that grants one gets a health warning (`health::INTERPRETERS`), and its real limits are the sandbox's write folders and hosts.
- One-click grants (`add_grant`) only ever add one program or one host, only after the owner saw the exact change, and are audited. Nothing an agent says can trigger one; the run page only suggests it.
- Knowledge sources are read-only unless the same automation grants the folder `write` in `paths` (the explicit grant wins; `confinement::Grants::add_dir`).
- An AI tool runs only after its installed version passed "Verify safety" (`agents.rs`): Hangar judges the probe's files itself, never the tool's answer.
- Outward actions only happen through drafts and the per-action policy. A draft leaves `pending` exactly once (atomic update).
- `agent` actions (`deliver.rs`): the delivering Claude Code run gets only the action's find tools plus one outward tool (send or draft), no programs, folders or network. Success is judged from the transcript (exactly one call, no error), never the agent's answer. Send waits in `sending` for `undo_secs`; the window ends with an atomic `sending → approved`, so Undo and the send can never both win. A stop during the window never sends: startup puts the draft back to `pending`. Send now and the timer both claim `sending → approved` atomically. Back to Inbox (`reopen_draft`) only for `nothing_sent` failures; a tool called more than once never goes back.
- Claude's Gmail connector rewrites every link it sends (`reply` and `send_message`, plain and HTML parts, with or without `https://`) into `https://www.google.com/url?q=…` (checked 2026-12-16). In HTML (`htmlBody`) the link text stays as written and only the href is redirected, so agent actions can send `html:` (Hangar's own rendering, `approver::render_html`; the approver allows that field only with exactly it). `verify` read-back compares what readers see (`deliver::compare`).
- The approver (`approver.rs`, run as `hangar approve-mcp`) answers a delivery's permission prompts: it approves the find tools, and the one tool only once, only with the approved body as a field unchanged, and never with a content field added (`htmlBody`, `attachments`, …). Its log is the record of "once": an approval it cannot write is refused. Runs never get it (`approver: None`).
- A connector's `read` level must not be able to write. Generic clients that take the method as a flag (`gh api`, `curl`) never are read-only: `Bash(gh api -X GET *)` matches `gh api -X GET … -X POST`. Health warns on them (`health::METHOD_CLIENTS`).
- The server accepts only loopback `Host` headers, and every non-GET needs `X-Hangar: 1`.

## Rules enforced at load time (definition problems block runs)

- A path grant that **contains** the Hangar home is refused: as a read grant it would deny runs their own workspace (`runs/<id>/workspace`), and as write it would let an agent change Hangar.
- A **write** grant inside the home is refused: an agent could rewrite its own definition and widen its own permissions. Read grants inside it are fine.

## Facts about the AI tools that the design depends on (checked 2026-12-15)

- Claude Code auto-allows its built-in read-only shell commands (`ls`, `find`, `whoami`, …) even under `dontAsk`. Reading is therefore wider than the grants say; writing, network and connector tools are not.
- `ToolSearch` works without an allow rule (deferred tools can be loaded).
- **There is no `Glob`, `Grep` or `WebFetch` tool in current headless builds.** Agents list and search with read-only shell commands.
- Claude Code's sandbox (`sandbox.enabled: true`, `allowUnsandboxedCommands: false`) confines every shell command: writes only to the working directory and `--add-dir` folders minus `Edit`/`Write` deny rules (a script's `touch` into a read-only grant fails), and network only to `sandbox.network.allowedDomains` (`["*"]` for `network: any`, `[]` for none). It also allows writes to its own temp folder (`/tmp/claude-<uid>`), so a home under a temp folder fails Verify safety.
- Codex: `/tmp` and `$TMPDIR` are writable unless `exclude_slash_tmp` / `exclude_tmpdir_env_var`; the network proxy stops the whole command when an unlisted host is contacted; `--output-schema` needs a strict schema (every property required, optional ones nullable).
- Antigravity: `command(…)` allow rules run outside the sandbox and user settings are always merged (no flag ignores them); unapproved actions are soft-denied in headless mode (exit 0). Not yet verified on this machine (quota); it is blocked until Verify safety passes anyway.

- Claude account connectors (`mcp__claude_ai_…`) have a per-tool setting in Claude → Settings → Connectors (allow, Needs approval, blocked) that overrides allow rules: on Needs approval, Claude Code under `dontAsk` refuses the call even with an exact rule (checked 2026-12-16, 2.1.332; Gmail `reply` and `send_message` default to it). With `--permission-mode default --permission-prompts host --permission-prompt-tool <mcp tool>` the prompt goes to that tool instead (checked the same day). Deliveries use this with Hangar's approver; nothing else does.

Re-check these facts when a tool changes: `hangar verify <tool>` re-runs the safety check, and for Claude Code read the `tools` list in the `init` event of `claude -p --output-format stream-json`.
