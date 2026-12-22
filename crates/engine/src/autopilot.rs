//! Earned autopilot (#44): offer to send on their own the drafts the owner
//! always approves unchanged, and take it back at the first sign of doubt.
//!
//! **The offer** is a suggestion (facet `autopilot.<action>`, on the
//! automation) made by [`Engine::suggest_autopilot`] when
//! [`hangar_core::autopilot::streak`] over the owner's real decisions is long
//! enough: only drafts the owner approved with no edit and that were sent
//! count, never an eval, a shadow run, a re-run, an automatic send or a draft
//! of a run that tripped or of a flagged case; an edit, a rejection, an undo,
//! a changed text or a change of what produced the drafts (the model, a
//! linked skill or guideline, `learned.md`: [`Engine::autopilot_print`], kept
//! on each run) ends the record. It is never made for a destructive,
//! `never_auto`, `never_remote` or unknown-connector action, nor while the
//! automation is held.
//!
//! **Accepting** goes through the one suggestion path (`tune.rs`): the policy
//! and the `autopilot:` entry are written together by one atomic edit that is
//! undone if the file would no longer load.
//!
//! **Running**: a draft of an action with an autopilot goes on its own only
//! when it passes the autopilot's contract ([`Engine::autopilot_gate`]),
//! otherwise it waits for the owner; and it waits out the undo window first.
//! The first rejection or undo of such a draft, or a change of what produces
//! the drafts, switches the policy back to `approve` ([`Engine::revert_autopilot`]).

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use hangar_core::analyse::SignalKind;
use hangar_core::autopilot::{self as core, AutopilotSpec, Step};
use hangar_core::contract::DraftText;
use hangar_core::enums::{DraftStatus, Policy};
use hangar_core::friction::Kind as FrictionKind;
use hangar_core::model::{Draft, new_id};
use hangar_core::registry::Registry;
use hangar_core::spec::action::ActionKind;
use hangar_core::tune::{Suggestion, SuggestionStatus};
use serde::Serialize;
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// The action an autopilot suggestion is about.
pub fn action_of(s: &Suggestion) -> Option<&str> {
    s.facet.strip_prefix(core::FACET)
}

/// The autopilot's contract in words (a suggestion's `to`).
pub fn words(value: &str) -> String {
    match AutopilotSpec::from_json(value) {
        Some(s) => format!("send on their own, {}, undo for {}", s.contract.describe().join("; "), s.window_words()),
        None => value.to_string(),
    }
}

/// `permissions:` and `autopilot:` of an automation file with an autopilot
/// switched on (`to` is its JSON) or, in the other direction, off (`from` is
/// the policy it goes back to). Refused unless the file is as the suggestion saw it.
pub(crate) fn rewrite(action: &str, text: &str, from: &str, to: &str, rel: &str) -> Result<String> {
    let bad = |e: String| EngineError::Invalid(format!("{rel}: {e}"));
    let conflict = |m: String| EngineError::Conflict(format!("{rel}: {m}, so nothing was changed"));
    let policy = core::policy_in(text, action).ok_or_else(|| bad("the file does not load".into()))?;
    let entry = core::entry_in(text, action);
    if let Some(spec) = AutopilotSpec::from_json(to) {
        if policy != Policy::Approve || entry.is_some() {
            return Err(conflict(format!("`{action}` is {policy} now{}", if entry.is_some() { " and has an autopilot" } else { "" })));
        }
        let with_policy = core::set_policy(text, action, Policy::Auto).map_err(bad)?;
        return core::add_entry(&with_policy, action, &spec).map_err(bad);
    }
    // Switching off: from the entry written (`from` is a JSON entry) back to the policy named in `to`.
    let want = AutopilotSpec::from_json(from);
    if policy != Policy::Auto || entry.is_none() || (want.is_some() && entry != want) {
        return Err(conflict(format!("`{action}`'s autopilot is not as it was written")));
    }
    let back = to.parse::<Policy>().unwrap_or(Policy::Approve);
    let removed = core::remove_entry(text, action).map_err(bad)?;
    core::set_policy(&removed, action, back).map_err(bad)
}

/// The edit that switches an autopilot back: the policy to `approve` and the
/// entry removed. When the entry cannot be removed (written in a form Hangar
/// does not edit), the policy alone still stops it, and that is written.
pub(crate) fn switch_off(action: &str, text: &str, rel: &str) -> Result<String> {
    let bad = |e: String| EngineError::Invalid(format!("{rel}: {e}"));
    if core::policy_in(text, action).ok_or_else(|| bad("the file does not load".into()))? != Policy::Auto {
        return Err(EngineError::Conflict(format!("{rel}: `{action}` is not auto now, so nothing was changed")));
    }
    let policy_only = || core::set_policy(text, action, Policy::Approve).map_err(bad);
    match core::remove_entry(text, action) {
        Ok(removed) => core::set_policy(&removed, action, Policy::Approve)
            .or_else(|_| policy_only())
            .map_err(|e| EngineError::Invalid(format!("{rel}: {e}"))),
        Err(_) => policy_only(),
    }
}

/// What a print is made of, as paths: read by the hash and by the freshness check alike.
#[derive(Debug, Clone)]
pub struct PrintInputs {
    dir: std::path::PathBuf,
    own: std::path::PathBuf,
    evals: std::path::PathBuf,
    docs: Vec<std::path::PathBuf>,
    root_files: Vec<std::path::PathBuf>,
    actions: std::path::PathBuf,
    knowledge: Vec<(String, std::path::PathBuf)>,
}

/// What the inputs' files looked like: a fingerprint of (path, size, modification time) and the
/// newest modification time among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    pub fingerprint: u64,
    pub newest: Option<std::time::SystemTime>,
}

