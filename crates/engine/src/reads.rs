//! `reads: granted` in the engine (#69): which folders an AI-tool run may read beyond its workspace and
//! its path grants, what its recent runs read outside them, the one-click offer to grant that (with Undo),
//! and the switch itself.
//!
//! - [`plan_for`] is the run's read plan: its automation folder, the knowledge packs it links and the
//!   folders its programs are found in. `None` for a home on `open` and for a command automation.
//! - [`reads_report`] says, per automation, which files and folders its recent runs' tool calls named that no
//!   grant covers. **What it can see:** the paths a call's input or a shell command's text names (`Read`,
//!   `Grep`, `cat ~/x`, `ls /srv/y`, `$HOME/z`), in the last runs' transcripts, that exist now and whose call did not
//!   end in an error. **What it cannot:** what a program reads by itself (`git` reading `~/.gitconfig`, a script
//!   reading its config), paths built at run time (`$X/y`, a glob, a path relative to a folder it `cd`ed into),
//!   and anything a run never tried. A clean report is therefore never proof that switching is safe; it lists
//!   what is known to break.
//! - [`Engine::add_read_grants`] and [`Engine::undo_read_grants`] write and put back exactly the lines shown.
//! - [`Engine::set_reads`] switches the home, naming the automations that would lose access.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::Duration;
use hangar_confine::reads::{ReadPlan, system_reads, tool_dirs};
use hangar_core::enums::Reads;
use hangar_core::model::AuditEntry;
use hangar_core::paths::real;
use hangar_core::registry::{Registry, Resolved};
use hangar_core::spec::Settings;
use hangar_core::tag_edit::{line_diff, nested_value, set_nested_key, set_top_entry};
use hangar_store::{RunFilter, Store};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{Engine, EngineError, Result};

/// How many of an automation's latest runs, and how far back, the report reads.
pub const RUNS_LOOKED_AT: usize = 20;
pub const WINDOW_DAYS: i64 = 30;
/// The most paths offered for one automation at once; the rest wait for the next look.
pub const MAX_OFFERED: usize = 12;
/// The most of one transcript read, as for usage (`cap_tune`).
const MAX_TRANSCRIPT: u64 = 32 * 1024 * 1024;

/// The extra folders a granted run may read, besides its workspace and its path grants.
pub fn extras(r: &Resolved<'_>, path_var: &str, home: &Path) -> Vec<PathBuf> {
    let mut out = vec![real(&r.automation.dir)];
    out.extend(r.knowledge.iter().map(|k| real(&k.dir)));
    out.extend(tool_dirs(path_var, home));
    out
}

/// What a run of `r` may read under the home's `reads` setting: `None` on `open` or for a command automation
/// (which no AI tool runs).
pub fn plan_for(settings: &Settings, r: &Resolved<'_>) -> Option<ReadPlan> {
    if settings.reads != Reads::Granted || r.executor.agent().is_none() {
        return None;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let path = std::env::var("PATH").unwrap_or_default();
    Some(ReadPlan::here(extras(r, &path, &home)))
}

// ---- what a transcript names ------------------------------------------------------------------

/// Words of a shell command: split on whitespace, quotes and the characters that end a path in a command line.
fn words(cmd: &str) -> impl Iterator<Item = &str> {
    cmd.split(|c: char| c.is_whitespace() || "\"'`;|&<>()=,:{}[]*?!#".contains(c)).filter(|w| !w.is_empty())
}

/// A word as an absolute path: `/x`, `~/x`, `$HOME/x`, `${HOME}/x`.
fn absolute(word: &str, home: &Path) -> Option<PathBuf> {
    let word = word.trim_end_matches(['.', '/']);
    let rest = word
        .strip_prefix("~/")
        .or_else(|| word.strip_prefix("$HOME/"))
        .or_else(|| word.strip_prefix("${HOME}/"))
        .map(|r| home.join(r))
        .or_else(|| (word.starts_with('/') && !word.starts_with("//") && word.len() > 1).then(|| PathBuf::from(word)))?;
    Some(rest)
}

/// The strings a tool call's input holds, leaving out the text a write carries.
fn input_strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| input_strings(x, out)),
        Value::Object(o) => o
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "content" | "new_string" | "old_string" | "new_source"))
            .for_each(|(_, x)| input_strings(x, out)),
        _ => {}
    }
}

