//! The friction log (#41): how much effort Hangar asks of its owner, measured
//! on this machine and never sent anywhere.
//!
//! Every moment the engine knows (a draft ready, decided, a run waiting on the
//! owner, a notification, the Inbox's length) calls [`Engine::friction`], and
//! the page's own events arrive in batches through
//! [`Engine::record_page_friction`]. What is kept is only what
//! `hangar_core::friction::Event` can hold: kinds, ids, counts, durations, size
//! buckets and times. This module has no network code and spawns no program;
//! export writes a local file and nothing else.
//!
//! **Never in the way.** [`Engine::friction`] returns at once: the write runs in
//! its own task, a failed write (a full disk) drops the event, and more than
//! [`MAX_PENDING`] writes waiting drops new events instead of queueing.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use chrono::{DateTime, Utc};
use hangar_core::friction::{self, Event, Incoming, Kind, MAX_BATCH, RETENTION_DAYS, Summary, Tag};
use hangar_core::model::Draft;
use serde::Serialize;
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// Writes waiting at once; past this, new events are dropped.
const MAX_PENDING: usize = 1000;

/// A friction log's state and its summaries, as the page shows them.
#[derive(Debug, Clone, Serialize)]
pub struct FrictionView {
    /// `friction_log` in `hangar.yaml`.
    pub enabled: bool,
    pub events: usize,
    pub since: Option<DateTime<Utc>>,
    pub retention_days: i64,
    pub max_events: usize,
    pub summary: Summary,
}

/// The format of an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Json => "json",
        }
    }
}

impl std::str::FromStr for Format {
    type Err = EngineError;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "csv" => Ok(Format::Csv),
            "json" => Ok(Format::Json),
            other => Err(EngineError::Invalid(format!("unknown export format `{other}` (use csv or json)"))),
        }
    }
}

/// Where an export went.
#[derive(Debug, Clone, Serialize)]
pub struct Exported {
    pub path: PathBuf,
    pub events: usize,
}

pub(crate) fn tag(s: &str) -> Option<Tag> {
    Tag::new(s).ok()
}

fn ms(d: chrono::Duration) -> u64 {
    d.num_milliseconds().max(0) as u64
}

impl<S: crate::Scope> Engine<S> {
    /// Whether `friction_log` is on.
    pub fn friction_on(&self) -> bool {
        self.registry().settings.friction_log
    }

    /// Record one event of this process, best effort and without waiting. `fill` sets its fields.
    pub(crate) fn friction(&self, kind: Kind, fill: impl FnOnce(&mut Event)) {
        if !self.friction_on() {
            return;
        }
        let mut e = Event::new(&self.inner.friction_session, kind, self.now());
        e.mono_ms = self.inner.clock.mono().since(self.inner.friction_clock).as_millis() as u64;
        fill(&mut e);
        if self.inner.friction_pending.fetch_add(1, Ordering::SeqCst) >= MAX_PENDING {
            self.inner.friction_pending.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.inner.friction_pending.fetch_sub(1, Ordering::SeqCst);
            return;
        };
        let (store, engine) = (self.inner.store.clone(), std::sync::Arc::clone(&self.inner));
        handle.spawn(async move {
            // Counted down however the write ends, a panic included, so a flush never waits for a write
            // that is gone.
            struct Written(std::sync::Arc<crate::engine::Inner>);
            impl Drop for Written {
                fn drop(&mut self) {
                    self.0.friction_pending.fetch_sub(1, Ordering::SeqCst);
                }
            }
            let _written = Written(engine);
            if let Err(err) = store.add_friction(vec![e]).await {
                tracing::debug!("a friction event was dropped: {err}");
            }
        });
    }

