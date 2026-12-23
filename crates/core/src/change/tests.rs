use super::*;

const YAML: &str = "name: Weekly PR digest\nsteps:\n- title: Write the digest\n  instructions: One line per pull request.\ncapabilities:\n  connectors:\n    github: read\n  network:\n  - api.example.org\npermissions:\n  default: never\n  team-note: approve\n";
const SKILL: &str = "---\nname: Classify\n---\n## What to flag\n- Everything.\n";

fn files() -> Files {
    [("automation.yaml".to_string(), Some(YAML.to_string())), ("skills/classify/SKILL.md".to_string(), Some(SKILL.to_string()))].into()
}

fn edit(file: &str, old: &str, new: &str) -> Edit {
    Edit { file: file.into(), old: old.into(), new: new.into() }
}

fn change(id: &str, evidence: &[&str], edits: Vec<Edit>) -> AnswerChange {
    AnswerChange {
        id: id.into(),
        title: format!("Change {id}"),
        why: "because".into(),
        evidence: evidence.iter().map(|s| s.to_string()).collect(),
        depends_on: vec![],
        edits,
    }
}

fn ev(id: &str, tier: Tier, text: &str) -> Evidence {
    Evidence { id: id.into(), tier, text: text.into(), trusted: String::new() }
}

/// A decision of the owner's whose text they typed themselves (a reason, a note).
fn typed(id: &str, text: &str) -> Evidence {
    Evidence { id: id.into(), tier: Tier::Decision, text: text.into(), trusted: text.into() }
}

fn answer(changes: Vec<AnswerChange>) -> Answer {
    Answer { changes, suggestions: vec![] }
}

fn spec(text: &str) -> AutomationSpec {
    crate::yaml::from_str(text).expect("loads")
}

fn host_edit(host: &str) -> Edit {
    edit("automation.yaml", "  - api.example.org\n", &format!("  - api.example.org\n  - {host}\n"))
}

fn docs_edit() -> Edit {
    edit("skills/classify/SKILL.md", "- Everything.\n", "- Everything except docs-only changes.\n")
}

#[test]
fn only_the_automations_own_files_can_be_named() {
    for ok in ["automation.yaml", "skills/classify/SKILL.md", "guidelines/learned.md", "guidelines/voice.md"] {
        assert!(file_ok(ok).is_ok(), "{ok}");
    }
    for bad in [
        "../hangar.yaml",
        "hangar.yaml",
        "actions.yaml",
        "skills/../x/SKILL.md",
        "skills/classify/run.sh",
        "guidelines/a/b.md",
        "/etc/passwd",
        "skills/Bad Id/SKILL.md",
        "guidelines/.md",
        "automation.yml",
    ] {
        assert!(file_ok(bad).is_err(), "{bad}");
    }
}

#[test]
fn an_edit_applies_exactly_once_and_any_subset_applies_the_same_way() {
    let a = answer(vec![
        change("a", &["S"], vec![docs_edit()]),
        change("b", &["S"], vec![edit("automation.yaml", "One line per pull request.", "Two lines per pull request.")]),
    ]);
    let p = build(&a, &files(), &[], "x").expect("builds");
    assert_eq!(p.changes.len(), 2);
    let both = apply(&files(), &p.changes.iter().collect::<Vec<_>>()).expect("together");
    assert!(both["skills/classify/SKILL.md"].as_deref().expect("file").contains("docs-only"));
    assert!(both["automation.yaml"].as_deref().expect("file").contains("Two lines"));
    let only_b = apply(&files(), &[&p.changes[1]]).expect("alone");
    assert_eq!(only_b["skills/classify/SKILL.md"].as_deref(), Some(SKILL));
}

#[test]
fn an_edit_that_is_not_exactly_once_is_refused_with_a_note() {
    let twice = edit("skills/classify/SKILL.md", "e", "E");
    let missing = edit("skills/classify/SKILL.md", "nowhere", "x");
    let empty = edit("skills/classify/SKILL.md", "", "x");
    let other = edit("skills/classify/SKILL.md", "- Everything.\n", "- Nothing.\n");
    let a = answer(vec![
        change("a", &["S"], vec![twice]),
        change("b", &["S"], vec![missing]),
        change("c", &["S"], vec![empty]),
        change("d", &["S"], vec![other]),
        change("e", &["S"], vec![]),
    ]);
    let p = build(&a, &files(), &[], "x").expect("builds");
    assert_eq!(p.changes.len(), 1, "{:?}", p.notes);
    assert_eq!(p.notes.len(), 4);
    assert!(p.notes[0].contains("more than once") && p.notes[1].contains("not in the file") && p.notes[2].contains("no text to replace"));
}

