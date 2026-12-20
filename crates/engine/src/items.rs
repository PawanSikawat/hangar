//! Action items: create, edit, capture and triage.
//!
//! Every change goes through here so that the audit log, the run's closure and
//! live views stay in step with the item.

use std::time::Duration;

use chrono::Utc;
use hangar_core::enums::{ItemStatus, Owner, Priority, TriageState};
use hangar_core::model::{ActionItem, ItemPatch, Triage, new_id, normalize_tags};
use hangar_core::outside::WebUrl;
use hangar_core::result::{TriageSuggestion, parse_due, triage_schema};
use hangar_core::spec::automation::ExecutorSpec;
use serde::Deserialize;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::confinement::Grants;
use crate::executor::ExecRequest;
use crate::prompt;
use crate::{Engine, EngineError, Result};

/// How long a triage may take.
const TRIAGE_TIMEOUT: Duration = Duration::from_secs(180);

/// A new item, as entered by hand.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct NewItem {
    pub title: String,
    pub detail: String,
    pub priority: Option<Priority>,
    pub owner: Option<Owner>,
    pub tags: Vec<String>,
    pub due: Option<chrono::NaiveDate>,
    pub source_url: Option<String>,
    pub how: Option<String>,
    pub prompt: Option<String>,
    pub run_id: Option<String>,
    /// Ask Claude to fill in owner, priority, tags and steps.
    pub triage: bool,
}

