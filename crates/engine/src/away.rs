//! Away mode (#71): "Away until <time>". Hangar keeps working and stops asking; on return one list (Today's
//! "While you were away") and one folded message per channel say what happened and what waits.
//!
//! - **Where it lives.** One period in `state/away.json` (Hangar's own state, written only from the app and
//!   audited as `away.on`, `away.changed`, `away.off`), read the way the alert settings are, so a restart keeps
//!   it and the clock ends it: [`Away::is_on`] reads the engine's `Clock`, never a timer. What happens once on a
//!   return (one message per target, one record) is the database's (`away_back`, `away_returns`).
//! - **One rule decides holding.** [`Engine::hold_for`] is quiet hours and away together, and it is what
//!   `route_for`, the release pass and the critical promotion all ask. An alert held while away is held as a
//!   quiet-hours alert is (`alert_deliveries.state = 'quiet'`), released by the same pass when neither applies,
//!   so it is never held twice or released twice, and there is no second holding mechanism.
//! - **Nothing is decided by being away.** Nothing here approves, rejects or releases a draft, a hold or a
//!   policy. Runs, events and earned-autopilot drafts are not looked at, so they go on.
//! - **Critical alerts break through** unless the owner turned that off for the period. The reminder about a
//!   deadline inside the period is normal until its last hour and then critical by its own rule
//!   (`UrgencyRule::CriticalWithin`, also while held), so it waits with the rest and then breaks through under
//!   the same switch; the switch lists the waiting drafts whose deadline falls inside the period.
//! - **Stale-case reminders** are not raised while away (`check_stale_cases`) and are raised by the first pass
//!   after the return.

use chrono::{DateTime, Utc};
use hangar_core::alerts::Quiet;
use hangar_core::away::Away;
use hangar_core::enums::DraftStatus;
use hangar_core::friction::Kind as FrictionKind;
use hangar_store::{AwayReturn, DraftFilter};
use serde::Serialize;
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// The period's file, under `state/`.
pub const FILE: &str = "away.json";
/// How long after a return its folded messages are still sent: a Hangar stopped through the return says it at its
/// next start, but not a week later.
pub const BACK_WINDOW_DAYS: i64 = 7;
/// The target name of this Mac in `away_back` (a channel's is its name).
pub(crate) const MAC: &str = "macos";

/// Whether alerts are held for a target now, and whether critical ones still go: its quiet hours and away mode,
/// asked as one question. Held when either holds; critical alerts go only when every hold in force lets them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Hold {
    pub held: bool,
    pub through: bool,
}

/// A draft waiting with a deadline: what the switch lists so the owner sees which fall inside the period.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeadlineBrief {
    pub draft: String,
    pub automation: String,
    pub subject: Option<String>,
    pub at: DateTime<Utc>,
}

/// What the page shows about away mode.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AwayView {
    /// It is on now.
    pub on: bool,
    /// The period on now, or the last one (for the return); none when there has never been one.
    pub away: Option<Away>,
    /// When the last period was over, when it is not on.
    pub over_at: Option<DateTime<Utc>>,
    /// Waiting drafts with a deadline, soonest first (at most 20); the page picks those before its `until`.
    pub deadlines: Vec<DeadlineBrief>,
    /// How many alerts are held now, for this Mac and every channel: what the return message will fold.
    pub held: usize,
    /// The state file is there and cannot be read: nothing is held for being away until it is fixed or removed.
    pub error: Option<String>,
    /// What the store could not be read for ("waiting drafts", "held alerts"): the lists above are then incomplete,
    /// not empty.
    pub unread: Vec<&'static str>,
}

impl<S: crate::Scope> Engine<S> {
    fn away_path(&self) -> std::path::PathBuf {
        self.layout().root().join(hangar_core::layout::STATE_DIR).join(FILE)
    }

