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

/// The most captures the menu bar app may make in a minute (#91): each one starts a triage by the AI tool.
pub const MAX_APP_CAPTURES_PER_MINUTE: usize = 10;

/// The most characters one quick capture from the menu bar app holds (#91).
pub const MAX_CAPTURE_CHARS: usize = 4_000;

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
    /// Ask the AI tool to fill in owner, priority, tags and steps.
    pub triage: bool,
}

/// The longest item tag (the same as a definition's tag).
const MAX_TAG_CHARS: usize = 40;

/// Tags the owner typed for an item: trimmed and lowercased, none with a control
/// character or over 40 characters, and none of Hangar's reserved tags unless the
/// item already carries it (`already`: editing an item Hangar made keeps its own tag).
/// Spaces stay allowed; item tags are free text, unlike a definition's (#40 Y4-F08).
fn owner_tags(tags: Vec<String>, already: &[String]) -> std::result::Result<Vec<String>, String> {
    let tags = normalize_tags(tags);
    for t in &tags {
        if t.chars().count() > MAX_TAG_CHARS || t.chars().any(char::is_control) {
            return Err(format!("a tag must be at most {MAX_TAG_CHARS} characters with no control characters"));
        }
        if crate::runner::reserved_tag(t) && !already.contains(t) {
            return Err(format!("`{t}` is a tag only Hangar puts on items"));
        }
    }
    Ok(tags)
}

impl<S: crate::Scope> Engine<S> {
    /// Create an item. With `triage`, the AI tool fills in what was left unset.
    pub async fn create_item(&self, n: NewItem) -> Result<ActionItem> {
        self.create_item_via(n, None).await
    }

    /// [`Engine::create_item`], saying in the audit entry which way it came (`via`: the menu bar app).
    pub async fn create_item_via(&self, n: NewItem, via: Option<&str>) -> Result<ActionItem> {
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
        let now = self.now();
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
            tags: owner_tags(n.tags, &[]).map_err(EngineError::Invalid)?,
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
        let mut audited = json!({ "title": item.title });
        if let Some(via) = via {
            audited["via"] = json!(via);
        }
        self.audit("me", "item.created", format!("item:{}", item.id), audited).await;
        self.changed(&item).await;
        if item.run_id.is_none() {
            // Made by hand: a rule for dropped findings may be failing (#78).
            self.check_drop_measures().await;
        }
        if n.triage {
            self.spawn_triage(&item.id);
        }
        Ok(item)
    }

    /// Give back the slot reserved at `at` for a capture that was not made.
    fn release_capture_slot(&self, at: chrono::DateTime<chrono::Utc>) {
        if let Ok(mut recent) = self.inner.app_captures.lock()
            && let Some(i) = recent.iter().position(|t| *t == at)
        {
            recent.remove(i);
        }
    }

    /// Quick capture: free text becomes an item that the AI tool triages.
    pub async fn capture_item(&self, text: &str) -> Result<ActionItem> {
        self.capture_item_via(text, None).await
    }

    /// [`Engine::capture_item`] for a caller that says how it came (`menu-bar`), which the audit entry keeps. At most
    /// [`MAX_CAPTURE_CHARS`] characters: a capture is a note, and a client that holds a narrow session must not be able
    /// to fill the item list and the AI tool's triage prompt with a file.
    pub async fn capture_item_via(&self, text: &str, via: Option<&str>) -> Result<ActionItem> {
        let text = text.trim();
        let mut reserved: Option<chrono::DateTime<chrono::Utc>> = None;
        // The limits are for a caller that holds a narrow session (the menu bar app); the console's capture is as it was.
        if via.is_some() {
            let len = text.chars().count();
            if len > MAX_CAPTURE_CHARS {
                return Err(EngineError::Invalid(format!("that is {len} characters; a capture holds at most {MAX_CAPTURE_CHARS}")));
            }
            let now = self.now();
            let mut recent = self.inner.app_captures.lock().map_err(|_| EngineError::Invalid("busy".into()))?;
            while recent.front().is_some_and(|t| now - *t >= chrono::Duration::seconds(60)) {
                recent.pop_front();
            }
            if recent.len() >= MAX_APP_CAPTURES_PER_MINUTE {
                return Err(EngineError::Invalid(format!(
                    "too many captures from the menu bar app: at most {MAX_APP_CAPTURES_PER_MINUTE} a minute"
                )));
            }
            // Reserved under the same lock that counted, so requests arriving together cannot all pass; given back below
            // if the capture is not made.
            recent.push_back(now);
            reserved = Some(now);
        }
        let (title, detail) = match text.split_once('\n') {
            Some((t, d)) => (t.trim().to_string(), d.trim().to_string()),
            None => (text.to_string(), String::new()),
        };
        let made = self.create_item_via(NewItem { title, detail, triage: true, ..NewItem::default() }, via).await;
        // The slot stays with a capture that was made, and goes back when it was refused.
        if made.is_err()
            && let Some(at) = reserved
        {
            self.release_capture_slot(at);
        }
        made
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
        if seen.status != ItemStatus::Dropped && item.status == ItemStatus::Dropped {
            // Only here: the owner's own edit. The engine closes items elsewhere.
            self.record_drop(&item).await;
        }
        self.changed(&item).await;
        Ok((item, seen))
    }

