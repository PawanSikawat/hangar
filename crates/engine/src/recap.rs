//! The weekly recap (#79): what Hangar did last week, how much of the owner's time it took, and the one change most
//! likely to need them less, on the Today page and, if the owner picks a channel, in one short message.
//!
//! What keeps it safe (see `docs/definitions.md`, "The weekly recap"):
//! - no model is involved, and nothing is estimated: every figure is a count or a sum of Hangar's own records
//!   (`Store::week_counts`), and the owner's time is the time the app was in use, from the friction log. With
//!   `friction_log: off`, or a log turned on after the week began, that figure is left out and the recap says why;
//! - it is off until the owner picks a day (`state/alerts.json`, `recap`), and picking one never sends at once: the
//!   week it is picked in is marked skipped, so the first message is on the next such day;
//! - the one next step is an open suggestion, ranked by a count its own record holds (`hangar_core::recap::pick`).
//!   Accept on the card is the suggestion's own flow (preview, then Change): this module writes nothing of the kind;
//! - what leaves the machine is `hangar_core::recap::text`: four counts, one fixed sentence and a link, built from
//!   numbers only, so no run output, draft, title or name can be in it, and never the owner's time (the friction log
//!   never leaves the machine);
//! - the message is delayed like the digest: held while the target's quiet hours or away mode hold (`hold_for`), and
//!   sent by the first pass after (a row says it is still owed, so it goes out after the pick day). A week is claimed
//!   once per target by the database, and only on its pick day: a restart or a channel set up again days later never
//!   sends an old week. A post that failed is tried again after 15 minutes, at most 8 times, and a start puts back a
//!   send a crash cut off;
//! - a view reads and writes nothing: pending suggestions are read as they are (those that no longer apply are left out),
//!   never judged anew and marked stale from a GET.

use chrono::{DateTime, Duration, Local, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use hangar_core::alerts::{self as alerts, Alert, ChannelKind, Kind as AlertKind, Rules, Settings};
use hangar_core::recap::{self as core, Candidate, Counts, Figures, Measure, Weeks};
use hangar_core::tune::SuggestionStatus;
use serde::Serialize;
use serde_json::json;

use crate::tune::SuggestionView;
use crate::{Engine, EngineError, Result};
use hangar_store::AlertRow;

/// A post that failed is tried again after this long.
const RETRY_MINUTES: i64 = 15;
/// Why the owner's time is left out of a recap.
const LOG_OFF: &str = "The friction log is off, so your own time on Hangar is not counted. Turn it on in Settings to see it here.";
const LOG_PARTIAL: &str =
    "The friction log was turned on after a week began, so your time for that week is left out: it would be only a part of it.";

/// A local date and time as an instant. A time that does not exist (the hour clocks skip) is read an hour later,
/// and one that happens twice is its first.
pub fn local_to_utc(n: NaiveDateTime) -> DateTime<Utc> {
    match Local.from_local_datetime(&n) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => t.with_timezone(&Utc),
        LocalResult::None => Local
            .from_local_datetime(&(n + Duration::hours(1)))
            .earliest()
            .map_or_else(|| Utc.from_utc_datetime(&n), |t| t.with_timezone(&Utc)),
    }
}

/// A date as the recap writes it: "Mon 14 Dec".
fn day_words(d: NaiveDate) -> String {
    d.format("%a %-d %b").to_string()
}

/// One week as the card shows it.
#[derive(Debug, Clone, Serialize)]
pub struct WeekView {
    /// "Mon 14 Dec" to "Sun 20 Dec".
    pub from_when: String,
    pub to_when: String,
    pub figures: Figures,
    /// The owner's time in words; none when it is left out (see `RecapView::owner_time_note`).
    pub owner_words: Option<String>,
}

/// The one change most likely to need the owner less, with what the choice rests on.
#[derive(Debug, Clone, Serialize)]
pub struct NextStep {
    /// The suggestion itself: Accept is its own flow (`changeSetting`), over this very record.
    pub suggestion: SuggestionView,
    /// What it would do, in one line.
    pub headline: String,
    /// The measured evidence, in one sentence.
    pub reason: String,
    /// The count it was ranked by, and what the count is of: `decisions` or `runs`.
    pub effect_n: u32,
    pub effect_unit: &'static str,
}

