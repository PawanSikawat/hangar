//! `analyse: { auto: low }` (#14 slice 14): Hangar checks its own Low-risk
//! rule with the automation's evals and applies it only when every eval
//! passes with it; otherwise it waits for the owner, with why.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::analyse::{ProposalStatus, Signal, SignalKind};
use hangar_core::eval::SetStatus;
use hangar_engine::Engine;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_store::Store;
use serde_json::json;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct Harness {
    home: tempfile::TempDir,
    engine: Engine,
    exec: ScriptedExecutor,
    notes: RecordingNotifier,
}

const AUTO: &str = "name: Vote\nanalyse: { auto: low }\n";
const EVAL: &str = "inputs: {}\nexpect: { summary: { includes: [ok] } }\n";
const RULE: &str = "Name the checks you ran, then the vote.";

fn harness(automation: &str, settings: &str, evals: usize) -> Harness {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", &format!("notifications: false\nclaude_binary: sh\n{settings}"));
    write(r, "automations/vote/automation.yaml", automation);
    for i in 0..evals {
        write(r, &format!("automations/vote/evals/e{i}.yaml"), EVAL);
    }
    let exec = ScriptedExecutor::new();
    let notes = RecordingNotifier::default();
    let engine = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(notes.clone()))
        .build()
        .expect("engine");
    assert!(engine.registry().problems.is_empty(), "{:#?}", engine.registry().problems);
    Harness { home, engine, exec, notes }
}

impl Harness {
    fn sent(&self) -> Vec<(String, String)> {
        self.notes.sent.lock().map(|s| s.clone()).unwrap_or_default()
    }

    fn learned(&self) -> String {
        std::fs::read_to_string(self.home.path().join("automations/vote/guidelines/learned.md")).unwrap_or_default()
    }

    /// One piece of the owner's evidence, then a proposal of `rule` on
    /// "Propose again"; `then`: the answers of the eval runs after it.
    async fn propose(&self, rule: &str, then: &[serde_json::Value]) -> hangar_core::analyse::Proposal {
        self.engine
            .store()
            .add_signal(Signal {
                id: hangar_core::model::new_id(),
                element: "automation:vote".into(),
                facet: "guideline.text".into(),
                kind: SignalKind::DraftEdited,
                run_id: None,
                draft_id: None,
                before: Some("+1".into()),
                after: Some("Checked signatures. +1".into()),
                detail: String::new(),
                at: chrono::Utc::now(),
                used_by: None,
            })
            .await
            .expect("signal");
        // The call reports its cost (nothing): one that does not counts at the cap it was given.
        self.exec.push(Ok(hangar_engine::executor::ExecOutput {
            structured: Some(json!({ "rule": rule, "rationale": "r", "expected": "e" })),
            cost_usd: Some(0.0),
            ..Default::default()
        }));
        for a in then {
            self.exec.push_json(a.clone());
        }
        self.engine.analyse("vote", true).await.expect("asks").expect("a proposal")
    }

    async fn audit(&self, action: &str) -> Vec<hangar_core::model::AuditEntry> {
        self.engine.store().list_audit(Default::default()).await.expect("audit").into_iter().filter(|a| a.action == action).collect()
    }

