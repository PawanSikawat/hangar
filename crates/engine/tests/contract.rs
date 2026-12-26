//! A tighter action contract (#14 slice 10): suggested from the owner's own
//! decisions on its drafts, only ever tighter, one key of `actions.yaml`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::DraftStatus;
use hangar_core::model::{AuditEntry, Draft};
use hangar_core::tune::SuggestionStatus;
use hangar_engine::deliver::Deliver;
use hangar_engine::drafts::DraftEdit;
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

const ACTIONS: &str = "note:\n  name: Note\n  type: manual\n\nother:\n  name: Other\n  type: manual\n";

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
}

fn harness() -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "actions.yaml", ACTIONS);
    write(r, "automations/vote/automation.yaml", "name: Vote\npermissions: { default: approve }\n");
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

/// One run proposing one draft of `note` with `body`; the draft.
async fn draft(h: &H, body: &str) -> Draft {
    h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": "note", "target": "the thread", "body": body }] }));
    let run = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..60_000 {
        let r = h.e.store().get_run(&run.id).await.expect("run");
        if r.status.is_terminal() && !h.e.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let all = h.e.store().list_drafts(DraftFilter::default()).await.expect("drafts");
    all.into_iter().find(|d| d.run_id == run.id).expect("its draft")
}

async fn approve(h: &H, body: &str) -> Draft {
    let d = draft(h, body).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved")
}

async fn pending(e: &Engine) -> Vec<hangar_engine::tune::SuggestionView> {
    e.suggestions(Some("action:note"), &[SuggestionStatus::Pending]).await.expect("suggestions")
}

fn link(i: usize) -> String {
    format!("+1, checked. See https://github.com/example/lumen/pull/{i}")
}

#[tokio::test]
async fn links_from_your_rejections_applied_measured_and_undone() {
    let h = harness();
    let e = &h.e;
    for i in 0..5 {
        approve(&h, &link(i)).await;
    }
    let bad = draft(&h, "see https://bit.ly/x").await;
    e.reject_draft(&bad.id, Some("spam link".into())).await.expect("rejected");
    assert!(pending(e).await.iter().all(|s| s.suggestion.facet != "action.contract.links"), "one run caught is not enough");
    let bad = draft(&h, "see https://pastebin.com/y").await;
    e.reject_draft(&bad.id, None).await.expect("rejected");
    let s = pending(e).await.into_iter().find(|s| s.suggestion.facet == "action.contract.links").expect("links suggested");
    assert_eq!(
        (s.suggestion.to.as_str(), s.to_words.as_str(), s.name.as_str(), s.file.as_str()),
        ("[\"github.com\"]", "links only to github.com", "Note", "actions.yaml")
    );
    let c = s.contract.clone().expect("contract view");
    assert_eq!((c.caught.len(), c.kept, c.approved), (2, 5, 5));
    assert_eq!(c.support, vec![("github.com".to_string(), 5, 5)]);
    assert!(c.caught.iter().all(|x| x.how == "rejected"));
    // Change: one key, with the hash you saw.
    let dry = e.apply_suggestion(&s.suggestion.id, None, true).await.expect("dry run");
    assert!(dry.diff.contains("+   contract:") && dry.diff.contains("+     links: [\"github.com\"]"), "{}", dry.diff);
    assert!(matches!(e.apply_suggestion(&s.suggestion.id, Some("nope"), false).await, Err(EngineError::Conflict(_))));
    e.apply_suggestion(&s.suggestion.id, Some(&dry.hash), false).await.expect("applied");
    let file = std::fs::read_to_string(h.home.path().join("actions.yaml")).expect("file");
    assert_eq!(
        file,
        "note:\n  name: Note\n  type: manual\n  contract:\n    links: [\"github.com\"]\n\nother:\n  name: Other\n  type: manual\n"
    );
    assert_eq!(e.registry().actions["note"].contract.as_ref().and_then(|c| c.links.clone()), Some(vec!["github.com".to_string()]));
    // A draft linking elsewhere is now refused by Hangar, and counted.
    let refused = draft(&h, "see https://evil.example/z").await;
    assert_eq!(refused.status, DraftStatus::Rejected);
    let v = e.suggestion(&s.suggestion.id).await.expect("view");
    assert_eq!(v.contract.and_then(|c| c.since), Some((1, 1)));
    // Undo puts the file back exactly.
    e.undo_suggestion(&s.suggestion.id).await.expect("undone");
    assert_eq!(std::fs::read_to_string(h.home.path().join("actions.yaml")).expect("file"), ACTIONS);
    assert!(e.registry().actions["note"].contract.is_none());
    let audit = e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "suggestion.made" && a.detail["to"] == "[\"github.com\"]"));
    assert!(audit.iter().any(|a| a.action == "definition.tuned") && audit.iter().any(|a| a.action == "definition.untuned"));
}

