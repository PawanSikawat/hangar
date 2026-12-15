//! A case's lifecycle: closing it (by an event, a run that found it done, or
//! the owner), reopening it, and noticing one that stalls.
//!
//! An automation's `lifecycle:` says what one case is and when it is done
//! (`hangar_core::spec::automation::LifecycleSpec`). Opening a case and
//! routing follow-ups is in [`crate::triggers`]; this module owns the rest.

use chrono::Utc;
use hangar_core::enums::{CaseCloser, CaseStatus, ItemStatus, Owner, Priority, TriageState};
use hangar_core::model::{ActionItem, Case, CaseClosed, Triage, new_id};
use hangar_core::spec::automation::LifecycleSpec;
use hangar_store::{CaseFilter, ItemFilter};
use serde_json::json;

use crate::runner::ENGINE_TAG;
use crate::{Engine, EngineError, Result};

/// The title of the item a stalled case gets starts with this.
pub const STALE_PREFIX: &str = "Check on a case open";

impl Engine {
    /// Close a case. The owner must give a reason; an event or a run that
    /// closes an already closed case changes nothing.
    pub async fn close_case(&self, id: &str, by: CaseCloser, reason: &str, run_id: Option<String>) -> Result<Case> {
        let mut c = self.inner.store.get_case(id).await?;
        let reason = reason.trim();
        if by == CaseCloser::Me && reason.is_empty() {
            return Err(EngineError::Invalid("say why the case is done".into()));
        }
        if c.status == CaseStatus::Closed {
            return if by == CaseCloser::Me { Err(EngineError::Conflict("the case is already closed".into())) } else { Ok(c) };
        }
        let now = Utc::now();
        c.status = CaseStatus::Closed;
        c.updated_at = now;
        c.closed = Some(CaseClosed { at: now, by, reason: reason.to_string(), run_id: run_id.clone() });
        self.inner.store.save_case(c.clone()).await?;
        let actor = if by == CaseCloser::Me { "me" } else { "hangar" };
        self.audit(actor, "case.closed", format!("case:{id}"), json!({ "by": by, "reason": reason, "run": run_id })).await;
        self.resolve_stale_items(id).await;
        self.inner.bus.publish("case", Some(id));
        Ok(c)
    }

    /// Reopen a closed case: later events on it are followed again.
    pub async fn reopen_case(&self, id: &str) -> Result<Case> {
        let mut c = self.inner.store.get_case(id).await?;
        if c.status == CaseStatus::Active {
            return Err(EngineError::Conflict("the case is open".into()));
        }
        c.status = CaseStatus::Active;
        c.closed = None;
        c.updated_at = Utc::now();
        self.inner.store.save_case(c.clone()).await?;
        self.audit("me", "case.reopened", format!("case:{id}"), json!({})).await;
        self.inner.bus.publish("case", Some(id));
        Ok(c)
    }

    /// Done the "check on" items of a case that is no longer stalled.
    async fn resolve_stale_items(&self, case_id: &str) {
        let f = ItemFilter { case_id: Some(case_id.to_string()), ..ItemFilter::unresolved() };
        for mut item in self.inner.store.list_items(f).await.unwrap_or_default() {
            if item.tags.iter().any(|t| t == ENGINE_TAG) && item.title.starts_with(STALE_PREFIX) {
                item.status = ItemStatus::Done;
                item.resolved_at = Some(Utc::now());
                item.updated_at = Utc::now();
                let _ = self.inner.store.save_item(item.clone()).await;
                self.inner.bus.publish("item", Some(&item.id));
            }
        }
    }

    /// Give every active case untouched for longer than its lifecycle's
    /// `stale_after_days` one "check on it" item (never a second one).
    pub async fn check_stale_cases(&self) -> usize {
        let reg = self.registry();
        let now = Utc::now();
        let mut created = 0;
        for a in reg.automations.values() {
            let Some(LifecycleSpec::Case(l)) = &a.spec.lifecycle else { continue };
            let Some(days) = l.stale_after_days else { continue };
            let f = CaseFilter { automation_id: Some(a.id.clone()), status: Some(CaseStatus::Active), limit: None };
            for c in self.inner.store.list_cases(f).await.unwrap_or_default() {
                let open_days = (now - c.updated_at).num_days();
                if open_days < i64::from(days) {
                    continue;
                }
                let items =
                    self.inner.store.list_items(ItemFilter { case_id: Some(c.id.clone()), ..Default::default() }).await.unwrap_or_default();
                if items.iter().any(|i| i.tags.iter().any(|t| t == ENGINE_TAG) && i.title.starts_with(STALE_PREFIX)) {
                    continue;
                }
                let item = ActionItem {
                    id: new_id(),
                    run_id: None,
                    case_id: Some(c.id.clone()),
                    automation_id: Some(a.id.clone()),
                    title: format!("{STALE_PREFIX} {open_days} days: {}", c.title),
                    detail: format!(
                        "Its lifecycle says it is done when {}; nothing has happened on it for {open_days} days (the limit is {days}).",
                        l.done_when.trim().trim_end_matches('.')
                    ),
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
}
