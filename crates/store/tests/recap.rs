//! The weekly recap's counts and its once-per-week claim (#79).

use chrono::{DateTime, Duration, TimeZone, Utc};
use hangar_core::enums::*;
use hangar_core::model::*;
use hangar_store::*;
use serde_json::json;

fn at(d: u32, h: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, d, h, 0, 0).single().expect("a time")
}

fn run(kind: RunKind, created: DateTime<Utc>) -> Run {
    Run {
        id: new_id(),
        automation_id: "vote".into(),
        case_id: None,
        trigger: TriggerKind::Manual,
        title: "t".into(),
        status: RunStatus::Succeeded,
        closure: Closure::Open,
        summary: None,
        error: None,
        inputs: json!({}),
        event: None,
        findings: vec![],
        cost_usd: None,
        agent: None,
        model: None,
        tokens: None,
        steps: vec![],
        deadline: None,
        context: Default::default(),
        created_at: created,
        started_at: None,
        finished_at: None,
        kind,
        eval: None,
        stop: None,
    }
}

fn draft(run_id: &str, policy: Policy, status: DraftStatus, shadow: bool, decided: Option<DateTime<Utc>>) -> Draft {
    Draft {
        id: new_id(),
        run_id: run_id.into(),
        automation_id: "vote".into(),
        action: "reply".into(),
        target: None,
        subject: Some("<b>hostile</b> subject".into()),
        body: "+1".into(),
        rationale: None,
        policy,
        status,
        outcome: None,
        created_at: at(1, 8),
        decided_at: decided,
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow,
        page: None,
    }
}

fn case(key: &str, closed: Option<DateTime<Utc>>) -> Case {
    Case {
        id: new_id(),
        automation_id: "discuss".into(),
        key: key.into(),
        title: "t".into(),
        url: None,
        status: if closed.is_some() { CaseStatus::Closed } else { CaseStatus::Active },
        created_at: at(1, 8),
        updated_at: at(1, 8),
        closed: closed.map(|at| CaseClosed { at, by: CaseCloser::Event, reason: "done".into(), run_id: None }),
        deadline: None,
        flag: None,
    }
}

