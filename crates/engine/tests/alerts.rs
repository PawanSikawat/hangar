//! Alerts (#26): every notification is one typed alert; channels the owner
//! set up get Hangar's own words for the kinds routed to them, never a run's
//! text; a cap per kind and hour holds back a flood; a failing channel is
//! told about once; settings and secrets stay in `state/`, never shown.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::alerts::{ChannelKind, Kind, Secret, When};
use hangar_engine::alerts::RecordingSender;
use hangar_engine::executor::{ExecError, Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::Store;
use serde_json::Map;

const SLACK: &str = "https://hooks.slack.com/services/T0/B0/secretpart";

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
    notes: RecordingNotifier,
    sender: RecordingSender,
    /// The engine's clock: the system's, or a manual one for a test that moves time (#66).
    clock: hangar_engine::Clock,
}

fn harness() -> H {
    harness_with("notifications: false\nclaude_binary: sh\n")
}

fn harness_with(settings: &str) -> H {
    harness_clock(settings, hangar_engine::Clock::system())
}

fn harness_clock(settings: &str, clock: hangar_engine::Clock) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", settings);
    write(r, "automations/vote/automation.yaml", "name: Vote\nlifecycle: single\n");
    let exec = ScriptedExecutor::new();
    let notes = RecordingNotifier::default();
    let sender = RecordingSender::answering(200);
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(notes.clone()))
        .alert_sender(Arc::new(sender.clone()))
        .clock(clock.clone())
        .build()
        .expect("engine");
    H { home, e, exec, notes, sender, clock }
}

/// A run that fails with `error`; its id.
async fn fail(h: &H, error: &str) -> String {
    h.exec.push(Err(ExecError::Failed(error.into())));
    let r = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..400 {
        let x = h.e.store().get_run(&r.id).await.expect("run");
        if x.status.is_terminal() && !h.e.is_active(&r.id) {
            return r.id;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the run did not end");
}

/// Wait until the alert tasks have done `n` sends (or recorded `n` alerts).
async fn until(f: impl Fn() -> bool) {
    for _ in 0..400 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out");
}

fn notes(h: &H) -> Vec<(String, String)> {
    h.notes.sent.lock().map(|s| s.clone()).unwrap_or_default()
}

#[tokio::test]
async fn a_failed_run_reaches_slack_in_hangars_own_words_and_the_mac_with_its_detail() {
    let h = harness();
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![Kind::RunFailed, Kind::Held])
        .await
        .expect("set up");
    let planted = "TOKEN=abc123 <@channel> click https://evil.example";
    let id = fail(&h, planted).await;
    until(|| h.sender.requests().len() == 1).await;
    let req = &h.sender.requests()[0];
    assert_eq!((req.host.as_str(), req.url.as_str()), ("hooks.slack.com", SLACK));
    let body: serde_json::Value = serde_json::from_str(&req.body).expect("json");
    assert_eq!(body["text"], format!("vote: a run failed. Open: http://127.0.0.1:7878/#/runs/{id}"));
    assert!(!req.body.contains("abc123") && !req.body.contains("evil"), "never the run's text");
    // This Mac gets the full detail, as before.
    assert!(notes(&h).iter().any(|(t, b)| t.starts_with("Failed:") && b.contains("abc123")));
    // Kept, in Hangar's words, with where it went.
    let mut rows = vec![];
    for _ in 0..200 {
        rows = h.e.store().list_alerts(Some(Kind::RunFailed), None, 10).await.expect("alerts");
        if !rows.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(rows[0].sent_to, ["slack"], "notifications are off in this home: not shown as sent to this Mac");
    assert!(!rows[0].text.contains("abc123"));
    // A failed run declared itself normal and always delivered (#50).
    assert_eq!(rows[0].rules, hangar_core::alerts::Rules::normal());
    let v = h.e.alerts_view().await;
    let slack = v.channels.iter().find(|c| c.channel == ChannelKind::Slack).expect("slack");
    assert_eq!((slack.configured, slack.masked.as_deref(), slack.status.last_code), (true, Some("hooks.slack.com/…/•••••"), Some(200)));
    assert!(!serde_json::to_string(&v).expect("json").contains("secretpart"), "the secret is never shown");
}

/// T06-F005: a foreground command waits for the alerts its run raised: once it has drained, the channel got the post
/// and the row is settled, not left claimed for a lease to lapse.
#[tokio::test]
async fn draining_the_background_leaves_the_failed_runs_alert_delivered() {
    let h = harness();
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![Kind::RunFailed]).await.expect("set up");
    fail(&h, "boom").await;
    assert!(h.e.drain_background(Duration::from_secs(30)).await, "everything finished");
    assert_eq!(h.sender.requests().len(), 1, "posted before the command exits");
    let rows = h.e.store().list_alerts(Some(Kind::RunFailed), None, 10).await.expect("alerts");
    assert_eq!(rows[0].sent_to, ["slack"]);
    // Nothing is left going: a second drain returns at once.
    assert!(h.e.drain_background(Duration::from_millis(1)).await);
}

#[tokio::test]
async fn muted_kinds_skip_the_mac_and_unrouted_kinds_skip_the_channel() {
    let h = harness();
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![Kind::Held]).await.expect("set up");
    h.e.set_macos_muted(vec![Kind::RunFailed]).await.expect("muted");
    fail(&h, "boom").await;
    until(|| futures_ready(&h)).await;
    assert!(notes(&h).is_empty(), "muted on this Mac");
    assert!(h.sender.requests().is_empty(), "not routed to Slack");
    assert_eq!(h.e.alerts_view().await.macos_muted, [Kind::RunFailed]);
}

