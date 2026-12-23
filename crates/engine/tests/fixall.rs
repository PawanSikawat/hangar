//! Fix all safe (#74): every model-free fix that can never widen, shown together and applied on one confirm, each on its
//! own: a stale or non-loading fix writes nothing and the others go on; Undo puts every file back exactly.

use std::path::Path;
use std::sync::Arc;

use chrono::{Timelike, Utc};
use hangar_core::cap_tune::Usage;
use hangar_core::enums::{AccessLevel, Closure, RunStatus, TriggerKind};
use hangar_core::fixall::Left;
use hangar_core::model::{Run, RunContext, new_id};
use hangar_core::tune::{Suggestion, SuggestionStatus};
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::fixall::{Applied, Pick, SafeFixes};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::{Engine, EngineError};
use hangar_store::{AuditFilter, Store};
use serde_json::{Value, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn sha(text: &str) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).expect("read")
}

const GOOD: &str = "name: Note\ndescription: Writes a note\nsteps:\n  - title: Read\n    instructions: Read the thread.\n  - title: Write\n    instructions: Two sentences.\ncapabilities:\n  tools: [rg]\n";
const NOTE: &str = "automations/note/automation.yaml";
const CI: &str = "name: CI\nsteps:\n  - { title: Read the PRs }\ncapabilities:\n  connectors: { github: write }\n  tools: [gh]\n";
const CI_FILE: &str = "automations/ci/automation.yaml";

fn broken_note() -> String {
    GOOD.replace("description: Writes a note", "description: Note: writes a note")
}

struct H {
    home: tempfile::TempDir,
    packs: tempfile::TempDir,
    e: Engine,
}

fn harness() -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let packs = tempfile::tempdir().expect("packs");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(
        r,
        "connectors.yaml",
        "github:\n  name: GitHub\n  levels:\n    read: [\"Bash(gh pr view *)\"]\n    write: [\"Bash(gh pr comment *)\"]\n  hosts: [api.github.com]\n",
    );
    write(r, NOTE, &broken_note());
    write(r, CI_FILE, CI);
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

