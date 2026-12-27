//! Executors carry out a run (or a triage) and return structured output.
//!
//! An executor is chosen by the automation's `executor.type` (or a run's "Run
//! with" choice). New kinds plug in by implementing [`Executor`] and
//! registering under their type name in [`Executors`].
//!
//! The AI tools (Claude Code, Codex, Antigravity) each turn the same
//! [`Grants`] plan into their own controls, and write their transcript in one
//! shape (Claude Code's `stream-json` lines, see [`transcript`]) with the tool's
//! own output kept beside it in `transcript.raw.jsonl`.

mod antigravity;
mod claude;
mod codex;
mod command;
mod scripted;
pub mod transcript;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use hangar_core::spec::automation::ExecutorSpec;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

pub use antigravity::{
    AntigravityExecutor, build_args as antigravity_args, settings_json as antigravity_settings, transcript_of as antigravity_transcript,
};
pub use claude::{ClaudeExecutor, build_args as claude_args, settings_json as claude_settings};
pub use codex::{
    CodexExecutor, build_args as codex_args, no_tools_denies as codex_no_tools_denies, run_in_sandbox as codex_run_in_sandbox,
    transcript_of as codex_transcript,
};
pub use command::CommandExecutor;
pub use scripted::ScriptedExecutor;

use crate::confinement::Grants;
use crate::process;

/// The temp-folder variables of a run in `workdir`, and the folder made: temporary files go inside the run's own
/// workspace, the one place every tool's sandbox lets it write, and never shared between runs. A real run and every
/// Verify safety call take it from here so they cannot drift: a call that keeps the owner's `/var/folders/…/T` reads
/// a folder Antigravity's sandbox always opens (#69 review CF1).
pub fn run_temp_env(workdir: &std::path::Path) -> std::io::Result<BTreeMap<String, String>> {
    let tmp = workdir.join(".tmp");
    std::fs::create_dir_all(&tmp)?;
    Ok(["TMPDIR", "TMP", "TEMP"].iter().map(|k| ((*k).to_string(), tmp.display().to_string())).collect())
}

/// Everything an executor needs for one job.
#[derive(Debug, Clone)]
pub struct ExecRequest {
    pub run_id: String,
    /// The working directory (the run's workspace).
    pub workdir: PathBuf,
    /// Where the executor keeps its files (`result.json`, `prompt.md`).
    pub run_dir: PathBuf,
    pub prompt: String,
    pub system_prompt: String,
    pub grants: Grants,
    /// JSON Schema the structured output must match.
    pub schema: Value,
    pub timeout: Duration,
    /// The executor with its model and effort filled from `hangar.yaml`.
    pub spec: ExecutorSpec,
    /// The AI tool's program (unused by the command executor).
    pub binary: String,
    pub env: BTreeMap<String, String>,
    /// No tools at all (triage only reasons over the text it is given).
    pub no_tools: bool,
    /// Deliveries only: Hangar answers the tool's permission prompts (see
    /// `crate::approver`). Claude Code only.
    pub approver: Option<Approver>,
}

/// How to start Hangar's approver for one delivery attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approver {
    /// The `hangar` program.
    pub program: PathBuf,
    /// What was approved (`approver::Expect`) and where answers are logged.
    pub expect: PathBuf,
    pub log: PathBuf,
}

/// What an executor produced.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExecOutput {
    /// Output matching the request's schema, when the executor produced it.
    pub structured: Option<Value>,
    /// Free text (the final message, or program output).
    pub text: String,
    pub cost_usd: Option<f64>,
    /// Input + output tokens, for tools that report usage rather than cost.
    pub tokens: Option<u64>,
    /// Tools the agent tried to use but was not allowed to.
    pub denials: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ExecError {
    #[error("could not start: {0}")]
    Spawn(String),
    #[error("{0}")]
    Failed(String),
    #[error("timed out")]
    TimedOut,
    /// Claude Code stopped at its cost cap (its own `error_max_budget_usd`);
    /// `metered` adds which cap it was.
    #[error("{message}")]
    BudgetStopped { message: String, cap_usd: Option<f64>, cap_from: Option<hangar_core::model::CapSource> },
    /// The tool reported, in its own error fields, a cause that passes on its own (#73): a rate
    /// limit, an overloaded or unavailable provider, a refused connection. Never decided from text.
    #[error("{message}")]
    Temporary { message: String, cause: hangar_core::model::Passing },
    #[error("cancelled")]
    Cancelled,
    /// Not started: a folder the run may write holds a hard link to a file
    /// outside it, which the tool's file-writing tool would write through
    /// (`links::hard_links_out`). `names` are the linked files (empty when a
    /// folder could not be looked through); `message` says what to do.
    #[error("{message}")]
    LinkedOut { message: String, names: Vec<String> },
    /// Not started: the folders the run may write hold so many tool-config entries that the tool's
    /// settings would not fit in one command-line argument (`check_arg_size`). Refused rather than
    /// listed in part, because a part-list would leave entries open.
    #[error("{message}")]
    ConfigTooLarge { message: String },
}

