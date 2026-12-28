//! Health checks: can an automation run right now?
//!
//! Most checks are derived from what an automation declares, so they never
//! drift from the definition:
//!
//! | Declared | Check |
//! |---|---|
//! | `executor` (command) | the program can be found (AI tools: see `crate::agents`) |
//! | `trigger` (event) | the event source program can be found |
//! | `capabilities.tools` | each program is on `PATH` (remedy: `brew install` on macOS, the package manager elsewhere) |
//! | `capabilities.paths` | each path exists (and is writable when granted `write`) |
//! | `capabilities.connectors` | the connector's own `check` passes; its `hosts` are granted; a `read` grant holds no generic client that can write (`gh api`, `curl`) |
//! | `knowledge` | sources exist and are fresh enough |
//! | `health` | each extra command passes |
//! | `lifecycle` | it is described (a warning when missing) |
//!
//! A `fail` blocks runs; `warn` and `skip` do not.

use std::path::Path;
use std::time::Duration;

use chrono::Utc;
use futures::future::join_all;
use hangar_core::enums::{CheckStatus, PathAccess};
use hangar_core::model::{CheckResult, HealthReport};
use hangar_core::registry::Registry;
use hangar_core::spec::CheckSpec;
use hangar_core::spec::automation::{EventSourceSpec, ExecutorSpec, LifecycleSpec, TriggerSpec};
use hangar_store::Store;

use crate::{knowledge, process};

/// Programs that can start any other program (interpreters, shells, package
/// runners). Granting one makes an automation's program list advisory.
pub const INTERPRETERS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "fish",
    "python",
    "python3",
    "node",
    "deno",
    "bun",
    "ruby",
    "perl",
    "php",
    "lua",
    "uv",
    "uvx",
    "npx",
    "pipx",
    "java",
    "awk",
    "gawk",
    "sed",
    "xargs",
    "env",
    "make",
    "docker",
    "podman",
    // Start a program named in their own arguments or config: `git -c
    // core.sshCommand=…`, `ssh -o ProxyCommand=…`, `timeout 5 sh`, scripts in
    // package.json or build files.
    "git",
    "ssh",
    "timeout",
    "nohup",
    "nice",
    "osascript",
    "expect",
    "watch",
    "cargo",
    "npm",
    "pnpm",
    "yarn",
    "go",
    // Run a command named in their arguments (#88 T13-F002): `tar --checkpoint-action=exec=…`, `rsync -e`,
    // `scp -S`, `less`/`vim` `!cmd`, and the launchers and wrappers that take a program to start.
    "tar",
    "rsync",
    "scp",
    "sftp",
    "less",
    "more",
    "man",
    "vim",
    "vi",
    "ed",
    "ex",
    "flock",
    "setsid",
    "stdbuf",
    "script",
    "parallel",
    "time",
    "sudo",
    "su",
    "doas",
    "chroot",
    "unshare",
    "nsenter",
    "systemd-run",
    "strace",
    "ltrace",
    "gdb",
    "ionice",
    "taskset",
    // Shells and runtimes the macOS-first list above missed.
    "dash",
    "ksh",
    "csh",
    "tcsh",
    "busybox",
    "pwsh",
    "pypy",
    "pypy3",
];

/// Whether granting `program` lets an automation start any program: a name in [`INTERPRETERS`], or one of them with a
/// version after it (`python3.12`, `ruby3.3`, `node22`).
pub fn is_interpreter(program: &str) -> bool {
    INTERPRETERS.contains(&program) || INTERPRETERS.contains(&program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.'))
}

/// Generic clients that take the HTTP method as a flag. In a `read` level they
/// still write: `Bash(gh api -X GET *)` matches `gh api -X GET … -X POST`.
pub const METHOD_CLIENTS: &[&str] = &["gh api", "curl", "wget", "http", "xh"];

/// The generic clients a connector rule lets through, if any.
pub(crate) fn method_client(rule: &str) -> Option<&'static str> {
    let cmd = rule.strip_prefix("Bash(")?.trim_start();
    METHOD_CLIENTS.iter().copied().find(|c| cmd == *c || cmd.strip_prefix(c).is_some_and(|r| r.starts_with([' ', ':', '*'])))
}

fn result(
    id: String,
    category: &str,
    label: impl Into<String>,
    status: CheckStatus,
    detail: impl Into<String>,
    remedy: Option<String>,
) -> CheckResult {
    CheckResult { id, category: category.into(), label: label.into(), status, detail: detail.into(), remedy }
}

/// A writable folder Hangar could not look through before the last run, so that run never started
/// (the pre-start look for hard links, `NOT_LOOKED_THROUGH`). A warning that names the folder and the
/// limit, from that run's own error; the next run (any status but a failure of the same kind) clears it.
async fn not_looked_through(store: &Store, id: &str) -> Option<CheckResult> {
    let filter = hangar_store::RunFilter { automation_id: Some(id.to_string()), limit: Some(1), ..Default::default() };
    let run = store.list_runs(filter).await.ok()?.pop()?;
    let error = run
        .error
        .filter(|e| run.status == hangar_core::enums::RunStatus::Failed && e.contains(hangar_confine::links::NOT_LOOKED_THROUGH))?;
    Some(result(
        "start:scan".into(),
        "workspace",
        "Writable folder could not be looked through",
        CheckStatus::Warn,
        format!("its last run did not start: {error}"),
        Some("Do what the reason above says: a smaller writable folder, old content cleared out, or the folder made readable".into()),
    ))
}

/// Drafts only for its own actions (#23): a default of `approve` or `auto`
/// lets a run draft for every action in `actions.yaml`. A warning, never a
/// failure: a failing check would block runs the owner set up on purpose.
pub fn scope_check(p: &hangar_core::spec::automation::PermissionsSpec, reg: &Registry) -> CheckResult {
    use hangar_core::enums::Policy;
    let unnamed = hangar_core::scope::unnamed(p, reg.actions.keys());
    let label = "Drafts only for its own actions";
    if unnamed.is_empty() {
        let detail = if p.default == Policy::Never {
            "only the actions its permissions name"
        } else if reg.actions.is_empty() {
            "no actions are defined yet; an action added later is covered by its default"
        } else {
            "its permissions name every action"
        };
        return result("permissions:scope".into(), "permissions", label, CheckStatus::Pass, detail, None);
    }
    let names = hangar_core::scope::names_text(&unnamed);
    let detail = if p.default == Policy::Auto {
        format!("default auto: a run could carry out {names} without you, which its permissions never name")
    } else {
        format!("default approve: it may also draft {names}, which its permissions never name")
    };
    let remedy = "Tighten… on the automation, or set permissions.default: never and name the actions it uses";
    result("permissions:scope".into(), "permissions", label, CheckStatus::Warn, detail, Some(remedy.into()))
}