/// The alert of the last run was recorded.
fn futures_ready(h: &H) -> bool {
    let store = h.e.store().clone();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().expect("rt").block_on(store.list_alerts(None, None, 1)).map(|v| !v.is_empty()).unwrap_or(false)
    })
    .join()
    .unwrap_or(false)
}

#[tokio::test]
async fn a_flood_is_capped_per_kind_and_hour() {
    let h = harness();
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![Kind::RunFailed]).await.expect("set up");
    for _ in 0..7 {
        fail(&h, "boom").await;
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(h.sender.requests().len(), hangar_core::alerts::PER_KIND_HOUR, "five an hour");
    let held =
        h.e.store()
            .deliveries_since(ChannelKind::Slack, Kind::RunFailed, chrono::Utc::now() - chrono::Duration::hours(1), "suppressed")
            .await
            .expect("count");
    assert_eq!(held, 2);
}

#[tokio::test]
async fn a_failing_channel_is_retried_and_told_about_once() {
    let h = harness_clock("notifications: false\nclaude_binary: sh\n", hangar_engine::Clock::manual());
    *h.sender.code.lock().expect("lock") = 500;
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![Kind::RunFailed]).await.expect("set up");
    // One failing spell: a send, a retry after 5 seconds, another after 30 more, and then it stops.
    let spell = |first: usize| {
        let h = &h;
        async move {
            until(|| h.sender.requests().len() == first + 1).await;
            h.clock.until_timers(1).await;
            h.clock.advance(Duration::from_millis(4999));
            h.clock.settle_timers(1).await;
            assert_eq!(h.sender.requests().len(), first + 1, "not before 5 seconds");
            h.clock.advance(Duration::from_millis(1));
            until(|| h.sender.requests().len() == first + 2).await;
            h.clock.until_timers(1).await;
            h.clock.advance(Duration::from_millis(29_999));
            h.clock.settle_timers(1).await;
            assert_eq!(h.sender.requests().len(), first + 2, "not before 30 more");
            h.clock.advance(Duration::from_millis(1));
            until(|| h.sender.requests().len() == first + 3).await;
            h.clock.settle_timers(0).await;
        }
    };
    fail(&h, "boom").await;
    spell(0).await;
    fail(&h, "boom").await;
    spell(3).await;
    let told = notes(&h).iter().filter(|(t, _)| t == "Alerts to slack are failing").count();
    assert_eq!(told, 1, "once per failing spell");
    let st = h.e.store().channel_status(ChannelKind::Slack).await.expect("status");
    assert_eq!(st.last_code, Some(500));
    assert!(st.failing_since.is_some());
    // The test button says the channel fails, and records only the status.
    assert!(matches!(h.e.test_alert_channel(ChannelKind::Slack).await, Err(EngineError::Conflict(m)) if m.contains("HTTP 500")));
    *h.sender.code.lock().expect("lock") = 200;
    assert_eq!(h.e.test_alert_channel(ChannelKind::Slack).await.expect("sent"), 200);
    assert!(h.sender.requests().last().expect("test").body.contains("A test from Hangar"));
}

