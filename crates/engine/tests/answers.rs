//! Hangar learns which suggestions you want (#14 slice 17): the tally of
//! your answers, Stop suggesting this here (offered, shown first, written,
//! undone exactly), Keep suggesting, and your rules for proposals.

use std::path::Path;
use std::sync::Arc;

use chrono::{Duration, Utc};
use hangar_core::analyse::{Proposal, ProposalStatus, Risk};
use hangar_core::answers::SkipStatus;
use hangar_core::tune::{Suggestion, SuggestionStatus};
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::{Engine, EngineError};
use hangar_store::Store;
use serde_json::json;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

const AUTO: &str = "name: Vote\ndescription: Votes\nsteps:\n  - { title: Read, instructions: Read it. }\n";
const ACTIONS: &str = "note:\n  name: Note\n  type: manual\n";

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
    notes: Arc<RecordingNotifier>,
}

fn harness() -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "actions.yaml", ACTIONS);
    write(r, "automations/vote/automation.yaml", AUTO);
    let exec = ScriptedExecutor::new();
    let notes = Arc::new(RecordingNotifier::default());
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(notes.clone())
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, exec, notes }
}

async fn rejected(e: &Engine, rule: &str, reason: &str, days_ago: i64) {
    let at = Utc::now() - Duration::days(days_ago);
    let p = Proposal {
        id: hangar_core::model::new_id(),
        element: "automation:vote".into(),
        facet: "guideline.text".into(),
        file: "automations/vote/guidelines/learned.md".into(),
        rule: rule.into(),
        rationale: "r".into(),
        expected: "e".into(),
        evidence: vec![],
        risk: Risk::Low,
        status: ProposalStatus::Rejected,
        reason: Some(reason.into()),
        created_at: at,
        decided_at: Some(at),
        snooze_until: None,
        accepted_at: None,
        applied_by: None,
    };
    e.store().save_proposal(p).await.expect("saved");
}

async fn turned_down(e: &Engine, element: &str, facet: &str, to: SuggestionStatus) {
    let s = Suggestion {
        id: hangar_core::model::new_id(),
        automation_id: element.into(),
        facet: facet.into(),
        from: "a".into(),
        to: "b".into(),
        runs: 0,
        evidence: vec![],
        days: 0,
        cost_usd: None,
        status: SuggestionStatus::Pending,
        reason: None,
        created_at: Utc::now(),
        decided_at: None,
    };
    let id = s.id.clone();
    e.store().add_suggestion(s).await.expect("add");
    let mid = if to == SuggestionStatus::Undone { SuggestionStatus::Applied } else { to };
    assert!(e.store().transition_suggestion(&id, SuggestionStatus::Pending, mid, Some("not this".into())).await.expect("move"));
    if to == SuggestionStatus::Undone {
        assert!(e.store().transition_suggestion(&id, SuggestionStatus::Applied, to, None).await.expect("undo"));
    }
}

#[tokio::test]
async fn two_rejected_proposals_offer_stop_which_is_shown_written_and_undone_exactly() {
    let h = harness();
    assert!(h.e.skip_offers("automation:vote").await.expect("offers").is_empty());
    rejected(&h.e, "Keep votes short.", "Some RCs need the full list", 3).await;
    assert!(h.e.skip_offers("automation:vote").await.expect("offers").is_empty(), "one rejection is not the pause");
    rejected(&h.e, "Leave out the platform line.", "The RM asks for it", 1).await;
    let offers = h.e.skip_offers("automation:vote").await.expect("offers");
    assert_eq!(offers.len(), 1);
    let o = &offers[0];
    assert_eq!(
        (o.offer.family.as_str(), o.offer.words.clone()),
        ("proposals", vec!["guideline.text".to_string(), "automation.steps".to_string(), "automation.findings".to_string()])
    );
    assert_eq!(o.reasons, ["The RM asks for it", "Some RCs need the full list"]);
    assert_eq!(h.notes.sent.lock().expect("lock").len(), 1, "told once");
    assert_eq!(h.e.skip_offers("automation:vote").await.expect("offers").len(), 1, "not offered twice");
    assert_eq!(h.notes.sent.lock().expect("lock").len(), 1);

    let dry = h.e.apply_skip(&o.offer.id, true, None).await.expect("dry run");
    assert!(dry.diff.contains("+ analyse: { skip: [guideline.text, automation.steps, automation.findings] }"), "{}", dry.diff);
    let file = h.home.path().join("automations/vote/automation.yaml");
    assert_eq!(std::fs::read_to_string(&file).expect("read"), AUTO, "a dry run writes nothing");
    let err = h.e.apply_skip(&o.offer.id, false, Some("stale")).await.expect_err("stale hash");
    assert!(matches!(err, EngineError::Conflict(_)), "{err}");
    assert_eq!(h.e.store().get_skip_offer(&o.offer.id).await.expect("get").status, SkipStatus::Pending, "back to pending");
    h.e.apply_skip(&o.offer.id, false, Some(&dry.hash)).await.expect("applied");
    assert!(h.e.registry().automations["vote"].spec.analyse.skips("guideline.text"));
    let err = h.e.apply_skip(&o.offer.id, false, Some(&dry.hash)).await.expect_err("once");
    assert!(matches!(err, EngineError::Conflict(_)));
    let shown = h.e.skip_offers("automation:vote").await.expect("offers");
    assert_eq!(shown[0].offer.status, SkipStatus::Applied, "shown with its Undo");

    h.e.undo_skip(&o.offer.id).await.expect("undone");
    assert_eq!(std::fs::read_to_string(&file).expect("read"), AUTO, "exactly what it wrote goes");
    assert!(h.e.skip_offers("automation:vote").await.expect("offers").is_empty(), "no new offer without a new streak");
    assert!(h.e.undo_skip(&o.offer.id).await.is_err(), "undone once");
    let audit = h.e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "definition.tuned" && a.detail["facet"] == "analyse.skip"));
    assert!(audit.iter().any(|a| a.action == "definition.untuned"));
}

