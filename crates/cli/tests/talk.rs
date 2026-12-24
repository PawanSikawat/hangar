//! Talk it through (#86) through each of the demo's fake tools, by the real executors: the engine asks `claude`, `codex`
//! and `agy` exactly as it asks the real ones (their own arguments, their own prompt shapes), and the fakes answer from
//! what they actually receive. If a marker a fake relies on (`# Task`, the no-tools arguments) stopped matching what an
//! executor emits, the turn would come back empty and these fail.

use std::process::Command;

use hangar_core::enums::Agent;
use hangar_engine::Engine;

#[tokio::test]
async fn a_turn_is_answered_by_every_fake_tool_through_its_real_executor() {
    let t = tempfile::tempdir().expect("tempdir");
    let dir = t.path().join("demo");
    let out = Command::new(env!("CARGO_BIN_EXE_hangar")).args(["test", "--no-serve", "--dir"]).arg(&dir).output().expect("runs");
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let engine = Engine::builder(&dir).build().expect("opens the demo home");
    for (agent, kind) in [(Agent::Claude, "dollars"), (Agent::Codex, "time"), (Agent::Antigravity, "time")] {
        engine.set_default_agent(agent).await.expect("default tool");
        let name = agent.name();
        // A rough idea: the batch to confirm and the two questions the fake asks, grounded in the demo home.
        let v = engine
            .talk_start("Check my PR reviews every day and send me a report on Slack.", true, None)
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((v.status, v.cap.kind), ("asking", kind), "{name}");
        assert_eq!(v.checked.questions.len(), 2, "{name}: {:?}", v.checked);
        assert!(v.checked.grounded.iter().any(|g| g.id == "slack" && g.state == "missing"), "{name}: {:?}", v.checked.grounded);
        // Only Claude Code can confine a connector: on the others GitHub is said to be unavailable, plainly.
        let github = if agent == Agent::Claude { "ready" } else { "unavailable" };
        assert!(v.checked.grounded.iter().any(|g| g.id == "github" && g.state == github), "{name}: {:?}", v.checked.grounded);
        engine.talk_discard(&v.id).await.expect("discarded");
        // A complete description: the draft comes with the first turn, in one call.
        let v = engine
            .talk_start("Every Monday, my open pull requests. [complete]", false, None)
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(v.status, "drafted", "{name}");
        assert_eq!(v.draft.as_ref().map(|d| d.draft.id.as_str()), Some("weekly-pr-digest"), "{name}");
        engine.talk_discard(&v.id).await.expect("discarded");
    }
}