/// The existing paths the successful calls of one transcript named (Claude Code's `stream-json` shape, which
/// every executor writes): their real paths, sorted and without repeats.
pub fn named_paths(transcript: &str, home: &Path, exists: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut calls: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut failed: BTreeSet<String> = BTreeSet::new();
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        for c in v.pointer("/message/content").and_then(Value::as_array).into_iter().flatten() {
            let id = c["id"].as_str().or(c["tool_use_id"].as_str()).unwrap_or_default().to_string();
            match c["type"].as_str() {
                Some("tool_use") => {
                    let mut strings = Vec::new();
                    input_strings(&c["input"], &mut strings);
                    calls.entry(id).or_default().extend(strings);
                }
                Some("tool_result") if c["is_error"].as_bool() == Some(true) => {
                    failed.insert(id);
                }
                _ => {}
            }
        }
    }
    let mut out: BTreeSet<PathBuf> = BTreeSet::new();
    for (id, strings) in &calls {
        if failed.contains(id) {
            continue;
        }
        for s in strings {
            for w in words(&s.replace("${HOME}", "$HOME")) {
                if let Some(p) = absolute(w, home).map(|p| real(&p)).filter(|p| exists(p)) {
                    out.insert(p);
                }
            }
        }
    }
    out.into_iter().collect()
}

// ---- the report -------------------------------------------------------------------------------

/// One path some recent runs read that no grant covers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OutsideRead {
    /// As the grant would name it (`~/…` under the home folder).
    pub path: String,
    pub folder: bool,
    /// In how many of the runs looked at.
    pub runs: usize,
}

/// What one automation's recent runs read outside what a `granted` run may.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AutomationReads {
    pub id: String,
    pub name: String,
    /// AI-tool runs read, newest first.
    pub runs_looked_at: usize,
    /// What a grant would let them keep reading.
    pub outside: Vec<OutsideRead>,
    /// More than [`MAX_OFFERED`]: how many were left for the next look.
    pub more: usize,
    /// Paths they read that stay refused whatever is granted (secrets, Hangar's state).
    pub stays_denied: Vec<String>,
}

/// One AI tool's standing for `granted`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolReads {
    pub id: String,
    pub name: String,
    /// Used by these automations.
    pub used_by: Vec<String>,
    /// This installed version passed the `reads-granted` line of Verify safety.
    pub verified: bool,
    /// Why not, in a sentence.
    pub why: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReadsReport {
    /// The home's setting now.
    pub reads: Reads,
    pub automations: Vec<AutomationReads>,
    pub tools: Vec<ToolReads>,
    /// What this report cannot see.
    pub caveat: &'static str,
}

pub const CAVEAT: &str = "Hangar sees the files and folders a run's calls named. It cannot see what a program reads by itself (git reading ~/.gitconfig, a script reading its config), a path built while it runs, or anything a run never tried. A clean list does not prove a switch is safe.";

/// A path as a grant names it: `~/…` under the home folder, else as it is.
pub fn grant_name(p: &Path, home: &Path) -> String {
    match p.strip_prefix(home) {
        Ok(rest) if !rest.as_os_str().is_empty() && !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    }
}

/// The key a grant is written under: plain when it is plain, quoted otherwise.
pub fn grant_key(path: &str) -> String {
    if path.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '~')) {
        path.to_string()
    } else {
        serde_json::to_string(path).unwrap_or_default()
    }
}

/// Whether `p` is something a granted run reads without any grant, or a place every run already refuses.
struct Covered {
    allowed: Vec<PathBuf>,
    denied: Vec<hangar_confine::confinement::DenyRead>,
    /// Folders every run works in: workspaces and records, which a run reads in its own right.
    own: Vec<PathBuf>,
}

impl Covered {
    fn allows(&self, p: &Path) -> bool {
        self.allowed.iter().chain(&self.own).any(|a| hangar_core::paths::within_real(p, a))
    }

