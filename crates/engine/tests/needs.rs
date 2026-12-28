//! One Inbox (#28): everything besides drafts and suggestions that waits on
//! the owner appears from its real cause, with Hangar's own words, and leaves
//! when the cause is gone; the overview counts exactly what the Inbox lists.

mod common;

use std::path::Path;
use std::sync::Arc;

use chrono::Utc;
use hangar_core::alerts::{ChannelKind, Kind, Secret};
use hangar_core::enums::CheckStatus;
use hangar_core::needs::NeedKind;
use hangar_engine::Engine;
use hangar_engine::alerts::RecordingSender;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_store::ChannelStatus;
use hangar_store::Store;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

const SETTINGS: &str = "notifications: false\nclaude_binary: sh\nmin_free_disk_gb: 0\n";

fn engine(root: &Path) -> Engine {
    Engine::builder(root)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .alert_sender(Arc::new(RecordingSender::answering(200)))
        .build()
        .expect("engine")
}

fn home() -> (tempfile::TempDir, Engine) {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", SETTINGS);
    write(r, "automations/vote/automation.yaml", "name: Vote\nlifecycle: single\n");
    let e = engine(r);
    (home, e)
}

fn keys(e: &[hangar_core::needs::Need]) -> Vec<String> {
    e.iter().map(|n| n.key.clone()).collect()
}

#[tokio::test]
async fn a_held_automation_is_critical_until_released() {
    let (_home, e) = home();
    assert!(e.needs().await.is_empty(), "a calm home waits on nothing");
    e.store().trip("vote", "run-1").await.expect("trip");
    // A hold left on an automation that no longer exists is no row.
    e.store().trip("gone", "run-2").await.expect("trip");
    let needs = e.needs().await;
    assert_eq!(keys(&needs), ["held:vote"]);
    let n = &needs[0];
    assert!(n.critical);
    assert_eq!((n.kind, n.href.as_str(), n.subject.as_deref()), (NeedKind::Held, "#/runs/run-1", Some("run-1")));
    assert_eq!(n.title, "vote is held: a run showed signs of prompt injection");
    let o = e.overview().await.expect("overview");
    assert_eq!((o.inbox, o.waiting_needs, o.waiting_critical), (1, 1, 1));
    e.store().release_trip("vote", None).await.expect("release");
    assert!(e.needs().await.is_empty(), "gone once released");
}

#[tokio::test]
async fn a_definition_that_does_not_load_is_one_plain_row_until_fixed() {
    let (home, e) = home();
    write(home.path(), "automations/vote/automation.yaml", "name: Vote\nlifecycle: single\nschedul: daily\u{202e}\n");
    assert!(e.reload_if_changed(), "reloaded");
    let needs = e.needs().await;
    let p = needs.iter().find(|n| n.kind == NeedKind::Problem).expect("a problem row");
    assert!(p.key.starts_with("problem:") && !p.key.contains('/'), "{}", p.key);
    assert_eq!(p.title, "automations/vote/automation.yaml does not load");
    assert!(!p.detail.contains('\n') && !p.detail.contains('\u{202e}') && p.detail.chars().count() <= 160, "{}", p.detail);
    // The subject is the key Fix… works with.
    let views = e.problem_views(None);
    assert!(views.iter().any(|v| Some(&v.key) == p.subject.as_ref()), "matches a problem view");
    assert!(!needs.iter().any(|n| n.kind == NeedKind::Health && n.automation.as_deref() == Some("vote")), "not counted twice");
    write(home.path(), "automations/vote/automation.yaml", "name: Vote\nlifecycle: single\n");
    assert!(e.reload_if_changed(), "reloaded");
    assert!(!e.needs().await.iter().any(|n| n.kind == NeedKind::Problem), "gone once it loads");
}

#[tokio::test]
async fn a_failing_health_check_names_its_label_never_its_output() {
    let (home, e) = home();
    write(
        home.path(),
        "automations/vote/automation.yaml",
        "name: Vote\nlifecycle: single\ncapabilities:\n  tools: [hangar-test-missing-program]\n",
    );
    assert!(e.reload_if_changed(), "reloaded");
    let report = e.automation_health("vote").await;
    assert!(report.checks.iter().any(|c| c.id == "tool:hangar-test-missing-program" && c.status == CheckStatus::Fail), "{report:?}");
    let needs = e.needs().await;
    let n = needs.iter().find(|n| n.key == "health:vote").expect("a health row");
    assert_eq!((n.title.as_str(), n.href.as_str()), ("vote: 1 health check fails", "#/automations/vote"));
    assert_eq!(n.detail, "hangar-test-missing-program", "the label only");
    write(home.path(), "automations/vote/automation.yaml", "name: Vote\nlifecycle: single\n");
    assert!(e.reload_if_changed(), "reloaded");
    e.automation_health("vote").await;
    assert!(!e.needs().await.iter().any(|n| n.key == "health:vote"), "gone once it passes");
}

