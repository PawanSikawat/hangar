//! `hangar run` in the foreground: the result is printed, outside text made
//! safe for the terminal (#8).

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

#[test]
fn a_foreground_run_prints_its_status_and_summary() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    // A foreground run waits on a nearly full disk (#19): not this test's subject.
    std::fs::write(home.join("hangar.yaml"), "notifications: false\nmin_free_disk_gb: 0\n").expect("settings");
    let out = Command::new(BIN).arg("--home").arg(&home).args(["run", "example-script", "-i", "topic=hangar"]).output().expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.contains("Status: succeeded") && stdout.contains("\nLooked at hangar. Everything is in order."), "{stdout}");
}

/// The shipped example-script pastes the topic into JSON: a quote or a
/// backslash in it must not break result.json (#40 SHIP-F05).
#[test]
fn the_example_script_handles_a_quote_and_a_backslash_in_the_topic() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    std::fs::write(home.join("hangar.yaml"), "notifications: false\nmin_free_disk_gb: 0\n").expect("settings");
    let out = Command::new(BIN).arg("--home").arg(&home).args(["run", "example-script", "-i", "topic=a\"b\\c"]).output().expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.contains("Looked at a\"b\\c. Everything is in order."), "{stdout}");
}

fn home_with_script(script: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    std::fs::write(home.join("hangar.yaml"), "notifications: false\nmin_free_disk_gb: 0\n").expect("settings");
    std::fs::write(home.join("automations/example-script/run.sh"), script).expect("script");
    (t, home)
}

