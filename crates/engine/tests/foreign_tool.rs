//! A tool that exists but was built for another CPU (an x86_64 download on an ARM machine, #52)
//! shows as not installed with that reason, never as a failure or an unread version.

mod common;

use std::path::Path;
use std::sync::Arc;

use hangar_core::enums::Agent;
use hangar_engine::Engine;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_store::Store;

/// A file that starts like a little-endian ELF binary for another CPU than this machine's.
fn foreign_elf(path: &Path) {
    let other: u16 = if std::env::consts::ARCH == "aarch64" { 62 } else { 183 };
    let mut bytes = vec![0u8; 64];
    bytes[..4].copy_from_slice(b"\x7fELF");
    bytes[4] = 2;
    bytes[5] = 1;
    bytes[18..20].copy_from_slice(&other.to_le_bytes());
    std::fs::write(path, bytes).expect("write");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
}

#[tokio::test]
async fn a_tool_built_for_another_cpu_is_not_installed_with_the_reason() {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    let bin = r.join("foreign-claude");
    foreign_elf(&bin);
    std::fs::write(
        r.join("hangar.yaml"),
        format!(
            "notifications: false\nclaude_binary: {}\nmin_free_disk_gb: 0\nagents:\n  codex: {{ binary: no-codex-here }}\n  antigravity: {{ binary: no-agy-here }}\n",
            bin.display()
        ),
    )
    .expect("settings");
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .build()
        .expect("engine");

    let statuses = e.agent_statuses(true).await;
    let claude = statuses.iter().find(|s| s.id == Agent::Claude).expect("claude");
    assert_eq!(claude.status, "missing", "not installed, not unverified or failed");
    let problem = claude.problem.clone().unwrap_or_default();
    assert!(problem.contains("cannot run on this machine") && problem.contains("no build for this machine's CPU"), "{problem}");
    assert!(claude.info.path.is_none() && claude.info.unrunnable.is_some());

    // First run (#47) says why too; a tool that is only absent just reads "not installed" on the page.
    let found = e.setup_detect().await;
    let tool = |id: Agent| found.tools.iter().find(|t| t.id == id).expect("tool");
    assert_eq!(tool(Agent::Claude).state, "missing");
    assert!(tool(Agent::Claude).reason.as_deref().is_some_and(|r| r.contains("cannot run on this machine")), "{:?}", tool(Agent::Claude));
    assert_eq!((tool(Agent::Codex).state, tool(Agent::Codex).reason.clone()), ("missing", None));

    let ready = e.agent_ready(Agent::Claude).await;
    assert!(
        ready.len() == 1 && ready[0].id == "agent:installed" && ready[0].detail.contains("not installed for this machine"),
        "{ready:?}"
    );

    let verify = e.verify_agent(Agent::Claude).await.expect_err("nothing to verify");
    assert!(verify.to_string().contains("not installed for this machine"), "{verify}");
}
