//! Send unless you stop it (#75): a delayed send between approving every draft and autopilot.
//!
//! A draft of an action with a `send_after:` entry is an ordinary waiting draft (policy `approve`) with a countdown
//! row beside it (`send_countdowns`, one per draft, ever). Nothing here widens what may leave: when the time is up
//! the draft is sent through [`Engine::decide_draft_in`], the one path an Inbox approval takes, against the `seen`
//! fingerprint of what the owner could see when the countdown started, and every reason a draft is decided alone in
//! a batch (`batch_alone`) also keeps it out of a countdown.
//!
//! **Stored.** Times are stored, never timers: a pass ([`Engine::pass_countdowns`], from the scheduler's tick) reads
//! them on the engine's `Clock`. Every move is one compare-and-set the caller acts on only when its own update took the
//! row, so two passes, a Stop and an Approve never all win (AGENTS.md, rules 6 and 8).
//!
//! **Delivered.** A countdown starts only when a notification reached the owner ([`Engine::note_delivered`]): a chat
//! post that succeeded (a button offer or the plain message), a desktop notification shown (only where the desktop can
//! show one), or a folded quiet-hours, digest or away message that was actually sent. A message held back for quiet
//! hours or away time counts when it is sent, not when it was held.
//!
//! **Seen.** It runs only while the owner could have seen the draft: not during the quiet hours of the channel that
//! told them, not while away, not while everything is paused. Time left is kept across such a pause. A pass that finds
//! it has not looked at a running countdown for longer than [`Engine::stall`] (Hangar stopped, a laptop asleep) does
//! not count that time, and a countdown whose time passed meanwhile waits for the owner instead of sending.
//!
//! **Changed.** A draft that is not what the countdown started on (its `seen` differs), or that no longer passes
//! every check, ends the countdown, and the draft waits as any draft does. It never restarts by itself: restarting
//! would mean sending on a text the notification never showed.
//!
//! **Stop, Approve, Undo.** Stop ends a countdown that has not begun to send; Approve is an ordinary approval and ends
//! it; both are compare-and-set against the send, so a draft is sent once or not at all. An Undo of a countdown's send
//! behaves as an Undo of an automatic one: the draft is back in the Inbox and never counts down again, and the step is
//! switched back to approval in the file.

use chrono::{DateTime, Duration, Utc};
use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use hangar_core::contract::DraftText;
use hangar_core::enums::{DraftStatus, Policy};
use hangar_core::friction::Kind as FrictionKind;
use hangar_core::model::{AuditEntry, Draft, new_id};
use hangar_core::send_after::{self as core, SendAfterSpec};
use hangar_core::tune::{Suggestion, SuggestionStatus};
use hangar_store::Countdown;
use serde::Serialize;
use serde_json::json;

use crate::batch::Known;
use crate::deliver::Deliver;
use crate::drafts::DraftEdit;
use crate::remote::Origin;
use crate::{Engine, EngineError, Result};

/// The least a paused countdown has left when it starts counting again (or its whole delay when that is shorter):
/// whoever comes back from quiet hours or being away gets a moment to see what waits.
pub const MIN_AFTER_PAUSE_SECS: i64 = 300;

/// What a countdown looks like to the pages (the Inbox, Today, the action page).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CountdownView {
    /// `awaiting`, `running`, `paused`, `firing`, `sent`, `stopped`, `approved`, `ended`, `undone`, `undone_off`.
    pub state: String,
    /// Whether a Stop can still be pressed.
    pub stoppable: bool,
    /// While paused: what is left when it counts again (never less than the minimum after a pause).
    pub resume_left_secs: Option<i64>,
    pub delay_secs: u64,
    /// The delay in words (`30 min`).
    pub delay: String,
    /// When it sends, while it counts.
    pub sends_at: Option<DateTime<Utc>>,
    /// What is left: while counting until `sends_at`, while paused what was kept.
    pub left_secs: Option<i64>,
    /// Why it is paused (`quiet`, `away`, `paused`) and until when, when that is known.
    pub paused_for: Option<String>,
    pub paused_until: Option<DateTime<Utc>>,
    /// While paused as `stop_gone`: whether it is the chat's connection that is down (a Stop there is not read), rather
    /// than the offer having run out.
    pub connection_down: bool,
    /// Which notification started it: `macos` (this computer) or a channel.
    pub delivered_via: Option<String>,
    pub delivered_at: Option<DateTime<Utc>>,
    /// Why there is no countdown (it could not start, or ended without sending), as a sentence.
    pub why: Option<String>,
    pub ended_at: Option<DateTime<Utc>>,
}

/// What a countdown may do with a draft right now.
#[derive(Debug)]
pub(crate) enum Can {
    Yes(Box<SendAfterSpec>),
    /// Not yet: Hangar is still checking where it goes.
    Later(String),
    /// Never for this draft: it waits for the owner as an ordinary draft.
    No(String),
}

/// What opening a draft in the Inbox came to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SeenAnswer {
    /// The countdown is counting because of this open (or already was and now has the Inbox for its Stop).
    pub started: bool,
    /// Why not: `quiet`, `away`, `paused`, `unreadable`, `checking`, `waiting`, `none` or `over`.
    pub why: Option<&'static str>,
    /// When the hold ends, when it is known.
    pub until: Option<DateTime<Utc>>,
}

/// Where the owner's attention is not: the first reason a notification would not be seen now.
pub(crate) struct Unwatched {
    pub(crate) why: &'static str,
    pub(crate) until: Option<DateTime<Utc>>,
}

impl<S: crate::Scope> Engine<S> {
    /// How long a running countdown may go unseen by a pass before the gap is treated as Hangar not running.
    pub(crate) fn stall(&self) -> Duration {
        Duration::seconds((self.registry().settings.tick_secs as i64 * 3).max(90))
    }

    /// Give a new waiting draft its countdown row when its action has a `send_after:` entry. Called before the
    /// draft's approval alert is raised, so the notification that follows can start it.
    pub async fn register_countdown(&self, d: &Draft) {
        if d.status != DraftStatus::Pending || d.policy != Policy::Approve {
            return;
        }
        let reg = self.policy_now();
        let Some(spec) = reg.automation_spec(&d.automation_id).and_then(|s| s.send_after.get(&d.action)) else { return };
        if let Err(e) = self.inner.store.add_countdown(&d.id, &d.automation_id, &d.action, spec.delay_secs, self.now()).await {
            tracing::warn!("could not give draft {} a countdown: {e}", d.id);
        }
    }

    /// Whether a countdown may run for `d` now, from the owner's definitions as they are and the draft as it is. Every reason a
    /// draft is decided alone in a batch is one (a held automation, a flagged case, a draft over its contract, a new
    /// recipient, shadow mode, `never_auto`, `review_alone`, a destructive send), and so are the ones only a countdown
    /// has: a snoozed draft, a draft outside the entry's own contract, one that would search the mailbox for its message.
    pub(crate) async fn countdown_can(&self, d: &Draft, known: &Known) -> Can {
        let reg = self.policy_now();
        let Some(spec) = reg.automation_spec(&d.automation_id) else { return Can::No("its automation is gone".into()) };
        let Some(entry) = spec.send_after.get(&d.action) else {
            return Can::No("send unless you stop it is not on for this action any more".into());
        };
        if spec.permissions.policy_for(&d.action) != Policy::Approve {
            return Can::No("its policy is not approve any more".into());
        }
        if d.status != DraftStatus::Pending {
            return Can::No(format!("the draft is {}", d.status));
        }
        if self.inner.store.countdown_undone_pending(&d.automation_id, &d.action).await.unwrap_or(true) {
            return Can::No("you undid an earlier send, and send unless you stop it is not switched back yet".into());
        }
        if self.is_snoozed("draft", &d.id).await {
            return Can::No("you snoozed it".into());
        }
        // What the action is, whether or not an entry exists: a send nobody can take back, one the owner's own rules keep
        // from going unattended, one carried out by hand or only drafted.
        if let Some(a) = reg.action(&d.action) {
            let connector = match &a.kind {
                hangar_core::spec::action::ActionKind::Agent { connector, .. } => reg.connector(connector),
                _ => None,
            };
            if let Some(why) = core::action_barred(a, connector) {
                return Can::No(why);
            }
        }
        if self.in_shadow(&d.automation_id).await {
            return Can::No("its automation is in shadow mode".into());
        }
        if crate::drafts::searches_for_message(&reg, d) {
            return Can::No("it would search the mailbox for the message it replies to, and nobody has seen which one".into());
        }
        if let Some(a) = self.batch_alone(&reg, d, known).await {
            if a == hangar_core::batch::Alone::Unchecked && d.delivery.as_ref().is_some_and(hangar_core::model::DeliveryTarget::checking) {
                return Can::Later("Hangar is still checking where it goes".into());
            }
            return Can::No(a.reason().to_string());
        }
        let to: Vec<String> = d.delivery.iter().flat_map(|x| x.to.iter().chain(&x.cc).cloned()).collect();
        let broken = entry.outside(
            &DraftText {
                automation: &d.automation_id,
                target: d.target.as_deref(),
                subject: d.subject.as_deref(),
                body: &d.body,
                recipients: &to,
            },
            d.delivery.as_ref().is_some_and(hangar_core::model::DeliveryTarget::pinned),
        );
        if !broken.is_empty() {
            return Can::No(format!("outside what goes this way ({})", broken.join("; ")));
        }
        Can::Yes(Box::new(entry.clone()))
    }

