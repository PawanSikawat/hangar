use super::*;

pub(crate) const AUTOMATION: &str = "\
name: Review pull requests
description: Looks at each new pull request.
trigger: { type: schedule, cron: '0 9 * * 1-5' }
runbook: runbook.md
skills: [verify-sig]
guidelines: [voice]
knowledge: [project-docs]
capabilities:
  network: [api.example.org]
  paths: { ~/src/project: read }
  connectors: { github: read }
  tools:
    - git
    - { name: gh, allow: [pr view] }
permissions:
  default: never
  github-comment: approve
  notify: auto
autopilot:
  notify: { undo_secs: 60 }
send_after:
  github-comment: { delay: 10m }
health:
  - { name: gh is signed in, command: [gh, auth, status] }
steps:
  - { title: Read, instructions: 'Read the pull request, then use `github-comment`.' }
";

pub(crate) fn fixture() -> Bundle {
    let s = |x: &str| x.to_string();
    Bundle {
        hangar_version: s("0.1.2"),
        exported_at: s("2026-12-28T10:00:00Z"),
        suggested_id: s("pr-review"),
        automation: BTreeMap::from([
            (s("automation.yaml"), s(AUTOMATION)),
            (s("runbook.md"), s("# Runbook\n\nBe careful.\n")),
            (s("skills/check-pr/SKILL.md"), s("---\nname: Check PR\ndescription: Check a pull request.\n---\nLook at the diff.\n")),
            (s("skills/check-pr/scripts/lint.sh"), s("#!/bin/sh\necho ok\n")),
            (s("guidelines/learned.md"), s("# Learned\n\nKeep it short.\n")),
        ]),
        skills: BTreeMap::from([(
            s("verify-sig"),
            BTreeMap::from([
                (s("SKILL.md"), s("---\nname: Verify\ndescription: Verify signatures.\n---\nCheck it.\n")),
                (s("references/api.md"), s("Notes.\n")),
            ]),
        )]),
        guidelines: BTreeMap::from([(s("voice"), s("# Voice\n\nBe direct.\n"))]),
        knowledge: BTreeMap::from([(
            s("project-docs"),
            s(
                "name: Project docs\nsources:\n  - { type: dir, path: ~/src/project/docs }\n  - { type: url, url: 'https://docs.example.org/guide' }\nrefresh: '0 6 * * *'\naccess: both\n",
            ),
        )]),
        actions: BTreeMap::from([
            (
                s("github-comment"),
                s(
                    "github-comment:\n  name: Comment\n  type: command\n  command: [gh, pr, comment, '{target}', --body-file, '-']\n  stdin: body\n",
                ),
            ),
            (s("notify"), s("notify:\n  name: Notify me\n  type: manual\n")),
        ]),
        executable: BTreeSet::from([s("automation/skills/check-pr/scripts/lint.sh")]),
    }
}

fn emit_parse(b: &Bundle) -> Bundle {
    parse(&b.emit().expect("emits")).expect("parses")
}

#[test]
fn a_bundle_reads_back_exactly_as_written() {
    let b = fixture();
    b.check().expect("the fixture is a good bundle");
    let text = b.emit().expect("emits");
    assert!(text.starts_with("# A Hangar automation."));
    assert!(text.contains("hangar_bundle: 1"));
    assert_eq!(parse(&text).expect("parses"), b);
    // What it needs is written out for the reader, and recomputed by an import.
    assert!(text.contains("connectors:") && text.contains("github: read"));
    assert!(text.contains("machine_paths:") && text.contains("~/src/project"));
}

fn refused(text: &str) -> Refusal {
    parse(text).map(|_| text.chars().take(300).collect::<String>()).expect_err("refused")
}

