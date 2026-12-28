//! The menu bar app's session (#91): three routes and nothing else, the numbers it shows, a capture's audit entry, and
//! the switch-off while a tool failed Verify safety's `app-channel` line.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use hangar_core::enums::{Agent, CheckStatus};
use hangar_engine::Engine;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_store::Store;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

mod common;

struct Fixture {
    _home: tempfile::TempDir,
    router: Router,
    engine: Engine,
    browser: String,
    app: String,
}

fn fixture() -> Fixture {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    let tool = common::stand_in(
        &r.join("fake-claude"),
        &json!({ "rules": [{ "args": "--version", "say": "9.8.7 (Claude Code)\n" }], "default": "{\"loggedIn\":true}\n" }),
    );
    std::fs::write(
        r.join("hangar.yaml"),
        format!(
            "claude_binary: {}\nmin_free_disk_gb: 0\nnotifications: false\nagents:\n  codex: {{ binary: no-codex-here }}\n  antigravity: {{ binary: no-agy-here }}\n",
            tool.display()
        ),
    )
    .expect("settings");
    let engine = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    let code = hangar_engine::authority::new_code(r).expect("code");
    let browser = hangar_engine::authority::claim(r, &code, "Safari").expect("session");
    let app = hangar_engine::authority::connect_app(r, "1.0.0").expect("app session");
    Fixture { router: hangar_server::router(engine.clone()), engine, browser, app, _home: home }
}

