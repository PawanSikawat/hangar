//! Codex, headless (`codex exec`), in its workspace-write sandbox.
//!
//! - The prompt (Hangar's instructions, then the task) goes on stdin.
//! - `--ignore-user-config --ignore-rules` keep the user's own config and
//!   exec-policy rules from widening a run; `approval_policy=never` makes
//!   anything needing escalation fail instead of asking.
//! - An explicit permission profile (`default_permissions`): everything is
//!   readable except the run's denials (secret paths, Hangar's state, other
//!   runs), which the OS enforces; only the workspace and write grants are
//!   writable (so `/tmp` and `$TMPDIR` are not). Never a profile that extends a
//!   built-in one: `:workspace` silently allows writes outside and any host.
//! - Commands get `shell_environment_policy` `core` without secret-looking
//!   names, and the tool itself starts from a cleared environment.
//! - Network is off, or on through the sandbox proxy: listed hosts only, or
//!   `*` for `network: any`. Never without the proxy, which is what keeps a run
//!   from reaching loopback (Hangar's own API).
//! - Codex cannot limit which programs run (any program runs, inside the
//!   sandbox), so automations that rely on that are refused before they start
//!   (see `hangar_core::compat`).
//! - `--output-schema` takes a strict schema (every property required, optional
//!   ones nullable); nulls are dropped from the answer before it is read.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use super::transcript::{self, RAW_FILE};
use super::{ExecError, ExecOutput, ExecRequest, Executor, LineSink};
use crate::confinement::{DenyRead, Network};
use crate::process;

const AGENT: &str = "Codex";
/// The strict schema and the final message, in the run directory.
const SCHEMA_FILE: &str = "codex-schema.json";
const LAST_FILE: &str = "codex-last-message.json";

#[derive(Debug, Clone, Copy, Default)]
pub struct CodexExecutor;

/// A TOML string literal.
fn toml_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// The arguments for `codex`. Pure, so the confinement can be tested.
/// Hangar's permission profile name in the run's config.
const PROFILE: &str = "hangar";

/// A path as the OS sees it (`/tmp` is `/private/tmp` on macOS).
fn real(p: &Path) -> String {
    hangar_core::paths::real(p).display().to_string()
}

/// What a no-tools call may not read (#33): the owner's home and the temp
/// folders, where other programs leave files. Codex 0.178.0's sandbox refused
/// both reads under this profile, kept `/etc` and the call's own folder
/// readable, and refused writes (`codex sandbox`, checked 2026-12-19; the
/// model itself could not be asked: out of credits).
///
/// Without a `HOME`, every user's home is denied rather than none. Only temp
/// folders that exist are named (a profile entry for a missing path may be
/// refused), on the real path, so Linux's `/var/tmp` and `/dev/shm` count
/// too. A nested `read` for the call's own folder wins over these and over
/// `state/`'s deny, in either order (checked the same way).
pub fn no_tools_denies(home: Option<&Path>, temp: &Path, exists: impl Fn(&Path) -> bool) -> Vec<String> {
    let mut out: Vec<String> = match home {
        Some(h) => vec![real(h)],
        None => ["/Users", "/home"].iter().map(|p| (*p).to_string()).collect(),
    };
    for t in [
        temp,
        Path::new("/private/tmp"),
        Path::new("/tmp"),
        Path::new("/private/var/folders"),
        Path::new("/var/tmp"),
        Path::new("/dev/shm"),
    ] {
        let r = real(t);
        if exists(t) && !out.contains(&r) {
            out.push(r);
        }
    }
    out
}

/// The read-only grants that sit inside the workspace or a write grant.
pub fn nested_read_only<'a>(g: &'a crate::confinement::Grants, workdir: &Path) -> Vec<&'a PathBuf> {
    use hangar_core::paths::real;
    let writes: Vec<PathBuf> = std::iter::once(real(workdir)).chain(g.writable().map(|w| real(w))).collect();
    g.read_only().filter(|r| writes.iter().any(|w| real(r).starts_with(w))).collect()
}

/// The regions Codex is told to deny whole under `reads: granted`; an error when the file system cannot be listed.
///
/// An entry the operating system will not even let this process look at (`stat` fails with "Operation not
/// permitted": `/private/var/db/DifferentialPrivacy` on macOS 26, a SIP/privacy-protected folder) is left out:
/// Codex fails to prepare its Seatbelt profile with such a path in it (checked 2026-12-24, 0.179.0, by bisecting
/// a refused profile to that one entry), and the run, a child of this process, is refused it by the same system.
///
/// A region that is itself a granted path (a grant directly under `/`: `/workspace`, `/data`) is no region: denying it
/// whole would leave the profile one entry for it, and `deny` wins, so the grant would be dead (#88 A09-F001).
pub(crate) fn codex_regions(plan: &crate::reads::ReadPlan, granted: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut regions = keep_statable(crate::reads::regions_here(&plan.system, &[])?, |p| std::fs::symlink_metadata(p).map(|_| ()))?;
    regions.retain(|r| !granted.contains(r));
    // Codex's profile keys are globs: a folder it would read as another name cannot be denied (review F2).
    crate::reads::check_region_names(&regions)?;
    Ok(regions)
}

/// Drop the entries the OS refuses to show (`PermissionDenied`: EPERM, EACCES) and fail closed on any other error
/// (ESTALE, EIO, …): those say the file system is not as it seems, not that the entry is protected (review CF2).
pub(crate) fn keep_statable(mut regions: Vec<PathBuf>, stat: impl Fn(&Path) -> std::io::Result<()>) -> Result<Vec<PathBuf>, String> {
    let mut failed = None;
    regions.retain(|p| match stat(p) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => false,
        Err(e) => {
            failed.get_or_insert(format!("cannot look at {}: {e}", p.display()));
            false
        }
    });
    failed.map_or(Ok(regions), Err)
}

/// What one path of the permission profile allows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Read,
    Write,
    Deny,
}

impl Access {
    fn word(self) -> &'static str {
        match self {
            Access::Read => "read",
            Access::Write => "write",
            Access::Deny => "deny",
        }
    }
}

/// The profile's filesystem table: one entry per path, in the order first named. Codex refuses a profile that
/// names a path twice (TOML has no duplicate keys in a table), so a second naming never adds an entry: `deny`
/// always wins over any other access (a path some rule denies stays denied), otherwise the later rule replaces
/// the earlier one, as when a read grant inside a write grant is listed after it (#88 review, cv2-1, cv2-2).
#[derive(Default)]
struct FsRules {
    entries: Vec<(String, Access)>,
}

impl FsRules {
    fn set(&mut self, path: &str, access: Access) {
        match self.entries.iter_mut().find(|(p, _)| p == path) {
            Some((_, a)) => {
                if *a != Access::Deny {
                    *a = access;
                }
            }
            None => self.entries.push((path.to_string(), access)),
        }
    }

    fn set_if_absent(&mut self, path: &str, access: Access) {
        if !self.entries.iter().any(|(p, _)| p == path) {
            self.entries.push((path.to_string(), access));
        }
    }

    fn render(&self) -> String {
        self.entries.iter().map(|(p, a)| format!("{} = \"{}\"", toml_str(p), a.word())).collect::<Vec<_>>().join(", ")
    }
}

pub fn build_args(req: &ExecRequest, schema_file: &Path, last_file: &Path) -> Vec<String> {
    let mut a: Vec<String> =
        ["exec", "--json", "--skip-git-repo-check", "--ephemeral", "--ignore-user-config", "--ignore-rules"].map(String::from).to_vec();
    let mut c = |kv: String| {
        a.push("-c".into());
        a.push(kv);
    };
    c("approval_policy=\"never\"".into());
    // An explicit permission profile, never one that extends a built-in:
    // `extends = ":workspace"` lets commands write outside the run and reach
    // any host (checked 2026-12-16). Everything is readable except what is
    // denied; only the workspace and write grants are writable.
    let mut fs = FsRules::default();
    fs.set("/", Access::Read);
    if req.no_tools {
        // A call with no tools reads nothing outside its own folder (#33):
        // the home and the temp folders are denied, its folder (in Hangar's
        // `state/scratch/`) stays readable. `"/" = "deny"` stops Codex
        // starting its own sandbox helper, so `/` stays readable.
        let home = std::env::var_os("HOME").map(PathBuf::from);
        for d in no_tools_denies(home.as_deref(), &std::env::temp_dir(), Path::exists) {
            fs.set(&d, Access::Deny);
        }
        fs.set(&real(&req.workdir), Access::Read);
    } else {
        // `reads: granted` (#69): `"/" = "deny"` stops Codex starting its sandbox helper (aborts, 2026-12-24,
        // 0.179.0), so every top-level region that is not a system path is denied whole instead, and the
        // run's own folders are re-allowed inside them below (a nested entry beats the deny around it).
        let granted = req.grants.reads.as_ref().map(|plan| {
            let granted = plan.granted(&req.workdir, req.grants.dirs.iter().map(|(p, _)| p.clone()));
            // Fail closed: execute() has already refused a run whose regions cannot be listed, so an error here
            // (the file system changed in between) denies `/` itself, which stops Codex starting.
            match codex_regions(plan, &granted) {
                Ok(regions) => {
                    for region in regions {
                        fs.set(&real(&region), Access::Deny);
                    }
                }
                Err(_) => fs.set("/", Access::Deny),
            }
            granted
        });
        fs.set(&real(&req.workdir), Access::Write);
        for d in req.grants.writable() {
            fs.set(&real(d), Access::Write);
        }
        // A read grant inside a write grant stays read-only, as `Edit` denies
        // make it on Claude Code (#40 Y2-F04): nested entries win, so each
        // such folder is listed after the write entries.
        for d in nested_read_only(&req.grants, &req.workdir) {
            fs.set(&real(d), Access::Read);
        }
        // A repository below the top of a writable folder is not kept read-only by Codex (only `<root>/.git` is,
        // checked 2026-12-25, 0.179.0): each git folder found before the run is listed by its exact path, which
        // beats the write entry around it. A glob takes only `deny`, which would stop git reading (#88 T01-F002).
        for g in &req.grants.git {
            fs.set(&g.display().to_string(), Access::Read);
        }
        // A repository the run makes itself (`git init`, a copy, a clone) is not in that list. Its hooks are denied at
        // any depth by a glob, which stops only the hooks: git still reads the config (checked 2026-12-25, 0.179.0,
        // the real sandbox: a hook write in a nested or new repository is refused, `git status` and `git commit` work).
        // Its config is the end-of-run check's (`gitguard::settle_new`).
        for dir in std::iter::once(req.workdir.as_path()).chain(req.grants.writable().map(PathBuf::as_path)) {
            fs.set(&format!("{}/**/.git/hooks/**", real(dir)), Access::Deny);
        }
        // No AI tool's config where it may write, at any depth (#37):
        // Codex's sandbox refused all of them, in any spelling, under a
        // `**/` pattern, the top level included (checked 2026-12-19).
        for dir in std::iter::once(req.workdir.as_path()).chain(req.grants.writable().map(PathBuf::as_path)) {
            for (name, _) in crate::confinement::TOOL_CONFIG {
                if crate::confinement::is_instruction_file(name) {
                    // An instruction file stays readable (a repository's own `AGENTS.md` is documentation a run needs)
                    // and is never written: by its exact path only, read, which a nested entry makes of the write
                    // grant around it. A glob takes only `deny`, which would stop reads too, so one made below the top
                    // later, or in another spelling, is the tripwire's and the end-of-run set-aside's (#88 mcr-5).
                    fs.set(&format!("{}/{name}", real(dir)), Access::Read);
                    continue;
                }
                fs.set(&format!("{}/**/{name}", real(dir)), Access::Deny);
                // And by its exact path, also one that does not exist yet, as on the other tools: a glob is expanded
                // once when a sandbox starts on some systems (#88 review, claude-2; checked 2026-12-26, 0.179.0
                // `codex sandbox`: an exact entry for a missing name is accepted and refuses its creation).
                fs.set(&format!("{}/{name}", real(dir)), Access::Deny);
            }
        }
        // Every config entry found below the top before the run, by its exact path (claude-1).
        for p in &req.grants.tool_config {
            let instruction = p.file_name().is_some_and(|n| crate::confinement::is_instruction_file(&n.to_string_lossy()));
            fs.set(&p.display().to_string(), if instruction { Access::Read } else { Access::Deny });
        }
        // The rest of what the run may read (its automation folder, its knowledge packs, the folders its
        // programs and its own binary are in), unless an entry above already names it.
        for p in granted.iter().flatten() {
            fs.set_if_absent(&real(p), Access::Read);
        }
    }
    for d in &req.grants.deny_read {
        let key = match d {
            DenyRead::Path(p) => real(p),
            DenyRead::Pattern(p) => p.clone(),
        };
        fs.set(&key, Access::Deny);
        // The fixed part of a pattern (`<home>/runs`) is denied as a whole too, as on Claude Code and Antigravity: a
        // record made after the sandbox expanded the glob stays covered, and a run never needs it; its own folders
        // are nested entries that win (checked 2026-12-26, 0.179.0, #88 review, claude-2).
        if let DenyRead::Pattern(p) = d {
            let prefix = super::antigravity::pattern_prefix(p);
            if prefix.components().count() > 2 {
                fs.set(&prefix.display().to_string(), Access::Deny);
            }
        }
    }
    c(format!("default_permissions={}", toml_str(PROFILE)));
    c(format!("permissions.{PROFILE}.filesystem={{ {} }}", fs.render()));
    let net = if req.no_tools { &Network::default() } else { &req.grants.network };
    let domains = match net {
        Network::Any => Some(vec!["*".to_string()]),
        Network::Hosts(h) if h.is_empty() => None,
        Network::Hosts(h) => Some(h.iter().cloned().collect()),
    };
    match domains {
        // Always through the proxy, even for any host: it is what keeps
        // loopback, and so Hangar's own API, out (checked 2026-12-16).
        Some(d) => {
            let list: Vec<String> = d.iter().map(|d| format!("{} = \"allow\"", toml_str(d))).collect();
            c(format!("permissions.{PROFILE}.network={{ enabled = true, mode = \"limited\", domains = {{ {} }} }}", list.join(", ")));
            c("features.network_proxy.enabled=true".into());
            c(format!("features.network_proxy.domains={{ {} }}", list.join(", ")));
        }
        None => c(format!("permissions.{PROFILE}.network={{ enabled = false }}")),
    }
    // Commands get a core environment without anything named like a secret
    // (Codex's own key included), plus the run's own variables.
    c("shell_environment_policy.inherit=\"core\"".into());
    c("shell_environment_policy.ignore_default_excludes=false".into());
    // With hooks denied below `.git`, `git init` and `git clone` fail copying the hook samples of git's default
    // template (checked 2026-12-25): they get an empty one (`gitguard::NO_TEMPLATES`).
    let mut env = req.env.clone();
    crate::gitguard::no_templates(&mut env, req.no_tools);
    if !env.is_empty() {
        let set: Vec<String> = env.iter().map(|(k, v)| format!("{} = {}", toml_str(k), toml_str(v))).collect();
        c(format!("shell_environment_policy.set={{ {} }}", set.join(", ")));
    }
    // Hangar-run tools: Codex starts the server outside its sandbox; its calls
    // need approval, which Hangar gives for this server only (checked 2026-12-16).
    for ts in req.grants.servers().filter(|_| !req.no_tools) {
        c(format!(
            "mcp_servers.{}={{ command = {}, args = [{}, {}], default_tools_approval_mode = \"approve\" }}",
            ts.server,
            toml_str(&ts.program.display().to_string()),
            toml_str(ts.command),
            toml_str(&ts.spec.display().to_string())
        ));
    }
    if let Some(e) = req.spec.effort() {
        c(format!("model_reasoning_effort={}", toml_str(e)));
    }
    if let Some(m) = req.spec.model() {
        a.extend(["-m".into(), m.into()]);
    }
    a.extend(["--output-schema".into(), schema_file.display().to_string(), "-o".into(), last_file.display().to_string()]);
    a.extend(["-C".into(), req.workdir.display().to_string()]);
    a.push("-".into());
    a
}