#[tokio::test]
async fn keep_suggesting_waits_for_a_new_streak_and_a_hand_skip_makes_an_offer_stale() {
    let h = harness();
    rejected(&h.e, "A", "no", 3).await;
    rejected(&h.e, "B", "no", 2).await;
    let o = h.e.skip_offers("automation:vote").await.expect("offers").remove(0);
    h.e.keep_suggesting(&o.offer.id).await.expect("kept");
    assert!(h.e.keep_suggesting(&o.offer.id).await.is_err(), "once");
    assert!(h.e.skip_offers("automation:vote").await.expect("offers").is_empty());
    rejected(&h.e, "C", "still no", 1).await;
    rejected(&h.e, "D", "still no", 0).await;
    let again = h.e.skip_offers("automation:vote").await.expect("offers");
    assert_eq!(again.len(), 1, "two newer rejections are a new pause");

    // The owner skips by hand: the offer no longer matches and goes stale.
    write(h.home.path(), "automations/vote/automation.yaml", &format!("{AUTO}analyse: {{ skip: [guideline.text] }}\n"));
    h.e.reload();
    assert!(h.e.skip_offers("automation:vote").await.expect("offers").is_empty());
    assert_eq!(h.e.store().get_skip_offer(&again[0].offer.id).await.expect("get").status, SkipStatus::Stale);
    let err = h.e.apply_skip(&again[0].offer.id, true, None).await.expect_err("stale");
    assert!(matches!(err, EngineError::Conflict(_)));
}

#[tokio::test]
async fn three_contract_rules_turned_down_offer_a_skip_inside_the_actions_entry() {
    let h = harness();
    turned_down(&h.e, "action:note", "action.contract.links", SuggestionStatus::Dismissed).await;
    turned_down(&h.e, "action:note", "action.contract.max_chars", SuggestionStatus::Undone).await;
    assert!(h.e.skip_offers("action:note").await.expect("offers").is_empty(), "two are not a streak");
    turned_down(&h.e, "action:note", "action.contract.only_for", SuggestionStatus::Dismissed).await;
    let o = h.e.skip_offers("action:note").await.expect("offers").remove(0);
    assert_eq!(o.offer.words, ["action.contract"]);
    let dry = h.e.apply_skip(&o.offer.id, true, None).await.expect("dry run");
    assert_eq!(dry.file, "actions.yaml");
    h.e.apply_skip(&o.offer.id, false, Some(&dry.hash)).await.expect("applied");
    let text = std::fs::read_to_string(h.home.path().join("actions.yaml")).expect("read");
    assert_eq!(text, format!("{ACTIONS}  analyse: {{ skip: [action.contract] }}\n"));
    assert!(h.e.registry().actions["note"].analyse.skips("action.contract.links"));

    // Connector levels, per automation.
    for c in ["github", "gmail", "slack"] {
        turned_down(&h.e, "vote", &format!("capabilities.connectors.{c}"), SuggestionStatus::Dismissed).await;
    }
    let o = h.e.skip_offers("automation:vote").await.expect("offers");
    assert_eq!(o.iter().map(|x| x.offer.family.as_str()).collect::<Vec<_>>(), ["capabilities.connectors"]);
    assert!(h.e.skip_offers("automation:gone").await.expect("offers").is_empty());
}