impl Engine {
    /// Create an item. With `triage`, Claude fills in what was left unset.
    pub async fn create_item(&self, n: NewItem) -> Result<ActionItem> {
        let title = n.title.trim().to_string();
        if title.is_empty() {
            return Err(EngineError::Invalid("an item needs a title".into()));
        }
        let source_url = match n.source_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(u) => {
                Some(WebUrl::parse(u).ok_or_else(|| EngineError::Invalid("the source link must start with http:// or https://".into()))?)
            }
        };
        let (automation_id, case_id) = match &n.run_id {
            Some(r) => {
                let run = self.inner.store.get_run(r).await?;
                (Some(run.automation_id), run.case_id)
            }
            None => (None, None),
        };
        let now = Utc::now();
        let item = ActionItem {
            id: new_id(),
            run_id: n.run_id,
            case_id,
            automation_id,
            title,
            detail: n.detail,
            priority: n.priority.unwrap_or_default(),
            owner: n.owner.unwrap_or_default(),
            status: ItemStatus::Open,
            tags: normalize_tags(n.tags),
            due: n.due,
            source_url,
            how: n.how.filter(|s| !s.trim().is_empty()),
            prompt: n.prompt.filter(|s| !s.trim().is_empty()),
            blocked_on: None,
            drop_reason: None,
            triage: Triage { state: if n.triage { TriageState::Pending } else { TriageState::None }, ..Triage::default() },
            created_at: now,
            updated_at: now,
            resolved_at: None,
        };
        self.inner.store.save_item(item.clone()).await?;
        self.audit("me", "item.created", format!("item:{}", item.id), json!({ "title": item.title })).await;
        self.changed(&item).await;
        if n.triage {
            self.spawn_triage(&item.id);
        }
        Ok(item)
    }

    /// Quick capture: free text becomes an item that Claude triages.
    pub async fn capture_item(&self, text: &str) -> Result<ActionItem> {
        let text = text.trim();
        let (title, detail) = match text.split_once('\n') {
            Some((t, d)) => (t.trim().to_string(), d.trim().to_string()),
            None => (text.to_string(), String::new()),
        };
        self.create_item(NewItem { title, detail, triage: true, ..NewItem::default() }).await
    }

    /// Change an item. Compare-and-set: a triage landing at the same moment
    /// never overwrites the change, nor the change the triage.
    pub async fn patch_item(&self, id: &str, patch: ItemPatch) -> Result<ActionItem> {
        Ok(self.patch_item_seen(id, patch).await?.0)
    }

    /// [`Engine::patch_item`], also giving back the item as it was when the
    /// change was compared and set.
    async fn patch_item_seen(&self, id: &str, patch: ItemPatch) -> Result<(ActionItem, ActionItem)> {
        let (item, seen) = self.patch_item_cas(id, &patch).await?;
        let before = (seen.status, seen.priority, seen.owner);
        let after = (item.status, item.priority, item.owner);
        if before != after {
            self.audit(
                "me",
                "item.updated",
                format!("item:{id}"),
                json!({ "status": item.status, "priority": item.priority, "owner": item.owner, "drop_reason": item.drop_reason }),
            )
            .await;
        }
        self.changed(&item).await;
        Ok((item, seen))
    }

    /// Read, patch and save in one transaction: the item after and before.
    async fn patch_item_cas(&self, id: &str, patch: &ItemPatch) -> Result<(ActionItem, ActionItem)> {
        let (patch, now) = (patch.clone(), Utc::now());
        let decides = patch.priority.is_some() || patch.owner.is_some() || patch.title.is_some();
        self.inner
            .store
            .modify_item(id, move |item| {
                // The owner deciding while Claude is still triaging wins over Claude.
                if item.triage.state == TriageState::Pending && decides {
                    item.triage.state = TriageState::None;
                }
                patch.apply(item, now)
            })
            .await?
            .map_err(EngineError::Invalid)
    }

    /// The owner's own edit of one item (the item page, never a bulk change):
    /// where it changes what triage set on an item they captured, within 48
    /// hours, the two values are recorded (#14 slice 8).
    pub async fn patch_item_by_owner(&self, id: &str, patch: ItemPatch) -> Result<ActionItem> {
        let (item, before) = self.patch_item_seen(id, patch).await?;
        if (before.priority, before.owner) != (item.priority, item.owner) {
            for (field, c) in hangar_core::triage::corrections(&before, (item.priority, item.owner), Utc::now()) {
                let value = c.map(|c| (c.claude, c.yours));
                if let Err(e) = self.inner.store.set_triage_correction(id, field, value).await {
                    tracing::warn!("could not record a triage correction of {id}: {e}");
                }
            }
        }
        Ok(item)
    }

    /// Apply one patch to many items; stops at the first that cannot change.
    pub async fn patch_items(&self, ids: &[String], patch: ItemPatch) -> Result<Vec<ActionItem>> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.push(self.patch_item(id, patch.clone()).await?);
        }
        Ok(out)
    }

    pub async fn delete_item(&self, id: &str) -> Result<()> {
        let item = self.inner.store.get_item(id).await?;
        self.inner.store.delete_item(id).await?;
        let _ = self.inner.store.clear_triage_corrections(id).await;
        self.audit("me", "item.deleted", format!("item:{id}"), json!({ "title": item.title })).await;
        self.changed(&item).await;
        Ok(())
    }

    /// Ask Claude to triage an item again.
    pub async fn retriage_item(&self, id: &str) -> Result<ActionItem> {
        let mut item = self.inner.store.get_item(id).await?;
        item.triage = Triage { state: TriageState::Pending, ..Triage::default() };
        item.updated_at = Utc::now();
        self.inner.store.save_item(item.clone()).await?;
        // A new triage: disagreements with the old one no longer stand.
        self.inner.store.clear_triage_corrections(id).await?;
        self.changed(&item).await;
        self.spawn_triage(id);
        Ok(item)
    }

    fn spawn_triage(&self, id: &str) {
        let engine = self.clone();
        let id = id.to_string();
        tokio::spawn(async move { engine.triage(&id).await });
    }

    async fn triage(&self, id: &str) {
        let Ok(item) = self.inner.store.get_item(id).await else { return };
        let context = match &item.run_id {
            Some(r) => self.inner.store.get_run(r).await.ok().map(|run| {
                // The run's title comes from an event: data, never inline (#40 X2-F04).
                let title = crate::prompt::data_block("Run title", &run.title.split_whitespace().collect::<Vec<_>>().join(" "));
                match &run.summary {
                    Some(sum) => format!("From a run.\n{title}\n{}", crate::prompt::outside("Its summary", sum)),
                    None => format!("From a run.\n{title}"),
                }
            }),
            None => None,
        };
        let reg = self.registry();
        // The owner's rules (#14 slice 8): read now, never half-used.
        let rules = match std::fs::read_to_string(self.layout().root().join(hangar_core::triage::RULES_FILE)) {
            Ok(t) => match hangar_core::triage::check_rules(&hangar_core::endings::normalized(&t)) {
                Ok(()) => Some(hangar_core::endings::normalized(&t)),
                Err(why) => return self.triage_failed(id, format!("{} cannot be used: {why}", hangar_core::triage::RULES_FILE)).await,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return self.triage_failed(id, format!("{} cannot be read: {e}", hangar_core::triage::RULES_FILE)).await,
        };
        let system = match rules.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
            Some(r) => format!(
                "{}\n\n## The owner's triage rules\n\nThe owner wrote these; follow them over your own judgement.\n\n{r}",
                prompt::TRIAGE_SYSTEM
            ),
            None => prompt::TRIAGE_SYSTEM.to_string(),
        };
        let version = rules.as_deref().map(str::trim).filter(|r| !r.is_empty()).map(hangar_core::triage::rules_version);
        let agent = reg.settings.default_agent;
        let dir = self.scratch_dir("triage");
        let scratch = dir.clone();
        let req = ExecRequest {
            run_id: format!("triage-{id}"),
            workdir: dir.clone(),
            run_dir: dir,
            prompt: prompt::triage_prompt(&item, context.as_deref(), Utc::now().date_naive()),
            system_prompt: system,
            grants: self.confined(Grants::default()),
            schema: triage_schema(),
            timeout: TRIAGE_TIMEOUT,
            spec: reg.settings.complete(&ExecutorSpec::for_agent(agent, reg.settings.triage_model.clone(), Some("low".into()))),
            binary: reg.settings.binary(agent),
            env: Default::default(),
            no_tools: true,
            approver: None,
        };
        let blockers = self.agent_ready(agent).await;
        let outcome = match (self.inner.executors.get(agent.as_str()), blockers.first()) {
            (_, Some(b)) => Err(format!("{}: {}", b.detail, b.remedy.clone().unwrap_or_default())),
            (Some(ex), None) => self
                .metered(
                    crate::budget::Meter(crate::budget::Kind::Triage, item.automation_id.as_deref(), item.run_id.as_deref()),
                    &ex,
                    req,
                    CancellationToken::new(),
                    Box::new(|_| {}),
                )
                .await
                .map_err(|e| e.to_string()),
            (None, None) => Err(format!("no executor for {}", agent.name())),
        };
        let _ = std::fs::remove_dir_all(&scratch);
        let suggestion = outcome.and_then(|out| match out.structured {
            Some(v) => serde_json::from_value::<TriageSuggestion>(v).map_err(|e| format!("unexpected triage answer: {e}")),
            None => TriageSuggestion::parse(&out.text),
        });
        // Read again and save in one transaction: the owner may have edited
        // the item while Claude was thinking, and their edit is never lost.
        let now = Utc::now();
        self.save_triage(id, move |item| {
            match suggestion {
                Ok(s) => {
                    apply_suggestion(item, s);
                    item.triage.rules = version;
                }
                Err(e) => item.triage = Triage { state: TriageState::Failed, error: Some(e), ..Triage::default() },
            }
            item.updated_at = now;
        })
        .await;
    }

    /// Mark a triage failed, with why (the owner sees it on the item).
    async fn triage_failed(&self, id: &str, why: String) {
        let now = Utc::now();
        self.save_triage(id, move |item| {
            item.triage = Triage { state: TriageState::Failed, error: Some(why), ..Triage::default() };
            item.updated_at = now;
        })
        .await;
    }

    /// Change an item's triage in one transaction; an item deleted meanwhile
    /// is left alone.
    async fn save_triage(&self, id: &str, f: impl FnOnce(&mut ActionItem) + Send + 'static) {
        match self
            .inner
            .store
            .modify_item(id, move |item| {
                f(item);
                Ok(())
            })
            .await
        {
            Ok(Ok((item, _))) => self.changed(&item).await,
            Ok(Err(_)) | Err(hangar_store::StoreError::NotFound(_)) => {}
            Err(e) => tracing::warn!("could not save the triage of {id}: {e}"),
        }
    }

    /// Items still "triaging" when Hangar stopped: their detached triage died
    /// with the process, so each is marked failed with how to try again (#40
    /// X1-F09). Only an item still pending is changed; returns how many.
    pub(crate) async fn settle_pending_triage(&self) -> usize {
        let ids = match self.inner.store.pending_triage_items().await {
            Ok(ids) => ids,
            Err(e) => {
                tracing::warn!("could not look for items left triaging: {e}");
                return 0;
            }
        };
        let mut settled = 0;
        for id in ids {
            let now = Utc::now();
            self.save_triage(&id, move |item| {
                if item.triage.state == TriageState::Pending {
                    item.triage = Triage {
                        state: TriageState::Failed,
                        error: Some("Hangar stopped while the AI tool was triaging; press Triage to try again.".into()),
                        ..Triage::default()
                    };
                    item.updated_at = now;
                }
            })
            .await;
            settled += 1;
        }
        settled
    }

    /// After an item changed: re-derive its run's closure and nudge views.
    async fn changed(&self, item: &ActionItem) {
        if let Some(r) = &item.run_id {
            self.refresh_closure(r).await;
        }
        self.inner.bus.publish("item", Some(&item.id));
    }
}

