//! Drafts only for its own actions (#23): Health warns when an automation's
//! default lets it draft for actions it never names; Tighten, on the owner's
//! click, sets the default to `never` and names what they keep, with the
//! file's hash as previewed, and only ever narrows.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::{CheckStatus, Policy};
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

const ACTIONS: &str = "reply:\n  name: Reply\n  type: manual\ncomment:\n  name: Comment\n  type: manual\nnote:\n  name: Note\n  type: manual\npost:\n  name: Post\n  type: manual\n";
const TRIAGE: &str = "name: Triage\nsteps:\n  - { title: Read, instructions: \"Propose a `note` when unsure.\" }\npermissions: { default: approve, reply: auto }  # mine\nlifecycle: single\n";
const FILE: &str = "automations/triage/automation.yaml";

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
}

fn harness(def: &str) -> H {
    harness_with(def, &[])
}

fn harness_with(def: &str, files: &[(&str, &str)]) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    for (rel, text) in files {
        write(r, rel, text);
    }
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "actions.yaml", ACTIONS);
    write(r, FILE, def);
    let exec = ScriptedExecutor::new();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, exec }
}

/// One finished run that drafts for each of `actions`; its id.
async fn run(h: &H, actions: &[&str]) -> String {
    let drafts: Vec<_> = actions.iter().map(|a| json!({ "action": a, "body": "b" })).collect();
    h.exec.push_json(json!({ "summary": "s", "drafts": drafts }));
    let r = h.e.start_run("triage", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..400 {
        let x = h.e.store().get_run(&r.id).await.expect("run");
        if x.status.is_terminal() && !h.e.is_active(&r.id) {
            return r.id;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the run did not finish");
}

fn text(h: &H) -> String {
    std::fs::read_to_string(h.home.path().join(FILE)).expect("read")
}

async fn scope_health(h: &H) -> (CheckStatus, String) {
    let report = h.e.automation_health("triage").await;
    let c = report.checks.iter().find(|c| c.id == "permissions:scope").expect("the check");
    (c.status, c.detail.clone())
}

#[tokio::test]
async fn health_names_the_unnamed_actions_and_tighten_keeps_what_runs_used_or_steps_name() {
    let h = harness(TRIAGE);
    let (status, detail) = scope_health(&h).await;
    assert_eq!(status, CheckStatus::Warn);
    assert_eq!(detail, "default approve: it may also draft comment, note and post, which its permissions never name");

    // No runs yet: nothing to judge from, so Tighten is not offered.
    let v = h.e.action_scope("triage").await.expect("view");
    assert!(!v.offered && v.why_not.as_deref().is_some_and(|w| w.contains("no runs")), "{:?}", v.why_not);
    assert!(matches!(h.e.tighten("triage", &[], None, true).await, Err(EngineError::Conflict(_))));
    assert_eq!(v.write, "permissions:\n  default: never\n  reply: auto\n  note: approve", "the line to write keeps what its steps name");

    run(&h, &["comment", "reply"]).await;
    let v = h.e.action_scope("triage").await.expect("view");
    assert!(v.offered, "{:?}", v.why_not);
    let by: Vec<(&str, u32, Option<&str>, bool)> =
        v.actions.iter().map(|a| (a.id.as_str(), a.used, a.named_in.as_deref(), a.keep)).collect();
    assert_eq!(by, [("comment", 1, None, true), ("note", 0, Some("steps"), true), ("post", 0, None, false)]);
    assert_eq!(v.named.iter().map(|n| (n.id.as_str(), n.policy)).collect::<Vec<_>>(), [("reply", Policy::Auto)]);
    assert_eq!(v.file, FILE);

    // The preview writes nothing; the apply needs its hash.
    let keep = vec!["note".to_string(), "comment".to_string()];
    let before = text(&h);
    let p = h.e.tighten("triage", &keep, None, true).await.expect("preview");
    assert_eq!(text(&h), before);
    assert_eq!(p.keep, ["comment", "note"], "sorted, as applied");
    assert_eq!(
        p.diff,
        "- permissions: { default: approve, reply: auto }  # mine\n+ permissions:  # mine\n+   default: never\n+   reply: auto\n+   comment: approve\n+   note: approve"
    );
    assert!(matches!(h.e.tighten("triage", &keep, None, false).await, Err(EngineError::Invalid(_))), "no hash");
    let more = vec!["comment".to_string(), "note".to_string(), "post".to_string()];
    assert!(
        matches!(h.e.tighten("triage", &more, Some(&p.hash), false).await, Err(EngineError::Conflict(_))),
        "another list than the one previewed"
    );
    assert!(matches!(h.e.tighten("triage", &keep, Some("0"), false).await, Err(EngineError::Conflict(_))));
    assert_eq!(text(&h), before, "a wrong hash writes nothing");

    h.e.tighten("triage", &keep, Some(&p.hash), false).await.expect("tightened");
    let perms = h.e.registry().automations["triage"].spec.permissions.clone();
    assert_eq!(perms.default, Policy::Never);
    assert_eq!(
        (perms.policy_for("reply"), perms.policy_for("comment"), perms.policy_for("note"), perms.policy_for("post")),
        (Policy::Auto, Policy::Approve, Policy::Approve, Policy::Never)
    );
    assert_eq!(scope_health(&h).await, (CheckStatus::Pass, "only the actions its permissions name".to_string()));
    let audit = h.e.store().list_audit(Default::default()).await.expect("audit");
    let entry = audit.iter().find(|a| a.action == "definition.tightened").expect("audited");
    assert_eq!(entry.subject, "automation:triage");
    assert_eq!(entry.detail["kept"], json!(["comment", "note"]));
    assert_eq!(entry.detail["dropped"], json!(["post"]));
    let history = h.e.history("automation:triage", None).await.expect("history");
    assert_eq!(history.rows[0].what, "Default approve → never; kept: comment, note");

    // Now drafts for `post`, or for no action at all, are refused and counted
    // where the owner looks; the link goes to the newest refusal, whichever action.
    run(&h, &["zzz"]).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    let newest = run(&h, &["post", "reply"]).await;
    let v = h.e.action_scope("triage").await.expect("view");
    assert!(v.actions.is_empty() && !v.offered);
    assert_eq!(v.refused, 2);
    assert_eq!(v.last_refused_run.as_deref(), Some(newest.as_str()));
    // Nothing left to tighten.
    assert!(matches!(h.e.tighten("triage", &[], None, true).await, Err(EngineError::Conflict(_))));
}

#[tokio::test]
async fn the_file_changed_since_the_preview_writes_nothing() {
    let h = harness(TRIAGE);
    run(&h, &["comment"]).await;
    let p = h.e.tighten("triage", &["comment".into()], None, true).await.expect("preview");
    let changed = TRIAGE.replace("name: Triage", "name: Triage of issues");
    write(h.home.path(), FILE, &changed);
    let err = h.e.tighten("triage", &["comment".into()], Some(&p.hash), false).await.expect_err("stale");
    assert!(matches!(&err, EngineError::Conflict(m) if m.contains("changed since")), "{err}");
    assert_eq!(text(&h), changed);
}

#[tokio::test]
async fn only_unnamed_actions_can_be_kept_and_forms_it_cannot_edit_are_refused() {
    let h = harness(TRIAGE);
    run(&h, &["comment"]).await;
    for bad in ["reply", "nope"] {
        assert!(matches!(h.e.tighten("triage", &[bad.into()], None, true).await, Err(EngineError::Invalid(_))), "{bad}");
    }
    let multi = "name: Triage\npermissions: { default: approve,\n  reply: auto }\nlifecycle: single\n";
    let h = harness(multi);
    run(&h, &["comment"]).await;
    let err = h.e.tighten("triage", &["comment".into()], None, true).await.expect_err("refused");
    assert!(matches!(&err, EngineError::Invalid(m) if m.contains(FILE) && m.contains("several lines")), "{err}");
    assert_eq!(text(&h), multi);
    // The block to write by hand is still there for the owner.
    assert!(h.e.action_scope("triage").await.expect("view").write.starts_with("permissions:\n  default: never\n  reply: auto"));
}

#[tokio::test]
async fn under_auto_the_warning_says_it_could_act_without_you() {
    let h = harness("name: Triage\npermissions: { default: auto }\nlifecycle: single\n");
    let (status, detail) = scope_health(&h).await;
    assert_eq!(status, CheckStatus::Warn);
    assert!(detail.starts_with("default auto: a run could carry out comment, note, post and reply without you"), "{detail}");
    // What it keeps never goes out on its own: a run it drafted may have been steered.
    run(&h, &["comment"]).await;
    let v = h.e.action_scope("triage").await.expect("view");
    assert_eq!(v.kept_policy, Policy::Approve);
    let p = h.e.tighten("triage", &["comment".into()], None, true).await.expect("preview");
    h.e.tighten("triage", &["comment".into()], Some(&p.hash), false).await.expect("tightened");
    assert_eq!(h.e.registry().automations["triage"].spec.permissions.policy_for("comment"), Policy::Approve);
    let h = harness("name: Triage\npermissions: { default: approve, reply: auto, comment: approve, note: never, post: approve }\n");
    assert_eq!(scope_health(&h).await, (CheckStatus::Pass, "its permissions name every action".to_string()));
    assert!(h.e.action_scope("triage").await.expect("view").why_not.is_some_and(|w| w.contains("every action")));
}

#[tokio::test]
async fn actions_its_runbook_finding_rules_or_skills_name_are_kept() {
    let def = "name: Triage\nrunbook: runbook.md\npermissions: { default: approve }\non_finding:\n  - { when: a bug, then: \"draft a `comment`\" }\nlifecycle: single\n";
    let h = harness_with(
        def,
        &[
            ("automations/triage/runbook.md", "# Runbook\n\nWhen in doubt, a `post`.\n"),
            (
                "automations/triage/skills/notes/SKILL.md",
                "---\nname: Notes\ndescription: How to note.\n---\nPropose a `note`. Never a reply.\n",
            ),
        ],
    );
    run(&h, &[]).await;
    let v = h.e.action_scope("triage").await.expect("view");
    let by: Vec<(&str, Option<&str>)> = v.actions.iter().map(|a| (a.id.as_str(), a.named_in.as_deref())).collect();
    assert_eq!(by, [("comment", Some("on_finding")), ("note", Some("skill notes")), ("post", Some("runbook")), ("reply", None)]);
}

#[test]
fn a_home_without_actions_names_nothing_and_says_so() {
    let t = tempfile::tempdir().expect("tempdir");
    write(t.path(), FILE, "name: Triage\npermissions: { default: auto }\n");
    let reg = hangar_core::Registry::load(t.path());
    let c = hangar_engine::health::scope_check(&reg.automations["triage"].spec.permissions, &reg);
    assert_eq!(
        (c.status, c.detail.as_str()),
        (CheckStatus::Pass, "no actions are defined yet; an action added later is covered by its default")
    );
}

#[tokio::test]
async fn a_windows_saved_file_is_tightened_and_keeps_its_endings() {
    let h = harness(&TRIAGE.replace('\n', "\r\n"));
    run(&h, &["comment"]).await;
    let p = h.e.tighten("triage", &["comment".into()], None, true).await.expect("preview");
    h.e.tighten("triage", &["comment".into()], Some(&p.hash), false).await.expect("tightened");
    let t = text(&h);
    assert!(t.contains("permissions:  # mine\r\n  default: never\r\n  reply: auto\r\n  comment: approve\r\n"), "{t:?}");
    assert_eq!(t.matches('\n').count(), t.matches("\r\n").count(), "every line keeps \\r\\n");
}
