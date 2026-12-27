//! Settings tuned from Hangar's own records (#14 slice 5): a scheduled
//! automation that keeps finding nothing is suggested a slower schedule.
//!
//! What keeps it safe (see `docs/definitions.md`, "Settings Hangar suggests"):
//! - no model is involved: the evidence is run records (status, findings,
//!   items, drafts) and the next value comes from a fixed ladder
//!   (`hangar_core::tune::slower_cron`), which only ever runs it less often;
//! - eval runs, re-runs and runs with a note never count, and one failed,
//!   blocked or tripped run means no suggestion;
//! - nothing is written without the owner: Change shows the one-line diff,
//!   needs the file's hash from that preview, and rewrites only `cron` inside
//!   `trigger:` by the atomic edit-reload-undo path;
//! - statuses move by compare-and-set, and a dismissed or undone value is
//!   never suggested again.
//!
//! Slice 6 adds a second facet, `lifecycle.stale_after_days`: a case reminder
//! one week later, from the owner's own "Too early" clicks on three different
//! cases (`hangar_core::tune::judge_too_early`). Nothing an event, a run or an
//! outsider writes is evidence.

use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use chrono::{DateTime, Duration, Local, Utc};
use hangar_core::analyse::{EXECUTOR_MODEL, LIFECYCLE_STALE, TRIGGER_ROUTINE, TRIGGER_SCHEDULE};
use hangar_core::enums::RunStatus;
use hangar_core::layout;
use hangar_core::limits::Kind;
use hangar_core::model::new_id;
use hangar_core::spec::automation::{AutomationSpec, ExecutorSpec, LifecycleSpec, TriggerSpec};
use hangar_core::tag_edit::{line_diff, set_entry_key};
use hangar_core::tune::{self as core, Suggestion, SuggestionStatus, TooEarly};
use hangar_store::RunYield;
use serde::Serialize;
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// What a set of scheduled runs shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Evidence {
    /// The empty runs, newest first.
    pub runs: Vec<String>,
    pub days: u32,
    pub cost_usd: Option<f64>,
    /// When the oldest of them was created.
    pub oldest: DateTime<Utc>,
}

/// Judge an automation's scheduled runs (newest first): enough empty ones,
/// spread over enough days, and nothing that failed, was blocked or tripped.
/// Runs still going and runs the owner cancelled are left out; so are
/// re-runs and runs with a note (the owner started those). `day` maps a
/// time to the local day it fell on.
pub fn judge(yields: &[RunYield], tripped: &HashSet<String>, day: impl Fn(DateTime<Utc>) -> chrono::NaiveDate) -> Option<Evidence> {
    let mut counted = Vec::new();
    for y in yields.iter().filter(|y| y.run.context.rerun_of.is_none() && y.run.context.note.is_none()) {
        match y.run.status {
            RunStatus::Failed | RunStatus::Blocked => return None,
            RunStatus::Succeeded if tripped.contains(&y.run.id) => return None,
            RunStatus::Succeeded if !y.is_empty() => return None,
            RunStatus::Succeeded => counted.push(y),
            RunStatus::Queued | RunStatus::Running | RunStatus::Cancelled => {}
        }
    }
    let days: BTreeSet<_> = counted.iter().map(|y| day(y.run.created_at)).collect();
    if counted.len() < core::MIN_EMPTY_RUNS || days.len() < core::MIN_EMPTY_DAYS {
        return None;
    }
    let cost = counted.iter().try_fold(0.0, |sum, y| y.run.cost_usd.map(|c| sum + c));
    Some(Evidence {
        runs: counted.iter().map(|y| y.run.id.clone()).collect(),
        days: u32::try_from(days.len()).unwrap_or(u32::MAX),
        cost_usd: cost.map(|c| (c * 100.0).round() / 100.0),
        oldest: counted.iter().map(|y| y.run.created_at).min().unwrap_or_default(),
    })
}

/// How an applied change did since: scheduled runs, and how many found something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TuneMeasure {
    pub runs: usize,
    pub found: usize,
}

/// A suggestion as the Inbox and the Learning card show it.
#[derive(Debug, Clone, Serialize)]
pub struct SuggestionView {
    #[serde(flatten)]
    pub suggestion: Suggestion,
    /// The automation's name, and the file the change is in.
    pub name: String,
    pub file: String,
    /// The schedule before and after, in words.
    pub from_words: String,
    pub to_words: String,
    /// Runs a day on each schedule (over the next week).
    pub per_day: [f64; 2],
    /// Since it was applied (applied ones only).
    pub measure: Option<TuneMeasure>,
    /// For a model change (#14 slice 7), since it was applied.
    pub model_measure: Option<crate::modelcheck::ModelMeasure>,
    /// For a contract rule (#14 slice 10): its catches, support and measure.
    pub contract: Option<crate::contract_tune::ContractView>,
    /// For a connector level (#14 slice 11), since it was applied: runs, and
    /// runs refused a tool of a level it took away.
    pub grant_measure: Option<(usize, usize)>,
    /// For an autopilot (#44): the record, the contract and the window.
    pub autopilot: Option<crate::autopilot::AutopilotView>,
    /// For a delayed send, "send unless you stop it" (#75): the record, the contract and the delay.
    pub send_after: Option<crate::send_after::SendAfterView>,
    /// For a schedule offered for a routine (#77): runs and cost a month, the cap, and a run it usually follows.
    pub routine: Option<hangar_core::routine::Facts>,
    /// For the digest's time or a target's quiet hours (#76): the evidence in words.
    pub rhythm: Option<crate::rhythm::Facts>,
    /// For a rule that several automations repeat (#87): the rule, who says it and what sharing would write.
    pub share: Option<crate::share::Facts>,
    /// What deciding it asks, with Hangar's recommendation (#46); pending ones only.
    pub question: Option<hangar_core::question::Question>,
    /// The fingerprint of what this shows (#62): a decision on it sends it back.
    pub seen: String,
}

