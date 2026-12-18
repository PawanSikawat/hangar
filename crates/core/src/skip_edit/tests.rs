use super::*;
use crate::spec::AutomationSpec;
use crate::spec::action::ActionsFile;

fn w(words: &[&str]) -> Vec<String> {
    words.iter().map(|s| s.to_string()).collect()
}

fn skips(text: &str) -> Vec<String> {
    let s: AutomationSpec = crate::yaml::from_str(text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    s.analyse.skip_list()
}

const A: &str = "name: A\ntrigger: { type: manual }\n";

#[test]
fn a_skip_is_added_in_every_handled_form_and_parses() {
    let add = |t: &str| add_skip(t, Owner::Top, &w(&["guideline.text", "automation.steps"])).expect("added");
    let none = add(A);
    assert_eq!(none, format!("{A}analyse: {{ skip: [guideline.text, automation.steps] }}\n"));
    assert_eq!(skips(&none), w(&["guideline.text", "automation.steps"]));

    let flow = add(&format!("{A}analyse: {{ auto: low }}  # mine\n"));
    assert!(flow.contains("analyse: { skip: [guideline.text, automation.steps], auto: low }  # mine"), "{flow}");
    let flow_skip = add(&format!("{A}analyse: {{ skip: [trigger.schedule] }}\n"));
    assert_eq!(skips(&flow_skip), w(&["trigger.schedule", "guideline.text", "automation.steps"]));
    let scalar = add(&format!("{A}analyse: {{ skip: trigger.schedule }}\n"));
    assert_eq!(skips(&scalar).len(), 3);

    let block = add(&format!("{A}analyse:\n  min_signals: 5\n  skip: [executor.model]  # no opus checks\nlifecycle: single\n"));
    assert!(block.contains("  skip: [executor.model, guideline.text, automation.steps]  # no opus checks\nlifecycle: single"), "{block}");
    assert_eq!(skips(&block).len(), 3);
    let block_no_skip = add(&format!("{A}analyse:\n  min_signals: 5\n"));
    assert!(block_no_skip.contains("analyse:\n  skip: [guideline.text, automation.steps]\n  min_signals: 5"), "{block_no_skip}");
    assert_eq!(skips(&block_no_skip).len(), 2);

    let crlf = add(&A.replace('\n', "\r\n"));
    assert!(crlf.ends_with("analyse: { skip: [guideline.text, automation.steps] }\r\n"), "{crlf:?}");
    assert_eq!(add(&none), none, "adding again changes nothing");
}

#[test]
fn forms_it_cannot_edit_safely_are_refused_with_the_line_to_write() {
    for text in [
        format!("{A}analyse:\n  skip:\n    - trigger.schedule\n"),
        format!("{A}analyse: &a {{ auto: low }}\n"),
        format!("{A}analyse: {{ skip: [\"quoted word\"] }}\n"),
        format!("{A}analyse: {{ auto: low,\n  skip: [x] }}\n"),
        format!("{A}analyse: low\n"),
    ] {
        let e = add_skip(&text, Owner::Top, &w(&["guideline.text"])).expect_err(&text);
        assert!(e.contains("write this yourself: `analyse: { skip: [guideline.text] }`"), "{e}");
    }
}

#[test]
fn a_skip_is_removed_exactly_and_empty_parts_go() {
    let rm = |t: &str| remove_skip(t, Owner::Top, &w(&["guideline.text", "automation.steps"]));
    let added = add_skip(A, Owner::Top, &w(&["guideline.text", "automation.steps"])).expect("added");
    assert_eq!(rm(&added).expect("removed"), A, "the added line goes");
    let flow = format!("{A}analyse: {{ skip: [trigger.schedule, guideline.text, automation.steps], auto: low }}\n");
    assert!(rm(&flow).expect("removed").contains("analyse: { skip: [trigger.schedule], auto: low }"));
    let only = format!("{A}analyse: {{ skip: [guideline.text, automation.steps], auto: low }}\n");
    assert!(rm(&only).expect("removed").contains("analyse: { auto: low }"));
    let block = format!("{A}analyse:\n  skip: [guideline.text, automation.steps]\nlifecycle: single\n");
    assert_eq!(rm(&block).expect("removed"), format!("{A}lifecycle: single\n"));
    let block_more = format!("{A}analyse:\n  skip: [guideline.text, automation.steps]\n  min_signals: 5\n");
    assert_eq!(rm(&block_more).expect("removed"), format!("{A}analyse:\n  min_signals: 5\n"));

    let changed = format!("{A}analyse: {{ skip: [guideline.text] }}\n");
    assert!(rm(&changed).expect_err("one is gone").contains("changed since"));
    let twice = format!("{A}analyse: {{ skip: [guideline.text, guideline.text, automation.steps] }}\n");
    assert!(rm(&twice).is_err());
}

const ACTIONS: &str = "reply:\n  name: Reply\n  type: manual\nnote:\n  name: Note\n  type: manual\n  contract: { links: [github.com] }\n";

#[test]
fn an_actions_skip_goes_inside_its_own_entry() {
    let words = w(&["action.contract"]);
    let added = add_skip(ACTIONS, Owner::Entry("note"), &words).expect("added");
    assert!(added.ends_with("  contract: { links: [github.com] }\n  analyse: { skip: [action.contract] }\n"), "{added}");
    let file: ActionsFile = crate::yaml::from_str(&added).expect("parses");
    assert_eq!(file["note"].analyse.skip_list(), words);
    assert!(file["reply"].analyse.is_empty());
    let first = add_skip(ACTIONS, Owner::Entry("reply"), &words).expect("added");
    assert!(first.contains("  type: manual\n  analyse: { skip: [action.contract] }\nnote:"), "{first}");
    assert_eq!(remove_skip(&added, Owner::Entry("note"), &words).expect("removed"), ACTIONS);
    assert!(add_skip(ACTIONS, Owner::Entry("gone"), &words).expect_err("no entry").contains("under `gone:`"));
}

#[test]
fn an_actions_skip_goes_before_the_next_entrys_comment() {
    let text = "note:\n  name: Note\n  type: manual\n\n# Posts to GitHub\ngh:\n  name: GH\n  type: manual\n";
    let added = add_skip(text, Owner::Entry("note"), &w(&["action.contract"])).expect("added");
    assert!(
        added.starts_with("note:\n  name: Note\n  type: manual\n  analyse: { skip: [action.contract] }\n\n# Posts to GitHub\ngh:"),
        "{added}"
    );
}
