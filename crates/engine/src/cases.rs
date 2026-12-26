//! A case's lifecycle: closing it (by an event, a run that found it done, or
//! the owner), reopening it, and noticing one that stalls.
//!
//! An automation's `lifecycle:` says what one case is and when it is done
//! (`hangar_core::spec::automation::LifecycleSpec`). Opening a case and
//! routing follow-ups is in [`crate::triggers`]; this module owns the rest.

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use hangar_core::enums::{CaseCloser, CaseStatus, ItemStatus, Owner, Priority, TriageState};
use hangar_core::model::{ActionItem, Case, CaseClosed, Triage, new_id};
use hangar_core::spec::automation::LifecycleSpec;
use hangar_store::{CaseFilter, ItemFilter};
use serde_json::json;

use crate::runner::ENGINE_TAG;
use crate::{Engine, EngineError, Result};

/// The title of the item a stalled case gets starts with this.
pub const STALE_PREFIX: &str = "Check on a case open";
/// The title of a deadline reminder starts with this.
pub const DEADLINE_PREFIX: &str = "Deadline";

/// A case (or a run without one) with a deadline: case, run, automation, title, deadline.
type DeadlineTarget = (Option<String>, Option<String>, String, String, hangar_core::model::Deadline);

/// The day a deadline is due on the owner's calendar: the page and the
/// overdue count compare it with the local date, so a deadline in the early
/// local morning is not due the day before (#40 Y3-F08).
fn due_day_in<Z: TimeZone>(tz: &Z, at: DateTime<Utc>) -> NaiveDate {
    at.with_timezone(tz).date_naive()
}

/// What is still unfinished about some work, in words; empty when nothing is.
fn unfinished(drafts: usize, required: usize, failed: usize, paused: bool) -> Vec<String> {
    let mut out = Vec::new();
    if drafts > 0 {
        out.push(format!("{drafts} draft(s) waiting for your approval"));
    }
    if required > 0 {
        out.push(format!("{required} required item(s) still open"));
    }
    if failed > 0 {
        out.push(format!("{failed} run(s) failed, blocked or still running"));
    }
    if paused {
        out.push("the automation is paused".into());
    }
    out
}

/// What a dropped reminder's reason starts with when the owner said it came too early.
pub const TOO_EARLY_REASON: &str = "Too early:";

/// Whether a reminder item was dropped as too early.
pub fn too_early(i: &ActionItem) -> bool {
    i.status == ItemStatus::Dropped && i.drop_reason.as_deref().is_some_and(|r| r.starts_with(TOO_EARLY_REASON))
}

/// A reminder's detail: what done means, the quiet days and the limit it was made under.
pub fn reminder_detail(done_when: &str, open_days: i64, limit: u32) -> String {
    format!(
        "Its lifecycle says it is done when {}; nothing has happened on it for {open_days} days (the limit is {limit}).",
        done_when.trim().trim_end_matches('.')
    )
}

/// The limit a reminder was made under, read from the end of its detail
/// ([`reminder_detail`]), so text in `done_when` can never be taken for it.
pub fn reminder_limit(detail: &str) -> Option<u32> {
    detail.trim_end().strip_suffix(").")?.rsplit_once("(the limit is ")?.1.parse().ok()
}

impl<S: crate::Scope> Engine<S> {
    /// Close a case. The owner must give a reason; an event or a run that
    /// closes an already closed case changes nothing.
    pub async fn close_case(&self, id: &str, by: CaseCloser, reason: &str, run_id: Option<String>) -> Result<Case> {
        let mut c = self.inner.store.get_case(id).await?;
        let reason = reason.trim();
        if by == CaseCloser::Me && reason.is_empty() {
            return Err(EngineError::Invalid("say why the case is done".into()));
        }
        let already = |c: Case| if by == CaseCloser::Me { Err(EngineError::Conflict("the case is already closed".into())) } else { Ok(c) };
        if c.status == CaseStatus::Closed {
            return already(c);
        }
        let now = self.now();
        let closed = CaseClosed { at: now, by, reason: reason.to_string(), run_id: run_id.clone() };
        // Compare-and-set: only the one that moves it from active closes it
        // (#40 RUN-F06), whatever a concurrent save did meanwhile.
        if !self.inner.store.set_case_status(id, CaseStatus::Active, CaseStatus::Closed, Some(closed.clone()), now).await? {
            return already(self.inner.store.get_case(id).await?);
        }
        c.status = CaseStatus::Closed;
        c.updated_at = now;
        c.closed = Some(closed);
        let actor = if by == CaseCloser::Me { "me" } else { "hangar" };
        self.audit(actor, "case.closed", format!("case:{id}"), json!({ "by": by, "reason": reason, "run": run_id })).await;
        self.resolve_stale_items(id).await;
        self.inner.bus.publish("case", Some(id));
        Ok(c)
    }