#[test]
fn a_file_that_is_not_a_bundle_is_told_apart_from_a_newer_one() {
    for t in ["", "name: x\n", "- a\n- b\n", "hangar_bundle: 1\n", ": : :"] {
        assert_eq!(refused(t).kind, "not_a_bundle", "{t:?}");
    }
    assert_eq!(refused("hangar_bundle: 2\nanything: [1]\n").kind, "newer");
    // A newer file may have keys this one has never heard of; an older-format file with a stray key is not one of ours.
    let good = fixture().emit().expect("emits");
    assert_eq!(refused(&good.replace("hangar_bundle: 1", "hangar_bundle: 1\nsurprise: yes")).kind, "not_a_bundle");
    assert_eq!(refused(&good.replace("hangar_bundle: 1", "hangar_bundle: 3")).kind, "newer");
    assert_eq!(refused(&format!("\u{feff}{good}")).kind, "not_a_bundle");
    assert_eq!(refused(&format!("{good}\0")).kind, "not_a_bundle");
    assert_eq!(refused(&good.replace('\n', "\r\n").replacen("\r\n", "\n", 1)).kind, "not_a_bundle", "mixed endings");
}

#[test]
fn size_and_count_limits_are_checked() {
    let mut b = fixture();
    b.guidelines.insert("big".into(), "x ".repeat(MAX_BYTES / 2 + 10));
    assert_eq!(b.check().expect_err("too big").kind, "too_big");
    assert_eq!(refused(&"a".repeat(MAX_FILE_BYTES + 1)).kind, "too_big");
    let mut b = fixture();
    for i in 0..MAX_FILES {
        b.automation.insert(format!("notes/n{i}.md"), "x\n".into());
    }
    assert_eq!(b.check().expect_err("too many").kind, "too_big");
    let mut b = fixture();
    b.automation.insert("a/b/c/d/e/f/g/h/i.md".into(), "x\n".into());
    assert_eq!(b.check().expect_err("deep").kind, "bad_path");
}

#[test]
fn a_duplicate_key_a_tag_and_an_alias_are_refused() {
    let good = fixture().emit().expect("emits");
    let dup = good.replace("files:\n", "files:\n  automation:\n    automation.yaml: 'name: x'\n");
    assert_eq!(refused(&dup).kind, "not_a_bundle", "two `automation` keys");
    let two_files = good.replacen("    runbook.md:", "    runbook.md: |\n      first\n    runbook.md:", 1);
    assert_eq!(refused(&two_files).kind, "not_a_bundle", "two files of one name");
    let tagged = good.replacen("runbook.md: ", "runbook.md: !local ", 1);
    assert_eq!(refused(&tagged).kind, "not_a_bundle");
    let custom = good.replacen("exported_at: ", "exported_at: !custom ", 1);
    assert_eq!(refused(&custom).kind, "not_a_bundle");
    // An alias repeating a text amplifies a file: the strings may not add up to more than the file.
    let alias = "hangar_bundle: 1\nhangar_version: '1'\nexported_at: '1'\nautomation: a\nfiles:\n  automation:\n    automation.yaml: &a 'name: A\n  {pad}'\n    b.md: *a\n";
    let alias = alias.replace("{pad}", &"x".repeat(300));
    let e = refused(&format!("{alias}{}", (0..400).map(|i| format!("    c{i}.md: *a\n")).collect::<String>()));
    assert!(e.message.contains("alias"), "{e}");
}