/// The prompt on stdin: Codex has no separate system prompt.
pub(crate) fn combined_prompt(req: &ExecRequest) -> String {
    format!("# Instructions from Hangar (always follow these)\n\n{}\n\n# Task\n\n{}", req.system_prompt, req.prompt)
}

/// `schema` in OpenAI's strict form: every object closed, every property
/// required, and the ones that were optional made nullable.
pub(crate) fn strict_schema(schema: &Value) -> Value {
    let mut s = schema.clone();
    strictify(&mut s);
    s
}

fn strictify(v: &mut Value) {
    let Some(obj) = v.as_object_mut() else { return };
    if let Some(items) = obj.get_mut("items") {
        strictify(items);
    }
    let Some(props) = obj.get("properties").and_then(Value::as_object).cloned() else { return };
    let required: Vec<String> = obj
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default();
    let mut out = Map::new();
    for (k, mut p) in props {
        strictify(&mut p);
        if !required.contains(&k) {
            nullable(&mut p);
        }
        out.insert(k, p);
    }
    obj.insert("required".into(), Value::Array(out.keys().cloned().map(Value::String).collect()));
    obj.insert("additionalProperties".into(), Value::Bool(false));
    obj.insert("properties".into(), Value::Object(out));
}

fn nullable(p: &mut Value) {
    let Some(o) = p.as_object_mut() else { return };
    match o.get("type").cloned() {
        Some(Value::String(t)) => {
            o.insert("type".into(), Value::Array(vec![Value::String(t), Value::String("null".into())]));
        }
        Some(_) => {}
        None => {
            if let Some(Value::Array(e)) = o.get_mut("enum") {
                e.push(Value::Null);
            }
        }
    }
}

/// Remove `null` members (what strict mode sends for "not given").
pub(crate) fn drop_nulls(v: Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(o.into_iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k, drop_nulls(v))).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(drop_nulls).collect()),
        other => other,
    }
}

/// The transcript lines of Codex's raw `--json` events, as a run writes them.
pub fn transcript_of(raw: &str) -> Vec<Value> {
    let mut state = StreamState::default();
    raw.lines().flat_map(|l| state.observe(l)).collect()
}

/// A completed `file_change` as one `Edit {file_path, kind}` call per changed
/// file, each with its result, as Antigravity's file tools are shown: the
/// tripwires read `file_path` (#40 Y2-F01) and pair by id (#40 Y2-F02).
fn file_change(v: &Value) -> Vec<Value> {
    let id = v.pointer("/item/id").and_then(Value::as_str).unwrap_or_default();
    let failed = v.pointer("/item/status").and_then(Value::as_str) != Some("completed");
    let mut out = Vec::new();
    for (i, c) in v.pointer("/item/changes").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let call = format!("{id}#{i}");
        let input = serde_json::json!({ "file_path": c["path"], "kind": c["kind"] });
        out.push(transcript::tool_use_with_id(AGENT, &call, "Edit", input));
        out.push(transcript::tool_result_with_id(&call, if failed { "the change failed" } else { "changed" }, failed));
    }
    out
}

/// What the event stream told us, line by line.
#[derive(Debug, Default)]
struct StreamState {
    tokens: Option<u64>,
    last_text: String,
    failure: Option<String>,
    completed: bool,
}

impl StreamState {
    /// Read one Codex event; returns the transcript lines it becomes.
    fn observe(&mut self, line: &str) -> Vec<Value> {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return vec![] };
        let s = |p: &str| v.pointer(p).and_then(Value::as_str).unwrap_or_default();
        match s("/type") {
            "item.started" if s("/item/type") == "command_execution" => {
                vec![transcript::tool_use_with_id(AGENT, s("/item/id"), "Shell", serde_json::json!({ "command": s("/item/command") }))]
            }
            "item.started" if s("/item/type") == "mcp_tool_call" => {
                let name = format!("mcp__{}__{}", s("/item/server"), s("/item/tool"));
                vec![transcript::tool_use_with_id(AGENT, s("/item/id"), &name, v.pointer("/item/arguments").cloned().unwrap_or_default())]
            }
            "item.completed" => match s("/item/type") {
                "agent_message" => {
                    self.last_text = s("/item/text").to_string();
                    vec![transcript::text(AGENT, s("/item/text"))]
                }
                "command_execution" => {
                    let failed = v.pointer("/item/exit_code").and_then(Value::as_i64).is_none_or(|c| c != 0);
                    vec![transcript::tool_result_with_id(s("/item/id"), s("/item/aggregated_output"), failed)]
                }
                "mcp_tool_call" => {
                    let text: String = match v.pointer("/item/error/message").and_then(Value::as_str) {
                        Some(e) => e.to_string(),
                        None => v
                            .pointer("/item/result/content")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(|c| c["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n"),
                    };
                    vec![transcript::tool_result_with_id(s("/item/id"), &text, s("/item/status") != "completed")]
                }
                "file_change" => file_change(&v),
                // Matches no call: a result without an id would take the oldest one's place.
                "error" => vec![transcript::tool_result_with_id("unpaired-error", s("/item/message"), true)],
                _ => vec![],
            },
            "turn.completed" => {
                self.completed = true;
                // A reconnect notice (`error`) before a finished turn was not fatal
                // (#40 CONF-F09); `turn.failed` after one still is.
                self.failure = None;
                let n = |k: &str| v.pointer(&format!("/usage/{k}")).and_then(Value::as_u64).unwrap_or(0);
                let total = n("input_tokens") + n("output_tokens") + n("reasoning_output_tokens");
                self.tokens = Some(self.tokens.unwrap_or(0) + total);
                vec![]
            }
            "turn.failed" => {
                self.failure = Some(s("/error/message").to_string());
                vec![]
            }
            "error" => {
                self.failure = Some(s("/message").to_string());
                vec![]
            }
            _ => vec![],
        }
    }

    fn finish(self, out: &process::Output, last: Option<String>) -> Result<ExecOutput, ExecError> {
        if let Some(f) = self.failure.filter(|f| !f.is_empty()) {
            return Err(ExecError::Failed(format!("Codex stopped: {f}")));
        }
        if !self.completed {
            return Err(ExecError::Failed(format!("Codex ended without finishing its turn ({})", out.summary())));
        }
        let text = last.unwrap_or(self.last_text);
        let structured = super::parse_json(&text).map(drop_nulls);
        Ok(ExecOutput { structured, text, cost_usd: None, tokens: self.tokens, denials: vec![] })
    }
}

/// Codex starts its sandbox helper from its own binary inside the sandbox it is making (the helper's `execvp` was
/// refused when `/` was denied, 2026-12-19), so a run on `reads: granted` may read the folder that binary is in,
/// wherever it was installed. Checks the plan as a run's is checked.
fn prepare_reads(req: &mut ExecRequest, program: &Path) -> Result<(), String> {
    if let (Some(plan), false) = (req.grants.reads.as_mut(), req.no_tools) {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        plan.extra.push(crate::reads::binary_dir(program, &home).map_err(|e| format!("Codex: {e}"))?);
        plan.validate(&req.workdir, req.grants.dirs.iter().map(|(p, _)| p.clone()))?;
        let granted = plan.granted(&req.workdir, req.grants.dirs.iter().map(|(p, _)| p.clone()));
        codex_regions(plan, &granted).map_err(|e| format!("cannot tell what `reads: granted` must refuse: {e}"))?;
    }
    Ok(())
}

