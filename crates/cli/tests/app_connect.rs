//! `hangar app connect` (#91): what the menu bar app asks when it starts.

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn home() -> (tempfile::TempDir, std::path::PathBuf) {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    (t, home)
}

fn connect(home: &std::path::Path, args: &[&str]) -> Output {
    Command::new(BIN).arg("--home").arg(home).args(["app", "connect"]).args(args).output().expect("runs")
}

fn json(out: &Output) -> serde_json::Value {
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)))
}

#[test]
fn connect_says_hangar_is_stopped_without_a_session_and_with_the_shortcut() {
    let (_t, home) = home();
    // Stale serve.json from a Hangar that is gone: still stopped.
    hangar_engine::authority::started(&home, "127.0.0.1:7990").expect("started");
    let v = json(&connect(&home, &[]));
    assert_eq!(v, serde_json::json!({ "serving": false, "version": env!("CARGO_PKG_VERSION"), "capture_hotkey": "ctrl+option+h" }));
    assert!(hangar_engine::authority::sessions(&home).is_empty(), "nothing is minted for a Hangar that is not running");
    // The shortcut is read from hangar.yaml even then.
    let yaml = std::fs::read_to_string(home.join("hangar.yaml")).expect("settings");
    std::fs::write(home.join("hangar.yaml"), format!("{yaml}\ncapture_hotkey: cmd+shift+k\n")).expect("settings");
    assert_eq!(json(&connect(&home, &[]))["capture_hotkey"], "cmd+shift+k");
    // A home that was never made.
    let nowhere = home.join("nowhere");
    assert_eq!(json(&connect(&nowhere, &[]))["serving"], false);
    assert!(!nowhere.exists(), "asking makes nothing");
}

#[test]
fn connect_mints_one_session_for_the_app_and_prints_it_only_on_stdout() {
    let (_t, home) = home();
    let _serving = hangar_engine::authority::lock_home(&home).expect("lock");
    hangar_engine::authority::started(&home, "127.0.0.1:7990").expect("started");
    let out = connect(&home, &["--app-version", "1.2.3"]);
    let v = json(&out);
    assert_eq!((v["serving"].clone(), v["listen"].clone()), (serde_json::json!(true), serde_json::json!("127.0.0.1:7990")));
    let token = v["token"].as_str().expect("a token").to_string();
    assert!(token.len() == 64 && token.chars().all(|c| c.is_ascii_hexdigit()), "{token}");
    assert!(!String::from_utf8_lossy(&out.stderr).contains(&token), "never in the log");
    assert!(hangar_engine::authority::app_check(&home, &token), "it works as the app's session");
    assert!(!hangar_engine::authority::check(&home, &token), "and is no browser's");
    let stored = std::fs::read_to_string(home.join(hangar_engine::authority::AUTHORITY_FILE)).expect("stored");
    assert!(!stored.contains(&token), "only its hash is kept");
    assert_eq!(hangar_engine::authority::app_session(&home).expect("session").label, "Menu bar app 1.2.3");
    // Asked again (the app restarted): the first token stops working, there is still one session.
    let second = json(&connect(&home, &[]))["token"].as_str().expect("token").to_string();
    assert!(hangar_engine::authority::app_check(&home, &second) && !hangar_engine::authority::app_check(&home, &token));
    assert_eq!(hangar_engine::authority::sessions(&home).len(), 1);
}

/// A caller that cannot write the session gets no token and a failure. Modes are no model for a run's sandbox (the owner may
/// always chmod the folder back, and Hangar does), so the sessions lock is made unusable instead.
#[test]
fn connect_that_cannot_write_the_session_mints_nothing_and_fails() {
    let (_t, home) = home();
    let _serving = hangar_engine::authority::lock_home(&home).expect("lock");
    hangar_engine::authority::started(&home, "127.0.0.1:7990").expect("started");
    // A folder where the lock file belongs: opening it for writing fails, as it does under a sandbox that refuses the write.
    std::fs::create_dir_all(home.join(hangar_engine::authority::AUTHORITY_LOCK_FILE)).expect("a folder in the lock's place");
    let out = connect(&home, &[]);
    assert!(!out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("token"), "no token was printed");
    assert!(hangar_engine::authority::sessions(&home).is_empty());
}

