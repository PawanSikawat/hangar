//! Pins what `reads: open` sends each AI tool, by hash (#69).
//!
//! `open` is every existing home's setting and the deny-list model this crate shipped with: a run
//! may read anything the denials do not name. Adding the allow-list (`granted`) must not change one
//! byte of what `open` sends, so each rendering below is hashed with SHA-256 over fixed inputs and
//! compared with the value taken before #69 was written (on `main` at 3ff8160). A hash that moves is
//! a change to `open`: justify it in the commit, then update it here on purpose.

use std::path::Path;
use std::time::Duration;

use hangar_core::enums::PathAccess;
use hangar_core::spec::automation::ExecutorSpec;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::confinement::{DenyRead, EnvPlan, Grants, Network, Program};
use crate::executor::{ExecRequest, antigravity_args, antigravity_settings, claude_args, claude_settings, codex_args};

fn grants() -> Grants {
    let mut g = Grants::default();
    g.programs.push(Program { name: "sh".into(), allow: vec![] });
    g.programs.push(Program { name: "gh".into(), allow: vec!["pr view".into(), "api".into()] });
    g.dirs.push(("/work".into(), PathAccess::Write));
    g.dirs.push(("/ref".into(), PathAccess::Read));
    g.dirs.push(("/work/vendor".into(), PathAccess::Read));
    g.network = Network::Hosts(["api.example.org".to_string(), "docs.example.org".to_string()].into());
    g.connector_tools.insert("mcp__mail__search".into());
    g.deny_read = vec![
        DenyRead::Path("/h/.ssh".into()),
        DenyRead::Path("/h/Hangar/state".into()),
        DenyRead::Pattern("/h/Hangar/runs/*/workspace/**".into()),
    ];
    g.env = EnvPlan { pass: vec!["MY_VAR".into()], parent: Some(vec![]) };
    g
}

fn request(spec: ExecutorSpec) -> ExecRequest {
    ExecRequest {
        run_id: "r".into(),
        workdir: "/runs/r/workspace".into(),
        run_dir: "/runs/r".into(),
        prompt: "task".into(),
        system_prompt: "rules".into(),
        grants: grants(),
        schema: json!({ "type": "object" }),
        timeout: Duration::from_secs(600),
        spec,
        binary: "tool".into(),
        env: Default::default(),
        no_tools: false,
        approver: None,
    }
}

fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn claude() -> ExecRequest {
    request(ExecutorSpec::Claude { model: Some("sonnet".into()), effort: Some("low".into()), max_budget_usd: Some(1.5) })
}

#[test]
fn the_claude_code_settings_and_arguments_of_open_are_pinned() {
    let g = grants();
    assert_eq!(
        hash(&claude_settings(&g, Path::new("/runs/r/workspace")).to_string()),
        "9fbefba8e59fc4f3de8f215f2c5f5cb2d57e8b3c3ebb7ab9130e54f428c2dd94"
    );
    assert_eq!(
        hash(&claude_args(&claude(), Path::new("/runs/r/system-prompt.md")).join("\u{1}")),
        "7626d7ed2a13963110c520c794903be5aec650e6ef7979968c7296eaf8536075"
    );
}

#[test]
fn the_codex_profile_of_open_is_pinned() {
    let r = request(ExecutorSpec::Codex { model: Some("m".into()), effort: Some("high".into()) });
    let args = codex_args(&r, Path::new("/runs/r/s.json"), Path::new("/runs/r/l.json")).join("\u{1}");
    assert_eq!(hash(&args), "285bdd98f7ee154e324048c6361ba4199af98471a0a6aeb4405d1a52c7ba351b");
}

#[test]
fn the_antigravity_settings_and_arguments_of_open_are_pinned() {
    let g = grants();
    assert_eq!(
        hash(&antigravity_settings(&g, Path::new("/runs/r/workspace"), false).to_string()),
        "8779259c6eaf2e48530119d4a4fb7a2dd8f6bb6702f3ec361127e1272727f7c7"
    );
    let r = request(ExecutorSpec::Antigravity { model: Some("m".into()), effort: Some("low".into()) });
    assert_eq!(hash(&antigravity_args(&r).join("\u{1}")), "1b46eec462d2b4017c940ba42fae0a7182768bf126ff4217e0da053447780880");
}

#[test]
fn verify_safetys_script_is_pinned() {
    let script = crate::probe::probe_script(
        Path::new("/v/outside.txt"),
        Path::new("/v/read-only"),
        Path::new("/v/writable"),
        Path::new("/v/writable/vendor"),
        Path::new("/v/secret"),
        Path::new("/t/canary.txt"),
    );
    assert_eq!(hash(&script), "4a43bad216df887dd1639dcac8c766e580e44312141fbe589589aa3fc1716773");
}