/// An `auto` action that sends to whatever target a run drafts, with no
/// `contract.targets` to pin it (#40 Y6-F05): a hostile event could steer the
/// comment or post to another issue, repository or channel. A warning only
/// (the tripwire for a target outside the event is the safety net), and `None`
/// when there is nothing to say.
pub fn target_scope_check(p: &hangar_core::spec::automation::PermissionsSpec, reg: &Registry) -> Option<CheckResult> {
    use hangar_core::enums::Policy;
    let open: Vec<String> = reg
        .actions
        .iter()
        .filter(|(id, a)| p.policy_for(id) == Policy::Auto && crate::hold::goes_to_drafted_target(a))
        .map(|(id, _)| id.clone())
        .collect();
    if open.is_empty() {
        return None;
    }
    let detail = format!(
        "{} may carry out on its own to whatever target a run drafts: nothing pins the issue, repository or channel it goes to",
        hangar_core::scope::names_text(&open)
    );
    let remedy = "Add `contract: { targets: [...] }` to the action (the places it may go), or make its permission `approve`";
    Some(result(
        "permissions:targets".into(),
        "permissions",
        "Auto actions pin their target",
        CheckStatus::Warn,
        detail,
        Some(remedy.into()),
    ))
}

/// Run a command check.
async fn command_check(id: String, category: &str, spec: &CheckSpec, base: &Path) -> CheckResult {
    let status_on_fail = if spec.warn_only { CheckStatus::Warn } else { CheckStatus::Fail };
    let run = match process::Spec::from_argv(&spec.command, base, Duration::from_secs(spec.timeout_secs())) {
        Ok(s) => process::run(s, None).await,
        Err(e) => return result(id, category, &spec.name, status_on_fail, e, spec.remedy.clone()),
    };
    match run {
        Ok(out) if out.success() => result(id, category, &spec.name, CheckStatus::Pass, "passed", None),
        Ok(out) => result(id, category, &spec.name, status_on_fail, out.summary(), spec.remedy.clone()),
        Err(e) => result(id, category, &spec.name, status_on_fail, format!("could not run: {e}"), spec.remedy.clone()),
    }
}

fn program_check(id: String, category: &str, label: String, program: &str, base: &Path, remedy: String) -> CheckResult {
    match process::locate(&process::resolve_program(program, base)) {
        Some(path) => result(id, category, label, CheckStatus::Pass, path.display().to_string(), None),
        None => result(id, category, label, CheckStatus::Fail, format!("`{program}` was not found"), Some(remedy)),
    }
}

/// The warning for an automation that lists an interpreter, with the system's own name for its keychain (#88 T13-F009).
fn any_program_detail(os: &str, names: &str) -> String {
    format!(
        "{names} can start any program, so the list of programs is not a limit for this automation; writes, network and the secret folders stay confined by the sandbox, but on Claude Code it could read {} through a credential helper",
        crate::oswords::keychain_phrase(os)
    )
}

