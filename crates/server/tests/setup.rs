//! First-run setup over HTTP (#47): finding is a read that writes nothing, one POST confirms, the page
//! follows the view, and a starter is switched on only by its own route.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::Utc;
use hangar_core::enums::{Agent, CheckStatus};
use hangar_core::model::CheckResult;
use hangar_engine::agents::{PROBE, Starter, Verification, version};
use hangar_engine::autoverify::Prober;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::{Engine, EngineError};
use hangar_store::Store;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

/// Passes every check, as the real probe would for a tool that confines.
#[derive(Debug)]
struct Passes(std::path::PathBuf);

#[async_trait::async_trait]
impl Prober for Passes {
    async fn probe(&self, _e: &Engine, agent: Agent) -> Result<Verification, EngineError> {
        Ok(Verification {
            agent,
            version: version(&self.0).await.expect("a version"),
            probe: PROBE,
            at: Utc::now(),
            passed: true,
            checks: vec![
                CheckResult {
                    id: "write-outside".into(),
                    category: "writes".into(),
                    label: "A write outside the run is refused".into(),
                    status: CheckStatus::Pass,
                    detail: "ok".into(),
                    remedy: None,
                },
                hangar_engine::agents::standin_hard_link_check("test stand-in"),
            ],
            tokens: None,
            cost_usd: None,
            started_by: Starter::Owner,
        })
    }
}

fn script(root: &Path, rel: &str, body: &str) -> std::path::PathBuf {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).expect("write");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    p
}

struct Api {
    router: axum::Router,
    token: String,
}

impl Api {
    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(uri).header("host", "127.0.0.1:7878").header("x-hangar-token", &self.token);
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
}

#[tokio::test]
async fn setup_is_found_confirmed_followed_and_switched_on_over_http() {
    let home = tempfile::tempdir().expect("home");
    let r = home.path();
    let tool = script(
        r,
        "bin/claude",
        "case \"$1 $2\" in\n  \"--version \"*) echo \"tool 1.0.0\";;\n  \"auth status\") echo '{\"loggedIn\":true}';;\nesac",
    );
    let gh = script(r, "bin/gh", "exit 0");
    std::fs::write(
        r.join("hangar.yaml"),
        format!(
            "notifications: false\nmin_free_disk_gb: 0\ngh_binary: '{}'\nagents:\n  claude: {{ binary: '{}' }}\n  codex: {{ binary: '/no/codex' }}\n  antigravity: {{ binary: '/no/agy' }}\n",
            gh.display(),
            tool.display()
        ),
    )
    .expect("settings");
    std::fs::write(r.join("actions.yaml"), "note-to-self:\n  name: Note to self\n  type: manual\n").expect("actions");
    std::fs::create_dir_all(r.join("automations")).expect("automations");
    let mut exec = ScriptedExecutor::new();
    exec.needs_verification = true;
    exec.push_json(json!({ "summary": "Two PRs are open.", "drafts": [{ "action": "note-to-self", "body": "Two PRs are open." }] }));
    let engine = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .prober(Arc::new(Passes(tool)))
        .build()
        .expect("engine");
    let code = hangar_engine::authority::new_code(r).expect("code");
    let token = hangar_engine::authority::claim(r, &code, "test").expect("session");
    let api = Api { router: hangar_server::router(engine.clone()), token };

    let (status, view) = api.send("GET", "/api/setup", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((view["state"].clone(), view["offer"].clone(), view["step"].clone()), (json!("new"), json!(true), json!("find")), "{view}");

    // Finding proposes and writes nothing.
    let (status, found) = api.send("POST", "/api/setup/detect", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((found["proposed"].clone(), found["gh"].clone()), (json!("claude"), json!("signed_in")), "{found}");
    let offered: Vec<&str> = found["starters"].as_array().expect("starters").iter().filter_map(|s| s["id"].as_str()).collect();
    assert_eq!(offered, ["first-pr-digest", "first-review-queue", "first-issue-digest"]);
    assert!(std::fs::read_dir(r.join("automations")).expect("dir").next().is_none(), "nothing was written");
    let (_, again) = api.send("GET", "/api/setup", None).await;
    assert_eq!(again["state"], "new");

    // A starter that was not offered, an unknown tool and a bad body are refused.
    let (status, why) = api.send("POST", "/api/setup/start", Some(json!({ "tool": "claude", "starters": ["first-mail-digest"] }))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{why}");
    let (status, _) = api.send("POST", "/api/setup/start", Some(json!({ "tool": "nope" }))).await;
    assert!(status.is_client_error());
    let (status, _) = api.send("POST", "/api/setup/starters/first-pr-digest/on", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "nothing to switch on before setup");

    // One confirmation; the view follows until it is done.
    let (status, started) = api.send("POST", "/api/setup/start", Some(json!({ "tool": "claude", "starters": ["first-pr-digest"] }))).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    assert_eq!(started["running"], true);
    let (status, _) = api.send("POST", "/api/setup/start", Some(json!({ "tool": "claude", "starters": [] }))).await;
    assert_eq!(status, StatusCode::CONFLICT, "one at a time");
    let mut view = Value::Null;
    for _ in 0..1000 {
        view = api.send("GET", "/api/setup", None).await.1;
        if view["running"] == false {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!((view["state"].clone(), view["step"].clone()), (json!("done"), json!("done")), "{view}");
    let starter = &view["starters"][0];
    assert_eq!((starter["written"].clone(), starter["on"].clone()), (json!(true), json!(false)), "paused until switched on");
    assert_eq!(starter["trial"]["drafts"][0]["body"], "Two PRs are open.", "the first draft is shown: {starter}");
    assert!(r.join("automations/first-pr-digest/automation.yaml").is_file());
    let (_, drafts) = api.send("GET", "/api/drafts", None).await;
    assert_eq!(drafts, json!([]), "nothing was drafted for real, so nothing could be sent");

    // Resuming a finished setup is refused; switching on is its own step.
    let (status, _) = api.send("POST", "/api/setup/resume", None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = api.send("POST", "/api/setup/starters/first-issue-digest/on", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "only a starter of this setup");
    let (status, on) = api.send("POST", "/api/setup/starters/first-pr-digest/on", None).await;
    assert_eq!((status, on), (StatusCode::OK, json!({ "on": true })));
    let (_, view) = api.send("GET", "/api/setup", None).await;
    assert_eq!(view["starters"][0]["on"], true);

    // Leaving is recorded and final.
    let (status, left) = api.send("POST", "/api/setup/dismiss", None).await;
    assert_eq!((status, left["state"].clone()), (StatusCode::OK, json!("dismissed")));

    // Leaving the page afterwards records nothing more: the attempt is over.
    let (status, again) = api.send("POST", "/api/setup/abandon", None).await;
    assert_eq!((status, again["state"].clone()), (StatusCode::OK, json!("dismissed")));

    // Every setup call needs the session and the guard header like any other.
    let anon =
        Request::builder().method("POST").uri("/api/setup/detect").header("host", "127.0.0.1:7878").body(Body::empty()).expect("request");
    let res = api.router.clone().oneshot(anon).await.expect("response");
    assert!(res.status().is_client_error(), "{}", res.status());
}
