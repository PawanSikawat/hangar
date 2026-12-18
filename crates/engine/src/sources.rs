//! Event sources that keep failing (#22): a source that has failed, poll
//! after poll, for half an hour gets one required item and one
//! notification, and the item resolves itself when a poll works again.
//! A shorter blip is only shown on the automation's page.

use chrono::Utc;
use hangar_core::alerts::{Alert, Kind as AlertKind};
use hangar_core::enums::{ItemStatus, Owner, Priority};
use hangar_core::model::{ActionItem, Triage, new_id};
use hangar_store::ItemFilter;
use serde_json::json;

use crate::Engine;
use crate::runner::ENGINE_TAG;

/// How long a source fails before the owner is asked to look.
pub const SOURCE_FAILING_AFTER: chrono::Duration = chrono::Duration::minutes(30);
/// The start of the item's title.
const ITEM: &str = "Event source failing: ";
/// The most of the source's own error text kept in the item and notification.
const MAX_SAID: usize = 300;

impl Engine {
    /// Record a poll that failed (`error` says why) and, once its source has
    /// failed long enough, tell the owner, once per spell of failing.
    pub(crate) async fn source_failed(&self, id: &str, at: chrono::DateTime<Utc>, error: String, interval_secs: u64) -> crate::Result<()> {
        // Polling that stopped (paused, held, a full disk) starts the count again.
        let gap = SOURCE_FAILING_AFTER.max(chrono::Duration::seconds(2 * interval_secs as i64));
        let (since, raised) = self.inner.store.record_poll(id, at, Some(error.clone()), true, at - gap).await?;
        let Some(since) = since else { return Ok(()) };
        if raised || at - since < SOURCE_FAILING_AFTER || !self.inner.store.claim_failing_raised(id, true).await? {
            return Ok(());
        }
        let name = self.registry().automations.get(id).map_or_else(|| id.to_string(), |a| a.spec.name.clone());
        // The source's own words: outside text, kept short and on one line.
        let said: String = error.chars().map(|c| if c.is_control() { ' ' } else { c }).take(MAX_SAID).collect();
        let item = ActionItem {
            id: new_id(),
            run_id: None,
            case_id: None,
            automation_id: Some(id.to_string()),
            title: format!("{ITEM}{name}"),
            detail: format!("Failing since {}. Its last attempt: {said}", since.format("%Y-%m-%d %H:%M UTC")),
            priority: Priority::Required,
            owner: Owner::Me,
            status: ItemStatus::Open,
            tags: vec![ENGINE_TAG.into()],
            due: None,
            source_url: None,
            how: Some(
                "Run the trigger's command from the automation's folder to see why (an expired login is common). Hangar keeps polling; this item closes itself when a poll works."
                    .into(),
            ),
            prompt: None,
            blocked_on: None,
            drop_reason: None,
            triage: Triage::default(),
            created_at: at,
            updated_at: at,
            resolved_at: None,
        };
        if let Err(e) = self.inner.store.save_items(vec![item]).await {
            // Not raised after all: the next failed poll tries again.
            let _ = self.inner.store.claim_failing_raised(id, false).await;
            return Err(e.into());
        }
        self.audit("hangar", "trigger.failing", format!("automation:{id}"), json!({ "since": since })).await;
        self.alert(
            Alert::new(AlertKind::Source).of(id).at(format!("automations/{id}")),
            &format!("{ITEM}{name}"),
            &format!("No events since {}. Its last attempt: {said}", since.format("%H:%M UTC")),
        );
        self.inner.bus.publish("item", None);
        Ok(())
    }

    /// A poll worked: a source that was failing is well again. Its item
    /// closes first, and only then is the failing cleared, so an item that
    /// could not be closed is closed by the next poll that works.
    pub(crate) async fn source_works(&self, id: &str) -> crate::Result<()> {
        if let Some(mut item) = self.source_item(id).await {
            let now = Utc::now();
            item.status = ItemStatus::Done;
            item.resolved_at = Some(now);
            item.updated_at = now;
            self.inner.store.save_items(vec![item]).await?;
            self.audit("hangar", "trigger.recovered", format!("automation:{id}"), json!({})).await;
            self.inner.bus.publish("item", None);
        }
        Ok(self.inner.store.clear_failing(id).await?)
    }

    /// The open "event source failing" item of an automation.
    async fn source_item(&self, id: &str) -> Option<ActionItem> {
        let filter = ItemFilter { automation_id: Some(id.to_string()), tag: Some(ENGINE_TAG.into()), ..ItemFilter::unresolved() };
        self.inner.store.list_items(filter).await.ok()?.into_iter().find(|i| i.title.starts_with(ITEM))
    }
}