/// What Change would write (a dry run), and what it wrote.
#[derive(Debug, Clone, Serialize)]
pub struct TunePreview {
    pub file: String,
    /// The changed lines, as `-`/`+` lines.
    pub diff: String,
    /// The file's SHA-256 as previewed: Change needs it back.
    pub hash: String,
    pub suggestion: Suggestion,
    /// What the change widens, in words (a schedule starts runs without the owner): empty for a narrowing.
    pub widening: Vec<String>,
}

pub(crate) fn sha(text: &str) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// The cron a file's text holds, if it loads as an automation on a schedule.
fn cron_in(text: &str) -> Option<String> {
    match hangar_core::yaml::from_str::<AutomationSpec>(text).ok()?.trigger {
        TriggerSpec::Schedule { cron, .. } => Some(cron),
        _ => None,
    }
}

/// `cron` inside `trigger:` set to `to`, refused unless the file holds `from`.
fn rewrite(text: &str, from: &str, to: &str, rel: &str) -> Result<String> {
    match cron_in(text) {
        Some(c) if c == from => {}
        Some(c) => return Err(EngineError::Conflict(format!("{rel} has cron '{c}' now, not '{from}', so nothing was changed"))),
        None => return Err(EngineError::Conflict(format!("{rel} no longer has a schedule trigger, so nothing was changed"))),
    }
    let value = cron_value(text, to);
    set_entry_key(text, "trigger", "cron", &value).map_err(|e| EngineError::Invalid(format!("{rel}: {e}")))
}

/// `cron` as the file writes its value, so a change and its undo leave the
/// owner's quoting alone (#40 EDIT-F08): double quotes stay double, plain
/// stays plain when the new value can be in any YAML form (it starts with a
/// letter or digit and holds none of `,[]{}#:`, so `{ cron: 0 9,17 * * * }`
/// is never written), anything else is single-quoted.
fn cron_value(text: &str, to: &str) -> String {
    let plain_ok = to.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) && !to.contains([',', '[', ']', '{', '}', '#', ':']);
    match cron_key_value(text).and_then(|v| v.chars().next()) {
        Some('"') => format!("\"{to}\""),
        Some(c) if c != '\'' && plain_ok => to.to_string(),
        _ => format!("'{to}'"),
    }
}

/// What follows the `cron:` key itself (at the start of a line, or after `{`
/// or `,` in a flow mapping), never a `cron:` inside a comment or other text.
fn cron_key_value(text: &str) -> Option<&str> {
    text.lines().filter(|l| !l.trim_start().starts_with('#')).find_map(|l| {
        l.match_indices("cron:").find_map(|(i, _)| {
            let before = l[..i].trim_end();
            (before.is_empty() || before.ends_with(['{', ','])).then(|| l[i + "cron:".len()..].trim_start())
        })
    })
}

/// `stale_after_days` a file's text holds, if it loads as an automation with a case lifecycle.
fn stale_in(text: &str) -> Option<u32> {
    match hangar_core::yaml::from_str::<AutomationSpec>(text).ok()?.lifecycle {
        Some(LifecycleSpec::Case(l)) => l.stale_after_days,
        _ => None,
    }
}

/// `stale_after_days` inside `lifecycle:` set to `to`, refused unless the file holds `from`.
fn rewrite_stale(text: &str, from: &str, to: &str, rel: &str) -> Result<String> {
    match stale_in(text) {
        Some(d) if d.to_string() == from => {}
        Some(d) => return Err(EngineError::Conflict(format!("{rel} reminds after {d} days now, not {from}, so nothing was changed"))),
        None => return Err(EngineError::Conflict(format!("{rel} no longer has a case reminder, so nothing was changed"))),
    }
    set_entry_key(text, "lifecycle", "stale_after_days", to).map_err(|e| EngineError::Invalid(format!("{rel}: {e}")))
}

/// The Claude Code model a file's text names in `executor:`.
fn model_in(text: &str) -> Option<String> {
    match hangar_core::yaml::from_str::<AutomationSpec>(text).ok()?.executor {
        Some(ExecutorSpec::Claude { model, .. }) => model,
        _ => None,
    }
}

/// `model` inside `executor:` set to `to`, refused unless the file holds `from`.
fn rewrite_model(text: &str, from: &str, to: &str, rel: &str) -> Result<String> {
    match model_in(text) {
        Some(m) if m == from => {}
        Some(m) => return Err(EngineError::Conflict(format!("{rel} names model {m} now, not {from}, so nothing was changed"))),
        None => return Err(EngineError::Conflict(format!("{rel} no longer names a Claude Code model, so nothing was changed"))),
    }
    set_entry_key(text, "executor", "model", to).map_err(|e| EngineError::Invalid(format!("{rel}: {e}")))
}

/// A suggestion's facet rewritten in a file's text (`from` → `to`).
fn rewrite_facet(s: &Suggestion, text: &str, from: &str, to: &str, rel: &str) -> Result<String> {
    let facet = s.facet.as_str();
    if let Some(action) = crate::contract_tune::action_of(s) {
        crate::contract_tune::rewrite(action, facet, text, from, to, rel)
    } else if let Some(action) = crate::send_after::action_of(s) {
        crate::send_after::rewrite(action, text, from, to, rel)
    } else if let Some(action) = crate::autopilot::action_of(s) {
        crate::autopilot::rewrite(action, text, from, to, rel)
    } else if let Some(c) = crate::cap_tune::connector_of(s) {
        crate::cap_tune::rewrite(c, text, from, to, rel)
    } else if facet == LIFECYCLE_STALE.id {
        rewrite_stale(text, from, to, rel)
    } else if facet == EXECUTOR_MODEL.id {
        rewrite_model(text, from, to, rel)
    } else if let Some(kind) = Kind::of_facet(facet) {
        crate::limits::rewrite(kind, text, from, to, rel)
    } else if facet == TRIGGER_ROUTINE.id {
        crate::routine::rewrite(text, from, to, rel)
    } else if facet == TRIGGER_SCHEDULE.id {
        rewrite(text, from, to, rel)
    } else {
        Err(EngineError::Invalid(format!("Hangar does not change `{facet}`")))
    }
}