/// What the Today card and the settings show.
#[derive(Debug, Clone, Serialize)]
pub struct RecapView {
    /// A day is picked; without one there is no card and nothing is sent.
    pub on: bool,
    pub day: Option<String>,
    pub channel: Option<String>,
    pub channel_name: Option<String>,
    /// The time of day it is sent, local, and whose time that is (the digest's, the target's own daily time, or the default).
    pub send_time: String,
    pub send_time_from: String,
    /// The channel picked is still set up (this Mac always is); when it is not, nothing is sent.
    pub channel_ready: bool,
    /// What a channel gets, built the way it will be, with the counts of this week (the example the settings show), and
    /// the title this Mac's notification has.
    pub message: Option<String>,
    pub message_title: &'static str,
    /// When the next one goes to the channel ("Mon 28 Dec 09:00"), when a channel is picked.
    pub next_send: Option<String>,
    pub this_week: Option<WeekView>,
    /// None in the first week: there is nothing to compare with.
    pub last_week: Option<WeekView>,
    pub first_week: bool,
    /// Why the owner's time is left out of one or both weeks.
    pub owner_time_note: Option<String>,
    pub next: Option<NextStep>,
    /// Other open suggestions, which have no measured effect to rank by: they wait in the Inbox.
    pub others: usize,
}

/// The time of day the recap goes to `target` and whose it is: the one digest's, else the target's own daily
/// summary time, else the default digest time.
fn send_time(s: &Settings, target: Option<&str>) -> (NaiveTime, String) {
    if let Some(t) = s.digest_time() {
        return (t, "the digest time".into());
    }
    let own = match target {
        Some(core::MAC) => s.macos_when.at().map(|t| (t, target_name(core::MAC))),
        Some(c) => c.parse::<ChannelKind>().ok().and_then(|k| s.channels.get(&k)).and_then(|c| c.when.at()).map(|t| (t, target_name(c))),
        None => None,
    };
    if let Some((t, name)) = own {
        return (t, format!("{name}'s daily summary time"));
    }
    (
        NaiveTime::parse_from_str(alerts::DEFAULT_DIGEST_AT, "%H:%M").unwrap_or_default(),
        format!("the default ({})", alerts::DEFAULT_DIGEST_AT),
    )
}

/// A target in words.
fn target_name(target: &str) -> String {
    if target == core::MAC {
        crate::rhythm::target_name(target)
    } else {
        target.parse::<ChannelKind>().map_or_else(|_| target.to_string(), |k| crate::rhythm::target_name(k.as_str()))
    }
}

