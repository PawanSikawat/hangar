//! Snoozing Inbox rows (#50): "ask me after lunch". A snoozed row leaves the list until its time and
//! comes back with a note. It changes only what the list shows and what notifies: the row's own
//! state (a draft still pending, an automation still held) and every gate, decision and policy
//! are untouched, so a held automation stays blocked while its row is away.
//!
//! - **Computed when read.** Whether a row is hidden is `until > now` at the moment of the read
//!   (`Store::active_snoozes`); there is no timer to lose, so a Hangar stopped through the end of a
//!   snooze shows the row again at its next start.
//! - **Never past a deadline.** A held automation, a full disk and a draft with a deadline are snoozed
//!   for at most their own limit (`limit`), and the answer says so when it cut the request short.
//! - **Critical alerts still go.** A snooze silences routine alerts about its row; a critical alert
//!   about it is still sent unless the owner said, in that snooze, to silence those too.
//! - One mechanism for every kind of row (`draft`, `need`, `suggestion`), reached from the Inbox's
//!   row actions. Proposals keep their own snooze (a week) in their question.

use std::collections::HashSet;

use chrono::{DateTime, Datelike as _, Duration, Local, TimeZone, Utc};
use hangar_core::alerts::{Alert, Urgency};
use hangar_core::enums::DraftStatus;
use hangar_core::friction::Kind as FrictionKind;
use hangar_core::needs::Need;
use hangar_store::SnoozeRow;
use serde::Serialize;
use serde_json::json;

use crate::triggers::instant_of;
use crate::{Engine, EngineError, Result};

/// A held automation, or a full disk, is snoozed for at most this long at a time: its own deadline.
pub const HOLD_SNOOZE_MAX: Duration = Duration::hours(4);
/// The time of day "tomorrow" and "monday" mean, on the owner's wall clock.
const MORNING: (u32, u32) = (9, 0);

/// The kinds of row that can be snoozed.
pub const KINDS: [&str; 3] = ["draft", "need", "suggestion"];

/// What a need's snooze is set on (#50): its subject (a hold's run), when its episode began, how severe it is
/// (an escalation is a new cause), and for a health need which checks fail. The same need in the same state has
/// the same cause on every read; a new episode or a worse one does not.
pub fn need_cause(n: &Need) -> String {
    let detail = if n.kind == hangar_core::needs::NeedKind::Health { n.detail.as_str() } else { "" };
    format!(
        "{}|{}|{}|{}",
        n.subject.as_deref().unwrap_or_default(),
        n.since.map(|t| t.to_rfc3339()).unwrap_or_default(),
        n.critical,
        detail
    )
}

/// How a snooze stands against what is true now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cover {
    /// It covers its item.
    Covers,
    /// The item is there, but is a different cause or a worse one: the snooze was not set on this.
    Differs,
    /// The item is not in what was read: not proof that it is over (a cold health cache), so nothing is decided.
    Absent,
    /// The item is known to be elsewhere or gone: there is nothing to come back to.
    Gone,
}

/// The key of a row: `draft:<id>`, `need:<key>`, `suggestion:<id>`.
pub fn key(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

/// For how long, or until when.
#[derive(Debug, Clone, PartialEq)]
pub enum SnoozeFor {
    /// `1h`, `3h`, `tomorrow` (09:00 the next day) or `monday` (09:00 the next Monday).
    Preset(String),
    /// A moment the owner picked.
    Until(DateTime<Utc>),
}

/// What a snooze came to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SnoozeOutcome {
    pub key: String,
    pub until: DateTime<Utc>,
    /// Set when the time asked for was cut short, with why, in Hangar's words.
    pub clamped: Option<String>,
    pub silence_critical: bool,
}

/// A snoozed row as the Inbox lists it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SnoozedRow {
    pub key: String,
    pub kind: String,
    pub id: String,
    pub title: String,
    pub until: DateTime<Utc>,
    pub silence_critical: bool,
    /// It was away and is back: the row shows "snoozed until …, back now".
    pub returned: bool,
    /// Where it was asked for, when a chat (`telegram` or `slack`): the Inbox says "snoozed from Slack".
    pub via: Option<String>,
}

