//! Routines become schedules (#77): an automation the owner starts by hand at
//! about the same time on most days is offered its schedule, from the owner's
//! own starts only, written only by their click and put back exactly by Undo.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Datelike as _, Local, NaiveDate, TimeZone as _, Utc, Weekday};
use hangar_core::enums::{Agent, Closure, RunStatus, TriggerKind};
use hangar_core::model::{AuditEntry, Run, RunKind, new_id};
use hangar_core::tune::SuggestionStatus;
use hangar_engine::clock::Clock;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::Store;
use serde_json::{Map, json};

const BRIEF: &str = "name: Morning brief\ndescription: Read the overnight news\ntrigger: { type: manual }  # by hand\ntags: [news]\n";

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct H {
    home: tempfile::TempDir,
    e: Engine,
    notes: RecordingNotifier,
    clock: Clock,
}

/// Thursday 24 December at 10:00 in the machine's own time zone, whatever that is.
fn today_at_ten() -> DateTime<Utc> {
    Local.with_ymd_and_hms(2026, 12, 24, 10, 0, 0).single().expect("a local time").with_timezone(&Utc)
}

fn harness_with(automations: &[(&str, &str)], settings: &str) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", &format!("notifications: false\nclaude_binary: sh\n{settings}"));
    for (id, text) in automations {
        write(r, &format!("automations/{id}/automation.yaml"), text);
    }
    let notes = RecordingNotifier::default();
    let clock = Clock::manual_at(today_at_ten());
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(notes.clone()))
        .clock(clock.clone())
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, notes, clock }
}

fn harness(def: &str) -> H {
    harness_with(&[("brief", def)], "")
}

fn file(h: &H, id: &str) -> String {
    std::fs::read_to_string(h.home.path().join(format!("automations/{id}/automation.yaml"))).expect("read")
}

/// The local date `days_ago` before the harness's Thursday.
/// The local date `days_ago` before the harness's Thursday, `shift` days after it.
fn date_from(shift: i64, days_ago: i64) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 24).expect("date") + chrono::Duration::days(shift - days_ago)
}

fn at(days_ago: i64, h: u32, m: u32) -> DateTime<Utc> {
    at_from(0, days_ago, h, m)
}

fn at_from(shift: i64, days_ago: i64, h: u32, m: u32) -> DateTime<Utc> {
    Local
        .from_local_datetime(&date_from(shift, days_ago).and_hms_opt(h, m, 0).expect("time"))
        .earliest()
        .expect("a local time")
        .with_timezone(&Utc)
}

/// The last `n` weekdays (days ago), newest first.
fn weekdays(n: usize) -> Vec<i64> {
    weekdays_from(0, n)
}

fn weekdays_from(shift: i64, n: usize) -> Vec<i64> {
    (1..=20).filter(|d| !matches!(date_from(shift, *d).weekday(), Weekday::Sat | Weekday::Sun)).take(n).collect()
}

/// A finished manual run of `automation` created at `when`, with the owner's audit entry (or not).
fn manual(automation: &str, when: DateTime<Utc>) -> Run {
    Run {
        id: new_id(),
        automation_id: automation.into(),
        case_id: None,
        trigger: TriggerKind::Manual,
        title: "Morning brief".into(),
        status: RunStatus::Succeeded,
        closure: Closure::Closed,
        summary: None,
        error: None,
        inputs: json!({}),
        event: None,
        findings: vec![],
        cost_usd: Some(0.20),
        agent: Some(Agent::Claude),
        model: None,
        tokens: None,
        steps: vec![],
        deadline: None,
        context: Default::default(),
        created_at: when,
        started_at: Some(when),
        finished_at: Some(when + chrono::Duration::minutes(2)),
        kind: RunKind::Real,
        eval: None,
        stop: None,
    }
}

/// The audit entry a start leaves: who, and where it came from.
async fn audit_start(e: &Engine, r: &Run, actor: &str, via: Option<&str>) {
    e.store().audit(AuditEntry::new(actor, "run.queued", format!("run:{}", r.id), json!({ "via": via }))).await.expect("audit");
}

async fn save(e: &Engine, r: &Run, owner: bool) {
    e.store().save_run(r.clone()).await.expect("save");
    let actor = if owner { "me" } else { "hangar" };
    audit_start(e, r, actor, Some("ui")).await;
}

/// The owner's routine: `n` weekdays at 09:07, ten by default.
async fn routine(e: &Engine, automation: &str, n: usize, tweak: impl Fn(&mut Run)) -> Vec<Run> {
    let mut out = vec![];
    for d in weekdays(n) {
        let mut r = manual(automation, at(d, 9, 7));
        tweak(&mut r);
        save(e, &r, true).await;
        out.push(r);
    }
    out
}

fn no_change(_: &mut Run) {}