#[tokio::test]
async fn a_weeks_counts_come_from_the_records_and_are_bounded_by_the_week() {
    let s = Store::in_memory().expect("store");
    let (from, to) = (at(14, 0), at(21, 0));
    // Runs: only real ones, by creation, the start inclusive and the end not.
    for (kind, when) in [
        (RunKind::Real, at(14, 0)),
        (RunKind::Real, at(20, 23)),
        (RunKind::Real, at(21, 0)),
        (RunKind::Real, at(13, 23)),
        (RunKind::Eval, at(15, 9)),
        (RunKind::Trial, at(15, 9)),
        (RunKind::Shadow, at(15, 9)),
    ] {
        s.save_run(run(kind, when)).await.expect("run");
    }
    let parent = run(RunKind::Real, at(1, 1));
    s.save_run(parent.clone()).await.expect("run");
    // Drafts: by the owner, on their own (an earned auto, or a countdown nobody stopped), and the ones that do not count.
    let mut own = Vec::new();
    for (policy, status, shadow, decided) in [
        (Policy::Approve, DraftStatus::Sent, false, Some(at(15, 10))),
        (Policy::Approve, DraftStatus::Drafted, false, Some(at(16, 10))),
        (Policy::Auto, DraftStatus::Sent, true, Some(at(16, 11))),
        (Policy::Auto, DraftStatus::Sent, false, Some(at(17, 10))),
        (Policy::Auto, DraftStatus::Sent, false, Some(at(18, 10))),
        (Policy::Approve, DraftStatus::Sent, false, Some(at(19, 10))),
        (Policy::Approve, DraftStatus::Sent, false, Some(at(22, 10))),
        (Policy::Approve, DraftStatus::Rejected, false, Some(at(15, 10))),
        (Policy::Approve, DraftStatus::Pending, false, None),
        (Policy::Approve, DraftStatus::Failed, false, Some(at(15, 10))),
    ] {
        let d = draft(&parent.id, policy, status, shadow, decided);
        own.push(d.id.clone());
        s.save_draft(d).await.expect("draft");
    }
    // The sixth is a delayed send nobody stopped: policy approve, but its countdown sent it.
    let t0 = at(19, 9);
    assert!(s.add_countdown(&own[5], "vote", "reply", 600, t0).await.expect("countdown"));
    assert!(s.note_countdown_delivered(&own[5], t0, "slack", None).await.expect("delivered"));
    assert!(s.start_countdown(&own[5], "seen", t0, t0 + Duration::minutes(10)).await.expect("start"));
    assert!(s.claim_countdown_fire(&own[5], t0 + Duration::minutes(10)).await.expect("fire"));
    assert!(s.end_countdown_firing(&own[5], "sent", None, t0 + Duration::minutes(10)).await.expect("sent"));
    // Cases closed in the week.
    for (key, closed) in [("a", Some(at(15, 12))), ("b", Some(at(21, 0))), ("c", Some(at(13, 12))), ("d", None)] {
        s.save_case(case(key, closed)).await.expect("case");
    }
    // Spend: reported costs in the week, rounded to cents; a call with no cost or one a cap skipped adds nothing.
    for (id, when, status, cost) in [
        ("s1", at(15, 1), "done", Some(1.234)),
        ("s2", at(16, 1), "done", Some(2.0)),
        ("s3", at(17, 1), "unknown", None),
        ("s4", at(18, 1), "skipped", Some(50.0)),
        ("s5", at(22, 1), "done", Some(9.0)),
    ] {
        let row = SpendRow {
            id: id.into(),
            at: when,
            period: "2026-12".into(),
            kind: "run".into(),
            automation_id: None,
            run_id: None,
            tool: None,
            status: status.into(),
            reserved: 0.0,
            cost_usd: cost,
            tokens: None,
        };
        s.reserve(row, vec![], false).await.expect("spend");
    }
    let c = s.week_counts(from, to).await.expect("counts");
    assert_eq!(
        c,
        WeekCounts { runs: 2, sent_by_you: 3, sent_on_own: 3, closed: 1, spend_usd: Some(3.23) },
        "a shadow draft the owner approved is theirs; an undone-then-sent or rejected one is not counted"
    );
    // A week with nothing in it: zeros, and no spend at all rather than 0.
    let empty = s.week_counts(at(2, 0), at(3, 0)).await.expect("counts");
    assert_eq!(empty, WeekCounts::default());
}

#[tokio::test]
async fn the_first_run_is_the_oldest_real_one() {
    let s = Store::in_memory().expect("store");
    assert_eq!(s.first_run_at().await.expect("none"), None);
    s.save_run(run(RunKind::Eval, at(1, 1))).await.expect("run");
    assert_eq!(s.first_run_at().await.expect("evals do not count"), None);
    s.save_run(run(RunKind::Real, at(9, 1))).await.expect("run");
    s.save_run(run(RunKind::Real, at(5, 1))).await.expect("run");
    assert_eq!(s.first_run_at().await.expect("first"), Some(at(5, 1)));
}