    /// Wait (a few seconds at most) until every event recorded so far is written. For tests and exports.
    pub async fn friction_flush(&self) {
        for _ in 0..400 {
            if self.inner.friction_pending.load(Ordering::SeqCst) == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    // ---- the moments the engine knows ----------------------------------------------

    /// A draft is waiting for the owner.
    pub(crate) fn friction_draft_ready(&self, d: &Draft) {
        self.friction(Kind::DraftReady, |e| {
            e.entity = tag(&d.id);
            e.automation = tag(&d.automation_id);
            e.action = tag(&d.action);
        });
    }

    /// The owner decided a draft: `current` as it was proposed, `edited` as approved (the same text is an approval as is).
    /// `batch`: how many drafts the owner decided together (#45), or `None` for one on its own.
    pub(crate) fn friction_decided(&self, current: &Draft, edited: &Draft, via: hangar_core::remote::Via, batch: Option<u32>) {
        let changed = current.body != edited.body || current.subject != edited.subject || current.target != edited.target;
        let (how, bucket) = if changed {
            (friction::How::Edit, Some(friction::edit_bucket(&current.body, &edited.body)))
        } else {
            (friction::How::Approve, None)
        };
        self.friction_decision(current, how, bucket, via, batch);
    }

    /// The owner rejected a draft.
    pub(crate) fn friction_rejected(&self, d: &Draft, via: hangar_core::remote::Via, batch: Option<u32>) {
        self.friction_decision(d, friction::How::Reject, None, via, batch);
    }

    /// `via`: where it was decided (`inbox`, `telegram`, `slack`), kept as the event's element (#43).
    /// A decision made in a batch (#45) carries `flag: true` and the batch's size as `count`.
    fn friction_decision(
        &self,
        d: &Draft,
        how: friction::How,
        bucket: Option<friction::Bucket>,
        via: hangar_core::remote::Via,
        batch: Option<u32>,
    ) {
        self.friction(Kind::DraftDecided, |e| {
            e.element = tag(via.as_str());
            e.entity = tag(&d.id);
            e.automation = tag(&d.automation_id);
            e.action = tag(&d.action);
            e.how = Some(how);
            e.bucket = bucket;
            e.flag = batch.map(|_| true);
            e.count = batch;
            // Spans restarts, so it is the difference of two saved times.
            e.duration_ms = Some(ms(self.now() - d.created_at));
        });
    }

    /// An automatic send went out without the owner.
    pub(crate) fn friction_auto_sent(&self, d: &Draft) {
        self.friction(Kind::DraftAutoSent, |e| {
            e.entity = tag(&d.id);
            e.automation = tag(&d.automation_id);
            e.action = tag(&d.action);
        });
    }

    /// A moment of the trust loop: a suggestion offered, accepted, rejected or put back, by its family.
    pub(crate) fn friction_suggestion(&self, kind: Kind, family: &str) {
        self.friction(kind, |e| e.element = tag(&family.replace(' ', "_")));
    }

    /// A notification went to a channel (or was held for its summary).
    /// `critical`: the alert was critical, which quiet hours never hold (#76): `flag` says so, so what a quiet window
    /// would hold can be counted without it.
    pub(crate) fn friction_notification(&self, channel: &str, alert_kind: &str, link: Option<&str>, held: bool, critical: bool) {
        let kind = if held { Kind::NotificationHeld } else { Kind::NotificationSent };
        self.friction(kind, |e| {
            e.flag = Some(critical);
            e.element = tag(&format!("{channel}.{alert_kind}"));
            // `inbox/<draft id>` links name the draft the notification is about.
            e.entity = link.and_then(|l| l.strip_prefix("inbox/")).and_then(tag);
        });
    }

    /// Held notifications went out as one message (#50): `how` is `digest` or `quiet`, `n` how many were
    /// folded in. A count and an id, never text.
    pub(crate) fn friction_folded(&self, channel: &str, how: &str, n: usize) {
        self.friction(Kind::NotificationFolded, |e| {
            e.element = tag(&format!("{channel}.{how}"));
            e.count = Some(u32::try_from(n).unwrap_or(u32::MAX));
        });
    }

    /// A run is waiting on something only the owner can do.
    /// Every friction write about a run goes through here or `friction_hold_released`, which leave
    /// eval and shadow runs out: nobody is waiting on those (#48).
    pub(crate) fn friction_run_waiting(&self, run: &hangar_core::model::Run, why: &str) {
        if run.is_eval() {
            return;
        }
        self.friction(Kind::RunWaiting, |e| {
            e.entity = tag(&run.id);
            e.automation = tag(&run.automation_id);
            e.element = tag(why);
        });
    }

    /// A hold ended after `held`: the owner cleared it, or (`why` = `verify`) Hangar's own safety
    /// check finished and released the run, which the summaries keep apart.
    pub(crate) fn friction_hold_released(&self, run: &hangar_core::model::Run, held: chrono::Duration, why: Option<&str>) {
        if run.is_eval() {
            return;
        }
        self.friction(Kind::HoldReleased, |e| {
            e.entity = tag(&run.id);
            e.automation = tag(&run.automation_id);
            e.element = why.and_then(tag);
            e.duration_ms = Some(ms(held));
        });
    }

    /// A step of an automation's creation or a fix, with the automation it is about.
    pub(crate) fn friction_step(&self, kind: Kind, entity: Option<&str>) {
        self.friction_step_of(kind, entity, None);
    }

    /// A step with the id of the flow it belongs to in `element`: the steps of one New… flow or
    /// one described draft are joined on these ids, never on their order or their times.
    pub(crate) fn friction_step_of(&self, kind: Kind, entity: Option<&str>, element: Option<&str>) {
        self.friction(kind, |e| {
            e.entity = entity.and_then(tag);
            e.element = element.and_then(tag);
        });
    }

    /// [`Engine::friction_step_of`] saying which way the automation is being made (#48): the step names
    /// stay the same, `how` is the path.
    pub(crate) fn friction_step_how(&self, kind: Kind, entity: Option<&str>, element: Option<&str>, how: friction::How) {
        self.friction(kind, |e| {
            e.entity = entity.and_then(tag);
            e.element = element.and_then(tag);
            e.how = Some(how);
        });
    }

    /// Record one event and wait for the write, for a step that something else is decided on. `true`
    /// when this call added the row: with the log off, a failed write, or a one-time step that is in the
    /// log already (the unique index `friction_once`, #63) it is `false`.
    pub(crate) async fn friction_now(&self, kind: Kind, fill: impl FnOnce(&mut Event)) -> bool {
        if !self.friction_on() {
            return false;
        }
        let mut e = Event::new(&self.inner.friction_session, kind, self.now());
        e.mono_ms = self.inner.clock.mono().since(self.inner.friction_clock).as_millis() as u64;
        fill(&mut e);
        match self.inner.store.add_friction(vec![e]).await {
            Ok(n) => n == 1,
            Err(err) => {
                tracing::debug!("a friction event was dropped: {err}");
                false
            }
        }
    }

    /// Record `kind` for `id` once ever, on this home: the database decides (a unique index on the
    /// one-time kinds), so a second process or a second call at the same moment records nothing.
    pub(crate) async fn friction_step_once(&self, kind: Kind, id: &str) -> bool {
        self.friction_now(kind, |e| e.entity = tag(id)).await
    }

    /// After a run ends: the first run of an automation made with New…, and the first good run of this home.
    pub(crate) async fn friction_after_run(&self, run: &hangar_core::model::Run) {
        if !self.friction_on() || run.is_eval() {
            return;
        }
        let store = &self.inner.store;
        let id = run.automation_id.as_str();
        // `new.saved` is written before its save returns, so there is nothing queued to wait for.
        if store.has_friction(Kind::NewSaved, id).await.unwrap_or(false) {
            self.friction_step_once(Kind::NewFirstRun, id).await;
        }
        // The look is only to spare the run count on every run; the insert below is what decides.
        if run.status == hangar_core::enums::RunStatus::Succeeded
            && store.first_friction(Kind::SetupFirstGoodRun).await.is_ok_and(|f| f.is_none())
        {
            let good = store
                .list_runs(hangar_store::RunFilter {
                    statuses: vec![hangar_core::enums::RunStatus::Succeeded],
                    limit: Some(2),
                    ..Default::default()
                })
                .await
                .map(|r| r.len())
                .unwrap_or(0);
            // Only a home whose first run this is: an older home has no "first".
            if good == 1 {
                let born = std::fs::metadata(self.layout().root()).and_then(|m| m.created()).ok().map(DateTime::<Utc>::from);
                if let Some(born) = born {
                    self.friction_now(Kind::SetupFirstGoodRun, |e| e.duration_ms = Some(ms(self.now() - born))).await;
                }
            }
        }
    }

    /// Every 15 minutes with the scheduler: the Inbox's length and its oldest waiting draft, and old events pruned.
    pub(crate) async fn friction_maintain(&self) {
        if let Err(e) = self.inner.store.prune_friction().await {
            tracing::debug!("the friction log could not be pruned: {e}");
        }
        if !self.friction_on() {
            return;
        }
        let Ok(overview) = self.overview().await else { return };
        let oldest = self
            .inner
            .store
            .list_drafts(hangar_store::DraftFilter {
                statuses: vec![hangar_core::enums::DraftStatus::Pending],
                uncapped: true,
                ..Default::default()
            })
            .await
            .ok()
            .and_then(|d| d.iter().map(|d| d.created_at).min());
        self.friction(Kind::InboxSample, |e| {
            e.count = Some(overview.inbox.min(u32::MAX as usize) as u32);
            e.duration_ms = Some(oldest.map(|o| ms(self.now() - o)).unwrap_or(0));
        });
    }

    // ---- the page's events, the summaries, export and delete --------------------------

    /// A batch from one browser tab: best effort, capped, and only the kinds a page may say. Returns how many were kept.
    pub async fn record_page_friction(&self, session: &str, batch: Vec<Incoming>) -> usize {
        let Some(session) = tag(session) else { return 0 };
        if !self.friction_on() {
            return 0;
        }
        let at = self.now();
        let events: Vec<Event> = batch.into_iter().take(MAX_BATCH).filter_map(|i| i.into_event(&session, at)).collect();
        if events.is_empty() {
            return 0;
        }
        match self.inner.store.add_friction(events).await {
            Ok(n) => n,
            Err(e) => {
                tracing::debug!("a batch of friction events was dropped: {e}");
                0
            }
        }
    }

    /// The numbers: the log's extent and the summaries over the retention window.
    pub async fn friction_view(&self) -> Result<FrictionView> {
        self.friction_flush().await;
        let now = self.now();
        let events = self.inner.store.friction_since(now - chrono::Duration::days(RETENTION_DAYS)).await?;
        let (count, since) = self.inner.store.friction_extent().await?;
        Ok(FrictionView {
            enabled: self.friction_on(),
            events: count,
            since,
            retention_days: RETENTION_DAYS,
            max_events: friction::MAX_EVENTS,
            summary: friction::summarise(&events, now),
        })
    }

    /// Write the log to a local file: `out`, or a new file under `exports/` in the home. Never overwrites.
    pub async fn friction_export(&self, format: Format, out: Option<&Path>) -> Result<Exported> {
        self.friction_flush().await;
        // What the log promises to keep, no more: rows past the retention go before they are handed
        // out, though no scheduler has run to prune them (#41 review FPRIV-F05).
        let _ = self.inner.store.prune_friction().await;
        let events = self.inner.store.friction_since(DateTime::<Utc>::MIN_UTC).await?;
        let text = match format {
            Format::Csv => friction::to_csv(&events),
            Format::Json => serde_json::to_string_pretty(&events).map_err(|e| EngineError::Invalid(e.to_string()))?,
        };
        let path = match out {
            Some(p) => p.to_path_buf(),
            None => {
                let dir = self.layout().root().join("exports");
                hangar_store::private_dir(&dir).map_err(|e| EngineError::Io(format!("exports/: {e}")))?;
                // Milliseconds and a few random digits: two exports in one moment never meet.
                let stamp = self.now().format("%Y%m%d-%H%M%S%.3f").to_string().replace('.', "");
                dir.join(format!("friction-{stamp}-{}.{}", &hangar_core::model::new_id()[20..24], format.extension()))
            }
        };
        write_new_private(&path, &text).map_err(|e| EngineError::Io(format!("{}: {e}", path.display())))?;
        self.audit("me", "friction.exported", "friction".into(), json!({ "events": events.len(), "format": format.extension() })).await;
        Ok(Exported { path, events: events.len() })
    }

    /// Delete every event.
    pub async fn delete_friction(&self) -> Result<usize> {
        self.friction_flush().await;
        let n = self.inner.store.delete_friction().await?;
        self.audit("me", "friction.deleted", "friction".into(), json!({ "events": n })).await;
        Ok(n)
    }
}

impl Engine {
    /// Turn the log on or off: the `friction_log` line of `hangar.yaml`.
    pub async fn set_friction_log(&self, on: bool) -> Result<()> {
        let line = format!("friction_log: {on}");
        let rel = self
            .edit_definition(
                &self.layout().settings(),
                |t| Ok(hangar_core::tag_edit::set_top_entry(t, "friction_log", Some(&line), &[])),
                "this setting",
            )
            .await?;
        // `since` is Hangar's own clock, which the friction log's times are also on (#76 reads it).
        self.audit("me", "settings.friction_log", "settings".into(), json!({ "on": on, "file": rel, "since": self.now() })).await;
        Ok(())
    }
}

/// A new file, readable by this user only; an existing file is never replaced.
pub(crate) fn write_new_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    // A file this call made and could not finish is removed, so the retry is not met by half of it.
    let done = f.write_all(text.as_bytes()).and_then(|()| f.sync_all());
    if done.is_err() {
        let _ = std::fs::remove_file(path);
    }
    done
}
