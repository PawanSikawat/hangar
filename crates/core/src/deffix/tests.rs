use super::*;

#[test]
fn file_kinds_come_from_the_path() {
    for (rel, kind) in [
        ("hangar.yaml", Some(FileKind::Settings)),
        ("connectors.yaml", Some(FileKind::Connectors)),
        ("actions.yaml", Some(FileKind::Actions)),
        ("profile.yaml", Some(FileKind::Profile)),
        ("automations/a/automation.yaml", Some(FileKind::Automation)),
        ("knowledge/k/knowledge.yaml", Some(FileKind::Knowledge)),
        ("skills/s/SKILL.md", Some(FileKind::Skill)),
        ("automations/a/skills/s/SKILL.md", Some(FileKind::Skill)),
        ("guidelines/g.md", Some(FileKind::Guideline)),
        ("automations/a/guidelines/learned.md", Some(FileKind::Guideline)),
        ("automations/a", None),
        ("automations/a/evals/e.yaml", None),
        ("guidelines/.md", None),
        ("state/hangar.db", None),
    ] {
        assert_eq!(FileKind::of(rel), kind, "{rel}");
    }
    assert!(FileKind::Automation.may_ask() && !FileKind::Profile.may_ask() && !FileKind::Settings.may_ask());
    for k in [
        FileKind::Settings,
        FileKind::Connectors,
        FileKind::Actions,
        FileKind::Profile,
        FileKind::Automation,
        FileKind::Knowledge,
        FileKind::Skill,
        FileKind::Guideline,
    ] {
        assert!(crate::reference::section(k.heading()).is_some(), "{k:?} has a section in the reference");
    }
}

#[test]
fn every_kind_is_checked_with_its_own_type_and_validation() {
    let ok = [
        (FileKind::Settings, "default_agent: claude\n"),
        (FileKind::Connectors, "github:\n  name: GitHub\n  levels:\n    read: [\"Bash(gh pr view *)\"]\n"),
        (FileKind::Actions, "note:\n  name: Note\n  type: command\n  command: [cat]\n  stdin: body\n"),
        (FileKind::Profile, "name: Sam\n"),
        (FileKind::Automation, "name: A\ntrigger: { type: manual }\nsteps:\n  - title: T\n    instructions: I\n"),
        (FileKind::Knowledge, "name: K\nsources:\n  - { type: dir, path: /tmp/k }\n"),
        (FileKind::Skill, "---\nname: S\n---\nBody\n"),
        (FileKind::Guideline, "No front matter at all.\n"),
    ];
    for (kind, text) in ok {
        assert_eq!(syntax_problem(kind, text), None, "{kind:?}");
    }
    let bad = [
        (FileKind::Settings, "default_agent: nobody\n", "nobody"),
        (FileKind::Connectors, "github:\n  name: GitHub: x\n", "mapping values"),
        (FileKind::Connectors, "Bad Id:\n  name: GitHub\n  levels:\n    read: [\"Bash(gh pr view *)\"]\n", "Bad Id"),
        (FileKind::Actions, "note:\n  name: Note\n  type: command\n", "note: "),
        (FileKind::Actions, "a: [", "invalid type"),
        (FileKind::Profile, "name: {{x}}\n", ""),
        (FileKind::Automation, "name: A\ntrigger: { type: schedule, cron: nope }\n", "cron"),
        (FileKind::Automation, "name: A: b\n", "must be quoted"),
        (FileKind::Knowledge, "name: K\n", "source"),
        (FileKind::Knowledge, "nme: K\n", "unknown field"),
        (FileKind::Skill, "---\nname: a: b\n---\nBody\n", "front matter"),
        (FileKind::Guideline, "---\nname: x\n", "never closes"),
    ];
    for (kind, text, part) in bad {
        let p = syntax_problem(kind, text).unwrap_or_else(|| panic!("{kind:?} {text:?} should not load"));
        assert!(p.contains(part), "{kind:?}: {p}");
    }
}

#[test]
fn a_problems_key_ignores_its_numbers() {
    let p = |m: &str| Problem {
        file: "automations/a/automation.yaml".into(),
        kind: Some("automation"),
        id: Some("a".into()),
        message: m.into(),
    };
    let a = problem_key(&p("mapping values are not allowed at line 4 column 9"));
    assert_eq!(a, problem_key(&p("mapping values are not allowed at line 5 column 9")));
    assert_ne!(a, problem_key(&p("duplicate field `name`")));
    assert_eq!(problem_key(&Problem { file: "f".into(), kind: None, id: None, message: "m1".into() }), "f|||m");
}

#[test]
fn the_window_is_the_named_lines_and_three_around_them() {
    assert_eq!(window("x at line 10 column 2", 100), Some((7, 13)));
    assert_eq!(window("x at line 2 column 2, while parsing at line 1 column 1", 3), Some((1, 3)));
    assert_eq!(window("x at line 40 column 1, while parsing at line 10 column 1", 100), None, "too far apart");
    assert_eq!(window("duplicate field `name`", 10), None);
}