async fn pending(e: &Engine) -> Vec<hangar_engine::tune::SuggestionView> {
    e.suggestions(Some("brief"), &[SuggestionStatus::Pending]).await.expect("list")
}

#[tokio::test]
async fn a_routine_is_offered_with_its_cost_and_changed_only_by_click_and_undone_exactly() {
    let h = harness(BRIEF);
    let e = &h.e;
    routine(e, "brief", 10, no_change).await;
    assert_eq!(e.check_suggestions().await, 1);
    assert_eq!(e.check_suggestions().await, 0, "one open suggestion per automation and facet");
    assert_eq!(file(&h, "brief"), BRIEF, "nothing is written without the owner");
    assert_eq!(
        h.notes.sent.lock().expect("notes").iter().filter(|(t, _)| t == "Run Morning brief on a schedule?").count(),
        1,
        "the owner is told once"
    );

    let v = &pending(e).await[0];
    assert_eq!(v.suggestion.facet, "trigger.routine");
    assert_eq!(v.suggestion.from, "trigger: { type: manual }  # by hand");
    assert_eq!(v.suggestion.to, "trigger: { type: schedule, cron: \"0 9 * * 1-5\", catch_up: skip }");
    assert_eq!((v.from_words.as_str(), v.to_words.as_str()), ("started by hand", "weekdays at 09:00"));
    assert_eq!((v.suggestion.runs, v.suggestion.days), (10, 10));
    // 20 cents a run, five days a week at 4.35 weeks a month.
    assert_eq!(v.suggestion.cost_usd, Some(4.35));
    let facts = v.routine.as_ref().expect("facts");
    assert_eq!((facts.per_month, facts.cost_usd, facts.cap_usd, facts.after.is_none()), (21.75, Some(4.35), None, true));
    assert_eq!(facts.cap_in, None, "no cap applies at all");
    assert!(facts.next_run.is_some_and(|t| t > today_at_ten()), "the next time it would run");
    let q = v.question.as_ref().expect("question");
    assert!(q.choices.iter().any(|c| c.id == "change" && c.widens), "{q:?}");
    assert_eq!(q.recommended, Some("change"));

    // The preview is the exact line, and what it widens, and writes nothing.
    let dry = e.apply_suggestion(&v.suggestion.id, None, true).await.expect("dry run");
    assert_eq!(dry.diff, "- trigger: { type: manual }  # by hand\n+ trigger: { type: schedule, cron: \"0 9 * * 1-5\", catch_up: skip }");
    assert_eq!(dry.widening.len(), 1, "{:?}", dry.widening);
    assert!(dry.widening[0].starts_with("change trigger:"), "{:?}", dry.widening);
    assert_eq!(file(&h, "brief"), BRIEF);
    // Not without the hash of the file the owner saw.
    assert!(matches!(e.apply_suggestion(&v.suggestion.id, Some("stale"), false).await, Err(EngineError::Conflict(_))));
    assert_eq!(e.store().get_suggestion(&v.suggestion.id).await.expect("suggestion").status, SuggestionStatus::Pending);
    assert_eq!(file(&h, "brief"), BRIEF);

    let done = e.apply_suggestion(&v.suggestion.id, Some(&dry.hash), false).await.expect("applied");
    assert_eq!(done.suggestion.status, SuggestionStatus::Applied);
    assert_eq!(
        file(&h, "brief"),
        "name: Morning brief\ndescription: Read the overnight news\ntrigger: { type: schedule, cron: \"0 9 * * 1-5\", catch_up: skip }\ntags: [news]\n"
    );
    assert_eq!(e.registry().automations["brief"].spec.trigger.kind(), "schedule", "the registry was reloaded");
    let applied = e.suggestion(&v.suggestion.id).await.expect("applied view");
    let next = applied.routine.expect("an applied one says when it runs next");
    assert!(next.next_run.is_some() && next.after.is_none() && next.cap_usd.is_none(), "only the time, no look into other runs");
    let audit = e
        .store()
        .list_audit(hangar_store::AuditFilter { action_prefix: Some("definition.tuned".into()), ..Default::default() })
        .await
        .expect("audit");
    assert_eq!(audit.len(), 1);
    assert_eq!((audit[0].actor.as_str(), audit[0].detail["facet"].as_str()), ("me", Some("trigger.routine")));
    assert_eq!(audit[0].detail["to"], v.suggestion.to);

    // Undo puts the file back byte for byte, comment included.
    let undone = e.undo_suggestion(&v.suggestion.id).await.expect("undone");
    assert_eq!(undone.status, SuggestionStatus::Undone);
    assert_eq!(file(&h, "brief"), BRIEF);
    assert_eq!(e.registry().automations["brief"].spec.trigger.kind(), "manual");
    // Undone: this schedule is never offered again.
    assert_eq!(e.check_suggestions().await, 0);
}

