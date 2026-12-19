//! Why an automation does (not) run (#29): the facts Hangar already records,
//! turned into one line, in the order the scheduler and `start_run` apply
//! them. Two questions are kept apart: whether it fires **on its own**
//! (`enabled`, the owner's pause and "everything paused" stop only that), and
//! whether **Run** works (a hold, a budget, a full disk refuse it too). A
//! failing health check stops neither: the run is made, then blocked, so the
//! line says both. Text here is Hangar's own; labels come from definitions,
//! and no program's output is ever put in a line.

use chrono::{DateTime, Datelike, TimeZone};
use serde::Serialize;

use crate::enums::{CatchUp, EventOutcome};

/// How the automation is started.
#[derive(Debug, Clone, PartialEq)]
pub enum Trigger {
    Manual,
    Schedule {
        /// `describe_cron`'s words for it.
        every: String,
        catch_up: CatchUp,
        /// `when_text` of the next tick; `None`: it never fires again.
        next: Option<String>,
    },
    Event {
        interval_secs: u64,
        /// `since_text` of when its source began failing.
        failing_since: Option<String>,
        /// What happened to the newest event.
        last_event: Option<EventOutcome>,
    },
}

/// What Hangar knows about one automation right now.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub loads: bool,
    pub enabled: bool,
    pub paused_all: bool,
    pub paused: bool,
    /// The run it is held for.
    pub held_run: Option<String>,
    /// Why runs wait for disk space, in Hangar's words.
    pub disk: Option<String>,
    /// A budget cap reached, in Hangar's words (which cap, where to raise it).
    pub budget: Option<String>,
    /// Labels of the health checks failing as of the last check.
    pub blocking: Vec<String>,
    /// Whether its health has been checked since the last change: until
    /// then nothing is known about what would block a run.
    pub checked: bool,
    pub trigger: Trigger,
}

/// What the line's button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    /// Resume this automation.
    Resume,
    /// Resume everything.
    ResumeAll,
    /// Check its health again.
    Check,
    /// Poll its event source now.
    Poll,
}

/// How the line looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    /// It runs.
    Ok,
    /// Neither: it waits for Run.
    Plain,
    /// It does not fire on its own, by the owner's choice.
    Warn,
    /// Something stops or blocks it.
    Bad,
}

/// One reason, as shown.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reason {
    pub line: String,
    pub tone: Tone,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub act: Option<Act>,
    /// A page that deals with it (the run that tripped, Health).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
}

/// The answer: the first reason, and the others.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Why {
    /// It will not run on its own now (or, for a manual one, Run is refused).
    pub quiet: bool,
    #[serde(flatten)]
    pub first: Reason,
    pub more: Vec<String>,
}

fn reason(line: impl Into<String>, tone: Tone, act: Option<Act>, href: Option<String>) -> Reason {
    Reason { line: line.into(), tone, act, href }
}

/// What happens to the ticks a schedule misses while it is stopped.
fn catch_up_note(trigger: &Trigger) -> &'static str {
    match trigger {
        Trigger::Schedule { catch_up: CatchUp::Latest, .. } => " When it fires again, it runs once for the ticks it missed.",
        Trigger::Schedule { catch_up: CatchUp::All, .. } => " When it fires again, it runs each tick it missed (at most 10).",
        Trigger::Schedule { catch_up: CatchUp::Skip, .. } => " Ticks it misses are skipped.",
        _ => "",
    }
}

/// Every reason it does not run now, first first.
fn stops(f: &Facts) -> Vec<Reason> {
    let manual = matches!(f.trigger, Trigger::Manual);
    let note = catch_up_note(&f.trigger);
    let mut out = Vec::new();
    if !f.loads {
        out.push(reason("It does not run: its definition does not load.", Tone::Bad, None, None));
        return out;
    }
    if f.paused_all && !manual {
        out.push(reason(
            format!("Everything is paused: schedules and event sources do not fire. Run still works.{note}"),
            Tone::Warn,
            Some(Act::ResumeAll),
            None,
        ));
    }
    if let Some(disk) = &f.disk {
        out.push(reason(format!("{disk} Nothing starts, Run included.{note}"), Tone::Bad, None, Some("#/health".into())));
    }
    if !f.enabled && !manual {
        out.push(reason(
            format!("It is turned off (enabled: false in its file): it does not fire on its own. Run still works.{note}"),
            Tone::Warn,
            None,
            None,
        ));
    }
    if let Some(run) = &f.held_run {
        out.push(reason(
            format!("It is held: a run showed signs of prompt injection. Nothing it triggers runs, and Run is refused.{note}"),
            Tone::Bad,
            None,
            Some(format!("#/runs/{run}")),
        ));
    }
    if f.paused && !manual {
        out.push(reason(
            format!("You paused it: it does not fire on its own. Run still works.{note}"),
            Tone::Warn,
            Some(Act::Resume),
            None,
        ));
    }
    if let Some(budget) = &f.budget {
        out.push(reason(format!("{budget} Until then it does not fire, and Run is refused.{note}"), Tone::Bad, None, None));
    }
    out
}

