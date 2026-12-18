use super::*;
use chrono::Duration;

fn d(element: &str, facet: &str, answer: Answer, days_ago: i64) -> Decision {
    Decision { element: element.into(), facet: facet.into(), answer, at: Utc::now() - Duration::days(days_ago), reason: None, counts: true }
}

#[test]
fn statuses_become_answers() {
    assert_eq!(of_proposal(ProposalStatus::Accepted, false), Answer::Taken);
    assert_eq!(of_proposal(ProposalStatus::Accepted, true), Answer::NotAnswered, "Hangar's own apply is not the owner's");
    assert_eq!(of_proposal(ProposalStatus::Snoozed, false), Answer::Waiting);
    assert_eq!(of_proposal(ProposalStatus::Rejected, false), Answer::TurnedDown);
    assert_eq!(of_proposal(ProposalStatus::Reverted, true), Answer::PutBack);
    assert_eq!(of_proposal(ProposalStatus::Stale, false), Answer::NotAnswered);
    assert_eq!(of_suggestion(SuggestionStatus::Applied), Answer::Taken);
    assert_eq!(of_suggestion(SuggestionStatus::Dismissed), Answer::TurnedDown);
    assert_eq!(of_suggestion(SuggestionStatus::Undone), Answer::PutBack);
    assert_eq!(of_suggestion(SuggestionStatus::Pending), Answer::Waiting);
    assert_eq!(of_suggestion(SuggestionStatus::Stale), Answer::NotAnswered);
}

#[test]
fn facets_group_into_families_in_a_fixed_order() {
    assert_eq!(family("action.contract.links"), "action.contract");
    assert_eq!(family("capabilities.connectors.github"), "capabilities.connectors");
    assert_eq!(family("trigger.schedule"), "trigger.schedule");
    assert_eq!(family("action.contractor"), "action.contractor", "a prefix needs a dot");
    let t = tally(&[
        d("action:n", "action.contract.links", Answer::TurnedDown, 1),
        d("automation:a", "guideline.text", Answer::Taken, 2),
        d("action:n", "action.contract.max_chars", Answer::Waiting, 3),
        d("automation:a", "guideline.text", Answer::PutBack, 4),
        d("automation:a", "guideline.text", Answer::NotAnswered, 5),
    ]);
    assert_eq!(t.iter().map(|x| x.family.as_str()).collect::<Vec<_>>(), ["guideline.text", "action.contract"]);
    assert_eq!((t[0].offered, t[0].taken, t[0].put_back, t[0].turned_down), (3, 1, 1, 0));
    assert_eq!((t[1].offered, t[1].turned_down, t[1].waiting), (2, 1, 1));
}

#[test]
fn three_turned_down_in_a_row_make_a_streak_and_a_taking_breaks_it() {
    let e = "action:note";
    let three = [
        d(e, "action.contract.links", Answer::TurnedDown, 1),
        d(e, "action.contract.max_chars", Answer::Waiting, 2),
        d(e, "action.contract.only_for", Answer::PutBack, 3),
        d(e, "action.contract.must_not_contain", Answer::TurnedDown, 4),
        d(e, "action.contract.links", Answer::Taken, 9),
    ];
    let at = streak(&three, e, "action.contract", None).expect("a streak");
    assert_eq!(at, three[0].at);
    assert_eq!(streak(&three, "action:other", "action.contract", None), None);
    assert_eq!(streak(&three, e, "capabilities.connectors", None), None);
    assert_eq!(streak(&three, e, "action.contract", Some(three[3].at)), None, "only after the last offer counts");

    let broken = [
        d(e, "action.contract.links", Answer::TurnedDown, 1),
        d(e, "action.contract.links", Answer::Taken, 2),
        d(e, "action.contract.links", Answer::TurnedDown, 3),
        d(e, "action.contract.links", Answer::TurnedDown, 4),
    ];
    assert_eq!(streak(&broken, e, "action.contract", None), None);
    let mut hangar = three.clone();
    hangar[2].counts = false;
    assert_eq!(streak(&hangar, e, "action.contract", None), None, "a revert of Hangar's own apply does not count");
}

#[test]
fn rules_are_checked_like_triage_rules() {
    assert!(check_rules("Never propose rules about greetings.\n\tTabs are fine.\n").is_ok());
    assert!(check_rules(&"x".repeat(5000)).expect_err("too big").contains("4 KB"));
    assert!(check_rules("a\u{202e}b").expect_err("hidden").contains("U+202E"));
}