/// `when` as an instant in `tz`, after `now`; `None` for a preset that is not one. A wall-clock time
/// is read as a schedule's is (`triggers::instant_of`), so a daylight-saving change cannot make
/// "tomorrow 9:00" land an hour off or never.
pub fn until_in<Z: TimeZone>(tz: &Z, now: DateTime<Utc>, preset: &str) -> Option<DateTime<Utc>> {
    let hours = |n: i64| Some(now + Duration::hours(n));
    let morning = |days_ahead: i64| {
        let day = now.with_timezone(tz).date_naive() + Duration::days(days_ahead);
        instant_of(tz, day.and_hms_opt(MORNING.0, MORNING.1, 0)?, false).first().copied()
    };
    match preset {
        "1h" => hours(1),
        "3h" => hours(3),
        "tomorrow" => morning(1),
        "monday" => {
            let today = now.with_timezone(tz).date_naive();
            morning(7 - i64::from(today.weekday().num_days_from_monday()))
        }
        _ => None,
    }
}

impl<S: crate::Scope> Engine<S> {
    /// The most a row may be snoozed until, from `now`, with why: a held automation and a full disk
    /// come back within [`HOLD_SNOOZE_MAX`]; a draft is not snoozed past the deadline of its run or case.
    /// `None`: no limit. An error when the row is not there to be snoozed.
    pub(crate) async fn snooze_limit(&self, kind: &str, id: &str, now: DateTime<Utc>) -> Result<Option<(DateTime<Utc>, String)>> {
        match kind {
            "draft" => {
                let d = self.inner.store.get_draft(id).await?;
                if d.status != DraftStatus::Pending {
                    return Err(EngineError::Conflict("that draft is not waiting any more".into()));
                }
                match self.draft_deadline(&d).await {
                    Some(at) if at <= now => Err(EngineError::Conflict("its deadline has passed: decide it instead of snoozing it".into())),
                    Some(at) => Ok(Some((at, "its deadline".into()))),
                    None => Ok(None),
                }
            }
            "need" => {
                let needs = self.needs_all().await;
                let Some(n) = needs.iter().find(|n| n.key == id) else {
                    return Err(EngineError::NotFound(format!("nothing waits as {id}")));
                };
                Ok((n.critical || n.kind == hangar_core::needs::NeedKind::Held).then(|| {
                    (now + HOLD_SNOOZE_MAX, format!("a hold or a full disk comes back within {} hours", HOLD_SNOOZE_MAX.num_hours()))
                }))
            }
            "suggestion" => {
                let s = self.inner.store.get_suggestion(id).await?;
                if s.status != hangar_core::tune::SuggestionStatus::Pending {
                    return Err(EngineError::Conflict("that suggestion is decided".into()));
                }
                Ok(None)
            }
            other => Err(EngineError::Invalid(format!("a {other} cannot be snoozed; snooze a draft, a need or a suggestion"))),
        }
    }

    /// The earliest deadline that applies to a draft: its run's and its case's, whichever comes first.
    pub async fn draft_deadline(&self, d: &hangar_core::model::Draft) -> Option<DateTime<Utc>> {
        let run = self.inner.store.get_run(&d.run_id).await.ok();
        let case = match run.as_ref().and_then(|r| r.case_id.as_deref()) {
            Some(c) => self.inner.store.get_case(c).await.ok(),
            None => None,
        };
        [case.and_then(|c| c.deadline), run.and_then(|r| r.deadline)].into_iter().flatten().map(|dl| dl.at).min()
    }

    /// What a snooze of this row is set on: the cause that, once it is a different one, the snooze no longer
    /// covers (a hold's run, a problem's key). Empty when the row has no instance of its own.
    async fn snooze_cause(&self, kind: &str, id: &str) -> String {
        if kind != "need" {
            return String::new();
        }
        self.needs_all().await.into_iter().find(|n| n.key == id).map(|n| need_cause(&n)).unwrap_or_default()
    }