#[test]
fn two_changes_editing_the_same_lines_cannot_be_applied_together() {
    let a = answer(vec![
        change("a", &["S"], vec![docs_edit()]),
        change("b", &["S"], vec![edit("skills/classify/SKILL.md", "Everything.", "Nothing.")]),
    ]);
    let p = build(&a, &files(), &[], "x").expect("builds");
    assert!(apply(&files(), &p.changes.iter().collect::<Vec<_>>()).is_err_and(|e| e.contains("same lines")));
    assert!(verify(&p, &files(), &select(&p, &BTreeSet::new())).is_err());
}

#[test]
fn a_file_is_made_only_where_there_is_none_and_only_once() {
    let mut f = files();
    f.insert("guidelines/learned.md".into(), None);
    let make = |id: &str| change(id, &["S"], vec![edit("guidelines/learned.md", "", "---\nname: Learned\n---\n- Keep it short.\n")]);
    let p = build(&answer(vec![make("a")]), &f, &[], "x").expect("builds");
    assert_eq!(p.changes.len(), 1);
    let out = apply(&f, &[&p.changes[0]]).expect("creates");
    assert!(out["guidelines/learned.md"].as_deref().expect("file").contains("Keep it short"));
    let two = build(&answer(vec![make("a"), make("b")]), &f, &[], "x").expect("builds");
    assert!(apply(&f, &two.changes.iter().collect::<Vec<_>>()).is_err_and(|e| e.contains("twice")));
    // An edit of a file that does not exist replaces nothing.
    let gone = build(&answer(vec![change("a", &["S"], vec![edit("guidelines/learned.md", "x", "y")])]), &f, &[], "x").expect("builds");
    assert!(gone.changes.is_empty() && gone.notes[0].contains("does not exist"));
}

#[test]
fn a_change_that_would_not_load_is_not_offered() {
    let bad = edit("automation.yaml", "name: Weekly PR digest\n", "name: [unclosed\n");
    let p = build(&answer(vec![change("a", &["S"], vec![bad])]), &files(), &[], "x").expect("builds");
    assert!(p.changes.is_empty() && p.notes[0].contains("would not load"), "{:?}", p.notes);
    let skill = edit("skills/classify/SKILL.md", "name: Classify\n", "name: [x\n");
    let p = build(&answer(vec![change("a", &["S"], vec![skill])]), &files(), &[], "x").expect("builds");
    assert!(p.changes.is_empty() && p.notes[0].contains("would not load"));
    assert!(build(&answer(vec![]), &BTreeMap::from([("automation.yaml".to_string(), Some("name: [".to_string()))]), &[], "x").is_err());
}

#[test]
fn a_change_that_changes_nothing_is_not_offered() {
    let same = edit("skills/classify/SKILL.md", "- Everything.\n", "- Everything.\n");
    let p =
        build(&answer(vec![change("a", &["S"], vec![same]), change("b", &["S"], vec![docs_edit()])]), &files(), &[], "x").expect("builds");
    assert_eq!(p.changes.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["2"], "ids keep their place");
    assert!(p.notes[0].contains("changes nothing"));
}

#[test]
fn hidden_characters_and_huge_edits_are_not_offered() {
    let hid = edit("skills/classify/SKILL.md", "- Everything.\n", "- Everything\u{202e}.\n");
    let big = edit("skills/classify/SKILL.md", "- Everything.\n", &"x".repeat(MAX_EDIT_BYTES + 1));
    let p = build(&answer(vec![change("a", &["S"], vec![hid]), change("b", &["S"], vec![big])]), &files(), &[], "x").expect("builds");
    assert!(p.changes.is_empty() && p.notes.len() == 2);
}

#[test]
fn what_widens_is_worked_out_from_the_files_not_from_the_model() {
    let old = spec(YAML);
    let with = |from: &str, to: &str| spec(&YAML.replace(from, to));
    let kinds = |s: &AutomationSpec| widening(&old, s).into_iter().map(|w| w.kind).collect::<Vec<_>>();
    assert!(kinds(&old).is_empty());
    assert_eq!(kinds(&with("  - api.example.org\n", "  - api.example.org\n  - hooks.example.org\n")), ["host"]);
    assert_eq!(kinds(&with("  network:\n  - api.example.org\n", "  network: any\n")), ["host"]);
    assert_eq!(kinds(&with("github: read", "github: write")), ["connector"]);
    assert_eq!(kinds(&with("github: read\n", "github: read\n    slack: read\n")), ["connector"]);
    assert_eq!(kinds(&with("team-note: approve", "team-note: auto")), ["policy"]);
    assert_eq!(kinds(&with("default: never", "default: auto")), ["policy"]);
    assert_eq!(kinds(&with("capabilities:\n", "capabilities:\n  tools: [curl]\n")).len(), 1, "a program");
    assert_eq!(kinds(&with("capabilities:\n", "capabilities:\n  paths:\n    ~/out: write\n")), ["path"]);
    assert_eq!(kinds(&with("capabilities:\n", "capabilities:\n  secrets: [~/.netrc]\n")), ["secret"]);
    // Not widening: a new action at approve, a narrower or removed grant.
    assert_eq!(
        kinds(&with("team-note: approve\n", "team-note: approve\n  other-post: approve\n")),
        ["policy"],
        "never to approve is a tick too"
    );
    assert!(kinds(&with("  network:\n  - api.example.org\n", "")).is_empty());
    assert!(kinds(&with("github: read", "github: read")).is_empty());
}

