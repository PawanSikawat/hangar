use super::*;
use crate::spec::AutomationSpec;

fn err<T: serde::de::DeserializeOwned>(text: &str) -> String {
    match crate::yaml::from_str::<T>(text) {
        Ok(_) => String::new(),
        Err(e) => e.to_string(),
    }
}

const BASE: &str =
    "name: Example\ndescription: Reads a PR\ntrigger: { type: manual }\nsteps:\n  - title: Read\n    instructions: Read it.\n";

#[test]
fn an_unquoted_colon_in_a_value_is_quoted_and_the_file_then_parses() {
    let text = BASE.replace("description: Reads a PR", r#"description: Note: reads a "PR" \ fast"#);
    let e = err::<AutomationSpec>(&text);
    assert!(e.contains("mapping values are not allowed"), "{e}");
    let (fixed, f) = fix(&e, &text).expect("a fix");
    assert_eq!(f.line, 2);
    assert_eq!(f.after, r#"description: "Note: reads a \"PR\" \\ fast""#);
    assert_eq!(f.what, "quote the value on line 2");
    let spec: AutomationSpec = crate::yaml::from_str(&fixed).expect("parses");
    assert_eq!(spec.description, r#"Note: reads a "PR" \ fast"#, "the value is kept exactly");
}

#[test]
fn a_list_item_and_crlf_and_non_ascii_keep_their_shape() {
    let text = "name: X\r\ntrigger: { type: manual }\r\nsteps:\r\n  - title: Über: first\r\n    instructions: Do it.\r\n";
    let e = err::<AutomationSpec>(text);
    let (fixed, f) = fix(&e, text).expect(&e);
    assert_eq!(f.after, "  - title: \"Über: first\"");
    assert!(fixed.contains("\r\n") && !fixed.replace("\r\n", "").contains('\n'), "line endings kept");
    crate::yaml::from_str::<AutomationSpec>(&fixed).expect("parses");
}

#[test]
fn a_bad_indent_gives_the_same_message_but_no_fix() {
    // The colon the message names is the key's own: an indentation mistake.
    let text = BASE.replace("    instructions: Read it.", "     instructions: Read it.");
    let e = err::<AutomationSpec>(&text);
    assert!(e.contains("mapping values are not allowed"), "{e}");
    assert_eq!(fix(&e, &text), None);
}

#[test]
fn values_whose_quoting_would_change_meaning_get_no_fix() {
    for value in ["\"Note: a", "'Note: a", "Note: a #comment", "[a: b", "&anchor Note: x", "Note:\tx: y"] {
        let text = BASE.replace("description: Reads a PR", &format!("description: {value}"));
        let e = err::<AutomationSpec>(&text);
        if let Some((fixed, _)) = fix(&e, &text) {
            panic!("{value:?} was fixed into {fixed:?}");
        }
    }
    // A plain value continued on the next line.
    let text = "name: X\ndescription: Note: one\n  two\ntrigger: { type: manual }\n";
    let e = err::<AutomationSpec>(text);
    assert_eq!(fix(&e, text), None, "{e}");
}

#[test]
fn a_misspelt_key_is_renamed_to_its_one_close_match() {
    let text = BASE.replace("trigger:", "triger:");
    let e = err::<AutomationSpec>(&text);
    let (fixed, f) = fix(&e, &text).expect("a fix");
    assert_eq!((f.line, f.after.as_str()), (3, "trigger: { type: manual }"));
    assert_eq!(f.what, "rename `triger` to `trigger` on line 3");
    crate::yaml::from_str::<AutomationSpec>(&fixed).expect("parses");

    // Nested, inside a list item: `expected `title` or `instructions``.
    let text = BASE.replace("  - title: Read", "  - titel: Read");
    let e = err::<AutomationSpec>(&text);
    assert!(e.contains("expected `title` or `instructions`"), "{e}");
    let (fixed, f) = fix(&e, &text).expect("a fix");
    assert_eq!(f.after, "  - title: Read");
    crate::yaml::from_str::<AutomationSpec>(&fixed).expect("parses");
}

#[test]
fn a_rename_needs_one_clear_match_and_no_sibling_with_that_name() {
    // A list's other item has the name: not a sibling of this one.
    let text = "name: X\ntrigger: { type: manual }\nsteps:\n  - title: A\n    instructions: B\n  - titel: C\n    instructions: D\n";
    let e = err::<AutomationSpec>(text);
    let (fixed, _) = fix(&e, text).expect(&e);
    crate::yaml::from_str::<AutomationSpec>(&fixed).expect("parses");
    // The same item already has it.
    let text = "name: X\ntrigger: { type: manual }\nsteps:\n  - title: A\n    titel: C\n    instructions: D\n";
    let e = err::<AutomationSpec>(text);
    assert_eq!(fix(&e, text), None, "{e}");
    // Too far from every name.
    let text = BASE.replace("trigger:", "when_to_run:");
    assert_eq!(fix(&err::<AutomationSpec>(&text), &text), None);
    // The right name is already there: renaming would make a duplicate.
    let text = format!("{BASE}trigge: x\n");
    let e = err::<AutomationSpec>(&text);
    assert!(e.contains("unknown field `trigge`"), "{e}");
    assert_eq!(fix(&e, &text), None);
    // A one-letter key is never "close".
    assert_eq!(fix("unknown field `x`, expected `y` or `z` at line 1 column 1", "x: 1\n"), None);
    // Two names equally close.
    assert_eq!(fix("unknown field `tag`, expected `tab` or `tap` at line 1 column 1", "tag: 1\n"), None);
    // The key is not where the message says.
    assert_eq!(fix("unknown field `tgs`, expected `tags` at line 1 column 3", "tgs: 1\n"), None);
}

#[test]
fn other_messages_and_bad_positions_get_no_fix() {
    assert_eq!(fix("duplicate field `name`", "name: a\nname: b\n"), None);
    assert_eq!(fix("found a tab character at line 2 column 1", "a: 1\n\tb: 2\n"), None);
    assert_eq!(fix("mapping values are not allowed in this context at line 9 column 3", "a: b: c\n"), None, "no line 9");
    assert_eq!(fix("mapping values are not allowed in this context at line 0 column 3", "a: b: c\n"), None);
    assert_eq!(position("no position here"), None);
    assert_eq!(fix("mapping values are not allowed in this context at line 1 column 9", "\"a b\": c: d\n"), None, "a quoted key");
}

#[test]
fn positions_and_named_lines_are_read_from_the_message() {
    let m = "did not find expected key at line 28 column 29, while parsing a block mapping at line 14 column 5";
    assert_eq!(position(m), Some((28, 29)));
    assert_eq!(lines_named(m), [28, 14]);
    assert_eq!(lines_named("duplicate field `name`"), Vec::<usize>::new());
}

#[test]
fn distance_counts_a_swap_as_one_edit() {
    assert_eq!(distance("titel", "title"), 1);
    assert_eq!(distance("timout_secs", "timeout_secs"), 1);
    assert_eq!(distance("", "abc"), 3);
    assert_eq!(distance("abc", "abc"), 0);
}
