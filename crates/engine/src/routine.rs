//! Routines become schedules (#77): an automation the owner starts by hand at
//! about the same time on most days is offered its schedule.
//!
//! What keeps it safe (see `docs/definitions.md`, "Settings Hangar suggests"):
//! - no model is involved: the evidence is run records, read by
//!   `hangar_core::routine::judge`;
//! - only the owner's own starts count: real runs of the manual trigger that
//!   Hangar audited as the owner's (`Store::manual_starts`), started with the
//!   inputs and the AI tool a scheduled run would have. Re-runs, retries,
//!   evals, twins, tries, event, follow-up, scheduled and automatic runs are
//!   never counted;
//! - a schedule starts runs without the owner, so it is a widening: nothing is
//!   written without the owner's click, the change is checked against the
//!   parsed files (only `trigger:` may differ, and it must be the schedule
//!   shown) and goes through the same atomic edit-reload-undo path as every
//!   other definition change, with an audit entry and an exact Undo;
//! - left out: event automations, automations that already have a schedule,
//!   held or paused ones, and ones a scheduled run could not start (an input
//!   that is required and has no default).

use chrono::{Duration, Local};
use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use hangar_core::analyse::TRIGGER_ROUTINE;
use hangar_core::layout;
use hangar_core::model::{Run, new_id};
use hangar_core::routine::{self as core, Start};
use hangar_core::spec::automation::{AutomationSpec, TriggerSpec};
use hangar_core::tag_edit::{set_top_entry, top_entry};
use hangar_core::tune::{Suggestion, SuggestionStatus};
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// `trigger:` goes after these, as `executor:` does.
const AFTER: &[&str] = &["tags", "description", "name"];

/// The file's `trigger:` entry as written (empty when the file has none).
fn entry_in(text: &str) -> String {
    top_entry(text, "trigger").unwrap_or_default()
}

/// The `trigger:` entry of a file, `from` → `to`, refused unless the file holds `from` as written. Forwards (`to` is
/// the schedule Hangar writes) the file must be on the manual trigger; backwards (Undo) `from` is the schedule line
/// Hangar wrote and `to` what was there, put back exactly, or removed when there was none.
pub(crate) fn rewrite(text: &str, from: &str, to: &str, rel: &str) -> Result<String> {
    let now = entry_in(text);
    if now != from {
        return Err(EngineError::Conflict(format!("the trigger in {rel} is not as it was shown, so nothing was changed")));
    }
    let forwards = core::cron_of_entry(to).is_some();
    if forwards {
        if !matches!(hangar_core::yaml::from_str::<AutomationSpec>(text).map(|s| s.trigger), Ok(TriggerSpec::Manual)) {
            return Err(EngineError::Conflict(format!("{rel} is no longer started by hand, so nothing was changed")));
        }
    } else if core::cron_of_entry(from).is_none() {
        return Err(EngineError::Invalid("Hangar writes only a schedule, or puts the old trigger back".into()));
    }
    Ok(set_top_entry(text, "trigger", (!to.is_empty()).then_some(to), AFTER))
}

/// The schedule line a file holds, if it is the one Hangar writes.
pub(crate) fn value_in(text: &str) -> Option<String> {
    let e = entry_in(text);
    core::cron_of_entry(&e).is_some().then_some(e)
}

/// A value in words: the schedule, or how the automation is started now.
pub(crate) fn words(value: &str) -> String {
    match core::cron_of_entry(value) {
        Some(cron) => core::words(cron),
        None => "started by hand".into(),
    }
}

/// What a schedule widens, as words, checked from the parsed files: `edited` must differ from `original` in
/// its trigger only, and that difference is the one widening Hangar shows (never silent, never another).
pub(crate) fn widening_check(original: &str, edited: &str, rel: &str) -> Result<Vec<String>> {
    let parse = |t: &str| hangar_core::yaml::from_str::<AutomationSpec>(t).map_err(|e| EngineError::Invalid(format!("{rel}: {e}")));
    let (old, new) = (parse(original)?, parse(edited)?);
    let mut same = old.clone();
    same.trigger = new.trigger.clone();
    if same != new {
        return Err(EngineError::Invalid(format!("the change would alter more than the trigger in {rel}, so nothing was changed")));
    }
    let wide = hangar_core::change::widening(&old, &new);
    if wide.iter().any(|w| w.kind != "setting" || w.ctx != "trigger") {
        return Err(EngineError::Invalid(format!("the change would widen more than the trigger in {rel}, so nothing was changed")));
    }
    Ok(wide.into_iter().map(|w| w.words).collect())
}

/// Whether a run is a plain start: no case, no re-run, note, focus, candidate rule, twin cut-off or automatic retry.
fn plain(r: &Run) -> bool {
    let c = &r.context;
    r.case_id.is_none()
        && r.event.is_none()
        && c.rerun_of.is_none()
        && c.note.is_none()
        && c.focus.is_empty()
        && c.candidate_rule.is_none()
        && c.history_before.is_none()
        && c.auto_retry.is_none()
}