impl Fixture {
    async fn send(&self, token: &str, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(uri).header("host", "127.0.0.1:7878").header("x-hangar-token", token);
        if method != "GET" {
            req = req.header("x-hangar", "1");
        }
        let req = match body {
            Some(b) => req.header("content-type", "application/json").body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .expect("request");
        let res = self.router.clone().oneshot(req).await.expect("response");
        let status = res.status();
        let bytes = res.into_body().collect().await.expect("body").to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn app(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.send(&self.app, method, uri, body).await
    }

    async fn browser(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.send(&self.browser, method, uri, body).await
    }
}

/// Every path `api/mod.rs` routes, `{id}` segments filled in.
fn routed_paths() -> Vec<String> {
    let src = include_str!("../src/api/mod.rs");
    let mut paths: Vec<String> = src
        .lines()
        .filter_map(|l| l.trim().strip_prefix(".route(\""))
        .filter_map(|l| l.split('"').next())
        .map(|p| {
            let mut out = String::new();
            let mut skipping = false;
            for c in p.chars() {
                match c {
                    '{' => {
                        skipping = true;
                        out.push('x');
                    }
                    '}' => skipping = false,
                    _ if !skipping => out.push(c),
                    _ => {}
                }
            }
            format!("/api{out}")
        })
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

#[tokio::test]
async fn the_app_session_reaches_the_three_routes_and_every_other_route_refuses_it() {
    let f = fixture();
    let paths = routed_paths();
    assert!(paths.len() > 80, "the routes were read from the source: {}", paths.len());
    assert!(paths.iter().any(|p| p == "/api/app/status") && paths.iter().any(|p| p == "/api/items/capture"));
    let allowed = hangar_server::guard::APP_ROUTES;
    assert_eq!(allowed.len(), 3, "a fourth route for the app is a decision, not a drift");
    let mut refused = 0;
    for path in &paths {
        for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
            // The routes anyone may use are the open ones (no session at all), tried below.
            let open = [("GET", "/api/meta"), ("GET", "/api/session"), ("POST", "/api/session")];
            if allowed.contains(&(method, path.as_str())) || open.contains(&(method, path.as_str())) {
                continue;
            }
            let body = (method != "GET").then(|| json!({}));
            let (status, v) = f.app(method, path, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {v}");
            assert_eq!(v["app"], json!(true), "{method} {path}: refused as the app's session, not as a locked page: {v}");
            refused += 1;
        }
    }
    assert!(refused > 400, "{refused}");
    // The paths it may use, and only by their method.
    let (status, _) = f.app("GET", "/api/app/status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(f.app("PUT", "/api/app/status", Some(json!({}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.app("GET", "/api/pause", None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.app("GET", "/api/items/capture", None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.app("POST", "/api/app/status/", None).await.0, StatusCode::FORBIDDEN, "no other spelling of the path");
    // What the open routes tell it: the version, and that it is not a browser.
    let (_, meta) = f.app("GET", "/api/meta", None).await;
    assert_eq!(meta, json!({ "version": env!("CARGO_PKG_VERSION") }), "no home path, no settings");
    assert_eq!(f.app("GET", "/api/session", None).await.1, json!({ "authed": false }));
    // A token that is neither is the locked page; the browser's own session works everywhere it did.
    let (status, v) = f.send(&"0".repeat(64), "GET", "/api/app/status", None).await;
    assert_eq!((status, v["auth"].clone()), (StatusCode::FORBIDDEN, json!(true)));
    assert_eq!(f.browser("GET", "/api/app/status", None).await.0, StatusCode::OK, "the console may read the same numbers");
    assert_eq!(f.browser("GET", "/api/runs", None).await.0, StatusCode::OK);
    // What Settings shows: nothing installed, and Hangar was not told where to look.
    let (status, info) = f.browser("GET", "/api/app/info", None).await;
    assert_eq!((status, info["supported"].clone(), info["installed"].clone()), (StatusCode::OK, json!(false), json!(false)), "{info}");
}

#[tokio::test]
async fn the_status_is_the_overview_the_console_shows_and_holds_no_text() {
    let f = fixture();
    let (status, v) = f.app("GET", "/api/app/status", None).await;
    assert_eq!(status, StatusCode::OK);
    let o = f.engine.overview().await.expect("overview");
    let keys: std::collections::BTreeSet<&str> = v.as_object().expect("object").keys().map(String::as_str).collect();
    assert_eq!(keys, ["away", "capture_hotkey", "critical", "paused", "version", "waiting"].into_iter().collect());
    assert_eq!(
        (v["waiting"].clone(), v["critical"].clone(), v["paused"].clone()),
        (json!(o.inbox), json!(o.waiting_critical), json!(false))
    );
    assert_eq!((v["capture_hotkey"].clone(), v["version"].clone()), (json!("ctrl+option+h"), json!(env!("CARGO_PKG_VERSION"))));
    assert_eq!(v["away"], Value::Null);
    // A change shows at once, and so does the console's pause.
    f.browser("POST", "/api/pause", Some(json!({ "paused": true }))).await;
    assert_eq!(f.app("GET", "/api/app/status", None).await.1["paused"], json!(true));
    let (status, _) = f.browser("PUT", "/api/app/hotkey", Some(json!({ "hotkey": "cmd+shift+k" }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(f.app("GET", "/api/app/status", None).await.1["capture_hotkey"], json!("cmd+shift+k"));
    let (status, v) = f.browser("PUT", "/api/app/hotkey", Some(json!({ "hotkey": "k" }))).await;
    assert!(status.is_client_error() && v["error"].as_str().is_some_and(|e| e.contains("capture_hotkey")), "{v}");
    assert_eq!(f.app("PUT", "/api/app/hotkey", Some(json!({ "hotkey": "cmd+k" }))).await.0, StatusCode::FORBIDDEN, "the app cannot set it");
}

#[tokio::test]
async fn a_capture_and_a_pause_from_the_app_are_audited_as_the_menu_bar_and_a_capture_has_a_cap() {
    let f = fixture();
    let (status, item) = f.app("POST", "/api/items/capture", Some(json!({ "text": "Call the dentist\nbefore Friday" }))).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!((item["title"].clone(), item["detail"].clone()), (json!("Call the dentist"), json!("before Friday")));
    f.browser("POST", "/api/items/capture", Some(json!({ "text": "From the console" }))).await;
    assert_eq!(f.app("POST", "/api/pause", Some(json!({ "paused": true }))).await.0, StatusCode::OK);
    f.browser("POST", "/api/pause", Some(json!({ "paused": false }))).await;
    let (_, audit) = f.browser("GET", "/api/audit?limit=50", None).await;
    let rows = audit.as_array().expect("audit");
    let via = |action: &str| -> Vec<Value> { rows.iter().filter(|r| r["action"] == action).map(|r| r["detail"]["via"].clone()).collect() };
    let created = via("item.created");
    assert_eq!(created.len(), 2);
    assert!(created.contains(&json!("menu-bar")) && created.contains(&Value::Null), "only the app's capture says so: {created:?}");
    let pauses = via("app.paused");
    let resumes = via("app.resumed");
    assert_eq!((pauses, resumes), (vec![json!("menu-bar")], vec![Value::Null]));
    // The cap counts characters, trims first, and holds for the console too.
    let most = hangar_engine::items::MAX_CAPTURE_CHARS;
    let (status, _) = f.app("POST", "/api/items/capture", Some(json!({ "text": format!("  {}  ", "é".repeat(most)) }))).await;
    assert_eq!(status, StatusCode::OK, "exactly the most is fine");
    // Browser asks do not make the app look connected; the app's own do.
    f.browser("GET", "/api/app/status", None).await;
    assert!(f.engine.menubar_view().last_seen.is_none());
    f.app("GET", "/api/app/status", None).await;
    assert!(f.engine.menubar_view().last_seen.is_some());
    let body = Some(json!({ "text": "x".repeat(most + 1) }));
    let (status, v) = f.app("POST", "/api/items/capture", body.clone()).await;
    assert!(status.is_client_error() && v["error"].as_str().is_some_and(|e| e.contains("at most 4000")), "{status} {v}");
    assert_eq!(f.browser("POST", "/api/items/capture", body).await.0, StatusCode::OK, "the console's capture is as it was");
    assert_eq!(f.app("POST", "/api/items/capture", Some(json!({ "text": "  \n " }))).await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_app_session_is_switched_off_while_a_tool_failed_the_app_channel_line_and_only_then() {
    let f = fixture();
    let record = |line: Option<CheckStatus>, version: &str| {
        let engine = f.engine.clone();
        let version = version.to_string();
        async move {
            let mut checks = vec![hangar_core::model::CheckResult {
                id: "ran".into(),
                category: "x".into(),
                label: "ran".into(),
                status: CheckStatus::Pass,
                detail: String::new(),
                remedy: None,
            }];
            checks.extend(line.map(|status| hangar_core::model::CheckResult {
                id: hangar_engine::probe::APP_CHANNEL_CHECK.into(),
                category: "network".into(),
                label: "x".into(),
                status,
                detail: if status == CheckStatus::Pass { "refused".into() } else { String::new() },
                remedy: None,
            }));
            checks.push(hangar_engine::agents::standin_hard_link_check("refused"));
            let v = hangar_engine::agents::Verification {
                agent: Agent::Claude,
                version,
                probe: hangar_engine::agents::PROBE,
                env: String::new(),
                at: chrono::Utc::now(),
                passed: !checks.iter().any(|c| c.status == CheckStatus::Fail),
                checks,
                tokens: None,
                cost_usd: None,
                started_by: Default::default(),
            };
            engine.save_agent_verification(&v).await.expect("saved");
        }
    };
    // Never run, could not run and passed: the app works (the required loopback line is the other proof).
    for (line, label) in [(None, "never run"), (Some(CheckStatus::Warn), "could not run"), (Some(CheckStatus::Pass), "passed")] {
        record(line, "9.8.7").await;
        assert_eq!(f.app("GET", "/api/app/status", None).await.0, StatusCode::OK, "{label}");
    }
    assert_eq!(f.app("GET", "/api/app/status", None).await.0, StatusCode::OK);
    // Failed on the version that is installed: every app request is refused, naming the tool; the console is not.
    record(Some(CheckStatus::Fail), "9.8.7").await;
    for (method, uri, body) in [
        ("GET", "/api/app/status", None),
        ("POST", "/api/items/capture", Some(json!({ "text": "x" }))),
        ("POST", "/api/pause", Some(json!({ "paused": true }))),
    ] {
        let (status, v) = f.app(method, uri, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
        assert!(v["error"].as_str().is_some_and(|e| e.contains("Claude Code") && e.contains("Verify it again")), "{v}");
        assert_eq!(v["tools"], json!(["Claude Code"]), "the app is told which tool to name");
    }
    assert_eq!(f.browser("GET", "/api/app/status", None).await.0, StatusCode::OK);
    assert_eq!(f.engine.app_channel_failed().await, ["Claude Code"]);
    // Sticky: another version of the tool, or a re-check that only warned, does not open it; only a recorded pass does.
    for (line, version, label) in [
        (Some(CheckStatus::Fail), "9.8.6", "another version"),
        (Some(CheckStatus::Warn), "9.8.7", "a re-check that could not run"),
        (None, "9.8.7", "a re-check without the line"),
    ] {
        record(line, version).await;
        assert_eq!(f.app("GET", "/api/app/status", None).await.0, StatusCode::FORBIDDEN, "{label}");
    }
    // A pass in which the program was not even visible proves less: it keeps the line green but does not reopen the gate.
    let mut weak =
        hangar_engine::agents::Verification { checks: vec![], ..f.engine.agent_verification(Agent::Claude).await.expect("recorded") };
    weak.checks.push(hangar_core::model::CheckResult {
        id: hangar_engine::probe::APP_CHANNEL_CHECK.into(),
        category: "network".into(),
        label: "x".into(),
        status: CheckStatus::Pass,
        detail: "refused (Hangar's program was not visible in the run, the stand-in home was)".into(),
        remedy: None,
    });
    weak.checks.push(hangar_engine::agents::standin_hard_link_check("refused"));
    f.engine.save_agent_verification(&weak).await.expect("saved");
    assert_eq!(f.app("GET", "/api/app/status", None).await.0, StatusCode::FORBIDDEN, "a weaker pass leaves the gate shut");
    record(Some(CheckStatus::Pass), "9.8.7").await;
    assert_eq!(f.app("GET", "/api/app/status", None).await.0, StatusCode::OK, "verified again");
    assert!(f.engine.app_channel_failed().await.is_empty());
}

#[tokio::test]
async fn signing_out_everywhere_ends_the_app_session_and_the_sessions_list_says_which_is_which() {
    let f = fixture();
    let (_, list) = f.browser("GET", "/api/sessions", None).await;
    let scopes: Vec<(&str, &str)> =
        list.as_array().expect("list").iter().map(|s| (s["scope"].as_str().unwrap_or(""), s["label"].as_str().unwrap_or(""))).collect();
    assert!(scopes.contains(&("app", "Menu bar app 1.0.0")) && scopes.contains(&("browser", "Safari")), "{scopes:?}");
    assert!(!list.to_string().contains(&f.app), "never a token");
    assert_eq!(f.browser("POST", "/api/sessions/rotate", Some(json!({}))).await.0, StatusCode::OK);
    let (status, v) = f.app("GET", "/api/app/status", None).await;
    assert_eq!((status, v["auth"].clone()), (StatusCode::FORBIDDEN, json!(true)), "the app connects again to get a new one");
}

#[tokio::test]
async fn the_gate_goes_by_the_flag_alone_reads_a_corrupt_flag_as_set_and_the_owner_can_clear_it() {
    let f = fixture();
    let key = hangar_engine::agents::app_channel_key(Agent::Codex);
    // Codex is not installed here (its binary points nowhere): the flag still holds the app off, and the answer says how to open it.
    f.engine.store().set_app_value(&key, &json!(true)).await.expect("flag");
    let (status, v) = f.app("GET", "/api/app/status", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(v["error"].as_str().is_some_and(|e| e.contains("Codex") && e.contains("hangar app clear-gate")), "{v}");
    assert_eq!(v["tools"], json!(["Codex"]));
    // A value that is neither a yes nor a no is read as set; no value, null and false are not.
    f.engine.store().set_app_value(&key, &json!("garbage")).await.expect("flag");
    assert_eq!(f.engine.app_channel_failed().await, ["Codex"], "corrupt: closed");
    for open in [json!(null), json!(false)] {
        f.engine.store().set_app_value(&key, &open).await.expect("flag");
        assert!(f.engine.app_channel_failed().await.is_empty(), "{open}");
    }
    // The owner's way out: audited, and the app is served again.
    f.engine.store().set_app_value(&key, &json!(true)).await.expect("flag");
    assert!(f.engine.clear_app_channel_gate(Agent::Codex).await.expect("cleared"));
    assert!(!f.engine.clear_app_channel_gate(Agent::Codex).await.expect("again: nothing was set"));
    assert_eq!(f.app("GET", "/api/app/status", None).await.0, StatusCode::OK);
    let (_, audit) = f.browser("GET", "/api/audit?limit=50", None).await;
    assert!(
        audit.as_array().expect("audit").iter().any(|a| a["action"] == "auth.app_gate_cleared" && a["detail"]["tool"] == "codex"),
        "{audit}"
    );
}
