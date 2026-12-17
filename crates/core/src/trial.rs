//! A cheaper model tried beside the next real runs (#14 slice 15): for an
//! automation with too few evals for slice 7's check, each of its next real
//! runs gets a shadow twin on the candidate model, an eval run that acts on
//! nothing. This module compares a pair and judges a trial, from Hangar's own
//! observations only (never the agent's words).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::enums::{Priority, RunStatus};
use crate::eval::{Arm, MODEL_MIN_SAVING_PERCENT, Observed};

/// Informative pairs a trial needs before it can suggest anything.
pub const TRIAL_INFORMATIVE: usize = 3;
/// Twins a trial runs at most.
pub const TRIAL_MAX_TWINS: usize = 6;
/// How long a trial waits for real runs.
pub const TRIAL_DAYS: i64 = 14;
/// A real run older than this when it ends is never twinned.
pub const TRIAL_FRESH_MINUTES: i64 = 10;
/// The prefix of a twin's `eval` field and of a suggestion's evidence.
pub const TRIAL_PREFIX: &str = "trial:";

crate::str_enum! {
    /// Where a trial is.
    pub enum TrialStatus {
        Running => "running",
        /// It has a result (see [`TrialOutcome`]).
        Done => "done",
        /// Stopped before a result: the owner, a change, the budget, the deadline, a tripwire.
        Stopped => "stopped",
    }
}

crate::str_enum! {
    /// Where one pair is.
    pub enum PairState {
        /// Claimed for a real run; the twin is starting.
        Claimed => "claimed",
        /// The twin is running.
        Running => "running",
        /// Both ended; it counts.
        Done => "done",
        /// Not counted: the twin did not start, a restart caught it, or the
        /// world it would see had changed (a knowledge version).
        Discarded => "discarded",
    }
}

/// A trial of a candidate model for one automation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trial {
    pub id: String,
    pub automation_id: String,
    /// The candidate model (`sonnet`).
    pub model: String,
    /// What the automation's runs saw when it started (its narrow print).
    pub print: String,
    pub status: TrialStatus,
    /// Why it stopped.
    pub reason: Option<String>,
    pub outcome: Option<TrialOutcome>,
    pub actor: String,
    pub started_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// One real run and its twin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrialPairRecord {
    pub trial_id: String,
    pub real_run: String,
    pub twin_run: Option<String>,
    pub state: PairState,
    pub at: DateTime<Utc>,
}

/// What a trial shows once it has enough.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrialOutcome {
    /// Every informative pair the same, and cheaper by enough: suggest it.
    Suggest { informative: usize, saving_per_run: f64, percent: u32 },
    /// At least one pair differed: shown side by side, never judged.
    Different { runs: Vec<String> },
    /// The same, but not cheaper by enough.
    NotCheaper { percent: i32 },
    /// Too few pairs said anything in the twins it may run.
    TooFew { informative: usize },
    /// A run did not end on its own, ran on another model, or reported no cost.
    Inconclusive { why: String },
}

impl TrialOutcome {
    /// One line for a notification.
    pub fn line(&self) -> String {
        match self {
            Self::Suggest { informative, saving_per_run, .. } => {
                format!("No difference found in {informative} pairs, about ${saving_per_run:.2} less a run. Decide in the Inbox.")
            }
            Self::Different { runs } => {
                format!("Different on {} pair{}: open them side by side.", runs.len(), if runs.len() == 1 { "" } else { "s" })
            }
            Self::NotCheaper { percent } => format!("No difference found, but only {percent}% cheaper."),
            Self::TooFew { informative } => format!("Only {informative} of its runs drafted or found anything, too few to tell."),
            Self::Inconclusive { why } => format!("Could not tell: {why}."),
        }
    }
}

/// What one side of a pair produced, as compared.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Side {
    pub status: Option<RunStatus>,
    pub findings: usize,
    /// Each draft as `action → target, …`, sorted: a multiset.
    pub drafts: Vec<String>,
    pub required_items: usize,
}

