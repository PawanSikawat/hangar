use super::*;
use serde_json::json;

fn e(actor: &str, action: &str, subject: &str, detail: Value) -> AuditEntry {
    AuditEntry { id: "a".into(), at: chrono::Utc::now(), actor: actor.into(), action: action.into(), subject: subject.into(), detail }
}

#[test]
fn a_rows_owner_is_found_in_order() {
    let o = |x: &AuditEntry| owner(x);
    assert_eq!(
        o(&e("me", "definition.tuned", "suggestion:s1", json!({ "automation": "vote", "file": "automations/vote/automation.yaml" }))),
        Owner::Element("automation:vote".into())
    );
    assert_eq!(
        o(&e("me", "definition.tuned", "suggestion:s1", json!({ "automation": "action:note", "file": "actions.yaml" }))),
        Owner::Element("action:note".into())
    );
    assert_eq!(o(&e("me", "definition.granted", "automation:vote", json!({}))), Owner::Element("automation:vote".into()));
    assert_eq!(
        o(&e("me", "definition.reverted", "proposal:p1", json!({ "file": "automations/vote/guidelines/learned.md" }))),
        Owner::Lookup("proposal", "p1".into()),
        "the store knows it better than the file"
    );
    assert_eq!(
        o(&e("me", "definition.untuned", "suggestion:s2", json!({ "file": "actions.yaml" }))),
        Owner::Lookup("suggestion", "s2".into())
    );
    assert_eq!(
        o(&e("me", "definition.fixed", "file:automations/vote/automation.yaml", json!({ "file": "./automations/vote/automation.yaml" }))),
        Owner::Element("automation:vote".into())
    );
    assert_eq!(
        o(&e("me", "definition.fixed", "file:actions.yaml", json!({ "file": "actions.yaml" }))),
        Owner::Element(ALL_ACTIONS.into()),
        "actions.yaml alone names no one action: the whole file"
    );
    assert_eq!(
        o(&e("me", "definition.fixed", "file:x", json!({ "file": "automations/vote" }))),
        Owner::Unknown,
        "a folder, not a file in it"
    );
    assert_eq!(file_owner("automations/abc/automation.yaml"), Some("automation:abc".into()));
    assert_eq!(element("action:x"), "action:x");
}

#[test]
fn who_made_it() {
    assert_eq!(by(&e("me", "definition.tuned", "", json!({}))), "you");
    assert_eq!(by(&e("hangar", "definition.evolved", "", json!({ "auto": true }))), "auto");
    assert_eq!(by(&e("hangar", "definition.tuned", "", json!({ "after_stop": true }))), "startup");
    assert_eq!(by(&e("hangar", "definition.described", "", json!({}))), "hangar");
}

