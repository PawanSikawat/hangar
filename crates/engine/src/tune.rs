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

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use chrono::{DateTime, Duration, Local, Utc};
use hangar_core::analyse::TRIGGER_SCHEDULE;
use hangar_core::enums::RunStatus;
use hangar_core::layout;
use hangar_core::model::new_id;
use hangar_core::spec::automation::{AutomationSpec, TriggerSpec};
use hangar_core::tag_edit::{line_diff, set_entry_key};
use hangar_core::tune::{self as core, Suggestion, SuggestionStatus};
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
        oldest: counted.iter().map(|y| y.run.created_at).min().unwrap_or_else(Utc::now),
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
}

fn sha(text: &str) -> String {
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
    set_entry_key(text, "trigger", "cron", &format!("'{to}'")).map_err(|e| EngineError::Invalid(format!("{rel}: {e}")))
}

/// Runs a day on a cron over the next week, in local time.
fn per_day(cron: &str) -> f64 {
    let now = Utc::now();
    let Ok(s) = hangar_core::spec::parse_cron(cron) else { return 0.0 };
    let end = now + Duration::days(7);
    let n = s.after(&now.with_timezone(&Local)).take_while(|t| t.with_timezone(&Utc) <= end).take(7 * 24 * 60).count();
    (n as f64 / 7.0 * 10.0).round() / 10.0
}

