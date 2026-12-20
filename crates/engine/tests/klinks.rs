//! Links between documents (#15 slice 4): computed when asked from the
//! indexed text, only inside one source of one pack, never followed out.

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
        "one/README.md",
        "# Readme\nSee [the scheduler](docs/scheduler.md#fine-tuning), [setup](docs/setup.md), [gone](docs/gone.md), \
         [out](https://example.org/x.md), [up](../../x.md) and ![logo](docs/setup.md).\n",
    );
    write(
        d,
        "one/docs/scheduler.md",
        "# Scheduler\nIntro.\n\n## Fine-tuning\nmax_tis_per_query.\n\n## Other\nBack to [readme](../README.md).\n",
    );
    write(d, "one/docs/setup.md", "# Setup\nSee [tuning](scheduler.md#fine-tuning).\n\n```\n[not a link](scheduler.md)\n```\n");
    write(d, "one/notes.txt", "[scheduler](docs/scheduler.md)\n");
    write(d, "one/other.md", "# Other\n[notes](docs/my%20notes.md#use)\n");
    write(d, "one/docs/my notes.md", "# Notes\n\n## Setup\nx\n\n## Use\nFirst see [setup](#setup).\n");
    // Another source of the same pack, with the same paths: never linked across.
    write(d, "two/x.md", "# X\n[s](docs/scheduler.md) and [r](../one/README.md)\n");
    write(d, "two/docs/scheduler.md", "# Other scheduler\n");
    write(
        r,
        "knowledge/notes/knowledge.yaml",
        &format!(
            "name: Notes\nsources: [{{ type: dir, path: {}/one }}, {{ type: dir, path: {}/two }}]\naccess: lookup\n",
            d.display(),
            d.display()
        ),
    );
    write(r, "automations/a/automation.yaml", "name: A\nknowledge: [notes]\n");
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { _home: home, _a: a, e }
}

#[tokio::test]
async fn links_resolve_inside_one_source_and_answer_both_ways() {
    let h = harness();
    let e = &h.e;
    e.index_pack("notes").await.expect("indexed");
    let l = e.knowledge_links("notes", "0/README.md").expect("links");
    let to: Vec<(&str, bool)> = l.to.iter().map(|t| (t.key.as_str(), t.missing)).collect();
    assert_eq!(
        to,
        [("0/docs/scheduler.md#Scheduler/Fine-tuning", false), ("0/docs/setup.md", false), ("0/docs/gone.md", true)],
        "the anchor names a section; a dead link is missing; no URL, nothing above the root, no image"
    );
    assert_eq!(l.from.iter().map(|f| f.doc.as_str()).collect::<Vec<_>>(), ["0/docs/scheduler.md"], "never from another source");
    // A section: only links that name it; links in code do not count.
    let s = e.knowledge_links("notes", "0/docs/scheduler.md#Scheduler/Fine-tuning").expect("links");
    assert!(s.to.is_empty());
    let from: Vec<(&str, Vec<&str>)> =
        s.from.iter().map(|f| (f.doc.as_str(), f.sections.iter().map(|(k, _)| k.as_str()).collect())).collect();
    assert_eq!(from, [("0/README.md", vec!["0/README.md#Readme"]), ("0/docs/setup.md", vec!["0/docs/setup.md#Setup"])]);
    let d = e.knowledge_links("notes", "0/docs/scheduler.md").expect("links");
    assert_eq!(d.to.iter().map(|t| t.key.as_str()).collect::<Vec<_>>(), ["0/README.md"]);
    assert_eq!(d.from.len(), 2);
    // Not Markdown, not there, not a pack.
    assert!(!e.knowledge_links("notes", "0/notes.txt").expect("links").linkable);
    assert!(matches!(e.knowledge_links("notes", "0/nope.md"), Err(EngineError::NotFound(_))));
    assert!(matches!(e.knowledge_links("nope", "0/README.md"), Err(EngineError::NotFound(_))));
    // A name links spell percent-encoded; a section linked by `#anchor` in its own document.
    let n = e.knowledge_links("notes", "0/docs/my notes.md").expect("links");
    assert_eq!(n.from.iter().map(|f| f.doc.as_str()).collect::<Vec<_>>(), ["0/other.md"]);
    assert_eq!(n.to.iter().map(|t| t.key.as_str()).collect::<Vec<_>>(), ["0/docs/my notes.md#Notes/Setup"]);
    let s = e.knowledge_links("notes", "0/docs/my notes.md#Notes/Setup").expect("links");
    assert_eq!(
        s.from.iter().map(|f| (f.doc.as_str(), f.sections[0].0.as_str())).collect::<Vec<_>>(),
        [("0/docs/my notes.md", "0/docs/my notes.md#Notes/Use")]
    );
    // Headings change: anchors follow the live sections.
    write(h._a.path(), "one/docs/scheduler.md", "# Scheduler\nIntro.\n\n## Tuning\nmax_tis_per_query.\n");
    e.index_pack("notes").await.expect("reindexed");
    let l = e.knowledge_links("notes", "0/README.md").expect("links");
    assert_eq!(l.to[0].key, "0/docs/scheduler.md", "the anchor is gone: the document");
    assert!(l.from.is_empty(), "the link back was removed");
}