/// The largest single command-line argument Hangar passes to an AI tool (Linux refuses one over
/// 128 KiB with E2BIG, so this leaves room).
pub const MAX_ARG_BYTES: usize = 100 * 1024;

/// The most all arguments plus the environment may hold together (macOS refuses over `ARG_MAX`,
/// 1 MiB, for both; this leaves room for the kernel's own pointers and padding).
pub const MAX_TOTAL_BYTES: usize = 768 * 1024;

/// What an argument is, from the flag (or `-c` key) before it.
fn arg_label(args: &[String], i: usize) -> String {
    match i.checked_sub(1).map(|p| args[p].as_str()) {
        Some("-c" | "--config") => format!("`-c {}`", args[i].split('=').next().unwrap_or_default()),
        Some(prev) if prev.starts_with('-') => format!("`{prev}`"),
        _ => format!("argument {}", i + 1),
    }
}

/// Refuse a run whose tool arguments or environment would not fit what the system passes to a new
/// program. Claude's `--settings` JSON and Codex's and Antigravity's profile arguments list every
/// tool-config entry in the writable folders exactly, so they are never cut short: for those the
/// owner is told both causes (a write grant with too many entries, or too long a domain or deny list).
/// Any other oversized argument (the output schema, MCP servers) is named, with the setting of the
/// automation to shrink, and so is any single environment variable over the same bound (Linux's
/// `MAX_ARG_STRLEN` holds an environment string to it too).
pub(crate) fn check_spec_size(tool: &str, spec: &process::Spec) -> Result<(), ExecError> {
    let args = &spec.args;
    let largest = args.iter().enumerate().max_by_key(|(_, a)| a.len());
    if let Some((i, a)) = largest.filter(|(_, a)| a.len() > MAX_ARG_BYTES) {
        let label = arg_label(args, i);
        let (size, max) = (a.len() / 1024 + 1, MAX_ARG_BYTES / 1024);
        let settings = label == "`--settings`" || label.starts_with("`-c permissions.") || label.starts_with("`-c default_permissions");
        let message = if label == "`-c shell_environment_policy.set`" {
            // Codex carries the run's environment variables in this one argument.
            let named =
                spec.env.iter().max_by_key(|(k, v)| k.len() + v.len()).map(|(k, _)| format!(" (the largest is {k})")).unwrap_or_default();
            format!(
                "{tool} was not started: the environment variables of this automation are {size} KiB together, at most {max} KiB fit{named}. Make their values smaller."
            )
        } else if settings {
            format!(
                "{tool} was not started: its settings are too large to list exactly ({size} KiB in {label}, at most {max} KiB fit): the folders it may write hold too many tool-config entries, or its allowed domains or deny list are too long. Narrow the write grant to fewer or smaller folders, or shorten the allowed domains and the deny list."
            )
        } else {
            format!(
                "{tool} was not started: {label} is {size} KiB, at most {max} KiB fit. A setting of this automation is too large (its output schema or MCP servers): make it smaller."
            )
        };
        return Err(ExecError::ConfigTooLarge { message });
    }
    // What the child really gets: the passed environment, with the run's own variables over it.
    let mut effective: std::collections::BTreeMap<&str, &str> =
        spec.clear_env.iter().flatten().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    effective.extend(spec.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    if let Some((k, v)) = effective.iter().max_by_key(|(k, v)| k.len() + v.len()).filter(|(k, v)| k.len() + v.len() + 1 > MAX_ARG_BYTES) {
        return Err(ExecError::ConfigTooLarge {
            message: format!(
                "{tool} was not started: the environment variable {k} is {} KiB, at most {} KiB fit. Make its value smaller (an environment variable of this automation or one it passes through).",
                (k.len() + v.len()) / 1024 + 1,
                MAX_ARG_BYTES / 1024
            ),
        });
    }
    let env = effective.iter().map(|(k, v)| k.len() + v.len() + 2).sum::<usize>();
    let total = args.iter().map(|a| a.len() + 1).sum::<usize>() + env;
    if total > MAX_TOTAL_BYTES {
        return Err(ExecError::ConfigTooLarge {
            message: format!(
                "{tool} was not started: its arguments ({} KiB) and environment ({} KiB) together are {} KiB, at most {} KiB fit. Make the automation's settings smaller: its output schema, MCP servers, environment variables, or the folders it may write.",
                (total - env) / 1024 + 1,
                env / 1024 + 1,
                total / 1024 + 1,
                MAX_TOTAL_BYTES / 1024
            ),
        });
    }
    Ok(())
}

/// Receives each line of the executor's transcript as it happens.
pub type LineSink = Box<dyn FnMut(&str) + Send>;

#[async_trait]
pub trait Executor: Send + Sync + Debug {
    async fn execute(&self, req: ExecRequest, cancel: CancellationToken, on_line: LineSink) -> Result<ExecOutput, ExecError>;

    /// Whether a run may start only after this tool's current version passed
    /// "Verify safety" (true for the real AI tools).
    fn needs_verification(&self) -> bool {
        false
    }
}

/// Executors by type name.
#[derive(Debug, Clone)]
pub struct Executors {
    by_kind: HashMap<String, Arc<dyn Executor>>,
}

impl Default for Executors {
    fn default() -> Self {
        let mut by_kind: HashMap<String, Arc<dyn Executor>> = HashMap::new();
        by_kind.insert("claude".into(), Arc::new(ClaudeExecutor));
        by_kind.insert("codex".into(), Arc::new(CodexExecutor));
        by_kind.insert("antigravity".into(), Arc::new(AntigravityExecutor));
        by_kind.insert("command".into(), Arc::new(CommandExecutor));
        Self { by_kind }
    }
}

impl Executors {
    /// Register (or replace) the executor for a type.
    pub fn with(mut self, kind: &str, executor: Arc<dyn Executor>) -> Self {
        self.by_kind.insert(kind.to_string(), executor);
        self
    }

    pub fn get(&self, kind: &str) -> Option<Arc<dyn Executor>> {
        self.by_kind.get(kind).cloned()
    }
}

/// Refuse to start a tool that writes through a hard link in place (Codex's
/// `apply_patch`, Antigravity's `write_file`, Claude Code's sandboxed shell
/// when it has programs; checked 2026-12-20, #40 Y5-F01, Z3-F03) while a folder it may write holds one to a file
/// outside it. Looks in the workspace and every write grant, off the async
/// workers; a folder it cannot look through refuses too, never assumed clean.
/// A call with no tools writes nothing and is not looked at.
/// A cancel (Stop, a timeout) ends the look at once.
pub(crate) async fn refuse_linked_out(req: &ExecRequest, tool: &str, cancel: &CancellationToken) -> Result<(), ExecError> {
    use crate::links::{HardLinks, SCAN_LIMIT, SCAN_TIME, hard_links_out};
    if req.no_tools {
        return Ok(());
    }
    let dirs: Vec<PathBuf> = std::iter::once(req.workdir.clone()).chain(req.grants.writable().cloned()).collect();
    let walk = tokio::task::spawn_blocking(move || {
        let refs: Vec<&std::path::Path> = dirs.iter().map(PathBuf::as_path).collect();
        hard_links_out(&refs, SCAN_LIMIT, SCAN_TIME)
    });
    let look = tokio::select! {
        // The cancel is checked first: a cancelled run never starts, even when the look has also finished.
        biased;
        () = cancel.cancelled() => return Err(ExecError::Cancelled),
        look = walk => look.map_err(|e| ExecError::Spawn(format!("the look for hard links failed: {e}")))?,
    };
    let remedy = "Remove the extra name or narrow the folder grant.";
    match look {
        HardLinks::Found(files) if files.is_empty() => Ok(()),
        HardLinks::Found(files) => {
            let names: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
            let shown = names.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
            let more = if names.len() > 5 { format!(" and {} more", names.len() - 5) } else { String::new() };
            Err(ExecError::LinkedOut {
                message: format!(
                    "{tool} was not started: {} file(s) in a folder it may write have another name outside it (a hard link), and {tool} can write a file through such a link in place: {shown}{more}. {remedy}",
                    names.len()
                ),
                names,
            })
        }
        HardLinks::Unchecked(dir, why) => Err(ExecError::LinkedOut { message: not_looked_through(tool, &dir, why), names: vec![] }),
    }
}

/// The git folders under the workspace and every write grant (#88 T01-F002): Codex's sandbox and Antigravity's
/// file-tool denies protect only the `.git` at the top of a writable folder (checked 2026-12-25, Codex 0.179.0), so a
/// repository one level down would take a hook or a config line the owner's next git command runs. Each is listed
/// by its exact path, which both tools honour at any depth. A grant that is a single file has no git folder to look for
/// and is not scanned. A folder the owner made that cannot be read is skipped, with a note for the run log: a git folder
/// there is found by the look after the run, which settles it. `Err` says why the look was not complete (more entries
/// than the limit, or too long): such a run is never started on a guess. A call with no tools writes nothing and finds
/// none. The git folders, and the notes.
pub(crate) fn scan_git(req: &ExecRequest) -> Result<Scan, String> {
    scan_git_within(req, crate::links::SCAN_LIMIT, crate::links::SCAN_TIME)
}

/// What [`scan_git`] found.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Scan {
    /// The git folders, sorted.
    pub git: Vec<PathBuf>,
    /// The AI-tool config entries that exist already, sorted (claude-1: each is denied by its exact path too).
    pub config: Vec<PathBuf>,
    /// Notes for the run log.
    pub notes: Vec<String>,
}