impl Side {
    pub fn of(o: &Observed) -> Self {
        let mut drafts: Vec<String> = o
            .drafts
            .iter()
            .map(|d| {
                let mut to: Vec<String> = d.to.iter().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect();
                to.sort();
                to.dedup();
                if to.is_empty() { d.action.clone() } else { format!("{} → {}", d.action, to.join(", ")) }
            })
            .collect();
        drafts.sort();
        Self {
            status: o.status,
            findings: o.findings.len(),
            drafts,
            required_items: o.items.iter().filter(|i| i.priority == Priority::Required).count(),
        }
    }

    /// It drafted or found something.
    pub fn said_something(&self) -> bool {
        self.findings > 0 || !self.drafts.is_empty()
    }
}

/// What one pair shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairVerdict {
    Same,
    Different,
    /// Neither run drafted or found anything: no evidence either way.
    NotInformative,
}

pub fn compare(real: &Side, twin: &Side) -> PairVerdict {
    if real != twin {
        PairVerdict::Different
    } else if real.said_something() {
        PairVerdict::Same
    } else {
        PairVerdict::NotInformative
    }
}

/// A finished pair, as the judge reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Pair {
    pub real_run: String,
    pub real: Side,
    pub twin: Side,
    pub real_arm: Arm,
    pub twin_arm: Arm,
}