    /// Why the owner could not be shown a draft now, or `None` when they could: everything paused, away time, any
    /// quiet window that is on (the desktop's or any channel's), and, failing closed, a setting or the away state that
    /// cannot be read (an unreadable file says nothing about whether the owner can be reached).
    pub(crate) async fn countdown_unwatched(&self, now: DateTime<Utc>) -> Option<Unwatched> {
        if self.inner.store.paused_all().await.unwrap_or(true) {
            return Some(Unwatched { why: "paused", until: None });
        }
        match self.away_state() {
            Err(_) => return Some(Unwatched { why: "unreadable", until: None }),
            Ok(a) => {
                if let Some(a) = a.filter(|a| a.is_on(now)) {
                    return Some(Unwatched { why: "away", until: Some(a.until) });
                }
            }
        }
        let Ok(settings) = self.alert_settings() else { return Some(Unwatched { why: "unreadable", until: None }) };
        let ends = std::iter::once(&settings.macos_quiet)
            .chain(settings.channels.values().map(|c| &c.quiet))
            .filter_map(|q| crate::quiet::quiet_end(q, now))
            .max();
        ends.map(|end| Unwatched { why: "quiet", until: Some(end) })
    }

    /// The owner was shown this draft with a way to stop it (`via`: `inbox` when they opened it there, or the chat
    /// whose offer, naming the delay and carrying Stop, was just posted): the first is kept, and the countdown starts at
    /// once when it may. Nothing else counts: a desktop notification is only handed to the operating system (Hangar
    /// cannot know it was seen), a plain chat alert or a webhook may reach nobody, and Teams answers before it posts.
    /// A desktop notification with buttons (#72) carries Approve and Reject but no Stop and never names a delay, so it
    /// does not call this either: only a message that can stop the countdown starts it.
    pub async fn note_delivered(&self, draft_id: &str, via: &str, seen: Option<&str>) {
        // Where it goes is still being read: what was shown is not what the countdown will go on, so nothing counts yet.
        if self
            .inner
            .store
            .get_draft(draft_id)
            .await
            .is_ok_and(|d| d.delivery.as_ref().is_some_and(hangar_core::model::DeliveryTarget::checking))
        {
            return;
        }
        match self.inner.store.note_countdown_delivered(draft_id, self.now(), via, seen).await {
            Ok(true) => {
                self.audit("hangar", "countdown.told", format!("draft:{draft_id}"), json!({ "via": via })).await;
                self.countdown_pass_one(draft_id).await;
            }
            Ok(false) => {}
            Err(e) => tracing::warn!("could not note that draft {draft_id} was shown: {e}"),
        }
    }

    /// The owner opened the draft in the Inbox, where its countdown and Stop are on the page, as it was drawn (`seen` is the
    /// fingerprint the page holds: a draft that is not that any more was not what was shown, so nothing counts). Counts only
    /// while the owner could be reached; an open in quiet hours or away time says so and is not kept, so it never starts
    /// the countdown later by itself. A countdown whose chat Stop is gone is given the Inbox as its Stop.
    pub async fn note_seen_in_inbox(&self, draft_id: &str, seen: &str) -> Result<SeenAnswer> {
        let d = self.inner.store.get_draft(draft_id).await?;
        let no = |why: &'static str, until| SeenAnswer { started: false, why: Some(why), until };
        let Some(row) = self.inner.store.countdown(draft_id).await? else { return Ok(no("none", None)) };
        if d.status != DraftStatus::Pending || !row.is_live() {
            return Ok(no("over", None));
        }
        if self.draft_seen(&d).await != seen {
            return Err(EngineError::Conflict(hangar_core::seen::CHANGED.into()));
        }
        if d.delivery.as_ref().is_some_and(hangar_core::model::DeliveryTarget::checking) {
            return Ok(no("checking", None));
        }
        if let Some(u) = self.countdown_unwatched(self.now()).await {
            return Ok(no(u.why, u.until));
        }
        if matches!(row.state.as_str(), "running" | "paused") {
            // Opened where it counts: the Inbox is a Stop that cannot go dead.
            let _ = self.inner.store.rehome_countdown_to_inbox(draft_id, seen).await;
            // One that was paused for want of a Stop counts again at once.
            self.countdown_pass_one(draft_id).await;
            self.inner.bus.publish("draft", Some(draft_id));
            return Ok(SeenAnswer { started: true, why: None, until: None });
        }
        // Told in a chat that could not count it: the Inbox is its Stop now, and it starts.
        if row.delivered_at.is_some() && self.inner.store.rehome_countdown_to_inbox(draft_id, seen).await.unwrap_or(false) {
            self.countdown_pass_one(draft_id).await;
        }
        self.note_delivered(draft_id, "inbox", Some(seen)).await;
        let started = self.inner.store.countdown(draft_id).await?.is_some_and(|c| c.state == "running");
        Ok(SeenAnswer { started, why: (!started).then_some("waiting"), until: None })
    }

    /// One pass over every live countdown: start those the owner was shown, pause and resume them around quiet
    /// hours and away time, end those that cannot go on, and send those whose time is up. Returns how many it sent.
    ///
    /// One `now` is taken after the rows are read, so a slow send earlier in the pass cannot make a later row look
    /// unwatched. The monotonic clock is read beside it and catches what the wall clock alone would not: a scheduler that
    /// stalled (a pass that comes later than the stall after the one before) or a wall clock stepped back. It does not
    /// run during system sleep, so a sleeping computer is caught by the wall-clock gap of each row, not by this.
    pub async fn pass_countdowns(&self) -> usize {
        let Ok(rows) = self.inner.store.live_countdowns().await else { return 0 };
        let (now, mono) = (self.now(), self.inner.clock.mono());
        let stalled = self
            .inner
            .countdown_pass
            .lock()
            .map(|mut last| last.replace(mono).is_some_and(|prev| mono.since(prev) > self.stall().to_std().unwrap_or_default()))
            .unwrap_or(true);
        if rows.is_empty() {
            return 0;
        }
        let known = self.known_recipients().await.unwrap_or_default();
        let mut sent = 0;
        for row in rows {
            sent += usize::from(self.countdown_step(row, &known, now, stalled).await);
        }
        sent
    }

    async fn countdown_pass_one(&self, draft_id: &str) {
        let Ok(Some(row)) = self.inner.store.countdown(draft_id).await else { return };
        if !row.is_live() {
            return;
        }
        let known = self.known_recipients().await.unwrap_or_default();
        self.countdown_step(row, &known, self.now(), false).await;
    }

    /// End a live countdown as `state`, audited, once: only the call whose update took the row says so.
    async fn countdown_end(&self, draft_id: &str, state: &str, why: &str) -> bool {
        match self.inner.store.end_countdown(draft_id, state, Some(why), self.now()).await {
            Ok(true) => {
                self.audit("hangar", "countdown.ended", format!("draft:{draft_id}"), json!({ "state": state, "why": why })).await;
                self.inner.bus.publish("draft", Some(draft_id));
                true
            }
            _ => false,
        }
    }

    /// The owner decided this draft by hand (`approved`, or `ended` for a rejection): its countdown is over.
    pub(crate) async fn countdown_by_owner(&self, draft_id: &str, state: &str, why: &str) {
        if let Ok(true) = self.inner.store.end_countdown(draft_id, state, Some(why), self.now()).await {
            self.audit("me", "countdown.ended", format!("draft:{draft_id}"), json!({ "state": state, "why": why })).await;
        }
        // The owner deciding a draft a countdown once sent (it came back to the Inbox another way) closes that old send.
        self.countdown_returned(draft_id, "you decided it again").await;
    }

    /// A draft a countdown sent is waiting again by a route other than the Undo of that send (the automation was held,
    /// Hangar stopped in the window, a re-check refused it, the owner decided it again): the countdown's send is over, so a
    /// later Undo of the owner's own approval is never mistaken for an Undo of the countdown's.
    pub(crate) async fn countdown_returned(&self, draft_id: &str, why: &str) {
        if let Ok(true) = self.inner.store.close_sent_countdown(draft_id, why, self.now()).await {
            self.audit("hangar", "countdown.returned", format!("draft:{draft_id}"), json!({ "why": why })).await;
        }
    }

