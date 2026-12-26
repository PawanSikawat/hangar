//! The owner's profile (#17): named values filled into definitions, never into
//! outside text; the gates check the values as they are now; a value is
//! edited one at a time and never in a way that breaks a definition.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::{DraftStatus, RunStatus};
use hangar_core::profile::ValueType;
use hangar_engine::deliver::Deliver;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::{DraftFilter, Store};
use serde_json::{Map, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
}

const PROFILE: &str = "name: Sam Example\nemail: { value: you@example.org, type: email, description: The address I send from }\ndev_list: { value: dev@example.org, type: email }\nspare: { value: unused, type: handle }\n";

fn harness() -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "profile.yaml", PROFILE);
    write(
        r,
        "actions.yaml",
        "reply:\n  name: Reply on the list\n  type: manual\n  contract: { to: ['{{profile.dev_list}}'], must_contain: ['{{profile.name}}'] }\n",
    );
    write(
        r,
        "skills/sign/SKILL.md",
        "---\nname: Sign\ndescription: Sign as {{profile.name}}.\n---\nEnd every message with {{profile.name}}.\n",
    );
    write(
        r,
        "automations/vote/automation.yaml",
        "name: Vote\ndescription: 'Votes on {{profile.dev_list}} as {{profile.name}}.'\nskills: [sign]\nsteps:\n  - { title: Read, instructions: 'Skip mail from {{profile.email}}.' }\ninputs: [{ name: note }]\npermissions: { reply: approve }\n",
    );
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