    /// Close every chat message still offering a snoozed draft (#85), say so in each, and remember the chats (and `via`, the chat
    /// a reply came from) so the draft is offered again in each when the snooze ends. A store error is not hidden: it is logged
    /// and audited, since a message left open is a button that outlives the snooze.
    pub(crate) async fn close_for_snooze(&self, id: &str, until: DateTime<Utc>, via: Option<&str>) {
        let store = &self.inner.store;
        match store.close_offers_for_snooze(id).await {
            Ok(open) => {
                let mut chats: Vec<String> = Vec::new();
                for c in open.iter().map(|o| o.channel).chain(via.and_then(|v| v.parse().ok())) {
                    if matches!(c, hangar_core::alerts::ChannelKind::Telegram | hangar_core::alerts::ChannelKind::Slack)
                        && !chats.iter().any(|x| x == c.as_str())
                    {
                        chats.push(c.as_str().to_string());
                    }
                }
                if let Err(e) = store.add_reoffer_channels(&key("draft", id), &chats).await {
                    tracing::warn!("could not note where a snoozed draft is offered again: {e}");
                }
                let when = until.with_timezone(&Local).format("%a %-d %b %H:%M");
                self.spawn_edits(id, open, format!("Hangar: snoozed until {when}. It waits in Hangar."));
            }
            Err(e) => {
                tracing::warn!("could not close the messages of a snoozed draft: {e}");
                self.audit("hangar", "snooze.messages_open", key("draft", id), json!({ "error": e.to_string() })).await;
            }
        }
    }

    /// Whether a draft can be snoozed now (it is waiting, and its deadline is ahead), before anything is changed: a short reply
    /// asks it before it ends its offer.
    pub(crate) async fn snooze_precheck(&self, draft_id: &str) -> Result<()> {
        self.snooze_limit("draft", draft_id, self.now()).await.map(|_| ())
    }

    /// Snooze a row until `when`, cut at its limit. `silence_critical` is the owner's explicit word that
    /// critical alerts about it may be silenced too; without it they still go.
    pub async fn snooze(&self, kind: &str, id: &str, when: SnoozeFor, silence_critical: bool) -> Result<SnoozeOutcome> {
        self.snooze_in(kind, id, when, silence_critical, None).await
    }

    /// [`Self::snooze`], asked for in `via` (`telegram` or `slack`, a short reply in a chat, #80); `None`: the Inbox.
    pub(crate) async fn snooze_in(
        &self,
        kind: &str,
        id: &str,
        when: SnoozeFor,
        silence_critical: bool,
        via: Option<&str>,
    ) -> Result<SnoozeOutcome> {
        let now = self.now();
        let asked = match when {
            SnoozeFor::Preset(p) => until_in(&Local, now, &p)
                .ok_or_else(|| EngineError::Invalid(format!("`{p}` is not a snooze: use 1h, 3h, tomorrow or monday")))?,
            SnoozeFor::Until(t) => t,
        };
        if asked <= now {
            return Err(EngineError::Invalid("a snooze must end in the future".into()));
        }
        let limit = self.snooze_limit(kind, id, now).await?;
        let (until, clamped) = match limit {
            Some((cap, why)) if cap < asked => (cap, Some(format!("Snoozed only until {why}."))),
            _ => (asked, None),
        };
        let key = key(kind, id);
        let cause = self.snooze_cause(kind, id).await;
        self.inner
            .store
            .set_snooze(SnoozeRow {
                key: key.clone(),
                kind: kind.into(),
                until,
                silence_critical,
                created_at: now,
                cause,
                returned_at: None,
                via: via.map(str::to_string),
            })
            .await?;
        self.inner.snoozing.store(true, std::sync::atomic::Ordering::SeqCst);
        self.audit(
            "me",
            "row.snoozed",
            key.clone(),
            json!({ "until": until, "silence_critical": silence_critical, "clamped": clamped.is_some(), "via": via }),
        )
        .await;
        // A snoozed draft has no live button anywhere (#85): every message still offering it says it is snoozed. A chat's reply
        // ended its own message first; a snooze from the Inbox ends them all. Nothing was decided, so no `decided_via`.
        if kind == "draft" {
            self.close_for_snooze(id, until, via).await;
        }
        self.friction(FrictionKind::SnoozeSet, |e| {
            e.element = crate::friction::tag(kind);
            e.duration_ms = Some(u64::try_from((until - now).num_milliseconds()).unwrap_or(0));
        });
        self.inner.bus.publish("snooze", Some(id));
        Ok(SnoozeOutcome { key, until, clamped, silence_critical })
    }

