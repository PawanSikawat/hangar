//! The numbers the overview and the sidebar show.

use hangar_core::enums::{CheckStatus, Closure, DraftStatus, ItemStatus, Owner, Priority, RunStatus};
use hangar_store::{DraftFilter, ItemFilter, RunFilter};
use serde::Serialize;

use crate::{Engine, Result};

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Overview {
    /// Drafts waiting for a decision.
    pub inbox: usize,
    /// Unresolved items, all owners.
    pub items_open: usize,
    /// Unresolved required items.
    pub items_required: usize,
    /// Unresolved items I own.
    pub items_mine: usize,
    /// Items waiting on someone else.
    pub items_waiting: usize,
    /// Items past their due date.
    pub items_overdue: usize,
    pub runs_active: usize,
    /// Finished runs that are still open (failed, blocked, or with required items).
    pub runs_open: usize,
    pub automations: usize,
    pub automations_unhealthy: usize,
    pub problems: usize,
    pub paused_all: bool,
}

impl Engine {
    pub async fn overview(&self) -> Result<Overview> {
        // An offer for a facet the owner now skips is not waiting for them.
        self.stale_skipped_proposals().await;
        let store = self.store();
        let reg = self.registry();
        let items = store.list_items(ItemFilter { limit: Some(5000), ..ItemFilter::unresolved() }).await?;
        let today = chrono::Local::now().date_naive();
        // Everything that needs a decision: pending, and deliveries that failed without sending anything.
        let inbox = store
            .list_drafts(DraftFilter { statuses: vec![DraftStatus::Pending, DraftStatus::Failed], limit: Some(5000), ..Default::default() })
            .await?
            .iter()
            .filter(|d| d.status == DraftStatus::Pending || d.nothing_sent)
            .count()
            + store.proposals(None, &[hangar_core::analyse::ProposalStatus::Pending]).await?.len();
        let runs_active = store
            .list_runs(RunFilter { statuses: vec![RunStatus::Queued, RunStatus::Running], limit: Some(5000), ..Default::default() })
            .await?
            .len();
        let runs_open = store
            .list_runs(RunFilter {
                statuses: vec![RunStatus::Succeeded, RunStatus::Failed, RunStatus::Blocked, RunStatus::Cancelled],
                closures: vec![Closure::Open],
                limit: Some(5000),
                ..Default::default()
            })
            .await?
            .len();
        let unhealthy = reg
            .automations
            .keys()
            .filter(|id| self.cached_health(&format!("automation:{id}")).is_some_and(|h| h.status == CheckStatus::Fail))
            .count();
        Ok(Overview {
            inbox,
            items_open: items.len(),
            items_required: items.iter().filter(|i| i.priority == Priority::Required).count(),
            items_mine: items.iter().filter(|i| i.owner == Owner::Me).count(),
            items_waiting: items.iter().filter(|i| i.owner == Owner::Someone || i.status == ItemStatus::Blocked).count(),
            items_overdue: items.iter().filter(|i| i.due.is_some_and(|d| d < today)).count(),
            runs_active,
            runs_open,
            automations: reg.automations.len(),
            automations_unhealthy: unhealthy,
            problems: reg.problems.len(),
            paused_all: store.paused_all().await?,
        })
    }
}