#[test]
fn paths_are_plain_and_never_leave_the_folder() {
    for bad in [
        "../x",
        "a/../b",
        "/etc/passwd",
        "a//b",
        ".hidden",
        "a/.env",
        "x y",
        "é.md",
        "a\\b",
        ".DS_Store",
        "run.sh~",
        "id_rsa",
        "credentials.json",
        "a/b.swp",
        "..",
        "CON\u{202e}.md",
    ] {
        let mut b = fixture();
        b.automation.insert(bad.into(), "x\n".into());
        let e = b.check().expect_err(bad);
        assert!(matches!(e.kind, "bad_path" | "hidden" | "secret"), "{bad}: {e:?}");
    }
    let mut b = fixture();
    b.automation.insert("Notes.md".into(), "x\n".into());
    assert!(b.check().is_ok());
    b.automation.insert("notes.MD".into(), "x\n".into());
    assert_eq!(b.check().expect_err("case").kind, "bad_path");
    let mut b = fixture();
    b.automation.insert("scripts".into(), "x\n".into());
    b.automation.insert("scripts/a.sh".into(), "x\n".into());
    assert!(b.check().expect_err("file and folder").message.contains("both a file and a folder"));
    for id in ["Bad", "a/b", "..", "", "-x"] {
        let mut b = fixture();
        b.guidelines.insert(id.into(), "x\n".into());
        assert_eq!(b.check().expect_err(id).kind, "bad_path", "{id}");
        let mut b = fixture();
        b.suggested_id = id.into();
        assert_eq!(b.check().expect_err(id).kind, "bad_path");
    }
    let mut b = fixture();
    b.automation.insert("skills/Bad/SKILL.md".into(), "x".into());
    assert_eq!(b.check().expect_err("local skill id").kind, "bad_path");
    let mut b = fixture();
    b.automation.insert("guidelines/sub/x.md".into(), "x".into());
    assert_eq!(b.check().expect_err("nested guideline").kind, "bad_path");
    let mut b = fixture();
    b.automation.insert("guidelines/x.txt".into(), "x".into());
    assert_eq!(b.check().expect_err("not md").kind, "bad_path");
    let mut b = fixture();
    b.skills.get_mut("verify-sig").expect("skill").remove("SKILL.md");
    assert_eq!(b.check().expect_err("no SKILL.md").kind, "does_not_load");
}

#[test]
fn hidden_characters_padding_and_controls_are_refused() {
    for text in ["a\u{202e}b\n", "a\u{200b}b\n", "a\u{feff}b\n", "a\u{2028}b\n", "a\u{1b}[31mb\n", "a\u{85}b\n"] {
        let mut b = fixture();
        b.guidelines.insert("voice".into(), text.into());
        assert_eq!(b.check().expect_err(text).kind, "hidden", "{text:?}");
    }
    let mut b = fixture();
    b.guidelines.insert("voice".into(), format!("# Voice\n\nbe{}direct\n", " ".repeat(60)));
    assert_eq!(b.check().expect_err("padding").kind, "hidden");
    let mut b = fixture();
    b.guidelines.insert("voice".into(), format!("# Voice{}be direct\n", "\n".repeat(20)));
    assert_eq!(b.check().expect_err("blank lines").kind, "hidden");
    let mut b = fixture();
    b.guidelines.insert("voice".into(), "a\r\nb\nc\r\n".into());
    assert_eq!(b.check().expect_err("mixed").kind, "bad_path");
    // A tab and a plain emoji are fine.
    let mut b = fixture();
    b.guidelines.insert("voice".into(), "# Voice\n\n\tdone \u{1f44d}\n".into());
    assert!(b.check().is_ok());
}