    /// Why a draft a countdown sent must not go when its undo window ends, if it must not: everything a countdown checks
    /// before it sends (a held automation, a flagged case, the entry still on and the policy still `approve`, the
    /// contracts), read again now, with the draft taken as the waiting draft it was.
    pub(crate) async fn countdown_recheck(&self, d: &Draft) -> Option<String> {
        if self.automation_held(&d.automation_id).await {
            return Some(crate::hold::HELD_OUTCOME.to_string());
        }
        let mut waiting = d.clone();
        waiting.status = DraftStatus::Pending;
        let known = self.known_recipients().await.unwrap_or_default();
        match self.countdown_can(&waiting, &known).await {
            Can::Yes(_) => None,
            Can::No(why) | Can::Later(why) => Some(format!("Waiting for you: {why}.")),
        }
    }

    /// Move one countdown a step. Returns whether it sent the draft.
    async fn countdown_step(&self, row: Countdown, known: &Known, now: DateTime<Utc>, stalled: bool) -> bool {
        let store = &self.inner.store;
        let id = row.draft_id.clone();
        let Ok(d) = store.get_draft(&id).await else {
            self.countdown_end(&id, "ended", "the draft is gone").await;
            return false;
        };
        // A send that was claimed and then lost its record (Hangar stopped between them) is settled from the draft.
        if row.state == "firing" && d.status != DraftStatus::Pending {
            self.settle_firing(&id, d.status, "it went out; Hangar stopped before it was recorded").await;
            return false;
        }
        if row.state != "firing" && d.status != DraftStatus::Pending {
            let (state, why) = match d.status {
                DraftStatus::Approved | DraftStatus::Sending | DraftStatus::Sent | DraftStatus::Drafted => ("approved", "you approved it"),
                DraftStatus::Superseded => ("ended", "a newer draft replaced it"),
                _ => ("ended", "it was decided"),
            };
            self.countdown_end(&id, state, why).await;
            return false;
        }
        match row.state.as_str() {
            "awaiting" => {
                match self.countdown_can(&d, known).await {
                    Can::No(why) => {
                        self.countdown_end(&id, "ended", &why).await;
                        return false;
                    }
                    Can::Later(_) => return false,
                    Can::Yes(spec) => {
                        let Some(via) = row.delivered_via.as_deref() else { return false };
                        let seen = self.draft_seen(&d).await;
                        // It starts only on what was shown: a draft that is not that any more was never seen as it is, so the
                        // showing is forgotten and it waits for a fresh open or offer.
                        if row.delivered_seen.as_deref().is_some_and(|shown| shown != seen) {
                            if matches!(store.clear_countdown_delivery(&id).await, Ok(true)) {
                                self.audit(
                                    "hangar",
                                    "countdown.untold",
                                    format!("draft:{id}"),
                                    json!({ "why": "it changed after it was shown" }),
                                )
                                .await;
                                self.inner.bus.publish("draft", Some(&id));
                            }
                            return false;
                        }
                        // Told in a chat whose connection is down: a Stop pressed there would not be read, so it waits.
                        if !self.has_live_stop(&row).await {
                            return false;
                        }
                        if self.countdown_unwatched(now).await.is_some() {
                            return false;
                        }
                        let due = now + Duration::seconds(i64::try_from(spec.delay_secs).unwrap_or(i64::MAX / 2));
                        if matches!(store.start_countdown(&id, &seen, now, due).await, Ok(true)) {
                            self.audit("hangar", "countdown.started", format!("draft:{id}"), json!({ "via": via, "sends_at": due })).await;
                            self.inner.bus.publish("draft", Some(&id));
                        }
                    }
                }
                false
            }
            "running" => self.countdown_running(row, d, known, now, stalled).await,
            "paused" => {
                match self.countdown_can(&d, known).await {
                    Can::No(why) => {
                        self.countdown_end(&id, "ended", &why).await;
                        return false;
                    }
                    Can::Later(_) | Can::Yes(_) => {}
                }
                // Its chat Stop went dead and was not replaced: it counts again once a Stop is live (or the Inbox is its Stop).
                if row.paused_for.as_deref() == Some("stop_gone") && !self.has_live_stop(&row).await {
                    return false;
                }
                if self.countdown_unwatched(now).await.is_none() {
                    let left = resume_left(&row);
                    if matches!(store.resume_countdown(&id, now, now + Duration::seconds(left)).await, Ok(true)) {
                        self.audit("hangar", "countdown.resumed", format!("draft:{id}"), json!({ "left_secs": left })).await;
                        self.inner.bus.publish("draft", Some(&id));
                    }
                }
                false
            }
            // Claimed and not finished: a send in progress, or one a stop cut off before the draft was claimed.
            "firing" => {
                let cut_off = row.checked_at.is_none_or(|at| now - at > self.stall());
                if cut_off && d.status == DraftStatus::Pending {
                    self.countdown_end_firing(&id, "ended", "Hangar stopped before it was sent: it waits for you").await;
                }
                false
            }
            _ => false,
        }
    }

    /// A `firing` row whose draft left Pending: closed as the draft says (went out, failed, or decided otherwise).
    async fn settle_firing(&self, draft_id: &str, status: DraftStatus, went: &str) {
        match status {
            DraftStatus::Approved | DraftStatus::Sending | DraftStatus::Sent | DraftStatus::Drafted => {
                self.countdown_end_firing(draft_id, "sent", went).await
            }
            DraftStatus::Failed => self.countdown_end_firing(draft_id, "ended", "its send failed").await,
            _ => self.countdown_end_firing(draft_id, "ended", "it was decided").await,
        }
    }

    /// Whether a Stop that was shown with the countdown can still be pressed: always for the Inbox (or a countdown not
    /// started by a chat), and for a chat while an offer of it that its buttons can still answer is open. Which channels
    /// carry a Stop is `ChannelKind::carries_stop`, decided for every kind there, so a delivery named for a channel that
    /// carries none (a desktop notification, #72) is never read as a chat whose Stop must be kept alive.
    ///
    /// A chat's Stop is live only while the connection that reads its press demonstrably works (`listening`): a press
    /// a paused connection cannot read is a press Hangar would not know about when the time comes.
    async fn has_live_stop(&self, row: &Countdown) -> bool {
        let chat =
            row.delivered_via.as_deref().and_then(|v| v.parse::<hangar_core::alerts::ChannelKind>().ok()).filter(|k| k.carries_stop());
        match chat {
            None => true,
            Some(kind) => self.chat_reads_presses(kind) && self.has_live_offer(&row.draft_id).await,
        }
    }

    /// Whether the connection of `kind` is `listening` and has worked recently: within three of its poll intervals (never
    /// less than 30 s), on the engine's monotonic clock (a wall clock stepped back keeps nothing live). A connection that died silently (a route that goes nowhere, a half-open
    /// socket) still reads `listening` until its own timeout, and a Stop pressed on it is not read.
    pub(crate) fn chat_reads_presses(&self, kind: hangar_core::alerts::ChannelKind) -> bool {
        let fresh = std::time::Duration::from_secs(self.inner.chat.poll_secs.saturating_mul(3).max(30));
        self.chat_status(kind)
            .is_some_and(|s| s.state == "listening" && s.last_ok_mono.is_some_and(|ok| self.inner.clock.mono().since(ok) <= fresh))
    }

    async fn countdown_end_firing(&self, draft_id: &str, state: &str, why: &str) {
        if let Ok(true) = self.inner.store.end_countdown_firing(draft_id, state, Some(why), self.now()).await {
            self.audit("hangar", "countdown.ended", format!("draft:{draft_id}"), json!({ "state": state, "why": why })).await;
            self.inner.bus.publish("draft", Some(draft_id));
        }
    }