    fn refuses(&self, p: &Path) -> bool {
        use hangar_confine::confinement::DenyRead;
        self.denied.iter().any(|d| match d {
            DenyRead::Path(x) => hangar_core::paths::within_real(p, x),
            DenyRead::Pattern(x) => hangar_core::paths::within_real(p, &fixed_part(x)),
        })
    }
}

/// The fixed part of a glob: every component before the first one with a wildcard.
fn fixed_part(pattern: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for c in Path::new(pattern).components() {
        if c.as_os_str().to_string_lossy().contains(['*', '?', '[']) {
            break;
        }
        out.push(c);
    }
    out
}

/// What the recent runs of one automation read outside what it may read. Pure over its inputs.
pub fn outside_of(
    reg: &Registry,
    r: &Resolved<'_>,
    transcripts: &[String],
    home: &Path,
    path_var: &str,
    exists: &dyn Fn(&Path) -> bool,
) -> AutomationReads {
    let grants = hangar_confine::confinement::grants(r, &reg.settings.baseline_tools);
    let mut allowed: Vec<PathBuf> = grants.dirs.iter().map(|(p, _)| real(p)).collect();
    allowed.extend(extras(r, path_var, home));
    allowed.extend(system_reads());
    let root = real(reg.layout.root());
    let cover = Covered {
        allowed,
        denied: hangar_confine::confinement::denials(&root, &reg.settings, &r.automation.spec.capabilities.secrets, None),
        own: vec![root.join("runs"), root.join("live")],
    };
    let mut counts: BTreeMap<PathBuf, usize> = BTreeMap::new();
    let mut denied: BTreeSet<PathBuf> = BTreeSet::new();
    for t in transcripts {
        for p in named_paths(t, home, exists) {
            if cover.allows(&p) {
                continue;
            }
            if cover.refuses(&p) {
                denied.insert(p);
            } else if !p.starts_with("/dev") && !p.starts_with("/proc") {
                *counts.entry(p).or_default() += 1;
            }
        }
    }
    // A path inside another named one is that one's: the shorter is the grant.
    let names: Vec<PathBuf> = counts.keys().cloned().collect();
    let mut outside: Vec<OutsideRead> = Vec::new();
    for (p, runs) in &counts {
        if names.iter().any(|o| o != p && p.starts_with(o)) {
            continue;
        }
        let inside: usize = counts.iter().filter(|(q, _)| q.starts_with(p)).map(|(_, n)| *n).max().unwrap_or(*runs);
        outside.push(OutsideRead { path: grant_name(p, home), folder: p.is_dir(), runs: inside });
    }
    outside.sort_by(|a, b| b.runs.cmp(&a.runs).then_with(|| a.path.cmp(&b.path)));
    let more = outside.len().saturating_sub(MAX_OFFERED);
    outside.truncate(MAX_OFFERED);
    AutomationReads {
        id: r.automation.id.clone(),
        name: r.automation.spec.name.clone(),
        runs_looked_at: transcripts.len(),
        outside,
        more,
        stays_denied: denied.iter().map(|p| grant_name(p, home)).collect(),
    }
}

/// Read what an automation's recent AI-tool runs named, from their transcripts.
pub async fn recent_transcripts(reg: &Registry, store: &Store, id: &str, now: chrono::DateTime<chrono::Utc>) -> Vec<String> {
    let runs = store
        .list_runs(RunFilter { automation_id: Some(id.to_string()), limit: Some(RUNS_LOOKED_AT), ..Default::default() })
        .await
        .unwrap_or_default();
    let since = now - Duration::days(WINDOW_DAYS);
    let mut out = Vec::new();
    for run in runs.into_iter().filter(|r| r.agent.is_some() && r.created_at >= since) {
        let path = reg.layout.run_dir(&run.id).join(crate::workspace::TRANSCRIPT_FILE);
        let mut text = String::new();
        use std::io::Read as _;
        if std::fs::File::open(path).and_then(|f| f.take(MAX_TRANSCRIPT).read_to_string(&mut text)).is_ok() {
            out.push(text);
        }
    }
    out
}

/// One automation's report, read from the store and the run records.
pub async fn automation_reads(reg: &Registry, store: &Store, id: &str, now: chrono::DateTime<chrono::Utc>) -> Option<AutomationReads> {
    let r = reg.resolve(id)?;
    r.executor.agent()?;
    let transcripts = recent_transcripts(reg, store, id, now).await;
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let path = std::env::var("PATH").unwrap_or_default();
    Some(outside_of(reg, &r, &transcripts, &home, &path, &Path::exists))
}