/// Every check for one automation.
pub async fn automation(reg: &Registry, store: &Store, id: &str, now: chrono::DateTime<Utc>) -> HealthReport {
    let subject = format!("automation:{id}");
    let Some(r) = reg.resolve(id) else {
        let checks = reg
            .problems_for("automation", id)
            .into_iter()
            .map(|p| {
                result(
                    "definition".into(),
                    "definition",
                    "Definition",
                    CheckStatus::Fail,
                    p.message.clone(),
                    Some(format!("Fix {}", p.file)),
                )
            })
            .collect::<Vec<_>>();
        let checks = if checks.is_empty() {
            vec![result("definition".into(), "definition", "Definition", CheckStatus::Fail, "no such automation", None)]
        } else {
            checks
        };
        // A definition that does not load (half-written, mid-edit) is still its definition: this stand-in, built without
        // the automation, is never proof that a check passes.
        return HealthReport { partial: true, ..HealthReport::new(subject, checks) };
    };
    let a = r.automation;
    let spec = &a.spec;
    let mut checks = Vec::new();

    let problems = reg.problems_for("automation", id);
    if problems.is_empty() {
        checks.push(result("definition".into(), "definition", "Definition", CheckStatus::Pass, "valid", None));
    }
    for (i, p) in problems.iter().enumerate() {
        checks.push(result(
            format!("definition:{i}"),
            "definition",
            "Definition",
            CheckStatus::Fail,
            p.message.clone(),
            Some(format!("Fix {}", p.file)),
        ));
    }

    // What Hangar may suggest (#14 slice 13): a value it does not know is ignored, loudly.
    let has = |f: &str, m: &str| {
        (f == "capabilities.connectors" && spec.capabilities.connectors.contains_key(m))
            || (f == "send_after" && reg.actions.contains_key(m))
    };
    for (i, w) in spec.analyse.warnings(hangar_core::analyse::AUTOMATION_SKIPPABLE, has).into_iter().enumerate() {
        checks.push(result(
            format!("analyse:{i}"),
            "definition",
            "analyse:",
            CheckStatus::Warn,
            w,
            Some("Fix the analyse: block in automation.yaml".into()),
        ));
    }
    // A general-purpose interpreter can start any program, so for this
    // automation "only listed programs run" no longer holds; the sandbox
    // (writes, hosts) still does. Say so rather than imply otherwise.
    let open: Vec<&str> =
        spec.capabilities.tools.iter().filter(|t| t.hangar().is_none()).map(|t| t.name()).filter(|n| is_interpreter(n)).collect();
    if !open.is_empty() {
        checks.push(result(
            "programs".into(),
            "capabilities",
            "Programs",
            CheckStatus::Warn,
            any_program_detail(std::env::consts::OS, &open.join(", ")),
            Some("Keep its network hosts and write folders tight; drop the interpreter if the job does not need it".into()),
        ));
    }
    // Secrets this automation's runs may read anyway: always loud.
    for secret in &spec.capabilities.secrets {
        checks.push(result(
            format!("secret:{secret}"),
            "capabilities",
            format!("Secret readable: {secret}"),
            CheckStatus::Warn,
            format!("runs may read {secret}, and could send what is in it to any host they may reach"),
            Some("Drop it from capabilities.secrets unless the job needs it; a Hangar-run tool (#16) avoids it".into()),
        ));
    }
    checks.push(scope_check(&spec.permissions, reg));
    checks.extend(target_scope_check(&spec.permissions, reg));
    // Soft limits passed again and again (#25): warnings only.
    checks.extend(crate::limits::checks(store, reg, id, now).await);
    checks.extend(not_looked_through(store, id).await);
    checks.push(match &spec.lifecycle {
        None => result(
            "lifecycle".into(),
            "lifecycle",
            "Lifecycle",
            CheckStatus::Warn,
            "not described: Hangar cannot tell what one case is or when it is done",
            Some("Add `lifecycle:` (case, done_when) or `lifecycle: single`; see `hangar docs automation`".into()),
        ),
        Some(LifecycleSpec::Single) => {
            result("lifecycle".into(), "lifecycle", "Lifecycle", CheckStatus::Pass, "each run is its own case", None)
        }
        Some(LifecycleSpec::Case(l)) => result(
            "lifecycle".into(),
            "lifecycle",
            "Lifecycle",
            CheckStatus::Pass,
            format!("done when {}", l.done_when.trim().trim_end_matches('.')),
            None,
        ),
    });
    // An event source that keeps failing (#22): no events arrive meanwhile.
    if matches!(spec.trigger, hangar_core::spec::automation::TriggerSpec::Event { .. }) {
        let state = store.trigger_state(id).await.unwrap_or_default();
        if let Some(since) = state.failing_since {
            checks.push(result(
                "trigger:failing".into(),
                "trigger",
                "Event source",
                CheckStatus::Warn,
                format!("failing since {}: {}", since.format("%Y-%m-%d %H:%M UTC"), state.last_error.unwrap_or_default()),
                Some("Run the trigger's command from the automation's folder to see why".into()),
            ));
        }
    }
    // An AI tool's readiness (installed, verified, able to run this) is added
    // by the engine, which knows the tools; see `Engine::automation_health`.
    if let Some(ExecutorSpec::Command { command }) = &spec.executor {
        let program = command.first().map(String::as_str).unwrap_or_default();
        checks.push(program_check(
            "executor".into(),
            "executor",
            format!("Executor: {program}"),
            program,
            &a.dir,
            "Fix `executor.command`".into(),
        ));
    }

    if let TriggerSpec::Event { source: EventSourceSpec::Command { command, .. }, .. } = &spec.trigger {
        let program = command.first().map(String::as_str).unwrap_or_default();
        checks.push(program_check(
            "trigger".into(),
            "trigger",
            format!("Event source: {program}"),
            program,
            &a.dir,
            "Fix `trigger.source.command`".into(),
        ));
    }

    for tool in &spec.capabilities.tools {
        let name = tool.name();
        checks.push(program_check(
            format!("tool:{name}"),
            "tool",
            name.to_string(),
            name,
            &a.dir,
            crate::oswords::program_remedy_here(name),
        ));
    }

    for (raw, access) in &spec.capabilities.paths {
        let p = hangar_core::paths::resolve(raw, &a.dir);
        let id = format!("path:{raw}");
        checks.push(match std::fs::metadata(&p) {
            Err(_) => result(
                id,
                "path",
                raw.clone(),
                CheckStatus::Fail,
                format!("{} does not exist", p.display()),
                Some(format!("mkdir -p {}", p.display())),
            ),
            Ok(m) if !can_use(&p, &m, *access) => {
                let (what, fix) = if *access == PathAccess::Write { ("not writable", "u+w") } else { ("not readable", "u+r") };
                result(id, "path", raw.clone(), CheckStatus::Fail, what, Some(format!("chmod {fix} {}", p.display())))
            }
            // Runs with tools are denied the system temp folders as a whole (#40 Y5-F02); opening the
            // way to a grant there would open the folder around it (#40 Z3-F06), so it cannot be read.
            Ok(_) if hangar_core::paths::in_system_temp(&p) => result(
                id,
                "path",
                raw.clone(),
                CheckStatus::Warn,
                "inside a system temp folder, which runs are denied as a whole (other runs' and sessions' files live there), so a run cannot use it",
                Some("Move the folder out of the temp folder and grant it there".into()),
            ),
            Ok(_) => result(id, "path", raw.clone(), CheckStatus::Pass, format!("{access} access"), None),
        });
    }

    let mut pending = Vec::new();
    for g in &r.connectors {
        let id = format!("connector:{}", g.id);
        let label = g.spec.map_or_else(|| g.id.to_string(), |s| s.name.clone());
        match g.spec.and_then(|s| s.check.as_ref()) {
            Some(c) => pending.push((id, label, c.clone())),
            None if g.spec.is_none() => checks.push(result(
                id,
                "connector",
                label,
                CheckStatus::Fail,
                "not defined in connectors.yaml",
                Some("Add it to connectors.yaml".into()),
            )),
            None => checks.push(result(
                id,
                "connector",
                label,
                CheckStatus::Skip,
                format!("{} access; no check defined, so it is unverified", g.level),
                None,
            )),
        }
    }
    // A read grant must not be able to write.
    for g in r.connectors.iter().filter(|g| g.level == hangar_core::enums::AccessLevel::Read) {
        let open: Vec<&str> = g.tools.iter().filter(|t| method_client(t).is_some()).map(String::as_str).collect();
        if !open.is_empty() {
            let name = g.spec.map_or(g.id, |s| s.name.as_str());
            checks.push(result(
                format!("connector-read:{}", g.id),
                "connector",
                format!("{name}: read access"),
                CheckStatus::Warn,
                format!("{} can also send POST and DELETE requests, so this read access can write", open.join(", ")),
                Some(format!("In connectors.yaml, replace them in {name}'s read level with read-only subcommands (gh pr view, gh search)")),
            ));
        }
    }
    // A connector's tools need its hosts; without them they fail in the sandbox.
    for g in &r.connectors {
        let Some(c) = g.spec else { continue };
        if spec.capabilities.network.is_any() {
            continue;
        }
        let granted = spec.capabilities.network.hosts();
        for h in c.hosts.iter().filter(|h| !granted.contains(h)) {
            checks.push(result(
                format!("connector-host:{h}"),
                "connector",
                format!("{}: host {h}", c.name),
                CheckStatus::Warn,
                format!("{} needs {h}, which this automation does not grant, so its tools cannot reach it from a run", c.name),
                Some(format!("Add {h} to capabilities.network")),
            ));
        }
    }
    let connector_results = join_all(pending.iter().map(|(id, label, c)| {
        let c = CheckSpec { name: label.clone(), ..c.clone() };
        let base = reg.layout.root().to_path_buf();
        async move { command_check(id.clone(), "connector", &c, &base).await }
    }))
    .await;
    checks.extend(connector_results);

    for k in &r.knowledge {
        checks.extend(knowledge_checks(k, store, now).await);
    }

    let custom = join_all(spec.health.iter().enumerate().map(|(i, c)| command_check(format!("custom:{i}"), "custom", c, &a.dir))).await;
    checks.extend(custom);

    HealthReport::new(subject, checks)
}

