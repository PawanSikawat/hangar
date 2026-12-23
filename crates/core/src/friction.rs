//! The friction log's vocabulary (#41): what one recorded event may hold, and
//! the pure summaries computed from events.
//!
//! **No content, enforced by the type.** An [`Event`] has a closed set of
//! fields: kinds and buckets from closed lists, [`Tag`]s (ids: at most 64
//! characters from `[A-Za-z0-9._:#-]`, so no sentence fits), counts, durations,
//! a session id and two clocks. There is no free-text field, and
//! [`Event::FIELDS`] lists them all (a test keeps the list true). Nothing here
//! does I/O, and nothing here can reach a network.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::str_enum;

/// Events older than this many days are pruned.
pub const RETENTION_DAYS: i64 = 180;
/// The log's own size cap: past this many events the oldest go first.
pub const MAX_EVENTS: usize = 200_000;
/// The most events one batch from the page may hold.
pub const MAX_BATCH: usize = 100;
/// Gaps in a session longer than this end a sitting.
pub const SITTING_GAP_SECS: i64 = 30 * 60;
/// How many weeks the trend covers.
pub const TREND_WEEKS: usize = 8;

/// An id: a button, page, dialog, channel, error kind or suggestion family
/// (`inbox.approve`), an entity id, a session id. Never text.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(try_from = "String", into = "String")]
pub struct Tag(String);

/// A string that is not an id.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not an id: use 1 to 64 letters, digits and . _ : # -")]
pub struct NotATag(String);

impl Tag {
    /// The longest id.
    pub const MAX: usize = 64;

    pub fn new(s: &str) -> Result<Tag, NotATag> {
        let ok = !s.is_empty()
            && s.len() <= Self::MAX
            && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '#' | '-'));
        if ok { Ok(Tag(s.to_string())) } else { Err(NotATag(s.chars().take(20).collect())) }
    }

    /// A new random id: `prefix` (a short fixed word) and twelve random hex digits.
    pub fn fresh(prefix: &str) -> Tag {
        Tag(format!("{prefix}-{}", &crate::model::new_id()[20..]))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Tag {
    type Error = NotATag;
    fn try_from(s: String) -> Result<Self, NotATag> {
        Tag::new(&s)
    }
}

impl From<Tag> for String {
    fn from(t: Tag) -> String {
        t.0
    }
}

str_enum! {
    /// What happened. The page may post only the kinds [`Kind::from_page`] allows.
    pub enum Kind {
        DraftReady => "draft.ready",
        DraftSeen => "draft.seen",
        DraftDecided => "draft.decided",
        DraftUndone => "draft.undone",
        DraftAutoSent => "draft.auto_sent",
        /// A draft went out because nobody stopped its countdown (#75): the owner was told, did not stop it.
        CountdownSent => "countdown.sent",
        /// The owner stopped a countdown (#75): `duration_ms` is how long it had counted.
        CountdownStopped => "countdown.stopped",
        DecisionInput => "decision.input",
        DecisionPage => "decision.page",
        RunWaiting => "run.waiting",
        /// A failed-run alert was raised (#73): `count` is how many automatic retries came before it
        /// (0: none was made), `element` the cause that passes on its own when it had one.
        FailedRunAlert => "alert.run_failed",
        /// A run that failed for a passing reason was scheduled for an automatic retry (#73): `element`
        /// is the cause, `count` the retry's number.
        RunAutoRetry => "run.auto_retry",
        /// An automatic retry succeeded, so a failed-run alert was never raised (#73): `count` is the retry's number.
        RunAutoRecovered => "run.auto_recovered",
        HoldReleased => "hold.released",
        VerifyStarted => "verify.started",
        NotificationSent => "notification.sent",
        /// Held for a daily summary, the digest or quiet hours (#50); `element` is `channel.kind`.
        NotificationHeld => "notification.held",
        /// Several held notifications went out as one message (#50): `element` is `channel.digest` or
        /// `channel.quiet`, `count` how many were folded in. Counts and ids only, never text.
        NotificationFolded => "notification.folded",
        /// A row was snoozed (#50): `element` is the row's kind, `duration_ms` how long for.
        SnoozeSet => "snooze.set",
        /// A snoozed row came back (#50): `element` is its kind, `duration_ms` how long it was away.
        SnoozeReturned => "snooze.returned",
        /// A short reply to a draft's chat message was read (#80): `element` is what it asked for (`snooze`, `why`,
        /// `reject`, `help` or `unknown`), never its text. The decision a reply makes is counted as any other.
        ChatReply => "chat.reply",
        /// The owner came back from being away (#71): `count` is how many rows waited in the Inbox, `duration_ms` how
        /// long they were away.
        AwayReturned => "away.returned",
        /// Every row that waited on a return is decided (#71): `count` is how many waited, `duration_ms` how long
        /// they took to clear.
        AwayCleared => "away.cleared",
        InboxSample => "inbox.sample",
        NewOpened => "new.opened",
        NewDrafted => "new.drafted",
        NewSaved => "new.saved",
        NewFirstRun => "new.first_run",
        NewEnabled => "new.enabled",
        NewAbandoned => "new.abandoned",
        FixOpened => "fix.opened",
        FixAsked => "fix.asked",
        FixApplied => "fix.applied",
        FixCancelled => "fix.cancelled",
        FixHandEdit => "fix.hand_edit",
        /// The Fix all safe preview was opened on Health (#74).
        FixAllOpened => "fixall.opened",
        /// A Fix all safe batch was applied (#74): `count` how many fixes went in, `flag` whether every one the preview
        /// showed did.
        FixAllApplied => "fixall.applied",
        /// A fix of a Fix all safe batch was refused (#74): `element` why (`stale`, `no_load`, `unsafe`, `gone`, `failed`).
        FixAllRefused => "fixall.refused",
        /// The Change… box was opened on an automation (#83): `entity` is the flow's id, which the other steps share.
        ChangeOpened => "change.opened",
        /// A change was proposed (#83): `entity` the flow, `count` how many of its changes widen what the automation may do.
        ChangeProposed => "change.proposed",
        /// A change was applied (#83): `entity` the flow, `count` how many widening changes were ticked, `flag` whether it
        /// went as proposed (every change written, none left out).
        ChangeApplied => "change.applied",
        /// A change was refused (#83): `entity` the flow, `element` why (`stale`, `no_load`, `widening`, `untried`).
        ChangeRefused => "change.refused",
        SetupFirstGoodRun => "setup.first_good_run",
        /// A step of first-run setup was reached (#47); `element` is the step.
        SetupStep => "setup.step",
        /// The first starter tried in shadow produced something to look at (#47); `duration_ms` since the home was made.
        SetupFirstGoodTry => "setup.first_good_try",
        /// First-run setup was left unfinished (#47); `element` is the step where it stopped.
        SetupAbandoned => "setup.abandoned",
        SuggestionOffered => "suggestion.offered",
        SuggestionAccepted => "suggestion.accepted",
        SuggestionRejected => "suggestion.rejected",
        SuggestionReverted => "suggestion.reverted",
        /// An autopilot switched back to approval by the first rejection or undo of an auto-sent draft (#44).
        AutopilotReverted => "autopilot.reverted",
        ActionRefused => "action.refused",
        /// A question with its recommendation was decided (#46): `element` is its kind, `count` 1 when
        /// a recommendation was shown, `flag` whether it was the one taken, `duration_ms` the time open.
        QuestionResolved => "question.resolved",
        /// A question was opened and left without a decision (#46); fields as for a resolved one.
        QuestionLeft => "question.left",
        Click => "click",
        Key => "key",
        ViewEnter => "view.enter",
        ViewLeave => "view.leave",
        DialogOpen => "dialog.open",
        DialogClose => "dialog.close",
        ToastError => "toast.error",
        Retry => "retry",
        HelpOpen => "help.open",
        PaletteOpen => "palette.open",
        SearchUsed => "search.used",
        NavBack => "nav.back",
        NavForward => "nav.forward",
        RageClick => "rage.click",
    }
}

impl Kind {
    /// The kinds the page's batches may carry; the rest only Hangar itself records.
    pub fn from_page(self) -> bool {
        matches!(
            self,
            Kind::DraftSeen
                | Kind::DecisionInput
                | Kind::DecisionPage
                | Kind::NewOpened
                | Kind::NewAbandoned
                | Kind::FixOpened
                | Kind::ChangeOpened
                | Kind::FixCancelled
                | Kind::QuestionResolved
                | Kind::QuestionLeft
                | Kind::Click
                | Kind::Key
                | Kind::ViewEnter
                | Kind::ViewLeave
                | Kind::DialogOpen
                | Kind::DialogClose
                | Kind::ToastError
                | Kind::Retry
                | Kind::HelpOpen
                | Kind::PaletteOpen
                | Kind::SearchUsed
                | Kind::NavBack
                | Kind::NavForward
                | Kind::RageClick
        )
    }
}

str_enum! {
    /// How a draft was decided; on a New… step (drafted, saved), which way the automation was
    /// made (#48): from a sentence or from an example.
    pub enum How {
        Approve => "approve",
        Edit => "edit",
        Reject => "reject",
        FromSentence => "from_sentence",
        FromExample => "from_example",
    }
}

str_enum! {
    /// How much of a text an edit changed: never the text.
    pub enum Bucket {
        Same => "0",
        Under10 => "<10%",
        Under50 => "<50%",
        Over50 => ">=50%",
    }
}

impl Bucket {
    /// The bucket for `changed` of `total` characters changed (counts only).
    pub fn of(changed: usize, total: usize) -> Bucket {
        if changed == 0 {
            Bucket::Same
        } else if changed * 10 < total.max(1) {
            Bucket::Under10
        } else if changed * 2 < total.max(1) {
            Bucket::Under50
        } else {
            Bucket::Over50
        }
    }
}

/// The share of `before` that `after` changed, as a bucket: the common prefix
/// and suffix are kept, the rest counts as changed. Only lengths leave this function.
pub fn edit_bucket(before: &str, after: &str) -> Bucket {
    if before == after {
        return Bucket::Same;
    }
    let (a, b): (Vec<char>, Vec<char>) = (before.chars().collect(), after.chars().collect());
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..].iter().rev().zip(b[prefix..].iter().rev()).take_while(|(x, y)| x == y).count();
    let changed = (a.len() - prefix - suffix).max(b.len() - prefix - suffix);
    Bucket::of(changed, a.len().max(b.len()))
}

/// What the page may say about one event: a kind and the closed fields a browser can measure.
/// The server stamps the wall clock; a field outside this list is refused.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Incoming {
    pub kind: Kind,
    #[serde(default)]
    pub element: Option<Tag>,
    #[serde(default)]
    pub entity: Option<Tag>,
    #[serde(default)]
    pub count: Option<u32>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub flag: Option<bool>,
    #[serde(default)]
    pub mono_ms: u64,
}

impl Incoming {
    /// The event this says, for `session`, at `at`; `None` for a kind only Hangar itself records.
    pub fn into_event(self, session: &Tag, at: DateTime<Utc>) -> Option<Event> {
        self.kind.from_page().then(|| Event {
            element: self.element,
            entity: self.entity,
            count: self.count,
            duration_ms: self.duration_ms,
            flag: self.flag,
            mono_ms: self.mono_ms,
            ..Event::new(session, self.kind, at)
        })
    }
}

/// One recorded event. Every field is listed in [`Event::FIELDS`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    /// A random id per browser tab (page events) or per Hangar process (its own).
    pub session: Tag,
    pub kind: Kind,
    /// A button, page, dialog, channel, error kind or suggestion family.
    pub element: Option<Tag>,
    /// A draft, run or automation id the event is about.
    pub entity: Option<Tag>,
    pub automation: Option<Tag>,
    pub action: Option<Tag>,
    pub how: Option<How>,
    pub bucket: Option<Bucket>,
    pub count: Option<u32>,
    /// Measured with a monotonic clock where one process saw both ends; otherwise saved times.
    pub duration_ms: Option<u64>,
    pub flag: Option<bool>,
    /// Milliseconds on the recording side's monotonic clock: orders events of one session.
    pub mono_ms: u64,
    /// The wall clock: groups events by day and week, never measures.
    pub at: DateTime<Utc>,
}