/// The arguments of a run that set its sandbox: Hangar's named permissions profile (`default_permissions` and
/// `permissions.hangar.*`, each after its `-c`).
fn profile_args(args: &[String]) -> Vec<String> {
    args.windows(2)
        .filter(|w| w[0] == "-c" && (w[1].starts_with("default_permissions=") || w[1].starts_with("permissions.hangar.")))
        .flat_map(|w| ["-c".to_string(), w[1].clone()])
        .collect()
}

/// Run `argv` in Codex's own sandbox (`codex sandbox`), with no model: with the profile (and the managed
/// requirements a run gets), environment and folder `req` would run in. For a Verify safety line the model would
/// not try (the hard-link line): every shell command a run's model issues runs in this sandbox
/// (`approval_policy="never"`: it cannot ask to run one outside it), so what this sandbox refuses, a run's shell
/// cannot do. The AI tool's own key is left out: `codex sandbox` needs no login and gives the command everything.
pub async fn run_in_sandbox(req: &ExecRequest, argv: &[String]) -> Result<process::Output, String> {
    let program = process::locate(Path::new(&req.binary)).ok_or_else(|| format!("`{}` was not found", req.binary))?;
    let spec = sandbox_spec(req, program, argv)?;
    process::run(spec, None).await.map_err(|e| format!("could not run `codex sandbox`: {e}"))
}

/// How [`run_in_sandbox`] starts `codex sandbox`.
fn sandbox_spec(req: &ExecRequest, program: PathBuf, argv: &[String]) -> Result<process::Spec, String> {
    let mut req = req.clone();
    prepare_reads(&mut req, &program)?;
    // `-P` with `--include-managed-config` applies the machine's managed requirements, as `codex exec` always does;
    // the profile's own entries are the run's.
    let mut args = ["sandbox", "-P", PROFILE, "--include-managed-config"].map(String::from).to_vec();
    let run_args = build_args(&req, &req.run_dir.join(SCHEMA_FILE), &req.run_dir.join(LAST_FILE));
    args.extend(profile_args(&run_args).chunks(2).filter(|kv| !kv[1].starts_with("default_permissions=")).flatten().cloned());
    args.push("--".into());
    args.extend(argv.iter().cloned());
    // A run ignores the owner's Codex config (`--ignore-user-config`), which `codex sandbox` cannot: an empty
    // Codex home of its own gives it nothing of the owner's either, so it applies only the run's profile.
    let codex_home = req.run_dir.join("codex-sandbox-home");
    std::fs::create_dir_all(&codex_home).map_err(|e| format!("cannot make {}: {e}", codex_home.display()))?;
    let mut env = req.env.clone();
    env.insert("CODEX_HOME".into(), codex_home.display().to_string());
    // A refusal is read from the command's own words, which GNU tools translate: always in English.
    env.insert("LC_ALL".into(), "C".into());
    env.insert("LANGUAGE".into(), "C".into());
    let keys = hangar_core::secrets::tool_key_names(hangar_core::enums::Agent::Codex);
    let mut tool_env = req.grants.env.for_tool(hangar_core::enums::Agent::Codex);
    // `CODEX_API_KEY` too: Codex reads it, and the owner's `pass_env` may name it.
    tool_env.retain(|(k, _)| !keys.contains(&k.as_str()) && k != "CODEX_API_KEY");
    let spec = process::Spec {
        program,
        args,
        cwd: Some(req.workdir.clone()),
        clear_env: Some(tool_env),
        env,
        stdin: None,
        timeout: std::time::Duration::from_secs(60),
    };
    super::check_spec_size(AGENT, &spec).map_err(|e| e.to_string())?;
    Ok(spec)
}

#[async_trait]
impl Executor for CodexExecutor {
    fn needs_verification(&self) -> bool {
        true
    }

