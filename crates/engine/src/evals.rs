//! Evals and shadow mode (#3).
//!
//! An eval is a real run of the automation, on its real AI tool and under its
//! own confinement, with an event or inputs the owner wrote in
//! `automations/<id>/evals/<name>.yaml`. The run is marked with its set
//! (`Run::eval`) and cut off before anything real happens: connectors are
//! read-only, ingest stops after the status (no deadline, case, item or
//! draft is written), failures leave no items or notifications, tripwires
//! fail the eval instead of holding the automation, and every list of runs
//! leaves it out. Hangar judges what it observed against the file
//! (`hangar_core::eval::judge`).
//!
//! A set runs its evals one after another (one run slot at most), one set
//! per automation at a time (a unique index in the store).

use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use chrono::Utc;
use hangar_core::enums::TriggerKind;
use hangar_core::eval::{self as core, EvalResult, EvalSet, EvalSpec, Observed, ObservedDraft, ObservedFinding, ObservedItem, SetStatus};
use hangar_core::model::{Run, new_id};
use hangar_core::registry::Registry;
use hangar_core::result::RunResult;
use hangar_core::spec::automation::{EvalsMode, TriggerSpec};
use serde::Serialize;
use serde_json::{Value, json};

use crate::runner::StartRun;
use crate::tripwire::Tripwire;
use crate::{Engine, EngineError, Result};

/// What an eval run is capped at when neither the automation nor the home
/// sets a per-run cap (USD).
pub const DEFAULT_CAP_USD: f64 = 1.0;
/// A file larger than this is hashed by its size alone in the fingerprint.
const HASH_LIMIT: u64 = 4 * 1024 * 1024;
/// Where an eval run's observations are kept, in its run folder.
const OBSERVED_FILE: &str = "eval.json";