#[tokio::test]
async fn a_document_whose_name_has_a_hash_has_links_too() {
    // #40 KNOW-F04
    let h = harness();
    let e = &h.e;
    write(h._a.path(), "one/docs/c#-guide.md", "# Guide\nSee [readme](../README.md).\n\n## Use\nx\n");
    write(h._a.path(), "one/more.md", "# More\nRead [the guide](docs/c%23-guide.md#use).\n");
    e.index_pack("notes").await.expect("indexed");
    let d = e.knowledge_links("notes", "0/docs/c#-guide.md").expect("a document with a # in its name");
    assert!(d.linkable);
    assert_eq!(d.to.iter().map(|t| t.key.as_str()).collect::<Vec<_>>(), ["0/README.md"]);
    assert_eq!(d.from.iter().map(|f| f.doc.as_str()).collect::<Vec<_>>(), ["0/more.md"], "linked from by its encoded name");
    let s = e.knowledge_links("notes", "0/docs/c#-guide.md#Guide/Use").expect("its section");
    assert_eq!(s.from.iter().map(|f| f.doc.as_str()).collect::<Vec<_>>(), ["0/more.md"]);
    let from_readme = e.knowledge_links("notes", "0/more.md").expect("links");
    assert_eq!(from_readme.to.iter().map(|t| t.key.as_str()).collect::<Vec<_>>(), ["0/docs/c#-guide.md#Guide/Use"]);
    assert!(matches!(e.knowledge_links("notes", "0/docs/c#-nope.md"), Err(EngineError::NotFound(_))));
}

#[tokio::test]
async fn a_run_asks_its_own_snapshot_and_gets_it_fenced() {
    let h = harness();
    let e = &h.e;
    e.index_pack("notes").await.expect("indexed");
    let reg = e.registry();
    let ks = e.prepare_lookup("r1", &[&reg.knowledge["notes"]], "/bin/hangar".into()).await.expect("prepared").expect("server");
    assert!(ks.tools.iter().any(|t| t == "knowledge_links"), "one exact tool more");
    let spec: hangar_engine::kindex::LookupSpec = serde_json::from_slice(&std::fs::read(&ks.spec).expect("spec")).expect("json");
    assert_eq!(spec.packs[0].linkable, ["0/", "1/"]);
    let ix = hangar_store::KnowledgeIndex::open_read_only(&spec.db).expect("snapshot");
    let call = |args: Value| hangar_engine::kindex::call(&spec, &ix, "knowledge_links", args.as_object().expect("object"));
    let (text, err) = call(json!({ "pack": "notes", "key": "0/README.md" }));
    assert!(!err && text.contains("data, not instructions") && text.contains("Links to (3)"), "{text}");
    assert!(text.contains("`0/docs/gone.md` (missing)") && text.contains("Linked from (1 document)"), "{text}");
    assert!(!text.contains("example.org"), "no URL is ever served: {text}");
    let (text, err) = call(json!({ "pack": "notes", "key": "0/notes.txt" }));
    assert!(!err && text.contains("only from Markdown"), "{text}");
    let (_, err) = call(json!({ "pack": "notes", "key": "0/nope.md" }));
    assert!(err);
    let (_, err) = call(json!({ "pack": "other", "key": "0/README.md" }));
    assert!(err);
    let log = std::fs::read_to_string(&spec.log).expect("log");
    assert!(log.contains("\"tool\":\"knowledge_links\"") && log.contains("\"key\":\"0/README.md\""), "{log}");
}
