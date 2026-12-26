//! Claude Code, headless (`claude -p`), confined to the run's grants.
//!
//! - The prompt goes on stdin; guidelines and context go in the appended system prompt.
//! - `--settings` carries permission rules and the sandbox built from the
//!   [`Grants`], and `--setting-sources project` keeps the user's own
//!   allow-lists from widening them.
//! - `--permission-mode dontAsk` denies anything not pre-approved.
//! - The OS sandbox (`sandbox.enabled`, `sandbox.failIfUnavailable`, no unsandboxed fallback) confines every
//!   shell command: writes only to the workspace and write grants (read-only
//!   grants are denied by the `Edit`/`Write` deny rules, which the sandbox also
//!   applies), and network only to `sandbox.network.allowedDomains`.
//! - `--json-schema` makes the final answer structured; it arrives as
//!   `structured_output` on the stream's `result` event.

use std::path::Path;

use async_trait::async_trait;
use hangar_core::spec::automation::ExecutorSpec;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{ExecError, ExecOutput, ExecRequest, Executor, LineSink};
use crate::confinement::{Grants, Network};
use crate::process;

/// Claude Code tools every run may use: reading, searching, planning, skills.
/// Editing and writing files is allowed only inside the run's own folders
/// (`Edit(…)` rules, which cover every file-writing tool): a bare `Edit` or
/// `Write` rule would let the agent write anywhere, its own definition
/// included, because those tools run outside the sandbox (checked 2026-12-16).
pub const ALWAYS_ALLOWED: &[&str] = &["Read", "Glob", "Grep", "TodoWrite", "Skill"];

/// The tools of [`ALWAYS_ALLOWED`] that read files. Under `reads: granted` (#69) none is allowed bare: each
/// is allowed only for the folders the run may read (`Read(//path/**)`, which Claude Code applies to `Glob`
/// and `Grep` as well), and anything else is refused by `dontAsk`.
pub const READING_TOOLS: &[&str] = &["Read", "Glob", "Grep"];

/// The folder Claude Code keeps its temporary files in, inside the run's workspace, under `reads: granted`:
/// its default, `/tmp/claude-<uid>`, is the owner's own sessions' scratch space, which a run must not read,
/// and a sandbox that denies `/` cannot write its output file there (checked 2026-12-24, 2.1.332: every
/// command failed with `stdout: Operation not permitted`). Set with `CLAUDE_CODE_TMPDIR`.
pub const TMP_ENV: &str = "CLAUDE_CODE_TMPDIR";

/// Where [`TMP_ENV`] points for a run in `workdir`.
pub fn tmp_dir(workdir: &Path) -> std::path::PathBuf {
    workdir.join(".tmp").join("claude")
}

/// Make [`tmp_dir`] and return it. This runs in Hangar's own process, outside any sandbox, in a folder a run
/// from an earlier attempt could have written to (a re-run's workspace is a copy), so it never follows a link
/// (C3), and never by name twice (CF5): the workspace is opened, `.tmp` and `.tmp/claude` are each opened with
/// no-follow from the handle above and made 0700 through their own handle, so a link swapped in at any moment
/// cannot redirect the `mkdir` or the `chmod`. A link or a file in either place refuses the run.
pub fn prepare_tmp_dir(workdir: &Path) -> Result<std::path::PathBuf, String> {
    use crate::tree::Dir;
    use std::ffi::OsStr;
    let refuse = |what: &Path, e: std::io::Error| {
        let kind = match std::fs::symlink_metadata(what) {
            Ok(m) if m.file_type().is_symlink() => "is a link, so Hangar will not make Claude Code's temp folder through it".to_string(),
            Ok(m) if !m.is_dir() => "is not a folder".to_string(),
            _ => format!("cannot be made: {e}"),
        };
        format!("{} {kind}", what.display())
    };
    let tmp = tmp_dir(workdir);
    let dot = workdir.join(".tmp");
    let root = Dir::open_root(workdir).map_err(|e| format!("cannot open {}: {e}", workdir.display()))?;
    let dot_dir = root.sub_private(OsStr::new(".tmp")).map_err(|e| refuse(&dot, e))?;
    dot_dir.sub_private(OsStr::new("claude")).map_err(|e| refuse(&tmp, e))?;
    Ok(tmp)
}

/// Programs Claude Code allows by itself in their read-only forms, refusing the
/// flags that start other programs (`find -exec`, `rg --pre`,
/// `sort --compress-program`). An explicit `Bash(rg *)` rule would skip that
/// check, so Hangar never writes a blanket rule for them (checked 2026-12-16).
pub const CLAUDE_CHECKS_ITSELF: &[&str] = &["find", "rg", "sort"];

#[derive(Debug, Clone, Copy, Default)]
pub struct ClaudeExecutor;

/// A shell program's permission rules (`Bash(gpg)`, `Bash(gpg *)`, or one per
/// allowed subcommand prefix).
fn bash_rules(name: &str, allow: &[String]) -> Vec<String> {
    if allow.is_empty() {
        if CLAUDE_CHECKS_ITSELF.contains(&name) {
            return vec![];
        }
        vec![format!("Bash({name})"), format!("Bash({name} *)")]
    } else {
        allow.iter().map(|sub| format!("Bash({name} {sub} *)")).collect()
    }
}

/// An absolute-path permission pattern (`//abs/path/**`), on the real path so
/// it matches what Claude Code resolves (`/tmp` is `/private/tmp` on macOS).
fn path_pattern(path: &Path) -> String {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    format!("/{}/**", real.display())
}

