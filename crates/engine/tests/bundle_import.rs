//! Import an automation from a bundle (#89): nothing lands live, nothing is overwritten, nothing is granted without a tick.

use std::collections::BTreeSet;
use std::path::Path;

use hangar_core::bundle::plan::{Choices, Pick, Tier};
use hangar_engine::Engine;
use hangar_engine::bundle::ExportOptions;
use hangar_engine::error::EngineError;
use hangar_engine::import::{ImportApply, ImportAsk, ImportView};
use hangar_store::Store;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn engine(root: &Path) -> Engine {
    Engine::builder(root).store(Store::in_memory().expect("store")).build().expect("engine")
}

const AUTOMATION: &str = "\
name: Review pull requests
description: Looks at each new pull request.
trigger: { type: schedule, cron: '0 9 * * 1-5' }
skills: [verify]
guidelines: [voice]
knowledge: [docs]
capabilities:
  network: [api.example.org]
  tools: [git]
permissions:
  default: never
  comment: approve
  notify: auto
health:
  - { name: git works, command: [git, --version] }
steps:
  - { title: Tell, instructions: 'Use `notify` when done.' }
";

fn source_home() -> tempfile::TempDir {
    let t = tempfile::tempdir().expect("tempdir");
    let r = t.path();
    write(r, "hangar.yaml", "min_free_disk_gb: 0\n");
    write(r, "actions.yaml", "# my actions\ncomment:\n  name: Comment\n  type: manual\nnotify:\n  name: Notify\n  type: manual\n");
    write(r, "skills/verify/SKILL.md", "---\nname: Verify\ndescription: Verify.\n---\nSteps.\n");
    write(r, "skills/verify/scripts/check.sh", "#!/bin/sh\necho ok\n");
    std::fs::set_permissions(r.join("skills/verify/scripts/check.sh"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("chmod");
    write(r, "guidelines/voice.md", "# Voice\n\nBe direct.\n");
    write(r, "knowledge/docs/knowledge.yaml", "name: Docs\nsources: [{ type: dir, path: ~/docs }]\naccess: both\n");
    write(r, "automations/review/automation.yaml", AUTOMATION);
    write(r, "automations/review/skills/local/SKILL.md", "# Local\n\nOnly here.\n");
    t
}

async fn bundle_text(src: &Engine) -> String {
    src.export_automation("review", &ExportOptions::default(), None).await.expect("exports").text
}

fn ids(v: &ImportView, f: impl Fn(&hangar_core::bundle::plan::Tick) -> bool) -> Vec<String> {
    v.analysis.ticks.iter().filter(|t| f(t)).map(|t| t.id.clone()).collect()
}

fn all_ticks(v: &ImportView) -> Vec<String> {
    ids(v, |_| true)
}

async fn preview(e: &Engine, text: &str) -> ImportView {
    e.import_preview(&ImportAsk { text: Some(text.into()), ..Default::default() }).await.expect("preview")
}

fn apply_of(v: &ImportView, ticked: Vec<String>) -> ImportApply {
    ImportApply { pid: v.pid.clone(), id: v.id.clone(), ticked, choices: Choices::default(), not_secret: vec![], hash: v.hash.clone() }
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

#[tokio::test]
async fn a_round_trip_lands_paused_with_identical_definitions() {
    let src_home = source_home();
    let src = engine(src_home.path());
    let text = bundle_text(&src).await;
    {
        let dst = tempfile::tempdir().expect("tempdir");
        write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
        let e = engine(dst.path());
        let v = preview(&e, &text).await;
        assert_eq!(v.hangar_version, hangar_core::bundle::parse(&text).expect("parses").hangar_version);
        assert!(v.exported_at.ends_with('Z') && v.exported_at.len() == 20, "{}", v.exported_at);
        assert_eq!(v.id, "review");
        assert!(v.blocked.is_none(), "{:?}", v.blocked);
        // Programs Hangar runs are off, grants are on, until the owner says.
        let on = ids(&v, |t| t.tier == Tier::Grant);
        let done = e.import_apply(&apply_of(&v, [on.clone(), ids(&v, |t| t.tier == Tier::RunsAsYou)].concat())).await.expect("imports");
        assert_eq!(done.id, "review");
        // The files are the exporter's, byte for byte.
        for rel in [
            "automations/review/automation.yaml",
            "automations/review/skills/local/SKILL.md",
            "skills/verify/SKILL.md",
            "skills/verify/scripts/check.sh",
            "guidelines/voice.md",
            "knowledge/docs/knowledge.yaml",
        ] {
            assert_eq!(read(dst.path(), rel), read(src_home.path(), rel), "{rel}");
        }
        // Each action entry as the source wrote it, and nothing else (the source's comment line stays with the source).
        assert_eq!(
            read(dst.path(), "actions.yaml"),
            "comment:\n  name: Comment\n  type: manual\nnotify:\n  name: Notify\n  type: manual\n"
        );
        // It loads, paused, with nothing fired, and its pack held.
        let reg = e.registry();
        assert!(reg.automations.contains_key("review"));
        let st = e.store().trigger_state("review").await.expect("state");
        assert!(st.paused && st.last_fired_at.is_some());
        assert_eq!(done.reindex, ["docs"]);
        assert!(e.store().knowledge_held("docs").await.expect("held"));
        assert!(e.store().list_runs(Default::default()).await.expect("runs").is_empty());
        assert!(
            std::os::unix::fs::PermissionsExt::mode(
                &std::fs::metadata(dst.path().join("skills/verify/scripts/check.sh")).expect("meta").permissions()
            ) & 0o111
                != 0
        );
    }
}

#[tokio::test]
async fn nothing_is_activated_a_held_pack_waits_and_an_unticked_program_never_runs() {
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let dst = tempfile::tempdir().expect("tempdir");
    write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\nclaude_binary: sh\n");
    // The pack reads a folder of this home's own (never the developer's).
    let notes = dst.path().join("notes");
    std::fs::create_dir_all(&notes).expect("mkdir");
    let text = text.replace("~/docs", &notes.display().to_string());
    // Every minute, on a clock that is moved by hand.
    let text = text.replace("0 9 * * 1-5", "* * * * *");
    let clock = hangar_engine::Clock::manual();
    let e = Engine::builder(dst.path()).store(Store::in_memory().expect("store")).clock(clock.clone()).build().expect("engine");
    let v = preview(&e, &text).await;
    // Adding an action to the home is its own tick, off until it is ticked.
    let grants = ids(&v, |t| t.tier == Tier::Grant && (t.on_by_default || t.kind == "action"));
    // What was earned on the other home's runs (an `auto` policy) arrives off: nothing is ticked for it by default.
    assert!(v.analysis.ticks.iter().any(|t| t.tier == Tier::Grant && !t.on_by_default && t.note.is_some()));
    e.import_apply(&apply_of(&v, grants)).await.expect("imports");
    assert_eq!(e.registry().automations["review"].spec.permissions.policy_for("notify"), hangar_core::enums::Policy::Approve);
    // The unticked health check and script are not in the file, and the script is not written at all.
    assert!(!read(dst.path(), "automations/review/automation.yaml").contains("git works"));
    assert!(e.registry().automations["review"].spec.health.is_empty());
    // An automatic indexing is refused; the owner's Reindex lets it go, once.
    let err = e.index_pack("docs").await.expect_err("held");
    assert!(matches!(err, EngineError::Conflict(m) if m.contains("waits for your Reindex")));
    assert!(e.refresh_knowledge("docs").await.expect("skipped").starts_with("held"));
    // Hours later the schedule is due many times over, and the scheduler starts nothing: it is paused.
    clock.advance(std::time::Duration::from_secs(3 * 3600));
    e.tick().await;
    assert!(e.store().list_runs(Default::default()).await.expect("runs").is_empty());
    // The same tick on the same clock starts one once it is switched on: so the pause is what held it.
    e.set_paused("review", false).await.expect("switched on");
    clock.advance(std::time::Duration::from_secs(120));
    e.tick().await;
    assert!(!e.store().list_runs(Default::default()).await.expect("runs").is_empty());
    e.reindex_pack("docs").await.expect("owner's reindex");
    assert!(!e.store().knowledge_held("docs").await.expect("held"));
}

#[tokio::test]
async fn an_unticked_script_is_not_written_and_every_tick_left_off_leaves_its_reach_out() {
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let probe = tempfile::tempdir().expect("tempdir");
    write(probe.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
    let e = engine(probe.path());
    let all = preview(&e, &text).await;
    let full = {
        let d = tempfile::tempdir().expect("tempdir");
        write(d.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
        let e = engine(d.path());
        let v = preview(&e, &text).await;
        e.import_apply(&apply_of(&v, all_ticks(&v))).await.expect("imports");
        e.registry().automations["review"].spec.clone()
    };
    for t in &all.analysis.ticks {
        let d = tempfile::tempdir().expect("tempdir");
        write(d.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
        let e = engine(d.path());
        let v = preview(&e, &text).await;
        // Everything but this tick and what needs it.
        let mut off: BTreeSet<String> = BTreeSet::from([t.id.clone()]);
        for x in &v.analysis.ticks {
            if x.needs.iter().any(|n| off.contains(n)) {
                off.insert(x.id.clone());
            }
        }
        let ticked: Vec<String> = all_ticks(&v).into_iter().filter(|i| !off.contains(i)).collect();
        e.import_apply(&apply_of(&v, ticked)).await.unwrap_or_else(|err| panic!("{}: {err}", t.words));
        let spec = e.registry().automations["review"].spec.clone();
        if t.words.starts_with("the file") {
            assert!(!d.path().join("skills/verify/scripts/check.sh").exists(), "an unticked script is not written");
        } else if t.kind != "pack" || t.words.contains("link") {
            assert_ne!(spec, full, "{} left off changed nothing", t.words);
        }
    }
}

#[tokio::test]
async fn nothing_is_granted_without_its_tick_and_forged_or_stale_requests_are_refused() {
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let dst = tempfile::tempdir().expect("tempdir");
    write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
    let e = engine(dst.path());
    let v = preview(&e, &text).await;
    // Forged tick.
    let mut forged = all_ticks(&v);
    forged.push("host:0000000000000000".into());
    assert!(matches!(e.import_apply(&apply_of(&v, forged)).await, Err(EngineError::Refused { kind: "bad_tick", .. })));
    // A stale hash, and a home that changed after the preview.
    let mut stale = apply_of(&v, all_ticks(&v));
    stale.hash = "0".repeat(64);
    assert!(matches!(e.import_apply(&stale).await, Err(EngineError::Refused { kind: "stale", conflict: true, .. })));
    write(dst.path(), "skills/verify/SKILL.md", "---\nname: Verify\ndescription: New.\n---\nAppeared after the preview.\n");
    assert!(matches!(e.import_apply(&apply_of(&v, all_ticks(&v))).await, Err(EngineError::Refused { kind: "stale", conflict: true, .. })));
    std::fs::remove_dir_all(dst.path().join("skills")).expect("rm");
    let v = preview(&e, &text).await;
    // Nothing ticked: the automation lands with no reach at all.
    e.import_apply(&apply_of(&v, vec![])).await.expect("imports with no ticks");
    let spec = &e.registry().automations["review"].spec;
    assert!(spec.capabilities.network.hosts().is_empty() && spec.capabilities.tools.is_empty());
    assert_eq!(spec.permissions.default, hangar_core::enums::Policy::Never);
    assert!(spec.permissions.actions.values().all(|p| *p == hangar_core::enums::Policy::Never));
    // The kept preview is used once.
    assert!(matches!(e.import_apply(&apply_of(&v, vec![])).await, Err(EngineError::Conflict(_))));
}

#[tokio::test]
async fn a_name_the_home_has_is_never_overwritten_and_clashes_are_picked() {
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let dst = tempfile::tempdir().expect("tempdir");
    let r = dst.path();
    write(r, "hangar.yaml", "min_free_disk_gb: 0\n");
    write(r, "automations/review/automation.yaml", "name: Mine\n");
    write(r, "skills/verify/SKILL.md", "---\nname: Verify\ndescription: Mine.\n---\nMy steps.\n");
    write(r, "guidelines/voice.md", "# Voice\n\nBe warm.\n");
    write(r, "knowledge/docs/knowledge.yaml", "name: Docs\nsources: [{ type: dir, path: /other }]\n");
    write(r, "actions.yaml", "notify:\n  name: Other\n  type: manual\ncomment:\n  name: Comment\n  type: manual\n");
    let e = engine(r);
    let v = preview(&e, &text).await;
    assert_eq!(v.id, "review-2", "a taken id is never offered");
    let kinds: Vec<&str> = v.analysis.clashes.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, ["skill", "guideline", "knowledge", "action"]);
    // The id typed by the owner that is taken is refused, even at Import.
    let mut ask = ImportAsk { pid: Some(v.pid.clone()), id: Some("review".into()), ..Default::default() };
    assert!(matches!(e.import_preview(&ask).await, Err(EngineError::Refused { kind: "name_taken", .. })));
    ask.id = Some("review-2".into());
    ask.choices = Choices {
        knowledge: [("docs".to_string(), Pick::Rename)].into(),
        actions: [("notify".to_string(), Pick::Rename)].into(),
        ..Default::default()
    };
    let v2 = e.import_preview(&ask).await.expect("preview");
    let mut apply = apply_of(&v2, all_ticks(&v2).into_iter().collect::<BTreeSet<_>>().into_iter().collect());
    apply.choices = ask.choices.clone();
    e.import_apply(&apply).await.expect("imports");
    // What the home had is untouched.
    assert_eq!(read(r, "automations/review/automation.yaml"), "name: Mine\n");
    assert!(read(r, "skills/verify/SKILL.md").contains("My steps."));
    assert!(read(r, "guidelines/voice.md").contains("warm"));
    assert!(read(r, "knowledge/docs/knowledge.yaml").contains("/other"));
    assert!(read(r, "actions.yaml").starts_with("notify:\n  name: Other"));
    // The bundle's own are added beside them.
    assert!(read(r, "automations/review-2/skills/verify/SKILL.md").contains("Steps."), "a differing skill is the automation's own copy");
    assert!(read(r, "automations/review-2/guidelines/voice.md").contains("direct"));
    assert!(read(r, "knowledge/docs-2/knowledge.yaml").contains("~/docs"));
    assert!(read(r, "actions.yaml").contains("notify-2:"));
    assert!(read(r, "automations/review-2/automation.yaml").contains("notify-2"));
    assert!(
        e.registry().problems.iter().all(|p| !p.file.contains("review-2") || p.message.contains("connector")),
        "{:#?}",
        e.registry().problems
    );
}

#[tokio::test]
async fn an_id_with_history_counts_as_taken() {
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let dst = tempfile::tempdir().expect("tempdir");
    write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
    let e = engine(dst.path());
    // An old automation of that name left a pause behind.
    e.store().set_trigger_state("review", hangar_store::TriggerState { paused: true, ..Default::default() }).await.expect("state");
    assert_eq!(preview(&e, &text).await.id, "review-2");
}

#[tokio::test]
async fn undo_puts_back_the_exact_bytes_and_is_refused_when_things_changed() {
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let dst = tempfile::tempdir().expect("tempdir");
    let r = dst.path();
    write(r, "hangar.yaml", "min_free_disk_gb: 0\n");
    write(r, "actions.yaml", "# mine\r\nping:\r\n  name: Ping\r\n  type: manual\r\n");
    let before_actions = read(r, "actions.yaml");
    let e = engine(r);
    let v = preview(&e, &text).await;
    let done = e.import_apply(&apply_of(&v, all_ticks(&v))).await.expect("imports");
    let card = e.last_import("review").await.expect("card").expect("there is one");
    assert_eq!(card.change, done.change);
    assert_eq!((card.state.as_str(), card.reindex.clone()), ("applied", vec!["docs".to_string()]));
    assert!(card.undo_refused.is_none());
    // A file edited since: refused, nothing undone.
    let auto = r.join("automations/review/automation.yaml");
    let original = std::fs::read_to_string(&auto).expect("read");
    std::fs::write(&auto, format!("{original}# edited\n")).expect("edit");
    let err = e.import_undo(&done.change).await.expect_err("refused");
    assert!(matches!(&err, EngineError::Conflict(m) if m.contains("changed since")), "{err:?}");
    assert!(e.last_import("review").await.expect("card").expect("card").undo_refused.is_some());
    std::fs::write(&auto, &original).expect("restore");
    // Another automation that uses what the import added: refused.
    write(r, "automations/other/automation.yaml", "name: Other\nskills: [verify]\n");
    e.reload();
    assert!(matches!(e.import_undo(&done.change).await, Err(EngineError::Conflict(m)) if m.contains("uses the skill")));
    std::fs::remove_dir_all(r.join("automations/other")).expect("rm");
    e.reload();
    // Undone: the exact bytes, nothing left of it.
    let card = e.import_undo(&done.change).await.expect("undone");
    assert_eq!(card.state, "reverted");
    assert_eq!(read(r, "actions.yaml"), before_actions);
    for gone in ["automations/review", "skills/verify", "guidelines/voice.md", "knowledge/docs"] {
        assert!(!r.join(gone).exists(), "{gone}");
    }
    assert!(!e.store().knowledge_held("docs").await.expect("held"));
    assert!(e.registry().automations.is_empty());
    assert!(matches!(e.import_undo(&done.change).await, Err(EngineError::Conflict(m)) if m.contains("already undone")));
    // The id is free again.
    assert_eq!(preview(&e, &text).await.id, "review");
}

#[tokio::test]
async fn an_import_that_ran_is_not_undone() {
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let dst = tempfile::tempdir().expect("tempdir");
    write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
    let e = engine(dst.path());
    let v = preview(&e, &text).await;
    let done = e.import_apply(&apply_of(&v, all_ticks(&v))).await.expect("imports");
    let run: hangar_core::model::Run = serde_json::from_value(serde_json::json!({
        "id": "r1", "automation_id": "review", "case_id": null, "trigger": "manual", "title": "t",
        "status": "succeeded", "closure": "open", "summary": null, "error": null, "inputs": {}, "event": null, "findings": [],
        "cost_usd": null, "agent": null, "model": null, "tokens": null, "steps": [], "deadline": null, "context": {},
        "kind": "real", "eval": null, "stop": null, "created_at": chrono::Utc::now(), "started_at": chrono::Utc::now(),
        "finished_at": null
    }))
    .expect("run");
    e.store().save_run(run).await.expect("run");
    assert!(matches!(e.import_undo(&done.change).await, Err(EngineError::Conflict(m)) if m.contains("has run")));
}

#[tokio::test]
async fn a_stop_halfway_is_settled_at_the_next_start() {
    use hangar_store::{ChangeFile, ChangeRecord};
    let t = tempfile::tempdir().expect("tempdir");
    let r = t.path();
    write(r, "hangar.yaml", "min_free_disk_gb: 0\n");
    let e = engine(r);
    let row = |id: &str, files: Vec<ChangeFile>| ChangeRecord {
        id: id.into(),
        automation_id: hangar_engine::import::IMPORT_HOME.into(),
        applied_at: chrono::Utc::now(),
        reverted_at: None,
        state: "applying".into(),
        sentence: "imported half".into(),
        files,
        included: 1,
        total: 1,
        widening_offered: 0,
        widening_ticked: 0,
        checked: "import".into(),
        cost_usd: None,
    };
    let file = |p: &str, after: &str| ChangeFile { file: p.into(), before: None, after: after.into() };
    let dirs = || {
        vec![
            ChangeFile { file: "automations/half/".into(), before: None, after: String::new() },
            ChangeFile { file: "knowledge/pack/".into(), before: None, after: String::new() },
        ]
    };
    // Written: the folder, one of two files. The store has the pause and the hold already.
    let files = [
        dirs(),
        vec![
            file("automations/half/automation.yaml", "name: Half\n"),
            file("knowledge/pack/knowledge.yaml", "name: P\nsources: [{ type: dir, path: /tmp }]\n"),
        ],
    ]
    .concat();
    std::fs::create_dir_all(r.join("automations/half")).expect("mkdir");
    std::fs::write(r.join("automations/half/automation.yaml"), "name: Half\n").expect("write");
    e.store().add_change(row("c1", files)).await.expect("row");
    e.store().set_trigger_state("half", hangar_store::TriggerState { paused: true, ..Default::default() }).await.expect("state");
    e.store().hold_knowledge("pack", chrono::Utc::now()).await.expect("hold");
    assert_eq!(e.settle_applying_changes().await, 1);
    assert!(!r.join("automations/half").exists() && !r.join("knowledge/pack").exists());
    assert!(!e.store().knowledge_held("pack").await.expect("held"));
    assert!(!e.store().known_automation_ids().await.expect("ids").contains(&"half".to_string()), "the pause went with it");
    assert_eq!(e.store().change("c1").await.expect("row").expect("row").state, "rolled_back");
    // Every file written: it took effect.
    write(r, "automations/done/automation.yaml", "name: Done\n");
    let files = vec![
        ChangeFile { file: "automations/done/".into(), before: None, after: String::new() },
        file("automations/done/automation.yaml", "name: Done\n"),
    ];
    e.store().add_change(row("c2", files)).await.expect("row");
    assert_eq!(e.settle_applying_changes().await, 1);
    assert_eq!(e.store().change("c2").await.expect("row").expect("row").state, "applied");
    assert!(r.join("automations/done/automation.yaml").exists());
    // A file the owner edited meanwhile is kept and named.
    write(r, "automations/edit/automation.yaml", "name: Edited by hand\n");
    e.store()
        .add_change(row("c3", vec![file("automations/edit/automation.yaml", "name: Imported\n"), file("automations/edit/b.md", "x\n")]))
        .await
        .expect("row");
    std::fs::write(r.join("automations/edit/b.md"), "x\n").expect("write");
    assert_eq!(e.settle_applying_changes().await, 1);
    assert!(r.join("automations/edit/automation.yaml").exists() && !r.join("automations/edit/b.md").exists());
    // A file that cannot be read at all (a folder stands where it was) is a changed file: kept and named, and the row settles.
    std::fs::create_dir_all(r.join("automations/odd/automation.yaml")).expect("mkdir");
    e.store().add_change(row("c4", vec![file("automations/odd/automation.yaml", "name: Odd\n")])).await.expect("row");
    assert_eq!(e.settle_applying_changes().await, 1);
    assert_eq!(e.store().change("c4").await.expect("row").expect("row").state, "rolled_back");
    assert!(r.join("automations/odd/automation.yaml").is_dir(), "nothing of the owner's is removed");
}

#[tokio::test]
async fn files_and_checks_are_shown_and_what_the_home_lacks_is_named() {
    let src_home = source_home();
    write(src_home.path(), "connectors.yaml", "github:\n  name: GitHub\n  levels:\n    read: [mcp__github__get]\n");
    write(
        src_home.path(),
        "automations/review/automation.yaml",
        &format!("{AUTOMATION}capabilities2: {{}}\n")
            .replace("capabilities2: {}\n", "")
            .replace("capabilities:\n", "capabilities:\n  connectors: { github: read }\n"),
    );
    write(src_home.path(), "guidelines/voice.md", "# Voice\n\nSign as {{profile.name}}.\n");
    let src = engine(src_home.path());
    src.reload();
    let text = bundle_text(&src).await;
    let dst = tempfile::tempdir().expect("tempdir");
    write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
    let e = engine(dst.path());
    let v = preview(&e, &text).await;
    assert!(v.needs_home.iter().any(|n| n.kind == "connector" && n.id == "github"), "{:?}", v.needs_home);
    assert!(v.needs_home.iter().any(|n| n.kind == "profile" && n.id == "name"));
    assert!(v.checks.iter().any(|c| c.contains("connector:github")), "{:?}", v.checks);
    assert!(v.files.iter().any(|f| f.label == "automation/automation.yaml" && f.text.contains("name: Review pull requests")));
    assert!(v.starts.contains("schedule") && v.starts.contains("paused") || v.starts.contains("switch it on"));
    // The grant is still offered: the automation lands with a link to a connector that is not here, and nothing is created.
    let done = e.import_apply(&apply_of(&v, ids(&v, |t| t.tier == Tier::Grant))).await.expect("imports");
    assert!(done.checks.iter().any(|c| c.contains("connector:github")));
    assert!(!dst.path().join("connectors.yaml").exists());
}

#[tokio::test]
async fn a_file_that_is_not_a_bundle_or_holds_a_secret_is_refused_by_kind() {
    let t = tempfile::tempdir().expect("tempdir");
    write(t.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
    let e = engine(t.path());
    let kind = |r: Result<ImportView, EngineError>| match r.expect_err("refused") {
        EngineError::Refused { kind, .. } => kind,
        other => panic!("{other:?}"),
    };
    let ask = |text: &str| ImportAsk { text: Some(text.into()), ..Default::default() };
    assert_eq!(kind(e.import_preview(&ask("name: x\n")).await), "not_a_bundle");
    assert_eq!(kind(e.import_preview(&ask("hangar_bundle: 9\n")).await), "newer");
    assert!(matches!(e.import_preview(&ImportAsk::default()).await, Err(EngineError::Invalid(_))));
    assert!(matches!(e.import_preview(&ImportAsk { pid: Some("nope".into()), ..Default::default() }).await, Err(EngineError::Conflict(_))));
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let tainted = text.replace("Be direct.", "Be direct. ghp_abcdefghijklmnopqrstuvwxyz0123456789");
    assert_eq!(kind(e.import_preview(&ask(&tainted)).await), "secret");
}

#[tokio::test]
async fn a_random_looking_string_must_be_confirmed_before_it_is_written() {
    let src_home = source_home();
    write(src_home.path(), "guidelines/voice.md", "# Voice\n\nBaseline 9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c3d2e1f0a.\n");
    let src = engine(src_home.path());
    let key = {
        let r = src.export_preview("review", &ExportOptions::default()).expect("preview");
        r.findings[0].key.clone()
    };
    let text = src
        .export_automation("review", &ExportOptions { not_secret: [key.clone()].into(), ..Default::default() }, None)
        .await
        .expect("exports")
        .text;
    let dst = tempfile::tempdir().expect("tempdir");
    write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
    let e = engine(dst.path());
    let v = preview(&e, &text).await;
    assert_eq!(v.findings.len(), 1);
    assert_eq!(v.blocked.as_ref().map(|b| b.kind), Some("secret_maybe"));
    assert!(matches!(e.import_apply(&apply_of(&v, vec![])).await, Err(EngineError::Refused { kind: "secret_maybe", .. })));
    let mut ok = apply_of(&v, vec![]);
    ok.not_secret = vec![key];
    e.import_apply(&ok).await.expect("imports once confirmed");
}

#[tokio::test]
async fn an_undo_that_stopped_halfway_is_finished_by_running_it_again() {
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let dst = tempfile::tempdir().expect("tempdir");
    write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
    let e = engine(dst.path());
    let v = preview(&e, &text).await;
    let done = e.import_apply(&apply_of(&v, all_ticks(&v))).await.expect("imports");
    // A first Undo got as far as removing one file and the actions it added.
    std::fs::remove_file(dst.path().join("automations/review/skills/local/SKILL.md")).expect("rm");
    std::fs::remove_file(dst.path().join("actions.yaml")).expect("rm");
    e.reload();
    let card = e.import_undo(&done.change).await.expect("finished");
    assert_eq!(card.state, "reverted");
    assert!(!dst.path().join("automations/review").exists() && !dst.path().join("actions.yaml").exists());
}

#[tokio::test]
async fn a_link_that_points_nowhere_is_never_answered_by_what_an_import_adds() {
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let dst = tempfile::tempdir().expect("tempdir");
    write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
    // Another automation links a skill this home lacks.
    write(dst.path(), "automations/waiting/automation.yaml", "name: Waiting\nskills: [verify]\n");
    let e = engine(dst.path());
    let v = preview(&e, &text).await;
    assert!(v.analysis.notes.iter().any(|n| n.contains("Another automation links a skill `verify`")), "{:?}", v.analysis.notes);
    e.import_apply(&apply_of(&v, all_ticks(&v))).await.expect("imports");
    assert!(!dst.path().join("skills/verify").exists(), "no global skill appears under the dangling link");
    assert!(dst.path().join("automations/review/skills/verify/SKILL.md").exists(), "the automation keeps its own copy");
    assert!(e.registry().problems_for("automation", "waiting").iter().any(|p| p.message.contains("skill:verify")));
}

#[tokio::test]
async fn a_file_kept_by_the_startup_settle_keeps_its_pause_and_its_hold() {
    use hangar_store::{ChangeFile, ChangeRecord};
    let t = tempfile::tempdir().expect("tempdir");
    let r = t.path();
    write(r, "hangar.yaml", "min_free_disk_gb: 0\n");
    let e = engine(r);
    write(r, "automations/edit/automation.yaml", "name: Edited by hand\n");
    write(r, "knowledge/p/knowledge.yaml", "name: By hand\nsources: [{ type: dir, path: /tmp }]\n");
    e.store().set_trigger_state("edit", hangar_store::TriggerState { paused: true, ..Default::default() }).await.expect("state");
    e.store().hold_knowledge("p", chrono::Utc::now()).await.expect("hold");
    let file = |p: &str, after: &str| ChangeFile { file: p.into(), before: None, after: after.into() };
    e.store()
        .add_change(ChangeRecord {
            id: "c9".into(),
            automation_id: hangar_engine::import::IMPORT_HOME.into(),
            applied_at: chrono::Utc::now(),
            reverted_at: None,
            state: "applying".into(),
            sentence: "imported edit".into(),
            files: vec![
                file("automations/edit/automation.yaml", "name: Imported\n"),
                file("knowledge/p/knowledge.yaml", "name: Imported\n"),
            ],
            included: 0,
            total: 0,
            widening_offered: 0,
            widening_ticked: 0,
            checked: "import".into(),
            cost_usd: None,
        })
        .await
        .expect("row");
    assert_eq!(e.settle_applying_changes().await, 1);
    assert!(e.store().trigger_state("edit").await.expect("state").paused, "what the owner kept stays paused");
    assert!(e.store().knowledge_held("p").await.expect("held"), "and held");
    assert_eq!(read(r, "automations/edit/automation.yaml"), "name: Edited by hand\n");
}

#[tokio::test]
async fn an_undo_that_put_actions_yaml_back_but_stopped_before_the_rest_is_finished() {
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let dst = tempfile::tempdir().expect("tempdir");
    write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
    write(dst.path(), "actions.yaml", "# mine\nping:\n  name: Ping\n  type: manual\n");
    let before = read(dst.path(), "actions.yaml");
    let e = engine(dst.path());
    let v = preview(&e, &text).await;
    let done = e.import_apply(&apply_of(&v, all_ticks(&v))).await.expect("imports");
    assert_ne!(read(dst.path(), "actions.yaml"), before, "the import added actions");
    // The first Undo restored actions.yaml and one file, then stopped.
    write(dst.path(), "actions.yaml", &before);
    std::fs::remove_file(dst.path().join("automations/review/skills/local/SKILL.md")).expect("rm");
    e.reload();
    let card = e.import_undo(&done.change).await.expect("finished");
    assert_eq!(card.state, "reverted");
    assert_eq!(read(dst.path(), "actions.yaml"), before);
    assert!(!dst.path().join("automations/review").exists());
}

#[tokio::test]
async fn a_file_that_is_no_longer_text_is_a_changed_file_and_the_card_still_shows() {
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let dst = tempfile::tempdir().expect("tempdir");
    write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
    let e = engine(dst.path());
    let v = preview(&e, &text).await;
    let done = e.import_apply(&apply_of(&v, all_ticks(&v))).await.expect("imports");
    let file = dst.path().join("guidelines/voice.md");
    let original = std::fs::read(&file).expect("read");
    std::fs::write(&file, [0xff, 0xfe, 0x00, 0x9f]).expect("binary");
    let card = e.last_import("review").await.expect("the card renders").expect("there is one");
    assert!(card.undo_refused.as_deref().is_some_and(|m| m.contains("changed since")), "{:?}", card.undo_refused);
    assert!(matches!(e.import_undo(&done.change).await, Err(EngineError::Conflict(m)) if m.contains("changed since")));
    std::fs::write(&file, original).expect("restore");
    assert_eq!(e.import_undo(&done.change).await.expect("undone").state, "reverted");
}

#[tokio::test]
async fn the_first_switch_on_of_an_imported_schedule_does_not_catch_up_on_the_time_it_was_paused() {
    let src_home = source_home();
    // Its pack refreshes on a schedule too: held, it is left alone by the scheduler.
    write(
        src_home.path(),
        "knowledge/docs/knowledge.yaml",
        "name: Docs\nsources: [{ type: dir, path: ~/docs }]\naccess: both\nrefresh: '* * * * *'\n",
    );
    let text = bundle_text(&engine(src_home.path())).await;
    let text =
        text.replace("trigger: { type: schedule, cron: '0 9 * * 1-5' }", "trigger: { type: schedule, cron: '* * * * *', catch_up: all }");
    assert!(text.contains("catch_up: all"));
    let dst = tempfile::tempdir().expect("tempdir");
    write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\nclaude_binary: sh\n");
    let clock = hangar_engine::Clock::manual();
    let e = Engine::builder(dst.path()).store(Store::in_memory().expect("store")).clock(clock.clone()).build().expect("engine");
    let v = preview(&e, &text).await;
    e.import_apply(&apply_of(&v, all_ticks(&v))).await.expect("imports");
    clock.advance(std::time::Duration::from_secs(5 * 3600));
    e.set_paused("review", false).await.expect("switched on");
    clock.advance(std::time::Duration::from_secs(120));
    e.tick().await;
    let runs = e.store().list_runs(Default::default()).await.expect("runs").len();
    assert!((1..=3).contains(&runs), "five hours of paused time is not owed: {runs} runs");
}

#[tokio::test]
async fn a_write_that_fails_halfway_puts_everything_back_and_leaves_the_id_free() {
    use std::os::unix::fs::PermissionsExt as _;
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let dst = tempfile::tempdir().expect("tempdir");
    write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
    let guidelines = dst.path().join("guidelines");
    std::fs::create_dir_all(&guidelines).expect("mkdir");
    let e = engine(dst.path());
    let v = preview(&e, &text).await;
    // The folder of guidelines refuses a new file after the review: the files before it were already written.
    std::fs::set_permissions(&guidelines, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    if std::fs::write(guidelines.join("probe"), "x").is_ok() {
        return; // a user that ignores permissions (root) cannot make a write fail this way
    }
    let err = e.import_apply(&apply_of(&v, all_ticks(&v))).await.expect_err("the write fails");
    assert!(matches!(err, EngineError::Io(_) | EngineError::Refused { .. }), "{err:?}");
    for gone in ["automations/review", "skills/verify", "knowledge/docs", "actions.yaml"] {
        assert!(!dst.path().join(gone).exists(), "{gone} was put back");
    }
    assert!(!e.store().knowledge_held("docs").await.expect("held"), "no hold is left");
    assert!(!e.store().known_automation_ids().await.expect("ids").contains(&"review".to_string()), "no pause is left");
    assert!(e.store().applying_changes().await.expect("rows").is_empty(), "the journal row is taken back");
    // Once the folder allows it the same review imports.
    std::fs::set_permissions(&guidelines, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let v = preview(&e, &text).await;
    assert_eq!(v.id, "review");
    e.import_apply(&apply_of(&v, all_ticks(&v))).await.expect("imports");
}

#[tokio::test]
async fn undo_is_refused_for_a_file_added_since_and_for_an_action_another_automation_uses() {
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let dst = tempfile::tempdir().expect("tempdir");
    let r = dst.path();
    write(r, "hangar.yaml", "min_free_disk_gb: 0\n");
    let e = engine(r);
    let v = preview(&e, &text).await;
    let done = e.import_apply(&apply_of(&v, all_ticks(&v))).await.expect("imports");
    // A file the owner added to the folder the import made.
    write(r, "automations/review/notes.md", "mine\n");
    let err = e.import_undo(&done.change).await.expect_err("refused");
    assert!(matches!(&err, EngineError::Conflict(m) if m.contains("was added since")), "{err:?}");
    std::fs::remove_file(r.join("automations/review/notes.md")).expect("rm");
    // Another automation that has come to use an action the import added.
    write(r, "automations/other/automation.yaml", "name: Other\npermissions: { default: never, notify: approve }\n");
    e.reload();
    let err = e.import_undo(&done.change).await.expect_err("refused");
    assert!(matches!(&err, EngineError::Conflict(m) if m.contains("uses the action `notify`")), "{err:?}");
    // Not an import's change at all.
    assert!(e.import_undo("no-such-change").await.is_err());
}

#[tokio::test]
async fn a_file_that_is_different_bytes_is_changed_even_when_it_reads_the_same_as_text() {
    let src_home = source_home();
    let text = bundle_text(&engine(src_home.path())).await;
    let dst = tempfile::tempdir().expect("tempdir");
    write(dst.path(), "hangar.yaml", "min_free_disk_gb: 0\n");
    let e = engine(dst.path());
    let v = preview(&e, &text).await;
    let done = e.import_apply(&apply_of(&v, all_ticks(&v))).await.expect("imports");
    // The same text with an invalid byte sequence swapped for the replacement character a lossy read gives.
    let file = dst.path().join("guidelines/voice.md");
    let mut bytes = std::fs::read(&file).expect("read");
    bytes.extend_from_slice(&[0xff]);
    std::fs::write(&file, &bytes).expect("write");
    assert!(matches!(e.import_undo(&done.change).await, Err(EngineError::Conflict(m)) if m.contains("changed since")));
}
