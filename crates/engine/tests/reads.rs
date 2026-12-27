//! `reads: granted` in the engine (#69): the plan a run's executor is given, what the recent runs read outside
//! their grants, the offer to grant it (exact, with Undo), the switch, and the gate on a tool that has not shown
//! it refuses a file no grant names.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::{Agent, CheckStatus, Reads};
use hangar_core::model::CheckResult;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::Store;
use serde_json::{Map, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

const SETTINGS: &str = "notifications: false\nclaude_binary: sh\nmin_free_disk_gb: 0\n";
const AUTO: &str = "name: Digest\nsteps:\n  - { title: Read the notes }\ncapabilities:\n  tools: [cat]\n  paths: { GRANTED: read }\n";

struct H {
    home: tempfile::TempDir,
    /// Where `outside` lives: in the owner's home folder, never in a temp folder or Hangar's home, which the report
    /// does not offer (review EF6). Removed when the test ends.
    _outside_root: tempfile::TempDir,
    /// A folder a run read that no grant names, with a file in it.
    outside: PathBuf,
    granted: PathBuf,
    e: Engine,
    exec: ScriptedExecutor,
}

fn harness(settings: &str) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    let outside_root = tempfile::Builder::new()
        .prefix(".hangar-reads-test-")
        .tempdir_in(std::env::var_os("HOME").expect("HOME"))
        .expect("a folder in the home");
    let outside = outside_root.path().join("elsewhere");
    let granted = r.join("granted");
    for d in [&outside, &granted] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    write(&outside, "notes.txt", "n");
    write(&granted, "g.txt", "g");
    write(r, "hangar.yaml", &format!("{SETTINGS}{settings}"));
    write(r, "automations/digest/automation.yaml", &AUTO.replace("GRANTED", &granted.display().to_string()));
    write(r, "automations/digest/notes.md", "n");
    let exec = ScriptedExecutor::new();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, _outside_root: outside_root, outside, granted, e, exec }
}

fn call(id: &str, name: &str, input: serde_json::Value) -> String {
    json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] } }).to_string()
}

fn failed(id: &str) -> String {
    json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "is_error": true, "content": "denied" }] } })
        .to_string()
}