/// The `--settings` JSON: permission rules and the sandbox. `workdir` is the
/// run's own folder, the only place (with write grants) it may write files.
pub fn settings_json(g: &Grants, workdir: &Path) -> Value {
    let mut allow: std::collections::BTreeSet<String> =
        ALWAYS_ALLOWED.iter().filter(|t| g.reads.is_none() || !READING_TOOLS.contains(t)).map(|t| (*t).to_string()).collect();
    allow.insert(format!("Edit({})", path_pattern(workdir)));
    for p in g.writable() {
        allow.insert(format!("Edit({})", path_pattern(p)));
    }
    for p in &g.programs {
        allow.extend(bash_rules(&p.name, &p.allow));
    }
    allow.extend(g.connector_tools.iter().cloned());
    // Hangar-run tools: each allowed by its exact name, never a wildcard.
    for ts in g.servers() {
        allow.extend(ts.tools.iter().map(|t| format!("mcp__{}__{t}", ts.server)));
    }
    let domains: Vec<String> = match &g.network {
        Network::Any => vec!["*".into()],
        Network::Hosts(h) => h.iter().cloned().collect(),
    };
    for d in &domains {
        allow.insert(format!("WebFetch(domain:{d})"));
    }
    // Deny wins over allow, and the sandbox applies `Edit` denials to shell
    // commands too. `.claude/` in the workspace would let the agent plant a
    // skill or settings that a later run (a re-run reads this workspace) loads.
    // The same for any AI tool's config, in the workspace and every write
    // grant (#37): a planted MCP config must not stand in for Hangar's
    // servers, and the owner's own next session there would load it.
    let mut deny = std::collections::BTreeSet::new();
    for dir in std::iter::once(workdir).chain(g.writable().map(std::path::PathBuf::as_path)) {
        // At any depth (`**/`), and in any spelling: Claude Code matches
        // case-insensitively on macOS (checked 2026-12-19, #37).
        for (name, folder) in crate::confinement::TOOL_CONFIG {
            let base = path_pattern(dir);
            let base = base.trim_end_matches("/**");
            deny.insert(if *folder { format!("Edit({base}/**/{name}/**)") } else { format!("Edit({base}/**/{name})") });
            // The Linux sandbox ignores a glob write denial (checked 2026-12-25, Claude Code 2.1.352: a shell wrote
            // `.codex`, `.agents` and `.gemini` through them), but honours an exact path, also one that does not exist
            // yet: so each name at the top of the folder is denied exactly as well (#88 T13-F010).
            deny.insert(format!("Edit({base}/{name})"));
        }
    }
    // Every config entry found below the top before the run (`executor::scan_git`), by its exact path as well: a sandbox
    // that ignores the glob above still honours it, so on Linux a name made later is the Verify line's and the
    // end-of-run check's (#88 review, claude-1). A folder is denied whole.
    for p in &g.tool_config {
        if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
            let own = format!("/{}", std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf()).join(name).display());
            deny.insert(format!("Edit({own})"));
            deny.insert(format!("Edit({own}/**)"));
        }
    }
    // A repository's hooks, at any depth in the same folders: a run may not plant one in a repository it made itself
    // either (#88 T01-F002). `Edit` denials reach the sandboxed shell as well; `.git/config` is not listed (git reads
    // it, and the end of the run sets a planted line aside: `gitguard::settle_new`).
    for dir in std::iter::once(workdir).chain(g.writable().map(std::path::PathBuf::as_path)) {
        let base = path_pattern(dir);
        deny.insert(format!("Edit({}/**/.git/hooks/**)", base.trim_end_matches("/**")));
    }
    // Each git folder found before the run is read-only by its exact path, as on the other tools: a repository below
    // the top of a writable folder took a hook and a config line otherwise (#88 T01-F002). A `.git` that is a file
    // takes the first rule, a folder both.
    // By its own name too, not only where a link there leads: a `.git` that is a link is canonicalised to its target
    // by `path_pattern`, which would leave the entry itself unlisted (#88 review, cr-3). Names with pattern characters
    // never get here: the run is refused first (`executor::scan_git`).
    for p in &g.git {
        let folder = path_pattern(p);
        deny.insert(format!("Edit({})", folder.trim_end_matches("/**")));
        deny.insert(format!("Edit({folder})"));
        if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
            let own = format!("/{}", std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf()).join(name).display());
            deny.insert(format!("Edit({own})"));
            deny.insert(format!("Edit({own}/**)"));
        }
    }
    for p in g.read_only() {
        deny.insert(format!("Edit({})", path_pattern(p)));
    }
    // What it may never read. The sandbox applies `Read` denials to every
    // command at OS level, patterns included (checked 2026-12-16).
    for d in &g.deny_read {
        match d {
            crate::confinement::DenyRead::Path(p) => {
                let real = hangar_core::paths::real(p);
                deny.insert(format!("Read(/{})", real.display()));
                deny.insert(format!("Read(/{}/**)", real.display()));
            }
            crate::confinement::DenyRead::Pattern(p) => {
                deny.insert(format!("Read(/{p})"));
                // The Linux sandbox expands a glob denial once, when it starts, so a record made after that stays
                // readable (checked 2026-12-25): the fixed part (`<home>/runs`) is denied as a whole too, as on
                // Antigravity, and a run never needs it (#88 T13-F010).
                let prefix = super::antigravity::pattern_prefix(p);
                if prefix.components().count() > 2 {
                    deny.insert(format!("Read(/{})", prefix.display()));
                    deny.insert(format!("Read(/{}/**)", prefix.display()));
                }
            }
        }
    }
    // The keychain is reachable inside Claude Code's sandbox (it always
    // allows `com.apple.SecurityServer`), so the commands that read
    // credentials from it, or from a tool's store, are refused by name.
    if !g.deny_read.is_empty() {
        for c in hangar_core::secrets::CREDENTIAL_COMMANDS {
            deny.insert(format!("Bash({c})"));
            deny.insert(format!("Bash({c} *)"));
        }
    }
    let mut settings = json!({
        "permissions": { "allow": allow, "deny": deny },
        "sandbox": {
            "enabled": true,
            // A sandbox that cannot start (Linux without bubblewrap or socat, or with user namespaces blocked) ends the
            // run; the default is to run every shell command unconfined (checked 2026-12-25, 2.1.352; #88 T13-F003).
            "failIfUnavailable": true,
            "autoAllowBashIfSandboxed": false,
            "allowUnsandboxedCommands": false,
            "network": { "allowedDomains": domains },
        },
    });
    if let Some(plan) = &g.reads {
        granted_reads(&mut settings, plan, g, workdir);
    }
    settings
}