    /// Bring a snoozed row back now.
    pub async fn unsnooze(&self, kind: &str, id: &str) -> Result<()> {
        let key = key(kind, id);
        if !self.inner.store.clear_snooze(&key).await? {
            return Err(EngineError::NotFound("that row is not snoozed".into()));
        }
        self.audit("me", "row.unsnoozed", key, json!({})).await;
        self.inner.bus.publish("snooze", Some(id));
        Ok(())
    }

    /// How a snooze stands against what is true now (#50). THE one answer to "does it still cover": every list, count,
    /// offer, notification and digest asks it, through [`Self::snoozed_keys`], [`Self::is_snoozed`] or
    /// [`Self::alert_silenced`]. It covers an item only while the item is still in the state it was snoozed in: a draft
    /// or suggestion that is pending, a need that is waiting for the same cause (the same episode, the same severity).
    async fn cover(&self, r: &SnoozeRow, needs: &[Need]) -> Cover {
        let id = r.key.split_once(':').map(|(_, i)| i).unwrap_or_default();
        let known = |pending: bool| if pending { Cover::Covers } else { Cover::Gone };
        match r.kind.as_str() {
            // A read that fails says nothing: only a draft or suggestion known to be elsewhere or gone voids one.
            "draft" => match self.inner.store.get_draft(id).await {
                Ok(d) => known(d.status == DraftStatus::Pending),
                Err(hangar_store::StoreError::NotFound(_)) => Cover::Gone,
                Err(_) => Cover::Covers,
            },
            "suggestion" => match self.inner.store.get_suggestion(id).await {
                Ok(s) => known(s.status == hangar_core::tune::SuggestionStatus::Pending),
                Err(hangar_store::StoreError::NotFound(_)) => Cover::Gone,
                Err(_) => Cover::Covers,
            },
            // A need that is not in the list now is not known to be over: the health cache may be cold. It is
            // `Absent`, which hides nothing and deletes nothing; only a need that is there with another cause differs.
            "need" => match needs.iter().find(|n| n.key == id) {
                Some(n) if need_cause(n) == r.cause => Cover::Covers,
                Some(_) => Cover::Differs,
                None => Cover::Absent,
            },
            _ => Cover::Gone,
        }
    }

    async fn snooze_valid(&self, r: &SnoozeRow, needs: &[Need]) -> bool {
        self.cover(r, needs).await == Cover::Covers
    }