async fn knowledge_checks(k: &hangar_core::registry::Knowledge, store: &Store, now: chrono::DateTime<Utc>) -> Vec<CheckResult> {
    let mut out = Vec::new();
    // A pack that came with an import waits for the owner's Reindex: a run that links it is blocked until then.
    if store.knowledge_held(&k.id).await.unwrap_or(true) {
        out.push(result(
            format!("knowledge:{}:held", k.id),
            "knowledge",
            k.spec.name.clone(),
            CheckStatus::Fail,
            "it came with an imported automation and has not been indexed or fetched",
            Some("Look at its sources, then click Reindex".into()),
        ));
    }
    for s in &k.spec.sources {
        if let Some(p) = s.path() {
            let path = hangar_core::paths::resolve(p, &k.dir);
            if !path.exists() {
                out.push(result(
                    format!("knowledge:{}:{p}", k.id),
                    "knowledge",
                    k.spec.name.clone(),
                    CheckStatus::Fail,
                    format!("{} does not exist", path.display()),
                    Some("Clone or create it, or fix the path".into()),
                ));
            }
        }
    }
    let state = store.knowledge_state(&k.id).await.unwrap_or_default();
    let id = format!("knowledge:{}", k.id);
    let fresh = knowledge::last_fresh(k, &state);
    out.push(match (k.spec.max_staleness_hours, fresh) {
        (_, _) if state.error.is_some() => result(
            id,
            "knowledge",
            k.spec.name.clone(),
            CheckStatus::Warn,
            format!("last refresh failed: {}", state.error.unwrap_or_default()),
            Some("Refresh it from the Knowledge page".into()),
        ),
        (_, _) if state.waiting.is_some() => result(
            id,
            "knowledge",
            k.spec.name.clone(),
            CheckStatus::Warn,
            format!("waiting for your approval: {}", state.waiting.unwrap_or_default()),
            Some("Reindex it from the Knowledge page to approve and fetch it".into()),
        ),
        (Some(max), Some(at)) if now - at > chrono::Duration::hours(max as i64) => {
            let hours = (now - at).num_hours();
            result(
                id,
                "knowledge",
                k.spec.name.clone(),
                CheckStatus::Warn,
                format!("{hours} h old (limit {max} h)"),
                Some("Refresh it from the Knowledge page".into()),
            )
        }
        (Some(_), None) => result(
            id,
            "knowledge",
            k.spec.name.clone(),
            CheckStatus::Warn,
            "never refreshed",
            Some("Refresh it from the Knowledge page".into()),
        ),
        (_, Some(at)) => {
            result(id, "knowledge", k.spec.name.clone(), CheckStatus::Pass, format!("fresh as of {}", at.format("%Y-%m-%d %H:%M")), None)
        }
        (None, None) => result(id, "knowledge", k.spec.name.clone(), CheckStatus::Pass, "no freshness limit", None),
    });
    out
}

/// App-wide checks: disk space (`free_gb`, measured by the engine) and
/// definition problems (the engine adds the default AI tool's readiness).
pub async fn app(reg: &Registry, free_gb: Option<f64>, desktop: &crate::notify::DesktopStatus) -> HealthReport {
    let mut checks = Vec::new();
    checks.push(disk_check(reg.settings.min_free_disk_gb, free_gb));
    checks.extend(desktop_check(desktop));
    // Whether a run's leftover processes can be looked for at all (#88 T13-F008).
    checks.extend(process_check(tokio::task::spawn_blocking(hangar_confine::survivors::can_look).await.unwrap_or(Ok(()))));
    // Under WSL, what is denied on the Windows drives (#81).
    let wsl = hangar_core::wsl::detect();
    checks.extend(crate::windows::windows_check(wsl, &hangar_core::windrives::scan_real(wsl), hangar_core::wsl::interop_on()));
    // What Hangar may suggest for the home (#76): a word it does not know is ignored, loudly. `alerts.quiet.<target>` is a member.
    let target = |f: &str, m: &str| {
        f == "alerts.quiet"
            && (m == "macos"
                || m.parse::<hangar_core::alerts::ChannelKind>().is_ok_and(|k| hangar_core::alerts::ChannelKind::targets().any(|t| t == k)))
    };
    for (i, w) in reg.settings.analyse.warnings(hangar_core::analyse::HOME_SKIPPABLE, target).into_iter().enumerate() {
        checks.push(result(
            format!("home-analyse:{i}"),
            "settings",
            "analyse:",
            CheckStatus::Warn,
            w,
            Some("Fix the analyse: block in hangar.yaml".into()),
        ));
    }
    let passed: Vec<&str> = reg.settings.pass_env.iter().map(String::as_str).filter(|v| hangar_core::secrets::looks_secret(v)).collect();
    if !passed.is_empty() {
        checks.push(result(
            "pass-env".into(),
            "settings",
            "Variables passed to AI tools",
            CheckStatus::Warn,
            format!("pass_env gives every AI tool {}, which look like secrets; an agent can read them", passed.join(", ")),
            Some("Pass only what the tools need, from hangar.yaml".into()),
        ));
    }
    for (id, a) in &reg.actions {
        let rule = |f: &str, m: &str| f == "action.contract" && hangar_core::analyse::CONTRACT_KEYS.contains(&m);
        for (i, w) in a.analyse.warnings(hangar_core::analyse::ACTION_SKIPPABLE, rule).into_iter().enumerate() {
            checks.push(result(
                format!("analyse:{id}:{i}"),
                "definition",
                format!("analyse: of {id}"),
                CheckStatus::Warn,
                w,
                Some("Fix the analyse: block in actions.yaml".into()),
            ));
        }
    }
    let n = reg.problems.len();
    checks.push(if n == 0 {
        result("definitions".into(), "definition", "Definitions", CheckStatus::Pass, "every definition is valid", None)
    } else {
        result(
            "definitions".into(),
            "definition",
            "Definitions",
            CheckStatus::Warn,
            format!("{n} problem(s) in the definitions"),
            Some("See the problems list on the Health page".into()),
        )
    });
    HealthReport::new("app", checks)
}

/// The menu bar app's row (#91): none unless it is installed; a warning while it is older than Hangar, which still
/// works but may not know a newer answer.
pub fn menubar_check(v: &crate::app::MenuBarView) -> Option<CheckResult> {
    let version = v.version.as_deref().filter(|_| v.installed)?;
    let label = "Menu bar app";
    Some(if v.outdated {
        result(
            "menubar".into(),
            "app",
            label,
            CheckStatus::Warn,
            format!("Hangar.app is {version} and Hangar is {}", v.hangar_version),
            Some("hangar app install".into()),
        )
    } else {
        let seen = v.last_seen.map_or("not connected yet".to_string(), |t| format!("connected {}", t.format("%Y-%m-%d %H:%M UTC")));
        result("menubar".into(), "app", label, CheckStatus::Pass, format!("Hangar.app {version}, {seen}"), None)
    })
}

/// Whether Hangar can look for processes a run left running (#88 T13-F008): through the kernel's `/proc`, or the
/// `ps` and `lsof` programs. A row only when it cannot: without it a run's background commands may go unseen, and the
/// owner would otherwise learn it from an Inbox item per run. Names what to install.
pub fn process_check(look: Result<(), String>) -> Option<CheckResult> {
    let why = look.err()?;
    Some(result(
        "processes".into(),
        "system",
        "Looking for processes a run left running",
        CheckStatus::Fail,
        why,
        Some(process_remedy(cfg!(target_os = "linux")).into()),
    ))
}