/// `reads: granted` (#69): the file tools may read only the folders the run is given, and the sandbox denies
/// `/` for every command and allows those folders back, with the system paths a program needs and the links
/// through which they are reached. Hangar's own `Read` denials still win over an allow (checked 2026-12-24:
/// a denied folder inside an allowed grant stayed unreadable to the shell and to the `Read` tool).
fn granted_reads(settings: &mut Value, plan: &crate::reads::ReadPlan, g: &Grants, workdir: &Path) {
    let granted = plan.granted(workdir, g.dirs.iter().map(|(p, _)| p.clone()));
    let mut rules: Vec<String> =
        settings["permissions"]["allow"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
    for p in &granted {
        rules.push(format!("Read(/{})", p.display()));
        rules.push(format!("Read(/{}/**)", p.display()));
    }
    rules.sort();
    settings["permissions"]["allow"] = json!(rules);
    let readable: Vec<String> = granted.iter().chain(&plan.system).chain(&plan.links()).map(|p| p.display().to_string()).collect();
    settings["sandbox"]["filesystem"] = json!({ "denyRead": ["/"], "allowRead": readable });
}

/// The file the system prompt is read from, in the run's records: the same
/// name Hangar's run directory keeps it under, which every other run is
/// denied (`runs/*/system-prompt.md`). Never an argument: another run's shell
/// may read every process's command line (#40 CONF-F05).
pub const SYSTEM_PROMPT_FILE: &str = "system-prompt.md";

/// The arguments for `claude`. Pure, so the confinement can be tested.
pub fn build_args(req: &ExecRequest, system_file: &Path) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
        "--permission-mode",
        "dontAsk",
        "--setting-sources",
        "project",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    // A delivery: whatever would ask for approval asks Hangar, which approves
    // only the approved message (`crate::approver`); everything else is denied
    // as under `dontAsk`.
    let mut servers = serde_json::Map::new();
    if let Some(ap) = &req.approver {
        if let Some(mode) = a.iter_mut().find(|x| x.as_str() == "dontAsk") {
            *mode = "default".into();
        }
        servers.insert(
            crate::approver::SERVER.into(),
            json!({ "command": ap.program.display().to_string(), "args": ["approve-mcp", ap.expect.display().to_string(), ap.log.display().to_string()] }),
        );
        a.extend(["--permission-prompts".into(), "host".into(), "--permission-prompt-tool".into(), crate::approver::PROMPT_TOOL.into()]);
    }
    // Hangar-run tools: Claude Code starts the server outside its sandbox.
    for ts in req.grants.servers().filter(|_| !req.no_tools) {
        servers.insert(
            ts.server.clone(),
            json!({ "command": ts.program.display().to_string(), "args": [ts.command, ts.spec.display().to_string()] }),
        );
    }
    if !servers.is_empty() {
        a.extend(["--mcp-config".into(), json!({ "mcpServers": servers }).to_string()]);
    }
    a.push("--append-system-prompt-file".into());
    a.push(system_file.display().to_string());
    a.push("--json-schema".into());
    a.push(req.schema.to_string());
    if req.no_tools {
        a.push("--tools".into());
        a.push(String::new());
    } else {
        a.push("--settings".into());
        a.push(settings_json(&req.grants, &req.workdir).to_string());
        for (d, _) in &req.grants.dirs {
            a.push("--add-dir".into());
            a.push(d.display().to_string());
        }
    }
    if let ExecutorSpec::Claude { model, effort, max_budget_usd } = &req.spec {
        if let Some(m) = model {
            a.extend(["--model".into(), m.clone()]);
        }
        if let Some(e) = effort {
            a.extend(["--effort".into(), e.clone()]);
        }
        if let Some(b) = max_budget_usd {
            a.extend(["--max-budget-usd".into(), b.to_string()]);
        }
    }
    a
}

/// Whether an error result says its cause passes on its own, from the result's own structured
/// fields only (checked 2026-12-23 against Claude Code 2.1.332 with a local server answering 429,
/// 529 and a closed port): `api_error_status` (the HTTP status), `api_error_type` (the body's
/// `error.type`) and `api_error` (the tool's typed kind, `connection_failed` with no status for
/// a refused connection). Never the result's text.
fn passing_cause(r: &Value) -> Option<hangar_core::model::Passing> {
    use hangar_core::model::Passing;
    let status = r.get("api_error_status").and_then(Value::as_u64);
    let text = |k: &str| r.get(k).and_then(Value::as_str);
    match (status, text("api_error"), text("api_error_type")) {
        (Some(429), ..) | (_, Some("rate_limit"), _) | (_, _, Some("rate_limit_error")) => Some(Passing::RateLimited),
        (Some(500 | 502 | 503 | 504 | 529), ..) | (_, Some("overloaded" | "server_error"), _) | (_, _, Some("overloaded_error")) => {
            Some(Passing::Unavailable)
        }
        (_, Some("connection_failed"), _) => Some(Passing::Network),
        _ => None,
    }
}

/// What the stream told us, accumulated line by line.
#[derive(Debug, Default)]
struct StreamState {
    result: Option<Value>,
    /// The stream said Claude Code refused to start because the OS sandbox is unavailable.
    sandbox_unavailable: bool,
}

impl StreamState {
    fn observe(&mut self, line: &str) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        if v.get("startup_failure_reason").and_then(Value::as_str) == Some("sandbox_required_unavailable") {
            self.sandbox_unavailable = true;
        }
        if v.get("type").and_then(Value::as_str) == Some("result") {
            self.result = Some(v);
        }
    }

    fn finish(self, out: &process::Output) -> Result<ExecOutput, ExecError> {
        let Some(r) = self.result else {
            if self.sandbox_unavailable {
                return Err(ExecError::Failed(
                    "Claude Code's OS sandbox did not start, so nothing ran (on Linux and WSL it needs bubblewrap and socat, \
                     and user namespaces allowed)"
                        .into(),
                ));
            }
            return Err(ExecError::Failed(format!("Claude ended without a result ({})", out.summary())));
        };
        let text = r.get("result").and_then(Value::as_str).unwrap_or_default().to_string();
        let cost_usd = r.get("total_cost_usd").and_then(Value::as_f64);
        let tokens = r.get("usage").and_then(|u| {
            let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
            let total = n("input_tokens") + n("output_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens");
            (total > 0).then_some(total)
        });
        let denials = r
            .get("permission_denials")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|d| d.get("tool_name").and_then(Value::as_str).map(String::from)).collect())
            .unwrap_or_default();
        if r.get("is_error").and_then(Value::as_bool).unwrap_or(false) {
            let subtype = r.get("subtype").and_then(Value::as_str).unwrap_or("error");
            let turns = r.get("num_turns").and_then(Value::as_u64).map(|n| format!(" after {n} turns")).unwrap_or_default();
            let detail = if text.is_empty() || text == "done" { String::new() } else { format!(" ({text})") };
            let message = format!("Claude stopped{turns}: {}{detail}", stop_reason(subtype));
            // The kind comes from the result's own field, never from text.
            if subtype == "error_max_budget_usd" {
                return Err(ExecError::BudgetStopped { message, cap_usd: None, cap_from: None });
            }
            if let Some(cause) = passing_cause(&r) {
                return Err(ExecError::Temporary { message, cause });
            }
            return Err(ExecError::Failed(message));
        }
        let structured = r.get("structured_output").filter(|v| !v.is_null()).cloned();
        Ok(ExecOutput { structured, text, cost_usd, tokens, denials })
    }
}

#[async_trait]
impl Executor for ClaudeExecutor {
    fn needs_verification(&self) -> bool {
        true
    }

