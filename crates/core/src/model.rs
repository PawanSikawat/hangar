//! Runtime records: what running automations produce. Persisted by `hangar-store`,
//! served by the API as JSON with exactly these field names.

use crate::outside::{Outside, WebUrl};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::enums::{
    CaseStatus, CheckStatus, Closure, DraftStatus, ItemStatus, Owner, Policy, Priority, RunStatus, TriageState, TriggerKind,
};

/// A new, time-ordered id.
pub fn new_id() -> String {
    uuid::Uuid::now_v7().simple().to_string()
}

/// One execution of an automation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub automation_id: String,
    pub case_id: Option<String>,
    pub trigger: TriggerKind,
    pub title: String,
    pub status: RunStatus,
    /// Derived from the run's action items; see [`crate::closure`].
    pub closure: Closure,
    /// The agent's summary once finished, or why it failed.
    /// The agent's own summary: outside text (#8).
    pub summary: Option<Outside<String>>,
    pub error: Option<String>,
    /// Manual-run inputs.
    pub inputs: Value,
    /// The event that started it, for event and follow-up runs.
    pub event: Option<Value>,
    pub findings: Vec<crate::result::Finding>,
    pub cost_usd: Option<f64>,
    /// The AI tool that ran it (`None` for a command executor or a run that
    /// never started).
    #[serde(default)]
    pub agent: Option<crate::enums::Agent>,
    /// The model the tool was asked to use, when one was set.
    #[serde(default)]
    pub model: Option<String>,
    /// Tokens used (input + output), for tools that report usage rather than cost.
    #[serde(default)]
    pub tokens: Option<u64>,
    /// How each step went, as the agent reported it.
    #[serde(default)]
    pub steps: Vec<crate::result::StepReport>,
    /// A deadline the run reported for its work.
    #[serde(default)]
    pub deadline: Option<Deadline>,
    /// What the run was given: knowledge versions, and for a re-run what it re-ran.
    #[serde(default)]
    pub context: RunContext,
    /// What kind of run this is (#64), set by the code that creates it and never worked out from a
    /// name. Everything that treats a run differently (cleanup, friction, the autopilot, lists)
    /// reads this.
    pub kind: RunKind,
    /// The eval set this run belongs to (#3), for every kind but `real`: which set to look it up
    /// in, never what kind of run it is. A run that is not real never acts, never leaves anything
    /// in the Inbox or action items, and is left out of every list of runs unless asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eval: Option<String>,
    /// What stopped it, when one of its own limits did (#14): recorded from
    /// the executor's error kind, never from text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<StopReason>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// A limit that stopped a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StopReason {
    /// Its time limit (`timeout_secs`, or the default).
    Timeout { limit_secs: u64 },
    /// A cost cap Claude Code stopped at, and whose it was.
    Budget { cap_usd: f64, source: CapSource },
}

crate::str_enum! {
    /// Why a failed run's cause is one that passes on its own (#73). Decided from what the tool
    /// reports as structured data (its result's error fields) or from the executor's own timeout,
    /// never from words an agent or an outsider could write.
    pub enum Passing {
        /// The provider refused for now (HTTP 429, or a rate-limit error type).
        RateLimited => "rate_limited",
        /// The provider or its service was down or overloaded (HTTP 5xx, an overloaded error).
        Unavailable => "unavailable",
        /// The tool could not reach the provider at all (a refused or lost connection).
        Network => "network",
        /// It timed out before it made a single tool call.
        Timeout => "timeout",
    }
}

/// How a run fits a chain of automatic retries (#73): which run began it and which attempt this
/// is, what ended it, and why no retry followed. Written by Hangar only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutoRetry {
    /// The first attempt of the chain (its own id for the first attempt).
    pub root: String,
    /// 0 for the first attempt, 1 and 2 for the retries.
    pub attempt: u8,
    /// How many retries the chain was allowed when this attempt ended (`auto_retry_waits_secs`).
    pub of: u8,
    /// The passing cause this attempt failed with, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<Passing>,
    /// Why this failed attempt was not retried (it may have acted, the retries ran out, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_retried: Option<String>,
}