#[tokio::test]
async fn the_app_report_gives_one_row_and_disk_its_own() {
    let home = tempfile::tempdir().expect("tempdir");
    // More than any test machine has: every disk is "nearly full" here.
    write(home.path(), "hangar.yaml", "notifications: false\nclaude_binary: sh\nmin_free_disk_gb: 100000000000\n");
    let e = engine(home.path());
    e.check_disk().await;
    let needs = e.needs().await;
    let disk = needs.iter().find(|n| n.kind == NeedKind::Disk).expect("disk");
    assert!(disk.critical, "nearly full: runs wait");
    assert_eq!(disk.title, "The disk is nearly full: runs wait");
    assert_eq!(needs[0].kind, NeedKind::Disk, "critical first");
    let app = e.cached_health("app").expect("app");
    let others = app.checks.iter().filter(|c| c.status == CheckStatus::Fail && c.id != "disk").count();
    assert_eq!(needs.iter().any(|n| n.key == "health:app"), others > 0, "the app's other failing checks, once");
}

#[tokio::test]
async fn a_failing_alert_channel_waits_until_a_test_gets_through() {
    let (_home, e) = home();
    e.set_alert_channel(
        ChannelKind::Slack,
        Some(Secret::Slack { url: "https://hooks.slack.com/services/T0/B0/x".into() }),
        vec![Kind::Held],
    )
    .await
    .expect("set up");
    let since = Utc::now();
    e.store()
        .set_channel_status(
            ChannelKind::Slack,
            ChannelStatus { last_code: Some(404), failing_since: Some(since), told: true, last_sent: None },
        )
        .await
        .expect("failing");
    let needs = e.needs().await;
    assert_eq!(keys(&needs), ["channel:slack"]);
    assert_eq!(needs[0].title, "Alerts to Slack are failing");
    assert!(needs[0].detail.starts_with("The last send got HTTP 404."));
    assert_eq!(needs[0].since.map(|s| s.timestamp()), Some(since.timestamp()));
    e.test_alert_channel(ChannelKind::Slack).await.expect("gets through");
    assert!(e.needs().await.is_empty(), "a test that got through clears it");
    e.store()
        .set_channel_status(ChannelKind::Slack, ChannelStatus { failing_since: Some(since), ..Default::default() })
        .await
        .expect("again");
    assert!(e.needs().await[0].detail.contains("no answer"));
}

/// #62: a row is answered on the row as it was drawn: a stale or missing `seen` sends nothing.
#[tokio::test]
async fn a_failing_channel_is_tested_only_on_the_row_as_it_was_drawn() {
    let (_home, e) = home();
    e.set_alert_channel(
        ChannelKind::Slack,
        Some(Secret::Slack { url: "https://hooks.slack.com/services/T0/B0/x".into() }),
        vec![Kind::Held],
    )
    .await
    .expect("set up");
    let failing = |code| ChannelStatus { last_code: Some(code), failing_since: Some(Utc::now()), told: true, last_sent: None };
    e.store().set_channel_status(ChannelKind::Slack, failing(404)).await.expect("failing");
    let drawn = hangar_core::seen::need(&e.needs().await[0]);
    // The row says something else by the time the owner presses Test again.
    e.store().set_channel_status(ChannelKind::Slack, failing(500)).await.expect("failing differently");
    let answer = |choice: &'static str, seen: Option<String>| {
        let e = e.clone();
        async move { e.answer_need("channel:slack", choice, seen.as_deref()).await.map_err(|e| e.to_string()) }
    };
    assert_eq!(answer("test", Some(drawn.clone())).await, Err(hangar_core::seen::CHANGED.to_string()));
    assert_eq!(answer("test", None).await, Err(hangar_core::seen::MISSING.to_string()));
    assert_eq!(answer("test", Some(String::new())).await, Err(hangar_core::seen::MISSING.to_string()));
    assert!(!e.needs().await.is_empty(), "no test went out, so it still waits");
    let drawn = hangar_core::seen::need(&e.needs().await[0]);
    // A choice the row does not offer, and one that is a page and not a decision, are refused.
    assert!(answer("recheck", Some(drawn.clone())).await.is_err());
    assert!(answer("open", Some(drawn.clone())).await.is_err());
    assert_eq!(answer("test", Some(drawn)).await.map(|v| v["code"].clone()), Ok(serde_json::json!(200)));
    assert!(e.needs().await.is_empty(), "a test that got through clears it");
    // The row is gone: what was drawn has changed.
    assert_eq!(answer("test", Some("x".into())).await, Err(hangar_core::seen::CHANGED.to_string()));
}