impl PrintInputs {
    /// The files behind the inputs (the evals folder is no input), looked at now.
    pub fn stamp(&self) -> Stamp {
        use std::hash::{Hash as _, Hasher as _};
        let mut files: Vec<(std::path::PathBuf, u64, Option<std::time::SystemTime>)> = Vec::new();
        let mut stack: Vec<std::path::PathBuf> = std::iter::once(&self.dir)
            .chain(&self.docs)
            .chain(&self.root_files)
            .chain(std::iter::once(&self.actions))
            .chain(self.knowledge.iter().map(|(_, p)| p))
            .cloned()
            .collect();
        while let Some(p) = stack.pop() {
            if p == self.evals {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                files.push((p, 0, None));
                continue;
            };
            if meta.is_dir() {
                stack.extend(
                    std::fs::read_dir(&p)
                        .map(|d| {
                            d.flatten().filter(|e| !hangar_core::registry::is_junk(&e.file_name())).map(|e| e.path()).collect::<Vec<_>>()
                        })
                        .unwrap_or_default(),
                );
            } else {
                files.push((p, meta.len(), meta.modified().ok()));
            }
        }
        files.sort();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        files.hash(&mut h);
        Stamp { fingerprint: h.finish(), newest: files.iter().filter_map(|f| f.2).max() }
    }
}

/// The print: the parts of what shapes a draft, and the tool's installed version.
pub(crate) fn combine_print(parts: &str, version: &Option<String>) -> String {
    use sha2::Digest as _;
    let h = sha2::Sha256::digest(format!("{parts}|{version:?}").as_bytes());
    h.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// The outcome a draft in an autopilot's undo window carries.
pub const AUTO_NOTE: &str = "Autopilot: it sends once its undo window is over.";

/// What the file holds for a suggestion: the entry written, or the policy.
pub(crate) fn value_in(action: &str, text: &str) -> Option<String> {
    match core::entry_in(text, action) {
        Some(e) if core::policy_in(text, action) == Some(Policy::Auto) => Some(e.to_json()),
        _ => core::policy_in(text, action).map(|p| p.as_str().to_string()),
    }
}

/// One of the drafts an offer rests on.
#[derive(Debug, Clone, Serialize)]
pub struct RecordLine {
    pub draft_id: String,
    pub subject: String,
    pub at: DateTime<Utc>,
}

/// What an autopilot suggestion shows besides the change.
#[derive(Debug, Clone, Serialize)]
pub struct AutopilotView {
    pub action: String,
    pub action_name: String,
    /// Drafts approved unchanged in a row, the days they span, the first and the last.
    pub count: usize,
    pub days: u32,
    pub first: Option<DateTime<Utc>>,
    pub last: Option<DateTime<Utc>>,
    /// The newest few, as lines.
    pub record: Vec<RecordLine>,
    /// The contract in words, one rule each, and the undo window.
    pub rules: Vec<String>,
    pub undo_secs: u64,
    pub window: String,
    /// Since it was applied: sent on their own, and waiting for the owner.
    pub since: Option<(usize, usize)>,
    /// Why Hangar switched it back, when it did.
    pub reverted: Option<String>,
}

/// An autopilot that is on, for the "auto since" note on an action.
#[derive(Debug, Clone, Serialize)]
pub struct OnNote {
    pub automation: String,
    pub action: String,
    pub since: Option<DateTime<Utc>>,
    pub undo_secs: u64,
    pub window: String,
    pub rules: Vec<String>,
    /// The accepted suggestion, where Undo is (none for one written by hand).
    pub suggestion_id: Option<String>,
}

/// What the runner does with an `auto` draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Gate {
    /// An `auto` action with no autopilot: as it always was.
    Plain,
    /// An autopilot's draft inside its contract: it goes after this many seconds.
    Earned(u64),
    /// It waits for the owner, and this says why.
    Waits(String),
}

fn recipients(d: &Draft) -> Vec<String> {
    d.delivery.iter().flat_map(|x| x.to.iter().chain(&x.cc).cloned()).collect()
}

impl<S: crate::Scope> Engine<S> {
    /// What produces an automation's drafts, as one print kept on every run: the
    /// inputs of `eval_fingerprint` (Hangar's version, the automation's own files
    /// but for the blocks an autopilot writes itself, the skills and guidelines
    /// it links, `hangar.yaml`, `connectors.yaml`, `actions.yaml`, the knowledge
    /// versions, the profile values it uses, the AI tool, model and its version)
    /// and `learned.md`. A draft counts toward an offer, and an autopilot keeps
    /// sending, only under the print it was earned on.
    pub async fn autopilot_print(&self, automation_id: &str) -> Result<String> {
        self.autopilot_print_in(&self.registry(), automation_id).await
    }

    /// [`Self::autopilot_print`] for a given registry snapshot (the one a run is started with).
    pub(crate) async fn autopilot_print_in(&self, reg: &Registry, automation_id: &str) -> Result<String> {
        let (parts, agent) = self.autopilot_print_parts(reg, automation_id).await?;
        let version = match agent {
            Some(a) => self.detect_agent(a, false).await.version,
            None => None,
        };
        Ok(combine_print(&parts, &version))
    }