#[test]
fn every_definition_must_load_and_a_skill_may_not_grant_in_its_front_matter() {
    let mut b = fixture();
    b.automation.insert("automation.yaml".into(), "name: [oops".into());
    assert_eq!(b.check().expect_err("syntax").kind, "does_not_load");
    let mut b = fixture();
    b.automation.insert("automation.yaml".into(), "name: x\ntrigger: { type: schedule, cron: never }\n".into());
    assert_eq!(b.check().expect_err("invalid").kind, "does_not_load");
    let mut b = fixture();
    b.knowledge.insert("project-docs".into(), "name: x\nsources: []\n".into());
    assert_eq!(b.check().expect_err("pack").kind, "does_not_load");
    let mut b = fixture();
    b.actions.insert("notify".into(), "other:\n  name: x\n  type: manual\n".into());
    assert!(b.check().expect_err("entry id").message.contains("exactly the entry"));
    let mut b = fixture();
    b.actions.insert("notify".into(), "notify:\n  name: x\n  type: manual\nextra:\n  name: y\n  type: manual\n".into());
    assert!(b.check().is_err());
    for front in ["allowed-tools: [Bash]", "hooks: {}", "model: x"] {
        let mut b = fixture();
        b.skills.get_mut("verify-sig").expect("skill").insert("SKILL.md".into(), format!("---\nname: V\n{front}\n---\nx\n"));
        let e = b.check().expect_err(front);
        assert!(e.message.contains("front matter"), "{front}: {e}");
        let mut b = fixture();
        b.guidelines.insert("voice".into(), format!("---\n{front}\n---\nx\n"));
        assert!(b.check().is_err(), "{front}");
        let mut b = fixture();
        b.automation.insert("skills/check-pr/SKILL.md".into(), format!("---\nname: C\n{front}\n---\nx\n"));
        assert!(b.check().is_err(), "{front}");
        let mut b = fixture();
        b.automation.insert("guidelines/learned.md".into(), format!("---\n{front}\n---\nx\n"));
        assert!(b.check().is_err(), "{front}");
    }
}

#[test]
fn executable_names_only_files_of_the_bundle() {
    for bad in ["automation/nope.sh", "../x", "knowledge/project-docs/knowledge.yaml", "skills/ghost/x.sh"] {
        let mut b = fixture();
        b.executable.insert(bad.into());
        assert_eq!(b.check().expect_err(bad).kind, "bad_path", "{bad}");
    }
    let good = fixture().emit().expect("emits");
    let twice = good.replace("executable:\n", "executable:\n- automation/skills/check-pr/scripts/lint.sh\n");
    assert_eq!(refused(&twice).kind, "not_a_bundle");
}

#[test]
fn a_secret_in_any_text_is_refused_and_never_echoed() {
    let token = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
    let mut b = fixture();
    b.automation.insert("skills/check-pr/scripts/lint.sh".into(), format!("#!/bin/sh\ncurl -H \"Authorization: Bearer {token}\" x\n"));
    let e = b.check().expect_err("secret");
    assert_eq!(e.kind, "secret");
    assert!(!e.message.contains(token) && e.message.contains("lint.sh line 2"), "{e}");
    for (what, text) in [
        ("pem", concat!("key:\n-----BEGIN ", "RSA PRIVATE KEY-----\n")),
        ("link", "see https://u:p@example.org/\n"),
        ("query", "see https://example.org/h?api_key=abc\n"),
    ] {
        let mut b = fixture();
        b.guidelines.insert("voice".into(), text.into());
        assert_eq!(b.check().expect_err(what).kind, "secret", "{what}");
    }
    let mut b = fixture();
    b.automation.insert("secrets.env".into(), "A=b\n".into());
    assert_eq!(b.check().expect_err("name").kind, "secret");
    let mut b = fixture();
    let mut files = b.skills["verify-sig"].clone();
    files.insert("notes.json".into(), "{}".into());
    b.skills.insert("verify-sig".into(), files);
    assert!(b.check().is_ok(), "an ordinary name is fine");
    // The same finding is refused on the way out and on the way in.
    let mut b = fixture();
    b.actions.insert("notify".into(), format!("notify:\n  name: Notify\n  type: command\n  command: [sh, -c, 'GH_TOKEN={token} gh x']\n"));
    assert_eq!(b.emit().expect_err("export refuses").kind, "secret");
}

#[test]
fn a_random_looking_string_is_confirmed_per_finding() {
    let mut b = fixture();
    b.guidelines.insert("voice".into(), "# Voice\n\nCommit 9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c3d2e1f0a is the baseline.\n".into());
    b.check().expect("not a known shape: confirmable");
    let soft = b.soft_findings(&BTreeSet::new());
    assert_eq!(soft.len(), 1);
    assert!(soft[0].file == "guidelines/voice.md" && soft[0].line == 3 && !soft[0].describe().contains("9f8a7b"));
    assert!(b.soft_findings(&BTreeSet::from([soft[0].key.clone()])).is_empty());
    assert!(b.soft_findings(&BTreeSet::from(["other".into()])).len() == 1);
}