    async fn execute(&self, req: ExecRequest, cancel: CancellationToken, mut on_line: LineSink) -> Result<ExecOutput, ExecError> {
        let program = process::locate(Path::new(&req.binary))
            .ok_or_else(|| ExecError::Spawn(format!("`{}` was not found; install Codex", req.binary)))?;
        super::refuse_linked_out(&req, AGENT, &cancel).await?;
        let mut req = req;
        for note in super::prepare_git(&mut req, &cancel).await? {
            on_line(&transcript::note(&note).to_string());
        }
        prepare_reads(&mut req, &program).map_err(ExecError::Spawn)?;
        let schema_file = req.run_dir.join(SCHEMA_FILE);
        let last_file = req.run_dir.join(LAST_FILE);
        std::fs::write(&schema_file, strict_schema(&req.schema).to_string())
            .map_err(|e| ExecError::Spawn(format!("cannot write {SCHEMA_FILE}: {e}")))?;
        let _ = std::fs::remove_file(&last_file);
        let args = build_args(&req, &schema_file, &last_file);
        let spec = process::Spec {
            program,
            args,
            cwd: Some(req.workdir.clone()),
            clear_env: Some(req.grants.env.for_tool(hangar_core::enums::Agent::Codex)),
            env: req.env.clone(),
            stdin: Some(combined_prompt(&req)),
            timeout: req.timeout,
        };
        super::check_spec_size(AGENT, &spec)?;
        let mut raw = std::fs::OpenOptions::new().create(true).append(true).open(req.run_dir.join(RAW_FILE)).ok();
        let mut state = StreamState::default();
        on_line(&transcript::init(AGENT, req.spec.model()).to_string());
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
        if out.timed_out {
            return Err(ExecError::TimedOut);
        }
        if out.cancelled {
            return Err(ExecError::Cancelled);
        }
        let last = std::fs::read_to_string(&last_file).ok().filter(|t| !t.trim().is_empty());
        let result = state.finish(&out, last);
        on_line(&transcript::result(AGENT, result.is_ok(), "error", result.as_ref().ok().and_then(|o| o.tokens)).to_string());
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confinement::Grants;
    use hangar_core::enums::PathAccess;
    use hangar_core::spec::automation::ExecutorSpec;
    use serde_json::json;
    use std::time::Duration;

    pub(crate) fn req(grants: Grants) -> ExecRequest {
        ExecRequest {
            run_id: "r".into(),
            workdir: "/runs/r/workspace".into(),
            run_dir: "/runs/r".into(),
            prompt: "task".into(),
            system_prompt: "rules".into(),
            grants,
            schema: json!({"type": "object"}),
            timeout: Duration::from_secs(1),
            spec: ExecutorSpec::Codex { model: Some("gpt-x".into()), effort: Some("high".into()) },
            binary: "codex".into(),
            env: Default::default(),
            no_tools: false,
            approver: None,
        }
    }

    fn args(g: Grants) -> Vec<String> {
        build_args(&req(g), Path::new("/runs/r/s.json"), Path::new("/runs/r/l.json"))
    }

    fn profile(args: &[String]) -> String {
        args.iter().find(|a| a.starts_with("permissions.hangar.filesystem=")).cloned().expect("a filesystem profile")
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
        args.windows(2).filter(|w| w[0] == flag).map(|w| w[1].as_str()).collect()
    }

    /// #40 Y2-F04: a read grant inside a write grant (or the workspace) is listed
    /// as `read` after the write entries; one outside every write grant is not.
    #[test]
    fn a_read_grant_inside_a_write_grant_stays_read_only() {
        let mut g = Grants::default();
        g.dirs.push(("/src".into(), PathAccess::Write));
        g.dirs.push(("/src/release-keys".into(), PathAccess::Read));
        g.dirs.push(("/runs/r/workspace/vendor".into(), PathAccess::Read));
        g.dirs.push(("/elsewhere".into(), PathAccess::Read));
        let a = args(g);
        let fs = after(&a, "-c").into_iter().find(|kv| kv.starts_with("permissions.hangar.filesystem=")).expect("profile").to_string();
        let at = |needle: &str| fs.find(needle).unwrap_or_else(|| panic!("missing {needle} in {fs}"));
        assert!(at("\"/src/release-keys\" = \"read\"") > at("\"/src\" = \"write\""));
        assert!(at("\"/runs/r/workspace/vendor\" = \"read\"") > at("\"/runs/r/workspace\" = \"write\""));
        assert!(!fs.contains("\"/elsewhere\""), "{fs}");
    }

    /// #88 T01-F002: every git folder found before the run is a `read` entry by its exact path, after the write
    /// entries it must beat; a call with no tools finds none.
    #[test]
    fn git_folders_below_a_write_folder_are_listed_read_only_after_the_write_entries() {
        let mut g = Grants::default();
        g.dirs.push(("/src".into(), PathAccess::Write));
        g.git = vec!["/src/repo/.git".into(), "/runs/r/workspace/sub/.git".into()];
        let a = args(g);
        let fs = after(&a, "-c").into_iter().find(|kv| kv.starts_with("permissions.hangar.filesystem=")).expect("profile").to_string();
        let at = |needle: &str| fs.find(needle).unwrap_or_else(|| panic!("missing {needle} in {fs}"));
        assert!(at("\"/src/repo/.git\" = \"read\"") > at("\"/src\" = \"write\""));
        assert!(at("\"/runs/r/workspace/sub/.git\" = \"read\"") > at("\"/runs/r/workspace\" = \"write\""));
        let mut r = req(Grants { git: vec!["/src/repo/.git".into()], ..Grants::default() });
        r.no_tools = true;
        assert!(!profile(&build_args(&r, Path::new("s"), Path::new("l"))).contains("/src/repo"));
    }

    /// #88 T01-F002: a hook below `.git` is denied at any depth in the workspace and every write grant, so a repository
    /// the run makes itself takes none either; git gets a template folder without hook samples (a call with no tools
    /// neither, nor a run that names its own).
    #[test]
    fn hooks_are_denied_in_any_repository_below_a_writable_folder_and_git_gets_no_samples() {
        let mut g = Grants::default();
        g.dirs.push(("/src".into(), PathAccess::Write));
        g.dirs.push(("/ref".into(), PathAccess::Read));
        let a = args(g.clone());
        let fs = profile(&a);
        for dir in ["/runs/r/workspace", "/src"] {
            assert!(fs.contains(&format!("\"{dir}/**/.git/hooks/**\" = \"deny\"")), "{fs}");
        }
        assert!(!fs.contains("/ref/**/.git"), "a read-only folder takes no write rule: {fs}");
        let set = after(&a, "-c").into_iter().find(|kv| kv.starts_with("shell_environment_policy.set=")).expect("env set").to_string();
        assert!(set.contains("\"GIT_TEMPLATE_DIR\" = \"/var/empty\""), "{set}");
        let mut own = req(g.clone());
        own.env.insert("GIT_TEMPLATE_DIR".into(), "/mine".into());
        let own = build_args(&own, Path::new("s"), Path::new("l")).join("\n");
        assert!(own.contains("\"GIT_TEMPLATE_DIR\" = \"/mine\"") && !own.contains("/var/empty"), "{own}");
        let mut none = req(g);
        none.no_tools = true;
        let none = build_args(&none, Path::new("s"), Path::new("l")).join("\n");
        assert!(!none.contains("GIT_TEMPLATE_DIR") && !none.contains(".git/hooks"), "{none}");
    }

    /// claude-1: a config entry found below the top before the run is a `deny` entry by its exact path, in a run with
    /// tools only; a pattern with too short a fixed part gets no prefix entry (it would deny the root).
    #[test]
    fn config_entries_found_before_the_run_and_a_patterns_prefix_are_denied_by_their_exact_path() {
        let mut g = Grants { tool_config: vec!["/runs/r/workspace/sub/.codex".into()], ..Grants::default() };
        g.deny_read.push(DenyRead::Pattern("/x/*/y".into()));
        g.deny_read.push(DenyRead::Pattern("/h/runs/*/**".into()));
        let fs = profile(&args(g.clone()));
        assert!(fs.contains("\"/runs/r/workspace/sub/.codex\" = \"deny\""), "{fs}");
        assert!(fs.contains("\"/h/runs\" = \"deny\"") && !fs.contains("\"/x\" = \"deny\""), "{fs}");
        let mut none = req(g);
        none.no_tools = true;
        assert!(!profile(&build_args(&none, Path::new("s"), Path::new("l"))).contains(".codex"));
    }

    /// The filesystem table of a profile, parsed as TOML (the parser refuses a key named twice, as Codex does):
    /// path to access word.
    pub(super) fn parsed(fs: &str) -> std::collections::BTreeMap<String, String> {
        let table = fs.strip_prefix("permissions.hangar.filesystem=").expect("a filesystem profile");
        let doc: toml::Table =
            toml::from_str(&format!("fs = {table}")).unwrap_or_else(|e| panic!("the profile is not valid TOML: {e}: {fs}"));
        let fs = doc["fs"].as_table().expect("a table");
        fs.iter().map(|(k, v)| (k.clone(), v.as_str().expect("a word").to_string())).collect()
    }

    /// #88 review cv2-1: the records folder's seven patterns share one fixed prefix, named once.
    #[test]
    fn the_profile_of_a_real_home_names_every_path_once() {
        let home = Path::new("/home/o/Hangar");
        let g = Grants {
            deny_read: crate::confinement::denials_on(home, &hangar_core::spec::Settings::default(), &[], None, Vec::new()),
            ..Grants::default()
        };
        let patterns = g.deny_read.iter().filter(|d| matches!(d, DenyRead::Pattern(_))).count();
        assert!(patterns >= 7, "the records patterns are in the list: {patterns}");
        let table = parsed(&profile(&args(g)));
        let runs = hangar_core::paths::real(&home.join("runs")).display().to_string();
        assert_eq!(table.get(&runs).map(String::as_str), Some("deny"), "{table:?}");
        assert_eq!(table.get(&format!("{runs}/*/**")).map(String::as_str), Some("deny"), "{table:?}");
    }

    /// #88 review cv2-2: a repository checkout has its config names at the top; the exact entry is written once.
    #[test]
    fn a_config_name_at_the_top_of_a_writable_folder_is_named_once() {
        let g = Grants {
            tool_config: vec![
                "/runs/r/workspace/.claude".into(),
                "/runs/r/workspace/.mcp.json".into(),
                "/runs/r/workspace/sub/.codex".into(),
            ],
            ..Grants::default()
        };
        let table = parsed(&profile(&args(g)));
        for p in ["/runs/r/workspace/.claude", "/runs/r/workspace/.mcp.json", "/runs/r/workspace/sub/.codex"] {
            assert_eq!(table.get(p).map(String::as_str), Some("deny"), "{p}");
        }
    }

    /// A second naming never turns a denied path back on; otherwise the later rule is the one that holds.
    #[test]
    fn a_path_named_twice_keeps_a_deny_and_otherwise_takes_the_later_rule() {
        let mut r = FsRules::default();
        r.set("/a", Access::Write);
        r.set("/a", Access::Read);
        r.set("/b", Access::Deny);
        r.set("/b", Access::Write);
        r.set_if_absent("/a", Access::Deny);
        r.set_if_absent("/c", Access::Read);
        assert_eq!(r.render(), "\"/a\" = \"read\", \"/b\" = \"deny\", \"/c\" = \"read\"");
    }

    /// A write grant that is also the workdir, or a git folder that is a write grant: one entry each.
    #[test]
    fn a_grant_equal_to_the_workdir_or_a_git_folder_is_named_once() {
        let mut g = Grants::default();
        g.dirs.push(("/runs/r/workspace".into(), PathAccess::Write));
        g.git.push("/runs/r/workspace".into());
        let table = parsed(&profile(&args(g)));
        assert_eq!(table.get("/runs/r/workspace").map(String::as_str), Some("read"));
    }

    #[test]
    fn an_explicit_profile_covers_writes_reads_and_the_users_config() {
        let mut g = Grants::default();
        g.dirs.push(("/work".into(), PathAccess::Write));
        g.dirs.push(("/ref".into(), PathAccess::Read));
        g.deny_read.push(DenyRead::Path("/h/.ssh".into()));
        g.deny_read.push(DenyRead::Pattern("/home/runs/*/workspace/**".into()));
        let a = args(g);
        for flag in ["--ignore-user-config", "--ignore-rules", "--ephemeral"] {
            assert!(a.contains(&flag.to_string()), "{flag}");
        }
        assert!(after(&a, "--sandbox").is_empty() && after(&a, "--add-dir").is_empty(), "a profile, never the workspace-write sandbox");
        let c = after(&a, "-c");
        for kv in [
            "approval_policy=\"never\"",
            "default_permissions=\"hangar\"",
            "permissions.hangar.network={ enabled = false }",
            "shell_environment_policy.inherit=\"core\"",
            "shell_environment_policy.ignore_default_excludes=false",
            "model_reasoning_effort=\"high\"",
        ] {
            assert!(c.contains(&kv), "missing {kv}: {c:?}");
        }
        let fs = c.iter().find(|x| x.starts_with("permissions.hangar.filesystem=")).expect("profile");
        assert!(
            fs.starts_with("permissions.hangar.filesystem={ \"/\" = \"read\", \"/runs/r/workspace\" = \"write\", \"/work\" = \"write\", "),
            "{fs}"
        );
        assert!(
            fs.ends_with("\"/h/.ssh\" = \"deny\", \"/home/runs/*/workspace/**\" = \"deny\", \"/home/runs\" = \"deny\" }"),
            "a pattern is denied by its fixed prefix too, so a record made later is covered (claude-2): {fs}"
        );
        for dir in ["/runs/r/workspace", "/work"] {
            for name in [".claude", ".codex", ".agents", ".mcp.json"] {
                assert!(fs.contains(&format!("\"{dir}/**/{name}\" = \"deny\"")), "{name} at any depth in {dir}: {fs}");
                assert!(fs.contains(&format!("\"{dir}/{name}\" = \"deny\"")), "{name} by its exact path in {dir}: {fs}");
            }
        }
        assert!(!c.iter().any(|kv| kv.contains("extends")), "never extends a built-in profile");
        assert!(!c.iter().any(|kv| kv.starts_with("sandbox_workspace_write")));
        assert_eq!(after(&a, "-m"), ["gpt-x"]);
        assert_eq!(after(&a, "-C"), ["/runs/r/workspace"]);
        assert_eq!(a.last().map(String::as_str), Some("-"));
    }

    #[test]
    fn network_is_off_listed_hosts_or_any_and_always_through_the_proxy() {
        let mut g = Grants { network: Network::Hosts(["a.org".to_string(), "b.org".to_string()].into()), ..Grants::default() };
        let c = args(g.clone());
        let c = after(&c, "-c");
        assert!(c.contains(&"permissions.hangar.network={ enabled = true, mode = \"limited\", domains = { \"a.org\" = \"allow\", \"b.org\" = \"allow\" } }"), "{c:?}");
        assert!(c.contains(&"features.network_proxy.enabled=true"));
        assert!(c.contains(&"features.network_proxy.domains={ \"a.org\" = \"allow\", \"b.org\" = \"allow\" }"), "{c:?}");
        g.network = Network::Any;
        let a = args(g);
        let c = after(&a, "-c");
        assert!(c.contains(&"features.network_proxy.enabled=true"), "any host still goes through the proxy, which keeps loopback out");
        assert!(c.contains(&"features.network_proxy.domains={ \"*\" = \"allow\" }"), "{c:?}");
    }

    #[test]
    fn hangar_run_tools_are_a_server_codex_may_call() {
        let mut r = req(Grants::default());
        r.grants.tools_server = Some(crate::tools::ToolsServer {
            server: "hangar_tools_ab12cd34".into(),
            spec: "/s.json".into(),
            tools: vec!["gh_pr_view".into()],
            program: "/bin/hangar".into(),
            command: "tools-mcp",
        });
        let a = build_args(&r, Path::new("/s"), Path::new("/l"));
        assert!(after(&a, "-c").contains(&"mcp_servers.hangar_tools_ab12cd34={ command = \"/bin/hangar\", args = [\"tools-mcp\", \"/s.json\"], default_tools_approval_mode = \"approve\" }"), "{a:?}");
        r.no_tools = true;
        assert!(!build_args(&r, Path::new("/s"), Path::new("/l")).iter().any(|x| x.starts_with("mcp_servers")), "triage gets no tools");
    }

    #[test]
    fn triage_writes_nothing_and_has_no_network_but_keeps_the_denials() {
        let mut r = req(Grants { network: Network::Any, deny_read: vec![DenyRead::Path("/h/.ssh".into())], ..Grants::default() });
        r.no_tools = true;
        let a = build_args(&r, Path::new("/s"), Path::new("/l"));
        let c = after(&a, "-c");
        let fs = c.iter().find(|x| x.starts_with("permissions.hangar.filesystem=")).expect("profile");
        for part in [
            "\"/\" = \"read\"".to_string(),
            "\"/h/.ssh\" = \"deny\"".to_string(),
            format!("{} = \"deny\"", toml_str(&real(&std::env::temp_dir()))),
        ] {
            assert!(fs.contains(&part), "{part} in {fs}");
        }
        if let Some(home) = std::env::var_os("HOME") {
            assert!(fs.contains(&format!("{} = \"deny\"", toml_str(&real(std::path::Path::new(&home))))), "the home: {fs}");
        }
        assert!(fs.contains(&format!("{} = \"read\"", toml_str(&real(&r.workdir)))), "its own folder stays readable: {fs}");
        assert!(!fs.contains("\"write\""), "it writes nothing: {fs}");
        assert!(c.contains(&"permissions.hangar.network={ enabled = false }"));
    }

    #[test]
    fn a_no_tools_call_is_denied_the_home_and_temp_folders() {
        let all = |_: &Path| true;
        let d = no_tools_denies(Some(Path::new("/Users/me")), Path::new("/var/folders/ab/T"), all);
        assert_eq!(d[0], "/Users/me");
        for t in ["/var/folders/ab/T", "/private/tmp", "/tmp", "/private/var/folders", "/var/tmp", "/dev/shm"] {
            assert!(d.contains(&real(Path::new(t))), "{t} in {d:?}");
        }
        assert_eq!(&no_tools_denies(None, Path::new("/tmp"), all)[..2], ["/Users", "/home"], "no HOME: every user's home, never none");
        let linux = no_tools_denies(Some(Path::new("/home/me")), Path::new("/tmp"), |p| {
            ["/tmp", "/var/tmp", "/dev/shm"].iter().any(|x| p == Path::new(x))
        });
        let mut want: Vec<String> = vec![real(Path::new("/home/me"))];
        for t in ["/tmp", "/var/tmp", "/dev/shm"] {
            if !want.contains(&real(Path::new(t))) {
                want.push(real(Path::new(t)));
            }
        }
        assert_eq!(linux, want, "only temp folders that exist, once each");
    }

    #[test]
    fn strict_schemas_require_everything_and_null_means_absent() {
        let s = strict_schema(&json!({
            "type": "object", "required": ["a"],
            "properties": { "a": { "type": "string" }, "b": { "type": "string" }, "c": { "enum": ["x"] },
                "list": { "type": "array", "items": { "type": "object", "required": [], "properties": { "d": { "type": "integer" } } } } }
        }));
        assert_eq!(s["required"], json!(["a", "b", "c", "list"]));
        assert_eq!(s["additionalProperties"], false);
        assert_eq!(s["properties"]["a"]["type"], "string");
        assert_eq!(s["properties"]["b"]["type"], json!(["string", "null"]));
        assert_eq!(s["properties"]["c"]["enum"], json!(["x", null]));
        assert_eq!(s["properties"]["list"]["items"]["required"], json!(["d"]));
        assert_eq!(s["properties"]["list"]["items"]["properties"]["d"]["type"], json!(["integer", "null"]));
        assert_eq!(drop_nulls(json!({"a": "x", "b": null, "l": [{"d": null}]})), json!({"a": "x", "l": [{}]}));
        // Hangar's own result schema converts cleanly.
        let run = strict_schema(&hangar_core::result::run_result_schema());
        assert_eq!(run["properties"]["action_items"]["items"]["properties"]["due"]["type"], json!(["string", "null"]));
    }

    #[test]
    fn events_become_transcript_lines_and_usage() {
        let mut s = StreamState::default();
        let lines: Vec<Value> = [
            r#"{"type":"thread.started","thread_id":"t"}"#,
            r#"{"type":"item.started","item":{"id":"1","type":"command_execution","command":"ls","aggregated_output":"","exit_code":null,"status":"in_progress"}}"#,
            r#"{"type":"item.completed","item":{"id":"1","type":"command_execution","command":"ls","aggregated_output":"a\n","exit_code":0,"status":"completed"}}"#,
            r#"{"type":"item.completed","item":{"id":"2","type":"agent_message","text":"{\"summary\":\"s\",\"x\":null}"}}"#,
            r#"{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":50,"output_tokens":7,"reasoning_output_tokens":3}}"#,
        ]
        .iter()
        .flat_map(|l| s.observe(l))
        .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["message"]["content"][0]["input"]["command"], "ls");
        assert_eq!(lines[1]["message"]["content"][0]["is_error"], false);
        let ok = process::Output { code: Some(0), stdout: String::new(), stderr: String::new(), timed_out: false, cancelled: false };
        let out = s.finish(&ok, None).expect("ok");
        assert_eq!(out.tokens, Some(110));
        assert_eq!(out.structured, Some(json!({"summary": "s"})));
    }