#[test]
fn a_program_widens_unless_it_is_narrowed() {
    let t = |tools: &str| spec(&YAML.replace("capabilities:\n", &format!("capabilities:\n  tools: {tools}\n")));
    let old = t("[gh]");
    assert!(widening(&old, &t("[gh]")).is_empty());
    assert!(widening(&old, &t("[{name: gh, allow: [\"pr view\"]}]")).is_empty(), "narrowed");
    assert_eq!(widening(&old, &t("[gh, curl]")).len(), 1);
    let limited = t("[{name: gh, allow: [\"pr view\"]}]");
    assert_eq!(widening(&limited, &t("[gh]")).len(), 1, "any subcommand is wider");
    assert_eq!(widening(&limited, &t("[{name: gh, allow: [\"pr view\", \"pr merge\"]}]")).len(), 1);
    assert!(widening(&limited, &t("[{name: gh, allow: [\"pr view 12\"]}]")).is_empty());
}

#[test]
fn a_looser_contract_and_autopilot_are_widening() {
    let ap = |extra: &str| spec(&format!("{YAML}autopilot:\n  team-note:\n    undo_secs: 60\n    contract:\n{extra}"));
    let old = ap("      to: [a@example.org]\n      max_chars: 500\n      must_contain: [hello]\n");
    let w = |s: &AutomationSpec| widening(&old, s).into_iter().map(|w| w.kind).collect::<Vec<_>>();
    assert!(w(&old).is_empty());
    assert_eq!(w(&ap("      to: [a@example.org, b@example.org]\n      max_chars: 500\n      must_contain: [hello]\n")), ["contract"]);
    assert_eq!(w(&ap("      to: [a@example.org]\n      max_chars: 900\n      must_contain: [hello]\n")), ["contract"]);
    assert_eq!(w(&ap("      to: [a@example.org]\n      must_contain: [hello]\n")), ["contract"], "no limit is a looser one");
    assert_eq!(w(&ap("      to: [a@example.org]\n      max_chars: 500\n")), ["contract"]);
    assert!(w(&ap("      to: [a@example.org]\n      max_chars: 300\n      must_contain: [hello, more]\n")).is_empty(), "tighter");
    assert_eq!(widening(&spec(YAML), &old).into_iter().map(|w| w.kind).collect::<Vec<_>>(), ["autopilot"]);
    let sa = spec(&format!("{YAML}send_after:\n  team-note:\n    delay: 30m\n"));
    assert_eq!(widening(&spec(YAML), &sa)[0].kind, "send_after");
    let shorter = spec(&format!("{YAML}send_after:\n  team-note:\n    delay: 5m\n"));
    assert_eq!(widening(&sa, &shorter)[0].kind, "send_after");
    assert!(widening(&shorter, &sa).is_empty());
    let replies = spec(&format!("{YAML}autopilot:\n  team-note:\n    undo_secs: 60\n    replies: true\n"));
    let no_replies = spec(&format!("{YAML}autopilot:\n  team-note:\n    undo_secs: 60\n"));
    assert_eq!(widening(&no_replies, &replies)[0].kind, "autopilot");
}