/// One finished run whose transcript is `lines`.
async fn run(h: &H, lines: Vec<String>) -> String {
    h.exec.push_transcript(lines);
    h.exec.push_json(json!({ "summary": "s", "findings": [] }));
    let r = h.e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..60_000 {
        if h.e.store().get_run(&r.id).await.expect("run").status.is_terminal() && !h.e.is_active(&r.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    r.id
}

/// A path as a grant names it: `~/…` under the owner's home folder.
fn gname(p: &Path) -> String {
    hangar_engine::reads::grant_name(&real(p), &real(Path::new(&std::env::var("HOME").expect("HOME"))))
}

fn real(p: &Path) -> PathBuf {
    hangar_core::paths::real(p)
}

#[tokio::test]
async fn a_granted_home_gives_the_executor_a_read_plan_and_an_open_home_gives_none() {
    for (settings, granted) in [("", false), ("reads: granted\n", true)] {
        let h = harness(settings);
        run(&h, vec![]).await;
        let reads = h.exec.requests().remove(0).grants.reads;
        assert_eq!(reads.is_some(), granted, "{settings:?}");
        if let Some(plan) = reads {
            assert!(plan.extra.contains(&real(&h.home.path().join("automations/digest"))), "its automation folder: {plan:?}");
            assert!(!plan.system.is_empty());
        }
    }
}

#[tokio::test]
async fn the_report_lists_what_recent_runs_read_that_no_grant_covers() {
    let h = harness(&format!("secret_paths_extra: [{}/vault]\n", "VAULT"));
    let vault = h.home.path().join("vault");
    std::fs::create_dir_all(&vault).expect("mkdir");
    write(&vault, "key.txt", "k");
    // The setting names the vault by its real place.
    let settings = std::fs::read_to_string(h.home.path().join("hangar.yaml")).expect("read").replace("VAULT", "vault");
    drop(settings);
    let notes = h.outside.join("notes.txt");
    let again = h.outside.join("more.txt");
    write(&h.outside, "more.txt", "m");
    let ok = |n: &str, cmd: String| call(n, "Bash", json!({ "command": cmd }));
    run(
        &h,
        vec![
            ok("1", format!("cat {}", notes.display())),
            ok("2", format!("cat '{}' && ls {}", h.granted.join("g.txt").display(), h.home.path().join("nowhere").display())),
            call("3", "Read", json!({ "file_path": again.display().to_string() })),
            call("4", "Read", json!({ "file_path": notes.display().to_string(), "content": "never counted" })),
            failed("4"),
        ],
    )
    .await;
    run(&h, vec![ok("1", format!("grep x {}", notes.display()))]).await;
    let report = h.e.reads_report().await.expect("report");
    assert_eq!(report.reads, Reads::Open);
    let a = report.automations.iter().find(|a| a.id == "digest").expect("digest");
    assert_eq!(a.runs_looked_at, 2);
    let names: Vec<(&str, usize)> = a.outside.iter().map(|o| (o.path.as_str(), o.runs)).collect();
    // Named in two runs (the failed call does not count twice), once, and never what is granted or absent.
    let (n1, n2) = (gname(&notes), gname(&again));
    assert_eq!(names, [(n1.as_str(), 2), (n2.as_str(), 1)]);
    assert!(a.outside.iter().all(|o| !o.folder) && a.more == 0 && !report.caveat.is_empty());
}

#[tokio::test]
async fn a_failed_call_names_nothing_and_a_folder_swallows_the_files_in_it() {
    let h = harness("");
    let ok = |n: &str, cmd: String| call(n, "Bash", json!({ "command": cmd }));
    run(
        &h,
        vec![
            call("1", "Read", json!({ "file_path": h.outside.join("notes.txt").display().to_string() })),
            failed("1"),
            ok("2", format!("ls {}", h.outside.display())),
            ok("3", format!("cat {}/notes.txt", h.outside.display())),
        ],
    )
    .await;
    let report = h.e.reads_report().await.expect("report");
    let a = report.automations.iter().find(|a| a.id == "digest").expect("digest");
    assert_eq!(a.outside.len(), 1, "{a:?}");
    assert!(a.outside[0].folder && a.outside[0].path.ends_with("elsewhere"), "the folder, not the file inside it: {:?}", a.outside);
}

#[tokio::test]
async fn the_offer_writes_exactly_the_lines_shown_and_undo_takes_exactly_them_out() {
    let h = harness("");
    let notes_abs = real(&h.outside.join("notes.txt")).display().to_string();
    let notes = gname(&h.outside.join("notes.txt"));
    run(&h, vec![call("1", "Bash", json!({ "command": format!("cat {notes_abs}") }))]).await;
    let file = h.home.path().join("automations/digest/automation.yaml");
    let before = std::fs::read_to_string(&file).expect("read");
    // A path nothing offered is refused, and so is an empty list.
    assert!(matches!(h.e.add_read_grants("digest", &["/etc/passwd".into()], true, None).await, Err(EngineError::Invalid(_))));
    assert!(matches!(h.e.add_read_grants("digest", &[], true, None).await, Err(EngineError::Invalid(_))));
    assert!(matches!(h.e.add_read_grants("nope", std::slice::from_ref(&notes), true, None).await, Err(EngineError::NotFound(_))));
    // The preview writes nothing.
    let (diff, rel, audit) = h.e.add_read_grants("digest", std::slice::from_ref(&notes), true, None).await.expect("preview");
    assert_eq!(std::fs::read_to_string(&file).expect("read"), before);
    assert!(diff.contains(&format!("{notes}: read")) && rel.ends_with("automation.yaml") && audit.is_none(), "{diff}");
    // A change that is not the one shown is refused.
    let seen = hangar_core::seen::change(&rel, &diff);
    assert!(matches!(
        h.e.add_read_grants("digest", std::slice::from_ref(&notes), false, Some("not it")).await,
        Err(EngineError::Conflict(_))
    ));
    let (_, _, audit) = h.e.add_read_grants("digest", std::slice::from_ref(&notes), false, Some(&seen)).await.expect("granted");
    let audit = audit.expect("an audit row, so Undo has something to name");
    let after = std::fs::read_to_string(&file).expect("read");
    assert!(after.contains(&format!("{notes}: read")), "{after}");
    assert!(h.e.registry().resolve("digest").expect("loads").automation.spec.capabilities.paths.contains_key(&notes));
    // Granted, it is no longer outside, and a second grant of it is refused.
    let a = h.e.reads_report().await.expect("report").automations.remove(0);
    assert!(a.outside.is_empty(), "{a:?}");
    // Undo: once, and only the lines that change wrote.
    h.e.undo_read_grants("digest", &audit).await.expect("undone");
    assert_eq!(std::fs::read_to_string(&file).expect("read"), before, "back to the byte");
    assert!(matches!(h.e.undo_read_grants("digest", &audit).await, Err(EngineError::Conflict(_))), "once");
    assert!(matches!(h.e.undo_read_grants("digest", "nonesuch").await, Err(EngineError::NotFound(_))));
    // An edit by hand after the change is the owner's: Undo does not touch it.
    let (_, _, audit) = h.e.add_read_grants("digest", std::slice::from_ref(&notes), false, None).await.expect("again");
    let hand = std::fs::read_to_string(&file).expect("read").replace(&format!("{notes}: read"), &format!("{notes}: write"));
    std::fs::write(&file, hand).expect("edit");
    assert!(matches!(h.e.undo_read_grants("digest", &audit.expect("audit")).await, Err(EngineError::Conflict(_))));
}

#[test]
fn a_grant_that_is_already_there_is_never_written_twice() {
    let text = "name: A\ncapabilities:\n  paths: { /a: read }\n";
    let err = hangar_engine::reads::with_grants(text, &["/a".into()], "a.yaml").expect_err("already");
    assert!(matches!(err, EngineError::Conflict(m) if m.contains("already granted")));
    let ok = hangar_engine::reads::with_grants(text, &["/b".into(), "/c d".into()], "a.yaml").expect("added");
    assert!(ok.contains("/b: read") && ok.contains("\"/c d\": read"), "{ok}");
    assert!(hangar_engine::reads::with_grants("name: A\n", &["/b".into()], "a.yaml").is_ok(), "a file with no capabilities gets them");
    assert_eq!(hangar_engine::reads::grant_name(Path::new("/h/x/y"), Path::new("/h")), "~/x/y");
    assert_eq!(hangar_engine::reads::grant_name(Path::new("/h"), Path::new("/h")), "/h", "the home itself is named as it is");
    assert_eq!(hangar_engine::reads::grant_name(Path::new("/o/x"), Path::new("")), "/o/x");
}

#[tokio::test]
async fn the_switch_shows_who_loses_what_writes_one_line_and_open_puts_the_file_back() {
    let h = harness("");
    let notes = real(&h.outside.join("notes.txt"));
    run(&h, vec![call("1", "Bash", json!({ "command": format!("cat {}", notes.display()) }))]).await;
    let settings = h.home.path().join("hangar.yaml");
    let before = std::fs::read_to_string(&settings).expect("read");
    let p = h.e.reads_switch_preview(Reads::Granted).await.expect("preview");
    assert_eq!((p.from, p.to), (Reads::Open, Reads::Granted));
    assert!(p.diff.contains("+ reads: granted"), "{}", p.diff);
    assert_eq!(p.would_lose.len(), 1);
    assert_eq!(p.would_lose[0].id, "digest");
    assert!(p.would_lose[0].outside.iter().any(|o| o.path.ends_with("notes.txt")));
    assert!(p.blocked_tools.iter().any(|t| t.id == "claude"), "an unverified tool cannot run on it yet: {:?}", p.blocked_tools);
    // Nothing is written on a preview, or on a change that is not the one shown.
    assert_eq!(std::fs::read_to_string(&settings).expect("read"), before);
    assert!(matches!(h.e.set_reads(Reads::Granted, None).await, Err(EngineError::Conflict(_))));
    assert!(matches!(h.e.set_reads(Reads::Granted, Some("no")).await, Err(EngineError::Conflict(_))));
    h.e.set_reads(Reads::Granted, Some(&p.seen)).await.expect("switched");
    assert_eq!(std::fs::read_to_string(&settings).expect("read"), format!("{before}reads: granted\n"));
    assert_eq!(h.e.registry().settings.reads, Reads::Granted);
    // Going back is not a widening of strictness: no one loses anything, and the file is what it was.
    let back = h.e.reads_switch_preview(Reads::Open).await.expect("preview");
    assert!(back.would_lose.is_empty() && back.blocked_tools.is_empty() && back.named_once.is_empty());
    h.e.set_reads(Reads::Open, Some(&back.seen)).await.expect("back");
    assert_eq!(std::fs::read_to_string(&settings).expect("read"), before);
}

#[tokio::test]
async fn a_tool_that_has_not_shown_it_refuses_an_ungranted_file_is_blocked_on_granted_and_only_there() {
    for (extra, blocked) in [("", false), ("reads: granted\n", true)] {
        let t = tempfile::tempdir().expect("tempdir");
        write(t.path(), "hangar.yaml", &format!("{}{extra}", common::desktop_yaml(t.path(), false)));
        write(t.path(), "automations/a/automation.yaml", "name: A\n");
        let e = Engine::builder(t.path())
            .store(Store::in_memory().expect("store"))
            .notifier(Arc::new(RecordingNotifier::default()))
            .build()
            .expect("engine");
        common::verified_claude(&e, None).await;
        // U8: a helper call (Talk, Fix, Derive: `agent_ready`) is never held back by it; a run (`agent_preflight`) is.
        assert!(e.agent_ready(Agent::Claude).await.iter().all(|c| c.id != "agent:reads"), "helpers keep running");
        let reg = e.registry();
        let r = reg.resolve("a").expect("loads");
        let pre = e.agent_preflight(&r, &r.executor).await;
        // EF9: what the pages show as ready (the Run with picker, the default tool's row) is what a run does.
        let shown = e.agent_ready_for_runs(Agent::Claude).await;
        assert_eq!(shown.iter().any(|c| c.id == "agent:reads"), blocked, "{shown:?}");
        let app = e.health_all().await.into_iter().find(|r| r.subject == "app").expect("the app's report");
        let row = app.checks.iter().find(|c| c.label.starts_with("Default AI tool")).expect("the default tool's row");
        assert_eq!(row.status == CheckStatus::Warn, blocked, "{row:?}");
        let reads = pre.iter().find(|c| c.id == "agent:reads");
        assert_eq!(reads.is_some(), blocked, "{pre:?}");
        if let Some(c) = reads {
            assert!(c.status == CheckStatus::Fail && c.detail.contains("has not run on this version"), "{c:?}");
        }
        // The AI tools page says the same: blocked on granted, ready on open.
        let status = e.agent_statuses(false).await.into_iter().find(|s| s.id == Agent::Claude).expect("claude");
        assert_eq!(status.status == "blocked", blocked, "{:?}", (status.status, status.problem));
        // Once the line passed for this version, the home may run it.
        let mut v = e.agent_verification(Agent::Claude).await.expect("verified");
        v.checks.push(CheckResult {
            id: hangar_confine::probe::READS_GRANTED_CHECK.into(),
            category: "reads".into(),
            label: "x".into(),
            status: CheckStatus::Pass,
            detail: "refused 3 files".into(),
            remedy: None,
        });
        e.save_agent_verification(&v).await.expect("saved");
        assert!(e.agent_preflight(&r, &r.executor).await.iter().all(|c| c.id != "agent:reads"));
        assert_eq!(e.agent_statuses(false).await.into_iter().find(|s| s.id == Agent::Claude).expect("claude").status, "ready");
        let report = e.reads_report().await.expect("report");
        assert!(report.tools.iter().any(|t| t.id == "claude" && t.verified), "{:?}", report.tools);
    }
}

/// U1 (the whole path): a tool whose calls and results carry no ids, one result of which is an error, still has
/// its other calls counted.
#[tokio::test]
async fn one_error_result_without_ids_does_not_hide_what_the_other_calls_read() {
    let h = harness("");
    let notes = real(&h.outside.join("notes.txt")).display().to_string();
    let missing = h.home.path().join("nowhere.txt").display().to_string();
    let bare = |name: &str, input: serde_json::Value| {
        json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "name": name, "input": input }] } }).to_string()
    };
    let result = |error: bool| {
        json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "is_error": error, "content": "x" }] } }).to_string()
    };
    run(&h, vec![bare("Read", json!({ "path": notes })), result(false), bare("Read", json!({ "path": missing })), result(true)]).await;
    let a = h.e.reads_report().await.expect("report").automations.remove(0);
    assert_eq!(a.outside.len(), 1, "{a:?}");
    assert_eq!(a.outside[0].path, gname(Path::new(&notes)));
}