impl Engine {
    fn automation_file(&self, automation_id: &str) -> Result<PathBuf> {
        let reg = self.registry();
        let a = reg.automations.get(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        Ok(a.dir.join(layout::AUTOMATION_FILE))
    }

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
        }
        made
    }

    /// Suggest a slower schedule for one automation when its runs show it.
    pub async fn suggest_schedule(&self, automation_id: &str) -> Result<Option<Suggestion>> {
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
        let now = Utc::now();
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
        if std::fs::read_to_string(&path).map_err(EngineError::from).and_then(|t| rewrite(&t, cron, &to, &rel)).is_err() {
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
        self.notify(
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

    /// Suggestions, newest first, with what each shows. Pending ones are
    /// checked again first: one whose file or evidence changed goes stale.
    pub async fn suggestions(&self, automation_id: Option<&str>, statuses: &[SuggestionStatus]) -> Result<Vec<SuggestionView>> {
        for s in self.inner.store.suggestions(automation_id, &[SuggestionStatus::Pending]).await? {
            if let Some(why) = self.no_longer(&s).await {
                if self
                    .inner
                    .store
                    .transition_suggestion(&s.id, SuggestionStatus::Pending, SuggestionStatus::Stale, Some(why.clone()))
                    .await?
                {
                    self.audit("hangar", "suggestion.stale", format!("suggestion:{}", s.id), json!({ "why": why })).await;
                    self.inner.bus.publish("suggestion", Some(&s.id));
                }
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

    async fn view(&self, s: Suggestion) -> Result<SuggestionView> {
        let reg = self.registry();
        let a = reg.automations.get(&s.automation_id);
        let measure = match (s.status, s.decided_at) {
            (SuggestionStatus::Applied, Some(at)) => {
                let ys = self.inner.store.scheduled_yields(&s.automation_id, at).await?;
                let done: Vec<_> = ys.iter().filter(|y| y.run.status == RunStatus::Succeeded).collect();
                Some(TuneMeasure { runs: done.len(), found: done.iter().filter(|y| !y.is_empty()).count() })
            }
            _ => None,
        };
        Ok(SuggestionView {
            name: a.map_or_else(|| s.automation_id.clone(), |a| a.spec.name.clone()),
            file: a.map(|a| self.layout().relative(&a.dir.join(layout::AUTOMATION_FILE))).unwrap_or_default(),
            from_words: core::describe_cron(&s.from),
            to_words: core::describe_cron(&s.to),
            per_day: [per_day(&s.from), per_day(&s.to)],
            measure,
            suggestion: s,
        })
    }

    /// Why a pending suggestion no longer holds, if it does not.
    async fn no_longer(&self, s: &Suggestion) -> Option<String> {
        let reg = self.registry();
        let Some(a) = reg.automations.get(&s.automation_id) else { return Some("the automation is gone".into()) };
        let TriggerSpec::Schedule { cron, .. } = &a.spec.trigger else { return Some("it no longer runs on a schedule".into()) };
        if *cron != s.from {
            return Some(format!("its schedule is '{cron}' now"));
        }
        let since = self.inner.store.scheduled_yields(&s.automation_id, s.created_at).await.ok()?;
        since.iter().find(|y| y.run.status == RunStatus::Succeeded && !y.is_empty()).map(|_| "a scheduled run found something since".into())
    }

    /// Change the schedule as suggested. `dry_run`: only show the change and
    /// the file's hash; otherwise `hash` must be that hash (the file is what
    /// the owner saw), and the edit is atomic, reloaded and undone if the
    /// file would not load.
    pub async fn apply_suggestion(&self, id: &str, hash: Option<&str>, dry_run: bool) -> Result<TunePreview> {
        let s = self.suggestion(id).await?.suggestion;
        if s.status != SuggestionStatus::Pending {
            return Err(EngineError::Conflict(format!("this suggestion is {}", s.status)));
        }
        let path = self.automation_file(&s.automation_id)?;
        let rel = self.layout().relative(&path);
        let original = std::fs::read_to_string(&path)?;
        let edited = rewrite(&original, &s.from, &s.to, &rel)?;
        let preview = |suggestion| TunePreview { file: rel.clone(), diff: line_diff(&original, &edited), hash: sha(&original), suggestion };
        if dry_run {
            return Ok(preview(s));
        }
        if hash != Some(sha(&original).as_str()) {
            return Err(EngineError::Conflict(format!("{rel} changed since this was shown: look at the change again")));
        }
        if !self.inner.store.transition_suggestion(id, SuggestionStatus::Pending, SuggestionStatus::Applying, None).await? {
            return Err(EngineError::Conflict("this suggestion was just decided".into()));
        }
        let (from, to) = (s.from.clone(), s.to.clone());
        let written = self.edit_definition(&path, |t| rewrite(t, &from, &to, &rel), "this schedule").await;
        if let Err(e) = written {
            self.inner.store.transition_suggestion(id, SuggestionStatus::Applying, SuggestionStatus::Pending, Some(e.to_string())).await?;
            self.inner.bus.publish("suggestion", Some(id));
            return Err(e);
        }
        self.inner.store.transition_suggestion(id, SuggestionStatus::Applying, SuggestionStatus::Applied, None).await?;
        self.audit(
            "me",
            "definition.tuned",
            format!("suggestion:{id}"),
            json!({ "automation": s.automation_id, "facet": s.facet, "file": rel, "from": s.from, "to": s.to, "evidence": s.evidence }),
        )
        .await;
        self.inner.bus.publish("suggestion", Some(id));
        Ok(preview(self.inner.store.get_suggestion(id).await?))
    }

    /// Keep the setting as it is: this value is never suggested again.
    pub async fn dismiss_suggestion(&self, id: &str) -> Result<Suggestion> {
        if !self.inner.store.transition_suggestion(id, SuggestionStatus::Pending, SuggestionStatus::Dismissed, None).await? {
            let s = self.inner.store.get_suggestion(id).await?;
            return Err(EngineError::Conflict(format!("this suggestion is {}", s.status)));
        }
        let s = self.inner.store.get_suggestion(id).await?;
        self.audit("me", "suggestion.dismissed", format!("suggestion:{id}"), json!({ "automation": s.automation_id, "to": s.to })).await;
        self.inner.bus.publish("suggestion", Some(id));
        Ok(s)
    }

    /// Put the old schedule back, if the file still holds the one Hangar wrote.
    pub async fn undo_suggestion(&self, id: &str) -> Result<Suggestion> {
        let s = self.inner.store.get_suggestion(id).await?;
        if s.status != SuggestionStatus::Applied {
            return Err(EngineError::Conflict(format!("only an applied change can be undone; this one is {}", s.status)));
        }
        let path = self.automation_file(&s.automation_id)?;
        let rel = self.layout().relative(&path);
        self.edit_definition(&path, |t| rewrite(t, &s.to, &s.from, &rel), "the old schedule").await?;
        if !self
            .inner
            .store
            .transition_suggestion(id, SuggestionStatus::Applied, SuggestionStatus::Undone, Some("Undone by you.".into()))
            .await?
        {
            return Err(EngineError::Conflict("this change was just undone".into()));
        }
        self.audit("me", "definition.untuned", format!("suggestion:{id}"), json!({ "file": rel, "from": s.to, "to": s.from })).await;
        self.inner.bus.publish("suggestion", Some(id));
        self.inner.store.get_suggestion(id).await.map_err(Into::into)
    }

    /// At startup: a change a stop caught while being written is applied if
    /// the file holds the new schedule, otherwise it waits again.
    pub async fn settle_applying_suggestions(&self) -> usize {
        let applying = self.inner.store.suggestions(None, &[SuggestionStatus::Applying]).await.unwrap_or_default();
        for s in &applying {
            let text = self.automation_file(&s.automation_id).ok().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
            let written = cron_in(&text).as_deref() == Some(s.to.as_str());
            let to = if written { SuggestionStatus::Applied } else { SuggestionStatus::Pending };
            let _ = self.inner.store.transition_suggestion(&s.id, SuggestionStatus::Applying, to, None).await;
            if written {
                self.audit(
                    "hangar",
                    "definition.tuned",
                    format!("suggestion:{}", s.id),
                    json!({ "from": s.from, "to": s.to, "after_stop": true }),
                )
                .await;
            }
        }
        applying.len()
    }
}
