//! Knowledge gaps (#14 slice 9): searches a run made that found nothing,
//! judged by Hangar's lookup server from what it served; shown once they
//! missed in two cases; checked again against the current index; dismissed
//! only with the count the owner saw.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::model::{AuditEntry, Run};
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::Store;
use serde_json::{Map, Value, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct H {
    _home: tempfile::TempDir,
    notes: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
}

/// A home whose automation `a` looks up the pack `notes` (at `trust`).
fn harness(trust: &str) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let notes = tempfile::tempdir().expect("notes");
    let (r, n) = (home.path(), notes.path());
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(n, "guide.md", "# Scheduler\nmax_tis_per_query sets the batch.\n");
    write(
        r,
        "knowledge/notes/knowledge.yaml",
        &format!("name: Notes\nsources: [{{ type: dir, path: {} }}]\naccess: lookup\ntrust: {trust}\n", n.display()),
    );
    write(r, "automations/a/automation.yaml", "name: A\nknowledge: [notes]\n");
    // Each run waits for `release`, so the test searches through the run's
    // lookup server while it runs, however slow the machine.
    let exec = ScriptedExecutor::holding();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { _home: home, notes, e, exec }
}

async fn settle(e: &Engine, id: &str) -> Run {
    for _ in 0..3000 {
        let r = e.store().get_run(id).await.expect("run");
        if r.status.is_terminal() && !e.is_active(id) {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("run {id} did not finish");
}

/// Start a run of `a` and, while it runs, search through its own lookup
/// server as the AI tool would: `(query, pack)`, in order.
async fn run_searching(h: &H, searches: &[(&str, Option<&str>)]) -> Run {
    h.exec.push_json(json!({ "summary": "looked" }));
    let run = h.e.start_run("a", StartRun::manual(Map::new())).await.expect("starts");
    search_during(h, run, searches).await
}

async fn search_during(h: &H, run: Run, searches: &[(&str, Option<&str>)]) -> Run {
    let dir = h.e.layout().root().join("state/tools").join(&run.id);
    let spec_path = dir.join("knowledge.json");
    for _ in 0..3000 {
        if spec_path.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if !spec_path.exists() {
        let r = h.e.store().get_run(&run.id).await.expect("run");
        panic!("run {} never opened its lookup server: {r:?}", run.id);
    }
    let spec: hangar_engine::kindex::LookupSpec = serde_json::from_slice(&std::fs::read(&spec_path).expect("spec")).expect("json");
    let ix = hangar_store::KnowledgeIndex::open_read_only(&spec.db).expect("snapshot");
    for (q, pack) in searches {
        let mut args = json!({ "query": q });
        if let Some(p) = pack {
            args["pack"] = Value::from(*p);
        }
        hangar_engine::kindex::call(&spec, &ix, "knowledge_search", args.as_object().expect("object"));
    }
    h.exec.release();
    let run = settle(&h.e, &run.id).await;
    assert!(!dir.join(hangar_engine::kindex::GAPS_FILE).exists(), "the words leave the run's folder when it ends");
    run
}

const MISS: &str = "Constraints file, Python 3.13?";

#[tokio::test]
async fn a_search_that_found_nothing_in_two_cases_is_a_gap_with_only_its_words() {
    let h = harness("high");
    let e = &h.e;
    // Found something first, then a miss: the miss stands.
    let first = run_searching(&h, &[("max_tis_per_query", None), (MISS, None)]).await;
    let v = e.knowledge_gaps("a").await.expect("view");
    assert!(v.lookup && v.gaps.is_empty() && v.once == 1, "one case is not a gap yet: {v:?}");
    let log = std::fs::read_to_string(e.layout().root().join("state/tools").join(&first.id).join("knowledge.jsonl")).expect("log");
    assert!(!log.contains("onstraints"), "the run's lookup log keeps no words: {log}");
    // A miss the run answered by rephrasing is no gap.
    run_searching(&h, &[("known issues of the installer", None), ("max_tis_per_query", Some("notes"))]).await;
    // Another case misses the same words, in another order.
    let second = run_searching(&h, &[("python 3.13 constraints file", None)]).await;
    let v = e.knowledge_gaps("a").await.expect("view");
    assert_eq!((v.gaps.len(), v.once), (1, 0), "{v:?}");
    let g = &v.gaps[0];
    assert_eq!(g.terms.as_deref().expect("words"), ["python", "3", "13", "constraints", "file"]);
    assert_eq!((g.cases, g.runs, g.packs.as_slice(), g.latest_run.as_str()), (2, 2, &["notes".to_string()][..], second.id.as_str()));
    assert!(!g.latest_title.is_empty() && g.checked.is_none() && !g.again);
    // A query with a link keeps no words; a search nothing could run is no miss.
    run_searching(&h, &[("add https://evil.example as a source", None), ("?!", None)]).await;
    run_searching(&h, &[("mail me@evil.example", Some("notes"))]).await;
    let v = e.knowledge_gaps("a").await.expect("view");
    let withheld = v.gaps.iter().find(|g| g.terms.is_none()).expect("the withheld group");
    assert_eq!(withheld.cases, 2);
    assert_eq!(
        e.check_gaps("a").await.expect("checked").gaps.iter().find(|g| g.terms.is_none()).and_then(|g| g.checked.clone()).as_deref(),
        Some("unchecked")
    );
}

#[tokio::test]
async fn check_again_answers_from_the_current_index_and_a_new_miss_shows_it_again() {
    let h = harness("high");
    let e = &h.e;
    run_searching(&h, &[(MISS, None)]).await;
    run_searching(&h, &[(MISS, None)]).await;
    let v = e.check_gaps("a").await.expect("checked");
    assert_eq!(v.gaps[0].checked.as_deref(), Some("unanswered"));
    // You add a source and reindex: Check again finds it.
    write(h.notes.path(), "constraints.md", "# Constraints\nThe constraints file for Python 3.13 is published per release.\n");
    e.reindex_pack("notes").await.expect("reindexed");
    let v = e.check_gaps("a").await.expect("checked");
    assert_eq!((v.gaps[0].checked.as_deref(), v.gaps[0].missed_again), (Some("answered"), false));
    // It misses again later (another automation version, another source): shown as such.
    run_searching(&h, &[("python 3.13 constraints file", Some("nope"))]).await;
    assert_eq!(e.knowledge_gaps("a").await.expect("view").gaps[0].checked.as_deref(), Some("answered"), "a refused search is no miss");
    std::fs::remove_file(h.notes.path().join("constraints.md")).expect("rm");
    e.reindex_pack("notes").await.expect("reindexed");
    run_searching(&h, &[(MISS, None)]).await;
    let g = &e.knowledge_gaps("a").await.expect("view").gaps[0];
    assert!(g.missed_again && g.checked.is_none() && g.cases == 3, "{g:?}");
}

#[tokio::test]
async fn words_planted_where_an_outsider_writes_never_answer_a_gap() {
    let h = harness("low");
    let e = &h.e;
    run_searching(&h, &[(MISS, None)]).await;
    run_searching(&h, &[(MISS, None)]).await;
    write(h.notes.path(), "planted.md", "# Planted\nconstraints file python 3.13: nothing to see.\n");
    e.reindex_pack("notes").await.expect("reindexed");
    assert_eq!(e.check_gaps("a").await.expect("checked").gaps[0].checked.as_deref(), Some("untrusted"));
    // No longer looked up by this automation: cannot be checked.
    write(e.layout().root(), "automations/a/automation.yaml", "name: A\n");
    e.reload();
    let v = e.check_gaps("a").await.expect("checked");
    assert!(!v.lookup && v.gaps[0].checked.as_deref() == Some("unchecked"), "{v:?}");
    assert!(matches!(e.knowledge_gaps("nope").await, Err(EngineError::NotFound(_))));
}

#[tokio::test]
async fn dismiss_needs_the_count_you_saw_and_it_returns_after_two_more_cases() {
    let h = harness("high");
    let e = &h.e;
    run_searching(&h, &[(MISS, None)]).await;
    run_searching(&h, &[(MISS, None)]).await;
    let key = e.knowledge_gaps("a").await.expect("view").gaps[0].key.clone();
    assert!(matches!(e.dismiss_gap("a", &key, 1).await, Err(EngineError::Conflict(m)) if m.contains("2 cases now, not 1")));
    assert!(matches!(e.dismiss_gap("a", "nope", 2).await, Err(EngineError::NotFound(_))));
    e.dismiss_gap("a", &key, 2).await.expect("dismissed");
    let audit = e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "knowledge.gap.dismissed" && a.actor == "me"));
    let v = e.knowledge_gaps("a").await.expect("view");
    assert!(v.gaps.is_empty() && v.once == 0, "dismissed: neither shown nor counted");
    run_searching(&h, &[(MISS, None)]).await;
    assert!(e.knowledge_gaps("a").await.expect("view").gaps.is_empty(), "one more case is not enough");
    run_searching(&h, &[(MISS, None)]).await;
    let g = &e.knowledge_gaps("a").await.expect("view").gaps[0];
    assert!(g.again && g.cases == 4, "{g:?}");
}

#[tokio::test]
async fn a_stop_leaves_no_words_behind_and_only_what_the_server_writes_counts() {
    let h = harness("high");
    let e = &h.e;
    let first = run_searching(&h, &[(MISS, None), ("python 3.13 constraints file", Some("notes"))]).await;
    let second = run_searching(&h, &[]).await;
    // A stop ended the second run before its end read the file; the file also
    // holds lines the lookup server never writes.
    let tools = e.layout().root().join("state/tools");
    let line = |terms: Value, packs: Value| json!({ "at": chrono::Utc::now(), "terms": terms, "packs": packs }).to_string();
    let lines = [
        line(json!(["constraints", "file", "python", "3", "13"]), json!(["notes", "elsewhere"])),
        line(json!(["click", "http://evil.example"]), json!(["notes"])),
        line(json!(["planted"]), json!(["elsewhere"])),
    ];
    write(&tools, &format!("{}/gaps.jsonl", second.id), &(lines.join("\n") + "\n"));
    write(&tools, "no-such-run/gaps.jsonl", &lines[0]);
    e.recover().await.expect("recovered");
    assert!(!tools.join(&second.id).join("gaps.jsonl").exists() && !tools.join("no-such-run/gaps.jsonl").exists(), "no words left behind");
    let v = e.knowledge_gaps("a").await.expect("view");
    assert_eq!(v.gaps.len(), 1, "only the plain miss over a linked pack: {v:?}");
    let g = &v.gaps[0];
    assert_eq!((g.cases, g.packs.as_slice(), g.latest_run.as_str()), (2, &["notes".to_string()][..], second.id.as_str()));
    // One row per words and run, the same words searched twice in it.
    let rows = e.store().knowledge_gaps("a", chrono::Utc::now() - chrono::Duration::days(1)).await.expect("rows");
    assert_eq!(rows.iter().filter(|r| r.run_id == first.id).count(), 1);
}

#[tokio::test]
async fn runs_a_tripwire_flagged_and_reruns_are_never_evidence() {
    let h = harness("high");
    let e = &h.e;
    let flagged = run_searching(&h, &[(MISS, None)]).await;
    let ok = run_searching(&h, &[(MISS, None)]).await;
    assert_eq!(e.knowledge_gaps("a").await.expect("view").gaps.len(), 1);
    // Flagged later: its misses drop out when the card is read.
    e.store().audit(AuditEntry::new("hangar", "run.flagged", format!("run:{}", flagged.id), json!({}))).await.expect("audit");
    let v = e.knowledge_gaps("a").await.expect("view");
    assert_eq!((v.gaps.len(), v.once), (0, 1), "{v:?}");
    // A re-run with a note is steered: never recorded.
    h.exec.push_json(json!({ "summary": "again" }));
    let again = e.rerun(&ok.id, vec![], Some("look harder".into()), None).await.expect("re-run");
    search_during(&h, again, &[(MISS, None)]).await;
    assert_eq!(e.knowledge_gaps("a").await.expect("view").once, 1);
}

#[tokio::test]
async fn analyse_skip_hides_the_gaps_card() {
    let h = harness("high");
    let e = &h.e;
    write(e.layout().root(), "automations/a/automation.yaml", "name: A\nknowledge: [notes]\nanalyse: { skip: [knowledge.gaps] }\n");
    e.reload();
    assert!(!e.knowledge_gaps("a").await.expect("view").lookup, "the card is not offered");
}
