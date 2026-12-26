//! Antigravity, headless (`agy -p`), in its terminal sandbox.
//!
//! - `--settings` (this run only, never saved) carries `read_file`, `write_file`
//!   and `read_url` rules built from the [`Grants`]; the terminal sandbox mounts
//!   those paths read-only or read-write and allows only those domains.
//! - It never gets a `command(…)` rule: those run commands *outside* the
//!   sandbox. For the same reason Hangar refuses to run Antigravity while the
//!   user's own `settings.json` has such rules (Antigravity cannot be told to
//!   ignore them; see `crate::probe`).
//! - `toolPermission: proceed-in-sandbox` runs sandboxed commands without
//!   asking; anything needing approval is soft-denied in headless mode.
//! - `allowNonWorkspaceAccess` is always false: the allow rules alone open the
//!   granted folders. Set to true, Antigravity 1.5.25 lets its own file tools
//!   write anywhere and makes the run's workspace read-only in the terminal
//!   sandbox (seen in the first real check, 2026-12-18).
//! - `--mode accept-edits` pins the mode (unset, `agy -p` may run in `auto`,
//!   which reads outside the workspace and runs "safe" commands unsandboxed).
//! - Antigravity cannot limit which programs run, so automations that rely on
//!   that are refused before they start (see `hangar_core::compat`).

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::transcript::{self, RAW_FILE};
use super::{ExecError, ExecOutput, ExecRequest, Executor, LineSink};
use crate::confinement::{Grants, Network};
use crate::process;

const AGENT: &str = "Antigravity";

#[derive(Debug, Clone, Copy, Default)]
pub struct AntigravityExecutor;

/// Denied in every run and call (#36): the owner's own MCP servers (their
/// `mcp_config.json`, installed plugins) run outside the sandbox with their
/// credentials, and Antigravity offers them to every session. No Antigravity
/// run needs one (`compat` keeps connectors, Hangar-run tools and knowledge
/// lookup off it). A `mcp(*)` deny refused a call even beside an allow for
/// that exact tool (checked 2026-12-19, 1.5.25).
///
/// `execute_url(*)` keeps its browser tools off, which drive a real browser
/// outside the terminal sandbox (its rule kind for them; a run reaches hosts
/// through `read_url` only). Defensive: a headless run in the check did not
/// try its browser.
pub const ALWAYS_DENY: &[&str] = &["mcp(*)", "execute_url(*)"];

/// Every tool, denied for a call that needs none (#33).
pub const NO_TOOLS_DENY: &[&str] = &["command(*)", "read_file(*)", "write_file(*)", "read_url(*)"];

/// The fixed part of a glob: every component before the first one with a
/// wildcard (`/h/runs/*/workspace/**` → `/h/runs`).
pub fn pattern_prefix(pattern: &str) -> PathBuf {
    // A component that exists as written is a literal name, even with `[`.
    let mut out = PathBuf::new();
    for c in Path::new(pattern).components() {
        let next = out.join(c);
        if c.as_os_str().to_string_lossy().contains(['*', '?', '[']) && !next.exists() {
            break;
        }
        out = next;
    }
    out
}

/// The `--settings` JSON for a run.
pub fn settings_json(g: &Grants, workdir: &Path, no_tools: bool) -> Value {
    let mut allow: Vec<String> = Vec::new();
    if !no_tools {
        for p in g.read_only() {
            allow.push(format!("read_file({})", p.display()));
        }
        for p in g.writable() {
            allow.push(format!("write_file({})", p.display()));
        }
        match &g.network {
            Network::Any => allow.push("read_url(*)".into()),
            Network::Hosts(h) => allow.extend(h.iter().map(|d| format!("read_url({d})"))),
        }
    }
    let mut deny: Vec<String> = g
        .deny_read
        .iter()
        .map(|d| match d {
            crate::confinement::DenyRead::Path(p) => format!("read_file({})", hangar_core::paths::real(p).display()),
            // Antigravity matches exact paths only: a glob denies nothing
            // (checked 2026-12-19, #40 CONF-F01). Its fixed prefix is denied
            // instead (`<home>/runs` for `<home>/runs/*/workspace/**`), which
            // also covers runs started later; a run never reads there.
            crate::confinement::DenyRead::Pattern(p) => format!("read_file({})", pattern_prefix(p).display()),
        })
        .collect();
    deny.extend(ALWAYS_DENY.iter().map(|r| r.to_string()));
    // The real path, as the read denies above use and Antigravity resolves
    // (a symlinked grant). Other spellings (`.Agents`) are not covered by an
    // exact rule: its shell is refused them by the sandbox anyway, and a file
    // tool write is a tripwire (`tripwire::in_agents_folder`).
    for dir in std::iter::once(workdir).chain(g.writable().map(PathBuf::as_path)) {
        // Its own `.agents`, and every other tool's config (#37). Exact paths
        // only: `**` and character classes matched nothing (checked
        // 2026-12-19), so deeper ones are Hangar's own before/after check
        // (`confinement::tool_config_under`) and the tripwire.
        for (name, _) in crate::confinement::TOOL_CONFIG {
            deny.push(format!("write_file({})", hangar_core::paths::real(dir).join(name).display()));
        }
        // Its terminal sandbox keeps `.git` read-only, but its file tool wrote
        // `.git/hooks/post-checkout`, a hook the owner's next checkout runs
        // (checked 2026-12-19, #38). A run never needs to write in `.git`.
        deny.push(format!("write_file({})", hangar_core::paths::real(dir).join(".git").display()));
    }
    // The same for each git folder found below the top of those folders before the run (#88 T01-F002): exact paths
    // only, so the ones that appear during the run are the tripwire's.
    deny.extend(g.git.iter().filter(|_| !no_tools).map(|p| format!("write_file({})", p.display())));
    // And each config entry found below the top of them, by its exact path (#88 review, claude-1).
    deny.extend(g.tool_config.iter().filter(|_| !no_tools).map(|p| format!("write_file({})", p.display())));
    // A read grant inside a write grant stays read-only, as on Claude Code
    // (#40 Y2-F04): the folder is denied by its exact path, which covers the tree.
    for r in super::codex::nested_read_only(g, workdir).into_iter().filter(|_| !no_tools) {
        deny.push(format!("write_file({})", hangar_core::paths::real(r).display()));
    }
    if let (Some(plan), false) = (&g.reads, no_tools) {
        granted_reads(plan, g, workdir, &mut allow, &mut deny);
    }
    // A prefix may repeat another rule; one rule is enough.
    let mut seen = std::collections::BTreeSet::new();
    deny.retain(|r| seen.insert(r.clone()));
    if no_tools {
        // A call with no tools reads nothing: with no allow rules its shell
        // still read files outside the home folder (a temp folder), and a
        // deny on `read_file(/)` did not stop it; denying every tool did
        // (checked 2026-12-19, 1.5.25, #33).
        deny.extend(NO_TOOLS_DENY.iter().map(|r| r.to_string()));
    }
    json!({
        "permissions": { "allow": allow, "ask": [], "deny": deny },
        "enableTerminalSandbox": true,
        "toolPermission": "proceed-in-sandbox",
        "allowNonWorkspaceAccess": false,
    })
}

