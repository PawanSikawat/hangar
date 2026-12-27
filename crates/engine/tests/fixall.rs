//! Fix all safe (#74): every model-free fix that can never widen, shown together and applied on one confirm, each on its
//! own: a stale or non-loading fix writes nothing and the others go on; the journal comes before the file; Undo puts
//! every file back exactly.

use std::path::Path;
use std::sync::Arc;

use chrono::{Timelike, Utc};
use hangar_core::cap_tune::Usage;
use hangar_core::enums::{AccessLevel, Closure, RunStatus, TriggerKind};
use hangar_core::fixall::{Left, make_patch, text_hash};
use hangar_core::model::{Run, RunContext, new_id};
use hangar_core::tune::{Suggestion, SuggestionStatus};
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::fixall::{Applied, Pick, SafeFixes};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::{Engine, EngineError};
use hangar_store::{AuditFilter, BatchFix, Store};
use serde_json::{Value, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn sha(text: &str) -> String {
    text_hash(text)
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).expect("read")
}

const GUIDE: &str = "knowledge/guide/knowledge.yaml";
const CI: &str =
    "name: CI\nsteps:\n  - { title: Read the PRs }\ncapabilities:\n  connectors: { github: write, slack: write }\n  tools: [gh]\n";
const CI_FILE: &str = "automations/ci/automation.yaml";
const SKILL: &str = "skills/triage/SKILL.md";
const SKILL_BROKEN: &str = "---\nname: Triage\ndescription: Sort: PRs\n---\nBody\n";

struct H {
    home: tempfile::TempDir,
    packs: tempfile::TempDir,
    e: Engine,
}

fn broken_guide(packs: &Path) -> String {
    format!("name: Guide: a pack\nsources: [{{ type: dir, path: {} }}]\naccess: lookup\n", packs.display())
}

fn harness() -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let packs = tempfile::tempdir().expect("packs");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(
        r,
        "connectors.yaml",
        "github:\n  name: GitHub\n  levels:\n    read: [\"Bash(gh pr view *)\"]\n    write: [\"Bash(gh pr comment *)\"]\n  hosts: [api.github.com]\nslack:\n  name: Slack\n  levels:\n    read: [\"Bash(slack read *)\"]\n    write: [\"Bash(slack post *)\"]\n  hosts: [slack.com]\n",
    );
    write(r, CI_FILE, CI);
    write(r, GUIDE, &broken_guide(packs.path()));
    write(packs.path(), "guide.md", "# Install\nRun the installer.\n");
    write(
        r,
        "knowledge/notes/knowledge.yaml",
        &format!("name: Notes\nsources: [{{ type: dir, path: {} }}]\naccess: lookup\n", packs.path().display()),
    );
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .knowledge_index(hangar_store::KnowledgeIndex::in_memory().expect("index"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    H { home, packs, e }
}

/// Twelve finished runs over six days that only read, so `suggest_grants` lowers both connectors to read.
async fn twelve_reads(e: &Engine) {
    for i in 0..12 {
        let now = Utc::now();
        let since_midnight = |t: chrono::NaiveTime| chrono::Duration::seconds(i64::from(t.num_seconds_from_midnight()));
        let back = chrono::Duration::hours(1).min(since_midnight(now.time())).min(since_midnight(now.with_timezone(&chrono::Local).time()));
        let at = now - chrono::Duration::days((i % 6) as i64) - (back - chrono::Duration::seconds(1)).max(chrono::Duration::zero());
        let usage = Usage {
            programs: vec!["gh".into()],
            used_programs: vec!["gh".into()],
            connectors: [("github".to_string(), AccessLevel::Write), ("slack".to_string(), AccessLevel::Write)].into(),
            used_levels: [("github".to_string(), AccessLevel::Read), ("slack".to_string(), AccessLevel::Read)].into(),
            refused: vec![],
        };
        let finding = serde_json::from_value(json!({ "title": "A new failure" })).expect("finding");
        let r = Run {
            id: new_id(),
            automation_id: "ci".into(),
            case_id: None,
            trigger: TriggerKind::Schedule,
            title: "CI".into(),
            status: RunStatus::Succeeded,
            closure: Closure::Closed,
            summary: None,
            error: None,
            inputs: json!({}),
            event: None,
            findings: if i == 3 { vec![finding] } else { vec![] },
            cost_usd: None,
            agent: Some(hangar_core::enums::Agent::Claude),
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: RunContext { usage: Some(usage), ..Default::default() },
            created_at: at,
            started_at: Some(at),
            finished_at: Some(at),
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
        };
        e.store().save_run(r).await.expect("save");
    }
}

fn ids(s: &SafeFixes) -> Vec<&str> {
    s.fixes.iter().map(|f| f.id.as_str()).collect()
}

fn picks(s: &SafeFixes) -> Vec<Pick> {
    s.fixes.iter().map(|f| Pick { id: f.id.clone(), hash: f.hash.clone() }).collect()
}

fn outcome<'a>(a: &'a Applied, id: &str) -> &'a hangar_engine::fixall::Outcome {
    a.results.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("no result for {id}: {:#?}", a.results))
}

async fn audit(e: &Engine, prefix: &str) -> Vec<hangar_core::model::AuditEntry> {
    e.store().list_audit(AuditFilter { action_prefix: Some(prefix.into()), ..Default::default() }).await.expect("audit")
}

fn left<'a>(s: &'a SafeFixes, what: &str) -> &'a hangar_engine::fixall::LeftOut {
    s.left_out.iter().find(|l| l.what.contains(what)).unwrap_or_else(|| panic!("{what} in {:#?}", s.left_out))
}

#[tokio::test]
async fn the_preview_lists_every_safe_fix_and_writes_nothing() {
    let h = harness();
    twelve_reads(&h.e).await;
    h.e.suggest_grants("ci").await.expect("judged");
    let before = (read(h.home.path(), GUIDE), read(h.home.path(), CI_FILE));
    let s = h.e.safe_fixes_preview().await.expect("lists");
    let kinds: Vec<&str> = s.fixes.iter().map(|f| f.kind).collect();
    assert_eq!(kinds, ["definition", "level", "reindex"], "{:#?}", s.fixes);
    let def = &s.fixes[0];
    assert_eq!(
        (def.id.as_str(), def.who.as_str(), def.proof.as_str(), def.history),
        ("definition:knowledge/guide/knowledge.yaml", "guide", "wording only", false)
    );
    assert_eq!(def.words, "Quote the value on line 1");
    assert_eq!(def.diff[1..], [["-".to_string(), "name: Guide: a pack".into()], ["+".into(), "name: \"Guide: a pack\"".into()]]);
    let level = &s.fixes[1];
    assert!(level.id.starts_with("level:") && level.id.contains(','), "both connectors are one fix: {}", level.id);
    assert!(level.history && level.words.starts_with("Lower github from write to read, then slack from write to read"), "{level:#?}");
    assert!(level.diff.iter().filter(|d| d[0] == "+").count() >= 1);
    let pack = &s.fixes[2];
    assert_eq!((pack.id.as_str(), pack.file.clone(), pack.diff.len(), pack.history), ("reindex:notes", None, 0, false));
    assert!(s.batches.is_empty() && s.left_out.is_empty(), "{:#?}", s.left_out);
    // Showing it wrote and recorded nothing.
    assert_eq!((read(h.home.path(), GUIDE), read(h.home.path(), CI_FILE)), before);
    assert!(audit(&h.e, "definition.").await.is_empty() && audit(&h.e, "health.").await.is_empty());
    assert!(h.e.knowledge_index("notes").expect("view").index.is_none(), "not indexed");
}

