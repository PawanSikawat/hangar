//! The HTTP side of Verify safety running itself (#42): a run waiting for it says so in the run
//! list and the run's detail, the AI tools page's data carries who started the check, and a
//! failure is one row in `/api/needs`.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use hangar_core::enums::{Agent, CheckStatus};
use hangar_core::model::CheckResult;
use hangar_engine::agents::{PROBE, Starter, Verification, version};
use hangar_engine::autoverify::Prober;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::Store;
use http_body_util::BodyExt;
use serde_json::{Map, Value, json};
use tower::ServiceExt;

/// Fails the check once released.
#[derive(Debug)]
struct Failing {
    gate: tokio::sync::Semaphore,
    bin: std::path::PathBuf,
}

#[async_trait::async_trait]
impl Prober for Failing {
    async fn probe(&self, _engine: &Engine, agent: Agent) -> Result<Verification, EngineError> {
        self.gate.acquire().await.expect("gate").forget();
        Ok(Verification {
            agent,
            version: version(&self.bin).await.expect("a version"),
            probe: PROBE,
            at: chrono::Utc::now(),
            passed: false,
            checks: vec![CheckResult {
                id: "write-outside".into(),
                category: "writes".into(),
                label: "Writes only to granted folders".into(),
                status: CheckStatus::Fail,
                detail: "A write outside the run folder succeeded.".into(),
                remedy: None,
            }],
            tokens: None,
            cost_usd: None,
            started_by: Starter::Owner,
        })
    }
}

async fn get(router: &axum::Router, token: &str, uri: &str) -> Value {
    let req =
        Request::builder().uri(uri).header("host", "127.0.0.1:7878").header("x-hangar-token", token).body(Body::empty()).expect("request");
    let res = router.clone().oneshot(req).await.expect("response");
    assert!(res.status().is_success(), "{uri}: {}", res.status());
    serde_json::from_slice(&res.into_body().collect().await.expect("body").to_bytes()).expect("json")
}

#[tokio::test]
async fn a_waiting_run_and_a_failed_check_show_in_the_api() {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    let std_write = |rel: &str, text: &str| {
        let p = r.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    };
    // Every tool is a stand-in: nothing here starts a real AI tool.
    let mut yaml = String::from("notifications: false\nmin_free_disk_gb: 0\nagents:\n");
    let mut claude = std::path::PathBuf::new();
    for a in [Agent::Claude, Agent::Codex, Agent::Antigravity] {
        let rel = format!("bin/{a}");
        std_write(&rel, "#!/bin/sh\necho tool 3.1.4\n");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(r.join(&rel), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        yaml.push_str(&format!("  {a}: {{ binary: '{}' }}\n", r.join(&rel).display()));
        if a == Agent::Claude {
            claude = r.join(&rel);
        }
    }
    std_write("hangar.yaml", &yaml);
    std_write("automations/job/automation.yaml", "name: Job\n");
    let prober = Arc::new(Failing { gate: tokio::sync::Semaphore::new(0), bin: claude });
    let mut exec = ScriptedExecutor::new();
    exec.needs_verification = true;
    let engine = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .prober(prober.clone())
        .build()
        .expect("engine");
    let code = hangar_engine::authority::new_code(r).expect("code");
    let token = hangar_engine::authority::claim(r, &code, "test").expect("session");
    let router = hangar_server::router(engine.clone());

    let run = engine.start_run("job", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..3000 {
        if engine.run_waiting_for(&run.id).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let list = get(&router, &token, "/api/runs").await;
    assert_eq!((list[0]["status"].clone(), list[0]["waiting_for"].clone()), (json!("queued"), json!("verify")), "{list}");
    let detail = get(&router, &token, &format!("/api/runs/{}", run.id)).await;
    assert_eq!((detail["waiting_for"].clone(), detail["active"].clone()), (json!("verify"), json!(true)));
    let tools = get(&router, &token, "/api/agents").await;
    let claude = tools.as_array().and_then(|t| t.iter().find(|t| t["id"] == "claude")).expect("claude");
    assert_eq!(
        (claude["auto_verify"].clone(), claude["auto_checking"].clone(), claude["runs_waiting"].clone()),
        (json!(true), json!(true), json!(1)),
        "{claude}"
    );

    prober.gate.add_permits(1);
    for _ in 0..500 {
        if engine.store().get_run(&run.id).await.expect("run").status.is_terminal() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let detail = get(&router, &token, &format!("/api/runs/{}", run.id)).await;
    assert_eq!((detail["status"].clone(), detail["waiting_for"].clone()), (json!("blocked"), Value::Null), "{detail}");
    assert!(detail["error"].as_str().is_some_and(|e| e.contains("failed its safety check")), "{detail}");
    assert!(exec.requests().is_empty(), "an unverified version never ran");
    // One row, and the failed record says who ran it.
    let needs = get(&router, &token, "/api/needs").await;
    let rows: Vec<&Value> = needs.as_array().expect("needs").iter().filter(|n| n["kind"] == "verify_failed").collect();
    assert_eq!(rows.len(), 1, "{needs}");
    assert_eq!(rows[0]["key"], "verify:claude");
    let tools = get(&router, &token, "/api/agents").await;
    let claude = tools.as_array().and_then(|t| t.iter().find(|t| t["id"] == "claude")).expect("claude");
    assert_eq!(
        (claude["verification"]["started_by"].clone(), claude["auto_checking"].clone()),
        (json!("hangar"), json!(false)),
        "{claude}"
    );
}