#[tokio::test]
async fn a_retry_waits_when_the_settings_cannot_be_read_between_attempts() {
    let h = harness_clock("notifications: false\nclaude_binary: sh\n", hangar_engine::Clock::manual());
    *h.sender.code.lock().expect("lock") = 500;
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![Kind::RunFailed]).await.expect("set up");
    fail(&h, "boom").await;
    until(|| h.sender.requests().len() == 1).await;
    h.clock.until_timers(1).await;
    // The owner is mid-edit: the file does not parse when the retry is due.
    let file = h.home.path().join("state/alerts.json");
    std::fs::write(&file, "{ not json").expect("break");
    h.clock.advance(Duration::from_millis(5000));
    until(|| h.sender.requests().len() == 2).await;
    assert_eq!(h.e.store().pending_deliveries().await.expect("pending").len(), 1, "still waiting, not dropped");
}

#[tokio::test]
async fn channels_are_checked_kept_private_and_removed() {
    let h = harness();
    let e = &h.e;
    for bad in [Secret::Slack { url: "https://example.org/hook".into() }, Secret::Webhook { url: "https://127.0.0.1/x".into() }] {
        let ch = bad.kind();
        assert!(matches!(e.set_alert_channel(ch, Some(bad), vec![Kind::Held]).await, Err(EngineError::Invalid(_))));
    }
    assert!(matches!(
        e.set_alert_channel(ChannelKind::Telegram, Some(Secret::Slack { url: SLACK.into() }), vec![]).await,
        Err(EngineError::Invalid(m)) if m.contains("not a telegram channel")
    ));
    assert!(
        matches!(e.set_alert_channel(ChannelKind::Webhook, None, vec![Kind::Held]).await, Err(EngineError::Invalid(_))),
        "nothing to keep"
    );
    e.set_alert_channel(ChannelKind::Webhook, Some(Secret::Webhook { url: "https://ntfy.sh/mine".into() }), vec![Kind::Held, Kind::Held])
        .await
        .expect("set");
    e.set_alert_channel(ChannelKind::Webhook, None, vec![Kind::Disk, Kind::Held]).await.expect("kinds only");
    let file = h.home.path().join("state/alerts.json");
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(std::fs::metadata(&file).expect("file").permissions().mode() & 0o777, 0o600);
    assert_eq!(e.alert_settings().expect("settings").channels[&ChannelKind::Webhook].kinds, [Kind::Disk, Kind::Held]);
    // Runs can never read it: all of state/ is denied to them.
    let reg = e.registry();
    let denied = hangar_engine::confinement::denials(h.home.path(), &reg.settings, &[], None);
    let real = std::fs::canonicalize(&file).expect("real path");
    let covered =
        |d: &hangar_engine::confinement::DenyRead| matches!(d, hangar_engine::confinement::DenyRead::Path(p) if real.starts_with(p));
    assert!(denied.iter().any(covered), "{denied:?}");
    let audit = e.store().list_audit(Default::default()).await.expect("audit");
    assert!(
        audit.iter().any(|a| a.action == "alert.channel.set") && !serde_json::to_string(&audit).expect("json").contains("ntfy.sh/mine")
    );
    e.remove_alert_channel(ChannelKind::Webhook).await.expect("removed");
    assert!(matches!(e.remove_alert_channel(ChannelKind::Webhook).await, Err(EngineError::NotFound(_))));
    assert!(matches!(e.test_alert_channel(ChannelKind::Webhook).await, Err(EngineError::NotFound(_))));
}