    async fn countdown_running(&self, row: Countdown, d: Draft, known: &Known, now: DateTime<Utc>, stalled: bool) -> bool {
        let store = &self.inner.store;
        let id = row.draft_id.clone();
        let (Some(due), Some(checked), Some(started_seen)) = (row.due_at, row.checked_at, row.seen.clone()) else {
            self.countdown_end(&id, "ended", "its record could not be read").await;
            return false;
        };
        // Hangar was not looking: a stop, a laptop asleep. What passed does not count. A time that passed meanwhile
        // waits for the owner; it is never sent unseen (#75).
        let gap = now - checked;
        if gap > self.stall() || stalled {
            if due <= now {
                self.countdown_end(&id, "ended", "Hangar was not running when the time came: it waits for you").await;
                return false;
            }
            let left = (due - checked).num_seconds().max(1);
            if matches!(store.pause_countdown(&id, left, "stopped").await, Ok(true)) {
                let again = store.resume_countdown(&id, now, now + Duration::seconds(left)).await;
                if !matches!(again, Ok(true)) {
                    return false;
                }
                self.audit(
                    "hangar",
                    "countdown.resumed",
                    format!("draft:{id}"),
                    json!({ "left_secs": left, "gap_secs": gap.num_seconds() }),
                )
                .await;
                // The page counts to the new time.
                self.inner.bus.publish("draft", Some(&id));
            }
            return false;
        }
        match self.countdown_can(&d, known).await {
            Can::Yes(_) => {}
            Can::No(why) | Can::Later(why) => {
                self.countdown_end(&id, "ended", &why).await;
                return false;
            }
        }
        if self.draft_seen(&d).await != *started_seen {
            self.countdown_end(&id, "ended", "it changed since the countdown started: look at it again").await;
            return false;
        }
        // Started by a chat's offer: it counts only while that offer's Stop can still be pressed.
        if !self.has_live_stop(&row).await {
            let left = (due - checked).num_seconds().max(1);
            if matches!(store.pause_countdown(&id, left, "stop_gone").await, Ok(true)) {
                self.audit("hangar", "countdown.paused", format!("draft:{id}"), json!({ "why": "stop_gone", "left_secs": left })).await;
                self.inner.bus.publish("draft", Some(&id));
            }
            return false;
        }
        if let Some(u) = self.countdown_unwatched(now).await {
            // What was seen counting up to the last pass is kept; this pass's time is not.
            let left = (due - checked).num_seconds().max(1);
            if matches!(store.pause_countdown(&id, left, u.why).await, Ok(true)) {
                self.audit(
                    "hangar",
                    "countdown.paused",
                    format!("draft:{id}"),
                    json!({ "why": u.why, "left_secs": left, "until": u.until }),
                )
                .await;
                self.inner.bus.publish("draft", Some(&id));
            }
            return false;
        }
        if due > now {
            let _ = store.touch_countdown(&id, now).await;
            return false;
        }
        self.countdown_fire(row, d, started_seen, known).await
    }

    /// The time is up and the owner could see it: send through the one approval path.
    async fn countdown_fire(&self, row: Countdown, d: Draft, seen: String, known: &Known) -> bool {
        let id = row.draft_id.clone();
        let now = self.now();
        if !matches!(self.inner.store.claim_countdown_fire(&id, now).await, Ok(true)) {
            return false;
        }
        // Everything is read again at the moment of sending, after the claim: the same checks the pass just made, on
        // fresh reads, so nothing that changed in between goes out.
        if let Can::No(why) | Can::Later(why) = self.countdown_can(&d, known).await {
            self.countdown_end_firing(&id, "ended", &why).await;
            return false;
        }
        match self.decide_draft_in(&id, DraftEdit::default(), Deliver::Send, Origin::countdown(seen), None).await {
            // The send itself failed (the draft says so): it is not a send, so it is neither audited nor counted as one.
            Ok(sent) if sent.status == DraftStatus::Failed => {
                self.countdown_end_firing(&id, "ended", "its send failed").await;
                false
            }
            Ok(sent) => {
                self.countdown_end_firing(&id, "sent", "nobody stopped it").await;
                self.audit(
                    "hangar",
                    "countdown.sent",
                    format!("draft:{id}"),
                    json!({ "action": sent.action, "status": sent.status, "told_via": row.delivered_via }),
                )
                .await;
                self.friction(FrictionKind::CountdownSent, |e| {
                    e.entity = hangar_core::friction::Tag::new(&id).ok();
                    e.automation = hangar_core::friction::Tag::new(&sent.automation_id).ok();
                    e.action = hangar_core::friction::Tag::new(&sent.action).ok();
                });
                true
            }
            // The owner decided it first: that decision stands, this send never happened.
            Err(EngineError::Conflict(m)) if m.starts_with("the draft is already") => {
                // Whoever decided it, the draft says what it is now; the row says the same.
                match self.inner.store.get_draft(&id).await.map(|d| d.status) {
                    Ok(DraftStatus::Approved | DraftStatus::Sending | DraftStatus::Sent | DraftStatus::Drafted) => {
                        self.countdown_end_firing(&id, "approved", "you decided it first").await
                    }
                    Ok(DraftStatus::Failed) => self.countdown_end_firing(&id, "ended", "its send failed").await,
                    _ => self.countdown_end_firing(&id, "ended", "it was decided").await,
                }
                false
            }
            Err(e) => {
                self.countdown_end_firing(&id, "ended", &format!("it could not be sent this way: {e}")).await;
                false
            }
        }
    }

    /// Stop a countdown: the draft is an ordinary waiting draft from now on. Refused (and nothing changed) when the
    /// draft is no longer waiting or its send has begun.
    pub async fn stop_countdown(&self, draft_id: &str) -> Result<Draft> {
        let store = &self.inner.store;
        let d = store.get_draft(draft_id).await?;
        let Some(row) = store.countdown(draft_id).await? else {
            return Err(EngineError::Conflict("this draft has no countdown".into()));
        };
        // A countdown that has been shown (a chat offer posted, a quiet window holding it) can be stopped before it starts;
        // one nobody has shown has nothing to stop.
        if row.state == "awaiting" && row.delivered_at.is_none() {
            return Err(EngineError::Conflict(
                "it has not started counting, so there is nothing to stop: the draft waits for you already".into(),
            ));
        }
        if !store.end_countdown_waiting(draft_id, "stopped", Some("you stopped it"), self.now()).await? {
            return Err(EngineError::Conflict(match row.state.as_str() {
                "firing" => "too late to stop it: it is being sent now".to_string(),
                "sent" | "undone" | "undone_off" => "too late to stop it: it was sent".to_string(),
                "stopped" => "this countdown is already stopped".to_string(),
                _ => format!("there is no countdown to stop: the draft is {}", d.status),
            }));
        }
        self.audit("me", "countdown.stopped", format!("draft:{draft_id}"), json!({ "action": d.action })).await;
        let counted = row.started_at.map(|at| self.now() - at);
        self.friction(FrictionKind::CountdownStopped, |e| {
            e.entity = hangar_core::friction::Tag::new(draft_id).ok();
            e.automation = hangar_core::friction::Tag::new(&d.automation_id).ok();
            e.action = hangar_core::friction::Tag::new(&d.action).ok();
            e.duration_ms = counted.map(|c| u64::try_from(c.num_milliseconds()).unwrap_or(0));
        });
        self.countdown_stopped_in_chats(&d).await;
        self.inner.bus.publish("draft", Some(draft_id));
        // An ordinary waiting draft is offered in a chat that can decide it, as any is: a fresh message, with no Stop.
        self.offer_fresh(draft_id).await;
        Ok(d)
    }

    /// The chat messages that offered the draft with a Stop say it was stopped and that it waits for the owner.
    async fn countdown_stopped_in_chats(&self, d: &Draft) {
        let open = self.inner.store.close_offers(&d.id, hangar_core::remote::Via::Inbox).await.unwrap_or_default();
        let _ = self.inner.store.clear_decided(&d.id).await;
        self.spawn_edits(&d.id, open, "Hangar: you stopped the countdown. The draft waits for you in the Inbox.".into());
    }

    /// What the pages show of a draft's countdown, when it has one.
    pub async fn countdown_view(&self, d: &Draft) -> Option<CountdownView> {
        let row = self.inner.store.countdown(&d.id).await.ok().flatten()?;
        Some(self.view_of_countdown(&row).await)
    }

    pub(crate) async fn view_of_countdown(&self, row: &Countdown) -> CountdownView {
        let now = self.now();
        let (sends_at, left_secs) = match (row.state.as_str(), row.due_at, row.remaining_secs) {
            ("running" | "firing", Some(due), _) => (Some(due), Some((due - now).num_seconds().max(0))),
            ("paused", _, left) => (None, left),
            _ => (None, None),
        };
        let mut paused_until = None;
        if row.state == "paused" {
            paused_until = self.countdown_unwatched(now).await.and_then(|u| u.until);
        }
        let connection_down = row.state == "paused"
            && row.paused_for.as_deref() == Some("stop_gone")
            && row
                .delivered_via
                .as_deref()
                .and_then(|v| v.parse::<hangar_core::alerts::ChannelKind>().ok())
                .filter(|k| k.carries_stop())
                .is_some_and(|k| !self.chat_reads_presses(k));
        CountdownView {
            state: row.state.clone(),
            stoppable: matches!(row.state.as_str(), "running" | "paused") || (row.state == "awaiting" && row.delivered_at.is_some()),
            resume_left_secs: (row.state == "paused").then(|| resume_left(row)),
            delay_secs: row.delay_secs,
            delay: hangar_core::limits::duration_words(row.delay_secs),
            sends_at,
            left_secs,
            paused_for: row.paused_for.clone(),
            paused_until,
            connection_down,
            delivered_via: row.delivered_via.clone(),
            delivered_at: row.delivered_at,
            why: row.why.clone(),
            ended_at: row.ended_at,
        }
    }