crate::str_enum! {
    /// Which setting a run's cost cap came from: the tightest one applies.
    pub enum CapSource {
        /// The automation's own `executor.max_budget_usd`.
        Own => "own",
        /// The home's `budget.per_run_usd`.
        PerRun => "per_run",
        /// What a monthly budget had left.
        Month => "month",
        /// This run's own cap (a re-run's, or an eval's).
        Run => "run",
    }
}

crate::str_enum! {
    /// What a run is for (#64).
    pub enum RunKind {
        /// A run of a saved automation: it acts, and leaves findings, items and drafts.
        Real => "real",
        /// A run of an eval set (#3): it never acts or shows up as real work.
        Eval => "eval",
        /// A try of a draft made from an example (#47, #48): an eval-like run whose folders and
        /// text are removed when it ends.
        Shadow => "shadow",
        /// The twin of a real run on another model (#14): it only informs its trial.
        Trial => "trial",
    }
}

impl RunKind {
    /// Whether runs of this kind are real work. Every other kind must never act or show up as such.
    pub fn is_real(self) -> bool {
        self == RunKind::Real
    }
}

impl Run {
    /// Whether this run is not real work (an eval, shadow or trial run): it must never act or show
    /// up as real work. Decided by its kind (#64), never by its set id.
    pub fn is_eval(&self) -> bool {
        !self.kind.is_real()
    }
}

/// A thread of related runs (one mailing-list thread, one PR), so follow-ups
/// see what happened before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Case {
    pub id: String,
    pub automation_id: String,
    /// The source's key for the thread (unique per automation).
    pub key: String,
    pub title: String,
    pub url: Option<WebUrl>,
    pub status: CaseStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// How it was closed, when it is closed.
    #[serde(default)]
    pub closed: Option<CaseClosed>,
    /// The latest deadline a run reported for this case.
    #[serde(default)]
    pub deadline: Option<Deadline>,
    /// Set when a run on this case tripped a prompt-injection check: while
    /// it is set, nothing from the case is carried out on its own. Changed
    /// only through `Store::set_case_flag`, never by saving the case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flag: Option<String>,
}

/// When something must be done by, and what happens then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deadline {
    pub at: DateTime<Utc>,
    pub what: String,
}

/// A knowledge pack as a run read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeRef {
    pub id: String,
    /// The git commit, or a hash of the folder; `None` for URL-only packs.
    pub version: Option<String>,
    /// The index generation the run saw (#15), when the pack is indexed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<i64>,
}

/// What a run was given beyond its definition.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RunContext {
    pub knowledge: Vec<KnowledgeRef>,
    /// The run this one re-runs (same case, its workspace readable).
    pub rerun_of: Option<String>,
    /// The steps a re-run was asked to do (empty: all).
    pub focus: Vec<String>,
    /// The owner's note for this run.
    pub note: Option<String>,
    /// A cost cap for this run only (Claude Code).
    pub max_budget_usd: Option<f64>,
    /// An eval run checking a proposed rule (#14): the rule, shown in this
    /// run's guidelines as if accepted. Never set on a real run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_rule: Option<String>,
    /// What it was granted and used, recorded when it ended (#14 slice 11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::cap_tune::Usage>,
    /// A twin of a real run (#14 slice 15): its case history stops before
    /// this, the real run's start, so it never sees the run it shadows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_before: Option<DateTime<Utc>>,
    /// What produced it (#44, #65): the hash of the manifest of what it was given (the files copied
    /// into its workspace, the definitions it executed from, the AI tool, model and version). An
    /// autopilot's record only counts drafts made under the print it is judged by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print: Option<String>,
    /// Why it has no print (it ran with another model or tool than the automation declares, or its
    /// manifest could not be settled): the reason a draft of it waits for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_note: Option<String>,
    /// Where it stands in a chain of automatic retries (#73).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_retry: Option<AutoRetry>,
}

/// What Hangar did with one event from an event source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventRecord {
    pub automation_id: String,
    pub event_id: String,
    pub seen_at: DateTime<Utc>,
    pub outcome: crate::enums::EventOutcome,
    pub title: Option<String>,
    pub case_id: Option<String>,
    pub run_id: Option<String>,
    /// The event as the source printed it (kept so it can be run later).
    pub event: Option<Value>,
}