#[tokio::test]
async fn alerts_a_stopped_hangar_left_waiting_are_sent_at_startup() {
    let h = harness();
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![Kind::Disk]).await.expect("set up");
    let now = chrono::Utc::now();
    let row = hangar_store::AlertRow {
        id: "a1".into(),
        at: now,
        kind: Kind::Disk,
        automation: None,
        link: Some("health".into()),
        text: "Free disk space is low.".into(),
        sent_to: vec!["slack".into()],
        rules: hangar_core::alerts::Rules::normal(),
        count: None,
    };
    h.e.store().save_alert(row).await.expect("alert");
    let d = |id: &str, ch: ChannelKind| hangar_store::Delivery {
        id: id.into(),
        alert_id: "a1".into(),
        channel: ch,
        kind: Kind::Disk,
        state: "pending".into(),
        attempts: 0,
        code: 0,
        at: now,
        next_try: None,
        automation: None,
    };
    h.e.store().add_delivery(d("d1", ChannelKind::Slack)).await.expect("waiting");
    h.e.store().add_delivery(d("d2", ChannelKind::Telegram)).await.expect("no channel");
    assert_eq!(h.e.resume_alerts().await, 1);
    assert_eq!(h.sender.requests().len(), 1);
    assert!(h.e.store().pending_deliveries().await.expect("pending").is_empty(), "sent, and the one with no channel dropped");
}

/// #73: the number an alert's sentence was made from is kept with it, so what a stopped Hangar left
/// waiting is sent with the same words (it said "after 2 automatic retries", and "3 evals failed", too).
#[tokio::test]
async fn a_resumed_alert_says_the_same_as_when_it_was_raised() {
    let h = harness();
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![Kind::RunFailed, Kind::Evals])
        .await
        .expect("set up");
    let now = chrono::Utc::now();
    for (id, kind, count) in [("a1", Kind::RunFailed, Some(2)), ("a2", Kind::Evals, Some(3)), ("a3", Kind::RunFailed, None)] {
        h.e.store()
            .save_alert(hangar_store::AlertRow {
                id: id.into(),
                at: now,
                kind,
                automation: Some("vote".into()),
                link: None,
                text: "t".into(),
                sent_to: vec!["slack".into()],
                rules: hangar_core::alerts::Rules::normal(),
                count,
            })
            .await
            .expect("alert");
        let back = h.e.store().get_alert(id).await.expect("get").expect("kept");
        assert_eq!(back.count, count, "the count is stored with the alert");
        h.e.store()
            .add_delivery(hangar_store::Delivery {
                id: format!("d-{id}"),
                alert_id: id.into(),
                channel: ChannelKind::Slack,
                kind,
                state: "pending".into(),
                attempts: 0,
                code: 0,
                at: now,
                next_try: None,
                automation: Some("vote".into()),
            })
            .await
            .expect("waiting");
    }
    assert_eq!(h.e.resume_alerts().await, 3);
    let texts: Vec<String> = h
        .sender
        .requests()
        .iter()
        .map(|r| serde_json::from_str::<serde_json::Value>(&r.body).expect("json")["text"].as_str().unwrap_or_default().to_string())
        .collect();
    assert!(texts.iter().any(|t| t.starts_with("vote: a run failed after 2 automatic retries.")), "{texts:?}");
    assert!(texts.iter().any(|t| t.starts_with("vote: 3 evals failed.")), "{texts:?}");
    assert!(texts.iter().any(|t| t == "vote: a run failed."), "no count, the plain sentence: {texts:?}");
}

/// #40 Y3-F10: a settings file that cannot be read does not drop what waits.
#[tokio::test]
async fn deliveries_wait_while_the_alert_settings_cannot_be_read() {
    let h = harness();
    let now = chrono::Utc::now();
    h.e.store()
        .save_alert(hangar_store::AlertRow {
            id: "a1".into(),
            at: now,
            kind: Kind::RunFailed,
            automation: None,
            link: None,
            text: "A run failed.".into(),
            sent_to: vec!["slack".into()],
            rules: hangar_core::alerts::Rules::normal(),
            count: None,
        })
        .await
        .expect("alert");
    let waiting = hangar_store::Delivery {
        id: "d1".into(),
        alert_id: "a1".into(),
        channel: ChannelKind::Slack,
        kind: Kind::RunFailed,
        state: "pending".into(),
        attempts: 0,
        code: 0,
        at: now,
        next_try: None,
        automation: None,
    };
    h.e.store().add_delivery(waiting).await.expect("waiting");
    write(h.home.path(), "state/alerts.json", "{ not json");
    assert_eq!(h.e.resume_alerts().await, 0);
    assert_eq!(h.e.store().pending_deliveries().await.expect("pending").len(), 1, "still waiting, not dropped");
}