#[tokio::test]
async fn one_confirm_applies_each_fix_with_its_journal_audit_row_history_row_and_one_row_of_counts() {
    let h = harness();
    twelve_reads(&h.e).await;
    h.e.suggest_grants("ci").await.expect("judged");
    let s = h.e.safe_fixes().await.expect("lists");
    let done = h.e.apply_safe_fixes(&picks(&s)).await.expect("applies");
    assert_eq!((done.applied, done.refused), (3, 0), "{:#?}", done.results);
    assert!(done.results.iter().all(|r| r.applied && r.why.is_none() && r.refusal.is_none() && r.fix.is_some()));
    assert_eq!(done.results[0].words, "Quote the value on line 1");
    assert!(read(h.home.path(), GUIDE).contains("name: \"Guide: a pack\""));
    let ci = read(h.home.path(), CI_FILE);
    assert!(ci.contains("github: read") && ci.contains("slack: read"), "two levels, one write: {ci}");
    assert_eq!(h.e.knowledge_index("notes").expect("view").index.expect("indexed").generation, 1);
    // The journal keeps only the changed lines and the hash before and after, never a file.
    let rows = h.e.store().batch_fixes(&done.batch).await.expect("rows");
    assert_eq!(rows.iter().map(|r| r.state.as_str()).collect::<Vec<_>>(), ["applied", "applied", "applied"]);
    let patch = rows[0].patch.clone().expect("patch");
    assert_eq!((patch.removed.len(), patch.added.len()), (1, 1));
    assert_eq!(rows[1].suggestions.len(), 2);
    assert_eq!(rows[1].after_hash.as_deref(), Some(sha(&ci).as_str()));
    // Each fix keeps its own audit row, with the batch and the journal row it was one of.
    let fixed = &audit(&h.e, "definition.fixed").await[0];
    assert_eq!(
        (fixed.detail["batch"].as_str(), fixed.detail["batch_n"].clone(), fixed.detail["batch_of"].clone()),
        (Some(done.batch.as_str()), json!(1), json!(3))
    );
    assert_eq!(
        (fixed.detail["source"].as_str(), fixed.detail["access"].clone(), fixed.detail["fix"].as_str()),
        (Some("hangar"), json!(false), Some(rows[0].id.as_str()))
    );
    let tuned = audit(&h.e, "definition.tuned").await;
    assert_eq!(tuned.len(), 2, "one per suggestion");
    assert!(tuned.iter().all(|t| t.detail["batch"] == json!(done.batch) && t.detail["fix"] == json!(rows[1].id)));
    // The batch's own row holds counts only: no file, no text.
    let counts = audit(&h.e, "health.fix_all").await;
    assert_eq!(counts.len(), 1);
    assert_eq!(counts[0].detail, json!({ "batch": done.batch, "applied": 3, "refused": 0, "left_out": 0 }));
    // History says so on the automation it changed, and offers Undo from the row.
    let history = h.e.history("automation:ci", None).await.expect("history");
    assert_eq!(history.rows.len(), 2);
    assert!(
        history.rows.iter().all(|r| r.what.ends_with("in one Fix all safe") && r.undo == Some((done.batch.clone(), rows[1].id.clone()))),
        "{:#?}",
        history.rows
    );
    // Offered no more; every open batch is listed; the reindex alone would not be.
    let again = h.e.safe_fixes().await.expect("lists");
    assert!(again.fixes.iter().all(|f| f.kind == "reindex"), "{:#?}", again.fixes);
    assert_eq!(again.batches.len(), 1);
    assert_eq!(again.batches[0].fixes.len(), 3);
}

#[tokio::test]
async fn a_widening_is_never_in_the_list_and_never_applied_even_when_forged() {
    let h = harness();
    let r = h.home.path();
    // A misspelt key: Hangar can rename it, but that line is not wording, so the fix is left out.
    write(
        r,
        "knowledge/typo/knowledge.yaml",
        &format!("name: Typo\nsources: [{{ type: dir, path: {} }}]\nacces: lookup\n", h.packs.path().display()),
    );
    // A suggestion that would raise a level (never made by Hangar; forged here).
    h.e.store()
        .add_suggestion(Suggestion {
            id: "wide".into(),
            automation_id: "ci".into(),
            facet: "capabilities.connectors.github".into(),
            from: "write".into(),
            to: "destructive".into(),
            runs: 12,
            evidence: vec![],
            days: 6,
            cost_usd: None,
            status: SuggestionStatus::Pending,
            reason: None,
            created_at: Utc::now(),
            decided_at: None,
        })
        .await
        .expect("added");
    h.e.reload();
    let s = h.e.safe_fixes().await.expect("lists");
    assert!(s.fixes.iter().all(|f| f.id != "definition:knowledge/typo/knowledge.yaml" && !f.id.contains("wide")), "{:#?}", s.fixes);
    assert_eq!(left(&s, "knowledge/typo/knowledge.yaml").kind, Left::Widens);
    // Hangar re-judges every pending grant suggestion, and one that raises a level is stale at once: never listed.
    assert_eq!(h.e.suggestion("wide").await.expect("view").suggestion.status, SuggestionStatus::Stale);
    let typo_before = read(r, "knowledge/typo/knowledge.yaml");
    let ci_before = read(r, CI_FILE);
    let forged = [
        Pick { id: "definition:knowledge/typo/knowledge.yaml".into(), hash: sha(&typo_before) },
        Pick { id: "level:wide".into(), hash: sha(&ci_before) },
    ];
    let done = h.e.apply_safe_fixes(&forged).await.expect("answers");
    assert_eq!((done.applied, done.refused, done.batch.as_str()), (0, 2, ""));
    assert_eq!(done.results.iter().map(|r| r.refusal).collect::<Vec<_>>(), [Some("unsafe"), Some("stale")], "{:#?}", done.results);
    assert_eq!((read(r, "knowledge/typo/knowledge.yaml"), read(r, CI_FILE)), (typo_before, ci_before));
    assert!(audit(&h.e, "definition.").await.is_empty());
}

#[tokio::test]
async fn a_fix_that_would_start_something_running_is_left_out_and_nothing_live_is_reloaded_for_it() {
    let h = harness();
    let r = h.home.path();
    // An automation whose own file does not load has not been running: fixing it would start it.
    write(r, "automations/lost/automation.yaml", "name: Lost\ndescription: Lost: and found\nsteps:\n  - title: t\n    instructions: i\n");
    h.e.reload();
    let s = h.e.safe_fixes().await.expect("lists");
    assert!(!ids(&s).iter().any(|i| i.contains("lost")), "{:#?}", s.fixes);
    let lost = left(&s, "automations/lost/automation.yaml");
    assert_eq!((lost.kind, lost.link.as_deref()), (Left::WouldRun, Some("#/automations/lost")));
    assert!(lost.why.contains("use Fix…"));
    // A forged pick is refused before anything live is touched: the loaded registry is the very same one.
    let before = h.e.registry();
    let forged =
        [Pick { id: "definition:automations/lost/automation.yaml".into(), hash: sha(&read(r, "automations/lost/automation.yaml")) }];
    let done = h.e.apply_safe_fixes(&forged).await.expect("answers");
    assert_eq!(done.results.iter().map(|x| x.refusal).collect::<Vec<_>>(), [Some("unsafe")], "{:#?}", done.results);
    assert!(done.results[0].why.as_deref().unwrap_or_default().contains("Fix…"));
    assert!(Arc::ptr_eq(&before, &h.e.registry()), "the live registry was not reloaded for a fix that was refused");
    assert!(read(r, "automations/lost/automation.yaml").contains("Lost: and found"));
    assert!(!h.e.registry().automations.contains_key("lost"), "it did not start");
    assert!(done.batch.is_empty() && audit(&h.e, "definition.").await.is_empty());
}