#[tokio::test]
async fn three_schedules_for_a_routine_turned_down_offer_to_stop_suggesting_them() {
    let h = harness();
    for status in [SuggestionStatus::Dismissed, SuggestionStatus::Undone] {
        turned_down(&h.e, "vote", "trigger.routine", status).await;
    }
    assert!(h.e.skip_offers("automation:vote").await.expect("offers").is_empty(), "two are not a streak");
    turned_down(&h.e, "vote", "trigger.routine", SuggestionStatus::Dismissed).await;
    let o = h.e.skip_offers("automation:vote").await.expect("offers").remove(0);
    assert_eq!((o.offer.family.as_str(), o.offer.words.clone()), ("trigger.routine", vec!["trigger.routine".to_string()]));
    let dry = h.e.apply_skip(&o.offer.id, true, None).await.expect("dry run");
    h.e.apply_skip(&o.offer.id, false, Some(&dry.hash)).await.expect("applied");
    let a = &h.e.registry().automations["vote"].spec.analyse;
    assert!(a.skips("trigger.routine") && !a.skips("trigger.schedule"), "only the routine offer stops");
    assert_eq!(h.e.answers_view().await.expect("view").tally[0].family, "trigger.routine");
}

#[tokio::test]
async fn the_tally_counts_your_answers_and_your_rules_steer_proposals() {
    let h = harness();
    rejected(&h.e, "A", "Some RCs need the full list", 2).await;
    turned_down(&h.e, "action:note", "action.contract.links", SuggestionStatus::Dismissed).await;
    turned_down(&h.e, "gone", "trigger.schedule", SuggestionStatus::Dismissed).await;
    let v = h.e.answers_view().await.expect("view");
    let fams: Vec<&str> = v.tally.iter().map(|t| t.family.as_str()).collect();
    assert_eq!(fams, ["guideline.text", "action.contract"], "a deleted automation is left out");
    // The "not this" text on the turned-down suggestions was written by the test, not typed by an owner: a suggestion has no
    // owner reason, so only the rejected proposal's words are shown.
    assert_eq!(v.reasons, ["Some RCs need the full list"]);
    assert!(v.rules.is_none() && v.problem.is_none());

    let preview = h.e.set_analyse_rules("Never propose rules about greetings.", None, true).await.expect("dry");
    assert!(preview.diff.contains("+ Never propose rules about greetings."));
    assert!(h.e.set_analyse_rules("x", Some("stale"), false).await.is_err());
    h.e.set_analyse_rules("Never propose rules about greetings.", Some(&preview.hash), false).await.expect("saved");
    let v = h.e.answers_view().await.expect("view");
    assert_eq!(v.rules.as_deref(), Some("Never propose rules about greetings.\n"));
    assert!(v.version.is_some());

    // Proposals read them as the owner's.
    for i in 0..3 {
        let d = hangar_core::analyse::Signal {
            id: hangar_core::model::new_id(),
            element: "automation:vote".into(),
            facet: "guideline.text".into(),
            kind: hangar_core::analyse::SignalKind::DraftEdited,
            run_id: None,
            draft_id: Some(format!("d{i}")),
            before: Some("+1 binding".into()),
            after: Some("+1 (non-binding)".into()),
            detail: String::new(),
            at: Utc::now(),
            used_by: None,
        };
        h.e.store().add_signal(d).await.expect("signal");
    }
    // A rules file that cannot be used makes proposals fail, told once.
    write(h.home.path(), "analyse.md", "Never\u{202e} this.\n");
    let v = h.e.answers_view().await.expect("view");
    assert!(v.problem.as_deref().is_some_and(|p| p.contains("U+202E")));
    let before = h.notes.sent.lock().expect("lock").len();
    assert!(h.e.analyse("vote", true).await.is_err());
    assert!(h.e.analyse("vote", true).await.is_err());
    assert_eq!(h.notes.sent.lock().expect("lock").len(), before + 1, "told once");
    write(h.home.path(), "analyse.md", "Never propose rules about greetings.\n");
    h.exec.push_json(json!({ "rule": "Say non-binding.", "rationale": "r", "expected": "e" }));
    let _ = h.e.analyse("vote", true).await;
    let req = h.exec.requests().pop().expect("asked");
    assert!(req.system_prompt.contains("Never propose rules about greetings."), "{}", req.system_prompt);
}

