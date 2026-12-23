use super::*;

#[test]
fn a_fix_names_whom_it_is_about_from_its_file() {
    assert_eq!(who_of("automations/release-notes/automation.yaml"), "release-notes");
    assert_eq!(who_of("automations/a/skills/s/SKILL.md"), "a");
    assert_eq!(who_of("knowledge/notes/knowledge.yaml"), "notes");
    assert_eq!(who_of("guidelines/voice.md"), "voice");
    assert_eq!(who_of("hangar.yaml"), "hangar.yaml");
}

#[test]
fn a_dry_run_copies_only_small_definition_files_and_stops_at_its_limits() {
    let from = tempfile::tempdir().expect("from");
    std::fs::create_dir_all(from.path().join("a/b")).expect("dirs");
    std::fs::write(from.path().join("a/one.yaml"), "x: 1\n").expect("yaml");
    std::fs::write(from.path().join("a/b/two.md"), "# two\n").expect("md");
    std::fs::write(from.path().join("a/run.sh"), "echo no\n").expect("script");
    std::fs::write(from.path().join("a/big.yaml"), "x".repeat(usize::try_from(COPY_BYTES).unwrap_or(0) + 1)).expect("big");
    let to = tempfile::tempdir().expect("to");
    let mut count = 0;
    copy_tree(from.path(), to.path(), 0, &mut count).expect("copies");
    assert_eq!(count, 2, "two definition files");
    assert!(to.path().join("a/one.yaml").is_file() && to.path().join("a/b/two.md").is_file());
    assert!(!to.path().join("a/run.sh").exists() && !to.path().join("a/big.yaml").exists(), "only small yaml and Markdown");
    // Too many files: refused, never a half copy that is judged.
    let mut full = COPY_FILES;
    let err = copy_tree(from.path(), tempfile::tempdir().expect("t").path(), 0, &mut full).expect_err("limit");
    assert!(err.to_string().contains("too many"));
    // Too deep: nothing below the limit is read; a folder that is not there is nothing.
    let mut none = 0;
    copy_tree(from.path(), to.path(), COPY_DEPTH + 1, &mut none).expect("too deep is skipped");
    copy_tree(&from.path().join("absent"), to.path(), 0, &mut none).expect("absent is skipped");
    assert_eq!(none, 0);
}

fn engine_at(root: &std::path::Path) -> Engine {
    std::fs::write(root.join("hangar.yaml"), "notifications: false\n").expect("settings");
    Engine::builder(root).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine")
}

#[tokio::test]
async fn a_file_that_fails_after_it_was_written_is_put_back_and_its_journal_row_goes() {
    let home = tempfile::tempdir().expect("home");
    let e = engine_at(home.path());
    let path = home.path().join("note.txt");
    std::fs::write(&path, "before\n").expect("file");
    let note = BatchNote { batch: "b".into(), n: 1, of: 1 };
    let row = e.journal(&note, "definition", "x", "note.txt", "Quote it".into(), vec![], "before\n", "after\n");
    let id = row.id.clone();
    let Err(err) = e.write_journalled(row, &path, "note.txt", "before\n", "after\n", |_, _| Some("it would not load".into())).await else {
        panic!("a file that fails after it was written is refused");
    };
    assert_eq!(err.kind, "no_load");
    assert!(err.why.contains("was put back") && err.why.contains("Nothing was changed"), "{}", err.why);
    assert_eq!(std::fs::read_to_string(&path).expect("read"), "before\n", "exactly as it was");
    assert!(e.inner.store.batch_fix(&id).await.expect("read").is_none(), "no journal row for a fix that was not made");
}

#[tokio::test]
async fn a_file_that_cannot_be_put_back_is_reported_as_changed_never_as_not_applied() {
    let home = tempfile::tempdir().expect("home");
    let e = engine_at(home.path());
    let path = home.path().join("note.txt");
    std::fs::write(&path, "before\n").expect("file");
    let note = BatchNote { batch: "b".into(), n: 1, of: 1 };
    let row = e.journal(&note, "definition", "x", "note.txt", "Quote it".into(), vec![], "before\n", "after\n");
    // Something else edits the file right after it was written, so the put-back is refused (it would lose that edit).
    let edited = path.clone();
    let written = e
        .write_journalled(row, &path, "note.txt", "before\n", "after\n", move |_, _| {
            std::fs::write(&edited, "someone else\n").expect("edit");
            Some("it would not load".into())
        })
        .await;
    let Ok((row, warning)) = written else { panic!("the fix was made, so it is not refused") };
    let warning = warning.expect("said so");
    assert!(warning.contains("could not be put back") && warning.contains("left as fixed"), "{warning}");
    assert_eq!(std::fs::read_to_string(&path).expect("read"), "someone else\n");
    assert_eq!(e.inner.store.batch_fix(&row.id).await.expect("read").expect("kept").state, "pending", "the journal still holds it");
    // A record that cannot be flipped says it will be finished at the next start.
    assert!(e.finish_row("no-such-row").await.expect("said so").contains("next start"));
    assert!(e.finish_row(&row.id).await.is_none());
}

#[test]
fn a_changed_file_is_stale_and_any_other_failure_is_failed() {
    assert_eq!(Refusal::from(EngineError::Conflict("changed".into())).kind, "stale");
    assert_eq!(Refusal::from(EngineError::Io("disk".into())).kind, "failed");
}

#[test]
fn words_start_a_sentence_or_sit_in_the_middle_of_one() {
    assert_eq!((upper_first("quote it"), upper_first("")), ("Quote it".to_string(), String::new()));
    assert_eq!((lower_first("Quote it"), lower_first("")), ("quote it".to_string(), String::new()));
}

#[test]
fn an_audit_detail_says_which_batch_it_was_one_of() {
    let note = BatchNote { batch: "b1".into(), n: 2, of: 4 };
    let d = with_batch(json!({ "file": "x" }), Some(&note), Some("row1"));
    assert_eq!(
        (d["batch"].as_str(), d["batch_n"].as_u64(), d["batch_of"].as_u64(), d["fix"].as_str()),
        (Some("b1"), Some(2), Some(4), Some("row1"))
    );
    assert_eq!(with_batch(json!({ "file": "x" }), None, None), json!({ "file": "x" }));
}