impl Engine {
    /// For every AI-tool automation: what its recent runs read outside what `granted` allows, and for every tool
    /// whether this home could run it on `granted` now.
    pub async fn reads_report(&self) -> Result<ReadsReport> {
        let reg = self.registry();
        let now = self.now();
        let mut automations = Vec::new();
        for id in reg.automations.keys() {
            if let Some(a) = automation_reads(&reg, &self.inner.store, id, now).await {
                automations.push(a);
            }
        }
        let mut tools = Vec::new();
        for agent in hangar_core::enums::Agent::ALL {
            let used_by: Vec<String> = reg
                .automations
                .values()
                .filter_map(|a| reg.resolve(&a.id))
                .filter(|r| r.executor.agent() == Some(*agent))
                .map(|r| r.automation.id.clone())
                .collect();
            if used_by.is_empty() && *agent != reg.settings.default_agent {
                continue;
            }
            let verification = self.agent_verification(*agent).await;
            let version = self.detect_agent(*agent, false).await.version;
            let current = verification.as_ref().filter(|v| Some(&v.version) == version.as_ref());
            let verified = current.is_some_and(|v| v.trusted() && crate::agents::reads_line_passed(v));
            let why = (!verified).then(|| match current {
                Some(v) => crate::agents::reads_line_detail(v),
                None => "this version has not passed Verify safety on this machine yet".to_string(),
            });
            tools.push(ToolReads { id: agent.as_str().into(), name: agent.name().into(), used_by, verified, why });
        }
        Ok(ReadsReport { reads: reg.settings.reads, automations, tools, caveat: CAVEAT })
    }

    /// The exact change "Add these read grants" makes for `paths` (each as the report offered it): one
    /// `capabilities.paths` line per path, `read`. `dry_run` only returns it. Every path must be one the report
    /// offers for this automation now, so nothing else can be granted through this call.
    pub async fn add_read_grants(
        &self,
        id: &str,
        paths: &[String],
        dry_run: bool,
        seen: Option<&str>,
    ) -> Result<(String, String, Option<String>)> {
        let reg = self.registry();
        let a = reg.automations.get(id).ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        let offered = automation_reads(&reg, &self.inner.store, id, self.now()).await.map(|r| r.outside).unwrap_or_default();
        if paths.is_empty() {
            return Err(EngineError::Invalid("no paths given".into()));
        }
        for p in paths {
            if !offered.iter().any(|o| &o.path == p) {
                return Err(EngineError::Invalid(format!(
                    "`{p}` is not something this automation's recent runs read outside their grants"
                )));
            }
        }
        let file = a.dir.join(hangar_core::layout::AUTOMATION_FILE);
        let rel = self.layout().relative(&file);
        let original = crate::definitions::read_lf(&file, &rel)?;
        let edited = with_grants(&original, paths, &rel)?;
        let diff = line_diff(&original, &edited);
        if dry_run {
            return Ok((diff, rel, None));
        }
        let wanted = paths.to_vec();
        let shown = seen.map(str::to_string);
        let file_rel = rel.clone();
        self.edit_definition(
            &file,
            |t| {
                let edited = with_grants(t, &wanted, &file_rel)?;
                if shown.as_deref().is_some_and(|s| s != hangar_core::seen::change(&file_rel, &line_diff(t, &edited))) {
                    return Err(EngineError::Conflict(hangar_core::seen::CHANGED.into()));
                }
                Ok(edited)
            },
            "these read grants",
        )
        .await?;
        let entry = AuditEntry::new(
            "me",
            "reads.granted",
            format!("automation:{id}"),
            json!({ "automation": id, "file": rel, "paths": paths, "before": original, "after": edited }),
        );
        let audit_id = entry.id.clone();
        let audit_id = match self.inner.store.audit(entry).await {
            Ok(()) => Some(audit_id),
            Err(e) => {
                tracing::warn!("could not write the audit log: {e}");
                None
            }
        };
        self.inner.bus.publish("automation", Some(id));
        Ok((diff, rel, audit_id))
    }