/// The facet's value a file's text holds.
fn value_in(s: &Suggestion, text: &str) -> Option<String> {
    if crate::rhythm::is_home(s) {
        return crate::rhythm::value_in(s, text);
    }
    let facet = s.facet.as_str();
    if let Some(action) = crate::contract_tune::action_of(s) {
        crate::contract_tune::value_in(action, facet, text, &s.to)
    } else if let Some(action) = crate::send_after::action_of(s) {
        crate::send_after::value_in(action, text)
    } else if let Some(action) = crate::autopilot::action_of(s) {
        crate::autopilot::value_in(action, text)
    } else if let Some(c) = crate::cap_tune::connector_of(s) {
        crate::cap_tune::value_in(c, text)
    } else if facet == LIFECYCLE_STALE.id {
        stale_in(text).map(|d| d.to_string())
    } else if facet == EXECUTOR_MODEL.id {
        model_in(text)
    } else if let Some(kind) = Kind::of_facet(facet) {
        crate::limits::value_in(kind, text)
    } else if facet == TRIGGER_ROUTINE.id {
        crate::routine::value_in(text)
    } else if facet == TRIGGER_SCHEDULE.id {
        cron_in(text)
    } else {
        None
    }
}

/// A value in words: a schedule, a reminder or a model.
fn words(facet: &str, value: &str) -> String {
    if facet.starts_with(crate::contract_tune::FACET) {
        crate::contract_tune::words(facet, value)
    } else if facet.starts_with(hangar_core::send_after::FACET) {
        crate::send_after::words(value)
    } else if facet.starts_with(hangar_core::autopilot::FACET) {
        crate::autopilot::words(value)
    } else if let Some(c) = facet.strip_prefix(crate::cap_tune::FACET) {
        format!("{c}: {value}")
    } else if facet == LIFECYCLE_STALE.id {
        format!("after {value} days")
    } else if facet == EXECUTOR_MODEL.id {
        value.to_string()
    } else if let Some(kind) = Kind::of_facet(facet) {
        crate::limits::words(kind, value)
    } else if facet == TRIGGER_ROUTINE.id {
        crate::routine::words(value)
    } else if facet == TRIGGER_SCHEDULE.id {
        core::describe_cron(value)
    } else {
        value.to_string()
    }
}

/// Runs a day on a cron over the next week, in local time.
fn per_day(cron: &str, now: DateTime<Utc>) -> f64 {
    let Ok(s) = hangar_core::spec::parse_cron(cron) else { return 0.0 };
    let end = now + Duration::days(7);
    let n = s.after(&now.with_timezone(&Local)).take_while(|t| t.with_timezone(&Utc) <= end).take(7 * 24 * 60).count();
    (n as f64 / 7.0 * 10.0).round() / 10.0
}

impl<S: crate::Scope> Engine<S> {
    /// The file a suggestion changes: `actions.yaml` for a contract rule.
    fn suggestion_file(&self, s: &Suggestion) -> Result<PathBuf> {
        if crate::rhythm::is_home(s) {
            return Ok(self.alerts_path());
        }
        if crate::contract_tune::action_of(s).is_some() { Ok(self.layout().actions()) } else { self.automation_file(&s.automation_id) }
    }