    /// Every countdown that is live now, with its draft: for Today's Now card.
    pub async fn live_countdown_views(&self) -> Vec<(Draft, CountdownView)> {
        let mut out = Vec::new();
        for row in self.inner.store.live_countdowns().await.unwrap_or_default() {
            if let Ok(d) = self.inner.store.get_draft(&row.draft_id).await {
                if d.status == DraftStatus::Pending {
                    out.push((d, self.view_of_countdown(&row).await));
                }
            }
        }
        out
    }
}

/// What a paused countdown has left when it counts again: what it kept, but never less than a moment to see what waits
/// (or its whole delay when that is shorter).
pub(crate) fn resume_left(row: &Countdown) -> i64 {
    row.remaining_secs.unwrap_or(0).max(MIN_AFTER_PAUSE_SECS.min(i64::try_from(row.delay_secs).unwrap_or(0)))
}

/// What the owner changes in an entry they have on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendAfterChange {
    /// A new delay, in seconds.
    Delay(u64),
    /// Take the entry out: the action's drafts wait for the owner again.
    Off,
}

/// A change to an entry, previewed: the exact lines, and the file's hash a write needs back.
#[derive(Debug, Clone, Serialize)]
pub struct SendAfterPreview {
    pub file: String,
    pub diff: String,
    pub hash: String,
    /// The audit row of a change that was written: what Undo names (#85). `None` for a preview.
    pub audit: Option<String>,
}

/// `text` with `action`'s entry changed, or why it cannot be.
fn changed_entry(text: &str, action: &str, change: SendAfterChange, rel: &str) -> Result<String> {
    let bad = |e: String| EngineError::Invalid(format!("{rel}: {e}"));
    let entry = core::entry_in(text, action)
        .ok_or_else(|| EngineError::Conflict(format!("{rel}: `{action}` has no send_after entry now, so nothing was changed")))?;
    match change {
        SendAfterChange::Off => core::remove_entry(text, action).map_err(|e| bad(format!("{e}; remove the entry in the file by hand"))),
        SendAfterChange::Delay(secs) => {
            let entry_old = entry.clone();
            let spec = SendAfterSpec { delay_secs: secs, ..entry };
            if let Some(p) = spec.validate().into_iter().next() {
                return Err(bad(p));
            }
            // Only the `delay:` line changes: the entry keeps its place, its comments and every other key.
            let out = core::set_delay(text, action, secs).map_err(|e| bad(format!("{e}; change `delay:` in the file by hand")))?;
            // Whatever the edit did, the entry as it now reads must be the old one with the new delay and nothing else
            // different; otherwise it is refused (here, so the preview refuses too), and the owner edits the file.
            let want = SendAfterSpec { delay_secs: secs, ..entry_old };
            if core::entry_in(&out, action).as_ref() != Some(&want) {
                return Err(bad(
                    "the delay could not be changed in place without changing something else; change `delay:` in the file by hand".into(),
                ));
            }
            Ok(out)
        }
    }
}

impl Engine {
    /// Change or turn off one action's delayed send, by hand-written entries as well as accepted offers: the exact
    /// change is previewed (`dry_run`), and written only with the file's hash as previewed (the file is what the owner
    /// saw), atomically, reloaded and undone if it would not load. Turning it off also marks an accepted offer undone.
    pub async fn edit_send_after(
        &self,
        automation_id: &str,
        action: &str,
        change: SendAfterChange,
        hash: Option<&str>,
        dry_run: bool,
    ) -> Result<SendAfterPreview> {
        let path = self.automation_file_of(automation_id)?;
        let rel = self.layout().relative(&path);
        let original = crate::definitions::read_lf(&path, &rel)?;
        let edited = changed_entry(&original, action, change, &rel)?;
        let preview = SendAfterPreview {
            file: rel.clone(),
            diff: hangar_core::tag_edit::line_diff(&original, &edited),
            hash: crate::tune::sha(&original),
            audit: None,
        };
        if dry_run {
            return Ok(preview);
        }
        let act = action.to_string();
        let want = hash.map(str::to_string);
        let what =
            if change == SendAfterChange::Off { "turning send unless you stop it off" } else { "the delay of send unless you stop it" };
        // The hash is checked on the text the edit is made on, under the edit lock: a file changed since it was previewed
        // (by another edit or by hand) is refused, never overwritten.
        let stale = || EngineError::Conflict(format!("{rel} changed since this was shown: look at the change again"));
        self.edit_definition(
            &path,
            |t| {
                if want.as_deref() != Some(crate::tune::sha(t).as_str()) {
                    return Err(stale());
                }
                changed_entry(t, &act, change, &rel)
            },
            what,
        )
        .await?;
        // What Undo needs to put it back: the entry as it was (the whole entry for a turn-off, the delay for a change).
        let was = core::entry_in(&original, action);
        let applied =
            if change == SendAfterChange::Off { self.applied_send_after(automation_id, action).await.ok().flatten() } else { None };
        let entry = AuditEntry::new(
            "me",
            "send_after.changed",
            format!("automation:{automation_id}"),
            json!({ "automation": automation_id, "action": action, "file": rel, "off": change == SendAfterChange::Off,
                "delay_secs": if let SendAfterChange::Delay(s) = change { Some(s) } else { None },
                "was": was.as_ref().map(core::SendAfterSpec::to_json), "suggestion": applied.as_ref().map(|s| s.id.clone()) }),
        );
        // No row, no Undo: an answer that names a row that was never written would offer an Undo that cannot work.
        let audit_id = entry.id.clone();
        let audit_id = match self.inner.store.audit(entry).await {
            Ok(()) => Some(audit_id),
            Err(e) => {
                tracing::warn!("could not write the audit log: {e}");
                None
            }
        };
        if change == SendAfterChange::Off {
            if let Ok(Some(s)) = self.applied_send_after(automation_id, action).await {
                if self
                    .inner
                    .store
                    .transition_suggestion(&s.id, SuggestionStatus::Applied, SuggestionStatus::Undone, Some("Turned off by you.".into()))
                    .await
                    .unwrap_or(false)
                {
                    self.inner.bus.publish("suggestion", Some(&s.id));
                }
            }
        }
        self.inner.bus.publish("automation", Some(automation_id));
        Ok(SendAfterPreview { audit: audit_id, ..preview })
    }

