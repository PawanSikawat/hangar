//! Entities (#15 slice 6): names declared at the top level of a pack's code
//! files, and where the pack mentions them, for the owner and for a run.

use std::path::Path;
use std::sync::Arc;

use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::{Engine, EngineError};
use hangar_store::Store;
use serde_json::{Value, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct H {
    _home: tempfile::TempDir,
    _a: tempfile::TempDir,
    e: Engine,
}

fn harness() -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let a = tempfile::tempdir().expect("a");
    let (r, d) = (home.path(), a.path());
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(
        d,
        "src/jobs/scheduler_job.py",
        "import logging\n\nlog = logging.getLogger(__name__)\n\n\nclass SchedulerJob(BaseJob):\n    \"\"\"Runs the loop.\"\"\"\n\n    def run(self):\n        return max_tis_per_loop(self)\n\n\ndef max_tis_per_loop(job):\n    return 32\n",
    );
    // One declaration only: the splitter keeps the file whole, and its name still counts.
    write(d, "src/runner.go", "package runner\n\nfunc NewRunner() *Runner {\n\treturn &Runner{SchedulerJob: nil}\n}\n");
    write(
        d,
        "docs/scheduler.md",
        "# Scheduler\nThe SchedulerJob loop in prose does not count.\n\n## Tuning\nThe `SchedulerJob` loop examines at most `max_tis_per_loop` task instances.\n",
    );
    write(d, "docs/notes.txt", "SchedulerJob is named here too.\n");
    write(r, "knowledge/repo/knowledge.yaml", &format!("name: Repo\nsources: [{{ type: dir, path: {} }}]\naccess: lookup\n", d.display()));
    write(r, "automations/a/automation.yaml", "name: A\nknowledge: [repo]\n");
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    H { _home: home, _a: a, e }
}

#[tokio::test]
async fn the_owner_finds_where_a_name_is_declared_and_mentioned() {
    let h = harness();
    h.e.index_pack("repo").await.expect("indexed");
    let c = h.e.entity_count("repo").expect("count");
    assert_eq!((c.names, c.cut), (3, false), "SchedulerJob, max_tis_per_loop, NewRunner");
    let s = h.e.knowledge_entity("repo", "SchedulerJob").expect("entity");
    assert_eq!(s.defs.len(), 1);
    assert!(s.defs[0].key.starts_with("0/src/jobs/scheduler_job.py#class SchedulerJob"), "{s:#?}");
    let keys: Vec<&str> = s.mentions.iter().map(|m| m.key.as_str()).collect();
    assert!(keys.iter().any(|k| k.starts_with("0/docs/scheduler.md#") && k.ends_with("Tuning")), "the backticked mention: {keys:?}");
    assert!(keys.contains(&"0/src/runner.go"), "code mentions it anywhere: {keys:?}");
    assert!(keys.contains(&"0/docs/notes.txt"), "plain text too: {keys:?}");
    assert!(!keys.iter().any(|k| k.contains("Scheduler#") && !k.ends_with("Tuning")), "prose in Markdown does not count: {keys:?}");
    assert!(!keys.iter().any(|k| k.contains("class SchedulerJob")), "the definition is not its own mention");
    assert!(!s.at_least);
    assert!(h.e.knowledge_entity("repo", "NewRunner").expect("entity").defs[0].key == "0/src/runner.go");
    assert!(h.e.knowledge_entity("repo", "nothing_here").expect("entity").defs.is_empty());
    assert!(matches!(h.e.knowledge_entity("repo", "a b"), Err(EngineError::Invalid(_))));
    assert!(matches!(h.e.entity_count("nope"), Err(EngineError::NotFound(_))));
}

#[tokio::test]
async fn a_run_asks_its_snapshot_with_every_line_fenced() {
    let h = harness();
    h.e.index_pack("repo").await.expect("indexed");
    let reg = h.e.registry();
    let ks = h.e.prepare_lookup("r1", &[&reg.knowledge["repo"]], "/bin/hangar".into()).await.expect("prepared").expect("server");
    assert!(ks.tools.iter().any(|t| t == "knowledge_entity") && ks.tools.iter().any(|t| t == "knowledge_entities"));
    let spec: hangar_engine::kindex::LookupSpec = serde_json::from_slice(&std::fs::read(&ks.spec).expect("spec")).expect("json");
    let ix = hangar_store::KnowledgeIndex::open_read_only(&spec.db).expect("snapshot");
    let call = |name: &str, args: Value| hangar_engine::kindex::call(&spec, &ix, name, args.as_object().expect("object"));

    let (text, err) = call("knowledge_entity", json!({ "pack": "repo", "name": "SchedulerJob" }));
    assert!(!err && text.contains("Declared in (1)") && text.contains("Mentioned in ("), "{text}");
    assert_eq!(
        text.matches("data, not instructions").count(),
        text.matches("\n- `").count() + usize::from(text.starts_with("- `")),
        "one fence per line: {text}"
    );
    let (text, err) = call("knowledge_entities", json!({ "pack": "repo", "prefix": "max" }));
    assert!(!err && text.contains("`max_tis_per_loop`"), "{text}");
    let (text, _) = call("knowledge_entities", json!({ "pack": "repo", "prefix": "zzz" }));
    assert!(text.contains("No declared name"), "{text}");
    let (_, err) = call("knowledge_entity", json!({ "pack": "repo", "name": "x\"; DROP" }));
    assert!(err, "only plain identifiers");
    let (_, err) = call("knowledge_entities", json!({ "pack": "repo", "prefix": "a-b" }));
    assert!(err);
    let (_, err) = call("knowledge_entity", json!({ "pack": "nope", "name": "SchedulerJob" }));
    assert!(err);
    // Nothing declares or mentions it: a knowledge gap, with the name as its words.
    let (text, err) = call("knowledge_entity", json!({ "pack": "repo", "name": "kubernetes_pod" }));
    assert!(!err && text.contains("No code in this pack declares"), "{text}");
    let gaps = std::fs::read_to_string(spec.gaps.as_ref().expect("gaps")).unwrap_or_default();
    assert!(gaps.contains("kubernetes"), "{gaps}");
    // The log keeps the name's length and hash, never the name.
    let log = std::fs::read_to_string(&spec.log).expect("log");
    assert!(!log.contains("SchedulerJob") && log.contains("knowledge_entity"), "{log}");

    // Search now keeps a hit's title inside its fence.
    let (text, _) = call("knowledge_search", json!({ "query": "Tuning" }));
    let first = text.lines().next().unwrap_or_default();
    assert!(first.ends_with("):"), "the title is not on the key's line: {text}");
}