    fn automation_file(&self, automation_id: &str) -> Result<PathBuf> {
        let reg = self.registry();
        let a = reg.automations.get(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        Ok(a.dir.join(layout::AUTOMATION_FILE))
    }
}

impl Engine {
    /// Look at every scheduled automation, and suggest where it is due.
    pub async fn check_suggestions(&self) -> usize {
        let ids: Vec<String> = self.registry().automations.keys().cloned().collect();
        let mut made = 0;
        for id in ids {
            match self.suggest_schedule(&id).await {
                Ok(Some(_)) => made += 1,
                Ok(None) => {}
                Err(e) => tracing::warn!("could not judge {id}'s schedule: {e}"),
            }
            match self.suggest_routine(&id).await {
                Ok(Some(_)) => made += 1,
                Ok(None) => {}
                Err(e) => tracing::warn!("could not judge {id}'s routine: {e}"),
            }
            match self.suggest_reminder(&id).await {
                Ok(Some(_)) => made += 1,
                Ok(None) => {}
                Err(e) => tracing::warn!("could not judge {id}'s reminders: {e}"),
            }
            match self.suggest_grants(&id).await {
                Ok(s) => made += s.len(),
                Err(e) => tracing::warn!("could not judge {id}'s grants: {e}"),
            }
            self.check_limits(&id).await;
        }
        made + self.check_contracts().await
            + self.check_autopilots().await
            + self.check_send_afters().await
            + self.check_rhythm().await
            + self.check_merges().await
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Suggest a slower schedule for one automation when its runs show it.
    pub async fn suggest_schedule(&self, automation_id: &str) -> Result<Option<Suggestion>> {
        if self.skipped(automation_id, TRIGGER_SCHEDULE.id) {
            return Ok(None);
        }
        let reg = self.registry();
        let Some(a) = reg.automations.get(automation_id) else { return Ok(None) };
        let TriggerSpec::Schedule { cron, .. } = &a.spec.trigger else { return Ok(None) };
        let Some(to) = core::slower_cron(cron) else { return Ok(None) };
        if self.inner.store.trigger_state(automation_id).await?.tripped_by.is_some() {
            return Ok(None);
        }
        let past = self.inner.store.suggestions(Some(automation_id), &[]).await?;
        let refused = |s: &Suggestion| matches!(s.status, SuggestionStatus::Dismissed | SuggestionStatus::Undone) && s.to == to;
        let open = |s: &Suggestion| matches!(s.status, SuggestionStatus::Pending | SuggestionStatus::Applying);
        if past.iter().any(|s| s.facet == TRIGGER_SCHEDULE.id && (open(s) || refused(s))) {
            return Ok(None);
        }
        let now = self.now();
        let since = now - Duration::days(core::WINDOW_DAYS);
        let yields = self.inner.store.scheduled_yields(automation_id, since).await?;
        let tripped = self.inner.store.tripped_since(since).await?;
        let Some(ev) = judge(&yields, &tripped, |t| t.with_timezone(&Local).date_naive()) else { return Ok(None) };
        // Only an automation that does find things: a digest's output is its summary.
        if !self.inner.store.found_between(automation_id, now - Duration::days(core::FOUND_DAYS), ev.oldest).await? {
            return Ok(None);
        }
        // Only what Change can write.
        let path = a.dir.join(layout::AUTOMATION_FILE);
        let rel = self.layout().relative(&path);
        if crate::definitions::read_lf(&path, &rel).and_then(|t| rewrite(&t, cron, &to, &rel)).is_err() {
            return Ok(None);
        }
        let s = Suggestion {
            id: new_id(),
            automation_id: automation_id.to_string(),
            facet: TRIGGER_SCHEDULE.id.into(),
            from: cron.clone(),
            to: to.clone(),
            runs: u32::try_from(ev.runs.len()).unwrap_or(u32::MAX),
            evidence: ev.runs.iter().take(core::MAX_EVIDENCE).cloned().collect(),
            days: ev.days,
            cost_usd: ev.cost_usd,
            status: SuggestionStatus::Pending,
            reason: None,
            created_at: now,
            decided_at: None,
        };
        if !self.inner.store.add_suggestion(s.clone()).await? {
            return Ok(None);
        }
        self.audit(
            "hangar",
            "suggestion.made",
            format!("suggestion:{}", s.id),
            json!({ "automation": automation_id, "facet": s.facet, "from": s.from, "to": s.to, "runs": ev.runs.len(), "days": ev.days }),
        )
        .await;
        self.friction_suggestion(hangar_core::friction::Kind::SuggestionOffered, &s.facet);
        self.alert(
            Alert::new(AlertKind::Learning, Rules::learning_suggestion(&s.id)).of(automation_id).at(format!("inbox/{}", s.id)),
            &format!("Run {} less often?", a.spec.name),
            &format!(
                "Its last {} scheduled runs, on {} days, found nothing. Hangar suggests {} instead of {}.",
                ev.runs.len(),
                ev.days,
                core::describe_cron(&to),
                core::describe_cron(cron)
            ),
        );
        self.inner.bus.publish("suggestion", Some(&s.id));
        Ok(Some(s))
    }

    /// The owner says a case reminder came too early (#14 slice 6): the item
    /// is dropped and the click recorded, in one transaction, and a later
    /// reminder is suggested once three different cases say so.
    pub async fn reminder_too_early(&self, item_id: &str) -> Result<Option<Suggestion>> {
        let item = self.inner.store.get_item(item_id).await?;
        let is_reminder = item.tags.iter().any(|t| t == crate::runner::ENGINE_TAG) && item.title.starts_with(crate::cases::STALE_PREFIX);
        let (Some(case_id), Some(automation_id), true) = (item.case_id.clone(), item.automation_id.clone(), is_reminder) else {
            return Err(EngineError::Invalid("only a case reminder can be too early".into()));
        };
        let reg = self.registry();
        let current = reg.automations.get(&automation_id).and_then(|a| match &a.spec.lifecycle {
            Some(LifecycleSpec::Case(l)) => l.stale_after_days,
            _ => None,
        });
        let Some(after_days) = crate::cases::reminder_limit(&item.detail).or(current) else {
            return Err(EngineError::Invalid("its automation no longer reminds about cases".into()));
        };
        let row = TooEarly {
            item_id: item_id.to_string(),
            case_id: case_id.clone(),
            automation_id: automation_id.clone(),
            after_days,
            at: self.now(),
        };
        let reason = format!("{} reminded after {after_days} days", crate::cases::TOO_EARLY_REASON);
        if !self.inner.store.record_too_early(row, reason).await? {
            return Err(EngineError::Conflict("this reminder is already resolved".into()));
        }
        self.audit(
            "me",
            "reminder.too_early",
            format!("item:{item_id}"),
            json!({ "case": case_id, "automation": automation_id, "after_days": after_days }),
        )
        .await;
        self.inner.bus.publish("item", Some(item_id));
        // The click is recorded: judging it must not make it look failed.
        match self.suggest_reminder(&automation_id).await {
            Ok(s) => Ok(s),
            Err(e) => {
                tracing::warn!("could not judge {automation_id}'s reminders: {e}");
                Ok(None)
            }
        }
    }

    /// How many different cases the owner said "Too early" on, at the value now in the file.
    pub async fn too_early_count(&self, automation_id: &str) -> Result<usize> {
        let reg = self.registry();
        let Some(Some(LifecycleSpec::Case(l))) = reg.automations.get(automation_id).map(|a| &a.spec.lifecycle) else { return Ok(0) };
        let Some(days) = l.stale_after_days else { return Ok(0) };
        let rows = self.inner.store.too_early(automation_id, self.now() - Duration::days(core::TOO_EARLY_WINDOW_DAYS)).await?;
        let cases: HashSet<&str> = rows.iter().filter(|r| r.after_days == days).map(|r| r.case_id.as_str()).collect();
        Ok(cases.len())
    }

    /// Cases of an automation that a tripwire flagged.
    pub(crate) async fn flagged_cases(&self, automation_id: &str) -> Result<HashSet<String>> {
        Ok(self.inner.store.flagged_case_ids(Some(automation_id)).await?)
    }

    /// Suggest a later case reminder when the owner's own clicks show it.
    pub async fn suggest_reminder(&self, automation_id: &str) -> Result<Option<Suggestion>> {
        if self.skipped(automation_id, LIFECYCLE_STALE.id) {
            return Ok(None);
        }
        let reg = self.registry();
        let Some(a) = reg.automations.get(automation_id) else { return Ok(None) };
        let Some(LifecycleSpec::Case(l)) = &a.spec.lifecycle else { return Ok(None) };
        let Some(days) = l.stale_after_days else { return Ok(None) };
        let Some(to) = core::later_reminder(days) else { return Ok(None) };
        let (from, to) = (days.to_string(), to.to_string());
        if self.inner.store.trigger_state(automation_id).await?.tripped_by.is_some() {
            return Ok(None);
        }
        let past = self.inner.store.suggestions(Some(automation_id), &[]).await?;
        let refused = |s: &Suggestion| matches!(s.status, SuggestionStatus::Dismissed | SuggestionStatus::Undone) && s.to == to;
        let open = |s: &Suggestion| matches!(s.status, SuggestionStatus::Pending | SuggestionStatus::Applying);
        if past.iter().any(|s| s.facet == LIFECYCLE_STALE.id && (open(s) || refused(s))) {
            return Ok(None);
        }
        let now = self.now();
        let since = now - Duration::days(core::TOO_EARLY_WINDOW_DAYS);
        let rows = self.inner.store.too_early(automation_id, since).await?;
        let flagged = self.flagged_cases(automation_id).await?;
        let Some(cases) = core::judge_too_early(&rows, days, since, &flagged) else { return Ok(None) };
        // Only what Change can write.
        let path = a.dir.join(layout::AUTOMATION_FILE);
        let rel = self.layout().relative(&path);
        if crate::definitions::read_lf(&path, &rel).and_then(|t| rewrite_stale(&t, &from, &to, &rel)).is_err() {
            return Ok(None);
        }
        let clicks = rows.iter().filter(|r| r.after_days == days).count();
        let s = Suggestion {
            id: new_id(),
            automation_id: automation_id.to_string(),
            facet: LIFECYCLE_STALE.id.into(),
            from: from.clone(),
            to: to.clone(),
            runs: u32::try_from(clicks).unwrap_or(u32::MAX),
            evidence: cases.iter().take(core::MAX_EVIDENCE).cloned().collect(),
            days: u32::try_from(cases.len()).unwrap_or(u32::MAX),
            cost_usd: None,
            status: SuggestionStatus::Pending,
            reason: None,
            created_at: now,
            decided_at: None,
        };
        if !self.inner.store.add_suggestion(s.clone()).await? {
            return Ok(None);
        }
        self.audit(
            "hangar",
            "suggestion.made",
            format!("suggestion:{}", s.id),
            json!({ "automation": automation_id, "facet": s.facet, "from": from, "to": to, "cases": cases.len() }),
        )
        .await;
        self.friction_suggestion(hangar_core::friction::Kind::SuggestionOffered, &s.facet);
        self.alert(
            Alert::new(AlertKind::Learning, Rules::learning_suggestion(&s.id)).of(automation_id).at(format!("inbox/{}", s.id)),
            &format!("Remind later about {} cases?", a.spec.name),
            &format!("You said its reminder came too early on {} cases. Hangar suggests after {to} days instead of {from}.", cases.len()),
        );
        self.inner.bus.publish("suggestion", Some(&s.id));
        Ok(Some(s))
    }

    /// Suggestions, newest first, with what each shows. Pending ones are
    /// checked again first: one whose file or evidence changed goes stale.
    pub async fn suggestions(&self, automation_id: Option<&str>, statuses: &[SuggestionStatus]) -> Result<Vec<SuggestionView>> {
        for s in self.inner.store.suggestions(automation_id, &[SuggestionStatus::Pending]).await? {
            if let Some(why) = self.no_longer(&s).await
                && self
                    .inner
                    .store
                    .transition_suggestion(&s.id, SuggestionStatus::Pending, SuggestionStatus::Stale, Some(why.clone()))
                    .await?
            {
                self.audit("hangar", "suggestion.stale", format!("suggestion:{}", s.id), json!({ "why": why })).await;
                self.inner.bus.publish("suggestion", Some(&s.id));
            }
        }
        let mut out = Vec::new();
        for s in self.inner.store.suggestions(automation_id, statuses).await? {
            out.push(self.view(s).await?);
        }
        Ok(out)
    }

    pub async fn suggestion(&self, id: &str) -> Result<SuggestionView> {
        let s = self.inner.store.get_suggestion(id).await?;
        if s.status == SuggestionStatus::Pending {
            self.suggestions(Some(&s.automation_id), &[]).await?;
        }
        self.view(self.inner.store.get_suggestion(id).await?).await
    }

    pub(crate) async fn view(&self, s: Suggestion) -> Result<SuggestionView> {
        let mut v = self.view_without_question(s).await?;
        v.question = self.suggestion_question(&v).await;
        v.seen = hangar_core::seen::suggestion(
            &v.suggestion,
            &hangar_core::seen::SuggestionFacts {
                name: &v.name,
                file: &v.file,
                from_words: &v.from_words,
                to_words: &v.to_words,
                question: v.question.as_ref(),
            },
        );
        Ok(v)
    }

    async fn view_without_question(&self, s: Suggestion) -> Result<SuggestionView> {
        if crate::rhythm::is_home(&s) {
            return Ok(self.rhythm_card(s));
        }
        if crate::share::is_home(&s) {
            return Ok(self.share_card(s).await);
        }
        if let Some(action) = crate::contract_tune::action_of(&s) {
            let contract = self.contract_view(&s).await;
            return Ok(SuggestionView {
                name: contract.as_ref().map_or_else(|| action.to_string(), |c| c.action_name.clone()),
                file: self.layout().relative(&self.layout().actions()),
                from_words: words(&s.facet, &s.from),
                to_words: words(&s.facet, &s.to),
                per_day: [0.0, 0.0],
                measure: None,
                model_measure: None,
                grant_measure: None,
                contract,
                autopilot: None,
                send_after: None,
                routine: None,
                rhythm: None,
                share: None,
                question: None,
                seen: String::new(),
                suggestion: s,
            });
        }
        if crate::send_after::action_of(&s).is_some() {
            let send_after = self.send_after_view(&s).await;
            let reg = self.registry();
            let a = reg.automations.get(&s.automation_id);
            return Ok(SuggestionView {
                name: a.map_or_else(|| s.automation_id.clone(), |a| a.spec.name.clone()),
                file: a.map(|a| self.layout().relative(&a.dir.join(layout::AUTOMATION_FILE))).unwrap_or_default(),
                from_words: words(&s.facet, &s.from),
                to_words: words(&s.facet, &s.to),
                per_day: [0.0, 0.0],
                measure: None,
                model_measure: None,
                grant_measure: None,
                contract: None,
                autopilot: None,
                send_after,
                routine: None,
                rhythm: None,
                share: None,
                question: None,
                seen: String::new(),
                suggestion: s,
            });
        }
        if crate::autopilot::action_of(&s).is_some() {
            let autopilot = self.autopilot_view(&s).await;
            let reg = self.registry();
            let a = reg.automations.get(&s.automation_id);
            return Ok(SuggestionView {
                name: a.map_or_else(|| s.automation_id.clone(), |a| a.spec.name.clone()),
                file: a.map(|a| self.layout().relative(&a.dir.join(layout::AUTOMATION_FILE))).unwrap_or_default(),
                from_words: words(&s.facet, &s.from),
                to_words: words(&s.facet, &s.to),
                per_day: [0.0, 0.0],
                measure: None,
                model_measure: None,
                grant_measure: None,
                contract: None,
                autopilot,
                send_after: None,
                routine: None,
                rhythm: None,
                share: None,
                question: None,
                seen: String::new(),
                suggestion: s,
            });
        }
        let reg = self.registry();
        let a = reg.automations.get(&s.automation_id);
        let measure = match (s.status, s.decided_at) {
            (SuggestionStatus::Applied, Some(at)) if s.facet == TRIGGER_SCHEDULE.id => {
                let ys = self.inner.store.scheduled_yields(&s.automation_id, at).await?;
                let done: Vec<_> = ys.iter().filter(|y| y.run.status == RunStatus::Succeeded).collect();
                Some(TuneMeasure { runs: done.len(), found: done.iter().filter(|y| !y.is_empty()).count() })
            }
            _ => None,
        };
        let model_measure =
            if s.facet == EXECUTOR_MODEL.id && s.status == SuggestionStatus::Applied { self.model_measure(&s).await } else { None };
        Ok(SuggestionView {
            model_measure,
            name: a.map_or_else(|| s.automation_id.clone(), |a| a.spec.name.clone()),
            file: a.map(|a| self.layout().relative(&a.dir.join(layout::AUTOMATION_FILE))).unwrap_or_default(),
            from_words: words(&s.facet, &s.from),
            to_words: words(&s.facet, &s.to),
            per_day: if s.facet == TRIGGER_SCHEDULE.id { [per_day(&s.from, self.now()), per_day(&s.to, self.now())] } else { [0.0, 0.0] },
            measure,
            contract: None,
            autopilot: None,
            send_after: None,
            routine: if s.facet == TRIGGER_ROUTINE.id { self.routine_facts(&s).await } else { None },
            rhythm: None,
            share: None,
            question: None,
            seen: String::new(),
            grant_measure: if s.status == SuggestionStatus::Applied { self.grant_measure(&s).await } else { None },
            suggestion: s,
        })
    }

    /// Why a pending suggestion no longer holds, if it does not.
    pub(crate) async fn no_longer(&self, s: &Suggestion) -> Option<String> {
        if self.skipped(&s.automation_id, &s.facet) {
            return Some(crate::analyse::SKIPPED.into());
        }
        if crate::rhythm::is_home(s) {
            return self.rhythm_no_longer(s).await;
        }
        if crate::share::is_home(s) {
            return self.share_no_longer(s).await;
        }
        if s.facet == TRIGGER_ROUTINE.id {
            return self.routine_no_longer(s).await;
        }
        if crate::contract_tune::action_of(s).is_some() {
            return self.contract_no_longer(s).await;
        }
        if crate::send_after::action_of(s).is_some() {
            return self.send_after_no_longer(s).await;
        }
        if crate::autopilot::action_of(s).is_some() {
            return self.autopilot_no_longer(s).await;
        }
        if crate::cap_tune::connector_of(s).is_some() {
            return self.grant_no_longer(s).await;
        }
        if let Some(kind) = Kind::of_facet(&s.facet) {
            return self.limit_no_longer(s, kind).await;
        }
        let reg = self.registry();
        let Some(a) = reg.automations.get(&s.automation_id) else { return Some("the automation is gone".into()) };
        if s.facet == EXECUTOR_MODEL.id {
            let model = match &a.spec.executor {
                Some(ExecutorSpec::Claude { model, .. }) => model.clone(),
                _ => None,
            };
            if model.as_deref() != Some(s.from.as_str()) {
                return Some(format!("its model is {} now", model.unwrap_or_else(|| "not named".into())));
            }
            // Fail closed: what cannot be checked again is no longer suggested.
            match self.inner.store.trigger_state(&s.automation_id).await {
                Ok(t) if t.tripped_by.is_some() => return Some("it is held after a possible prompt injection".into()),
                Ok(_) => {}
                Err(e) => return Some(format!("it could not be checked again ({e})")),
            }
            let Some(set_id) = s.evidence.first() else { return Some("its check is no longer kept".into()) };
            // A trial beside its real runs (#14 slice 15): judged against its narrow print.
            if let Some(trial) = set_id.strip_prefix(hangar_core::trial::TRIAL_PREFIX) {
                return match (self.inner.store.get_trial(trial).await, self.trial_print(&s.automation_id).await) {
                    (Ok(t), Ok(now)) => (t.print != now).then(|| "the automation changed since the trial".into()),
                    _ => Some("its trial is no longer kept".into()),
                };
            }
            let (set, now) = match (self.inner.store.get_eval_set(set_id).await, self.model_print(&s.automation_id).await) {
                (Ok(set), Ok(now)) => (set, now),
                _ => return Some("its check is no longer kept".into()),
            };
            return (set.fingerprint != now).then(|| "the automation or its evals changed since the check".into());
        }
        if s.facet == LIFECYCLE_STALE.id {
            let days = match &a.spec.lifecycle {
                Some(LifecycleSpec::Case(l)) => l.stale_after_days,
                _ => None,
            };
            return match days {
                None => Some("it no longer reminds about cases".into()),
                Some(d) if d.to_string() != s.from => Some(format!("it reminds after {d} days now")),
                _ if self.inner.store.trigger_state(&s.automation_id).await.ok()?.tripped_by.is_some() => {
                    Some("it is held after a possible prompt injection".into())
                }
                _ => {
                    let flagged = self.flagged_cases(&s.automation_id).await.ok()?;
                    s.evidence.iter().any(|c| flagged.contains(c)).then(|| "a case it was based on was flagged".into())
                }
            };
        }
        if s.facet != TRIGGER_SCHEDULE.id {
            return Some(format!("Hangar no longer suggests `{}`", s.facet));
        }
        let TriggerSpec::Schedule { cron, .. } = &a.spec.trigger else { return Some("it no longer runs on a schedule".into()) };
        if *cron != s.from {
            return Some(format!("its schedule is '{cron}' now"));
        }
        let since = self.inner.store.scheduled_yields(&s.automation_id, s.created_at).await.ok()?;
        since.iter().find(|y| y.run.status == RunStatus::Succeeded && !y.is_empty()).map(|_| "a scheduled run found something since".into())
    }
}

impl Engine {
    /// Change the schedule as suggested. `dry_run`: only show the change and
    /// the file's hash; otherwise `hash` must be that hash (the file is what
    /// the owner saw), and the edit is atomic, reloaded and undone if the
    /// file would not load.
    pub async fn apply_suggestion(&self, id: &str, hash: Option<&str>, dry_run: bool) -> Result<TunePreview> {
        let s = self.suggestion(id).await?.suggestion;
        if s.status != SuggestionStatus::Pending {
            return Err(EngineError::Conflict(format!("this suggestion is {}", s.status)));
        }
        if crate::rhythm::is_home(&s) {
            return self.apply_rhythm(s, hash, dry_run).await;
        }
        if crate::share::is_home(&s) {
            return self.apply_share_suggestion(s, hash, dry_run).await;
        }
        let path = self.suggestion_file(&s)?;
        let rel = self.layout().relative(&path);
        let original = crate::definitions::read_lf(&path, &rel)?;
        let edited = rewrite_facet(&s, &original, &s.from, &s.to, &rel)?;
        // A schedule starts runs without the owner: checked from the parsed files, shown as what it widens.
        let widening = if s.facet == TRIGGER_ROUTINE.id { crate::routine::widening_check(&original, &edited, &rel)? } else { vec![] };
        let preview = |suggestion| TunePreview {
            file: rel.clone(),
            diff: line_diff(&original, &edited),
            hash: sha(&original),
            suggestion,
            widening: widening.clone(),
        };
        if dry_run {
            return Ok(preview(s));
        }
        if hash != Some(sha(&original).as_str()) {
            return Err(EngineError::Conflict(format!("{rel} changed since this was shown: look at the change again")));
        }
        // A soft limit stays below the hard one, checked again now (#25).
        if let Some(kind) = Kind::of_facet(&s.facet) {
            self.limit_apply_check(&s, kind)?;
        }
        if !self.inner.store.transition_suggestion(id, SuggestionStatus::Pending, SuggestionStatus::Applying, None).await? {
            return Err(EngineError::Conflict("this suggestion was just decided".into()));
        }
        let (from, to, facet) = (s.from.clone(), s.to.clone(), s.facet.clone());
        let what = if facet.starts_with(crate::contract_tune::FACET) {
            "this contract rule"
        } else if facet.starts_with(hangar_core::send_after::FACET) {
            "this delayed send"
        } else if facet.starts_with(hangar_core::autopilot::FACET) {
            "this autopilot"
        } else if facet.starts_with(crate::cap_tune::FACET) {
            "this connector level"
        } else if facet == LIFECYCLE_STALE.id {
            "this reminder"
        } else if facet == EXECUTOR_MODEL.id {
            "this model"
        } else if Kind::of_facet(&facet).is_some() {
            "this soft limit"
        } else {
            "this schedule"
        };
        let routine = facet == TRIGGER_ROUTINE.id;
        let written = self
            .edit_definition(
                &path,
                |t| {
                    let edited = rewrite_facet(&s, t, &from, &to, &rel)?;
                    if routine {
                        crate::routine::widening_check(t, &edited, &rel)?;
                    }
                    Ok(edited)
                },
                what,
            )
            .await;
        if let Err(e) = written {
            self.inner.store.transition_suggestion(id, SuggestionStatus::Applying, SuggestionStatus::Pending, Some(e.to_string())).await?;
            self.inner.bus.publish("suggestion", Some(id));
            return Err(e);
        }
        // The file is written: a failure to mark the row is not a failed change. Startup settles it from the file.
        if let Err(e) = self.inner.store.transition_suggestion(id, SuggestionStatus::Applying, SuggestionStatus::Applied, None).await {
            tracing::warn!("suggestion {id} was written, but could not be marked applied: {e}");
        }
        self.audit(
            "me",
            "definition.tuned",
            format!("suggestion:{id}"),
            json!({ "automation": s.automation_id, "facet": s.facet, "file": rel, "from": s.from, "to": s.to, "evidence": s.evidence }),
        )
        .await;
        if let Some(action) = crate::autopilot::action_of(&s) {
            // Accepted: no old stop stays in force.
            let _ = self.inner.store.clear_autopilot_stop(&s.automation_id, action).await;
        }
        self.friction_suggestion(hangar_core::friction::Kind::SuggestionAccepted, &s.facet);
        self.inner.bus.publish("suggestion", Some(id));
        Ok(preview(self.inner.store.get_suggestion(id).await?))
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Keep the setting as it is: this value is never suggested again.
    pub async fn dismiss_suggestion(&self, id: &str) -> Result<Suggestion> {
        if !self.inner.store.transition_suggestion(id, SuggestionStatus::Pending, SuggestionStatus::Dismissed, None).await? {
            let s = self.inner.store.get_suggestion(id).await?;
            return Err(EngineError::Conflict(format!("this suggestion is {}", s.status)));
        }
        let s = self.inner.store.get_suggestion(id).await?;
        self.audit("me", "suggestion.dismissed", format!("suggestion:{id}"), json!({ "automation": s.automation_id, "to": s.to })).await;
        self.friction_suggestion(hangar_core::friction::Kind::SuggestionRejected, &s.facet);
        self.inner.bus.publish("suggestion", Some(id));
        Ok(s)
    }
}

impl Engine {
    /// Put the old schedule back, if the file still holds the one Hangar wrote.
    pub async fn undo_suggestion(&self, id: &str) -> Result<Suggestion> {
        let s = self.inner.store.get_suggestion(id).await?;
        if s.status != SuggestionStatus::Applied {
            return Err(EngineError::Conflict(format!("only an applied change can be undone; this one is {}", s.status)));
        }
        if crate::rhythm::is_home(&s) {
            return self.undo_rhythm(s).await;
        }
        if crate::share::is_home(&s) {
            return self.undo_share_suggestion(s).await;
        }
        let path = self.suggestion_file(&s)?;
        let rel = self.layout().relative(&path);
        let what = if s.facet.starts_with(crate::contract_tune::FACET) {
            "the old contract"
        } else if s.facet.starts_with(hangar_core::send_after::FACET) || s.facet.starts_with(hangar_core::autopilot::FACET) {
            "the old policy"
        } else if s.facet.starts_with(crate::cap_tune::FACET) {
            "the old connector level"
        } else if s.facet == LIFECYCLE_STALE.id {
            "the old reminder"
        } else if s.facet == EXECUTOR_MODEL.id {
            "the old model"
        } else if Kind::of_facet(&s.facet).is_some() {
            "the old soft limit"
        } else if s.facet == TRIGGER_ROUTINE.id {
            "the old trigger"
        } else {
            "the old schedule"
        };
        self.edit_definition(&path, |t| rewrite_facet(&s, t, &s.to, &s.from, &rel), what).await?;
        if !self
            .inner
            .store
            .transition_suggestion(id, SuggestionStatus::Applied, SuggestionStatus::Undone, Some("Undone by you.".into()))
            .await?
        {
            return Err(EngineError::Conflict("this change was just undone".into()));
        }
        self.audit(
            "me",
            "definition.untuned",
            format!("suggestion:{id}"),
            json!({ "file": rel, "from": s.to, "to": s.from, "automation": s.automation_id, "facet": s.facet }),
        )
        .await;
        self.friction_suggestion(hangar_core::friction::Kind::SuggestionReverted, &s.facet);
        self.inner.bus.publish("suggestion", Some(id));
        self.inner.store.get_suggestion(id).await.map_err(Into::into)
    }
}

impl<S: crate::Scope> Engine<S> {
    /// At startup: a change a stop caught while being written is applied if
    /// the file holds the new schedule, otherwise it waits again.
    pub async fn settle_applying_suggestions(&self) -> usize {
        self.settle_applying_suggestions_older_than(crate::fixall::SETTLE_GRACE).await
    }