impl<S: crate::Scope> Engine<S> {
    /// Offer a schedule to an automation the owner starts by hand at about the same time on most days.
    pub async fn suggest_routine(&self, automation_id: &str) -> Result<Option<Suggestion>> {
        if self.skipped(automation_id, TRIGGER_ROUTINE.id) {
            return Ok(None);
        }
        let reg = self.registry();
        let Some(a) = reg.automations.get(automation_id) else { return Ok(None) };
        if !matches!(a.spec.trigger, TriggerSpec::Manual) {
            return Ok(None);
        }
        let state = self.inner.store.trigger_state(automation_id).await?;
        if state.tripped_by.is_some() || state.paused {
            return Ok(None);
        }
        // What a scheduled run would be given: the inputs' defaults (none required without one), the declared tool.
        let Ok(defaults) = crate::runner::resolve_inputs(&a.spec.inputs, serde_json::Map::new()) else { return Ok(None) };
        let declared = reg.settings.complete(&reg.executor_of(&a.spec));
        let past = self.inner.store.suggestions(Some(automation_id), &[]).await?;
        let open = |s: &Suggestion| matches!(s.status, SuggestionStatus::Pending | SuggestionStatus::Applying);
        let refused = |s: &Suggestion| matches!(s.status, SuggestionStatus::Dismissed | SuggestionStatus::Undone);
        let now = self.now();
        let since = now - Duration::days(core::WINDOW_DAYS);
        let starts: Vec<Start> = self
            .inner
            .store
            .manual_starts(automation_id, since)
            .await?
            .into_iter()
            .filter(|r| {
                plain(r)
                    && r.inputs == serde_json::Value::Object(defaults.clone())
                    && r.agent == declared.agent()
                    && r.model.as_deref() == declared.model()
            })
            .map(|r| Start { run_id: r.id, at: r.created_at })
            .collect();
        let Some(routine) = core::judge(&starts, now, |t| t.with_timezone(&Local).naive_local()) else { return Ok(None) };
        let to = core::trigger_entry(&routine.cron);
        if past.iter().any(|s| s.facet == TRIGGER_ROUTINE.id && (open(s) || (refused(s) && s.to == to))) {
            return Ok(None);
        }
        // Only what Change can write, exactly as it will write it.
        let path = a.dir.join(layout::AUTOMATION_FILE);
        let rel = self.layout().relative(&path);
        let Ok(text) = crate::definitions::read_lf(&path, &rel) else { return Ok(None) };
        let from = entry_in(&text);
        let Ok(edited) = rewrite(&text, &from, &to, &rel) else { return Ok(None) };
        if widening_check(&text, &edited, &rel).is_err() {
            return Ok(None);
        }
        let costs: Vec<f64> = self
            .inner
            .store
            .run_yields(automation_id, since)
            .await?
            .iter()
            .filter(|y| y.run.status == hangar_core::enums::RunStatus::Succeeded)
            .filter_map(|y| y.run.cost_usd)
            .collect();
        let s = Suggestion {
            id: new_id(),
            automation_id: automation_id.to_string(),
            facet: TRIGGER_ROUTINE.id.into(),
            from,
            to,
            runs: u32::try_from(routine.runs.len()).unwrap_or(u32::MAX),
            evidence: routine.runs.clone(),
            days: routine.days,
            // What the schedule would cost a month, from the recent runs; not what the starts cost.
            cost_usd: core::monthly_cost(&costs, routine.weekdays),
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
            json!({ "automation": automation_id, "facet": s.facet, "to": s.to, "runs": s.runs, "days": s.days }),
        )
        .await;
        self.friction_suggestion(hangar_core::friction::Kind::SuggestionOffered, &s.facet);
        let cost = s.cost_usd.map_or(String::new(), |c| format!(" It would cost about ${c:.2} a month."));
        self.alert(
            Alert::new(AlertKind::Learning, Rules::learning_suggestion(&s.id)).of(automation_id).at(format!("inbox/{}", s.id)),
            &format!("Run {} on a schedule?", a.spec.name),
            &format!(
                "You started it by hand on {} of the last 3 weeks, at about the same time. Hangar suggests {}.{cost}",
                s.days,
                words(&s.to)
            ),
        );
        self.inner.bus.publish("suggestion", Some(&s.id));
        Ok(Some(s))
    }

    /// What the card shows beyond the suggestion: runs and cost a month, the cap, and a run it usually follows.
    pub(crate) async fn routine_facts(&self, s: &Suggestion) -> Option<core::Facts> {
        let cron = core::cron_of_entry(&s.to)?;
        let weekdays = cron.ends_with("1-5");
        let reg = self.registry();
        let mut before = Vec::new();
        for id in &s.evidence {
            let Ok(run) = self.inner.store.get_run(id).await else { continue };
            let from = run.created_at - Duration::minutes(core::CHAIN_MINUTES);
            before.push(self.inner.store.finished_between(&s.automation_id, from, run.created_at).await.unwrap_or_default());
        }
        let after = core::chained(&before, before.len()).and_then(|(id, starts)| {
            let name = reg.automations.get(&id)?.spec.name.clone();
            Some(core::After { automation_id: id, name, starts, of: before.len() })
        });
        Some(core::Facts {
            per_month: (core::runs_per_month(weekdays) * 10.0).round() / 10.0,
            cost_usd: s.cost_usd,
            cap_usd: self.monthly_cap(&s.automation_id),
            after,
        })
    }

    /// Why a pending routine no longer holds, if it does not.
    pub(crate) async fn routine_no_longer(&self, s: &Suggestion) -> Option<String> {
        let reg = self.registry();
        let Some(a) = reg.automations.get(&s.automation_id) else { return Some("the automation is gone".into()) };
        match &a.spec.trigger {
            TriggerSpec::Manual => {}
            TriggerSpec::Schedule { .. } => return Some("it runs on a schedule now".into()),
            TriggerSpec::Event { .. } => return Some("it starts on events now".into()),
        }
        // Fail closed: what cannot be checked again is no longer suggested.
        match self.inner.store.trigger_state(&s.automation_id).await {
            Ok(t) if t.tripped_by.is_some() => Some("it is held after a possible prompt injection".into()),
            Ok(t) if t.paused => Some("it is paused".into()),
            Ok(_) => None,
            Err(e) => Some(format!("it could not be checked again ({e})")),
        }
    }
}
