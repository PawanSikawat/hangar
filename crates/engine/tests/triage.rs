//! Triage you can steer (#14 slice 8): your rules in `triage.md`, and where
//! triage and you disagreed, recorded only from your own edit of an item
//! you captured. Triage and your edits never overwrite each other.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::{Owner, Priority, TriageState};
use hangar_core::model::{ActionItem, ItemPatch};
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::items::NewItem;
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::{Engine, EngineError};
use hangar_store::Store;
use serde_json::json;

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

fn harness() -> H {
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", "notifications: false\nclaude_binary: sh\ntriage_model: haiku\n");
    let exec = ScriptedExecutor::new();
    let e = Engine::builder(home.path())
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    H { home, e, exec }
}

fn answer(priority: &str, owner: &str) -> serde_json::Value {
    json!({ "priority": priority, "owner": owner, "tags": [], "rationale": "A deadline.", "confidence": 0.8 })
}

async fn triaged(e: &Engine, id: &str) -> ActionItem {
    for _ in 0..300 {
        let i = e.store().get_item(id).await.expect("item");
        if i.triage.state != TriageState::Pending {
            return i;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("not triaged")
}

fn priority(p: Priority) -> ItemPatch {
    serde_json::from_value(json!({ "priority": p })).expect("patch")
}

fn owner(o: Owner) -> ItemPatch {
    serde_json::from_value(json!({ "owner": o })).expect("patch")
}

#[tokio::test]
async fn your_rules_steer_triage_and_your_corrections_are_recorded_only_from_your_own_edit() {
    let h = harness();
    let e = &h.e;
    write(h.home.path(), "triage.md", "Reading lists are optional.\n");
    h.exec.push_json(answer("required", "me"));
    let item = e.capture_item("read the hangar readme").await.expect("captures");
    let done = triaged(e, &item.id).await;
    let t = &done.triage;
    assert_eq!((t.state, t.set_priority, t.set_owner), (TriageState::Done, Some(Priority::Required), Some(Owner::Me)));
    assert_eq!(t.rules.as_deref(), Some(hangar_core::triage::rules_version("Reading lists are optional.").as_str()));
    let req = h.exec.requests().last().cloned().expect("request");
    assert!(req.system_prompt.contains("## The owner's triage rules") && req.system_prompt.contains("Reading lists are optional."));
    assert!(!req.prompt.contains("Reading lists are optional."), "your rules are not in the item's fenced text");
    // Your own edit: recorded; set back to Claude's value: cleared.
    e.patch_item_by_owner(&item.id, priority(Priority::Optional)).await.expect("patched");
    let v = e.triage_view().await.expect("view");
    assert_eq!((v.triaged, v.kept, v.corrections.len()), (1, 0, 1));
    let g = &v.corrections[0];
    assert_eq!(
        (g.field.as_str(), g.claude.as_str(), g.yours.as_str(), g.items[0].1.as_str()),
        ("priority", "required", "optional", "read the hangar readme")
    );
    e.patch_item_by_owner(&item.id, priority(Priority::Required)).await.expect("back");
    let v = e.triage_view().await.expect("view");
    assert_eq!((v.kept, v.corrections.len()), (1, 0));
    // A bulk change is not a judgement of one triage.
    e.patch_items(std::slice::from_ref(&item.id), owner(Owner::Someone)).await.expect("bulk");
    assert!(e.triage_view().await.expect("view").corrections.is_empty());
    // An item a run left is never triaged by capture, so never counted.
    let manual = e
        .create_item(NewItem { title: "Book travel".into(), priority: Some(Priority::Optional), ..Default::default() })
        .await
        .expect("creates");
    e.patch_item_by_owner(&manual.id, priority(Priority::Required)).await.expect("patched");
    assert!(e.triage_view().await.expect("view").corrections.is_empty(), "no triage, nothing to disagree with");
}

#[tokio::test]
async fn rules_that_cannot_be_used_fail_triage_loudly() {
    let h = harness();
    write(h.home.path(), "triage.md", &"x".repeat(5000));
    let item = h.e.capture_item("look into uv").await.expect("captures");
    let done = triaged(&h.e, &item.id).await;
    assert_eq!(done.triage.state, TriageState::Failed);
    assert!(
        done.triage.error.as_deref().is_some_and(|e| e.contains("triage.md cannot be used") && e.contains("at most 4 KB")),
        "{:?}",
        done.triage
    );
    assert!(h.exec.requests().is_empty(), "never half-used");
    let v = h.e.triage_view().await.expect("view");
    assert!(v.problem.as_deref().is_some_and(|p| p.contains("at most 4 KB")));
}

#[tokio::test]
async fn your_edit_during_triage_is_never_lost() {
    let h = harness();
    let e = &h.e;
    let mut slow = h.exec.clone();
    slow.delay = Some(Duration::from_millis(200));
    let e2 = Engine::builder(h.home.path())
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(slow.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    let _ = e;
    slow.push_json(answer("required", "claude"));
    let item = e2.capture_item("ask the rm about notice").await.expect("captures");
    // While Claude thinks, you set the owner yourself.
    e2.patch_item_by_owner(&item.id, owner(Owner::Someone)).await.expect("patched");
    let done = triaged(&e2, &item.id).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let done = e2.store().get_item(&done.id).await.expect("item");
    assert_eq!(done.owner, Owner::Someone, "your edit stands");
    assert_eq!(done.triage.set_owner, None, "triage set nothing you had decided");
}

/// A triage answer that still says `claude` (an older prompt, a cached answer) means the agent.
#[tokio::test]
async fn a_triage_answer_naming_the_older_owner_claude_sets_the_agent() {
    let h = harness();
    h.exec.push_json(answer("optional", "claude"));
    let item = h.e.capture_item("tidy the notes folder").await.expect("captures");
    let done = triaged(&h.e, &item.id).await;
    assert_eq!((done.triage.state, done.owner, done.triage.set_owner), (TriageState::Done, Owner::Agent, Some(Owner::Agent)));
    let prompt = &h.exec.requests()[0].system_prompt;
    assert!(prompt.contains("owner: `agent`") && !prompt.contains("Claude Code could"), "{prompt}");
}

#[tokio::test]
async fn rules_are_saved_only_with_the_hash_you_saw() {
    let h = harness();
    let e = &h.e;
    let v = e.triage_view().await.expect("view");
    assert!(v.rules.is_none() && v.version.is_none());
    let dry = e.set_triage_rules("Deadlines are required.", None, true).await.expect("dry");
    assert!(dry.diff.contains("+ Deadlines are required."), "{}", dry.diff);
    assert!(!h.home.path().join("triage.md").exists(), "a preview writes nothing");
    assert!(matches!(e.set_triage_rules("Deadlines are required.", Some("nope"), false).await, Err(EngineError::Conflict(_))));
    let saved = e.set_triage_rules("Deadlines are required.", Some(&dry.hash), false).await.expect("saved");
    assert_eq!(std::fs::read_to_string(h.home.path().join("triage.md")).expect("file"), "Deadlines are required.\n");
    assert_eq!(saved.version, e.triage_view().await.expect("view").version);
    assert!(matches!(e.set_triage_rules(&"x".repeat(5000), None, true).await, Err(EngineError::Invalid(m)) if m.contains("at most 4 KB")));
    let audit = e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "triage.rules" && a.actor == "me"));
}

#[tokio::test]
async fn a_new_triage_or_a_deleted_item_drops_its_disagreements_and_crlf_rules_are_fine() {
    let h = harness();
    let e = &h.e;
    write(h.home.path(), "triage.md", "Reading lists are optional.\r\nDeadlines are required.\r\n");
    h.exec.push_json(answer("required", "me"));
    let item = e.capture_item("read the provider guide").await.expect("captures");
    let done = triaged(e, &item.id).await;
    assert_eq!(done.triage.state, TriageState::Done, "CRLF line endings are fine: {:?}", done.triage);
    e.patch_item_by_owner(&item.id, priority(Priority::Optional)).await.expect("patched");
    assert_eq!(e.triage_view().await.expect("view").corrections.len(), 1);
    // Triaged again: the old disagreement no longer stands.
    h.exec.push_json(answer("optional", "me"));
    e.retriage_item(&item.id).await.expect("again");
    triaged(e, &item.id).await;
    assert!(e.triage_view().await.expect("view").corrections.is_empty());
    e.patch_item_by_owner(&item.id, priority(Priority::Required)).await.expect("patched");
    assert_eq!(e.triage_view().await.expect("view").corrections.len(), 1);
    e.delete_item(&item.id).await.expect("deleted");
    assert!(e.triage_view().await.expect("view").corrections.is_empty(), "deleted: gone too");
}

#[tokio::test]
async fn an_unreadable_rules_file_fails_triage_and_cannot_be_saved_over() {
    let h = harness();
    std::fs::create_dir_all(h.home.path().join("triage.md")).expect("a folder where the file should be");
    let item = h.e.capture_item("look into uv").await.expect("captures");
    let done = triaged(&h.e, &item.id).await;
    assert!(done.triage.error.as_deref().is_some_and(|e| e.contains("triage.md cannot be read")), "{:?}", done.triage);
    assert!(h.e.triage_view().await.expect("view").problem.as_deref().is_some_and(|p| p.contains("cannot be read")));
    assert!(matches!(h.e.set_triage_rules("x", None, true).await, Err(EngineError::Io(_))));
    // A second save reads the file it replaces.
    let h = harness();
    let dry = h.e.set_triage_rules("One.", None, true).await.expect("dry");
    h.e.set_triage_rules("One.", Some(&dry.hash), false).await.expect("saved");
    let again = h.e.set_triage_rules("Two.", None, true).await.expect("dry");
    assert!(again.diff.contains("- One.") && again.diff.contains("+ Two."), "{}", again.diff);
}

#[tokio::test]
async fn windows_saved_rules_with_a_bom_triage_and_save_as_they_were() {
    let h = harness();
    write(h.home.path(), "triage.md", "\u{feff}Reading lists are optional.\r\n");
    h.exec.push_json(answer("optional", "me"));
    let item = h.e.capture_item("read the hangar readme").await.expect("captures");
    let done = triaged(&h.e, &item.id).await;
    assert_eq!(done.triage.state, TriageState::Done, "{:?}", done.triage);
    // The page's view shows no problem; a save keeps the BOM and the endings, and
    // its preview shows only the line that changed.
    let v = h.e.triage_view().await.expect("view");
    assert!(v.problem.is_none(), "{:?}", v.problem);
    let p = h.e.set_triage_rules("Reading lists are optional.\rTalks are optional.", Some(&v.hash), true).await.expect("preview");
    assert_eq!(p.diff, "+ Talks are optional.", "a pasted lone carriage return is a line break");
    h.e.set_triage_rules("Reading lists are optional.\rTalks are optional.", Some(&p.hash), false).await.expect("saved");
    let saved = std::fs::read_to_string(h.home.path().join("triage.md")).expect("read");
    assert_eq!(saved, "\u{feff}Reading lists are optional.\r\nTalks are optional.\r\n");
    // A file no one shape would keep is refused, even for a preview, and left as it was.
    write(h.home.path(), "triage.md", "One.\r\nTwo.\n");
    let err = h.e.set_triage_rules("One.", None, true).await.expect_err("refused");
    assert!(err.to_string().contains("mixes Windows and Unix"), "{err}");
    assert_eq!(std::fs::read_to_string(h.home.path().join("triage.md")).expect("read"), "One.\r\nTwo.\n");
}

/// #40 X1-F09: an item whose triage died with the process does not say
/// "triaging" for ever after a restart.
#[tokio::test]
async fn an_item_left_triaging_by_a_stop_is_failed_at_startup() {
    let h = harness();
    let e = &h.e;
    h.exec.push_json(answer("required", "me"));
    let item = e.capture_item("read the hangar readme").await.expect("captures");
    let done = triaged(e, &item.id).await;
    assert_eq!(done.triage.state, TriageState::Done);
    h.exec.push_json(answer("optional", "me"));
    let kept = e.capture_item("triaged fine").await.expect("captures");
    assert_eq!(triaged(e, &kept.id).await.triage.state, TriageState::Done);
    // A triage that never finished: Pending in the store, no task behind it.
    let mut stuck = e.store().get_item(&done.id).await.expect("item");
    stuck.triage = hangar_core::model::Triage { state: TriageState::Pending, ..Default::default() };
    e.store().save_item(stuck).await.expect("save");
    e.recover().await.expect("recovers");
    let after = e.store().get_item(&done.id).await.expect("item");
    assert_eq!(after.triage.state, TriageState::Failed);
    assert!(after.triage.error.is_some_and(|m| m.contains("press Triage")));
    assert_eq!(e.store().get_item(&kept.id).await.expect("item").triage.state, TriageState::Done);
}

#[tokio::test]
async fn the_view_counts_resolved_items_however_many_others_there_are() {
    let h = harness();
    let e = &h.e;
    h.exec.push_json(answer("required", "me"));
    let item = e.capture_item("read the hangar readme").await.expect("captures");
    triaged(e, &item.id).await;
    e.patch_item_by_owner(&item.id, priority(Priority::Optional)).await.expect("corrected");
    let done = ItemPatch { status: Some(hangar_core::enums::ItemStatus::Done), ..Default::default() };
    e.patch_item_by_owner(&item.id, done).await.expect("resolved");
    // More unresolved items than the list's default cap sort ahead of it.
    for n in 0..520 {
        e.create_item(NewItem { title: format!("later {n}"), ..Default::default() }).await.expect("creates");
    }
    let v = e.triage_view().await.expect("view");
    assert_eq!((v.triaged, v.kept, v.corrections.len()), (1, 0, 1));
    assert_eq!(v.corrections[0].items[0].1, "read the hangar readme", "not (deleted)");
}

/// A tag that landed after the page drew the item stays when the owner adds another (#88 R12-F005).
#[tokio::test]
async fn adding_a_tag_keeps_the_tags_that_landed_meanwhile() {
    let h = harness();
    let e = &h.e;
    let item =
        e.create_item(NewItem { title: "ask the rm".into(), tags: vec!["brief".into()], ..NewItem::default() }).await.expect("created");
    // The page drew the item with ["brief"]; triage then adds a tag.
    e.patch_item(&item.id, serde_json::from_value(json!({ "tags": ["brief", "triaged"] })).expect("patch")).await.expect("landed");
    let add = |tags: serde_json::Value| -> ItemPatch { serde_json::from_value(json!({ "add_tags": tags })).expect("patch") };
    let after = e.patch_item_by_owner(&item.id, add(json!(["Mine"]))).await.expect("added");
    assert_eq!(after.tags, ["brief", "triaged", "mine"]);
    // The same checks as a whole list: a tag only Hangar puts on items is refused.
    assert!(matches!(e.patch_item_by_owner(&item.id, add(json!(["tripwire"]))).await, Err(EngineError::Invalid(_))));
    assert!(matches!(e.patch_item_by_owner(&item.id, add(json!(["a\u{0}"]))).await, Err(EngineError::Invalid(_))));
    assert_eq!(e.store().get_item(&item.id).await.expect("item").tags, ["brief", "triaged", "mine"]);
}