    /// [`Engine::settle_applying_suggestions`] for claims older than `grace`: a younger one may be another process's
    /// change in progress on the same home, which a start must not settle from under it.
    pub async fn settle_applying_suggestions_older_than(&self, grace: std::time::Duration) -> usize {
        let cutoff = self.now() - chrono::Duration::from_std(grace).unwrap_or_default();
        let mut applying = self.inner.store.suggestions(None, &[SuggestionStatus::Applying]).await.unwrap_or_default();
        applying.retain(|s| s.decided_at.is_none_or(|d| d <= cutoff));
        for s in applying.iter().filter(|s| !crate::share::is_home(s)) {
            let text = self.suggestion_file(s).ok().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
            let written = value_in(s, &hangar_core::endings::normalized(&text)).as_deref() == Some(s.to.as_str());
            let to = if written { SuggestionStatus::Applied } else { SuggestionStatus::Pending };
            let _ = self.inner.store.transition_suggestion(&s.id, SuggestionStatus::Applying, to, None).await;
            if written {
                self.audit(
                    "hangar",
                    "definition.tuned",
                    format!("suggestion:{}", s.id),
                    json!({
                        "from": s.from,
                        "to": s.to,
                        "after_stop": true,
                        "automation": s.automation_id,
                        "facet": s.facet,
                        "file": self.suggestion_file(s).ok().map(|p| self.layout().relative(&p)),
                    }),
                )
                .await;
            }
        }
        applying.len() + self.settle_rhythm_undone(cutoff).await + self.settle_share_suggestions(cutoff).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLOW: &str = "name: N\ntrigger: { type: schedule, cron: \"*/5 * * * *\" }  # often\nsteps: []\n";

    #[test]
    fn a_schedule_change_and_its_undo_keep_the_owners_quoting() {
        for original in [FLOW.to_string(), FLOW.replace("\"*/5 * * * *\"", "'*/5 * * * *'"), FLOW.replace("\"*/5 * * * *\"", "0 9 * * 1")] {
            let from = if original.contains("0 9 * * 1") { "0 9 * * 1" } else { "*/5 * * * *" };
            let slower = rewrite(&original, from, "0 */2 * * *", "a.yaml").expect("slower");
            assert!(slower.contains("0 */2 * * *") && !slower.contains(from), "{slower}");
            assert_eq!(rewrite(&slower, "0 */2 * * *", from, "a.yaml").expect("undone"), original, "byte for byte");
        }
        // Plain cannot hold a value that starts with `*`: it is quoted.
        let plain = "name: N\ntrigger: { type: schedule, cron: 0 9 * * 1 }\nsteps: []\n";
        assert!(rewrite(plain, "0 9 * * 1", "*/10 * * * *", "a.yaml").expect("quoted").contains("cron: '*/10 * * * *'"));
        assert!(matches!(rewrite(FLOW, "1 1 * * *", "2 2 * * *", "a.yaml"), Err(EngineError::Conflict(_))));
        // A comma would end a plain value in `{ … }`: quoted, and the file still loads with it.
        let twice = rewrite(plain, "0 9 * * 1", "0 9,17 * * *", "a.yaml").expect("quoted");
        assert_eq!(cron_in(&twice).as_deref(), Some("0 9,17 * * *"), "{twice}");
        // Only the trigger's own key says how the owner quotes, never a `cron:` in other text.
        let noted = format!("# cron: \"x\"\ndescription: 'runs on cron: mondays'\n{plain}");
        assert_eq!(cron_key_value(&noted), Some("0 9 * * 1 }"));
        assert!(rewrite(&noted, "0 9 * * 1", "0 10 * * 1", "a.yaml").expect("plain").contains("cron: 0 10 * * 1 }"));
    }
}