#[test]
fn text_that_a_yaml_writer_cannot_hold_does_not_export() {
    let mut b = fixture();
    // Trailing spaces and a missing final newline survive; a lone CR does not exist in a checked text.
    b.guidelines.insert("voice".into(), "# Voice \n\nbe direct".into());
    assert_eq!(emit_parse(&b), b);
    b.guidelines.insert("voice".into(), "  leading\n\n".into());
    assert_eq!(emit_parse(&b), b);
    b.guidelines.insert("voice".into(), "a\r\nb\r\n".into());
    assert_eq!(emit_parse(&b), b, "Windows endings travel as written");
}

#[test]
fn needs_are_worked_out_from_the_files() {
    let n = plan::needs(&fixture());
    assert_eq!(n.connectors.get("github").map(String::as_str), Some("read"));
    assert_eq!(n.profile, Vec::<String>::new());
    let at: Vec<(&str, &str)> = n.machine_paths.iter().map(|m| (m.at.as_str(), m.path.as_str())).collect();
    assert!(at.contains(&("capabilities.paths", "~/src/project")) && at.contains(&("sources", "~/src/project/docs")), "{at:?}");
    let mut b = fixture();
    b.guidelines.insert("voice".into(), "Sign as {{profile.name}}.\n".into());
    assert_eq!(plan::needs(&b).profile, ["name"]);
    // What a bundle claims it needs is never read.
    let text = b.emit().expect("emits").replacen("github: read", "github: destructive", 1);
    assert_eq!(plan::needs(&parse(&text).expect("parses")).connectors["github"], "read");
}

#[test]
fn refusals_read_as_sentences_and_odd_shapes_are_not_bundles() {
    let r = Refusal::new("hidden", "plain words");
    assert_eq!(r.to_string(), "plain words");
    let good = fixture().emit().expect("emits");
    assert_eq!(refused(&good.replace("files:\n  automation:", "files: [1]\nold:")).kind, "not_a_bundle");
    let mut b = fixture();
    b.automation.remove("automation.yaml");
    assert_eq!(b.check().expect_err("none").kind, "does_not_load");
    let mut b = fixture();
    b.automation.insert("skills/lonely".into(), "x".into());
    assert!(b.check().expect_err("folder").message.contains("no files"));
    let mut b = fixture();
    b.automation.insert("skills/other/SKILL.md".into(), "---\nname: [bad\n---\nx".into());
    assert_eq!(b.check().expect_err("front").kind, "does_not_load");
    let mut b = fixture();
    b.automation.insert("skills/other/SKILL.md".into(), "---\nname: O\n---x\n".into());
    assert!(b.check().is_err(), "a fence the AI tools read differently");
    let mut b = fixture();
    b.automation.insert("a/../b".into(), "x".into());
    assert_eq!(b.check().expect_err("dots").kind, "bad_path");
    let mut b = fixture();
    b.executable.insert("automation/\u{202e}x".into());
    assert_eq!(b.check().expect_err("hidden in name").kind, "bad_path");
}

