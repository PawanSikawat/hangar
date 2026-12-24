//! What the owner answered to Hangar's suggestions (#14 slice 17): a tally
//! per family, when to offer "Stop suggesting this here", and the owner's
//! own rules for proposals (`analyse.md`). Pure: decisions in, no model.

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::analyse::ProposalStatus;
use crate::tune::SuggestionStatus;

/// The owner's rules for what Hangar proposes, at the home's root.
pub const RULES_FILE: &str = "analyse.md";
/// The largest rules file proposals take.
pub const MAX_RULES_BYTES: usize = 4096;
/// Turned down in a row before Stop is offered for a family that repeats.
pub const STOP_STREAK: usize = 3;
/// How far back the tally looks.
pub const TALLY_DAYS: i64 = 180;
/// The families a streak can stop, besides proposals (which use their pause).
pub const STREAK_FAMILIES: &[&str] =
    &["action.contract", "capabilities.connectors", "trigger.routine", "alerts.digest", "alerts.quiet", "guideline.merge"];
/// The proposal facets, stopped together at the pause.
pub const PROPOSAL_FACETS: &[&str] = &["guideline.text", "automation.steps", "automation.findings"];
/// Families in the order the tally lists them.
const ORDER: &[&str] = &[
    "guideline.text",
    "automation.steps",
    "automation.findings",
    "trigger.schedule",
    "trigger.routine",
    "alerts.digest",
    "alerts.quiet",
    "guideline.merge",
    "lifecycle.stale_after_days",
    "executor.model",
    "action.contract",
    "capabilities.connectors",
];

/// Whether a rules text can be used: at most 4 KB, no control or hidden
/// characters (line breaks and tabs are fine).
pub fn check_rules(text: &str) -> Result<(), String> {
    if text.len() > MAX_RULES_BYTES {
        return Err(format!("it is {:.1} KB; rules for proposals are at most {} KB", text.len() as f64 / 1024.0, MAX_RULES_BYTES / 1024));
    }
    if let Some(c) = text.chars().find(|c| crate::kindex::hidden_char(*c)) {
        return Err(format!("it holds a control or hidden character (U+{:04X})", u32::from(c)));
    }
    Ok(())
}

/// What one offer came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// Accepted or applied by the owner.
    Taken,
    /// Rejected or kept as is.
    TurnedDown,
    /// Applied, then put back.
    PutBack,
    /// Waiting for an answer (snoozed included).
    Waiting,
    /// Not the owner's answer: stale, failed, being applied, or Hangar's own apply.
    NotAnswered,
}

/// A proposal's status as an answer. A rule Hangar applied itself (`auto:
/// low`) is not the owner's taking; its revert is shown as put back but
/// never counts towards Stop (see [`Decision::counts`]).
pub fn of_proposal(status: ProposalStatus, by_hangar: bool) -> Answer {
    match status {
        ProposalStatus::Pending | ProposalStatus::Snoozed => Answer::Waiting,
        ProposalStatus::Accepted if !by_hangar => Answer::Taken,
        ProposalStatus::Rejected => Answer::TurnedDown,
        ProposalStatus::Reverted => Answer::PutBack,
        _ => Answer::NotAnswered,
    }
}

/// A suggestion's status as an answer (every apply is the owner's click).
pub fn of_suggestion(status: SuggestionStatus) -> Answer {
    match status {
        SuggestionStatus::Pending => Answer::Waiting,
        SuggestionStatus::Applied => Answer::Taken,
        SuggestionStatus::Dismissed => Answer::TurnedDown,
        SuggestionStatus::Undone => Answer::PutBack,
        _ => Answer::NotAnswered,
    }
}

crate::str_enum! {
    /// Where a "Stop suggesting this here" offer is. Moves by compare-and-set.
    pub enum SkipStatus {
        /// Shown on the Learning card.
        Pending => "pending",
        /// Claimed by Stop; being written (settled at startup from the file).
        Applying => "applying",
        /// Written to the file.
        Applied => "applied",
        /// The owner chose Keep suggesting: offered again only after a new streak.
        Kept => "kept",
        /// The file or the evidence changed first: nothing was written.
        Stale => "stale",
        /// Applied, then removed by the owner's Undo.
        Undone => "undone",
    }
}

/// An offer to stop suggesting a family on one element.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkipOffer {
    pub id: String,
    /// `automation:<id>`, or `action:<id>`.
    pub element: String,
    /// `proposals`, `action.contract` or `capabilities.connectors`.
    pub family: String,
    /// The words Stop writes into `analyse.skip`.
    pub words: Vec<String>,
    pub status: SkipStatus,
    /// The newest decision of the streak: a later offer needs a streak after it.
    pub upto: DateTime<Utc>,
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
}

/// One offer and what came of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    /// `automation:<id>`, or `action:<id>`.
    pub element: String,
    pub facet: String,
    pub answer: Answer,
    /// When the owner answered (or the offer was made, while waiting).
    pub at: DateTime<Utc>,
    /// The owner's reason, as they wrote it.
    pub reason: Option<String>,
    /// Whether it counts towards Stop: false for a revert of Hangar's own apply.
    pub counts: bool,
}

/// The family a facet belongs to (`action.contract.links` → `action.contract`).
pub fn family(facet: &str) -> &str {
    ORDER.iter().copied().find(|f| facet == *f || facet.strip_prefix(f).is_some_and(|r| r.starts_with('.'))).unwrap_or(facet)
}

/// One family's counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tally {
    pub family: String,
    pub offered: usize,
    pub taken: usize,
    pub turned_down: usize,
    pub put_back: usize,
    pub waiting: usize,
}

/// Counts per family, in a fixed order; families never offered are left out.
pub fn tally(ds: &[Decision]) -> Vec<Tally> {
    let mut out: Vec<Tally> = Vec::new();
    for d in ds {
        let f = family(&d.facet);
        let i = match out.iter().position(|t| t.family == f) {
            Some(i) => i,
            None => {
                out.push(Tally { family: f.to_string(), offered: 0, taken: 0, turned_down: 0, put_back: 0, waiting: 0 });
                out.len() - 1
            }
        };
        let t = &mut out[i];
        t.offered += 1;
        match d.answer {
            Answer::Taken => t.taken += 1,
            Answer::TurnedDown => t.turned_down += 1,
            Answer::PutBack => t.put_back += 1,
            Answer::Waiting => t.waiting += 1,
            Answer::NotAnswered => {}
        }
    }
    let rank = |f: &str| ORDER.iter().position(|o| *o == f).unwrap_or(ORDER.len());
    out.sort_by_key(|t| rank(&t.family));
    out
}

/// When the owner turned down `family` on `element` [`STOP_STREAK`] times in
/// a row (newest first, all after `after`): the time of the newest of them.
/// A taking breaks the streak; waiting, unanswered and Hangar's own reverts
/// are passed over.
pub fn streak(ds: &[Decision], element: &str, family_name: &str, after: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    let mut mine: Vec<&Decision> = ds.iter().filter(|d| d.element == element && family(&d.facet) == family_name).collect();
    mine.sort_by_key(|d| std::cmp::Reverse(d.at));
    let mut n = 0;
    let mut newest = None;
    for d in mine {
        if after.is_some_and(|a| d.at <= a) {
            break;
        }
        match d.answer {
            Answer::Taken => break,
            Answer::TurnedDown | Answer::PutBack if d.counts => {
                newest.get_or_insert(d.at);
                n += 1;
                if n >= STOP_STREAK {
                    return newest;
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests;
