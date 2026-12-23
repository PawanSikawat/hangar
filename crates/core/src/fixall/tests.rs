use super::*;

const OK: &str = "name: Weekly PR digest\nsteps:\n- title: Write the digest\n  instructions: One line per pull request.\ncapabilities:\n  connectors:\n    github: write\n  network:\n  - api.example.org\npermissions:\n  default: never\n";
const BROKEN: &str = "name: Weekly PR digest\nsteps:\n- title: Write the digest\n  instructions: Summarise: each pull request.\ncapabilities:\n  network:\n  - api.example.org\n";
const FIXED: &str = "name: Weekly PR digest\nsteps:\n- title: Write the digest\n  instructions: \"Summarise: each pull request.\"\ncapabilities:\n  network:\n  - api.example.org\n";

#[test]
fn a_wording_fix_that_loads_is_safe() {
    assert_eq!(definition_safe(FileKind::Automation, BROKEN, FIXED), Ok(()));
}

#[test]
fn only_four_kinds_of_file_can_be_batched() {
    for kind in [FileKind::Settings, FileKind::Connectors, FileKind::Actions, FileKind::Profile] {
        assert!(definition_safe(kind, BROKEN, FIXED).expect_err("refused").1.contains("only an automation"), "{kind:?}");
    }
}

#[test]
fn a_fix_that_changes_a_line_outside_wording_is_never_safe() {
    // The same shape of change, on the network list and on a permission: not wording.
    let old = "name: x\nsteps:\n- title: t\n  instructions: i\ncapabilities:\n  network:\n  - api.example.org\n";
    let new = "name: x\nsteps:\n- title: t\n  instructions: i\ncapabilities:\n  network:\n  - evil.example.org\n";
    assert!(definition_safe(FileKind::Automation, old, new).expect_err("refused").1.contains("more than names"));
    assert_eq!(definition_safe(FileKind::Automation, old, new).expect_err("refused").0, Left::Widens);
    let old = "name: x\nsteps:\n- title: t\n  instructions: i\npermissions:\n  default: never\n";
    let new = "name: x\nsteps:\n- title: t\n  instructions: i\npermissions:\n  default: auto\n";
    assert!(definition_safe(FileKind::Automation, old, new).expect_err("refused").1.contains("more than names"));
}

#[test]
fn a_fix_whose_result_does_not_load_is_never_safe() {
    let err = definition_safe(FileKind::Automation, BROKEN, "name: [\n").expect_err("refused");
    assert!(err.1.contains("still not load"), "{err:?}");
}

#[test]
fn a_fix_may_not_add_or_remove_a_line_or_change_nothing_or_add_a_hidden_character() {
    let longer = format!("{FIXED}tags:\n- a\n");
    assert!(definition_safe(FileKind::Automation, BROKEN, &longer).expect_err("refused").1.contains("add or remove"));
    assert!(definition_safe(FileKind::Automation, FIXED, FIXED).expect_err("refused").1.contains("changes nothing"));
    let hidden = FIXED.replace("Summarise", "Summar\u{200b}ise");
    assert!(definition_safe(FileKind::Automation, BROKEN, &hidden).expect_err("refused").1.contains("hidden character"));
}

#[test]
fn a_file_that_mixes_line_endings_is_never_safe() {
    let mixed = "name: x\r\nsteps:\n";
    assert!(definition_safe(FileKind::Automation, mixed, FIXED).expect_err("refused").1.contains("line endings"));
    assert!(definition_safe(FileKind::Automation, BROKEN, mixed).expect_err("refused").1.contains("line endings"));
}

#[test]
fn a_skill_fix_is_wording() {
    let old = "---\nname: Classify\ndescription: Sort: PRs\n---\nBody\n";
    let new = "---\nname: Classify\ndescription: \"Sort: PRs\"\n---\nBody\n";
    assert_eq!(definition_safe(FileKind::Skill, old, new), Ok(()));
}

#[test]
fn lowering_a_connector_level_is_safe() {
    let lowered = OK.replace("github: write", "github: read");
    assert_eq!(level_safe(OK, &lowered), Ok(()));
}

#[test]
fn raising_a_level_or_adding_a_host_is_a_widening_and_never_safe() {
    let raised = OK.replace("github: write", "github: destructive");
    assert_eq!(level_safe(OK, &raised).expect_err("refused").0, Left::Widens);
    assert!(level_safe(OK, &raised).expect_err("refused").1.contains("widen"));
    let host = OK.replace("  - api.example.org\n", "  - api.example.org\n  - hooks.example.org\n");
    assert!(level_safe(OK, &host).expect_err("refused").1.contains("widen"));
    // Even with a lowering beside it, one widening in the same file keeps the whole fix out.
    let both = OK.replace("github: write", "github: read").replace("  - api.example.org\n", "  - api.example.org\n  - hooks.example.org\n");
    assert!(level_safe(OK, &both).expect_err("refused").1.contains("widen"));
}

#[test]
fn a_level_fix_that_changes_nothing_or_breaks_a_file_is_refused() {
    assert!(level_safe(OK, OK).expect_err("refused").1.contains("nothing"));
    assert!(level_safe("name: [\n", OK).expect_err("refused").1.contains("before"));
    assert!(level_safe(OK, "name: [\n").expect_err("refused").1.contains("after"));
    let invalid = OK.replace("name: Weekly PR digest", "name: ''");
    assert!(level_safe(OK, &invalid).expect_err("refused").1.contains("does not load"));
}

#[test]
fn every_reason_a_fix_stays_out_has_a_tag() {
    let tags: Vec<&str> = [Left::NeedsTool, Left::Widens, Left::Remote, Left::Held, Left::OwnClick].iter().map(|l| l.tag()).collect();
    assert_eq!(tags, ["Needs an AI tool", "Widens", "Remote pack", "Held", "Its own click"]);
}