    /// Reopen a closed case: later events on it are followed again.
    pub async fn reopen_case(&self, id: &str) -> Result<Case> {
        let mut c = self.inner.store.get_case(id).await?;
        let now = self.now();
        if !self.inner.store.set_case_status(id, CaseStatus::Closed, CaseStatus::Active, None, now).await? {
            return Err(EngineError::Conflict("the case is open".into()));
        }
        c.status = CaseStatus::Active;
        c.closed = None;
        c.updated_at = now;
        self.audit("me", "case.reopened", format!("case:{id}"), json!({})).await;
        self.inner.bus.publish("case", Some(id));
        Ok(c)
    }

    /// Done the "check on" items of a case that is no longer stalled.
    async fn resolve_stale_items(&self, case_id: &str) {
        let f = ItemFilter { case_id: Some(case_id.to_string()), ..ItemFilter::unresolved() };
        for item in self.inner.store.list_items(f).await.unwrap_or_default() {
            if item.tags.iter().any(|t| t == ENGINE_TAG)
                && item.title.starts_with(STALE_PREFIX)
                && let Some(done) = self.close_item_if_open(&item.id, ItemStatus::Done, None).await
            {
                self.inner.bus.publish("item", Some(&done.id));
            }
        }
    }

    /// Give every active case untouched for longer than its lifecycle's
    /// `stale_after_days` one "check on it" item. A second one only after
    /// the owner said the first came too early (#14 slice 6), one week later
    /// for each such reminder, so the safety net stays for that case too.
    ///
    /// Not while the owner is away (#71): a reminder would only wait in the Inbox for a person who asked not to be
    /// asked. The cases stay stale, so the first pass after the return raises them.
    pub async fn check_stale_cases(&self) -> usize {
        let reg = self.registry();
        let now = self.now();
        if self.away_on(now).is_some() {
            return 0;
        }
        let mut created = 0;
        for a in reg.automations.values() {
            let Some(LifecycleSpec::Case(l)) = &a.spec.lifecycle else { continue };
            let Some(days) = l.stale_after_days else { continue };
            // The SQL leaves out the recent ones, so the 200-row default never cuts the stalest
            // (#40 Y3-F03); the exact day count is judged below.
            // A count past the calendar never makes a case stale (validation bounds it too).
            let Some(before) = chrono::Duration::try_days(i64::from(days)).and_then(|d| now.checked_sub_signed(d)) else { continue };
            let f = CaseFilter {
                automation_id: Some(a.id.clone()),
                status: Some(CaseStatus::Active),
                updated_before: Some(before + chrono::Duration::seconds(1)),
                uncapped: true,
                ..Default::default()
            };
            for c in self.inner.store.list_cases(f).await.unwrap_or_default() {
                let open_days = (now - c.updated_at).num_days();
                if open_days < i64::from(days) {
                    continue;
                }
                let items =
                    self.inner.store.list_items(ItemFilter { case_id: Some(c.id.clone()), ..Default::default() }).await.unwrap_or_default();
                let reminders: Vec<&ActionItem> =
                    items.iter().filter(|i| i.tags.iter().any(|t| t == ENGINE_TAG) && i.title.starts_with(STALE_PREFIX)).collect();
                if reminders.iter().any(|i| !too_early(i)) {
                    continue;
                }
                let steps = u32::try_from(reminders.len()).unwrap_or(u32::MAX);
                let limit = days.saturating_add(hangar_core::tune::STALE_STEP_DAYS.saturating_mul(steps));
                if open_days < i64::from(limit) {
                    continue;
                }
                let item = ActionItem {
                    id: new_id(),
                    run_id: None,
                    case_id: Some(c.id.clone()),
                    automation_id: Some(a.id.clone()),
                    title: format!("{STALE_PREFIX} {open_days} days: {}", c.title),
                    detail: reminder_detail(&l.done_when, open_days, limit),
                    priority: Priority::Recommended,
                    owner: Owner::Me,
                    status: ItemStatus::Open,
                    tags: vec![ENGINE_TAG.into()],
                    due: None,
                    source_url: c.url.clone(),
                    how: Some("Close the case if it is done (with why), or leave it open to keep following it.".into()),
                    prompt: None,
                    blocked_on: None,
                    drop_reason: None,
                    triage: Triage { state: TriageState::None, ..Triage::default() },
                    created_at: now,
                    updated_at: now,
                    resolved_at: None,
                };
                if self.inner.store.save_items(vec![item.clone()]).await.is_ok() {
                    created += 1;
                    self.audit("hangar", "case.stale", format!("case:{}", c.id), json!({ "days": open_days })).await;
                    self.inner.bus.publish("item", Some(&item.id));
                }
            }
        }
        created
    }