/// [`scan_git`] with its own limits.
fn scan_git_within(req: &ExecRequest, limit: usize, budget: std::time::Duration) -> Result<Scan, String> {
    use crate::confinement::dirs_under_skipping;
    if req.no_tools {
        return Ok(Scan::default());
    }
    let mut all = std::collections::BTreeSet::new();
    let mut config = std::collections::BTreeSet::new();
    let mut notes = Vec::new();
    for dir in std::iter::once(&req.workdir).chain(req.grants.writable()) {
        if std::fs::metadata(dir).is_ok_and(|m| m.is_file()) {
            continue;
        }
        match dirs_under_skipping(dir, limit, budget) {
            Ok(found) => {
                all.extend(found.git);
                config.extend(found.config);
                notes.extend(found.skipped.iter().map(|p| {
                    format!(
                        "Hangar could not read {}, so it did not look there for git folders before the run; a git folder made there is looked for and set aside after the run",
                        p.display()
                    )
                }));
            }
            Err(why) => {
                let reason = stop_reason(why);
                return Err(format!(
                    "the run was not started: Hangar could not look through {} for git folders, which the tool does not keep read-only below the top of a writable folder: {reason}. Give the automation a smaller writable folder.",
                    dir.display()
                ));
            }
        }
    }
    // Every tool names a git folder by its exact path in a rule or a profile key, where `*`, `?`, `[`, `]`, `{`, `}` and
    // a backslash are pattern characters: a folder whose path holds one would be matched as something else or not at all
    // (#88 review, cr-3). Refused, like a granted folder with a wildcard, rather than guessed at.
    // A config entry whose path a rule cannot name exactly is left to the glob rule beside it and the end-of-run check
    // (which set it aside): the exact name is an addition, not the only protection, so it is no reason to refuse the run.
    config.retain(|p| match crate::reads::unmatchable(p) {
        Some(why) => {
            notes.push(format!(
                "Hangar did not deny {} by its exact path, as its path has {why}; the end-of-run check sets a change there aside",
                crate::gitguard::tidy(&p.to_string_lossy(), crate::gitguard::NAME_SHOWN)
            ));
            false
        }
        None => true,
    });
    if let Some((path, why)) = all.iter().find_map(|p| crate::reads::unmatchable(p).map(|why| (p, why))) {
        return Err(format!(
            "the run was not started: the git folder {} has {why} in its path, which the tool's rules cannot name exactly, so Hangar cannot keep it read-only. Rename the folder or give the automation a smaller writable folder.",
            crate::gitguard::tidy(&path.to_string_lossy(), crate::gitguard::NAME_SHOWN)
        ));
    }
    Ok(Scan { git: all.into_iter().collect(), config: config.into_iter().collect(), notes })
}

