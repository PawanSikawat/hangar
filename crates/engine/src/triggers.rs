//! The scheduler: schedules, event sources and knowledge refresh.
//!
//! One loop wakes every `tick_secs`. Each tick it reloads changed definitions,
//! fires due schedules, polls due event sources (each at most once at a time) and
//! refreshes due knowledge packs. Nothing fires while everything is paused, and a
//! paused or disabled automation never fires (manual runs still work).

use std::time::Duration;

use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Timelike as _, Utc};
use futures::FutureExt as _;
use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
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

/// `secs` seconds as a duration, total: a value too large for the clock stops at
/// a thousand years (still safe to subtract from a date) instead of panicking
/// or wrapping (#40 Z2-F01).
pub fn secs_duration(secs: u64) -> chrono::Duration {
    const CAP: i64 = 1000 * 365 * 24 * 3600;
    chrono::Duration::seconds(i64::try_from(secs).unwrap_or(i64::MAX).min(CAP))
}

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
    ticks_after(tz, &parse_cron(cron).ok()?, now).next()
}

/// The instant of a wall-clock time in `tz`: the first one when the hour
/// happens twice (clocks went back), the moment the clocks jump when it never
/// happens (clocks went forward). `None` only for a zone with no valid time
/// within a day of it.
pub(crate) fn instant_of<Z: TimeZone>(tz: &Z, naive: NaiveDateTime, both: bool) -> Vec<DateTime<Utc>> {
    use chrono::LocalResult;
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(t) => vec![t.with_timezone(&Utc)],
        // The repeated hour: a schedule that runs every hour or more often runs
        // in both passes of it (time goes on), one at a fixed hour only once.
        LocalResult::Ambiguous(first, second) if both => vec![first.with_timezone(&Utc), second.with_timezone(&Utc)],
        LocalResult::Ambiguous(first, _) => vec![first.with_timezone(&Utc)],
        LocalResult::None => {
            let Some(minute) = naive.with_second(0).and_then(|t| t.with_nanosecond(0)) else { return vec![] };
            (1..=24 * 60)
                .find_map(|k| match tz.from_local_datetime(&(minute + chrono::Duration::minutes(k))) {
                    LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => Some(t.with_timezone(&Utc)),
                    LocalResult::None => None,
                })
                .into_iter()
                .collect()
        }
    }
}

/// The schedule's fires after `after`, oldest first, strictly increasing.
/// The expression is read on the wall clock of `tz` (`0 9 * * *` is nine
/// o'clock there every day), so a daylight-saving change neither loses a fire
/// nor orders two out of turn (#40 Y3-F06): a fire inside the skipped hour runs
/// when the clocks jump; inside the repeated hour, one at a fixed hour runs
/// once and one that runs every hour or more often runs in both passes.
fn ticks_after<Z: TimeZone>(tz: &Z, schedule: &cron::Schedule, after: DateTime<Utc>) -> impl Iterator<Item = DateTime<Utc>> {
    use cron::TimeUnitSpec as _;
    // The cron crate walks naive times best when they are labelled UTC. The
    // walk starts two hours early: inside a repeated hour, the wall clock of
    // its second pass is behind `after`'s (only fresh instants come out).
    let start = (after - chrono::Duration::hours(2)).with_timezone(tz).naive_local().and_utc();
    let both = schedule.hours().is_all();
    let mut previous = after;
    let tz = tz.clone();
    InOrder { inner: schedule.after_owned(start).flat_map(move |t| instant_of(&tz, t.naive_utc(), both)), held: Default::default() }.filter(
        move |t| {
            let fresh = *t > previous;
            if fresh {
                previous = *t;
            }
            fresh
        },
    )
}

/// Instants put back in order: walking the wall clock, the two passes of a
/// repeated hour interleave, never by more than an hour, so each instant is
/// held until the walk is two hours past it.
struct InOrder<I> {
    inner: I,
    held: std::collections::BinaryHeap<std::cmp::Reverse<DateTime<Utc>>>,
}

impl<I: Iterator<Item = DateTime<Utc>>> Iterator for InOrder<I> {
    type Item = DateTime<Utc>;
    fn next(&mut self) -> Option<DateTime<Utc>> {
        loop {
            if let Some(std::cmp::Reverse(first)) = self.held.peek().copied() {
                let settled = self.held.iter().any(|std::cmp::Reverse(t)| *t >= first + chrono::Duration::hours(2));
                if settled {
                    self.held.pop();
                    return Some(first);
                }
            }
            match self.inner.next() {
                Some(t) => self.held.push(std::cmp::Reverse(t)),
                None => return self.held.pop().map(|std::cmp::Reverse(t)| t),
            }
        }
    }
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
    match catch_up {
        CatchUp::All => ticks_after(tz, schedule, last).take_while(|t| *t <= now).take(MAX_CATCH_UP + 1).count().min(MAX_CATCH_UP),
        CatchUp::Latest => usize::from(ticks_after(tz, schedule, last).next().is_some_and(|t| t <= now)),
        // Only a fire that just happened counts; older ones are skipped. "Just"
        // is two scheduler ticks (at least two minutes), so a long tick does not
        // make every fire look old (#40 RUN-F05). The window is searched on its
        // own, not through the owed fires, so many missed fires (a long sleep)
        // cannot hide the latest one (#40 Y3-F05).
        CatchUp::Skip => {
            let window =
                chrono::Duration::seconds(i64::try_from(tick_secs.saturating_mul(2)).unwrap_or(i64::MAX)).max(chrono::Duration::minutes(2));
            let from = last.max(now - window);
            usize::from(ticks_after(tz, schedule, from).next().is_some_and(|t| t <= now))
        }
    }
}