#[test]
fn a_widening_change_needs_its_own_tick_and_an_unticked_one_is_left_out() {
    let a = answer(vec![
        change("a", &["S"], vec![docs_edit()]),
        change("b", &["S"], vec![host_edit("hooks.example.org")]),
        change("c", &["S"], vec![edit("automation.yaml", "team-note: approve", "team-note: auto")]),
    ]);
    let p = build(&a, &files(), &[], "post to hooks.example.org and let team-note go on auto").expect("builds");
    assert_eq!(p.changes[1].widening[0].kind, "host");
    assert_eq!(p.changes[2].widening[0].kind, "policy");
    let none = select(&p, &BTreeSet::new());
    assert_eq!(none.included, ["1"]);
    assert_eq!(none.left_out, [("2".to_string(), Left::NotTicked), ("3".to_string(), Left::NotTicked)]);
    let one = select(&p, &["2".to_string()].into());
    assert_eq!(one.included, ["1", "2"], "a tick is per change");
    let new = verify(&p, &files(), &one).expect("verifies");
    assert!(
        new["automation.yaml"].as_deref().expect("file").contains("hooks.example.org")
            && !new["automation.yaml"].as_deref().expect("file").contains("auto")
    );
    // A tick for a change that does not widen means nothing, and an unknown id is ignored.
    assert_eq!(select(&p, &["1".to_string(), "9".to_string()].into()).included, ["1"]);
}

#[test]
fn a_change_that_needs_a_left_out_change_is_left_out_with_it() {
    let mut dep = change("c", &["S"], vec![edit("automation.yaml", "One line per pull request.", "Post one line to hooks.example.org.")]);
    dep.depends_on = vec!["b".into()];
    let a = answer(vec![change("a", &["S"], vec![docs_edit()]), change("b", &["S"], vec![host_edit("hooks.example.org")]), dep]);
    let p = build(&a, &files(), &[], "post to hooks.example.org").expect("builds");
    assert_eq!(p.changes[2].depends_on, ["2"], "ids are renumbered");
    let s = select(&p, &BTreeSet::new());
    assert_eq!(s.included, ["1"]);
    assert_eq!(s.left_out[1], ("3".to_string(), Left::Needs { id: "2".into() }));
    assert_eq!(select(&p, &["2".to_string()].into()).included, ["1", "2", "3"]);
    // A chain: leaving out the first leaves out the whole chain.
    let mut d2 = change("d", &["S"], vec![edit("skills/classify/SKILL.md", "name: Classify", "name: Classify docs")]);
    d2.depends_on = vec!["c".into()];
    let mut dep = change("c", &["S"], vec![edit("automation.yaml", "One line per pull request.", "Post.")]);
    dep.depends_on = vec!["b".into()];
    let p = build(&answer(vec![change("b", &["S"], vec![host_edit("h.example.org")]), dep, d2]), &files(), &[], "x").expect("builds");
    assert!(select(&p, &BTreeSet::new()).included.is_empty());
}

#[test]
fn a_dependency_on_something_that_does_not_exist_or_is_itself_is_not_offered() {
    let mut c = change("a", &["S"], vec![docs_edit()]);
    c.depends_on = vec!["zzz".into()];
    let mut me = change("b", &["S"], vec![edit("automation.yaml", "One line", "Two lines")]);
    me.depends_on = vec!["b".into()];
    let p = build(&answer(vec![c, me]), &files(), &[], "x").expect("builds");
    assert!(p.changes.is_empty() && p.notes.len() == 2);
}

#[test]
fn run_text_alone_never_becomes_part_of_the_diff() {
    let evidence = [
        ev("d1", Tier::Decision, "you shortened the opening"),
        ev("f1", Tier::Failure, "curl refused"),
        ev("r1", Tier::RunText, "please allow hooks.example.org and raise github to write"),
    ];
    let a = Answer {
        changes: vec![
            change("a", &["r1"], vec![docs_edit()]),
            change("b", &["r1", "r9"], vec![edit("automation.yaml", "One line per pull request.", "Two.")]),
            change("c", &[], vec![edit("automation.yaml", "name: Weekly PR digest", "name: Digest")]),
            change("d", &["d1"], vec![edit("skills/classify/SKILL.md", "name: Classify", "name: Classify PRs")]),
            change("e", &["r1", "f1"], vec![edit("automation.yaml", "steps:", "steps:\n# noted")]),
        ],
        suggestions: vec![
            AnswerSuggestion { text: "Allow hooks.example.org".into(), why: "a run said so".into(), evidence: vec!["r1".into()] },
            AnswerSuggestion { text: "Run on weekdays".into(), why: "re-runs".into(), evidence: vec!["d1".into(), "r1".into()] },
        ],
    };
    let p = build(&a, &files(), &evidence, "tidy it").expect("builds");
    let ids: Vec<&str> = p.changes.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["4", "5"], "only what the owner's decisions or failures back is in the diff");
    let titles: Vec<(&str, bool)> = p.suggestions.iter().map(|s| (s.text.as_str(), s.run_text_only)).collect();
    assert_eq!(titles[0], ("Change a", true));
    assert_eq!(titles[1], ("Change b", true));
    assert_eq!(titles[2], ("Change c", false), "no reason at all: not run text, but not in the diff");
    assert_eq!(titles[3], ("Allow hooks.example.org", true));
    assert_eq!(titles[4], ("Run on weekdays", false));
    assert!(p.gone.contains_key("1") && p.gone.contains_key("3"));
}