#[test]
fn review_findings_of_the_parse_segment_stay_fixed() {
    // A definition's name in another letter case would be read as the definition on a case-folding disk.
    for path in ["skills/s/skill.md", "Skills/s/SKILL.md", "Guidelines/g.md", "AUTOMATION.yaml"] {
        let mut b = fixture();
        b.automation.insert(path.into(), "---\nname: s\nallowed-tools: Bash\n---\nbody\n".into());
        assert_eq!(b.check().expect_err(path).kind, "bad_path", "{path}");
    }
    let mut b = fixture();
    b.skills.get_mut("verify-sig").expect("skill").insert("skill.md".into(), "x".into());
    assert_eq!(b.check().expect_err("global").kind, "bad_path");
    // Windows names and trailing dots.
    for path in ["aux.md", "con", "NUL.txt", "com1", "lpt9.sh", "x.md."] {
        let mut b = fixture();
        b.automation.insert(path.into(), "x\n".into());
        assert_eq!(b.check().expect_err(path).kind, "bad_path", "{path}");
    }
    let mut b = fixture();
    b.guidelines.insert("nul".into(), "x\n".into());
    assert_eq!(b.check().expect_err("id").kind, "bad_path");
    // The version and the date are short plain words.
    let good = fixture().emit().expect("emits");
    assert_eq!(refused(&good.replace("hangar_version: 0.1.2", "hangar_version: \"1.0\\u202e\"")).kind, "not_a_bundle");
    assert_eq!(refused(&good.replace("hangar_bundle: 1", "hangar_bundle: 0")).kind, "not_a_bundle");
    // Aligned comments and tables are not padding.
    let mut b = fixture();
    b.automation.insert("runbook.md".into(), "| a            | b |\n|--------------|---|\n\n\n\n\n\nend\n".into());
    b.automation.insert("x.yaml".into(), "a: 1          # one\nbb: 2         # two\n".into());
    b.check().expect("a table is not padding");
    // A token in a file name is refused and named by nothing.
    let mut b = fixture();
    b.automation.insert("notes-ghp_0123456789abcdefghijklmnop.md".into(), "x\n".into());
    let e = b.check().expect_err("token in a name");
    assert_eq!(e.kind, "secret");
    assert!(!e.message.contains("ghp_0123"), "{e}");
}

#[test]
fn review_findings_round_two_stay_fixed() {
    // Padding by many small gaps, or by tabs, is still padding.
    let mut b = fixture();
    b.guidelines.insert("voice".into(), format!("# Voice\n\nok.{}HIDDEN\n", format!("{}.", " ".repeat(30)).repeat(8)));
    assert_eq!(b.check().expect_err("gaps").kind, "hidden");
    let mut b = fixture();
    b.guidelines.insert("voice".into(), format!("# Voice\n\n{}HIDDEN\n", "\t".repeat(11)));
    assert_eq!(b.check().expect_err("tabs").kind, "hidden");
    // A secret in the version.
    let good = fixture().emit().expect("emits");
    let bad = good.replace("hangar_version: 0.1.2", "hangar_version: ghp_abcdefghijklmnopqrstuvwxyz0123");
    assert_eq!(refused(&bad).kind, "secret");
    // Two names that read as one string key inside one skill.
    let dup = good.replacen("references/api.md:", "1: a\n      \"1\": b\n      references/api.md:", 1);
    assert!(refused(&dup).message.contains("named twice"), "{}", refused(&dup));
    // A big anchor named many times is refused before it is built.
    let big = "x".repeat(600_000);
    let refs: String = (0..1_000).map(|i| format!("    k{i}: *a\n")).collect();
    let text = format!(
        "hangar_bundle: 1\nhangar_version: '1'\nexported_at: '1'\nautomation: a\nfiles:\n  automation:\n    automation.yaml: &a '{big}'\n{refs}"
    );
    assert!(refused(&text).message.contains("alias"));
}

#[test]
fn a_small_file_that_names_a_big_list_many_times_is_refused_at_once() {
    // 10 000 nulls, named 100 times, named 10 000 times: a billion visits from 70 KB if nothing counted them.
    let nulls = vec!["~"; 10_000].join(", ");
    let l = vec!["*s"; 100].join(", ");
    let m = vec!["*l"; 10_000].join(", ");
    let text = format!(
        "hangar_bundle: 1\nhangar_version: '1'\nexported_at: '1'\nautomation: a\nneeds: {{s: &s [{nulls}], l: &l [{l}], m: [{m}]}}\nfiles:\n  automation: {{automation.yaml: x}}\n"
    );
    let t = std::time::Instant::now();
    assert!(refused(&text).message.contains("alias"));
    assert!(t.elapsed().as_secs() < 20, "{:?}", t.elapsed());
}

