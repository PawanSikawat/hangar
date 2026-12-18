//! A history of the changes made through Hangar (#14 slice 18): rows from
//! the audit log, each attributed to its automation or action whether the
//! entry names it, its proposal or suggestion does, or only its file.

use std::path::Path;
use std::sync::Arc;

use chrono::Utc;
use hangar_core::analyse::{Proposal, ProposalStatus, Risk};
use hangar_engine::Engine;
use hangar_engine::definitions::{GrantKind, TagTarget};
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_store::Store;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

const AUTO: &str = "name: Vote\ndescription: Votes\nsteps:\n  - { title: Read, instructions: Read it. }\n";

fn engine(home: &Path) -> Engine {
    write(home, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(home, "actions.yaml", "note:\n  name: Team note\n  type: manual\n");
    write(home, "automations/vote/automation.yaml", AUTO);
    write(home, "automations/other/automation.yaml", "name: Other\n");
    Engine::builder(home)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine")
}

async fn pending(e: &Engine, rule: &str) -> String {
    let p = Proposal {
        id: hangar_core::model::new_id(),
        element: "automation:vote".into(),
        facet: "guideline.text".into(),
        file: "automations/vote/guidelines/learned.md".into(),
        rule: rule.into(),
        rationale: "r".into(),
        expected: "e".into(),
        evidence: vec![],
        risk: Risk::Low,
        status: ProposalStatus::Pending,
        reason: None,
        created_at: Utc::now(),
        decided_at: None,
        snooze_until: None,
        accepted_at: None,
        applied_by: None,
    };
    let id = p.id.clone();
    e.store().save_proposal(p).await.expect("saved");
    id
}

#[tokio::test]
async fn every_change_is_attributed_in_words_newest_first() {
    let t = tempfile::tempdir().expect("tempdir");
    let e = engine(t.path());
    assert!(e.history("automation:vote", None).await.expect("history").rows.is_empty());

    e.add_grant("vote", GrantKind::Tool, "gh", false).await.expect("grant");
    e.set_tags(&TagTarget::Automation("vote".into()), vec!["lumen".into()]).await.expect("tags");
    let id = pending(&e, "Say non-binding.").await;
    e.accept_proposal(&id, None).await.expect("accepted");
    e.revert_proposal(&id).await.expect("reverted");
    e.add_grant("other", GrantKind::Tool, "jq", false).await.expect("someone else's");

    let h = e.history("automation:vote", None).await.expect("history");
    let what: Vec<&str> = h.rows.iter().map(|r| r.what.as_str()).collect();
    assert_eq!(
        what,
        ["Rule reverted: Say non-binding.", "Rule added: Say non-binding.", "Tags set: lumen", "Grant added: program gh"],
        "{h:#?}"
    );
    assert!(h.rows.iter().all(|r| r.by == "you" && r.name == "Vote"));
    assert_eq!(h.rows[1].file.as_deref(), Some("guidelines/learned.md"));
    assert_eq!(h.rows[1].from, Some(("proposal", id.clone())));
    assert!(!h.more && !h.chain_broken);

    // Older…: by time.
    let older = e.history("automation:vote", Some(&h.rows[1].id)).await.expect("older");
    assert_eq!(older.rows.len(), 2);

    // A proposal that is gone: the file still tells whose it was; no link.
    audit(
        &e,
        "definition.reverted",
        "proposal:gone",
        serde_json::json!({ "file": "automations/vote/guidelines/learned.md", "rule": "Old." }),
    )
    .await;
    let h = e.history("automation:vote", None).await.expect("history");
    assert_eq!(h.rows[0].what, "Rule reverted: Old.");
    assert_eq!(h.rows[0].from, None, "a link is built only to what still exists");
}

async fn audit(e: &Engine, action: &str, subject: &str, detail: serde_json::Value) {
    e.store()
        .audit(hangar_core::model::AuditEntry {
            id: hangar_core::model::new_id(),
            at: Utc::now(),
            actor: "me".into(),
            action: action.into(),
            subject: subject.into(),
            detail,
        })
        .await
        .expect("audit");
}

#[tokio::test]
async fn actions_rows_are_told_apart_by_action_and_never_by_the_shared_file() {
    let t = tempfile::tempdir().expect("tempdir");
    let e = engine(t.path());
    audit(&e, "definition.tuned", "suggestion:s1", serde_json::json!({ "automation": "action:note", "facet": "action.contract.links", "file": "actions.yaml", "from": null, "to": ["github.com"] })).await;
    // Gone, and naming only the shared file: the file as a whole, never one action.
    audit(&e, "definition.untuned", "suggestion:s2", serde_json::json!({ "file": "actions.yaml", "from": "a", "to": "b" })).await;
    audit(
        &e,
        "definition.tuned",
        "action:note",
        serde_json::json!({ "facet": "analyse.skip", "words": ["action.contract"], "file": "actions.yaml" }),
    )
    .await;
    // A fix of actions.yaml as a whole: on the Actions page, as the file.
    audit(
        &e,
        "definition.fixed",
        "file:actions.yaml",
        serde_json::json!({ "file": "actions.yaml", "fixes": ["quote the value on line 2"] }),
    )
    .await;
    // Nothing names an owner: shown nowhere. A kept description changes no file.
    audit(&e, "definition.fixed", "file:x", serde_json::json!({})).await;
    audit(&e, "definition.description_kept", "action:note", serde_json::json!({})).await;
    // A raised limit whose run is gone: no link.
    audit(
        &e,
        "definition.limit_raised",
        "automation:vote",
        serde_json::json!({ "field": "timeout_secs", "from": "7200", "to": "14400", "run": "gone" }),
    )
    .await;
    e.health_all().await;
    let h = e.history("action:*", None).await.expect("history");
    assert_eq!(h.rows.len(), 4, "{h:#?}");
    assert_eq!((h.rows[2].name.as_str(), h.rows[2].what.as_str()), ("actions.yaml", "A setting undone: a → b"));
    assert_eq!((h.rows[0].name.as_str(), h.rows[0].what.as_str()), ("actions.yaml", "Fixed: quote the value on line 2"));
    assert_eq!((h.rows[1].element.as_str(), h.rows[1].name.as_str()), ("action:note", "Team note"));
    assert_eq!(h.rows[1].what, "Hangar stops suggesting: action.contract");
    assert_eq!(h.rows[3].what, "Contract rule links: null → [\"github.com\"]");
    let vote = e.history("automation:vote", None).await.expect("history");
    assert_eq!(vote.rows.len(), 1);
    assert_eq!((vote.rows[0].what.as_str(), vote.rows[0].from.clone()), ("Timeout raised: 7200 → 14400", None));
    assert!(!vote.chain_broken, "the chain is whole");
}

async fn applied(e: &Engine, element: &str, facet: &str, from: &str, to: &str) -> String {
    use hangar_core::tune::{Suggestion, SuggestionStatus};
    let s = Suggestion {
        id: hangar_core::model::new_id(),
        automation_id: element.into(),
        facet: facet.into(),
        from: from.into(),
        to: to.into(),
        runs: 0,
        evidence: vec![],
        days: 0,
        cost_usd: None,
        status: SuggestionStatus::Pending,
        reason: None,
        created_at: Utc::now(),
        decided_at: None,
    };
    let id = s.id.clone();
    e.store().add_suggestion(s).await.expect("add");
    assert!(e.store().transition_suggestion(&id, SuggestionStatus::Pending, SuggestionStatus::Applied, None).await.expect("applied"));
    audit(
        e,
        "definition.tuned",
        &format!("suggestion:{id}"),
        serde_json::json!({ "automation": element, "facet": facet, "from": from, "to": to }),
    )
    .await;
    id
}

#[tokio::test]
async fn rows_carry_the_measures_hangar_already_has() {
    let t = tempfile::tempdir().expect("tempdir");
    let e = engine(t.path());
    let id = pending(&e, "Say non-binding.").await;
    e.accept_proposal(&id, None).await.expect("accepted");
    let level = applied(&e, "vote", "capabilities.connectors.gmail", "draft", "read").await;
    let cron = applied(&e, "vote", "trigger.schedule", "*/15 * * * *", "*/30 * * * *").await;
    let h = e.history("automation:vote", None).await.expect("history");
    let row =
        |key: &str| h.rows.iter().find(|r| r.from.as_ref().is_some_and(|(_, id)| id == key)).unwrap_or_else(|| panic!("{key}: {h:#?}"));
    assert!(row(&id).since.as_ref().is_some_and(|s| s.0.contains("approved as written since")), "{h:#?}");
    assert_eq!(row(&level).what, "Connector level: gmail: draft → read");
    assert!(row(&cron).since.as_ref().is_some_and(|s| s.0.contains("scheduled runs since")), "{h:#?}");
    assert_eq!(row(&cron).what, "Schedule: */15 * * * * → */30 * * * *");

    // Undone: the undo row carries no measure of the change it took back.
    audit(
        &e,
        "definition.untuned",
        &format!("suggestion:{cron}"),
        serde_json::json!({ "automation": "vote", "facet": "trigger.schedule", "from": "*/30 * * * *", "to": "*/15 * * * *" }),
    )
    .await;
    let h = e.history("automation:vote", None).await.expect("history");
    assert!(h.rows[0].what.starts_with("Schedule undone") && h.rows[0].since.is_none(), "{h:#?}");

    // A read never writes: a pending suggestion that no longer applies stays pending.
    use hangar_core::tune::{Suggestion, SuggestionStatus};
    let s = Suggestion {
        id: hangar_core::model::new_id(),
        automation_id: "vote".into(),
        facet: "trigger.schedule".into(),
        from: "nope".into(),
        to: "never".into(),
        runs: 0,
        evidence: vec![],
        days: 0,
        cost_usd: None,
        status: SuggestionStatus::Pending,
        reason: None,
        created_at: Utc::now(),
        decided_at: None,
    };
    let sid = s.id.clone();
    e.store().add_suggestion(s).await.expect("add");
    e.history("automation:vote", None).await.expect("history");
    assert_eq!(e.store().get_suggestion(&sid).await.expect("get").status, SuggestionStatus::Pending);
}