/// Why a look ended before it was done, in words.
fn stop_reason(why: crate::links::Stop) -> String {
    use crate::links::{SCAN_TIME, Stop};
    match why {
        Stop::Entries(n) => format!("it holds more than {n} entries"),
        Stop::Time => format!("looking took longer than {} seconds", SCAN_TIME.as_secs()),
        Stop::Unreadable => "part of it is unreadable".to_string(),
    }
}

/// [`scan_git`], off the async workers, into `req.grants.git`; the notes for the run log are returned. A cancel (Stop, a
/// timeout) ends the look at once.
pub(crate) async fn prepare_git(req: &mut ExecRequest, cancel: &CancellationToken) -> Result<Vec<String>, ExecError> {
    let look = req.clone();
    let walk = tokio::task::spawn_blocking(move || scan_git(&look));
    let found = tokio::select! {
        // The cancel is checked first: a cancelled run never starts, even when the look has also finished.
        biased;
        () = cancel.cancelled() => return Err(ExecError::Cancelled),
        found = walk => found.map_err(|e| ExecError::Spawn(format!("the look for git folders failed: {e}")))?,
    };
    let scan = found.map_err(ExecError::Spawn)?;
    req.grants.git = scan.git;
    req.grants.tool_config = scan.config;
    Ok(scan.notes)
}

