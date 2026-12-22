//! Every question Hangar asks comes with its recommended answer, a reason and
//! the effect (#46): the engine computes it in one place from what the store
//! holds. A widening choice is never recommended under a hold or a tripwire,
//! a held automation recommends Review, and what cannot be computed
//! recommends nothing.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use hangar_core::alerts::{ChannelKind, Kind, Secret};
use hangar_core::enums::{CheckStatus, RunStatus};
use hangar_core::eval::{EvalResult, EvalSet, Observed, SetStatus, Verdict};
use hangar_core::model::{Case, Run, new_id};
use hangar_core::needs::NeedKind;
use hangar_core::question::{Question, QuestionKind};
use hangar_engine::Engine;
use hangar_engine::alerts::RecordingSender;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::hold::RunTrip;
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_store::{ChannelStatus, Store};
use serde_json::{Map, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
}

fn harness_with(settings: &str, ci: &str) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", settings);
    write(r, "automations/ci/automation.yaml", ci);
    let exec = ScriptedExecutor::new();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .alert_sender(Arc::new(RecordingSender::answering(200)))
        .build()
        .expect("engine");
    H { home, e, exec }
}

const SETTINGS: &str = "notifications: false\nclaude_binary: sh\nmin_free_disk_gb: 0\n";
const CI: &str = "name: CI\nsteps:\n  - { title: Read }\ncapabilities:\n  tools: [git]\n";

fn harness() -> H {
    harness_with(SETTINGS, CI)
}

fn q(n: &hangar_core::needs::Need) -> &Question {
    n.question.as_ref().unwrap_or_else(|| panic!("{} has no question", n.key))
}