/// Fill an item from Claude's suggestion without overwriting what the owner set.
fn apply_suggestion(item: &mut ActionItem, s: TriageSuggestion) {
    let untouched = item.triage.state == TriageState::Pending;
    if let Some(t) = s.title.filter(|t| !t.trim().is_empty()) {
        if untouched {
            item.title = t.trim().to_string();
        }
    }
    let (mut set_priority, mut set_owner) = (None, None);
    if untouched {
        item.priority = s.priority;
        item.owner = s.owner;
        (set_priority, set_owner) = (Some(s.priority), Some(s.owner));
    }
    let mut tags = item.tags.clone();
    // A model that read outside text may not mark an item as Hangar's own (#40 X2-F05).
    tags.extend(normalize_tags(s.tags).into_iter().filter(|t| !crate::runner::reserved_tag(t)));
    item.tags = normalize_tags(tags);
    if item.due.is_none() {
        item.due = parse_due(s.due.as_deref());
    }
    if item.how.is_none() {
        item.how = s.how.filter(|h| !h.trim().is_empty());
    }
    if item.prompt.is_none() {
        item.prompt = s.prompt.filter(|p| !p.trim().is_empty());
    }
    item.triage = Triage {
        state: TriageState::Done,
        rationale: Some(s.rationale),
        confidence: Some(s.confidence.clamp(0.0, 1.0)),
        error: None,
        set_priority,
        set_owner,
        rules: None,
        at: Some(Utc::now()),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item() -> ActionItem {
        let now = Utc::now();
        ActionItem {
            id: "i".into(),
            run_id: None,
            case_id: None,
            automation_id: None,
            title: "tell sam brief ready".into(),
            detail: String::new(),
            priority: Priority::Recommended,
            owner: Owner::Me,
            status: ItemStatus::Open,
            tags: vec!["brief".into()],
            due: None,
            source_url: None,
            how: Some("mine".into()),
            prompt: None,
            blocked_on: None,
            drop_reason: None,
            triage: Triage { state: TriageState::Pending, ..Triage::default() },
            created_at: now,
            updated_at: now,
            resolved_at: None,
        }
    }

    fn suggestion() -> TriageSuggestion {
        TriageSuggestion {
            title: Some("Tell Sam the brief is ready".into()),
            priority: Priority::Required,
            owner: Owner::Me,
            tags: vec!["Launch".into(), "brief".into()],
            due: Some("2026-12-18".into()),
            how: Some("theirs".into()),
            prompt: Some("p".into()),
            rationale: "Deadline Friday.".into(),
            confidence: 1.7,
        }
    }

    #[test]
    fn a_suggestion_fills_gaps_but_keeps_what_the_owner_wrote() {
        let mut i = item();
        apply_suggestion(&mut i, suggestion());
        assert_eq!(i.title, "Tell Sam the brief is ready");
        assert_eq!(i.priority, Priority::Required);
        assert_eq!(i.tags, ["brief", "launch"]);
        assert_eq!(i.how.as_deref(), Some("mine"));
        assert_eq!(i.prompt.as_deref(), Some("p"));
        assert_eq!(i.due.map(|d| d.to_string()).as_deref(), Some("2026-12-18"));
        assert_eq!(i.triage.state, TriageState::Done);
        assert_eq!(i.triage.confidence, Some(1.0));
    }

    #[test]
    fn a_suggestion_cannot_add_the_reserved_tags() {
        let mut i = item();
        let mut s = suggestion();
        s.tags = vec!["Hangar".into(), "#tripwire".into(), "ok".into()];
        apply_suggestion(&mut i, s);
        assert_eq!(i.tags, ["brief", "ok"]);
    }

    #[test]
    fn a_retriage_of_an_item_the_owner_already_shaped_keeps_title_owner_and_priority() {
        let mut i = item();
        i.triage.state = TriageState::Done;
        i.priority = Priority::Optional;
        apply_suggestion(&mut i, suggestion());
        assert_eq!(i.priority, Priority::Optional);
        assert_eq!(i.title, "tell sam brief ready");
    }
}
