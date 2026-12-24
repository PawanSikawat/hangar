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
//!   sent by the first pass after. A week is claimed once per target by the database; a post that failed is tried
//!   again after 15 minutes, and a start puts back a send a crash cut off.

use chrono::{DateTime, Duration, Local, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use hangar_core::alerts::{self as alerts, ChannelKind, Settings};
use hangar_core::recap::{self as core, Candidate, Counts, Figures, Measure, Weeks};
use hangar_core::tune::SuggestionStatus;
use serde::Serialize;
use serde_json::json;

use crate::tune::SuggestionView;
use crate::{Engine, EngineError, Result};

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
    /// The time of day it is sent (the digest's), local.
    pub send_time: String,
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

fn digest_time(s: &Settings) -> NaiveTime {
    s.digest_time().unwrap_or_else(|| NaiveTime::parse_from_str(alerts::DEFAULT_DIGEST_AT, "%H:%M").unwrap_or_default())
}

/// A target in words.
fn target_name(target: &str) -> String {
    if target == core::MAC {
        crate::rhythm::target_name(target)
    } else {
        target.parse::<ChannelKind>().map_or_else(|_| target.to_string(), |k| crate::rhythm::target_name(k.as_str()))
    }
}

/// The measured effect of a pending suggestion, by what its own record counts.
pub(crate) fn candidate(v: &SuggestionView) -> Candidate {
    let s = &v.suggestion;
    let measure = if s.facet.starts_with(hangar_core::autopilot::FACET) || s.facet.starts_with(hangar_core::send_after::FACET) {
        Some(Measure::Decisions(s.runs))
    } else if s.facet == hangar_core::analyse::TRIGGER_SCHEDULE.id || s.facet.starts_with(crate::cap_tune::FACET) {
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
pub(crate) fn step_of(v: SuggestionView, m: Measure) -> NextStep {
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
        let connector = s.facet.trim_start_matches(crate::cap_tune::FACET);
        (
            format!("Lower {connector} for {}", v.name),
            format!("Its last {} runs, over {days}, needed only {}, never {}.", s.runs, s.to, s.from),
        )
    };
    let (effect_n, effect_unit) = match m {
        Measure::Decisions(n) => (n, "decisions"),
        Measure::Runs(n) => (n, "runs"),
    };
    NextStep { suggestion: v, headline, reason, effect_n, effect_unit }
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
        self.save_alert_settings(&s)?;
        if let (Some(d), Some(c)) = (s.recap.weekday(), &channel) {
            // Not before the first such day: this week's is marked done for this target.
            let week = self.recap_weeks(d, self.now()).key();
            self.inner.store.skip_recap(&week, c, self.now()).await?;
        }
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

    /// What one week held, with the owner's time when the log covers it all.
    async fn week_view(&self, span: &core::Span) -> Result<(WeekView, Option<&'static str>)> {
        let counts = self.inner.store.week_counts(span.from, span.to).await?;
        let gap = self.owner_time_gap(span.from).await;
        let owner_secs = if gap.is_none() {
            self.friction_flush().await;
            let events = self.inner.store.friction_since(span.from).await?;
            Some(core::owner_secs(&events, span.from, span.to))
        } else {
            None
        };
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
            owner_words: owner_secs.map(core::duration_words),
            figures,
        };
        Ok((view, gap))
    }

    /// The open suggestion with the largest measured effect, and how many others wait without one. A snoozed
    /// suggestion is left out, as in the Inbox.
    async fn recap_next(&self) -> Result<(Option<NextStep>, usize)> {
        let away = self.snoozed_keys().await;
        let open: Vec<SuggestionView> = self
            .suggestions(None, &[SuggestionStatus::Pending])
            .await?
            .into_iter()
            .filter(|v| !away.contains(&crate::snooze::key("suggestion", &v.suggestion.id)))
            .collect();
        let candidates: Vec<Candidate> = open.iter().map(candidate).collect();
        let chosen = core::pick(&candidates).and_then(|c| c.measure.map(|m| (c.id.clone(), m)));
        let others = open.len() - usize::from(chosen.is_some());
        let next = chosen.and_then(|(id, m)| open.into_iter().find(|v| v.suggestion.id == id).map(|v| step_of(v, m)));
        Ok((next, others))
    }

    /// The recap as the Today card and its settings show it, as of now.
    pub async fn recap_view(&self) -> Result<RecapView> {
        let s = self.alert_settings()?;
        let now = self.now();
        let send_time = digest_time(&s);
        let mut view = RecapView {
            on: false,
            day: s.recap.day.clone(),
            channel: s.recap.channel.clone(),
            channel_name: s.recap.channel.as_deref().map(target_name),
            send_time: send_time.format("%H:%M").to_string(),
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
        view.this_week = Some(this);
        view.owner_time_note = gap.map(str::to_string);
        let (next, others) = self.recap_next().await?;
        view.next = next;
        view.others = others;
        if s.recap.channel.is_some() {
            let at = core::send_at(&weeks, send_time);
            let local_now = now.with_timezone(&Local).naive_local();
            let next = if at > local_now { at } else { at + Duration::days(7) };
            view.next_send = Some(format!("{} {}", day_words(next.date()), next.format("%H:%M")));
        }
        Ok(view)
    }

    /// The pass that makes a due recap go (from the same tick as the digests): once a week on the picked day at the
    /// digest's time or after it, held while the target's quiet hours or away mode hold. Returns how many went.
    pub async fn send_recap_at(&self, now: DateTime<Local>) -> usize {
        let Ok(settings) = self.alert_settings() else { return 0 };
        let (Some(day), Some(target)) = (settings.recap.weekday(), settings.recap.channel.clone()) else { return 0 };
        let now_utc = now.with_timezone(&Utc);
        let weeks = self.recap_weeks(day, now_utc);
        if core::send_at(&weeks, digest_time(&settings)) > now.naive_local() {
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
        let quiet = channel.as_ref().map_or(&settings.macos_quiet, |(_, c)| &c.quiet);
        // Delayed, not lost: nothing is claimed while it is held, so the first pass after the hold sends it.
        if self.hold_for(quiet, now_utc).held {
            return 0;
        }
        let store = &self.inner.store;
        let key = weeks.key();
        // Done (or skipped, or refused) for this week: no write on every pass.
        if store.recap_state(&key, &target).await.ok().flatten().is_some_and(|s| s != "retry") {
            return 0;
        }
        let retry_before = now_utc - Duration::minutes(RETRY_MINUTES);
        if !store.claim_recap(&key, &target, now_utc, retry_before).await.unwrap_or(false) {
            return 0;
        }
        let figures = match store.week_counts(weeks.this.from, weeks.this.to).await {
            Ok(c) => Counts { runs: c.runs, sent_by_you: c.sent_by_you, sent_on_own: c.sent_on_own, closed: c.closed },
            Err(_) => {
                let _ = store.finish_recap(&key, &target, "retry", now_utc).await;
                return 0;
            }
        };
        let change_waits = self.recap_next().await.is_ok_and(|(n, _)| n.is_some());
        let base = self.alert_base();
        let (state, ok) = match channel {
            None => {
                // This Mac's notification: the same words, once.
                self.inner.notifier.notify("Hangar: your weekly recap", &core::text(&figures, change_waits, &base));
                ("sent", true)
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
                )
            }
        };
        let _ = store.finish_recap(&key, &target, state, self.now()).await;
        if ok {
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