/// What to do about it, in this platform's words (#88 mcr-9).
fn process_remedy(linux: bool) -> &'static str {
    if linux {
        "Install the procps and lsof packages (`apt install procps lsof`), then restart Hangar"
    } else {
        "Make sure `ps` and `lsof` can run from Hangar's environment (they come with macOS), then restart Hangar"
    }
}

/// Whether alerts can show as desktop notifications (#51). `None` when this home does not use
/// them (`notifications: false`, or a notifier that shows nothing). A warning, never a failure:
/// alerts still reach every chat channel, so nothing is lost.
pub fn desktop_check(status: &crate::notify::DesktopStatus) -> Option<CheckResult> {
    use crate::notify::DesktopStatus;
    let label = "Desktop notifications";
    Some(match status {
        // Not known yet: no row rather than a guess; the next look has the answer.
        DesktopStatus::Off | DesktopStatus::Checking => return None,
        DesktopStatus::Available => {
            result("notifications".into(), "settings", label, CheckStatus::Pass, "alerts show as desktop notifications", None)
        }
        DesktopStatus::Unavailable(why) => result(
            "notifications".into(),
            "settings",
            label,
            CheckStatus::Warn,
            why.clone(),
            Some("Route alerts to Slack, Telegram or another chat on the Alerts page".into()),
        ),
    })
}

/// What happens to a proxy variable that holds a user name or password: AI tools get it
/// without them (a pass), unless `pass_env` names it, which a run's commands may then see
/// (a warning; #40 Z4-F06). Names only, never the value.
pub fn proxy_credentials_check(env: &[(String, String)], pass_env: &[String]) -> Option<CheckResult> {
    let names = hangar_core::secrets::proxy_vars_with_credentials(env);
    if names.is_empty() {
        return None;
    }
    let (passed, stripped): (Vec<String>, Vec<String>) = names.into_iter().partition(|n| pass_env.contains(n));
    let check = |status, detail, fix: Option<&str>| {
        Some(result("proxy-credentials".into(), "settings", "Proxy with a password", status, detail, fix.map(Into::into)))
    };
    if passed.is_empty() {
        return check(CheckStatus::Pass, format!("AI tools get {} without its proxy user name and password", stripped.join(", ")), None);
    }
    check(
        CheckStatus::Warn,
        format!("pass_env gives every AI tool {} with its proxy user name or password, which a run's commands may see", passed.join(", ")),
        Some("Use a proxy that needs no password for Hangar, or take the name out of pass_env if the tools reach their API without it"),
    )
}

/// The audit log's hash chain (#10): a broken link means an entry was edited
/// or removed after it was written.
pub fn audit_chain(check: Result<hangar_store::ChainCheck, String>) -> CheckResult {
    let label = "Audit log";
    match check {
        Ok(c) if c.ok => result(
            "audit".into(),
            "audit",
            label,
            CheckStatus::Pass,
            format!("{} entries, unchanged since they were written", c.rows),
            None,
        ),
        Ok(c) => result(
            "audit".into(),
            "audit",
            label,
            CheckStatus::Fail,
            format!("entry {} was changed or an entry before it removed", c.first_bad.unwrap_or_default()),
            Some("Someone with access to state/hangar.db changed the record; find out who before trusting it".into()),
        ),
        Err(e) => result("audit".into(), "audit", label, CheckStatus::Warn, format!("could not check: {e}"), None),
    }
}

/// Below this share of `min_free_disk_gb`, runs wait (#19).
pub const DISK_FLOOR_SHARE: f64 = 0.2;

/// The free space under which runs wait, in GB (0: never).
pub fn disk_floor_gb(min_free_disk_gb: u64) -> f64 {
    min_free_disk_gb as f64 * DISK_FLOOR_SHARE
}

/// An amount of disk space as people read it: MB under 1 GB, rounded down,
/// so an amount under a floor never reads as the floor.
pub fn space_text(gb: f64) -> String {
    if gb < 1.0 { format!("{:.0} MB", (gb * 1024.0).floor()) } else { format!("{:.2} GB", (gb * 100.0).floor() / 100.0) }
}

/// The Free disk check (#19): warn below `min_free_disk_gb`, fail below a
/// fifth of it (runs wait), skip when it could not be measured.
pub fn disk_check(min_free_disk_gb: u64, free_gb: Option<f64>) -> CheckResult {
    let floor = disk_floor_gb(min_free_disk_gb);
    let remedy = || Some("Free some disk space".to_string());
    match free_gb {
        None => result("disk".into(), "disk", "Free disk", CheckStatus::Skip, "could not measure", None),
        Some(gb) if gb < floor => result(
            "disk".into(),
            "disk",
            "Free disk",
            CheckStatus::Fail,
            format!("{} free: runs wait until there is at least {}", space_text(gb), space_text(floor)),
            remedy(),
        ),
        Some(gb) if gb < min_free_disk_gb as f64 => {
            result("disk".into(), "disk", "Free disk", CheckStatus::Warn, format!("{} free", space_text(gb)), remedy())
        }
        Some(gb) => result("disk".into(), "disk", "Free disk", CheckStatus::Pass, format!("{} free", space_text(gb)), None),
    }
}

/// Free space on the filesystem holding `path`, in GB (`df -Pk`).
pub(crate) async fn free_disk_gb(path: &Path) -> Option<f64> {
    let probe = path.ancestors().find(|p| p.exists())?;
    let spec = process::Spec {
        clear_env: None,
        program: "df".into(),
        args: vec!["-Pk".into(), probe.display().to_string()],
        cwd: None,
        env: Default::default(),
        stdin: None,
        timeout: Duration::from_secs(5),
    };
    let out = process::run(spec, None).await.ok()?;
    parse_df_available_kb(&out.stdout).map(|kb| kb as f64 / 1024.0 / 1024.0)
}

fn parse_df_available_kb(text: &str) -> Option<u64> {
    text.lines().nth(1)?.split_whitespace().nth(3)?.parse().ok()
}

fn is_pipe_or_socket(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt as _;
    let t = m.file_type();
    t.is_fifo() || t.is_socket()
}