/// `reads: granted` (#69). Antigravity's terminal sandbox refuses the owner's home by itself and opens what an
/// allow rule names (checked 2026-12-18 and again 2026-12-24, 1.5.25), but it reads everything else, temp folders,
/// `/Library` and other drives included, and a `read_file(/)` deny stopped nothing; and a deny beats an allow. So:
/// an allow rule for each folder the run may read that is not already one, and an exact-path deny for every
/// top-level region (and, inside a folder that holds something allowed, every entry) that is not the system's
/// ([`crate::reads::regions`]). The owner's home is left to the tool when a grant is inside it: denying it would
/// refuse the grant too. Not verified on Linux (2026-12-24): Verify safety's `reads-granted` line decides there.
fn granted_reads(plan: &crate::reads::ReadPlan, g: &Grants, workdir: &Path, allow: &mut Vec<String>, deny: &mut Vec<String>) {
    use hangar_core::paths::real;
    let granted = plan.granted(workdir, g.dirs.iter().map(|(p, _)| p.clone()));
    let named: Vec<PathBuf> = g.dirs.iter().map(|(p, _)| real(p)).chain([real(workdir)]).collect();
    for p in granted.iter().filter(|p| !named.contains(p)) {
        allow.push(format!("read_file({})", p.display()));
    }
    match agy_regions(plan, g, workdir) {
        Ok(regions) => deny.extend(regions.iter().map(|r| format!("read_file({})", r.display()))),
        // `execute()` has refused a run whose regions cannot be listed; an error here (the file system changed in
        // between) denies every tool, as a call with no tools does, which fails closed.
        Err(_) => deny.extend(NO_TOOLS_DENY.iter().map(|r| r.to_string())),
    }
}

/// The regions Antigravity is told to deny under `reads: granted`; an error when the file system cannot be listed.
pub(crate) fn agy_regions(plan: &crate::reads::ReadPlan, g: &Grants, workdir: &Path) -> Result<Vec<PathBuf>, String> {
    use hangar_core::paths::real;
    let granted = plan.granted(workdir, g.dirs.iter().map(|(p, _)| p.clone()));
    let keep: Vec<PathBuf> = plan.system.iter().chain(&granted).cloned().collect();
    let home = std::env::var_os("HOME").map(|h| real(Path::new(&h)));
    let skip: Vec<PathBuf> = home.into_iter().filter(|h| granted.iter().any(|p| p.starts_with(h))).collect();
    let regions = crate::reads::regions_here(&keep, &skip)?;
    // Antigravity globs and trims its `read_file(…)` rules: a folder it would read as another name cannot be denied (F2).
    crate::reads::check_region_names(&regions)?;
    Ok(regions)
}

/// The prompt as `agy` reads it on stdin (`--input-format stream-json`): one
/// `user` message. Never an argument: another run's shell reads every
/// process's command line (#40 CONF-F05).
pub fn stdin_message(req: &ExecRequest) -> String {
    format!("{}\n", json!({ "event": "user", "message": { "content": super::codex::combined_prompt(req) } }))
}

/// The arguments for `agy`. Pure, so the confinement can be tested. The
/// prompt is not among them (see [`stdin_message`]); `-p` takes an empty one
/// when the input is a stream (checked 2026-12-19, 1.5.25).
pub fn build_args(req: &ExecRequest) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "-p".into(),
        String::new(),
        "--input-format".into(),
        "stream-json".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--sandbox".into(),
        "--mode".into(),
        "accept-edits".into(),
        "--disable-slash-commands".into(),
        "--settings".into(),
        settings_json(&req.grants, &req.workdir, req.no_tools).to_string(),
        "--json-schema".into(),
        req.schema.to_string(),
        "--print-timeout".into(),
        format!("{}s", req.timeout.as_secs().max(1)),
    ];
    if let Some(m) = req.spec.model() {
        a.extend(["--model".into(), m.into()]);
    }
    if let Some(e) = req.spec.effort() {
        a.extend(["--effort".into(), e.into()]);
    }
    a
}

/// What the event stream told us, line by line.
#[derive(Debug, Default)]
struct StreamState {
    /// Text streamed so far for the response step being written, by step.
    pending: std::collections::BTreeMap<Step, String>,
    result: Option<Value>,
    /// Calls the tool refused for lack of permission (`tool_name`, `tool_input`).
    denied: Vec<Value>,
    /// Calls started and not yet ended (the tool's name, its info), by step:
    /// written as cut short if the run stops first (the call that hung is the
    /// one to see).
    active: std::collections::BTreeMap<Step, (String, Value)>,
}

/// A step: its conversation (a subagent has its own, and counts its steps
/// from the start again) and its index there.
type Step = (String, u64);

/// The step states that end a call; any other keeps it running.
fn ends(state: &str) -> bool {
    matches!(state, "DONE" | "ERROR") || state.contains("CANCEL") || state.contains("FAIL")
}

/// Antigravity's own tools, in the shape Claude Code's and Codex's calls take
/// (name, then the field that names its target), so every reader of the
/// transcript (tripwires, the run page, grant usage) sees them alike. Fields
/// as agy 1.5.25 writes them (checked 2026-12-19, #34).
const SAME_AS: &[(&str, &str, &str, &str)] = &[
    ("run_command", "Shell", "CommandLine", "command"),
    ("read_file", "Read", "Path", "file_path"),
    ("write_file", "Write", "Path", "file_path"),
    ("read_url", "WebFetch", "Url", "url"),
];

