//! The scheduler: schedules, event sources and knowledge refresh.
//!
//! One loop wakes every `tick_secs`. Each tick it reloads changed definitions,
//! fires due schedules, polls due event sources (each at most once at a time) and
//! refreshes due knowledge packs. Nothing fires while everything is paused, and a
//! paused or disabled automation never fires (manual runs still work).

use std::time::Duration;

use chrono::{DateTime, Local, TimeZone, Utc};
use futures::FutureExt as _;
use hangar_core::alerts::{Alert, Kind as AlertKind};
use hangar_core::enums::{CaseCloser, CaseStatus, CatchUp, EventOutcome, TriggerKind};
use hangar_core::model::{Case, EventRecord, Run, new_id};
use hangar_core::spec::automation::{EventSourceSpec, FirstPoll, OnUpdate, TriggerSpec};
use hangar_core::spec::parse_cron;
use hangar_store::TriggerState;
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::runner::StartRun;
use crate::{Engine, EngineError, Result, knowledge, process};

/// How long one poll of an event source may take.
const POLL_TIMEOUT: Duration = Duration::from_secs(120);
/// How often the scheduler looks for stalled cases.
const STALE_EVERY: Duration = Duration::from_secs(15 * 60);
/// The most runs one schedule fires to catch up (`catch_up: all`).
pub const MAX_CATCH_UP: usize = 10;

/// How many runs a schedule owes between `last` and `now`, in local time, when
/// the scheduler wakes every `tick_secs`.
pub fn due_runs(schedule: &cron::Schedule, last: DateTime<Utc>, now: DateTime<Utc>, catch_up: CatchUp, tick_secs: u64) -> usize {
    due_runs_in(&Local, schedule, last, now, catch_up, tick_secs)
}

/// When the schedule `cron` next fires after `now`, in local time; `None` if
/// the expression is invalid or never fires again.
pub fn next_fire(cron: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    next_fire_in(&Local, cron, now)
}

/// [`next_fire`] in a given time zone.
pub fn next_fire_in<Z: TimeZone>(tz: &Z, cron: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    parse_cron(cron).ok()?.after(&now.with_timezone(tz)).next().map(|t| t.with_timezone(&Utc))
}

/// [`due_runs`] in a given time zone.
pub fn due_runs_in<Z: TimeZone>(
    tz: &Z,
    schedule: &cron::Schedule,
    last: DateTime<Utc>,
    now: DateTime<Utc>,
    catch_up: CatchUp,
    tick_secs: u64,
) -> usize {
    let ticks: Vec<DateTime<Utc>> =
        schedule.after(&last.with_timezone(tz)).map(|t| t.with_timezone(&Utc)).take_while(|t| *t <= now).take(MAX_CATCH_UP + 1).collect();
    match (ticks.last(), catch_up) {
        (None, _) => 0,
        (Some(_), CatchUp::All) => ticks.len().min(MAX_CATCH_UP),
        (Some(_), CatchUp::Latest) => 1,
        // Only a tick that just happened counts; older ones are skipped. "Just"
        // is two scheduler ticks (at least two minutes), so a long tick does not
        // make every fire look old (#40 RUN-F05).
        (Some(latest), CatchUp::Skip) => {
            let window =
                chrono::Duration::seconds(i64::try_from(tick_secs.saturating_mul(2)).unwrap_or(i64::MAX)).max(chrono::Duration::minutes(2));
            usize::from(now - *latest < window)
        }
    }
}

/// Whether `event` satisfies every `field → regex` rule. Missing fields fail.
pub fn matches(event: &Value, rules: &std::collections::BTreeMap<String, String>) -> bool {
    rules.iter().all(|(field, pattern)| {
        let Ok(re) = Regex::new(pattern) else { return false };
        match event.get(field) {
            Some(Value::String(s)) => re.is_match(s),
            Some(Value::Null) | None => false,
            Some(other) => re.is_match(&other.to_string()),
        }
    })
}