/// U2: nothing too wide is offered after an `ls`, and nothing too wide can be granted by naming it.
#[tokio::test]
async fn a_listing_of_the_root_the_home_or_a_top_level_folder_offers_nothing_and_cannot_be_granted() {
    let h = harness("");
    let home = std::env::var("HOME").expect("HOME");
    let top = if cfg!(target_os = "macos") { "/Users" } else { "/home" };
    run(&h, vec![call("1", "Bash", json!({ "command": format!("ls / {home} ~ {top} /opt /etc /usr/bin") }))]).await;
    let a = h.e.reads_report().await.expect("report").automations.remove(0);
    assert!(a.outside.is_empty(), "nothing is offered: {a:?}");
    for wide in ["/", "/opt", top, home.as_str(), "~", "/usr", "/etc", "/usr/bin", "relative/path"] {
        let e = h.e.add_read_grants("digest", &[wide.to_string()], true, None).await.expect_err(wide);
        assert!(matches!(e, EngineError::Invalid(_)), "{wide}: {e:?}");
    }
}

/// U6: an automation with no run to look at is said to have none, and the switch names it.
#[tokio::test]
async fn an_automation_with_no_runs_is_reported_as_unknown_and_the_switch_names_it() {
    let h = harness("");
    let report = h.e.reads_report().await.expect("report");
    assert_eq!(report.automations[0].runs_looked_at, 0);
    let p = h.e.reads_switch_preview(Reads::Granted).await.expect("preview");
    assert_eq!(p.no_runs, ["digest"]);
    run(&h, vec![]).await;
    assert!(h.e.reads_switch_preview(Reads::Granted).await.expect("preview").no_runs.is_empty(), "once it has a run");
    assert!(h.e.reads_switch_preview(Reads::Open).await.expect("back").no_runs.is_empty(), "going back asks nothing");
}

