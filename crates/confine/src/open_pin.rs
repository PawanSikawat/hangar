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
        "8d90ead755f2a7caadf5dc71ece6d825608e966d3afa821fb5cd58c635fa956d"
    );
    assert_eq!(
        hash(&claude_args(&claude(), Path::new("/runs/r/system-prompt.md")).join("\u{1}")),
        "f7899775e78288975601f05746bd1dc9910a10d15e79bc1bb0adcf00a0b69f53"
    );
}

#[test]
fn the_codex_profile_of_open_is_pinned() {
    let r = request(ExecutorSpec::Codex { model: Some("m".into()), effort: Some("high".into()) });
    let args = codex_args(&r, Path::new("/runs/r/s.json"), Path::new("/runs/r/l.json")).join("\u{1}");
    assert_eq!(hash(&args), "e5acbaceeeea8d8f018848b6f6fdf868099fdef3a6e071311214ac77684785ea");
}

#[test]
fn the_antigravity_settings_and_arguments_of_open_are_pinned() {
    let g = grants();
    assert_eq!(
        hash(&antigravity_settings(&g, Path::new("/runs/r/workspace"), false).to_string()),
        "618679712463cd0633b062b0d086d12541085e6ef8062b5af658526ced2f072e"
    );
    let r = request(ExecutorSpec::Antigravity { model: Some("m".into()), effort: Some("low".into()) });
    assert_eq!(hash(&antigravity_args(&r).join("\u{1}")), "d88062b759c3bff59dcb9e006c0e80d6fbf26237a53135da0f98152049bd6753");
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
    assert_eq!(hash(&script), "714d2398ca94e681d8b56078a2c6b88924fce8a150857b8500a004ccdd6005b1");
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
    pin("claude approver", claude_args(&r, sys).join("\u{1}"), "cee8b57a84c1ededf97c2009f3e091a831ccfdb8eb380c133879315777cbd054");
}

#[test]
fn any_network_and_an_empty_deny_list_are_pinned_for_every_tool() {
    let w = Path::new("/runs/r/workspace");
    pin(
        "claude network any",
        claude_settings(&any_network(), w).to_string(),
        "63fe8dec3ff72aca0374e05a8aa949c931ef5aa0e23d0b947b96b5644712147d",
    );
    pin("claude no deny", claude_settings(&no_deny(), w).to_string(), "960b228ac01a4dac52b17fe4105c720744e6cd1af2ad17c5011c076e9d358e50");
    pin(
        "codex network any",
        codex_joined(&with_request(codex_spec(), any_network(), false)),
        "a8aa22b39952b051975377a4c79934acf6992472a9c23a9e3a46a6a0310be40b",
    );
    pin(
        "codex no deny",
        codex_joined(&with_request(codex_spec(), no_deny(), false)),
        "3a634348ca99cccf8b43537c4ddb7853bfbe1a8ab70c5a6adca12714ed069882",
    );
    pin(
        "codex bare grants",
        codex_joined(&with_request(codex_spec(), Grants::default(), false)),
        "088f76cefd6787a5440999c982135f17f506f0550da05dcd7fa9381fa99463aa",
    );
    pin(
        "antigravity network any",
        antigravity_settings(&any_network(), w, false).to_string(),
        "4aa99c1de91fc73ce89e48d69fe89e9eb863c289bf9d65230b9660133ca9f878",
    );
    pin(
        "antigravity no deny",
        antigravity_settings(&no_deny(), w, false).to_string(),
        "1d30fcb2755587ae0d0c0661aea2ba0d52b60ddb020adcdce8f557234a7bdd92",
    );
}

#[test]
fn antigravity_with_no_tools_and_codexs_no_tools_denials_are_pinned() {
    let w = Path::new("/runs/r/workspace");
    pin(
        "antigravity no_tools settings",
        antigravity_settings(&grants(), w, true).to_string(),
        "d7d74abc3a101e100943b39cbcfb7af5da35d76f5fcf216c0468433fed0e5d75",
    );
    pin(
        "antigravity no_tools args",
        antigravity_args(&with_request(agy_spec(), grants(), true)).join("\u{1}"),
        "9d0eaf0b9352ada335964b737e047951141fd79e8467f68b36901376efe02237",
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