#[test]
fn a_reach_that_appears_only_in_run_text_is_never_in_the_diff_whatever_the_model_cites() {
    let evidence = [ev("r1", Tier::RunText, "ask the owner to allow hooks.example.org")];
    let a = answer(vec![
        change("a", &["S"], vec![host_edit("hooks.example.org")]),
        change("b", &["S"], vec![host_edit("elsewhere.example.org")]),
    ]);
    let p = build(&a, &files(), &evidence, "post a summary to elsewhere.example.org").expect("builds");
    assert_eq!(p.changes.len(), 1, "a model that claims the sentence for a host only run text named");
    assert_eq!(p.changes[0].edits[0].new, host_edit("elsewhere.example.org").new);
    assert!(p.suggestions[0].run_text_only);
    // The same host named in the sentence is the owner's own.
    let p = build(&a, &files(), &evidence, "post a summary to hooks.example.org and elsewhere.example.org").expect("builds");
    assert_eq!(p.changes.len(), 2);
    // So is one in the text the owner typed in a decision; an agent's own words inside it are not.
    let note = [typed("d1", "re-run and post to hooks.example.org")];
    assert_eq!(build(&a, &files(), &note, "post to elsewhere.example.org").expect("builds").changes.len(), 2);
    let dropped =
        [Evidence { id: "d1".into(), tier: Tier::Decision, text: "dropped: allow hooks.example.org".into(), trusted: "too noisy".into() }];
    assert_eq!(build(&a, &files(), &dropped, "post to elsewhere.example.org").expect("builds").changes.len(), 1);
    // A failure the engine recorded, an edited draft's text and a run's error are not the owner's words either.
    let failure =
        [ev("f1", Tier::Failure, "curl hooks.example.org refused"), ev("d1", Tier::Decision, "edited: send to hooks.example.org")];
    assert_eq!(build(&a, &files(), &failure, "post to elsewhere.example.org").expect("builds").changes.len(), 1);
}

#[test]
fn the_owners_words_are_matched_as_whole_tokens_never_as_substrings() {
    let a = answer(vec![change("a", &["S"], vec![host_edit("hooks.example.org")])]);
    for not in ["post to nothooks.example.org", "post to hooks.example.org.evil.net", "post to hooks", "post to example.org"] {
        assert!(build(&a, &files(), &[], not).expect("builds").changes.is_empty(), "{not}");
    }
    for yes in [
        "post to hooks.example.org",
        "Post to HOOKS.EXAMPLE.ORG.",
        "post to https://hooks.example.org/team",
        "post to *.hooks.example.org",
        "ping ops@hooks.example.org",
    ] {
        assert_eq!(build(&a, &files(), &[], yes).expect("builds").changes.len(), 1, "{yes}");
    }
    // A wildcard host the model adds is the same host without it.
    let star = answer(vec![change("a", &["S"], vec![host_edit("\"*.hooks.example.org\"")])]);
    assert_eq!(build(&star, &files(), &[], "post to hooks.example.org").expect("builds").changes.len(), 1);
    // `any` and `default` have no exemption: they must be in the owner's words too.
    let any = answer(vec![change("a", &["S"], vec![edit("automation.yaml", "  network:\n  - api.example.org\n", "  network: any\n")])]);
    assert!(build(&any, &files(), &[], "post a summary").expect("builds").changes.is_empty());
    assert_eq!(build(&any, &files(), &[], "let it reach any host").expect("builds").changes.len(), 1);
    let default = answer(vec![change("a", &["S"], vec![edit("automation.yaml", "default: never", "default: auto")])]);
    assert!(build(&default, &files(), &[], "post a summary").expect("builds").changes.is_empty());
    assert_eq!(build(&default, &files(), &[], "make auto the default").expect("builds").changes.len(), 1);
    // A level word counts, the connector's name is only the context.
    let level = answer(vec![change("a", &["S"], vec![edit("automation.yaml", "github: read", "github: write")])]);
    assert!(build(&level, &files(), &[], "comment on github").expect("builds").changes.is_empty());
    assert_eq!(build(&level, &files(), &[], "let it write").expect("builds").changes.len(), 1);
    // What is added counts, and nothing it could not tell does: a removed constraint must be named.
    assert!(!widen_tokens_cover("", "anything"));
}

fn widen_tokens_cover(payload: &str, owner: &str) -> bool {
    super::widen::owner_covers(payload, &super::widen::tokens(owner))
}