/// Who closed a case, when and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaseClosed {
    pub at: DateTime<Utc>,
    pub by: crate::enums::CaseCloser,
    /// The closing event's title, the run's reason, or the owner's.
    pub reason: String,
    /// The run that closed it (`by: run`).
    #[serde(default)]
    pub run_id: Option<String>,
}

/// Something someone has to do: from a run, or captured by hand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionItem {
    pub id: String,
    pub run_id: Option<String>,
    pub case_id: Option<String>,
    pub automation_id: Option<String>,
    pub title: String,
    pub detail: String,
    pub priority: Priority,
    pub owner: Owner,
    pub status: ItemStatus,
    pub tags: Vec<String>,
    pub due: Option<chrono::NaiveDate>,
    /// Where it came from: an `http(s)` link only (#8).
    pub source_url: Option<WebUrl>,
    /// How to do it (for items I own).
    pub how: Option<String>,
    /// A ready-to-run prompt for the AI tool (for items it can do).
    pub prompt: Option<String>,
    pub blocked_on: Option<String>,
    pub drop_reason: Option<String>,
    pub triage: Triage,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

/// The AI tool's suggestion for an item, and how sure it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Triage {
    pub state: TriageState,
    pub rationale: Option<String>,
    /// 0.0–1.0.
    pub confidence: Option<f64>,
    pub error: Option<String>,
    /// What triage set, so an owner's later change can be told from their
    /// own earlier edit (#14 slice 8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_priority: Option<crate::enums::Priority>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_owner: Option<crate::enums::Owner>,
    /// The version of the owner's rules it was given (`triage::rules_version`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<String>,
    /// When it finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<DateTime<Utc>>,
}

/// Fields of an action item that can be changed after creation. `None` leaves a
/// field alone; for nullable fields `Some(None)` clears it.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemPatch {
    pub title: Option<String>,
    pub detail: Option<String>,
    pub priority: Option<Priority>,
    pub owner: Option<Owner>,
    pub status: Option<ItemStatus>,
    pub tags: Option<Vec<String>>,
    /// Tags to add to the ones the item has when this applies, so a tag that landed after the page drew it stays.
    pub add_tags: Option<Vec<String>>,
    #[serde(default, with = "double_option")]
    pub due: Option<Option<chrono::NaiveDate>>,
    #[serde(default, with = "double_option")]
    pub source_url: Option<Option<String>>,
    #[serde(default, with = "double_option")]
    pub how: Option<Option<String>>,
    #[serde(default, with = "double_option")]
    pub prompt: Option<Option<String>>,
    #[serde(default, with = "double_option")]
    pub blocked_on: Option<Option<String>>,
    #[serde(default, with = "double_option")]
    pub drop_reason: Option<Option<String>>,
}

impl ItemPatch {
    /// Apply to `item`; refuses changes that would leave it inconsistent.
    pub fn apply(self, item: &mut ActionItem, now: DateTime<Utc>) -> Result<(), String> {
        if let Some(t) = self.title {
            if t.trim().is_empty() {
                return Err("title cannot be empty".into());
            }
            item.title = t.trim().to_string();
        }
        if let Some(d) = self.detail {
            item.detail = d;
        }
        if let Some(p) = self.priority {
            item.priority = p;
        }
        if let Some(o) = self.owner {
            item.owner = o;
        }
        if let Some(t) = self.tags {
            item.tags = normalize_tags(t);
        }
        if let Some(add) = self.add_tags {
            let mut all = std::mem::take(&mut item.tags);
            all.extend(add);
            item.tags = normalize_tags(all);
        }
        if let Some(d) = self.due {
            item.due = d;
        }
        if let Some(u) = self.source_url {
            item.source_url = match u.filter(|u| !u.trim().is_empty()) {
                Some(u) => Some(WebUrl::parse(&u).ok_or("the source link must start with http:// or https://")?),
                None => None,
            };
        }
        for (field, value) in [
            (&mut item.how, self.how),
            (&mut item.prompt, self.prompt),
            (&mut item.blocked_on, self.blocked_on),
            (&mut item.drop_reason, self.drop_reason),
        ] {
            if let Some(v) = value {
                *field = v.filter(|s| !s.trim().is_empty());
            }
        }
        if let Some(s) = self.status {
            if s == ItemStatus::Dropped && item.drop_reason.is_none() {
                return Err("dropping an item needs a reason".into());
            }
            if s != item.status {
                item.resolved_at = s.is_resolved().then_some(now);
            }
            item.status = s;
        }
        if item.status != ItemStatus::Blocked {
            item.blocked_on = None;
        }
        item.updated_at = now;
        Ok(())
    }
}