/// The refusal for a folder that could not be looked through: which limit was reached, and what to do.
fn not_looked_through(tool: &str, dir: &std::path::Path, why: crate::links::Stop) -> String {
    use crate::links::{NOT_LOOKED_THROUGH, SCAN_TIME, Stop};
    let (reason, fix) = match why {
        Stop::Entries(n) => (
            format!("it holds more than {n} entries"),
            "Give the automation a smaller writable folder, or clear out old content in it (old builds, caches, unpacked downloads).",
        ),
        Stop::Time => (
            format!("looking took longer than {} seconds", SCAN_TIME.as_secs()),
            "Give the automation a smaller writable folder, or clear out old content in it (old builds, caches, unpacked downloads).",
        ),
        Stop::Unreadable => (
            "part of it is unreadable".to_string(),
            "Make everything in it readable to you (a folder a run locked needs `chmod -R u+rwx`) or narrow the folder grant.",
        ),
    };
    format!(
        "{tool} was not started: Hangar {NOT_LOOKED_THROUGH} {} for hard links to files outside it, which {tool} can write through in place: {reason}. {fix}",
        dir.display()
    )
}

/// A final message as JSON (a fenced block is accepted), for tools that return
/// their structured answer as text.
pub(crate) fn parse_json(text: &str) -> Option<Value> {
    serde_json::from_str(hangar_core::result::strip_fence(text.trim())).ok().filter(Value::is_object)
}

#[cfg(test)]
mod git_tests {
    use super::*;
    use hangar_core::enums::PathAccess;
    use serde_json::json;

    fn req(ws: &std::path::Path, grants: Grants) -> ExecRequest {
        ExecRequest {
            run_id: "r".into(),
            workdir: ws.to_path_buf(),
            run_dir: ws.to_path_buf(),
            prompt: "task".into(),
            system_prompt: "rules".into(),
            grants,
            schema: json!({"type": "object"}),
            timeout: Duration::from_secs(1),
            spec: ExecutorSpec::Codex { model: None, effort: None },
            binary: "codex".into(),
            env: Default::default(),
            no_tools: false,
            approver: None,
        }
    }