/// The measured effect of a pending suggestion, by what its own record counts. An autopilot or a delayed send counts only
/// with its own view (the record it was judged from); a slower schedule by the empty runs. Nothing else is measured:
/// a lower connector level does not make the owner do less.
pub(crate) fn candidate(v: &SuggestionView) -> Candidate {
    let s = &v.suggestion;
    let measure = if s.facet.starts_with(hangar_core::autopilot::FACET) {
        v.autopilot.as_ref().map(|_| Measure::Decisions(s.runs))
    } else if s.facet.starts_with(hangar_core::send_after::FACET) {
        v.send_after.as_ref().map(|_| Measure::Decisions(s.runs))
    } else if s.facet == hangar_core::analyse::TRIGGER_SCHEDULE.id {
        Some(Measure::Runs(s.runs))
    } else {
        None
    };
    Candidate { id: s.id.clone(), facet: s.facet.clone(), measure, created_at: s.created_at }
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What a picked suggestion would do and why, from its own counts, in Hangar's words and the definitions' names.
pub(crate) fn step_of(v: SuggestionView, m: Measure) -> Option<NextStep> {
    let s = &v.suggestion;
    let days = plural(s.days, "day", "days");
    let (headline, reason) = if let Some(a) = &v.autopilot {
        (
            format!("Let {} drafts from {} send on their own", a.action_name, v.name),
            format!("You approved {} {} drafts unchanged over {days}.", s.runs, a.action_name),
        )
    } else if let Some(a) = &v.send_after {
        (
            format!("Send {} drafts from {} after {} unless you stop them", a.action_name, v.name, a.delay),
            format!("You approved {} {} drafts unchanged over {days}.", s.runs, a.action_name),
        )
    } else if s.facet == hangar_core::analyse::TRIGGER_SCHEDULE.id {
        (format!("Run {} {}", v.name, v.to_words), format!("Its last {} scheduled runs, over {days}, found nothing.", s.runs))
    } else {
        return None;
    };
    let (effect_n, effect_unit) = match m {
        Measure::Decisions(n) => (n, "decisions"),
        Measure::Runs(n) => (n, "runs"),
    };
    Some(NextStep { suggestion: v, headline, reason, effect_n, effect_unit })
}

impl<S: crate::Scope> Engine<S> {
    /// The settings as the owner left them.
    pub fn recap_settings(&self) -> Result<core::Settings> {
        Ok(self.alert_settings()?.recap)
    }

    /// The weeks as of `now`, for the picked weekday, in the owner's zone.
    fn recap_weeks(&self, day: chrono::Weekday, now: DateTime<Utc>) -> Weeks {
        core::weeks(now.with_timezone(&Local).date_naive(), day, local_to_utc)
    }

    /// Pick the weekday (or none: off) and where it is also sent. Written under the edits lock like every alert
    /// setting; the week it is picked in is marked skipped for the target, so picking never sends at once.
    pub async fn set_recap(&self, day: Option<String>, channel: Option<String>) -> Result<core::Settings> {
        self.set_recap_with(day, channel, async {}).await
    }

    /// [`Engine::set_recap`], awaiting `between` after the week is marked and before the settings are written: a test
    /// runs a send pass there, which must find the week done.
    pub(crate) async fn set_recap_with(
        &self,
        day: Option<String>,
        channel: Option<String>,
        between: impl std::future::Future<Output = ()>,
    ) -> Result<core::Settings> {
        if let Some(d) = &day
            && core::parse_day(d).is_none()
        {
            return Err(EngineError::Invalid(format!("a day is one of {}", core::DAYS.join(", "))));
        }
        if day.is_none() && channel.is_some() {
            return Err(EngineError::Invalid("pick a day first: the recap is off until you do".into()));
        }
        let _one = self.inner.edits.lock().await;
        let mut s = self.alert_settings()?;
        if let Some(c) = &channel {
            let known = c == core::MAC || c.parse::<ChannelKind>().is_ok_and(|k| s.channels.contains_key(&k));
            if !known {
                return Err(EngineError::NotFound(format!("{c} is not set up: set it up on the Alerts page first")));
            }
        }
        let before = s.recap.clone();
        s.recap = core::Settings { day: day.clone(), channel: channel.clone() };
        if let (Some(d), Some(c)) = (s.recap.weekday(), &channel) {
            // Not before the first such day: this week's is marked done for this target, and before the choice is saved, so
            // a pass that runs between the two writes finds the week done and never sends it.
            let week = self.recap_weeks(d, self.now()).key();
            self.inner.store.skip_recap(&week, c, self.now()).await?;
        }
        between.await;
        self.save_alert_settings(&s)?;
        self.audit("me", "alert.recap", "alerts:recap".into(), json!({ "day": day, "channel": channel, "before": before })).await;
        self.inner.bus.publish("alert", None);
        Ok(s.recap)
    }

    /// Why the owner's time cannot be told for the week starting at `from`, or none when it can.
    async fn owner_time_gap(&self, from: DateTime<Utc>) -> Option<&'static str> {
        if !self.friction_on() {
            return Some(LOG_OFF);
        }
        // A log turned on partway through a week holds only the end of it.
        self.log_on_since().await.filter(|on| *on > from).map(|_| LOG_PARTIAL)
    }

    /// What one week held, with the owner's time when the log covers it all: "at least" when the log is at its size cap
    /// and has dropped the oldest events, so the start of the week may be missing.
    async fn week_view(&self, span: &core::Span) -> Result<(WeekView, Option<&'static str>)> {
        let counts = self.inner.store.week_counts(span.from, span.to).await?;
        let gap = self.owner_time_gap(span.from).await;
        let (mut owner_secs, mut at_least) = (None, false);
        if gap.is_none() {
            self.friction_flush().await;
            let times = self.inner.store.friction_times_between(span.from, span.to, &core::page_kinds()).await?;
            owner_secs = Some(core::sitting_secs(times));
            let (kept, oldest) = self.inner.store.friction_extent().await?;
            at_least = kept >= hangar_core::friction::MAX_EVENTS && oldest.is_some_and(|t| t > span.from);
        }
        let figures = Figures {
            runs: counts.runs,
            sent_by_you: counts.sent_by_you,
            sent_on_own: counts.sent_on_own,
            closed: counts.closed,
            spend_usd: counts.spend_usd,
            owner_secs,
        };
        let view = WeekView {
            from_when: day_words(span.first_day),
            to_when: day_words(span.last_day),
            owner_words: owner_secs
                .map(|n| if at_least { format!("at least {}", core::duration_words(n)) } else { core::duration_words(n) }),
            figures,
        };
        Ok((view, gap))
    }

    /// The open suggestion with the largest measured effect, and how many others wait without one. A snoozed suggestion
    /// is left out, as in the Inbox. Read as it stands: nothing is judged anew or written (a suggestion that no longer
    /// applies is left out, and the Inbox is what marks it stale).
    async fn recap_next(&self) -> Result<(Option<NextStep>, usize)> {
        let away = self.snoozed_keys().await;
        let mut open: Vec<SuggestionView> = Vec::new();
        for s in self.inner.store.suggestions(None, &[SuggestionStatus::Pending]).await? {
            if away.contains(&crate::snooze::key("suggestion", &s.id)) || self.no_longer(&s).await.is_some() {
                continue;
            }
            open.push(self.view(s).await?);
        }
        let candidates: Vec<Candidate> = open.iter().map(candidate).collect();
        let chosen = core::pick(&candidates).and_then(|c| c.measure.map(|m| (c.id.clone(), m)));
        let next = chosen.and_then(|(id, m)| open.iter().position(|v| v.suggestion.id == id).and_then(|i| step_of(open.swap_remove(i), m)));
        let others = open.len();
        Ok((next, others))
    }

    /// The recap as the Today card and its settings show it, as of now. Reads only.
    pub async fn recap_view(&self) -> Result<RecapView> {
        let s = self.alert_settings()?;
        let now = self.now();
        let target = s.recap.channel.as_deref();
        let (send_at_time, from) = send_time(&s, target);
        let channel_ready = target.is_none_or(|c| c == core::MAC || c.parse::<ChannelKind>().is_ok_and(|k| s.channels.contains_key(&k)));
        let mut view = RecapView {
            on: false,
            day: s.recap.day.clone(),
            channel: s.recap.channel.clone(),
            channel_name: target.map(target_name),
            send_time: send_at_time.format("%H:%M").to_string(),
            send_time_from: from,
            channel_ready,
            message: None,
            message_title: core::MAC_TITLE,
            next_send: None,
            this_week: None,
            last_week: None,
            first_week: false,
            owner_time_note: None,
            next: None,
            others: 0,
        };
        let Some(day) = s.recap.weekday() else { return Ok(view) };
        view.on = true;
        let weeks = self.recap_weeks(day, now);
        let (this, mut gap) = self.week_view(&weeks.this).await?;
        let first = self.inner.store.first_run_at().await?;
        // Nothing to compare with until Hangar has run something before the recap's week.
        view.first_week = first.is_none_or(|t| t >= weeks.this.from);
        if !view.first_week {
            let (last, last_gap) = self.week_view(&weeks.last).await?;
            view.last_week = Some(last);
            gap = gap.or(last_gap);
        }
        view.owner_time_note = gap.map(str::to_string);
        let (next, others) = self.recap_next().await?;
        view.message = Some(core::text(&this.figures.counts(), next.is_some(), &self.alert_base()));
        view.this_week = Some(this);
        view.next = next;
        view.others = others;
        if let Some(c) = target {
            let at = core::send_at(&weeks, send_at_time);
            let local_now = now.with_timezone(&Local).naive_local();
            // This week's is not still to come when it is done (skipped by picking the day during it, sent, refused).
            let done = self.inner.store.recap_state(&weeks.key(), c).await?.is_some_and(|st| st != "retry" && st != "held");
            let next = if at > local_now && !done { at } else { at + Duration::days(7) };
            view.next_send = Some(format!("{} {}", day_words(next.date()), next.format("%H:%M")));
        }
        Ok(view)
    }

    /// The pass that makes a due recap go (from the same tick as the digests): once a week, on the picked day at the
    /// send time or after it, and only on that day unless quiet hours or away mode held it (a row says so, and it goes
    /// out after they end). An old week is never sent for the first time later: a restart or a channel set up again
    /// days afterwards sends nothing. Returns how many went.
    pub async fn send_recap_at(&self, now: DateTime<Local>) -> usize {
        let Ok(settings) = self.alert_settings() else { return 0 };
        let (Some(day), Some(target)) = (settings.recap.weekday(), settings.recap.channel.clone()) else { return 0 };
        let now_utc = now.with_timezone(&Utc);
        let weeks = self.recap_weeks(day, now_utc);
        let local_now = now.naive_local();
        if core::send_at(&weeks, send_time(&settings, Some(&target)).0) > local_now {
            return 0;
        }
        // The target: this Mac, or a channel that is still set up (a removed one is not told).
        let channel = if target == core::MAC {
            None
        } else {
            match target.parse::<ChannelKind>().ok().and_then(|k| settings.channels.get(&k).map(|c| (k, c.clone()))) {
                Some(c) => Some(c),
                None => return 0,
            }
        };
        let store = &self.inner.store;
        let key = weeks.key();
        // Done (sent, skipped, refused, failed, or being sent): no write on every pass. Never seen: only on its day.
        let state = store.recap_state(&key, &target).await.ok().flatten();
        match state.as_deref() {
            Some("retry" | "held") => {}
            Some(_) => return 0,
            None if !core::in_grace(&weeks, local_now) => return 0,
            None => {}
        }
        // Delayed, not lost: held by the target's quiet hours or away mode, it is owed (a row says so) and goes out when they end.
        let quiet = channel.as_ref().map_or(&settings.macos_quiet, |(_, c)| &c.quiet);
        if self.hold_for(quiet, now_utc).held {
            if state.is_none() {
                let _ = store.hold_recap(&key, &target, now_utc).await;
            }
            return 0;
        }
        let retry_before = now_utc - Duration::minutes(RETRY_MINUTES);
        if !store.claim_recap(&key, &target, now_utc, retry_before, core::MAX_TRIES).await.unwrap_or(false) {
            return 0;
        }
        let figures = match store.week_counts(weeks.this.from, weeks.this.to).await {
            Ok(c) => Counts { runs: c.runs, sent_by_you: c.sent_by_you, sent_on_own: c.sent_on_own, closed: c.closed },
            Err(_) => {
                let _ = store.finish_recap(&key, &target, "retry", now_utc, core::MAX_TRIES).await;
                return 0;
            }
        };
        let change_waits = self.recap_next().await.is_ok_and(|(n, _)| n.is_some());
        let base = self.alert_base();
        let text = core::text(&figures, change_waits, &base);
        let (state, ok, shown) = match channel {
            None => {
                // This Mac's notification: the same words, once, unless the owner muted the recap here.
                let muted = settings.macos_muted.contains(&AlertKind::Recap);
                if !muted {
                    self.inner.notifier.notify(core::MAC_TITLE, &text);
                }
                ("sent", true, !muted && self.registry().settings.notifications)
            }
            Some((kind, c)) => {
                let (url, body) = c.secret.recap_request(&figures, change_waits, &base, &now_utc.to_rfc3339());
                let code = self.send_retrying(crate::alerts::SendRequest { host: c.secret.host(), url, body }).await;
                self.note_channel(kind, code).await;
                let ok = (200..300).contains(&code);
                let refused = (400..500).contains(&code) && code != 408 && code != 429;
                (
                    if ok {
                        "sent"
                    } else if refused {
                        "refused"
                    } else {
                        "retry"
                    },
                    ok,
                    ok,
                )
            }
        };
        let _ = store.finish_recap(&key, &target, state, self.now(), core::MAX_TRIES).await;
        if ok {
            // Kept in Alerts, in Hangar's words, with where it went.
            let a = Alert::new(AlertKind::Recap, Rules::normal()).at(core::LINK);
            let row = AlertRow {
                id: hangar_core::model::new_id(),
                at: self.now(),
                kind: a.kind,
                automation: None,
                link: a.link.clone(),
                text,
                sent_to: if shown { vec![target.clone()] } else { vec![] },
                rules: a.rules,
                count: None,
            };
            let _ = store.save_alert(row).await;
            self.friction_notification(&target, "recap", Some(core::LINK), false, false);
            self.audit("hangar", "recap.sent", "alerts:recap".into(), json!({ "week": key, "target": target })).await;
            self.inner.bus.publish("alert", None);
        }
        usize::from(ok)
    }

    /// At a start (`prepare_alerts`): a recap a stopped process was sending may or may not have gone, so it goes again.
    pub(crate) async fn reset_recaps(&self) {
        let _ = self.inner.store.reset_recaps().await;
    }
}