#[tokio::test]
async fn undo_is_exact_when_the_file_had_no_trigger_line_at_all() {
    let plain = "name: Morning brief\ndescription: d\ntags: [news]\n";
    let h = harness(plain);
    routine(&h.e, "brief", 10, no_change).await;
    assert_eq!(h.e.check_suggestions().await, 1);
    let v = &pending(&h.e).await[0];
    assert_eq!(v.suggestion.from, "", "a file with no trigger is started by hand");
    assert_eq!(v.from_words, "started by hand");
    let dry = h.e.apply_suggestion(&v.suggestion.id, None, true).await.expect("dry run");
    h.e.apply_suggestion(&v.suggestion.id, Some(&dry.hash), false).await.expect("applied");
    assert!(file(&h, "brief").contains("trigger: { type: schedule, cron: \"0 9 * * 1-5\", catch_up: skip }"));
    h.e.undo_suggestion(&v.suggestion.id).await.expect("undone");
    assert_eq!(file(&h, "brief"), plain);
}

#[tokio::test]
async fn a_block_trigger_with_a_comment_goes_back_as_written() {
    let block = "name: Morning brief\ntrigger:\n  # started by me\n  type: manual\ntags: [news]\n";
    let h = harness(block);
    routine(&h.e, "brief", 10, no_change).await;
    assert_eq!(h.e.check_suggestions().await, 1);
    let v = &pending(&h.e).await[0];
    let dry = h.e.apply_suggestion(&v.suggestion.id, None, true).await.expect("dry run");
    assert_eq!(
        dry.diff,
        "- trigger:\n-   # started by me\n-   type: manual\n+ trigger: { type: schedule, cron: \"0 9 * * 1-5\", catch_up: skip }"
    );
    h.e.apply_suggestion(&v.suggestion.id, Some(&dry.hash), false).await.expect("applied");
    h.e.undo_suggestion(&v.suggestion.id).await.expect("undone");
    assert_eq!(file(&h, "brief"), block);
}

#[tokio::test]
async fn undo_refuses_when_the_owner_changed_the_line_since() {
    let h = harness(BRIEF);
    routine(&h.e, "brief", 10, no_change).await;
    h.e.check_suggestions().await;
    let v = &pending(&h.e).await[0];
    let dry = h.e.apply_suggestion(&v.suggestion.id, None, true).await.expect("dry run");
    h.e.apply_suggestion(&v.suggestion.id, Some(&dry.hash), false).await.expect("applied");
    let mine = file(&h, "brief").replace("0 9 * * 1-5", "30 9 * * 1-5");
    write(h.home.path(), "automations/brief/automation.yaml", &mine);
    let err = h.e.undo_suggestion(&v.suggestion.id).await.expect_err("the owner's own edit stays");
    assert!(matches!(err, EngineError::Conflict(_)), "{err}");
    assert_eq!(file(&h, "brief"), mine);
}

#[tokio::test]
async fn only_the_owners_own_manual_starts_count() {
    // Each variant is a start the owner did not make by hand, repeated on ten weekdays: none is a routine.
    type Tweak = fn(&mut Run);
    let variants: Vec<(&str, Tweak)> = vec![
        ("a re-run", |r| r.context.rerun_of = Some("x".into())),
        ("a run with a note", |r| r.context.note = Some("again".into())),
        ("a re-run of some steps", |r| r.context.focus = vec!["Read".into()]),
        ("a retry", |r| r.trigger = TriggerKind::Retry),
        ("an automatic retry (#73)", |r| {
            r.context.auto_retry =
                Some(hangar_core::model::AutoRetry { root: "x".into(), attempt: 1, of: 2, cause: None, not_retried: None })
        }),
        ("a scheduled run", |r| r.trigger = TriggerKind::Schedule),
        ("an event run", |r| r.trigger = TriggerKind::Event),
        ("a follow-up run", |r| r.trigger = TriggerKind::FollowUp),
        ("an eval run", |r| r.kind = RunKind::Eval),
        ("a twin of a trial", |r| r.kind = RunKind::Trial),
        ("a try of a draft", |r| r.kind = RunKind::Shadow),
        ("a run for a case", |r| r.case_id = Some("case-1".into())),
        ("a run with an event", |r| r.event = Some(json!({ "id": "e1" }))),
        ("a run checking a rule", |r| r.context.candidate_rule = Some("be brief".into())),
        ("a twin cut off before a run", |r| r.context.history_before = Some(Utc::now())),
        ("a run with other inputs than a schedule would have", |r| r.inputs = json!({ "topic": "x" })),
        ("a run on another tool", |r| r.agent = Some(Agent::Codex)),
        ("a run on another model", |r| r.model = Some("haiku".into())),
    ];
    for (what, tweak) in variants {
        let h = harness(BRIEF);
        let case = hangar_core::model::Case {
            id: "case-1".into(),
            automation_id: "brief".into(),
            key: "k".into(),
            title: "Thread".into(),
            url: None,
            status: hangar_core::enums::CaseStatus::Active,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            closed: None,
            deadline: None,
            flag: None,
        };
        h.e.store().save_case(case).await.expect("case");
        let mut starts = vec![];
        for d in weekdays(10) {
            let mut r = manual("brief", at(d, 9, 7));
            tweak(&mut r);
            starts.push(r);
        }
        for r in &starts {
            save(&h.e, r, true).await;
        }
        assert_eq!(h.e.check_suggestions().await, 0, "{what} must never count");
    }
    // The same ten starts as plain ones are a routine: the variants above are the only difference.
    let h = harness(BRIEF);
    routine(&h.e, "brief", 10, no_change).await;
    assert_eq!(h.e.check_suggestions().await, 1);
}