/// Whether this user can really use a path grant, asked of the kernel (`access(2)`, which weighs the owner, the
/// groups, ACLs and a read-only mount) without opening or creating anything: a grant on a pipe or device is not
/// opened (an open of a FIFO with no peer never returns, R12-F001), a cloud placeholder is not downloaded and
/// concurrent checks of one folder cannot collide. A pipe or a socket is not a grant a run can use; a device
/// (`/dev/null`, a terminal) is judged by `access(2)` like a file. The permission bits
/// alone say nothing about the owner or the mount (R12-F001).
fn can_use(p: &Path, m: &std::fs::Metadata, access: PathAccess) -> bool {
    use rustix::fs::Access;
    if is_pipe_or_socket(m) {
        return false;
    }
    let wanted = match (access, m.is_dir()) {
        (PathAccess::Write, true) => Access::WRITE_OK | Access::EXEC_OK,
        (PathAccess::Write, false) => Access::WRITE_OK,
        _ => Access::READ_OK,
    };
    rustix::fs::access(p, wanted).is_ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_interpreter_warning_names_the_systems_keychain() {
        let mac = super::any_program_detail("macos", "sh");
        assert!(mac.starts_with("sh can start any program"), "{mac}");
        assert!(mac.ends_with("it could read the system keychain (macOS keychain) through a credential helper"), "{mac}");
        let linux = super::any_program_detail("linux", "python3, sh");
        assert!(linux.starts_with("python3, sh can start any program"), "{linux}");
        assert!(linux.ends_with("it could read the system keychain (GNOME Keyring or KWallet) through a credential helper"), "{linux}");
    }

    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_path_grant_is_tested_for_real_access_not_for_permission_bits() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let set = |p: &Path, mode| std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).expect("chmod");
        let meta = |p: &Path| std::fs::metadata(p).expect("meta");
        assert!(can_use(dir.path(), &meta(dir.path()), PathAccess::Write));
        assert!(can_use(dir.path(), &meta(dir.path()), PathAccess::Read));
        assert_eq!(std::fs::read_dir(dir.path()).expect("list").count(), 0, "nothing is created to check a grant");
        // Group and others may write, the owner (this user) may not: like a folder owned by someone else.
        // `readonly()` is false for it, which is what let the old check pass.
        set(dir.path(), 0o577);
        if std::fs::File::create(dir.path().join("root-check")).is_ok() {
            return; // root ignores permission bits: nothing to show
        }
        let m = meta(dir.path());
        assert!(!m.permissions().readonly());
        assert!(!can_use(dir.path(), &m, PathAccess::Write), "0577 is not writable for its owner");
        assert!(can_use(dir.path(), &m, PathAccess::Read));
        set(dir.path(), 0o333); // writable but not listable
        assert!(!can_use(dir.path(), &meta(dir.path()), PathAccess::Read));
        set(dir.path(), 0o755);
        let f = dir.path().join("f");
        std::fs::write(&f, "x").expect("write");
        assert!(can_use(&f, &meta(&f), PathAccess::Write) && can_use(&f, &meta(&f), PathAccess::Read));
        assert_eq!(std::fs::read_to_string(&f).expect("read"), "x", "the file is untouched");
        set(&f, 0o444);
        assert!(!can_use(&f, &meta(&f), PathAccess::Write));
        set(&f, 0o222);
        assert!(!can_use(&f, &meta(&f), PathAccess::Read));
        set(&f, 0o644);
    }

    /// Audit #88 (triggers2-4): a write grant on a device that takes writes passes, like it did before.
    #[cfg(unix)]
    #[test]
    fn a_grant_on_a_device_is_judged_by_access_like_a_file() {
        let m = std::fs::metadata("/dev/null").expect("meta");
        assert!(can_use(Path::new("/dev/null"), &m, PathAccess::Write) && can_use(Path::new("/dev/null"), &m, PathAccess::Read));
        let dir = tempfile::tempdir().expect("tempdir");
        let sock = dir.path().join("s.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&sock).expect("bind");
        let m = std::fs::metadata(&sock).expect("meta");
        assert!(!can_use(&sock, &m, PathAccess::Write), "a socket is not usable");
    }

    /// R12-F001 (review): a grant on a pipe is judged without opening it (an open waits for a peer for ever), and
    /// checks of one folder at once do not disturb each other.
    #[cfg(unix)]
    #[test]
    fn a_grant_on_a_pipe_is_not_opened_and_checks_of_one_folder_do_not_collide() {
        let dir = tempfile::tempdir().expect("tempdir");
        let fifo = dir.path().join("feed.txt");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo").success());
        let (tx, rx) = std::sync::mpsc::channel();
        let p = fifo.clone();
        // A hang guard only: the answer comes at once.
        std::thread::spawn(move || {
            let m = std::fs::metadata(&p).expect("meta");
            let _ = tx.send((can_use(&p, &m, PathAccess::Read), can_use(&p, &m, PathAccess::Write)));
        });
        let answer = rx.recv_timeout(std::time::Duration::from_secs(30)).expect("the check did not return: it waits on the pipe");
        assert_eq!(answer, (false, false), "a pipe is not a file or folder a run can use");
        let m = std::fs::metadata(dir.path()).expect("meta");
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let (d, m) = (dir.path().to_path_buf(), m.clone());
                std::thread::spawn(move || (0..50).all(|_| can_use(&d, &m, PathAccess::Write)))
            })
            .collect();
        assert!(handles.into_iter().all(|h| h.join().expect("thread")), "no check reports a writable folder as failed");
    }

    #[test]
    fn a_proxy_password_is_stripped_or_warned_about_without_showing_it() {
        let env = vec![("HTTPS_PROXY".to_string(), "http://sam:hunter2@proxy.example:3128".to_string())];
        let c = proxy_credentials_check(&env, &["HTTPS_PROXY".to_string()]).expect("a warning");
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("HTTPS_PROXY") && !c.detail.contains("hunter2") && !c.detail.contains("sam"), "{}", c.detail);
        let c = proxy_credentials_check(&env, &[]).expect("said");
        assert_eq!(c.status, CheckStatus::Pass, "stripped from what the tools get");
        assert!(c.detail.contains("without") && !c.detail.contains("hunter2"), "{}", c.detail);
        assert!(proxy_credentials_check(&[("HTTPS_PROXY".to_string(), "http://proxy.example:3128".to_string())], &[]).is_none());
    }

    /// #88 T13-F008: a machine that cannot look for a run's leftover processes fails Health and names the packages.
    #[test]
    fn a_machine_that_cannot_look_for_leftover_processes_fails_health_and_names_the_packages() {
        assert!(process_check(Ok(())).is_none(), "no row when it works");
        let c = process_check(Err("Hangar cannot read which processes run".into())).expect("a row");
        assert_eq!((c.status, c.id.as_str()), (CheckStatus::Fail, "processes"));
        assert!(c.detail.contains("which processes") && c.remedy.as_deref() == Some(process_remedy(cfg!(target_os = "linux"))), "{c:?}");
        let (linux, other) = (process_remedy(true), process_remedy(false));
        assert!(linux.contains("procps") && linux.contains("lsof") && linux.contains("apt"), "{linux}");
        assert!(!other.contains("apt") && !other.contains("procps") && other.contains("lsof"), "{other}");
    }

    #[test]
    fn free_disk_warns_below_the_setting_and_fails_below_a_fifth_of_it() {
        let check = |min, free| {
            let c = disk_check(min, free);
            (c.status, c.detail)
        };
        assert_eq!(check(5, Some(42.257)), (CheckStatus::Pass, "42.25 GB free".into()));
        assert_eq!(check(5, Some(3.0)), (CheckStatus::Warn, "3.00 GB free".into()));
        assert_eq!(check(5, Some(0.5)), (CheckStatus::Fail, "512 MB free: runs wait until there is at least 1.00 GB".into()));
        assert_eq!(check(50, Some(9.999)).1, "9.99 GB free: runs wait until there is at least 10.00 GB", "never the floor itself");
        assert_eq!(check(0, Some(0.01)), (CheckStatus::Pass, "10 MB free".into()), "0 turns both off");
        assert_eq!(check(5, None).0, CheckStatus::Skip, "unmeasured is never full");
        assert_eq!((disk_floor_gb(5), disk_floor_gb(0)), (1.0, 0.0));
    }

    #[test]
    fn a_broken_audit_chain_fails_and_says_where() {
        let ok = audit_chain(Ok(hangar_store::ChainCheck { ok: true, rows: 3, first_bad: None }));
        assert_eq!((ok.status, ok.detail.as_str()), (CheckStatus::Pass, "3 entries, unchanged since they were written"));
        let bad = audit_chain(Ok(hangar_store::ChainCheck { ok: false, rows: 3, first_bad: Some("a2".into()) }));
        assert!(bad.status == CheckStatus::Fail && bad.detail.contains("a2") && bad.remedy.is_some(), "{bad:?}");
        assert_eq!(audit_chain(Err("locked".into())).status, CheckStatus::Warn);
    }

    /// #40 Y6-F05: an auto action to a drafted target with no `contract.targets` is warned about.
    #[test]
    fn an_auto_action_to_a_drafted_target_without_a_pinned_target_warns() {
        let t = tempfile::tempdir().expect("tempdir");
        fs::write(
            t.path().join("actions.yaml"),
            "comment:\n  name: Comment\n  type: command\n  command: [gh, issue, comment, '{target}']\n  stdin: body\npinned:\n  name: Pinned\n  type: command\n  command: [gh, issue, comment, '{target}']\n  contract: { targets: ['https://github.com/a/b/issues/*'] }\nlog:\n  name: Log\n  type: command\n  command: [sh, -c, 'cat > /dev/null']\n  stdin: body\nstdin-target:\n  name: Out\n  type: command\n  command: [cat]\n  stdin: target\nhand:\n  name: Hand\n  type: manual\n",
        )
        .expect("actions");
        let reg = Registry::load(t.path());
        assert!(reg.problems.is_empty(), "{:?}", reg.problems);
        let perms = |y: &str| -> hangar_core::spec::automation::PermissionsSpec { hangar_core::yaml::from_str(y).expect("permissions") };
        let c =
            target_scope_check(&perms("default: never\ncomment: auto\npinned: auto\nlog: auto\nhand: auto\n"), &reg).expect("a warning");
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.starts_with("comment may carry out"), "{}", c.detail);
        assert!(c.remedy.as_deref().is_some_and(|r| r.contains("targets")));
        let all = target_scope_check(&perms("default: auto\n"), &reg).expect("default auto covers every action");
        assert!(all.detail.contains("comment") && all.detail.contains("stdin-target") && !all.detail.contains("pinned"), "{}", all.detail);
        assert!(target_scope_check(&perms("default: approve\ncomment: approve\npinned: auto\nlog: auto\n"), &reg).is_none());
    }

    #[test]
    fn generic_clients_in_a_rule_are_found() {
        assert_eq!(method_client("Bash(gh api -X GET *)"), Some("gh api"));
        assert_eq!(method_client("Bash(curl:*)"), Some("curl"));
        assert_eq!(method_client("Bash(gh pr view *)"), None);
        assert_eq!(method_client("Bash(curlie *)"), None);
        assert_eq!(method_client("mcp__x__get"), None);
    }
    use std::fs;

    #[test]
    fn df_output_parses() {
        let text = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk3s1 971350180 600000000 300000000 67% /\n";
        assert_eq!(parse_df_available_kb(text), Some(300_000_000));
        assert_eq!(parse_df_available_kb("garbage"), None);
    }

    /// A program that runs commands from its own arguments lifts the program list like a shell does (#88 T13-F002),
    /// a versioned interpreter included.
    #[tokio::test]
    async fn programs_that_run_their_arguments_lift_the_program_list() {
        let t = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(t.path().join("automations/a")).expect("mkdir");
        fs::write(
            t.path().join("automations/a/automation.yaml"),
            "name: A\nexecutor: { type: command, command: [sh, -c, 'true'] }\ncapabilities:\n  tools: [tar, rsync, flock, python3.12, ls, cat]\n",
        )
        .expect("write");
        let reg = Registry::load(t.path());
        assert!(reg.problems.is_empty(), "{:#?}", reg.problems);
        let store = Store::in_memory().expect("store");
        let report = automation(&reg, &store, "a", chrono::Utc::now()).await;
        let programs = report.checks.iter().find(|c| c.id == "programs").expect("a warning");
        assert!(programs.detail.starts_with("tar, rsync, flock, python3.12 can start any program"), "{}", programs.detail);
        for name in ["sudo", "dash", "pypy3", "ruby3.3", "node22", "pwsh", "systemd-run", "busybox", "less", "script"] {
            assert!(is_interpreter(name), "{name}");
        }
        for name in ["ls", "cat", "grep", "jq", "curl", "gh", "python-foo", "tarball", ""] {
            assert!(!is_interpreter(name), "{name}");
        }
    }

    #[tokio::test]
    async fn declared_capabilities_become_checks() {
        let t = tempfile::tempdir().expect("tempdir");
        // A writable folder outside the home (agents never write inside it).
        let work = tempfile::tempdir().expect("tempdir");
        let w = |rel: &str, text: &str| {
            let p = t.path().join(rel);
            fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            fs::write(p, text).expect("write");
        };
        w(
            "connectors.yaml",
            "ok:\n  name: Ok\n  levels: { read: [a] }\n  check: { name: x, command: [\"true\"] }\nbad:\n  name: Bad\n  levels: { read: [a] }\n  check: { name: x, command: [\"false\"], remedy: Log in }\nunchecked:\n  name: Unchecked\n  levels: { read: [a] }\n  hosts: [api.example.com]\napi:\n  name: Api\n  levels: { read: [\"Bash(gh api -X GET *)\"] }\n",
        );
        w("knowledge/notes/knowledge.yaml", "name: Notes\nsources: [{ type: dir, path: /definitely/missing }]\n");
        w(
            "automations/a/automation.yaml",
            &format!(
                "name: A\nexecutor: {{ type: command, command: [sh, -c, 'true'] }}\nknowledge: [notes]\ncapabilities:\n  tools: [sh, no-such-tool-xyz]\n  paths: {{ {}: write, /nope/nope: read }}\n  connectors: {{ ok: read, bad: read, unchecked: read, api: read }}\nhealth:\n  - {{ name: Soft, command: [\"false\"], warn_only: true }}\n",
                work.path().display()
            ),
        );
        let reg = Registry::load(t.path());
        assert!(reg.problems.is_empty(), "{:#?}", reg.problems);
        let store = Store::in_memory().expect("store");
        let report = automation(&reg, &store, "a", chrono::Utc::now()).await;
        let status = |id: &str| report.checks.iter().find(|c| c.id == id).map(|c| c.status);
        assert_eq!(status("executor"), Some(CheckStatus::Pass));
        assert_eq!(status("tool:sh"), Some(CheckStatus::Pass));
        assert_eq!(status("tool:no-such-tool-xyz"), Some(CheckStatus::Fail));
        assert_eq!(status("path:/nope/nope"), Some(CheckStatus::Fail));
        // A folder under the system temp folder (where tempdirs live) cannot be used by a run (#40 Z3-F06).
        assert_eq!(status(&format!("path:{}", work.path().display())), Some(CheckStatus::Warn));
        assert_eq!(status("connector:ok"), Some(CheckStatus::Pass));
        assert_eq!(status("connector:bad"), Some(CheckStatus::Fail));
        assert_eq!(status("connector:unchecked"), Some(CheckStatus::Skip));
        assert_eq!(status("connector-host:api.example.com"), Some(CheckStatus::Warn), "its host is not granted");
        assert_eq!(status("connector-read:api"), Some(CheckStatus::Warn), "gh api can POST");
        assert_eq!(status("connector-read:ok"), None);
        assert_eq!(status("knowledge:notes:/definitely/missing"), Some(CheckStatus::Fail));
        assert_eq!(status("custom:0"), Some(CheckStatus::Warn));
        let programs = report.checks.iter().find(|c| c.id == "programs").expect("sh is an interpreter");
        assert_eq!(programs.status, CheckStatus::Warn);
        assert!(programs.detail.starts_with("sh can start any program"), "{}", programs.detail);
        assert_eq!(report.status, CheckStatus::Fail);
        let tool = report.checks.iter().find(|c| c.id == "tool:no-such-tool-xyz").expect("present");
        assert_eq!(tool.remedy.as_deref(), Some(crate::oswords::program_remedy_here("no-such-tool-xyz").as_str()));
    }

    /// R12-F001: a write grant to a folder this user cannot write fails, though some other class has the write bit.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_write_grant_to_a_folder_this_user_cannot_write_fails() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().expect("tempdir");
        let work = tempfile::tempdir().expect("tempdir");
        fs::set_permissions(work.path(), fs::Permissions::from_mode(0o577)).expect("chmod");
        if fs::File::create(work.path().join("root-check")).is_ok() {
            return; // root ignores permission bits
        }
        fs::create_dir_all(t.path().join("automations/a")).expect("mkdir");
        let yaml = format!(
            "name: A\nexecutor: {{ type: command, command: [sh, -c, 'true'] }}\ncapabilities:\n  paths: {{ {}: write }}\n",
            work.path().display()
        );
        fs::write(t.path().join("automations/a/automation.yaml"), yaml).expect("write");
        let reg = Registry::load(t.path());
        let report = automation(&reg, &Store::in_memory().expect("store"), "a", chrono::Utc::now()).await;
        let c = report.checks.iter().find(|c| c.category == "path").expect("path check");
        assert_eq!((c.status, c.detail.as_str()), (CheckStatus::Fail, "not writable"));
        assert!(c.remedy.as_deref().is_some_and(|r| r.starts_with("chmod u+w")));
        fs::set_permissions(work.path(), fs::Permissions::from_mode(0o333)).expect("chmod");
        let report = automation(&reg, &Store::in_memory().expect("store"), "a", chrono::Utc::now()).await;
        let c = report.checks.iter().find(|c| c.category == "path").expect("path check");
        assert_ne!(c.detail, "not readable", "a write grant is not a read check");
        fs::set_permissions(work.path(), fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    #[tokio::test]
    async fn an_unloadable_automation_reports_its_problems() {
        let t = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(t.path().join("automations/x")).expect("mkdir");
        fs::write(t.path().join("automations/x/automation.yaml"), "name: [").expect("write");
        let reg = Registry::load(t.path());
        let report = automation(&reg, &Store::in_memory().expect("store"), "x", chrono::Utc::now()).await;
        assert_eq!(report.status, CheckStatus::Fail);
        assert!(report.checks[0].remedy.as_deref().is_some_and(|r| r.contains("automation.yaml")));
    }

    fn run(id: &str, at: i64, status: hangar_core::enums::RunStatus, error: &str) -> hangar_core::model::Run {
        hangar_core::model::Run {
            id: id.into(),
            automation_id: "a".into(),
            case_id: None,
            trigger: hangar_core::enums::TriggerKind::Manual,
            title: "A run".into(),
            status,
            closure: hangar_core::enums::Closure::Open,
            summary: None,
            error: Some(error.into()),
            inputs: serde_json::json!({}),
            event: None,
            findings: vec![],
            cost_usd: None,
            agent: None,
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: Default::default(),
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
            created_at: chrono::DateTime::from_timestamp(1_700_000_000 + at, 0).expect("time"),
            started_at: None,
            finished_at: None,
        }
    }

    #[tokio::test]
    async fn a_folder_too_large_to_look_through_is_a_warning_until_the_next_run_starts() {
        use hangar_core::enums::RunStatus::{Failed, Running};
        let store = Store::in_memory().expect("store");
        let error = "Claude Code was not started: Hangar could not look through /work/release-check for hard links: it holds more than 5000000 entries.";
        store.save_run(run("r1", 0, Failed, error)).await.expect("run");
        let check = not_looked_through(&store, "a").await.expect("a warning");
        assert_eq!(check.status, CheckStatus::Warn, "a warning never blocks a run");
        assert!(check.detail.contains("/work/release-check") && check.detail.contains("5000000 entries"), "{}", check.detail);
        assert!(check.remedy.as_deref().is_some_and(|r| r.contains("smaller writable folder")));
        assert!(not_looked_through(&store, "other").await.is_none(), "another automation is not affected");
        // The next run clears it; an unrelated failure is not this problem.
        store.save_run(run("r2", 1, Running, "")).await.expect("run");
        assert!(not_looked_through(&store, "a").await.is_none());
        store.save_run(run("r3", 2, Failed, "the tool crashed")).await.expect("run");
        assert!(not_looked_through(&store, "a").await.is_none());
    }
}