    /// Remind about deadlines: a case or run whose reported deadline is
    /// within its automation's `remind_before_hours` and whose work is not
    /// finished (a draft not sent, a required item open, a run failed, blocked
    /// or stuck, the automation paused) gets one notification and one
    /// required item due at the deadline.
    pub async fn check_deadlines(&self) -> usize {
        let reg = self.registry();
        let now = self.now();
        let mut made = 0;
        // Cases first; then runs that are not on a case.
        let cases = self
            .inner
            .store
            .list_cases(CaseFilter { status: Some(CaseStatus::Active), with_deadline: true, uncapped: true, ..Default::default() })
            .await
            .unwrap_or_default();
        // Only runs that report a deadline, not the newest N of the home (#40 Y3-F03).
        let deadline_runs = self
            .inner
            .store
            .list_runs(hangar_store::RunFilter { with_deadline: true, uncapped: true, ..Default::default() })
            .await
            .unwrap_or_default();
        let mut targets: Vec<DeadlineTarget> = Vec::new();
        for c in cases {
            if let Some(d) = c.deadline.clone() {
                targets.push((Some(c.id.clone()), None, c.automation_id.clone(), c.title.clone(), d));
            }
        }
        for r in &deadline_runs {
            if let (None, Some(d)) = (&r.case_id, r.deadline.clone()) {
                targets.push((None, Some(r.id.clone()), r.automation_id.clone(), r.title.clone(), d));
            }
        }
        for (case_id, run_id, automation_id, title, deadline) in targets {
            let Some(a) = reg.automations.get(&automation_id) else { continue };
            let lead = chrono::Duration::hours(i64::from(a.spec.remind_before_hours()));
            if now < deadline.at - lead || now > deadline.at {
                continue;
            }
            let f = ItemFilter {
                case_id: case_id.clone(),
                run_id: if case_id.is_some() { None } else { run_id.clone() },
                ..Default::default()
            };
            let items = self.inner.store.list_items(f).await.unwrap_or_default();
            let due = due_day_in(&chrono::Local, deadline.at);
            // A reminder made before the local date was used carries the UTC one.
            let already = items.iter().any(|i| {
                i.tags.iter().any(|t| t == ENGINE_TAG)
                    && i.title.starts_with(DEADLINE_PREFIX)
                    && (i.due == Some(due) || i.due == Some(deadline.at.date_naive()))
            });
            if already {
                continue;
            }
            // This target's own runs, whatever their age.
            let mine: Vec<hangar_core::model::Run> = match (&case_id, &run_id) {
                (Some(c), _) => self
                    .inner
                    .store
                    .list_runs(hangar_store::RunFilter { case_id: Some(c.clone()), uncapped: true, ..Default::default() })
                    .await
                    .unwrap_or_default(),
                (None, Some(id)) => deadline_runs.iter().filter(|r| &r.id == id).cloned().collect(),
                _ => Vec::new(),
            };
            let mut drafts = 0;
            for r in &mine {
                let f = hangar_store::DraftFilter {
                    statuses: vec![hangar_core::enums::DraftStatus::Pending],
                    run_id: Some(r.id.clone()),
                    ..Default::default()
                };
                drafts += self.inner.store.list_drafts(f).await.unwrap_or_default().len();
            }
            let required = items.iter().filter(|i| i.priority == Priority::Required && !i.status.is_resolved()).count();
            // Only the latest run counts: an earlier failure a re-run fixed is done.
            let failed = mine
                .iter()
                .max_by_key(|r| r.created_at)
                .filter(|r| {
                    matches!(
                        r.status,
                        hangar_core::enums::RunStatus::Failed
                            | hangar_core::enums::RunStatus::Blocked
                            | hangar_core::enums::RunStatus::Running
                    )
                })
                .map_or(0, |_| 1);
            let paused = self.inner.store.trigger_state(&automation_id).await.map(|s| s.paused).unwrap_or(false);
            let open = unfinished(drafts, required, failed, paused);
            if open.is_empty() {
                continue;
            }
            let hours = (deadline.at - now).num_minutes().max(0) / 60;
            let left = if hours >= 1 { format!("{hours} h") } else { "under an hour".into() };
            let what = if deadline.what.is_empty() { "the deadline".to_string() } else { deadline.what.clone() };
            let item = ActionItem {
                id: new_id(),
                run_id: run_id.clone().or_else(|| mine.iter().max_by_key(|r| r.created_at).map(|r| r.id.clone())),
                case_id: case_id.clone(),
                automation_id: Some(automation_id.clone()),
                title: format!("{DEADLINE_PREFIX} in {left}: {what} ({title})"),
                detail: format!("Due {}. Still open: {}.", deadline.at.format("%a %d %b %H:%M UTC"), open.join("; ")),
                priority: Priority::Required,
                owner: Owner::Me,
                status: ItemStatus::Open,
                tags: vec![ENGINE_TAG.into()],
                due: Some(due),
                source_url: None,
                how: Some("Finish what is listed (approve the draft, resolve the items, re-run a failed run), or drop this if the deadline no longer matters.".into()),
                prompt: None,
                blocked_on: None,
                drop_reason: None,
                triage: Triage { state: TriageState::None, ..Triage::default() },
                created_at: now,
                updated_at: now,
                resolved_at: None,
            };
            if self.inner.store.save_items(vec![item.clone()]).await.is_ok() {
                made += 1;
                self.alert(
                    Alert::new(AlertKind::Deadline, Rules::deadline(deadline.at)).at("items"),
                    &format!("{DEADLINE_PREFIX} in {left}: {what}"),
                    &format!("{title}: {}", open.join("; ")),
                );
                self.audit(
                    "hangar",
                    "deadline.reminded",
                    case_id.map_or_else(|| format!("run:{}", run_id.unwrap_or_default()), |c| format!("case:{c}")),
                    json!({ "at": deadline.at, "open": open }),
                )
                .await;
                self.inner.bus.publish("item", Some(&item.id));
            }
        }
        made
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #40 Y3-F08: a deadline at 22:00Z is the next day at UTC+7, and the
    /// day before at UTC-5; not the UTC day in either.
    #[test]
    fn a_deadline_is_due_on_the_local_day() {
        let at = chrono::Utc.with_ymd_and_hms(2026, 12, 20, 22, 0, 0).single().expect("date");
        let day = |h: i32| super::due_day_in(&chrono::FixedOffset::east_opt(h * 3600).expect("offset"), at).to_string();
        assert_eq!((day(7).as_str(), day(0).as_str(), day(-5).as_str()), ("2026-12-21", "2026-12-20", "2026-12-20"));
        let early = chrono::Utc.with_ymd_and_hms(2026, 12, 20, 2, 0, 0).single().expect("date");
        assert_eq!(super::due_day_in(&chrono::FixedOffset::west_opt(5 * 3600).expect("offset"), early).to_string(), "2026-12-19");
    }

    #[test]
    fn a_reminder_limit_reads_back_from_its_own_detail_only() {
        let d = reminder_detail("it is merged (the limit is 2).", 15, 14);
        assert_eq!(reminder_limit(&d), Some(14), "{d}");
        assert_eq!(reminder_limit("written by hand"), None);
    }
}