/// Where the next tick counts from when `started` of the fires owed since `last` were started and the rest could not
/// be: the instant of the last one started (nothing started: `last`), so no slot runs twice and the rest still run.
fn unspent_from<Z: TimeZone>(tz: &Z, schedule: &cron::Schedule, last: DateTime<Utc>, now: DateTime<Utc>, started: usize) -> DateTime<Utc> {
    match started {
        0 => last,
        k => ticks_after(tz, schedule, last).nth(k - 1).map_or(now, |t| t.min(now)),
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

/// An event's title as it may be stored and shown: it comes from outside, so it is cleaned (#88 T05-F003).
fn event_title(event: &Value) -> Option<String> {
    field(event, "title").map(|t| hangar_core::analyse::clean_title(&t)).filter(|t| !t.is_empty())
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
                engine.inner.clock.sleep(Duration::from_secs(secs)).await;
            }
        })
    }

    /// One pass of the scheduler.
    pub async fn tick(&self) {
        // Daily alert summaries (#31) first: they go even while everything is
        // paused or the disk is nearly full, when they matter most.
        self.spawn_digests();
        self.spawn_remote_upkeep();
        self.reload_if_changed();
        // Runs whose process is gone (a foreground `hangar run` that was killed) are settled even while paused (#88 T06-F002).
        self.sweep_orphaned_runs().await;
        if self.inner.store.paused_all().await.unwrap_or(false) {
            return;
        }
        // Countdowns of "send unless you stop it" (#75): started, paused, ended or sent on the clock.
        self.countdown_tick().await;
        // Undo windows whose timer died with the process that started them (a foreground `hangar run` that ended).
        self.sweep_lapsed_windows().await;
        // The text of pages kept for a diff and for Undo, once Undo is over (#90).
        self.purge_page_texts().await;
        // A tool that updated is checked by Hangar (#42); only `--version`, until one changed.
        self.notice_versions_in_background();
        let stale_due = self.inner.stale_checked.lock().map(|mut t| {
            let due = t.is_none_or(|at| self.inner.clock.mono().since(at) >= STALE_EVERY);
            if due {
                *t = Some(self.inner.clock.mono());
            }
            due
        });
        if stale_due.unwrap_or(false) {
            // What a run that is no longer running left to put back in an owner's repository is put back (#88 review, wiring8-2).
            self.settle_pending_git().await;
            // A fix a stop cut short, which the start skipped because it was too young to tell from another process's: it
            // is old enough now (the same grace, so a row another process is writing is still left alone).
            self.settle_pending_batch_fixes().await;
            self.settle_applying_suggestions().await;
            self.check_stale_cases().await;
            self.check_deadlines().await;
            self.check_suggestions().await;
            self.check_disk().await;
            self.prune_workspaces().await;
            self.friction_maintain().await;
        }
        // A nearly full disk (#19): nothing fires and no knowledge pack is
        // refreshed, so events wait at their source and schedules catch up
        // as they are set to.
        if self.disk_waits().await {
            return;
        }
        let reg = self.registry();
        let now = self.now();
        for a in reg.automations.values().filter(|a| a.spec.enabled) {
            let state = self.inner.store.trigger_state(&a.id).await.unwrap_or_default();
            // Paused by the owner, or held after possible prompt injection:
            // nothing is polled or fired, so events wait at their source.
            if state.paused || state.tripped_by.is_some() {
                continue;
            }
            // Over a monthly cap (#5): nothing fires, so events wait at their source.
            if !matches!(a.spec.trigger, TriggerSpec::Manual)
                && let Some(r) = self.over_budget(Some(&a.id)).await
            {
                self.budget_reached(&r).await;
                continue;
            }
            // One automation's failure must not skip the ones after it, nor
            // the knowledge refreshes below (#40 Z2-F01).
            let one = async {
                match &a.spec.trigger {
                    TriggerSpec::Manual => {}
                    TriggerSpec::Schedule { cron, catch_up } => self.tick_schedule(&a.id, cron, *catch_up, state, now).await,
                    TriggerSpec::Event { source, .. } => {
                        if state.last_polled_at.is_none_or(|t| now - t >= secs_duration(source.interval_secs())) {
                            self.spawn_poll(&a.id);
                        }
                    }
                }
            };
            if std::panic::AssertUnwindSafe(one).catch_unwind().await.is_err() {
                tracing::error!(automation = %a.id, "an automation's scheduling panicked; the rest still run");
            }
        }
        // Runs that failed for a passing reason and are due another try (#73): after the schedules, so a
        // run due on a schedule this tick starts first and a retry gives way to it.
        self.tick_auto_retries().await;
        for k in reg.knowledge.values() {
            let Some(cron) = &k.spec.refresh else { continue };
            let Ok(schedule) = parse_cron(cron) else { continue };
            // A pack that came with an import (#89) is not refreshed until the owner's Reindex.
            if self.inner.store.knowledge_held(&k.id).await.unwrap_or(true) {
                continue;
            }
            let state = self.inner.store.knowledge_state(&k.id).await.unwrap_or_default();
            let Some(last) = state.last_attempt_at else {
                // Start counting from now; the first refresh happens at the next tick of the cron.
                self.update_knowledge_state(&k.id, |s| {
                    s.last_attempt_at = Some(now);
                    true
                })
                .await;
                continue;
            };
            if due_runs(&schedule, last, now, CatchUp::Latest, self.registry().settings.tick_secs) > 0 {
                let engine = self.clone();
                let id = k.id.clone();
                tokio::spawn(async move {
                    // The failure is on the pack's state and in the audit log; the log keeps it too.
                    if let Err(e) = engine.refresh_knowledge(&id).await {
                        tracing::warn!("scheduled refresh of knowledge {id} failed: {e}");
                    }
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
        for started in 0..n {
            let req = StartRun { trigger: TriggerKind::Schedule, actor: "hangar".into(), ..StartRun::manual(Map::new()) };
            if let Err(e) = self.start_run(id, req).await {
                // The definition vanished from the registry after this tick read it (a file being saved): the fires not
                // yet started are not spent, the next tick counts from the last one that did start (or from the last
                // real one when none did), so no slot runs twice.
                if matches!(e, EngineError::NotFound(_)) && !self.registry().automations.contains_key(id) {
                    let _ = self.inner.store.set_last_fired(id, unspent_from(&Local, &schedule, last, now, started)).await;
                    return;
                }
                self.scheduled_start_failed(id, &e).await;
            }
        }
    }
}

/// Polls in a row a storage or file error may keep an event's run from starting before the owner is told.
const START_FAILURES_TOLD: u32 = 3;

/// How a poll ended, as far as starting the runs of its events goes.
enum PollEnd {
    /// An event's run could not start for a storage or file error (its text).
    Failed(String),
    /// A run started and none failed this way.
    Started,
    /// Nothing says whether runs can start.
    Neither,
}

impl<S: crate::Scope> Engine<S> {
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
        let detail = format!("The run due on {id}'s schedule was not created: {e}");
        let how = "Fix what the message says, then start the run by hand: this fire will not be retried.";
        self.raise_start_failure(id, title, detail, how).await;
    }

    /// An event whose run could not be created (#88 R01-F004). A `Conflict` is a deliberate refusal (held, over budget,
    /// stopping) that every later event meets too: the claim is undone and the poll stops with it. A storage or file
    /// error may pass: the claim is undone so the next poll tries again, and the events behind it still go. Anything
    /// else stays (a definition the run cannot start from): the event is recorded as skipped, its content kept so
    /// "Run on this" works once fixed, and the owner is told once, in an item and an alert.
    async fn event_start_failed(&self, id: &str, event_id: &str, event: &Value, e: EngineError) -> Result<Option<String>> {
        tracing::warn!("a run of {id} for event {event_id} failed to start: {e}");
        // The registry is read again after the slow source command: a definition saved meanwhile (a half-written file
        // does not load, so the automation is gone for a moment) is no reason to skip what the poll found. While the
        // automation has no event trigger in the registry now, nothing can be routed: the claim is undone and the poll
        // stops, as for a refusal.
        let routable = self.registry().automations.get(id).is_some_and(|a| matches!(a.spec.trigger, TriggerSpec::Event { .. }));
        match e {
            EngineError::Conflict(_) => {
                let _ = self.inner.store.unmark_event_seen(id, event_id).await;
                Err(e)
            }
            _ if !routable => {
                let _ = self.inner.store.unmark_event_seen(id, event_id).await;
                Err(e)
            }
            EngineError::Io(_) | EngineError::Store(_) => {
                let _ = self.inner.store.unmark_event_seen(id, event_id).await;
                // Counted once for the poll, by the caller, when the poll ends.
                Ok(Some(e.to_string()))
            }
            _ => {
                self.record_event(id, event, EventOutcome::Skipped, None, None).await;
                let title = format!("A run of {id} for an event could not start");
                let detail = format!("The run for event {} of {id} was not created: {e}", hangar_core::analyse::clean_title(event_id));
                let how =
                    "Fix what the message says, then open the event in the automation and use Run on this: skipped events are not retried.";
                self.raise_start_failure(id, title, detail, how).await;
                Ok(None)
            }
        }
    }

    /// A poll's end: a storage or file error that kept an event's run from starting is counted once for the poll, and
    /// after a few polls in a row the owner is told, once. A poll that started a run and had no such failure ends the
    /// streak; what a poll did otherwise (no events, events that matched nothing, a case closed) neither counts nor ends
    /// it, since it shows nothing about whether runs can start.
    async fn poll_start_failures(&self, id: &str, end: PollEnd) {
        let e = match end {
            PollEnd::Failed(e) => e,
            PollEnd::Started => {
                if let Ok(mut m) = self.inner.start_failures.lock() {
                    m.remove(id);
                }
                return;
            }
            PollEnd::Neither => return,
        };
        let failures = self.inner.start_failures.lock().map_or(0, |mut m| {
            let n = m.entry(id.to_string()).or_default();
            *n += 1;
            *n
        });
        if failures >= START_FAILURES_TOLD {
            let title = format!("A run of {id} for an event could not start");
            let detail = format!("Runs of {id} for its events have failed to start for {failures} polls in a row: {e}");
            let how = "Fix what the message says (a folder that cannot be written, a full disk); the events are kept and tried again at each poll.";
            self.raise_start_failure(id, title, detail, how).await;
        }
    }

    /// One open required item and an alert for a run that could not start.
    async fn raise_start_failure(&self, id: &str, title: String, detail: String, how: &str) {
        // One open item says it: a trigger that keeps failing (every minute,
        // or many fires caught up in one tick) adds no more until it is closed.
        let open = hangar_store::ItemFilter { automation_id: Some(id.to_string()), ..hangar_store::ItemFilter::unresolved() };
        if self.inner.store.list_items(open).await.is_ok_and(|items| items.iter().any(|i| i.title == title)) {
            return;
        }
        let now = self.now();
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
            how: Some(how.into()),
            prompt: None,
            blocked_on: None,
            drop_reason: None,
            triage: hangar_core::model::Triage::default(),
            created_at: now,
            updated_at: now,
            resolved_at: None,
        };
        let _ = self.inner.store.save_items(vec![item]).await;
        self.alert(Alert::new(AlertKind::System, Rules::critical()).of(id).at(format!("automations/{id}")), &title, &detail);
        self.inner.bus.publish("item", None);
    }
}

impl Engine {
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
        let started = self.now();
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
        let mut lasting_failure = None;
        for event in events {
            let event_id = field(&event, "id").unwrap_or_default();
            if !self.inner.store.mark_event_seen(id, &event_id).await? {
                // Seen before contents were kept: keep it now, so it can be run.
                let _ = self.inner.store.backfill_event(id, &event_id, event_title(&event), &event).await;
                continue;
            }
            if seeding {
                self.record_event(id, &event, EventOutcome::Seeded, None, None).await;
                continue;
            }
            // The claim stops a second poll from handling it too; if its run
            // cannot start, the claim is undone so the next poll tries again,
            // never leaving it seen but unrun (#40 RUN-F02).
            match self.handle_event(id, event.clone()).await {
                Ok(started) => started_runs.extend(started),
                Err(e) => lasting_failure = self.event_start_failed(id, &event_id, &event, e).await?.or(lasting_failure),
            }
        }
        let end = match lasting_failure {
            Some(e) => PollEnd::Failed(e),
            None if !started_runs.is_empty() => PollEnd::Started,
            None => PollEnd::Neither,
        };
        self.poll_start_failures(id, end).await;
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
}

impl<S: crate::Scope> Engine<S> {
    /// Remember what happened to an event. Never fails the caller.
    async fn record_event(&self, id: &str, event: &Value, outcome: EventOutcome, case_id: Option<String>, run_id: Option<String>) {
        let rec = EventRecord {
            automation_id: id.to_string(),
            event_id: field(event, "id").unwrap_or_default(),
            seen_at: self.now(),
            outcome,
            title: event_title(event),
            case_id,
            run_id,
            event: Some(event.clone()),
        };
        if let Err(e) = self.inner.store.record_event(rec).await {
            tracing::warn!("could not record an event of {id}: {e}");
        }
    }
}

impl Engine {
    /// Route one event; `force` runs it even when it matches nothing.
    async fn route_event(&self, id: &str, event: Value, force: bool) -> Result<(EventOutcome, Option<String>, Option<Run>)> {
        let reg = self.registry();
        let a = reg.automations.get(id).ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        let TriggerSpec::Event { matches: rules, .. } = &a.spec.trigger else {
            return Err(EngineError::Invalid(format!("{id} has no event trigger")));
        };
        let key = field(&event, "case").or_else(|| field(&event, "id")).unwrap_or_default();
        let existing = self.inner.store.find_case(id, &key).await?;
        let now = self.now();

        let close = a.spec.close_rules();
        if !force && !close.is_empty() && matches(&event, close) {
            let case_id = existing.as_ref().map(|c| c.id.clone());
            if let Some(c) = existing.filter(|c| c.status == CaseStatus::Active) {
                let reason = event_title(&event).or_else(|| field(&event, "id")).unwrap_or_default();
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
                    title: event_title(&event).unwrap_or_else(|| a.spec.name.clone()),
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
            TriggerKind::FollowUp => format!("Follow-up: {}", event_title(&event).unwrap_or_else(|| case.title.clone())),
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
}

/// How long a refresh waits for an index that is already running, and how often it looks.
/// The waits are on the engine's [`Clock`](crate::clock::Clock), so a test advances them instead of waiting (#66).
const INDEX_WAIT: (usize, std::time::Duration) = (240, std::time::Duration::from_millis(250));

/// What an index pass after a refresh says about the pack.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refreshed {
    /// Indexed, and every remote source fetched.
    Fresh,
    /// A remote source waits for the owner's Reindex: not a failure, and not fresh either.
    Waiting(String),
    /// The index failed or was refused, or a remote source failed to fetch.
    Failed(String),
}

/// Why an index pass after a refresh leaves the pack stale, if it does: the index failed or was refused,
/// or a remote source failed to fetch (a failure), or still waits for Reindex (waiting, #88 R10-F002).
pub(crate) fn refresh_outcome(indexed: &crate::kindex::IndexReport, pack: Option<&hangar_store::PackIndex>) -> Refreshed {
    if let Some(e) = &indexed.error {
        return Refreshed::Failed(e.clone());
    }
    if let Some(why) = &indexed.refused {
        return Refreshed::Failed(format!("refused: {why}"));
    }
    let fetches = pack.map(|p| p.fetches.as_slice()).unwrap_or_default();
    let line = |f: &hangar_store::Fetch| format!("source {} {}: {}", f.source + 1, f.status, f.detail);
    if let Some(f) = fetches.iter().find(|f| f.status == "failed") {
        return Refreshed::Failed(line(f));
    }
    match fetches.iter().find(|f| f.status == "waiting") {
        Some(f) => Refreshed::Waiting(line(f)),
        None => Refreshed::Fresh,
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Refresh a knowledge pack's sources now.
    pub async fn refresh_knowledge(&self, id: &str) -> Result<String> {
        let reg = self.registry();
        let k = reg.knowledge.get(id).ok_or_else(|| EngineError::NotFound(format!("knowledge {id}")))?;
        // A pack that came with an import (#89) pulls and fetches nothing until the owner's Reindex.
        if self.inner.store.knowledge_held(id).await? {
            return Ok("held: it came with an import and waits for your Reindex".into());
        }
        // One refresh of a pack at a time: a slow pull must not be started again
        // by every tick, nor write back a state read before it (#40 X1-F04).
        let _busy = crate::kindex::Busy::claim(&self.inner.refreshing, id)
            .map_err(|_| EngineError::Conflict(format!("{id} is already being refreshed")))?;
        let now = self.now();
        let pulled = knowledge::refresh(k, &self.writable_paths()).await;
        // The index follows (#15): only files that changed are read again, and the
        // remote sources are fetched. Its outcome counts: a fetch that failed or
        // still waits is a refresh that failed (#88 R10-F002).
        let indexed = self.index_pack_when_free(id).await;
        let outcome = match (&pulled, &indexed) {
            (Err(e), _) => Some(Refreshed::Failed(e.clone())),
            (Ok(_), Some(Err(e))) => Some(Refreshed::Failed(e.to_string())),
            (Ok(_), Some(Ok(r))) => Some(refresh_outcome(r, self.inner.kindex.pack(id).ok().flatten().as_ref())),
            // An index that kept running is not this refresh's failure: the next refresh indexes what was pulled.
            (Ok(_), None) => None,
        };
        let mut waiting = None;
        let res: std::result::Result<String, String> = match (&outcome, pulled) {
            (Some(Refreshed::Failed(e)), _) => Err(e.clone()),
            (_, Err(e)) => Err(e),
            (Some(Refreshed::Waiting(w)), Ok(r)) => {
                waiting = Some(w.clone());
                Ok(format!("{r}; waiting for approval, click Reindex: {w}"))
            }
            (Some(Refreshed::Fresh), Ok(r)) => Ok(r),
            (None, Ok(r)) => {
                // What was pulled is indexed the moment the running job ends, not left for a later refresh (#88 R04-F001).
                self.request_reindex(id);
                Ok(format!("{r}; an index of the pack was still running, it is indexed again when that ends"))
            }
        };
        // The row is read now, not before the slow pull, and written under the gate: a reindex or a run's version note
        // that settled meanwhile is kept, never written over by an older view of the row (#88 review, triggers-defs-6).
        let version = if matches!((&res, &outcome), (Ok(_), Some(Refreshed::Fresh))) { knowledge::version(k).await } else { None };
        let state_waiting = {
            let _gate = self.inner.knowledge_state_gate.lock().await;
            let mut state = self.inner.store.knowledge_state(id).await?;
            state.last_attempt_at = Some(now);
            match (&res, &outcome) {
                (Ok(_), Some(Refreshed::Fresh)) => {
                    state.refreshed_at = Some(now);
                    state.error = None;
                    state.waiting = None;
                    if let Some(v) = version {
                        state.observe(&v, now);
                    }
                }
                (Ok(_), Some(_)) => {
                    state.error = None;
                    state.waiting = waiting;
                }
                (Ok(_), None) => {}
                (Err(e), _) => {
                    state.error = Some(e.clone());
                    state.waiting = None;
                }
            }
            let state_waiting = state.waiting.is_some();
            self.inner.store.set_knowledge_state(id, state).await?;
            state_waiting
        };
        self.audit(
            "hangar",
            "knowledge.refreshed",
            format!("knowledge:{id}"),
            json!({ "ok": res.is_ok(), "detail": res.clone().unwrap_or_else(|e| e), "waiting": state_waiting }),
        )
        .await;
        self.inner.bus.publish("knowledge", Some(id));
        // Then derived values the owner approved, in the background.
        if indexed.as_ref().is_some_and(|r| r.as_ref().is_ok_and(|r| r.refused.is_none() && r.error.is_none()))
            && reg.knowledge.get(id).is_some_and(|k| k.spec.derive.is_some())
        {
            let (engine, pack) = (self.clone(), id.to_string());
            tokio::spawn(async move {
                let _ = engine.derive_pack(&pack, false).await;
            });
        }
        let res = match (res, indexed) {
            (Ok(r), Some(Ok(ix))) if ix.changed > 0 => {
                Ok(format!("{r}; index: {} section(s) changed, generation {}", ix.changed, ix.generation))
            }
            (res, _) => res,
        };
        res.map_err(EngineError::Io)
    }

    /// Change a pack's state on the row as it is now, under the gate that every writer of it takes. `change` says
    /// whether it changed anything; only then is the row written. Whether it was written.
    pub(crate) async fn update_knowledge_state(&self, id: &str, change: impl FnOnce(&mut hangar_store::KnowledgeState) -> bool) -> bool {
        let _gate = self.inner.knowledge_state_gate.lock().await;
        let Ok(mut state) = self.inner.store.knowledge_state(id).await else { return false };
        change(&mut state) && self.inner.store.set_knowledge_state(id, state).await.is_ok()
    }

    /// Ask for the pack to be indexed again once the index job running now ends. If it ended meanwhile, now.
    pub(crate) fn request_reindex(&self, id: &str) -> Option<tokio::task::JoinHandle<()>> {
        if let Ok(mut asked) = self.inner.reindex_after.lock() {
            asked.insert(id.to_string());
        }
        // The job may have ended between the last look and the request: then nothing else would run it.
        if !self.inner.indexing.lock().map_or(true, |busy| busy.contains(id)) {
            return self.run_requested_reindex(id);
        }
        None
    }

    /// Start the index that was asked for while a job ran, if one was.
    /// The task it spawned, for a test to wait on instead of on time.
    pub(crate) fn run_requested_reindex(&self, id: &str) -> Option<tokio::task::JoinHandle<()>> {
        let asked = self.inner.reindex_after.lock().is_ok_and(|mut a| a.remove(id));
        asked.then(|| {
            let (engine, id) = (self.clone(), id.to_string());
            tokio::spawn(async move { engine.reindex_requested(&id).await })
        })
    }

    /// The index asked for by [`Self::request_reindex`]: what a refresh pulled while a job ran, indexed, the pack's state
    /// made fresh when nothing waits, and its derived values made as after any refresh.
    pub(crate) async fn reindex_requested(&self, id: &str) {
        let indexed = match self.index_pack(id).await {
            // Another job started in between: it asks again when it ends.
            Err(EngineError::Conflict(_)) => return drop(self.request_reindex(id)),
            Err(e) => return tracing::warn!("the index asked for after a refresh of {id} failed: {e}"),
            Ok(r) => r,
        };
        let fresh = refresh_outcome(&indexed, self.inner.kindex.pack(id).ok().flatten().as_ref()) == Refreshed::Fresh;
        let reg = self.registry();
        let Some(k) = reg.knowledge.get(id) else { return };
        if fresh {
            let now = self.now();
            let version = knowledge::version(k).await;
            let made_fresh = self
                .update_knowledge_state(id, |state| {
                    if state.error.is_some() {
                        return false;
                    }
                    state.refreshed_at = Some(now);
                    state.waiting = None;
                    if let Some(v) = &version {
                        state.observe(v, now);
                    }
                    true
                })
                .await;
            if made_fresh {
                self.inner.bus.publish("knowledge", Some(id));
            }
            if k.spec.derive.is_some() {
                let _ = self.derive_pack(id, false).await;
            }
        }
    }

    /// Index a pack, waiting a little for an index that is already running (the owner's Reindex, a start-up
    /// index) instead of failing on it. `None` when it was still running after the wait.
    async fn index_pack_when_free(&self, id: &str) -> Option<Result<crate::kindex::IndexReport>> {
        for _ in 0..INDEX_WAIT.0 {
            match self.index_pack(id).await {
                Err(EngineError::Conflict(_)) => self.inner.clock.sleep(INDEX_WAIT.1).await,
                r => return Some(r),
            }
        }
        None
    }

    /// Pause or resume one automation's trigger.
    pub async fn set_paused(&self, id: &str, paused: bool) -> Result<()> {
        if !self.registry().automations.contains_key(id) {
            return Err(EngineError::NotFound(format!("automation {id}")));
        }
        // The first switch-on of an imported automation counts from now: the time it was paused is not missed ticks.
        if !paused
            && crate::import::made_by_open_import(&self.inner.store, id).await
            && !self.inner.store.automation_has_history(id).await.unwrap_or(true)
        {
            self.inner.store.set_last_fired(id, self.now()).await?;
        }
        self.inner.store.set_paused(id, paused).await?;
        self.audit("me", if paused { "trigger.paused" } else { "trigger.resumed" }, format!("automation:{id}"), json!({})).await;
        if !paused && self.inner.store.has_friction(hangar_core::friction::Kind::NewSaved, id).await.unwrap_or(false) {
            // The first time a New… automation is switched on.
            self.friction_step_once(hangar_core::friction::Kind::NewEnabled, id).await;
        }
        self.inner.bus.publish("trigger", Some(id));
        Ok(())
    }

    /// The app-wide kill switch.
    pub async fn set_paused_all(&self, paused: bool) -> Result<()> {
        self.set_paused_all_via(paused, None).await
    }

    /// [`Engine::set_paused_all`], saying in the audit entry which way it came (`via`: the menu bar app).
    pub async fn set_paused_all_via(&self, paused: bool, via: Option<&str>) -> Result<()> {
        self.inner.store.set_paused_all(paused).await?;
        let detail = via.map_or_else(|| json!({}), |v| json!({ "via": v }));
        self.audit("me", if paused { "app.paused" } else { "app.resumed" }, "app:hangar".into(), detail).await;
        self.inner.bus.publish("trigger", None);
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn hourly() -> cron::Schedule {
        parse_cron("0 * * * *").expect("valid")
    }

    #[test]
    fn huge_seconds_make_a_duration_without_panicking() {
        // #40 Z2-F01: these used to panic or wrap negative.
        for secs in [i64::MAX as u64 / 2, i64::MAX as u64, u64::MAX] {
            assert_eq!(secs_duration(secs), chrono::Duration::days(365 * 1000), "{secs}");
            assert!(Utc::now() - secs_duration(secs) < Utc::now());
        }
        assert_eq!(secs_duration(90), chrono::Duration::seconds(90));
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

    /// New York in 2026: UTC-5, UTC-4 from 2026-03-08 07:00Z to 2026-11-01 06:00Z.
    #[derive(Clone, Copy, Debug)]
    pub(crate) struct NewYork;

    impl NewYork {
        fn offset_at(utc: NaiveDateTime) -> chrono::FixedOffset {
            let start = Utc.with_ymd_and_hms(2026, 3, 8, 7, 0, 0).single().expect("date").naive_utc();
            let end = Utc.with_ymd_and_hms(2026, 11, 1, 6, 0, 0).single().expect("date").naive_utc();
            let hours = if utc >= start && utc < end { -4 } else { -5 };
            chrono::FixedOffset::east_opt(hours * 3600).expect("offset")
        }
    }

    impl TimeZone for NewYork {
        type Offset = chrono::FixedOffset;
        fn from_offset(_: &Self::Offset) -> Self {
            NewYork
        }
        fn offset_from_local_date(&self, d: &chrono::NaiveDate) -> chrono::LocalResult<Self::Offset> {
            self.offset_from_local_datetime(&d.and_hms_opt(12, 0, 0).expect("noon"))
        }
        fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> chrono::LocalResult<Self::Offset> {
            let candidates: Vec<chrono::FixedOffset> = [-4, -5]
                .into_iter()
                .filter_map(|h| chrono::FixedOffset::east_opt(h * 3600))
                .filter(|o| Self::offset_at(*local - chrono::Duration::seconds(i64::from(o.local_minus_utc()))) == *o)
                .collect();
            match candidates.as_slice() {
                [] => chrono::LocalResult::None,
                [one] => chrono::LocalResult::Single(*one),
                [a, b] => chrono::LocalResult::Ambiguous(*a, *b),
                _ => chrono::LocalResult::None,
            }
        }
        fn offset_from_utc_date(&self, d: &chrono::NaiveDate) -> Self::Offset {
            self.offset_from_utc_datetime(&d.and_hms_opt(12, 0, 0).expect("noon"))
        }
        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> Self::Offset {
            Self::offset_at(*utc)
        }
    }

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, s).single().expect("valid date")
    }

    /// #40 Y3-F06: a 02:30 daily job still runs on the spring-forward day (when
    /// the clocks jump past 02:30) and a 01:30 one runs once on the fall-back day.
    #[test]
    fn a_daylight_saving_change_neither_loses_nor_repeats_a_fire() {
        let ny = NewYork;
        let s = parse_cron("30 2 * * *").expect("valid");
        // The 2026-03-08 fire runs when the clocks jump (03:00 EDT = 07:00Z).
        let last = utc(2026, 3, 7, 7, 30, 0); // 02:30 EST on the 7th
        assert_eq!(due_runs_in(&ny, &s, last, utc(2026, 3, 8, 6, 59, 0), CatchUp::All, 60), 0, "not before the jump");
        assert_eq!(due_runs_in(&ny, &s, last, utc(2026, 3, 8, 7, 0, 30), CatchUp::All, 60), 1);
        assert_eq!(next_fire_in(&ny, "30 2 * * *", last), Some(utc(2026, 3, 8, 7, 0, 0)));
        assert_eq!(next_fire_in(&ny, "30 2 * * *", utc(2026, 3, 8, 7, 0, 0)), Some(utc(2026, 3, 9, 6, 30, 0)), "02:30 EDT the day after");
        // The repeated hour: 01:30 runs once, the first time, and not again an hour later.
        let s = parse_cron("30 1 * * *").expect("valid");
        let last = utc(2026, 10, 31, 5, 30, 0); // 01:30 EDT on the 31st
        assert_eq!(next_fire_in(&ny, "30 1 * * *", last), Some(utc(2026, 11, 1, 5, 30, 0)));
        assert_eq!(due_runs_in(&ny, &s, last, utc(2026, 11, 1, 5, 30, 30), CatchUp::All, 60), 1);
        assert_eq!(due_runs_in(&ny, &s, utc(2026, 11, 1, 5, 30, 0), utc(2026, 11, 1, 6, 45, 0), CatchUp::All, 60), 0);
        assert_eq!(next_fire_in(&ny, "30 1 * * *", utc(2026, 11, 1, 5, 30, 0)), Some(utc(2026, 11, 2, 6, 30, 0)));
        // Hourly across the jump: the skipped 02:00 does not repeat the 03:00 fire.
        let hourly = parse_cron("0 * * * *").expect("valid");
        let from = utc(2026, 3, 8, 6, 0, 0); // 01:00 EST
        assert_eq!(due_runs_in(&ny, &hourly, from, utc(2026, 3, 8, 9, 0, 0), CatchUp::All, 60), 3, "07:00Z, 08:00Z, 09:00Z, none twice");
        // Hourly across the repeat: the order never goes backwards and the first 01:00 is not missed.
        let from = utc(2026, 11, 1, 4, 0, 0); // 00:00 EDT
        assert_eq!(due_runs_in(&ny, &hourly, from, utc(2026, 11, 1, 5, 0, 30), CatchUp::Skip, 60), 1, "the 01:00 EDT fire");
        assert_eq!(
            due_runs_in(&ny, &hourly, from, utc(2026, 11, 1, 8, 0, 0), CatchUp::All, 60),
            4,
            "01:00 EDT, 01:00 EST (time went on), then 02:00 and 03:00 EST"
        );
        // Every 15 minutes runs through the whole repeated hour, in order (#40 Y3-F06 review).
        let quarter = parse_cron("*/15 * * * *").expect("valid");
        let from = utc(2026, 11, 1, 5, 45, 0); // 01:45 EDT
        let got: Vec<_> = ticks_after(&ny, &quarter, from).take(5).collect();
        assert_eq!(
            got,
            [
                utc(2026, 11, 1, 6, 0, 0),
                utc(2026, 11, 1, 6, 15, 0),
                utc(2026, 11, 1, 6, 30, 0),
                utc(2026, 11, 1, 6, 45, 0),
                utc(2026, 11, 1, 7, 0, 0)
            ]
        );
        let from = utc(2026, 11, 1, 4, 45, 0); // 00:45 EDT: both passes of 01:xx, in order
        let got: Vec<_> = ticks_after(&ny, &quarter, from).take(9).collect();
        let want: Vec<_> = (0..9).map(|k| utc(2026, 11, 1, 5, 0, 0) + chrono::Duration::minutes(15 * k)).collect();
        assert_eq!(got, want);
    }

    /// #40 Y3-F05: after a long sleep, `skip` still runs the fire that just
    /// happened (more than the capped count was owed).
    #[test]
    fn skip_runs_the_fire_that_just_happened_after_a_long_sleep() {
        let every_minute = parse_cron("* * * * *").expect("valid");
        let now = utc(2026, 1, 1, 9, 0, 30);
        assert_eq!(due_runs_in(&Utc, &every_minute, now - chrono::Duration::hours(12), now, CatchUp::Skip, 60), 1);
        let hourly = hourly();
        assert_eq!(due_runs_in(&Utc, &hourly, now - chrono::Duration::hours(12), now, CatchUp::Skip, 60), 1);
        assert_eq!(
            due_runs_in(&Utc, &hourly, now - chrono::Duration::hours(12), now + chrono::Duration::minutes(10), CatchUp::Skip, 60),
            0
        );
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
        std::fs::write(r.join("knowledge/notes/knowledge.yaml"), "name: Notes\nsources: [{ type: dir, path: \".\" }]\n").expect("pack");
        let e = Engine::builder(r).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        let claim = crate::kindex::Busy::claim(&e.inner.refreshing, "notes").expect("claimed");
        assert!(matches!(e.refresh_knowledge("notes").await, Err(EngineError::Conflict(m)) if m.contains("already being refreshed")));
        assert!(e.inner.store.knowledge_state("notes").await.expect("state").last_attempt_at.is_none(), "the refused one wrote nothing");
        drop(claim);
        assert_eq!(e.refresh_knowledge("notes").await.expect("refreshes"), "nothing to refresh; index: 1 section(s) changed, generation 1");
        assert!(e.inner.refreshing.lock().expect("lock").is_empty(), "the claim ends with the refresh");
    }

    /// Run `fut` to its end on a manual clock, moving the clock one wait at a time whenever a timer is asleep;
    /// `each` sees the number of waits so far (no real time passes).
    async fn driven<T>(clock: &crate::clock::Clock, fut: impl std::future::Future<Output = T>, mut each: impl FnMut(usize)) -> T {
        let mut fut = std::pin::pin!(fut);
        let mut waits = 0;
        loop {
            tokio::select! {
                out = &mut fut => return out,
                () = clock.until_timers(1) => {}
            }
            waits += 1;
            each(waits);
            let started = clock.timers_started();
            clock.advance(INDEX_WAIT.1);
            // The woken wait either ends the future or starts the next one.
            tokio::select! {
                out = &mut fut => return out,
                () = clock.until_started(started + 1) => {}
            }
        }
    }

    fn pack_engine(r: &std::path::Path, clock: &crate::clock::Clock) -> Engine {
        std::fs::create_dir_all(r.join("knowledge/notes")).expect("mkdir");
        std::fs::write(r.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::write(r.join("knowledge/notes/knowledge.yaml"), "name: Notes\nsources: [{ type: dir, path: \".\" }]\n").expect("pack");
        Engine::builder(r).store(hangar_store::Store::in_memory().expect("store")).clock(clock.clone()).build().expect("engine")
    }

    /// #88 review (misc-4, misc2-2): a refresh that meets a running index is neither failed nor fresh; it indexes once
    /// the running one ends, and when that takes too long it leaves the state as it was. The waits are the manual clock's.
    #[tokio::test]
    async fn a_refresh_that_meets_a_running_index_is_not_recorded_as_failed() {
        let home = tempfile::tempdir().expect("tempdir");
        let clock = crate::clock::Clock::manual();
        let e = pack_engine(home.path(), &clock);
        let claim = crate::kindex::Busy::claim(&e.inner.indexing, "notes").expect("claimed");
        let mut ticks = 0;
        let said = driven(&clock, e.refresh_knowledge("notes"), |n| ticks = n).await.expect("not an error");
        assert!(said.contains("still running"), "{said}");
        assert_eq!(ticks, INDEX_WAIT.0, "it waited out its whole budget on the clock");
        let st = e.inner.store.knowledge_state("notes").await.expect("state");
        assert!(st.error.is_none() && st.refreshed_at.is_none() && st.last_attempt_at.is_some(), "{st:?}");
        // The index ends while the refresh waits: it indexes, and the pack is fresh.
        let mut claim = Some(claim);
        let said = driven(&clock, e.refresh_knowledge("notes"), |n| {
            if n == 3 {
                drop(claim.take());
            }
        })
        .await
        .expect("refreshes");
        assert!(said.contains("index: 1 section(s) changed"), "{said}");
        let st = e.inner.store.knowledge_state("notes").await.expect("state");
        assert!(st.error.is_none() && st.refreshed_at.is_some(), "{st:?}");
    }

    /// An event automation (two events, the first run on first poll) whose start the loader would not allow to fail:
    /// a required input with no default is put in after loading, as only the runtime sees it.
    fn event_engine(r: &std::path::Path) -> Engine {
        let w = |rel: &str, text: &str| {
            let p = r.join(rel);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            std::fs::write(p, text).expect("write");
        };
        w("hangar.yaml", "notifications: false\nclaude_binary: sh\n");
        w(
            "automations/mail/poll.sh",
            "#!/bin/sh\nprintf '{\"id\":\"m1\",\"title\":\"first\"}\\n{\"id\":\"m2\",\"title\":\"second\"}\\n'\n",
        );
        w(
            "automations/mail/automation.yaml",
            "name: Mail\ntrigger:\n  type: event\n  source: { type: command, command: [sh, ./poll.sh] }\n  first_poll: run\n",
        );
        let e = Engine::builder(r).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        e.edit_registry_for_test(|reg| {
            let a = reg.automations.get_mut("mail").expect("automation");
            a.spec.inputs.push(hangar_core::spec::automation::InputSpec {
                name: "rc".into(),
                description: String::new(),
                required: true,
                default: None,
            });
        });
        e
    }

    /// #88 R01-F004: an event whose run cannot start for a reason that stays is told to the owner (one required item,
    /// however many events and polls), recorded as skipped with its reason in the item, and the events behind it are
    /// still handled instead of the poll stopping at the first.
    #[tokio::test]
    async fn an_event_whose_run_cannot_start_is_told_and_does_not_block_the_next() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = event_engine(home.path());
        assert!(e.poll("mail").await.expect("the poll itself succeeds").is_empty());
        let items = e.inner.store.list_items(hangar_store::ItemFilter::unresolved()).await.expect("items");
        let told: Vec<_> = items.iter().filter(|i| i.title.contains("could not start")).collect();
        assert_eq!(told.len(), 1, "one item for the automation, not one per event: {items:?}");
        assert_eq!(told[0].priority, hangar_core::enums::Priority::Required);
        assert!(told[0].detail.contains("input `rc` is required"), "{}", told[0].detail);
        for event in ["m1", "m2"] {
            let rec = e.inner.store.get_event("mail", event).await.expect("both events were handled and recorded");
            assert_eq!(rec.outcome, EventOutcome::Skipped, "{event}");
            assert!(rec.event.is_some(), "the content is kept, so Run on this works once it is fixed");
        }
        assert!(e.poll("mail").await.expect("polls again").is_empty(), "nothing is retried for ever");
        let again = e.inner.store.list_items(hangar_store::ItemFilter::unresolved()).await.expect("items");
        assert_eq!(again.iter().filter(|i| i.title.contains("could not start")).count(), 1, "still one item");
    }

    /// #88 R01-F004: a failure that may pass (storage, a file) leaves the event unclaimed for the next poll, a refusal
    /// that is deliberate (held, over budget) stops the poll with the error as before, and neither raises an item.
    #[tokio::test]
    async fn an_event_start_failure_that_may_pass_is_tried_again() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = event_engine(home.path());
        assert!(e.inner.store.mark_event_seen("mail", "m1").await.expect("claimed"));
        e.event_start_failed("mail", "m1", &json!({ "id": "m1" }), EngineError::Io("disk".into())).await.expect("goes on");
        assert!(e.inner.store.mark_event_seen("mail", "m1").await.expect("claimed again"), "the claim was undone");
        assert!(matches!(
            e.event_start_failed("mail", "m1", &json!({ "id": "m1" }), EngineError::Conflict("held".into())).await,
            Err(EngineError::Conflict(_))
        ));
        assert!(e.inner.store.mark_event_seen("mail", "m1").await.expect("claimed a third time"), "undone for the retry too");
        let items = e.inner.store.list_items(hangar_store::ItemFilter::unresolved()).await.expect("items");
        assert!(items.is_empty(), "{items:?}");
    }

    /// #88 review (triggers-defs-5): an automation that left the registry while its source ran (a definition being
    /// saved) leaves its events unclaimed for the next poll instead of skipped; an error in storage or files that
    /// lasts is told to the owner after a few polls, once; a fire whose automation vanished is not spent.
    #[tokio::test]
    async fn events_are_not_skipped_for_a_registry_swap_and_a_lasting_file_error_is_told() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = event_engine(home.path());
        let items = |e: &Engine| {
            let e = e.clone();
            async move { e.inner.store.list_items(hangar_store::ItemFilter::unresolved()).await.expect("items") }
        };
        // A lasting Io error: quiet for two polls, then one item, never more.
        for n in 1..=5 {
            assert!(e.inner.store.mark_event_seen("mail", "m1").await.expect("claimed"));
            let lasting =
                e.event_start_failed("mail", "m1", &json!({ "id": "m1" }), EngineError::Io("disk".into())).await.expect("goes on");
            assert!(lasting.is_some_and(|m| m.contains("disk")));
            e.poll_start_failures("mail", PollEnd::Failed("disk".into())).await;
            assert_eq!(items(&e).await.len(), usize::from(n >= START_FAILURES_TOLD), "after {n} polls");
        }
        // The automation is gone from the registry now: the claim is undone and the poll stops with the error.
        e.edit_registry_for_test(|reg| {
            reg.automations.remove("mail");
        });
        assert!(e.inner.store.mark_event_seen("mail", "m2").await.expect("claimed"));
        let err = e.event_start_failed("mail", "m2", &json!({ "id": "m2" }), EngineError::NotFound("automation mail".into())).await;
        assert!(matches!(err, Err(EngineError::NotFound(_))), "{err:?}");
        assert!(e.inner.store.mark_event_seen("mail", "m2").await.expect("claimed again"), "not skipped for good");
        let rec = e.inner.store.get_event("mail", "m2").await.expect("claim row");
        assert_ne!(rec.outcome, EventOutcome::Skipped, "not recorded as skipped");
        // A scheduled fire for an automation that vanished is not spent.
        let now = chrono::Utc::now();
        let last = now - chrono::Duration::minutes(3);
        let state = hangar_store::TriggerState { last_fired_at: Some(last), ..Default::default() };
        e.tick_schedule("mail", "* * * * *", CatchUp::Latest, state, now).await;
        let after = e.inner.store.trigger_state("mail").await.expect("state");
        assert_eq!(after.last_fired_at, Some(last));
        assert_eq!(items(&e).await.len(), 1, "no item for the vanished automation's fire");
    }

    /// Audit #88 (triggers2-2): the count is of polls, not events: three failing events in one poll are one poll,
    /// and a poll with no such failure ends the streak.
    #[tokio::test]
    async fn start_failures_are_counted_per_poll() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = event_engine(home.path());
        let items = || e.inner.store.list_items(hangar_store::ItemFilter::unresolved());
        for _ in 0..3 {
            // Three events of one poll fail: one failure for the poll (the loop in `poll` passes the last one's text).
            e.poll_start_failures("mail", PollEnd::Failed("disk".into())).await;
            assert!(items().await.expect("items").len() <= 1);
        }
        assert_eq!(items().await.expect("items").len(), 1, "three polls in a row");
        // Close it, then: two failing polls, a clean poll, two failing polls: never three in a row.
        for i in items().await.expect("items") {
            e.inner.store.delete_item(&i.id).await.expect("closed");
        }
        let failed = || PollEnd::Failed("x".into());
        for poll in [PollEnd::Started, failed(), failed(), PollEnd::Started, failed(), failed()] {
            e.poll_start_failures("mail", poll).await;
        }
        assert!(items().await.expect("items").is_empty(), "a poll that started a run ended the streak");
        // A poll that did nothing about starts (no events, or events that matched nothing) leaves the streak as it was.
        e.poll_start_failures("mail", PollEnd::Neither).await;
        e.poll_start_failures("mail", failed()).await;
        assert_eq!(items().await.expect("items").len(), 1, "two failing polls, a quiet one, a third failing: three in a row");
    }

    /// #88 review (triggers3-1): driven through `poll`, a source that returns nothing between failing polls does not end
    /// the streak: the owner is told after the third failing poll, and a poll that starts a run ends it.
    #[tokio::test]
    async fn a_poll_with_no_events_does_not_end_a_streak_of_failing_starts() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = event_engine(home.path());
        e.edit_registry_for_test(|reg| {
            reg.automations.get_mut("mail").expect("automation").spec.inputs.clear();
        });
        let script = home.path().join("automations/mail/poll.sh");
        let events = std::fs::read_to_string(&script).expect("script");
        // Run as `sh ./poll.sh`, so it needs no interpreter line.
        let quiet = "exit 0\n";
        let told = || async { e.inner.store.list_items(hangar_store::ItemFilter::unresolved()).await.expect("items").len() };
        e.inner.store.fail_writes(&["runs"], true).await.expect("full disk");
        for (n, script_text) in [&events, &events, quiet, &events].into_iter().enumerate() {
            std::fs::write(&script, script_text).expect("write");
            e.poll("mail").await.expect("the poll itself goes on");
            assert_eq!(told().await, usize::from(n == 3), "after poll {}", n + 1);
        }
        e.inner.store.fail_writes(&["runs"], false).await.expect("space again");
        std::fs::write(&script, &events).expect("write");
        assert!(!e.poll("mail").await.expect("polls").is_empty(), "the events start now");
        let streak = e.inner.start_failures.lock().expect("lock").get("mail").copied();
        assert_eq!(streak, None, "a poll that started a run ended the streak");
    }

    /// Audit #88 (triggers2-3): a fire list cut short counts again from the last slot that started.
    #[test]
    fn a_catch_up_cut_short_resumes_after_the_slots_that_started() {
        let schedule = parse_cron("* * * * *").expect("cron");
        let last = chrono::DateTime::parse_from_rfc3339("2026-01-01T10:00:00Z").expect("t").with_timezone(&Utc);
        let now = last + chrono::Duration::minutes(3);
        assert_eq!(unspent_from(&Utc, &schedule, last, now, 0), last);
        assert_eq!(unspent_from(&Utc, &schedule, last, now, 1), last + chrono::Duration::minutes(1));
        assert_eq!(unspent_from(&Utc, &schedule, last, now, 2), last + chrono::Duration::minutes(2));
        assert_eq!(unspent_from(&Utc, &schedule, last, now, 50), now, "past the end of the owed slots: spent");
        // The resumed count owes exactly the slots not started.
        let from = unspent_from(&Utc, &schedule, last, now, 1);
        assert_eq!(due_runs_in(&Utc, &schedule, from, now, CatchUp::All, 60), 2);
    }

    /// #88 review (triggers-defs-6): changes to one pack's state made at once all stand.
    #[tokio::test]
    async fn changes_to_a_packs_state_made_at_once_are_all_kept() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = pack_engine(home.path(), &crate::clock::Clock::manual());
        let all = (0..24).map(|_| {
            e.update_knowledge_state("notes", |s| {
                s.error.get_or_insert_with(String::new).push('x');
                true
            })
        });
        assert!(futures::future::join_all(all).await.into_iter().all(|ok| ok));
        assert_eq!(e.inner.store.knowledge_state("notes").await.expect("state").error.expect("error").len(), 24);
        assert!(!e.update_knowledge_state("notes", |_| false).await, "nothing changed, nothing written");
    }

    /// Whether the pack's document `key` is in the index.
    fn indexed_doc(e: &Engine, key: &str) -> bool {
        e.inner.kindex.document_nodes("notes", key).is_ok_and(|n| !n.is_empty())
    }

    /// #88 R04-F001: a refresh that gave up waiting for a running index asks for another pass, which runs when that job
    /// ends (or now, when it ended meanwhile), indexes what the refresh pulled, and makes the pack fresh, instead of leaving
    /// the index behind the files until a later refresh.
    #[tokio::test]
    async fn a_refresh_that_gave_up_on_a_running_index_has_the_pack_indexed_when_it_ends() {
        let home = tempfile::tempdir().expect("tempdir");
        let clock = crate::clock::Clock::manual();
        let e = pack_engine(home.path(), &clock);
        let claim = crate::kindex::Busy::claim(&e.inner.indexing, "notes").expect("claimed");
        let said = driven(&clock, e.refresh_knowledge("notes"), |_| {}).await.expect("not an error");
        assert!(said.contains("indexed again when that ends"), "{said}");
        assert!(e.inner.reindex_after.lock().expect("lock").contains("notes"), "the pass is asked for");
        // The job ends (its own end starts the asked pass); a file pulled meanwhile is in the index afterwards.
        std::fs::write(home.path().join("knowledge/notes/pulled.md"), "# Pulled\nnew text\n").expect("write");
        drop(claim);
        // The pack derives values too: with nothing approved yet, that step makes none and fails nothing.
        std::fs::write(
            home.path().join("knowledge/notes/knowledge.yaml"),
            "name: Notes\nsources: [{ type: dir, path: \".\" }]\nderive:\n  max_usd_per_month: 1\n  each: [{ name: summary, prompt: Five lines. }]\n",
        )
        .expect("pack");
        e.reload();
        e.reindex_requested("notes").await;
        e.reindex_requested("gone").await;
        assert!(indexed_doc(&e, "0/pulled.md"), "what was pulled is indexed");
        let st = e.inner.store.knowledge_state("notes").await.expect("state");
        assert!(st.error.is_none() && st.refreshed_at.is_some(), "the pack is fresh once indexed: {st:?}");
    }

    /// #88 R04-F001: the end of an index job takes the asked pass, and a request that finds nothing running runs at once.
    #[tokio::test]
    async fn an_asked_reindex_runs_when_a_job_ends_or_at_once_when_none_runs() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = pack_engine(home.path(), &crate::clock::Clock::manual());
        // The asked pass is a spawned task: wait for that task itself to end, not for time.
        e.request_reindex("notes").expect("nothing ran, so a pass was started").await.expect("the pass ended");
        assert!(indexed_doc(&e, "0/knowledge.yaml"), "nothing was running, so the asked pass ran");
        assert!(e.inner.reindex_after.lock().expect("lock").is_empty());
        // Asked while a job runs: left for the job's end.
        let claim = crate::kindex::Busy::claim(&e.inner.indexing, "notes").expect("claimed");
        assert!(e.request_reindex("notes").is_none(), "no pass starts while a job runs");
        assert!(e.inner.reindex_after.lock().expect("lock").contains("notes"), "waits for the job");
        drop(claim);
        e.index_pack("notes").await.expect("a job that ends");
        assert!(e.inner.reindex_after.lock().expect("lock").is_empty(), "the end of the job took the request");
        // A request whose pass meets another job asks again instead of being lost.
        let claim = crate::kindex::Busy::claim(&e.inner.indexing, "notes").expect("claimed");
        e.reindex_requested("notes").await;
        assert!(e.inner.reindex_after.lock().expect("lock").contains("notes"));
        drop(claim);
    }

    /// #40 RUN-F08: a due scheduled run that cannot be created leaves one required item and an alert, however many fires were
    /// due. (A required input with no default is refused when the file loads now, #88 R01-F004, so it is put in after loading.)
    #[tokio::test]
    async fn a_scheduled_run_that_cannot_start_leaves_a_required_item() {
        let home = tempfile::tempdir().expect("tempdir");
        let r = home.path();
        std::fs::create_dir_all(r.join("automations/needy")).expect("mkdir");
        std::fs::write(r.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::write(r.join("automations/needy/automation.yaml"), "name: Needy\ntrigger: { type: schedule, cron: '* * * * *' }\n")
            .expect("file");
        let e = Engine::builder(r).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        e.edit_registry_for_test(|reg| {
            let a = reg.automations.get_mut("needy").expect("automation");
            a.spec.inputs.push(hangar_core::spec::automation::InputSpec {
                name: "topic".into(),
                description: String::new(),
                required: true,
                default: None,
            });
        });
        let items = |e: &Engine| {
            let e = e.clone();
            async move {
                let filter = hangar_store::ItemFilter { automation_id: Some("needy".into()), ..hangar_store::ItemFilter::unresolved() };
                e.inner.store.list_items(filter).await.expect("items")
            }
        };
        e.inner.store.set_last_fired("needy", chrono::Utc::now() - chrono::Duration::minutes(3)).await.expect("seeded");
        e.tick().await;
        assert!(e.inner.store.list_runs(Default::default()).await.expect("runs").is_empty(), "no run could be made");
        let all = items(&e).await;
        let lost = all.iter().filter(|i| i.title == "The scheduled run of needy could not start").collect::<Vec<_>>();
        assert_eq!(lost.len(), 1, "one item, however many fires were due: {all:?}");
        assert!(lost[0].priority == hangar_core::enums::Priority::Required && lost[0].detail.contains("was not created"), "{lost:?}");
        // The next failing fire adds nothing while that item is open.
        e.inner.store.set_last_fired("needy", chrono::Utc::now() - chrono::Duration::minutes(2)).await.expect("seeded");
        e.tick().await;
        let all = items(&e).await;
        assert_eq!(all.iter().filter(|i| i.title == "The scheduled run of needy could not start").count(), 1, "{all:?}");
    }
}