    /// Read, patch and save in one transaction: the item after and before.
    async fn patch_item_cas(&self, id: &str, patch: &ItemPatch) -> Result<(ActionItem, ActionItem)> {
        let (patch, now) = (patch.clone(), self.now());
        // Tags the owner types are checked here, at the boundary (#40 Y4-F08).
        let wanted = patch.tags.clone();
        let added = patch.add_tags.clone();
        let decides = patch.priority.is_some() || patch.owner.is_some() || patch.title.is_some();
        self.inner
            .store
            .modify_item(id, move |item| {
                // The owner deciding while the AI tool is still triaging wins over it.
                if item.triage.state == TriageState::Pending && decides {
                    item.triage.state = TriageState::None;
                }
                if let Some(t) = &wanted {
                    owner_tags(t.clone(), &item.tags)?;
                }
                if let Some(t) = &added {
                    owner_tags(t.clone(), &item.tags)?;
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
            for (field, c) in hangar_core::triage::corrections(&before, (item.priority, item.owner), self.now()) {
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

    /// Close an item the engine looks after, only while it is still
    /// unresolved, in one transaction: an owner's decision made in the same
    /// moment (a drop with its reason, a reopen) is never overwritten from a
    /// stale copy (rule 6). The item after, or `None` when it was already
    /// decided or is gone.
    pub(crate) async fn close_item_if_open(&self, id: &str, status: ItemStatus, drop_reason: Option<String>) -> Option<ActionItem> {
        let now = self.now();
        let closed = self
            .inner
            .store
            .modify_item(id, move |item| {
                if item.status.is_resolved() {
                    return Err("already decided".into());
                }
                item.status = status;
                item.resolved_at = Some(now);
                item.updated_at = now;
                if drop_reason.is_some() {
                    item.drop_reason = drop_reason;
                }
                Ok(())
            })
            .await;
        closed.ok().and_then(std::result::Result::ok).map(|(after, _)| after)
    }

    /// Ask the AI tool to triage an item again.
    pub async fn retriage_item(&self, id: &str) -> Result<ActionItem> {
        let now = self.now();
        // Only the triage changes, in one transaction, so a decision made
        // meanwhile stands.
        let (item, _) = self
            .inner
            .store
            .modify_item(id, move |item| {
                item.triage = Triage { state: TriageState::Pending, ..Triage::default() };
                item.updated_at = now;
                Ok(())
            })
            .await?
            .map_err(EngineError::Invalid)?;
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
            prompt: prompt::triage_prompt(&item, context.as_deref(), self.now().date_naive()),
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
        // the item while the AI tool was thinking, and their edit is never lost.
        let now = self.now();
        self.save_triage(id, move |item| {
            match suggestion {
                Ok(s) => {
                    apply_suggestion(item, s, now);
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
        let now = self.now();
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
            let now = self.now();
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

/// Fill an item from the AI tool's suggestion without overwriting what the owner set.
fn apply_suggestion(item: &mut ActionItem, s: TriageSuggestion, now: chrono::DateTime<Utc>) {
    let untouched = item.triage.state == TriageState::Pending;
    if let Some(t) = s.title.filter(|t| !t.trim().is_empty())
        && untouched
    {
        item.title = t.trim().to_string();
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
        at: Some(now),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #40 Y3-F09: the engine closes an item only while it is open, and
    /// retriage changes only the triage; an owner's decision in the same
    /// moment stands.
    #[tokio::test]
    async fn engine_writers_do_not_overwrite_an_owners_decision() {
        let home = tempfile::tempdir().expect("tempdir");
        std::fs::write(home.path().join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        let e = Engine::builder(home.path()).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        let mut dropped = item();
        dropped.id = "dropped".into();
        dropped.status = ItemStatus::Dropped;
        dropped.drop_reason = Some("not mine".into());
        let mut open = item();
        open.id = "open".into();
        e.store().save_items(vec![dropped, open]).await.expect("save");

        assert!(e.close_item_if_open("dropped", ItemStatus::Done, None).await.is_none(), "already decided");
        let kept = e.store().get_item("dropped").await.expect("item");
        assert_eq!((kept.status, kept.drop_reason.as_deref()), (ItemStatus::Dropped, Some("not mine")));
        assert!(e.close_item_if_open("gone", ItemStatus::Done, None).await.is_none(), "no such item");
        let closed = e.close_item_if_open("open", ItemStatus::Dropped, Some("why".into())).await.expect("closed");
        assert_eq!((closed.status, closed.drop_reason.as_deref()), (ItemStatus::Dropped, Some("why")));

        // Retriage leaves what the owner decided alone.
        e.store()
            .modify_item("dropped", |i| {
                i.status = ItemStatus::Open;
                i.title = "owner's title".into();
                Ok(())
            })
            .await
            .expect("edit")
            .expect("ok");
        let again = e.retriage_item("dropped").await.expect("retriage");
        assert_eq!((again.title.as_str(), again.status), ("owner's title", ItemStatus::Open));
        assert!(matches!(e.retriage_item("gone").await, Err(EngineError::NotFound(_))));
    }

    #[test]
    fn owner_tags_refuse_control_characters_length_and_reserved_tags_unless_already_there() {
        assert_eq!(owner_tags(vec![" #Trip ".into(), "two words".into()], &[]).expect("fine"), ["trip", "two words"]);
        assert!(owner_tags(vec!["a\u{0}".into()], &[]).is_err());
        assert!(owner_tags(vec!["x".repeat(41)], &[]).is_err());
        assert!(owner_tags(vec!["x".repeat(40)], &[]).is_ok());
        assert!(owner_tags(vec!["tripwire".into()], &[]).is_err());
        // An item Hangar made keeps its own tag when the owner edits the others.
        assert_eq!(owner_tags(vec!["hangar".into(), "mine".into()], &["hangar".into()]).expect("kept"), ["hangar", "mine"]);
    }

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
        apply_suggestion(&mut i, suggestion(), chrono::Utc::now());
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
        apply_suggestion(&mut i, s, chrono::Utc::now());
        assert_eq!(i.tags, ["brief", "ok"]);
    }

    #[test]
    fn a_retriage_of_an_item_the_owner_already_shaped_keeps_title_owner_and_priority() {
        let mut i = item();
        i.triage.state = TriageState::Done;
        i.priority = Priority::Optional;
        apply_suggestion(&mut i, suggestion(), chrono::Utc::now());
        assert_eq!(i.priority, Priority::Optional);
        assert_eq!(i.title, "tell sam brief ready");
    }
}

#[cfg(test)]
mod slot_tests {

    #[test]
    fn a_reserved_capture_slot_goes_back_only_when_given_back() {
        let t = tempfile::tempdir().expect("tempdir");
        let e = crate::Engine::builder(t.path()).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        let (a, b) = (chrono::Utc::now(), chrono::Utc::now() + chrono::Duration::seconds(1));
        e.inner.app_captures.lock().expect("lock").extend([a, b]);
        e.release_capture_slot(a);
        assert_eq!(e.inner.app_captures.lock().expect("lock").iter().copied().collect::<Vec<_>>(), [b]);
        e.release_capture_slot(a); // already gone: nothing happens
        assert_eq!(e.inner.app_captures.lock().expect("lock").len(), 1);
    }
}