#[tokio::test]
async fn a_phrase_you_keep_removing_max_chars_and_only_for() {
    let h = harness();
    let e = &h.e;
    for i in 0..5 {
        approve(&h, &link(i)).await;
    }
    // Two runs (and so two cases) where you took the same line out.
    for i in 0..2 {
        let d = draft(&h, &format!("{}\nThanks, Claude", link(10 + i))).await;
        e.decide_draft(&d.id, DraftEdit { body: Some(link(10 + i)), ..Default::default() }, Deliver::Send).await.expect("edited");
    }
    // Two long drafts you rejected.
    for _ in 0..2 {
        let d = draft(&h, &"x ".repeat(400)).await;
        e.reject_draft(&d.id, None).await.expect("rejected");
    }
    let all = pending(e).await;
    let facets: Vec<&str> = all.iter().map(|s| s.suggestion.facet.as_str()).collect();
    assert!(
        facets.contains(&"action.contract.must_not_contain")
            && facets.contains(&"action.contract.max_chars")
            && facets.contains(&"action.contract.only_for"),
        "{facets:?}"
    );
    let phrase = all.iter().find(|s| s.suggestion.facet == "action.contract.must_not_contain").expect("phrase");
    assert_eq!((phrase.suggestion.to.as_str(), phrase.to_words.as_str()), ("Thanks, Claude", "never contains “Thanks, Claude”"));
    assert!(phrase.contract.as_ref().is_some_and(|c| c.caught.len() == 2 && c.caught.iter().all(|x| x.how == "removed")));
    let only = all.iter().find(|s| s.suggestion.facet == "action.contract.only_for").expect("only_for");
    assert_eq!(only.suggestion.to, "[\"vote\"]");
    // Each applies one key; the second needs the file as it is now.
    let dry = e.apply_suggestion(&phrase.suggestion.id, None, true).await.expect("dry");
    let dry2 = e.apply_suggestion(&only.suggestion.id, None, true).await.expect("dry");
    e.apply_suggestion(&phrase.suggestion.id, Some(&dry.hash), false).await.expect("applied");
    assert!(
        matches!(e.apply_suggestion(&only.suggestion.id, Some(&dry2.hash), false).await, Err(EngineError::Conflict(_))),
        "the file changed"
    );
    let dry2 = e.apply_suggestion(&only.suggestion.id, None, true).await.expect("dry again");
    e.apply_suggestion(&only.suggestion.id, Some(&dry2.hash), false).await.expect("applied");
    let file = std::fs::read_to_string(h.home.path().join("actions.yaml")).expect("file");
    assert!(file.contains("    must_not_contain: [\"Thanks, Claude\"]\n    only_for: [\"vote\"]\n"), "{file}");
    // Undo the phrase alone: the other rule stays.
    e.undo_suggestion(&phrase.suggestion.id).await.expect("undone");
    let file = std::fs::read_to_string(h.home.path().join("actions.yaml")).expect("file");
    assert!(!file.contains("Thanks") && file.contains("    only_for: [\"vote\"]\n"), "{file}");
    // Keep as is: not suggested again for the same value.
    let max = all.iter().find(|s| s.suggestion.facet == "action.contract.max_chars").expect("max");
    e.dismiss_suggestion(&max.suggestion.id).await.expect("kept");
    assert!(e.suggest_contract("note").await.expect("again").iter().all(|s| s.facet != "action.contract.max_chars"));
}