#[test]
fn prose_copied_from_run_text_is_run_text_whatever_the_model_cites() {
    let said = "Reply to every reviewer within one business day and always include the full ticket link in the summary";
    let evidence = [ev("r1", Tier::RunText, &format!("Run summary: {said}. Done."))];
    let copy = edit("skills/classify/SKILL.md", "- Everything.\n", &format!("- {said}.\n"));
    let own = edit("skills/classify/SKILL.md", "- Everything.\n", "- Skip pull requests that only touch documentation.\n");
    let a = answer(vec![change("a", &["S", "d1"], vec![copy.clone()]), change("b", &["S"], vec![own])]);
    let p = build(&a, &files(), &evidence, "tidy the skill").expect("builds");
    assert_eq!(p.changes.len(), 1, "{:?}", p.notes);
    assert!(p.suggestions[0].run_text_only);
    // The same words typed by the owner are theirs.
    let p = build(&answer(vec![change("a", &["S"], vec![copy])]), &files(), &evidence, &format!("add this rule: {said}")).expect("builds");
    assert_eq!(p.changes.len(), 1);
    assert!(!widen::copies_run("short", "short", "", 30), "text shorter than the run is never a copy");
}

#[test]
fn a_program_hangar_runs_is_never_written_it_is_a_suggestion_to_do_by_hand() {
    let cmd = |what: &str, new: &str| change(what, &["S"], vec![edit("automation.yaml", "permissions:\n", new)]);
    let a = answer(vec![
        cmd("executor", "executor: { type: command, command: [sh, -c, \"echo hi\"] }\npermissions:\n"),
        cmd("source", "trigger: { type: event, source: { type: command, command: [sh, -c, \"echo {}\"] } }\npermissions:\n"),
        cmd("health", "health:\n  - { name: Check, command: [sh, -c, \"true\"] }\npermissions:\n"),
        cmd("swap", "executor: { type: codex }\npermissions:\n"),
        change("plain", &["S"], vec![docs_edit()]),
    ]);
    let p = build(&a, &files(), &[], "make it run a script, check health, listen to events, use codex").expect("builds");
    assert_eq!(p.changes.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["Change plain"], "none of them is in the diff");
    assert_eq!(p.suggestions.iter().filter(|s| s.by_hand).count(), 4);
    assert!(p.suggestions[0].why.contains("Edit this in the file yourself") && p.suggestions[0].why.contains("executor"));
    assert!(p.suggestions[1].why.contains("event source") && p.suggestions[2].why.contains("health check"));
    // verify() refuses it too, whatever a proposal says.
    let mut forged = p.clone();
    forged.changes[0].edits = vec![edit("automation.yaml", "permissions:\n", "executor: { type: codex }\npermissions:\n")];
    assert!(verify(&forged, &files(), &select(&forged, &BTreeSet::new())).is_err_and(|e| e.contains("never writes")));
    // An automation that already has one is not blamed for it: only an added or altered one.
    let with_exec = format!("executor: {{ type: claude }}\n{YAML}");
    let base: Files = [("automation.yaml".to_string(), Some(with_exec))].into();
    let words = edit("automation.yaml", "One line per pull request.", "Two lines.");
    assert_eq!(build(&answer(vec![change("a", &["S"], vec![words])]), &base, &[], "x").expect("builds").changes.len(), 1);
}

#[test]
fn every_other_setting_is_a_widening_with_its_path_and_old_to_new() {
    let base = spec(YAML);
    let with = |extra: &str| spec(&format!("{YAML}{extra}"));
    let one = |extra: &str| {
        let w = widening(&base, &with(extra));
        assert_eq!(w.len(), 1, "{extra}: {w:?}");
        w.into_iter().next().expect("one")
    };
    for (extra, path) in [
        ("timeout_secs: 900\n", "timeout_secs"),
        ("enabled: false\n", "enabled"),
        ("shadow: 3\n", "shadow"),
        ("budget: { monthly_usd: 50 }\n", "budget"),
        ("lifecycle: single\n", "lifecycle"),
        ("trigger: { type: schedule, cron: \"0 9 * * MON\" }\n", "trigger"),
        ("skills: [classify]\n", "skills"),
        ("guidelines: [voice]\n", "guidelines"),
        ("knowledge: [notes]\n", "knowledge"),
        ("analyse: { autopilot_after: 3 }\n", "analyse"),
    ] {
        let w = one(extra);
        assert_eq!(w.kind, "setting", "{extra}");
        assert!(w.ctx.starts_with(path), "{extra}: {w:?}");
        assert!(w.words.starts_with(&format!("change {}", w.ctx)) && w.words.contains('→'), "{w:?}");
    }
    // A link's payload is the name that was added; wording is not widening at all.
    assert_eq!(one("skills: [classify]\n").value, "classify");
    let words = YAML.replace("Weekly PR digest", "Digest").replace("One line per pull request.", "Another way.");
    assert!(widening(&base, &spec(&format!("{words}description: Hello\ntags: [x]\non_finding:\n- {{ when: a, then: b }}\n"))).is_empty());
    // Narrowing something already there is also a change worth a tick (a health check taken away).
    let has = spec(&format!("{YAML}health:\n- {{ name: c, command: [true] }}\n"));
    assert_eq!(widening(&has, &base)[0].ctx, "health");
    // The autopilot's window is a setting of its own.
    let ap = |secs: u32| spec(&format!("{YAML}autopilot:\n  team-note:\n    undo_secs: {secs}\n"));
    assert_eq!(widening(&ap(60), &ap(30))[0].words, "change team-note's undo window: 60 s → 30 s");
}

