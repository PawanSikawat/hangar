//! Who wrote a reason: only text the owner typed is ever shown as theirs.

use chrono::{Duration, Utc};
use hangar_core::analyse::{Proposal, ProposalStatus, Risk};
use hangar_core::tune::{Suggestion, SuggestionStatus};
use hangar_store::Store;

fn proposal(id: &str) -> Proposal {
    Proposal {
        id: id.into(),
        element: "automation:vote".into(),
        facet: format!("guideline.{id}"),
        file: "automations/vote/guidelines/learned.md".into(),
        rule: "Lead with the vote.".into(),
        rationale: "x".into(),
        expected: "y".into(),
        evidence: vec![],
        risk: Risk::Low,
        status: ProposalStatus::Pending,
        reason: None,
        created_at: Utc::now(),
        decided_at: None,
        snooze_until: None,
        accepted_at: None,
        applied_by: None,
    }
}

fn suggestion(id: &str) -> Suggestion {
    Suggestion {
        id: id.into(),
        automation_id: "vote".into(),
        facet: format!("trigger.{id}"),
        from: "a".into(),
        to: "b".into(),
        runs: 1,
        evidence: vec![],
        days: 1,
        cost_usd: None,
        status: SuggestionStatus::Pending,
        reason: None,
        created_at: Utc::now(),
        decided_at: None,
    }
}

async fn reason_of(s: &Store, facet: &str) -> Option<String> {
    let all = s.answers(Utc::now() - Duration::days(30)).await.expect("answers");
    all.into_iter().find(|d| d.facet == facet).expect("the decision").reason
}

#[tokio::test]
async fn only_what_the_owner_typed_is_their_reason() {
    let s = Store::in_memory().expect("store");
    // The owner's rejection, with their words.
    s.save_proposal(proposal("typed")).await.expect("save");
    assert!(
        s.transition_proposal_by(
            "typed",
            ProposalStatus::Pending,
            ProposalStatus::Rejected,
            Some("We never number weeks".into()),
            None,
            true
        )
        .await
        .expect("rejected")
    );
    assert_eq!(reason_of(&s, "guideline.typed").await.as_deref(), Some("We never number weeks"));
    // Hangar's note on a revert.
    s.save_proposal(proposal("revert")).await.expect("save");
    s.transition_proposal("revert", ProposalStatus::Pending, ProposalStatus::Applying, None, None).await.expect("claim");
    s.transition_proposal("revert", ProposalStatus::Applying, ProposalStatus::Accepted, None, None).await.expect("done");
    s.transition_proposal("revert", ProposalStatus::Accepted, ProposalStatus::Reverted, Some("Reverted by you.".into()), None)
        .await
        .expect("reverted");
    assert_eq!(reason_of(&s, "guideline.revert").await, None, "Reverted by you. is Hangar's note");
    // A failure's text, then a rejection with no reason: the old text is not the owner's.
    s.save_proposal(proposal("failed")).await.expect("save");
    s.transition_proposal("failed", ProposalStatus::Pending, ProposalStatus::Applying, None, None).await.expect("claim");
    s.transition_proposal(
        "failed",
        ProposalStatus::Applying,
        ProposalStatus::Pending,
        Some("disk full. Nothing was written.".into()),
        None,
    )
    .await
    .expect("back");
    s.transition_proposal_by("failed", ProposalStatus::Pending, ProposalStatus::Rejected, None, None, true).await.expect("rejected");
    assert_eq!(reason_of(&s, "guideline.failed").await, None);
    // An owner's reason is not carried to a later decision either.
    s.save_proposal(proposal("later")).await.expect("save");
    s.transition_proposal_by("later", ProposalStatus::Pending, ProposalStatus::Snoozed, Some("not now".into()), None, true)
        .await
        .expect("snoozed");
    s.transition_proposal("later", ProposalStatus::Snoozed, ProposalStatus::Pending, None, None).await.expect("woken");
    s.transition_proposal_by("later", ProposalStatus::Pending, ProposalStatus::Rejected, None, None, true).await.expect("rejected");
    assert_eq!(reason_of(&s, "guideline.later").await, None, "no new reason, no old one as theirs");
}

#[tokio::test]
async fn a_suggestions_notes_are_never_the_owners_reasons_and_do_not_travel() {
    let s = Store::in_memory().expect("store");
    // Undo leaves Hangar's note.
    s.add_suggestion(suggestion("undo")).await.expect("add");
    s.transition_suggestion("undo", SuggestionStatus::Pending, SuggestionStatus::Applying, None).await.expect("claim");
    s.transition_suggestion("undo", SuggestionStatus::Applying, SuggestionStatus::Applied, None).await.expect("applied");
    s.transition_suggestion("undo", SuggestionStatus::Applied, SuggestionStatus::Undone, Some("Undone by you.".into()))
        .await
        .expect("undone");
    assert_eq!(reason_of(&s, "trigger.undo").await, None);
    // An apply failure's text must not become the reason of a later Dismiss.
    s.add_suggestion(suggestion("fail")).await.expect("add");
    s.transition_suggestion("fail", SuggestionStatus::Pending, SuggestionStatus::Applying, None).await.expect("claim");
    s.transition_suggestion("fail", SuggestionStatus::Applying, SuggestionStatus::Pending, Some("file changed".into()))
        .await
        .expect("back");
    assert_eq!(s.get_suggestion("fail").await.expect("get").reason.as_deref(), Some("file changed"), "a pending one still says why");
    s.transition_suggestion("fail", SuggestionStatus::Pending, SuggestionStatus::Dismissed, None).await.expect("dismissed");
    assert_eq!(s.get_suggestion("fail").await.expect("get").reason, None, "the old text did not travel");
    assert_eq!(reason_of(&s, "trigger.fail").await, None);
}

/// #66: the times a store stamps itself come from the clock it was given, so a test that moves
/// the engine's clock moves them too.
#[tokio::test]
async fn a_store_stamps_its_times_from_the_clock_it_is_given() {
    let at = Utc::now() + Duration::days(400);
    let s = Store::in_memory().expect("store").with_clock(move || at);
    s.add_suggestion(suggestion("clocked")).await.expect("add");
    assert!(s.transition_suggestion("clocked", SuggestionStatus::Pending, SuggestionStatus::Dismissed, None).await.expect("moved"));
    assert_eq!(s.get_suggestion("clocked").await.expect("get").decided_at, Some(at), "stamped by the given clock");
    let plain = Store::in_memory().expect("store");
    plain.add_suggestion(suggestion("plain")).await.expect("add");
    plain.transition_suggestion("plain", SuggestionStatus::Pending, SuggestionStatus::Dismissed, None).await.expect("moved");
    let decided = plain.get_suggestion("plain").await.expect("get").decided_at.expect("stamped");
    assert!(decided < at, "the system clock, without one");
    assert!(format!("{s:?}").contains("NowFn"));
}