#[test]
fn open_page_adds_where_to_go_after_the_code_and_only_a_known_page() {
    let (_t, home) = home();
    let _serving = hangar_engine::authority::lock_home(&home).expect("lock");
    hangar_engine::authority::started(&home, "127.0.0.1:7990").expect("started");
    let open = |args: &[&str]| Command::new(BIN).arg("--home").arg(&home).arg("open").arg("--print").args(args).output().expect("open");
    for page in ["inbox", "items", "settings"] {
        let out = open(&["--page", page]);
        let said = String::from_utf8_lossy(&out.stdout);
        let rest = said.trim().strip_prefix("http://127.0.0.1:7990/#auth=").unwrap_or_else(|| panic!("{said}"));
        let (code, to) = rest.split_once("&to=").expect("a page");
        assert!(code.len() == 64 && to == page, "{said}");
    }
    let plain = String::from_utf8_lossy(&open(&[]).stdout).into_owned();
    assert!(!plain.contains("&to="), "unchanged without --page: {plain}");
    let bad = open(&["--page", "runs"]);
    assert!(
        !bad.status.success() && String::from_utf8_lossy(&bad.stderr).contains("possible values"),
        "{}",
        String::from_utf8_lossy(&bad.stderr)
    );
    let nothing = open(&["--page", "inbox&to=x"]);
    assert!(!nothing.status.success());
}

/// While an installed tool failed Verify safety's `app-channel` line, `connect` says which and mints nothing. The tool here
/// is this program itself (it answers `--version`), which is all detection needs.
#[tokio::test]
async fn connect_names_the_tool_that_failed_the_app_channel_line_and_mints_nothing() {
    use hangar_core::enums::{Agent, CheckStatus};
    let (_t, home) = home();
    let yaml = std::fs::read_to_string(home.join("hangar.yaml")).expect("settings");
    std::fs::write(home.join("hangar.yaml"), format!("{yaml}\nagents:\n  claude: {{ binary: {BIN} }}\n  codex: {{ binary: no-codex-here }}\n  antigravity: {{ binary: no-agy-here }}\n")).expect("settings");
    let version = String::from_utf8_lossy(&Command::new(BIN).arg("--version").output().expect("version").stdout).into_owned();
    let engine = hangar_engine::Engine::builder(&home).build().expect("engine");
    let info = engine.detect_agent(Agent::Claude, true).await;
    let Some(version) = info.version.clone() else { panic!("no version read from `{version}`: {info:?}") };
    let check = |id: &str, status| hangar_core::model::CheckResult {
        id: id.into(),
        category: "network".into(),
        label: id.into(),
        status,
        detail: if status == hangar_core::enums::CheckStatus::Pass { "refused".into() } else { String::new() },
        remedy: None,
    };
    let record = |status| hangar_engine::agents::Verification {
        agent: Agent::Claude,
        version: version.clone(),
        probe: hangar_engine::agents::PROBE,
        env: String::new(),
        at: chrono::Utc::now(),
        passed: status != CheckStatus::Fail,
        checks: vec![check("app-channel", status), hangar_engine::agents::standin_hard_link_check("refused")],
        tokens: None,
        cost_usd: None,
        started_by: Default::default(),
    };
    engine.save_agent_verification(&record(CheckStatus::Fail)).await.expect("saved");
    drop(engine);
    let _serving = hangar_engine::authority::lock_home(&home).expect("lock");
    hangar_engine::authority::started(&home, "127.0.0.1:7990").expect("started");
    let v = json(&connect(&home, &[]));
    assert_eq!(v["refused"], serde_json::json!(["Claude Code"]), "{v}");
    assert!(v.get("token").is_none() && hangar_engine::authority::sessions(&home).is_empty(), "no session was made");
    // Verified again: it connects.
    let engine = hangar_engine::Engine::builder(&home).build().expect("engine");
    engine.save_agent_verification(&record(CheckStatus::Pass)).await.expect("saved");
    drop(engine);
    assert!(json(&connect(&home, &[]))["token"].is_string());
}