#[test]
fn splicing_keeps_line_endings_and_the_last_newline() {
    let with = vec!["B".to_string(), "C".to_string()];
    assert_eq!(splice("a\nb\nc\n", 2, 2, &with), "a\nB\nC\nc\n");
    assert_eq!(splice("a\r\nb\r\nc", 2, 3, &with), "a\r\nB\r\nC");
    assert_eq!(splice("a\nb\n", 1, 2, &[]), "\n");
    assert_eq!(lines("a\nb\n"), ["a", "b"]);
    assert_eq!(lines("a\r\nb"), ["a", "b"]);
}

#[test]
fn mixed_line_endings_are_seen() {
    assert!(mixed_endings("a\r\nb\nc"));
    assert!(!mixed_endings("a\r\nb\r\n") && !mixed_endings("a\nb\n") && !mixed_endings("a"));
    assert!(mixed_endings("a\rb\n"), "a carriage return that ends no line");
    assert_eq!(crate::yaml_fix::fix("mapping values are not allowed in this context at line 1 column 12", "name: Note: x\r\nb: c\n"), None);
}

#[test]
fn hidden_and_control_characters_are_bad() {
    for c in ['\t', '\n', '\u{7}', '\u{2028}', '\u{feff}', '\u{202e}', '\u{200b}'] {
        assert!(bad_char(c), "{c:?}");
    }
    for c in ['a', 'é', '“', ' '] {
        assert!(!bad_char(c), "{c:?}");
    }
}

const AUTO: &str = "name: A\ndescription: |\n  Long text\ntrigger: { type: manual }\nsteps:\n  - title: Read\n    instructions: |\n      Read it.\n\n      Then more.\ncapabilities:\n  tools: [gh,\n    rg]\n  network: []\n# a comment\n";

#[test]
fn a_lines_path_comes_from_indentation() {
    let l = lines(AUTO);
    let path = |i: usize| path_at(&l, i).join(".");
    assert_eq!(path(0), "name");
    assert_eq!(path(2), "description");
    assert_eq!(path(3), "trigger");
    assert_eq!(path(5), "steps.title");
    assert_eq!(path(7), "steps.instructions");
    assert_eq!(path(8), "steps.instructions", "a blank line inside a block");
    assert_eq!(path(12), "capabilities.tools", "a flow list's next line");
    assert_eq!(path(13), "capabilities.network");
    assert_eq!(path(14), "", "a top-level comment is under nothing");
    assert_eq!(path(99), "");
}

#[test]
fn only_wording_is_plain() {
    let l = lines(AUTO);
    let plain: Vec<usize> = (0..l.len()).filter(|&i| plain_line(FileKind::Automation, &l, i)).collect();
    assert_eq!(plain, [0, 1, 2, 5, 6, 7, 8, 9]);
    assert!(!plain_line(FileKind::Connectors, &["name: x"], 0), "connectors and actions are never plain");

    let doc = lines("---\nname: S\nallowed: x\n---\nBody line\n");
    let plain: Vec<usize> = (0..doc.len()).filter(|&i| plain_line(FileKind::Skill, &doc, i)).collect();
    assert_eq!(plain, [1, 4], "the fences and other front-matter keys are not wording");
    assert!(plain_line(FileKind::Guideline, &lines("Just a body\n"), 0));
    assert!(!plain_line(FileKind::Guideline, &lines("---\nname: x\n"), 1), "unclosed front matter");

    assert!(plain_change(FileKind::Automation, AUTO, &AUTO.replace("name: A", "name: B"), &[1], &[1]));
    assert!(!plain_change(FileKind::Automation, AUTO, AUTO, &[14], &[]), "a removed access line");
    assert!(!plain_change(FileKind::Automation, AUTO, AUTO, &[0], &[1]), "line 0 is no line");
}

#[test]
fn front_matter_lines_are_file_lines() {
    let text = "---\nname: X\ndescription: Use when: foo\n---\nBody\n";
    let msg = syntax_problem(FileKind::Skill, text).expect("broken");
    assert_eq!(crate::yaml_fix::position(&msg).map(|p| p.0), Some(3), "{msg}");
    let (fixed, f) = crate::yaml_fix::fix(&msg, text).expect("a fix");
    assert_eq!(f.line, 3);
    assert_eq!(syntax_problem(FileKind::Skill, &fixed), None);
}

#[test]
fn padding_is_blank_space_that_moves_text_out_of_view_and_only_what_the_old_text_lacks() {
    assert!(!padded("a: b    # note\n  - x\n\n\nend", ""), "a short gap, ordinary indent and two blank lines are not padding");
    assert!(padded(&format!("a:{}b", " ".repeat(9)), ""));
    assert!(padded(&format!("a:{}b", "\u{3000}".repeat(9)), ""), "wide spaces count");
    assert!(padded(&format!("{}b", " ".repeat(41)), ""));
    assert!(padded("a\n\n\n\n\nb", ""));
    assert!(!padded("   \n", ""), "a line of only blank space shows nothing");
    // What the file already held is not the model's.
    let old = format!("a:{}b\nx\n\n\n\n\n\ny", " ".repeat(20));
    assert!(!padded(&old, &old));
    assert!(!padded("x\n\n\n\n\ny", &old), "a blank run no longer than the file's own");
    assert!(padded(&format!("x\n\n\n\n\n\n\n\ny\na:{}c", " ".repeat(20)), "x\n\n\n\n\n\ny"));
}