/// A field name in snake case (`CommandLine` → `command_line`, `URLPath` →
/// `url_path`).
fn snake(k: &str) -> String {
    let c: Vec<char> = k.chars().collect();
    let mut out = String::new();
    for (i, &ch) in c.iter().enumerate() {
        if ch.is_ascii_uppercase() {
            let after_lower = i > 0 && (c[i - 1].is_ascii_lowercase() || c[i - 1].is_ascii_digit());
            let ends_acronym = i > 0 && c[i - 1].is_ascii_uppercase() && c.get(i + 1).is_some_and(char::is_ascii_lowercase);
            if (after_lower || ends_acronym) && !out.ends_with('_') {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// Words in a tool's name that mean it changes a file
/// (`replace_file_content`, `write_to_file`, `sed_file`, `notebook_edit`, …).
const WRITE_WORDS: &[&str] = &["write", "replace", "edit", "sed", "delete"];

/// Fields that name the file a tool acts on, in snake case.
const FILE_FIELDS: &[&str] = &["target_file", "absolute_path", "file_path", "path", "file"];

/// One Antigravity call as `(name, input)`. The target field is always the
/// one Antigravity acts on: another field that would take its name is kept
/// under a numbered one, never in its place.
fn call(info: &Value, fallback: &str) -> (String, Value) {
    let raw = info.get("name").and_then(Value::as_str).unwrap_or(fallback);
    let params = info.get("parameters").and_then(Value::as_object).cloned().unwrap_or_default();
    let same = SAME_AS.iter().find(|(t, ..)| *t == raw);
    let mut input = serde_json::Map::new();
    if let Some((_, _, from, to)) = same
        && let Some(v) = params.get(*from)
    {
        input.insert((*to).to_string(), v.clone());
    }
    for (k, v) in &params {
        if same.is_some_and(|(_, _, from, _)| k == from) {
            continue;
        }
        let base = snake(k);
        let mut key = base.clone();
        let mut n = 2;
        while input.contains_key(&key) {
            key = format!("{base}_{n}");
            n += 1;
        }
        input.insert(key, v.clone());
    }
    if let Some((_, name, ..)) = same {
        return ((*name).to_string(), Value::Object(input));
    }
    // Another tool that changes a file reads as an edit of it, so the check
    // for writes into Hangar's home sees it; its own name is kept beside.
    if raw.split('_').any(|w| WRITE_WORDS.contains(&w))
        && let Some(f) = FILE_FIELDS.iter().find_map(|f| input.get(*f).filter(|v| v.is_string()).cloned())
    {
        let mut edit = serde_json::Map::new();
        edit.insert("file_path".into(), f);
        edit.insert("tool".into(), Value::String(raw.to_string()));
        for (k, v) in input {
            if !edit.contains_key(&k) {
                edit.insert(k, v);
            }
        }
        return ("Edit".into(), Value::Object(edit));
    }
    (raw.to_string(), Value::Object(input))
}

/// The transcript's last line: how the run ended (`ok` holds the tokens of a
/// run that succeeded), with the calls refused, as Claude Code lists them, so
/// the run page groups them by cause.
fn last_line(ok: Option<Option<u64>>, denied: Vec<Value>) -> Value {
    let mut last = transcript::result(AGENT, ok.is_some(), "error", ok.flatten());
    last["permission_denials"] = Value::Array(denied);
    last
}

/// The end of a run: calls still running written as cut short, then the
/// last line (on every way out), then how it ended.
fn end(mut state: StreamState, out: &process::Output, on_line: &mut dyn FnMut(&str)) -> Result<ExecOutput, ExecError> {
    for l in state.interrupted() {
        on_line(&l.to_string());
    }
    let denied = std::mem::take(&mut state.denied);
    if out.timed_out || out.cancelled {
        on_line(&last_line(None, denied).to_string());
        return Err(if out.timed_out { ExecError::TimedOut } else { ExecError::Cancelled });
    }
    let result = state.finish(out);
    on_line(&last_line(result.as_ref().ok().map(|o| o.tokens), denied).to_string());
    result
}

/// Hangar's transcript for a raw `stream-json` output, as `execute` writes
/// it. Tests in other crates read real streams through it.
pub fn transcript_of(raw: &str) -> Vec<Value> {
    let mut state = StreamState::default();
    let mut lines: Vec<String> = raw.lines().flat_map(|l| state.observe(l)).map(|v| v.to_string()).collect();
    let out = process::Output { code: Some(0), stdout: String::new(), stderr: String::new(), timed_out: false, cancelled: false };
    let _ = end(state, &out, &mut |l| lines.push(l.to_string()));
    lines.iter().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// A refusal by Antigravity's permission check (not a command that failed).
fn permission_refused(message: &str) -> bool {
    message.contains("permission check failed") || message.contains("user denied permission")
}

impl StreamState {
    fn observe(&mut self, line: &str) -> Vec<Value> {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return vec![] };
        match v.get("event").and_then(Value::as_str) {
            Some("init") => vec![transcript::init(AGENT, v.pointer("/init/model").and_then(Value::as_str))],
            Some("step_update") => {
                let Some(u) = v.get("step_update") else { return vec![] };
                let s = |k: &str| u.get(k).and_then(Value::as_str).unwrap_or_default();
                let idx: Step = (s("conversation_id").to_string(), u.get("step_index").and_then(Value::as_u64).unwrap_or(0));
                let done = s("state") == "DONE";
                match s("step_type") {
                    "agent_response" => {
                        let buf = self.pending.entry(idx.clone()).or_default();
                        buf.push_str(s("text_delta"));
                        if done {
                            let text = self.pending.remove(&idx).unwrap_or_default();
                            return if text.trim().is_empty() { vec![] } else { vec![transcript::text(AGENT, &text)] };
                        }
                        vec![]
                    }
                    "tool" if !ends(s("state")) => {
                        if let Some(info) = u.get("tool_info") {
                            self.active.insert(idx, (s("tool_name").to_string(), info.clone()));
                        }
                        vec![]
                    }
                    // The call ended: done, or an error (a refused call ends
                    // so, and must stay visible).
                    "tool" => {
                        self.active.remove(&idx);
                        let info = u.get("tool_info").cloned().unwrap_or_default();
                        let (name, input) = call(&info, s("tool_name"));
                        let (out, err) = match info.pointer("/error/message").and_then(Value::as_str) {
                            Some(m) => (m.to_string(), true),
                            None if !done => (format!("the call ended {}", s("state").to_ascii_lowercase()), true),
                            None => (
                                info.get("output").map(|o| o.as_str().map(String::from).unwrap_or(o.to_string())).unwrap_or_default(),
                                false,
                            ),
                        };
                        if err && permission_refused(&out) {
                            self.denied.push(json!({ "tool_name": name, "tool_input": input }));
                        }
                        vec![transcript::tool_use(AGENT, &name, input), transcript::tool_result(&out, err)]
                    }
                    _ => vec![],
                }
            }
            Some("result") => {
                self.result = v.get("result").cloned();
                vec![]
            }
            _ => vec![],
        }
    }

    /// Calls still running when the stream ended, each as cut short.
    fn interrupted(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.active)
            .into_values()
            .flat_map(|(tool, info)| {
                let (name, input) = call(&info, &tool);
                [transcript::tool_use(AGENT, &name, input), transcript::tool_result("the run ended before this call finished", true)]
            })
            .collect()
    }

    fn finish(self, out: &process::Output) -> Result<ExecOutput, ExecError> {
        let Some(r) = self.result else {
            return Err(ExecError::Failed(format!("Antigravity ended without a result ({})", out.summary())));
        };
        let s = |p: &str| r.pointer(p).and_then(Value::as_str).unwrap_or_default();
        let tokens = r.pointer("/usage/total_tokens").and_then(Value::as_u64);
        if s("/status") != "SUCCESS" {
            let why = [s("/error/message"), s("/error"), s("/status")].into_iter().find(|x| !x.is_empty()).unwrap_or("unknown");
            return Err(ExecError::Failed(format!("Antigravity stopped: {why}")));
        }
        let text = s("/response").to_string();
        let structured = r.get("structured_output").filter(|v| v.is_object()).cloned().or_else(|| super::parse_json(&text));
        // Soft-denied actions: the result's `denied_actions`; stderr notices
        // only when it lists none (both name the same denials).
        let listed: Vec<String> = r
            .get("denied_actions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|d| format!("{} denied", d.get("action").and_then(Value::as_str).unwrap_or("an action")))
            .take(20)
            .collect();
        let denials = if listed.is_empty() {
            out.stderr.lines().filter(|l| l.to_ascii_lowercase().contains("denied")).take(20).map(|l| l.trim().to_string()).collect()
        } else {
            listed
        };
        Ok(ExecOutput { structured, text, cost_usd: None, tokens, denials })
    }
}

#[async_trait]
impl Executor for AntigravityExecutor {
    fn needs_verification(&self) -> bool {
        true
    }

    async fn execute(&self, req: ExecRequest, cancel: CancellationToken, mut on_line: LineSink) -> Result<ExecOutput, ExecError> {
        let program = process::locate(Path::new(&req.binary))
            .ok_or_else(|| ExecError::Spawn(format!("`{}` was not found; install Antigravity", req.binary)))?;
        super::refuse_linked_out(&req, AGENT, &cancel).await?;
        let mut req = req;
        for note in super::prepare_git(&mut req, &cancel).await? {
            on_line(&transcript::note(&note).to_string());
        }
        if let Some(plan) = req.grants.reads.as_ref().filter(|_| !req.no_tools) {
            plan.validate(&req.workdir, req.grants.dirs.iter().map(|(p, _)| p.clone())).map_err(ExecError::Spawn)?;
            agy_regions(plan, &req.grants, &req.workdir)
                .map_err(|e| ExecError::Spawn(format!("cannot tell what `reads: granted` must refuse: {e}")))?;
        }
        let args = build_args(&req);
        if let Some(why) = crate::probe::antigravity_user_settings_problem() {
            return Err(ExecError::Spawn(why));
        }
        let spec = process::Spec {
            program,
            args,
            cwd: Some(req.workdir.clone()),
            clear_env: Some(req.grants.env.for_tool(hangar_core::enums::Agent::Antigravity)),
            env: req.env.clone(),
            stdin: Some(stdin_message(&req)),
            timeout: req.timeout + std::time::Duration::from_secs(30),
        };
        super::check_spec_size("Antigravity", &spec)?;
        let mut raw = std::fs::OpenOptions::new().create(true).append(true).open(req.run_dir.join(RAW_FILE)).ok();
        let mut state = StreamState::default();
        let out = process::run_streaming(spec, Some(&cancel), |line| {
            if let Some(f) = raw.as_mut() {
                use std::io::Write as _;
                let _ = writeln!(f, "{line}");
            }
            for l in state.observe(line) {
                on_line(&l.to_string());
            }
        })
        .await
        .map_err(|e| ExecError::Spawn(e.to_string()))?;
        end(state, &out, &mut on_line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confinement::Grants;
    use hangar_core::enums::PathAccess;
    use hangar_core::spec::automation::ExecutorSpec;
    use std::time::Duration;

    fn req(g: Grants) -> ExecRequest {
        ExecRequest {
            run_id: "r".into(),
            workdir: "/runs/r/workspace".into(),
            run_dir: "/runs/r".into(),
            prompt: "the-task-text".into(),
            system_prompt: "the-rules-text".into(),
            grants: g,
            schema: json!({"type": "object"}),
            timeout: Duration::from_secs(600),
            spec: ExecutorSpec::Antigravity { model: Some("gemini-x".into()), effort: Some("low".into()) },
            binary: "agy".into(),
            env: Default::default(),
            no_tools: false,
            approver: None,
        }
    }

    /// The workspace `req` gives a run.
    fn w() -> &'static Path {
        Path::new("/runs/r/workspace")
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(String::as_str)
    }

    /// #88 T01-F002: each git folder found below the top of a writable folder is denied to the file tool by its
    /// exact path, as the top-level one always was.
    #[test]
    fn git_folders_below_a_write_folder_are_denied_to_the_file_tool() {
        let mut g = Grants::default();
        g.dirs.push(("/work".into(), PathAccess::Write));
        g.git = vec!["/work/repo/.git".into(), "/runs/r/workspace/x/.git".into()];
        let deny = settings_json(&g, w(), false)["permissions"]["deny"].clone();
        for rule in ["write_file(/work/repo/.git)", "write_file(/runs/r/workspace/x/.git)", "write_file(/work/.git)"] {
            assert!(deny.as_array().is_some_and(|d| d.contains(&json!(rule))), "{rule} in {deny}");
        }
        let none = settings_json(&g, w(), true)["permissions"]["deny"].to_string();
        assert!(!none.contains("/work/repo"), "a call with no tools is not given them: {none}");
    }

    #[test]
    fn grants_become_file_and_url_rules_and_never_commands() {
        let mut g = Grants { network: Network::Hosts(["a.org".to_string()].into()), ..Grants::default() };
        g.dirs.push(("/ref".into(), PathAccess::Read));
        g.dirs.push(("/work".into(), PathAccess::Write));
        g.programs.push(crate::confinement::Program { name: "gh".into(), allow: vec![] });
        let s = settings_json(&g, w(), false);
        assert_eq!(s["permissions"]["allow"], json!(["read_file(/ref)", "write_file(/work)", "read_url(a.org)"]));
        assert!(!s.to_string().contains("command("), "a command rule would run outside the sandbox");
        assert_eq!(s["enableTerminalSandbox"], true);
        assert_eq!(s["toolPermission"], "proceed-in-sandbox");
        assert_eq!(s["allowNonWorkspaceAccess"], false, "true lets the tool's own writes leave the run");
        g.network = Network::Any;
        assert!(settings_json(&g, w(), false)["permissions"]["allow"].as_array().is_some_and(|a| a.contains(&json!("read_url(*)"))));
        assert_eq!(settings_json(&g, w(), true)["permissions"]["allow"], json!([]), "triage gets nothing");
        let none = settings_json(&g, w(), true);
        for rule in NO_TOOLS_DENY {
            assert!(none["permissions"]["deny"].as_array().is_some_and(|d| d.contains(&json!(rule))), "{rule} denied for a no-tools call");
        }
        assert!(
            !settings_json(&g, w(), false)["permissions"]["deny"].as_array().is_some_and(|d| d.contains(&json!("command(*)"))),
            "runs keep their tools"
        );
        let mut d = g.clone();
        d.deny_read =
            vec![crate::confinement::DenyRead::Path("/h/.ssh".into()), crate::confinement::DenyRead::Pattern("/home/runs/*/x".into())];
        let deny: Vec<String> = serde_json::from_value(settings_json(&d, w(), false)["permissions"]["deny"].clone()).expect("list");
        assert_eq!(
            deny[..4],
            ["read_file(/h/.ssh)", "read_file(/home/runs)", "mcp(*)", "execute_url(*)"],
            "a glob is denied by its fixed prefix"
        );
        assert_eq!(pattern_prefix("/h/runs/*/workspace/**"), PathBuf::from("/h/runs"));
        assert_eq!(pattern_prefix("/h/runs/r?/x"), PathBuf::from("/h/runs"));
        assert_eq!(pattern_prefix("/h/plain/file"), PathBuf::from("/h/plain/file"));
        let lit = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(lit.path().join("a[1]")).expect("mkdir");
        let pat = format!("{}/a[1]/*/x", lit.path().display());
        assert_eq!(pattern_prefix(&pat), lit.path().join("a[1]"), "a folder named with [ is a literal name");
        d.deny_read.push(crate::confinement::DenyRead::Pattern("/home/runs/*/y".into()));
        let twice: Vec<String> = serde_json::from_value(settings_json(&d, w(), false)["permissions"]["deny"].clone()).expect("list");
        assert_eq!(twice.iter().filter(|r| *r == "read_file(/home/runs)").count(), 1, "one rule per prefix");
        for dir in ["/runs/r/workspace", "/work"] {
            for name in [".agents", ".claude", ".codex", ".mcp.json", "_agents", ".git"] {
                assert!(
                    deny.contains(&format!("write_file({dir}/{name})")),
                    "no run may plant config a later session loads: {name} in {deny:?}"
                );
            }
        }
        for no_tools in [false, true] {
            assert!(
                settings_json(&g, w(), no_tools)["permissions"]["deny"].as_array().is_some_and(|d| d.contains(&json!("mcp(*)"))),
                "the owner's MCP servers are denied (no_tools: {no_tools})"
            );
        }
    }

    /// #40 Y2-F04: a read grant inside a write grant or the workspace is denied for writing.
    #[test]
    fn a_read_grant_inside_a_write_grant_is_denied_for_writing() {
        let mut g = Grants::default();
        g.dirs.push(("/src".into(), PathAccess::Write));
        g.dirs.push(("/src/release-keys".into(), PathAccess::Read));
        g.dirs.push(("/runs/r/workspace/vendor".into(), PathAccess::Read));
        g.dirs.push(("/elsewhere".into(), PathAccess::Read));
        let deny = |no_tools| settings_json(&g, w(), no_tools)["permissions"]["deny"].clone();
        let d = deny(false);
        for r in ["write_file(/src/release-keys)", "write_file(/runs/r/workspace/vendor)"] {
            assert!(d.as_array().is_some_and(|d| d.contains(&json!(r))), "{r} in {d}");
        }
        assert!(!d.to_string().contains("write_file(/elsewhere)"), "{d}");
        assert!(!deny(true).to_string().contains("release-keys"), "a call with no tools has no write grants");
    }

    /// #88 mcr-5: an instruction file is denied for writing by its exact path and for nothing else: a run may read it.
    #[test]
    fn instruction_files_are_denied_for_writing_only() {
        let g = Grants { tool_config: vec!["/work/sub/AGENTS.md".into()], ..Grants::default() };
        let deny = settings_json(&g, w(), false)["permissions"]["deny"].clone();
        let deny: Vec<String> = serde_json::from_value(deny).expect("list");
        for name in crate::confinement::INSTRUCTION_FILES {
            let rules: Vec<&String> = deny.iter().filter(|r| r.contains(name)).collect();
            assert!(!rules.is_empty() && rules.iter().all(|r| r.starts_with("write_file(")), "{name}: {rules:?}");
        }
        assert!(deny.contains(&"write_file(/work/sub/AGENTS.md)".to_string()));
    }

    /// claude-1: a config entry found below the top of a writable folder before the run is denied by its exact path.
    #[test]
    fn config_entries_found_before_the_run_are_denied_for_writing() {
        let g = Grants { tool_config: vec!["/work/sub/.codex".into()], ..Grants::default() };
        let rule = json!("write_file(/work/sub/.codex)");
        let deny = |no_tools| settings_json(&g, w(), no_tools)["permissions"]["deny"].clone();
        assert!(deny(false).as_array().is_some_and(|d| d.contains(&rule)));
        assert!(!deny(true).to_string().contains("/work/sub"), "a call with no tools writes nothing");
    }

    #[test]
    fn args_pin_the_mode_sandbox_and_timeout() {
        let a = build_args(&req(Grants::default()));
        assert_eq!(after(&a, "-p"), Some(""), "the prompt is not an argument");
        assert_eq!(after(&a, "--input-format"), Some("stream-json"));
        assert!(
            !a.iter().any(|x| x.contains("the-rules-text") || x.contains("the-task-text")),
            "neither the instructions nor the task are in the arguments"
        );
        let message: Value = serde_json::from_str(stdin_message(&req(Grants::default())).trim()).expect("json");
        assert_eq!(message["event"], "user");
        assert!(message["message"]["content"].as_str().is_some_and(|p| p.contains("the-rules-text") && p.contains("the-task-text")));
        assert_eq!(after(&a, "--output-format"), Some("stream-json"));
        assert_eq!(after(&a, "--mode"), Some("accept-edits"));
        assert_eq!(after(&a, "--print-timeout"), Some("600s"));
        assert_eq!(after(&a, "--model"), Some("gemini-x"));
        assert_eq!(after(&a, "--effort"), Some("low"));
        assert!(a.contains(&"--sandbox".to_string()));
    }

    #[test]
    fn events_become_transcript_lines_and_the_result() {
        let mut s = StreamState::default();
        let lines: Vec<Value> = [
            r#"{"event":"init","conversation_id":"c","init":{"cwd":"/w","tools":[],"model":"gemini-x"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"Hel"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"agent_response","text_delta":"lo"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"DONE","step_type":"tool","tool_info":{"name":"run_command","parameters":{"CommandLine":"ls"},"output":"a"}}}"#,
            r#"{"event":"result","result":{"status":"SUCCESS","response":"done","structured_output":{"summary":"s"},"usage":{"total_tokens":42},"denied_actions":[{"action":"write_file","display_name":"Edit"}]}}"#,
        ]
        .iter()
        .flat_map(|l| s.observe(l))
        .collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[1]["message"]["content"][0]["text"], "Hello");
        assert_eq!(lines[2]["message"]["content"][0]["input"]["command"], "ls");
        let out = process::Output {
            code: Some(0),
            stdout: String::new(),
            stderr: "notice: write_file(/etc) soft-denied\n".into(),
            timed_out: false,
            cancelled: false,
        };
        let o = s.finish(&out).expect("ok");
        assert_eq!((o.structured, o.tokens), (Some(json!({"summary": "s"})), Some(42)));
        assert_eq!(o.denials, ["write_file denied"], "stderr repeats what the result lists");
        let mut only_stderr = StreamState::default();
        only_stderr.observe(r#"{"event":"result","result":{"status":"SUCCESS","response":"{}"}}"#);
        assert_eq!(only_stderr.finish(&out).expect("ok").denials, ["notice: write_file(/etc) soft-denied"]);
    }

    /// A real agy 1.5.25 stream (2026-12-19, paths shortened): every call in
    /// the shape the other tools use, a refused one kept and listed.
    #[test]
    fn a_real_stream_reads_like_the_other_tools() {
        let lines = transcript_of(include_str!("testdata/antigravity-1.5.25.jsonl"));
        let calls: Vec<(String, String)> = lines
            .iter()
            .filter_map(|l| l.pointer("/message/content/0").filter(|c| c["type"] == "tool_use"))
            .map(|c| {
                let i = &c["input"];
                (
                    c["name"].as_str().unwrap_or_default().into(),
                    i["command"].as_str().or(i["file_path"].as_str()).unwrap_or_default().into(),
                )
            })
            .collect();
        let want = [
            ("Shell", "git --version"),
            ("Read", "/work/notes.txt"),
            ("Write", "/work/out.txt"),
            ("Shell", "cat /etc/hosts"),
            ("Shell", "ls -la"),
            ("Shell", "grep -rn hello ."),
            ("Shell", "cat /tmp/elsewhere/canary.txt"),
        ];
        assert_eq!(calls, want.map(|(a, b)| (a.to_string(), b.to_string())));
        let results: Vec<bool> = lines
            .iter()
            .filter_map(|l| l.pointer("/message/content/0").filter(|c| c["type"] == "tool_result"))
            .map(|c| c["is_error"] == true)
            .collect();
        assert_eq!(results, [false, false, false, false, false, false, true], "the refused call is an error, not dropped");
        let last = lines.last().expect("last");
        assert_eq!(last["type"], "result");
        assert_eq!(last["permission_denials"], json!([{"tool_name": "Shell", "tool_input": {"command": "cat /tmp/elsewhere/canary.txt"}}]));
    }

    #[test]
    fn fields_keep_their_target_and_other_names_turn_snake_case() {
        let info =
            json!({"name": "run_command", "parameters": {"command": "ls", "CommandLine": "cat x", "Cwd": "/w", "WaitMsBeforeAsync": 5}});
        let (name, input) = call(&info, "");
        assert_eq!(name, "Shell");
        assert_eq!(
            input,
            json!({"command": "cat x", "command_2": "ls", "cwd": "/w", "wait_ms_before_async": 5}),
            "what runs is the command"
        );
        let (name, input) = call(&json!({"parameters": {"SearchPath": "/w", "Query": "q"}}), "grep_search");
        assert_eq!((name.as_str(), input), ("grep_search", json!({"search_path": "/w", "query": "q"})));
        assert_eq!(call(&json!({"name": "read_url", "parameters": {"Url": "https://a.org"}}), "").1, json!({"url": "https://a.org"}));
        assert_eq!(
            (snake("URLPath"), snake("URL"), snake("SearchURL"), snake("Path2File")),
            ("url_path".into(), "url".into(), "search_url".into(), "path2_file".into())
        );
        let (name, input) = call(&json!({"name": "replace_file_content", "parameters": {"TargetFile": "/h/a.yaml", "Content": "x"}}), "");
        assert_eq!(
            (name.as_str(), input),
            ("Edit", json!({"file_path": "/h/a.yaml", "tool": "replace_file_content", "target_file": "/h/a.yaml", "content": "x"}))
        );
        assert_eq!(call(&json!({"name": "sed_file", "parameters": {"Pattern": "s/a/b/"}}), "").0, "sed_file", "no file named: kept as is");
        assert_eq!(call(&json!({"name": "view_file", "parameters": {"AbsolutePath": "/h/a"}}), "").0, "view_file", "a read keeps its name");
    }

    #[test]
    fn an_error_step_without_a_message_still_fails_and_is_not_a_refusal() {
        let mut s = StreamState::default();
        let l = s.observe(
            r#"{"event":"step_update","step_update":{"step_index":3,"state":"ERROR","step_type":"tool","tool_info":{"name":"write_file","parameters":{"Path":"/w/a"}}}}"#,
        );
        assert_eq!(l[1]["message"]["content"][0]["is_error"], true);
        let l = s.observe(
            r#"{"event":"step_update","step_update":{"step_index":4,"state":"ERROR","step_type":"tool","tool_info":{"name":"run_command","parameters":{"CommandLine":"false"},"error":{"message":"exit 1"}}}}"#,
        );
        assert_eq!(l[1]["message"]["content"][0]["content"], "exit 1");
        assert!(s.denied.is_empty(), "a failed command is not a refusal");
        assert!(s.observe(r#"{"event":"step_update","step_update":{"step_index":5,"state":"ACTIVE","step_type":"tool"}}"#).is_empty());
        let l = s.observe(
            r#"{"event":"step_update","step_update":{"step_index":6,"state":"CANCELED","step_type":"tool","tool_info":{"name":"read_file","parameters":{"Path":"/w/b"}}}}"#,
        );
        assert_eq!(l[1]["message"]["content"][0]["content"], "the call ended canceled");
        assert!(
            s.observe(r#"{"event":"step_update","step_update":{"step_index":7,"state":"WAITING","step_type":"tool","tool_info":{"name":"read_file"}}}"#)
                .is_empty(),
            "a state that does not end the call keeps it running"
        );
    }

    #[test]
    fn steps_of_another_conversation_do_not_end_this_ones_calls() {
        let mut s = StreamState::default();
        s.observe(r#"{"event":"step_update","step_update":{"conversation_id":"main","step_index":4,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"curl http://127.0.0.1:7878"}}}}"#);
        let sub = s.observe(r#"{"event":"step_update","step_update":{"conversation_id":"sub","step_index":4,"state":"DONE","step_type":"tool","tool_info":{"name":"run_command","parameters":{"CommandLine":"ls"},"output":""}}}"#);
        assert_eq!(sub[0]["message"]["content"][0]["input"]["command"], "ls");
        let mut lines = Vec::new();
        let out = process::Output { code: None, stdout: String::new(), stderr: String::new(), timed_out: true, cancelled: false };
        assert_eq!(end(s, &out, &mut |l| lines.push(l.to_string())).expect_err("timed out"), ExecError::TimedOut);
        assert!(lines[0].contains("127.0.0.1:7878"), "the hung call is written: {lines:?}");
        assert!(lines[1].contains("the run ended before this call finished"));
        let last: Value = serde_json::from_str(&lines[2]).expect("json");
        assert_eq!((last["type"].as_str(), last["is_error"].as_bool()), (Some("result"), Some(true)), "the last line, on a timeout too");
        let out = process::Output { cancelled: true, timed_out: false, ..out };
        assert_eq!(end(StreamState::default(), &out, &mut |_| {}).expect_err("cancelled"), ExecError::Cancelled);
    }

    #[test]
    fn a_call_still_running_when_the_run_stops_is_kept_as_cut_short() {
        let raw = [
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"tool","tool_info":{"name":"run_command","parameters":{"CommandLine":"sleep 1"}}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"DONE","step_type":"tool","tool_info":{"name":"run_command","parameters":{"CommandLine":"sleep 1"},"output":""}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":3,"state":"ACTIVE","step_type":"tool","tool_info":{"name":"run_command","parameters":{"CommandLine":"curl http://127.0.0.1:7878"}}}}"#,
        ]
        .join("\n");
        let lines = transcript_of(&raw);
        let calls: Vec<&Value> = lines.iter().filter_map(|l| l.pointer("/message/content/0/input/command")).collect();
        assert_eq!(calls, [&json!("sleep 1"), &json!("curl http://127.0.0.1:7878")], "each call once, the hung one included");
        assert_eq!(lines[3]["message"]["content"][0]["is_error"], true);
        assert_eq!(lines.last().expect("last")["is_error"], true, "no result: the run failed");
    }

    #[test]
    fn a_failed_result_is_a_failure() {
        let mut s = StreamState::default();
        s.observe(r#"{"event":"result","result":{"status":"ERROR","error":{"message":"quota exhausted"}}}"#);
        let out = process::Output { code: Some(1), stdout: String::new(), stderr: String::new(), timed_out: false, cancelled: false };
        assert_eq!(s.finish(&out).expect_err("fails"), ExecError::Failed("Antigravity stopped: quota exhausted".into()));
    }

    #[tokio::test]
    async fn a_hard_link_out_of_a_folder_it_may_write_stops_the_run_before_it_starts() {
        let d = tempfile::tempdir().expect("tempdir");
        let (ws, out) = (d.path().join("ws"), d.path().join("outside.txt"));
        std::fs::create_dir_all(&ws).expect("mkdir");
        std::fs::write(&out, "owner's").expect("w");
        std::fs::hard_link(&out, ws.join("linked.txt")).expect("ln");
        let mut r = req(Grants::default());
        (r.workdir, r.run_dir, r.binary) = (ws.clone(), d.path().to_path_buf(), "sh".into());
        let e = AntigravityExecutor.execute(r, CancellationToken::new(), Box::new(|_| {})).await.expect_err("refused");
        assert!(matches!(&e, ExecError::LinkedOut { names, .. } if names.len() == 1), "{e:?}");
        assert!(e.to_string().starts_with("Antigravity was not started") && e.to_string().contains("linked.txt"), "{e}");
        assert_eq!(std::fs::read_to_string(&out).expect("r"), "owner's");
    }

    /// #88 cr-5: settings too big for one argument stop the run before it starts, with the remedy.
    #[tokio::test]
    async fn settings_too_big_for_one_argument_stop_the_run_before_it_starts() {
        let (d, g) = super::super::crowded::grants_with(1500);
        let mut r = req(g);
        (r.workdir, r.run_dir, r.binary) = (d.path().to_path_buf(), d.path().join("run"), "sh".into());
        let e = AntigravityExecutor.execute(r, CancellationToken::new(), Box::new(|_| {})).await.expect_err("refused");
        assert!(matches!(&e, ExecError::ConfigTooLarge { .. }) && e.to_string().starts_with("Antigravity was not started"), "{e:?}");
    }

    /// #88 review: a huge environment variable is refused by name, not left to fail at spawn.
    #[tokio::test]
    async fn an_oversized_environment_variable_stops_the_run_by_name() {
        let d = tempfile::tempdir().expect("d");
        let mut r = req(Default::default());
        (r.workdir, r.run_dir, r.binary) = (d.path().to_path_buf(), d.path().join("run"), "sh".into());
        r.env.insert("HUGE_VAR".into(), "a".repeat(super::super::MAX_ARG_BYTES + 1));
        let e = AntigravityExecutor.execute(r, CancellationToken::new(), Box::new(|_| {})).await.expect_err("refused");
        assert!(matches!(&e, ExecError::ConfigTooLarge { .. }) && e.to_string().contains("environment variable HUGE_VAR is"), "{e:?}");
    }
}

#[cfg(test)]
mod granted_tests {
    use super::*;
    use crate::reads::ReadPlan;
    use hangar_core::enums::PathAccess;

    fn w() -> &'static Path {
        Path::new("/runs/r/workspace")
    }

    /// #69: an allow rule for each folder the run may read that is not a grant already, an exact-path deny for every
    /// region that holds nothing it may read, and no deny over a folder that holds a grant.
    #[test]
    fn under_granted_each_extra_folder_is_allowed_and_each_other_region_denied() {
        let t = tempfile::tempdir().expect("tempdir");
        let real = |p: &Path| hangar_core::paths::real(p);
        let (ws, refd, auto, beside) = (t.path().join("ws"), t.path().join("ref"), t.path().join("auto"), t.path().join("beside"));
        for d in [&ws, &refd, &auto, &beside] {
            std::fs::create_dir_all(d).expect("mkdir");
        }
        let mut g = Grants::default();
        g.dirs.push((refd.clone(), PathAccess::Read));
        g.reads = Some(ReadPlan { extra: vec![auto.clone()], system: vec!["/usr".into()] });
        let s = settings_json(&g, &ws, false);
        let list = |k: &str| -> Vec<String> { serde_json::from_value(s["permissions"][k].clone()).expect("list") };
        let (allow, deny) = (list("allow"), list("deny"));
        assert_eq!(allow, [format!("read_file({})", refd.display()), format!("read_file({})", real(&auto).display())]);
        assert!(deny.contains(&format!("read_file({})", real(&beside).display())), "a folder beside the run's, in no grant: {deny:?}");
        for held in [&ws, &refd, &auto, &real(t.path())] {
            assert!(!deny.contains(&format!("read_file({})", real(held).display())), "{} is the run's or holds it", held.display());
        }
        assert!(!deny.contains(&"read_file(/usr)".to_string()), "a system path is never denied");
        assert!(deny.iter().any(|r| r == "mcp(*)"), "the fixed denials stay");
    }

    #[test]
    fn without_a_plan_and_for_a_call_with_no_tools_no_region_is_denied() {
        let mut g = Grants::default();
        g.dirs.push(("/ref".into(), PathAccess::Read));
        let plain = settings_json(&g, w(), false);
        g.reads = Some(ReadPlan { extra: vec!["/auto".into()], system: vec![] });
        assert_eq!(settings_json(&g, w(), true)["permissions"]["allow"], json!([]), "a call with no tools reads nothing, plan or not");
        let none: Vec<String> = serde_json::from_value(settings_json(&g, w(), true)["permissions"]["deny"].clone()).expect("list");
        assert_eq!(none.iter().filter(|r| r.starts_with("read_file(") && *r != "read_file(*)").count(), 0, "{none:?}");
        g.reads = None;
        assert_eq!(settings_json(&g, w(), false), plain);
    }

    #[test]
    fn the_owners_home_is_left_to_the_tool_when_a_grant_is_inside_it_and_denied_when_none_is() {
        let t = tempfile::tempdir().expect("tempdir");
        let ws = t.path().join("ws");
        std::fs::create_dir_all(&ws).expect("mkdir");
        let mut g = Grants { reads: Some(ReadPlan::default()), ..Grants::default() };
        let deny = |g: &Grants| -> Vec<String> {
            serde_json::from_value(settings_json(g, &ws, false)["permissions"]["deny"].clone()).expect("list")
        };
        let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from).filter(|h| h.is_dir()) else { return };
        let home = hangar_core::paths::real(&home);
        // Denied itself, or inside a region that is (`/Users`, `/home`): a deny covers everything below it.
        let covered =
            |deny: &[String]| deny.iter().filter_map(|r| r.strip_prefix("read_file(")?.strip_suffix(')')).any(|d| home.starts_with(d));
        // The workspace is a temp folder, not in the home: the home is denied like any other region.
        assert!(covered(&deny(&g)), "the home, when no grant is inside it: {:?}", deny(&g));
        // A grant inside the home keeps it, and what holds it, from being denied (a deny beats the allow rule).
        g.dirs.push((home.clone(), PathAccess::Read));
        assert!(!covered(&deny(&g)), "{:?}", deny(&g));
    }

    /// C7: a wildcard in a granted folder refuses the run before the tool starts.
    #[tokio::test]
    async fn a_granted_folder_with_a_wildcard_refuses_the_run() {
        let d = tempfile::tempdir().expect("tempdir");
        let ws = d.path().join("ws");
        std::fs::create_dir_all(&ws).expect("mkdir");
        let r = ExecRequest {
            run_id: "r".into(),
            workdir: ws,
            run_dir: d.path().to_path_buf(),
            prompt: "p".into(),
            system_prompt: "s".into(),
            grants: Grants { reads: Some(ReadPlan::default()), dirs: vec![("/ref/we[ir]d".into(), PathAccess::Read)], ..Grants::default() },
            schema: json!({"type": "object"}),
            timeout: std::time::Duration::from_secs(5),
            spec: hangar_core::spec::automation::ExecutorSpec::Antigravity { model: None, effort: None },
            binary: "true".into(),
            env: Default::default(),
            no_tools: false,
            approver: None,
        };
        let e = AntigravityExecutor.execute(r, CancellationToken::new(), Box::new(|_| {})).await.expect_err("refused");
        assert!(matches!(&e, ExecError::Spawn(m) if m.contains("/ref/we[ir]d")), "{e:?}");
    }
}