/// Lowercase, trimmed, de-duplicated tags in first-seen order.
pub fn normalize_tags(tags: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let t = t.trim().trim_start_matches('#').to_lowercase();
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// Serde helper distinguishing "absent" from "null" for patch fields.
mod double_option {
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
    where
        T: Deserialize<'de>,
        D: Deserializer<'de>,
    {
        Option::<T>::deserialize(d).map(Some)
    }
}

/// An outward action an automation proposed, waiting for (or past) a decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub id: String,
    pub run_id: String,
    pub automation_id: String,
    /// The action in `actions.yaml` that carries it out.
    pub action: String,
    pub target: Option<String>,
    pub subject: Option<String>,
    pub body: String,
    /// Why the agent proposed it.
    pub rationale: Option<String>,
    pub policy: Policy,
    pub status: DraftStatus,
    /// What happened when the action ran (output or error).
    pub outcome: Option<String>,
    pub created_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
    /// When a draft in its undo window goes out.
    #[serde(default)]
    pub send_at: Option<DateTime<Utc>>,
    /// A failed delivery that certainly sent nothing (the tool was never
    /// reached, Claude Code or Hangar refused the call, or the service
    /// refused the request itself with a client-error status). A timeout, a
    /// server error or any other error is not proof. It may go back to the Inbox.
    #[serde(default)]
    pub nothing_sent: bool,
    /// Sent, but the read-back differs from the approved text: what changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<TextChange>,
    /// Agent actions: the message the run named to reply to and who it goes
    /// to, and what Hangar read about that message itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<DeliveryTarget>,
    /// Shadow mode (#3): its action's policy is `auto`, but the automation
    /// has not yet earned it, so it waits for the owner.
    #[serde(default)]
    pub shadow: bool,
    /// A page action (#90): where the page goes, what Hangar read of it and what it wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<crate::page::PageWrite>,
}

impl Draft {
    /// The draft without the page as Hangar read it (its text, and the connector's raw answer): what an API answer carries
    /// when it is not the view that draws the diff. The text of an owner's page is sent only where it is shown.
    pub fn without_page_text(mut self) -> Draft {
        if let Some(b) = self.page.as_mut().and_then(|p| p.base.as_mut()) {
            b.text = None;
            b.raw = None;
        }
        self
    }
}

/// Where an agent action's message goes, named by the run that proposed it
/// (ids in the outbox's own terms), so the delivery reads no mail. Hangar
/// checks the ids itself before the draft can be sent ([`ResolvedMessage`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cc: Vec<String>,
    /// What Hangar read about the message itself (never the run's word).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<ResolvedMessage>,
    /// Why Hangar could not read it (the draft may still be sent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchecked: Option<String>,
}

/// The message a reply goes to, as the outbox returned it to Hangar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedMessage {
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub sender: String,
    #[serde(default)]
    pub to: Vec<String>,
    #[serde(default)]
    pub cc: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<WebUrl>,
}

/// What one run may produce (#40 X2-F03): over a cap, the extras are
/// dropped or refused and the run's `auto` drafts wait for the owner.
pub const MAX_DRAFTS_PER_RUN: usize = 20;
/// Recipients (`to` and `cc`) one draft may name.
pub const MAX_RECIPIENTS: usize = 50;
pub const MAX_ITEMS_PER_RUN: usize = 200;
/// Characters in a draft's body, and in an item's detail, how and prompt.
pub const MAX_BODY_CHARS: usize = 100_000;
pub const MAX_ITEM_CHARS: usize = 20_000;

