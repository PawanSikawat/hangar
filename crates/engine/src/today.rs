//! The Today page (#49): what waits on the owner now, what happened since they were last here, and what
//! comes next. A pure view over records that already exist; the only state it adds is each browser
//! session's last-seen time (`authority`). Nothing here decides anything: a line is a link to an
//! existing page, or (a need) the row the Inbox shows, with its one recommended answer.
//!
//! Never silence: each source is read on its own. One that cannot be read becomes a line in the
//! sections it feeds ("couldn't read cases: ..."), and the quiet state is only ever said when every
//! source was read and nothing needs the owner.

use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use hangar_core::enums::{CaseStatus, DraftStatus, ItemStatus, Owner, Policy};
use hangar_core::needs::{Need, one_line};
use hangar_core::spec::automation::{LifecycleSpec, TriggerSpec};
use hangar_core::why::when_text;
use hangar_store::{CaseFilter, DraftFilter, ItemFilter, RunFilter};
use serde::Serialize;

use crate::{Engine, Result};

/// The most lines "Now" shows; the rest are counted and linked to the Inbox.
pub const NOW_MAX: usize = 8;
/// The most lines "Since" lists before it turns into counts per kind.
pub const SINCE_MAX_LINES: usize = 20;
/// The most rows each "since" query reads; a source that hit it says "at least".
pub const SINCE_QUERY: usize = 200;
/// The most lines "Next" shows.
pub const NEXT_MAX: usize = 12;
/// How far ahead "Next" looks for scheduled runs, and for a deadline.
pub const NEXT_HOURS: i64 = 24;
/// How far ahead "Next" looks for due items and cases about to go stale.
pub const NEXT_DAYS: i64 = 3;
/// The window "Since" covers for a browser that has never been marked as having looked.
pub const FIRST_VISIT_HOURS: i64 = 24;
/// The most rows a source for the sections below reads.
const QUERY_MAX: usize = 500;

/// One line: a thing, one sentence, one place to act.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    /// `need`, `draft`, `item`, `suggestions`, `run`, `auto_sent`, `case_closed`, `schedule`, `due`,
    /// `stale`, `deadline`.
    pub kind: &'static str,
    /// Outside text (a run's title, a case's title): the page escapes it. One plain line.
    pub title: String,
    pub detail: String,
    pub automation: Option<String>,
    /// When it happened or will, and the same in the home's time zone as a phrase ("tomorrow 09:00").
    pub at: Option<DateTime<Utc>>,
    pub when: Option<String>,
    /// The existing page the line's action opens.
    pub href: String,
    /// For a draft on the return list (#71): the deadline that puts it first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline: Option<DateTime<Utc>>,
    /// `deadline` as a phrase in the home's zone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline_when: Option<String>,
    /// For a need: the Inbox row itself, with its question and recommendation (#46).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need: Option<Need>,
    /// For a waiting draft with a countdown (#75): when it sends unless the owner stops it, or why it is paused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub countdown: Option<crate::send_after::CountdownView>,
}