    async fn execute(&self, req: ExecRequest, cancel: CancellationToken, mut on_line: LineSink) -> Result<ExecOutput, ExecError> {
        let program = Path::new(&req.binary);
        let program =
            process::locate(program).ok_or_else(|| ExecError::Spawn(format!("`{}` was not found; install Claude Code", req.binary)))?;
        // Its Write and Edit replace a hard-linked file, but its sandboxed shell
        // (any granted program, `echo > link`) writes through one in place
        // (checked 2026-12-20, #40 Z3-F03): with a shell, look first.
        if !req.grants.programs.is_empty() {
            super::refuse_linked_out(&req, "Claude Code", &cancel).await?;
        }
        let mut req = req;
        for note in super::prepare_git(&mut req, &cancel).await? {
            on_line(&super::transcript::note(&note).to_string());
        }
        let system_file = req.run_dir.join(SYSTEM_PROMPT_FILE);
        std::fs::create_dir_all(&req.run_dir)
            .and_then(|()| crate::tools::write_private(&system_file, req.system_prompt.as_bytes()))
            .map_err(|e| ExecError::Spawn(format!("cannot write {SYSTEM_PROMPT_FILE}: {e}")))?;
        let args = build_args(&req, &system_file);
        let spec = process::Spec {
            program,
            args,
            cwd: Some(req.workdir.clone()),
            clear_env: Some(req.grants.env.for_tool(hangar_core::enums::Agent::Claude)),
            env: {
                let mut env = req.env.clone();
                // Hooks are denied below `.git`, so `git init` and `git clone` get a template without samples.
                crate::gitguard::no_templates(&mut env, req.no_tools);
                if let Some(plan) = req.grants.reads.as_ref().filter(|_| !req.no_tools) {
                    plan.validate(&req.workdir, req.grants.dirs.iter().map(|(p, _)| p.clone())).map_err(ExecError::Spawn)?;
                    let tmp = prepare_tmp_dir(&req.workdir)
                        .map_err(|e| ExecError::Spawn(format!("cannot prepare the run's Claude Code temp folder: {e}")))?;
                    env.insert(TMP_ENV.into(), tmp.display().to_string());
                }
                env
            },
            stdin: Some(req.prompt.clone()),
            timeout: req.timeout,
        };
        super::check_spec_size("Claude Code", &spec)?;
        let mut state = StreamState::default();
        let out = process::run_streaming(spec, Some(&cancel), |line| {
            state.observe(line);
            on_line(line);
        })
        .await
        .map_err(|e| ExecError::Spawn(e.to_string()))?;
        if out.timed_out {
            return Err(ExecError::TimedOut);
        }
        if out.cancelled {
            return Err(ExecError::Cancelled);
        }
        state.finish(&out)
    }
}