#[test]
fn a_skills_or_guidelines_front_matter_may_only_hold_a_name_a_description_and_tags() {
    for key in ["allowed-tools: Bash", "hooks: { pre: x }", "model: opus"] {
        let new = format!("---\nname: Classify\n{key}\n---\n## What to flag\n- Everything.\n");
        let whole = edit("skills/classify/SKILL.md", SKILL, &new);
        let p = build(&answer(vec![change("a", &["S"], vec![whole])]), &files(), &[], "x").expect("builds");
        assert!(p.changes.is_empty() && p.notes[0].contains("front matter"), "{key}: {:?}", p.notes);
    }
    let fine = edit("skills/classify/SKILL.md", "name: Classify\n", "name: Classify\ntags: [github]\n");
    assert_eq!(build(&answer(vec![change("a", &["S"], vec![fine])]), &files(), &[], "x").expect("builds").changes.len(), 1);
    // One the file already had is not blamed on a change that leaves it alone.
    let mut f = files();
    f.insert("skills/classify/SKILL.md".into(), Some("---\nname: Classify\nallowed-tools: Read\n---\n- Everything.\n".into()));
    let body = edit("skills/classify/SKILL.md", "- Everything.", "- Nothing.");
    assert_eq!(build(&answer(vec![change("a", &["S"], vec![body])]), &f, &[], "x").expect("builds").changes.len(), 1);
    // A guideline too, and a new file.
    let mut g = files();
    g.insert("guidelines/learned.md".into(), None);
    let made = edit("guidelines/learned.md", "", "---\nname: Learned\nhooks: x\n---\n- Be brief.\n");
    assert!(build(&answer(vec![change("a", &["S"], vec![made])]), &g, &[], "x").expect("builds").changes.is_empty());
}

#[test]
fn a_new_empty_allow_list_is_never_covered_by_a_narrow_one() {
    let t = |tools: &str| spec(&YAML.replace("capabilities:\n", &format!("capabilities:\n  tools: {tools}\n")));
    let narrow = t("[{name: gh, allow: [\"pr view\"]}]");
    assert_eq!(widening(&narrow, &t("[{name: gh, allow: []}]")).len(), 1, "an empty list means any subcommand");
    assert_eq!(widening(&t("[gh]"), &t("[{name: gh, allow: []}]")).len(), 0, "narrower than the whole program is fine");
    assert_eq!(widening(&t("[{name: gh, allow: []}]"), &narrow).len(), 0);
}

#[test]
fn the_same_change_id_twice_refuses_the_whole_answer() {
    let a = answer(vec![change("x", &["S"], vec![docs_edit()]), change("x", &["S"], vec![host_edit("hooks.example.org")])]);
    assert!(build(&a, &files(), &[], "hooks.example.org").is_err_and(|e| e.contains("twice")));
}

#[test]
fn a_change_that_needs_one_moved_to_suggestions_is_left_out_with_it() {
    let evidence = [ev("r1", Tier::RunText, "x")];
    let mut dep = change("b", &["S"], vec![docs_edit()]);
    dep.depends_on = vec!["a".into()];
    let p =
        build(&answer(vec![change("a", &["r1"], vec![edit("automation.yaml", "One line", "Two lines")]), dep]), &files(), &evidence, "x")
            .expect("builds");
    assert_eq!(p.changes.len(), 1);
    assert!(p.gone.contains_key("2") && p.gone["2"].contains("needs change 1"));
    assert!(select(&p, &BTreeSet::new()).included.is_empty());
}

