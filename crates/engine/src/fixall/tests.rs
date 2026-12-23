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