/// When it runs, if nothing stops it; health not yet checked is said, never
/// taken for "nothing fails".
fn runs(f: &Facts) -> Reason {
    let mut r = runs_checked(f);
    if !f.checked && r.tone == Tone::Ok {
        r.line.push_str(" Its health has not been checked since the last change.");
        r.tone = Tone::Plain;
        r.act = Some(Act::Check);
    }
    r
}

fn runs_checked(f: &Facts) -> Reason {
    let blocked = (!f.blocking.is_empty()).then(|| format!("{} (as of the last check)", f.blocking.join("; ")));
    match (&f.trigger, blocked) {
        (Trigger::Manual, Some(b)) => reason(format!("Run will be blocked before it starts: {b}."), Tone::Bad, Some(Act::Check), None),
        (Trigger::Manual, None) => reason("It runs only when you press Run.", Tone::Plain, None, None),
        (Trigger::Schedule { next: None, .. }, _) => reason("Its schedule fires no more.", Tone::Warn, None, None),
        (Trigger::Schedule { next: Some(when), every, .. }, Some(b)) => {
            reason(format!("Next run: {when} ({every}), but it will be blocked before it starts: {b}."), Tone::Bad, Some(Act::Check), None)
        }
        (Trigger::Schedule { next: Some(when), every, .. }, None) => reason(format!("Next run: {when} ({every})."), Tone::Ok, None, None),
        (Trigger::Event { failing_since: Some(since), .. }, blocked) => {
            let and =
                blocked.map(|b| format!(" When it works again, its runs will be blocked before they start: {b}.")).unwrap_or_default();
            reason(format!("Its event source has failed since {since}; Hangar keeps trying.{and}"), Tone::Bad, Some(Act::Poll), None)
        }
        (Trigger::Event { interval_secs, last_event, .. }, blocked) => {
            let last = match last_event {
                Some(EventOutcome::Ignored) => " The last event was ignored: it matched no rule.",
                Some(EventOutcome::Skipped) => " The last event was skipped: its case is closed, or updates are ignored.",
                Some(EventOutcome::Seeded) => " The events already there on the first check were remembered, not run.",
                _ => "",
            };
            match blocked {
                Some(b) => reason(
                    format!("When an event comes, its run will be blocked before it starts: {b}."),
                    Tone::Bad,
                    Some(Act::Check),
                    None,
                ),
                None => reason(format!("It checks its source {}.{last}", every_secs(*interval_secs)), Tone::Ok, None, None),
            }
        }
    }
}

/// Why it does (not) run: the first reason, then the others.
pub fn explain(f: &Facts) -> Why {
    let mut stops = stops(f);
    if stops.is_empty() {
        return Why { quiet: false, first: runs(f), more: vec![] };
    }
    let first = stops.remove(0);
    Why { quiet: true, first, more: stops.into_iter().map(|r| r.line).collect() }
}

/// "every 5 minutes", "every hour".
pub fn every_secs(secs: u64) -> String {
    match secs.max(1) {
        s if s % 3600 == 0 => match s / 3600 {
            1 => "every hour".into(),
            h => format!("every {h} hours"),
        },
        s if s % 60 == 0 => match s / 60 {
            1 => "every minute".into(),
            m => format!("every {m} minutes"),
        },
        1 => "every second".into(),
        s => format!("every {s} seconds"),
    }
}

/// When a future time falls, from `now` in the same zone, by calendar day
/// (never by adding 24 hours, so a DST change cannot shift "tomorrow").
pub fn when_text<Z: TimeZone>(at: &DateTime<Z>, now: &DateTime<Z>) -> String
where
    Z::Offset: std::fmt::Display,
{
    let days = (at.date_naive() - now.date_naive()).num_days();
    let time = at.format("%H:%M");
    match days {
        i64::MIN..=0 => format!("today {time}"),
        1 => format!("tomorrow {time}"),
        2..=6 => format!("{} {time}", at.format("%A")),
        _ if at.year() == now.year() => format!("{} {time}", at.format("%-d %b")),
        _ => format!("{} {time}", at.format("%-d %b %Y")),
    }
}