/// What a source that could not be read says.
fn unreadable(what: &str, why: &str) -> String {
    format!("couldn't read {what}: {}", one_line(why, 160))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct NowSection {
    pub lines: Vec<Line>,
    /// How many more wait in the Inbox than are listed.
    pub more: usize,
    pub unreadable: Vec<String>,
}

/// A kind of news, counted (a long absence).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Count {
    pub kind: &'static str,
    pub label: &'static str,
    pub n: usize,
    /// The query hit its cap: there are at least `n`.
    pub at_least: bool,
    pub href: &'static str,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SinceSection {
    /// The lines, newest first; empty when `counts` summarises.
    pub lines: Vec<Line>,
    /// Counts per kind, instead of lines, once there are more than [`SINCE_MAX_LINES`].
    pub counts: Vec<Count>,
    /// The sources whose query hit its cap, in both modes: what is shown is then "at least", never "all".
    pub capped: Vec<Count>,
    pub total: usize,
    pub unreadable: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct NextSection {
    pub lines: Vec<Line>,
    pub more: usize,
    pub unreadable: Vec<String>,
}

/// Away mode as Today shows it (#71): while it is on, the banner; after it, the heading of the one list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AwayToday {
    /// `on` while away, `back` when the owner returned and has not looked since.
    pub state: &'static str,
    pub started_at: DateTime<Utc>,
    pub until: DateTime<Utc>,
    /// When it was or will be over, and whether the owner ended it early.
    pub over_at: DateTime<Utc>,
    pub ended_early: bool,
    pub critical_through: bool,
    /// `over_at` and `started_at` as phrases in the home's zone.
    pub over_when: String,
    pub started_when: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Today {
    /// When this was computed: what the page sends back to say it showed everything up to here.
    pub generated_at: DateTime<Utc>,
    /// Where "since you were last here" starts.
    pub since: DateTime<Utc>,
    /// `since` as a phrase in the home's zone ("yesterday 17:40").
    pub since_when: String,
    /// False for a browser that has never looked: `since` is then the default window.
    pub since_known: bool,
    pub now: NowSection,
    pub news: SinceSection,
    pub next: NextSection,
    /// "Nothing needs you. Next run: ..." Only when every source was read and nothing needs the owner.
    pub quiet: Option<String>,
    /// Away mode (#71), while it is on or when the owner has just come back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub away: Option<AwayToday>,
}

/// What each source gave: its rows, or why they could not be read.
#[derive(Debug)]
pub struct Sources {
    pub needs: Vec<Need>,
    pub drafts: std::result::Result<Vec<hangar_core::model::Draft>, String>,
    /// Drafts whose delivery is done, newest first (the Inbox's "Decided" tab).
    pub drafts_done: std::result::Result<Vec<hangar_core::model::Draft>, String>,
    pub proposals: std::result::Result<usize, String>,
    pub suggestions: std::result::Result<usize, String>,
    pub items: std::result::Result<Vec<hangar_core::model::ActionItem>, String>,
    pub runs: std::result::Result<Vec<hangar_core::model::Run>, String>,
    pub closed_cases: std::result::Result<Vec<hangar_core::model::Case>, String>,
    pub active_cases: std::result::Result<Vec<hangar_core::model::Case>, String>,
    /// Each schedule's `(automation, cron)`, if it is running (not paused), or why that is unknown.
    pub schedules: std::result::Result<Vec<(String, String)>, String>,
    /// `automation id -> stale_after_days`.
    pub stale_days: Vec<(String, u32)>,
    /// The return list (#71) puts what waits in order of deadline and urgency: the waiting drafts' deadlines, by the
    /// href of their line. `None` for the ordinary page, which keeps its order.
    pub deadlines: Option<Vec<(String, DateTime<Utc>)>>,
    /// The countdowns of waiting drafts (#75), by draft id.
    pub countdowns: std::collections::HashMap<String, crate::send_after::CountdownView>,
    /// Drafts a countdown sent that are in `drafts_done` (#75): sent because nobody stopped them.
    pub countdown_sent: std::collections::HashSet<String>,
}

fn e2s<T>(r: Result<T>) -> std::result::Result<T, String> {
    r.map_err(|e| e.to_string())
}

impl<S: crate::Scope> Engine<S> {
    /// Today for a browser whose last-seen is `last_seen`, in the home's time zone.
    pub async fn today(&self, last_seen: Option<DateTime<Utc>>) -> Today {
        self.today_in(&chrono::Local, self.now(), last_seen).await
    }

    /// Today counted from `since` (a page keeping its starting point across refreshes); `known` is whether the
    /// browser's own session has a stored last-seen, which alone decides how the page words it (#49).
    pub async fn today_since(&self, since: Option<DateTime<Utc>>, known: bool) -> Today {
        self.today_from(&chrono::Local, self.now(), since, known).await
    }

    /// [`Engine::today`] in `tz` as of `now`. The zone is the one schedules fire in (`triggers::next_fire_in`),
    /// and it decides what "today" is for a due date and how a time is written.
    pub async fn today_in<Z: TimeZone>(&self, tz: &Z, now: DateTime<Utc>, last_seen: Option<DateTime<Utc>>) -> Today
    where
        Z::Offset: std::fmt::Display,
    {
        self.today_from(tz, now, last_seen, last_seen.is_some()).await
    }

    /// [`Engine::today_in`] counted from `since` (none: the default window), saying `known` for the wording.
    pub async fn today_from<Z: TimeZone>(&self, tz: &Z, now: DateTime<Utc>, since: Option<DateTime<Utc>>, known: bool) -> Today
    where
        Z::Offset: std::fmt::Display,
    {
        let since = since.unwrap_or(now - Duration::hours(FIRST_VISIT_HOURS)).min(now);
        // Away mode (#71): while it is on, a banner; once it is over and the owner has not looked since, the same
        // list counts from the moment they left, and what waits is put in order of deadline and urgency.
        let stored = self.away_state().ok().flatten();
        let back = stored.clone().filter(|a| !a.is_on(now) && a.over_at() > since);
        let from = back.as_ref().map_or(since, |a| since.min(a.started_at));
        let mut src = self.today_sources(from).await;
        if back.is_some() {
            src.deadlines = Some(self.waiting_deadlines().await);
        }
        let mut today = build(&src, tz, now, from, known);
        let phrase = |t: DateTime<Utc>| hangar_core::why::since_text(&t.with_timezone(tz), &now.with_timezone(tz));
        today.away = stored.filter(|a| a.is_on(now) || back.is_some()).map(|a| AwayToday {
            state: if a.is_on(now) { "on" } else { "back" },
            started_at: a.started_at,
            until: a.until,
            over_at: a.over_at(),
            ended_early: a.ended_at.is_some_and(|e| e < a.until),
            critical_through: a.critical_through,
            over_when: if a.is_on(now) { when_text(&a.until.with_timezone(tz), &now.with_timezone(tz)) } else { phrase(a.over_at()) },
            started_when: phrase(a.started_at),
        });
        today
    }

    /// Each waiting draft's deadline, by the href of its line on Today.
    async fn waiting_deadlines(&self) -> Vec<(String, DateTime<Utc>)> {
        let waiting =
            DraftFilter { statuses: vec![DraftStatus::Pending], limit: Some(crate::overview::INBOX_DRAFTS), ..Default::default() };
        let mut out = Vec::new();
        for d in self.store().list_drafts(waiting).await.unwrap_or_default() {
            if let Some(at) = self.draft_deadline(&d).await {
                out.push((format!("#/inbox/{}", d.id), at));
            }
        }
        out
    }

    /// The owner has looked at Today up to `through` in the browser holding `token` (#49). Refused when a "since"
    /// source cannot be read now: what the page showed may then have been missing news, and marking it seen would
    /// lose that news for good. The page does not send it in that case either; this is the guard that holds.
    pub async fn mark_today_seen(&self, token: &str, through: DateTime<Utc>) -> Result<DateTime<Utc>> {
        let now = self.today_since(None, false).await;
        if let Some(why) = now.news.unreadable.first() {
            return Err(crate::EngineError::Conflict(format!("not marked as seen: {why}")));
        }
        crate::authority::mark_seen(self.layout().root(), token, through)
            .ok_or_else(|| crate::EngineError::Invalid("no session to note it on".into()))
    }

    async fn today_sources(&self, since: DateTime<Utc>) -> Sources {
        let reg = self.registry();
        let store = self.store();
        let waiting = DraftFilter {
            statuses: vec![DraftStatus::Pending, DraftStatus::Sending, DraftStatus::Failed],
            limit: Some(crate::overview::INBOX_DRAFTS),
            ..Default::default()
        };
        // What the owner snoozed (#50) is not "now": `needs` already leaves it out, and so do these.
        let away = self.snoozed_keys().await;
        let schedules = async {
            let paused_all = store.paused_all().await.map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            for a in reg.automations.values().filter(|a| a.spec.enabled && !paused_all) {
                if let TriggerSpec::Schedule { cron, .. } = &a.spec.trigger {
                    if !store.trigger_state(&a.id).await.map_err(|e| e.to_string())?.paused {
                        out.push((a.id.clone(), cron.clone()));
                    }
                }
            }
            Ok(out)
        };
        // Sent because nobody stopped them (#75): their policy is still `approve`, so they are found by their countdown.
        let mut countdown_sent = std::collections::HashSet::new();
        let mut done_extra = Vec::new();
        for id in store.countdown_sent_since(since).await.unwrap_or_default() {
            if let Ok(d) = store.get_draft(&id).await {
                if matches!(d.status, DraftStatus::Sent | DraftStatus::Drafted) && d.decided_at.is_some_and(|t| t > since) {
                    countdown_sent.insert(id);
                    done_extra.push(d);
                }
            }
        }
        let mut countdowns = std::collections::HashMap::new();
        for (d, v) in self.live_countdown_views().await {
            countdowns.insert(d.id, v);
        }
        Sources {
            deadlines: None,
            countdowns,
            countdown_sent,
            needs: self.needs().await,
            drafts: match store.list_drafts(waiting).await {
                Ok(v) => Ok(self.awake_drafts(v).await),
                Err(e) => Err(e.to_string()),
            },
            drafts_done: e2s(store
                .list_drafts(DraftFilter {
                    statuses: vec![DraftStatus::Sent, DraftStatus::Drafted],
                    decided_after: Some(since),
                    policy: Some(Policy::Auto),
                    shadow: Some(false),
                    limit: Some(SINCE_QUERY),
                    ..Default::default()
                })
                .await
                .map_err(Into::into))
            .map(|mut v: Vec<hangar_core::model::Draft>| {
                v.extend(done_extra);
                v.sort_by_key(|d| std::cmp::Reverse(d.decided_at));
                v
            }),
            proposals: e2s(store
                .proposals(None, &[hangar_core::analyse::ProposalStatus::Pending])
                .await
                .map(|v| v.len())
                .map_err(Into::into)),
            suggestions: e2s(store
                .suggestions(None, &[hangar_core::tune::SuggestionStatus::Pending])
                .await
                .map(|v| v.iter().filter(|s| !away.contains(&crate::snooze::key("suggestion", &s.id))).count())
                .map_err(Into::into)),
            items: e2s(store.list_items(ItemFilter { limit: Some(QUERY_MAX), ..ItemFilter::unresolved() }).await.map_err(Into::into)),
            runs: e2s(store
                .list_runs(RunFilter { finished_after: Some(since), limit: Some(SINCE_QUERY), ..Default::default() })
                .await
                .map_err(Into::into)),
            closed_cases: e2s(store
                .list_cases(CaseFilter {
                    status: Some(CaseStatus::Closed),
                    closed_after: Some(since),
                    limit: Some(SINCE_QUERY),
                    ..Default::default()
                })
                .await
                .map_err(Into::into)),
            active_cases: e2s(store
                .list_cases(CaseFilter { status: Some(CaseStatus::Active), limit: Some(QUERY_MAX), ..Default::default() })
                .await
                .map_err(Into::into)),
            schedules: schedules.await,
            stale_days: reg
                .automations
                .values()
                .filter_map(|a| match &a.spec.lifecycle {
                    Some(LifecycleSpec::Case(l)) => l.stale_after_days.map(|d| (a.id.clone(), d)),
                    _ => None,
                })
                .collect(),
        }
    }
}

/// Today from what was read. Pure: the clock and the zone are arguments.
pub fn build<Z: TimeZone>(src: &Sources, tz: &Z, now: DateTime<Utc>, since: DateTime<Utc>, since_known: bool) -> Today
where
    Z::Offset: std::fmt::Display,
{
    let today: NaiveDate = now.with_timezone(tz).date_naive();
    let phrase = |t: DateTime<Utc>| when_text(&t.with_timezone(tz), &now.with_timezone(tz));
    let past = |t: DateTime<Utc>| hangar_core::why::since_text(&t.with_timezone(tz), &now.with_timezone(tz));
    let line =
        |kind, title: &str, detail: String, automation: Option<&str>, at: Option<DateTime<Utc>>, when: Option<String>, href: String| Line {
            kind,
            title: one_line(title, 160),
            detail,
            automation: automation.map(String::from),
            at,
            when,
            href,
            deadline: None,
            deadline_when: None,
            need: None,
            countdown: None,
        };

    // ---- Now: the Inbox's rows, then overdue items ----
    let mut now_s = NowSection::default();
    let mut rows: Vec<Line> = src
        .needs
        .iter()
        .map(|n| Line {
            need: Some(n.clone()),
            ..line("need", &n.title, n.detail.clone(), n.automation.as_deref(), n.since, n.since.map(&past), format!("#/inbox/{}", n.key))
        })
        .collect();
    match &src.drafts {
        Ok(drafts) => rows.extend(drafts.iter().filter(|d| d.status != DraftStatus::Failed || d.nothing_sent).map(|d| Line {
            countdown: src.countdowns.get(&d.id).cloned(),
            ..line(
                "draft",
                d.subject.as_deref().unwrap_or(&d.action),
                format!("{} draft waiting", d.action),
                Some(&d.automation_id),
                Some(d.created_at),
                Some(past(d.created_at)),
                format!("#/inbox/{}", d.id),
            )
        })),
        Err(e) => now_s.unreadable.push(unreadable("drafts", e)),
    }
    let mut waiting = 0;
    for (what, r) in [("rule proposals", &src.proposals), ("suggested settings", &src.suggestions)] {
        match r {
            Ok(n) => waiting += n,
            Err(e) => now_s.unreadable.push(unreadable(what, e)),
        }
    }
    if waiting > 0 {
        rows.push(line(
            "suggestions",
            &format!("{waiting} suggested change(s) to review"),
            "rules and settings Hangar proposes".into(),
            None,
            None,
            None,
            "#/inbox".into(),
        ));
    }
    match &src.items {
        Ok(items) => {
            let mut overdue: Vec<_> = items.iter().filter(|i| i.owner == Owner::Me && i.due.is_some_and(|d| d < today)).collect();
            overdue.sort_by_key(|i| i.due);
            rows.extend(overdue.into_iter().map(|i| {
                line(
                    "item",
                    &i.title,
                    format!("overdue since {}", i.due.map_or_else(String::new, |d| d.to_string())),
                    i.automation_id.as_deref(),
                    None,
                    None,
                    format!("#/items/{}", i.id),
                )
            }));
        }
        Err(e) => now_s.unreadable.push(unreadable("action items", e)),
    }
    // The return list (#71): what has a deadline first, soonest first, then what is critical, then the Inbox's own order.
    if let Some(deadlines) = &src.deadlines {
        for r in &mut rows {
            r.deadline = deadlines.iter().find(|(h, _)| *h == r.href).map(|(_, at)| *at);
            r.deadline_when = r.deadline.map(&phrase);
        }
        rows.sort_by_key(|r| (r.deadline.is_none(), r.deadline, !r.need.as_ref().is_some_and(|n| n.critical)));
    }
    now_s.more = rows.len().saturating_sub(NOW_MAX);
    rows.truncate(NOW_MAX);
    now_s.lines = rows;

    // ---- Since: what ended or went out on its own ----
    let mut news = SinceSection::default();
    let mut found: Vec<(DateTime<Utc>, Line)> = Vec::new();
    let mut counts: Vec<Count> = Vec::new();
    let mut count = |kind, label, href, rows: &[(DateTime<Utc>, Line)], read: usize| {
        counts.push(Count { kind, label, n: rows.len(), at_least: read >= SINCE_QUERY, href });
    };
    match &src.runs {
        Ok(runs) => {
            let rows: Vec<_> = runs
                .iter()
                .filter_map(|r| r.finished_at.filter(|t| *t > since && r.status.is_terminal()).map(|t| (t, r)))
                .map(|(t, r)| {
                    (
                        t,
                        line(
                            "run",
                            &r.title,
                            r.status.to_string(),
                            Some(&r.automation_id),
                            Some(t),
                            Some(past(t)),
                            format!("#/runs/{}", r.id),
                        ),
                    )
                })
                .collect();
            count("run", "runs ended", "#/runs", &rows, runs.len());
            found.extend(rows);
        }
        Err(e) => news.unreadable.push(unreadable("runs", e)),
    }
    // Drafts that went out on their own: the policy was `auto` and the delivery is done. They are read
    // as the Inbox's "Decided" tab reads them.
    match decided_auto(src) {
        Ok((drafts, read)) => {
            let rows: Vec<_> = drafts
                .iter()
                .filter_map(|d| d.decided_at.filter(|t| *t > since).map(|t| (t, d)))
                .map(|(t, d)| {
                    (
                        t,
                        line(
                            "auto_sent",
                            d.subject.as_deref().unwrap_or(&d.action),
                            if src.countdown_sent.contains(&d.id) {
                                format!("{} sent because nobody stopped it", d.action)
                            } else {
                                format!("{} sent on its own", d.action)
                            },
                            Some(&d.automation_id),
                            Some(t),
                            Some(past(t)),
                            format!("#/inbox/{}?show=decided", d.id),
                        ),
                    )
                })
                .collect();
            count("auto_sent", "drafts sent on their own", "#/inbox?show=decided", &rows, read);
            found.extend(rows);
        }
        Err(e) => news.unreadable.push(unreadable("drafts sent on their own", &e)),
    }
    match &src.closed_cases {
        Ok(cases) => {
            let rows: Vec<_> = cases
                .iter()
                .filter_map(|c| c.closed.as_ref().filter(|x| x.at > since).map(|x| (x.at, c, x)))
                .map(|(t, c, x)| {
                    (
                        t,
                        line(
                            "case_closed",
                            &c.title,
                            format!("closed by {}", x.by),
                            Some(&c.automation_id),
                            Some(t),
                            Some(past(t)),
                            format!("#/cases/{}", c.id),
                        ),
                    )
                })
                .collect();
            count("case_closed", "cases closed", "#/runs", &rows, cases.len());
            found.extend(rows);
        }
        Err(e) => news.unreadable.push(unreadable("cases", e)),
    }
    found.sort_by_key(|a| std::cmp::Reverse(a.0));
    // The return list (#71) tells what went out on its own first, then what ended, then runs; newest first within each.
    if src.deadlines.is_some() {
        let rank = |k: &str| match k {
            "auto_sent" => 0,
            "case_closed" => 1,
            _ => 2,
        };
        found.sort_by_key(|(t, l)| (rank(l.kind), std::cmp::Reverse(*t)));
    }
    news.total = found.len();
    if found.len() > SINCE_MAX_LINES {
        // A source that hit its cap stays, whatever it matched: it is "at least", never nothing.
        news.counts = counts.iter().filter(|c| c.n > 0 || c.at_least).cloned().collect();
    } else {
        news.lines = found.into_iter().map(|(_, l)| l).collect();
    }

    news.capped = counts.into_iter().filter(|c| c.at_least).collect();

    // ---- Next: scheduled runs, what is due, what is about to go stale ----
    let mut next_s = NextSection::default();
    let mut coming: Vec<(DateTime<Utc>, Line)> = Vec::new();
    let mut first_run: Option<(DateTime<Utc>, String)> = None;
    match &src.schedules {
        Ok(list) => {
            for (id, cron) in list {
                let Some(t) = crate::triggers::next_fire_in(tz, cron, now) else { continue };
                if first_run.as_ref().is_none_or(|(f, _)| t < *f) {
                    first_run = Some((t, id.clone()));
                }
                if t <= now + Duration::hours(NEXT_HOURS) {
                    coming.push((
                        t,
                        line("schedule", id, "scheduled run".into(), Some(id), Some(t), Some(phrase(t)), format!("#/automations/{id}")),
                    ));
                }
            }
        }
        Err(e) => next_s.unreadable.push(unreadable("schedules", e)),
    }
    match &src.items {
        Ok(items) => {
            for i in items.iter().filter(|i| i.owner == Owner::Me && i.status != ItemStatus::Blocked) {
                let Some(due) = i.due.filter(|d| *d >= today && *d <= today + Duration::days(NEXT_DAYS)) else { continue };
                let at = tz
                    .from_local_datetime(&due.and_hms_opt(23, 59, 0).unwrap_or_default())
                    .earliest()
                    .map_or(now, |t| t.with_timezone(&Utc));
                let word = match (due - today).num_days() {
                    0 => "today".to_string(),
                    1 => "tomorrow".to_string(),
                    n => format!("in {n} days"),
                };
                coming.push((
                    at,
                    line(
                        "due",
                        &i.title,
                        format!("due {word}"),
                        i.automation_id.as_deref(),
                        Some(at),
                        Some(word),
                        format!("#/items/{}", i.id),
                    ),
                ));
            }
        }
        Err(e) => next_s.unreadable.push(unreadable("action items", e)),
    }
    match &src.active_cases {
        Ok(cases) => {
            for c in cases {
                if let Some(d) = c.deadline.as_ref().filter(|d| d.at > now && d.at <= now + Duration::hours(NEXT_HOURS * 2)) {
                    coming.push((
                        d.at,
                        line(
                            "deadline",
                            &c.title,
                            format!("deadline: {}", one_line(&d.what, 80)),
                            Some(&c.automation_id),
                            Some(d.at),
                            Some(phrase(d.at)),
                            format!("#/cases/{}", c.id),
                        ),
                    ));
                }
                let Some((_, days)) = src.stale_days.iter().find(|(id, _)| *id == c.automation_id) else { continue };
                let stale_at = c.updated_at + Duration::days(i64::from(*days));
                if stale_at > now && stale_at <= now + Duration::days(NEXT_DAYS) {
                    coming.push((
                        stale_at,
                        line(
                            "stale",
                            &c.title,
                            "untouched, about to go stale".into(),
                            Some(&c.automation_id),
                            Some(stale_at),
                            Some(phrase(stale_at)),
                            format!("#/cases/{}", c.id),
                        ),
                    ));
                }
            }
        }
        Err(e) => next_s.unreadable.push(unreadable("cases", e)),
    }
    coming.sort_by_key(|(t, l)| (*t, l.title.clone()));
    next_s.more = coming.len().saturating_sub(NEXT_MAX);
    next_s.lines = coming.into_iter().take(NEXT_MAX).map(|(_, l)| l).collect();

    // ---- The quiet state: only when every source was read and nothing needs the owner ----
    let all_read = now_s.unreadable.is_empty() && news.unreadable.is_empty() && next_s.unreadable.is_empty();
    let quiet = (all_read && now_s.lines.is_empty()).then(|| match first_run {
        Some((t, id)) => format!("Nothing needs you. Next run: {id} at {}.", phrase(t)),
        None => "Nothing needs you.".to_string(),
    });
    Today { generated_at: now, since, since_when: past(since), since_known, now: now_s, news, next: next_s, quiet, away: None }
}

/// The delivered drafts that went out on their own (policy `auto`, not a shadow), and how many rows were read.
fn decided_auto(src: &Sources) -> std::result::Result<(Vec<hangar_core::model::Draft>, usize), String> {
    src.drafts_done.as_ref().map_err(Clone::clone).map(|d| {
        let read = d.len();
        (
            d.iter()
                .filter(|d| {
                    (d.policy == Policy::Auto || src.countdown_sent.contains(&d.id))
                        && !d.shadow
                        && matches!(d.status, DraftStatus::Sent | DraftStatus::Drafted)
                })
                .cloned()
                .collect(),
            read,
        )
    })
}
