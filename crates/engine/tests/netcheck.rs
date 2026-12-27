//! #88 FIX-F001: a run whose granted host leads back to this computer does not start.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::RunStatus;
use hangar_engine::Engine;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::kremote::Resolver;
use hangar_engine::runner::StartRun;
use hangar_store::Store;
use serde_json::{Map, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

/// A home with two automations, one that may reach a public name leading here and one a public host; names resolve as
/// a stand-in resolver says (no DNS).
fn engine(home: &Path, exec: &ScriptedExecutor) -> Engine {
    write(home, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(home, "automations/here/automation.yaml", "name: Here\ncapabilities:\n  network: [127.0.0.1.nip.io]\n");
    write(home, "automations/wild/automation.yaml", "name: Wild\ncapabilities:\n  network: ['*.nip.io']\n");
    write(home, "automations/public/automation.yaml", "name: Public\ncapabilities:\n  network: [pypi.org]\n");
    write(
        home,
        "automations/cmd/automation.yaml",
        "name: Cmd\nexecutor: { type: command, command: [\"true\"] }\ncapabilities:\n  network: [127.0.0.1.nip.io]\n",
    );
    let resolve = Resolver(Arc::new(|host: &str| match host {
        "127.0.0.1.nip.io" => Ok(vec!["127.0.0.1".parse().expect("ip")]),
        "pypi.org" | "nip.io" => Ok(vec!["151.101.0.223".parse().expect("ip")]),
        _ => Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no such host")),
    }));
    let e = Engine::builder(home)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .resolver(resolve)
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    e
}

async fn ended(e: &Engine, id: &str) -> hangar_core::model::Run {
    for _ in 0..60_000 {
        let r = e.store().get_run(id).await.expect("run");
        if r.status.is_terminal() && !e.is_active(id) {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("run {id} never ended");
}

#[tokio::test]
async fn a_run_whose_granted_host_leads_here_does_not_start_and_one_whose_host_is_public_does() {
    let home = tempfile::tempdir().expect("home");
    let exec = ScriptedExecutor::new();
    let e = engine(home.path(), &exec);
    for (id, says) in
        [("here", "`127.0.0.1.nip.io`, and it leads to 127.0.0.1"), ("wild", "`*.nip.io`, and it leads to 127.0.0.1 (`127.0.0.1.nip.io`)")]
    {
        let run = e.start_run(id, StartRun::manual(Map::new())).await.expect("starts");
        let run = ended(&e, &run.id).await;
        assert_eq!(run.status, RunStatus::Blocked, "{id}: {run:?}");
        let why = run.error.unwrap_or_default();
        assert!(why.contains(says) && why.contains("Hangar itself"), "{id}: {why}");
        assert!(exec.requests().is_empty(), "{id}: the tool never ran");
    }
    exec.push_json(json!({ "summary": "s" }));
    let run = e.start_run("public", StartRun::manual(Map::new())).await.expect("starts");
    assert_eq!(ended(&e, &run.id).await.status, RunStatus::Succeeded);
    assert_eq!(exec.requests().len(), 1);
    // A command automation runs outside any sandbox: its network list confines nothing and is not looked up.
    let run = e.start_run("cmd", StartRun::manual(Map::new())).await.expect("starts");
    let run = ended(&e, &run.id).await;
    assert_ne!(run.status, RunStatus::Blocked, "{run:?}");
    assert!(!run.error.unwrap_or_default().contains("leads to"), "a command run is not refused for its hosts");
}