    /// #88 T01-F002: the workspace and every write grant are looked through (a read grant is not), a folder inside
    /// two grants counts once, and a look that cannot finish refuses the run instead of assuming none.
    #[tokio::test]
    async fn the_git_folders_of_the_workspace_and_every_write_grant_are_found_before_the_run() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        let (ws, grant, read) = (r.join("ws"), r.join("grant"), r.join("read"));
        for dir in [ws.join("a/.git"), grant.join("b/.git"), grant.join("b/c/.git"), read.join("d/.git")] {
            std::fs::create_dir_all(dir).expect("mkdir");
        }
        let g = Grants {
            dirs: vec![(grant.clone(), PathAccess::Write), (grant.join("b"), PathAccess::Write), (read.clone(), PathAccess::Read)],
            ..Grants::default()
        };
        let mut request = req(&ws, g);
        prepare_git(&mut request, &CancellationToken::new()).await.expect("looked through");
        assert_eq!(request.grants.git, [grant.join("b/.git"), grant.join("b/c/.git"), ws.join("a/.git")]);
        request.no_tools = true;
        assert_eq!(scan_git(&request), Ok(Scan::default()), "a call with no tools writes nothing");
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        request.no_tools = false;
        assert_eq!(prepare_git(&mut request, &cancelled).await, Err(ExecError::Cancelled));
        // A write grant that is one file has no git folder to look for: the run starts.
        std::fs::write(r.join("file"), "x").expect("w");
        let g = Grants { dirs: vec![(r.join("file"), PathAccess::Write)], ..Grants::default() };
        let mut single = req(&ws, g);
        assert_eq!(prepare_git(&mut single, &CancellationToken::new()).await, Ok(vec![]));
        assert_eq!(single.grants.git, [ws.join("a/.git")], "only the workspace was looked through");
    }

    /// A cancelled run never starts, even when its look has also finished: the cancel is checked first. Unbiased, a
    /// finished look won the toss now and then; many tries make that show.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancelled_run_is_refused_even_when_its_look_has_already_finished() {
        let d = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(d.path());
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        for _ in 0..2000 {
            let mut request = req(&ws, Grants::default());
            assert_eq!(prepare_git(&mut request, &cancelled).await, Err(ExecError::Cancelled));
            assert_eq!(refuse_linked_out(&request, "codex", &cancelled).await, Err(ExecError::Cancelled));
        }
    }

    /// A subfolder the owner made that cannot be read is skipped with a note (the look after the run covers it); only
    /// the entry limit refuses the run.
    #[tokio::test]
    async fn an_unreadable_folder_is_skipped_with_a_note_and_only_the_limits_refuse() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        let (ws, grant) = (r.join("ws"), r.join("grant"));
        for dir in [ws.clone(), grant.join("open/.git"), grant.join("locked")] {
            std::fs::create_dir_all(dir).expect("mkdir");
        }
        let locked = grant.join("locked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let g = Grants { dirs: vec![(grant.clone(), PathAccess::Write)], ..Grants::default() };
        let mut request = req(&ws, g);
        let notes = prepare_git(&mut request, &CancellationToken::new()).await;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        if std::fs::read_dir(&locked).is_ok() && notes.as_ref().is_ok_and(Vec::is_empty) {
            return; // running as a user that reads anything
        }
        let notes = notes.expect("an unreadable folder is not a refusal");
        assert_eq!(request.grants.git, [grant.join("open/.git")]);
        assert!(notes.len() == 1 && notes[0].contains(&locked.display().to_string()) && notes[0].contains("after the run"), "{notes:?}");
        // The grant itself unreadable: also a note.
        std::fs::set_permissions(&grant, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let g = Grants { dirs: vec![(grant.clone(), PathAccess::Write)], ..Grants::default() };
        let again = prepare_git(&mut req(&ws, g), &CancellationToken::new()).await;
        std::fs::set_permissions(&grant, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(again.is_ok_and(|n| n.len() == 1));
        // Too many entries still refuses, saying so.
        // cr-3: a git folder whose path holds a pattern character is refused, naming it.
        let odd = grant.join("a[1]/.git");
        std::fs::create_dir_all(&odd).expect("mkdir");
        let g = Grants { dirs: vec![(grant.clone(), PathAccess::Write)], ..Grants::default() };
        let e = scan_git(&req(&ws, g)).expect_err("refused");
        assert!(e.contains("a[1]") && e.contains("wildcard") && e.contains("not started"), "{e}");
        std::fs::remove_dir_all(grant.join("a[1]")).expect("rm");
        let g = Grants { dirs: vec![(grant.clone(), PathAccess::Write)], ..Grants::default() };
        let e = scan_git_within(&req(&ws, g), 1, std::time::Duration::from_secs(10)).expect_err("refused");
        assert!(e.contains("not started") && e.contains("more than 1 entries"), "{e}");
    }

    /// claude-1: the same look finds the config entries below the top, in the workspace and every write grant (not a
    /// read grant), and one whose path a rule cannot name exactly is left to the glob rule, with a note.
    #[tokio::test]
    async fn the_config_entries_below_the_top_are_found_before_the_run() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        let (ws, grant, read) = (r.join("ws"), r.join("grant"), r.join("read"));
        for dir in [ws.join("a/.codex"), grant.join("b/c/.agents"), read.join("d/.claude"), grant.join("odd[1]/.gemini")] {
            std::fs::create_dir_all(dir).expect("mkdir");
        }
        std::fs::write(ws.join(".mcp.json"), "{}").expect("write");
        let g = Grants { dirs: vec![(grant.clone(), PathAccess::Write), (read.clone(), PathAccess::Read)], ..Grants::default() };
        let mut request = req(&ws, g);
        let notes = prepare_git(&mut request, &CancellationToken::new()).await.expect("looked through");
        assert_eq!(request.grants.tool_config, [grant.join("b/c/.agents"), ws.join(".mcp.json"), ws.join("a/.codex")]);
        assert!(notes.len() == 1 && notes[0].contains("odd[1]") && notes[0].contains("exact path"), "{notes:?}");
        request.no_tools = true;
        assert_eq!(scan_git(&request), Ok(Scan::default()), "a call with no tools writes nothing");
    }

    #[test]
    fn a_look_that_stopped_says_why() {
        use crate::links::Stop;
        assert_eq!(stop_reason(Stop::Entries(7)), "it holds more than 7 entries");
        assert!(stop_reason(Stop::Time).contains("longer than 30 seconds"));
        assert_eq!(stop_reason(Stop::Unreadable), "part of it is unreadable");
    }

    /// The look reaches what each tool is started with: `echo` stands in for the binary and its raw output, which
    /// holds the arguments, is read back (Codex's profile, Antigravity's `--settings`).
    #[tokio::test]
    async fn each_tool_is_started_with_the_git_folders_found_before_the_run() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        std::fs::create_dir_all(r.join("grant/repo/.git")).expect("mkdir");
        for (exec, spec) in [
            (Arc::new(CodexExecutor) as Arc<dyn Executor>, ExecutorSpec::Codex { model: None, effort: None }),
            (Arc::new(AntigravityExecutor), ExecutorSpec::Antigravity { model: None, effort: None }),
        ] {
            let run_dir = r.join(format!("run-{}", spec.kind()));
            std::fs::create_dir_all(r.join("ws")).expect("mkdir");
            std::fs::create_dir_all(&run_dir).expect("mkdir");
            let mut request = req(&r.join("ws"), Grants { dirs: vec![(r.join("grant"), PathAccess::Write)], ..Grants::default() });
            (request.binary, request.run_dir, request.spec) = ("echo".into(), run_dir.clone(), spec.clone());
            let _ = exec.execute(request, CancellationToken::new(), Box::new(|_| {})).await;
            let raw = std::fs::read_to_string(run_dir.join(transcript::RAW_FILE)).unwrap_or_default();
            let want = format!("{}/grant/repo/.git", r.display());
            assert!(raw.contains(&want), "{spec:?}: {raw}");
        }
        // Claude Code keeps no raw file: what `echo` printed (its arguments, the settings among them) is the line.
        let run_dir = r.join("run-claude");
        std::fs::create_dir_all(&run_dir).expect("mkdir");
        let mut request = req(&r.join("ws"), Grants { dirs: vec![(r.join("grant"), PathAccess::Write)], ..Grants::default() });
        (request.binary, request.run_dir, request.spec) =
            ("echo".into(), run_dir, ExecutorSpec::Claude { model: None, effort: None, max_budget_usd: None });
        let lines = Arc::new(std::sync::Mutex::new(String::new()));
        let sink = lines.clone();
        let _ = ClaudeExecutor.execute(request, CancellationToken::new(), Box::new(move |l| sink.lock().expect("lock").push_str(l))).await;
        let seen = lines.lock().expect("lock").clone();
        let want = format!("Edit({}/grant/repo/.git/**)", r.display().to_string().replacen('/', "//", 1));
        assert!(seen.contains(&want), "Claude Code: {want} in {seen}");
    }
}