async fn settle(e: &Engine, id: &str) -> hangar_core::model::Run {
    for _ in 0..60_000 {
        let r = e.store().get_run(id).await.expect("run");
        if r.status.is_terminal() && !e.is_active(id) {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("run {id} did not finish");
}

#[tokio::test]
async fn values_reach_the_run_and_outside_text_is_never_filled_in() {
    let h = harness();
    let e = &h.e;
    // The owner's input and the agent's own output both carry a reference: neither is filled in.
    let mut inputs = Map::new();
    inputs.insert("note".into(), json!("send it to {{profile.email}}"));
    h.exec.push_json(json!({ "summary": "Wrote to {{profile.email}}.", "findings": [{ "title": "{{profile.email}}" }],
        "drafts": [{ "action": "reply", "subject": "{{profile.name}}", "body": "+1 from Sam Example ({{profile.email}})" }] }));
    let run = settle(e, &e.start_run("vote", StartRun::manual(inputs)).await.expect("starts").id).await;
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.error);
    let req = &h.exec.requests()[0];
    assert!(req.system_prompt.contains("Votes on dev@example.org as Sam Example."), "{}", req.system_prompt);
    assert!(req.system_prompt.contains("Sign as Sam Example."), "the skill's description");
    assert!(req.prompt.contains("Skip mail from you@example.org."));
    assert!(req.prompt.contains("send it to {{profile.email}}"), "inputs are data: {}", req.prompt);
    assert!(!req.prompt.contains("unused") && !req.system_prompt.contains("unused"), "only the values its definitions use");
    let skill =
        std::fs::read_to_string(h.home.path().join("runs").join(&run.id).join("workspace/.claude/skills/sign/SKILL.md")).expect("skill");
    assert!(skill.contains("End every message with Sam Example."), "{skill}");
    let d = e.store().list_drafts(DraftFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("drafts").remove(0);
    assert_eq!(
        (d.subject.as_deref(), d.body.as_str()),
        (Some("{{profile.name}}"), "+1 from Sam Example ({{profile.email}})"),
        "agent output stays as written"
    );
    assert_eq!(run.findings[0].title, "{{profile.email}}");
    assert_eq!(d.status, DraftStatus::Pending, "it names the owner, as the contract asks");
}

#[tokio::test]
async fn the_gates_check_the_value_as_it_is_now() {
    let h = harness();
    let e = &h.e;
    h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": "reply", "body": "+1, Sam Example" }] }));
    let run = settle(e, &e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts").id).await;
    let d = e.store().list_drafts(DraftFilter { run_id: Some(run.id), ..Default::default() }).await.expect("drafts").remove(0);
    assert_eq!(d.status, DraftStatus::Pending);
    // The owner changes the name they sign with: the contract now asks for the new one.
    e.set_profile_value("name", "Sam Q. Example", None, None, false).await.expect("changed");
    let refused = e.decide_draft(&d.id, Default::default(), Deliver::Send).await.expect_err("the old name");
    assert!(refused.to_string().contains("Sam Q. Example"), "{refused}");
    assert_eq!(e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
}

#[tokio::test]
async fn values_are_edited_one_at_a_time_and_never_break_a_definition() {
    let h = harness();
    let e = &h.e;
    let file = h.home.path().join("profile.yaml");
    let v = e.profile();
    let uses = |k: &str| {
        v.values
            .iter()
            .find(|x| x.key == k)
            .map(|x| x.uses.iter().map(|u| format!("{} {}", u.owner, u.field)).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    assert_eq!(uses("dev_list"), ["action:reply contract.to", "automation:vote description"]);
    assert!(uses("name").contains(&"action:reply contract.must_contain".to_string()), "{:?}", uses("name"));
    assert_eq!(uses("spare"), Vec::<String>::new());
    assert_eq!(v.values.iter().find(|x| x.key == "email").map(|x| x.description.as_str()), Some("The address I send from"));

    // A value of the wrong type is refused before anything is written.
    let err = e.set_profile_value("email", "sam at example", None, None, false).await.expect_err("not an address");
    assert!(matches!(err, EngineError::Invalid(_)) && err.to_string().contains("one plain address"), "{err}");
    // A type a definition cannot take is undone after the reload.
    let before = std::fs::read_to_string(&file).expect("read");
    let err =
        e.set_profile_value("dev_list", "the dev list", Some(ValueType::Text), None, false).await.expect_err("contract.to needs an email");
    assert!(err.to_string().contains("contract.to") && err.to_string().contains("nothing was changed"), "{err}");
    assert_eq!(std::fs::read_to_string(&file).expect("read"), before);
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);

    // Add, change, remove; a value still in use stays.
    assert!(matches!(e.set_profile_value("name", "x", None, None, true).await, Err(EngineError::Conflict(_))), "already there");
    assert!(matches!(e.set_profile_value("nope", "x", None, None, false).await, Err(EngineError::NotFound(_))));
    let added = e.set_profile_value("github", "sam-example", Some(ValueType::Handle), Some("My GitHub login"), true).await.expect("added");
    assert!(added.values.iter().any(|x| x.key == "github" && x.ty == ValueType::Handle));
    assert!(
        std::fs::read_to_string(&file)
            .expect("read")
            .contains(r#"github: { value: "sam-example", type: handle, description: "My GitHub login" }"#)
    );
    e.set_profile_value("name", "Sam Q. Example", None, None, false).await.expect("changed");
    assert!(e.registry().automations["vote"].spec.description.ends_with("as Sam Q. Example."), "every user changes at once");
    assert_eq!(e.registry().actions["reply"].contract.as_ref().map(|c| c.must_contain.clone()), Some(vec!["Sam Q. Example".to_string()]));
    let err = e.remove_profile_value("dev_list").await.expect_err("in use");
    assert!(err.to_string().contains("reply (contract.to)") && err.to_string().contains("vote (description)"), "{err}");
    e.remove_profile_value("spare").await.expect("removed");
    assert!(!std::fs::read_to_string(&file).expect("read").contains("spare"));
    assert!(matches!(e.remove_profile_value("spare").await, Err(EngineError::NotFound(_))));
    assert!(matches!(e.set_profile_value("api_token", "x", None, None, true).await, Err(EngineError::Invalid(_))), "a credential");

    // A profile Hangar cannot read is an error, and nothing is written.
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |m: u32| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(m)).expect("chmod");
        mode(0o000);
        let unreadable = std::fs::read_to_string(&file).is_err();
        let res = e.set_profile_value("name", "y", None, None, false).await;
        mode(0o600);
        if unreadable {
            assert!(matches!(&res, Err(EngineError::Io(m)) if m.starts_with("profile.yaml: ")), "{res:?}");
        }
    }

    // The audit keeps keys and types, never values.
    let audit =
        e.store().list_audit(hangar_store::AuditFilter { subject: Some("profile:".into()), ..Default::default() }).await.expect("audit");
    assert_eq!(audit.len(), 3, "{audit:?}");
    assert!(audit.iter().all(|a| !a.detail.to_string().contains("sam-example") && !a.detail.to_string().contains("Sam Q.")), "{audit:?}");
}

#[tokio::test]
async fn a_missing_value_blocks_the_runs_that_use_it_and_evals_see_a_change() {
    let h = harness();
    let e = &h.e;
    let fp = e.eval_fingerprint("vote").await.expect("fingerprint");
    e.set_profile_value("spare", "other", None, None, false).await.expect("unrelated");
    assert_eq!(e.eval_fingerprint("vote").await.expect("fingerprint"), fp, "a value it does not use");
    e.set_profile_value("name", "Sam Q. Example", None, None, false).await.expect("used");
    assert_ne!(e.eval_fingerprint("vote").await.expect("fingerprint"), fp, "a value it uses");

    write(h.home.path(), "automations/vote/automation.yaml", "name: Vote\nsteps: [{ title: 'Sign {{profile.signature}}' }]\n");
    e.reload();
    let blocked = settle(e, &e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts").id).await;
    assert_eq!(blocked.status, RunStatus::Blocked);
    assert!(blocked.error.as_deref().is_some_and(|x| x.contains("{{profile.signature}} is not in profile.yaml")), "{:?}", blocked.error);
    let v = e.profile();
    assert_eq!(v.missing.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["signature"], "shown on the card");
}