    /// Put back what [`Self::add_read_grants`] added: remove exactly those lines, and only while each is still the
    /// `read` line that change wrote (anything else is the owner's later edit, and a conflict). Once.
    pub async fn undo_read_grants(&self, id: &str, audit_id: &str) -> Result<String> {
        let subject = format!("automation:{id}");
        let rows = self
            .inner
            .store
            .list_audit(hangar_store::AuditFilter {
                subject: Some(subject.clone()),
                action_prefix: Some("reads.".into()),
                ..Default::default()
            })
            .await?;
        let e = rows
            .iter()
            .find(|e| e.id == audit_id && e.action == "reads.granted")
            .ok_or_else(|| EngineError::NotFound(format!("change {audit_id}")))?;
        if rows.iter().any(|r| r.action == "reads.undone" && r.detail.get("undid").and_then(Value::as_str) == Some(audit_id)) {
            return Err(EngineError::Conflict("this change was already undone".into()));
        }
        let paths: Vec<String> =
            e.detail.get("paths").and_then(Value::as_array).into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect();
        let a = self
            .registry()
            .automations
            .get(id)
            .map(|a| a.dir.join(hangar_core::layout::AUTOMATION_FILE))
            .ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        let rel = self.layout().relative(&a);
        let text = |k: &str| e.detail.get(k).and_then(Value::as_str).map(str::to_string);
        let (before, after) = text("before")
            .zip(text("after"))
            .ok_or_else(|| EngineError::Invalid("that change did not record the file, so Hangar will not guess what to put back".into()))?;
        let stale =
            || EngineError::Conflict(format!("{rel} is no longer as that change left it (it was edited since), so nothing was undone"));
        // The file as the change left it goes back to what it was, and only while it is still exactly that.
        self.edit_definition(&a, |t| if t == after { Ok(before.clone()) } else { Err(stale()) }, "undoing these read grants").await?;
        let entry =
            AuditEntry::new("me", "reads.undone", subject, json!({ "automation": id, "file": rel, "undid": audit_id, "paths": paths }));
        if let Err(e) = self.inner.store.audit(entry).await {
            tracing::warn!("could not write the audit log: {e}");
        }
        self.inner.bus.publish("automation", Some(id));
        Ok(rel)
    }
}

/// `text` with each path a `read` grant under `capabilities.paths`, refusing one that is already there.
pub fn with_grants(text: &str, paths: &[String], rel: &str) -> Result<String> {
    let mut out = text.to_string();
    if hangar_core::tag_edit::top_entry(&out, "capabilities").is_none() {
        // No `capabilities:` yet: the whole entry, with the lines shown.
        let mut entry = String::from("capabilities:\n  paths:");
        for p in paths {
            entry.push_str(&format!("\n    {}: read", grant_key(p)));
        }
        return Ok(set_top_entry(&out, "capabilities", Some(&entry), &["steps", "trigger", "executor", "name"]));
    }
    for p in paths {
        let key = grant_key(p);
        if nested_value(&out, "capabilities", "paths", &key).is_some() {
            return Err(EngineError::Conflict(format!("{rel}: `{p}` is already granted")));
        }
        out = set_nested_key(&out, "capabilities", "paths", &key, "read").map_err(|e| {
            let lines = paths.iter().map(|p| format!("{}: read", grant_key(p))).collect::<Vec<_>>().join(", ");
            EngineError::Invalid(format!("{rel}: {e}; add `paths: {{ {lines} }}` under `capabilities:` by hand"))
        })?;
    }
    Ok(out)
}

// ---- the switch -------------------------------------------------------------------------------

/// What moving the home to `to` would do.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SwitchPreview {
    pub from: Reads,
    pub to: Reads,
    /// The change to `hangar.yaml`.
    pub diff: String,
    pub file: String,
    /// Automations whose recent runs read something no grant covers: they would lose that access.
    pub would_lose: Vec<AutomationReads>,
    /// Tools a run could not start on until they pass Verify safety's `reads-granted` line.
    pub blocked_tools: Vec<ToolReads>,
    /// What the shown change hashes to, as for every confirmed change (#62).
    pub seen: String,
}