/// When a past time fell, from `now` in the same zone.
pub fn since_text<Z: TimeZone>(at: &DateTime<Z>, now: &DateTime<Z>) -> String
where
    Z::Offset: std::fmt::Display,
{
    let days = (now.date_naive() - at.date_naive()).num_days();
    let time = at.format("%H:%M");
    match days {
        i64::MIN..=0 => format!("today {time}"),
        1 => format!("yesterday {time}"),
        _ if at.year() == now.year() => format!("{} {time}", at.format("%-d %b")),
        _ => format!("{} {time}", at.format("%-d %b %Y")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn facts(trigger: Trigger) -> Facts {
        Facts {
            loads: true,
            enabled: true,
            paused_all: false,
            paused: false,
            held_run: None,
            disk: None,
            budget: None,
            blocking: vec![],
            checked: true,
            trigger,
        }
    }

    fn schedule(catch_up: CatchUp) -> Trigger {
        Trigger::Schedule { every: "every hour".into(), catch_up, next: Some("today 14:00".into()) }
    }

    fn event() -> Trigger {
        Trigger::Event { interval_secs: 300, failing_since: None, last_event: None }
    }

    #[test]
    fn it_runs_next_or_on_its_source_or_by_hand() {
        let w = explain(&facts(schedule(CatchUp::Latest)));
        assert_eq!((w.quiet, w.first.tone, w.first.line.as_str()), (false, Tone::Ok, "Next run: today 14:00 (every hour)."));
        assert!(w.more.is_empty());
        let w = explain(&facts(Trigger::Manual));
        assert_eq!((w.first.tone, w.first.line.as_str()), (Tone::Plain, "It runs only when you press Run."));
        let w = explain(&facts(event()));
        assert_eq!(w.first.line, "It checks its source every 5 minutes.");
        let w = explain(&facts(Trigger::Schedule { every: "x".into(), catch_up: CatchUp::Latest, next: None }));
        assert_eq!((w.first.tone, w.first.line.as_str()), (Tone::Warn, "Its schedule fires no more."));
        for (outcome, says) in [
            (EventOutcome::Ignored, "it matched no rule"),
            (EventOutcome::Skipped, "its case is closed"),
            (EventOutcome::Seeded, "remembered, not run"),
        ] {
            let w = explain(&facts(Trigger::Event { interval_secs: 3600, failing_since: None, last_event: Some(outcome) }));
            assert!(w.first.line.starts_with("It checks its source every hour.") && w.first.line.contains(says), "{}", w.first.line);
        }
        let w = explain(&facts(Trigger::Event { interval_secs: 60, failing_since: None, last_event: Some(EventOutcome::Ran) }));
        assert_eq!(w.first.line, "It checks its source every minute.");
    }

    #[test]
    fn failing_checks_block_the_run_it_still_makes() {
        let mut f = facts(schedule(CatchUp::Latest));
        f.blocking = vec!["Program jq".into(), "GitHub login".into()];
        let w = explain(&f);
        assert!(!w.quiet, "it fires; the run is blocked");
        assert_eq!(
            w.first.line,
            "Next run: today 14:00 (every hour), but it will be blocked before it starts: Program jq; GitHub login (as of the last check)."
        );
        assert_eq!((w.first.tone, w.first.act), (Tone::Bad, Some(Act::Check)));
        f.trigger = Trigger::Manual;
        assert!(explain(&f).first.line.starts_with("Run will be blocked before it starts: Program jq"));
        f.trigger = event();
        assert!(explain(&f).first.line.starts_with("When an event comes, its run will be blocked"));
        f.trigger = Trigger::Event { interval_secs: 300, failing_since: Some("today 09:00".into()), last_event: None };
        let w = explain(&f);
        assert!(
            w.first.line.starts_with(
                "Its event source has failed since today 09:00; Hangar keeps trying. When it works again, its runs will be blocked"
            ),
            "{}",
            w.first.line
        );
        assert_eq!(w.first.act, Some(Act::Poll));
        f.blocking.clear();
        assert_eq!(explain(&f).first.line, "Its event source has failed since today 09:00; Hangar keeps trying.");
    }

    #[test]
    fn health_not_checked_yet_is_said() {
        let mut f = facts(schedule(CatchUp::Latest));
        f.checked = false;
        let w = explain(&f);
        assert_eq!(w.first.line, "Next run: today 14:00 (every hour). Its health has not been checked since the last change.");
        assert_eq!((w.first.tone, w.first.act), (Tone::Plain, Some(Act::Check)));
        f.trigger = Trigger::Manual;
        assert_eq!(explain(&f).first.line, "It runs only when you press Run.", "a manual one says nothing it does not know");
    }

    #[test]
    fn stops_come_in_the_schedulers_order_and_the_rest_are_listed() {
        let mut f = facts(schedule(CatchUp::Latest));
        f.paused = true;
        f.held_run = Some("r1".into());
        f.budget = Some("Budget reached: ci-watch spent $30.00 of $30.00 this month.".into());
        let w = explain(&f);
        assert!(w.quiet);
        assert!(w.first.line.starts_with("It is held: a run showed signs of prompt injection."), "{}", w.first.line);
        assert!(w.first.line.ends_with("When it fires again, it runs once for the ticks it missed."));
        assert_eq!(w.first.href.as_deref(), Some("#/runs/r1"));
        assert_eq!(w.more.len(), 2);
        assert!(w.more[0].starts_with("You paused it") && w.more[1].starts_with("Budget reached"));

        f.paused_all = true;
        f.disk = Some("The disk is nearly full.".into());
        f.enabled = false;
        let w = explain(&f);
        assert!(w.first.line.starts_with("Everything is paused"), "{}", w.first.line);
        assert_eq!(w.first.act, Some(Act::ResumeAll));
        assert!(w.more[0].starts_with("The disk is nearly full. Nothing starts, Run included."));
        assert!(w.more[1].starts_with("It is turned off"));

        let mut f = facts(schedule(CatchUp::Skip));
        f.paused = true;
        let w = explain(&f);
        assert_eq!((w.first.act, w.first.tone), (Some(Act::Resume), Tone::Warn));
        assert!(w.first.line.ends_with("Ticks it misses are skipped."));
        f.trigger = schedule(CatchUp::All);
        assert!(explain(&f).first.line.ends_with("(at most 10)."));

        let mut f = facts(schedule(CatchUp::Latest));
        f.loads = false;
        f.paused = true;
        let w = explain(&f);
        assert_eq!((w.first.line.as_str(), w.more.len()), ("It does not run: its definition does not load.", 0));
    }

    #[test]
    fn a_manual_one_is_never_paused_but_run_can_be_refused() {
        let mut f = facts(Trigger::Manual);
        f.paused = true;
        f.paused_all = true;
        f.enabled = false;
        assert_eq!(explain(&f).first.line, "It runs only when you press Run.", "pausing stops firing, which a manual one never does");
        f.budget = Some("Budget reached: this home spent $50.00 of $50.00 this month.".into());
        let w = explain(&f);
        assert!(w.quiet);
        assert_eq!(
            w.first.line,
            "Budget reached: this home spent $50.00 of $50.00 this month. Until then it does not fire, and Run is refused."
        );
    }

    #[test]
    fn times_by_calendar_day() {
        let z = FixedOffset::east_opt(5 * 3600 + 1800).expect("zone");
        let now = z.with_ymd_and_hms(2026, 12, 19, 23, 30, 0).single().expect("now");
        let at = |d, h, m| z.with_ymd_and_hms(2026, 12, d, h, m, 0).single().expect("at");
        assert_eq!(when_text(&at(19, 23, 45), &now), "today 23:45");
        assert_eq!(when_text(&at(20, 0, 15), &now), "tomorrow 00:15", "a calendar day, not 24 hours");
        assert_eq!(when_text(&at(22, 9, 0), &now), "Tuesday 09:00");
        assert_eq!(when_text(&at(31, 9, 0), &now), "31 Dec 09:00");
        let next_year = z.with_ymd_and_hms(2027, 1, 4, 9, 0, 0).single().expect("next year");
        assert_eq!(when_text(&next_year, &now), "4 Jan 2027 09:00");
        assert_eq!(since_text(&at(19, 9, 5), &now), "today 09:05");
        assert_eq!(since_text(&at(18, 9, 5), &now), "yesterday 09:05");
        assert_eq!(since_text(&at(2, 9, 5), &now), "2 Dec 09:05");
        let last_year = z.with_ymd_and_hms(2025, 12, 30, 9, 0, 0).single().expect("last year");
        assert_eq!(since_text(&last_year, &now), "30 Dec 2025 09:00");
        assert_eq!(every_secs(30), "every 30 seconds");
        assert_eq!(every_secs(1), "every second");
        assert_eq!(every_secs(0), "every second");
        assert_eq!(every_secs(90), "every 90 seconds", "never rounded");
        assert_eq!(every_secs(3660), "every 61 minutes");
        assert_eq!(every_secs(7200), "every 2 hours");
        assert_eq!(every_secs(600), "every 10 minutes");
        let j = serde_json::to_value(explain(&facts(Trigger::Manual))).expect("json");
        assert_eq!((j["tone"].as_str(), j["quiet"].as_bool(), j.get("act")), (Some("plain"), Some(false), None));
    }
}