    /// Put back what [`Engine::edit_send_after`] changed (#85): the old delay, or the entry that was turned off. It is
    /// the owner's own earlier state, so it widens nothing they had not allowed; and it is refused unless the entry is
    /// still exactly as that change left it (a later change or a hand edit makes it a conflict), and only once.
    pub async fn undo_send_after(&self, automation_id: &str, audit_id: &str) -> Result<SendAfterPreview> {
        let subject = format!("automation:{automation_id}");
        let rows = self
            .inner
            .store
            .list_audit(hangar_store::AuditFilter {
                subject: Some(subject.clone()),
                action_prefix: Some("send_after.".into()),
                ..Default::default()
            })
            .await?;
        let Some(at) = rows.iter().position(|e| e.id == audit_id && e.action == "send_after.changed") else {
            return Err(EngineError::NotFound(format!("change {audit_id}")));
        };
        let e = &rows[at];
        let text = |k: &str| e.detail.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let action = text("action").ok_or_else(|| EngineError::Invalid("that change names no action".into()))?;
        if rows.iter().any(|r| r.action == "send_after.undone" && r.detail.get("undid").and_then(|v| v.as_str()) == Some(audit_id)) {
            return Err(EngineError::Conflict("this change was already undone".into()));
        }
        // Newest first: anything before it in the list is later, for this action. A later change that was itself undone
        // is gone (and so are the undo rows): only a later change still standing blocks this one, and the file is
        // checked against what this change left either way.
        let undone: Vec<&str> = rows
            .iter()
            .filter(|r| r.action == "send_after.undone")
            .filter_map(|r| r.detail.get("undid").and_then(|v| v.as_str()))
            .collect();
        let standing = |r: &&hangar_core::model::AuditEntry| {
            r.action == "send_after.changed"
                && r.detail.get("action").and_then(|v| v.as_str()) == Some(action.as_str())
                && !undone.contains(&r.id.as_str())
        };
        if rows[..at].iter().any(|r| standing(&r)) {
            return Err(EngineError::Conflict(format!(
                "{action}'s send unless you stop it was changed again since, so this cannot be undone"
            )));
        }
        let was = text("was").and_then(|j| SendAfterSpec::from_json(&j)).ok_or_else(|| {
            EngineError::Invalid("that change did not record what it replaced, so Hangar will not guess what to put back".into())
        })?;
        let off = e.detail.get("off").and_then(serde_json::Value::as_bool) == Some(true);
        let new_delay = e.detail.get("delay_secs").and_then(serde_json::Value::as_u64);
        let path = self.automation_file_of(automation_id)?;
        let rel = self.layout().relative(&path);
        let (act, old) = (action.clone(), was.clone());
        let stale = || EngineError::Conflict(format!("{rel} no longer has {action}'s entry as that change left it, so nothing was undone"));
        let original = crate::definitions::read_lf(&path, &rel)?;
        let preview = SendAfterPreview { file: rel.clone(), diff: String::new(), hash: crate::tune::sha(&original), audit: None };
        self.edit_definition(
            &path,
            |t| {
                let now = core::entry_in(t, &act);
                let out = match (off, new_delay) {
                    // It was turned off: the entry must still be absent; it comes back as it was.
                    (true, _) if now.is_none() => core::add_entry(t, &act, &old).map_err(EngineError::Invalid)?,
                    // Its delay was changed: the entry must still have that delay and nothing else different.
                    (false, Some(d)) if now.as_ref().is_some_and(|n| n.delay_secs == d) => {
                        core::set_delay(t, &act, old.delay_secs).map_err(EngineError::Invalid)?
                    }
                    _ => return Err(stale()),
                };
                if core::entry_in(&out, &act).as_ref() != Some(&old) {
                    return Err(EngineError::Invalid("it could not be put back exactly as it was; change the file by hand".into()));
                }
                Ok(out)
            },
            "undoing a change of send unless you stop it",
        )
        .await?;
        let entry = AuditEntry::new(
            "me",
            "send_after.undone",
            subject,
            json!({ "automation": automation_id, "action": action, "file": rel, "undid": audit_id, "off": off, "delay_secs": was.delay_secs }),
        );
        let audit_id = entry.id.clone();
        let audit_id = match self.inner.store.audit(entry).await {
            Ok(()) => Some(audit_id),
            Err(e) => {
                tracing::warn!("could not write the audit log: {e}");
                None
            }
        };
        if off {
            if let Some(sid) = text("suggestion") {
                if self
                    .inner
                    .store
                    .transition_suggestion(&sid, SuggestionStatus::Undone, SuggestionStatus::Applied, None)
                    .await
                    .unwrap_or(false)
                {
                    self.inner.bus.publish("suggestion", Some(&sid));
                }
            }
        }
        self.inner.bus.publish("automation", Some(automation_id));
        Ok(SendAfterPreview { audit: audit_id, ..preview })
    }

    /// An Undo of a draft a countdown sent: the draft is the owner's again, never counts down again, and the step is
    /// switched back to approval in the file, as the first undo of an autopilot's send is (#44). When the file cannot be
    /// written the undo stays on record (`undone`) and no new countdown starts until it is switched back.
    pub(crate) async fn send_after_doubt(&self, d: &Draft) {
        if !matches!(self.inner.store.countdown_undone(&d.id).await, Ok(true)) {
            return;
        }
        self.revert_send_after(&d.automation_id, &d.action, &d.id, "you undid a send it made", true).await;
    }

    /// Take `send_after:`'s entry for `action` out of the automation's file. `first`: this is the undo itself, which
    /// tells the owner if the file could not be written; a retry from the scheduler stays quiet.
    pub(crate) async fn revert_send_after(&self, automation_id: &str, action: &str, draft_id: &str, why: &str, first: bool) {
        let path = match self.automation_file_of(automation_id) {
            Ok(p) => p,
            Err(e) => return self.revert_send_after_failed(automation_id, action, why, &e.to_string(), first),
        };
        let rel = self.layout().relative(&path);
        let act = action.to_string();
        let written = self
            .edit_definition(
                &path,
                |t| match core::entry_in(t, &act) {
                    None => Ok(t.to_string()),
                    Some(_) => core::remove_entry(t, &act).map_err(|e| EngineError::Invalid(format!("{rel}: {e}"))),
                },
                "switching send unless you stop it back",
            )
            .await;
        if let Err(e) = written {
            return self.revert_send_after_failed(automation_id, action, why, &e.to_string(), first);
        }
        let _ = self.inner.store.countdown_switched_off(draft_id).await;
        let note = format!("{}{why}.", core::REVERTED);
        let mut subject = format!("automation:{automation_id}");
        if let Ok(Some(s)) = self.applied_send_after(automation_id, action).await {
            if self
                .inner
                .store
                .transition_suggestion(&s.id, SuggestionStatus::Applied, SuggestionStatus::Undone, Some(note.clone()))
                .await
                .unwrap_or(false)
            {
                subject = format!("suggestion:{}", s.id);
                self.inner.bus.publish("suggestion", Some(&s.id));
            }
        }
        self.audit(
            "hangar",
            "send_after.reverted",
            subject,
            json!({ "automation": automation_id, "action": action, "draft": draft_id, "why": why }),
        )
        .await;
        self.alert(
            Alert::new(AlertKind::Learning, Rules::low()).of(automation_id).at(format!("automations/{automation_id}")),
            &format!("Send unless you stop it switched back to approval: {action}"),
            &format!("{why}. {action} drafts from {} wait for you again.", self.automation_name(automation_id)),
        );
        self.inner.bus.publish("automation", Some(automation_id));
        self.inner.bus.publish("draft", Some(draft_id));
    }

    fn revert_send_after_failed(&self, automation_id: &str, action: &str, why: &str, error: &str, first: bool) {
        tracing::error!("could not switch {automation_id}'s send unless you stop it for {action} back: {error}");
        if first {
            self.alert(
                Alert::new(AlertKind::System, Rules::critical()).of(automation_id).at(format!("automations/{automation_id}")),
                "Send unless you stop it could not be switched back",
                &format!("{why}. No new countdown starts meanwhile, but Hangar could not change the automation's file: {error}. Remove the `send_after:` entry for `{action}` there by hand."),
            );
        }
    }

    /// Try again every switch-back that could not be written (from the scheduler's pass).
    pub(crate) async fn retry_send_after_reverts(&self) {
        for row in self.inner.store.countdowns_in("undone").await.unwrap_or_default() {
            self.revert_send_after(&row.automation_id, &row.action, &row.draft_id, "you undid a send it made", false).await;
        }
    }

    /// Everything the scheduler does for countdowns in one tick: the pass, then the retries.
    pub async fn countdown_tick(&self) {
        self.retry_send_after_reverts().await;
        self.pass_countdowns().await;
    }
}

impl<S: crate::Scope> Engine<S> {
    /// The notes for the Inbox: a send-unless-you-stop-it Hangar switched back recently, until it is on again or the
    /// days are up.
    pub(crate) async fn send_after_notes(&self) -> Vec<hangar_core::needs::Need> {
        use hangar_core::needs::{Need, NeedKind, one_line};
        let filter =
            hangar_store::AuditFilter { action_prefix: Some("send_after.reverted".into()), limit: Some(100), ..Default::default() };
        let Ok(entries) = self.inner.store.list_audit(filter).await else { return vec![] };
        let since = self.now() - Duration::days(crate::autopilot::NOTE_DAYS);
        let reg = self.registry();
        let mut seen = std::collections::HashSet::new();
        let mut notes = Vec::new();
        for e in entries.into_iter().filter(|e| e.at > since && e.action == "send_after.reverted") {
            let text = |k: &str| e.detail.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let (automation, action) = (text("automation"), text("action"));
            let Some(a) = reg.automations.get(&automation) else { continue };
            if a.spec.send_after.contains_key(&action) || !seen.insert((automation.clone(), action.clone())) {
                continue;
            }
            let name = reg.actions.get(&action).map_or_else(|| action.clone(), |x| x.name.clone());
            notes.push(Need {
                kind: NeedKind::Autopilot,
                key: format!("send_after:{}", e.id),
                critical: false,
                automation: Some(automation.clone()),
                subject: Some(text("draft")),
                title: format!("Send unless you stop it for {name} in {} went back to approval", a.spec.name),
                detail: format!(
                    "{}. It is offered again after {} more drafts you approve unchanged.",
                    one_line(&text("why"), 160),
                    core::DEFAULT_AFTER
                ),
                href: format!("#/inbox/{}", text("draft")),
                since: Some(e.at),
                question: Some(hangar_core::question::ask(
                    &hangar_core::question::Facts::SendAfter { automation: automation.clone() },
                    hangar_core::question::Ctx::default(),
                )),
            });
        }
        notes
    }
}

// ---- the offer -------------------------------------------------------------------

/// The action a send-after suggestion is about.
pub fn action_of(s: &Suggestion) -> Option<&str> {
    s.facet.strip_prefix(core::FACET)
}

/// The delays an offer lets the owner pick before accepting.
pub const OFFER_DELAYS: [u64; 3] = [600, 1800, 3600];