/// An id in an outbox's own terms: one plain token.
pub fn is_outbox_id(v: &str) -> bool {
    (1..=128).contains(&v.len()) && v.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

impl DeliveryTarget {
    /// Nothing named (Codex reports absent fields as nulls, dropped to this).
    pub fn is_empty(&self) -> bool {
        self.message_id.is_none() && self.thread_id.is_none() && self.to.is_empty() && self.cc.is_empty()
    }

    /// It names a message or thread: the delivery gets no tools to read mail.
    pub fn pinned(&self) -> bool {
        self.message_id.is_some() || self.thread_id.is_some()
    }

    /// Named, but Hangar has not finished reading it yet.
    pub fn checking(&self) -> bool {
        self.message_id.is_some() && self.resolved.is_none() && self.unchecked.is_none()
    }

    /// Whether what the run named can be used, and the addresses lowercased.
    pub fn validate(mut self) -> Result<DeliveryTarget, String> {
        for (name, id) in [("message_id", &self.message_id), ("thread_id", &self.thread_id)] {
            if let Some(v) = id
                && !is_outbox_id(v)
            {
                return Err(format!("`{name}` is not one plain id"));
            }
        }
        for list in [&mut self.to, &mut self.cc] {
            for a in list.iter_mut() {
                *a = crate::names::parse_address(a).ok_or_else(|| format!("`{a}` is not a plain address"))?;
            }
        }
        if self.to.len() + self.cc.len() > MAX_RECIPIENTS {
            return Err(format!("it names more than {MAX_RECIPIENTS} recipients"));
        }
        if self.pinned() && self.to.is_empty() {
            return Err("it names a message to reply to but not who it goes to (`to`)".into());
        }
        if self.thread_id.is_some() && self.message_id.is_none() {
            return Err("it names a thread but not the message to reply to (`message_id`)".into());
        }
        self.resolved = None;
        self.unchecked = None;
        Ok(self)
    }

    /// Everyone on the message it replies to (sender, to, cc), lowercased.
    pub fn participants(&self) -> Vec<String> {
        let Some(r) = &self.resolved else { return vec![] };
        let mut out: Vec<String> =
            std::iter::once(&r.sender).chain(&r.to).chain(&r.cc).filter_map(|a| crate::names::parse_address(a)).collect();
        out.sort();
        out.dedup();
        out
    }
}

/// One place where the sent text differs from the approved text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextChange {
    pub approved: String,
    pub sent: String,
}

/// One entry in the audit log: every outward action, decision and state change
/// worth explaining later.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: String,
    pub at: DateTime<Utc>,
    /// `me`, `hangar` or an automation id.
    pub actor: String,
    /// A dotted verb: `draft.approved`, `run.started`, `item.status`.
    pub action: String,
    /// `<kind>:<id>` of what it concerns.
    pub subject: String,
    pub detail: Value,
}

impl AuditEntry {
    pub fn new(actor: impl Into<String>, action: impl Into<String>, subject: impl Into<String>, detail: Value) -> Self {
        Self { id: new_id(), at: Utc::now(), actor: actor.into(), action: action.into(), subject: subject.into(), detail }
    }
}

/// One health check's result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckResult {
    /// Stable within an automation: `tool:gpg`, `connector:gmail`, `custom:0`.
    pub id: String,
    pub category: String,
    pub label: String,
    pub status: CheckStatus,
    pub detail: String,
    pub remedy: Option<String>,
}

/// Every check for one automation (or for the app itself).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HealthReport {
    pub subject: String,
    pub status: CheckStatus,
    pub checks: Vec<CheckResult>,
    pub checked_at: DateTime<Utc>,
    /// Made without something the full report has (the app's, without the default AI tool's row, while the cache is
    /// cold): good enough to show, never proof that a check passes.
    #[serde(default)]
    pub partial: bool,
}

impl HealthReport {
    pub fn new(subject: impl Into<String>, checks: Vec<CheckResult>) -> Self {
        // A skipped check (nothing to verify) never hides the others' verdict.
        let status = checks.iter().map(|c| c.status).filter(|s| *s != CheckStatus::Skip).max().unwrap_or(if checks.is_empty() {
            CheckStatus::Pass
        } else {
            CheckStatus::Skip
        });
        Self { subject: subject.into(), status, checks, checked_at: Utc::now(), partial: false }
    }

