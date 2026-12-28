//! The numbers the overview and the sidebar show.

use hangar_core::enums::{CheckStatus, Closure, DraftStatus, ItemStatus, Owner, Priority, RunStatus};
use hangar_store::{DraftFilter, ItemFilter, RunFilter};
use serde::Serialize;

use crate::{Engine, Result};

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Overview {
    /// Everything in the Inbox's "Waiting for me" (#28): the sum of the four below.
    pub inbox: usize,
    /// Drafts waiting for a decision (the Inbox's own rule).
    pub waiting_drafts: usize,
    /// Proposed rules and suggested settings.
    pub waiting_suggestions: usize,
    /// Held automations, definitions that do not load, failing health checks
    /// and alert channels, low disk (`Engine::needs`).
    pub waiting_needs: usize,
    /// Of those, the critical ones (held, a nearly full disk).
    pub waiting_critical: usize,
    /// Unresolved items, all owners.
    pub items_open: usize,
    /// Unresolved required items I own.
    pub items_required: usize,
    /// Unresolved items I own.
    pub items_mine: usize,
    /// Items waiting on someone else.
    pub items_waiting: usize,
    /// Items I own past their due date.
    pub items_overdue: usize,
    pub runs_active: usize,
    /// Finished runs that are still open (failed, blocked, or with required items).
    pub runs_open: usize,
    pub automations: usize,
    pub automations_unhealthy: usize,
    pub problems: usize,
    pub paused_all: bool,
    /// Away mode (#71) while it is on: what the banner on every page says.
    pub away: Option<AwayBrief>,
    /// What the Library's tabs count (#30), as each page lists it.
    pub library: LibraryCounts,
}

/// Away mode as the banner shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AwayBrief {
    /// The period, so a button that ends it names the one the page showed.
    pub episode: String,
    pub until: chrono::DateTime<chrono::Utc>,
    pub critical_through: bool,
}

/// The Library's tabs (#30): skills and guidelines include automations' own.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct LibraryCounts {
    pub skills: usize,
    pub knowledge: usize,
    pub guidelines: usize,
    pub actions: usize,
    pub connectors: usize,
}

impl LibraryCounts {
    pub fn of(reg: &hangar_core::Registry) -> Self {
        LibraryCounts {
            skills: reg.skills.len() + reg.automations.values().map(|a| a.local_skills.len()).sum::<usize>(),
            knowledge: reg.knowledge.len(),
            guidelines: reg.guidelines.len() + reg.automations.values().map(|a| a.local_guidelines.len()).sum::<usize>(),
            actions: reg.actions.len(),
            connectors: reg.connectors.len(),
        }
    }
}

/// The most drafts the Inbox lists, and so counts (#28).
pub const INBOX_DRAFTS: usize = 1000;

impl<S: crate::Scope> Engine<S> {
    /// The drafts and the suggestions that wait for the owner, counted as the Inbox lists them.
    async fn inbox_waiting(&self) -> Result<(usize, usize)> {
        let store = self.store();
        // Drafts that need a decision: pending, sending (Undo is still open),
        // and deliveries that failed without sending anything.
        let away = self.snoozed_keys().await;
        let waiting_drafts = store
            .list_drafts(DraftFilter {
                statuses: vec![DraftStatus::Pending, DraftStatus::Sending, DraftStatus::Failed],
                limit: Some(INBOX_DRAFTS),
                ..Default::default()
            })
            .await?
            .iter()
            .filter(|d| d.status != DraftStatus::Failed || d.nothing_sent)
            .filter(|d| !away.contains(&crate::snooze::key("draft", &d.id)))
            .count();
        let waiting_suggestions = store.proposals(None, &[hangar_core::analyse::ProposalStatus::Pending]).await?.len()
            + store
                .suggestions(None, &[hangar_core::tune::SuggestionStatus::Pending])
                .await?
                .iter()
                .filter(|s| !away.contains(&crate::snooze::key("suggestion", &s.id)))
                .count();
        Ok((waiting_drafts, waiting_suggestions))
    }

    /// The numbers the menu bar app shows and nothing more: the Inbox's count, how many of it is critical and whether
    /// everything is paused. The same counting as [`Engine::overview`] (the same functions, snoozed proposals woken and
    /// skipped ones dropped first), without what only the console needs (the item and run lists, an away return noted),
    /// since the app asks every 15 seconds with no console open.
    pub async fn inbox_counts(&self) -> Result<(usize, usize, bool)> {
        self.wake_snoozed().await;
        self.stale_skipped_proposals().await;
        let (drafts, suggestions) = self.inbox_waiting().await?;
        let needs = self.needs().await;
        Ok((drafts + suggestions + needs.len(), needs.iter().filter(|n| n.critical).count(), self.store().paused_all().await?))
    }

    pub async fn overview(&self) -> Result<Overview> {
        // Counted as the Inbox lists them (#28): snoozed proposals that are
        // due wake and offers for a facet the owner now skips are not
        // waiting (both cheap). Suggestions are counted as stored: the
        // Inbox's own fetch re-checks them, and one that went stale publishes
        // `suggestion`, which recounts.
        self.wake_snoozed().await;
        self.stale_skipped_proposals().await;
        let store = self.store();
        let reg = self.registry();
        let items = store.list_items(ItemFilter { limit: Some(5000), ..ItemFilter::unresolved() }).await?;
        let today = self.inner.clock.today();
        let (waiting_drafts, waiting_suggestions) = self.inbox_waiting().await?;
        let needs = self.needs().await;
        let waiting_critical = needs.iter().filter(|n| n.critical).count();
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
        let inbox = waiting_drafts + waiting_suggestions + needs.len();
        // A return (#71) is cleared the moment the Inbox is empty, not at a sampling pass.
        self.away_note_inbox(inbox).await;
        Ok(Overview {
            inbox,
            waiting_drafts,
            waiting_suggestions,
            waiting_needs: needs.len(),
            waiting_critical,
            items_open: items.len(),
            items_required: items.iter().filter(|i| i.owner == Owner::Me && i.priority == Priority::Required).count(),
            items_mine: items.iter().filter(|i| i.owner == Owner::Me).count(),
            items_waiting: items.iter().filter(|i| i.owner == Owner::Someone || i.status == ItemStatus::Blocked).count(),
            items_overdue: items.iter().filter(|i| i.owner == Owner::Me && i.due.is_some_and(|d| d < today)).count(),
            runs_active,
            runs_open,
            automations: reg.automations.len(),
            automations_unhealthy: unhealthy,
            problems: reg.problems.len(),
            paused_all: store.paused_all().await?,
            away: self.away_on(self.now()).map(|a| AwayBrief { episode: a.episode, until: a.until, critical_through: a.critical_through }),
            library: LibraryCounts::of(&reg),
        })
    }
}