/// Why Claude Code ended a run with an error, from the result's `subtype`.
fn stop_reason(subtype: &str) -> String {
    match subtype {
        "error_max_budget_usd" => "it reached its budget (max_budget_usd)".into(),
        "error_max_turns" => "it reached its turn limit".into(),
        "error_during_execution" => "an error during execution".into(),
        other => other.replace('_', " "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confinement::Program;
    use hangar_core::enums::PathAccess;
    use std::time::Duration;

    fn req() -> ExecRequest {
        let mut g = Grants::default();
        g.programs.push(Program { name: "gpg".into(), allow: vec![] });
        g.dirs.push(("/work".into(), PathAccess::Write));
        ExecRequest {
            run_id: "r".into(),
            workdir: "/tmp".into(),
            run_dir: "/tmp".into(),
            prompt: "p".into(),
            system_prompt: "sys".into(),
            grants: g,
            schema: serde_json::json!({"type": "object"}),
            timeout: Duration::from_secs(1),
            spec: ExecutorSpec::Claude { model: Some("sonnet".into()), effort: None, max_budget_usd: Some(2.5) },
            binary: "claude".into(),
            env: Default::default(),
            no_tools: false,
            approver: None,
        }
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(String::as_str)
    }

    #[test]
    fn the_system_prompt_is_a_file_never_an_argument() {
        let a = build_args(&req(), Path::new("/runs/r/system-prompt.md"));
        assert_eq!(after(&a, "--append-system-prompt-file"), Some("/runs/r/system-prompt.md"));
        assert!(!a.contains(&"--append-system-prompt".to_string()));
        assert!(!a.iter().any(|x| x == "sys"), "the text is not in the arguments");
    }

    #[test]
    fn args_carry_confinement_and_options() {
        let a = build_args(&req(), Path::new("/runs/r/system-prompt.md"));
        assert_eq!(after(&a, "--permission-mode"), Some("dontAsk"));
        assert_eq!(after(&a, "--setting-sources"), Some("project"));
        assert_eq!(after(&a, "--add-dir"), Some("/work"));
        assert_eq!(after(&a, "--model"), Some("sonnet"));
        assert_eq!(after(&a, "--max-budget-usd"), Some("2.5"));
        assert!(after(&a, "--settings").is_some_and(|s| s.contains("\"Bash(gpg *)\"")));
        assert!(!a.contains(&"--tools".to_string()));
    }

    #[test]
    fn grants_become_rules_and_a_sandbox() {
        let mut g = Grants::default();
        g.programs.push(Program { name: "gh".into(), allow: vec!["pr view".into()] });
        g.dirs.push(("/ref".into(), PathAccess::Read));
        g.dirs.push(("/work".into(), PathAccess::Write));
        g.connector_tools.insert("mcp__gmail__search".into());
        g.network = Network::Hosts(["pypi.org".to_string()].into());
        g.programs.push(Program { name: "rg".into(), allow: vec![] });
        g.programs.push(Program { name: "gpg".into(), allow: vec![] });
        let s = settings_json(&g, Path::new("/runs/r1/workspace"));
        let allow: Vec<&str> = s["permissions"]["allow"].as_array().expect("allow").iter().filter_map(Value::as_str).collect();
        for rule in [
            "Read",
            "Edit(//runs/r1/workspace/**)",
            "Edit(//work/**)",
            "Bash(gh pr view *)",
            "Bash(gpg *)",
            "mcp__gmail__search",
            "WebFetch(domain:pypi.org)",
        ] {
            assert!(allow.contains(&rule), "missing {rule}: {allow:?}");
        }
        assert!(!allow.contains(&"Bash(gh *)"), "gh is limited to its subcommands");
        for unscoped in ["Edit", "Write", "Bash(rg *)", "Bash(rg)"] {
            assert!(!allow.contains(&unscoped), "{unscoped} would reach past the run's folders: {allow:?}");
        }
        let deny: Vec<String> = serde_json::from_value(s["permissions"]["deny"].clone()).expect("list");
        assert!(deny.contains(&"Edit(//ref/**)".to_string()), "{deny:?}");
        for dir in ["//runs/r1/workspace", "//work"] {
            for rule in [
                format!("Edit({dir}/**/.claude/**)"),
                format!("Edit({dir}/**/.agents/**)"),
                format!("Edit({dir}/**/.codex/**)"),
                format!("Edit({dir}/**/.mcp.json)"),
            ] {
                assert!(deny.contains(&rule), "a planted skill, hook or MCP config is refused at any depth: {rule} in {deny:?}");
            }
        }
        for dir in ["//runs/r1/workspace", "//work"] {
            let hooks = format!("Edit({dir}/**/.git/hooks/**)");
            assert!(deny.contains(&hooks), "a hook in a repository the run makes is refused at any depth: {hooks} in {deny:?}");
        }
        // Beside each glob, the exact path: the Linux sandbox ignores a glob write denial (#88 T13-F010).
        for dir in ["//runs/r1/workspace", "//work"] {
            for (name, _) in crate::confinement::TOOL_CONFIG {
                let exact = format!("Edit({dir}/{name})");
                assert!(deny.contains(&exact), "{exact} in {deny:?}");
            }
        }
        assert_eq!(deny.len(), 1 + 2 + 4 * crate::confinement::TOOL_CONFIG.len(), "{deny:?}");
        // An instruction file is denied for editing only: no rule stops a run reading one (#88 mcr-5).
        for rule in &deny {
            let names_one = crate::confinement::INSTRUCTION_FILES.iter().any(|n| rule.contains(n));
            assert!(!names_one || rule.starts_with("Edit("), "{rule}");
        }
        g.deny_read = vec![
            crate::confinement::DenyRead::Path("/h/.ssh".into()),
            crate::confinement::DenyRead::Pattern("/home/runs/*/workspace/**".into()),
        ];
        let deny: Vec<String> =
            serde_json::from_value(settings_json(&g, Path::new("/runs/r1/workspace"))["permissions"]["deny"].clone()).expect("list");
        for rule in [
            "Read(//h/.ssh)",
            "Read(//h/.ssh/**)",
            "Read(//home/runs/*/workspace/**)",
            "Read(//home/runs)",
            "Read(//home/runs/**)",
            "Bash(security *)",
            "Bash(git credential *)",
            "Bash(gh auth token)",
        ] {
            assert!(deny.contains(&rule.to_string()), "missing {rule}: {deny:?}");
        }
        assert_eq!(s["sandbox"]["enabled"], true);
        assert_eq!(s["sandbox"]["failIfUnavailable"], true, "a sandbox that did not start is a failed run, not an unconfined one");
        assert_eq!(s["sandbox"]["allowUnsandboxedCommands"], false);
        assert_eq!(s["sandbox"]["autoAllowBashIfSandboxed"], false);
        assert_eq!(s["sandbox"]["network"]["allowedDomains"], json!(["pypi.org"]));
        g.network = Network::Any;
        let w = Path::new("/w");
        assert_eq!(settings_json(&g, w)["sandbox"]["network"]["allowedDomains"], json!(["*"]));
        assert_eq!(settings_json(&Grants::default(), w)["sandbox"]["network"]["allowedDomains"], json!([]), "no hosts, no network");
    }

    /// #88 T01-F002: each git folder found before the run is denied to every file tool and the sandboxed shell by its
    /// exact path (a `.git` file as well as a folder), as on the other tools; a repository below a writable folder
    /// takes no hook the run makes either.
    #[test]
    fn git_folders_found_before_the_run_are_read_only_by_their_exact_path() {
        let mut g = Grants::default();
        g.dirs.push(("/work".into(), PathAccess::Write));
        g.git = vec!["/work/repo/.git".into(), "/runs/r1/workspace/x/.git".into()];
        let deny: Vec<String> =
            serde_json::from_value(settings_json(&g, Path::new("/runs/r1/workspace"))["permissions"]["deny"].clone()).expect("list");
        for rule in [
            "Edit(//work/repo/.git)",
            "Edit(//work/repo/.git/**)",
            "Edit(//runs/r1/workspace/x/.git)",
            "Edit(//runs/r1/workspace/x/.git/**)",
        ] {
            assert!(deny.contains(&rule.to_string()), "{rule} in {deny:?}");
        }
    }

    /// claude-1: each config entry found below the top before the run is denied by its exact path (a folder whole), on
    /// the real path of its folder, beside the glob and the top-level names.
    #[test]
    fn config_entries_found_before_the_run_are_denied_by_their_exact_path() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        std::fs::create_dir_all(r.join("ws/sub/deep")).expect("mkdir");
        let g = Grants { tool_config: vec![r.join("ws/sub/.codex"), r.join("ws/sub/deep/.mcp.json"), "/".into()], ..Grants::default() };
        let deny: Vec<String> = serde_json::from_value(settings_json(&g, &r.join("ws"))["permissions"]["deny"].clone()).expect("list");
        for rule in [
            format!("Edit(/{}/ws/sub/.codex)", r.display()),
            format!("Edit(/{}/ws/sub/.codex/**)", r.display()),
            format!("Edit(/{}/ws/sub/deep/.mcp.json)", r.display()),
        ] {
            assert!(deny.contains(&rule), "{rule} in {deny:?}");
        }
        assert!(!deny.iter().any(|r| r == "Edit(/)" || r == "Edit(//**)"), "a path with no name adds nothing: {deny:?}");
    }

    /// A git path with no parent folder or no name (the root) gets its pattern rules only, no made-up own-name rule; one
    /// with a name gets the own-name rules as well.
    #[test]
    fn a_git_path_with_no_name_adds_only_its_pattern_rules() {
        let rules = |git: &str| -> Vec<String> {
            let g = Grants { git: vec![git.into()], ..Grants::default() };
            serde_json::from_value(settings_json(&g, Path::new("/ws"))["permissions"]["deny"].clone()).expect("list")
        };
        let (root, named) = (rules("/"), rules("/ws/r/.git"));
        // The workspace's own tool-config denials (#88 T13-F010) are not the git folder's rules.
        let own = |v: &[String]| {
            v.iter()
                .filter(|r| {
                    !r.contains("/**/")
                        && !crate::confinement::TOOL_CONFIG
                            .iter()
                            .any(|(name, _)| **r == format!("Edit(//ws/{name})") || **r == format!("Edit(//ws/{name}/**)"))
                })
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(own(&root), ["Edit(//)", "Edit(///**)"], "the root has its pattern rules only");
        assert_eq!(own(&named), ["Edit(//ws/r/.git)", "Edit(//ws/r/.git/**)"]);
    }

    /// cr-3: a `.git` that is a link is denied by its own name as well as by where it leads.
    #[test]
    fn a_git_entry_that_is_a_link_is_denied_by_its_own_name_and_its_target() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        std::fs::create_dir_all(r.join("ws/repo")).expect("mkdir");
        std::fs::create_dir_all(r.join("elsewhere/real.git")).expect("mkdir");
        std::os::unix::fs::symlink(r.join("elsewhere/real.git"), r.join("ws/repo/.git")).expect("link");
        let g = Grants { git: vec![r.join("ws/repo/.git")], ..Grants::default() };
        let deny: Vec<String> = serde_json::from_value(settings_json(&g, &r.join("ws"))["permissions"]["deny"].clone()).expect("list");
        for rule in [
            format!("Edit(/{}/ws/repo/.git)", r.display()),
            format!("Edit(/{}/ws/repo/.git/**)", r.display()),
            format!("Edit(/{}/elsewhere/real.git)", r.display()),
        ] {
            assert!(deny.contains(&rule), "{rule} in {deny:?}");
        }
    }

    #[test]
    fn hangar_run_tools_are_a_server_with_each_tool_allowed_by_name() {
        let mut r = req();
        r.grants.tools_server = Some(crate::tools::ToolsServer {
            server: "hangar_tools_ab12cd34".into(),
            spec: "/home/state/tools/r1/spec.json".into(),
            tools: vec!["gh_pr_view".into()],
            program: "/bin/hangar".into(),
            command: "tools-mcp",
        });
        let a = build_args(&r, Path::new("/runs/r/system-prompt.md"));
        let config: Value = serde_json::from_str(after(&a, "--mcp-config").expect("mcp config")).expect("json");
        assert_eq!(
            config["mcpServers"]["hangar_tools_ab12cd34"],
            json!({ "command": "/bin/hangar", "args": ["tools-mcp", "/home/state/tools/r1/spec.json"] })
        );
        let allow = settings_json(&r.grants, Path::new("/w"))["permissions"]["allow"].clone();
        assert!(allow.as_array().expect("allow").contains(&json!("mcp__hangar_tools_ab12cd34__gh_pr_view")));
        assert!(
            !allow
                .as_array()
                .expect("allow")
                .iter()
                .any(|x| x.as_str().is_some_and(|x| x.ends_with("__*") || x == "mcp__hangar_tools_ab12cd34")),
            "never a wildcard"
        );
        assert!(!a.contains(&"--permission-prompt-tool".to_string()), "a run is not a delivery");
    }

    #[test]
    fn a_delivery_asks_hangar_instead_of_denying() {
        let mut r = req();
        r.approver = Some(crate::executor::Approver {
            program: "/bin/hangar".into(),
            expect: "/d/expect.json".into(),
            log: "/d/approvals.jsonl".into(),
        });
        let a = build_args(&r, Path::new("/runs/r/system-prompt.md"));
        assert_eq!(after(&a, "--permission-mode"), Some("default"));
        assert_eq!(after(&a, "--permission-prompts"), Some("host"));
        assert_eq!(after(&a, "--permission-prompt-tool"), Some("mcp__hangar_approver__approve"));
        let mcp: Value = serde_json::from_str(after(&a, "--mcp-config").expect("mcp config")).expect("json");
        assert_eq!(
            mcp["mcpServers"]["hangar_approver"],
            json!({ "command": "/bin/hangar", "args": ["approve-mcp", "/d/expect.json", "/d/approvals.jsonl"] })
        );
        assert!(!a.contains(&"--strict-mcp-config".to_string()), "the account's connectors stay available");
        assert!(after(&a, "--settings").is_some(), "the same rules and sandbox");
        assert!(
            !build_args(&req(), Path::new("/runs/r/system-prompt.md")).contains(&"--permission-prompt-tool".to_string()),
            "runs never get it"
        );
    }

    #[test]
    fn no_tools_drops_every_tool_and_directory() {
        let mut r = req();
        r.no_tools = true;
        let a = build_args(&r, Path::new("/runs/r/system-prompt.md"));
        assert_eq!(after(&a, "--tools"), Some(""));
        assert!(!a.contains(&"--add-dir".to_string()) && !a.contains(&"--settings".to_string()));
    }

    fn finish(lines: &[&str]) -> Result<ExecOutput, ExecError> {
        let mut s = StreamState::default();
        for l in lines {
            s.observe(l);
        }
        s.finish(&process::Output { code: Some(0), stdout: String::new(), stderr: String::new(), timed_out: false, cancelled: false })
    }

    #[test]
    fn the_result_event_yields_structured_output_cost_and_denials() {
        let out = finish(&[
            r#"{"type":"system","subtype":"init"}"#,
            "not json",
            r#"{"type":"result","subtype":"success","is_error":false,"result":"done","total_cost_usd":0.12,"usage":{"input_tokens":10,"output_tokens":5},"structured_output":{"summary":"s"},"permission_denials":[{"tool_name":"Bash"}]}"#,
        ])
        .expect("ok");
        assert_eq!(out.tokens, Some(15));
        assert_eq!(out.structured, Some(serde_json::json!({"summary": "s"})));
        assert_eq!(out.cost_usd, Some(0.12));
        assert_eq!(out.denials, ["Bash"]);
    }

    #[test]
    fn an_error_result_or_none_at_all_is_a_failure() {
        let e = finish(&[r#"{"type":"result","subtype":"error_max_budget_usd","is_error":true}"#]).expect_err("fails");
        // A budget stop is its own kind (#14), with the same words for the run's error.
        assert_eq!(
            e,
            ExecError::BudgetStopped {
                message: "Claude stopped: it reached its budget (max_budget_usd)".into(),
                cap_usd: None,
                cap_from: None
            }
        );
        let e = finish(&[r#"{"type":"result","subtype":"error_max_turns","is_error":true,"num_turns":40,"result":"out of turns"}"#])
            .expect_err("fails");
        assert_eq!(e, ExecError::Failed("Claude stopped after 40 turns: it reached its turn limit (out of turns)".into()));
        assert!(finish(&[]).is_err());
    }

    /// #73: a cause that passes on its own comes from the result's structured fields (lines as
    /// Claude Code 2.1.332 wrote them against a local server, 2026-12-23), never from its text.
    #[test]
    fn an_error_result_with_a_passing_cause_is_its_own_kind_decided_from_fields_not_text() {
        use hangar_core::model::Passing;
        let cause = |line: &str| match finish(&[line]).expect_err("fails") {
            ExecError::Temporary { cause, message } => Some((cause, message)),
            ExecError::Failed(_) => None,
            other => panic!("{other:?}"),
        };
        let rate = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":429,"api_error_type":"rate_limit_error","terminal_reason":"api_error","result":"API Error: Request rejected (429) · probe"}"#;
        assert_eq!(cause(rate).map(|c| c.0), Some(Passing::RateLimited));
        assert!(cause(rate).is_some_and(|c| c.1.starts_with("Claude stopped: ")), "the same words as any failure");
        let over = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":529,"api_error_type":"overloaded_error","result":"API Error: 529"}"#;
        assert_eq!(cause(over).map(|c| c.0), Some(Passing::Unavailable));
        let refused = r#"{"type":"result","subtype":"success","is_error":true,"api_error":"connection_failed","result":"API Error: Connection refused (ECONNREFUSED)"}"#;
        assert_eq!(cause(refused).map(|c| c.0), Some(Passing::Network));
        // Each field alone is enough, and a typed kind needs no status.
        for (line, want) in [
            (r#"{"type":"result","is_error":true,"api_error":"rate_limit"}"#, Passing::RateLimited),
            (r#"{"type":"result","is_error":true,"api_error":"overloaded"}"#, Passing::Unavailable),
            (r#"{"type":"result","is_error":true,"api_error":"server_error"}"#, Passing::Unavailable),
            (r#"{"type":"result","is_error":true,"api_error_type":"rate_limit_error"}"#, Passing::RateLimited),
            (r#"{"type":"result","is_error":true,"api_error_type":"overloaded_error"}"#, Passing::Unavailable),
            (r#"{"type":"result","is_error":true,"api_error_status":503}"#, Passing::Unavailable),
            (r#"{"type":"result","is_error":true,"api_error_status":500}"#, Passing::Unavailable),
        ] {
            assert_eq!(cause(line).map(|c| c.0), Some(want), "{line}");
        }
        // Not passing: a refused key, a bad request, an unknown kind, no field at all, and words that merely sound passing.
        for line in [
            r#"{"type":"result","is_error":true,"api_error_status":401,"api_error_type":"authentication_error","result":"Failed to authenticate"}"#,
            r#"{"type":"result","is_error":true,"api_error_status":400,"api_error_type":"invalid_request_error"}"#,
            r#"{"type":"result","is_error":true,"api_error":"unknown"}"#,
            r#"{"type":"result","is_error":true,"subtype":"error_max_turns","result":"API Error: 429 rate limit, overloaded, connection refused"}"#,
            r#"{"type":"result","is_error":true,"result":"rate_limit_error 529 connection_failed"}"#,
        ] {
            assert!(cause(line).is_none(), "{line}");
        }
        // A success is never an error, whatever its fields say.
        assert!(finish(&[r#"{"type":"result","is_error":false,"api_error_status":429}"#]).is_ok());
        // The budget stop keeps its own kind.
        assert!(matches!(
            finish(&[r#"{"type":"result","subtype":"error_max_budget_usd","is_error":true,"api_error_status":429}"#]),
            Err(ExecError::BudgetStopped { .. })
        ));
    }

    /// #40 Z3-F03: a shell that may write a folder writes a hard link in it in
    /// place, so a run with shell programs is not started while that folder
    /// holds a file with another name outside it; one without programs, or
    /// with no tools, is not looked at.
    #[tokio::test]
    async fn a_hard_link_out_of_a_folder_a_shell_may_write_stops_the_run_before_it_starts() {
        let d = tempfile::tempdir().expect("tempdir");
        let (ws, grant, out) = (d.path().join("ws"), d.path().join("grant"), d.path().join("outside.txt"));
        std::fs::create_dir_all(&ws).expect("mkdir");
        std::fs::create_dir_all(&grant).expect("mkdir");
        std::fs::write(&out, "owner's").expect("w");
        std::fs::hard_link(&out, grant.join("notes.txt")).expect("ln");
        let make = |programs: bool, no_tools: bool| {
            let mut r = req();
            r.grants.dirs = vec![(grant.clone(), PathAccess::Write)];
            if !programs {
                r.grants.programs.clear();
            }
            (r.workdir, r.run_dir, r.binary, r.no_tools) = (ws.clone(), d.path().to_path_buf(), "sh".into(), no_tools);
            r
        };
        let run = |r| ClaudeExecutor.execute(r, CancellationToken::new(), Box::new(|_| {}));
        let e = run(make(true, false)).await.expect_err("refused");
        assert!(matches!(&e, ExecError::LinkedOut { names, .. } if names.len() == 1), "{e:?}");
        let text = e.to_string();
        assert!(text.starts_with("Claude Code was not started") && text.contains("notes.txt"), "{text}");
        assert!(!text.contains("file tool"), "no file tool is blamed: {text}");
        // No shell programs, or no tools: nothing to write through, not looked at.
        assert!(!matches!(run(make(false, false)).await, Err(ExecError::LinkedOut { .. })));
        assert!(!matches!(run(make(true, true)).await, Err(ExecError::LinkedOut { .. })));
        // A cancel ends the look.
        let cancel = CancellationToken::new();
        cancel.cancel();
        let r = ClaudeExecutor.execute(make(true, false), cancel, Box::new(|_| {})).await;
        assert!(matches!(r, Err(ExecError::Cancelled | ExecError::LinkedOut { .. })), "{r:?}");
        assert_eq!(std::fs::read_to_string(&out).expect("r"), "owner's");
    }

    /// #88 cr-5: settings too big for one argument stop the run before it starts, with the remedy.
    #[tokio::test]
    async fn settings_too_big_for_one_argument_stop_the_run_before_it_starts() {
        let (d, g) = super::super::crowded::grants_with(1500);
        let mut r = req();
        (r.grants, r.workdir, r.run_dir, r.binary) = (g, d.path().to_path_buf(), d.path().join("run"), "sh".into());
        let e = ClaudeExecutor.execute(r, CancellationToken::new(), Box::new(|_| {})).await.expect_err("refused");
        assert!(matches!(&e, ExecError::ConfigTooLarge { .. }) && e.to_string().starts_with("Claude Code was not started"), "{e:?}");
    }

    /// #88 review: a big output schema is named as the cause, not blamed on the write grant.
    #[tokio::test]
    async fn an_oversized_schema_is_named_and_not_blamed_on_the_write_grant() {
        let d = tempfile::tempdir().expect("d");
        let mut r = req();
        (r.workdir, r.run_dir, r.binary) = (d.path().to_path_buf(), d.path().join("run"), "sh".into());
        r.schema = serde_json::json!({"type": "object", "description": "a".repeat(super::super::MAX_ARG_BYTES + 10)});
        let e = ClaudeExecutor.execute(r, CancellationToken::new(), Box::new(|_| {})).await.expect_err("refused");
        let m = e.to_string();
        assert!(
            matches!(&e, ExecError::ConfigTooLarge { .. }) && m.contains("`--json-schema`") && !m.contains("Narrow the write grant"),
            "{m}"
        );
    }
}

#[cfg(test)]
mod granted_tests {
    use super::*;
    use crate::reads::ReadPlan;
    use hangar_core::enums::PathAccess;

    fn granted_grants() -> Grants {
        let mut g = Grants::default();
        g.dirs.push(("/work".into(), PathAccess::Write));
        g.dirs.push(("/ref".into(), PathAccess::Read));
        g.reads = Some(ReadPlan { extra: vec!["/h/automations/a".into()], system: vec!["/usr".into(), "/etc".into()] });
        g
    }

    /// #69: the file tools are allowed only for the run's folders, and the sandbox denies `/` and allows them back.
    #[test]
    fn under_granted_the_reading_tools_and_the_sandbox_are_scoped_to_what_the_run_is_given() {
        let s = settings_json(&granted_grants(), Path::new("/runs/r/workspace"));
        let allow: Vec<&str> = s["permissions"]["allow"].as_array().expect("allow").iter().filter_map(Value::as_str).collect();
        for bare in READING_TOOLS {
            assert!(!allow.contains(bare), "{bare} is never allowed for every path");
        }
        for want in [
            "TodoWrite",
            "Skill",
            "Read(//ref/**)",
            "Read(//ref)",
            "Read(//h/automations/a/**)",
            "Read(//runs/r/workspace/**)",
            "Read(//work/**)",
        ] {
            assert!(allow.contains(&want), "{want} in {allow:?}");
        }
        assert_eq!(s["sandbox"]["filesystem"]["denyRead"], json!(["/"]));
        let readable: Vec<&str> =
            s["sandbox"]["filesystem"]["allowRead"].as_array().expect("allowRead").iter().filter_map(Value::as_str).collect();
        for want in ["/ref", "/work", "/h/automations/a", "/runs/r/workspace", "/usr", "/etc"] {
            assert!(readable.contains(&want), "{want} in {readable:?}");
        }
    }

    #[test]
    fn without_a_plan_the_settings_name_no_read_scope_at_all() {
        let mut g = granted_grants();
        g.reads = None;
        let s = settings_json(&g, Path::new("/runs/r/workspace"));
        assert!(s["sandbox"].get("filesystem").is_none());
        let allow: Vec<&str> = s["permissions"]["allow"].as_array().expect("allow").iter().filter_map(Value::as_str).collect();
        assert!(["Read", "Glob", "Grep"].iter().all(|t| allow.contains(t)));
    }

    /// The run's temp folder for Claude Code is made, private, and inside its workspace.
    #[tokio::test]
    async fn a_granted_run_gets_its_own_private_claude_code_temp_folder() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = tempfile::tempdir().expect("tempdir");
        let ws = d.path().join("ws");
        std::fs::create_dir_all(&ws).expect("mkdir");
        let mut r = ExecRequest {
            run_id: "r".into(),
            workdir: ws.clone(),
            run_dir: d.path().to_path_buf(),
            prompt: "p".into(),
            system_prompt: "s".into(),
            grants: granted_grants(),
            schema: json!({"type": "object"}),
            timeout: std::time::Duration::from_secs(5),
            spec: ExecutorSpec::Claude { model: None, effort: None, max_budget_usd: None },
            binary: "true".into(),
            env: Default::default(),
            no_tools: false,
            approver: None,
        };
        r.grants.programs.clear();
        // `true` ignores its arguments and ends without a result: the folder is what is looked at.
        let _ = ClaudeExecutor.execute(r, CancellationToken::new(), Box::new(|_| {})).await;
        let tmp = tmp_dir(&ws);
        assert_eq!(std::fs::metadata(&tmp).expect("made").permissions().mode() & 0o777, 0o700);
        assert!(tmp.starts_with(&ws), "inside the workspace, never the owner's own /tmp/claude-<uid>");
    }

    fn granted_request(ws: &Path, run_dir: &Path) -> ExecRequest {
        ExecRequest {
            run_id: "r".into(),
            workdir: ws.to_path_buf(),
            run_dir: run_dir.to_path_buf(),
            prompt: "p".into(),
            system_prompt: "s".into(),
            grants: {
                let mut g = granted_grants();
                g.programs.clear();
                g.dirs.clear();
                g.reads = Some(ReadPlan { extra: vec![], system: vec![] });
                g
            },
            schema: json!({"type": "object"}),
            timeout: std::time::Duration::from_secs(5),
            spec: ExecutorSpec::Claude { model: None, effort: None, max_budget_usd: None },
            binary: "true".into(),
            env: Default::default(),
            no_tools: false,
            approver: None,
        }
    }

    /// C3: Hangar makes the temp folder outside any sandbox, so a link planted at `.tmp` or `.tmp/claude`
    /// is refused, never followed, and nothing is changed through it.
    #[tokio::test]
    async fn a_link_planted_where_the_temp_folder_goes_is_refused_and_nothing_is_changed_through_it() {
        use std::os::unix::fs::PermissionsExt as _;
        for planted in [".tmp", ".tmp/claude"] {
            let d = tempfile::tempdir().expect("tempdir");
            let ws = d.path().join("ws");
            let target = d.path().join("owners-folder");
            std::fs::create_dir_all(ws.join(".tmp")).expect("mkdir");
            std::fs::create_dir_all(&target).expect("mkdir");
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).expect("chmod");
            let at = ws.join(planted);
            if planted == ".tmp" {
                std::fs::remove_dir(&at).expect("rm");
            }
            std::os::unix::fs::symlink(&target, &at).expect("link");
            let r = granted_request(&ws, d.path());
            let e = ClaudeExecutor.execute(r, CancellationToken::new(), Box::new(|_| {})).await.expect_err("refused");
            assert!(matches!(&e, ExecError::Spawn(m) if m.contains("is a link")), "{planted}: {e:?}");
            assert_eq!(
                std::fs::metadata(&target).expect("meta").permissions().mode() & 0o777,
                0o755,
                "{planted}: the folder it led to is untouched"
            );
            assert!(std::fs::read_dir(&target).expect("list").next().is_none(), "{planted}: nothing was made inside it");
        }
        // A plain file where a folder goes is refused too.
        let d = tempfile::tempdir().expect("tempdir");
        let ws = d.path().join("ws");
        std::fs::create_dir_all(&ws).expect("mkdir");
        std::fs::write(ws.join(".tmp"), "x").expect("w");
        assert!(prepare_tmp_dir(&ws).is_err_and(|m| m.contains("not a folder")));
        // And a good workspace gets it, once and again.
        let d = tempfile::tempdir().expect("tempdir");
        assert_eq!(prepare_tmp_dir(d.path()).expect("made"), tmp_dir(d.path()));
        assert!(prepare_tmp_dir(d.path()).is_ok());
    }

    /// C7: a wildcard in a granted folder refuses the run before anything starts.
    #[tokio::test]
    async fn a_granted_folder_with_a_wildcard_in_its_name_refuses_the_run() {
        let d = tempfile::tempdir().expect("tempdir");
        let ws = d.path().join("ws");
        std::fs::create_dir_all(&ws).expect("mkdir");
        let mut r = granted_request(&ws, d.path());
        r.grants.dirs = vec![("/ref/a*b".into(), PathAccess::Read)];
        let e = ClaudeExecutor.execute(r, CancellationToken::new(), Box::new(|_| {})).await.expect_err("refused");
        assert!(matches!(&e, ExecError::Spawn(m) if m.contains("/ref/a*b")), "{e:?}");
        assert!(!ws.join(".tmp").exists(), "refused before the temp folder was made");
    }

    /// #88 T13-F003: a sandbox that could not start ends the run with a message that says so, from the stream's own
    /// field, instead of an unexplained missing result.
    #[test]
    fn a_sandbox_that_did_not_start_is_named() {
        let out = process::Output { code: Some(1), stdout: String::new(), stderr: String::new(), timed_out: false, cancelled: false };
        let mut st = StreamState::default();
        st.observe(r#"{"type":"system","subtype":"init","startup_failure_reason":"sandbox_required_unavailable"}"#);
        let e = st.finish(&out).expect_err("no result");
        assert!(matches!(&e, ExecError::Failed(m) if m.contains("sandbox did not start") && m.contains("bubblewrap")), "{e:?}");
        let mut other = StreamState::default();
        other.observe(r#"{"type":"system","subtype":"init","startup_failure_reason":"something_else"}"#);
        let e = other.finish(&out).expect_err("no result");
        assert!(matches!(&e, ExecError::Failed(m) if m.contains("ended without a result")), "{e:?}");
    }
}