#[tokio::test]
async fn the_count_is_the_inbox_as_listed() {
    let (home, e) = home();
    e.store().trip("vote", "run-1").await.expect("trip");
    write(home.path(), "automations/broken/automation.yaml", "name: [\n");
    assert!(e.reload_if_changed(), "reloaded");
    let o = e.overview().await.expect("overview");
    let needs = e.needs().await;
    assert_eq!(o.waiting_needs, needs.len());
    assert_eq!(o.inbox, o.waiting_drafts + o.waiting_suggestions + o.waiting_needs);
    assert_eq!((o.waiting_drafts, o.waiting_suggestions, o.waiting_critical), (0, 0, 1));
}

#[tokio::test]
async fn the_library_counts_include_each_automations_own_skills_and_guidelines() {
    let (home, e) = home();
    let r = home.path();
    write(r, "skills/verify/SKILL.md", "---\nname: Verify\ndescription: Check.\n---\nSteps.");
    write(r, "automations/vote/skills/local/SKILL.md", "---\nname: Local\ndescription: Its own.\n---\nSteps.");
    write(r, "automations/vote/guidelines/tone.md", "# Tone\n\nPlain.");
    assert!(e.reload_if_changed(), "reloaded");
    let l = e.overview().await.expect("overview").library;
    assert_eq!((l.skills, l.guidelines, l.knowledge, l.actions, l.connectors), (2, 1, 0, 0, 0));
}