#[tokio::test]
async fn starts_nobody_audited_as_the_owners_never_count() {
    // The run table alone is not evidence: Hangar's own manual-trigger starts (a change's try, setup, an eval)
    // carry another actor, and a run whose audit entry is missing is not the owner's.
    let h = harness(BRIEF);
    for d in weekdays(10) {
        save(&h.e, &manual("brief", at(d, 9, 7)), false).await;
    }
    assert_eq!(h.e.check_suggestions().await, 0, "another actor");
    let h = harness(BRIEF);
    for d in weekdays(10) {
        h.e.store().save_run(manual("brief", at(d, 9, 7))).await.expect("save");
    }
    assert_eq!(h.e.check_suggestions().await, 0, "no audit entry at all");
}

#[tokio::test]
async fn the_start_paths_of_the_engine_are_told_apart_by_their_actor_and_where_they_came_from() {
    let h = harness(BRIEF);
    let e = &h.e;
    // The owner's start in the app (the Run button): actor `me`, via `ui`.
    let mine = e.start_run("brief", StartRun { via: Some("ui"), ..StartRun::manual(Map::new()) }).await.expect("starts");
    settle(e, &mine.id).await;
    // `hangar run` is the owner too, but a crontab line or a script calls it as well: it says `cli` and never counts.
    let cli = e.start_run("brief", StartRun { via: Some("cli"), ..StartRun::manual(Map::new()) }).await.expect("starts");
    settle(e, &cli.id).await;
    // A start that says nothing about where it came from does not count either.
    let bare = e.start_run("brief", StartRun::manual(Map::new())).await.expect("starts");
    settle(e, &bare.id).await;
    // Hangar's own starts through the same function: a change's try, a setup try and an eval carry another actor,
    // even when they claim to come from the app.
    for actor in ["change", "setup", "example", "eval", "hangar"] {
        let r =
            e.start_run("brief", StartRun { actor: actor.into(), via: Some("ui"), ..StartRun::manual(Map::new()) }).await.expect("starts");
        settle(e, &r.id).await;
    }
    // A re-run and a retry of the owner's own run are the owner's clicks, but not a start by hand.
    let rerun = e.rerun(&mine.id, vec![], Some("again".into()), None).await.expect("rerun");
    settle(e, &rerun.id).await;
    let retry = e.retry_run(&mine.id).await.expect("retry");
    settle(e, &retry.id).await;
    let found = e.store().manual_starts("brief", today_at_ten() - chrono::Duration::days(1)).await.expect("starts");
    assert_eq!(found.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), [mine.id.as_str()]);
    let queued = e
        .store()
        .list_audit(hangar_store::AuditFilter { subject: Some(format!("run:{}", cli.id)), ..Default::default() })
        .await
        .expect("audit");
    assert_eq!(
        queued.iter().find(|a| a.action == "run.queued").map(|a| (a.actor.as_str(), a.detail["via"].as_str())),
        Some(("me", Some("cli")))
    );
}