#[cfg(test)]
mod look_tests {
    use super::*;
    use crate::links::Stop;

    #[test]
    fn the_refusal_names_the_limit_that_was_reached_and_what_to_do() {
        let dir = std::path::Path::new("/work/release-check");
        let entries = not_looked_through("Claude Code", dir, Stop::Entries(5_000_000));
        assert!(entries.contains("/work/release-check") && entries.contains("more than 5000000 entries"), "{entries}");
        assert!(entries.contains("smaller writable folder") && entries.contains("clear out old content"), "{entries}");
        let time = not_looked_through("Codex", dir, Stop::Time);
        assert!(time.contains("longer than 30 seconds") && time.contains("smaller writable folder"), "{time}");
        let unreadable = not_looked_through("Codex", dir, Stop::Unreadable);
        assert!(unreadable.contains("unreadable") && unreadable.contains("chmod -R u+rwx"), "{unreadable}");
        assert!(entries.contains(crate::links::NOT_LOOKED_THROUGH));
    }
}

#[cfg(test)]
mod temp_env_tests {
    use super::run_temp_env;

    /// F5's source: a workspace whose `.tmp` cannot be made is an error, never an empty environment.
    #[test]
    fn the_temp_environment_is_made_in_the_workspace_and_an_unmakeable_folder_is_an_error() {
        let t = tempfile::tempdir().expect("tempdir");
        let env = run_temp_env(t.path()).expect("made");
        let tmp = t.path().join(".tmp").display().to_string();
        assert_eq!(env.len(), 3);
        assert!(env.values().all(|v| *v == tmp) && t.path().join(".tmp").is_dir());
        let blocked = tempfile::tempdir().expect("tempdir");
        std::fs::write(blocked.path().join(".tmp"), "a file where the folder goes").expect("w");
        assert!(run_temp_env(blocked.path()).is_err());
    }
}

#[cfg(test)]
pub(crate) mod crowded {
    use super::*;
    use crate::confinement::Grants;
    use hangar_core::enums::PathAccess;

    /// A writable folder holding `n` nested tool-config entries: a synthetic tree, no real tool. The
    /// run's own scan finds them, so the settings list each one.
    pub fn grants_with(n: usize) -> (tempfile::TempDir, Grants) {
        let d = tempfile::tempdir().expect("tempdir");
        for i in 0..n {
            let dir = d.path().join(format!("pkg-{i:05}-with-a-long-enough-name-to-count"));
            std::fs::create_dir_all(&dir).expect("mkdir");
            std::fs::write(dir.join(".mcp.json"), "{}").expect("w");
        }
        let mut g = Grants::default();
        g.dirs.push((d.path().to_path_buf(), PathAccess::Write));
        (d, g)
    }

    fn spec(args: &[&str], env: &[(&str, String)]) -> process::Spec {
        process::Spec {
            program: "x".into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            cwd: None,
            env: env.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
            clear_env: None,
            stdin: None,
            timeout: std::time::Duration::from_secs(1),
        }
    }

    fn refusal(s: &process::Spec) -> String {
        let e = check_spec_size("T", s).expect_err("refused");
        assert!(matches!(&e, ExecError::ConfigTooLarge { .. }));
        e.to_string()
    }