#[tokio::test]
async fn a_problem_hangar_cannot_fix_alone_a_held_automations_skill_and_a_remote_pack_stay_out_with_why() {
    let h = harness();
    let r = h.home.path();
    write(r, "knowledge/lost/knowledge.yaml", "name: Lost\nsources: [{ type: dir, path: /tmp }]\n  access: lookup\n");
    write(r, "automations/held/automation.yaml", "name: Held\nsteps:\n  - title: t\n    instructions: i\n");
    write(r, "automations/held/skills/s/SKILL.md", "---\nname: S\ndescription: Held: skill\n---\nBody\n");
    write(
        r,
        "knowledge/web/knowledge.yaml",
        &format!(
            "name: Web\nsources: [{{ type: dir, path: {} }}, {{ type: url, url: \"https://example.org/docs\" }}]\naccess: lookup\n",
            h.packs.path().display()
        ),
    );
    h.e.store().trip("held", "some-run").await.expect("trip");
    h.e.reload();
    let s = h.e.safe_fixes().await.expect("lists");
    assert_eq!(ids(&s), ["definition:knowledge/guide/knowledge.yaml", "reindex:notes"]);
    assert_eq!(left(&s, "knowledge/lost/knowledge.yaml").kind, Left::NeedsTool);
    assert_eq!(left(&s, "automations/held/skills/s/SKILL.md").kind, Left::Held);
    let web = left(&s, "Reindex web");
    assert_eq!((web.kind, web.link.as_deref()), (Left::Remote, Some("#/knowledge/web")));
    // Forged picks of the held automation's skill and of a remote pack, and one nobody knows, are refused.
    let forged = [
        Pick { id: "definition:automations/held/skills/s/SKILL.md".into(), hash: sha(&read(r, "automations/held/skills/s/SKILL.md")) },
        Pick { id: "reindex:web".into(), hash: "x".into() },
        Pick { id: "mystery:x".into(), hash: "x".into() },
    ];
    let done = h.e.apply_safe_fixes(&forged).await.expect("answers");
    assert_eq!(done.results.iter().map(|r| r.refusal).collect::<Vec<_>>(), [Some("unsafe"), Some("unsafe"), Some("gone")]);
    assert!(read(r, "automations/held/skills/s/SKILL.md").contains("Held: skill"), "untouched");
}

#[tokio::test]
async fn a_hold_state_that_cannot_be_read_counts_as_held() {
    let h = harness();
    let r = h.home.path();
    write(r, "automations/held/automation.yaml", "name: Held\nsteps:\n  - title: t\n    instructions: i\n");
    write(r, "automations/held/skills/s/SKILL.md", "---\nname: S\ndescription: Held: skill\n---\nBody\n");
    h.e.reload();
    let file = "automations/held/skills/s/SKILL.md";
    assert!(ids(&h.e.safe_fixes().await.expect("lists")).contains(&format!("definition:{file}").as_str()), "free when it can be read");
    h.e.store().hide_tables(&["trigger_state"], true).await.expect("hidden");
    let s = h.e.safe_fixes().await.expect("lists");
    let l = left(&s, file);
    assert_eq!(l.kind, Left::Held);
    assert!(l.why.contains("could not check its hold state"), "{l:#?}");
    let done = h.e.apply_safe_fixes(&[Pick { id: format!("definition:{file}"), hash: sha(&read(r, file)) }]).await.expect("answers");
    assert_eq!(done.results[0].refusal, Some("unsafe"));
    assert!(done.results[0].why.as_deref().unwrap_or_default().contains("could not check its hold state"));
    assert!(read(r, file).contains("Held: skill"));
}

#[tokio::test]
async fn a_file_changed_since_the_preview_is_refused_with_nothing_written_the_others_go_on_and_the_refusal_is_kept() {
    let h = harness();
    twelve_reads(&h.e).await;
    h.e.suggest_grants("ci").await.expect("judged");
    let s = h.e.safe_fixes().await.expect("lists");
    let edited = format!("{}# edited by hand\n", read(h.home.path(), GUIDE));
    write(h.home.path(), GUIDE, &edited);
    let done = h.e.apply_safe_fixes(&picks(&s)).await.expect("answers");
    assert_eq!((done.applied, done.refused), (2, 1), "{:#?}", done.results);
    let def = outcome(&done, "definition:knowledge/guide/knowledge.yaml");
    assert_eq!((def.refusal, def.applied, def.fix.clone()), (Some("stale"), false, None));
    assert!(def.why.as_deref().unwrap_or_default().contains("changed since the preview"));
    assert_eq!((def.words.as_str(), def.who.as_str()), ("Fix knowledge/guide/knowledge.yaml", "guide"));
    assert_eq!(read(h.home.path(), GUIDE), edited, "nothing written to a stale file");
    assert!(audit(&h.e, "definition.fixed").await.is_empty(), "a refused fix is not audited as a change");
    let health = &audit(&h.e, "health.fix_all").await[0];
    assert_eq!((health.detail["applied"].clone(), health.detail["refused"].clone()), (json!(2), json!(1)));
    // The refusal is kept server-side beside what went in, so a reload still shows it.
    let batches = h.e.safe_fixes().await.expect("lists").batches;
    let rows = &batches[0].fixes;
    let refused = rows.iter().find(|r| r.state == "refused").expect("kept");
    assert!(refused.why.as_deref().unwrap_or_default().contains("changed since the preview"), "{refused:#?}");
    assert_eq!(rows.iter().filter(|r| r.state == "applied").count(), 2);
    assert!(batches[0].at <= Utc::now());
}

#[tokio::test]
async fn opening_applying_and_refusing_are_counted_for_the_friction_log_and_nothing_else_is() {
    let h = harness();
    let s = h.e.safe_fixes_preview().await.expect("opened");
    write(h.home.path(), GUIDE, &format!("{}# edited\n", read(h.home.path(), GUIDE)));
    h.e.apply_safe_fixes(&picks(&s)).await.expect("applies");
    let view = h.e.friction_view().await.expect("view");
    let t = |k: &str| view.summary.tallies.iter().find(|t| t.key == k).unwrap_or_else(|| panic!("{k}")).clone();
    assert_eq!((t("fixall.opened").n, t("fixall.applied").n, t("fixall.applied").of), (1, 1, Some(1)), "{:#?}", view.summary.tallies);
    assert_eq!((t("fixall.whole").n, t("fixall.fixes").n), (0, 1), "one went in, one was refused");
    assert_eq!((t("fixall.refused").n, t("fixall.refused_stale").n), (1, 1));
    assert!(view.summary.tallies.iter().all(|t| t.key != "fixall.refused_no_load"), "a zero tally is left out of the summary");
    // A batch in which nothing went in adds no applied event.
    h.e.apply_safe_fixes(&[Pick { id: "reindex:nope".into(), hash: "x".into() }]).await.expect("answers");
    let view = h.e.friction_view().await.expect("view");
    assert_eq!(view.summary.tallies.iter().find(|t| t.key == "fixall.applied").map(|t| t.n), Some(1));
}

#[tokio::test]
async fn a_batch_in_which_nothing_was_applied_is_not_recorded() {
    let h = harness();
    let s = h.e.safe_fixes().await.expect("lists");
    write(h.home.path(), GUIDE, &format!("{}# edited\n", read(h.home.path(), GUIDE)));
    let mut p: Vec<Pick> = picks(&s).into_iter().filter(|p| p.id.starts_with("definition:")).collect();
    p.push(Pick { id: "reindex:nope".into(), hash: "x".into() });
    let done = h.e.apply_safe_fixes(&p).await.expect("answers");
    assert_eq!((done.applied, done.refused, done.batch.as_str()), (0, 2, ""));
    assert!(audit(&h.e, "health.").await.is_empty(), "no health.fix_all row for a batch that applied nothing");
    assert!(h.e.store().open_batches(5).await.expect("open").is_empty());
}