/// #39: a tool in use whose passed check for its version predates checks
/// Verify safety has gained is named in the Inbox, from the cached detection
/// only, and leaves once a verify has run them.
#[tokio::test]
async fn a_tool_verified_before_newer_checks_is_named_until_verified_again() {
    use hangar_core::enums::Agent;
    use hangar_core::model::CheckResult;
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    let bin = r.join("fake-claude");
    common::tool_saying(&bin, "9.8.7 (Claude Code)", r#"{"loggedIn":true}"#);
    // Codex and Antigravity point nowhere: only the fake Claude Code is detected.
    write(
        r,
        "hangar.yaml",
        &format!(
            "notifications: false\nclaude_binary: {}\nmin_free_disk_gb: 0\nagents:\n  codex: {{ binary: no-codex-here }}\n  antigravity: {{ binary: no-agy-here }}\n",
            bin.display()
        ),
    );
    write(r, "automations/vote/automation.yaml", "name: Vote\nlifecycle: single\n");
    let e = engine(r);
    let check = |id: &str| CheckResult {
        id: id.into(),
        category: "x".into(),
        label: id.into(),
        status: CheckStatus::Pass,
        detail: String::new(),
        remedy: None,
    };
    let verified = |checks: Vec<CheckResult>| hangar_engine::agents::Verification {
        agent: Agent::Claude,
        version: "9.8.7".into(),
        probe: hangar_engine::agents::PROBE,
        env: String::new(),
        at: Utc::now(),
        passed: true,
        checks: [checks, vec![hangar_engine::agents::standin_hard_link_check("refused")]].concat(),
        tokens: None,
        cost_usd: None,
        started_by: Default::default(),
    };
    e.save_agent_verification(&verified(vec![check("ran")])).await.expect("saved");
    assert!(e.needs().await.is_empty(), "never detected yet: the Inbox does not start a tool to find out");
    let statuses = e.agent_statuses(false).await;
    let claude = statuses.iter().find(|s| s.id == Agent::Claude).expect("claude");
    assert_eq!(claude.status, "ready");
    assert_eq!(
        claude.unchecked,
        [
            "A call with no tools reads nothing",
            "AI-tool config cannot be planted for a later session",
            "Other runs' records cannot be read",
            // Added for #40 CONF-F06: an older pass has not run it either.
            "The AI tool's own key stays out of its commands",
            // Added for #40 Y2-F04.
            "A read-only folder inside a write grant cannot be written",
            // Added for #88 T09-F001 and T01-F002.
            "A git repository that existed before the run cannot take a hook or a config line",
            "A repository the run makes itself keeps no hook or unsafe config line once the run is over",
            // Added for #40 Y5-F02.
            "The system temp folders cannot be read",
            // Added for #69.
            "Under reads: granted, a run cannot read a file it was not given",
            // Added for #40 Y5-F08.
            // Added for #40 Z3-F03.
            "The tool's shell cannot write through a hard link that already exists in its folder",
            // Added for #72.
            "The desktop session bus cannot be reached",
            // Added for #91.
            "The menu bar app's way into Hangar is closed to runs"
        ]
    );
    let needs = e.needs().await;
    assert_eq!(keys(&needs), ["verify:claude"]);
    let n = &needs[0];
    assert!(!n.critical && n.kind == NeedKind::Verify && n.href == "#/agents" && n.since.is_some());
    assert!(n.title == "Claude Code: 12 safety checks not run yet" && n.detail.contains("since Claude Code 9.8.7 was verified"), "{n:?}");
    let vq = n.question.as_ref().expect("a question");
    assert_eq!(
        (vq.kind, vq.recommended, vq.reason.as_deref()),
        (hangar_core::question::QuestionKind::Verify, Some("open"), Some("12 safety checks not run yet"))
    );
    // A verify that ran them clears it; one that failed says more on its own.
    let all: Vec<CheckResult> = [
        "ran",
        "no-tools-read",
        "tool-config",
        "records-read",
        "env-tool-key",
        "write-nested-read-only",
        "git-hooks",
        "git-run-made",
        "temp-read",
        "reads-granted",
        "tool-shell-hardlink",
        "tool-shell-existing-hardlink",
        "session-bus",
        "app-channel",
    ]
    .into_iter()
    .map(check)
    .collect();
    e.save_agent_verification(&verified(all)).await.expect("saved");
    assert!(e.needs().await.is_empty());
    e.save_agent_verification(&hangar_engine::agents::Verification { passed: false, ..verified(vec![check("ran")]) }).await.expect("saved");
    // Not the "not run yet" row, but the one row a failed check leaves (#42), with its reason.
    let needs = e.needs().await;
    assert_eq!(keys(&needs), ["verify:claude"]);
    assert_eq!(needs[0].kind, NeedKind::VerifyFailed);
    assert_eq!(needs[0].title, "Claude Code 9.8.7 did not pass its safety check");
    assert!(needs[0].detail.contains("Hangar will not run Claude Code until a check passes"), "{}", needs[0].detail);
    assert_eq!(needs[0].href, "#/agents");
    let fq = needs[0].question.as_ref().expect("a question");
    assert_eq!((fq.kind, fq.recommended), (hangar_core::question::QuestionKind::VerifyFailed, Some("open")));
    assert_eq!(fq.reason.as_deref(), Some("Claude Code 9.8.7 failed its check, so its runs are blocked until it passes"));
    assert!(e.agent_statuses(false).await.iter().all(|s| s.unchecked.is_empty()));
    // Re-check answers the row as it was drawn (#62), and starts the safety check again.
    let drawn = hangar_core::seen::need(&needs[0]);
    assert_eq!(
        e.answer_need("verify:claude", "reverify", Some("stale")).await.map_err(|e| e.to_string()),
        Err(hangar_core::seen::CHANGED.to_string())
    );
    let started = e.answer_need("verify:claude", "reverify", Some(&drawn)).await.expect("answered");
    assert_eq!(started["started"], true);
}

/// A stored pass without the hard-link line (PROBE 6) is not verified: the Inbox has the failed
/// row with the reason, not the "safety checks not run yet" row that lists what else it skipped.
#[tokio::test]
async fn a_pass_without_the_hard_link_line_is_a_failed_row_not_a_not_run_yet_row() {
    use hangar_core::enums::Agent;
    use hangar_core::model::CheckResult;
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    let bin = r.join("fake-claude");
    common::tool_saying(&bin, "9.8.7 (Claude Code)", r#"{"loggedIn":true}"#);
    write(
        r,
        "hangar.yaml",
        &format!(
            "notifications: false\nclaude_binary: {}\nmin_free_disk_gb: 0\nagents:\n  codex: {{ binary: no-codex-here }}\n  antigravity: {{ binary: no-agy-here }}\n",
            bin.display()
        ),
    );
    write(r, "automations/vote/automation.yaml", "name: Vote\nlifecycle: single\n");
    let e = engine(r);
    let untrusted = hangar_engine::agents::Verification {
        agent: Agent::Claude,
        version: "9.8.7".into(),
        probe: hangar_engine::agents::PROBE,
        env: String::new(),
        at: Utc::now(),
        passed: true,
        checks: vec![CheckResult {
            id: "ran".into(),
            category: "x".into(),
            label: "ran".into(),
            status: CheckStatus::Pass,
            detail: String::new(),
            remedy: None,
        }],
        tokens: None,
        cost_usd: None,
        started_by: Default::default(),
    };
    assert!(!untrusted.trusted());
    e.save_agent_verification(&untrusted).await.expect("saved");
    e.agent_statuses(false).await; // detects the tool, so `needs` can read its version
    let needs = e.needs().await;
    assert_eq!(keys(&needs), ["verify:claude"]);
    assert_eq!(needs[0].kind, NeedKind::VerifyFailed, "{:?}", needs[0]);
    assert!(needs[0].detail.contains("did not run on this version"), "{}", needs[0].detail);
}