impl Event {
    /// Every field an event holds, in column order. The export's columns are these.
    pub const FIELDS: [&'static str; 13] =
        ["session", "kind", "element", "entity", "automation", "action", "how", "bucket", "count", "duration_ms", "flag", "mono_ms", "at"];

    pub fn new(session: &Tag, kind: Kind, at: DateTime<Utc>) -> Event {
        Event {
            session: session.clone(),
            kind,
            element: None,
            entity: None,
            automation: None,
            action: None,
            how: None,
            bucket: None,
            count: None,
            duration_ms: None,
            flag: None,
            mono_ms: 0,
            at,
        }
    }

    /// The fields as CSV cells, in [`Event::FIELDS`] order.
    pub fn cells(&self) -> [String; 13] {
        let t = |x: &Option<Tag>| x.as_ref().map(|t| t.as_str().to_string()).unwrap_or_default();
        [
            self.session.as_str().into(),
            self.kind.to_string(),
            t(&self.element),
            t(&self.entity),
            t(&self.automation),
            t(&self.action),
            self.how.map(|h| h.to_string()).unwrap_or_default(),
            self.bucket.map(|b| b.to_string()).unwrap_or_default(),
            self.count.map(|n| n.to_string()).unwrap_or_default(),
            self.duration_ms.map(|n| n.to_string()).unwrap_or_default(),
            self.flag.map(|f| f.to_string()).unwrap_or_default(),
            self.mono_ms.to_string(),
            self.at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        ]
    }
}

/// Events as CSV: a header, then one row each. Cells hold only ids, numbers and
/// enum spellings, so none needs quoting; a `<` or `,` cannot occur, and `<10%` is plain.
pub fn to_csv(events: &[Event]) -> String {
    let mut out = Event::FIELDS.join(",");
    out.push('\n');
    for e in events {
        out.push_str(&e.cells().join(","));
        out.push('\n');
    }
    out
}

// ---- summaries ---------------------------------------------------------------------

/// Nearest-rank percentile of `sorted` (ascending), `p` in 0..=100.
pub fn percentile(sorted: &[u64], p: usize) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (p * sorted.len()).div_ceil(100).clamp(1, sorted.len());
    sorted.get(rank - 1).copied()
}

/// A measure's unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Ms,
    Count,
}

/// One measure: p50 and p90 over the window, and the weekly p50 (oldest first, `null` for a week without samples).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Measure {
    /// Fixed, except the per-channel notification measures (`notify.per_day.<channel>`).
    pub key: String,
    pub area: &'static str,
    pub label: String,
    pub unit: Unit,
    pub p50: Option<u64>,
    pub p90: Option<u64>,
    pub n: usize,
    pub weekly: Vec<Option<u64>>,
}

/// A count, with what it is out of when that means something.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tally {
    pub key: &'static str,
    pub area: &'static str,
    pub label: &'static str,
    pub n: usize,
    pub of: Option<usize>,
    /// A breakdown (`conflict 9 · invalid 5`): ids and counts, never text.
    pub parts: Vec<(String, usize)>,
}

/// One decision kind (an action) and how long its decisions take.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Slowest {
    pub action: String,
    pub p50: Option<u64>,
    pub p90: Option<u64>,
    pub n: usize,
}

/// One automation's decisions.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PerAutomation {
    pub automation: String,
    pub action: String,
    pub p50: Option<u64>,
    pub p90: Option<u64>,
    pub n: usize,
    pub approved: usize,
    pub edited: usize,
    pub rejected: usize,
    /// Sent on their own, by an earned autopilot (#44): the decisions it took off the owner.
    pub auto_sent: usize,
}

/// Everything the Friction page shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub measures: Vec<Measure>,
    pub tallies: Vec<Tally>,
    pub slowest: Vec<Slowest>,
    pub automations: Vec<PerAutomation>,
}

/// One automation's and action's decisions: timings, then approved, edited and rejected counts.
type Group = (Vec<u64>, usize, usize, usize, usize);

/// Collects samples with the wall time each was taken, to give a window and a weekly view.
#[derive(Default)]
struct Samples(Vec<(DateTime<Utc>, u64)>);

impl Samples {
    fn add(&mut self, at: DateTime<Utc>, v: u64) {
        self.0.push((at, v));
    }

    fn measure(&self, key: &str, area: &'static str, label: &str, unit: Unit, now: DateTime<Utc>) -> Measure {
        let mut all: Vec<u64> = self.0.iter().map(|(_, v)| *v).collect();
        all.sort_unstable();
        let mut weeks: Vec<Vec<u64>> = vec![vec![]; TREND_WEEKS];
        for (at, v) in &self.0 {
            let ago = (now - *at).num_days().max(0) as usize / 7;
            if ago < TREND_WEEKS {
                weeks[TREND_WEEKS - 1 - ago].push(*v);
            }
        }
        let weekly = weeks
            .into_iter()
            .map(|mut w| {
                w.sort_unstable();
                percentile(&w, 50)
            })
            .collect();
        Measure {
            key: key.to_string(),
            area,
            label: label.to_string(),
            unit,
            p50: percentile(&all, 50),
            p90: percentile(&all, 90),
            n: all.len(),
            weekly,
        }
    }
}

fn ms_between(from: DateTime<Utc>, to: DateTime<Utc>) -> u64 {
    (to - from).num_milliseconds().max(0) as u64
}

/// Whether an event is the owner acting on something (deciding, answering, fixing, releasing), not looking.
fn is_action(k: Kind) -> bool {
    matches!(
        k,
        Kind::DecisionInput
            | Kind::DraftDecided
            | Kind::QuestionResolved
            | Kind::FixApplied
            | Kind::FixAllApplied
            | Kind::ChangeApplied
            | Kind::HoldReleased
            | Kind::SuggestionAccepted
            | Kind::SuggestionRejected
    )
}