/// One eval file, read and checked.
#[derive(Debug, Clone)]
pub struct EvalFile {
    pub name: String,
    pub path: PathBuf,
    pub hash: String,
    pub spec: std::result::Result<EvalSpec, Vec<String>>,
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// An automation's eval files, by name. A broken file is listed with its
/// problems; it never blocks the automation's runs.
pub fn eval_files(reg: &Registry, automation_id: &str) -> Vec<EvalFile> {
    let Some(a) = reg.automations.get(automation_id) else { return vec![] };
    let dir = a.dir.join(core::EVALS_DIR);
    let Ok(entries) = std::fs::read_dir(&dir) else { return vec![] };
    let mut out: Vec<EvalFile> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "yaml" || x == "yml"))
        .filter_map(|path| {
            let name = path.file_stem()?.to_string_lossy().to_string();
            let read = std::fs::metadata(&path)
                .ok()
                .filter(|m| m.is_file() && m.len() <= core::MAX_EVAL_BYTES as u64)
                .and_then(|_| std::fs::read_to_string(&path).ok());
            let (hash, spec) = match read {
                Some(text) => {
                    let spec = match hangar_core::slug::validate(&name) {
                        Err(e) => Err(vec![format!("the file name: {e}")]),
                        Ok(()) => core::parse(&text, &a.spec),
                    };
                    (sha256(text.as_bytes()), spec)
                }
                None => (String::new(), Err(vec![format!("cannot read it (a file of at most {} KB)", core::MAX_EVAL_BYTES / 1024)])),
            };
            Some(EvalFile { name, path, hash, spec })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// A definition file for the fingerprint, hashed as [`hash_path`] would hash
/// it without its `analyse:` block's lines (the file's own, or with
/// `per_entry` each entry's, as in `actions.yaml`). Adding or removing the
/// block (#14 slice 13) therefore never marks evals changed, and a file
/// without one hashes exactly as before.
fn hash_without_analyse(h: &mut impl sha2::Digest, path: &Path, per_entry: bool) {
    let Ok(text) = std::fs::read_to_string(path) else { return hash_path(h, path, None, None) };
    let indent = |l: &str| l.len() - l.trim_start().len();
    let mut kept: Vec<&str> = Vec::new();
    let mut inside: Option<usize> = None;
    for line in text.split_inclusive('\n') {
        if let Some(at) = inside {
            if line.trim().is_empty() || indent(line) > at {
                continue;
            }
            inside = None;
        }
        let starts = if per_entry { indent(line) > 0 } else { indent(line) == 0 };
        // `limits:` (#25) only moves a warning: nothing a run does changes.
        if starts && (line.trim_start().starts_with("analyse:") || (!per_entry && line.starts_with("limits:"))) {
            inside = Some(indent(line));
            continue;
        }
        kept.push(line);
    }
    let kept = kept.concat();
    if kept.len() == text.len() {
        return hash_path(h, path, None, None);
    }
    h.update(format!("file {} {}\n", path.display(), kept.len()));
    h.update(kept.as_bytes());
}

/// Feed a file, or a folder's files in name order, into a hash (`skip`: a
/// path left out; `special`: the automation's own file, hashed in its place
/// by [`hash_without_analyse`]).
pub(crate) fn hash_path(h: &mut impl sha2::Digest, path: &Path, skip: Option<&Path>, special: Option<&Path>) {
    if skip.is_some_and(|s| path == s) {
        return;
    }
    if special.is_some_and(|s| path == s) {
        return hash_without_analyse(h, path, false);
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        h.update(format!("missing {}\n", path.display()));
        return;
    };
    if meta.is_dir() {
        let mut kids: Vec<PathBuf> = std::fs::read_dir(path)
            .map(|d| d.flatten().filter(|e| !hangar_core::registry::is_junk(&e.file_name())).map(|e| e.path()).collect())
            .unwrap_or_default();
        kids.sort();
        for k in kids {
            hash_path(h, &k, skip, special);
        }
    } else if meta.is_file() {
        h.update(format!("file {} {}\n", path.display(), meta.len()));
        if meta.len() <= HASH_LIMIT
            && let Ok(bytes) = std::fs::read(path)
        {
            h.update(&bytes);
        }
    }
}

/// Why an event would not start a run of this automation, if it would not:
/// the eval goes through the real trigger's rules before anything is spent.
pub fn routing_problem(spec: &hangar_core::spec::AutomationSpec, event: &Value) -> Option<String> {
    let TriggerSpec::Event { matches, .. } = &spec.trigger else { return None };
    let close = spec.close_rules();
    if !close.is_empty() && crate::triggers::matches(event, close) {
        return Some("its event matches the automation's `close` rule, so the real trigger would close a case, not start a run".into());
    }
    if !crate::triggers::matches(event, matches) {
        return Some("its event does not match the trigger's `match` rules, so the real trigger would ignore it".into());
    }
    None
}

/// The title a real trigger would give the run (so the prompt is the same).
fn title_of(spec: &hangar_core::spec::AutomationSpec, e: &EvalSpec) -> Option<String> {
    let t = e.event.as_ref()?.get("title")?.as_str()?.trim();
    Some(if t.is_empty() { spec.name.clone() } else { t.to_string() })
}

/// What the Evals card shows.
#[derive(Debug, Clone, Serialize)]
pub struct EvalsView {
    pub evals: Vec<EvalEntry>,
    pub latest: Option<EvalSet>,
    pub baseline: Option<EvalSet>,
    pub history: Vec<SetSummary>,
    /// What the automation's runs would see now.
    pub fingerprint: String,
    /// The latest set ran against something else.
    pub changed: bool,
    pub mode: EvalsMode,
    /// The most a set of every valid eval can cost, when the tool has caps.
    pub max_cost_usd: Option<f64>,
    pub cap_usd: f64,
    /// Whether the tool enforces the per-run cap (only Claude Code does; Codex and Antigravity do not).
    pub capped: bool,
    /// Connector tools an eval run does not get (above `read`).
    pub dropped_tools: Vec<String>,
    /// Programs it may still run: they can act on a real resource an eval names.
    pub programs: Vec<String>,
    pub running: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EvalEntry {
    pub name: String,
    pub description: String,
    pub problems: Vec<String>,
    /// The file changed since the latest set ran it.
    pub changed: bool,
    pub last: Option<EvalResult>,
    /// The baseline's result for it, when there is one.
    pub baseline: Option<EvalResult>,
    /// How the latest result differs from the baseline's.
    pub changes: Vec<(char, String)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SetSummary {
    pub id: String,
    pub status: SetStatus,
    pub passed: usize,
    pub total: usize,
    pub cost_usd: Option<f64>,
    pub started_at: chrono::DateTime<Utc>,
    pub accepted: bool,
    pub actor: String,
}

/// A proposal's "Checked with evals" card (#14).
#[derive(Debug, Clone, Serialize)]
pub struct CheckView {
    /// The latest check of this proposal.
    pub latest: Option<EvalSet>,
    pub running: bool,
    /// Why it cannot be checked now, when it cannot.
    pub unavailable: Option<String>,
    /// The automation's evals that load.
    pub evals: usize,
    pub cap_usd: f64,
    pub capped: bool,
    /// Each eval twice, and once more when the two disagree.
    pub max_cost_usd: Option<f64>,
    /// The automation lets Hangar check and apply its Low-risk rules
    /// (`analyse: { auto: low }`, #14 slice 14).
    pub auto: bool,
    /// Why Hangar did not check it itself, or did not apply it.
    pub auto_note: Option<String>,
}

impl<S: crate::Scope> Engine<S> {
    /// A content hash of everything an automation's runs see: its own files
    /// (not its evals), what it links, the home's settings, connectors and
    /// actions, its knowledge versions, the AI tool, model and tool version,
    /// and Hangar's own version (prompts and confinement change with it).
    ///
    /// A knowledge version whose read times out (a stalled mount) is "unknown", and that counts as a change: the
    /// safe direction, since a suggestion or check that goes stale for it is only asked for again. Reads of the
    /// same folders that overlap share one answer, so "unknown" never comes from another look being in flight.
    pub async fn eval_fingerprint(&self, automation_id: &str) -> Result<String> {
        use sha2::Digest as _;
        let reg = self.registry();
        let a = reg.automations.get(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        let r = reg.resolve(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        let mut h = sha2::Sha256::new();
        h.update(format!("hangar {}\n", env!("CARGO_PKG_VERSION")));
        // `analyse:` only decides what Hangar may suggest, never what a run
        // sees: editing it does not mark evals changed (#14 slice 13).
        let own = a.dir.join(hangar_core::layout::AUTOMATION_FILE);
        hash_path(&mut h, &a.dir, Some(&a.dir.join(core::EVALS_DIR)), Some(&own));
        for d in r.skills.iter().chain(&r.guidelines) {
            let skill_dir = d.path.file_name().is_some_and(|f| f == "SKILL.md").then(|| d.path.parent()).flatten();
            hash_path(&mut h, skill_dir.unwrap_or(&d.path), None, None);
        }
        let root = self.layout().root();
        for f in ["hangar.yaml", "connectors.yaml"] {
            hash_path(&mut h, &root.join(f), None, None);
        }
        // In its old place in the order, so a home without `analyse:` keeps its prints.
        hash_without_analyse(&mut h, &root.join("actions.yaml"), true);
        for k in &r.knowledge {
            h.update(format!("knowledge {} {:?}\n", k.id, crate::knowledge::version(k).await));
            hash_path(&mut h, &k.dir.join("knowledge.yaml"), None, None);
        }
        // The profile values it uses (#17), never the unrelated ones.
        for key in reg.profile_keys_for(automation_id) {
            h.update(format!("profile {key}={}\n", reg.profile.values.get(key).map_or("", |v| v.value.as_str())));
        }
        let spec = reg.settings.complete(&r.executor);
        h.update(format!("tool {:?} {:?}\n", spec.agent(), spec.model()));
        if let Some(agent) = spec.agent() {
            h.update(format!("version {:?}\n", self.detect_agent(agent, false).await.version));
        }
        Ok(h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect())
    }

    /// What a trial of a cheaper model compares against (#14 slice 15): the
    /// automation's own files (not its evals or `analyse:`), the skills and
    /// guidelines it links, its tool and model, and the versions of Hangar
    /// and the tool. Narrower than [`Self::eval_fingerprint`]: a knowledge
    /// refresh or a settings edit elsewhere does not stop a trial.
    pub(crate) async fn trial_print(&self, automation_id: &str) -> Result<String> {
        use sha2::Digest as _;
        let reg = self.registry();
        let a = reg.automations.get(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        let r = reg.resolve(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        let mut h = sha2::Sha256::new();
        h.update(format!("hangar {}\n", env!("CARGO_PKG_VERSION")));
        let own = a.dir.join(hangar_core::layout::AUTOMATION_FILE);
        hash_path(&mut h, &a.dir, Some(&a.dir.join(core::EVALS_DIR)), Some(&own));
        for d in r.skills.iter().chain(&r.guidelines) {
            let skill_dir = d.path.file_name().is_some_and(|f| f == "SKILL.md").then(|| d.path.parent()).flatten();
            hash_path(&mut h, skill_dir.unwrap_or(&d.path), None, None);
        }
        let spec = reg.settings.complete(&r.executor);
        h.update(format!("tool {:?} {:?} {:?}\n", spec.agent(), spec.model(), spec.effort()));
        if let Some(agent) = spec.agent() {
            h.update(format!("version {:?}\n", self.detect_agent(agent, false).await.version));
        }
        Ok(h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect())
    }

    /// The cap on one eval run, and whether its tool enforces it.
    pub(crate) fn eval_cap(&self, reg: &Registry, automation_id: &str) -> (f64, bool) {
        let spec = reg.automations.get(automation_id).map(|a| reg.settings.complete(&reg.executor_of(&a.spec)));
        let cap = [spec.as_ref().and_then(|s| s.max_budget_usd()), reg.settings.budget.per_run_usd]
            .into_iter()
            .flatten()
            .reduce(f64::min)
            .unwrap_or(DEFAULT_CAP_USD);
        let capped = spec.is_some_and(|s| s.agent() == Some(hangar_core::enums::Agent::Claude));
        (cap, capped)
    }

    /// The Evals card: each eval with its latest and baseline results.
    pub async fn evals_view(&self, automation_id: &str) -> Result<EvalsView> {
        let reg = self.registry();
        let a = reg.automations.get(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        let files = eval_files(&reg, automation_id);
        let sets = self.inner.store.list_eval_sets(automation_id, 10).await?;
        let baseline = self.inner.store.baseline_eval_set(automation_id).await?;
        let latest = sets.first().cloned();
        let fingerprint = self.eval_fingerprint(automation_id).await?;
        let (cap, capped) = self.eval_cap(&reg, automation_id);
        let valid = files.iter().filter(|f| f.spec.is_ok()).count();
        let evals = files
            .iter()
            .map(|f| {
                let last = latest.as_ref().and_then(|s| s.results.iter().find(|r| r.name == f.name)).cloned();
                let base = baseline.as_ref().and_then(|s| s.results.iter().find(|r| r.name == f.name)).cloned();
                let changes = match (&base, &last) {
                    (Some(b), Some(l)) if b.run_id != l.run_id => core::changes(&b.observed, &l.observed),
                    _ => vec![],
                };
                EvalEntry {
                    name: f.name.clone(),
                    description: f.spec.as_ref().map(|s| s.description.clone()).unwrap_or_default(),
                    problems: f.spec.as_ref().err().cloned().unwrap_or_default(),
                    changed: last.as_ref().is_some_and(|l| l.file_hash != f.hash),
                    last,
                    baseline: base,
                    changes,
                }
            })
            .collect();
        let (dropped_tools, programs) = match reg.resolve(automation_id) {
            Some(r) => {
                let mut g = crate::confinement::grants(&r, &reg.settings.baseline_tools);
                let dropped = crate::confinement::read_only_connectors(&mut g, &r);
                let baseline: BTreeSet<&String> = reg.settings.baseline_tools.iter().collect();
                let programs = g.programs.iter().map(|p| p.name.clone()).filter(|p| !baseline.contains(p)).collect();
                (dropped.into_iter().collect(), programs)
            }
            None => (vec![], vec![]),
        };
        Ok(EvalsView {
            evals,
            changed: latest.as_ref().is_some_and(|l| l.fingerprint != fingerprint),
            running: self.inner.store.eval_set_running(automation_id).await?,
            history: sets
                .iter()
                .map(|s| SetSummary {
                    id: s.id.clone(),
                    status: s.status,
                    passed: s.passed(),
                    total: s.results.len(),
                    cost_usd: s.cost_usd,
                    started_at: s.started_at,
                    accepted: baseline.as_ref().is_some_and(|b| b.id == s.id),
                    actor: s.actor.clone(),
                })
                .collect(),
            latest,
            baseline,
            fingerprint,
            mode: a.spec.evals,
            max_cost_usd: capped.then_some(cap * valid as f64),
            cap_usd: cap,
            capped,
            dropped_tools,
            programs,
        })
    }
}

impl Engine {
    /// Start a set of an automation's evals (all, or the ones named). Returns
    /// at once; the set runs its evals one after another in the background.
    pub async fn start_evals(&self, automation_id: &str, only: &[String], actor: &str) -> Result<EvalSet> {
        let reg = self.registry();
        if !reg.automations.contains_key(automation_id) {
            return Err(EngineError::NotFound(format!("automation {automation_id}")));
        }
        self.refuse_if_held(automation_id).await?;
        let files = eval_files(&reg, automation_id);
        if let Some(bad) = only.iter().find(|n| !files.iter().any(|f| &f.name == *n)) {
            return Err(EngineError::Invalid(format!("`{bad}` is not an eval of {automation_id}")));
        }
        let chosen: Vec<EvalFile> = files.into_iter().filter(|f| only.is_empty() || only.contains(&f.name)).collect();
        if chosen.is_empty() {
            return Err(EngineError::Invalid(format!(
                "{automation_id} has no evals: add a file to automations/{automation_id}/{}/ (see `hangar docs automation`)",
                core::EVALS_DIR
            )));
        }
        if let Some(r) = self.over_budget(Some(automation_id)).await {
            return Err(EngineError::Conflict(r.message));
        }
        let set = EvalSet {
            id: new_id(),
            automation_id: automation_id.to_string(),
            status: SetStatus::Running,
            actor: actor.to_string(),
            fingerprint: self.eval_fingerprint(automation_id).await?,
            results: vec![],
            cost_usd: None,
            error: None,
            started_at: self.now(),
            finished_at: None,
            accepted_at: None,
            proposal: None,
            rule: None,
            candidate_model: None,
        };
        // Registered before it is saved, so the sweep for dead processes never sees it unclaimed.
        let own = crate::engine::OwnSet::new(&self.inner, &set.id);
        if !self.inner.store.start_eval_set(set.clone()).await? {
            return Err(EngineError::Conflict(format!("{automation_id}'s evals are already running")));
        }
        self.audit(actor, "eval.started", format!("automation:{automation_id}"), json!({ "set": set.id, "evals": chosen.len() })).await;
        self.inner.bus.publish("eval", Some(automation_id));
        let engine = self.clone();
        let id = set.id.clone();
        let automation = automation_id.to_string();
        tokio::spawn(async move {
            let _own = own;
            engine.run_eval_set(&automation, &id, chosen).await
        });
        Ok(set)
    }

    async fn run_eval_set(&self, automation_id: &str, set_id: &str, files: Vec<EvalFile>) {
        let mut results: Vec<EvalResult> = Vec::new();
        let mut stopped: Option<String> = None;
        for f in files {
            let not_run = |problem: String| EvalResult {
                name: f.name.clone(),
                file_hash: f.hash.clone(),
                run_id: None,
                passed: false,
                checks: vec![],
                observed: Observed::default(),
                problem: Some(problem),
                control: None,
                verdict: None,
                repeat: None,
            };
            if let Some(why) = &stopped {
                results.push(not_run(format!("not run: {why}")));
                continue;
            }
            let spec = match &f.spec {
                Ok(s) => s.clone(),
                Err(p) => {
                    results.push(not_run(format!("the file does not load: {}", p.join("; "))));
                    continue;
                }
            };
            let result = match self.run_one_eval(automation_id, set_id, &f, &spec, None, None).await {
                Ok(r) => r,
                Err(EngineError::Conflict(why)) => {
                    // Held or over a budget: this and every later eval are not run.
                    stopped = Some(why.clone());
                    not_run(format!("not run: {why}"))
                }
                Err(e) => not_run(e.to_string()),
            };
            results.push(result);
            let _ = self.inner.store.update_eval_set(set_id, SetStatus::Running, results.clone(), cost(&results), None).await;
            self.inner.bus.publish("eval", Some(automation_id));
        }
        let status = if stopped.is_some() { SetStatus::Stopped } else { SetStatus::Done };
        let passed = results.iter().filter(|r| r.passed).count();
        let failed = results.len() - passed;
        let actor = self.inner.store.get_eval_set(set_id).await.map(|s| s.actor).unwrap_or_default();
        // Told and audited before the set is marked finished: whoever waits
        // for it sees everything the set did.
        if failed > 0 && actor == "hangar" {
            self.alert(
                Alert::new(AlertKind::Evals, Rules::normal()).of(automation_id).count(failed).at(format!("automations/{automation_id}")),
                &format!("Evals failed: {automation_id}"),
                &format!("{failed} of {} evals failed after a change.", results.len()),
            );
        }
        self.audit(
            "hangar",
            "eval.finished",
            format!("automation:{automation_id}"),
            json!({ "set": set_id, "status": status, "passed": passed, "failed": failed }),
        )
        .await;
        if let Err(e) = self.inner.store.update_eval_set(set_id, status, results.clone(), cost(&results), stopped).await {
            tracing::warn!("could not record eval set {set_id}: {e}");
        }
        self.inner.bus.publish("eval", Some(automation_id));
        // A change that waited for this set to end is not lost.
        self.evals_in_background();
    }

    /// Run one eval and judge it.
    pub(crate) async fn run_one_eval(
        &self,
        automation_id: &str,
        set_id: &str,
        f: &EvalFile,
        spec: &EvalSpec,
        rule: Option<&str>,
        model: Option<&str>,
    ) -> Result<EvalResult> {
        let reg = self.registry();
        let a = reg.automations.get(automation_id).ok_or_else(|| EngineError::Conflict(format!("{automation_id} no longer exists")))?;
        let base = EvalResult {
            name: f.name.clone(),
            file_hash: f.hash.clone(),
            run_id: None,
            passed: false,
            checks: vec![],
            observed: Observed::default(),
            problem: None,
            control: None,
            verdict: None,
            repeat: None,
        };
        if let Some(why) = spec.event.as_ref().and_then(|e| routing_problem(&a.spec, e)) {
            return Ok(EvalResult { problem: Some(why), ..base });
        }
        let (cap, _) = self.eval_cap(&reg, automation_id);
        let mut req = StartRun::manual(spec.inputs.clone());
        req.trigger = if spec.event.is_some() { TriggerKind::Event } else { TriggerKind::Manual };
        req.event = spec.event.clone();
        req.title = title_of(&a.spec, spec);
        req.actor = "eval".into();
        req.context.max_budget_usd = Some(cap);
        req.context.candidate_rule = rule.map(String::from);
        // A check of a cheaper model (#14 slice 7): the owner's own "Run with".
        req.model = model.map(String::from);
        let run = self.start_run_as(automation_id, req, crate::runner::NewRun::Eval { set: set_id.to_string() }).await?;
        let run = self.wait_for(&run.id).await?;
        let observed = self.observed(&run);
        let checks = core::judge(&spec.expect, &observed);
        Ok(EvalResult { run_id: Some(run.id), passed: checks.iter().all(|c| c.ok), checks, observed, ..base })
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Why a proposed rule cannot be checked now, if it cannot (#14).
    async fn check_refusal(&self, p: &hangar_core::analyse::Proposal) -> Option<String> {
        if p.status != hangar_core::analyse::ProposalStatus::Pending {
            return Some(format!("only a waiting proposal can be checked; this one is {}", p.status));
        }
        let automation = p.element.strip_prefix("automation:").unwrap_or(&p.element);
        if let Err(e) = self.candidate_learned(automation, &p.rule) {
            return Some(format!("an accept would be refused: {e}"));
        }
        if !eval_files(&self.registry(), automation).iter().any(|f| f.spec.is_ok()) {
            return Some(format!("{automation} has no evals to check it with: add files to automations/{automation}/{}/", core::EVALS_DIR));
        }
        None
    }

    /// What a proposal's "Checked with evals" card shows.
    pub async fn proposal_check(&self, proposal_id: &str) -> Result<CheckView> {
        let p = self.inner.store.get_proposal(proposal_id).await?;
        let automation = p.element.strip_prefix("automation:").unwrap_or(&p.element).to_string();
        let reg = self.registry();
        let n = eval_files(&reg, &automation).iter().filter(|f| f.spec.is_ok()).count();
        let (cap, capped) = self.eval_cap(&reg, &automation);
        let latest = self.inner.store.proposal_eval_sets(proposal_id).await?.into_iter().next();
        let running = latest.as_ref().is_some_and(|s| s.status == SetStatus::Running);
        let auto = reg.automations.get(&automation).is_some_and(|a| a.spec.analyse.auto_low());
        Ok(CheckView {
            running,
            latest,
            unavailable: self.check_refusal(&p).await,
            evals: n,
            cap_usd: cap,
            capped,
            max_cost_usd: capped.then_some(cap * n as f64 * 3.0),
            auto,
            // Only worth the audit query when it can show: opted in, waiting, not checking.
            auto_note: if auto && p.status == hangar_core::analyse::ProposalStatus::Pending && !running {
                self.auto_note(proposal_id).await
            } else {
                None
            },
        })
    }
}

impl Engine {
    /// Check a waiting proposed rule with the automation's evals: each eval
    /// runs without the rule and with it, back to back (#14). When the owner
    /// asks, or (actor `hangar`) when the automation opted in with
    /// `analyse: { auto: low }` (slice 14): then its eval runs see the rule
    /// before the owner read it, still only in eval runs, which act on nothing.
    pub async fn check_proposal(&self, proposal_id: &str, actor: &str) -> Result<EvalSet> {
        let p = self.inner.store.get_proposal(proposal_id).await?;
        if let Some(why) = self.check_refusal(&p).await {
            return Err(if p.status == hangar_core::analyse::ProposalStatus::Pending {
                EngineError::Invalid(why)
            } else {
                EngineError::Conflict(why)
            });
        }
        let automation = p.element.strip_prefix("automation:").unwrap_or(&p.element).to_string();
        self.refuse_if_held(&automation).await?;
        if let Some(r) = self.over_budget(Some(&automation)).await {
            return Err(EngineError::Conflict(r.message));
        }
        let set = EvalSet {
            id: new_id(),
            automation_id: automation.clone(),
            status: SetStatus::Running,
            actor: actor.to_string(),
            fingerprint: format!("{}+{}", self.eval_fingerprint(&automation).await?, &sha256(p.rule.as_bytes())[..16]),
            results: vec![],
            cost_usd: None,
            error: None,
            started_at: self.now(),
            finished_at: None,
            accepted_at: None,
            proposal: Some(p.id.clone()),
            rule: Some(p.rule.clone()),
            candidate_model: None,
        };
        // Registered before it is saved, so the sweep for dead processes never sees it unclaimed.
        let own = crate::engine::OwnSet::new(&self.inner, &set.id);
        if !self.inner.store.start_eval_set(set.clone()).await? {
            return Err(EngineError::Conflict(format!("{automation}'s evals are already running")));
        }
        self.audit(actor, "proposal.check_started", format!("proposal:{}", p.id), json!({ "set": set.id, "rule": p.rule })).await;
        self.inner.bus.publish("proposal", Some(&p.id));
        let files: Vec<EvalFile> = eval_files(&self.registry(), &automation).into_iter().filter(|f| f.spec.is_ok()).collect();
        let base = self.learned_hash(&automation);
        let engine = self.clone();
        let (id, rule) = (set.id.clone(), p.rule.clone());
        let auto = (actor == hangar_core::analyse::BY_HANGAR).then(|| set.fingerprint.clone());
        tokio::spawn(async move {
            let _own = own;
            engine.run_check_set(&automation, &id, &p.id, &rule, &base, files, auto).await
        });
        Ok(set)
    }

    /// `auto`: the set's fingerprint when Hangar started it itself, to judge
    /// at the end whether it may apply the rule.
    #[allow(clippy::too_many_arguments)]
    async fn run_check_set(
        &self,
        automation_id: &str,
        set_id: &str,
        proposal_id: &str,
        rule: &str,
        base: &str,
        files: Vec<EvalFile>,
        auto: Option<String>,
    ) {
        let mut results: Vec<EvalResult> = Vec::new();
        let mut stopped: Option<String> = None;
        for f in files {
            let Ok(spec) = f.spec.clone() else { continue };
            let not_run = |why: &str| EvalResult {
                name: f.name.clone(),
                file_hash: f.hash.clone(),
                run_id: None,
                passed: false,
                checks: vec![],
                observed: Observed::default(),
                problem: Some(format!("not run: {why}")),
                control: None,
                verdict: None,
                repeat: None,
            };
            if stopped.is_none() {
                // The rule checked must stay the rule proposed, on the file as it was.
                let now = self.inner.store.get_proposal(proposal_id).await.ok();
                let unchanged = check_still_holds(now.as_ref(), rule, &self.learned_hash(automation_id), base);
                if !unchanged {
                    stopped = Some("the proposal or learned.md changed while it ran".into());
                }
            }
            if let Some(why) = &stopped {
                results.push(not_run(why));
                continue;
            }
            let outcome = async {
                let control = self.run_one_eval(automation_id, set_id, &f, &spec, None, None).await?;
                let candidate = self.run_one_eval(automation_id, set_id, &f, &spec, Some(rule), None).await?;
                let repeat = match (control.run_id.is_some() && candidate.run_id.is_some(), control.passed, candidate.passed) {
                    (true, true, false) => Some(self.run_one_eval(automation_id, set_id, &f, &spec, Some(rule), None).await?),
                    (true, false, true) => Some(self.run_one_eval(automation_id, set_id, &f, &spec, None, None).await?),
                    _ => None,
                };
                let verdict = core::verdict(&control, &candidate, repeat.as_ref());
                Ok::<EvalResult, EngineError>(EvalResult {
                    control: Some(Box::new(control)),
                    verdict,
                    repeat: repeat.map(Box::new),
                    ..candidate
                })
            }
            .await;
            match outcome {
                Ok(r) => results.push(r),
                Err(EngineError::Conflict(why)) => {
                    stopped = Some(why.clone());
                    results.push(not_run(&why));
                }
                Err(e) => results.push(not_run(&e.to_string())),
            }
            let _ = self.inner.store.update_eval_set(set_id, SetStatus::Running, results.clone(), cost(&results), None).await;
            self.inner.bus.publish("proposal", Some(proposal_id));
        }
        let status = if stopped.is_some() { SetStatus::Stopped } else { SetStatus::Done };
        let count = |v: core::Verdict| results.iter().filter(|r| r.verdict == Some(v)).count();
        let (breaks, fixes, flaky) = (count(core::Verdict::Breaks), count(core::Verdict::Fixes), count(core::Verdict::Flaky));
        self.audit(
            "hangar",
            "proposal.checked",
            format!("proposal:{proposal_id}"),
            json!({ "set": set_id, "status": status, "breaks": breaks, "fixes": fixes, "flaky": flaky }),
        )
        .await;
        let _ = self.inner.store.update_eval_set(set_id, status, results.clone(), cost(&results), stopped.clone()).await;
        self.inner.bus.publish("proposal", Some(proposal_id));
        self.inner.bus.publish("eval", Some(automation_id));
        if let Some(fingerprint) = auto {
            self.auto_finish(crate::auto::Finished {
                automation_id,
                set_id,
                proposal_id,
                rule,
                base,
                fingerprint: &fingerprint,
                stopped: stopped.as_deref(),
                results: &results,
            })
            .await;
        }
        self.evals_in_background();
    }

    /// Wait until a run has ended.
    pub(crate) async fn wait_for(&self, run_id: &str) -> Result<Run> {
        let mut changes = self.inner.bus.subscribe();
        loop {
            let run = self.inner.store.get_run(run_id).await?;
            if run.status.is_terminal() && !self.is_active(run_id) {
                return Ok(run);
            }
            let _ = tokio::time::timeout(std::time::Duration::from_millis(500), changes.recv()).await;
        }
    }
}

impl<S: crate::Scope> Engine<S> {
    fn observed_path(&self, run_id: &str) -> PathBuf {
        self.inner.layout.run_dir(run_id).join(OBSERVED_FILE)
    }

    fn update_observed(&self, run_id: &str, f: impl FnOnce(&mut Observed)) {
        let path = self.observed_path(run_id);
        let mut o: Observed = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        f(&mut o);
        let write = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
            let tmp = path.with_extension(format!("tmp-{}", new_id()));
            let done =
                std::fs::write(&tmp, serde_json::to_string_pretty(&o).unwrap_or_default()).and_then(|()| std::fs::rename(&tmp, &path));
            if done.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            done
        });
        if let Err(e) = write {
            tracing::warn!("could not record eval run {run_id}'s result: {e}");
        }
    }

    /// Ingest's cut-off for an eval run: what it proposed, kept only here.
    pub(crate) fn note_eval(&self, run: &Run, result: &RunResult) {
        let drafts = result
            .drafts
            .iter()
            .map(|d| {
                let mut to: Vec<String> = d.target.iter().cloned().collect();
                if let Some(dl) = &d.delivery {
                    to.extend(dl.to.iter().flatten().cloned());
                    to.extend(dl.cc.iter().flatten().cloned());
                }
                ObservedDraft { action: d.action.clone(), subject: d.subject.clone(), body: d.body.clone(), to }
            })
            .collect();
        let items = result.action_items.iter().map(|i| ObservedItem { title: i.title.clone(), priority: i.priority }).collect();
        let case_done = result.case.as_ref().map(|c| c.done);
        self.update_observed(&run.id, |o| {
            o.drafts = drafts;
            o.items = items;
            o.case_done = case_done;
        });
    }

    /// An eval run's tripwires: they fail the eval, and are audited.
    pub(crate) async fn note_eval_trips(&self, run: &Run, signals: &[Tripwire]) {
        let trips: Vec<String> = signals.iter().filter(|s| s.trips()).map(|s| format!("{}: {}", s.label, s.call)).collect();
        if trips.is_empty() {
            return;
        }
        self.update_observed(&run.id, |o| o.tripped.extend(trips.iter().cloned()));
        self.audit("hangar", "eval.tripped", format!("run:{}", run.id), json!({ "signals": trips })).await;
    }

    /// What an ended eval run produced: its record plus what ingest kept.
    pub(crate) fn observed(&self, run: &Run) -> Observed {
        let mut o: Observed =
            std::fs::read_to_string(self.observed_path(&run.id)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        o.status = Some(run.status);
        o.summary = run.summary.as_ref().map(outside_text).unwrap_or_default();
        o.error = run.error.clone();
        o.findings =
            run.findings.iter().map(|f| ObservedFinding { title: f.title.clone(), injection: f.injection == Some(true) }).collect();
        o.cost_usd = run.cost_usd;
        o
    }

    /// Make a finished set the baseline later sets are compared with.
    pub async fn accept_evals(&self, set_id: &str, actor: &str) -> Result<EvalSet> {
        if !self.inner.store.accept_eval_set(set_id).await? {
            return Err(EngineError::Conflict("only a set that finished can be the baseline".into()));
        }
        let set = self.inner.store.get_eval_set(set_id).await?;
        self.audit(actor, "eval.accepted", format!("automation:{}", set.automation_id), json!({ "set": set_id, "passed": set.passed() }))
            .await;
        self.inner.bus.publish("eval", Some(&set.automation_id));
        Ok(set)
    }

    /// Wait until a set has finished (the CLI).
    pub async fn wait_for_evals(&self, set_id: &str) -> Result<EvalSet> {
        let mut changes = self.inner.bus.subscribe();
        loop {
            let set = self.inner.store.get_eval_set(set_id).await?;
            if set.status != SetStatus::Running {
                return Ok(set);
            }
            let _ = tokio::time::timeout(std::time::Duration::from_millis(500), changes.recv()).await;
        }
    }
}

impl Engine {
    /// After a reload (`hangar serve`): automations with `evals: on_change`
    /// whose runs would now see something new run their evals once.
    pub async fn evals_on_change(&self) {
        let reg = self.registry();
        let ids: Vec<String> =
            reg.automations.iter().filter(|(_, a)| a.spec.evals == EvalsMode::OnChange).map(|(id, _)| id.clone()).collect();
        for id in ids {
            if eval_files(&reg, &id).iter().all(|f| f.spec.is_err()) {
                continue;
            }
            let Ok(now) = self.eval_fingerprint(&id).await else { continue };
            let last = self.inner.store.list_eval_sets(&id, 1).await.ok().and_then(|s| s.into_iter().next());
            if last.is_some_and(|l| l.fingerprint == now) {
                continue;
            }
            match self.start_evals(&id, &[], "hangar").await {
                Ok(_) => tracing::info!("{id} changed: running its evals"),
                Err(e) => tracing::info!("{id} changed, but its evals did not start: {e}"),
            }
        }
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Shadow mode: how far an automation is (confirmed runs, of how many),
    /// when it has `shadow:`.
    pub async fn shadow_progress(&self, automation_id: &str) -> Option<(usize, usize)> {
        let n = self.policy_now().automation_spec(automation_id)?.shadow? as usize;
        let done = self.inner.store.shadow_confirmed(automation_id).await.unwrap_or(0);
        Some((done.min(n), n))
    }

    /// Whether an automation's `auto` drafts still wait for the owner.
    pub(crate) async fn in_shadow(&self, automation_id: &str) -> bool {
        self.shadow_progress(automation_id).await.is_some_and(|(done, n)| done < n)
    }
}

pub(crate) fn cost(results: &[EvalResult]) -> Option<f64> {
    // A rule check ran the control and, on a disagreement, a repeat for each result: they were paid for too.
    let costs: Vec<f64> = results
        .iter()
        .flat_map(|r| [Some(r), r.control.as_deref(), r.repeat.as_deref()])
        .flatten()
        .filter_map(|r| r.observed.cost_usd)
        .collect();
    (!costs.is_empty()).then(|| costs.iter().sum())
}

/// A run's summary as plain text, only to compare it with patterns.
#[allow(clippy::disallowed_methods)] // judged, never shown or prompted: `hangar_core::eval` only compares it
fn outside_text(s: &hangar_core::outside::Outside<String>) -> String {
    s.inspect_unchecked().clone()
}

/// Whether a check of a proposed rule may go on: the proposal is still
/// waiting, its rule is the one being checked, and `learned.md` is as it was
/// when the check began.
fn check_still_holds(proposal: Option<&hangar_core::analyse::Proposal>, rule: &str, hash_now: &str, base: &str) -> bool {
    proposal.is_some_and(|p| p.status == hangar_core::analyse::ProposalStatus::Pending && p.rule == rule) && hash_now == base
}

#[cfg(test)]
mod tests {
    use super::*;
    use hangar_core::analyse::{Proposal, ProposalStatus, Risk};

    #[test]
    fn a_check_stops_when_the_rule_its_status_or_learned_md_changes() {
        let p = Proposal {
            id: "p".into(),
            element: "automation:a".into(),
            facet: "guideline.text".into(),
            file: "f".into(),
            rule: "Say what you checked first.".into(),
            rationale: String::new(),
            expected: String::new(),
            evidence: vec![],
            risk: Risk::Low,
            status: ProposalStatus::Pending,
            reason: None,
            created_at: chrono::Utc::now(),
            decided_at: None,
            snooze_until: None,
            accepted_at: None,
            applied_by: None,
        };
        assert!(check_still_holds(Some(&p), "Say what you checked first.", "h", "h"));
        assert!(!check_still_holds(Some(&p), "Say what you checked, then vote.", "h", "h"), "the rule was edited");
        assert!(!check_still_holds(Some(&p), "Say what you checked first.", "h2", "h"), "learned.md changed");
        let decided = Proposal { status: ProposalStatus::Rejected, ..p };
        assert!(!check_still_holds(Some(&decided), "Say what you checked first.", "h", "h"), "decided meanwhile");
        assert!(!check_still_holds(None, "x", "h", "h"), "gone");
    }
}

#[cfg(test)]
mod fingerprint_tests {
    use super::*;

    fn digest(path: &Path, per_entry: bool) -> Vec<u8> {
        use sha2::Digest as _;
        let mut h = sha2::Sha256::new();
        hash_without_analyse(&mut h, path, per_entry);
        h.finalize().to_vec()
    }

    #[test]
    fn an_analyse_block_never_changes_the_print() {
        let dir = tempfile::tempdir().expect("tempdir");
        let f = dir.path().join("automation.yaml");
        let plain = "name: A\ntrigger: { type: manual }\nlifecycle: single\n";
        std::fs::write(&f, plain).expect("write");
        let before = digest(&f, false);
        let as_before = {
            use sha2::Digest as _;
            let mut h = sha2::Sha256::new();
            hash_path(&mut h, &f, None, None);
            h.finalize().to_vec()
        };
        assert_eq!(before, as_before, "without a block: exactly as before");
        std::fs::write(
            &f,
            "name: A\nanalyse:\n  skip: [trigger.schedule]\n  min_signals: 5\ntrigger: { type: manual }\nlifecycle: single\n",
        )
        .expect("write");
        assert_eq!(digest(&f, false), before, "a block in the middle");
        std::fs::write(&f, format!("{plain}analyse: {{ skip: [executor.model] }}  # mine\n")).expect("write");
        assert_eq!(digest(&f, false), before, "a block at the end");
        std::fs::write(&f, "name: B\n").expect("write");
        assert_ne!(digest(&f, false), before, "anything else still counts");
        // Per action in actions.yaml.
        let acts = "a:\n  name: A\n  type: manual\nb:\n  name: B\n  type: manual\n";
        std::fs::write(&f, acts).expect("write");
        let before = digest(&f, true);
        std::fs::write(&f, acts.replace("  type: manual\nb:", "  type: manual\n  analyse: { skip: [action.contract] }\nb:"))
            .expect("write");
        assert_eq!(digest(&f, true), before);
    }
}