    /// Checks that stop a run from starting.
    pub fn blocking(&self) -> impl Iterator<Item = &CheckResult> {
        self.checks.iter().filter(|c| c.status == CheckStatus::Fail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_link_is_set_only_as_an_http_link_and_can_be_cleared() {
        let now = Utc::now();
        let mut item = ActionItem {
            id: "i".into(),
            run_id: None,
            case_id: None,
            automation_id: None,
            title: "t".into(),
            detail: String::new(),
            priority: Priority::Optional,
            owner: Owner::Me,
            status: ItemStatus::Open,
            tags: vec![],
            due: None,
            source_url: None,
            how: None,
            prompt: None,
            blocked_on: None,
            drop_reason: None,
            triage: Triage::default(),
            created_at: now,
            updated_at: now,
            resolved_at: None,
        };
        let patch = |u: Option<&str>| ItemPatch { source_url: Some(u.map(String::from)), ..ItemPatch::default() };
        assert!(patch(Some("javascript:alert(1)")).apply(&mut item, now).is_err());
        patch(Some("https://x.org/1")).apply(&mut item, now).expect("a link");
        assert_eq!(item.source_url.as_ref().map(WebUrl::as_str), Some("https://x.org/1"));
        patch(Some("  ")).apply(&mut item, now).expect("cleared");
        assert_eq!(item.source_url, None);
        patch(Some("https://x.org/2")).apply(&mut item, now).expect("again");
        patch(None).apply(&mut item, now).expect("cleared");
        assert_eq!(item.source_url, None);
    }

    fn item() -> ActionItem {
        let now = Utc::now();
        ActionItem {
            id: new_id(),
            run_id: None,
            case_id: None,
            automation_id: None,
            title: "Tell Sam".into(),
            detail: String::new(),
            priority: Priority::Recommended,
            owner: Owner::Me,
            status: ItemStatus::Open,
            tags: vec![],
            due: None,
            source_url: None,
            how: None,
            prompt: None,
            blocked_on: None,
            drop_reason: None,
            triage: Triage::default(),
            created_at: now,
            updated_at: now,
            resolved_at: None,
        }
    }

    fn patch(json: &str) -> ItemPatch {
        serde_json::from_str(json).expect("patch parses")
    }

    #[test]
    fn ids_sort_by_creation_time() {
        let a = new_id();
        let b = new_id();
        assert!(a < b);
        assert_eq!(a.len(), 32);
    }

    #[test]
    fn dropping_needs_a_reason() {
        let mut i = item();
        assert!(patch(r#"{"status":"dropped"}"#).apply(&mut i, Utc::now()).is_err());
        patch(r#"{"status":"dropped","drop_reason":"reported elsewhere"}"#).apply(&mut i, Utc::now()).expect("applies");
        assert_eq!(i.status, ItemStatus::Dropped);
        assert!(i.resolved_at.is_some());
    }

    #[test]
    fn reopening_clears_resolution_and_unblocking_clears_blocked_on() {
        let mut i = item();
        patch(r#"{"status":"blocked","blocked_on":"maintainer reply"}"#).apply(&mut i, Utc::now()).expect("applies");
        assert_eq!(i.blocked_on.as_deref(), Some("maintainer reply"));
        patch(r#"{"status":"done"}"#).apply(&mut i, Utc::now()).expect("applies");
        assert!(i.resolved_at.is_some() && i.blocked_on.is_none());
        patch(r#"{"status":"open"}"#).apply(&mut i, Utc::now()).expect("applies");
        assert!(i.resolved_at.is_none());
    }

    #[test]
    fn null_clears_and_absent_keeps() {
        let mut i = item();
        i.how = Some("steps".into());
        i.prompt = Some("prompt".into());
        patch(r#"{"how":null}"#).apply(&mut i, Utc::now()).expect("applies");
        assert!(i.how.is_none());
        assert_eq!(i.prompt.as_deref(), Some("prompt"));
    }

    #[test]
    fn patches_reject_unknown_fields_and_empty_titles() {
        assert!(serde_json::from_str::<ItemPatch>(r#"{"stauts":"done"}"#).is_err());
        assert!(patch(r#"{"title":"  "}"#).apply(&mut item(), Utc::now()).is_err());
    }

    #[test]
    fn added_tags_join_the_ones_the_item_has_now() {
        let mut i = item();
        i.tags = vec!["brief".into(), "hangar".into()];
        patch(r#"{"add_tags":["Mine","brief"]}"#).apply(&mut i, Utc::now()).expect("applies");
        assert_eq!(i.tags, ["brief", "hangar", "mine"]);
    }

    #[test]
    fn tags_are_normalized() {
        assert_eq!(normalize_tags(vec![" PR ".into(), "#pr".into(), "".into(), "Backport".into()]), ["pr", "backport"]);
    }

    #[test]
    fn health_status_is_the_worst_check() {
        let check =
            |status| CheckResult { id: "x".into(), category: "c".into(), label: "l".into(), status, detail: String::new(), remedy: None };
        let r = HealthReport::new("a", vec![check(CheckStatus::Pass), check(CheckStatus::Warn)]);
        assert_eq!(r.status, CheckStatus::Warn);
        assert_eq!(r.blocking().count(), 0);
        assert_eq!(HealthReport::new("a", vec![]).status, CheckStatus::Pass);
        assert_eq!(HealthReport::new("a", vec![check(CheckStatus::Pass), check(CheckStatus::Skip)]).status, CheckStatus::Pass);
        assert_eq!(HealthReport::new("a", vec![check(CheckStatus::Skip)]).status, CheckStatus::Skip);
    }

    fn run_of(kind: RunKind, eval: Option<&str>) -> Run {
        Run {
            id: "r".into(),
            automation_id: "a".into(),
            case_id: None,
            trigger: TriggerKind::Manual,
            title: "t".into(),
            status: RunStatus::Queued,
            closure: Closure::Open,
            summary: None,
            error: None,
            inputs: Value::Null,
            event: None,
            findings: vec![],
            cost_usd: None,
            agent: None,
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: RunContext::default(),
            kind,
            eval: eval.map(String::from),
            stop: None,
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
        }
    }

    #[test]
    fn a_run_is_real_work_by_its_kind_and_never_by_its_set() {
        for kind in RunKind::ALL {
            assert_eq!(kind.is_real(), *kind == RunKind::Real);
            assert_eq!(run_of(*kind, None).is_eval(), *kind != RunKind::Real, "{kind}");
        }
        // The set's name decides nothing: a shadow run whose set lacks the `example-` prefix is still not real,
        // and a real run carrying a set that looks like one is still real.
        assert!(run_of(RunKind::Shadow, Some("anything")).is_eval());
        assert!(run_of(RunKind::Trial, Some("no-prefix")).is_eval());
        assert!(!run_of(RunKind::Real, Some("example-1")).is_eval());
        assert!(!run_of(RunKind::Real, Some("trial:1")).is_eval());
        assert_eq!("shadow".parse::<RunKind>().expect("parses"), RunKind::Shadow);
        assert!("probe".parse::<RunKind>().is_err());
    }

    #[test]
    fn a_draft_without_its_page_text_keeps_the_hash_and_nothing_else_of_the_page_as_read() {
        use crate::page::{Mode, PageBase, PageWrite};
        let mut d = Draft {
            id: "d".into(),
            run_id: "r".into(),
            automation_id: "a".into(),
            action: "x".into(),
            target: None,
            subject: None,
            body: "b".into(),
            rationale: None,
            policy: crate::enums::Policy::Approve,
            status: DraftStatus::Pending,
            outcome: None,
            created_at: Utc::now(),
            decided_at: None,
            send_at: None,
            nothing_sent: false,
            changed: vec![],
            delivery: None,
            shadow: false,
            page: None,
        };
        assert!(d.clone().without_page_text().page.is_none(), "a draft with no page is as it was");
        d.page = Some(PageWrite {
            mode: Mode::Replace,
            page: "p".into(),
            own: false,
            resolved: None,
            base: Some(PageBase {
                hash: "h".into(),
                read_at: Utc::now(),
                title: "T".into(),
                text: Some("page".into()),
                raw: Some(serde_json::json!("raw")),
            }),
            unchecked: None,
            written: None,
        });
        let bare = d.without_page_text().page.and_then(|p| p.base).expect("base");
        assert_eq!((bare.hash.as_str(), bare.text, bare.raw), ("h", None, None));
    }
}