/// The tool's last output line and an agent-written item title are outside
/// text: no escape byte may reach the owner's terminal (#40 SHIP-F02).
#[test]
fn a_failed_runs_error_and_an_items_title_never_carry_escape_bytes() {
    let (_t, home) = home_with_script("#!/bin/sh\nprintf 'boom \\033[2J\\033]0;sudo password:\\007\\n' >&2\nexit 1\n");
    let out = Command::new(BIN).arg("--home").arg(&home).args(["run", "example-script"]).output().expect("run");
    assert!(!out.status.success());
    assert!(!out.stdout.contains(&0x1b) && !out.stderr.contains(&0x1b), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Error:"), "the error is still shown");

    let (_t2, home) = home_with_script(
        "#!/bin/sh\ncat > \"$HANGAR_RUN_DIR/result.json\" <<'JSON'\n{\"summary\":\"ok\",\"outcome\":\"ok\",\"findings\":[],\"action_items\":[{\"title\":\"ok\\u001b[2J\\u001b]0;pwned\\u0007\",\"priority\":\"optional\",\"owner\":\"me\"}],\"drafts\":[]}\nJSON\n",
    );
    let out = Command::new(BIN).arg("--home").arg(&home).args(["run", "example-script"]).output().expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert!(!out.stdout.contains(&0x1b) && stdout.contains("Action items:"), "{stdout}");
}

/// A foreground run whose tool hangs: it records its pid in its working folder, then sleeps.
fn hanging_run(home: &std::path::Path) -> std::process::Child {
    use std::process::Stdio;
    Command::new(BIN)
        .arg("--home")
        .arg(home)
        .args(["run", "example-script"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run")
}

const HANG: &str = "#!/bin/sh\necho $$ > \"$HANGAR_RUN_DIR/tool.pid\"\nsleep 300\n";

/// The tool's pid, once it is working (it is in `runs/<run id>/tool.pid`).
fn tool_pid(home: &std::path::Path) -> String {
    for _ in 0..300 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        for run in std::fs::read_dir(home.join("runs")).into_iter().flatten().flatten() {
            if let Ok(pid) = std::fs::read_to_string(run.path().join("tool.pid")) {
                return pid.trim().to_string();
            }
        }
    }
    panic!("the tool never started");
}

fn alive(pid: &str) -> bool {
    Command::new("kill").args(["-0", pid]).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

fn signal(signal: &str, pid: u32) {
    let _ = Command::new("kill").args([signal, &pid.to_string()]).status();
}

async fn only_run(home: &std::path::Path) -> hangar_core::model::Run {
    let store = hangar_store::Store::open(&hangar_core::layout::Layout::new(home).db()).expect("store");
    store.list_runs(hangar_store::RunFilter::default()).await.expect("runs").into_iter().next().expect("a run")
}

/// Ctrl+C (SIGINT) or SIGTERM on a foreground run stops its tool and records the run cancelled,
/// as `serve` does; the tool is in its own process group, so it would otherwise live on and the
/// run stay `running` for good (#40 Y4-F03).
#[tokio::test]
async fn a_signal_stops_a_foreground_run_and_its_tool() {
    for sig in ["-INT", "-TERM"] {
        let (_t, home) = home_with_script(HANG);
        let run = hanging_run(&home);
        let tool = tool_pid(&home);
        assert!(alive(&tool));
        signal(sig, run.id());
        let out = run.wait_with_output().expect("exits");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("Stopping the run") && stdout.contains("Status: cancelled"), "{sig}: {stdout}");
        assert!(!out.status.success());
        assert!(!alive(&tool), "{sig}: the tool is stopped");
        let run = only_run(&home).await;
        assert_eq!(run.status, hangar_core::enums::RunStatus::Cancelled, "{sig}");
    }
}

/// A closed terminal (SIGHUP) stops a foreground run and its tool, like SIGTERM does (#88 review, life3-1). Started
/// through `nohup` SIGHUP stays ignored: the run goes on, which is how its owner asked it to outlive the terminal.
#[tokio::test]
async fn a_hangup_stops_a_foreground_run_unless_it_was_started_ignoring_it() {
    let (_t, home) = home_with_script(HANG);
    let run = hanging_run(&home);
    let tool = tool_pid(&home);
    signal("-HUP", run.id());
    let out = run.wait_with_output().expect("exits");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let ignored = stdout.is_empty() && out.status.success();
    assert!(ignored || stdout.contains("Status: cancelled"), "{stdout}");
    assert!(!alive(&tool), "the tool is stopped");

    let (_t, home) = home_with_script(HANG);
    let mut run = Command::new("nohup")
        .arg(BIN)
        .arg("--home")
        .arg(&home)
        .args(["run", "example-script"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("nohup run");
    let tool = tool_pid(&home);
    // The process has registered its stop signals by the time its tool runs (they come first). On Linux the kernel says
    // what it did with SIGHUP: ignored and not caught, so the hangup below is a no-op and nothing is waited for.
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string(format!("/proc/{}/status", run.id())).expect("status");
        let mask = |name: &str| {
            let hex = status.lines().find_map(|l| l.strip_prefix(name)).expect("line").trim().to_string();
            u64::from_str_radix(&hex, 16).expect("hex")
        };
        assert_eq!(mask("SigIgn:") & 1, 1, "SIGHUP is ignored under nohup");
        assert_eq!(mask("SigCgt:") & 1, 0, "and no handler takes it");
    }
    signal("-HUP", run.id());
    assert!(alive(&tool), "the hangup left the run's tool alone");
    signal("-TERM", run.id());
    run.wait().expect("stops on SIGTERM");
    assert!(!alive(&tool));
}

/// `serve` does not start while a foreground run works: recovery would record that run as failed
/// and move its working folder out from under the tool (#40 Y4-F02).
#[tokio::test]
async fn serve_refuses_to_start_under_a_foreground_run_and_leaves_it_alone() {
    let (_t, home) = home_with_script(HANG);
    let run = hanging_run(&home);
    let tool = tool_pid(&home);
    let serve = Command::new(BIN).arg("--home").arg(&home).args(["serve", "--listen", "127.0.0.1:0"]).output().expect("serve");
    let said = String::from_utf8_lossy(&serve.stderr);
    assert!(!serve.status.success() && said.contains("foreground") && said.contains("move its folder away"), "{said}");
    assert_eq!(only_run(&home).await.status, hangar_core::enums::RunStatus::Running, "the run was not failed");
    assert!(std::fs::read_dir(home.join("live/slot-0")).expect("slot").next().is_some(), "its folder was not moved");
    assert!(alive(&tool));
    // Once the run is over, serve starts.
    signal("-INT", run.id());
    let out = run.wait_with_output().expect("exits");
    assert!(String::from_utf8_lossy(&out.stdout).contains("Status: cancelled"));
    let mut again = Command::new(BIN)
        .arg("--home")
        .arg(&home)
        .args(["serve", "--listen", "127.0.0.1:0"])
        .stderr(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("serve");
    let up = (0..200).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        hangar_engine::authority::serving(&home).is_some()
    });
    signal("-TERM", again.id());
    let _ = again.wait();
    assert!(up, "once the run is over, serve starts");
}

/// A relative home (`--home home`, `HANGAR_HOME=home`) must not drop the script's result.json:
/// the child runs in another folder, so every path it gets is absolute.
#[test]
fn a_relative_home_keeps_the_scripts_result() {
    let (t, _home) = home_with_script(
        "#!/bin/sh\ncat > \"$HANGAR_RUN_DIR/result.json\" <<'JSON'\n{\"summary\":\"rel\",\"outcome\":\"ok\",\"findings\":[],\"action_items\":[{\"title\":\"keep me\",\"priority\":\"optional\",\"owner\":\"me\"}],\"drafts\":[]}\nJSON\n",
    );
    let by_flag = Command::new(BIN).current_dir(t.path()).args(["--home", "home", "run", "example-script"]).output().expect("run");
    let stdout = String::from_utf8_lossy(&by_flag.stdout);
    assert!(by_flag.status.success() && stdout.contains("keep me"), "{stdout}{}", String::from_utf8_lossy(&by_flag.stderr));
    let by_env = Command::new(BIN).current_dir(t.path()).env("HANGAR_HOME", "home").args(["run", "example-script"]).output().expect("run");
    let stdout = String::from_utf8_lossy(&by_env.stdout);
    assert!(by_env.status.success() && stdout.contains("keep me"), "{stdout}{}", String::from_utf8_lossy(&by_env.stderr));
}