fn set_reads_text(text: &str, to: Reads) -> String {
    let entry = (to == Reads::Granted).then(|| format!("reads: {to}"));
    set_top_entry(text, "reads", entry.as_deref(), &[])
}

impl Engine {
    /// Preview moving the home to `to`: the change, who loses what, which tools cannot yet run on it.
    pub async fn reads_switch_preview(&self, to: Reads) -> Result<SwitchPreview> {
        let report = self.reads_report().await?;
        let rel = self.layout().relative(&self.layout().settings());
        let original = std::fs::read_to_string(self.layout().settings()).unwrap_or_default();
        let diff = line_diff(&original, &set_reads_text(&original, to));
        let would_lose =
            if to == Reads::Granted { report.automations.into_iter().filter(|a| !a.outside.is_empty()).collect() } else { vec![] };
        let blocked_tools =
            if to == Reads::Granted { report.tools.into_iter().filter(|t| !t.verified && !t.used_by.is_empty()).collect() } else { vec![] };
        let seen = hangar_core::seen::change(&rel, &diff);
        Ok(SwitchPreview { from: report.reads, to, diff, file: rel, would_lose, blocked_tools, seen })
    }

    /// Move the home to `to`, on what the owner saw (`seen`, as every confirmed change).
    pub async fn set_reads(&self, to: Reads, seen: Option<&str>) -> Result<SwitchPreview> {
        let preview = self.reads_switch_preview(to).await?;
        if seen != Some(preview.seen.as_str()) {
            return Err(EngineError::Conflict(hangar_core::seen::CHANGED.into()));
        }
        let from = self.registry().settings.reads;
        self.edit_definition(&self.layout().settings(), |t| Ok(set_reads_text(t, to)), "this setting").await?;
        self.audit(
            "me",
            "settings.reads",
            "settings".into(),
            json!({ "from": from, "to": to, "file": preview.file, "would_lose": preview.would_lose.iter().map(|a| a.id.clone()).collect::<Vec<_>>() }),
        )
        .await;
        self.inner.bus.publish("registry", None);
        Ok(preview)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, input: Value) -> String {
        json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": id, "name": "Bash", "input": input }] } })
            .to_string()
    }

    #[test]
    fn a_command_names_the_paths_it_spells_in_any_of_the_forms_a_shell_takes() {
        let home = Path::new("/h");
        let line =
            call("1", json!({ "command": "cat ~/a.txt $HOME/b.txt \"${HOME}/c.txt\" '/d/e f' /g/h.; ls //host/x / https://x.org/y" }));
        let got = named_paths(&line, home, &|_| true);
        let names: Vec<&str> = got.iter().filter_map(|p| p.to_str()).collect();
        for want in ["/h/a.txt", "/h/b.txt", "/h/c.txt", "/d/e", "/g/h"] {
            assert!(names.contains(&want), "{want} in {names:?}");
        }
        assert!(!names.iter().any(|n| n.contains("host") || *n == "/" || n.contains("x.org")), "{names:?}");
        // A path that is not there, a failed call and a write's own text name nothing.
        assert!(named_paths(&line, home, &|_| false).is_empty());
        let failed =
            format!("{line}\n{}", json!({ "message": { "content": [{ "type": "tool_result", "tool_use_id": "1", "is_error": true }] } }));
        assert!(named_paths(&failed, home, &|_| true).is_empty());
        let write = call("2", json!({ "file_path": "/w/x", "content": "see /private/text", "new_string": "/also/text" }));
        assert_eq!(named_paths(&write, home, &|_| true), [PathBuf::from("/w/x")]);
        assert!(named_paths("not json\n{}", home, &|_| true).is_empty());
    }

    #[test]
    fn a_grant_is_named_under_the_home_and_quoted_only_when_it_has_to_be() {
        assert_eq!(grant_name(Path::new("/h/x"), Path::new("/h")), "~/x");
        assert_eq!(grant_key("~/a-b_c.d/e"), "~/a-b_c.d/e");
        assert_eq!(grant_key("/a b"), "\"/a b\"");
        assert_eq!(fixed_part("/h/runs/*/workspace/**"), PathBuf::from("/h/runs"));
        assert_eq!(fixed_part("/plain/file"), PathBuf::from("/plain/file"));
    }
}