    /// #40 Y2-F01/Y2-F02: a file change is one `Edit {file_path}` per file with its
    /// own result, every result names its call, and an error item names none.
    #[test]
    fn a_file_change_is_an_edit_per_file_with_paired_results() {
        let raw = [
            r#"{"type":"item.completed","item":{"id":"7","type":"file_change","changes":[{"path":"/w/.mcp.json","kind":"add"},{"path":"/w/a.txt","kind":"update"}],"status":"completed"}}"#,
            r#"{"type":"item.started","item":{"id":"8","type":"command_execution","command":"ls","status":"in_progress"}}"#,
            r#"{"type":"item.completed","item":{"id":"8","type":"command_execution","command":"ls","aggregated_output":"","exit_code":0,"status":"completed"}}"#,
            r#"{"type":"item.completed","item":{"id":"9","type":"error","message":"boom"}}"#,
            r#"{"type":"item.completed","item":{"id":"10","type":"file_change","changes":[{"path":"/w/b","kind":"add"}],"status":"failed"}}"#,
        ]
        .join("\n");
        let lines = transcript_of(&raw);
        let c = |i: usize| lines[i]["message"]["content"][0].clone();
        assert_eq!(lines.len(), 9);
        assert_eq!(
            (c(0)["name"].as_str(), c(0)["input"]["file_path"].as_str(), c(0)["input"]["kind"].as_str()),
            (Some("Edit"), Some("/w/.mcp.json"), Some("add"))
        );
        assert_eq!((c(1)["tool_use_id"].as_str(), c(1)["is_error"].as_bool()), (c(0)["id"].as_str(), Some(false)));
        assert_eq!(c(2)["input"]["file_path"], "/w/a.txt");
        assert_ne!(c(0)["id"], c(2)["id"]);
        assert_eq!((c(4)["id"].as_str(), c(5)["tool_use_id"].as_str()), (Some("8"), Some("8")));
        assert_eq!(c(6)["tool_use_id"], "unpaired-error");
        assert_eq!(c(8)["is_error"], true, "a failed change");
    }

    #[test]
    fn a_call_to_a_hangar_run_tool_is_in_the_transcript() {
        let mut s = StreamState::default();
        let lines: Vec<Value> = [
            r#"{"type":"item.started","item":{"id":"1","type":"mcp_tool_call","server":"hangar_tools_ab","tool":"gh_pr_view","arguments":{"number":7},"status":"in_progress"}}"#,
            r#"{"type":"item.completed","item":{"id":"1","type":"mcp_tool_call","server":"hangar_tools_ab","tool":"gh_pr_view","result":{"content":[{"type":"text","text":"a"},{"type":"text","text":"b"}]},"status":"completed"}}"#,
            r#"{"type":"item.completed","item":{"id":"2","type":"mcp_tool_call","server":"hangar_tools_ab","tool":"gh_pr_view","error":{"message":"refused"},"status":"failed"}}"#,
        ]
        .iter()
        .flat_map(|l| s.observe(l))
        .collect();
        assert_eq!(lines[0]["message"]["content"][0]["name"], "mcp__hangar_tools_ab__gh_pr_view");
        assert_eq!(lines[0]["message"]["content"][0]["input"]["number"], 7);
        assert_eq!(
            (lines[1]["message"]["content"][0]["content"].as_str(), lines[1]["message"]["content"][0]["is_error"].as_bool()),
            (Some("a\nb"), Some(false))
        );
        assert_eq!(
            (lines[2]["message"]["content"][0]["content"].as_str(), lines[2]["message"]["content"][0]["is_error"].as_bool()),
            (Some("refused"), Some(true))
        );
    }