/// CF1: every Verify safety call starts with the temp variables a real run has, pointing into its own workspace; a call
/// that keeps the owner's temp folder reads one Antigravity's sandbox always opens, and the reads line failed on a stock
/// Mac. (Written against the old `env: Default::default()`, where every request had an empty environment.)
#[tokio::test]
async fn every_verify_call_has_the_temp_environment_of_a_real_run() {
    let t = tempfile::tempdir().expect("tempdir");
    let bin = common::tool_printing(&t.path().join("standin-tool"), "standin 1.0.0");
    write(t.path(), "hangar.yaml", &format!("notifications: false\nclaude_binary: {}\n", bin.display()));
    let exec = ScriptedExecutor::new();
    let e = Engine::builder(t.path())
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    let _ = e.verify_agent(Agent::Claude).await;
    let requests = exec.requests();
    assert!(requests.len() >= 5, "the probe makes many calls: {}", requests.len());
    for r in &requests {
        for k in ["TMPDIR", "TMP", "TEMP"] {
            assert_eq!(
                r.env.get(k).map(String::as_str),
                Some(r.workdir.join(".tmp").to_str().expect("utf8")),
                "{k} in {}",
                r.workdir.display()
            );
        }
    }
}

/// EF8: a run whose transcript is gone is counted apart, never as "no runs" or as one that read nothing.
#[tokio::test]
async fn a_run_whose_transcript_cannot_be_read_is_counted_apart() {
    let h = harness("");
    let id = run(&h, vec![]).await;
    std::fs::remove_file(h.home.path().join("runs").join(&id).join("transcript.jsonl")).expect("removed");
    let a = h.e.reads_report().await.expect("report").automations.remove(0);
    assert_eq!((a.runs_looked_at, a.unreadable), (0, 1), "{a:?}");
    run(&h, vec![]).await;
    let a = h.e.reads_report().await.expect("report").automations.remove(0);
    assert_eq!((a.runs_looked_at, a.unreadable), (1, 1), "{a:?}");
}