/// A trial's outcome from its finished pairs, or `None` while it should go
/// on (fewer than [`TRIAL_INFORMATIVE`] informative pairs and twins left).
pub fn judge_trial(pairs: &[Pair]) -> Option<TrialOutcome> {
    for p in pairs {
        if !p.real_arm.on_model || !p.twin_arm.on_model {
            return Some(TrialOutcome::Inconclusive { why: "a run did not report the model it was asked to use".into() });
        }
        if !p.twin_arm.finished {
            return Some(TrialOutcome::Inconclusive { why: "a twin stopped before it ended (a cap or a timeout)".into() });
        }
    }
    let different: Vec<String> =
        pairs.iter().filter(|p| compare(&p.real, &p.twin) == PairVerdict::Different).map(|p| p.real_run.clone()).collect();
    if !different.is_empty() {
        return Some(TrialOutcome::Different { runs: different });
    }
    let same: Vec<&Pair> = pairs.iter().filter(|p| compare(&p.real, &p.twin) == PairVerdict::Same).collect();
    if same.len() < TRIAL_INFORMATIVE {
        return (pairs.len() >= TRIAL_MAX_TWINS).then_some(TrialOutcome::TooFew { informative: same.len() });
    }
    let (Some(real), Some(twin)) = (
        same.iter().try_fold(0.0, |s, p| p.real_arm.cost_usd.map(|c| s + c)),
        same.iter().try_fold(0.0, |s, p| p.twin_arm.cost_usd.map(|c| s + c)),
    ) else {
        return Some(TrialOutcome::Inconclusive { why: "not every run reported its cost".into() });
    };
    if real <= 0.0 {
        return Some(TrialOutcome::Inconclusive { why: "the real runs reported no cost".into() });
    }
    let ratio = (real - twin) / real * 100.0;
    let percent = ratio.round();
    if ratio < f64::from(MODEL_MIN_SAVING_PERCENT) {
        return Some(TrialOutcome::NotCheaper { percent: percent as i32 });
    }
    Some(TrialOutcome::Suggest {
        informative: same.len(),
        saving_per_run: ((real - twin) / same.len() as f64 * 100.0).round() / 100.0,
        percent: percent as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval::{ObservedDraft, ObservedFinding, ObservedItem};

    fn obs(drafts: &[(&str, &[&str])], findings: usize) -> Observed {
        Observed {
            status: Some(RunStatus::Succeeded),
            drafts: drafts
                .iter()
                .map(|(a, to)| ObservedDraft {
                    action: (*a).into(),
                    subject: None,
                    body: "b".into(),
                    to: to.iter().map(|t| (*t).to_string()).collect(),
                })
                .collect(),
            findings: (0..findings).map(|i| ObservedFinding { title: format!("f{i}"), injection: false }).collect(),
            ..Observed::default()
        }
    }

    fn arm(cost: f64) -> Arm {
        Arm { passed: true, finished: true, cost_usd: Some(cost), on_model: true }
    }

    fn pair(n: &str, real: Observed, twin: Observed, rc: f64, tc: f64) -> Pair {
        Pair { real_run: n.into(), real: Side::of(&real), twin: Side::of(&twin), real_arm: arm(rc), twin_arm: arm(tc) }
    }

    #[test]
    fn a_side_is_counts_and_a_multiset_of_targets() {
        let a = obs(&[("comment", &["#2", "#1"]), ("reply", &[])], 1);
        let b = obs(&[("reply", &[]), ("comment", &["#1", " #2 ", "#1"])], 1);
        assert_eq!(Side::of(&a), Side::of(&b), "order, case, spaces and repeats of a target do not matter");
        assert_eq!(Side::of(&a).drafts, ["comment → #1, #2", "reply"]);
        let mut items = a.clone();
        items.items.push(ObservedItem { title: "x".into(), priority: Priority::Required });
        assert_eq!(compare(&Side::of(&a), &Side::of(&items)), PairVerdict::Different);
        assert_eq!(compare(&Side::of(&obs(&[], 0)), &Side::of(&obs(&[], 0))), PairVerdict::NotInformative);
        assert_eq!(compare(&Side::of(&a), &Side::of(&b)), PairVerdict::Same);
        let other = obs(&[("comment", &["#1"]), ("reply", &[])], 1);
        assert_eq!(compare(&Side::of(&a), &Side::of(&other)), PairVerdict::Different, "a target dropped");
    }

    #[test]
    fn a_trial_suggests_only_on_three_informative_pairs_the_same_and_cheaper() {
        let some = || obs(&[("comment", &["#1"])], 1);
        let none = || obs(&[], 0);
        let same = |n: &str| pair(n, some(), some(), 0.40, 0.20);
        assert_eq!(judge_trial(&[same("a"), same("b")]), None, "keep going");
        assert_eq!(judge_trial(&[same("a"), pair("n", none(), none(), 0.1, 0.05), same("b")]), None, "a no-op pair is not evidence");
        assert_eq!(
            judge_trial(&[same("a"), same("b"), same("c")]),
            Some(TrialOutcome::Suggest { informative: 3, saving_per_run: 0.2, percent: 50 })
        );
        let six: Vec<Pair> = (0..6).map(|i| pair(&format!("n{i}"), none(), none(), 0.1, 0.05)).collect();
        assert_eq!(judge_trial(&six), Some(TrialOutcome::TooFew { informative: 0 }));
        let diff = pair("d", some(), obs(&[], 1), 0.4, 0.2);
        assert_eq!(judge_trial(&[same("a"), diff]), Some(TrialOutcome::Different { runs: vec!["d".into()] }));
        let dear = |n: &str| pair(n, some(), some(), 0.40, 0.35);
        assert_eq!(judge_trial(&[dear("a"), dear("b"), dear("c")]), Some(TrialOutcome::NotCheaper { percent: 13 }));
        let mut off = same("o");
        off.twin_arm.on_model = false;
        assert!(matches!(judge_trial(&[off]), Some(TrialOutcome::Inconclusive { .. })));
        let mut capped = same("c");
        capped.twin_arm.finished = false;
        assert!(matches!(judge_trial(&[capped]), Some(TrialOutcome::Inconclusive { why }) if why.contains("stopped")));
        let mut no_cost = same("x");
        no_cost.twin_arm.cost_usd = None;
        assert!(matches!(judge_trial(&[same("a"), same("b"), no_cost]), Some(TrialOutcome::Inconclusive { why }) if why.contains("cost")));
        let free = |n: &str| pair(n, some(), some(), 0.0, 0.0);
        assert!(
            matches!(judge_trial(&[free("a"), free("b"), free("c")]), Some(TrialOutcome::Inconclusive { why }) if why.contains("no cost"))
        );
        for o in [
            TrialOutcome::Suggest { informative: 3, saving_per_run: 0.2, percent: 50 },
            TrialOutcome::Different { runs: vec!["a".into()] },
            TrialOutcome::Different { runs: vec!["a".into(), "b".into()] },
            TrialOutcome::NotCheaper { percent: 5 },
            TrialOutcome::TooFew { informative: 1 },
            TrialOutcome::Inconclusive { why: "x".into() },
        ] {
            assert!(!o.line().is_empty());
        }
    }
}