#[tokio::test]
async fn a_recap_is_claimed_once_per_week_and_target_and_retried_after_a_wait() {
    let s = Store::in_memory().expect("store");
    let (week, now) = ("2026-12-21", at(21, 9));
    assert!(s.claim_recap(week, "slack", now, now, 8).await.expect("first"));
    assert!(!s.claim_recap(week, "slack", now, now, 8).await.expect("second"), "one winner");
    assert!(s.claim_recap(week, "teams", now, now, 8).await.expect("another target"));
    assert!(s.claim_recap("2026-12-28", "slack", now, now, 8).await.expect("another week"));
    assert_eq!(s.recap_state(week, "slack").await.expect("state").as_deref(), Some("sending"));
    // A failed post is tried again, but only after its wait.
    s.finish_recap(week, "slack", "retry", now, 8).await.expect("finish");
    assert!(
        !s.claim_recap(week, "slack", now + Duration::minutes(5), now + Duration::minutes(5) - Duration::minutes(15), 8)
            .await
            .expect("too soon")
    );
    assert!(s.claim_recap(week, "slack", now + Duration::minutes(20), now + Duration::minutes(5), 8).await.expect("after the wait"));
    assert!(!s.claim_recap(week, "slack", now + Duration::minutes(21), now + Duration::minutes(21), 8).await.expect("being sent"));
    // Sent is final, and only a claimed row is settled.
    s.finish_recap(week, "slack", "sent", now, 8).await.expect("finish");
    s.finish_recap(week, "slack", "retry", now, 8).await.expect("a sent one is not unsent");
    assert_eq!(s.recap_state(week, "slack").await.expect("state").as_deref(), Some("sent"));
    assert!(!s.claim_recap(week, "slack", now + Duration::days(1), now + Duration::days(1), 8).await.expect("sent"));
    // Refused for good is final too.
    s.finish_recap(week, "teams", "refused", now, 8).await.expect("finish");
    assert!(!s.claim_recap(week, "teams", now + Duration::days(1), now + Duration::days(1), 8).await.expect("refused"));
    // A start puts back what a crash cut off.
    assert_eq!(s.reset_recaps().await.expect("reset"), 1, "only the other week's, still sending");
    assert_eq!(s.recap_state("2026-12-28", "slack").await.expect("state").as_deref(), Some("retry"));
    assert_eq!(s.recap_state("2026-01-01", "slack").await.expect("none"), None);
}

#[tokio::test]
async fn a_skipped_week_is_never_sent_and_never_overwrites_a_row() {
    let s = Store::in_memory().expect("store");
    let now = at(21, 9);
    s.skip_recap("2026-12-21", "slack", now).await.expect("skip");
    assert!(!s.claim_recap("2026-12-21", "slack", now, now + Duration::days(9), 8).await.expect("skipped"));
    assert_eq!(s.recap_state("2026-12-21", "slack").await.expect("state").as_deref(), Some("skipped"));
    assert!(s.claim_recap("2026-12-28", "slack", now, now, 8).await.expect("claimed"));
    s.skip_recap("2026-12-28", "slack", now).await.expect("skip over a claim");
    assert_eq!(s.recap_state("2026-12-28", "slack").await.expect("state").as_deref(), Some("sending"));
}

#[tokio::test]
async fn what_quiet_hours_held_is_owed_until_it_is_sent_and_a_week_is_tried_a_few_times_only() {
    let s = Store::in_memory().expect("store");
    let now = at(21, 9);
    // Held: a row says it is owed, once, and never over a row that is there; it is claimed whenever it is let go.
    s.hold_recap("2026-12-21", "slack", now).await.expect("held");
    s.hold_recap("2026-12-21", "slack", now + Duration::days(1)).await.expect("held again");
    assert_eq!(s.recap_state("2026-12-21", "slack").await.expect("state").as_deref(), Some("held"));
    assert!(s.claim_recap("2026-12-21", "slack", now + Duration::days(3), now, 8).await.expect("owed"), "days later too");
    assert!(!s.claim_recap("2026-12-21", "slack", now + Duration::days(3), now, 8).await.expect("one winner"));
    s.finish_recap("2026-12-21", "slack", "sent", now, 8).await.expect("sent");
    s.hold_recap("2026-12-21", "slack", now).await.expect("never over a sent one");
    assert_eq!(s.recap_state("2026-12-21", "slack").await.expect("state").as_deref(), Some("sent"));
    // Tried at most three times here: the third failure is the last, and the week is failed, never claimed again.
    let week = "2026-12-28";
    for i in 0..3 {
        let t = now + Duration::hours(i * 2);
        assert!(s.claim_recap(week, "teams", t, t - Duration::minutes(15), 3).await.expect("claim"), "try {i}");
        s.finish_recap(week, "teams", "retry", t, 3).await.expect("finish");
    }
    assert_eq!(s.recap_state(week, "teams").await.expect("state").as_deref(), Some("failed"));
    assert!(!s.claim_recap(week, "teams", now + Duration::days(1), now + Duration::days(1), 3).await.expect("failed is final"));
}