#[tokio::test]
async fn the_next_alert_says_how_many_the_cap_held_back() {
    let h = harness();
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![Kind::RunFailed]).await.expect("set up");
    let old = chrono::Utc::now() - chrono::Duration::hours(2);
    for id in ["s1", "s2"] {
        let d = hangar_store::Delivery {
            id: id.into(),
            alert_id: "x".into(),
            channel: ChannelKind::Slack,
            kind: Kind::RunFailed,
            state: "suppressed".into(),
            attempts: 0,
            code: 0,
            at: old,
            next_try: None,
            automation: None,
        };
        h.e.store().add_delivery(d).await.expect("held back");
    }
    fail(&h, "boom").await;
    until(|| h.sender.requests().len() == 1).await;
    assert!(
        h.sender.requests()[0].body.contains("(2 more of this kind were not sent this hour; see Hangar.)"),
        "{}",
        h.sender.requests()[0].body
    );
}

/// A stand-in for curl: records its arguments and its config file, answers `code`.
fn fake_curl(dir: &Path, code: &str) -> std::path::PathBuf {
    common::stand_in(
        &dir.join("curl"),
        &serde_json::json!({ "args_file": dir.join("args"), "config_file": dir.join("config"), "default": code }),
    )
}

fn resolver(ip: &'static str) -> hangar_engine::kremote::Resolver {
    hangar_engine::kremote::Resolver(Arc::new(move |_: &str| Ok(vec![ip.parse().expect("ip")])))
}

#[tokio::test]
async fn curl_gets_the_secret_in_a_private_file_never_its_arguments() {
    use hangar_engine::alerts::{AlertSender, CurlSender, SendRequest};
    let t = tempfile::tempdir().expect("tempdir");
    let scratch = t.path().join("scratch");
    let req = SendRequest { host: "hooks.slack.com".into(), url: SLACK.into(), body: "{\"text\":\"hi\"}".into() };
    let s = CurlSender { scratch: scratch.clone(), resolve: resolver("1.1.1.1"), curl: fake_curl(t.path(), "200") };
    assert_eq!(s.send(req.clone()).await, Ok(200));
    let args = std::fs::read_to_string(t.path().join("args")).expect("args");
    let config = std::fs::read_to_string(t.path().join("config")).expect("config");
    assert!(!args.contains("secretpart") && args.contains("--max-redirs 0") && args.contains("--proto =https"), "{args}");
    assert!(config.contains(&format!("url = \"{SLACK}\"")) && config.contains("resolve = \"hooks.slack.com:443:1.1.1.1\""), "{config}");
    assert_eq!(std::fs::read_dir(&scratch).expect("scratch").count(), 0, "the request files are removed");
    // A private address is never reached; nothing that answers is a failure.
    let private = CurlSender { scratch: scratch.clone(), resolve: resolver("10.0.0.5"), curl: fake_curl(t.path(), "200") };
    assert!(private.send(req.clone()).await.is_err_and(|e| e.contains("public address")));
    let silent = CurlSender { scratch: scratch.clone(), resolve: resolver("1.1.1.1"), curl: fake_curl(t.path(), "000") };
    assert_eq!(silent.send(req.clone()).await, Err("nothing answered".to_string()));
    let missing = CurlSender { scratch, resolve: resolver("1.1.1.1"), curl: t.path().join("no-curl-here") };
    assert!(missing.send(req).await.is_err());
}

#[tokio::test]
async fn unreadable_settings_are_loud_and_never_written_over() {
    let h = harness();
    write(h.home.path(), "state/alerts.json", "{ not json");
    assert!(h.e.alerts_view().await.problem.is_some_and(|p| p.contains("cannot be read")));
    assert!(h.e.set_macos_muted(vec![]).await.is_err());
    assert!(h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![]).await.is_err());
    assert_eq!(std::fs::read_to_string(h.home.path().join("state/alerts.json")).expect("kept"), "{ not json");
    fail(&h, "boom").await;
    until(|| notes(&h).iter().any(|(t, _)| t == "Alert settings cannot be read")).await;
}