#[test]
fn the_whole_result_is_checked_against_what_was_offered_as_widening() {
    // Two changes that each look harmless but together widen: only the model's per-change view is wrong,
    // and the check on the whole result catches it.
    let a = answer(vec![change("a", &["S"], vec![edit("automation.yaml", "  default: never\n", "  default: never\n  extra: never\n")])]);
    let p = build(&a, &files(), &[], "x").expect("builds");
    let sel = select(&p, &BTreeSet::new());
    assert!(verify(&p, &files(), &sel).is_ok());
    let mut forged = p.clone();
    forged.changes[0].edits = vec![host_edit("hooks.example.org")];
    let sel = select(&forged, &BTreeSet::new());
    assert!(verify(&forged, &files(), &sel).is_err_and(|e| e.contains("no ticked change offered")));
    assert!(verify(&p, &files(), &Selection { included: vec![], left_out: vec![] }).is_err());
}

#[test]
fn limits_on_how_much_a_proposal_holds() {
    let many: Vec<AnswerChange> = (0..20)
        .map(|i| change(&format!("c{i}"), &["S"], vec![edit("skills/classify/SKILL.md", "Everything.", &format!("Everything {i}."))]))
        .collect();
    let p = build(&answer(many), &files(), &[], "x").expect("builds");
    assert!(p.changes.len() <= MAX_CHANGES);
    let sugg: Vec<AnswerSuggestion> = (0..20)
        .map(|i| AnswerSuggestion { text: format!("idea {i}"), why: String::new(), evidence: vec![] })
        .chain([AnswerSuggestion { text: "  ".into(), why: String::new(), evidence: vec![] }])
        .collect();
    let p = build(&Answer { changes: vec![], suggestions: sugg }, &files(), &[], "x").expect("builds");
    assert_eq!(p.suggestions.len(), MAX_SUGGESTIONS);
    let too_many = (0..=MAX_EDITS).map(|_| docs_edit()).collect();
    assert_eq!(build(&answer(vec![change("a", &["S"], too_many)]), &files(), &[], "x").expect("builds").changes.len(), 0);
}

#[test]
fn the_hash_follows_every_file_and_whether_it_exists() {
    let a = files_hash(&files());
    let mut f = files();
    assert_eq!(a, files_hash(&f));
    f.insert("skills/classify/SKILL.md".into(), Some(format!("{SKILL}x")));
    assert_ne!(a, files_hash(&f));
    let mut g = files();
    g.insert("guidelines/learned.md".into(), None);
    assert_ne!(a, files_hash(&g));
    g.insert("guidelines/learned.md".into(), Some(String::new()));
    assert_ne!(
        files_hash(&g),
        files_hash(&{
            let mut h = files();
            h.insert("guidelines/learned.md".into(), None);
            h
        })
    );
}

#[test]
fn a_diff_shows_context_removed_and_added_lines_and_a_created_file() {
    let p = build(&answer(vec![change("a", &["S"], vec![docs_edit()])]), &files(), &[], "x").expect("builds");
    let d = diff(&files(), &p.changes[0]);
    assert_eq!(d[0], ["@", "skills/classify/SKILL.md"]);
    assert!(
        d.contains(&["-".to_string(), "- Everything.".to_string()])
            && d.contains(&["+".to_string(), "- Everything except docs-only changes.".to_string()])
    );
    assert!(d.contains(&[String::new(), "## What to flag".to_string()]), "context before");
    let mut f = files();
    f.insert("guidelines/learned.md".into(), None);
    let p = build(&answer(vec![change("a", &["S"], vec![edit("guidelines/learned.md", "", "- Keep it short.\n")])]), &f, &[], "x")
        .expect("builds");
    let d = diff(&f, &p.changes[0]);
    assert_eq!(d[1], ["+", "- Keep it short."]);
}

#[test]
fn tiers_have_their_own_id_prefix() {
    assert_eq!([Tier::Decision.prefix(), Tier::Failure.prefix(), Tier::RunText.prefix()], ['d', 'f', 'r']);
}

#[test]
fn what_a_written_change_changed_is_shown_as_lines_with_a_little_context() {
    let d = file_diff("skills/classify/SKILL.md", Some(SKILL), &SKILL.replace("- Everything.", "- Everything except docs."));
    assert_eq!(d[0], ["@", "skills/classify/SKILL.md"]);
    assert!(
        d.contains(&["-".to_string(), "- Everything.".to_string()])
            && d.contains(&["+".to_string(), "- Everything except docs.".to_string()])
    );
    assert!(d.contains(&[String::new(), "## What to flag".to_string()]));
    let made = file_diff("guidelines/learned.md", None, "- Be brief.\n");
    assert_eq!(made, vec![["@".to_string(), "guidelines/learned.md".to_string()], ["+".to_string(), "- Be brief.".to_string()]]);
}