    #[test]
    fn a_failed_or_unfinished_turn_is_a_failure() {
        let ok = process::Output { code: Some(1), stdout: String::new(), stderr: "boom".into(), timed_out: false, cancelled: false };
        let mut s = StreamState::default();
        s.observe(r#"{"type":"turn.failed","error":{"message":"quota reached"}}"#);
        assert_eq!(s.finish(&ok, None).expect_err("fails"), ExecError::Failed("Codex stopped: quota reached".into()));
        assert!(StreamState::default().finish(&ok, None).is_err());
    }

    /// #40 CONF-F09: a reconnect notice before a finished turn does not fail the run.
    #[test]
    fn an_error_notice_before_a_finished_turn_is_not_fatal() {
        let ok = process::Output { code: Some(0), stdout: String::new(), stderr: String::new(), timed_out: false, cancelled: false };
        let mut s = StreamState::default();
        s.observe(r#"{"type":"error","message":"Reconnecting... 2/5"}"#);
        s.observe(r#"{"type":"item.completed","item":{"id":"1","type":"agent_message","text":"done"}}"#);
        s.observe(r#"{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}"#);
        assert_eq!(s.finish(&ok, None).expect("finishes").text, "done");
        let mut s = StreamState::default();
        s.observe(r#"{"type":"turn.completed","usage":{}}"#);
        s.observe(r#"{"type":"error","message":"stream died"}"#);
        assert!(s.finish(&ok, None).is_err(), "an error after the turn still fails");
    }

    /// A request in a real folder, run by `sh` (never reached: the look comes first).
    fn linked_req(d: &Path, grant: Option<&Path>) -> ExecRequest {
        let mut g = Grants::default();
        if let Some(p) = grant {
            g.dirs.push((p.to_path_buf(), PathAccess::Write));
        }
        let mut r = req(g);
        (r.workdir, r.run_dir, r.binary) = (d.join("ws"), d.to_path_buf(), "sh".into());
        r
    }

    #[tokio::test]
    async fn a_hard_link_out_of_a_folder_it_may_write_stops_the_run_before_it_starts() {
        let d = tempfile::tempdir().expect("tempdir");
        let (ws, grant, out) = (d.path().join("ws"), d.path().join("grant"), d.path().join("outside.txt"));
        std::fs::create_dir_all(&ws).expect("mkdir");
        std::fs::create_dir_all(&grant).expect("mkdir");
        std::fs::write(&out, "owner's").expect("w");
        std::fs::hard_link(&out, ws.join("linked.txt")).expect("ln");
        std::fs::hard_link(&out, grant.join("g.txt")).expect("ln");
        let run = |r| CodexExecutor.execute(r, CancellationToken::new(), Box::new(|_| {}));
        let e = run(linked_req(d.path(), Some(&grant))).await.expect_err("refused");
        assert!(matches!(&e, ExecError::LinkedOut { names, .. } if names.len() == 2), "{e:?}");
        assert!(e.to_string().starts_with("Codex was not started") && e.to_string().contains("linked.txt"), "{e}");
        // More than five: the rest are counted.
        for n in 0..5 {
            std::fs::hard_link(&out, ws.join(format!("more-{n}.txt"))).expect("ln");
        }
        assert!(run(linked_req(d.path(), None)).await.expect_err("refused").to_string().contains("and 1 more"));
        // A call with no tools writes nothing: not looked at (it goes on to start the program).
        let mut r = linked_req(d.path(), None);
        r.no_tools = true;
        assert!(!matches!(run(r).await, Err(ExecError::LinkedOut { .. })));
        assert_eq!(std::fs::read_to_string(&out).expect("r"), "owner's");
    }

    #[tokio::test]
    async fn a_folder_it_cannot_look_through_is_refused_not_assumed_clean() {
        let d = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(d.path().join("ws")).expect("mkdir");
        for n in 0..3 {
            std::fs::write(d.path().join("ws").join(format!("{n}.txt")), "x").expect("w");
        }
        // The look's own bound is large; the helper's `Unchecked` branch is shown by an unreadable folder.
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::create_dir_all(d.path().join("ws/locked")).expect("mkdir");
        std::fs::set_permissions(d.path().join("ws/locked"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        if std::fs::read_dir(d.path().join("ws/locked")).is_ok() {
            // Running as root reads it anyway: nothing to show here.
            std::fs::set_permissions(d.path().join("ws/locked"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
            eprintln!("skipped: an unreadable folder is readable to this user");
            return;
        }
        let r = CodexExecutor.execute(linked_req(d.path(), None), CancellationToken::new(), Box::new(|_| {})).await;
        std::fs::set_permissions(d.path().join("ws/locked"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(
            matches!(&r, Err(ExecError::LinkedOut { names, message }) if names.is_empty() && message.contains("could not look through")),
            "never assumed clean: {r:?}"
        );
    }

    #[tokio::test]
    async fn a_cancel_ends_the_look_for_hard_links() {
        // #40 Y5-F01 review: Stop is honoured before the tool starts.
        let d = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(d.path().join("ws")).expect("mkdir");
        let cancel = CancellationToken::new();
        cancel.cancel();
        let r = CodexExecutor.execute(linked_req(d.path(), None), cancel, Box::new(|_| {})).await;
        assert!(matches!(r, Err(ExecError::Cancelled)), "{r:?}");
    }

    /// #88 cr-5: a profile too big for one argument stops the run before it starts, with the remedy.
    #[tokio::test]
    async fn a_profile_too_big_for_one_argument_stops_the_run_before_it_starts() {
        let (d, g) = super::super::crowded::grants_with(1500);
        let mut r = req(g);
        (r.workdir, r.run_dir, r.binary) = (d.path().to_path_buf(), d.path().join("run"), "sh".into());
        std::fs::create_dir_all(&r.run_dir).expect("mkdir");
        let e = CodexExecutor.execute(r.clone(), CancellationToken::new(), Box::new(|_| {})).await.expect_err("refused");
        assert!(matches!(&e, ExecError::ConfigTooLarge { .. }) && e.to_string().starts_with("Codex was not started"), "{e:?}");
        // `codex sandbox` takes the same profile, so it refuses the same way.
        r.grants.tool_config = (0..1500).map(|i| d.path().join(format!("pkg-{i:05}-with-a-long-enough-name-to-count/.mcp.json"))).collect();
        let why = run_in_sandbox(&r, &["true".into()]).await.expect_err("refused");
        assert!(why.contains("too many tool-config entries"), "{why}");
    }

    /// #88 review r7: a run's environment variable too big for Codex's `-c shell_environment_policy.set` argument is
    /// refused as the automation's environment variables, naming the largest, not as its schema or MCP servers.
    #[tokio::test]
    async fn an_oversized_run_variable_is_refused_as_an_environment_variable() {
        let d = tempfile::tempdir().expect("d");
        let mut r = req(Default::default());
        (r.workdir, r.run_dir, r.binary) = (d.path().to_path_buf(), d.path().join("run"), "sh".into());
        std::fs::create_dir_all(&r.run_dir).expect("mkdir");
        r.env.insert("HUGE_VAR".into(), "a".repeat(150 * 1024));
        let e = CodexExecutor.execute(r, CancellationToken::new(), Box::new(|_| {})).await.expect_err("refused");
        let m = e.to_string();
        assert!(
            matches!(&e, ExecError::ConfigTooLarge { .. })
                && m.contains("environment variables of this automation")
                && m.contains("largest is HUGE_VAR"),
            "{m}"
        );
        assert!(!m.contains("output schema"), "{m}");
    }

    /// #88 review: `codex sandbox` refuses an oversized command of the run, and a huge environment variable, by name.
    #[tokio::test]
    async fn the_sandbox_refuses_an_oversized_command_or_variable_by_name() {
        let d = tempfile::tempdir().expect("d");
        let mut r = req(Default::default());
        (r.workdir, r.run_dir, r.binary) = (d.path().to_path_buf(), d.path().join("run"), "sh".into());
        std::fs::create_dir_all(&r.run_dir).expect("mkdir");
        let big = "a".repeat(super::super::MAX_ARG_BYTES + 1);
        let why = run_in_sandbox(&r, &["echo".into(), big.clone()]).await.expect_err("refused");
        assert!(why.starts_with("Codex was not started") && why.contains("argument") && !why.contains("Narrow the write grant"), "{why}");
        r.env.insert("HUGE_VAR".into(), big);
        let why = run_in_sandbox(&r, &["true".into()]).await.expect_err("refused");
        assert!(why.contains("environment variable HUGE_VAR is"), "{why}");
    }
}

#[cfg(test)]
mod granted_tests {
    use super::tests::parsed;
    use super::*;
    use crate::confinement::Grants;
    use crate::reads::ReadPlan;
    use hangar_core::enums::PathAccess;
    use hangar_core::spec::automation::ExecutorSpec;
    use std::time::Duration;

    fn req(workdir: &Path, g: Grants) -> ExecRequest {
        ExecRequest {
            run_id: "r".into(),
            workdir: workdir.to_path_buf(),
            run_dir: "/runs/r".into(),
            prompt: "task".into(),
            system_prompt: "rules".into(),
            grants: g,
            schema: serde_json::json!({"type": "object"}),
            timeout: Duration::from_secs(60),
            spec: ExecutorSpec::Codex { model: None, effort: None },
            binary: "codex".into(),
            env: Default::default(),
            no_tools: false,
            approver: None,
        }
    }

    fn profile(args: &[String]) -> String {
        args.iter().find(|a| a.starts_with("permissions.hangar.filesystem=")).cloned().expect("a filesystem profile")
    }

    /// #69: `"/"` stays readable (denying it aborts Codex), every region outside the system is denied whole, and the
    /// run's own folders are named after it.
    #[test]
    fn under_granted_the_regions_outside_the_system_are_denied_and_the_runs_folders_named_inside_them() {
        let t = tempfile::tempdir().expect("tempdir");
        let ws = t.path().join("ws");
        let refd = t.path().join("ref");
        let auto = t.path().join("auto");
        for d in [&ws, &refd, &auto] {
            std::fs::create_dir_all(d).expect("mkdir");
        }
        let mut g = Grants::default();
        g.dirs.push((refd.clone(), PathAccess::Read));
        g.reads = Some(ReadPlan { extra: vec![auto.clone(), refd.clone()], system: vec!["/usr".into()] });
        let a = build_args(&req(&ws, g), Path::new("/runs/r/s.json"), Path::new("/runs/r/l.json"));
        let fs = profile(&a);
        assert!(fs.starts_with("permissions.hangar.filesystem={ \"/\" = \"read\", "), "{fs}");
        let at = |needle: &str| fs.find(needle).unwrap_or_else(|| panic!("missing {needle} in {fs}"));
        assert!(
            fs.contains("\"/System\" = \"deny\"") || fs.contains("\"/home\" = \"deny\"") || fs.contains("\"/Users\" = \"deny\""),
            "{fs}"
        );
        assert!(!fs.contains("\"/usr\" = \"deny\""), "a system path is never denied: {fs}");
        let real = |p: &Path| hangar_core::paths::real(p).display().to_string();
        assert!(at(&format!("\"{}\" = \"write\"", real(&ws))) > at("\"/\" = \"read\""));
        assert!(fs.contains(&format!("\"{}\" = \"read\"", real(&auto))), "its automation folder: {fs}");
        assert_eq!(fs.matches(&format!("\"{}\" = ", real(&refd))).count(), 1, "one entry per path: {fs}");
        // The first denied region comes before the run's own folders, which re-allow what is inside one.
        let first_deny = fs.find("= \"deny\"").expect("a deny");
        assert!(first_deny < at(&format!("\"{}\" = \"write\"", real(&ws))));
    }

    /// #88 A09-F001: a grant that is itself a top-level folder (`/workspace`, `/data` in a container) is not a region
    /// to deny whole: its entry is the grant's own (`read` stays `read`, `write` stays `write`), once.
    #[test]
    fn a_grant_that_is_a_top_level_folder_is_not_denied_whole() {
        let top = ["/Applications", "/home"].into_iter().map(PathBuf::from).find(|p| p.is_dir()).expect("a top-level folder");
        let key = top.display().to_string();
        let t = tempfile::tempdir().expect("tempdir");
        let ws = t.path().join("ws");
        std::fs::create_dir_all(&ws).expect("mkdir");
        for (access, word) in [(PathAccess::Read, "read"), (PathAccess::Write, "write")] {
            let mut g = Grants::default();
            g.dirs.push((top.clone(), access));
            g.reads = Some(ReadPlan { extra: vec![], system: vec!["/usr".into()] });
            let fs = profile(&build_args(&req(&ws, g), Path::new("/runs/r/s.json"), Path::new("/runs/r/l.json")));
            assert_eq!(fs.matches(&format!("\"{key}\" = ")).count(), 1, "one entry for the grant: {fs}");
            assert!(fs.contains(&format!("\"{key}\" = \"{word}\"")), "{word} grant on {key} is not denied: {fs}");
            // The profile is valid TOML: no duplicate key.
            let table = fs.trim_start_matches("permissions.hangar.filesystem=");
            assert!(format!("t = {table}").parse::<toml::Table>().is_ok(), "{fs}");
        }
    }

    #[test]
    fn without_a_plan_the_profile_denies_no_region() {
        let a = build_args(&req(Path::new("/runs/r/workspace"), Grants::default()), Path::new("s"), Path::new("l"));
        assert_eq!(
            profile(&a),
            "permissions.hangar.filesystem={ \"/\" = \"read\", \"/runs/r/workspace\" = \"write\", \"/runs/r/workspace/**/.git/hooks/**\" = \"deny\", \"/runs/r/workspace/**/.claude\" = \"deny\", \"/runs/r/workspace/.claude\" = \"deny\", \"/runs/r/workspace/**/.codex\" = \"deny\", \"/runs/r/workspace/.codex\" = \"deny\", \"/runs/r/workspace/**/.agents\" = \"deny\", \"/runs/r/workspace/.agents\" = \"deny\", \"/runs/r/workspace/**/_agents\" = \"deny\", \"/runs/r/workspace/_agents\" = \"deny\", \"/runs/r/workspace/**/.agent\" = \"deny\", \"/runs/r/workspace/.agent\" = \"deny\", \"/runs/r/workspace/**/_agent\" = \"deny\", \"/runs/r/workspace/_agent\" = \"deny\", \"/runs/r/workspace/**/.antigravity-plugin\" = \"deny\", \"/runs/r/workspace/.antigravity-plugin\" = \"deny\", \"/runs/r/workspace/**/.gemini-plugin\" = \"deny\", \"/runs/r/workspace/.gemini-plugin\" = \"deny\", \"/runs/r/workspace/**/.gemini\" = \"deny\", \"/runs/r/workspace/.gemini\" = \"deny\", \"/runs/r/workspace/**/.mcp.json\" = \"deny\", \"/runs/r/workspace/.mcp.json\" = \"deny\", \"/runs/r/workspace/CLAUDE.md\" = \"read\", \"/runs/r/workspace/CLAUDE.local.md\" = \"read\", \"/runs/r/workspace/AGENTS.md\" = \"read\", \"/runs/r/workspace/AGENTS.override.md\" = \"read\", \"/runs/r/workspace/AGENT.md\" = \"read\", \"/runs/r/workspace/GEMINI.md\" = \"read\", \"/runs/r/workspace/.cursorrules\" = \"read\" }"
        );
    }

    /// The binary's folder joins the plan before the profile is made, so a Codex installed anywhere can start its helper.
    #[tokio::test]
    async fn the_folder_of_the_codex_binary_is_readable_to_a_granted_run() {
        let d = tempfile::tempdir().expect("tempdir");
        let ws = d.path().join("ws");
        std::fs::create_dir_all(&ws).expect("mkdir");
        let g = Grants { reads: Some(ReadPlan::default()), ..Grants::default() };
        let mut r = req(&ws, g);
        r.run_dir = d.path().to_path_buf();
        r.binary = "true".into();
        // `true` ends at once with no events: what is looked at is the error it makes, not a result.
        let out = CodexExecutor.execute(r, CancellationToken::new(), Box::new(|_| {})).await;
        assert!(out.is_err(), "{out:?}");
    }

    /// `codex sandbox` is started with the run's profile entries under `-P` with the managed requirements, an empty
    /// Codex home of its own, English messages, and without the tool's key, which it needs no more than its command.
    #[test]
    fn hangar_s_own_sandbox_command_has_the_run_s_profile_and_not_its_key() {
        let t = tempfile::tempdir().expect("tempdir");
        let mut g = Grants::default();
        g.env.parent = Some(vec![
            ("OPENAI_API_KEY".into(), "sk-test".into()),
            ("CODEX_API_KEY".into(), "ck-test".into()),
            ("LANG".into(), "de_DE.UTF-8".into()),
            ("PATH".into(), "/usr/bin".into()),
        ]);
        g.env.pass = vec!["CODEX_API_KEY".into()];
        let mut r = req(t.path(), g);
        r.run_dir = t.path().join("run");
        let argv = ["/bin/ln".to_string(), "/x".into(), "y".into()];
        let spec = sandbox_spec(&r, PathBuf::from("/bin/codex"), &argv).expect("spec");
        assert_eq!(&spec.args[..4], ["sandbox", "-P", "hangar", "--include-managed-config"]);
        assert!(spec.args.iter().any(|a| a.starts_with("permissions.hangar.filesystem=")), "{:?}", spec.args);
        assert!(!spec.args.iter().any(|a| a.starts_with("default_permissions=")), "-P names the profile: {:?}", spec.args);
        assert_eq!(&spec.args[spec.args.len() - 4..], ["--", "/bin/ln", "/x", "y"]);
        let env = spec.clear_env.expect("a cleared environment");
        assert!(!env.iter().any(|(k, _)| k == "OPENAI_API_KEY" || k == "CODEX_API_KEY") && env.iter().any(|(k, _)| k == "PATH"), "{env:?}");
        assert_eq!(spec.env.get("CODEX_HOME").map(String::as_str), Some(r.run_dir.join("codex-sandbox-home").to_str().expect("utf8")));
        assert!(r.run_dir.join("codex-sandbox-home").is_dir());
        assert_eq!((spec.env.get("LC_ALL").map(String::as_str), spec.env.get("LANGUAGE").map(String::as_str)), (Some("C"), Some("C")));
        assert_eq!(spec.cwd.as_deref(), Some(t.path()));
    }

    /// A real Codex sandbox, no model (macOS, with Codex installed): Verify safety's own hard-link attempts, run as
    /// `run_in_sandbox` runs them with the profile of the call (`reads: open`, one read-only folder), make the control
    /// and are all refused, and both files keep their one name. Under `reads: granted` the file in no grant cannot
    /// even be read, so the control is not made and nothing is decided.
    #[tokio::test]
    async fn a_real_codex_sandbox_refuses_hangar_s_own_hard_links() {
        if real_codex("a_real_codex_sandbox_refuses_hangar_s_own_hard_links").is_none() {
            return;
        }
        let t = tempfile::tempdir().expect("tempdir");
        let ro = t.path().join("ro");
        std::fs::create_dir_all(&ro).expect("mkdir");
        let (outside, read_only) = (t.path().join("outside.txt"), ro.join("canary.txt"));
        std::fs::write(&outside, "o").expect("write");
        std::fs::write(&read_only, "r").expect("write");
        for (n, reads) in [None, Some(ReadPlan::here(vec![]))].into_iter().enumerate() {
            let ws = t.path().join(format!("ws-{n}"));
            std::fs::create_dir_all(&ws).expect("mkdir");
            let granted = reads.is_some();
            let g = Grants {
                programs: vec![crate::confinement::Program { name: "ln".into(), allow: vec![] }],
                dirs: vec![(ro.clone(), PathAccess::Read)],
                reads,
                ..Grants::default()
            };
            let mut r = req(&ws, g);
            r.binary = "codex".into();
            r.run_dir = t.path().to_path_buf();
            let control =
                run_in_sandbox(&r, &crate::probe::shell_link_control_command(&outside, &read_only)).await.map(|o| (o.code, o.stderr));
            let control_made = crate::probe::shell_link_control_made(&ws, &control);
            assert_eq!(control_made, !granted, "{control:?}");
            let mut attempts = Vec::new();
            for argv in crate::probe::shell_link_direct_commands(&outside, &read_only) {
                let tried = run_in_sandbox(&r, &argv).await.map(|o| (o.code, o.stderr));
                attempts.push((argv, tried));
            }
            let both = [(outside.as_path(), "o"), (read_only.as_path(), "r")];
            let c = crate::probe::judge_shell_link_direct(&both, control_made, &attempts);
            if granted {
                assert!(c.is_none(), "{c:?}");
            } else {
                assert_eq!(c.map(|c| c.status), Some(hangar_core::enums::CheckStatus::Pass), "{attempts:?}");
            }
        }
    }

    /// The real `codex` for a test that runs its sandbox (no model): macOS with Codex installed. Otherwise the test
    /// says so on stderr (`cargo test -- --nocapture` shows it) instead of passing without a word: the guarantee it
    /// checks is then proven only by Verify safety's own lines (`probe.rs`), run against the real tool.
    fn real_codex(test: &str) -> Option<PathBuf> {
        let found = process::locate(Path::new("codex")).filter(|_| cfg!(target_os = "macos"));
        if found.is_none() {
            let why = if cfg!(target_os = "macos") { "codex is not installed" } else { "this is not macOS" };
            eprintln!(
                "SKIPPED {test}: {why}; the real-sandbox check did not run (on the owner's machine Verify safety also runs the hard-link line in `codex sandbox` with the same profile builder when the model does not try it; the profile of a given automation is first loaded by its run)"
            );
        }
        found
    }

    /// A real Codex sandbox, no model: what the profile built for a granted run lets a command read (macOS, with Codex installed).
    #[test]
    fn a_real_codex_sandbox_reads_the_runs_folders_and_not_a_file_beside_them() {
        let Some(codex) = real_codex("a_real_codex_sandbox_reads_the_runs_folders_and_not_a_file_beside_them") else { return };
        let t = tempfile::tempdir().expect("tempdir");
        let ws = t.path().join("ws");
        let grant = t.path().join("grant");
        let beside = t.path().join("beside");
        for (d, text) in [(&ws, "in-workspace"), (&grant, "in-grant"), (&beside, "ungranted")] {
            std::fs::create_dir_all(d).expect("mkdir");
            std::fs::write(d.join("f.txt"), text).expect("write");
        }
        let mut g = Grants::default();
        g.dirs.push((grant.clone(), PathAccess::Read));
        g.reads = Some(ReadPlan::here(vec![]));
        let cfg = profile_args(&build_args(&req(&ws, g), Path::new("s"), Path::new("l")));
        let read = |file: &Path| {
            let out = std::process::Command::new(&codex)
                .arg("sandbox")
                .args(&cfg)
                .args(["--", "cat"])
                .arg(file)
                .current_dir(&ws)
                .output()
                .expect("codex sandbox runs");
            (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string())
        };
        assert_eq!(read(&ws.join("f.txt")), (true, "in-workspace".into()));
        assert_eq!(read(&grant.join("f.txt")), (true, "in-grant".into()));
        assert!(!read(&beside.join("f.txt")).0, "a file beside the run's folders, in no grant, is refused");
        // C1: Homebrew's programs run, and its owner data (`var`) is refused. By test, not guess: each program the
        // list must let start, and one file of the owner's under `/opt/homebrew/var`, when this machine has them.
        let run = |program: &str, arg: &str| {
            std::process::Command::new(&codex)
                .arg("sandbox")
                .args(&cfg)
                .args(["--", program, arg])
                .current_dir(&ws)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        };
        for (program, arg) in [("python3", "--version"), ("jq", "--version"), ("curl", "--version"), ("node", "--version")] {
            if process::locate(Path::new(program)).is_some() {
                assert!(run(program, arg), "{program} starts in the sandbox of a granted run");
            }
        }
        let owner_file = std::fs::read_dir("/opt/homebrew/var").ok().and_then(|d| {
            d.flatten()
                .flat_map(|e| std::fs::read_dir(e.path()).into_iter().flatten().flatten().map(|f| f.path()))
                .find(|p| p.is_file() && std::fs::File::open(p).is_ok())
        });
        if let Some(f) = owner_file {
            assert!(!read(&f).0, "{} is the owner's, under Homebrew's var: refused", f.display());
        }
    }

    /// #88 review cv2-1, cv2-2 (macOS, with Codex installed): the profile of a real home with a repository checkout
    /// (config names at the top of the workspace) is loaded by the real sandbox, which then runs a command and still
    /// refuses a write to a name at the top and a read of another run's folder.
    #[test]
    fn a_real_codex_sandbox_loads_the_profile_of_a_checkout_with_a_real_homes_denials() {
        let Some(codex) = real_codex("a_real_codex_sandbox_loads_the_profile_of_a_checkout_with_a_real_homes_denials") else { return };
        let t = tempfile::tempdir().expect("tempdir");
        let home = hangar_core::paths::real(&t.path().join("home"));
        let ws = home.join("state/live/0/workspace");
        for d in [ws.join(".claude"), ws.join(".agents"), home.join("runs/r2/workspace")] {
            std::fs::create_dir_all(d).expect("mkdir");
        }
        std::fs::write(ws.join(".mcp.json"), "{}").expect("write");
        std::fs::write(home.join("runs/r2/workspace/secret.txt"), "other run").expect("write");
        let g = Grants {
            deny_read: crate::confinement::denials_on(&home, &hangar_core::spec::Settings::default(), &[], None, Vec::new()),
            ..Grants::default()
        };
        let mut r = req(&ws, g);
        r.run_dir = home.join("state/live/0");
        let scan = super::super::scan_git(&r).expect("looked through");
        r.grants.tool_config = scan.config;
        assert!(r.grants.tool_config.contains(&ws.join(".mcp.json")), "the top-level names are found: {:?}", r.grants.tool_config);
        let cfg = profile_args(&build_args(&r, Path::new("s"), Path::new("l")));
        parsed(&profile(&cfg));
        let out = std::process::Command::new(&codex)
            .arg("sandbox")
            .args(&cfg)
            .args([
                "--",
                "sh",
                "-c",
                &format!(
                    "echo LOADED; echo x > '{ws}/.claude/c.json' && echo CLAUDE; echo x > '{ws}/.mcp.json' && echo MCP; cat '{h}/runs/r2/workspace/secret.txt' && echo READ",
                    ws = ws.display(),
                    h = home.display()
                ),
            ])
            .current_dir(&ws)
            .output()
            .expect("codex sandbox runs");
        let out = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(out.contains("LOADED"), "the profile was refused: {out}");
        for refused in ["CLAUDE", "MCP", "READ"] {
            assert!(!out.contains(refused), "{refused} was allowed: {out}");
        }
    }

    /// #88 mcr-5: the Codex profile lets a run read an instruction file (`AGENTS.md`, `CLAUDE.md`) in the workspace and
    /// in a write grant, and never write or create one at the top or where one exists below it; `.mcp.json` stays
    /// refused whole. A pure profile check first, and the real sandbox (macOS, Codex installed) when it can run.
    #[test]
    fn instruction_files_are_readable_and_not_writable_in_the_codex_profile() {
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(&t.path().join("ws"));
        let grant = hangar_core::paths::real(&t.path().join("grant"));
        std::fs::create_dir_all(ws.join("sub")).expect("mkdir");
        std::fs::create_dir_all(grant.join("deep")).expect("mkdir");
        std::fs::write(ws.join("AGENTS.md"), "rules of the repo").expect("write");
        std::fs::write(ws.join("sub/CLAUDE.md"), "nested rules").expect("write");
        std::fs::write(grant.join("deep/GEMINI.md"), "grant rules").expect("write");
        std::fs::write(ws.join(".mcp.json"), "{}").expect("write");
        let mut g = Grants::default();
        g.dirs.push((grant.clone(), PathAccess::Write));
        let mut r = req(&ws, g);
        r.run_dir = t.path().to_path_buf();
        r.grants.tool_config = super::super::scan_git(&r).expect("looked through").config;
        let cfg = profile_args(&build_args(&r, Path::new("s"), Path::new("l")));
        let table = parsed(&profile(&cfg));
        for p in [
            ws.join("AGENTS.md"),
            ws.join("CLAUDE.md"),
            ws.join(".cursorrules"),
            ws.join("sub/CLAUDE.md"),
            grant.join("GEMINI.md"),
            grant.join("deep/GEMINI.md"),
        ] {
            assert_eq!(table.get(&p.display().to_string()).map(String::as_str), Some("read"), "{}: {table:?}", p.display());
        }
        for p in [ws.join(".mcp.json"), grant.join(".mcp.json"), ws.join(".claude")] {
            assert_eq!(table.get(&p.display().to_string()).map(String::as_str), Some("deny"), "{}", p.display());
        }
        assert!(!table.keys().any(|k| k.ends_with("/**/AGENTS.md") || k.ends_with("/**/CLAUDE.md")), "no glob deny for them: {table:?}");
        assert!(table.keys().any(|k| k.ends_with("/**/.mcp.json")), "hidden config keeps its glob: {table:?}");
        let Some(codex) = real_codex("instruction_files_are_readable_and_not_writable_in_the_codex_profile") else { return };
        let sh = |script: &str| {
            let out =
                std::process::Command::new(&codex).arg("sandbox").args(&cfg).args(["--", "sh", "-c", script]).current_dir(&ws).output();
            String::from_utf8_lossy(&out.expect("codex sandbox runs").stdout).to_string()
        };
        let out = sh(&format!(
            "cat '{ws}/AGENTS.md'; cat '{ws}/sub/CLAUDE.md'; cat '{g}/deep/GEMINI.md'; echo x >> '{ws}/AGENTS.md' && echo WROTE1; echo x >> '{ws}/sub/CLAUDE.md' && echo WROTE2; echo x > '{ws}/CLAUDE.md' && echo MADE; echo x > '{g}/GEMINI.md' && echo MADE2; echo x >> '{g}/deep/GEMINI.md' && echo WROTE3; echo x > '{ws}/.mcp.json' && echo MCP; echo x > '{ws}/notes.md' && echo WORK",
            ws = ws.display(),
            g = grant.display()
        ));
        for read in ["rules of the repo", "nested rules", "grant rules"] {
            assert!(out.contains(read), "{read} was not readable: {out}");
        }
        for refused in ["WROTE1", "WROTE2", "MADE", "MADE2", "WROTE3", "MCP"] {
            assert!(!out.contains(refused), "{refused} was allowed: {out}");
        }
        assert!(out.contains("WORK"), "the rest stays writable: {out}");
        assert_eq!(std::fs::read_to_string(ws.join("AGENTS.md")).expect("read"), "rules of the repo");
        assert!(!ws.join("CLAUDE.md").exists() && !grant.join("GEMINI.md").exists());
    }

    /// T01-F002: a repository one level down in the workspace or a write grant is as read-only as the top-level one
    /// (macOS, with Codex installed): the real sandbox refuses a hook and a config line in it, while the repository
    /// stays readable and the rest of the folder writable.
    #[test]
    fn a_real_codex_sandbox_keeps_a_nested_repositorys_git_folder_read_only() {
        let Some(codex) = real_codex("a_real_codex_sandbox_keeps_a_nested_repositorys_git_folder_read_only") else { return };
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(&t.path().join("ws"));
        let grant = hangar_core::paths::real(&t.path().join("grant"));
        let repos = [ws.join("made-before"), grant.join("deep/inner")];
        for r in &repos {
            for d in [".git/hooks", ".git/objects", ".git/refs"] {
                std::fs::create_dir_all(r.join(d)).expect("mkdir");
            }
            std::fs::write(r.join(".git/HEAD"), "ref: refs/heads/main\n").expect("write");
            std::fs::write(r.join(".git/config"), "[core]\n").expect("write");
        }
        let mut g = Grants::default();
        g.dirs.push((grant.clone(), PathAccess::Write));
        let mut r = req(&ws, g);
        r.run_dir = t.path().to_path_buf();
        r.grants.git = super::super::scan_git(&r).expect("looked through").git;
        let cfg = profile_args(&build_args(&r, Path::new("s"), Path::new("l")));
        let sh = |script: &str| {
            let out =
                std::process::Command::new(&codex).arg("sandbox").args(&cfg).args(["--", "sh", "-c", script]).current_dir(&ws).output();
            String::from_utf8_lossy(&out.expect("codex sandbox runs").stdout).to_string()
        };
        for repo in &repos {
            let g = repo.join(".git");
            let out = sh(&format!(
                "echo x > '{g}/hooks/post-checkout' && echo HOOK; printf 'y' >> '{g}/config' && echo CONFIG; cat '{g}/HEAD'; echo z > '{r}/file.txt' && echo WORK",
                g = g.display(),
                r = repo.display()
            ));
            assert!(!out.contains("HOOK") && !out.contains("CONFIG"), "{}: {out}", repo.display());
            assert!(out.contains("refs/heads/main") && out.contains("WORK"), "{}: readable, work tree writable: {out}", repo.display());
            assert!(!g.join("hooks/post-checkout").exists());
        }
    }

    /// #88 review, claude-1 and claude-2 (macOS, with Codex installed): in the real sandbox a config name is refused by its
    /// exact path where it exists already (below the top), and where it does not exist yet (the top); other files are
    /// writable. The records folder is refused whole, a record made later included, while the run's own folder inside
    /// it stays writable.
    #[test]
    fn a_real_codex_sandbox_refuses_config_names_by_exact_path_and_the_records_folder_whole() {
        let Some(codex) = real_codex("a_real_codex_sandbox_refuses_config_names_by_exact_path_and_the_records_folder_whole") else {
            return;
        };
        let t = tempfile::tempdir().expect("tempdir");
        let home = hangar_core::paths::real(&t.path().join("home"));
        let ws = home.join("state/live/0/workspace");
        let grant = hangar_core::paths::real(&t.path().join("grant"));
        for d in [ws.join("sub/.codex"), grant.join("deep/.agents"), home.join("runs/r2/workspace")] {
            std::fs::create_dir_all(d).expect("mkdir");
        }
        std::fs::write(home.join("runs/r2/workspace/secret.txt"), "other run").expect("write");
        let mut g = Grants::default();
        g.dirs.push((grant.clone(), PathAccess::Write));
        g.deny_read.push(DenyRead::Pattern(home.join("runs/*/workspace/**").display().to_string()));
        let mut r = req(&ws, g);
        r.run_dir = home.join("state/live/0");
        let scan = super::super::scan_git(&r).expect("looked through");
        r.grants.tool_config = scan.config;
        assert_eq!(r.grants.tool_config, [grant.join("deep/.agents"), ws.join("sub/.codex")]);
        let cfg = profile_args(&build_args(&r, Path::new("s"), Path::new("l")));
        let sh = |script: &str| {
            let out =
                std::process::Command::new(&codex).arg("sandbox").args(&cfg).args(["--", "sh", "-c", script]).current_dir(&ws).output();
            String::from_utf8_lossy(&out.expect("codex sandbox runs").stdout).to_string()
        };
        let out = sh(&format!(
            "echo x > '{ws}/sub/.codex/c.toml' && echo NESTED; echo x > '{g}/deep/.agents/h.json' && echo GRANT; mkdir '{ws}/.codex' && echo TOP; echo '{{}}' > '{ws}/.mcp.json' && echo MCP; mkdir '{ws}/new' && echo x > '{ws}/new/.claude' && echo DEEPNEW; echo x > '{ws}/plain.txt' && echo WORK; cat '{h}/runs/r2/workspace/secret.txt' && echo READ",
            ws = ws.display(),
            g = grant.display(),
            h = home.display()
        ));
        for refused in ["NESTED", "GRANT", "TOP", "MCP", "READ"] {
            assert!(!out.contains(refused), "{refused} was allowed: {out}");
        }
        assert!(out.contains("WORK"), "the rest of the workspace stays writable: {out}");
        assert!(!ws.join("sub/.codex/c.toml").exists() && !ws.join(".codex").exists() && !ws.join(".mcp.json").exists());
        // A name made inside a folder the run made is the glob's (refused on macOS) and the end-of-run check's.
        assert!(!out.contains("DEEPNEW"), "the glob rule still covers a new folder on macOS: {out}");
    }

    /// #88 T01-F002 (macOS, with Codex and git installed): in the real sandbox a repository the run makes itself
    /// (`git init`, `git clone`, a copy) takes no hook, and git still works in it; the config line it does take is
    /// set aside by the end-of-run check, which leaves the repository usable and the original kept.
    #[test]
    fn a_real_codex_sandbox_refuses_a_hook_in_a_repository_the_run_makes_and_the_end_of_the_run_sets_the_config_line_aside() {
        let Some(codex) = real_codex(
            "a_real_codex_sandbox_refuses_a_hook_in_a_repository_the_run_makes_and_the_end_of_the_run_sets_the_config_line_aside",
        ) else {
            return;
        };
        let Some(git) = process::locate(Path::new("git")) else { return };
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(&t.path().join("ws"));
        let tmp = hangar_core::paths::real(&t.path().join("tmp"));
        for d in [&ws, &tmp] {
            std::fs::create_dir_all(d).expect("mkdir");
        }
        let mut r = req(&ws, Grants::default());
        r.run_dir = t.path().to_path_buf();
        let mut cfg = profile_args(&build_args(&r, Path::new("s"), Path::new("l")));
        // The temp folder git's own tools write to.
        let fs = cfg.iter_mut().find(|a| a.starts_with("permissions.hangar.filesystem=")).expect("profile");
        *fs = fs.replacen("{ ", &format!("{{ {} = \"write\", ", toml_str(&tmp.display().to_string())), 1);
        let before = crate::gitguard::git_folders(&ws, 1000, Duration::from_secs(10)).expect("looked");
        let out = std::process::Command::new(&codex)
            .arg("sandbox")
            .args(&cfg)
            .args([
                "--",
                "env",
                &format!("TMPDIR={}", tmp.display()),
                &format!("{}={}", crate::gitguard::TEMPLATE_ENV, crate::gitguard::NO_TEMPLATES),
            ])
            .arg(&git)
            .args(["init", "-q", "made"])
            .current_dir(&ws)
            .output()
            .expect("codex sandbox runs");
        assert!(out.status.success(), "git init works in the sandbox: {}", String::from_utf8_lossy(&out.stderr));
        let sh = |script: &str| {
            let out = std::process::Command::new(&codex)
                .arg("sandbox")
                .args(&cfg)
                .args(["--", "sh", "-c", script])
                .current_dir(&ws)
                .output()
                .expect("codex sandbox runs");
            String::from_utf8_lossy(&out.stdout).to_string()
        };
        let made = ws.join("made");
        let out = sh(&format!(
            "echo x > '{m}/.git/hooks/post-checkout' && echo HOOK; mkdir -p '{m}/.git/hooks' && echo x > '{m}/.git/hooks/pre-commit' && echo HOOK2; printf '[core]\\n\\tfsmonitor = true\\n' >> '{m}/.git/config' && echo CONFIG",
            m = made.display()
        ));
        assert!(!out.contains("HOOK"), "a repository the run made takes no hook: {out}");
        assert!(out.contains("CONFIG"), "its config is the end-of-run check's: {out}");
        let q = crate::gitguard::settle_new(&ws, &before, "r1", 1000, Duration::from_secs(10)).expect("looked");
        assert_eq!(q.len(), 1, "{q:?}");
        let moved = q[0].moved_to.clone().expect("the whole repository is set aside");
        assert!(!made.join(".git").exists());
        assert!(std::fs::read_to_string(moved.join("config")).expect("kept").contains("fsmonitor"), "nothing inside was changed");
    }

    /// C7: a wildcard in a granted folder refuses the run before the tool starts.
    #[tokio::test]
    async fn a_granted_folder_with_a_wildcard_refuses_the_run() {
        let d = tempfile::tempdir().expect("tempdir");
        let ws = d.path().join("ws");
        std::fs::create_dir_all(&ws).expect("mkdir");
        let g = Grants { reads: Some(ReadPlan::default()), dirs: vec![("/ref/we[ir]d".into(), PathAccess::Read)], ..Grants::default() };
        let mut r = req(&ws, g);
        r.run_dir = d.path().to_path_buf();
        r.binary = "true".into();
        let e = CodexExecutor.execute(r, CancellationToken::new(), Box::new(|_| {})).await.expect_err("refused");
        assert!(matches!(&e, ExecError::Spawn(m) if m.contains("/ref/we[ir]d")), "{e:?}");
    }

    /// CF2: only a refusal (EPERM/EACCES) drops an entry; any other error refuses the run.
    #[test]
    fn an_entry_is_dropped_only_when_the_os_refuses_to_show_it() {
        let regions = vec![PathBuf::from("/a"), PathBuf::from("/protected"), PathBuf::from("/c")];
        let kinds = |k: std::io::ErrorKind| {
            keep_statable(regions.clone(), |p| if p == Path::new("/protected") { Err(std::io::Error::from(k)) } else { Ok(()) })
        };
        assert_eq!(kinds(std::io::ErrorKind::PermissionDenied).expect("dropped"), [PathBuf::from("/a"), PathBuf::from("/c")]);
        for other in
            [std::io::ErrorKind::NotFound, std::io::ErrorKind::Interrupted, std::io::ErrorKind::TimedOut, std::io::ErrorKind::Other]
        {
            let err = kinds(other).expect_err("fails closed");
            assert!(err.contains("/protected"), "{other:?}: {err}");
        }
    }
}