    /// The files and folders the print is made of, and so the ones whose change makes a run's
    /// snapshot stale: the one list both the hash and the freshness check read.
    pub fn print_inputs(&self, reg: &Registry, automation_id: &str) -> Result<PrintInputs> {
        let a = reg.automations.get(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        let r = reg.resolve(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        let root = self.layout().root();
        let docs = r
            .skills
            .iter()
            .chain(&r.guidelines)
            .map(|d| {
                let dir = d.path.file_name().is_some_and(|f| f == "SKILL.md").then(|| d.path.parent()).flatten();
                dir.unwrap_or(&d.path).to_path_buf()
            })
            .collect();
        Ok(PrintInputs {
            dir: a.dir.clone(),
            own: a.dir.join(hangar_core::layout::AUTOMATION_FILE),
            evals: a.dir.join(hangar_core::eval::EVALS_DIR),
            docs,
            root_files: ["hangar.yaml", "connectors.yaml", hangar_core::profile::PROFILE_FILE].iter().map(|f| root.join(f)).collect(),
            actions: root.join("actions.yaml"),
            knowledge: r.knowledge.iter().map(|k| (k.id.clone(), k.dir.join("knowledge.yaml"))).collect(),
        })
    }

    /// Everything of the print but the AI tool's installed version (which asking for starts the
    /// tool), and the tool it names. A run takes these at its start without waiting for the tool.
    pub(crate) async fn autopilot_print_parts(
        &self,
        reg: &Registry,
        automation_id: &str,
    ) -> Result<(String, Option<hangar_core::enums::Agent>)> {
        use sha2::Digest as _;
        let inputs = self.print_inputs(reg, automation_id)?;
        let r = reg.resolve(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        let mut h = sha2::Sha256::new();
        h.update(format!("hangar {}\n", env!("CARGO_PKG_VERSION")));
        crate::evals::hash_path_ex(&mut h, &inputs.dir, Some(&inputs.evals), Some(&inputs.own), &["permissions", "autopilot", "shadow"]);
        for d in &inputs.docs {
            crate::evals::hash_path(&mut h, d, None, None);
        }
        for f in inputs.root_files.iter().filter(|f| !f.ends_with(hangar_core::profile::PROFILE_FILE)) {
            crate::evals::hash_path(&mut h, f, None, None);
        }
        crate::evals::hash_without_analyse_ex(&mut h, &inputs.actions, true, &[]);
        for (k, (id, yaml)) in r.knowledge.iter().zip(&inputs.knowledge) {
            h.update(format!("knowledge {id} {:?}\n", crate::knowledge::version(k).await));
            crate::evals::hash_path(&mut h, yaml, None, None);
        }
        for key in reg.profile_keys_for(automation_id) {
            h.update(format!("profile {key}={}\n", reg.profile.values.get(key).map_or("", |v| v.value.as_str())));
        }
        let spec = reg.settings.complete(&r.executor);
        h.update(format!("tool {:?} {:?} {:?}\n", spec.agent(), spec.model(), spec.effort()));
        h.update(format!("learned {}\n", self.learned_hash(automation_id)));
        Ok((h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect(), spec.agent()))
    }

    /// The owner's decisions on an action's drafts from one automation, newest
    /// decision first (by when the owner decided, not when the draft was made:
    /// an older draft rejected today ends the record today).
    async fn autopilot_steps(&self, automation_id: &str, action: &str) -> Result<Vec<Step>> {
        let since = Utc::now() - Duration::days(core::WINDOW_DAYS);
        let drafts: Vec<Draft> =
            self.inner.store.action_drafts(action, since).await?.into_iter().filter(|d| d.automation_id == automation_id).collect();
        let runs = self.inner.store.runs_by_ids(drafts.iter().map(|d| d.run_id.clone()).collect()).await?;
        let suspect = self.inner.store.suspect_runs(since).await?;
        let flagged = self.inner.store.flagged_case_ids(Some(automation_id)).await?;
        let mut signals: HashMap<String, Vec<(SignalKind, DateTime<Utc>)>> = HashMap::new();
        for s in self.inner.store.signals(&crate::analyse::element(automation_id), since).await? {
            if let Some(d) = s.draft_id {
                signals.entry(d).or_default().push((s.kind, s.at));
            }
        }
        let undone: HashMap<String, DateTime<Utc>> = self
            .inner
            .store
            .list_audit(hangar_store::AuditFilter { action_prefix: Some("draft.undone".into()), limit: Some(5000), ..Default::default() })
            .await?
            .into_iter()
            .filter_map(|e| e.subject.strip_prefix("draft:").map(|id| (id.to_string(), e.at)))
            .collect();
        let mut out: Vec<(DateTime<Utc>, Step)> = Vec::new();
        for d in drafts {
            let run = runs.get(&d.run_id);
            let decided = d.decided_at.unwrap_or(d.created_at);
            if d.shadow || run.is_some_and(|r| r.is_eval() || r.context.rerun_of.is_some() || r.context.history_before.is_some()) {
                out.push((decided, Step::Skip));
                continue;
            }
            // Only the owner's own decisions on drafts that waited for them.
            if d.policy == Policy::Auto {
                out.push((decided, Step::Skip));
                continue;
            }
            let mine = signals.get(&d.id).cloned().unwrap_or_default();
            let has = |k: SignalKind| mine.iter().find(|(s, _)| *s == k).map(|(_, at)| *at);
            let from_flagged = run.is_some_and(|r| suspect.contains(&r.id) || r.case_id.as_ref().is_some_and(|c| flagged.contains(c)));
            // Only a real send counts: a draft only saved in an outbox (`Drafted`) is no trust in sending.
            let step = match d.status {
                DraftStatus::Rejected => has(SignalKind::DraftRejected).map(|at| (at, Step::Break("you rejected a draft".into()))),
                DraftStatus::Sent if from_flagged => {
                    Some((decided, Step::Break("a draft came from a run that tripped, or from a flagged case".into())))
                }
                DraftStatus::Sent if undone.contains_key(&d.id) => {
                    Some((undone[&d.id], Step::Break("you undid a draft in its window".into())))
                }
                DraftStatus::Sent if has(SignalKind::DraftEdited).is_some() => {
                    has(SignalKind::DraftEdited).map(|at| (at, Step::Break("you edited a draft".into())))
                }
                DraftStatus::Sent if !d.changed.is_empty() => Some((decided, Step::Break("the outbox changed a sent text".into()))),
                DraftStatus::Sent => has(SignalKind::DraftAsWritten).map(|at| {
                    (
                        at,
                        Step::Clean(Box::new(core::Row {
                            draft_id: d.id.clone(),
                            run_id: d.run_id.clone(),
                            created_at: d.created_at,
                            decided_at: at,
                            print: run.and_then(|r| r.context.print.clone()),
                            target: d.target.clone(),
                            subject: d.subject.clone(),
                            body: d.body.clone(),
                            recipients: recipients(&d),
                            pinned: d.delivery.as_ref().is_some_and(hangar_core::model::DeliveryTarget::pinned),
                        })),
                    )
                }),
                _ => None,
            };
            out.push(step.unwrap_or((decided, Step::Skip)));
        }
        out.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        Ok(out.into_iter().map(|(_, s)| s).collect())
    }

    /// Why an action may never be offered as an autopilot, from the definitions alone.
    fn autopilot_barred(&self, reg: &Registry, automation_id: &str, action: &str) -> Option<String> {
        let a = reg.actions.get(action)?;
        let connector = match &a.kind {
            ActionKind::Agent { connector, .. } => reg.connectors.get(connector),
            _ => None,
        };
        if a.never_auto {
            return Some("its action says never_auto: true".into());
        }
        if let Some(r) = hangar_core::remote::action_refusal(Some(a), connector) {
            return Some(r.reason().trim_end_matches('.').to_string());
        }
        let auto = reg.automations.get(automation_id)?;
        if auto.spec.permissions.policy_for(action) != Policy::Approve || auto.spec.autopilot.contains_key(action) {
            return Some("its policy is not approve, or it has an autopilot already".into());
        }
        if self.skipped(automation_id, &format!("{}{action}", core::FACET)) {
            return Some(crate::analyse::SKIPPED.into());
        }
        None
    }

    /// The streak of clean decisions and the offer it earns, for one action of one automation.
    async fn autopilot_offer(&self, automation_id: &str, action: &str) -> Result<std::result::Result<core::Offer, String>> {
        let reg = self.registry();
        if !reg.actions.contains_key(action) || !reg.automations.contains_key(automation_id) {
            return Ok(Err("it is not defined".into()));
        }
        if let Some(why) = self.autopilot_barred(&reg, automation_id, action) {
            return Ok(Err(why));
        }
        if self.inner.store.trigger_state(automation_id).await?.tripped_by.is_some() {
            return Ok(Err("it is held after a possible prompt injection".into()));
        }
        let print = self.autopilot_print(automation_id).await?;
        let after = reg.automations.get(automation_id).map_or(core::DEFAULT_AFTER, |a| a.spec.analyse.autopilot_after());
        let streak = core::streak(self.autopilot_steps(automation_id, action).await?, &print);
        Ok(core::offer(&streak, after))
    }

    /// Offer an autopilot for one action of one automation, when the owner's
    /// decisions earn it (once: never while one is open, never again for one
    /// the owner kept as is or undid).
    pub async fn suggest_autopilot(&self, automation_id: &str, action: &str) -> Result<Option<Suggestion>> {
        let Ok(offer) = self.autopilot_offer(automation_id, action).await? else { return Ok(None) };
        let facet = format!("{}{action}", core::FACET);
        let to = offer.spec.to_json();
        let past = self.inner.store.suggestions(Some(automation_id), &[]).await?;
        let refused = |s: &Suggestion| {
            s.facet == facet
                && s.to == to
                && (s.status == SuggestionStatus::Dismissed
                    || (s.status == SuggestionStatus::Undone && !s.reason.as_deref().is_some_and(|r| r.starts_with(core::REVERTED))))
        };
        if past.iter().any(|s| s.facet == facet && matches!(s.status, SuggestionStatus::Pending | SuggestionStatus::Applying) || refused(s))
        {
            return Ok(None);
        }
        let path = self.automation_file_of(automation_id)?;
        let rel = self.layout().relative(&path);
        let text = crate::definitions::read_lf(&path, &rel)?;
        if rewrite(action, &text, "approve", &to, &rel).is_err() {
            return Ok(None);
        }
        let s = Suggestion {
            id: new_id(),
            automation_id: automation_id.to_string(),
            facet: facet.clone(),
            from: "approve".into(),
            to: to.clone(),
            runs: u32::try_from(offer.count).unwrap_or(u32::MAX),
            evidence: offer.drafts.clone(),
            days: u32::try_from(offer.days).unwrap_or(u32::MAX),
            cost_usd: None,
            status: SuggestionStatus::Pending,
            reason: None,
            created_at: Utc::now(),
            decided_at: None,
        };
        if !self.inner.store.add_suggestion(s.clone()).await? {
            return Ok(None);
        }
        self.audit(
            "hangar",
            "suggestion.made",
            format!("suggestion:{}", s.id),
            json!({ "automation": automation_id, "facet": facet, "approved": offer.count, "days": offer.days, "to": to }),
        )
        .await;
        self.friction_suggestion(FrictionKind::SuggestionOffered, &facet);
        let name = self.registry().actions.get(action).map_or_else(|| action.to_string(), |a| a.name.clone());
        self.alert(
            Alert::new(AlertKind::Learning, Rules::learning_suggestion(&s.id)).of(automation_id).at(format!("inbox/{}", s.id)),
            &format!("Let {name} drafts from {} send on their own?", self.automation_name(automation_id)),
            &format!("You approved the last {} unchanged, over {} days.", offer.count, offer.days),
        );
        self.inner.bus.publish("suggestion", Some(&s.id));
        Ok(Some(s))
    }
}

impl Engine {
    /// Look at every action of every automation, and offer where the record is long enough.
    pub async fn check_autopilots(&self) -> usize {
        self.retry_autopilot_stops().await;
        let reg = self.registry();
        let pairs: Vec<(String, String)> = reg
            .automations
            .iter()
            .flat_map(|(id, a)| {
                a.spec
                    .permissions
                    .actions
                    .iter()
                    .filter(|(_, p)| **p == Policy::Approve)
                    .map(|(act, _)| (id.clone(), act.clone()))
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut made = 0;
        for (id, action) in pairs {
            match self.suggest_autopilot(&id, &action).await {
                Ok(s) => made += usize::from(s.is_some()),
                Err(e) => tracing::warn!("could not judge {id}'s autopilot for {action}: {e}"),
            }
        }
        made
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Why a pending autopilot suggestion no longer holds, if it does not: the
    /// record must still be as long, made under the same print, and every draft
    /// of it must pass the contract the owner was shown.
    pub(crate) async fn autopilot_no_longer(&self, s: &Suggestion) -> Option<String> {
        let action = action_of(s)?;
        let reg = self.registry();
        if !reg.actions.contains_key(action) || !reg.automations.contains_key(&s.automation_id) {
            return Some("the automation or the action is gone".into());
        }
        if let Some(why) = self.autopilot_barred(&reg, &s.automation_id, action) {
            return Some(why);
        }
        let Some(spec) = AutopilotSpec::from_json(&s.to) else { return Some("it cannot be read any more".into()) };
        match self.inner.store.trigger_state(&s.automation_id).await {
            Ok(t) if t.tripped_by.is_some() => return Some("it is held after a possible prompt injection".into()),
            Ok(_) => {}
            Err(e) => return Some(format!("it could not be checked again ({e})")),
        }
        let (print, steps) = match (self.autopilot_print(&s.automation_id).await, self.autopilot_steps(&s.automation_id, action).await) {
            (Ok(p), Ok(st)) => (p, st),
            _ => return Some("it could not be checked again".into()),
        };
        let streak = core::streak(steps, &print);
        let after = reg.automations.get(&s.automation_id).map_or(core::DEFAULT_AFTER, |a| a.spec.analyse.autopilot_after());
        if streak.rows.len() < after {
            return Some(streak.ended_by.map_or_else(|| "the record is shorter now".into(), |w| format!("the record ended: {w}")));
        }
        let outside = streak.rows.iter().any(|r| {
            let t = DraftText {
                automation: &s.automation_id,
                target: r.target.as_deref(),
                subject: r.subject.as_deref(),
                body: &r.body,
                recipients: &r.recipients,
            };
            !spec.outside(&t, r.pinned).is_empty()
        });
        outside.then(|| "a draft you approved since is outside the proposed contract".into())
    }

    /// What an autopilot suggestion shows: the record, the contract, the window, and since it was applied.
    pub(crate) async fn autopilot_view(&self, s: &Suggestion) -> Option<AutopilotView> {
        let action = action_of(s)?.to_string();
        let spec = AutopilotSpec::from_json(&s.to)?;
        let action_name = self.registry().actions.get(&action).map_or_else(|| action.clone(), |a| a.name.clone());
        let mut record = Vec::new();
        let (mut first, mut last) = (None, None);
        for (i, id) in s.evidence.iter().enumerate() {
            let Ok(d) = self.inner.store.get_draft(id).await else { continue };
            if i == 0 {
                last = Some(d.decided_at.unwrap_or(d.created_at));
            }
            first = Some(d.created_at);
            if record.len() < 5 {
                record.push(RecordLine {
                    draft_id: d.id.clone(),
                    subject: d.subject.clone().unwrap_or_else(|| d.body.lines().next().unwrap_or_default().chars().take(60).collect()),
                    at: d.decided_at.unwrap_or(d.created_at),
                });
            }
        }
        let since = match (s.status, s.decided_at) {
            (SuggestionStatus::Applied, Some(at)) => {
                let mine: Vec<Draft> = self
                    .inner
                    .store
                    .action_drafts(&action, at)
                    .await
                    .ok()?
                    .into_iter()
                    .filter(|d| d.automation_id == s.automation_id && !d.shadow)
                    .collect();
                let sent = mine.iter().filter(|d| d.policy == Policy::Auto && d.status == DraftStatus::Sent).count();
                let waiting = mine.iter().filter(|d| d.status == DraftStatus::Pending).count();
                Some((sent, waiting))
            }
            _ => None,
        };
        let reverted = s.reason.clone().filter(|r| r.starts_with(core::REVERTED));
        Some(AutopilotView {
            action,
            action_name,
            count: s.runs as usize,
            days: s.days,
            first,
            last,
            record,
            rules: spec.describe(),
            undo_secs: spec.undo_secs,
            window: spec.window_words(),
            since,
            reverted,
        })
    }

    /// Whether an automation is held (a state that cannot be read counts as held).
    pub(crate) async fn automation_held(&self, automation_id: &str) -> bool {
        self.inner.store.trigger_state(automation_id).await.map_or(true, |t| t.tripped_by.is_some())
    }

    fn automation_file_of(&self, automation_id: &str) -> Result<std::path::PathBuf> {
        let reg = self.registry();
        let a = reg.automations.get(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        Ok(a.dir.join(hangar_core::layout::AUTOMATION_FILE))
    }

    /// The accepted autopilot suggestion of an action, newest first.
    async fn applied_autopilot(&self, automation_id: &str, action: &str) -> Result<Option<Suggestion>> {
        let facet = format!("{}{action}", core::FACET);
        Ok(self.inner.store.suggestions(Some(automation_id), &[SuggestionStatus::Applied]).await?.into_iter().find(|s| s.facet == facet))
    }

    /// What the runner (and each undo window's timer) does with an `auto`
    /// draft: an action without an autopilot goes as it always did; one with it
    /// goes only while nothing has stopped it (the durable stop, read first and
    /// failing closed), inside its contract, while what produces the drafts is
    /// what the record was made under, and after its undo window.
    pub(crate) async fn autopilot_gate(
        &self,
        reg: &crate::engine::CurrentPolicy,
        d: &Draft,
        own_print: Option<&str>,
        own_note: Option<&str>,
    ) -> Gate {
        let Some(spec) = reg.automation_spec(&d.automation_id).and_then(|a| a.autopilot.get(&d.action)) else { return Gate::Plain };
        // The owner's doubt comes first, and an unreadable record of it is doubt too.
        match self.inner.store.autopilot_stop(&d.automation_id, &d.action).await {
            Ok(None) => {}
            Ok(Some((_, why, draft))) => {
                self.scope.owner_files().revert_autopilot(&self.inner, &d.automation_id, &d.action, "stopped", &draft, &why).await;
                return Gate::Waits(format!("Waiting for you: autopilot is stopped ({why})."));
            }
            Err(_) => return Gate::Waits("Waiting for you: Hangar could not check whether autopilot was stopped.".into()),
        }
        if reg.action(&d.action).is_some_and(|a| a.never_auto) {
            return Gate::Waits("Waiting for you: its action says never_auto: true.".into());
        }
        let broken = spec.outside(
            &DraftText {
                automation: &d.automation_id,
                target: d.target.as_deref(),
                subject: d.subject.as_deref(),
                body: &d.body,
                recipients: &recipients(d),
            },
            d.delivery.as_ref().is_some_and(hangar_core::model::DeliveryTarget::pinned),
        );
        if !broken.is_empty() {
            return Gate::Waits(format!("Waiting for you: outside what autopilot sends on its own ({}).", broken.join("; ")));
        }
        // The record the owner accepted was made under one print; a draft made
        // under another is not what they accepted.
        match self.applied_autopilot(&d.automation_id, &d.action).await {
            Ok(None) => {}
            Ok(Some(s)) => {
                let recorded = match s.evidence.first() {
                    Some(id) => match self.inner.store.get_draft(id).await {
                        Ok(first) => self.inner.store.get_run(&first.run_id).await.ok().and_then(|r| r.context.print),
                        Err(_) => None,
                    },
                    None => None,
                };
                let now = self.autopilot_print(&d.automation_id).await.ok();
                // What produces the drafts changed since the record was made: the earned autopilot
                // no longer describes what will send. That stops it.
                if recorded.is_none() || now.is_none() || recorded != now {
                    let why = "what produces the drafts (the model, a skill, a guideline or the definitions it reads) changed since the record it was earned on".to_string();
                    self.stop_for(&d.automation_id, &d.action, &d.id, &why).await;
                    self.scope.owner_files().revert_autopilot(&self.inner, &d.automation_id, &d.action, "changed", &d.id, &why).await;
                    return Gate::Waits("Waiting for you: autopilot was switched back, since what produces the drafts changed.".into());
                }
                // This draft's own run is another matter: a trial with another model, a run whose inputs
                // could not be settled, one made under other inputs. Its draft waits, as any draft does;
                // the autopilot itself is untouched.
                match own_print {
                    None => {
                        let note = own_note.unwrap_or("the inputs it ran from could not be settled");
                        return Gate::Waits(format!("Waiting for you: {note}."));
                    }
                    Some(p) if Some(p) != recorded.as_deref() => {
                        return Gate::Waits(
                            "Waiting for you: it was made under different inputs than the autopilot was earned with.".into(),
                        );
                    }
                    Some(_) => {}
                }
            }
            Err(_) => return Gate::Waits("Waiting for you: Hangar could not check the autopilot's record.".into()),
        }
        Gate::Earned(spec.undo_secs)
    }

    /// Why a draft waiting out its undo window must not go now, if it must not:
    /// the automation was held, or the gate no longer lets it through (the
    /// autopilot was stopped, switched off or narrowed, the print changed).
    pub async fn autopilot_recheck(&self, d: &Draft) -> Option<String> {
        if self.automation_held(&d.automation_id).await {
            return Some(crate::hold::HELD_OUTCOME.to_string());
        }
        // The owner's definitions as they are now: an autopilot switched off, or an action set to approve or
        // never, since the run ended stops the send (#64).
        let reg = self.policy_now();
        let on = reg
            .automation_spec(&d.automation_id)
            .is_some_and(|s| s.autopilot.contains_key(&d.action) && s.permissions.policy_for(&d.action) == Policy::Auto);
        if !on {
            return Some("Waiting for you: its autopilot is not on any more.".into());
        }
        let run = self.inner.store.get_run(&d.run_id).await.ok();
        let (own, note) = (run.as_ref().and_then(|r| r.context.print.clone()), run.as_ref().and_then(|r| r.context.print_note.clone()));
        match self.autopilot_gate(&reg, d, own.as_deref(), note.as_deref()).await {
            Gate::Earned(_) => None,
            Gate::Plain => Some("Waiting for you: its autopilot is not on any more.".into()),
            Gate::Waits(why) => Some(why),
        }
    }

    /// Record, durably, that the owner's doubt stopped this autopilot: before
    /// anything else, so a file that cannot be written cannot keep it sending.
    pub(crate) async fn stop_for(&self, automation_id: &str, action: &str, draft_id: &str, why: &str) -> bool {
        match self.inner.store.stop_autopilot(automation_id, action, why, draft_id).await {
            Ok(()) => true,
            Err(e) => {
                tracing::error!("could not record that {automation_id}'s autopilot for {action} stopped: {e}");
                false
            }
        }
    }

    /// The owner is undoing or rejecting `d`, a draft of an autopilot: stop it
    /// first (the durable marker), and pull every sibling still waiting out its
    /// undo window back to the Inbox. An error means nothing was stopped, and
    /// the decision must not go on.
    pub(crate) async fn autopilot_stop(&self, d: &Draft, how: &'static str) -> Result<()> {
        let reg = self.registry();
        if d.policy != Policy::Auto || !reg.automations.get(&d.automation_id).is_some_and(|a| a.spec.autopilot.contains_key(&d.action)) {
            return Ok(());
        }
        let why = if how == "undone" { "you undid an automatic send" } else { "you rejected an automatic draft" };
        self.inner.store.stop_autopilot(&d.automation_id, &d.action, why, &d.id).await?;
        self.pull_back_siblings(&d.automation_id, &d.action, &d.id, why).await;
        Ok(())
    }

    /// Drafts of this action still in their undo window go back to the Inbox.
    async fn pull_back_siblings(&self, automation_id: &str, action: &str, except: &str, why: &str) {
        let waiting = self
            .inner
            .store
            .list_drafts(hangar_store::DraftFilter { statuses: vec![DraftStatus::Sending], uncapped: true, ..Default::default() })
            .await
            .unwrap_or_default();
        for mut d in waiting
            .into_iter()
            .filter(|d| d.automation_id == automation_id && d.action == action && d.policy == Policy::Auto && d.id != except)
        {
            if self.inner.store.transition_draft(&d.id, DraftStatus::Sending, DraftStatus::Pending).await.unwrap_or(false) {
                d.status = DraftStatus::Pending;
                d.send_at = None;
                d.decided_at = None;
                d.outcome = Some(format!("Waiting for you: autopilot was stopped ({why})."));
                let _ = self.inner.store.update_draft(d.clone(), DraftStatus::Pending).await;
                self.audit("hangar", "draft.waiting", format!("draft:{}", d.id), json!({ "why": d.outcome })).await;
                self.inner.bus.publish("draft", Some(&d.id));
            }
        }
    }
}

impl Engine {
    /// Switch an autopilot back to `approve`: one atomic edit of the
    /// automation's file (the policy and, when it can be removed, the entry),
    /// the suggestion marked undone with why, an audit entry, a friction event
    /// and a notification, and then the durable stop is lifted. `how`: `rejected`,
    /// `undone`, `changed` or `stopped`. Idempotent. When the file cannot be
    /// written the stop stays in force, so nothing goes on its own meanwhile.
    pub(crate) async fn revert_autopilot(&self, automation_id: &str, action: &str, how: &'static str, draft_id: &str, why: &str) {
        // The stop is lifted only on a positive read of the file from disk: an
        // automation the registry dropped (a file that does not load) or a file
        // that cannot be read keeps it, and so does one that says `approve` but
        // still holds the entry.
        let path = match self.automation_file_of(automation_id) {
            Ok(p) => p,
            Err(e) => {
                self.revert_failed(automation_id, action, draft_id, why, &format!("automations/{automation_id}"), &e.to_string()).await;
                return;
            }
        };
        let rel = self.layout().relative(&path);
        let read = crate::definitions::read_lf(&path, &rel).map_err(|e| e.to_string());
        let parsed = read.and_then(|t| core::policy_in(&t, action).map(|p| (t, p)).ok_or_else(|| format!("{rel} does not load")));
        let (text, policy) = match parsed {
            Ok(x) => x,
            Err(e) => {
                self.revert_failed(automation_id, action, draft_id, why, &rel, &e).await;
                return;
            }
        };
        let entry = core::entry_in(&text, action).is_some();
        if !entry {
            if policy != Policy::Auto {
                let _ = self.inner.store.clear_autopilot_stop(automation_id, action).await;
            }
            return;
        }
        let act = action.to_string();
        let edited = self.edit_definition(&path, |t| switch_off(&act, t, &rel), "switching the autopilot back").await;
        match edited {
            Ok(_) => {}
            // Not `auto` any more but the entry is still there: nothing sends, and the stop stays.
            Err(EngineError::Conflict(_)) => return,
            Err(e) => {
                self.revert_failed(automation_id, action, draft_id, why, &rel, &e.to_string()).await;
                return;
            }
        }
        let _ = self.inner.store.clear_autopilot_stop(automation_id, action).await;
        let note = format!("{}{why}.", core::REVERTED);
        let mut subject = format!("automation:{automation_id}");
        if let Ok(Some(s)) = self.applied_autopilot(automation_id, action).await {
            if self
                .inner
                .store
                .transition_suggestion(&s.id, SuggestionStatus::Applied, SuggestionStatus::Undone, Some(note.clone()))
                .await
                .unwrap_or(false)
            {
                subject = format!("suggestion:{}", s.id);
                self.inner.bus.publish("suggestion", Some(&s.id));
            }
        }
        self.audit(
            "hangar",
            "autopilot.reverted",
            subject,
            json!({ "automation": automation_id, "action": action, "how": how, "draft": draft_id, "why": why }),
        )
        .await;
        self.friction(FrictionKind::AutopilotReverted, |e| {
            e.element = hangar_core::friction::Tag::new(how).ok();
            e.entity = hangar_core::friction::Tag::new(draft_id).ok();
            e.automation = hangar_core::friction::Tag::new(automation_id).ok();
            e.action = hangar_core::friction::Tag::new(action).ok();
        });
        self.alert(
            Alert::new(AlertKind::Learning, Rules::low()).of(automation_id).at(format!("automations/{automation_id}")),
            &format!("Autopilot switched back to approval: {action}"),
            &format!("{why}. {action} drafts from {} wait for you again.", self.automation_name(automation_id)),
        );
        self.inner.bus.publish("automation", Some(automation_id));
        self.inner.bus.publish("draft", Some(draft_id));
    }
}

impl<S: crate::Scope> Engine<S> {
    /// A switch-back that could not be done: on record and told, and the stop stays.
    async fn revert_failed(&self, automation_id: &str, action: &str, draft_id: &str, why: &str, rel: &str, error: &str) {
        tracing::error!("could not switch {automation_id}'s autopilot for {action} back: {error}");
        // Told once per stop, and again only when the error changes; retries stay quiet.
        if !self.inner.store.note_autopilot_error(automation_id, action, error).await.unwrap_or(true) {
            return;
        }
        self.audit(
            "hangar",
            "autopilot.revert_failed",
            format!("automation:{automation_id}"),
            json!({ "action": action, "draft": draft_id, "error": error }),
        )
        .await;
        self.alert(
            Alert::new(AlertKind::System, Rules::critical()).of(automation_id).at(format!("automations/{automation_id}")),
            "An autopilot could not be switched back",
            &format!("{why}. Nothing goes on its own meanwhile, but Hangar could not change {rel}: {error}. Set the action to `approve` there by hand."),
        );
    }
}

impl Engine {
    /// After the owner's undo or rejection has been decided: switch the file back.
    pub(crate) async fn autopilot_doubt(&self, d: &Draft, how: &'static str) {
        if d.policy != Policy::Auto {
            return;
        }
        let what = if how == "undone" { "you undid an automatic send" } else { "you rejected an automatic draft" };
        self.revert_autopilot(&d.automation_id, &d.action, how, &d.id, what).await;
    }

    /// Try again every switch-back that could not be written (at startup and
    /// from `check_suggestions`).
    pub async fn retry_autopilot_stops(&self) {
        for (automation, action) in self.inner.store.autopilot_stops().await.unwrap_or_default() {
            if let Ok(Some((_, why, draft))) = self.inner.store.autopilot_stop(&automation, &action).await {
                self.revert_autopilot(&automation, &action, "stopped", &draft, &why).await;
            }
        }
    }
}

impl<S: crate::Scope> Engine<S> {
    /// A draft of an autopilot starts its undo window instead of going at once.
    pub(crate) async fn begin_auto_window(&self, d: Draft, secs: u64) {
        let at = d.send_at.unwrap_or_else(|| Utc::now() + Duration::seconds(secs as i64));
        let mut d = d;
        d.send_at = Some(at);
        d.status = DraftStatus::Sending;
        // What the Inbox reads to tell an automatic send from one the owner approved.
        d.outcome = Some(AUTO_NOTE.into());
        if !self.inner.store.update_draft(d.clone(), DraftStatus::Sending).await.unwrap_or(false) {
            return;
        }
        self.audit(
            &d.automation_id,
            "draft.sending",
            format!("draft:{}", d.id),
            json!({ "action": d.action, "send_at": at, "target": d.target, "subject": d.subject, "body": d.body, "autopilot": true }),
        )
        .await;
        self.alert(
            Alert::new(AlertKind::Delivery, Rules::normal()).of(&d.automation_id).at(format!("inbox/{}", d.id)),
            &format!(
                "Autopilot sends in {}: {}",
                AutopilotSpec { undo_secs: secs, contract: Default::default(), replies: false }.window_words(),
                d.subject.as_deref().unwrap_or(&d.action)
            ),
            "Open it in the Inbox to undo it before it goes.",
        );
        self.inner.bus.publish("draft", Some(&d.id));
        self.send_after_undo_window(
            d.id.clone(),
            at,
            std::time::Duration::from_secs(secs),
            hangar_core::remote::Via::Inbox,
            Some(d.automation_id.clone()),
        );
    }

    /// Every autopilot that is on: which action of which automation, since
    /// when (the day the owner accepted it; `None` for one written by hand),
    /// its undo window and what may go on its own.
    pub async fn autopilots(&self) -> Result<Vec<OnNote>> {
        let reg = self.registry();
        let applied = self.inner.store.suggestions(None, &[SuggestionStatus::Applied]).await?;
        let mut out = Vec::new();
        for (id, a) in &reg.automations {
            for (action, spec) in &a.spec.autopilot {
                if a.spec.permissions.policy_for(action) != Policy::Auto {
                    continue;
                }
                let facet = format!("{}{action}", core::FACET);
                let mine = applied.iter().filter(|s| s.automation_id == *id && s.facet == facet).max_by_key(|s| s.decided_at);
                let since = mine.and_then(|s| s.decided_at);
                out.push(OnNote {
                    automation: id.clone(),
                    action: action.clone(),
                    since,
                    undo_secs: spec.undo_secs,
                    window: spec.window_words(),
                    rules: spec.describe(),
                    suggestion_id: mine.map(|s| s.id.clone()),
                });
            }
        }
        Ok(out)
    }

    /// The notes for the Inbox: an autopilot Hangar switched back recently
    /// (from the audit log, so one written by hand has its note too), until it
    /// is on again or the days are up.
    pub(crate) async fn autopilot_notes(&self) -> Vec<hangar_core::needs::Need> {
        use hangar_core::needs::{Need, NeedKind, one_line};
        let filter = hangar_store::AuditFilter { action_prefix: Some("autopilot.reverted".into()), limit: Some(100), ..Default::default() };
        let Ok(entries) = self.inner.store.list_audit(filter).await else { return vec![] };
        let since = Utc::now() - Duration::days(NOTE_DAYS);
        let reg = self.registry();
        let mut seen = HashSet::new();
        let mut notes = Vec::new();
        for e in entries.into_iter().filter(|e| e.at > since && e.action == "autopilot.reverted") {
            let text = |k: &str| e.detail.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let (automation, action) = (text("automation"), text("action"));
            let Some(a) = reg.automations.get(&automation) else { continue };
            // Only the newest per action, and none once it is on again.
            if a.spec.autopilot.contains_key(&action) || !seen.insert((automation.clone(), action.clone())) {
                continue;
            }
            let name = reg.actions.get(&action).map_or_else(|| action.clone(), |x| x.name.clone());
            notes.push(Need {
                kind: NeedKind::Autopilot,
                key: format!("autopilot:{}", e.id),
                critical: false,
                automation: Some(automation.clone()),
                subject: Some(text("draft")),
                title: format!("Autopilot for {name} in {} went back to approval", a.spec.name),
                detail: format!(
                    "{}. It is offered again after {} more drafts you approve unchanged.",
                    one_line(&text("why"), 160),
                    a.spec.analyse.autopilot_after()
                ),
                href: format!("#/inbox/{}", text("draft")),
                since: Some(e.at),
                question: Some(hangar_core::question::ask(
                    &hangar_core::question::Facts::Autopilot { automation: automation.clone() },
                    hangar_core::question::Ctx::default(),
                )),
            });
        }
        notes
    }
}

/// How long the Inbox keeps the note of a switched-back autopilot, in days.
pub const NOTE_DAYS: i64 = 14;

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "name: D\npermissions: { default: approve }\n";

    fn spec() -> AutopilotSpec {
        AutopilotSpec { undo_secs: 600, contract: Default::default(), replies: false }
    }

    #[test]
    fn switching_on_and_off_is_refused_unless_the_file_is_as_the_suggestion_saw_it() {
        let on = rewrite("note", FILE, "approve", &spec().to_json(), "a.yaml").expect("on");
        assert_eq!(value_in("note", &on), Some(spec().to_json()));
        assert_eq!(value_in("note", FILE).as_deref(), Some("approve"));
        // Already auto, or already with an entry: refused, nothing changed.
        assert!(
            matches!(rewrite("note", &on, "approve", &spec().to_json(), "a.yaml"), Err(EngineError::Conflict(m)) if m.contains("and has an autopilot"))
        );
        let auto_only = FILE.replace("default: approve", "default: approve, note: auto");
        assert!(
            matches!(rewrite("note", &auto_only, "approve", &spec().to_json(), "a.yaml"), Err(EngineError::Conflict(m)) if m.contains("is auto now"))
        );
        // Off: needs the entry written, and the one the suggestion wrote.
        let off = rewrite("note", &on, &spec().to_json(), "approve", "a.yaml").expect("off");
        assert!(core::entry_in(&off, "note").is_none() && core::policy_in(&off, "note") == Some(Policy::Approve));
        assert!(
            matches!(rewrite("note", FILE, "", "approve", "a.yaml"), Err(EngineError::Conflict(m)) if m.contains("not as it was written"))
        );
        let other = AutopilotSpec { undo_secs: 60, ..spec() };
        assert!(matches!(rewrite("note", &on, &other.to_json(), "approve", "a.yaml"), Err(EngineError::Conflict(_))));
        assert!(matches!(rewrite("note", "name: [", "approve", &spec().to_json(), "a.yaml"), Err(EngineError::Invalid(_))));
        assert_eq!(words("nope"), "nope");
        assert!(words(&spec().to_json()).contains("undo for 10 minutes"));
    }
}