/// A run whose transcript has its AI tool refused on a network host.
async fn refused_run(h: &H, host: &str) -> Run {
    let line = json!({ "type": "user", "message": { "content": [{
        "type": "tool_result", "is_error": true,
        "content": format!("curl: (56) CONNECT tunnel failed\n<sandbox_violations>\ndeny network-outbound {host}:443 (user denied)")
    }] } })
    .to_string();
    h.exec.push_transcript(vec![line]);
    h.exec.push_json(json!({ "summary": "s", "findings": [] }));
    let r = h.e.start_run("ci", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..400 {
        let x = h.e.store().get_run(&r.id).await.expect("run");
        if x.status.is_terminal() && !h.e.is_active(&r.id) {
            return x;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the run did not finish");
}

async fn grant_question(h: &H, run: &Run) -> Question {
    let o = h.e.run_overview(&run.id).await.expect("overview");
    let g = o.refused.iter().find(|g| g.fix.is_some()).expect("a refused group with a grant");
    g.question.clone().expect("a question")
}

#[tokio::test]
async fn every_inbox_row_that_asks_something_carries_a_question() {
    let h = harness_with("notifications: false\nclaude_binary: sh\nmin_free_disk_gb: 100000000000\n", CI);
    let (r, e) = (h.home.path(), &h.e);
    // A held automation, a definition that does not load, a failing check, a failing channel, a full disk.
    e.store().trip("ci", "run-1").await.expect("trip");
    write(r, "automations/broken/automation.yaml", "name: Broken\nlifecycle: single\nschedul: daily\n");
    write(r, "automations/ci/automation.yaml", "name: CI\ncapabilities:\n  tools: [hangar-test-missing-program]\n");
    assert!(e.reload_if_changed(), "reloaded");
    e.automation_health("ci").await;
    e.check_disk().await;
    e.set_alert_channel(
        ChannelKind::Slack,
        Some(Secret::Slack { url: "https://hooks.slack.com/services/T0/B0/x".into() }),
        vec![Kind::Held],
    )
    .await
    .expect("set up");
    e.store()
        .set_channel_status(
            ChannelKind::Slack,
            ChannelStatus { last_code: Some(404), failing_since: Some(Utc::now()), told: true, last_sent: None },
        )
        .await
        .expect("failing");
    let needs = e.needs().await;
    let of = |k: NeedKind| needs.iter().find(|n| n.kind == k).unwrap_or_else(|| panic!("{k:?} row"));

    let held = q(of(NeedKind::Held));
    assert_eq!((held.kind, held.recommended), (QuestionKind::Held, Some("review")));
    assert_eq!(held.reason.as_deref(), Some("ci is held until you decide"), "no run record, so no count is quoted");
    assert!(held.choices.iter().any(|c| c.id == "release" && c.widens));

    let problem = q(of(NeedKind::Problem));
    assert_eq!(problem.kind, QuestionKind::Problem);
    assert!(problem.choices.iter().any(|c| c.id == "fix"));

    let health = q(of(NeedKind::Health));
    assert_eq!(health.kind, QuestionKind::Health);
    assert_eq!(health.recommended.is_some(), health.reason.is_some());

    let channel = q(of(NeedKind::Channel));
    assert_eq!((channel.recommended, channel.reason.as_deref()), (Some("test"), Some("its last send got HTTP 404")));

    let disk = q(of(NeedKind::Disk));
    assert_eq!(disk.recommended, Some("open"));
    assert!(disk.reason.as_deref().is_some_and(|r| r.starts_with("the check reads ")), "{:?}", disk.reason);
    // Every row of the list is accounted for: a row without a question is only an unreadable source.
    for n in &needs {
        assert!(n.question.is_some() || n.key.starts_with("health:unreadable-"), "{}", n.key);
    }
}

#[tokio::test]
async fn a_held_run_page_recommends_review_with_the_number_of_signs_and_never_release() {
    let h = harness();
    let run = refused_run(&h, "api.example.org").await;
    for (held, waiting) in [(true, true), (false, true)] {
        let trip = RunTrip { signals: vec![], tripped: true, held, waiting };
        let question = h.e.run_question(&run, Some(&trip)).await.expect("asks");
        assert_eq!((question.kind, question.recommended), (QuestionKind::Held, Some("review")), "held {held}");
        assert_eq!(question.reason.as_deref(), Some("the run showed 0 signs of prompt injection"));
    }
    // Once decided it asks nothing; an eval run never does.
    let done = RunTrip { signals: vec![], tripped: true, held: false, waiting: false };
    assert!(h.e.run_question(&run, Some(&done)).await.is_none());
    let mut eval = run.clone();
    eval.eval = Some("set".into());
    assert!(h.e.run_question(&eval, Some(&RunTrip { signals: vec![], tripped: true, held: true, waiting: true })).await.is_none());
}

#[tokio::test]
async fn a_refused_grant_is_recommended_only_for_a_repeat_and_never_under_a_hold_or_tripwire() {
    let h = harness();
    // Once: a single refusal may be a steered run asking.
    let first = refused_run(&h, "api.example.org").await;
    let q1 = grant_question(&h, &first).await;
    assert_eq!((q1.kind, q1.recommended, q1.reason.clone()), (QuestionKind::Refused, None, None));
    let grant = q1.choices.iter().find(|c| c.id == "grant").expect("grant");
    assert!(
        grant.widens
            && grant.effect == "Widens: adds api.example.org to ci's hosts: every program its runs start may then reach api.example.org",
        "{}",
        grant.effect
    );
    // Again, in earlier and later runs: the numbers come from the three records.
    refused_run(&h, "api.example.org").await;
    let third = refused_run(&h, "api.example.org").await;
    let q3 = grant_question(&h, &third).await;
    assert_eq!(q3.recommended, Some("grant"));
    assert_eq!(q3.reason.as_deref(), Some("refused in 3 of its last 3 runs"));
    // A different host was refused once only.
    let other = refused_run(&h, "cdn.example.net").await;
    assert_eq!(grant_question(&h, &other).await.recommended, None);
    assert_eq!(
        grant_question(&h, &third).await.reason.as_deref(),
        Some("refused in 3 of its last 3 runs"),
        "a later run is no part of an earlier one's history"
    );
    let fifth = refused_run(&h, "api.example.org").await;
    assert_eq!(grant_question(&h, &fifth).await.reason.as_deref(), Some("refused in 4 of its last 5 runs"), "the count follows the store");
    // Held: the grant is still offered, with its effect, and nothing is recommended.
    h.e.store().trip("ci", &third.id).await.expect("trip");
    let held = grant_question(&h, &third).await;
    assert_eq!((held.recommended, held.reason.clone()), (None, None));
    assert!(held.choices.iter().any(|c| c.id == "grant" && c.widens));
    // A tripwire on the run alone (the hold lifted, its case flagged) is just as unsafe.
    h.e.store().release_trip("ci", None).await.expect("release");
    assert_eq!(grant_question(&h, &third).await.recommended, Some("grant"), "calm again");
    let case = Case {
        id: new_id(),
        automation_id: "ci".into(),
        key: "k".into(),
        title: "t".into(),
        url: None,
        status: hangar_core::enums::CaseStatus::Active,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        closed: None,
        deadline: None,
        flag: None,
    };
    h.e.store().save_case(case.clone()).await.expect("case");
    let mut flagged = h.e.store().get_run(&third.id).await.expect("run");
    flagged.case_id = Some(case.id.clone());
    h.e.store().save_run(flagged).await.expect("run");
    h.e.store().set_case_flag(&case.id, Some("possible injection".into())).await.expect("flag");
    assert_eq!(grant_question(&h, &third).await.recommended, None, "a flagged case is a tripwire");
}

#[tokio::test]
async fn an_interpreter_or_an_odd_name_is_never_recommended() {
    let h = harness();
    let bash = |cmd: &str| {
        json!({ "type": "result", "permission_denials": [{ "tool_name": "Bash", "tool_input": { "command": cmd } }] }).to_string()
    };
    for cmd in ["bash a.sh", "bash b.sh", "bash c.sh"] {
        h.exec.push_transcript(vec![bash(cmd)]);
        h.exec.push_json(json!({ "summary": "s", "findings": [] }));
        let r = h.e.start_run("ci", StartRun::manual(Map::new())).await.expect("starts");
        for _ in 0..400 {
            if h.e.store().get_run(&r.id).await.expect("run").status.is_terminal() && !h.e.is_active(&r.id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    let runs = h.e.store().list_runs(Default::default()).await.expect("runs");
    let o = h.e.run_overview(&runs[0].id).await.expect("overview");
    let g = o.refused.iter().find(|g| g.fix.as_ref().is_some_and(|f| f.value == "bash")).expect("bash group");
    let question = g.question.as_ref().expect("asks");
    assert_eq!(question.recommended, None, "bash can start any program, so even a repeat is not recommended");
    assert!(question.choices.iter().any(|c| c.id == "grant" && c.widens && c.effect.starts_with("Widens: adds bash")));
    // A name that is not one plain program or host is no question at all.
    let odd = hangar_engine::overview_run::RefusedGroup {
        cause: hangar_engine::overview_run::Cause::Host("a b".into()),
        label: String::new(),
        count: 1,
        examples: vec![],
        advice: String::new(),
        fix: Some(hangar_engine::overview_run::Fix {
            kind: hangar_engine::definitions::GrantKind::Host,
            value: "a b; rm".into(),
            warning: String::new(),
        }),
        question: None,
    };
    let mut groups = vec![odd];
    h.e.refused_questions(&runs[0], &mut groups).await;
    assert!(groups[0].question.is_none());
}

#[tokio::test]
async fn a_blocked_run_recommends_retry_when_its_checks_pass_and_its_checks_when_they_fail() {
    let h = harness();
    let mut run = refused_run(&h, "api.example.org").await;
    run.status = RunStatus::Blocked;
    // The run's own start already checked its automation: those checks pass.
    let report = h.e.automation_health("ci").await;
    assert!(report.status != CheckStatus::Fail, "{report:?}");
    let q1 = h.e.run_question(&run, None).await.expect("asks");
    assert_eq!((q1.recommended, q1.reason.as_deref()), (Some("retry"), Some("its checks pass now")));
    // A failing check.
    write(
        h.home.path(),
        "automations/ci/automation.yaml",
        "name: CI\ncapabilities:\n  tools: [hangar-test-missing-program, hangar-test-missing-two]\n",
    );
    assert!(h.e.reload_if_changed());
    h.e.automation_health("ci").await;
    let q2 = h.e.run_question(&run, None).await.expect("asks");
    assert_eq!((q2.recommended, q2.reason.as_deref()), (Some("checks"), Some("2 checks still fail")));
    // Held: a retry is refused, so nothing is recommended.
    h.e.store().trip("ci", "x").await.expect("trip");
    assert_eq!(h.e.run_question(&run, None).await.expect("asks").recommended, None);
    // A run that is not blocked asks nothing.
    run.status = RunStatus::Succeeded;
    h.e.store().release_trip("ci", None).await.expect("release");
    assert!(h.e.run_question(&run, None).await.is_none());
}

#[tokio::test]
async fn a_proposed_rule_is_recommended_from_its_check_and_nothing_without_one() {
    let h = harness();
    let e = &h.e;
    let p = hangar_core::analyse::Proposal {
        id: new_id(),
        element: "automation:ci".into(),
        facet: "guideline.text".into(),
        file: "automations/ci/guidelines/learned.md".into(),
        rule: "Keep it short".into(),
        rationale: "r".into(),
        expected: "e".into(),
        evidence: vec!["s1".into(), "s2".into(), "s3".into()],
        risk: hangar_core::analyse::Risk::Low,
        status: hangar_core::analyse::ProposalStatus::Pending,
        reason: None,
        created_at: Utc::now(),
        decided_at: None,
        snooze_until: None,
        accepted_at: None,
        applied_by: None,
    };
    e.store().save_proposal(p.clone()).await.expect("saved");
    assert_eq!(e.proposal_question(&p).await.expect("asks").recommended, None, "not checked yet");
    let set = |id: &str, verdict: Verdict, status: SetStatus, rule: &str| EvalSet {
        id: id.into(),
        automation_id: "ci".into(),
        status,
        actor: "me".into(),
        fingerprint: "f".into(),
        results: vec![EvalResult {
            name: "n".into(),
            file_hash: "h".into(),
            run_id: Some("r".into()),
            passed: true,
            checks: vec![],
            observed: Observed::default(),
            problem: None,
            control: None,
            verdict: Some(verdict),
            repeat: None,
        }],
        cost_usd: None,
        error: None,
        started_at: Utc::now(),
        finished_at: None,
        accepted_at: None,
        proposal: Some(p.id.clone()),
        rule: Some(rule.into()),
        candidate_model: None,
    };
    let finish = |s: EvalSet| async move {
        let (id, results) = (s.id.clone(), s.results.clone());
        assert!(e.store().start_eval_set(s).await.expect("started"));
        assert!(e.store().update_eval_set(&id, SetStatus::Done, results, None, None).await.expect("finished"));
    };
    finish(set("s-same", Verdict::Same, SetStatus::Done, "Keep it short")).await;
    let q = e.proposal_question(&p).await.expect("asks");
    assert_eq!(q.recommended, Some("accept"));
    assert_eq!(q.reason.as_deref(), Some("from 3 of your decisions, low risk, and every eval passes with it"));
    // A check of a different wording is not this rule's check.
    let mut edited = p.clone();
    edited.rule = "Keep it very short".into();
    assert_eq!(e.proposal_question(&edited).await.expect("asks").recommended, None);
    // A newer check that finds a break recommends rejecting.
    let mut newer = set("s-breaks", Verdict::Breaks, SetStatus::Done, "Keep it short");
    newer.started_at += chrono::Duration::seconds(5);
    finish(newer).await;
    let q = e.proposal_question(&p).await.expect("asks");
    assert_eq!((q.recommended, q.reason.as_deref()), (Some("reject"), Some("with it, 1 eval fail")));
    // A decided one asks nothing.
    let mut decided = p.clone();
    decided.status = hangar_core::analyse::ProposalStatus::Accepted;
    assert!(e.proposal_question(&decided).await.is_none());
}