#[test]
fn each_change_in_words_with_text_cut() {
    let w = |action: &str, d: Value| words(&e("me", action, "", d));
    assert_eq!(w("definition.evolved", json!({ "rule": "Say\nnon-binding." })), "Rule added: Say non-binding.");
    assert_eq!(w("definition.reverted", json!({ "rule": "x" })), "Rule reverted: x");
    assert_eq!(
        w("definition.tuned", json!({ "facet": "analyse.skip", "words": ["guideline.text"] })),
        "Hangar stops suggesting: guideline.text"
    );
    assert_eq!(w("definition.untuned", json!({ "facet": "analyse.skip", "words": [] })), "Suggesting again: none");
    assert_eq!(
        w("definition.tuned", json!({ "facet": "trigger.schedule", "from": "*/15 * * * *", "to": "*/30 * * * *" })),
        "Schedule: */15 * * * * → */30 * * * *"
    );
    assert_eq!(
        w("definition.untuned", json!({ "facet": "capabilities.connectors.github", "from": "read", "to": "write" })),
        "Connector level: github undone: read → write"
    );
    assert_eq!(
        w("definition.tuned", json!({ "facet": "action.contract.links", "from": null, "to": ["github.com"] })),
        "Contract rule links: null → [\"github.com\"]"
    );
    assert_eq!(
        w("definition.tuned", json!({ "facet": "lifecycle.stale_after_days", "from": "7", "to": "14" })),
        "Case reminder (days): 7 → 14"
    );
    assert_eq!(w("definition.tuned", json!({ "facet": "executor.model", "from": "opus", "to": "sonnet" })), "Model: opus → sonnet");
    assert_eq!(w("definition.tuned", json!({})), "A setting: ");
    assert_eq!(w("definition.tuned", json!({ "facet": "something.new", "from": "a", "to": "b" })), "something.new: a → b");
    assert_eq!(w("definition.tuned", json!({ "facet": "something.new", "from": "a", "to": "b" })), "something.new: a → b");
    assert_eq!(w("definition.granted", json!({ "kind": "tools", "value": "gh" })), "Grant added: program gh");
    assert_eq!(w("definition.granted", json!({ "kind": "network", "value": "example.org" })), "Grant added: host example.org");
    assert_eq!(w("definition.granted", json!({ "kind": "paths", "value": "/x" })), "Grant added: paths /x");
    assert_eq!(
        w("definition.tightened", json!({ "from": "approve", "kept": ["github-comment", "reply-by-hand"], "dropped": ["team-note"] })),
        "Default approve → never; kept: github-comment, reply-by-hand"
    );
    assert_eq!(w("definition.tightened", json!({ "from": "auto", "kept": [] })), "Default auto → never; kept: none");
    assert_eq!(w("definition.tightened", json!({})), "Default ? → never; kept: none");
    assert_eq!(w("definition.tuned", json!({ "facet": "limits.cost.soft", "from": "150", "to": "200" })), "Soft cost limit: $1.50 → $2.00");
    assert_eq!(
        w("definition.untuned", json!({ "facet": "limits.time.soft", "from": "1200", "to": "1500" })),
        "Soft time limit undone: 20 min → 25 min"
    );
    let entry = crate::routine::trigger_entry("0 9 * * 1-5");
    assert_eq!(
        w("definition.tuned", json!({ "facet": "trigger.routine", "from": "trigger: { type: manual }", "to": entry })),
        "Schedule (from your routine): started by hand → weekdays at 09:00"
    );
    assert_eq!(
        w("definition.untuned", json!({ "facet": "trigger.routine", "from": entry, "to": "" })),
        "Schedule (from your routine) undone: weekdays at 09:00 → started by hand"
    );
    assert_eq!(
        w("definition.limit_raised", json!({ "field": "timeout_secs", "from": "7200", "to": "14400" })),
        "Timeout raised: 7200 → 14400"
    );
    assert_eq!(
        w("definition.limit_raised", json!({ "field": "executor.max_budget_usd", "from": "5", "to": "7.5" })),
        "Run cap raised: 5 → 7.5"
    );
    assert_eq!(w("definition.agent_changed", json!({ "agent": "claude", "model": "opus" })), "AI tool: claude · opus");
    assert_eq!(w("definition.agent_changed", json!({ "agent": "codex" })), "AI tool: codex");
    assert_eq!(w("definition.fixed", json!({ "fixes": ["quote the value on line 9"] })), "Fixed: quote the value on line 9");
    assert_eq!(w("definition.fixed", json!({ "fixes": [], "source": "Claude Code" })), "Fixed with Claude Code's suggestion");
    assert_eq!(
        w("definition.fixed", json!({ "fixes": ["quote the value on line 9"], "batch": "b", "batch_n": 2, "batch_of": 4 })),
        "Fixed: quote the value on line 9 · 2 of 4 in one Fix all safe"
    );
    assert_eq!(
        w(
            "definition.tuned",
            json!({ "facet": "capabilities.connectors.github", "from": "write", "to": "read", "batch_n": 1, "batch_of": 3 })
        ),
        "Connector level: github: write → read · 1 of 3 in one Fix all safe"
    );
    assert_eq!(
        w("definition.fix_undone", json!({ "fixes": ["quote the value on line 9"] })),
        "Fix undone: quote the value on line 9; the file is as before"
    );
    assert!(SHOWN.contains(&"definition.fix_undone"));
    assert_eq!(w("definition.tagged", json!({ "tags": ["lumen", "team"] })), "Tags set: lumen, team");
    assert_eq!(w("definition.described", json!({})), "Description written by Hangar");
    assert_eq!(w("definition.other", json!({})), "other");
    let long = w("definition.evolved", json!({ "rule": "x".repeat(500) }));
    assert_eq!(long.chars().count(), "Rule added: ".len() + 200);
}