fn app(home: &std::path::Path, user: &std::path::Path, args: &[&str]) -> Output {
    Command::new(BIN).arg("--home").arg(home).arg("app").args(args).env("HOME", user).output().expect("runs")
}

/// `hangar app status | remove | install` where nothing is installed: they say so and change nothing, on any system.
#[tokio::test]
async fn the_app_commands_say_what_they_do_where_no_app_is_installed() {
    let (t, home) = home();
    let user = t.path().join("user");
    std::fs::create_dir_all(&user).expect("home");
    let said = |o: &Output| format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let status = app(&home, &user, &["status"]);
    assert!(status.status.success() && said(&status).contains("not installed"), "{}", said(&status));
    // A session the app held goes with `remove`, which reads nothing installed as nothing to delete.
    hangar_engine::authority::connect_app(&home, "1").expect("session");
    let removed = app(&home, &user, &["remove"]);
    assert!(removed.status.success() && said(&removed).contains("not installed"), "{}", said(&removed));
    assert!(hangar_engine::authority::app_session(&home).is_none(), "its session ended");
    let engine = hangar_engine::Engine::builder(&home).build().expect("engine");
    let audit = engine.store().list_audit(hangar_store::AuditFilter { limit: Some(20), ..Default::default() }).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "auth.app_removed" && a.detail["label"] == "Menu bar app 1"), "{audit:?}");
    drop(engine);
    // An upgrade with no app does nothing; a scratch build or a bad name is refused or built only on a Mac with the compiler.
    let upgrade = app(&home, &user, &["install", "--if-installed"]);
    if cfg!(target_os = "macos") {
        assert!(upgrade.status.success() && said(&upgrade).trim().is_empty(), "{}", said(&upgrade));
    } else {
        assert!(!upgrade.status.success() && said(&upgrade).contains("macOS only"), "{}", said(&upgrade));
    }
    let bad = app(&home, &user, &["install", "--into", "apps", "--app-name", "../Hangar.app"]);
    assert!(!bad.status.success() && !user.join("Applications").exists());
    let mine = t.path().join("apps");
    let named = app(&home, &user, &["install", "--if-installed", "--into", mine.to_str().expect("utf8")]);
    assert!(!mine.exists(), "{}", said(&named));
    // `--page` and `--rotate` do not go together.
    let both = Command::new(BIN).arg("--home").arg(&home).args(["open", "--rotate", "--page", "inbox"]).output().expect("runs");
    assert!(
        !both.status.success() && String::from_utf8_lossy(&both.stderr).contains("cannot be used with"),
        "{}",
        String::from_utf8_lossy(&both.stderr)
    );
}

#[tokio::test]
async fn clear_gate_will_not_run_without_a_terminal_and_changes_nothing() {
    let (t, home) = home();
    let user = t.path().join("user");
    std::fs::create_dir_all(&user).expect("home");
    {
        let engine = hangar_engine::Engine::builder(&home).build().expect("engine");
        engine
            .store()
            .set_app_value(&hangar_engine::agents::app_channel_key(hangar_core::enums::Agent::Codex), &serde_json::json!(true))
            .await
            .expect("flag");
    }
    // Run by a program (no terminal on stdin, even with the answer piped in): refused, and the gate stays shut.
    let mut child = Command::new(BIN)
        .arg("--home")
        .arg(&home)
        .args(["app", "clear-gate", "codex"])
        .env("HOME", &user)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("runs");
    use std::io::Write as _;
    child.stdin.take().expect("stdin").write_all(b"codex\n").expect("typed");
    let out = child.wait_with_output().expect("ends");
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("needs a terminal"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let engine = hangar_engine::Engine::builder(&home).build().expect("engine");
    assert_eq!(engine.app_channel_failed().await, ["Codex"]);
    assert!(!app(&home, &user, &["clear-gate", "cursor"]).status.success(), "only a tool Hangar knows");
}