#[tokio::test]
async fn a_stop_cut_short_is_settled_from_the_file_and_a_hand_skip_meanwhile_makes_it_stale() {
    let h = harness();
    rejected(&h.e, "A", "no", 3).await;
    rejected(&h.e, "B", "no", 2).await;
    let o = h.e.skip_offers("automation:vote").await.expect("offers").remove(0).offer;
    // Hangar stopped while writing: nothing in the file, so back to pending.
    assert!(h.e.store().transition_skip_offer(&o.id, SkipStatus::Pending, SkipStatus::Applying, None).await.expect("claim"));
    assert_eq!(h.e.settle_applying_skips().await, 1);
    assert_eq!(h.e.store().get_skip_offer(&o.id).await.expect("get").status, SkipStatus::Pending);
    // The words made it into the file: applied.
    assert!(h.e.store().transition_skip_offer(&o.id, SkipStatus::Pending, SkipStatus::Applying, None).await.expect("claim"));
    write(
        h.home.path(),
        "automations/vote/automation.yaml",
        &format!("{AUTO}analyse: {{ skip: [guideline.text, automation.steps, automation.findings] }}\n"),
    );
    h.e.reload();
    assert_eq!(h.e.settle_applying_skips().await, 1);
    assert_eq!(h.e.store().get_skip_offer(&o.id).await.expect("get").status, SkipStatus::Applied);

    // A hand skip between the offer and Stop: nothing written, the offer stale.
    let h = harness();
    rejected(&h.e, "A", "no", 3).await;
    rejected(&h.e, "B", "no", 2).await;
    let o = h.e.skip_offers("automation:vote").await.expect("offers").remove(0).offer;
    write(h.home.path(), "automations/vote/automation.yaml", &format!("{AUTO}analyse: {{ skip: [automation.steps] }}\n"));
    h.e.reload();
    let err = h.e.apply_skip(&o.id, false, Some("x")).await.expect_err("changed");
    assert!(matches!(err, EngineError::Conflict(_)), "{err}");
    assert_eq!(h.e.store().get_skip_offer(&o.id).await.expect("get").status, SkipStatus::Stale);
}

#[tokio::test]
async fn rules_saved_twice_and_a_folder_in_their_place() {
    let h = harness();
    let p = h.e.set_analyse_rules("One.", None, true).await.expect("dry");
    h.e.set_analyse_rules("One.", Some(&p.hash), false).await.expect("saved");
    let p = h.e.set_analyse_rules("Two.", None, true).await.expect("dry");
    assert!(p.diff.contains("- One.") && p.diff.contains("+ Two."), "{}", p.diff);
    h.e.set_analyse_rules("Two.", Some(&p.hash), false).await.expect("saved again");
    std::fs::remove_file(h.home.path().join("analyse.md")).expect("rm");
    std::fs::create_dir(h.home.path().join("analyse.md")).expect("dir");
    let v = h.e.answers_view().await.expect("view");
    assert!(v.problem.as_deref().is_some_and(|p| p.contains("cannot be read")), "{v:?}");
    assert!(h.e.set_analyse_rules("x", None, true).await.is_err(), "a folder is not overwritten");
    assert!(h.e.skip_offers("nonsense").await.expect("offers").is_empty());
}

#[tokio::test]
async fn after_keep_suggesting_one_more_rejection_is_not_a_new_pause() {
    let h = harness();
    rejected(&h.e, "A", "no", 5).await;
    rejected(&h.e, "B", "no", 4).await;
    let o = h.e.skip_offers("automation:vote").await.expect("offers").remove(0);
    h.e.keep_suggesting(&o.offer.id).await.expect("kept");
    rejected(&h.e, "C", "no", 0).await;
    assert!(h.e.skip_offers("automation:vote").await.expect("offers").is_empty(), "one rejection after Keep is not two");
    // A preview of a stale offer changes nothing.
    let h = harness();
    rejected(&h.e, "A", "no", 3).await;
    rejected(&h.e, "B", "no", 2).await;
    let o = h.e.skip_offers("automation:vote").await.expect("offers").remove(0).offer;
    write(h.home.path(), "automations/vote/automation.yaml", &format!("{AUTO}analyse: {{ skip: [automation.steps] }}\n"));
    h.e.reload();
    assert!(h.e.apply_skip(&o.id, true, None).await.is_err());
    assert_eq!(h.e.store().get_skip_offer(&o.id).await.expect("get").status, SkipStatus::Pending, "a preview writes nothing");
    assert!(h.e.action_skip_offers().await.expect("offers").is_empty());
}