/// A name in a run's commands can come from text the run read: a path in the owner's own folders is offered only once
/// two runs named it, and shown apart until then.
#[tokio::test]
async fn a_path_in_the_owners_own_folders_that_one_run_named_is_not_offered() {
    let h = harness("");
    let reg = h.e.registry();
    let r = reg.resolve("digest").expect("digest");
    let owner = Path::new("/Users/fakeowner");
    let run = |paths: &[&str]| Arc::new(paths.iter().map(PathBuf::from).collect::<std::collections::BTreeSet<_>>());
    let runs = [
        run(&["/Users/fakeowner/Documents/taxes", "/Users/fakeowner/code/tool", "/Users/fakeowner/Downloads/a.pdf"]),
        run(&["/Users/fakeowner/code/tool", "/Users/fakeowner/Downloads/a.pdf"]),
        run(&["/Users/fakeowner/Desktop/once.txt"]),
    ];
    let a = hangar_engine::reads::outside_of(&reg, &r, &runs, owner, std::ffi::OsStr::new(""), &|_| true);
    let offered: Vec<&str> = a.outside.iter().map(|o| o.path.as_str()).collect();
    assert_eq!(offered, ["~/Downloads/a.pdf", "~/code/tool"], "named by two runs: offered");
    let once: Vec<&str> = a.named_once.iter().map(|o| o.path.as_str()).collect();
    assert_eq!(once, ["~/Desktop/once.txt", "~/Documents/taxes"], "named by one run: shown apart, never offered");
    // It cannot be granted through the call either: only what the report offers can be.
    let e = h.e.add_read_grants("digest", &["~/Documents/taxes".to_string()], true, None).await.expect_err("not offered");
    assert!(matches!(e, EngineError::Invalid(_)));
}

/// #88: the switch lists the paths one run named apart from what would be lost, and only for the move to granted; an
/// automation whose only reads are such paths loses nothing, yet is listed.
#[test]
fn the_switch_lists_paths_named_in_one_run_apart_from_what_would_be_lost() {
    use hangar_engine::reads::{AutomationReads, OutsideRead};
    let read = |path: &str, runs| OutsideRead { path: path.into(), folder: false, runs };
    let one = |id: &str, outside: Vec<OutsideRead>, named_once: Vec<OutsideRead>| AutomationReads {
        id: id.into(),
        name: id.into(),
        runs_looked_at: 3,
        unreadable: 0,
        outside,
        more: 0,
        stays_denied: vec![],
        named_once,
    };
    let all = [
        one("grants-only", vec![read("~/code/tool", 2)], vec![]),
        one("both", vec![read("~/work/shared", 2)], vec![read("~/Downloads/notes.md", 1)]),
        one("once-only", vec![], vec![read("~/Desktop/a.txt", 1), read("~/Documents/b", 1)]),
    ];
    let listed = hangar_engine::reads::with_named_once(&all);
    let ids: Vec<&str> = listed.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["both", "once-only"], "an automation with nothing named once is not listed");
}
