//! Triage you can steer (#14 slice 8): the pure parts.
//!
//! The owner writes triage rules in `triage.md` at the home's root; triage
//! reads them as the owner's own. Hangar records where its triage and the
//! owner disagreed: only the owner's own edit of one item they captured,
//! within 48 hours of the triage, and only the two values. No model writes
//! anything here.

use chrono::{DateTime, Utc};
use sha2::Digest as _;

use crate::enums::{Owner, Priority, TriageState};
use crate::model::{ActionItem, Triage};

/// The owner's triage rules, at the home's root (not a guideline: no
/// automation can link it by id).
pub const RULES_FILE: &str = "triage.md";
/// The largest rules file triage takes.
pub const MAX_RULES_BYTES: usize = 4096;
/// How long after a triage the owner's change counts as a correction (later,
/// priorities move as deadlines near).
pub const CORRECTION_HOURS: i64 = 48;

/// Whether a rules text can be used: at most 4 KB, no control or hidden
/// characters (line breaks and tabs are fine).
pub fn check_rules(text: &str) -> Result<(), String> {
    if text.len() > MAX_RULES_BYTES {
        return Err(format!("it is {:.1} KB; triage rules are at most {} KB", text.len() as f64 / 1024.0, MAX_RULES_BYTES / 1024));
    }
    if let Some(c) = text.chars().find(|c| crate::kindex::hidden_char(*c)) {
        return Err(format!("it holds a control or hidden character (U+{:04X})", u32::from(c)));
    }
    Ok(())
}

/// A short version of a rules text, shown on items it triaged.
pub fn rules_version(text: &str) -> String {
    sha2::Sha256::digest(text.trim().as_bytes()).iter().take(4).map(|b| format!("{b:02x}")).collect()
}

/// One field where the owner's value differs from what triage set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Correction {
    pub field: &'static str,
    pub claude: String,
    pub yours: String,
}

/// What an owner's edit of `item` (now as `after`) means for corrections:
/// per field, `Some(correction)` to record, or `None` to clear (the owner's
/// value is what triage set again). Empty when the edit cannot count: a run's or an
/// automation's item, a triage not done, or later than 48 hours.
pub fn corrections(item: &ActionItem, after: (Priority, Owner), now: DateTime<Utc>) -> Vec<(&'static str, Option<Correction>)> {
    let t: &Triage = &item.triage;
    let counts = item.run_id.is_none()
        && item.automation_id.is_none()
        && t.state == TriageState::Done
        && t.at.is_some_and(|at| now - at <= chrono::Duration::hours(CORRECTION_HOURS));
    if !counts {
        return vec![];
    }
    let mut out = Vec::new();
    if let Some(claude) = t.set_priority {
        let c = (after.0 != claude).then(|| Correction { field: "priority", claude: claude.to_string(), yours: after.0.to_string() });
        out.push(("priority", c));
    }
    if let Some(claude) = t.set_owner {
        let c = (after.1 != claude).then(|| Correction { field: "owner", claude: claude.to_string(), yours: after.1.to_string() });
        out.push(("owner", c));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item() -> ActionItem {
        let now = Utc::now();
        ActionItem {
            id: "i".into(),
            run_id: None,
            case_id: None,
            automation_id: None,
            title: "read the README".into(),
            detail: String::new(),
            priority: Priority::Required,
            owner: Owner::Me,
            status: crate::enums::ItemStatus::Open,
            tags: vec![],
            due: None,
            source_url: None,
            how: None,
            prompt: None,
            blocked_on: None,
            drop_reason: None,
            triage: Triage {
                state: TriageState::Done,
                set_priority: Some(Priority::Required),
                set_owner: Some(Owner::Me),
                at: Some(now),
                ..Triage::default()
            },
            created_at: now,
            updated_at: now,
            resolved_at: None,
        }
    }

    #[test]
    fn only_the_owners_change_of_a_fresh_triage_of_their_own_item_counts() {
        let now = Utc::now();
        let i = item();
        let c = corrections(&i, (Priority::Optional, Owner::Me), now);
        assert_eq!(
            c,
            vec![
                ("priority", Some(Correction { field: "priority", claude: "required".into(), yours: "optional".into() })),
                ("owner", None)
            ]
        );
        // A run's or an automation's item, a triage not done, or later than 48 hours: nothing.
        let run = ActionItem { run_id: Some("r".into()), ..i.clone() };
        let auto = ActionItem { automation_id: Some("a".into()), ..i.clone() };
        let pending = ActionItem { triage: Triage { state: TriageState::Pending, ..i.triage.clone() }, ..i.clone() };
        for x in [run, auto, pending] {
            assert!(corrections(&x, (Priority::Optional, Owner::Me), now).is_empty());
        }
        assert!(corrections(&i, (Priority::Optional, Owner::Me), now + chrono::Duration::hours(49)).is_empty());
        // triage set nothing: nothing to compare.
        let bare = ActionItem { triage: Triage { set_priority: None, set_owner: None, ..i.triage.clone() }, ..i };
        assert!(corrections(&bare, (Priority::Optional, Owner::Me), now).is_empty());
    }

    #[test]
    fn rules_are_short_plain_text() {
        assert!(check_rules("Deadlines are required.\n\tReading is optional.").is_ok());
        assert!(check_rules(&"x".repeat(MAX_RULES_BYTES + 1)).expect_err("long").contains("at most 4 KB"));
        assert!(check_rules("a\u{202e}b").expect_err("bidi").contains("U+202E"));
        assert_eq!(rules_version(" a\n"), rules_version("a"));
        assert_eq!(rules_version("a").len(), 8);
    }
}