/// Sittings: a session's events in time order, split where the gap exceeds [`SITTING_GAP_SECS`].
/// Returns, per sitting, its events' indexes.
fn sittings(events: &[Event]) -> Vec<Vec<usize>> {
    let mut by_session: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, e) in events.iter().enumerate() {
        by_session.entry(e.session.as_str()).or_default().push(i);
    }
    let mut out = vec![];
    for (_, mut idx) in by_session {
        idx.sort_by_key(|&i| events[i].at);
        let mut cur: Vec<usize> = vec![];
        for i in idx {
            if cur.last().is_some_and(|&p| (events[i].at - events[p].at).num_seconds() > SITTING_GAP_SECS) {
                out.push(std::mem::take(&mut cur));
            }
            cur.push(i);
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out
}

fn tally(key: &'static str, area: &'static str, label: &'static str, n: usize, of: Option<usize>) -> Tally {
    Tally { key, area, label, n, of, parts: vec![] }
}

/// The summary of `events` (any order) as of `now`.
pub fn summarise(events: &[Event], now: DateTime<Utc>) -> Summary {
    let of_kind = |k: Kind| events.iter().filter(move |e| e.kind == k);
    let count_of = |k: Kind| of_kind(k).count();

    // What each draft is: the automation and action, from its ready or decided event.
    let mut drafts: HashMap<&str, (Option<&str>, Option<&str>)> = HashMap::new();
    for e in events.iter().filter(|e| matches!(e.kind, Kind::DraftReady | Kind::DraftDecided)) {
        if let Some(id) = &e.entity {
            drafts.insert(id.as_str(), (e.automation.as_ref().map(Tag::as_str), e.action.as_ref().map(Tag::as_str)));
        }
    }
    let first = |k: Kind| {
        let mut m: HashMap<&str, DateTime<Utc>> = HashMap::new();
        for e in of_kind(k) {
            if let Some(id) = &e.entity {
                let slot = m.entry(id.as_str()).or_insert(e.at);
                *slot = (*slot).min(e.at);
            }
        }
        m
    };
    let (ready, seen, decided) = (first(Kind::DraftReady), first(Kind::DraftSeen), first(Kind::DraftDecided));

    let mut ready_to_seen = Samples::default();
    for (id, s) in &seen {
        if let Some(r) = ready.get(id) {
            ready_to_seen.add(*s, ms_between(*r, *s));
        }
    }
    let (mut ready_to_decided, mut seen_to_decided, mut page, mut inputs) =
        (Samples::default(), Samples::default(), Samples::default(), Samples::default());
    // The decisions that stand: a draft is decided once. Approve, undo, then decide again is one
    // decision (the last), and an undone one that was not decided again is none (it is pending).
    let mut last_decided: HashMap<&str, DateTime<Utc>> = HashMap::new();
    let mut last_undone: HashMap<&str, DateTime<Utc>> = HashMap::new();
    for (map, kind) in [(&mut last_decided, Kind::DraftDecided), (&mut last_undone, Kind::DraftUndone)] {
        for e in of_kind(kind) {
            if let Some(id) = &e.entity {
                let slot = map.entry(id.as_str()).or_insert(e.at);
                *slot = (*slot).max(e.at);
            }
        }
    }
    let decisions: Vec<&Event> = of_kind(Kind::DraftDecided)
        .filter(|e| match &e.entity {
            None => true,
            Some(id) => last_decided.get(id.as_str()) == Some(&e.at) && last_undone.get(id.as_str()).is_none_or(|u| *u < e.at),
        })
        .collect();
    for e in &decisions {
        if let Some(d) = e.duration_ms {
            ready_to_decided.add(e.at, d);
        }
    }
    // Decided in a batch (#45): the engine marks each such decision `flag`; the page's per-draft
    // input event for it carries the batch's time and keys shared out, so the two kinds compare.
    let grouped: std::collections::HashSet<&str> =
        decisions.iter().filter(|e| e.flag == Some(true)).filter_map(|e| e.entity.as_ref().map(Tag::as_str)).collect();
    let (mut grouped_time, mut single_time, mut grouped_inputs, mut single_inputs) =
        (Samples::default(), Samples::default(), Samples::default(), Samples::default());
    let mut kind_durations: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
    for e in of_kind(Kind::DecisionInput) {
        let in_batch = e.entity.as_ref().is_some_and(|id| grouped.contains(id.as_str()));
        if let Some(d) = e.duration_ms {
            seen_to_decided.add(e.at, d);
            if in_batch { &mut grouped_time } else { &mut single_time }.add(e.at, d);
            let action = e.entity.as_ref().and_then(|id| drafts.get(id.as_str())).and_then(|(_, a)| *a);
            if let Some(a) = action {
                kind_durations.entry(a).or_default().push(d);
            }
        }
        if let Some(c) = e.count {
            inputs.add(e.at, u64::from(c));
            if in_batch { &mut grouped_inputs } else { &mut single_inputs }.add(e.at, u64::from(c));
        }
    }
    for e in of_kind(Kind::DecisionPage) {
        if let Some(d) = e.duration_ms {
            page.add(e.at, d);
        }
    }

    let sits = sittings(events);
    let (mut per_sitting, mut pages_per_sitting, mut first_action) = (Samples::default(), Samples::default(), Samples::default());
    for s in &sits {
        // From the sitting's first event to the first thing the owner did about something (#49).
        let start = events[*s.first().unwrap_or(&0)].at;
        if let Some(&i) = s.iter().find(|&&i| is_action(events[i].kind)) {
            first_action.add(events[i].at, ms_between(start, events[i].at));
        }
        let at = events[*s.last().unwrap_or(&0)].at;
        let decisions = s.iter().filter(|&&i| events[i].kind == Kind::DecisionInput).count();
        let views = s.iter().filter(|&&i| events[i].kind == Kind::ViewEnter).count();
        if decisions > 0 {
            per_sitting.add(at, decisions as u64);
        }
        if views > 0 {
            pages_per_sitting.add(at, views as u64);
        }
    }

    let (mut inbox_len, mut inbox_oldest, mut held, mut verify_wait) =
        (Samples::default(), Samples::default(), Samples::default(), Samples::default());
    for e in of_kind(Kind::InboxSample) {
        inbox_len.add(e.at, u64::from(e.count.unwrap_or(0)));
        inbox_oldest.add(e.at, e.duration_ms.unwrap_or(0));
    }
    let mut away_clear = Samples::default();
    for e in of_kind(Kind::AwayCleared) {
        away_clear.add(e.at, e.duration_ms.unwrap_or(0));
    }
    // A run waiting for a safety check Hangar runs itself is kept apart (`element` verify): the owner
    // did nothing in it, so it must not mix with the holds only the owner can clear.
    for e in of_kind(Kind::HoldReleased) {
        if let Some(d) = e.duration_ms {
            if e.element.as_ref().is_some_and(|t| t.as_str() == "verify") {
                verify_wait.add(e.at, d);
            } else {
                held.add(e.at, d);
            }
        }
    }

    // Notifications per channel and day, and what the owner did about each. A channel is the part of
    // the element before the first dot (`telegram.approval`).
    #[derive(Default)]
    struct Channel {
        per_day: BTreeMap<chrono::NaiveDate, u64>,
        sent: usize,
        with_entity: usize,
        seen: usize,
        acted: usize,
        /// Notification to action, for the chats that can carry a decision (#43) and every other channel alike.
        to_action: Samples,
    }
    let mut channels: BTreeMap<String, Channel> = BTreeMap::new();
    let mut notif_to_action = Samples::default();
    for e in of_kind(Kind::NotificationSent) {
        let name =
            e.element.as_ref().map(|t| t.as_str().split('.').next().unwrap_or("other").to_string()).unwrap_or_else(|| "other".into());
        let ch = channels.entry(name).or_default();
        *ch.per_day.entry(e.at.date_naive()).or_default() += 1;
        ch.sent += 1;
        if let Some(id) = &e.entity {
            ch.with_entity += 1;
            let after = |m: &HashMap<&str, DateTime<Utc>>| m.get(id.as_str()).copied().filter(|t| *t >= e.at);
            if after(&seen).or_else(|| after(&decided)).is_some() {
                ch.seen += 1;
            }
            if let Some(t) = after(&decided) {
                ch.acted += 1;
                notif_to_action.add(t, ms_between(e.at, t));
                ch.to_action.add(t, ms_between(e.at, t));
            }
        }
    }
    // The same, for the chats that can carry a decision (#43): one tally per channel, not a second one.
    let none = Samples::default();
    let to_action_of = |chat: &str| channels.get(chat).map_or(&none, |c| &c.to_action);
    let (to_action_telegram, to_action_slack) = (to_action_of("telegram"), to_action_of("slack"));
    let (seen_n, acted_n, with_entity) = channels.values().fold((0, 0, 0), |a, c| (a.0 + c.seen, a.1 + c.acted, a.2 + c.with_entity));
    // Every day counts, a quiet one as 0: from the log's first day (the log may be younger than the
    // window) to today.
    let first_day = events
        .iter()
        .map(|e| e.at.date_naive())
        .min()
        .unwrap_or_else(|| now.date_naive())
        .max((now - Duration::days(RETENTION_DAYS)).date_naive());
    let per_day_samples = |days: &BTreeMap<chrono::NaiveDate, u64>| {
        let mut out = Samples::default();
        let mut day = first_day;
        while day <= now.date_naive() {
            out.add(day.and_hms_opt(12, 0, 0).map(|t| t.and_utc()).unwrap_or(now), days.get(&day).copied().unwrap_or(0));
            let Some(next) = day.succ_opt() else { break };
            day = next;
        }
        out
    };
    let mut all_days: BTreeMap<chrono::NaiveDate, u64> = BTreeMap::new();
    for c in channels.values() {
        for (d, n) in &c.per_day {
            *all_days.entry(*d).or_default() += n;
        }
    }
    let notes_per_day = if channels.is_empty() { Samples::default() } else { per_day_samples(&all_days) };
    // Failed-run alerts per week (#73): one sample per week, a quiet one as 0, from the log's first
    // week to this one, so the weekly trend reads as the count itself, before and after.
    let weeks_ago = |at: DateTime<Utc>| usize::try_from((now - at).num_days().max(0)).unwrap_or(0) / 7;
    let mut failed_per_week = Samples::default();
    if let Some(oldest) = events.iter().map(|e| weeks_ago(e.at)).max() {
        for ago in 0..=oldest.min(TREND_WEEKS - 1) {
            let n = of_kind(Kind::FailedRunAlert).filter(|e| weeks_ago(e.at) == ago).count();
            failed_per_week.add(now - Duration::days(7 * i64::try_from(ago).unwrap_or(0)), n as u64);
        }
    }
    // Decisions per week (#75): one sample per week, a quiet one as 0, so the weekly trend reads as the count itself and
    // shows what a delayed send or an autopilot took off the owner.
    let mut decided_per_week = Samples::default();
    if let Some(oldest) = events.iter().map(|e| weeks_ago(e.at)).max() {
        for ago in 0..=oldest.min(TREND_WEEKS - 1) {
            let n = of_kind(Kind::DraftDecided).filter(|e| weeks_ago(e.at) == ago).count();
            decided_per_week.add(now - Duration::days(7 * i64::try_from(ago).unwrap_or(0)), n as u64);
        }
    }
    let notes_by_channel: Vec<Measure> = channels
        .iter()
        .map(|(name, c)| {
            per_day_samples(&c.per_day).measure(
                &format!("notify.per_day.{name}"),
                "Interruptions",
                &format!("Notifications per day: {name}"),
                Unit::Count,
                now,
            )
        })
        .collect();
    let by_channel = |f: fn(&Channel) -> usize| -> Vec<(String, usize)> {
        channels.iter().map(|(n, c)| (n.clone(), f(c))).filter(|(_, n)| *n > 0).collect()
    };
    let notify_parts = (by_channel(|c| c.sent), by_channel(|c| c.seen), by_channel(|c| c.acted), by_channel(|c| c.with_entity - c.seen));

    let mut search_time = Samples::default();
    let mut search_empty = 0;
    let searches: Vec<&Event> = of_kind(Kind::SearchUsed).collect();
    for e in &searches {
        if e.flag == Some(true) {
            search_empty += 1;
        } else if let Some(d) = e.duration_ms {
            search_time.add(e.at, d);
        }
    }

    // New… and Fix…: time between steps, each joined on an id the flow carries, never on order or
    // time: a New… flow's id (opened, then each draft's `element`), a draft's id (drafted, then
    // saved's `element`), the automation (saved, first run, enabled), a problem's fix id (opened,
    // applied). Two flows in flight cannot cross, and a redraft is measured from the first draft.
    let by_id = |k: Kind, id: fn(&Event) -> Option<&Tag>| {
        let mut m: HashMap<&str, DateTime<Utc>> = HashMap::new();
        for e in of_kind(k) {
            if let Some(i) = id(e) {
                let slot = m.entry(i.as_str()).or_insert(e.at);
                *slot = (*slot).min(e.at);
            }
        }
        m
    };
    let (opened_flow, drafted_draft) = (by_id(Kind::NewOpened, |e| e.entity.as_ref()), by_id(Kind::NewDrafted, |e| e.entity.as_ref()));
    let drafted_flow = by_id(Kind::NewDrafted, |e| e.element.as_ref());
    let joined = |to: &HashMap<&str, DateTime<Utc>>, from: &HashMap<&str, DateTime<Utc>>| {
        let mut out = Samples::default();
        for (id, t) in to {
            if let Some(f) = from.get(id) {
                out.add(*t, ms_between(*f, *t));
            }
        }
        out
    };
    let new_drafted = joined(&drafted_flow, &opened_flow);
    // Drafted counts once per flow, a redraft included.
    let drafted_flows = drafted_flow.len() + of_kind(Kind::NewDrafted).filter(|e| e.element.is_none()).count();
    let mut new_saved = Samples::default();
    for e in of_kind(Kind::NewSaved) {
        if let Some(d) = e.element.as_ref().and_then(|i| drafted_draft.get(i.as_str())) {
            new_saved.add(e.at, ms_between(*d, e.at));
        }
    }
    // A problem can be fixed more than once: each apply is measured from the latest opening of its
    // problem at or before it, and a gap over an hour is an opening left open, not a fix.
    let mut opened_fix: HashMap<&str, Vec<DateTime<Utc>>> = HashMap::new();
    for e in of_kind(Kind::FixOpened) {
        if let Some(i) = &e.entity {
            opened_fix.entry(i.as_str()).or_default().push(e.at);
        }
    }
    let mut fix_time = Samples::default();
    for e in of_kind(Kind::FixApplied) {
        let latest = e.entity.as_ref().and_then(|i| opened_fix.get(i.as_str())).and_then(|v| v.iter().filter(|o| **o <= e.at).max());
        if let Some(o) = latest.filter(|o| e.at - **o <= Duration::hours(1)) {
            fix_time.add(e.at, ms_between(*o, e.at));
        }
    }
    // Change… (#83): an apply is measured from the opening of its own flow, and a gap over an hour is an opening left open.
    let mut change_time = Samples::default();
    {
        let opened: HashMap<&str, DateTime<Utc>> =
            of_kind(Kind::ChangeOpened).filter_map(|e| Some((e.entity.as_ref()?.as_str(), e.at))).collect();
        for e in of_kind(Kind::ChangeApplied) {
            if let Some(o) =
                e.entity.as_ref().and_then(|i| opened.get(i.as_str())).filter(|o| **o <= e.at && e.at - **o <= Duration::hours(1))
            {
                change_time.add(e.at, ms_between(*o, e.at));
            }
        }
    }
    let refused_for = |why: &str| of_kind(Kind::ChangeRefused).filter(|e| e.element.as_ref().is_some_and(|t| t.as_str() == why)).count();
    let fixall_refused_for =
        |why: &str| of_kind(Kind::FixAllRefused).filter(|e| e.element.as_ref().is_some_and(|t| t.as_str() == why)).count();
    let change_sum = |k: Kind| of_kind(k).map(|e| e.count.unwrap_or(0) as usize).sum::<usize>();
    let saved = first(Kind::NewSaved);
    let after_saved = |k: Kind| {
        let mut out = Samples::default();
        for e in of_kind(k) {
            if let Some(s) = e.entity.as_ref().and_then(|id| saved.get(id.as_str())) {
                out.add(e.at, ms_between(*s, e.at));
            }
        }
        out
    };
    let new_first_run = after_saved(Kind::NewFirstRun);
    let new_enabled = after_saved(Kind::NewEnabled);
    // The same funnel by path (#48): an automation saved from an example, and what came after it.
    let from_example = |k: Kind| of_kind(k).filter(|e| e.how == Some(How::FromExample)).count();
    let example_saved: std::collections::HashSet<&str> =
        of_kind(Kind::NewSaved).filter(|e| e.how == Some(How::FromExample)).filter_map(|e| e.entity.as_ref().map(Tag::as_str)).collect();
    let example_after = |k: Kind| of_kind(k).filter(|e| e.entity.as_ref().is_some_and(|i| example_saved.contains(i.as_str()))).count();
    let mut first_good = Samples::default();
    for e in of_kind(Kind::SetupFirstGoodRun) {
        if let Some(d) = e.duration_ms {
            first_good.add(e.at, d);
        }
    }
    let mut first_try = Samples::default();
    for e in of_kind(Kind::SetupFirstGoodTry) {
        if let Some(d) = e.duration_ms {
            first_try.add(e.at, d);
        }
    }
    let mut abandoned =
        tally("setup.abandoned", "Setup and creation", "First-run setup left unfinished", count_of(Kind::SetupAbandoned), None);
    let mut left_at: BTreeMap<String, usize> = BTreeMap::new();
    for e in of_kind(Kind::SetupAbandoned) {
        *left_at.entry(e.element.as_ref().map(|t| t.as_str().to_string()).unwrap_or_else(|| "other".into())).or_default() += 1;
    }
    abandoned.parts = left_at.into_iter().collect();

    // Questions with a recommendation (#46): the time to answer, by whether the recommendation was
    // taken, so a before and after (the weekly trend) and with and without one can be read.
    let (mut q_all, mut q_taken, mut q_other, mut q_plain) =
        (Samples::default(), Samples::default(), Samples::default(), Samples::default());
    let mut q_kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut q_left_kinds: BTreeMap<String, usize> = BTreeMap::new();
    let (mut q_with_rec, mut q_taken_n) = (0usize, 0usize);
    for e in of_kind(Kind::QuestionResolved) {
        let kind = e.element.as_ref().map_or("other", Tag::as_str).to_string();
        *q_kinds.entry(kind).or_default() += 1;
        let shown = e.count == Some(1);
        q_with_rec += usize::from(shown);
        q_taken_n += usize::from(shown && e.flag == Some(true));
        if let Some(d) = e.duration_ms {
            q_all.add(e.at, d);
            match (shown, e.flag == Some(true)) {
                (false, _) => &mut q_plain,
                (true, true) => &mut q_taken,
                (true, false) => &mut q_other,
            }
            .add(e.at, d);
        }
    }
    for e in of_kind(Kind::QuestionLeft) {
        *q_left_kinds.entry(e.element.as_ref().map_or("other", Tag::as_str).to_string()).or_default() += 1;
    }

    let m = |s: &Samples, key: &str, area, label: &str, unit| s.measure(key, area, label, unit, now);
    let measures = vec![
        m(&ready_to_seen, "decide.ready_to_seen", "Decisions", "Draft ready to seen", Unit::Ms),
        m(&ready_to_decided, "decide.ready_to_decided", "Decisions", "Draft ready to decided", Unit::Ms),
        m(&seen_to_decided, "decide.seen_to_decided", "Decisions", "Seen to decided", Unit::Ms),
        m(&page, "decide.page_time", "Decisions", "Time on the page before deciding", Unit::Ms),
        m(&inputs, "decide.inputs", "Decisions", "Clicks and keys per decision", Unit::Count),
        m(&single_time, "decide.single_seen_to_decided", "Decisions", "Seen to decided, one at a time", Unit::Ms),
        m(&grouped_time, "decide.grouped_seen_to_decided", "Decisions", "Seen to decided, per draft in a batch", Unit::Ms),
        m(&single_inputs, "decide.single_inputs", "Decisions", "Clicks and keys per draft, one at a time", Unit::Count),
        m(&grouped_inputs, "decide.grouped_inputs", "Decisions", "Clicks and keys per draft in a batch", Unit::Count),
        m(&q_all, "question.resolve_time", "Questions", "Time to answer a question", Unit::Ms),
        m(&q_taken, "question.resolve_time_taken", "Questions", "Time to answer, recommendation taken", Unit::Ms),
        m(&q_other, "question.resolve_time_other", "Questions", "Time to answer, another choice taken", Unit::Ms),
        m(&q_plain, "question.resolve_time_plain", "Questions", "Time to answer, no recommendation shown", Unit::Ms),
        m(&per_sitting, "decide.per_sitting", "Decisions", "Decisions per sitting", Unit::Count),
        m(&decided_per_week, "decide.per_week", "Decisions", "Decisions per week", Unit::Count),
        m(&inbox_len, "wait.inbox_length", "Waiting on you", "Inbox length", Unit::Count),
        m(&away_clear, "away.clear_time", "Away", "Time to clear what waited after being away", Unit::Ms),
        m(&inbox_oldest, "wait.inbox_oldest", "Waiting on you", "Oldest row in the Inbox", Unit::Ms),
        m(&held, "wait.held", "Waiting on you", "Held by something only you can do", Unit::Ms),
        m(&verify_wait, "wait.verify", "Waiting on Hangar", "Held while Hangar checks a tool (nothing for you to do)", Unit::Ms),
        m(&notes_per_day, "notify.per_day", "Interruptions", "Notifications per day", Unit::Count),
        m(&failed_per_week, "notify.failed_per_week", "Interruptions", "Failed-run alerts per week", Unit::Count),
        m(&notif_to_action, "notify.to_action", "Interruptions", "Notification to action", Unit::Ms),
        m(to_action_telegram, "notify.to_action_telegram", "Interruptions", "Notification to action, in Telegram", Unit::Ms),
        m(to_action_slack, "notify.to_action_slack", "Interruptions", "Notification to action, in Slack", Unit::Ms),
        m(&pages_per_sitting, "nav.pages_per_sitting", "Navigation", "Pages per sitting", Unit::Count),
        m(&first_action, "nav.time_to_first_action", "Navigation", "Time to the first action in a sitting", Unit::Ms),
        m(&search_time, "nav.time_to_find", "Navigation", "Time to find with Go to… (⌘K)", Unit::Ms),
        m(&new_drafted, "setup.new_opened_to_drafted", "Setup and creation", "New… opened to drafted", Unit::Ms),
        m(&new_saved, "setup.new_drafted_to_saved", "Setup and creation", "New… drafted to saved", Unit::Ms),
        m(&new_first_run, "setup.new_to_first_run", "Setup and creation", "New… saved to first run", Unit::Ms),
        m(&new_enabled, "setup.new_saved_to_enabled", "Setup and creation", "New… saved to enabled", Unit::Ms),
        m(&fix_time, "setup.fix_to_applied", "Setup and creation", "Fix… to applied", Unit::Ms),
        m(&change_time, "change.opened_to_applied", "Change…", "Change… opened to applied", Unit::Ms),
        m(&first_good, "setup.init_to_first_good_run", "Setup and creation", "Setup to the first good run", Unit::Ms),
        m(&first_try, "setup.init_to_first_good_try", "Setup and creation", "Setup to the first starter's shadow draft", Unit::Ms),
    ];

    let mut measures = measures;
    // The per-channel notification measures follow the total.
    let pos = measures.iter().position(|m| m.key == "notify.per_day").map_or(measures.len(), |i| i + 1);
    measures.splice(pos..pos, notes_by_channel);

    // Rates and counts.
    let by_how = |h: How| decisions.iter().filter(|e| e.how == Some(h)).count();
    let mut sizes = tally("decide.edit_size", "Decisions", "Edits by how much changed", by_how(How::Edit), Some(decisions.len()));
    for b in Bucket::ALL {
        let n = decisions.iter().filter(|e| e.bucket == Some(*b)).count();
        if n > 0 {
            sizes.parts.push((b.to_string(), n));
        }
    }
    // Where each decision was made: its element, and the Inbox for the older ones that name none.
    let mut by_channel = tally("decide.by_channel", "Decisions", "Decided from", decisions.len(), Some(decisions.len()));
    for place in ["inbox", "telegram", "slack"] {
        let n = decisions.iter().filter(|e| e.element.as_ref().map_or("inbox", |t| t.as_str()) == place).count();
        if n > 0 {
            by_channel.parts.push((place.to_string(), n));
        }
    }
    // Sends, undone ones included: each draft that was ever approved once.
    let sent_ids: std::collections::HashSet<&str> =
        of_kind(Kind::DraftDecided).filter(|e| e.how != Some(How::Reject)).filter_map(|e| e.entity.as_ref().map(Tag::as_str)).collect();
    let sent = count_of(Kind::DraftAutoSent)
        + count_of(Kind::CountdownSent)
        + sent_ids.len()
        + of_kind(Kind::DraftDecided).filter(|e| e.entity.is_none() && e.how != Some(How::Reject)).count();
    let enters = count_of(Kind::ViewEnter);
    let dead_ends = of_kind(Kind::ViewLeave).filter(|e| e.count == Some(0)).count();
    let mut errors = tally("errors.toasts", "Errors and confusion", "Error toasts", count_of(Kind::ToastError), None);
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for e in of_kind(Kind::ToastError) {
        *kinds.entry(e.element.as_ref().map(|t| t.as_str().to_string()).unwrap_or_else(|| "other".into())).or_default() += 1;
    }
    errors.parts = kinds.into_iter().collect();
    let sug = |k| count_of(k);
    let mut tallies = vec![
        tally("decide.approved", "Decisions", "Approved as drafted", by_how(How::Approve), Some(decisions.len())),
        tally("decide.edited", "Decisions", "Edited then decided", by_how(How::Edit), Some(decisions.len())),
        tally("decide.rejected", "Decisions", "Rejected", by_how(How::Reject), Some(decisions.len())),
        tally("decide.batched", "Decisions", "Decided in a batch", grouped.len(), Some(decisions.len())),
        Tally {
            parts: q_kinds.into_iter().collect(),
            ..tally("question.resolved", "Questions", "Questions answered", count_of(Kind::QuestionResolved), None)
        },
        tally("question.taken", "Questions", "Recommendation taken", q_taken_n, Some(q_with_rec)),
        Tally {
            parts: q_left_kinds.into_iter().collect(),
            ..tally(
                "question.left",
                "Questions",
                "Opened and left without an answer",
                count_of(Kind::QuestionLeft),
                Some(count_of(Kind::QuestionLeft) + count_of(Kind::QuestionResolved)),
            )
        },
        sizes,
        by_channel,
        tally("decide.undone", "Decisions", "Sends undone in the window", count_of(Kind::DraftUndone), Some(sent)),
        tally(
            "wait.verify_auto",
            "Waiting on you",
            "Safety checks Hangar started itself (the rest were your button)",
            of_kind(Kind::VerifyStarted).filter(|e| e.element.as_ref().is_some_and(|t| t.as_str() == "auto")).count(),
            Some(count_of(Kind::VerifyStarted)),
        ),
        Tally {
            parts: notify_parts.0,
            ..tally("notify.sent", "Interruptions", "Notifications sent", count_of(Kind::NotificationSent), None)
        },
        Tally { parts: notify_parts.1, ..tally("notify.seen", "Interruptions", "Seen after they were sent", seen_n, Some(with_entity)) },
        Tally { parts: notify_parts.2, ..tally("notify.acted", "Interruptions", "Acted on", acted_n, Some(with_entity)) },
        Tally { parts: notify_parts.3, ..tally("notify.ignored", "Interruptions", "Ignored", with_entity - seen_n, Some(with_entity)) },
        tally(
            "notify.failed_after_retries",
            "Interruptions",
            "Failed-run alerts that came after automatic retries",
            of_kind(Kind::FailedRunAlert).filter(|e| e.count.unwrap_or(0) > 0).count(),
            Some(count_of(Kind::FailedRunAlert)),
        ),
        tally("retry.planned", "Interruptions", "Failed runs retried automatically", count_of(Kind::RunAutoRetry), None),
        tally(
            "retry.recovered",
            "Interruptions",
            "Automatic retries that succeeded (no failed-run alert)",
            count_of(Kind::RunAutoRecovered),
            Some(count_of(Kind::RunAutoRetry)),
        ),
        tally("notify.held", "Interruptions", "Held for a summary or quiet hours", count_of(Kind::NotificationHeld), None),
        tally(
            "notify.folded",
            "Interruptions",
            "Held notifications folded into one message",
            of_kind(Kind::NotificationFolded).map(|e| e.count.unwrap_or(0) as usize).sum(),
            None,
        ),
        tally("notify.snoozed", "Interruptions", "Rows snoozed", count_of(Kind::SnoozeSet), None),
        tally("chat.replies", "Decisions", "Short replies read in chat", count_of(Kind::ChatReply), None),
        tally(
            "chat.reply_unknown",
            "Decisions",
            "Replies Hangar did not understand",
            of_kind(Kind::ChatReply).filter(|e| e.element.as_ref().is_some_and(|t| t.as_str() == "unknown")).count(),
            Some(count_of(Kind::ChatReply)),
        ),
        tally(
            "away.waiting",
            "Away",
            "Rows that waited when the owner came back from being away",
            of_kind(Kind::AwayReturned).map(|e| e.count.unwrap_or(0) as usize).sum(),
            None,
        ),
        tally("away.returns", "Away", "Returns from being away", count_of(Kind::AwayReturned), None),
        tally(
            "away.cleared",
            "Away",
            "Returns whose rows were all decided",
            count_of(Kind::AwayCleared),
            Some(count_of(Kind::AwayReturned)),
        ),
        tally(
            "notify.snooze_returned",
            "Interruptions",
            "Snoozed rows that came back",
            count_of(Kind::SnoozeReturned),
            Some(count_of(Kind::SnoozeSet)),
        ),
        tally("nav.dead_ends", "Navigation", "Pages left without acting (dead ends)", dead_ends, Some(enters)),
        tally("nav.back_forward", "Navigation", "Back and forward", count_of(Kind::NavBack) + count_of(Kind::NavForward), None),
        tally("nav.search_empty", "Navigation", "Go to… with no result", search_empty, Some(searches.len())),
        errors,
        tally("errors.refused", "Errors and confusion", "Actions refused", count_of(Kind::ActionRefused), None),
        tally("errors.retried", "Errors and confusion", "The same action tried again", count_of(Kind::Retry), None),
        tally("errors.help", "Errors and confusion", "Help (?) opened", count_of(Kind::HelpOpen), None),
        tally("errors.rage", "Errors and confusion", "Rage clicks", count_of(Kind::RageClick), None),
        tally("setup.new_opened", "Setup and creation", "New… opened", count_of(Kind::NewOpened), None),
        tally("setup.new_drafted", "Setup and creation", "New… drafted", drafted_flows, Some(count_of(Kind::NewOpened))),
        tally("setup.new_saved", "Setup and creation", "New… saved", count_of(Kind::NewSaved), Some(count_of(Kind::NewOpened))),
        tally(
            "setup.new_drafted_sentence",
            "Setup and creation",
            "New… drafted from a sentence",
            count_of(Kind::NewDrafted) - from_example(Kind::NewDrafted),
            None,
        ),
        tally("setup.new_drafted_example", "Setup and creation", "New… drafted from an example", from_example(Kind::NewDrafted), None),
        tally(
            "setup.new_saved_sentence",
            "Setup and creation",
            "New… saved from a sentence",
            count_of(Kind::NewSaved) - from_example(Kind::NewSaved),
            None,
        ),
        tally("setup.new_saved_example", "Setup and creation", "New… saved from an example", from_example(Kind::NewSaved), None),
        tally(
            "setup.new_first_run_example",
            "Setup and creation",
            "New… from an example, first run",
            example_after(Kind::NewFirstRun),
            Some(from_example(Kind::NewSaved)),
        ),
        tally(
            "setup.new_enabled_example",
            "Setup and creation",
            "New… from an example, enabled",
            example_after(Kind::NewEnabled),
            Some(from_example(Kind::NewSaved)),
        ),
        tally("setup.new_first_run", "Setup and creation", "New… first run", count_of(Kind::NewFirstRun), Some(count_of(Kind::NewOpened))),
        tally("setup.new_enabled", "Setup and creation", "New… enabled", count_of(Kind::NewEnabled), Some(count_of(Kind::NewOpened))),
        tally("setup.new_abandoned", "Setup and creation", "New… given up", count_of(Kind::NewAbandoned), Some(count_of(Kind::NewOpened))),
        abandoned,
        tally("setup.fix_opened", "Setup and creation", "Fix… opened", count_of(Kind::FixOpened), None),
        tally("setup.fix_applied", "Setup and creation", "Fix… applied", count_of(Kind::FixApplied), Some(count_of(Kind::FixOpened))),
        tally("fixall.opened", "Fix all safe", "Fix all safe opened", count_of(Kind::FixAllOpened), None),
        tally("fixall.applied", "Fix all safe", "Fix all safe applied", count_of(Kind::FixAllApplied), Some(count_of(Kind::FixAllOpened))),
        tally(
            "fixall.whole",
            "Fix all safe",
            "Fix all safe applied whole",
            of_kind(Kind::FixAllApplied).filter(|e| e.flag == Some(true)).count(),
            Some(count_of(Kind::FixAllApplied)),
        ),
        tally("fixall.fixes", "Fix all safe", "Fixes applied together", change_sum(Kind::FixAllApplied), None),
        tally("fixall.refused", "Fix all safe", "Fixes refused", count_of(Kind::FixAllRefused), None),
        tally("fixall.refused_stale", "Fix all safe", "Fixes refused: the file changed", fixall_refused_for("stale"), None),
        tally("fixall.refused_no_load", "Fix all safe", "Fixes refused: it would not load", fixall_refused_for("no_load"), None),
        tally("change.opened", "Change…", "Change… opened", count_of(Kind::ChangeOpened), None),
        tally("change.applied", "Change…", "Change… applied", count_of(Kind::ChangeApplied), Some(count_of(Kind::ChangeOpened))),
        tally(
            "change.unchanged",
            "Change…",
            "Change… applied as proposed",
            of_kind(Kind::ChangeApplied).filter(|e| e.flag == Some(true)).count(),
            Some(count_of(Kind::ChangeApplied)),
        ),
        tally(
            "change.widening_ticked",
            "Change…",
            "Widening changes ticked",
            change_sum(Kind::ChangeApplied),
            Some(change_sum(Kind::ChangeProposed)),
        ),
        tally("change.refused", "Change…", "Changes refused", count_of(Kind::ChangeRefused), None),
        tally("change.refused_stale", "Change…", "Changes refused: the files changed", refused_for("stale"), None),
        tally("change.refused_no_load", "Change…", "Changes refused: would not load", refused_for("no_load"), None),
        tally("change.refused_stuck", "Change…", "Changes refused: files that could not be put back", refused_for("stuck"), None),
        tally("change.refused_verify", "Change…", "Changes refused: the ticks leave nothing it may write", refused_for("verify"), None),
        tally("setup.hand_edits", "Setup and creation", "Problems that needed a hand edit", count_of(Kind::FixHandEdit), None),
        tally("trust.offered", "Trust", "Suggestions offered", sug(Kind::SuggestionOffered), None),
        tally("trust.accepted", "Trust", "Suggestions accepted", sug(Kind::SuggestionAccepted), Some(sug(Kind::SuggestionOffered))),
        tally("trust.rejected", "Trust", "Suggestions rejected", sug(Kind::SuggestionRejected), Some(sug(Kind::SuggestionOffered))),
        tally("trust.auto_sent", "Trust", "Sent automatically", count_of(Kind::DraftAutoSent), None),
        tally(
            "trust.countdown_sent",
            "Trust",
            "Sent because nobody stopped them",
            count_of(Kind::CountdownSent),
            Some(count_of(Kind::CountdownSent) + count_of(Kind::CountdownStopped)),
        ),
        tally(
            "trust.countdown_stopped",
            "Trust",
            "Countdowns you stopped",
            count_of(Kind::CountdownStopped),
            Some(count_of(Kind::CountdownSent) + count_of(Kind::CountdownStopped)),
        ),
        tally("trust.reverted", "Trust", "Put back by you", sug(Kind::SuggestionReverted), None),
        tally(
            "trust.autopilot_reverted",
            "Trust",
            "Autopilots switched back by a rejection or an undo",
            count_of(Kind::AutopilotReverted),
            Some(sug(Kind::SuggestionAccepted)),
        ),
    ];
    tallies.retain(|t| t.n > 0 || t.of.is_some_and(|o| o > 0) || t.key.starts_with("decide."));

    // Decision kinds: the five slowest by p50 of seen-to-decided.
    let mut slowest: Vec<Slowest> = kind_durations
        .into_iter()
        .map(|(a, mut d)| {
            d.sort_unstable();
            Slowest { action: a.to_string(), p50: percentile(&d, 50), p90: percentile(&d, 90), n: d.len() }
        })
        .collect();
    slowest.sort_by(|a, b| b.p50.cmp(&a.p50).then_with(|| a.action.cmp(&b.action)));
    slowest.truncate(5);

    let mut groups: BTreeMap<(String, String), Group> = BTreeMap::new();
    for e in &decisions {
        let key = (
            e.automation.as_ref().map(|t| t.as_str().to_string()).unwrap_or_default(),
            e.action.as_ref().map(|t| t.as_str().to_string()).unwrap_or_default(),
        );
        let g = groups.entry(key).or_default();
        if let Some(d) = e.duration_ms {
            g.0.push(d);
        }
        match e.how {
            Some(How::Approve) => g.1 += 1,
            Some(How::Edit) => g.2 += 1,
            Some(How::Reject) => g.3 += 1,
            _ => {}
        }
    }
    for e in of_kind(Kind::DraftAutoSent) {
        let key = (
            e.automation.as_ref().map(|t| t.as_str().to_string()).unwrap_or_default(),
            e.action.as_ref().map(|t| t.as_str().to_string()).unwrap_or_default(),
        );
        groups.entry(key).or_default().4 += 1;
    }
    let mut automations: Vec<PerAutomation> = groups
        .into_iter()
        .map(|((automation, action), (mut d, approved, edited, rejected, auto_sent))| {
            d.sort_unstable();
            PerAutomation {
                automation,
                action,
                p50: percentile(&d, 50),
                p90: percentile(&d, 90),
                n: approved + edited + rejected,
                approved,
                edited,
                rejected,
                auto_sent,
            }
        })
        .collect();
    automations.sort_by(|a, b| b.n.cmp(&a.n).then_with(|| a.automation.cmp(&b.automation)));
    Summary { measures, tallies, slowest, automations }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(s: &str) -> Tag {
        Tag::new(s).expect("tag")
    }

    fn at(h: i64) -> DateTime<Utc> {
        "2026-12-01T00:00:00Z".parse::<DateTime<Utc>>().expect("time") + Duration::hours(h)
    }

    fn ev(kind: Kind, h: i64) -> Event {
        Event::new(&tag("s1"), kind, at(h))
    }

    #[test]
    fn every_field_an_event_holds_is_listed_and_none_is_text() {
        let mut e = ev(Kind::DraftDecided, 0);
        e.element = Some(tag("inbox.approve"));
        e.entity = Some(tag("a1"));
        e.automation = Some(tag("pr-review"));
        e.action = Some(tag("pr-comment"));
        e.how = Some(How::Edit);
        e.bucket = Some(Bucket::Under10);
        e.count = Some(2);
        e.duration_ms = Some(5);
        e.flag = Some(true);
        let json = serde_json::to_value(&e).expect("json");
        let mut keys: Vec<&str> = json.as_object().expect("object").keys().map(String::as_str).collect();
        let mut listed = Event::FIELDS.to_vec();
        keys.sort_unstable();
        listed.sort_unstable();
        assert_eq!(keys, listed, "FIELDS lists exactly what an event holds");
        // The only strings are ids (Tag), closed spellings, and the wall clock: nothing else can carry a sentence.
        for (k, v) in json.as_object().expect("object") {
            if let Some(s) = v.as_str() {
                assert!(
                    ["session", "kind", "element", "entity", "automation", "action", "how", "bucket", "at"].contains(&k.as_str()),
                    "{k} holds a string"
                );
                assert!(s.len() <= Tag::MAX + 8, "{k} is short");
            }
        }
        assert_eq!(e.cells().len(), Event::FIELDS.len());
    }

    #[test]
    fn a_free_text_field_is_refused_when_reading() {
        let sentence = r#"{"session":"s","kind":"click","element":"a b","mono_ms":1,"at":"2026-12-01T00:00:00Z"}"#;
        assert!(serde_json::from_str::<Event>(sentence).is_err(), "a space is not an id");
        let extra = r#"{"session":"s","kind":"click","text":"hello","mono_ms":1,"at":"2026-12-01T00:00:00Z"}"#;
        assert!(serde_json::from_str::<Event>(extra).is_err(), "an unknown field is refused");
        assert!(Tag::new(&"a".repeat(65)).is_err());
        assert!(Tag::new("").is_err());
        assert!(Tag::new("inbox.approve").is_ok());
        assert!(Tag::new("x\u{202e}y").is_err());
        assert!(Tag::new("<script>").expect_err("not an id").to_string().contains("not an id"));
    }

    #[test]
    fn edits_are_sized_never_quoted() {
        assert_eq!(edit_bucket("same", "same"), Bucket::Same);
        assert_eq!(edit_bucket(&"a".repeat(100), &format!("{}b{}", "a".repeat(50), "a".repeat(49))), Bucket::Under10);
        assert_eq!(edit_bucket(&"a".repeat(100), &format!("{}{}", "a".repeat(70), "b".repeat(10))), Bucket::Under50);
        assert_eq!(edit_bucket("hello there", "totally different"), Bucket::Over50);
        assert_eq!(Bucket::of(0, 0), Bucket::Same);
        assert_eq!(Bucket::of(1, 0), Bucket::Over50);
    }

    #[test]
    fn percentiles_are_nearest_rank() {
        assert_eq!(percentile(&[], 50), None);
        assert_eq!(percentile(&[7], 90), Some(7));
        let v: Vec<u64> = (1..=10).collect();
        assert_eq!((percentile(&v, 50), percentile(&v, 90)), (Some(5), Some(9)));
    }

    #[test]
    fn only_the_pages_own_kinds_may_come_from_the_page() {
        assert!(Kind::Click.from_page() && Kind::DraftSeen.from_page());
        assert!(!Kind::DraftDecided.from_page() && !Kind::NotificationSent.from_page() && !Kind::InboxSample.from_page());
        for k in Kind::ALL {
            assert_eq!(k.as_str().parse::<Kind>().expect("round trip"), *k);
        }
    }

    #[test]
    fn questions_are_timed_by_whether_the_recommendation_was_taken_and_left_ones_counted() {
        let q = |kind: Kind, el: &str, ms: u64, shown: u32, taken: bool| Event {
            element: Some(tag(el)),
            count: Some(shown),
            duration_ms: Some(ms),
            flag: Some(taken),
            ..ev(kind, 3)
        };
        let evs = vec![
            q(Kind::QuestionResolved, "refused", 1_000, 1, true),
            q(Kind::QuestionResolved, "refused", 3_000, 1, true),
            q(Kind::QuestionResolved, "held", 9_000, 1, false),
            q(Kind::QuestionResolved, "problem", 20_000, 0, false),
            q(Kind::QuestionLeft, "held", 5_000, 1, false),
            Event { element: None, ..q(Kind::QuestionLeft, "x", 1, 0, false) },
            Event { element: None, duration_ms: None, ..q(Kind::QuestionResolved, "x", 1, 1, true) },
        ];
        let s = summarise(&evs, at(5));
        assert_eq!(measure(&s, "question.resolve_time_taken").p50, Some(1_000));
        assert_eq!(measure(&s, "question.resolve_time_other").p50, Some(9_000));
        assert_eq!(measure(&s, "question.resolve_time_plain").p50, Some(20_000));
        assert_eq!(measure(&s, "question.resolve_time").n, 4, "a resolved event with no duration is counted, not timed");
        let t = tally_of(&s, "question.taken");
        assert_eq!((t.n, t.of), (3, Some(4)), "taken of those that showed a recommendation");
        let r = tally_of(&s, "question.resolved");
        assert_eq!(r.n, 5);
        assert!(r.parts.contains(&("refused".into(), 2)) && r.parts.contains(&("other".into(), 1)), "{:?}", r.parts);
        let l = tally_of(&s, "question.left");
        assert_eq!((l.n, l.of), (2, Some(7)));
        assert!(l.parts.contains(&("held".into(), 1)) && l.parts.contains(&("other".into(), 1)));
        assert!(Kind::QuestionResolved.from_page() && Kind::QuestionLeft.from_page());
    }

    #[test]
    fn the_page_cannot_say_what_only_hangar_records() {
        let ok: Incoming = serde_json::from_str(r#"{"kind":"click","element":"inbox.approve","mono_ms":5}"#).expect("incoming");
        let e = ok.into_event(&tag("tab1"), at(0)).expect("a page kind");
        assert_eq!((e.kind, e.mono_ms, e.how), (Kind::Click, 5, None));
        let engine_only: Incoming = serde_json::from_str(r#"{"kind":"draft.decided"}"#).expect("incoming");
        assert!(engine_only.into_event(&tag("tab1"), at(0)).is_none());
        assert!(serde_json::from_str::<Incoming>(r#"{"kind":"click","how":"approve"}"#).is_err(), "a field the page may not send");
        assert!(serde_json::from_str::<Incoming>(r#"{"kind":"click","text":"hi"}"#).is_err());
    }

    #[test]
    fn csv_has_a_header_and_a_row_each() {
        let mut e = ev(Kind::Click, 0);
        e.element = Some(tag("inbox.approve"));
        e.bucket = Some(Bucket::Under10);
        let csv = to_csv(&[e]);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], Event::FIELDS.join(","));
        assert!(lines[1].starts_with("s1,click,inbox.approve,,,,,<10%,"));
        assert_eq!(lines[1].split(',').count(), Event::FIELDS.len());
    }

    fn decided(id: &str, h: i64, how: How, ms: u64, action: &str) -> Event {
        let mut e = ev(Kind::DraftDecided, h);
        e.entity = Some(tag(id));
        e.automation = Some(tag("pr-review"));
        e.action = Some(tag(action));
        e.how = Some(how);
        e.duration_ms = Some(ms);
        e
    }

    fn input(id: &str, h: i64, ms: u64, n: u32) -> Event {
        let mut e = ev(Kind::DecisionInput, h);
        e.entity = Some(tag(id));
        e.duration_ms = Some(ms);
        e.count = Some(n);
        e
    }

    fn measure<'a>(s: &'a Summary, key: &str) -> &'a Measure {
        s.measures.iter().find(|m| m.key == key).expect("measure")
    }

    fn tally_of<'a>(s: &'a Summary, key: &str) -> &'a Tally {
        s.tallies.iter().find(|t| t.key == key).expect("tally")
    }

    #[test]
    fn decisions_are_measured_and_the_slowest_kinds_ranked() {
        let mut evs = vec![];
        for (i, (action, ms)) in
            [("a1", 9_000u64), ("a2", 1_000), ("a3", 50_000), ("a4", 2_000), ("a5", 3_000), ("a6", 4_000)].iter().enumerate()
        {
            let id = format!("d{i}");
            let mut ready = ev(Kind::DraftReady, 0);
            ready.entity = Some(tag(&id));
            ready.automation = Some(tag("pr-review"));
            ready.action = Some(tag(action));
            let mut seen = ev(Kind::DraftSeen, 2);
            seen.entity = Some(tag(&id));
            evs.extend([
                ready,
                seen,
                input(&id, 3, *ms, 2),
                decided(&id, 3, if i == 0 { How::Edit } else { How::Approve }, 3_600_000, action),
            ]);
        }
        evs[3].bucket = Some(Bucket::Under10);
        evs.push(decided("d6", 3, How::Reject, 10, "a1"));
        let s = summarise(&evs, at(5));
        let m = measure(&s, "decide.ready_to_seen");
        assert_eq!((m.n, m.p50), (6, Some(7_200_000)));
        assert_eq!(measure(&s, "decide.seen_to_decided").p90, Some(50_000));
        assert_eq!(measure(&s, "decide.inputs").p50, Some(2));
        assert_eq!(measure(&s, "decide.per_sitting").p50, Some(6), "all in one sitting");
        let top: Vec<&str> = s.slowest.iter().map(|x| x.action.as_str()).collect();
        assert_eq!(top, ["a3", "a1", "a6", "a5", "a4"], "five, slowest first");
        assert_eq!(tally_of(&s, "decide.approved").n, 5);
        assert_eq!(tally_of(&s, "decide.rejected").n, 1);
        assert_eq!(tally_of(&s, "decide.edit_size").parts, [("<10%".to_string(), 1)]);
        let row = s.automations.iter().find(|r| r.action == "a1").expect("row");
        assert_eq!((row.n, row.approved, row.edited, row.rejected), (2, 0, 1, 1));
        assert_eq!(s.automations.len(), 6, "one row per automation and action");
        assert_eq!(measure(&s, "decide.ready_to_decided").n, 7);
    }

    #[test]
    fn decisions_in_a_batch_are_measured_apart_from_those_decided_one_at_a_time() {
        let mut evs = vec![];
        for (id, batch, ms, keys) in
            [("s1", false, 20_000u64, 3u32), ("s2", false, 30_000, 5), ("g1", true, 4_000, 1), ("g2", true, 6_000, 1)]
        {
            let mut d = decided(id, 3, How::Approve, 10, "reply");
            d.flag = Some(batch);
            evs.extend([d, input(id, 3, ms, keys)]);
        }
        let s = summarise(&evs, at(5));
        assert_eq!(measure(&s, "decide.grouped_seen_to_decided").p50, Some(4_000), "the lower middle of 4 s and 6 s");
        assert_eq!(measure(&s, "decide.single_seen_to_decided").p50, Some(20_000));
        assert_eq!((measure(&s, "decide.grouped_inputs").p90, measure(&s, "decide.single_inputs").p90), (Some(1), Some(5)));
        assert_eq!(measure(&s, "decide.inputs").n, 4, "the overall measure still counts every decision");
        assert_eq!((tally_of(&s, "decide.batched").n, tally_of(&s, "decide.batched").of), (2, Some(4)));
    }

    #[test]
    fn the_weekly_trend_buckets_by_week_oldest_first() {
        let now = at(24 * 20);
        let mut a = ev(Kind::InboxSample, 0);
        a.count = Some(9);
        let mut b = ev(Kind::InboxSample, 24 * 19);
        b.count = Some(2);
        let s = summarise(&[a, b], now);
        let w = &measure(&s, "wait.inbox_length").weekly;
        assert_eq!(w.len(), TREND_WEEKS);
        assert_eq!(w[TREND_WEEKS - 1], Some(2));
        assert_eq!(w[TREND_WEEKS - 3], Some(9));
        assert_eq!(w[0], None);
    }

    /// #73: failed-run alerts per week, before and after automatic retries, and what the retries saved.
    #[test]
    fn failed_run_alerts_are_counted_per_week_and_automatic_retries_are_tallied() {
        let now = at(24 * 20);
        let alert = |h: i64, retries: u32| {
            let mut e = ev(Kind::FailedRunAlert, h);
            e.count = Some(retries);
            e
        };
        // Three alerts in the oldest week with data, none in the next, one after retries in the latest.
        let mut evs = vec![alert(0, 0), alert(24, 0), alert(48, 0), alert(24 * 19, 2)];
        evs.extend([ev(Kind::RunAutoRetry, 24 * 15), ev(Kind::RunAutoRetry, 24 * 16), ev(Kind::RunAutoRecovered, 24 * 16)]);
        let s = summarise(&evs, now);
        let w = &measure(&s, "notify.failed_per_week").weekly;
        assert_eq!((w[TREND_WEEKS - 1], w[TREND_WEEKS - 2], w[TREND_WEEKS - 3]), (Some(1), Some(0), Some(3)), "{w:?}");
        assert_eq!(w[0], None, "weeks before the log began have no sample");
        let t = tally_of(&s, "notify.failed_after_retries");
        assert_eq!((t.n, t.of), (1, Some(4)));
        assert_eq!(tally_of(&s, "retry.planned").n, 2);
        let r = tally_of(&s, "retry.recovered");
        assert_eq!((r.n, r.of), (1, Some(2)));
        assert_eq!(measure(&summarise(&[], now), "notify.failed_per_week").n, 0);
    }

    /// #75: decisions per week, and how often Stop is used against sends nobody stopped.
    #[test]
    fn decisions_are_counted_per_week_and_a_delayed_send_is_tallied_against_its_stops() {
        let now = at(24 * 20);
        let evs = vec![
            ev(Kind::DraftDecided, 0),
            ev(Kind::DraftDecided, 24),
            ev(Kind::DraftDecided, 24 * 19),
            ev(Kind::CountdownSent, 24 * 18),
            ev(Kind::CountdownSent, 24 * 19),
            ev(Kind::CountdownSent, 24 * 19),
            ev(Kind::CountdownStopped, 24 * 19),
        ];
        let s = summarise(&evs, now);
        let w = &measure(&s, "decide.per_week").weekly;
        assert_eq!((w[TREND_WEEKS - 1], w[TREND_WEEKS - 2], w[TREND_WEEKS - 3]), (Some(1), Some(0), Some(2)), "{w:?}");
        let (sent, stopped) = (tally_of(&s, "trust.countdown_sent"), tally_of(&s, "trust.countdown_stopped"));
        assert_eq!((sent.n, sent.of, stopped.n, stopped.of), (3, Some(4), 1, Some(4)));
        assert_eq!(tally_of(&s, "decide.undone").of, Some(6), "a countdown send is a send");
        assert_eq!(measure(&summarise(&[], now), "decide.per_week").n, 0);
    }

    #[test]
    fn notifications_are_followed_to_what_the_owner_did() {
        let mut evs = vec![];
        for (id, seen, acted) in [("n1", true, true), ("n2", true, false), ("n3", false, false)] {
            let mut n = ev(Kind::NotificationSent, 0);
            n.entity = Some(tag(id));
            n.element = Some(tag("macos.approval"));
            evs.push(n);
            if seen {
                let mut s = ev(Kind::DraftSeen, 1);
                s.entity = Some(tag(id));
                evs.push(s);
            }
            if acted {
                evs.push(decided(id, 2, How::Approve, 1, "x"));
            }
        }
        let s = summarise(&evs, at(3));
        assert_eq!((tally_of(&s, "notify.seen").n, tally_of(&s, "notify.acted").n, tally_of(&s, "notify.ignored").n), (2, 1, 1));
        assert_eq!(measure(&s, "notify.to_action").p50, Some(2 * 3_600_000));
        assert_eq!(measure(&s, "notify.per_day").p50, Some(3));
    }

    /// #50: held, folded and snoozed are counted, as counts only; none of them can be posted by the page.
    #[test]
    fn held_folded_and_snoozed_notifications_are_counted() {
        let mut folded = ev(Kind::NotificationFolded, 0);
        folded.element = Some(tag("slack.quiet"));
        folded.count = Some(3);
        let mut other = ev(Kind::NotificationFolded, 1);
        other.count = None;
        let mut set = ev(Kind::SnoozeSet, 0);
        set.element = Some(tag("draft"));
        set.duration_ms = Some(3_600_000);
        let evs = vec![
            ev(Kind::NotificationHeld, 0),
            ev(Kind::NotificationHeld, 0),
            folded,
            other,
            set.clone(),
            set,
            ev(Kind::SnoozeReturned, 2),
        ];
        let s = summarise(&evs, at(3));
        assert_eq!(tally_of(&s, "notify.held").n, 2);
        assert_eq!(tally_of(&s, "notify.folded").n, 3, "the alerts folded, not the messages");
        let snoozed = tally_of(&s, "notify.snoozed");
        assert_eq!(snoozed.n, 2);
        let back = tally_of(&s, "notify.snooze_returned");
        assert_eq!((back.n, back.of), (1, Some(2)));
        for k in [Kind::NotificationFolded, Kind::SnoozeSet, Kind::SnoozeReturned, Kind::NotificationHeld] {
            assert!(!k.from_page(), "{k}: only Hangar records it");
        }
    }

    /// #80: replies in chat are counted by the verb asked for; only Hangar records them.
    #[test]
    fn chat_replies_are_counted_and_the_ones_not_understood_are_a_share_of_them() {
        let reply = |what: &str| {
            let mut e = ev(Kind::ChatReply, 0);
            e.element = Some(tag(what));
            e
        };
        let evs = vec![reply("snooze"), reply("why"), reply("unknown"), reply("reject")];
        let s = summarise(&evs, at(3));
        assert_eq!(tally_of(&s, "chat.replies").n, 4);
        let unknown = tally_of(&s, "chat.reply_unknown");
        assert_eq!((unknown.n, unknown.of), (1, Some(4)));
        assert!(!Kind::ChatReply.from_page());
    }

    #[test]
    fn decisions_and_notification_times_are_told_per_channel() {
        let mut evs = vec![];
        for (id, chat, ms) in [("d1", "telegram", 40_000u64), ("d2", "slack", 90_000), ("d3", "telegram", 20_000), ("d4", "inbox", 5_000)] {
            let mut n = ev(Kind::NotificationSent, 0);
            n.entity = Some(tag(id));
            n.element = Some(tag(&format!("{chat}.approval")));
            evs.push(n);
            let mut d = decided(id, 1, How::Approve, ms, "x");
            d.element = Some(tag(chat));
            evs.push(d);
        }
        // An older decision names no channel: it was the Inbox.
        evs.push(decided("d5", 1, How::Reject, 1, "x"));
        let s = summarise(&evs, at(3));
        let by = tally_of(&s, "decide.by_channel");
        assert_eq!((by.n, by.of), (5, Some(5)));
        assert_eq!(by.parts, [("inbox".to_string(), 2), ("telegram".to_string(), 2), ("slack".to_string(), 1)]);
        assert_eq!(measure(&s, "notify.to_action_telegram").n, 2);
        assert_eq!(measure(&s, "notify.to_action_slack").n, 1);
        assert_eq!(measure(&s, "notify.to_action_slack").p50, Some(3_600_000));
    }

    #[test]
    fn pages_search_errors_and_the_funnel_are_counted() {
        let mut evs = vec![ev(Kind::ViewEnter, 0), ev(Kind::ViewEnter, 0), ev(Kind::ViewEnter, 10)];
        for n in [0u32, 3] {
            let mut l = ev(Kind::ViewLeave, 0);
            l.count = Some(n);
            evs.push(l);
        }
        for (flag, ms) in [(true, 0u64), (false, 4_000)] {
            let mut x = ev(Kind::SearchUsed, 0);
            x.flag = Some(flag);
            x.duration_ms = Some(ms);
            evs.push(x);
        }
        for k in ["conflict", "conflict", "server"] {
            let mut t = ev(Kind::ToastError, 0);
            t.element = Some(tag(k));
            evs.push(t);
        }
        evs.push(ev(Kind::ToastError, 0));
        for k in [
            Kind::NewOpened,
            Kind::NewDrafted,
            Kind::NewSaved,
            Kind::FixHandEdit,
            Kind::HelpOpen,
            Kind::RageClick,
            Kind::Retry,
            Kind::NavBack,
            Kind::NavForward,
            Kind::ActionRefused,
        ] {
            evs.push(ev(k, 0));
        }
        let mut saved = ev(Kind::NewSaved, 0);
        saved.entity = Some(tag("auto1"));
        let mut run = ev(Kind::NewFirstRun, 3);
        run.entity = Some(tag("auto1"));
        let mut fix_opened = ev(Kind::FixOpened, 0);
        fix_opened.entity = Some(tag("fix-a"));
        let mut fixed = ev(Kind::FixApplied, 0);
        fixed.entity = Some(tag("fix-a"));
        fixed.at += Duration::minutes(5);
        let mut good = ev(Kind::SetupFirstGoodRun, 1);
        good.duration_ms = Some(60_000);
        evs.extend([saved, run, fix_opened, fixed, good]);
        let s = summarise(&evs, at(11));
        assert_eq!(measure(&s, "nav.pages_per_sitting").n, 2, "two sittings: a gap of ten hours");
        assert_eq!((tally_of(&s, "nav.dead_ends").n, tally_of(&s, "nav.dead_ends").of), (1, Some(3)));
        assert_eq!((tally_of(&s, "nav.search_empty").n, measure(&s, "nav.time_to_find").p50), (1, Some(4_000)));
        let errs = tally_of(&s, "errors.toasts");
        assert_eq!(errs.n, 4);
        assert_eq!(errs.parts, [("conflict".to_string(), 2), ("other".to_string(), 1), ("server".to_string(), 1)]);
        assert_eq!(measure(&s, "setup.new_to_first_run").p50, Some(3 * 3_600_000));
        assert_eq!(measure(&s, "setup.fix_to_applied").p50, Some(5 * 60_000));
        assert_eq!(measure(&s, "setup.init_to_first_good_run").p50, Some(60_000));
        assert_eq!(tally_of(&s, "setup.new_saved").of, Some(1));
    }

    #[test]
    fn first_run_setup_is_measured_by_its_first_shadow_draft_and_where_it_was_left() {
        let mut first = ev(Kind::SetupFirstGoodTry, 1);
        first.duration_ms = Some(90_000);
        let mut left = ev(Kind::SetupAbandoned, 2);
        left.element = Some(tag("check"));
        let mut left_again = ev(Kind::SetupAbandoned, 3);
        left_again.element = Some(tag("check"));
        let mut other = ev(Kind::SetupAbandoned, 4);
        other.element = None;
        let s = summarise(&[ev(Kind::SetupStep, 0), first, left, left_again, other], at(5));
        assert_eq!(measure(&s, "setup.init_to_first_good_try").p50, Some(90_000));
        let t = tally_of(&s, "setup.abandoned");
        assert_eq!(t.n, 3);
        assert_eq!(t.parts, [("check".to_string(), 2), ("other".to_string(), 1)]);
        assert!(!Kind::SetupStep.from_page() && !Kind::SetupFirstGoodTry.from_page(), "only Hangar records these");
        assert!(!Kind::SetupAbandoned.from_page(), "the page asks the server, which records it once per attempt");
    }

    #[test]
    fn a_draft_decided_again_after_an_undo_is_one_decision() {
        let mut undone = ev(Kind::DraftUndone, 1);
        undone.entity = Some(tag("d1"));
        // Approved, undone, edited and approved again: one decision (the last), one undo, one send.
        let evs = [decided("d1", 0, How::Approve, 1_000, "x"), undone.clone(), decided("d1", 2, How::Edit, 9_000, "x")];
        let s = summarise(&evs, at(3));
        assert_eq!((tally_of(&s, "decide.approved").n, tally_of(&s, "decide.edited").n, tally_of(&s, "decide.edited").of), (0, 1, Some(1)));
        assert_eq!(measure(&s, "decide.ready_to_decided").n, 1);
        assert_eq!(measure(&s, "decide.ready_to_decided").p50, Some(9_000));
        assert_eq!((tally_of(&s, "decide.undone").n, tally_of(&s, "decide.undone").of), (1, Some(1)), "one draft was sent");
        // Undone and not decided again: it is pending, so it is no decision.
        let s = summarise(&[decided("d1", 0, How::Approve, 1_000, "x"), undone], at(3));
        assert_eq!(tally_of(&s, "decide.approved").n, 0);
        assert_eq!(s.automations.len(), 0);
        // Events with no draft id cannot be matched: a decision stands, an undo is only counted.
        let mut anon = decided("d2", 0, How::Reject, 5, "x");
        anon.entity = None;
        let s = summarise(&[anon, ev(Kind::DraftUndone, 1)], at(3));
        assert_eq!((tally_of(&s, "decide.rejected").n, tally_of(&s, "decide.undone").n), (1, 1));
    }

    #[test]
    fn a_wait_for_hangars_own_check_is_kept_apart_from_holds_only_the_owner_can_clear() {
        let mut own = ev(Kind::HoldReleased, 0);
        own.duration_ms = Some(60_000);
        let mut verify = ev(Kind::HoldReleased, 0);
        verify.duration_ms = Some(3_000);
        verify.element = Some(tag("verify"));
        let s = summarise(&[own, verify], at(1));
        assert_eq!((measure(&s, "wait.held").n, measure(&s, "wait.held").p50), (1, Some(60_000)));
        assert_eq!((measure(&s, "wait.verify").n, measure(&s, "wait.verify").p50), (1, Some(3_000)));
    }

    #[test]
    fn notifications_are_counted_per_channel_and_per_day_with_quiet_days_as_zero() {
        let day = |d: i64, h: i64, channel: &str, id: Option<&str>| {
            let mut n = ev(Kind::NotificationSent, d * 24 + h);
            n.element = Some(tag(&format!("{channel}.approval")));
            n.entity = id.map(tag);
            n
        };
        let evs = [day(0, 1, "macos", Some("a")), day(0, 2, "macos", None), day(3, 1, "slack", Some("b")), ev(Kind::Click, 0)];
        let s = summarise(&evs, at(3 * 24 + 5));
        let macos = measure(&s, "notify.per_day.macos");
        assert_eq!(
            (macos.n, macos.p50, macos.label.as_str()),
            (4, Some(0), "Notifications per day: macos"),
            "four days, two of them quiet"
        );
        assert_eq!((measure(&s, "notify.per_day.slack").n, measure(&s, "notify.per_day.slack").p50), (4, Some(0)));
        let total = measure(&s, "notify.per_day");
        assert_eq!((total.n, total.p90), (4, Some(2)), "quiet days are in the total too");
        let sent = tally_of(&s, "notify.sent");
        assert_eq!((sent.n, sent.parts.clone()), (3, vec![("macos".to_string(), 2), ("slack".to_string(), 1)]));
        assert_eq!(tally_of(&s, "notify.ignored").parts, [("macos".to_string(), 1), ("slack".to_string(), 1)]);
        let keys: Vec<&str> = s.measures.iter().map(|m| m.key.as_str()).collect();
        let pos = keys.iter().position(|k| *k == "notify.per_day").expect("total");
        assert_eq!(&keys[pos + 1..pos + 3], ["notify.per_day.macos", "notify.per_day.slack"], "channels follow the total");
    }

    #[test]
    fn the_new_funnel_has_a_time_for_each_step_joined_on_ids() {
        let step = |kind, min: i64, entity: &str, element: Option<&str>| {
            let mut e = ev(kind, 0);
            e.at += Duration::minutes(min);
            e.entity = Some(tag(entity));
            e.element = element.map(tag);
            e
        };
        // Two flows in flight (a, b), flow a drafted twice, saved in the other order of their drafts.
        let evs = [
            step(Kind::NewOpened, 0, "flow-a", None),
            step(Kind::NewOpened, 1, "flow-b", None),
            step(Kind::NewDrafted, 4, "draft-a1", Some("flow-a")),
            step(Kind::NewDrafted, 6, "draft-b", Some("flow-b")),
            step(Kind::NewDrafted, 8, "draft-a2", Some("flow-a")),
            step(Kind::NewSaved, 10, "auto-b", Some("draft-b")),
            step(Kind::NewSaved, 12, "auto-a", Some("draft-a2")),
            step(Kind::NewEnabled, 25, "auto-a", None),
            // Joins nothing: a run of an unknown automation, a save of a draft never seen.
            step(Kind::NewFirstRun, 5, "unknown", None),
            step(Kind::NewSaved, 6, "auto-x", Some("draft-x")),
        ];
        let s = summarise(&evs, at(1));
        let opened_to_drafted = measure(&s, "setup.new_opened_to_drafted");
        // a: 0 to its first draft at 4 min; b: 1 to 6 min. The redraft adds no sample.
        assert_eq!((opened_to_drafted.n, opened_to_drafted.p50, opened_to_drafted.p90), (2, Some(4 * 60_000), Some(5 * 60_000)));
        let drafted_to_saved = measure(&s, "setup.new_drafted_to_saved");
        // b: 6 to 10 min; a: its second draft (8) to 12 min. Each save is measured from its own draft.
        assert_eq!((drafted_to_saved.n, drafted_to_saved.p50), (2, Some(4 * 60_000)));
        let enabled = measure(&s, "setup.new_saved_to_enabled");
        assert_eq!((enabled.n, enabled.p50), (1, Some(13 * 60_000)));
        assert_eq!(measure(&s, "setup.new_to_first_run").n, 0);
        let drafted = tally_of(&s, "setup.new_drafted");
        assert_eq!((drafted.n, drafted.of), (2, Some(2)), "drafted once per flow, a redraft included");
    }

    #[test]
    fn the_new_funnel_says_which_path_made_the_automation() {
        // #48: the same step names, with `how` saying from a sentence or from an example; a step with no `how`
        // (an older log) counts as a sentence.
        let step = |kind, entity: &str, how: Option<How>| {
            let mut e = ev(kind, 0);
            e.entity = Some(tag(entity));
            e.how = how;
            e
        };
        let evs = [
            step(Kind::NewDrafted, "d1", Some(How::FromSentence)),
            step(Kind::NewDrafted, "d2", Some(How::FromExample)),
            step(Kind::NewDrafted, "d3", Some(How::FromExample)),
            step(Kind::NewDrafted, "d4", None),
            step(Kind::NewSaved, "auto-s", Some(How::FromSentence)),
            step(Kind::NewSaved, "auto-e", Some(How::FromExample)),
            step(Kind::NewFirstRun, "auto-e", None),
            step(Kind::NewFirstRun, "auto-s", None),
            step(Kind::NewEnabled, "auto-s", None),
        ];
        let s = summarise(&evs, at(1));
        let n = |key: &str| (tally_of(&s, key).n, tally_of(&s, key).of);
        assert_eq!(n("setup.new_drafted_sentence"), (2, None));
        assert_eq!(n("setup.new_drafted_example"), (2, None));
        assert_eq!((n("setup.new_saved_sentence"), n("setup.new_saved_example")), ((1, None), (1, None)));
        assert_eq!(n("setup.new_first_run_example"), (1, Some(1)), "only the example's automation counts");
        assert_eq!(n("setup.new_enabled_example"), (0, Some(1)), "nothing enabled from an example yet");
    }

    #[test]
    fn fix_flows_are_joined_on_the_problem_so_two_in_flight_never_cross() {
        let step = |kind, min: i64, entity: Option<&str>| {
            let mut e = ev(kind, 0);
            e.at += Duration::minutes(min);
            e.entity = entity.map(tag);
            e
        };
        let evs = [
            step(Kind::FixOpened, 0, Some("fix-a")),
            step(Kind::FixOpened, 1, Some("fix-b")),
            step(Kind::FixApplied, 6, Some("fix-a")),
            step(Kind::FixApplied, 7, Some("fix-b")),
            step(Kind::FixApplied, 8, None),
            step(Kind::FixApplied, 9, Some("fix-never-opened")),
        ];
        let m = summarise(&evs, at(1));
        let m = measure(&m, "setup.fix_to_applied");
        assert_eq!((m.n, m.p50), (2, Some(6 * 60_000)), "a: 6 min, b: 6 min");
    }

    #[test]
    fn a_fix_is_measured_from_the_latest_opening_of_its_problem_and_a_gap_over_an_hour_is_dropped() {
        let step = |kind, min: i64, entity: &str| {
            let mut e = ev(kind, 0);
            e.at += Duration::minutes(min);
            e.entity = Some(tag(entity));
            e
        };
        // Opened at 0 and left; opened again at 20; applied at 26: from the second opening (6 min).
        let s =
            summarise(&[step(Kind::FixOpened, 0, "fix-a"), step(Kind::FixOpened, 20, "fix-a"), step(Kind::FixApplied, 26, "fix-a")], at(2));
        assert_eq!(measure(&s, "setup.fix_to_applied").p50, Some(6 * 60_000));
        // The same problem fixed twice: each apply from its own opening, not from the first.
        let twice = [
            step(Kind::FixOpened, 0, "fix-a"),
            step(Kind::FixApplied, 4, "fix-a"),
            step(Kind::FixOpened, 200, "fix-a"),
            step(Kind::FixApplied, 209, "fix-a"),
        ];
        let m = summarise(&twice, at(5));
        let m = measure(&m, "setup.fix_to_applied");
        assert_eq!((m.n, m.p50, m.p90), (2, Some(4 * 60_000), Some(9 * 60_000)));
        // An opening more than an hour before is no fix time.
        let s = summarise(&[step(Kind::FixOpened, 0, "fix-a"), step(Kind::FixApplied, 90, "fix-a")], at(2));
        assert_eq!(measure(&s, "setup.fix_to_applied").n, 0);
    }

    #[test]
    fn a_change_is_measured_from_its_own_opening_and_counted_as_unchanged_widening_and_refused() {
        let step = |kind, min: i64, entity: &str, count: Option<u32>, flag: Option<bool>| {
            let mut e = ev(kind, 0);
            e.at += Duration::minutes(min);
            e.entity = Some(tag(entity));
            e.count = count;
            e.flag = flag;
            e
        };
        let evs = [
            step(Kind::ChangeOpened, 0, "chg-a", None, None),
            step(Kind::ChangeOpened, 1, "chg-b", None, None),
            step(Kind::ChangeOpened, 2, "chg-c", None, None),
            step(Kind::ChangeProposed, 3, "chg-a", Some(2), None),
            step(Kind::ChangeProposed, 3, "chg-b", Some(0), None),
            step(Kind::ChangeApplied, 4, "chg-a", Some(1), Some(false)),
            step(Kind::ChangeApplied, 7, "chg-b", Some(0), Some(true)),
            step(Kind::ChangeApplied, 200, "chg-c", Some(0), Some(true)),
            step(Kind::ChangeRefused, 9, "chg-c", None, None),
        ];
        let s = summarise(&evs, at(5));
        let m = measure(&s, "change.opened_to_applied");
        assert_eq!((m.n, m.p50), (2, Some(4 * 60_000)), "a: 4 min, b: 6 min; c was open for over an hour");
        let t = |k: &str| tally_of(&s, k);
        assert_eq!((t("change.opened").n, t("change.applied").n, t("change.applied").of), (3, 3, Some(3)));
        assert_eq!((t("change.unchanged").n, t("change.unchanged").of), (2, Some(3)));
        assert_eq!((t("change.widening_ticked").n, t("change.widening_ticked").of), (1, Some(2)));
        assert_eq!(t("change.refused").n, 1);
        assert!(!Kind::ChangeApplied.from_page() && !Kind::ChangeProposed.from_page() && !Kind::ChangeRefused.from_page());
        assert!(Kind::ChangeOpened.from_page(), "only the opening is the page's to say");
    }

    #[test]
    fn fix_all_safe_is_counted_by_openings_batches_whole_ones_and_fixes() {
        let applied = |h: i64, count: u32, whole: bool| {
            let mut e = ev(Kind::FixAllApplied, h);
            e.count = Some(count);
            e.flag = Some(whole);
            e
        };
        let evs =
            [ev(Kind::FixAllOpened, 0), ev(Kind::FixAllOpened, 1), ev(Kind::FixAllOpened, 2), applied(3, 4, true), applied(4, 2, false)];
        let s = summarise(&evs, at(5));
        let t = |k: &str| tally_of(&s, k);
        assert_eq!((t("fixall.opened").n, t("fixall.applied").n, t("fixall.applied").of), (3, 2, Some(3)));
        assert_eq!((t("fixall.whole").n, t("fixall.whole").of), (1, Some(2)));
        assert_eq!(t("fixall.fixes").n, 6);
        let refused = |why: &str| {
            let mut e = ev(Kind::FixAllRefused, 1);
            e.element = Some(tag(why));
            e
        };
        let s = summarise(&[refused("stale"), refused("stale"), refused("no_load"), refused("gone")], at(5));
        let t = |k: &str| tally_of(&s, k);
        assert_eq!((t("fixall.refused").n, t("fixall.refused_stale").n, t("fixall.refused_no_load").n), (4, 2, 1));
        assert!(!Kind::FixAllRefused.from_page());
        assert!(!Kind::FixAllOpened.from_page() && !Kind::FixAllApplied.from_page(), "only Hangar says it, never the page");
        assert_eq!(Kind::FixAllOpened.as_str(), "fixall.opened");
    }

    #[test]
    fn refused_changes_are_told_apart_by_why() {
        let refused = |why: &str| {
            let mut e = ev(Kind::ChangeRefused, 0);
            e.element = Some(tag(why));
            e
        };
        let s = summarise(
            &[refused("stale"), refused("stale"), refused("no_load"), refused("verify"), refused("stuck"), refused("widening")],
            at(1),
        );
        let t = |k: &str| tally_of(&s, k).n;
        assert_eq!((t("change.refused"), t("change.refused_stale"), t("change.refused_no_load"), t("change.refused_verify")), (6, 2, 1, 1));
        assert_eq!(t("change.refused_stuck"), 1);
    }

    #[test]
    fn nothing_recorded_summarises_to_empty_measures() {
        let s = summarise(&[], at(0));
        assert!(s.measures.iter().all(|m| m.n == 0 && m.p50.is_none() && m.weekly.iter().all(Option::is_none)));
        assert!(s.slowest.is_empty() && s.automations.is_empty());
        assert!(s.tallies.iter().all(|t| t.key.starts_with("decide.")));
    }

    #[test]
    fn automatic_sends_and_reverted_autopilots_are_counted_per_automation_and_in_the_trust_tallies() {
        let mut sent = ev(Kind::DraftAutoSent, 1);
        sent.automation = Some(tag("pr-digest"));
        sent.action = Some(tag("team-note"));
        let evs = vec![sent.clone(), sent, ev(Kind::SuggestionAccepted, 0), ev(Kind::AutopilotReverted, 2)];
        let s = summarise(&evs, at(5));
        let row = s.automations.iter().find(|r| r.automation == "pr-digest").expect("row");
        assert_eq!((row.auto_sent, row.n), (2, 0));
        assert_eq!((tally_of(&s, "trust.auto_sent").n, tally_of(&s, "trust.autopilot_reverted").n), (2, 1));
        assert_eq!(tally_of(&s, "trust.autopilot_reverted").of, Some(1));
    }
    #[test]
    fn time_to_the_first_action_runs_from_the_sittings_start_to_its_first_decision() {
        let mut look = ev(Kind::ViewEnter, 0);
        look.at = at(0);
        let mut act = ev(Kind::QuestionResolved, 0);
        act.at = at(0) + Duration::seconds(12);
        let mut act2 = ev(Kind::DraftDecided, 0);
        act2.at = at(0) + Duration::seconds(40);
        // A second sitting, ten hours later, in which the owner only looks: no sample.
        let mut only_looking = ev(Kind::ViewEnter, 10);
        only_looking.at = at(10);
        let s = summarise(&[look, act2, act, only_looking], at(11));
        let m = measure(&s, "nav.time_to_first_action");
        assert_eq!((m.n, m.p50), (1, Some(12_000)), "the first action, not the second; a sitting without one adds nothing");
    }
}