    /// The snoozes running now that still cover what they were set on. One that no longer does is removed.
    /// `needs`: the current needs when the caller has them (it avoids reading them twice).
    pub(crate) async fn snoozed_with(&self, needs: Option<&[Need]>) -> Vec<SnoozeRow> {
        let rows = self.inner.store.active_snoozes(self.now()).await.unwrap_or_default();
        if rows.is_empty() {
            return rows;
        }
        let fetched;
        let needs = match needs {
            Some(n) => n,
            None if rows.iter().any(|r| r.kind == "need") => {
                fetched = self.needs_all().await;
                &fetched
            }
            None => &[],
        };
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            if self.snooze_valid(&r, needs).await {
                out.push(r);
            } else if r.kind != "need" {
                // A draft or suggestion elsewhere or gone is final. A need that does not match is only not covered:
                // reading never deletes one (a reload empties the health cache, and the need is back at refill).
                let _ = self.inner.store.clear_snooze(&r.key).await;
            }
        }
        out
    }

    /// The keys of the rows snoozed right now: what a list leaves out.
    pub async fn snoozed_keys(&self) -> HashSet<String> {
        self.snoozed_with(None).await.into_iter().map(|s| s.key).collect()
    }

    /// The snooze covering this item right now, if any.
    pub(crate) async fn snooze_of(&self, kind: &str, id: &str) -> Option<SnoozeRow> {
        let key = key(kind, id);
        self.snoozed_with(None).await.into_iter().find(|s| s.key == key)
    }

    /// Whether this row is snoozed right now.
    pub async fn is_snoozed(&self, kind: &str, id: &str) -> bool {
        self.snooze_of(kind, id).await.is_some()
    }

    /// Pending drafts the owner has not snoozed: the Inbox's list, and anything that counts what waits.
    pub async fn awake_drafts(&self, mut drafts: Vec<hangar_core::model::Draft>) -> Vec<hangar_core::model::Draft> {
        let keys = self.snoozed_keys().await;
        drafts.retain(|d| !keys.contains(&key("draft", &d.id)));
        drafts
    }

    /// The snoozed rows with their titles: the ones away, and the ones back (with their note).
    pub async fn snoozed_rows(&self) -> Vec<SnoozedRow> {
        let now = self.now();
        let store = &self.inner.store;
        let needs = self.needs_all().await;
        let mut rows = self.snoozed_with(Some(&needs)).await;
        // The ones that ended are listed with their note only while they were hiding what is still waiting.
        for r in store.ended_snoozes(now).await.unwrap_or_default() {
            if self.snooze_valid(&r, &needs).await {
                rows.push(r);
            }
        }
        let mut out = Vec::new();
        for r in rows {
            let id = r.key.split_once(':').map(|(_, i)| i.to_string()).unwrap_or_default();
            let title = match r.kind.as_str() {
                "need" => needs.iter().find(|n| n.key == id).map(|n| n.title.clone()),
                "draft" => store.get_draft(&id).await.ok().filter(|d| d.status == DraftStatus::Pending).map(|d| {
                    let what = d.subject.clone().filter(|s| !s.trim().is_empty()).unwrap_or(d.action.clone());
                    format!("{}: {what}", d.automation_id)
                }),
                "suggestion" => store
                    .get_suggestion(&id)
                    .await
                    .ok()
                    .filter(|s| s.status == hangar_core::tune::SuggestionStatus::Pending)
                    .map(|s| format!("{}: {}", s.automation_id, s.facet)),
                _ => None,
            };
            // A row that is gone (decided, or its cause ended) has nothing to come back to.
            let Some(title) = title else { continue };
            out.push(SnoozedRow {
                key: r.key,
                kind: r.kind,
                id,
                title: hangar_core::needs::one_line(&title, 160),
                until: r.until,
                silence_critical: r.silence_critical,
                returned: r.until <= now,
                via: r.via,
            });
        }
        out
    }

    /// Note the snoozes that ended, once each: the row is back in its list (it was never taken out of the data, only left
    /// out of the list while `until` was ahead), the page is told, and the friction log counts it (counts and ids, never
    /// text). Only a snooze that was actually hiding its item when it ended is "back": one whose need had meanwhile
    /// escalated or begun a new episode (a different cause), or whose item was decided, was not hiding anything, and is
    /// removed quietly. Returns how many came back.
    pub async fn return_snoozes(&self, now: DateTime<Utc>) -> usize {
        let n = self.mark_returned_snoozes(now).await;
        self.reoffer_returned(now).await;
        n
    }

    /// [`Self::return_snoozes`]'s first half: the snoozes that ended are noted as back.
    async fn mark_returned_snoozes(&self, now: DateTime<Utc>) -> usize {
        let store = &self.inner.store;
        let ended: Vec<SnoozeRow> =
            store.ended_snoozes(now).await.unwrap_or_default().into_iter().filter(|s| s.returned_at.is_none()).collect();
        if ended.is_empty() {
            return 0;
        }
        let needs = if ended.iter().any(|s| s.kind == "need") { self.needs_all().await } else { Vec::new() };
        let mut n = 0;
        for s in ended {
            match self.cover(&s, &needs).await {
                Cover::Covers => {}
                // It was not hiding what is there now, or what it hid is gone: removed quietly.
                Cover::Differs | Cover::Gone => {
                    let _ = store.clear_snooze(&s.key).await;
                    continue;
                }
                // Not seen (the cache is cold): kept, and reported once the need is seen again, but not forever: one
                // that has stayed absent as long as a returned note is kept is over.
                Cover::Absent => {
                    if now - s.until > Duration::days(hangar_store::KEEP_RETURNED_DAYS) {
                        let _ = store.clear_snooze(&s.key).await;
                    }
                    continue;
                }
            }
            if store.mark_snooze_returned(&s.key, now).await.unwrap_or(false) {
                n += 1;
                self.friction(FrictionKind::SnoozeReturned, |e| {
                    e.element = crate::friction::tag(&s.kind);
                    e.duration_ms = Some(u64::try_from((s.until - s.created_at).num_milliseconds()).unwrap_or(0));
                });
                self.inner.bus.publish("snooze", s.key.split_once(':').map(|(_, i)| i));
            }
        }
        n
    }

    /// At start: whether anything is snoozed, so alerts know to look.
    pub(crate) async fn load_snoozing(&self) {
        let any = !self.inner.store.active_snoozes(self.now()).await.unwrap_or_default().is_empty();
        self.inner.snoozing.store(any, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether an alert about a snoozed item is held back, by what the alert declared (`Rules::about`,
    /// `snooze_may_silence`): the item it is about is snoozed (and, for a hold, on the same cause), and either the alert
    /// is not critical and may be held back, or it is critical and the owner's snooze said to silence those too.
    /// A critical alert is never held back by default: a snooze is about what the list shows, not about what is urgent.
    pub(crate) async fn alert_silenced(&self, a: &Alert) -> bool {
        if !self.inner.snoozing.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        let Some(about) = &a.rules.about else { return false };
        let running = self.snoozed_with(None).await;
        let Some(s) = running.iter().find(|s| s.key == about.key) else { return false };
        if about.cause.as_ref().is_some_and(|c| !s.cause.starts_with(&format!("{c}|"))) {
            return false;
        }
        if hangar_core::alerts::urgency(a, self.now()) == Urgency::Critical { s.silence_critical } else { a.rules.snooze_may_silence }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::triggers::tests::NewYork;

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).single().expect("valid date")
    }

    #[test]
    fn presets_end_where_the_owners_wall_clock_says() {
        let now = utc(2026, 12, 22, 15, 0); // a Tuesday
        assert_eq!(until_in(&Utc, now, "1h"), Some(utc(2026, 12, 22, 16, 0)));
        assert_eq!(until_in(&Utc, now, "3h"), Some(utc(2026, 12, 22, 18, 0)));
        assert_eq!(until_in(&Utc, now, "tomorrow"), Some(utc(2026, 12, 23, 9, 0)));
        assert_eq!(until_in(&Utc, now, "monday"), Some(utc(2026, 12, 28, 9, 0)));
        assert_eq!(until_in(&Utc, utc(2026, 12, 28, 8, 0), "monday"), Some(utc(2027, 1, 4, 9, 0)), "a Monday means the next one");
        assert_eq!(until_in(&Utc, now, "next year"), None);
        // "tomorrow 9:00" is 9:00 on the wall clock across a daylight-saving change, as a schedule is.
        let ny = NewYork;
        assert_eq!(
            until_in(&ny, utc(2026, 3, 7, 15, 0), "tomorrow"),
            Some(utc(2026, 3, 8, 13, 0)),
            "09:00 EDT the day the clocks went forward"
        );
        assert_eq!(until_in(&ny, utc(2026, 3, 6, 15, 0), "tomorrow"), Some(utc(2026, 3, 7, 14, 0)), "09:00 EST the day before");
        assert_eq!(until_in(&ny, utc(2026, 10, 31, 15, 0), "tomorrow"), Some(utc(2026, 11, 1, 14, 0)), "09:00 EST the day they went back");
        assert_eq!(key("need", "held:a"), "need:held:a");
    }
}