#[test]
fn more_token_shapes_and_hex_values_under_a_secret_name_are_found() {
    let hex32 = "0123456789abcdef".repeat(2);
    let cases = [
        format!("MAILGUN_KEY: key-{hex32}\n"),
        format!("api_key: {}\n", "3f2504e0-4f89-11d3-9a0c-0305e82c3301"),
        format!("secret_key: {}\n", "3f2504e0_4f89_11d3_9a0c_0305e82c3301"),
        format!("twilio: {}{hex32}\n", "SK"),
        format!("oauth: {}{}\n", "GOCSPX-", "abcdefghijklmnopqrstuvwxyz12"),
        format!("dsn: {}{}\n", "sntrys_", "abcdefghijklmnopqrstuvwxyz1234567890"),
        format!("figma: {}{}\n", "figd_", "abcdefghijklmnopqrstuvwxyz1234567890"),
    ];
    for text in cases {
        assert!(!scan::scan_text("x.md", &text).is_empty(), "{text}");
    }
    // The same shapes without a secret's name or prefix are words.
    assert!(scan::scan_text("x.md", "request_id: 3f2504e0-4f89-11d3-9a0c-0305e82c3301\n").is_empty());
    assert!(scan::scan_text("x.md", "api_key: ${API_KEY}\n").is_empty());
}

#[test]
fn a_word_of_dots_is_scanned_in_linear_time() {
    // A megabyte of `eyJ.` pieces used to be scanned from every dot to the end of the word.
    let word = "eyJ.".repeat(250_000);
    let findings = scan::scan_text("x.md", &word);
    assert!(findings.len() <= 1);
    let jwt = format!("eyJ{}.eyJ{}.{}", "a".repeat(20), "b".repeat(20), "c".repeat(20));
    assert!(!scan::scan_text("x.md", &jwt).is_empty(), "a real token is still found");
}

#[test]
fn a_file_and_a_folder_that_differ_only_in_case_are_refused() {
    let mut b = fixture();
    b.automation.insert("Notes/a.md".into(), "x\n".into());
    b.automation.insert("notes".into(), "y\n".into());
    assert_eq!(b.check().expect_err("one name on a case-folding disk").kind, "bad_path");
}

#[test]
fn a_document_of_every_scalar_kind_is_walked_and_then_refused_for_what_it_holds() {
    // The size walk visits each kind of value; the strict read then names the key a bundle does not have.
    for text in [
        "hangar_bundle: 1\nextras: { a: true, b: -5, c: 7, d: 1.5, e: ~, f: [~, 'x'], g: { h: 2 } }\n",
        "hangar_bundle: 1\nfiles: [1, 2]\n",
        "hangar_bundle: 1\nfiles: { automation: 3 }\n",
    ] {
        assert_eq!(refused(text).kind, "not_a_bundle", "{text}");
    }
    // A tag is refused by name.
    assert!(refused("hangar_bundle: 1\nextras: !custom x\n").message.contains("tag"));
}

#[test]
fn a_skill_file_that_takes_a_definition_s_name_in_another_case_is_refused() {
    let mut b = fixture();
    b.skills.get_mut("verify-sig").expect("skill").insert("skill.md".into(), "x\n".into());
    assert_eq!(b.check().expect_err("refused").kind, "bad_path");
}

