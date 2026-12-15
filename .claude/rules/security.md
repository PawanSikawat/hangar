# Security model and known facts

> Reference file, read on demand. **Read when:** touching confinement, path or network grants, permissions, drafts and actions, the server guard, or anything an agent could use to reach outside its job.

## The model

- Agents run Claude Code with `--permission-mode dontAsk`, `--setting-sources project` (the owner's user-level allow-lists cannot widen a run) and explicit `allow`/`deny` rules from `confinement.rs`. Deny rules beat allow rules.
- Outward actions only happen through drafts and the per-action policy. A draft leaves `pending` exactly once (atomic update).
- The server accepts only loopback `Host` headers, and every non-GET needs `X-Hangar: 1`.

## Rules enforced at load time (definition problems block runs)

- A path grant that **contains** the Hangar home is refused: as a read grant it would deny runs their own workspace (`runs/<id>/workspace`), and as write it would let an agent change Hangar.
- A **write** grant inside the home is refused: an agent could rewrite its own definition and widen its own permissions. Read grants inside it are fine.

## Facts about Claude Code that the design depends on (checked 2026-12-15)

- Claude Code auto-allows its built-in read-only shell commands (`ls`, `find`, `whoami`, …) even under `dontAsk`. Reading is therefore wider than the grants say; writing, network and connector tools are not.
- `ToolSearch` works without an allow rule (deferred tools can be loaded).
- **There is no `Glob`, `Grep` or `WebFetch` tool in current headless builds.** Agents list and search with read-only shell commands. `network:` grants become `WebFetch(domain:…)` rules, which therefore allow nothing; and a `curl` tool grant (`Bash(curl *)`) reaches any host. How to enforce network access is an open decision with the owner (limit `curl` to the listed hosts and refuse bare `curl`/`wget` grants, or document it as unenforced). Do not claim network grants are enforced until it is settled.

Re-check these facts when Claude Code changes: run `claude -p` with `--output-format stream-json` and read the `tools` list in the `init` event.