    /// The period as stored (running or over), none when there has never been one. An error when the file is there
    /// and cannot be read, so nothing writes over it.
    pub fn away_state(&self) -> Result<Option<Away>> {
        match std::fs::read_to_string(self.away_path()) {
            Ok(t) => serde_json::from_str(&t).map(Some).map_err(|e| {
                EngineError::Invalid(format!(
                    "state/{FILE} cannot be read ({e}); nothing is held for being away until it is fixed or removed"
                ))
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(EngineError::Io(format!("state/{FILE}: {e}"))),
        }
    }

    /// The period that is running at `now`. A file that cannot be read is not away: Hangar then interrupts as it
    /// would, which loses nothing, and the page says why.
    pub(crate) fn away_on(&self, now: DateTime<Utc>) -> Option<Away> {
        match self.away_state() {
            Ok(a) => {
                self.note_away_error(None);
                a.filter(|a| a.is_on(now))
            }
            Err(e) => {
                self.note_away_error(Some(&e.to_string()));
                None
            }
        }
    }

    /// Say that the state file cannot be read, once per distinct problem (every alert asks, so saying it each time
    /// would fill the log), and forget it once the file reads again. True when this call said it.
    pub(crate) fn note_away_error(&self, err: Option<&str>) -> bool {
        let Ok(mut last) = self.inner.away_warned.lock() else { return false };
        match err {
            Some(e) if last.as_deref() != Some(e) => {
                *last = Some(e.to_string());
                tracing::warn!("{e}");
                true
            }
            Some(_) => false,
            None => {
                *last = None;
                false
            }
        }
    }

    /// The one holding rule for a target with quiet hours `quiet`: held when its quiet hours or away mode hold, and
    /// critical alerts through only when each that holds lets them.
    pub(crate) fn hold_for(&self, quiet: &Quiet, now: DateTime<Utc>) -> Hold {
        let in_quiet = crate::quiet::quiet_end(quiet, now).is_some();
        let away = self.away_on(now);
        Hold { held: in_quiet || away.is_some(), through: (!in_quiet || quiet.critical_through) && away.is_none_or(|a| a.critical_through) }
    }

    /// Switch away mode on until `until`, or change the running period (its end and whether critical alerts
    /// break through) without starting a new one, so the return is still said once.
    ///
    /// `expected` is the period the owner's form was drawn from (none: it was drawn with nothing running). A
    /// period that is not that one, or a form drawn "off" while one runs, is refused with a conflict, so a second
    /// browser or the clock never has its change overwritten by a form that was stale (AGENTS.md, rule 6).
    ///
    /// Starting a period over one that ended earlier and whose return was never recorded records that return first
    /// (the friction log and the time to clear), but sends none of its messages: the owner is away again, and the
    /// return that ends this period says everything held meanwhile.
    pub async fn set_away(&self, until: DateTime<Utc>, critical_through: bool, expected: Option<&str>) -> Result<Away> {
        let now = self.now();
        Away::validate_until(now, until).map_err(EngineError::Invalid)?;
        let _one = self.inner.edits.lock().await;
        let stored = self.away_state()?;
        let running = stored.clone().filter(|a| a.is_on(now));
        match (expected, &running) {
            (None, None) => {}
            (Some(e), Some(r)) if e == r.episode => {}
            _ => return Err(EngineError::Conflict("away changed elsewhere: look at it again".into())),
        }
        let changed = running.is_some();
        if let Some(prev) = stored.filter(|a| !a.is_on(now) && !changed) {
            self.record_return_of(&prev, now, false).await;
        }
        let away = match running {
            Some(a) => Away { until, critical_through, ..a },
            None => Away { episode: hangar_core::model::new_id(), started_at: now, until, critical_through, ended_at: None },
        };
        self.save_away(&away)?;
        let action = if changed { "away.changed" } else { "away.on" };
        self.audit("me", action, "away".into(), json!({ "until": until, "critical_through": critical_through })).await;
        self.inner.bus.publish("away", None);
        Ok(away)
    }

    /// The owner is back: end the running period now. What was held is released by the next pass, with one message
    /// per channel.
    /// `expected` is the period the owner's page showed: another one, or none named at all, is a conflict, not an ending
    /// of whatever runs (a caller that does not say which period it means has not looked).
    pub async fn end_away(&self, expected: Option<&str>) -> Result<Away> {
        let now = self.now();
        let _one = self.inner.edits.lock().await;
        let running = self.away_state()?.filter(|a| a.is_on(now)).ok_or_else(|| EngineError::Conflict("you are not away".into()))?;
        if expected != Some(running.episode.as_str()) {
            return Err(EngineError::Conflict("away changed elsewhere: look at it again".into()));
        }
        let away = Away { ended_at: Some(now), ..running };
        self.save_away(&away)?;
        self.audit("me", "away.off", "away".into(), json!({ "was_until": away.until })).await;
        self.inner.bus.publish("away", None);
        Ok(away)
    }

    fn save_away(&self, a: &Away) -> Result<()> {
        let text = serde_json::to_string_pretty(a).map_err(|e| EngineError::Invalid(e.to_string()))?;
        crate::authority::write_private(&self.away_path(), &text).map_err(|e| EngineError::Io(format!("state/{FILE}: {e}")))
    }

    /// What the page shows: the period, and the waiting drafts whose deadline the switch must name.
    pub async fn away_view(&self) -> AwayView {
        let now = self.now();
        let (away, error) = match self.away_state() {
            Ok(a) => (a, None),
            Err(e) => (None, Some(e.to_string())),
        };
        let on = away.as_ref().is_some_and(|a| a.is_on(now));
        let over_at = away.as_ref().filter(|a| !a.is_on(now)).map(Away::over_at);
        let mut deadlines = Vec::new();
        let mut unread = Vec::new();
        // Every waiting draft the Inbox counts: the oldest, whose deadlines come first, are not the ones to cut.
        let waiting =
            DraftFilter { statuses: vec![DraftStatus::Pending], limit: Some(crate::overview::INBOX_DRAFTS), ..Default::default() };
        match self.inner.store.list_drafts(waiting).await {
            Ok(drafts) => {
                for d in drafts {
                    if let Some(at) = self.draft_deadline(&d).await.filter(|at| *at > now) {
                        deadlines.push(DeadlineBrief { draft: d.id, automation: d.automation_id, subject: d.subject, at });
                    }
                }
            }
            Err(_) => unread.push("waiting drafts"),
        }
        deadlines.sort_by_key(|d| d.at);
        deadlines.truncate(20);
        // Distinct alerts, not deliveries: one alert held for two channels and this Mac is one alert.
        let held = self.inner.store.held_alert_count().await.unwrap_or_else(|_| {
            unread.push("held alerts");
            0
        });
        AwayView { on, away, over_at, deadlines, held, error, unread }
    }

    /// The period whose return still has to be said at `now`: over, not older than [`BACK_WINDOW_DAYS`].
    fn away_returned(&self, now: DateTime<Utc>) -> Option<Away> {
        self.away_state().ok().flatten().filter(|a| !a.is_on(now) && now - a.over_at() <= chrono::Duration::days(BACK_WINDOW_DAYS))
    }

    /// Take the "you are back" message of `target` for the period that just ended: the period's episode when this call
    /// moved it from due to sending, so the caller sends it and then says how it went with [`Self::finish_back`].
    /// Nothing is taken while away is on, after a window has passed, for a target that was not greeted when the return
    /// was recorded (a channel connected later), or when it is already sent or being sent.
    pub(crate) async fn claim_back(&self, target: &str, now: DateTime<Utc>) -> Option<String> {
        let away = self.away_returned(now)?;
        match self.inner.store.claim_away_back(&away.episode, target, now).await {
            Ok(true) => Some(away.episode),
            _ => None,
        }
    }

    /// The targets whose "you are back" message is still due at `now`.
    pub(crate) async fn back_due(&self, now: DateTime<Utc>) -> Vec<String> {
        let Some(away) = self.away_returned(now) else { return Vec::new() };
        self.inner.store.due_away_back(&away.episode).await.unwrap_or_default()
    }

    /// The post went or was refused for good (`sent`), or failed and is due again.
    pub(crate) async fn finish_back(&self, episode: &str, target: &str, sent: bool) {
        let _ = self.inner.store.finish_away_back(episode, target, sent).await;
    }

    /// The Inbox's length, for the message that says how much waits.
    pub(crate) async fn back_waiting(&self) -> usize {
        self.overview().await.map_or(0, |o| o.inbox)
    }

    /// Record the return once (how many rows waited and how long the owner was away) and prune what is old. Run by
    /// the pass that sends held alerts, so it also happens after a Hangar that was stopped through the return. The
    /// channels set up at this moment, and this Mac, are the ones to be told: a channel connected later is not.
    pub(crate) async fn away_upkeep(&self, now: DateTime<Utc>) {
        let _ = self.inner.store.prune_away(now - chrono::Duration::days(BACK_WINDOW_DAYS * 4)).await;
        let Some(away) = self.away_returned(now) else { return };
        self.record_return_of(&away, now, true).await;
    }

    /// Record the return of `away` if it is not recorded yet, and (`greet`) make the "you are back" message due for the
    /// channels set up now and this Mac.
    async fn record_return_of(&self, away: &Away, at: DateTime<Utc>, greet: bool) {
        let store = &self.inner.store;
        if store.has_return(&away.episode).await.unwrap_or(true) {
            return;
        }
        let waiting = self.back_waiting().await;
        let away_ms = u64::try_from((away.over_at() - away.started_at).num_milliseconds()).unwrap_or(0);
        // The return and its greetings are one write: a stop or an error between them cannot leave a return that nobody is
        // told about.
        let targets: Vec<String> = if greet {
            let mut t: Vec<String> =
                self.alert_settings().map(|s| s.channels.keys().map(|k| k.as_str().to_string()).collect()).unwrap_or_default();
            t.push(MAC.to_string());
            t
        } else {
            Vec::new()
        };
        let ret = AwayReturn { episode: away.episode.clone(), returned_at: at, waiting, away_ms, cleared_at: None };
        if !store.record_return(ret, targets).await.unwrap_or(false) {
            return;
        }
        self.friction(FrictionKind::AwayReturned, |e| {
            e.count = Some(u32::try_from(waiting).unwrap_or(u32::MAX));
            e.duration_ms = Some(away_ms);
        });
        self.audit("hangar", "away.returned", "away".into(), json!({ "waiting": waiting, "greeted": greet })).await;
        // The clock ended it, so nothing else says so: the banner and the list change now.
        self.inner.bus.publish("away", None);
    }

    /// The Inbox is `inbox` long: a return whose rows are all decided is cleared, once, and the time it took is
    /// recorded. Called where the length is known, so the time is not rounded to a sampling pass.
    pub(crate) async fn away_note_inbox(&self, inbox: usize) {
        if inbox > 0 {
            return;
        }
        let now = self.now();
        for r in self.inner.store.open_returns().await.unwrap_or_default() {
            if self.inner.store.clear_return(&r.episode, now).await.unwrap_or(false) {
                self.friction(FrictionKind::AwayCleared, |e| {
                    e.count = Some(u32::try_from(r.waiting).unwrap_or(u32::MAX));
                    e.duration_ms = Some(u64::try_from((now - r.returned_at).num_milliseconds()).unwrap_or(0));
                });
            }
        }
    }
}