async fn settle(e: &Engine, id: &str) -> Run {
    for _ in 0..60_000 {
        let r = e.store().get_run(id).await.expect("run");
        if r.status.is_terminal() && !e.is_active(id) {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("run {id} did not finish");
}

#[tokio::test]
async fn a_scheduled_event_held_paused_or_skipped_automation_is_left_out() {
    let scheduled = "name: Morning brief\ntrigger: { type: schedule, cron: \"0 7 * * *\" }\n";
    let event = "name: Morning brief\ntrigger:\n  type: event\n  source: { type: command, command: [\"echo\", \"[]\"] }\n";
    let skipped = format!("{BRIEF}analyse: {{ skip: [trigger.routine] }}\n");
    let required = format!("{BRIEF}inputs:\n  - name: topic\n    required: true\n");
    for (what, def) in [("a schedule", scheduled), ("events", event), ("a skip", skipped.as_str()), ("a required input", required.as_str())]
    {
        let h = harness(def);
        if h.e.registry().automations.contains_key("brief") {
            routine(&h.e, "brief", 10, |r| {
                if what == "a required input" {
                    r.inputs = json!({ "topic": "x" });
                }
            })
            .await;
            assert_eq!(h.e.check_suggestions().await, 0, "{what}");
        }
    }
    let held = harness(BRIEF);
    routine(&held.e, "brief", 10, no_change).await;
    held.e.store().trip("brief", "some-run").await.expect("trip");
    assert_eq!(held.e.check_suggestions().await, 0, "a held automation");
    let paused = harness(BRIEF);
    routine(&paused.e, "brief", 10, no_change).await;
    paused.e.store().set_paused("brief", true).await.expect("pause");
    assert_eq!(paused.e.check_suggestions().await, 0, "a paused automation");
}

#[tokio::test]
async fn an_input_with_a_default_is_started_the_same_by_a_schedule() {
    let with_default = format!("{BRIEF}inputs:\n  - name: topic\n    default: news\n");
    let h = harness(&with_default);
    routine(&h.e, "brief", 10, |r| r.inputs = json!({ "topic": "news" })).await;
    assert_eq!(h.e.check_suggestions().await, 1, "what a schedule would give is what the owner gave");
}

#[tokio::test]
async fn the_models_name_the_owner_started_with_is_the_one_a_schedule_would_use() {
    let h = harness_with(&[("brief", "name: Morning brief\nexecutor: { type: claude, model: sonnet }\n")], "");
    routine(&h.e, "brief", 10, |r| r.model = Some("sonnet".into())).await;
    assert_eq!(h.e.check_suggestions().await, 1);
}

#[tokio::test]
async fn too_few_days_or_a_scattered_time_is_no_routine() {
    let h = harness(BRIEF);
    routine(&h.e, "brief", 4, no_change).await;
    assert_eq!(h.e.check_suggestions().await, 0, "four days");
    let scattered = harness(BRIEF);
    for (i, d) in weekdays(10).into_iter().enumerate() {
        let hour = if i % 2 == 0 { 8 } else { 15 };
        save(&scattered.e, &manual("brief", at(d, hour, 0)), true).await;
    }
    assert_eq!(scattered.e.check_suggestions().await, 0, "five at 08:00 and five at 15:00");
}

#[tokio::test]
async fn weekend_starts_make_it_daily_and_the_owners_time_zone_is_the_machines() {
    let h = harness(BRIEF);
    for d in 1..=14 {
        save(&h.e, &manual("brief", at(d, 6, 40)), true).await;
    }
    assert_eq!(h.e.check_suggestions().await, 1);
    let v = &pending(&h.e).await[0];
    assert_eq!(v.suggestion.to, "trigger: { type: schedule, cron: \"30 6 * * *\", catch_up: skip }");
    assert_eq!(v.to_words, "every day at 06:30");
    // 30.45 runs a month at 20 cents.
    assert_eq!(v.suggestion.cost_usd, Some(6.09));
}

#[tokio::test]
async fn a_run_that_nearly_always_comes_just_before_is_pointed_out_and_nothing_else() {
    let prep = "name: Prep\ntrigger: { type: manual }\n";
    let h = harness_with(&[("brief", BRIEF), ("prep", prep)], "");
    let runs = routine(&h.e, "brief", 10, no_change).await;
    // `prep` finished three minutes before each of nine starts.
    for r in runs.iter().take(9) {
        let mut p = manual("prep", r.created_at - chrono::Duration::minutes(5));
        p.finished_at = Some(r.created_at - chrono::Duration::minutes(3));
        h.e.store().save_run(p).await.expect("save");
    }
    h.e.check_suggestions().await;
    let v = &pending(&h.e).await[0];
    let after = v.routine.as_ref().and_then(|f| f.after.as_ref()).expect("pointed out");
    assert_eq!((after.automation_id.as_str(), after.name.as_str(), after.starts, after.of), ("prep", "Prep", 9, 10));
    // Information only: the schedule is on the clock, with no trigger on another automation.
    assert!(v.suggestion.to.contains("type: schedule"), "{}", v.suggestion.to);
    // Prep's own starts are not the owner's routine for brief; and prep is not offered one for brief's starts.
    assert!(h.e.suggestions(Some("prep"), &[]).await.expect("list").is_empty());
}

#[tokio::test]
async fn the_card_says_what_the_cap_is() {
    let capped = format!("{BRIEF}budget: {{ monthly_usd: 3 }}\n");
    let h = harness(&capped);
    routine(&h.e, "brief", 10, no_change).await;
    h.e.check_suggestions().await;
    let facts = pending(&h.e).await[0].routine.clone().expect("facts");
    assert_eq!((facts.cost_usd, facts.cap_usd, facts.cap_in.as_deref()), (Some(4.35), Some(3.0), Some("automation.yaml")));
}

#[tokio::test]
async fn no_cost_is_claimed_when_no_run_reported_one() {
    let h = harness(BRIEF);
    routine(&h.e, "brief", 10, |r| r.cost_usd = None).await;
    h.e.check_suggestions().await;
    let v = &pending(&h.e).await[0];
    assert_eq!((v.suggestion.cost_usd, v.routine.as_ref().and_then(|f| f.cost_usd)), (None, None));
}

#[tokio::test]
async fn keeping_it_as_is_is_remembered_and_a_pending_one_goes_stale_when_it_no_longer_holds() {
    let h = harness(BRIEF);
    routine(&h.e, "brief", 10, no_change).await;
    h.e.check_suggestions().await;
    let id = pending(&h.e).await[0].suggestion.id.clone();
    h.e.dismiss_suggestion(&id).await.expect("kept");
    assert_eq!(h.e.check_suggestions().await, 0, "kept as is: this schedule is not offered again");

    // Held after the offer: it goes stale and writes nothing.
    let h = harness(BRIEF);
    routine(&h.e, "brief", 10, no_change).await;
    h.e.check_suggestions().await;
    let id = pending(&h.e).await[0].suggestion.id.clone();
    h.e.store().trip("brief", "some-run").await.expect("trip");
    assert!(pending(&h.e).await.is_empty());
    let s = h.e.store().get_suggestion(&id).await.expect("suggestion");
    assert_eq!(s.status, SuggestionStatus::Stale);
    assert!(s.reason.as_deref().is_some_and(|r| r.contains("held")), "{:?}", s.reason);
    assert_eq!(file(&h, "brief"), BRIEF);

    // The owner scheduled it by hand meanwhile, or paused it.
    for (def, why) in [("name: Morning brief\ntrigger: { type: schedule, cron: \"0 9 * * *\" }\n", "schedule")] {
        let h = harness(BRIEF);
        routine(&h.e, "brief", 10, no_change).await;
        h.e.check_suggestions().await;
        let id = pending(&h.e).await[0].suggestion.id.clone();
        write(h.home.path(), "automations/brief/automation.yaml", def);
        h.e.reload();
        assert!(pending(&h.e).await.is_empty(), "{why}");
        let s = h.e.store().get_suggestion(&id).await.expect("suggestion");
        assert!(s.reason.as_deref().is_some_and(|r| r.contains(why)), "{:?}", s.reason);
    }
    let h = harness(BRIEF);
    routine(&h.e, "brief", 10, no_change).await;
    h.e.check_suggestions().await;
    h.e.store().set_paused("brief", true).await.expect("pause");
    assert!(pending(&h.e).await.is_empty());
}

#[tokio::test]
async fn skipping_the_facet_turns_a_pending_offer_stale() {
    let h = harness(BRIEF);
    routine(&h.e, "brief", 10, no_change).await;
    h.e.check_suggestions().await;
    let id = pending(&h.e).await[0].suggestion.id.clone();
    write(h.home.path(), "automations/brief/automation.yaml", &format!("{BRIEF}analyse: {{ skip: [trigger.routine] }}\n"));
    h.e.reload();
    assert!(pending(&h.e).await.is_empty());
    assert_eq!(h.e.store().get_suggestion(&id).await.expect("suggestion").status, SuggestionStatus::Stale);
}

#[tokio::test]
async fn a_file_that_changed_to_something_else_is_refused_not_overwritten() {
    let h = harness(BRIEF);
    routine(&h.e, "brief", 10, no_change).await;
    h.e.check_suggestions().await;
    let v = &pending(&h.e).await[0];
    let dry = h.e.apply_suggestion(&v.suggestion.id, None, true).await.expect("dry run");
    // The owner edits the trigger line after looking: the hash no longer matches.
    let edited = BRIEF.replace("# by hand", "# by hand, mostly");
    write(h.home.path(), "automations/brief/automation.yaml", &edited);
    let err = h.e.apply_suggestion(&v.suggestion.id, Some(&dry.hash), false).await.expect_err("refused");
    assert!(matches!(err, EngineError::Conflict(_)), "{err}");
    assert_eq!(file(&h, "brief"), edited);
    // The offer is still waiting (a refused write releases its claim).
    assert_eq!(h.e.store().get_suggestion(&v.suggestion.id).await.expect("suggestion").status, SuggestionStatus::Pending);
}

#[tokio::test]
async fn an_offer_in_the_middle_of_a_write_is_settled_from_the_file_at_startup() {
    let h = harness(BRIEF);
    routine(&h.e, "brief", 10, no_change).await;
    h.e.check_suggestions().await;
    let s = pending(&h.e).await[0].suggestion.clone();
    // The write landed, then Hangar stopped before the row moved on.
    h.e.store().transition_suggestion(&s.id, SuggestionStatus::Pending, SuggestionStatus::Applying, None).await.expect("claim");
    write(h.home.path(), "automations/brief/automation.yaml", &BRIEF.replace("trigger: { type: manual }  # by hand", &s.to));
    h.e.reload();
    assert_eq!(h.e.settle_applying_suggestions_older_than(Duration::ZERO).await, 1);
    assert_eq!(h.e.store().get_suggestion(&s.id).await.expect("suggestion").status, SuggestionStatus::Applied);
    // And Undo from there is exact.
    h.e.undo_suggestion(&s.id).await.expect("undone");
    assert_eq!(file(&h, "brief"), BRIEF);
}

#[tokio::test]
async fn the_rewrite_and_the_widening_check_refuse_what_they_were_not_asked_for() {
    // The check is on the engine's own function through a suggestion forged with another `to`: only a schedule
    // line Hangar writes can be applied, and only to a file on the manual trigger.
    let h = harness(BRIEF);
    routine(&h.e, "brief", 10, no_change).await;
    h.e.check_suggestions().await;
    let v = &pending(&h.e).await[0];
    assert!(h.e.store().set_suggestion_to(&v.suggestion.id, "trigger: { type: schedule, cron: \"* * * * *\" }").await.expect("forged"));
    let err = h.e.apply_suggestion(&v.suggestion.id, None, true).await.expect_err("not a line Hangar writes");
    assert!(matches!(err, EngineError::Invalid(_)), "{err}");
    assert_eq!(file(&h, "brief"), BRIEF);
}

/// The owner's starts (`ui`) on the last ten weekdays before `shift` days after the harness's Thursday, at `h:m`.
async fn routine_from(e: &Engine, shift: i64, h: u32, m: u32) {
    for d in weekdays_from(shift, 10) {
        save(e, &manual("brief", at_from(shift, d, h, m)), true).await;
    }
}

#[tokio::test]
async fn a_turned_down_offer_keeps_it_quiet_even_when_the_schedule_would_differ_until_sixty_days_have_passed() {
    let h = harness(BRIEF);
    routine(&h.e, "brief", 10, no_change).await;
    h.e.check_suggestions().await;
    let first = pending(&h.e).await[0].suggestion.clone();
    assert!(first.to.contains("\"0 9 * * 1-5\""));
    h.e.dismiss_suggestion(&first.id).await.expect("kept as is");
    // Twenty-five days on the owner starts at ten to ten instead: a different cron, the same routine.
    h.clock.advance(Duration::from_secs(25 * 86400));
    routine_from(&h.e, 25, 9, 50).await;
    assert_eq!(h.e.check_suggestions().await, 0, "a quarter of an hour later is the same offer, and it was turned down");
    // Two months on, it may be offered again, once.
    h.clock.advance(Duration::from_secs(36 * 86400));
    routine_from(&h.e, 61, 9, 50).await;
    assert_eq!(h.e.check_suggestions().await, 1);
    let second = pending(&h.e).await[0].suggestion.clone();
    assert!(second.to.contains("\"45 9 * * 1-5\""), "{}", second.to);
    assert_eq!(h.e.check_suggestions().await, 0);
    // Undone counts as turned down as well.
    let dry = h.e.apply_suggestion(&second.id, None, true).await.expect("dry run");
    h.e.apply_suggestion(&second.id, Some(&dry.hash), false).await.expect("applied");
    h.e.undo_suggestion(&second.id).await.expect("undone");
    h.clock.advance(Duration::from_secs(5 * 86400));
    routine_from(&h.e, 66, 9, 20).await;
    assert_eq!(h.e.check_suggestions().await, 0);
}

#[tokio::test]
async fn a_start_from_hangar_run_never_makes_a_routine() {
    let h = harness(BRIEF);
    for d in weekdays(10) {
        let r = manual("brief", at(d, 9, 7));
        h.e.store().save_run(r.clone()).await.expect("save");
        audit_start(&h.e, &r, "me", Some("cli")).await;
    }
    assert_eq!(h.e.check_suggestions().await, 0, "a crontab line that calls hangar run is a schedule the owner keeps already");
    let h = harness(BRIEF);
    for d in weekdays(10) {
        let r = manual("brief", at(d, 9, 7));
        h.e.store().save_run(r.clone()).await.expect("save");
        audit_start(&h.e, &r, "me", None).await;
    }
    assert_eq!(h.e.check_suggestions().await, 0, "no word about where it came from");
}

#[tokio::test]
async fn a_disabled_automation_is_left_out_and_a_pending_offer_goes_stale_when_it_is_disabled_or_cannot_be_scheduled() {
    let h = harness(&format!("{BRIEF}enabled: false\n"));
    routine(&h.e, "brief", 10, no_change).await;
    assert_eq!(h.e.check_suggestions().await, 0, "disabled");

    for (what, def) in [
        ("disabled", format!("{BRIEF}enabled: false\n")),
        ("it has an input", format!("{BRIEF}inputs:\n  - name: topic\n    required: true\n")),
    ] {
        let h = harness(BRIEF);
        routine(&h.e, "brief", 10, no_change).await;
        h.e.check_suggestions().await;
        let id = pending(&h.e).await[0].suggestion.id.clone();
        write(h.home.path(), "automations/brief/automation.yaml", &def);
        h.e.reload();
        assert!(pending(&h.e).await.is_empty(), "{what}");
        let s = h.e.store().get_suggestion(&id).await.expect("suggestion");
        assert_eq!(s.status, SuggestionStatus::Stale, "{what}");
    }
}

#[tokio::test]
async fn the_cost_averages_every_finished_run_that_reported_one_failed_ones_included() {
    let h = harness(BRIEF);
    routine(&h.e, "brief", 10, no_change).await;
    let mut failed = manual("brief", at(1, 14, 0));
    failed.trigger = TriggerKind::Event;
    failed.status = RunStatus::Failed;
    failed.cost_usd = Some(1.10);
    h.e.store().save_run(failed).await.expect("save");
    h.e.check_suggestions().await;
    // (10 × 0.20 + 1.10) / 11 a run, 21.75 runs a month.
    assert_eq!(pending(&h.e).await[0].suggestion.cost_usd, Some(6.13));
}

#[tokio::test]
async fn a_poller_is_no_predecessor_but_a_manual_automation_that_runs_a_lot_still_is() {
    let poller = "name: Poller\ntrigger: { type: schedule, cron: \"*/5 * * * *\" }\n";
    let prep = "name: Prep\ntrigger: { type: manual }\n";
    for (def, pointed) in [(poller, false), (prep, true)] {
        let h = harness_with(&[("brief", BRIEF), ("prep", def)], "");
        let runs = routine(&h.e, "brief", 10, no_change).await;
        // Five finishes in the ten minutes before every start: 50 in all, far more than twice the starts.
        for r in &runs {
            for back in [1, 3, 5, 7, 9] {
                let mut p = manual("prep", r.created_at - chrono::Duration::minutes(back + 2));
                p.finished_at = Some(r.created_at - chrono::Duration::minutes(back));
                h.e.store().save_run(p).await.expect("save");
            }
        }
        h.e.check_suggestions().await;
        let v = pending(&h.e).await.remove(0);
        assert_eq!(v.routine.expect("facts").after.is_some(), pointed, "{def}");
    }
}

#[tokio::test]
async fn only_a_pending_or_applied_offer_is_looked_into() {
    let h = harness(BRIEF);
    routine(&h.e, "brief", 10, no_change).await;
    h.e.check_suggestions().await;
    let id = pending(&h.e).await[0].suggestion.id.clone();
    h.e.dismiss_suggestion(&id).await.expect("kept");
    let v = h.e.suggestion(&id).await.expect("view");
    assert!(v.routine.is_none(), "a decided offer is not looked into again on every render");
}

#[tokio::test]
async fn a_file_in_another_shape_goes_back_exactly_or_is_refused() {
    let crlf = BRIEF.replace('\n', "\r\n");
    let anchor = "name: Morning brief\ntrigger: &t { type: manual }\ntags: [news]\n";
    for (what, def) in [("CRLF", crlf.as_str()), ("an anchor", anchor)] {
        let h = harness(def);
        routine(&h.e, "brief", 10, no_change).await;
        assert_eq!(h.e.check_suggestions().await, 1, "{what}");
        let v = &pending(&h.e).await[0];
        let dry = h.e.apply_suggestion(&v.suggestion.id, None, true).await.expect("dry run");
        h.e.apply_suggestion(&v.suggestion.id, Some(&dry.hash), false).await.expect("applied");
        let written = std::fs::read(h.home.path().join("automations/brief/automation.yaml")).expect("read");
        assert!(String::from_utf8_lossy(&written).contains("type: schedule"), "{what}");
        if what == "CRLF" {
            assert!(!String::from_utf8_lossy(&written).replace("\r\n", "").contains('\n'), "its own line endings stay");
        }
        h.e.undo_suggestion(&v.suggestion.id).await.expect("undone");
        assert_eq!(std::fs::read(h.home.path().join("automations/brief/automation.yaml")).expect("read"), def.as_bytes(), "{what}");
    }
}
