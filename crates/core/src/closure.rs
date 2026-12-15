//! Whether a run's work is finished.
//!
//! A run's closure is derived, never set: it follows from the run's execution
//! status and the status of its action items.
//!
//! | Situation | Closure |
//! |---|---|
//! | still queued or running | `open` |
//! | a required item is not done or dropped | `open` |
//! | every required item resolved, a recommended one is not | `closed_with_open_items` |
//! | everything required and recommended resolved | `closed` |
//!
//! Optional items never affect closure. A failed or blocked run gets a required
//! "investigate" item from the engine, so it stays open until someone looks.

use crate::enums::{Closure, ItemStatus, Priority, RunStatus};

/// The closure of a run in `status` whose items have these priorities and statuses.
pub fn run_closure(status: RunStatus, items: impl IntoIterator<Item = (Priority, ItemStatus)>) -> Closure {
    if !status.is_terminal() {
        return Closure::Open;
    }
    let mut recommended_open = false;
    for (priority, item_status) in items {
        if item_status.is_resolved() {
            continue;
        }
        match priority {
            Priority::Required => return Closure::Open,
            Priority::Recommended => recommended_open = true,
            Priority::Optional => {}
        }
    }
    if recommended_open { Closure::ClosedWithOpenItems } else { Closure::Closed }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ItemStatus::*;
    use Priority::*;

    #[test]
    fn running_runs_are_open() {
        assert_eq!(run_closure(RunStatus::Running, []), Closure::Open);
    }

    #[test]
    fn a_finished_run_with_nothing_to_do_is_closed() {
        assert_eq!(run_closure(RunStatus::Succeeded, []), Closure::Closed);
    }

    #[test]
    fn an_unresolved_required_item_keeps_the_run_open() {
        assert_eq!(run_closure(RunStatus::Succeeded, [(Required, Blocked), (Recommended, Done)]), Closure::Open);
    }

    #[test]
    fn open_recommended_items_close_the_run_with_open_items() {
        assert_eq!(run_closure(RunStatus::Succeeded, [(Required, Done), (Recommended, InProgress)]), Closure::ClosedWithOpenItems);
    }

    #[test]
    fn dropped_counts_as_resolved_and_optional_never_counts() {
        assert_eq!(run_closure(RunStatus::Failed, [(Required, Dropped), (Recommended, Dropped), (Optional, Open)]), Closure::Closed);
    }
}