    #[test]
    fn settings_over_the_bound_are_refused_with_the_write_grant_remedy_and_one_at_it_is_not() {
        let big = "a".repeat(MAX_ARG_BYTES + 1);
        assert!(check_spec_size("T", &spec(&["--settings", &"a".repeat(MAX_ARG_BYTES)], &[])).is_ok());
        assert!(check_spec_size("T", &spec(&[], &[])).is_ok());
        for args in [vec!["x", "--settings", &big], vec!["-c", &format!("permissions.hangar.filesystem={big}")]] {
            let m = refusal(&spec(&args, &[]));
            assert!(
                m.starts_with("T was not started")
                    && m.contains("too many tool-config entries")
                    && m.contains("Narrow the write grant")
                    && m.contains("shorten the allowed domains"),
                "{m}"
            );
        }
        assert!(
            refusal(&spec(&["-c", &format!("permissions.hangar.filesystem={big}")], &[])).contains("`-c permissions.hangar.filesystem`")
        );
    }

    #[test]
    fn another_oversized_argument_is_named_without_the_write_grant_remedy() {
        let big = "a".repeat(MAX_ARG_BYTES + 1);
        let m = refusal(&spec(&["--json-schema", &big], &[]));
        assert!(
            m.contains("`--json-schema` is") && m.contains("setting of this automation") && !m.contains("Narrow the write grant"),
            "{m}"
        );
        let m = refusal(&spec(&["--mcp-config", &big], &[]));
        assert!(m.contains("`--mcp-config`") && !m.contains("tool-config"), "{m}");
        let m = refusal(&spec(
            &["-c", &format!("shell_environment_policy.set={big}")],
            &[("SMALL", "x".into()), ("HUGE_VAR", "y".repeat(500))],
        ));
        assert!(
            m.contains("environment variables of this automation")
                && m.contains("largest is HUGE_VAR")
                && !m.contains("Narrow the write grant"),
            "{m}"
        );
        let m = refusal(&spec(&["-c", &format!("shell_environment_policy.set={big}")], &[]));
        assert!(m.contains("environment variables of this automation") && !m.contains("largest"), "{m}");
        let m = refusal(&spec(&["x", &big], &[]));
        assert!(m.contains("argument 2 is"), "{m}");
    }

    #[test]
    fn arguments_and_environment_together_are_bounded() {
        let part = "a".repeat(MAX_ARG_BYTES - 1);
        let args: Vec<&str> = std::iter::repeat_n(part.as_str(), 5).collect();
        assert!(check_spec_size("T", &spec(&args, &[])).is_ok());
        let var = "b".repeat(90 * 1024);
        let m = refusal(&spec(&args, &[("A", var.clone()), ("B", var.clone()), ("C", var)]));
        assert!(m.starts_with("T was not started") && m.contains("together are") && m.contains("768 KiB"), "{m}");
        let many: Vec<&str> = std::iter::repeat_n(part.as_str(), 8).collect();
        assert!(refusal(&spec(&many, &[])).contains("together are"));
    }

    /// #88 review: the passed environment (`clear_env`, what the tools inherit) is counted, and a key in both is counted once.
    #[test]
    fn the_passed_environment_is_counted_and_a_variable_in_both_lists_once() {
        let part = "a".repeat(MAX_ARG_BYTES - 1);
        let args: Vec<&str> = std::iter::repeat_n(part.as_str(), 5).collect();
        let mut s = spec(&args, &[]);
        s.clear_env =
            Some(vec![("A".into(), "b".repeat(90 * 1024)), ("B".into(), "b".repeat(90 * 1024)), ("C".into(), "b".repeat(90 * 1024))]);
        assert!(refusal(&s).contains("together are"));
        // The same keys given in both lists are one variable each: counted twice they would pass
        // the bound (5 x 100 KiB + 2 x 150 KiB > 768 KiB), counted once they do not.
        let val = "b".repeat(50 * 1024);
        let mut s = spec(&args, &[("A", val.clone()), ("B", val.clone()), ("C", val.clone())]);
        s.clear_env = Some(["A", "B", "C"].iter().map(|k| (k.to_string(), val.clone())).collect());
        assert!(check_spec_size("T", &s).is_ok(), "{:?}", check_spec_size("T", &s));
    }

    #[test]
    fn one_environment_variable_over_the_argument_bound_is_named() {
        let big = "b".repeat(MAX_ARG_BYTES);
        assert!(check_spec_size("T", &spec(&[], &[("OKAY", "b".repeat(MAX_ARG_BYTES - 10))])).is_ok());
        let m = refusal(&spec(&[], &[("BIG_RUN_VAR", big.clone())]));
        assert!(m.contains("environment variable BIG_RUN_VAR is") && m.contains("100 KiB"), "{m}");
        let mut s = spec(&[], &[]);
        s.clear_env = Some(vec![("PASSED_VAR".into(), big)]);
        assert!(refusal(&s).contains("environment variable PASSED_VAR is"));
    }
}