/// The step's contract in words (a suggestion's `to`).
pub fn words(value: &str) -> String {
    match SendAfterSpec::from_json(value) {
        Some(s) => format!("send {} after you are told unless you stop it, {}", s.delay_words(), s.contract.describe().join("; ")),
        None => value.to_string(),
    }
}

/// `permissions:`, `autopilot:` and `send_after:` of an automation file with the delayed send switched on (`to` is its
/// JSON) or, in the other direction, off (`from` is the entry written). Refused unless the file is as the suggestion saw it.
pub(crate) fn rewrite(action: &str, text: &str, from: &str, to: &str, rel: &str) -> Result<String> {
    let bad = |e: String| EngineError::Invalid(format!("{rel}: {e}"));
    let conflict = |m: String| EngineError::Conflict(format!("{rel}: {m}, so nothing was changed"));
    let policy = hangar_core::autopilot::policy_in(text, action).ok_or_else(|| bad("the file does not load".into()))?;
    let entry = core::entry_in(text, action);
    if let Some(spec) = SendAfterSpec::from_json(to) {
        if policy != Policy::Approve || entry.is_some() {
            return Err(conflict(format!("`{action}` is {policy} now{}", if entry.is_some() { " and has a delayed send" } else { "" })));
        }
        return core::add_entry(text, action, &spec).map_err(bad);
    }
    let want = SendAfterSpec::from_json(from);
    if entry.is_none() || (want.is_some() && entry != want) {
        return Err(conflict(format!("`{action}`'s delayed send is not as it was written")));
    }
    core::remove_entry(text, action).map_err(bad)
}

/// What the file holds for a suggestion: the entry written, or `approve`.
pub(crate) fn value_in(action: &str, text: &str) -> Option<String> {
    match core::entry_in(text, action) {
        Some(e) => Some(e.to_json()),
        None => hangar_core::autopilot::policy_in(text, action).map(|p| p.as_str().to_string()),
    }
}

/// What a send-after suggestion shows besides the change.
#[derive(Debug, Clone, Serialize)]
pub struct SendAfterView {
    pub action: String,
    pub action_name: String,
    pub count: usize,
    pub days: u32,
    pub first: Option<DateTime<Utc>>,
    pub last: Option<DateTime<Utc>>,
    pub record: Vec<crate::autopilot::RecordLine>,
    /// The contract in words, one rule each, and the delay.
    pub rules: Vec<String>,
    pub delay_secs: u64,
    pub delay: String,
    /// Since it was applied: sent because nobody stopped them, and stopped.
    pub since: Option<(usize, usize)>,
    pub reverted: Option<String>,
}

/// A delayed send that is on, for the note on its action's page.
#[derive(Debug, Clone, Serialize)]
pub struct OnNote {
    pub automation: String,
    pub action: String,
    pub since: Option<DateTime<Utc>>,
    pub delay_secs: u64,
    pub delay: String,
    pub rules: Vec<String>,
    pub suggestion_id: Option<String>,
    /// Over the last 30 days: sent because nobody stopped them, and stopped.
    pub sent: usize,
    pub stopped: usize,
}

impl<S: crate::Scope> Engine<S> {
    /// Pick the delay of a pending offer (10 minutes, 30 minutes or an hour) before accepting it: what Change then
    /// previews and writes is what was picked.
    pub async fn set_offer_delay(&self, suggestion_id: &str, delay_secs: u64) -> Result<Suggestion> {
        let s = self.inner.store.get_suggestion(suggestion_id).await?;
        let Some(spec) = action_of(&s).and(SendAfterSpec::from_json(&s.to)) else {
            return Err(EngineError::Invalid("this is not an offer of send unless you stop it".into()));
        };
        if !OFFER_DELAYS.contains(&delay_secs) {
            return Err(EngineError::Invalid("pick 10 minutes, 30 minutes or 1 hour".into()));
        }
        let to = SendAfterSpec { delay_secs, ..spec }.to_json();
        if !self.inner.store.set_suggestion_to(suggestion_id, &to).await? {
            return Err(EngineError::Conflict(format!(
                "this suggestion is {} now",
                self.inner.store.get_suggestion(suggestion_id).await?.status
            )));
        }
        self.inner.bus.publish("suggestion", Some(suggestion_id));
        Ok(self.inner.store.get_suggestion(suggestion_id).await?)
    }

    /// The accepted send-after suggestion of an action.
    pub(crate) async fn applied_send_after(&self, automation_id: &str, action: &str) -> Result<Option<Suggestion>> {
        let facet = format!("{}{action}", core::FACET);
        Ok(self.inner.store.suggestions(Some(automation_id), &[SuggestionStatus::Applied]).await?.into_iter().find(|s| s.facet == facet))
    }

    /// Why an action may never be offered a delayed send, from the definitions alone.
    fn send_after_barred(&self, reg: &hangar_core::registry::Registry, automation_id: &str, action: &str) -> Option<String> {
        use hangar_core::spec::action::ActionKind;
        let a = reg.actions.get(action)?;
        let connector = match &a.kind {
            ActionKind::Agent { connector, .. } => reg.connectors.get(connector),
            _ => None,
        };
        if let Some(why) = core::action_barred(a, connector) {
            return Some(why);
        }
        let auto = reg.automations.get(automation_id)?;
        if auto.spec.permissions.policy_for(action) != Policy::Approve
            || auto.spec.send_after.contains_key(action)
            || auto.spec.autopilot.contains_key(action)
        {
            return Some("its policy is not approve, or it has a delayed send or an autopilot already".into());
        }
        if self.skipped(automation_id, &format!("{}{action}", core::FACET)) {
            return Some(crate::analyse::SKIPPED.into());
        }
        None
    }

    async fn send_after_offer(
        &self,
        automation_id: &str,
        action: &str,
        now: Option<crate::autopilot::PrintNow>,
    ) -> Result<std::result::Result<core::Offer, String>> {
        use crate::autopilot::PrintNow;
        let reg = self.registry();
        if !reg.actions.contains_key(action) || !reg.automations.contains_key(automation_id) {
            return Ok(Err("it is not defined".into()));
        }
        if let Some(why) = self.send_after_barred(&reg, automation_id, action) {
            return Ok(Err(why));
        }
        if self.inner.store.trigger_state(automation_id).await?.tripped_by.is_some() {
            return Ok(Err("it is held after a possible prompt injection".into()));
        }
        let now = match now {
            Some(n) => n,
            None => self.autopilot_print_now(automation_id).await?,
        };
        let print = match now {
            PrintNow::Print(p) => p,
            PrintNow::Unsettled { why, .. } => return Ok(Err(why)),
        };
        let streak = hangar_core::autopilot::streak(self.autopilot_steps(automation_id, action).await?, &print);
        Ok(core::offer(&streak, core::DEFAULT_AFTER))
    }

    /// Offer a delayed send for one action, when the owner's decisions earn it (once: never while one is open, never
    /// again for one the owner kept as is or undid).
    pub(crate) async fn suggest_send_after_at(
        &self,
        automation_id: &str,
        action: &str,
        now: Option<crate::autopilot::PrintNow>,
    ) -> Result<Option<Suggestion>> {
        let Ok(offer) = self.send_after_offer(automation_id, action, now).await? else { return Ok(None) };
        let facet = format!("{}{action}", core::FACET);
        let to = offer.spec.to_json();
        let past = self.inner.store.suggestions(Some(automation_id), &[]).await?;
        let refused = |s: &Suggestion| {
            s.facet == facet
                && s.to == to
                && (s.status == SuggestionStatus::Dismissed
                    || (s.status == SuggestionStatus::Undone && !s.reason.as_deref().is_some_and(|r| r.starts_with(core::REVERTED))))
        };
        if past.iter().any(|s| s.facet == facet && matches!(s.status, SuggestionStatus::Pending | SuggestionStatus::Applying) || refused(s))
        {
            return Ok(None);
        }
        let path = self.automation_file_of(automation_id)?;
        let rel = self.layout().relative(&path);
        let text = crate::definitions::read_lf(&path, &rel)?;
        if rewrite(action, &text, "approve", &to, &rel).is_err() {
            return Ok(None);
        }
        let s = Suggestion {
            id: new_id(),
            automation_id: automation_id.to_string(),
            facet: facet.clone(),
            from: "approve".into(),
            to: to.clone(),
            runs: u32::try_from(offer.count).unwrap_or(u32::MAX),
            evidence: offer.drafts.clone(),
            days: u32::try_from(offer.days).unwrap_or(u32::MAX),
            cost_usd: None,
            status: SuggestionStatus::Pending,
            reason: None,
            created_at: self.now(),
            decided_at: None,
        };
        if !self.inner.store.add_suggestion(s.clone()).await? {
            return Ok(None);
        }
        self.audit(
            "hangar",
            "suggestion.made",
            format!("suggestion:{}", s.id),
            json!({ "automation": automation_id, "facet": facet, "approved": offer.count, "days": offer.days, "to": to }),
        )
        .await;
        self.friction_suggestion(FrictionKind::SuggestionOffered, &facet);
        let name = self.registry().actions.get(action).map_or_else(|| action.to_string(), |a| a.name.clone());
        self.alert(
            Alert::new(AlertKind::Learning, Rules::learning_suggestion(&s.id)).of(automation_id).at(format!("inbox/{}", s.id)),
            &format!("Send {name} drafts from {} unless you stop them?", self.automation_name(automation_id)),
            &format!("You approved the last {} unchanged, over {} days.", offer.count, offer.days),
        );
        self.inner.bus.publish("suggestion", Some(&s.id));
        Ok(Some(s))
    }