/// Twelve finished runs over six days that only read with gh, so `suggest_grants` lowers github to read.
async fn twelve_reads(e: &Engine) {
    for i in 0..12 {
        let now = Utc::now();
        let since_midnight = |t: chrono::NaiveTime| chrono::Duration::seconds(i64::from(t.num_seconds_from_midnight()));
        let back = chrono::Duration::hours(1).min(since_midnight(now.time())).min(since_midnight(now.with_timezone(&chrono::Local).time()));
        let at = now - chrono::Duration::days((i % 6) as i64) - (back - chrono::Duration::seconds(1)).max(chrono::Duration::zero());
        let usage = Usage {
            programs: vec!["gh".into()],
            used_programs: vec!["gh".into()],
            connectors: [("github".to_string(), AccessLevel::Write)].into(),
            used_levels: [("github".to_string(), AccessLevel::Read)].into(),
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

#[tokio::test]
async fn the_preview_lists_every_safe_fix_and_writes_nothing() {
    let h = harness();
    twelve_reads(&h.e).await;
    h.e.suggest_grants("ci").await.expect("judged");
    let before = (read(h.home.path(), NOTE), read(h.home.path(), CI_FILE));
    let s = h.e.safe_fixes_preview().await.expect("lists");
    assert_eq!(ids(&s).len(), 3, "{:#?}", s.fixes);
    let kinds: Vec<&str> = s.fixes.iter().map(|f| f.kind).collect();
    assert_eq!(kinds, ["definition", "level", "reindex"]);
    let def = &s.fixes[0];
    assert_eq!((def.id.as_str(), def.who.as_str(), def.goes_live), ("definition:automations/note/automation.yaml", "note", true));
    assert_eq!(def.words, "Quote the value on line 2");
    assert_eq!(
        def.diff[1..],
        [["-".to_string(), "description: Note: writes a note".into()], ["+".into(), "description: \"Note: writes a note\"".into()]]
    );
    let level = &s.fixes[1];
    assert!(level.words.starts_with("Lower github from write to read") && level.proof.contains("write → read"), "{level:#?}");
    assert!(level.diff.iter().any(|d| d[0] == "+" && d[1].contains("github: read")));
    let pack = &s.fixes[2];
    assert_eq!((pack.id.as_str(), pack.file.clone(), pack.diff.len()), ("reindex:notes", None, 0));
    assert!(s.last.is_none() && s.left_out.is_empty(), "{:#?}", s.left_out);
    // Showing it wrote and recorded nothing.
    assert_eq!((read(h.home.path(), NOTE), read(h.home.path(), CI_FILE)), before);
    assert!(audit(&h.e, "definition.").await.is_empty() && audit(&h.e, "health.").await.is_empty());
    assert!(!h.e.registry().automations.contains_key("note"), "still not loaded");
    assert!(h.e.knowledge_index("notes").expect("view").index.is_none(), "not indexed");
}

#[tokio::test]
async fn one_confirm_applies_each_fix_with_its_own_audit_row_and_one_health_row_of_counts() {
    let h = harness();
    twelve_reads(&h.e).await;
    h.e.suggest_grants("ci").await.expect("judged");
    let s = h.e.safe_fixes().await.expect("lists");
    let done = h.e.apply_safe_fixes(&picks(&s)).await.expect("applies");
    assert_eq!((done.applied, done.refused), (3, 0), "{:#?}", done.results);
    assert!(done.results.iter().all(|r| r.applied && r.why.is_none() && r.refusal.is_none() && r.fix.is_some()));
    assert_eq!(done.results[0].words, "Quote the value on line 2", "a result reads like the list: a sentence start");
    assert_eq!(s.fixes[0].proof, "wording only", "the page adds that the file then loads, once");
    assert!(read(h.home.path(), NOTE).contains("description: \"Note: writes a note\""));
    assert!(read(h.home.path(), CI_FILE).contains("github: read"));
    assert!(h.e.registry().automations.contains_key("note"), "it loads and runs again");
    assert_eq!(h.e.knowledge_index("notes").expect("view").index.expect("indexed").generation, 1);
    // Each fix keeps its own audit row, with the batch it was one of.
    let fixed = &audit(&h.e, "definition.fixed").await[0];
    assert_eq!(
        (fixed.detail["batch"].as_str(), fixed.detail["batch_n"].clone(), fixed.detail["batch_of"].clone()),
        (Some(done.batch.as_str()), json!(1), json!(3))
    );
    assert_eq!((fixed.detail["source"].as_str(), fixed.detail["access"].clone()), (Some("hangar"), json!(false)));
    let tuned = &audit(&h.e, "definition.tuned").await[0];
    assert_eq!((tuned.detail["batch"].as_str(), tuned.detail["batch_n"].clone()), (Some(done.batch.as_str()), json!(2)));
    // The batch's own row holds counts only: no file, no text.
    let rows = audit(&h.e, "health.fix_all").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].detail, json!({ "batch": done.batch, "applied": 3, "refused": 0, "left_out": 0 }));
    // History says so on the automation it changed.
    let history = h.e.history("automation:note", None).await.expect("history");
    assert_eq!(history.rows[0].what, "Fixed: quote the value on line 2 · 1 of 3 in one Fix all safe");
    let ci = h.e.history("automation:ci", None).await.expect("history");
    assert!(ci.rows[0].what.ends_with("2 of 3 in one Fix all safe"), "{}", ci.rows[0].what);
    // It is offered no more, and the batch can be undone.
    let again = h.e.safe_fixes().await.expect("lists");
    assert!(again.fixes.is_empty());
    assert_eq!(again.last.expect("last").fixes.len(), 3);
}

#[tokio::test]
async fn a_widening_is_never_in_the_list_and_never_applied_even_when_forged() {
    let h = harness();
    let r = h.home.path();
    // A misspelt capabilities key: Hangar can rename it, but that line is not wording, so the fix is left out.
    write(r, "automations/typo/automation.yaml", &GOOD.replace("capabilities:", "capabilites:"));
    // A suggestion that would raise a level (never made by Hangar; forged here): a widening.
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
    assert!(s.fixes.iter().all(|f| f.id != "definition:automations/typo/automation.yaml" && f.id != "level:wide"), "{:#?}", s.fixes);
    let kinds = |what: &str| s.left_out.iter().find(|l| l.what.contains(what)).map(|l| l.kind);
    assert_eq!(kinds("automations/typo/automation.yaml"), Some(Left::Widens), "{:#?}", s.left_out);
    // Hangar re-judges every pending grant suggestion, and one that raises a level is stale at once: never listed.
    assert!(kinds("destructive").is_none());
    assert_eq!(h.e.suggestion("wide").await.expect("view").suggestion.status, SuggestionStatus::Stale);
    // Forged picks are refused, with nothing written.
    let typo_before = read(r, "automations/typo/automation.yaml");
    let ci_before = read(r, CI_FILE);
    let forged = [
        Pick { id: "definition:automations/typo/automation.yaml".into(), hash: sha(&typo_before) },
        Pick { id: "level:wide".into(), hash: sha(&ci_before) },
    ];
    let done = h.e.apply_safe_fixes(&forged).await.expect("answers");
    assert_eq!((done.applied, done.refused), (0, 2));
    assert_eq!(done.results.iter().map(|r| r.refusal).collect::<Vec<_>>(), [Some("unsafe"), Some("stale")], "{:#?}", done.results);
    assert_eq!((read(r, "automations/typo/automation.yaml"), read(r, CI_FILE)), (typo_before, ci_before));
    assert!(audit(&h.e, "definition.").await.is_empty());
}

#[tokio::test]
async fn a_problem_hangar_cannot_fix_alone_a_held_automation_and_a_remote_pack_stay_out_with_why() {
    let h = harness();
    let r = h.home.path();
    write(
        r,
        "automations/lost/automation.yaml",
        "name: Lost\nsteps:\n  - title: Read\n     instructions: Read it.\n  - title: Write\n    instructions: Write it.\n",
    );
    write(
        r,
        "automations/held/automation.yaml",
        &GOOD.replace("description: Writes a note", "description: Held: writes a note").replace("Note", "Held"),
    );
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
    assert_eq!(ids(&s), ["definition:automations/note/automation.yaml", "reindex:notes"]);
    let left = |what: &str| s.left_out.iter().find(|l| l.what.contains(what)).unwrap_or_else(|| panic!("{what} in {:#?}", s.left_out));
    assert_eq!(left("lost/automation.yaml").kind, Left::NeedsTool);
    assert_eq!(left("held/automation.yaml").kind, Left::Held);
    let web = left("Reindex web");
    assert_eq!((web.kind, web.link.as_deref()), (Left::Remote, Some("#/knowledge/web")));
    // A forged pick of a held automation's file or a remote pack is refused.
    let held = sha(&read(r, "automations/held/automation.yaml"));
    let forged = [
        Pick { id: "definition:automations/held/automation.yaml".into(), hash: held },
        Pick { id: "reindex:web".into(), hash: "x".into() },
        Pick { id: "mystery:x".into(), hash: "x".into() },
    ];
    let done = h.e.apply_safe_fixes(&forged).await.expect("answers");
    assert_eq!(done.results.iter().map(|r| r.refusal).collect::<Vec<_>>(), [Some("unsafe"), Some("unsafe"), Some("gone")]);
    assert!(read(r, "automations/held/automation.yaml").contains("Held: writes"), "untouched");
}

#[tokio::test]
async fn a_file_changed_since_the_preview_is_refused_with_nothing_written_and_the_others_go_on() {
    let h = harness();
    twelve_reads(&h.e).await;
    h.e.suggest_grants("ci").await.expect("judged");
    let s = h.e.safe_fixes().await.expect("lists");
    let edited = format!("{}# edited by hand\n", broken_note());
    write(h.home.path(), NOTE, &edited);
    write(h.home.path(), CI_FILE, &format!("{CI}# edited too\n"));
    let done = h.e.apply_safe_fixes(&picks(&s)).await.expect("answers");
    assert_eq!((done.applied, done.refused), (1, 2), "{:#?}", done.results);
    let def = outcome(&done, "definition:automations/note/automation.yaml");
    assert_eq!((def.refusal, def.applied, def.fix.clone()), (Some("stale"), false, None));
    assert_eq!((def.words.as_str(), def.who.as_str()), ("Fix automations/note/automation.yaml", "note"));
    assert_eq!(outcome(&done, &s.fixes[1].id).words, "Lower a connector level");
    assert_eq!(outcome(&done, &s.fixes[1].id).who, "ci");
    assert!(def.why.as_deref().unwrap_or_default().contains("changed since the preview"));
    assert_eq!(outcome(&done, &s.fixes[1].id).refusal, Some("stale"));
    assert!(outcome(&done, "reindex:notes").applied, "the pack did not change");
    assert_eq!(read(h.home.path(), NOTE), edited, "nothing written to a stale file");
    assert!(read(h.home.path(), CI_FILE).contains("github: write"));
    assert!(audit(&h.e, "definition.").await.is_empty(), "a refused fix is not audited as a change");
    let health = &audit(&h.e, "health.fix_all").await[0];
    assert_eq!((health.detail["applied"].clone(), health.detail["refused"].clone()), (json!(1), json!(2)));
}

#[tokio::test]
async fn a_fix_that_would_not_load_whole_is_put_back_and_named() {
    let h = harness();
    // The quote fix makes the file parse, but it then links a skill that does not exist: a batch keeps only whole files.
    write(h.home.path(), NOTE, &format!("{}skills: [missing]\n", broken_note()));
    h.e.reload();
    let s = h.e.safe_fixes().await.expect("lists");
    let def = s.fixes.iter().find(|f| f.kind == "definition").expect("offered, as the file alone loads");
    let before = read(h.home.path(), NOTE);
    let done = h.e.apply_safe_fixes(&[Pick { id: def.id.clone(), hash: def.hash.clone() }]).await.expect("answers");
    let r = outcome(&done, &def.id);
    assert_eq!((r.refusal, r.applied), (Some("no_load"), false), "{r:#?}");
    assert!(r.why.as_deref().unwrap_or_default().contains("put back"), "{r:#?}");
    assert_eq!(read(h.home.path(), NOTE), before, "the file is exactly as it was");
    assert!(audit(&h.e, "definition.").await.is_empty());
    assert!(h.e.last_batch().await.expect("last").is_none(), "nothing to undo");
}

#[tokio::test]
async fn undo_puts_every_file_back_exactly_and_keeps_one_changed_since() {
    let h = harness();
    let r = h.home.path();
    twelve_reads(&h.e).await;
    h.e.suggest_grants("ci").await.expect("judged");
    let (note_before, ci_before) = (read(r, NOTE), read(r, CI_FILE));
    let s = h.e.safe_fixes().await.expect("lists");
    let done = h.e.apply_safe_fixes(&picks(&s)).await.expect("applies");
    assert_eq!(done.applied, 3);
    let undone = h.e.undo_safe_fixes(&done.batch, None).await.expect("undoes");
    assert_eq!((undone.undone, undone.kept), (3, 0), "{:#?}", undone.results);
    assert_eq!((read(r, NOTE), read(r, CI_FILE)), (note_before.clone(), ci_before.clone()), "exact");
    let pack = undone.results.iter().find(|u| u.who == "notes").expect("pack");
    assert_eq!(pack.why.as_deref(), Some("nothing to undo: reindex again to go back"));
    assert!(undone.last.is_none(), "nothing left to undo");
    assert_eq!(audit(&h.e, "definition.fix_undone").await.len(), 1);
    assert_eq!(audit(&h.e, "definition.untuned").await.len(), 1);
    let history = h.e.history("automation:note", None).await.expect("history");
    assert_eq!(history.rows[0].what, "Fix undone: quote the value on line 2; the file is as before");
    // Again: it is already undone.
    let twice = h.e.undo_safe_fixes(&done.batch, None).await.expect("answers");
    assert_eq!((twice.undone, twice.kept), (0, 3));
    assert!(twice.results.iter().all(|u| u.why.as_deref() == Some("it is already undone")));

    // A file changed since the fix is kept, named, and the rest is still put back.
    let other_before = GOOD.replace("name: Note", "name: Other").replace("description: Writes a note", "description: Other: writes");
    write(r, "automations/other/automation.yaml", &other_before);
    h.e.reload();
    let s = h.e.safe_fixes().await.expect("lists again");
    assert_eq!(
        ids(&s),
        ["definition:automations/note/automation.yaml", "definition:automations/other/automation.yaml"],
        "a used suggestion and an indexed pack are not offered again"
    );
    let done = h.e.apply_safe_fixes(&picks(&s)).await.expect("applies again");
    assert_eq!(done.applied, 2, "{:#?}", done.results);
    let mine = read(r, NOTE) + "# my edit\n";
    write(r, NOTE, &mine);
    let undone = h.e.undo_safe_fixes(&done.batch, None).await.expect("answers");
    assert_eq!((undone.undone, undone.kept), (1, 1), "{:#?}", undone.results);
    let kept = undone.results.iter().find(|u| !u.undone).expect("kept");
    assert!(kept.why.as_deref().unwrap_or_default().contains("changed since the fix"), "{kept:#?}");
    assert_eq!(read(r, NOTE), mine, "your edit is not lost");
    assert_eq!(read(r, "automations/other/automation.yaml"), other_before, "the other file went back");
    assert_eq!(read(r, CI_FILE), ci_before);
    assert_eq!(undone.last.expect("still open").fixes.iter().filter(|f| f.state == "applied").count(), 1);

    // Undoing one fix on its own; one that is not in the batch is not found.
    assert!(matches!(h.e.undo_safe_fixes(&done.batch, Some("nope")).await, Err(EngineError::NotFound(_))));
    assert!(matches!(h.e.undo_safe_fixes("nope", None).await, Err(EngineError::NotFound(_))));
}

#[tokio::test]
async fn a_level_changed_since_is_kept_and_a_file_put_back_by_hand_settles_its_record() {
    let h = harness();
    let r = h.home.path();
    twelve_reads(&h.e).await;
    h.e.suggest_grants("ci").await.expect("judged");
    let s = h.e.safe_fixes().await.expect("lists");
    let done = h.e.apply_safe_fixes(&picks(&s)).await.expect("applies");
    // The note file is put back by hand; the level file is edited.
    write(r, NOTE, &broken_note());
    write(r, CI_FILE, &format!("{}# edit\n", read(r, CI_FILE)));
    let undone = h.e.undo_safe_fixes(&done.batch, None).await.expect("answers");
    let by_who = |w: &str| undone.results.iter().find(|u| u.who == w).expect("result");
    assert!(by_who("note").undone, "it is already as it was before");
    assert!(!by_who("ci").undone && by_who("ci").why.as_deref().unwrap_or_default().contains("changed since the fix"));
    assert!(read(r, CI_FILE).contains("github: read"), "kept");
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
    assert!(read(h.home.path(), NOTE).contains("Note: writes a note") && !read(h.home.path(), NOTE).contains('"'));
    assert!(audit(&h.e, "definition.").await.is_empty() && audit(&h.e, "health.").await.is_empty());
}

#[tokio::test]
async fn a_stale_pack_refresh_is_named_apart_with_a_link_and_a_pack_changed_since_is_not_indexed() {
    let h = harness();
    // The pack's own freshness limit has passed and it was never refreshed: Health warns, and Fix all safe says it
    // stays the owner's click, linking the Knowledge page.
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
    // A pack that changed after the preview is not indexed on that confirm.
    let pack = s.fixes.iter().find(|f| f.kind == "reindex").expect("reindex");
    write(h.packs.path(), "more.md", "# More\nNew.\n");
    let done = h.e.apply_safe_fixes(&[Pick { id: pack.id.clone(), hash: pack.hash.clone() }]).await.expect("answers");
    assert_eq!(outcome(&done, &pack.id).refusal, Some("stale"));
    assert!(h.e.knowledge_index("notes").expect("view").index.is_none());
    // A pack that is not behind any more is not offered, and one that is gone is not found.
    h.e.index_pack("notes").await.expect("indexed");
    let gone = Pick { id: "reindex:nope".into(), hash: "x".into() };
    let stale = Pick { id: pack.id.clone(), hash: pack.hash.clone() };
    let done = h.e.apply_safe_fixes(&[gone, stale]).await.expect("answers");
    assert_eq!(done.results.iter().map(|r| r.refusal).collect::<Vec<_>>(), [Some("gone"), Some("stale")]);
    assert!(!h.e.safe_fixes().await.expect("lists").fixes.iter().any(|f| f.kind == "reindex"));
}

#[tokio::test]
async fn fixes_in_a_skill_and_a_pack_definition_are_wording_and_the_profile_and_settings_are_never_in() {
    let h = harness();
    let r = h.home.path();
    write(r, "skills/triage/SKILL.md", "---\nname: Triage\ndescription: Sort: PRs\n---\nBody\n");
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\nbudget: [\n");
    h.e.reload();
    let s = h.e.safe_fixes().await.expect("lists");
    assert!(ids(&s).contains(&"definition:skills/triage/SKILL.md"), "{:#?}", s);
    assert!(!ids(&s).iter().any(|i| i.contains("hangar.yaml")), "settings are never fixed in a batch");
    let done = h.e.apply_safe_fixes(&picks(&s).into_iter().filter(|p| p.id.contains("SKILL")).collect::<Vec<_>>()).await.expect("applies");
    assert_eq!(done.applied, 1, "{:#?}", done.results);
    assert!(read(r, "skills/triage/SKILL.md").contains("description: \"Sort: PRs\""));
    let value: Value = serde_json::to_value(&done).expect("json");
    assert!(!value.to_string().contains("Sort: PRs"), "the result carries no file text");
}

#[tokio::test]
async fn a_pick_of_something_that_is_not_there_or_not_a_level_or_held_is_refused_with_why() {
    let h = harness();
    let r = h.home.path();
    twelve_reads(&h.e).await;
    let made = h.e.suggest_grants("ci").await.expect("judged");
    let level = format!("level:{}", made[0].id);
    let hash = sha(&read(r, CI_FILE));
    // A file with no problem, a suggestion that does not exist, and a schedule suggestion (not a connector level).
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
    let picks = [
        Pick { id: "definition:automations/ci/automation.yaml".into(), hash: hash.clone() },
        Pick { id: "level:missing".into(), hash: hash.clone() },
        Pick { id: "level:sched".into(), hash: hash.clone() },
    ];
    let done = h.e.apply_safe_fixes(&picks).await.expect("answers");
    let why = |i: usize| (done.results[i].refusal, done.results[i].why.clone().unwrap_or_default());
    assert_eq!(why(0).0, Some("gone"));
    assert_eq!(why(1).0, Some("gone"));
    assert_eq!((why(2).0, why(2).1.contains("not a connector level")), (Some("unsafe"), true), "{:?}", why(2));
    // A held automation's level is refused when forged, and is never listed (its suggestion goes stale).
    h.e.store().trip("ci", "some-run").await.expect("trip");
    let done = h.e.apply_safe_fixes(&[Pick { id: level.clone(), hash }]).await.expect("answers");
    assert_eq!(done.results[0].refusal, Some("unsafe"));
    assert!(done.results[0].why.as_deref().unwrap_or_default().contains("held"));
    assert_eq!(read(r, CI_FILE), CI);
    let s = h.e.safe_fixes().await.expect("lists");
    assert!(s.fixes.iter().all(|f| f.kind != "level"));
    assert_eq!(h.e.suggestion(level.trim_start_matches("level:")).await.expect("view").suggestion.status, SuggestionStatus::Stale);
}

#[tokio::test]
async fn a_fix_whose_record_lacks_what_undo_needs_is_kept_not_guessed() {
    let h = harness();
    let now = Utc::now();
    let row = |id: &str, kind: &str| hangar_store::BatchFix {
        id: id.into(),
        batch: "b".into(),
        seq: 0,
        kind: kind.into(),
        subject: "x".into(),
        file: None,
        words: "a fix".into(),
        suggestion_id: None,
        before: None,
        after: None,
        after_hash: None,
        state: "applied".into(),
        applied_at: now,
        reverted_at: None,
    };
    h.e.store().add_batch_fix(row("d", "definition")).await.expect("adds");
    h.e.store().add_batch_fix(row("l", "level")).await.expect("adds");
    let undone = h.e.undo_safe_fixes("b", None).await.expect("answers");
    assert_eq!((undone.undone, undone.kept), (0, 2));
    assert!(undone.results.iter().all(|u| u.why.as_deref().unwrap_or_default().contains("will not guess")), "{:#?}", undone.results);
    assert_eq!(undone.last.expect("still open").fixes.len(), 2);
}

#[tokio::test]
async fn a_file_too_large_or_with_an_unset_profile_value_is_left_out_with_why() {
    let h = harness();
    let r = h.home.path();
    write(r, "automations/huge/automation.yaml", &format!("name: Huge\ndescription: Big: {}\n", "x".repeat(200 * 1024)));
    write(
        r,
        "automations/profiled/automation.yaml",
        "name: Profiled\ndescription: \"Mail {{profile.nobody}}\"\nsteps:\n  - title: t\n    instructions: i\n",
    );
    h.e.reload();
    let s = h.e.safe_fixes().await.expect("lists");
    let left = |what: &str| s.left_out.iter().find(|l| l.what.contains(what)).unwrap_or_else(|| panic!("{what} in {:#?}", s.left_out));
    assert_eq!(left("huge/automation.yaml").kind, Left::OwnClick);
    assert!(left("huge/automation.yaml").why.contains("too large"));
    assert_eq!(left("profiled/automation.yaml").kind, Left::NeedsTool);
    assert!(left("profiled/automation.yaml").why.contains("Settings"));
}
