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
use hangar_core::alerts::{Alert, Kind as AlertKind};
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

impl Engine {
    /// What produces an automation's drafts: its AI tool, model and effort, the
    /// skills and guidelines it links (and its own), and `learned.md`. Kept on
    /// every run; a draft counts toward an offer only under today's print.
    pub async fn autopilot_print(&self, automation_id: &str) -> Result<String> {
        use sha2::Digest as _;
        let reg = self.registry();
        let r = reg.resolve(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        let mut h = sha2::Sha256::new();
        let spec = reg.settings.complete(&r.executor);
        h.update(format!("tool {:?} {:?} {:?}\n", spec.agent(), spec.model(), spec.effort()));
        for d in r.skills.iter().chain(&r.guidelines) {
            let dir = d.path.file_name().is_some_and(|f| f == "SKILL.md").then(|| d.path.parent()).flatten();
            crate::evals::hash_path(&mut h, dir.unwrap_or(&d.path), None, None);
        }
        h.update(format!("learned {}\n", self.learned_hash(automation_id)));
        Ok(h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect())
    }

    /// The owner's decisions on an action's drafts from one automation, newest first.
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
        let undone: HashSet<String> = self
            .inner
            .store
            .list_audit(hangar_store::AuditFilter { action_prefix: Some("draft.undone".into()), limit: Some(5000), ..Default::default() })
            .await?
            .into_iter()
            .filter_map(|e| e.subject.strip_prefix("draft:").map(str::to_string))
            .collect();
        let mut out = Vec::new();
        for d in drafts {
            let run = runs.get(&d.run_id);
            if d.shadow || run.is_some_and(|r| r.is_eval() || r.context.rerun_of.is_some() || r.context.history_before.is_some()) {
                out.push(Step::Skip);
                continue;
            }
            // Only the owner's own decisions on drafts that waited for them.
            if d.policy == Policy::Auto {
                out.push(Step::Skip);
                continue;
            }
            let mine = signals.get(&d.id).cloned().unwrap_or_default();
            let has = |k: SignalKind| mine.iter().find(|(s, _)| *s == k).map(|(_, at)| *at);
            let from_flagged = run.is_some_and(|r| suspect.contains(&r.id) || r.case_id.as_ref().is_some_and(|c| flagged.contains(c)));
            out.push(match d.status {
                DraftStatus::Rejected if has(SignalKind::DraftRejected).is_some() => Step::Break("you rejected a draft".into()),
                DraftStatus::Sent | DraftStatus::Drafted if from_flagged => {
                    Step::Break("a draft came from a run that tripped, or from a flagged case".into())
                }
                DraftStatus::Sent | DraftStatus::Drafted if undone.contains(&d.id) => Step::Break("you undid a draft in its window".into()),
                DraftStatus::Sent | DraftStatus::Drafted if has(SignalKind::DraftEdited).is_some() => {
                    Step::Break("you edited a draft".into())
                }
                DraftStatus::Sent | DraftStatus::Drafted if !d.changed.is_empty() => Step::Break("the outbox changed a sent text".into()),
                DraftStatus::Sent | DraftStatus::Drafted => match has(SignalKind::DraftAsWritten) {
                    Some(at) => Step::Clean(Box::new(core::Row {
                        draft_id: d.id.clone(),
                        run_id: d.run_id.clone(),
                        created_at: d.created_at,
                        decided_at: at,
                        print: run.and_then(|r| r.context.print.clone()),
                        target: d.target.clone(),
                        subject: d.subject.clone(),
                        body: d.body.clone(),
                        recipients: recipients(&d),
                    })),
                    None => Step::Skip,
                },
                _ => Step::Skip,
            });
        }
        Ok(out)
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
            Alert::new(AlertKind::Learning).of(automation_id).at(format!("inbox/{}", s.id)),
            &format!("Let {name} drafts from {} send on their own?", self.automation_name(automation_id)),
            &format!("You approved the last {} unchanged, over {} days.", offer.count, offer.days),
        );
        self.inner.bus.publish("suggestion", Some(&s.id));
        Ok(Some(s))
    }

    /// Look at every action of every automation, and offer where the record is long enough.
    pub async fn check_autopilots(&self) -> usize {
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
            !spec.outside(&t).is_empty()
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
            rules: spec.contract.describe(),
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

    /// What the runner does with an `auto` draft: an action without an
    /// autopilot goes as it always did; one with it goes only inside its
    /// contract and while what produces the drafts is what the record was made
    /// under (otherwise Hangar switches it back), and after its undo window.
    pub(crate) async fn autopilot_gate(&self, reg: &Registry, d: &Draft) -> Gate {
        let Some(spec) = reg.automations.get(&d.automation_id).and_then(|a| a.spec.autopilot.get(&d.action)) else { return Gate::Plain };
        let broken = spec.outside(&DraftText {
            automation: &d.automation_id,
            target: d.target.as_deref(),
            subject: d.subject.as_deref(),
            body: &d.body,
            recipients: &recipients(d),
        });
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
                if recorded.is_none() || now.is_none() || recorded != now {
                    let why = "the model, a skill or a guideline changed since the record it was earned on".to_string();
                    self.revert_autopilot(&d.automation_id, &d.action, "changed", &d.id, &why).await;
                    return Gate::Waits(format!("Waiting for you: autopilot was switched back, since {why}."));
                }
            }
            Err(_) => return Gate::Waits("Waiting for you: Hangar could not check the autopilot's record.".into()),
        }
        Gate::Earned(spec.undo_secs)
    }

    /// Switch an autopilot back to `approve`: one atomic edit of the
    /// automation's file (the policy and the entry, nothing else), the
    /// suggestion marked undone with why, an audit entry, a friction event and
    /// a notification. `how`: `rejected`, `undone` or `changed`. Idempotent:
    /// a second call finds nothing to switch.
    pub(crate) async fn revert_autopilot(&self, automation_id: &str, action: &str, how: &'static str, draft_id: &str, why: &str) {
        let reg = self.registry();
        let on = reg.automations.get(automation_id).is_some_and(|a| a.spec.autopilot.contains_key(action));
        if !on {
            return;
        }
        let path = match self.automation_file_of(automation_id) {
            Ok(p) => p,
            Err(_) => return,
        };
        let rel = self.layout().relative(&path);
        let act = action.to_string();
        let edited = self.edit_definition(&path, |t| rewrite(&act, t, "", "approve", &rel), "switching the autopilot back").await;
        match edited {
            Ok(_) => {}
            // Already switched, by another decision or by hand.
            Err(EngineError::Conflict(_)) => return,
            Err(e) => {
                tracing::error!("could not switch {automation_id}'s autopilot for {action} back: {e}");
                self.audit(
                    "hangar",
                    "autopilot.revert_failed",
                    format!("automation:{automation_id}"),
                    json!({ "action": action, "draft": draft_id, "error": e.to_string() }),
                )
                .await;
                self.alert(
                    Alert::new(AlertKind::System).of(automation_id).at(format!("automations/{automation_id}")),
                    "An autopilot could not be switched back",
                    &format!("{why}. Hangar could not write {rel}: {e}. Set the action to `approve` there by hand."),
                );
                return;
            }
        }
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
            Alert::new(AlertKind::Learning).of(automation_id).at(format!("automations/{automation_id}")),
            &format!("Autopilot switched back to approval: {action}"),
            &format!("{why}. {action} drafts from {} wait for you again.", self.automation_name(automation_id)),
        );
        self.inner.bus.publish("automation", Some(automation_id));
        self.inner.bus.publish("draft", Some(draft_id));
    }

    /// Switch back when the owner undid or rejected a draft the autopilot sent
    /// (or would have): `how` is `undone` or `rejected`.
    pub(crate) async fn autopilot_doubt(&self, d: &Draft, how: &'static str) {
        if d.policy != Policy::Auto {
            return;
        }
        let what = if how == "undone" { "you undid an automatic send" } else { "you rejected an automatic draft" };
        self.revert_autopilot(&d.automation_id, &d.action, how, &d.id, what).await;
    }

    /// A draft of an autopilot starts its undo window instead of going at once.
    pub(crate) async fn begin_auto_window(&self, d: Draft, secs: u64) {
        let at = d.send_at.unwrap_or_else(|| Utc::now() + Duration::seconds(secs as i64));
        let mut d = d;
        d.send_at = Some(at);
        d.status = DraftStatus::Sending;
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
            Alert::new(AlertKind::Delivery).of(&d.automation_id).at(format!("inbox/{}", d.id)),
            &format!(
                "Autopilot sends in {}: {}",
                AutopilotSpec { undo_secs: secs, contract: Default::default() }.window_words(),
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
                let since = applied.iter().filter(|s| s.automation_id == *id && s.facet == facet).filter_map(|s| s.decided_at).max();
                out.push(OnNote {
                    automation: id.clone(),
                    action: action.clone(),
                    since,
                    undo_secs: spec.undo_secs,
                    window: spec.window_words(),
                    rules: spec.contract.describe(),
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
        AutopilotSpec { undo_secs: 600, contract: Default::default() }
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
