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
        "45fd914a2dd92e81b2ac1518d6a45043720cee4cad21aedeed89c8960cebc2d5"
    );
    assert_eq!(
        hash(&claude_args(&claude(), Path::new("/runs/r/system-prompt.md")).join("\u{1}")),
        "0c1eec5ff66d987476af87d457460956d441c1a5e43d1ce351ad276c7e0034a7"
    );
}

#[test]
fn the_codex_profile_of_open_is_pinned() {
    let r = request(ExecutorSpec::Codex { model: Some("m".into()), effort: Some("high".into()) });
    let args = codex_args(&r, Path::new("/runs/r/s.json"), Path::new("/runs/r/l.json")).join("\u{1}");
    assert_eq!(hash(&args), "a6d333b3b7524e321cbd071506dd6a41cfe3208086649b4e9bc79c8d65be97ee");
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

// ---- more fixtures (#69 review C8): the other modes `open` sends, each pinned on its own ----

fn with_request(spec: ExecutorSpec, g: Grants, no_tools: bool) -> ExecRequest {
    let mut r = request(spec);
    r.grants = g;
    r.no_tools = no_tools;
    r
}

fn claude_spec() -> ExecutorSpec {
    ExecutorSpec::Claude { model: Some("sonnet".into()), effort: Some("low".into()), max_budget_usd: Some(1.5) }
}

fn codex_spec() -> ExecutorSpec {
    ExecutorSpec::Codex { model: Some("m".into()), effort: Some("high".into()) }
}

fn agy_spec() -> ExecutorSpec {
    ExecutorSpec::Antigravity { model: Some("m".into()), effort: Some("low".into()) }
}

fn no_deny() -> Grants {
    let mut g = grants();
    g.deny_read.clear();
    g
}

fn any_network() -> Grants {
    let mut g = grants();
    g.network = Network::Any;
    g
}

fn codex_joined(r: &ExecRequest) -> String {
    codex_args(r, Path::new("/runs/r/s.json"), Path::new("/runs/r/l.json")).join("\u{1}")
}

fn pin(name: &str, got: String, want: &str) {
    assert_eq!(hash(&got), want, "{name}: what `reads: open` sends changed");
}

#[test]
fn claude_code_with_no_tools_or_an_approver_is_pinned() {
    let sys = Path::new("/runs/r/system-prompt.md");
    pin(
        "claude no_tools",
        claude_args(&with_request(claude_spec(), grants(), true), sys).join("\u{1}"),
        "17b4e5e110a199d32ec58ee29bd5904ba1c1a6b294b7eaabb53c7ffffc8041ad",
    );
    let mut r = claude();
    r.approver = Some(crate::executor::Approver {
        program: "/bin/hangar".into(),
        expect: "/runs/r/expect.json".into(),
        log: "/runs/r/approvals.jsonl".into(),
    });
    pin("claude approver", claude_args(&r, sys).join("\u{1}"), "79f9fbb31dd778bc28e31c31c61ae1b228ace3ef18e5129609df05f224a56dc8");
}

#[test]
fn any_network_and_an_empty_deny_list_are_pinned_for_every_tool() {
    let w = Path::new("/runs/r/workspace");
    pin(
        "claude network any",
        claude_settings(&any_network(), w).to_string(),
        "02e0cc7470cefa47ce283a1001c91da521ed0246d4f6af710a86daa36ebefe12",
    );
    pin("claude no deny", claude_settings(&no_deny(), w).to_string(), "710b67cf997b13cc2e2f16a9316a81d185787ba0adfab5398b765f31e0042794");
    pin(
        "codex network any",
        codex_joined(&with_request(codex_spec(), any_network(), false)),
        "a898c7025d98fa246478b1cea5d6924d7eaec7b49743ffb8bf76bd46a556564c",
    );
    pin(
        "codex no deny",
        codex_joined(&with_request(codex_spec(), no_deny(), false)),
        "6eb9c716d2adbb27aa64981cd05e69536d9d6ae765d9fe0b9afba7023ee7c95f",
    );
    pin(
        "codex bare grants",
        codex_joined(&with_request(codex_spec(), Grants::default(), false)),
        "f52368082186edaef126d8d48c8360cd4773200abd715aed5003133d16fb35c6",
    );
    pin(
        "antigravity network any",
        antigravity_settings(&any_network(), w, false).to_string(),
        "9018d00ec8806875c26550730def5b6d3a0d6b69b179ac268da3d1bfa0b2c144",
    );
    pin(
        "antigravity no deny",
        antigravity_settings(&no_deny(), w, false).to_string(),
        "e1340301c86806efb134aa558db4ef21d95ff4a60b3cb83e5583fd6443822c21",
    );
}

#[test]
fn antigravity_with_no_tools_and_codexs_no_tools_denials_are_pinned() {
    let w = Path::new("/runs/r/workspace");
    pin(
        "antigravity no_tools settings",
        antigravity_settings(&grants(), w, true).to_string(),
        "9862023d3ffedde1ae84c2014e972738c38b7e24b8b08233a1b9b5bfadc16c3e",
    );
    pin(
        "antigravity no_tools args",
        antigravity_args(&with_request(agy_spec(), grants(), true)).join("\u{1}"),
        "090dc2049dd26e2bd9982d8843957cf7fb3a61feb9c8f88cb6b3a8a74c1061a1",
    );
    // The temp folders are named on their real paths and only where they exist, which differs by system: macOS's
    // `/tmp` and `/var/tmp` lead into `/private`; Linux has no `/private`. Each is pinned as it sends them.
    let (exists, want): (fn(&Path) -> bool, &str) = if cfg!(target_os = "macos") {
        (|_| true, "21f96b390f8f4b2d116b8698470d2a0fe97355249fed1b5a35d615f16ca490e7")
    } else {
        (|p| !p.starts_with("/private"), "e2e4f7d690503ed9c0a60b62e4c03d3bc20bf777c8c16aa389ddc1949e763bda")
    };
    pin(
        "codex no_tools denials",
        crate::executor::codex_no_tools_denies(Some(Path::new("/Users/me")), Path::new("/var/folders/ab/T"), exists).join("\u{1}"),
        want,
    );
}

#[test]
fn the_environment_each_tool_starts_with_is_pinned() {
    use hangar_core::enums::Agent;
    let plan = EnvPlan {
        pass: vec!["MY_VAR".into()],
        parent: Some(vec![
            ("PATH".into(), "/usr/bin".into()),
            ("HOME".into(), "/h".into()),
            ("MY_VAR".into(), "1".into()),
            ("ANTHROPIC_API_KEY".into(), "k".into()),
            ("OPENAI_API_KEY".into(), "o".into()),
            ("GEMINI_API_KEY".into(), "g".into()),
            ("SECRET_TOKEN".into(), "s".into()),
        ]),
    };
    for (agent, want) in [
        (Agent::Claude, "9fca5a804789d500a7fca4de0040afd8d2fbf3a2169fba7254b4ad9198f3bde6"),
        (Agent::Codex, "064180da8d87d79bd8698a4166a44526272a4e852bf00c9c747adc88d3934b73"),
        (Agent::Antigravity, "3fbdefcee293f06016712220afc7a43d8734d84c7c12183180e987e2102200d2"),
    ] {
        let mut env = plan.for_tool(agent);
        env.sort();
        pin(&format!("env {agent:?}"), format!("{env:?}"), want);
    }
}