    /// Why a pending send-after suggestion no longer holds, if it does not: the record must still be as long and made
    /// under the same print, and every draft of it must pass the contract the owner was shown.
    pub(crate) async fn send_after_no_longer(&self, s: &Suggestion) -> Option<String> {
        use crate::autopilot::PrintNow;
        let action = action_of(s)?;
        let reg = self.registry();
        if !reg.actions.contains_key(action) || !reg.automations.contains_key(&s.automation_id) {
            return Some("the automation or the action is gone".into());
        }
        if let Some(why) = self.send_after_barred(&reg, &s.automation_id, action) {
            return Some(why);
        }
        let Some(spec) = SendAfterSpec::from_json(&s.to) else { return Some("it cannot be read any more".into()) };
        match self.inner.store.trigger_state(&s.automation_id).await {
            Ok(t) if t.tripped_by.is_some() => return Some("it is held after a possible prompt injection".into()),
            Ok(_) => {}
            Err(e) => return Some(format!("it could not be checked again ({e})")),
        }
        let (print, steps) = match (self.autopilot_print_now(&s.automation_id).await, self.autopilot_steps(&s.automation_id, action).await)
        {
            (Ok(PrintNow::Print(p)), Ok(st)) => (p, st),
            (Ok(PrintNow::Unsettled { why, transient }), _) => return (!transient).then_some(why),
            _ => return Some("it could not be checked again".into()),
        };
        let streak = hangar_core::autopilot::streak(steps, &print);
        if streak.rows.len() < core::DEFAULT_AFTER {
            return Some(streak.ended_by.map_or_else(|| "the record is shorter now".into(), |w| format!("the record ended: {w}")));
        }
        let outside = streak.rows.iter().any(|r| {
            let t = DraftText {
                automation: &s.automation_id,
                target: r.target.as_deref(),
                subject: r.subject.as_deref(),
                body: &r.body,
                recipients: &r.recipients,
            };
            !spec.outside(&t, r.pinned).is_empty()
        });
        outside.then(|| "a draft you approved since is outside the proposed contract".into())
    }

    /// What a send-after suggestion shows: the record, the contract, the delay, and since it was applied.
    pub(crate) async fn send_after_view(&self, s: &Suggestion) -> Option<SendAfterView> {
        let action = action_of(s)?.to_string();
        let spec = SendAfterSpec::from_json(&s.to)?;
        let action_name = self.registry().actions.get(&action).map_or_else(|| action.clone(), |a| a.name.clone());
        let mut record = Vec::new();
        let (mut first, mut last) = (None, None);
        for (i, id) in s.evidence.iter().enumerate() {
            let Ok(d) = self.inner.store.get_draft(id).await else { continue };
            if i == 0 {
                last = Some(d.decided_at.unwrap_or(d.created_at));
            }
            first = Some(d.created_at);
            if record.len() < 5 {
                record.push(crate::autopilot::RecordLine {
                    draft_id: d.id.clone(),
                    subject: d.subject.clone().unwrap_or_else(|| d.body.lines().next().unwrap_or_default().chars().take(60).collect()),
                    at: d.decided_at.unwrap_or(d.created_at),
                });
            }
        }
        let since = match (s.status, s.decided_at) {
            (SuggestionStatus::Applied, Some(at)) => self.inner.store.countdown_counts(&s.automation_id, &action, at).await.ok(),
            _ => None,
        };
        let reverted = s.reason.clone().filter(|r| r.starts_with(core::REVERTED));
        Some(SendAfterView {
            action,
            action_name,
            count: s.runs as usize,
            days: s.days,
            first,
            last,
            record,
            rules: spec.describe(),
            delay_secs: spec.delay_secs,
            delay: spec.delay_words(),
            since,
            reverted,
        })
    }

    /// Every delayed send that is on: which action of which automation, since when, its delay and what may go this way.
    pub async fn send_afters(&self) -> Result<Vec<OnNote>> {
        let reg = self.registry();
        let applied = self.inner.store.suggestions(None, &[SuggestionStatus::Applied]).await?;
        let month = self.now() - Duration::days(30);
        let mut out = Vec::new();
        for (id, a) in &reg.automations {
            for (action, spec) in &a.spec.send_after {
                let facet = format!("{}{action}", core::FACET);
                let mine = applied.iter().filter(|s| s.automation_id == *id && s.facet == facet).max_by_key(|s| s.decided_at);
                let (sent, stopped) = self.inner.store.countdown_counts(id, action, month).await.unwrap_or((0, 0));
                out.push(OnNote {
                    automation: id.clone(),
                    action: action.clone(),
                    since: mine.and_then(|s| s.decided_at),
                    delay_secs: spec.delay_secs,
                    delay: spec.delay_words(),
                    rules: spec.describe(),
                    suggestion_id: mine.map(|s| s.id.clone()),
                    sent,
                    stopped,
                });
            }
        }
        Ok(out)
    }
}

impl Engine {
    /// Offer a delayed send wherever the record is long enough: every action that is still `approve` with no delayed
    /// send or autopilot. From the scheduler's suggestion pass.
    pub async fn check_send_afters(&self) -> usize {
        let reg = self.registry();
        // Every action an automation approves by hand: named in `permissions:` or covered by its default.
        let pairs: Vec<(String, String)> = reg
            .automations
            .iter()
            .flat_map(|(id, a)| {
                reg.actions
                    .keys()
                    .filter(|act| a.spec.permissions.policy_for(act) == Policy::Approve && !a.spec.send_after.contains_key(*act))
                    .map(|act| (id.clone(), act.clone()))
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut made = 0;
        let mut prints: std::collections::HashMap<String, Option<crate::autopilot::PrintNow>> = std::collections::HashMap::new();
        for (id, action) in pairs {
            if !prints.contains_key(&id) {
                prints.insert(id.clone(), self.autopilot_print_now(&id).await.ok());
            }
            match self.suggest_send_after_at(&id, &action, prints[&id].clone()).await {
                Ok(s) => made += usize::from(s.is_some()),
                Err(e) => tracing::warn!("could not judge {id}'s delayed send for {action}: {e}"),
            }
        }
        made
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "name: D\npermissions: { default: approve }\n";

    fn spec() -> SendAfterSpec {
        SendAfterSpec { delay_secs: 1800, contract: Default::default(), replies: false }
    }

    #[test]
    fn switching_on_and_off_is_refused_unless_the_file_is_as_the_suggestion_saw_it() {
        let on = rewrite("note", FILE, "approve", &spec().to_json(), "a.yaml").expect("on");
        assert_eq!(value_in("note", &on), Some(spec().to_json()));
        assert_eq!(value_in("note", FILE).as_deref(), Some("approve"));
        // Already on, or the action is auto: refused, nothing changed.
        assert!(
            matches!(rewrite("note", &on, "approve", &spec().to_json(), "a.yaml"), Err(EngineError::Conflict(m)) if m.contains("and has a delayed send"))
        );
        let auto = FILE.replace("default: approve", "default: approve, note: auto");
        assert!(
            matches!(rewrite("note", &auto, "approve", &spec().to_json(), "a.yaml"), Err(EngineError::Conflict(m)) if m.contains("is auto now"))
        );
        // Off: needs the entry, and the one the suggestion wrote.
        let off = rewrite("note", &on, &spec().to_json(), "approve", "a.yaml").expect("off");
        assert_eq!(off, FILE);
        assert!(
            matches!(rewrite("note", FILE, "", "approve", "a.yaml"), Err(EngineError::Conflict(m)) if m.contains("not as it was written"))
        );
        let other = SendAfterSpec { delay_secs: 600, ..spec() };
        assert!(matches!(rewrite("note", &on, &other.to_json(), "approve", "a.yaml"), Err(EngineError::Conflict(_))));
        assert!(matches!(rewrite("note", "name: [", "approve", &spec().to_json(), "a.yaml"), Err(EngineError::Invalid(_))));
        assert_eq!(words("nope"), "nope");
        assert!(words(&spec().to_json()).contains("30 min after you are told unless you stop it"));
    }
}