#[tokio::test]
async fn evidence_from_flagged_runs_never_counts_and_a_changed_contract_makes_it_stale() {
    let h = harness();
    let e = &h.e;
    for i in 0..5 {
        approve(&h, &link(i)).await;
    }
    let one = draft(&h, "see https://bit.ly/x").await;
    e.store().audit(AuditEntry::new("hangar", "run.flagged", format!("run:{}", one.run_id), json!({}))).await.expect("audit");
    e.reject_draft(&one.id, None).await.expect("rejected");
    let two = draft(&h, "see https://pastebin.com/y").await;
    e.reject_draft(&two.id, None).await.expect("rejected");
    assert!(pending(e).await.iter().all(|s| s.suggestion.facet != "action.contract.links"), "a flagged run is not evidence");
    let three = draft(&h, "see https://example-cdn.net/z").await;
    e.reject_draft(&three.id, None).await.expect("rejected");
    let s = pending(e).await.into_iter().find(|s| s.suggestion.facet == "action.contract.links").expect("links");
    // You write a contract yourself: the suggestion no longer holds.
    write(
        h.home.path(),
        "actions.yaml",
        &ACTIONS.replace("  type: manual\n\nother", "  type: manual\n  contract:\n    links: [github.com, example.org]\n\nother"),
    );
    e.reload();
    let v = e.suggestion(&s.suggestion.id).await.expect("view");
    assert_eq!(v.suggestion.status, SuggestionStatus::Stale, "{:?}", v.suggestion.reason);
    // A contract on one line is never edited.
    write(
        h.home.path(),
        "actions.yaml",
        &ACTIONS.replace("  type: manual\n\nother", "  type: manual\n  contract: { max_chars: 100000 }\n\nother"),
    );
    e.reload();
    assert!(e.suggest_contract("note").await.expect("judged").is_empty());
    assert!(matches!(e.suggest_contract("nope").await, Err(EngineError::NotFound(_))));
}

#[tokio::test]
async fn a_suggestion_goes_stale_when_its_evidence_or_its_action_changes() {
    let h = harness();
    let e = &h.e;
    for i in 0..5 {
        approve(&h, &link(i)).await;
    }
    for host in ["bit.ly", "pastebin.com"] {
        let d = draft(&h, &format!("see https://{host}/x")).await;
        e.reject_draft(&d.id, None).await.expect("rejected");
    }
    let links = pending(e).await.into_iter().find(|s| s.suggestion.facet == "action.contract.links").expect("links");
    let only = pending(e).await.into_iter().find(|s| s.suggestion.facet == "action.contract.only_for").expect("only_for");
    // You approve a draft linking elsewhere: "links only to github.com" no longer passes every kept draft.
    approve(&h, "and https://lists.example.org/thread/x").await;
    let v = e.suggestion(&links.suggestion.id).await.expect("view");
    assert_eq!(v.suggestion.status, SuggestionStatus::Stale);
    assert!(v.suggestion.reason.as_deref().is_some_and(|r| r.contains("based on changed")), "{:?}", v.suggestion.reason);
    // The action is gone.
    write(h.home.path(), "actions.yaml", "other:\n  name: Other\n  type: manual\n");
    e.reload();
    let v = e.suggestion(&only.suggestion.id).await.expect("view");
    assert!(v.suggestion.reason.as_deref().is_some_and(|r| r.contains("action is gone")), "{:?}", v.suggestion.reason);
    assert_eq!(e.check_contracts().await, 0);
}

#[tokio::test]
async fn analyse_skip_on_an_action_stops_its_contract_offers() {
    let h = harness();
    let e = &h.e;
    for i in 0..5 {
        approve(&h, &link(i)).await;
    }
    write(
        h.home.path(),
        "actions.yaml",
        &ACTIONS.replace("  type: manual\n\nother", "  type: manual\n  analyse: { skip: [action.contract.links, bogus] }\n\nother"),
    );
    e.reload();
    for host in ["bit.ly", "pastebin.com"] {
        let d = draft(&h, &format!("see https://{host}/x")).await;
        e.reject_draft(&d.id, None).await.expect("rejected");
    }
    let facets: Vec<String> = pending(e).await.into_iter().map(|s| s.suggestion.facet).collect();
    assert!(!facets.iter().any(|f| f == "action.contract.links") && facets.iter().any(|f| f == "action.contract.only_for"), "{facets:?}");
    let app = e.health_all().await.into_iter().find(|r| r.subject == "app").expect("app health");
    assert!(app.checks.iter().any(|c| c.detail.contains("`bogus`")), "{app:?}");
}
