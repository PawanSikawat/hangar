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
fn an_audit_detail_says_which_batch_it_was_one_of() {
    let note = BatchNote { batch: "b1".into(), n: 2, of: 4 };
    let d = with_batch(json!({ "file": "x" }), Some(&note), Some("row1"));
    assert_eq!(
        (d["batch"].as_str(), d["batch_n"].as_u64(), d["batch_of"].as_u64(), d["fix"].as_str()),
        (Some("b1"), Some(2), Some(4), Some("row1"))
    );
    assert_eq!(with_batch(json!({ "file": "x" }), None, None), json!({ "file": "x" }));
}