#[tokio::test]
async fn the_journal_comes_first_a_journal_that_cannot_be_written_writes_nothing() {
    let h = harness();
    let before = read(h.home.path(), GUIDE);
    let s = h.e.safe_fixes().await.expect("lists");
    h.e.store().fail_writes(&["batch_fixes"], true).await.expect("fails");
    let pick: Vec<Pick> = picks(&s).into_iter().filter(|p| p.id.starts_with("definition:")).collect();
    let done = h.e.apply_safe_fixes(&pick).await.expect("answers");
    assert_eq!(done.results[0].refusal, Some("failed"));
    assert!(done.results[0].why.as_deref().unwrap_or_default().contains("journalled"), "{:#?}", done.results);
    assert_eq!(read(h.home.path(), GUIDE), before, "the file is untouched when the journal row could not be written");
    assert!(audit(&h.e, "definition.").await.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn a_file_that_cannot_be_written_is_reported_unchanged_and_its_journal_row_goes() {
    use std::os::unix::fs::PermissionsExt as _;
    let h = harness();
    let dir = h.home.path().join("knowledge/guide");
    let before = read(h.home.path(), GUIDE);
    let s = h.e.safe_fixes().await.expect("lists");
    let pick: Vec<Pick> = picks(&s).into_iter().filter(|p| p.id.starts_with("definition:")).collect();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).expect("chmod");
    let done = h.e.apply_safe_fixes(&pick).await.expect("answers");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod back");
    if done.applied == 1 {
        return; // a user that ignores permissions (root) cannot show this
    }
    assert_eq!(done.results[0].refusal, Some("failed"), "{:#?}", done.results);
    assert_eq!(read(h.home.path(), GUIDE), before);
    assert!(h.e.store().pending_batch_fixes().await.expect("pending").is_empty(), "no journal row is left behind");
}

fn pending_row(batch: &str, kind: &str, file: &str, before: &str, after: &str, suggestions: Vec<String>) -> BatchFix {
    BatchFix {
        id: new_id(),
        batch: batch.into(),
        seq: 1,
        kind: kind.into(),
        subject: "x".into(),
        file: Some(file.into()),
        words: "Quote the value on line 1".into(),
        suggestions,
        patch: Some(make_patch(before, after)),
        before_hash: Some(sha(before)),
        after_hash: Some(sha(after)),
        state: "pending".into(),
        why: None,
        applied_at: Utc::now(),
        reverted_at: None,
    }
}

#[tokio::test]
async fn a_stop_between_the_journal_and_the_end_is_settled_from_the_file_at_startup() {
    let h = harness();
    let r = h.home.path();
    let before = read(r, GUIDE);
    let after = before.replace("name: Guide: a pack", "name: \"Guide: a pack\"");
    // The file was written, the row never flipped: finished, audited as finished at startup.
    write(r, GUIDE, &after);
    let done_row = pending_row("b1", "definition", GUIDE, &before, &after, vec![]);
    h.e.store().add_batch_fix(done_row.clone()).await.expect("journal");
    // The file never written: nothing of the fix is in it, the row goes.
    let never =
        pending_row("b2", "definition", "knowledge/notes/knowledge.yaml", &read(r, "knowledge/notes/knowledge.yaml"), "x: y\n", vec![]);
    h.e.store().add_batch_fix(never.clone()).await.expect("journal");
    // Edited by the owner since: not ours either.
    let edited = pending_row("b3", "definition", CI_FILE, "something else\n", "other\n", vec![]);
    h.e.store().add_batch_fix(edited.clone()).await.expect("journal");
    assert_eq!(h.e.settle_pending_batch_fixes_older_than(std::time::Duration::ZERO).await, 3);
    assert_eq!(h.e.store().batch_fix(&done_row.id).await.expect("read").expect("kept").state, "applied");
    assert!(h.e.store().batch_fix(&never.id).await.expect("read").is_none());
    assert!(h.e.store().batch_fix(&edited.id).await.expect("read").is_none());
    let fixed = &audit(&h.e, "definition.fixed").await[0];
    assert_eq!((fixed.detail["after_stop"].clone(), fixed.detail["fix"].as_str()), (json!(true), Some(done_row.id.as_str())));
    assert_eq!(h.e.settle_pending_batch_fixes_older_than(std::time::Duration::ZERO).await, 0, "once");
    // It can then be undone like any other.
    let undone = h.e.undo_safe_fixes("b1", None).await.expect("undoes");
    assert_eq!(undone.undone, 1);
    assert_eq!(read(r, GUIDE), before);
}

#[tokio::test]
async fn a_level_fix_a_stop_caught_finishes_with_its_suggestions_applied() {
    let h = harness();
    let r = h.home.path();
    twelve_reads(&h.e).await;
    let made = h.e.suggest_grants("ci").await.expect("judged");
    let ids: Vec<String> = made.iter().map(|s| s.id.clone()).collect();
    let before = read(r, CI_FILE);
    let after = before.replace("github: write", "github: read").replace("slack: write", "slack: read");
    for id in &ids {
        h.e.store().transition_suggestion(id, SuggestionStatus::Pending, SuggestionStatus::Applying, None).await.expect("claims");
    }
    write(r, CI_FILE, &after);
    h.e.store().add_batch_fix(pending_row("b1", "level", CI_FILE, &before, &after, ids.clone())).await.expect("journal");
    assert_eq!(h.e.settle_pending_batch_fixes_older_than(std::time::Duration::ZERO).await, 1);
    for id in &ids {
        assert_eq!(h.e.suggestion(id).await.expect("view").suggestion.status, SuggestionStatus::Applied);
    }
    assert_eq!(audit(&h.e, "definition.tuned").await.len(), ids.len());
}

#[tokio::test]
async fn two_levels_of_one_file_are_one_fix_one_write_and_one_undo() {
    let h = harness();
    let r = h.home.path();
    twelve_reads(&h.e).await;
    let made = h.e.suggest_grants("ci").await.expect("judged");
    assert_eq!(made.len(), 2, "one suggestion per connector");
    let before = read(r, CI_FILE);
    let s = h.e.safe_fixes().await.expect("lists");
    let levels: Vec<_> = s.fixes.iter().filter(|f| f.kind == "level").collect();
    assert_eq!(levels.len(), 1, "{:#?}", s.fixes);
    assert_eq!(levels[0].diff.iter().filter(|d| d[0] == "+").count(), 1, "the combined diff is one change on the one line");
    let done = h.e.apply_safe_fixes(&picks(&s)).await.expect("applies");
    assert!(done.applied >= 1);
    let rows = h.e.store().batch_fixes(&done.batch).await.expect("rows");
    let level = rows.iter().find(|r| r.kind == "level").expect("level row");
    assert_eq!(level.suggestions.len(), 2, "Undo knows every suggestion");
    let ci = read(r, CI_FILE);
    assert!(ci.contains("github: read") && ci.contains("slack: read"));
    // The note says what Undo does to the grant.
    let view = &h.e.safe_fixes().await.expect("lists").batches[0];
    let note = view.fixes.iter().find_map(|f| f.note.clone()).expect("a note");
    assert!(note.contains("widens") && note.contains("github again to write") && note.contains("slack again to write"), "{note}");
    let undone = h.e.undo_safe_fixes(&done.batch, Some(&level.id)).await.expect("undoes");
    assert_eq!((undone.undone, undone.kept), (1, 0));
    assert_eq!(read(r, CI_FILE), before, "exact");
    for sg in &made {
        assert_eq!(h.e.suggestion(&sg.id).await.expect("view").suggestion.status, SuggestionStatus::Undone);
    }
}

#[tokio::test]
async fn undo_puts_every_file_back_exactly_keeps_one_changed_since_and_lists_the_batch() {
    let h = harness();
    let r = h.home.path();
    twelve_reads(&h.e).await;
    h.e.suggest_grants("ci").await.expect("judged");
    let (guide_before, ci_before) = (read(r, GUIDE), read(r, CI_FILE));
    let s = h.e.safe_fixes().await.expect("lists");
    let done = h.e.apply_safe_fixes(&picks(&s)).await.expect("applies");
    assert_eq!(done.applied, 3);
    let undone = h.e.undo_safe_fixes(&done.batch, None).await.expect("undoes");
    assert_eq!((undone.undone, undone.kept), (3, 0), "{:#?}", undone.results);
    assert_eq!((read(r, GUIDE), read(r, CI_FILE)), (guide_before.clone(), ci_before.clone()), "exact");
    let pack = undone.results.iter().find(|u| u.who == "notes").expect("pack");
    assert_eq!(pack.why.as_deref(), Some("nothing to undo: reindex again to go back"));
    assert!(undone.batches.is_empty(), "nothing left to undo");
    // After the last Undo the batch's own rows are still listed, each with its state.
    assert_eq!(undone.batch.fixes.iter().map(|f| f.state.as_str()).collect::<Vec<_>>(), ["reverted", "reverted", "reverted"]);
    assert_eq!(audit(&h.e, "definition.fix_undone").await.len(), 1);
    assert_eq!(audit(&h.e, "definition.untuned").await.len(), 2);
    let history = h.e.history("automation:ci", None).await.expect("history");
    assert!(history.rows.iter().all(|r| r.undo.is_none()), "an undone fix offers no Undo");
    // Undo all of what is already undone has nothing to do (it keeps nothing, so the page opens no dialog); one fix
    // named on its own is answered: it is already undone.
    let twice = h.e.undo_safe_fixes(&done.batch, None).await.expect("answers");
    assert_eq!((twice.undone, twice.kept, twice.results.len()), (0, 0, 0));
    let named = h.e.undo_safe_fixes(&done.batch, Some(&undone.results[0].id)).await.expect("answers");
    assert_eq!((named.undone, named.kept), (0, 1));
    assert_eq!(named.results[0].why.as_deref(), Some("it is already undone"));

    // A file changed since the fix is kept, named, and the rest is still put back.
    write(
        r,
        "knowledge/other/knowledge.yaml",
        &format!("name: Other: pack\nsources: [{{ type: dir, path: {} }}]\naccess: lookup\n", h.packs.path().display()),
    );
    h.e.reload();
    let s = h.e.safe_fixes().await.expect("lists again");
    assert_eq!(ids(&s), ["definition:knowledge/guide/knowledge.yaml", "definition:knowledge/other/knowledge.yaml"]);
    let done = h.e.apply_safe_fixes(&picks(&s)).await.expect("applies again");
    let mine = read(r, GUIDE) + "# my edit\n";
    write(r, GUIDE, &mine);
    let undone = h.e.undo_safe_fixes(&done.batch, None).await.expect("answers");
    assert_eq!((undone.undone, undone.kept), (1, 1), "{:#?}", undone.results);
    let kept = undone.results.iter().find(|u| !u.undone).expect("kept");
    assert!(
        kept.why.as_deref().unwrap_or_default().contains("changed since the fix")
            || kept.why.as_deref().unwrap_or_default().contains("not as the fix left it"),
        "{kept:#?}"
    );
    assert_eq!(read(r, GUIDE), mine, "your edit is not lost");
    assert_eq!(undone.batches.len(), 1, "still open for the one kept");
    assert!(matches!(h.e.undo_safe_fixes(&done.batch, Some("nope")).await, Err(EngineError::NotFound(_))));
    assert!(matches!(h.e.undo_safe_fixes("nope", None).await, Err(EngineError::NotFound(_))));
}

#[tokio::test]
async fn a_level_undone_from_its_own_card_settles_and_a_stop_between_the_file_and_the_record_is_finished_on_retry() {
    let h = harness();
    let r = h.home.path();
    twelve_reads(&h.e).await;
    h.e.suggest_grants("ci").await.expect("judged");
    let s = h.e.safe_fixes().await.expect("lists");
    let level = s.fixes.iter().find(|f| f.kind == "level").expect("level");
    let ci_before = read(r, CI_FILE);

    // A stop after the file was put back and before the record moved: the file is as before, the suggestions are not.
    let done = h.e.apply_safe_fixes(&[Pick { id: level.id.clone(), hash: level.hash.clone() }]).await.expect("applies");
    let row = h.e.store().batch_fixes(&done.batch).await.expect("rows")[0].clone();
    write(r, CI_FILE, &ci_before);
    let undone = h.e.undo_safe_fixes(&done.batch, None).await.expect("answers");
    assert_eq!((undone.undone, undone.kept), (1, 0), "{:#?}", undone.results);
    for sid in &row.suggestions {
        assert_eq!(h.e.suggestion(sid).await.expect("view").suggestion.status, SuggestionStatus::Undone, "finished on retry");
    }
    assert_eq!(read(r, CI_FILE), ci_before);

    // Undone from its own cards, the file edited since: nothing of the fix is left, so the record settles.
    h.e.suggest_grants("ci").await.expect("judged again");
    let s = h.e.safe_fixes().await.expect("lists");
    let Some(level) = s.fixes.iter().find(|f| f.kind == "level") else { return };
    let done = h.e.apply_safe_fixes(&[Pick { id: level.id.clone(), hash: level.hash.clone() }]).await.expect("applies");
    let row = h.e.store().batch_fixes(&done.batch).await.expect("rows")[0].clone();
    for sid in &row.suggestions {
        h.e.undo_suggestion(sid).await.expect("undone from its own card");
    }
    write(r, CI_FILE, &format!("{}# mine\n", read(r, CI_FILE)));
    let undone = h.e.undo_safe_fixes(&done.batch, None).await.expect("answers");
    assert_eq!((undone.undone, undone.kept), (1, 0), "{:#?}", undone.results);
    assert!(undone.results[0].why.as_deref().unwrap_or_default().contains("already undone"));
    assert!(read(r, CI_FILE).ends_with("# mine\n"), "your edit stays");
    assert_eq!(h.e.store().batch_fix(&row.id).await.expect("read").expect("row").state, "reverted");
}

#[tokio::test]
async fn a_record_that_lacks_what_undo_needs_is_kept_not_guessed_and_a_reindex_alone_is_not_open() {
    let h = harness();
    let now = Utc::now();
    let row = |id: &str, kind: &str| BatchFix {
        id: id.into(),
        batch: "b".into(),
        seq: 0,
        kind: kind.into(),
        subject: "x".into(),
        file: None,
        words: "a fix".into(),
        suggestions: vec![],
        patch: None,
        before_hash: None,
        after_hash: None,
        state: "applied".into(),
        why: None,
        applied_at: now,
        reverted_at: None,
    };
    h.e.store().add_batch_fix(row("d", "definition")).await.expect("adds");
    h.e.store().add_batch_fix(row("l", "level")).await.expect("adds");
    let undone = h.e.undo_safe_fixes("b", None).await.expect("answers");
    assert_eq!((undone.undone, undone.kept), (0, 2));
    assert!(undone.results.iter().all(|u| u.why.as_deref().unwrap_or_default().contains("will not guess")), "{:#?}", undone.results);
    assert_eq!(undone.batches.len(), 1);
    // A batch of only a reindex has nothing to undo: it is not open, and the page offers no Undo all.
    h.e.store().add_batch_fix(BatchFix { batch: "only".into(), ..row("r", "reindex") }).await.expect("adds");
    assert!(h.e.safe_fixes().await.expect("lists").batches.iter().all(|b| b.batch != "only"));
}

#[tokio::test]
async fn nothing_is_applied_without_a_confirm_and_a_confirm_must_be_well_formed() {
    let h = harness();
    let s = h.e.safe_fixes().await.expect("lists");
    assert!(!s.fixes.is_empty());
    assert!(matches!(h.e.apply_safe_fixes(&[]).await, Err(EngineError::Invalid(_))), "an empty confirm applies nothing");
    let one = picks(&s);
    let twice: Vec<Pick> = one.iter().chain(one.iter()).cloned().collect();
    assert!(matches!(h.e.apply_safe_fixes(&twice).await, Err(EngineError::Invalid(m)) if m.contains("twice")));
    let many: Vec<Pick> = (0..=hangar_engine::fixall::MAX_PICKS).map(|i| Pick { id: format!("reindex:p{i}"), hash: "x".into() }).collect();
    assert!(matches!(h.e.apply_safe_fixes(&many).await, Err(EngineError::Invalid(m)) if m.contains("at most")));
    assert!(read(h.home.path(), GUIDE).contains("Guide: a pack") && !read(h.home.path(), GUIDE).contains('"'));
    assert!(audit(&h.e, "definition.").await.is_empty() && audit(&h.e, "health.").await.is_empty());
}

#[tokio::test]
async fn a_stale_pack_refresh_is_named_apart_with_a_link_and_a_pack_changed_since_is_not_indexed() {
    let h = harness();
    write(
        h.home.path(),
        "knowledge/ghost/knowledge.yaml",
        "name: Ghost\nsources: [{ type: dir, path: /definitely/missing }]\naccess: lookup\nmax_staleness_hours: 1\n",
    );
    write(h.home.path(), "automations/a/automation.yaml", "name: A\nknowledge: [ghost]\n");
    h.e.reload();
    h.e.health_all().await;
    let s = h.e.safe_fixes().await.expect("lists");
    let refresh = s.left_out.iter().find(|l| l.what.starts_with("Refresh")).unwrap_or_else(|| panic!("{:#?}", s.left_out));
    assert_eq!((refresh.kind, refresh.link.as_deref()), (Left::OwnClick, Some("#/knowledge/ghost")));
    let pack = s.fixes.iter().find(|f| f.kind == "reindex").expect("reindex");
    write(h.packs.path(), "more.md", "# More\nNew.\n");
    let done = h.e.apply_safe_fixes(&[Pick { id: pack.id.clone(), hash: pack.hash.clone() }]).await.expect("answers");
    assert_eq!(outcome(&done, &pack.id).refusal, Some("stale"));
    assert!(h.e.knowledge_index("notes").expect("view").index.is_none());
    h.e.index_pack("notes").await.expect("indexed");
    let gone = Pick { id: "reindex:nope".into(), hash: "x".into() };
    let stale = Pick { id: pack.id.clone(), hash: pack.hash.clone() };
    let done = h.e.apply_safe_fixes(&[gone, stale]).await.expect("answers");
    assert_eq!(done.results.iter().map(|r| r.refusal).collect::<Vec<_>>(), [Some("gone"), Some("stale")]);
    assert!(!h.e.safe_fixes().await.expect("lists").fixes.iter().any(|f| f.kind == "reindex"));
}

#[tokio::test]
async fn a_skill_fix_is_wording_and_settings_are_never_in_and_the_result_carries_no_file_text() {
    let h = harness();
    let r = h.home.path();
    write(r, SKILL, SKILL_BROKEN);
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\nbudget: [\n");
    h.e.reload();
    let s = h.e.safe_fixes().await.expect("lists");
    assert!(ids(&s).contains(&"definition:skills/triage/SKILL.md"), "{s:#?}");
    assert!(!ids(&s).iter().any(|i| i.contains("hangar.yaml")), "settings are never fixed in a batch");
    let done = h.e.apply_safe_fixes(&picks(&s).into_iter().filter(|p| p.id.contains("SKILL")).collect::<Vec<_>>()).await.expect("applies");
    assert_eq!(done.applied, 1, "{:#?}", done.results);
    assert!(read(r, SKILL).contains("description: \"Sort: PRs\""));
    let value: Value = serde_json::to_value(&done).expect("json");
    assert!(!value.to_string().contains("Sort: PRs"), "the result carries no file text");
}

#[tokio::test]
async fn a_file_too_large_or_with_an_unset_profile_value_is_left_out_with_why() {
    let h = harness();
    let r = h.home.path();
    write(r, "knowledge/huge/knowledge.yaml", &format!("name: Big: {}\n", "x".repeat(200 * 1024)));
    write(
        r,
        "automations/profiled/automation.yaml",
        "name: Profiled\ndescription: \"Mail {{profile.nobody}}\"\nsteps:\n  - title: t\n    instructions: i\n",
    );
    h.e.reload();
    let s = h.e.safe_fixes().await.expect("lists");
    assert_eq!(left(&s, "huge/knowledge.yaml").kind, Left::OwnClick);
    assert!(left(&s, "huge/knowledge.yaml").why.contains("too large"));
    assert_eq!(left(&s, "profiled/automation.yaml").kind, Left::NeedsTool);
    assert!(left(&s, "profiled/automation.yaml").why.contains("Settings"), "{:#?}", left(&s, "profiled/automation.yaml"));
}

#[tokio::test]
async fn a_pick_that_is_gone_or_not_a_level_is_refused_with_why() {
    let h = harness();
    let r = h.home.path();
    twelve_reads(&h.e).await;
    h.e.store()
        .add_suggestion(Suggestion {
            id: "sched".into(),
            automation_id: "ci".into(),
            facet: "trigger.schedule".into(),
            from: "0 9 * * *".into(),
            to: "0 9 * * 1".into(),
            runs: 5,
            evidence: vec![],
            days: 5,
            cost_usd: None,
            status: SuggestionStatus::Pending,
            reason: None,
            created_at: Utc::now(),
            decided_at: None,
        })
        .await
        .expect("added");
    let hash = sha(&read(r, CI_FILE));
    let picks = [
        Pick { id: "definition:automations/ci/automation.yaml".into(), hash: hash.clone() },
        Pick { id: "level:missing".into(), hash: hash.clone() },
        Pick { id: "level:sched".into(), hash: hash.clone() },
        Pick { id: "level:".into(), hash: hash.clone() },
    ];
    let done = h.e.apply_safe_fixes(&picks).await.expect("answers");
    let why = |i: usize| (done.results[i].refusal, done.results[i].why.clone().unwrap_or_default());
    assert_eq!(why(0).0, Some("gone"));
    assert_eq!(why(1).0, Some("gone"));
    assert_eq!((why(2).0, why(2).1.contains("not a connector level")), (Some("unsafe"), true), "{:?}", why(2));
    assert_eq!(why(3).0, Some("gone"));
    // A held automation's level is refused when forged, and its suggestion goes stale.
    let made = h.e.suggest_grants("ci").await.expect("judged");
    let level = format!("level:{}", made[0].id);
    h.e.store().trip("ci", "some-run").await.expect("trip");
    let done = h.e.apply_safe_fixes(&[Pick { id: level, hash }]).await.expect("answers");
    assert_eq!(done.results[0].refusal, Some("unsafe"));
    assert!(done.results[0].why.as_deref().unwrap_or_default().contains("held"));
    assert_eq!(read(r, CI_FILE), CI);
    assert!(h.e.safe_fixes().await.expect("lists").fixes.iter().all(|f| f.kind != "level"));
}

const USES: &str = "name: Uses\nsteps:\n  - title: t\n    instructions: i\n";
const EXTRAS: &str = "---\nname: Triage\ndescription: Sort: PRs\nallowed-tools: Bash\nhooks: { pre: x }\n---\nBody\n";

fn problem_of(e: &Engine, file: &str) -> String {
    let reg = e.registry();
    hangar_core::deffix::problem_key(reg.problems.iter().find(|p| p.file == file).unwrap_or_else(|| panic!("no problem in {file}")))
}

#[tokio::test]
async fn a_fix_that_would_bring_a_whole_files_dormant_keys_or_sources_live_is_left_out_and_never_applied() {
    let h = harness();
    let r = h.home.path();
    // Automations that link a skill, a guideline and a pack that do not load run without them (they resolve as missing).
    write(r, "automations/uses/automation.yaml", &format!("{USES}skills: [triage]\nguidelines: [tone]\nknowledge: [guide]\n"));
    write(r, SKILL, EXTRAS);
    write(r, "guidelines/tone.md", "---\nname: Tone\ndescription: Be brief: always\nmodel: opus\n---\nBody\n");
    write(r, "automations/uses/skills/local/SKILL.md", "---\nname: Local\ndescription: Own: skill\nhooks: { post: y }\n---\nBody\n");
    h.e.reload();
    assert_eq!(h.e.registry().resolve("uses").expect("uses").skills.len(), 0, "it runs without them today");
    let s = h.e.safe_fixes().await.expect("lists");
    assert!(
        ids(&s).iter().all(|i| !i.contains("triage") && !i.contains("tone") && !i.contains("local") && !i.contains("guide/")),
        "{:#?}",
        s.fixes
    );
    let skill = left(&s, SKILL);
    assert_eq!(skill.kind, Left::Widens);
    assert!(
        skill.why.contains("allowed-tools: Bash")
            && skill.why.contains("hooks")
            && skill.why.contains("uses's runs")
            && skill.why.contains("use Fix…"),
        "{skill:#?}"
    );
    assert!(left(&s, "guidelines/tone.md").why.contains("model: opus"));
    assert!(left(&s, "automations/uses/skills/local/SKILL.md").why.contains("hooks"));
    let pack = left(&s, GUIDE);
    assert_eq!((pack.kind, pack.link.as_deref()), (Left::Widens, Some("#/automations/uses")));
    assert!(pack.why.contains("the pack's sources and access into uses's runs"), "{pack:#?}");
    // Forged picks are refused with nothing written, and the live registry is the very same one.
    let before = h.e.registry();
    let files = [SKILL, "guidelines/tone.md", "automations/uses/skills/local/SKILL.md", GUIDE];
    let forged: Vec<Pick> = files.iter().map(|f| Pick { id: format!("definition:{f}"), hash: sha(&read(r, f)) }).collect();
    let texts: Vec<String> = files.iter().map(|f| read(r, f)).collect();
    let done = h.e.apply_safe_fixes(&forged).await.expect("answers");
    assert_eq!(done.results.iter().map(|x| x.refusal).collect::<Vec<_>>(), [Some("unsafe"); 4], "{:#?}", done.results);
    assert!(Arc::ptr_eq(&before, &h.e.registry()));
    assert_eq!(files.iter().map(|f| read(r, f)).collect::<Vec<_>>(), texts);
}

#[tokio::test]
async fn a_skill_with_words_only_stays_in_even_when_an_automation_links_it_and_a_held_one_keeps_it_out() {
    let h = harness();
    let r = h.home.path();
    write(r, "automations/uses/automation.yaml", &format!("{USES}skills: [triage]\n"));
    write(r, SKILL, SKILL_BROKEN);
    h.e.reload();
    let s = h.e.safe_fixes().await.expect("lists");
    assert!(ids(&s).contains(&format!("definition:{SKILL}").as_str()), "name, description and tags only: {:#?}", s.left_out);
    // A held automation that links it keeps it out, listed as held, and a forged pick is refused.
    h.e.store().trip("uses", "some-run").await.expect("trip");
    let s = h.e.safe_fixes().await.expect("lists");
    assert_eq!(left(&s, SKILL).kind, Left::Held);
    let done = h.e.apply_safe_fixes(&[Pick { id: format!("definition:{SKILL}"), hash: sha(&read(r, SKILL)) }]).await.expect("answers");
    assert_eq!(done.results[0].refusal, Some("unsafe"));
    assert!(done.results[0].why.as_deref().unwrap_or_default().contains("held"));
    assert_eq!(read(r, SKILL), SKILL_BROKEN);
}

#[tokio::test]
async fn fix_one_definition_warns_what_the_whole_file_would_bring_live_and_stays_the_owners_choice() {
    let h = harness();
    let r = h.home.path();
    write(r, "automations/uses/automation.yaml", &format!("{USES}skills: [triage]\nknowledge: [guide]\n"));
    write(r, SKILL, EXTRAS);
    h.e.reload();
    let v = h.e.fix_preview(SKILL, &problem_of(&h.e, SKILL)).await.expect("preview");
    let w = v.warning.expect("warned");
    assert!(w.contains("allowed-tools: Bash") && w.contains("hooks") && w.contains("uses's runs"), "{w}");
    let pack = h.e.fix_preview(GUIDE, &problem_of(&h.e, GUIDE)).await.expect("preview");
    assert!(pack.warning.expect("warned").contains("the pack's sources and access in uses's runs"));
    // Still the owner's choice: apply works.
    let done = h.e.apply_fix(SKILL, &problem_of(&h.e, SKILL), &v.hash, None).await.expect("applies");
    assert!(done.loads && done.warning.is_none());
    assert_eq!(h.e.registry().resolve("uses").expect("uses").skills.len(), 1, "it is live now, as the owner chose");
    // Nothing to warn about: words only, or a pack no automation links.
    write(r, SKILL, SKILL_BROKEN);
    write(
        r,
        "knowledge/alone/knowledge.yaml",
        &format!("name: Alone: pack\nsources: [{{ type: dir, path: {} }}]\naccess: lookup\n", h.packs.path().display()),
    );
    h.e.reload();
    assert!(h.e.fix_preview(SKILL, &problem_of(&h.e, SKILL)).await.expect("preview").warning.is_none());
    assert!(
        h.e.fix_preview("knowledge/alone/knowledge.yaml", &problem_of(&h.e, "knowledge/alone/knowledge.yaml"))
            .await
            .expect("preview")
            .warning
            .is_none()
    );
}

#[tokio::test]
async fn two_undos_of_one_fix_racing_undo_it_once_and_audit_once() {
    let h = harness();
    let s = h.e.safe_fixes().await.expect("lists");
    let def: Vec<Pick> = picks(&s).into_iter().filter(|p| p.id.starts_with("definition:")).collect();
    let done = h.e.apply_safe_fixes(&def).await.expect("applies");
    let row = done.results[0].fix.clone().expect("row");
    let (a, b) = tokio::join!(h.e.undo_safe_fixes(&done.batch, None), h.e.undo_safe_fixes(&done.batch, Some(&row)));
    let (a, b) = (a.expect("answers"), b.expect("answers"));
    assert_eq!(a.undone + b.undone, 1, "one undid it: {a:#?} {b:#?}");
    let other = if a.undone == 0 { &a } else { &b };
    assert!(other.results.iter().all(|u| u.why.as_deref() == Some("it is already undone")) || other.results.is_empty());
    assert_eq!(audit(&h.e, "definition.fix_undone").await.len(), 1, "audited once");
    assert!(read(h.home.path(), GUIDE).contains("name: Guide: a pack") && !read(h.home.path(), GUIDE).contains('"'));
}

#[tokio::test]
async fn undo_writes_only_a_plain_file_inside_the_home() {
    let h = harness();
    let row = |id: &str, file: &str| BatchFix {
        id: id.into(),
        batch: "b".into(),
        seq: 0,
        kind: "definition".into(),
        subject: "x".into(),
        file: Some(file.into()),
        words: "Quote it".into(),
        suggestions: vec![],
        patch: Some(make_patch("a\n", "b\n")),
        before_hash: Some(sha("a\n")),
        after_hash: Some(sha("b\n")),
        state: "applied".into(),
        why: None,
        applied_at: Utc::now(),
        reverted_at: None,
    };
    let outside = h.packs.path().join("elsewhere.txt");
    write(h.packs.path(), "elsewhere.txt", "b\n");
    let escape = format!("../../../..{}", outside.display());
    h.e.store().add_batch_fix(row("up", &escape)).await.expect("adds");
    h.e.store().add_batch_fix(row("abs", &outside.display().to_string())).await.expect("adds");
    let undone = h.e.undo_safe_fixes("b", None).await.expect("answers");
    assert_eq!((undone.undone, undone.kept), (0, 2), "{:#?}", undone.results);
    assert!(
        undone.results.iter().all(|u| u.why.as_deref().unwrap_or_default().contains("not a plain file inside the home")),
        "{:#?}",
        undone.results
    );
    assert_eq!(std::fs::read_to_string(&outside).expect("read"), "b\n", "nothing outside the home was written");
}

#[tokio::test]
async fn a_start_settles_only_what_is_older_than_the_grace_so_another_process_is_not_caught_mid_write() {
    let h = harness();
    let r = h.home.path();
    let before = read(r, GUIDE);
    let after = before.replace("name: Guide: a pack", "name: \"Guide: a pack\"");
    write(r, GUIDE, &after);
    let fresh = pending_row("fresh", "definition", GUIDE, &before, &after, vec![]);
    let old = BatchFix {
        applied_at: Utc::now() - chrono::Duration::minutes(3),
        ..pending_row("old", "definition", GUIDE, &before, &after, vec![])
    };
    h.e.store().add_batch_fix(fresh.clone()).await.expect("journal");
    h.e.store().add_batch_fix(old.clone()).await.expect("journal");
    assert_eq!(h.e.settle_pending_batch_fixes().await, 1, "only the old row");
    assert_eq!(h.e.store().batch_fix(&fresh.id).await.expect("read").expect("kept").state, "pending");
    assert_eq!(h.e.store().batch_fix(&old.id).await.expect("read").expect("kept").state, "applied");
    // The same for a suggestion another process has just claimed.
    twelve_reads(&h.e).await;
    let made = h.e.suggest_grants("ci").await.expect("judged");
    let sid = &made[0].id;
    h.e.store().transition_suggestion(sid, SuggestionStatus::Pending, SuggestionStatus::Applying, None).await.expect("claims");
    assert_eq!(h.e.settle_applying_suggestions().await, 0, "claimed a moment ago");
    assert_eq!(h.e.store().get_suggestion(sid).await.expect("read").status, SuggestionStatus::Applying);
    assert_eq!(h.e.settle_applying_suggestions_older_than(std::time::Duration::ZERO).await, 1);
}

#[tokio::test]
async fn the_scheduler_settles_a_fix_the_start_skipped_for_its_grace() {
    let h = harness();
    let r = h.home.path();
    let before = read(r, GUIDE);
    let after = before.replace("name: Guide: a pack", "name: \"Guide: a pack\"");
    write(r, GUIDE, &after);
    // A restart a moment after a crash saw this row too young; it is old enough by the next pass of the scheduler.
    let old = BatchFix {
        applied_at: Utc::now() - chrono::Duration::minutes(3),
        ..pending_row("old", "definition", GUIDE, &before, &after, vec![])
    };
    h.e.store().add_batch_fix(old.clone()).await.expect("journal");
    h.e.tick().await;
    assert_eq!(h.e.store().batch_fix(&old.id).await.expect("read").expect("kept").state, "applied");
}

#[tokio::test]
async fn a_fix_that_leaves_a_problem_one_that_is_gone_and_a_pack_that_cannot_be_indexed_are_named_and_refused() {
    let h = harness();
    let r = h.home.path();
    // Two problems in one file: Hangar's quote fix would leave an unknown field behind.
    write(
        r,
        "knowledge/two/knowledge.yaml",
        &format!("name: Two: packs\nsources: [{{ type: dir, path: {} }}]\naccess: lookup\nzzzzzzzz: 1\n", h.packs.path().display()),
    );
    // No fix of its own at all, and a pack that holds the Hangar home itself: Hangar will not index it.
    write(r, "knowledge/lost/knowledge.yaml", "name: Lost\nsources: [{ type: dir, path: /tmp }]\n  access: lookup\n");
    write(
        r,
        "knowledge/inside/knowledge.yaml",
        &format!("name: Inside\nsources: [{{ type: dir, path: {} }}]\naccess: lookup\n", r.display()),
    );
    h.e.reload();
    let s = h.e.safe_fixes().await.expect("lists");
    assert_eq!(left(&s, "knowledge/two/knowledge.yaml").kind, Left::NeedsTool);
    assert!(left(&s, "knowledge/two/knowledge.yaml").why.contains("leaves a problem"), "{:#?}", left(&s, "knowledge/two/knowledge.yaml"));
    let forged = [
        Pick { id: "definition:knowledge/two/knowledge.yaml".into(), hash: sha(&read(r, "knowledge/two/knowledge.yaml")) },
        Pick { id: "definition:knowledge/lost/knowledge.yaml".into(), hash: sha(&read(r, "knowledge/lost/knowledge.yaml")) },
    ];
    let done = h.e.apply_safe_fixes(&forged).await.expect("answers");
    assert_eq!(done.results.iter().map(|x| x.refusal).collect::<Vec<_>>(), [Some("unsafe"), Some("gone")], "{:#?}", done.results);
    assert!(done.results[0].why.as_deref().unwrap_or_default().contains("leave a problem"));
    let inside = s.fixes.iter().find(|f| f.id == "reindex:inside").expect("offered: it looks behind until Hangar tries");
    let done = h.e.apply_safe_fixes(&[Pick { id: inside.id.clone(), hash: inside.hash.clone() }]).await.expect("answers");
    assert_eq!(done.results[0].refusal, Some("failed"));
    assert!(done.results[0].why.as_deref().unwrap_or_default().contains("holds this Hangar home"), "{:#?}", done.results);
    assert!(done.batch.is_empty() && audit(&h.e, "health.").await.is_empty());
}

#[tokio::test]
async fn levels_that_moved_since_the_preview_are_refused_and_a_level_undone_elsewhere_while_the_file_is_as_the_fix_left_it_is_put_back() {
    let h = harness();
    let r = h.home.path();
    twelve_reads(&h.e).await;
    let made = h.e.suggest_grants("ci").await.expect("judged");
    assert_eq!(made.len(), 2);
    let s = h.e.safe_fixes().await.expect("lists");
    let level = s.fixes.iter().find(|f| f.kind == "level").expect("level").clone();
    // A wrong hash is a changed file.
    let done = h.e.apply_safe_fixes(&[Pick { id: level.id.clone(), hash: "x".into() }]).await.expect("answers");
    assert_eq!(done.results[0].refusal, Some("stale"));
    // One level moved by hand: the fix would not be what the suggestions say, so none of it is written.
    write(r, CI_FILE, &CI.replace("github: write", "github: read"));
    let done = h.e.apply_safe_fixes(&[Pick { id: level.id.clone(), hash: sha(&read(r, CI_FILE)) }]).await.expect("answers");
    assert_eq!(done.results[0].refusal, Some("stale"), "{:#?}", done.results);
    assert!(done.results[0].why.as_deref().unwrap_or_default().contains("a level is not as its suggestion says"));
    // Both moved: nothing left to lower.
    write(r, CI_FILE, &CI.replace("write", "read"));
    let done = h.e.apply_safe_fixes(&[Pick { id: level.id.clone(), hash: sha(&read(r, CI_FILE)) }]).await.expect("answers");
    assert!(done.results[0].why.as_deref().unwrap_or_default().contains("not as the suggestions say"), "{:#?}", done.results);
    assert_eq!(read(r, CI_FILE), CI.replace("write", "read"), "never written");
    for sg in &made {
        assert_eq!(h.e.store().get_suggestion(&sg.id).await.expect("kept").status, SuggestionStatus::Pending, "claims are given back");
    }

    // Applied, then its suggestions are undone from their own cards while the file stays as the fix left it:
    // Undo still puts the file back, and the suggestions are not undone twice.
    write(r, CI_FILE, CI);
    let s = h.e.safe_fixes().await.expect("lists again");
    let level = s.fixes.iter().find(|f| f.kind == "level").expect("level").clone();
    let done = h.e.apply_safe_fixes(&[Pick { id: level.id.clone(), hash: level.hash.clone() }]).await.expect("applies");
    assert_eq!(done.applied, 1, "{:#?}", done.results);
    for sg in &made {
        h.e.store()
            .transition_suggestion(&sg.id, SuggestionStatus::Applied, SuggestionStatus::Undone, None)
            .await
            .expect("undone elsewhere");
    }
    let undone = h.e.undo_safe_fixes(&done.batch, None).await.expect("undoes");
    assert_eq!((undone.undone, undone.kept), (1, 0), "{:#?}", undone.results);
    assert_eq!(read(r, CI_FILE), CI);
    assert!(audit(&h.e, "definition.untuned").await.is_empty(), "nothing was undone twice");
}