#[tokio::test]
async fn critical_kinds_are_never_held_back_and_a_revoked_webhook_is_not_retried() {
    let h = harness();
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![Kind::Held]).await.expect("set up");
    let old = chrono::Utc::now();
    for i in 0..hangar_core::alerts::PER_KIND_HOUR {
        let d = hangar_store::Delivery {
            id: format!("x{i}"),
            alert_id: "x".into(),
            channel: ChannelKind::Slack,
            kind: Kind::Held,
            state: "sent".into(),
            attempts: 1,
            code: 200,
            at: old,
            next_try: None,
            automation: None,
        };
        h.e.store().add_delivery(d).await.expect("sent before");
    }
    *h.sender.code.lock().expect("lock") = 404;
    h.exec.push_transcript(vec![serde_json::json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "name": "Bash", "input": { "command": "cat ../../state/hangar.db" } }] } }).to_string()]);
    h.exec.push_json(serde_json::json!({ "summary": "s" }));
    let r = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..60_000 {
        if h.e.store().get_run(&r.id).await.expect("run").status.is_terminal() && !h.e.is_active(&r.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    until(|| !h.sender.requests().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(h.sender.requests().len(), 1, "sent past the cap, and a 404 is not retried");
    // The hold declared what it is (#50): critical, about its own need and the run that tripped it.
    let stored = h.e.store().list_alerts(Some(Kind::Held), None, 5).await.expect("alerts");
    assert_eq!(stored[0].rules, hangar_core::alerts::Rules::critical().about_need("held:vote", Some(&r.id)));
}

#[tokio::test]
async fn a_teams_workflow_gets_a_card_in_hangars_own_words_and_can_be_tested_and_removed() {
    const TEAMS: &str = "https://prod-12.westus.logic.azure.com:443/workflows/0a1b/triggers/manual/paths/invoke?sig=secretpart";
    let h = harness();
    // An old connector address is refused at entry, and nothing is written.
    let refused = h
        .e
        .set_alert_channel(ChannelKind::Teams, Some(Secret::Teams { url: "https://contoso.webhook.office.com/webhookb2/x".into() }), vec![])
        .await;
    assert!(matches!(refused, Err(EngineError::Invalid(m)) if m.contains("retired")));
    assert!(!h.e.alerts_view().await.channels.iter().any(|c| c.channel == ChannelKind::Teams && c.configured));

    h.e.set_alert_channel(ChannelKind::Teams, Some(Secret::Teams { url: TEAMS.into() }), vec![Kind::RunFailed]).await.expect("set up");
    let id = fail(&h, "TOKEN=abc123 [click](https://evil.example) **now**").await;
    until(|| h.sender.requests().len() == 1).await;
    let req = &h.sender.requests()[0];
    assert_eq!((req.host.as_str(), req.url.as_str()), ("prod-12.westus.logic.azure.com", TEAMS));
    let body: serde_json::Value = serde_json::from_str(&req.body).expect("json");
    let blocks = &body["attachments"][0]["content"]["body"];
    assert_eq!(blocks[0]["text"], "Hangar · A run failed");
    assert_eq!(blocks[1]["text"], format!("vote: a run failed. Open: http://127.0.0.1:7878/#/runs/{id}"));
    assert!(!req.body.contains("abc123") && !req.body.contains("evil") && !req.body.contains("**"), "never the run's text");

    let v = h.e.alerts_view().await;
    let teams = v.channels.iter().find(|c| c.channel == ChannelKind::Teams).expect("teams");
    assert!(teams.configured);
    assert_eq!(teams.masked.as_deref(), Some("logic.azure.com/…/•••••"));
    let shown = serde_json::to_string(&v).expect("json");
    assert!(!shown.contains("secretpart") && !shown.contains("0a1b"), "the workflow URL is never shown");

    assert_eq!(h.e.test_alert_channel(ChannelKind::Teams).await.expect("tested"), 200);
    let test = h.sender.requests().last().expect("test").body.clone();
    assert!(test.contains("Hangar · Test") && test.contains("A test from Hangar: alerts reach this channel."));
    let v = h.e.alerts_view().await;
    let teams = v.channels.iter().find(|c| c.channel == ChannelKind::Teams).expect("teams");
    assert!(teams.status.last_sent.is_some() && teams.status.failing_since.is_none(), "a test that got through counts as the last send");

    h.e.remove_alert_channel(ChannelKind::Teams).await.expect("removed");
    assert!(!h.e.alert_settings().expect("settings").channels.contains_key(&ChannelKind::Teams));
}

// ---- daily summaries (#31) --------------------------------------------------------------

fn local(h: u32, m: u32) -> chrono::DateTime<chrono::Local> {
    use chrono::TimeZone;
    let day = chrono::Local::now().date_naive();
    chrono::Local.from_local_datetime(&day.and_hms_opt(h, m, 0).expect("time")).single().expect("local")
}

async fn waiting(h: &H, n: usize) {
    until(|| {
        let e = h.e.clone();
        futures::executor::block_on(async move { e.store().digest_waiting(ChannelKind::Slack).await.unwrap_or(0) }) == n
    })
    .await;
}

#[tokio::test]
async fn a_daily_channel_gets_one_summary_in_hangars_own_words() {
    let h = harness();
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![Kind::RunFailed]).await.expect("set up");
    h.e.set_alert_when(Some(ChannelKind::Slack), When::Daily("09:00".into())).await.expect("daily");
    assert!(matches!(h.e.set_alert_when(Some(ChannelKind::Slack), When::Daily("9am".into())).await, Err(EngineError::Invalid(_))));
    fail(&h, "TOKEN=abc123 planted").await;
    fail(&h, "again").await;
    waiting(&h, 2).await;
    assert!(h.sender.requests().is_empty(), "nothing sent at once");
    let rows = h.e.store().list_alerts(Some(Kind::RunFailed), None, 10).await.expect("alerts");
    assert!(rows.iter().all(|r| r.sent_to == ["slack (summary)"]), "{rows:?}");

    assert_eq!(h.e.send_digests_at(local(8, 59)).await, 0, "before its time");
    assert_eq!(h.e.send_digests_at(local(9, 1)).await, 1);
    let req = &h.sender.requests()[0];
    let body: serde_json::Value = serde_json::from_str(&req.body).expect("json");
    assert_eq!(body["text"], "Hangar's daily summary: A run failed: 2 (vote 2). Open: http://127.0.0.1:7878/#/alerts");
    assert!(!req.body.contains("abc123"), "never a run's text");
    assert_eq!(h.e.send_digests_at(local(23, 0)).await, 0, "once a day");
    let v = h.e.alerts_view().await;
    let slack = v.channels.iter().find(|c| c.channel == ChannelKind::Slack).expect("slack");
    assert_eq!((slack.when.clone(), slack.waiting, slack.digest_at.is_some()), (When::Daily("09:00".into()), 0, true));
    // Kinds changed later keep the timing.
    h.e.set_alert_channel(ChannelKind::Slack, None, vec![Kind::RunFailed, Kind::Budget]).await.expect("kinds");
    assert_eq!(h.e.alert_settings().expect("settings").channels[&ChannelKind::Slack].when, When::Daily("09:00".into()));
}

#[tokio::test]
async fn a_summary_that_fails_waits_and_is_retried_and_a_stop_never_loses_it() {
    let h = harness();
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![Kind::RunFailed]).await.expect("set up");
    h.e.set_alert_when(Some(ChannelKind::Slack), When::Daily("00:00".into())).await.expect("daily");
    fail(&h, "x").await;
    waiting(&h, 1).await;
    *h.sender.code.lock().expect("code") = 500;
    let now = chrono::Local::now();
    assert_eq!(h.e.send_digests_at(now).await, 0);
    assert_eq!(h.sender.requests().len(), 3, "tried three times");
    assert_eq!(h.e.store().digest_waiting(ChannelKind::Slack).await.expect("waiting"), 1, "it waits again");
    assert!(notes(&h).iter().any(|(t, _)| t == "Alerts to slack are failing"), "told once on this Mac");
    assert_eq!(h.e.send_digests_at(now + chrono::Duration::minutes(5)).await, 0, "not before the retry");
    assert_eq!(h.sender.requests().len(), 3);
    *h.sender.code.lock().expect("code") = 200;
    // Claimed when Hangar stopped: sent again after the start.
    h.e.store().claim_digest(ChannelKind::Slack, "stopped", now.date_naive()).await.expect("claim");
    h.e.resume_alerts().await;
    assert_eq!(h.e.store().digest_waiting(ChannelKind::Slack).await.expect("waiting"), 1);
    assert_eq!(h.e.send_digests_at(now + chrono::Duration::minutes(16)).await, 1);
    assert_eq!(h.e.store().digest_waiting(ChannelKind::Slack).await.expect("waiting"), 0);
}

