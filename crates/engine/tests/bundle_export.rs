//! Export an automation as one bundle (#89): what goes in, what never does, and what is refused.

use std::path::Path;

use hangar_engine::Engine;
use hangar_engine::bundle::ExportOptions;
use hangar_engine::error::EngineError;
use hangar_store::Store;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

const CANARY: &str = "CANARY-7f3a9";

fn home() -> (tempfile::TempDir, Engine) {
    let t = tempfile::tempdir().expect("tempdir");
    let r = t.path();
    write(r, "hangar.yaml", &format!("min_free_disk_gb: 0\npass_env: [{CANARY}_ENV]\n"));
    write(r, "profile.yaml", &format!("owner_name: {CANARY} Value\n"));
    write(
        r,
        "connectors.yaml",
        &format!("github:\n  name: GitHub\n  levels:\n    read: [mcp__github__get]\n  check: ['echo', '{CANARY}-check']\n"),
    );
    write(
        r,
        "actions.yaml",
        "comment:\n  name: Comment\n  type: manual\nunused:\n  name: Unused\n  type: manual\nnotify:\n  name: Notify\n  type: manual\n",
    );
    write(r, "skills/verify/SKILL.md", "---\nname: Verify\ndescription: Verify.\n---\nSign as {{profile.owner_name}}.\n");
    write(r, "skills/verify/scripts/check.sh", "#!/bin/sh\necho ok\n");
    std::fs::set_permissions(r.join("skills/verify/scripts/check.sh"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("chmod");
    write(r, "skills/unlinked/SKILL.md", &format!("# Unlinked\n\n{CANARY}\n"));
    write(r, "guidelines/voice.md", "# Voice\n\nBe direct.\n");
    write(r, "knowledge/docs/knowledge.yaml", "name: Docs\nsources: [{ type: dir, path: ~/docs }]\naccess: both\n");
    write(r, &format!("knowledge/docs/index-{CANARY}.txt"), CANARY);
    write(
        r,
        "automations/review/automation.yaml",
        "name: Review\nskills: [verify]\nguidelines: [voice]\nknowledge: [docs]\ncapabilities: { connectors: { github: read } }\npermissions: { comment: approve }\nsteps:\n  - { title: Tell, instructions: 'Use `notify` when done.' }\n",
    );
    write(r, "automations/review/skills/local/SKILL.md", "# Local\n\nOnly here.\n");
    write(r, "automations/review/guidelines/learned.md", "# Learned\n\nShort.\n");
    write(r, "automations/review/evals/e1.yaml", &format!("name: e1\nevent: {CANARY}\n"));
    write(r, "automations/review/.gitignore", "x");
    write(r, "automations/review/.DS_Store", "x");
    std::fs::create_dir_all(r.join("automations/review/__pycache__")).expect("mkdir");
    std::fs::write(r.join("automations/review/__pycache__/x.cpython-312.pyc"), [0u8, 159, 146, 150]).expect("pyc");
    std::fs::write(r.join("automations/review/helper.pyc"), [0u8, 1, 2]).expect("pyc");
    write(r, "runs/r1/transcript.jsonl", CANARY);
    write(r, "state/alerts.json", CANARY);
    write(r, "triage.md", CANARY);
    let e = Engine::builder(r).store(Store::in_memory().expect("store")).build().expect("engine");
    (t, e)
}

#[tokio::test]
async fn an_export_holds_what_the_automation_leans_on_and_nothing_else() {
    let (t, e) = home();
    let done = e.export_automation("review", &ExportOptions::default(), None).await.expect("exports");
    assert!(done.path.starts_with(t.path().join("exports")) && done.path.extension().is_some_and(|x| x == "yaml"));
    assert_eq!(std::fs::read_to_string(&done.path).expect("file"), done.text);
    // No canary of any kind, and the profile placeholder stays a placeholder.
    assert!(!done.text.contains(CANARY), "{}", done.text);
    assert!(done.text.contains("{{profile.owner_name}}"));
    let b = hangar_core::bundle::parse(&done.text).expect("reads back");
    assert_eq!(b.suggested_id, "review");
    assert_eq!(b.skills.keys().collect::<Vec<_>>(), ["verify"]);
    assert_eq!(b.skills["verify"].keys().collect::<Vec<_>>(), ["SKILL.md", "scripts/check.sh"]);
    assert_eq!(b.guidelines.keys().collect::<Vec<_>>(), ["voice"]);
    assert_eq!(b.knowledge.keys().collect::<Vec<_>>(), ["docs"]);
    assert_eq!(b.knowledge["docs"], "name: Docs\nsources: [{ type: dir, path: ~/docs }]\naccess: both\n");
    // The actions it names: in its permissions or as code in its words; never one it does not use.
    assert_eq!(b.actions.keys().collect::<Vec<_>>(), ["comment", "notify"]);
    assert_eq!(b.actions["comment"], "comment:\n  name: Comment\n  type: manual\n");
    let own: Vec<&String> = b.automation.keys().collect();
    assert_eq!(own, ["automation.yaml", "guidelines/learned.md", "skills/local/SKILL.md"], "no evals, hidden files or junk");
    assert_eq!(b.executable.iter().collect::<Vec<_>>(), ["skills/verify/scripts/check.sh"]);
    assert!(done.warnings.iter().any(|w| w.contains(".gitignore") && w.contains("left out")), "{:?}", done.warnings);
    assert!(done.warnings.iter().any(|w| w.contains("guidelines/learned.md") && w.contains("learned")), "{:?}", done.warnings);
    // The file is the owner's alone, and an audit row says how many, never what.
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(std::fs::metadata(&done.path).expect("meta").permissions().mode() & 0o777, 0o600);
    let audit = e.store().list_audit(Default::default()).await.expect("audit");
    let row = audit.iter().find(|a| a.action == "automation.exported").expect("audited");
    assert!(!row.detail.to_string().contains("Verify") && row.detail["files"].as_u64().is_some());
}

#[tokio::test]
async fn evals_are_left_out_unless_asked_for() {
    let (_t, e) = home();
    let with = ExportOptions { with_evals: true, ..Default::default() };
    // The eval holds a canary on purpose: asking for evals is asking for it.
    let report = e.export_preview("review", &with).expect("preview");
    assert!(report.files.iter().any(|f| f.label == "automation/evals/e1.yaml"));
    assert!(report.warnings.iter().any(|w| w.contains("real event text")));
    let without = e.export_preview("review", &ExportOptions::default()).expect("preview");
    assert!(!without.files.iter().any(|f| f.label.contains("evals")));
    assert!(without.never.iter().any(|n| n.contains("profile")));
}

#[tokio::test]
async fn an_export_never_overwrites_and_goes_where_it_is_told() {
    let (t, e) = home();
    let out = t.path().join("mine.hangar.yaml");
    e.export_automation("review", &ExportOptions::default(), Some(&out)).await.expect("exports");
    let before = std::fs::read_to_string(&out).expect("file");
    let again = e.export_automation("review", &ExportOptions::default(), Some(&out)).await.expect_err("refused");
    assert!(matches!(again, EngineError::Conflict(_)), "{again:?}");
    assert_eq!(std::fs::read_to_string(&out).expect("file"), before);
    assert!(matches!(e.export_automation("ghost", &ExportOptions::default(), None).await, Err(EngineError::NotFound(_))));
    assert!(matches!(e.export_preview("ghost", &ExportOptions::default()), Err(EngineError::NotFound(_))));
}

fn refusal(e: &Engine, rel: &str) -> (&'static str, String) {
    let _ = rel;
    let r = e.export_preview("review", &ExportOptions::default()).expect("preview");
    let r = r.refused.expect("refused");
    (r.kind, r.message)
}

#[tokio::test]
async fn what_cannot_be_exported_is_refused_by_name_and_reason() {
    use std::os::unix::fs::symlink;
    // A symbolic link.
    let (t, e) = home();
    symlink("/etc/hosts", t.path().join("automations/review/link.md")).expect("link");
    let (kind, msg) = refusal(&e, "link");
    assert_eq!(kind, "symlink");
    assert!(msg.contains("link.md"), "{msg}");
    assert!(matches!(
        e.export_automation("review", &ExportOptions::default(), None).await,
        Err(EngineError::Refused { kind: "symlink", .. })
    ));
    // A binary file.
    let (t, e) = home();
    std::fs::write(t.path().join("automations/review/tool.bin"), [0u8, 1, 2, 255]).expect("write");
    assert_eq!(refusal(&e, "bin").0, "binary");
    // A file over the size of a definition.
    let (t, e) = home();
    write(t.path(), "automations/review/big.md", &"word ".repeat(300_000));
    assert_eq!(refusal(&e, "big").0, "size");
    // A skill it links that is gone.
    let (t, e) = home();
    std::fs::remove_dir_all(t.path().join("skills/verify")).expect("rm");
    let (kind, msg) = refusal(&e, "gone");
    assert_eq!(kind, "load");
    assert!(msg.contains("skill:verify"), "{msg}");
    // An automation that does not load is not even found.
    let (t, e) = home();
    write(t.path(), "automations/review/automation.yaml", "name: [oops");
    e.reload();
    assert!(matches!(e.export_preview("review", &ExportOptions::default()), Err(EngineError::NotFound(_))));
}

#[tokio::test]
async fn a_secret_in_any_file_refuses_the_export_without_naming_its_value() {
    let token = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
    for (rel, text) in [
        ("skills/verify/scripts/check.sh", format!("#!/bin/sh\ncurl -H 'Authorization: Bearer {token}' x\n")),
        ("guidelines/voice.md", format!("# Voice\n\nuse {token}\n")),
        ("automations/review/skills/local/SKILL.md", "# Local\n\nsee https://user:hunter2@example.org/x\n".to_string()),
        (
            "knowledge/docs/knowledge.yaml",
            "name: Docs\ndescription: see https://example.org/a?token=abc\nsources: [{ type: dir, path: ~/docs }]\naccess: both\n"
                .to_string(),
        ),
        ("skills/verify/.env", "A=b\n".to_string()),
    ] {
        let (t, e) = home();
        write(t.path(), rel, &text);
        let r = e.export_preview("review", &ExportOptions::default()).expect("preview");
        let refused = r.refused.unwrap_or_else(|| panic!("{rel} was not refused"));
        assert_eq!(refused.kind, "secret", "{rel}: {refused:?}");
        assert!(!refused.message.contains(token) && !refused.message.contains("hunter2"), "{}", refused.message);
        let err = e.export_automation("review", &ExportOptions::default(), None).await;
        assert!(err.is_err(), "{rel}");
        assert!(std::fs::read_dir(t.path().join("exports")).map_or(true, |d| d.count() == 0), "nothing was written for {rel}");
    }
}

#[tokio::test]
async fn a_random_looking_string_needs_a_per_finding_confirm() {
    let (t, e) = home();
    write(t.path(), "guidelines/voice.md", "# Voice\n\nBaseline commit 9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c3d2e1f0a.\n");
    let r = e.export_preview("review", &ExportOptions::default()).expect("preview");
    assert!(r.refused.is_none());
    assert_eq!(r.findings.len(), 1);
    assert!(r.findings[0].file == "guidelines/voice.md" && r.findings[0].line == 3 && !r.findings[0].describe().contains("9f8a7b"));
    let err = e.export_automation("review", &ExportOptions::default(), None).await.expect_err("needs a confirm");
    assert!(matches!(err, EngineError::Refused { kind: "secret", .. }), "{err:?}");
    let confirmed = ExportOptions { not_secret: r.findings.iter().map(|f| f.key.clone()).collect(), ..Default::default() };
    let done = e.export_automation("review", &confirmed, None).await.expect("exports once confirmed");
    assert!(done.text.contains("9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c3d2e1f0a"));
    // A confirm for another finding does not cover this one.
    let other = ExportOptions { not_secret: ["000000000000".to_string()].into(), ..Default::default() };
    assert!(e.export_automation("review", &other, Some(&t.path().join("x.yaml"))).await.is_err());
}

#[tokio::test]
async fn a_path_under_the_owners_home_folder_is_kept_with_a_warning() {
    let (t, e) = home();
    let me = std::env::var("HOME").expect("HOME");
    write(
        t.path(),
        "automations/review/automation.yaml",
        &format!("name: Review\ncapabilities:\n  paths: {{ '{me}/src/project': read }}\n"),
    );
    e.reload();
    let done = e.export_automation("review", &ExportOptions::default(), None).await.expect("exports");
    assert!(done.text.contains(&format!("{me}/src/project")), "kept as written");
    assert!(done.warnings.iter().any(|w| w.contains("names your user folder") && w.contains("capabilities.paths")), "{:?}", done.warnings);
}

#[tokio::test]
async fn more_things_that_cannot_be_exported_are_refused_by_name() {
    use std::os::unix::fs::symlink;
    // A file that is no regular file (a named pipe).
    let (t, e) = home();
    let fifo = t.path().join("automations/review/pipe");
    assert!(std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo").success());
    assert_eq!(refusal(&e, "pipe").0, "symlink");
    // A linked folder on the way to a skill it links.
    let (t, e) = home();
    std::fs::rename(t.path().join("skills/verify"), t.path().join("skills/verify-real")).expect("mv");
    symlink(t.path().join("skills/verify-real"), t.path().join("skills/verify")).expect("link");
    let (kind, msg) = refusal(&e, "folder");
    assert_eq!(kind, "symlink");
    assert!(msg.contains("symbolic link"), "{msg}");
    // More files than a bundle holds.
    let (t, e) = home();
    for i in 0..hangar_core::bundle::MAX_FILES + 4 {
        write(t.path(), &format!("automations/review/notes/n{i}.md"), "x\n");
    }
    assert_eq!(refusal(&e, "many").0, "size");
    // An action that cannot be cut out as one entry.
    let (t, e) = home();
    write(
        t.path(),
        "actions.yaml",
        "{ comment: { name: Comment, type: manual }, notify: { name: Notify, type: manual }, unused: { name: U, type: manual } }\n",
    );
    e.reload();
    let (kind, msg) = refusal(&e, "flow");
    assert_eq!(kind, "load");
    assert!(msg.contains("cannot be cut out"), "{msg}");
    // Text that is small enough to hold but too big once written out (each line is indented in the file).
    let (t, e) = home();
    write(t.path(), "automations/review/notes/lines.md", &"a\n".repeat(300_000));
    assert_eq!(refusal(&e, "tabs").0, "size");
    // A place to write that is not there.
    let (t, e) = home();
    let err =
        e.export_automation("review", &ExportOptions::default(), Some(&t.path().join("nope/dir/x.yaml"))).await.expect_err("no folder");
    assert!(matches!(err, EngineError::Io(_)), "{err:?}");
}