    /// The check Hangar started for a proposal, once it has ended.
    async fn checked(&self, pid: &str) -> hangar_core::eval::EvalSet {
        for _ in 0..500 {
            let set = self.engine.store().proposal_eval_sets(pid).await.expect("sets").into_iter().next();
            if let Some(s) = set.filter(|s| s.status != SetStatus::Running) {
                // The decision is made right after the set's last update.
                for _ in 0..200 {
                    if !self.audit("proposal.checked").await.is_empty()
                        // Applying is not decided yet: the write is under way.
                        && (!matches!(
                            self.engine.store().get_proposal(pid).await.expect("p").status,
                            ProposalStatus::Pending | ProposalStatus::Applying
                        ) || !self.audit("proposal.auto_held").await.is_empty())
                    {
                        return s;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                return s;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the check did not end");
    }
}

fn ok() -> serde_json::Value {
    json!({ "summary": "ok" })
}

fn bad() -> serde_json::Value {
    json!({ "summary": "nope" })
}

#[tokio::test]
async fn a_rule_whose_evals_all_pass_is_applied_by_hangar_and_can_be_reverted() {
    let h = harness(AUTO, "", 2);
    let e = &h.engine;
    // e0 passes both ways; e1 fails without the rule and passes with it twice (fixes).
    let p = h.propose(RULE, &[ok(), ok(), bad(), ok(), bad()]).await;
    let set = h.checked(&p.id).await;
    assert_eq!((set.status, set.actor.as_str()), (SetStatus::Done, "hangar"));
    let p = e.store().get_proposal(&p.id).await.expect("p");
    assert_eq!((p.status, p.applied_by.as_deref()), (ProposalStatus::Accepted, Some("hangar")));
    assert!(h.learned().contains(&format!("- {RULE}")));
    let evolved = h.audit("definition.evolved").await;
    assert_eq!(
        (evolved[0].actor.as_str(), &evolved[0].detail["auto"], &evolved[0].detail["set"]),
        ("hangar", &json!(true), &json!(set.id))
    );
    // The notice follows the write: wait for it rather than race it.
    for _ in 0..200 {
        if h.sent().len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let titles: Vec<String> = h.sent().into_iter().map(|(t, _)| t).collect();
    assert_eq!(titles, ["Checking a proposed rule: Vote", "Applied a learned rule: Vote"]);
    assert!(h.sent()[1].1.contains("Its 2 evals all pass with it"));
    // The card: applied by Hangar, measured like any rule, nothing paused.
    let l = e.learning("vote").await.expect("learning");
    assert_eq!(l.auto.as_ref().map(|a| a.paused.clone()), Some(None));
    assert!(l.measuring && l.proposals[0].proposal.applied_by.as_deref() == Some("hangar"));
    let view = e.proposal_check(&p.id).await.expect("view");
    assert!(view.auto && view.auto_note.is_none());

    // Revert is the owner's as always; after it Hangar applies nothing itself for 30 days.
    e.revert_proposal(&p.id).await.expect("reverted");
    assert!(!h.learned().contains(RULE));
    assert_eq!(h.audit("definition.reverted").await[0].detail["applied_by"], "hangar");
    let paused = e.learning("vote").await.expect("l").auto.and_then(|a| a.paused).expect("paused");
    assert!(paused.starts_with("you reverted a rule Hangar applied"), "{paused}");
    let next = h.propose("Say what you checked first.", &[]).await;
    assert_eq!(e.store().get_proposal(&next.id).await.expect("p").status, ProposalStatus::Pending);
    assert!(e.store().proposal_eval_sets(&next.id).await.expect("sets").is_empty(), "no check started");
    let note = e.proposal_check(&next.id).await.expect("view").auto_note.expect("why");
    assert!(note.starts_with("Hangar did not check it itself: you reverted"), "{note}");
    assert!(h.sent().last().is_some_and(|(t, b)| t == "Proposed change: Vote" && b.contains("did not check it itself")));
}

#[tokio::test]
async fn a_rule_that_breaks_an_eval_or_fails_both_ways_waits_for_the_owner() {
    let h = harness(AUTO, "", 1);
    let e = &h.engine;
    // Passes without, fails with, fails again with: breaks.
    let p = h.propose(RULE, &[ok(), bad(), bad()]).await;
    h.checked(&p.id).await;
    assert_eq!(e.store().get_proposal(&p.id).await.expect("p").status, ProposalStatus::Pending);
    assert!(h.learned().is_empty(), "nothing written");
    let note = e.proposal_check(&p.id).await.expect("view").auto_note.expect("why");
    assert_eq!(note, "Hangar did not apply it: its evals found 1 that breaks");
    for _ in 0..200 {
        if h.sent().last().is_some_and(|(t, _)| t.starts_with("A proposed rule waits")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let (t, b) = h.sent().pop().expect("told");
    assert_eq!(
        (t.as_str(), b.as_str()),
        ("A proposed rule waits for you: Vote", "Hangar did not apply it: its evals found 1 that breaks.")
    );
    // The owner's own Check again replaces the note.
    h.exec.push_json(ok());
    h.exec.push_json(ok());
    let again = e.check_proposal(&p.id, "me").await.expect("starts");
    tokio::time::timeout(Duration::from_secs(10), e.wait_for_evals(&again.id)).await.expect("in time").expect("set");
    assert_eq!(e.proposal_check(&p.id).await.expect("view").auto_note, None);
    assert_eq!(e.store().get_proposal(&p.id).await.expect("p").status, ProposalStatus::Pending, "only Hangar's own check applies");
    // The owner can still accept it.
    e.accept_proposal(&p.id, None).await.expect("accepted");
    assert_eq!(e.store().get_proposal(&p.id).await.expect("p").applied_by, None);
    assert_eq!(h.audit("definition.evolved").await[0].actor, "me");

    // An eval that fails with and without it is no evidence.
    let h = harness(AUTO, "", 1);
    let p = h.propose(RULE, &[bad(), bad()]).await;
    h.checked(&p.id).await;
    assert_eq!(h.engine.store().get_proposal(&p.id).await.expect("p").status, ProposalStatus::Pending);
    assert_eq!(
        h.engine.proposal_check(&p.id).await.expect("view").auto_note.as_deref(),
        Some("Hangar did not apply it: 1 eval fails with the rule as well as without it")
    );
}

/// Why Hangar did not start its own check of a proposal it left waiting.
async fn why(h: &Harness, pid: &str) -> String {
    assert!(h.engine.store().proposal_eval_sets(pid).await.expect("sets").is_empty(), "no check started");
    assert_eq!(h.engine.store().get_proposal(pid).await.expect("p").status, ProposalStatus::Pending);
    h.engine.proposal_check(pid).await.expect("view").auto_note.expect("why")
}

#[tokio::test]
async fn hangar_does_not_start_a_check_it_cannot_bound_or_has_nothing_to_check_with() {
    let h = harness(AUTO, "", 0);
    let p = h.propose(RULE, &[]).await;
    assert_eq!(why(&h, &p.id).await, "Hangar did not check it itself: it has no evals");

    let h = harness(AUTO, "", 1);
    write(h.home.path(), "automations/vote/evals/broken.yaml", "expect: [\n");
    h.engine.reload();
    let p = h.propose(RULE, &[]).await;
    assert_eq!(why(&h, &p.id).await, "Hangar did not check it itself: its eval broken does not load");

    let h = harness("name: Vote\nanalyse: { auto: low }\nexecutor: { type: codex }\n", "", 1);
    let p = h.propose(RULE, &[]).await;
    assert_eq!(why(&h, &p.id).await, "Hangar did not check it itself: its AI tool does not cap what each eval run may cost");

    // Each eval three times at the per-run cap ($2) is $6: more than the $5 left.
    let h = harness(AUTO, "budget: { monthly_usd: 5, per_run_usd: 2 }\n", 1);
    let p = h.propose(RULE, &[]).await;
    assert_eq!(
        why(&h, &p.id).await,
        "Hangar did not check it itself: this month's budget has $5.00 left and the check may cost up to $6.00"
    );
    assert_eq!(h.audit("proposal.auto_skipped").await.len(), 1);
    assert!(h.sent().last().is_some_and(|(t, _)| t == "Proposed change: Vote"), "{:?}", h.sent());
}

#[tokio::test]
async fn without_auto_low_nothing_changes() {
    let h = harness("name: Vote\nanalyse: { auto: medium }\n", "", 1);
    let p = h.propose(RULE, &[]).await;
    assert!(h.engine.store().proposal_eval_sets(&p.id).await.expect("sets").is_empty());
    assert_eq!(h.sent(), [("Proposed change: Vote".to_string(), RULE.to_string())]);
    let l = h.engine.learning("vote").await.expect("l");
    assert!(l.auto.is_none());
    let view = h.engine.proposal_check(&p.id).await.expect("view");
    assert!(!view.auto && view.auto_note.is_none());
    let report = h.engine.automation_health("vote").await;
    assert!(
        report.checks.iter().any(|c| c.status == hangar_core::enums::CheckStatus::Warn && c.detail.contains("is not `low`")),
        "{report:?}"
    );
}