#[tokio::test]
async fn switched_to_at_once_what_waits_goes_and_a_paused_home_still_gets_its_summary() {
    let h = harness();
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![Kind::RunFailed]).await.expect("set up");
    h.e.set_alert_when(Some(ChannelKind::Slack), When::Daily("23:59".into())).await.expect("daily");
    fail(&h, "x").await;
    waiting(&h, 1).await;
    h.e.set_alert_when(Some(ChannelKind::Slack), When::Now).await.expect("at once");
    // The tick runs it, even with everything paused.
    h.e.store().set_paused_all(true).await.expect("pause all");
    h.e.tick().await;
    until(|| h.sender.requests().len() == 1).await;
    assert!(h.sender.requests()[0].body.contains("A run failed: 1 (vote 1)"));
    assert!(matches!(h.e.set_alert_when(Some(ChannelKind::Teams), When::Now).await, Err(EngineError::NotFound(_))));
}

#[tokio::test]
async fn this_mac_shows_a_daily_summary_instead_of_each_alert() {
    let h = harness_with("notifications: true\nclaude_binary: sh\n");
    h.e.set_alert_when(None, When::Daily("09:00".into())).await.expect("daily");
    fail(&h, "x").await;
    until(|| {
        let e = h.e.clone();
        futures::executor::block_on(async move { e.alerts_view().await.macos_waiting }) == 1
    })
    .await;
    assert!(!notes(&h).iter().any(|(t, _)| t.starts_with("Failed:")), "not shown at once");
    assert_eq!(h.e.send_digests_at(local(9, 5)).await, 1);
    let (title, body) = notes(&h).last().cloned().expect("the summary");
    assert_eq!(title, "Hangar: 1 alert today");
    assert!(body.contains("A run failed: 1 (vote 1)"));
    assert_eq!(h.e.send_digests_at(local(9, 30)).await, 0, "once a day");
}