#[test]
fn a_change_through_change_is_a_row_in_words_owned_by_its_automation() {
    let detail = json!({ "automation": "pr-digest", "sentence": "also post a summary", "files": 2, "included": 2, "total": 3,
        "checked": "evals 3 of 3", "widening_offered": 2, "widening_ticked": 0 });
    let applied = e("me", "change.applied", "automation:pr-digest", detail.clone());
    assert_eq!(
        words(&applied),
        "Changed through Change…: “also post a summary” · 2 files · 2 of 3 changes · evals 3 of 3 · widening offered 2, ticked 0"
    );
    assert_eq!(owner(&applied), Owner::Element("automation:pr-digest".into()));
    assert_eq!(by(&applied), "you");
    assert!(SHOWN.contains(&"change.applied") && SHOWN.contains(&"change.reverted"));
    let all = json!({ "sentence": "x", "files": 1, "included": 1, "total": 1, "checked": "untried", "widening_offered": 0, "widening_ticked": 0 });
    assert_eq!(
        words(&e("me", "change.applied", "automation:a", all)),
        "Changed through Change…: “x” · 1 file · every change · applied untried · widening offered 0, ticked 0"
    );
    let bare = words(&e("me", "change.applied", "automation:a", json!({})));
    assert!(bare.contains("0 files") && bare.contains("every change"), "{bare}");
    assert_eq!(
        words(&e("me", "change.reverted", "automation:pr-digest", detail)),
        "Change undone: “also post a summary”; the files are as before"
    );
}

#[test]
fn a_change_rolled_back_after_a_stop_names_the_files_it_kept() {
    let e = e(
        "hangar",
        "change.rolled_back",
        "automation:pr-digest",
        json!({ "automation": "pr-digest", "kept": ["automation.yaml", "skills/x/SKILL.md"] }),
    );
    assert_eq!(words(&e), "Change rolled back after a stop; kept because you had edited them: automation.yaml, skills/x/SKILL.md");
    assert_eq!((owner(&e), by(&e)), (Owner::Element("automation:pr-digest".into()), "hangar"));
    assert!(SHOWN.contains(&"change.rolled_back"));
}

#[test]
fn the_file_and_the_source() {
    assert_eq!(
        shown_file(&e("me", "", "", json!({ "file": "automations/vote/guidelines/learned.md" }))),
        Some("guidelines/learned.md".into())
    );
    assert_eq!(shown_file(&e("me", "", "", json!({ "file": "actions.yaml" }))), Some("actions.yaml".into()));
    assert_eq!(shown_file(&e("me", "", "", json!({}))), None);
    assert_eq!(source(&e("me", "", "proposal:p1", json!({}))), Some(("proposal", "p1".into())));
    assert_eq!(source(&e("me", "", "suggestion:s1", json!({}))), Some(("suggestion", "s1".into())));
    assert_eq!(source(&e("me", "", "automation:vote", json!({ "run": "r1" }))), Some(("run", "r1".into())));
    assert_eq!(source(&e("me", "", "automation:vote", json!({}))), None);
}

#[test]
fn a_shared_guideline_is_a_row_in_each_automations_history() {
    let d = json!({ "automation": "triage", "sentence": "Keep it short.", "guideline": "keep-short", "extended": false, "automations": 3 });
    let shared = e("me", "change.shared", "automation:triage", d.clone());
    assert_eq!(
        words(&shared),
        "Shared guideline: “Keep it short.” shared as keep-short; this automation uses it now · 2 other automations use it too"
    );
    assert_eq!((owner(&shared), by(&shared)), (Owner::Element("automation:triage".into()), "you"));
    let one = json!({ "automation": "a", "sentence": "x", "guideline": "g", "extended": true, "automations": 2 });
    assert_eq!(
        words(&e("me", "change.shared", "automation:a", one)),
        "Shared guideline: “x” added to the shared guideline g; this automation uses it now · 1 other automation uses it too"
    );
    let alone = json!({ "sentence": "x", "guideline": "g", "automations": 1 });
    assert!(!words(&e("me", "change.shared", "automation:a", alone)).contains("other"));
    assert_eq!(words(&e("me", "change.unshared", "automation:a", d)), "Share undone: “Keep it short.”; every file is as before");
    assert!(SHOWN.contains(&"change.shared") && SHOWN.contains(&"change.unshared"));
}