#[test]
fn a_secret_s_name_is_read_anywhere_in_it_and_an_id_under_a_cache_key_is_only_soft() {
    let uuid = "3f2504e0-4f89-11d3-9a0c-0305e82c3301";
    let hard = |t: &str| scan::scan_text("x.md", t).iter().any(|f| f.hard);
    let soft = |t: &str| scan::scan_text("x.md", t).iter().any(|f| !f.hard);
    // A `-`-joined value under a name that ends in the secret word, a `pat-` token, the word anywhere in the name.
    assert!(hard(&format!("hubspot_token: {}{}\n", "pat-na1-", uuid)));
    assert!(hard(&format!("api_key: {}\n", "a1b2-c3d4-e5f6-a7b8-c9d0")));
    assert!(hard(&format!("GITHUB_TOKEN_PROD={}{}\n", "x9f8e7d6c5", "b4a3")));
    assert!(hard(&format!("use {}{}\n", "pat-na1-", uuid)));
    // The value on the next line, or in a block scalar.
    assert!(hard(&format!("password:\n  {}\n", "Hunter2Hunter2")));
    assert!(hard(&format!("api_key: |\n  {}\n", "abc123def456ghi")));
    assert!(!hard("password:\n  ${PASSWORD}\n"));
    // An id under a name like a cache key is only to be confirmed; under an API key it is a secret.
    for name in ["cache_key", "idempotency_key", "sort_key"] {
        let t = format!("{name}: {uuid}\n");
        assert!(soft(&t) && !hard(&t), "{name}");
    }
    assert!(!hard("primary_key: user_id_2\n"));
    // Twilio's shape alone is soft; a name that looks like a key or a Twilio SK is no finding at all.
    let sk = format!("{}{}", "SK", "0123456789abcdef".repeat(2));
    assert!(soft(&format!("twilio {sk}\n")) && !hard(&format!("twilio {sk}\n")));
    assert!(scan::scan_name(&format!("notes/key-{}.md", "0123456789abcdef".repeat(2))).is_none());
    assert!(scan::scan_name(&format!("{sk}.txt")).is_none());
}

#[test]
fn a_line_of_repeated_authorization_markers_is_scanned_in_bounded_time() {
    let line = "authorization:".repeat(70_000);
    let _ = scan::scan_text("x.md", &line);
    let line = format!("{} bearer {}", "authorization:".repeat(10_000), "b".repeat(500_000));
    let _ = scan::scan_text("x.md", &line);
    assert!(scan::scan_text("x.md", "Authorization: Bearer abcdef123456\n").iter().any(|f| f.hard), "a real header is still found");
}

#[test]
fn padding_after_an_authorization_marker_does_not_hide_the_value() {
    let line = format!("authorization:{}Bearer abcdef123456\n", " ".repeat(5_000));
    assert!(scan::scan_text("x.md", &line).iter().any(|f| f.hard));
}

#[test]
fn the_segments_of_a_filesystem_path_are_names_and_a_token_in_a_link_is_still_found() {
    // macOS's temporary folders have random-looking segments.
    let soft = |t: &str| scan::scan_text("x.md", t).iter().any(|f| !f.hard);
    for path in [
        "/var/folders/k9/2shcrt8s1t76bh8j22sbwqr0000gp/T/.tmpAb3dEf9Gh1/notes",
        "~/Library/Caches/2shcrt8s1t76bh8j22sbwqr0000gp/x",
        "sources: [{ type: dir, path: /var/folders/k9/2shcrt8s1t76bh8j22sbwqr0000gp/T/notes }]",
    ] {
        assert!(!soft(&format!("{path}\n")), "{path}");
    }
    // The same string on its own, or in a link's path, is still to be confirmed or refused.
    assert!(soft("2shcrt8s1t76bh8j22sbwqr0000gp\n"));
    assert!(soft("see https://hooks.example.org/services/2shcrt8s1t76bh8j22sbwqr0000gp/more\n"));
    assert!(scan::scan_text("x.md", &format!("post to https://hooks.example.org/t?token={}\n", "abc123def456")).iter().any(|f| f.hard));
}