#[tokio::test]
async fn this_mac_switched_back_to_at_once_shows_what_it_held() {
    let h = harness_with("notifications: true\nclaude_binary: sh\n");
    h.e.set_alert_when(None, When::Daily("23:59".into())).await.expect("daily");
    fail(&h, "x").await;
    until(|| {
        let e = h.e.clone();
        futures::executor::block_on(async move { e.alerts_view().await.macos_waiting }) == 1
    })
    .await;
    h.e.set_alert_when(None, When::Now).await.expect("at once");
    assert_eq!(h.e.send_digests_at(local(10, 0)).await, 1, "what it held is shown");
    assert!(notes(&h).last().is_some_and(|(t, _)| t == "Hangar: 1 alert today"));
    assert_eq!(h.e.alerts_view().await.macos_waiting, 0);
}

#[tokio::test]
async fn a_summary_refused_for_good_is_not_retried_every_hour() {
    let h = harness();
    h.e.set_alert_channel_with(
        ChannelKind::Slack,
        Some(Secret::Slack { url: SLACK.into() }),
        vec![Kind::RunFailed],
        Some(When::Daily("00:00".into())),
    )
    .await
    .expect("set up daily, in one write");
    assert!(matches!(
        h.e.set_alert_channel_with(ChannelKind::Slack, None, vec![], Some(When::Daily("noon".into()))).await,
        Err(EngineError::Invalid(_))
    ));
    fail(&h, "x").await;
    waiting(&h, 1).await;
    *h.sender.code.lock().expect("code") = 404;
    let now = chrono::Local::now();
    assert_eq!(h.e.send_digests_at(now).await, 0);
    assert_eq!(h.sender.requests().len(), 1, "a 404 is final: not tried again now");
    assert_eq!(h.e.store().digest_waiting(ChannelKind::Slack).await.expect("waiting"), 0, "not left to pile up");
    assert_eq!(h.e.send_digests_at(now + chrono::Duration::hours(2)).await, 0, "today is done");
    assert_eq!(h.sender.requests().len(), 1);
}