/// Parse an event source's output: one JSON object per line, each with an `id`.
pub fn parse_events(stdout: &str) -> (Vec<Value>, Vec<String>) {
    let mut events = Vec::new();
    let mut problems = Vec::new();
    for (n, line) in stdout.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        match serde_json::from_str::<Value>(line) {
            Ok(Value::Object(mut o)) => match o.get("id").cloned() {
                Some(Value::String(s)) if !s.trim().is_empty() => events.push(Value::Object(o)),
                Some(Value::Number(n)) => {
                    o.insert("id".into(), Value::String(n.to_string()));
                    events.push(Value::Object(o));
                }
                _ => problems.push(format!("line {}: no `id`", n + 1)),
            },
            Ok(_) => problems.push(format!("line {}: not a JSON object", n + 1)),
            Err(e) => problems.push(format!("line {}: {e}", n + 1)),
        }
    }
    (events, problems)
}

fn field(event: &Value, key: &str) -> Option<String> {
    match event.get(key)? {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

impl Engine {
    /// Run the scheduler until the process exits.
    pub fn spawn_scheduler(&self) -> tokio::task::JoinHandle<()> {
        let engine = self.clone();
        tokio::spawn(async move {
            // Health is shown everywhere; have it ready instead of "unchecked".
            engine.refresh_health_in_background();
            loop {
                // A panic in one tick is logged and the next tick runs: a dead
                // loop would stop every schedule while the UI looks healthy
                // (#40 X1-F12).
                if std::panic::AssertUnwindSafe(engine.tick()).catch_unwind().await.is_err() {
                    tracing::error!("the scheduler's tick panicked; it keeps going");
                }
                let secs = engine.registry().settings.tick_secs;
                tokio::time::sleep(Duration::from_secs(secs)).await;
            }
        })
    }

    /// One pass of the scheduler.
    pub async fn tick(&self) {
        // Daily alert summaries (#31) first: they go even while everything is
        // paused or the disk is nearly full, when they matter most.
        self.spawn_digests();
        self.reload_if_changed();
        if self.inner.store.paused_all().await.unwrap_or(false) {
            return;
        }
        let stale_due = self.inner.stale_checked.lock().map(|mut t| {
            let due = t.is_none_or(|at| at.elapsed() >= STALE_EVERY);
            if due {
                *t = Some(std::time::Instant::now());
            }
            due
        });
        if stale_due.unwrap_or(false) {
            self.check_stale_cases().await;
            self.check_deadlines().await;
            self.check_suggestions().await;
            self.check_disk().await;
            self.prune_workspaces().await;
        }
        // A nearly full disk (#19): nothing fires and no knowledge pack is
        // refreshed, so events wait at their source and schedules catch up
        // as they are set to.
        if self.disk_waits().await {
            return;
        }
        let reg = self.registry();
        let now = Utc::now();
        for a in reg.automations.values().filter(|a| a.spec.enabled) {
            let state = self.inner.store.trigger_state(&a.id).await.unwrap_or_default();
            // Paused by the owner, or held after possible prompt injection:
            // nothing is polled or fired, so events wait at their source.
            if state.paused || state.tripped_by.is_some() {
                continue;
            }
            // Over a monthly cap (#5): nothing fires, so events wait at their source.
            if !matches!(a.spec.trigger, TriggerSpec::Manual) {
                if let Some(r) = self.over_budget(Some(&a.id)).await {
                    self.budget_reached(&r).await;
                    continue;
                }
            }
            match &a.spec.trigger {
                TriggerSpec::Manual => {}
                TriggerSpec::Schedule { cron, catch_up } => self.tick_schedule(&a.id, cron, *catch_up, state, now).await,
                TriggerSpec::Event { source, .. } => {
                    let due = state.last_polled_at.is_none_or(|t| now - t >= chrono::Duration::seconds(source.interval_secs() as i64));
                    if due {
                        self.spawn_poll(&a.id);
                    }
                }
            }
        }
        for k in reg.knowledge.values() {
            let Some(cron) = &k.spec.refresh else { continue };
            let Ok(schedule) = parse_cron(cron) else { continue };
            let state = self.inner.store.knowledge_state(&k.id).await.unwrap_or_default();
            let Some(last) = state.last_attempt_at else {
                // Start counting from now; the first refresh happens at the next tick of the cron.
                let _ =
                    self.inner.store.set_knowledge_state(&k.id, hangar_store::KnowledgeState { last_attempt_at: Some(now), ..state }).await;
                continue;
            };
            if due_runs(&schedule, last, now, CatchUp::Latest, self.registry().settings.tick_secs) > 0 {
                let engine = self.clone();
                let id = k.id.clone();
                tokio::spawn(async move {
                    let _ = engine.refresh_knowledge(&id).await;
                });
            }
        }
    }

    async fn tick_schedule(&self, id: &str, cron: &str, catch_up: CatchUp, state: TriggerState, now: DateTime<Utc>) {
        let Ok(schedule) = parse_cron(cron) else { return };
        // Only `last_fired_at` is written, never the snapshot: a pause set
        // since it was read stands (#40 RUN-F09).
        let Some(last) = state.last_fired_at else {
            let _ = self.inner.store.set_last_fired(id, now).await;
            return;
        };
        let n = due_runs(&schedule, last, now, catch_up, self.registry().settings.tick_secs);
        let _ = self.inner.store.set_last_fired(id, now).await;
        for _ in 0..n {
            let req = StartRun { trigger: TriggerKind::Schedule, actor: "hangar".into(), ..StartRun::manual(Map::new()) };
            if let Err(e) = self.start_run(id, req).await {
                self.scheduled_start_failed(id, &e).await;
            }
        }
    }

    /// A due scheduled run that could not be created: the fire is spent, so
    /// the owner is told (a required item and an alert) instead of finding a
    /// run missing (#40 RUN-F08). A `Conflict` is a deliberate refusal that
    /// already has its own record (a held automation, a reached budget, a
    /// stopping Hangar) and only gets a log line.
    async fn scheduled_start_failed(&self, id: &str, e: &EngineError) {
        tracing::warn!("scheduled run of {id} failed to start: {e}");
        if matches!(e, EngineError::Conflict(_)) {
            return;
        }
        let title = format!("The scheduled run of {id} could not start");
        // One open item says it: a schedule that keeps failing (every minute,
        // or many fires caught up in one tick) adds no more until it is closed.
        let open = hangar_store::ItemFilter { automation_id: Some(id.to_string()), ..hangar_store::ItemFilter::unresolved() };
        if self.inner.store.list_items(open).await.is_ok_and(|items| items.iter().any(|i| i.title == title)) {
            return;
        }
        let detail = format!("The run due on {id}'s schedule was not created: {e}");
        let now = Utc::now();
        let item = hangar_core::model::ActionItem {
            id: new_id(),
            run_id: None,
            case_id: None,
            automation_id: Some(id.to_string()),
            title: hangar_core::analyse::cut(&title, 200),
            detail: detail.clone(),
            priority: hangar_core::enums::Priority::Required,
            owner: hangar_core::enums::Owner::Me,
            status: hangar_core::enums::ItemStatus::Open,
            tags: vec![crate::runner::ENGINE_TAG.into()],
            due: None,
            source_url: None,
            how: Some("Fix what the message says, then start the run by hand: this fire will not be retried.".into()),
            prompt: None,
            blocked_on: None,
            drop_reason: None,
            triage: hangar_core::model::Triage::default(),
            created_at: now,
            updated_at: now,
            resolved_at: None,
        };
        let _ = self.inner.store.save_items(vec![item]).await;
        self.alert(Alert::new(AlertKind::System).of(id).at(format!("automations/{id}")), &title, &detail);
        self.inner.bus.publish("item", None);
    }

    fn spawn_poll(&self, id: &str) {
        let claimed = self.inner.polling.lock().map(|mut p| p.insert(id.to_string())).unwrap_or(false);
        if !claimed {
            return;
        }
        let engine = self.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            // The claim ends however this task does, a panic included (#40 X1-F12).
            let _claim = crate::engine::PollClaim(engine.clone(), id.clone());
            if let Err(e) = engine.poll(&id).await {
                tracing::warn!("polling {id} failed: {e}");
            }
        });
    }

    /// Poll an automation's event source once. Returns the runs it started.
    pub async fn poll(&self, id: &str) -> Result<Vec<Run>> {
        let reg = self.registry();
        let a = reg.automations.get(id).ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        // Held after possible prompt injection: events wait at their source.
        self.refuse_if_held(id).await?;
        let TriggerSpec::Event { source, first_poll, .. } = &a.spec.trigger else {
            return Err(EngineError::Invalid(format!("{id} has no event trigger")));
        };
        let EventSourceSpec::Command { command, .. } = source;
        let state = self.inner.store.trigger_state(id).await?;
        let mut spec = process::Spec::from_argv(command, &a.dir, POLL_TIMEOUT).map_err(EngineError::Invalid)?;
        spec.env.insert("HANGAR_AUTOMATION".into(), id.to_string());
        if let Some(t) = state.last_polled_at {
            spec.env.insert("HANGAR_LAST_POLLED_AT".into(), t.to_rfc3339());
        }
        let started = Utc::now();
        let out = process::run(spec, None).await;
        let interval = source.interval_secs();
        // Only what a poll owns is written (a pause set meanwhile stands, #22).
        let failed = match &out {
            Ok(o) if o.success() => None,
            Ok(o) => Some(format!("the event source failed: {}", o.summary())),
            Err(e) => Some(format!("could not run the event source: {e}")),
        };
        if let Some(error) = failed {
            self.source_failed(id, started, error, interval).await?;
            self.inner.bus.publish("trigger", Some(id));
            return Ok(vec![]);
        }
        let out = out.map_err(|e| EngineError::Io(e.to_string()))?;
        let (events, problems) = parse_events(&out.stdout);
        let ignored = (!problems.is_empty()).then(|| format!("ignored output: {}", problems.join("; ")));
        let (was_failing, _) = self.inner.store.record_poll(id, started, ignored, false, started).await?;
        if was_failing.is_some() {
            self.source_works(id).await?;
        }
        // The first successful poll seeds, even one that found nothing: the
        // flag, not the presence of events, says it is behind us (#40 RUN-F03).
        let first = !self.inner.store.is_seeded(id).await? && !self.inner.store.has_seen_events(id).await?;
        let seeding = *first_poll == FirstPoll::Seed && first;
        let mut started_runs = Vec::new();
        for event in events {
            let event_id = field(&event, "id").unwrap_or_default();
            if !self.inner.store.mark_event_seen(id, &event_id).await? {
                // Seen before contents were kept: keep it now, so it can be run.
                let _ = self.inner.store.backfill_event(id, &event_id, field(&event, "title"), &event).await;
                continue;
            }
            if seeding {
                self.record_event(id, &event, EventOutcome::Seeded, None, None).await;
                continue;
            }
            // The claim stops a second poll from handling it too; if its run
            // cannot start, the claim is undone so the next poll tries again,
            // never leaving it seen but unrun (#40 RUN-F02).
            match self.handle_event(id, event).await {
                Ok(Some(run)) => started_runs.push(run),
                Ok(None) => {}
                Err(e) => {
                    let _ = self.inner.store.unmark_event_seen(id, &event_id).await;
                    return Err(e);
                }
            }
        }
        self.inner.store.mark_seeded(id).await?;
        if seeding {
            self.audit("hangar", "trigger.seeded", format!("automation:{id}"), json!({})).await;
        }
        self.inner.bus.publish("trigger", Some(id));
        Ok(started_runs)
    }

    /// Route one event: close its case, follow up on it, or start a new case.
    pub async fn handle_event(&self, id: &str, event: Value) -> Result<Option<Run>> {
        let (outcome, case_id, run) = self.route_event(id, event.clone(), false).await?;
        self.record_event(id, &event, outcome, case_id, run.as_ref().map(|r| r.id.clone())).await;
        Ok(run)
    }

    /// "Run on this": start a run for an event Hangar saw but did not run
    /// (remembered on the first poll, or matching nothing). It opens a case as
    /// if the event were new, or follows up on its open case.
    pub async fn run_event(&self, id: &str, event_id: &str) -> Result<Run> {
        let rec = self.inner.store.get_event(id, event_id).await?;
        let event =
            rec.event.ok_or_else(|| EngineError::Invalid("Hangar did not keep this event's content, so it cannot run it".into()))?;
        let (outcome, case_id, run) = self.route_event(id, event.clone(), true).await?;
        let run = run.ok_or_else(|| EngineError::Conflict("its case is closed; reopen the case to follow it again".into()))?;
        self.record_event(id, &event, outcome, case_id, Some(run.id.clone())).await;
        self.audit("me", "event.run", format!("automation:{id}"), json!({ "event": event_id, "run": run.id })).await;
        Ok(run)
    }

    /// Remember what happened to an event. Never fails the caller.
    async fn record_event(&self, id: &str, event: &Value, outcome: EventOutcome, case_id: Option<String>, run_id: Option<String>) {
        let rec = EventRecord {
            automation_id: id.to_string(),
            event_id: field(event, "id").unwrap_or_default(),
            seen_at: Utc::now(),
            outcome,
            title: field(event, "title"),
            case_id,
            run_id,
            event: Some(event.clone()),
        };
        if let Err(e) = self.inner.store.record_event(rec).await {
            tracing::warn!("could not record an event of {id}: {e}");
        }
    }

    /// Route one event; `force` runs it even when it matches nothing.
    async fn route_event(&self, id: &str, event: Value, force: bool) -> Result<(EventOutcome, Option<String>, Option<Run>)> {
        let reg = self.registry();
        let a = reg.automations.get(id).ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        let TriggerSpec::Event { matches: rules, .. } = &a.spec.trigger else {
            return Err(EngineError::Invalid(format!("{id} has no event trigger")));
        };
        let key = field(&event, "case").or_else(|| field(&event, "id")).unwrap_or_default();
        let existing = self.inner.store.find_case(id, &key).await?;
        let now = Utc::now();

        let close = a.spec.close_rules();
        if !force && !close.is_empty() && matches(&event, close) {
            let case_id = existing.as_ref().map(|c| c.id.clone());
            if let Some(c) = existing.filter(|c| c.status == CaseStatus::Active) {
                let reason = field(&event, "title").or_else(|| field(&event, "id")).unwrap_or_default();
                self.close_case(&c.id, CaseCloser::Event, &reason, None).await?;
                return Ok((EventOutcome::Closed, case_id, None));
            }
            return Ok((EventOutcome::Skipped, case_id, None));
        }
        // Follow-ups on an existing case are routed even when they do not match
        // (a reply to a vote thread is not itself a [VOTE] mail), unless the
        // lifecycle says new events on an open case do nothing.
        let case_id = existing.as_ref().map(|c| c.id.clone());
        let trigger = match &existing {
            Some(c) if c.status == CaseStatus::Closed => return Ok((EventOutcome::Skipped, case_id, None)),
            Some(_) if !force && a.spec.on_update() == OnUpdate::Ignore => return Ok((EventOutcome::Skipped, case_id, None)),
            Some(_) => TriggerKind::FollowUp,
            None if force || matches(&event, rules) => TriggerKind::Event,
            None => return Ok((EventOutcome::Ignored, None, None)),
        };
        let case = match existing {
            Some(mut c) => {
                // Only the activity time, and only while open: a close that landed
                // since `existing` was read stands (#40 RUN-F06).
                if !self.inner.store.touch_case(&c.id, now).await? {
                    return Ok((EventOutcome::Skipped, Some(c.id), None));
                }
                c.updated_at = now;
                c
            }
            None => {
                let c = Case {
                    id: new_id(),
                    automation_id: id.to_string(),
                    key,
                    title: field(&event, "title").unwrap_or_else(|| a.spec.name.clone()),
                    url: field(&event, "url").as_deref().and_then(hangar_core::outside::WebUrl::parse),
                    status: CaseStatus::Active,
                    created_at: now,
                    updated_at: now,
                    closed: None,
                    deadline: None,
                    flag: None,
                };
                self.inner.store.save_case(c.clone()).await?;
                self.audit("hangar", "case.opened", format!("case:{}", c.id), json!({ "automation": id })).await;
                c
            }
        };
        self.inner.bus.publish("case", Some(&case.id));
        let title = match trigger {
            TriggerKind::FollowUp => format!("Follow-up: {}", field(&event, "title").unwrap_or_else(|| case.title.clone())),
            _ => case.title.clone(),
        };
        let outcome = if trigger == TriggerKind::FollowUp { EventOutcome::FollowUp } else { EventOutcome::Ran };
        let req = StartRun {
            trigger,
            event: Some(event),
            case_id: Some(case.id.clone()),
            title: Some(title),
            actor: "hangar".into(),
            ..StartRun::manual(Map::new())
        };
        let opened = trigger == TriggerKind::Event;
        let run = match self.start_run(id, req).await {
            Ok(run) => run,
            Err(e) => {
                // A case opened for this event, whose run could not start, is
                // not left behind empty: the retry would follow it up instead
                // of opening it (#40 RUN-F02).
                if opened && self.inner.store.discard_unstarted_case(&case.id).await.unwrap_or(false) {
                    self.audit(
                        "hangar",
                        "case.discarded",
                        format!("case:{}", case.id),
                        json!({ "automation": id, "why": "its run could not start" }),
                    )
                    .await;
                    self.inner.bus.publish("case", Some(&case.id));
                }
                return Err(e);
            }
        };
        Ok((outcome, Some(case.id), Some(run)))
    }

    /// Refresh a knowledge pack's sources now.
    pub async fn refresh_knowledge(&self, id: &str) -> Result<String> {
        let reg = self.registry();
        let k = reg.knowledge.get(id).ok_or_else(|| EngineError::NotFound(format!("knowledge {id}")))?;
        // One refresh of a pack at a time: a slow pull must not be started again
        // by every tick, nor write back a state read before it (#40 X1-F04).
        let _busy = crate::kindex::Busy::claim(&self.inner.refreshing, id)
            .map_err(|_| EngineError::Conflict(format!("{id} is already being refreshed")))?;
        let now = Utc::now();
        let mut state = self.inner.store.knowledge_state(id).await?;
        state.last_attempt_at = Some(now);
        let res = knowledge::refresh(k, &self.writable_paths()).await;
        match &res {
            Ok(_) => {
                state.refreshed_at = Some(now);
                state.error = None;
                if let Some(v) = knowledge::version(k).await {
                    state.observe(&v, now);
                }
            }
            Err(e) => state.error = Some(e.clone()),
        }
        self.inner.store.set_knowledge_state(id, state).await?;
        self.audit(
            "hangar",
            "knowledge.refreshed",
            format!("knowledge:{id}"),
            json!({ "ok": res.is_ok(), "detail": res.clone().unwrap_or_else(|e| e) }),
        )
        .await;
        self.inner.bus.publish("knowledge", Some(id));
        // The index follows (#15): only files that changed are read again;
        // then derived values the owner approved, in the background.
        let indexed = self.index_pack(id).await;
        if indexed.as_ref().is_ok_and(|r| r.refused.is_none() && r.error.is_none())
            && reg.knowledge.get(id).is_some_and(|k| k.spec.derive.is_some())
        {
            let (engine, pack) = (self.clone(), id.to_string());
            tokio::spawn(async move {
                let _ = engine.derive_pack(&pack, false).await;
            });
        }
        let res = match (res, indexed) {
            (Ok(r), Ok(ix)) if ix.changed > 0 => Ok(format!("{r}; index: {} section(s) changed, generation {}", ix.changed, ix.generation)),
            (res, _) => res,
        };
        res.map_err(EngineError::Io)
    }

    /// Pause or resume one automation's trigger.
    pub async fn set_paused(&self, id: &str, paused: bool) -> Result<()> {
        if !self.registry().automations.contains_key(id) {
            return Err(EngineError::NotFound(format!("automation {id}")));
        }
        self.inner.store.set_paused(id, paused).await?;
        self.audit("me", if paused { "trigger.paused" } else { "trigger.resumed" }, format!("automation:{id}"), json!({})).await;
        self.inner.bus.publish("trigger", Some(id));
        Ok(())
    }

    /// The app-wide kill switch.
    pub async fn set_paused_all(&self, paused: bool) -> Result<()> {
        self.inner.store.set_paused_all(paused).await?;
        self.audit("me", if paused { "app.paused" } else { "app.resumed" }, "app:hangar".into(), json!({})).await;
        self.inner.bus.publish("trigger", None);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hourly() -> cron::Schedule {
        parse_cron("0 * * * *").expect("valid")
    }

    #[test]
    fn schedules_owe_runs_per_catch_up_policy() {
        let s = hourly();
        let last = Utc.with_ymd_and_hms(2026, 1, 1, 0, 30, 0).single().expect("valid date");
        let now = last + chrono::Duration::hours(3);
        assert_eq!(due_runs_in(&Utc, &s, last, now, CatchUp::All, 15), 3);
        assert_eq!(due_runs_in(&Utc, &s, last, now, CatchUp::Latest, 15), 1);
        // The latest tick was 30 minutes ago: too old to count when skipping.
        assert_eq!(due_runs_in(&Utc, &s, last, now, CatchUp::Skip, 15), 0);
        assert_eq!(due_runs_in(&Utc, &s, last, last + chrono::Duration::minutes(31), CatchUp::Skip, 15), 1);
        // #40 RUN-F05: with a 5 minute tick a fire seen 7 minutes late still runs, 11 does not.
        assert_eq!(due_runs_in(&Utc, &s, last, last + chrono::Duration::minutes(37), CatchUp::Skip, 300), 1);
        assert_eq!(due_runs_in(&Utc, &s, last, last + chrono::Duration::minutes(41), CatchUp::Skip, 300), 0);
        assert_eq!(due_runs_in(&Utc, &s, last, last + chrono::Duration::minutes(10), CatchUp::All, 15), 0);
        assert_eq!(due_runs_in(&Utc, &s, last, last + chrono::Duration::days(3), CatchUp::All, 15), MAX_CATCH_UP);
        // In local time, as the scheduler counts: three hours owe three hourly runs anywhere.
        assert_eq!(due_runs(&s, last, now, CatchUp::All, 15), 3);
    }

    #[test]
    fn next_fire_is_the_first_tick_after_now() {
        let now = Utc.with_ymd_and_hms(2026, 12, 15, 10, 30, 0).single().expect("valid date"); // a Tuesday
        let monday_nine = Utc.with_ymd_and_hms(2026, 12, 21, 9, 0, 0).single().expect("valid date");
        assert_eq!(next_fire_in(&Utc, "0 9 * * MON", now), Some(monday_nine));
        assert_eq!(next_fire_in(&Utc, "0 * * * *", now), Some(now + chrono::Duration::minutes(30)));
        assert_eq!(next_fire_in(&Utc, "not a cron", now), None);
    }

    #[test]
    fn events_need_every_rule_to_match() {
        let rules = [("title".to_string(), r"^\[VOTE\]".to_string()), ("list".to_string(), "dev".to_string())].into();
        assert!(matches(&json!({"title": "[VOTE] 1.0", "list": "dev@x"}), &rules));
        assert!(!matches(&json!({"title": "[DISCUSS] x", "list": "dev"}), &rules));
        assert!(!matches(&json!({"title": "[VOTE] 1.0"}), &rules));
        assert!(matches(&json!({"n": 5}), &[("n".to_string(), "^5$".to_string())].into()));
        assert!(matches(&json!({}), &Default::default()));
    }

    #[test]
    fn event_output_parses_line_by_line() {
        let (events, problems) = parse_events("{\"id\":\"a\",\"title\":\"x\"}\n\n{\"id\":7}\nnot json\n[1]\n{\"title\":\"no id\"}\n");
        assert_eq!(events.len(), 2);
        assert_eq!(events[1]["id"], "7");
        assert_eq!(problems.len(), 3);
    }

    /// #40 X3-F05: a whitespace-only id is "no id", not one shared empty id.
    #[test]
    fn a_whitespace_id_is_no_id() {
        let (events, problems) = parse_events("{\"id\":\" \",\"title\":\"a\"}\n{\"id\":\"  \",\"title\":\"b\"}\n");
        assert!(events.is_empty());
        assert_eq!(problems, ["line 1: no `id`", "line 2: no `id`"]);
    }

    /// #40 X1-F04: while a pack's refresh runs, another is refused (so a slow
    /// pull is not started again by every tick), and it runs again afterwards.
    #[tokio::test]
    async fn a_pack_is_refreshed_one_at_a_time() {
        let home = tempfile::tempdir().expect("tempdir");
        let r = home.path();
        std::fs::create_dir_all(r.join("knowledge/notes")).expect("mkdir");
        std::fs::write(r.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::write(r.join("knowledge/notes/knowledge.yaml"), "name: Notes\nsources: [{ type: url, url: \"https://example.org\" }]\n")
            .expect("pack");
        let e = Engine::builder(r).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        let claim = crate::kindex::Busy::claim(&e.inner.refreshing, "notes").expect("claimed");
        assert!(matches!(e.refresh_knowledge("notes").await, Err(EngineError::Conflict(m)) if m.contains("already being refreshed")));
        assert!(e.inner.store.knowledge_state("notes").await.expect("state").last_attempt_at.is_none(), "the refused one wrote nothing");
        drop(claim);
        assert_eq!(e.refresh_knowledge("notes").await.expect("refreshes"), "nothing to refresh");
        assert!(e.inner.refreshing.lock().expect("lock").is_empty(), "the claim ends with the refresh");
    }
}
