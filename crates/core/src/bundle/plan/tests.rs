use super::*;
use crate::bundle::tests::{AUTOMATION, fixture};

fn home() -> Home {
    Home { root: PathBuf::from("/nonexistent/hangar-home"), ..Home::default() }
}

fn prepared<'a>(b: &'a Bundle, h: &'a Home) -> Prepared<'a> {
    Prepared::new(b, h, "pr-review", &Choices::default()).expect("prepares")
}

fn all(p: &Prepared<'_>) -> BTreeSet<String> {
    p.ticks().into_iter().map(|t| t.id).collect()
}

fn find<'a>(ticks: &'a [Tick], needle: &str) -> &'a Tick {
    ticks
        .iter()
        .find(|t| t.words.contains(needle))
        .unwrap_or_else(|| panic!("no tick for {needle}: {:#?}", ticks.iter().map(|t| &t.words).collect::<Vec<_>>()))
}

#[test]
fn every_reach_and_every_program_hangar_runs_is_its_own_tick() {
    let (b, h) = (fixture(), home());
    let p = prepared(&b, &h);
    let ticks = p.ticks();
    let kinds: Vec<(&str, Tier)> = ticks.iter().map(|t| (t.kind, t.tier)).collect();
    for want in [
        ("host", Tier::Grant),
        ("program", Tier::Grant),
        ("path", Tier::Grant),
        ("connector", Tier::Grant),
        ("policy", Tier::Grant),
        ("autopilot", Tier::Grant),
        ("send_after", Tier::Grant),
        ("pack", Tier::Grant),
        ("runs", Tier::RunsAsYou),
    ] {
        assert!(kinds.contains(&want), "{want:?} in {kinds:?}");
    }
    assert_eq!(ticks.iter().filter(|t| t.kind == "program").count(), 2, "git and gh");
    // Each ladder step is its own tick; auto needs the step below it.
    let notify_auto = find(&ticks, "`notify` and goes without waiting");
    let notify_approve = find(&ticks, "`notify` may be drafted");
    assert_eq!(notify_auto.needs, std::slice::from_ref(&notify_approve.id));
    assert!(notify_auto.note.as_deref().is_some_and(|n| n.contains("earned on the other home's runs")));
    let autopilot = ticks.iter().find(|t| t.kind == "autopilot").expect("autopilot");
    assert!(autopilot.note.as_deref().is_some_and(|n| n.contains("earned")));
    let send = ticks.iter().find(|t| t.kind == "send_after").expect("send_after");
    assert!(send.needs.contains(&find(&ticks, "`github-comment` may be drafted").id), "a send-after needs its action drafted");
    // The runs-as-you tier: a health check (says when it runs), a command action, a script.
    let runs: Vec<&Tick> = ticks.iter().filter(|t| t.tier == Tier::RunsAsYou).collect();
    assert_eq!(runs.len(), 3, "{runs:#?}");
    assert!(runs.iter().any(|t| t.words.contains("as soon as it is imported")));
    assert!(runs.iter().any(|t| t.words.contains("action `github-comment`") && t.detail[0].contains("gh pr comment")));
    assert!(runs.iter().any(|t| t.words.contains("lint.sh")));
    assert!(!ticks.iter().any(|t| t.words.contains("api.md") || t.words.contains("runbook")), "plain data and the runbook are no programs");
    // A pack's reach is shown whole.
    let pack = ticks.iter().find(|t| t.kind == "pack").expect("pack");
    assert!(pack.detail.iter().any(|l| l.contains("docs.example.org")) && pack.detail.iter().any(|l| l.contains("Reindex")), "{pack:?}");
    assert!(pack.detail.iter().any(|l| l.contains("~/src/project/docs")) && pack.detail.iter().any(|l| l.contains("0 6 * * *")));
    // Ids are stable and name their kind.
    assert_eq!(all(&p), all(&prepared(&b, &h)));
    assert!(ticks.iter().all(|t| t.id.starts_with(t.kind)));
}

#[test]
fn with_every_tick_on_the_files_are_exactly_the_bundled_ones() {
    let (b, h) = (fixture(), home());
    let p = prepared(&b, &h);
    let plan = p.build(&all(&p)).expect("builds");
    assert_eq!(plan.id, "pr-review");
    assert_eq!(plan.files["automations/pr-review/automation.yaml"].text, AUTOMATION);
    for (path, text) in &b.automation {
        assert_eq!(plan.files[&format!("automations/pr-review/{path}")].text, *text, "{path}");
    }
    assert_eq!(plan.files["skills/verify-sig/SKILL.md"].text, b.skills["verify-sig"]["SKILL.md"]);
    assert_eq!(plan.files["skills/verify-sig/references/api.md"].text, "Notes.\n");
    assert_eq!(plan.files["guidelines/voice.md"].text, b.guidelines["voice"]);
    assert_eq!(plan.files["knowledge/project-docs/knowledge.yaml"].text, b.knowledge["project-docs"]);
    assert!(plan.files["automations/pr-review/skills/check-pr/scripts/lint.sh"].executable);
    assert!(!plan.files["automations/pr-review/runbook.md"].executable);
    assert_eq!(plan.dirs, ["automations/pr-review", "skills/verify-sig", "knowledge/project-docs"]);
    assert_eq!(plan.new_packs, ["project-docs"]);
    let (before, after) = plan.actions.as_ref().expect("actions added");
    assert!(before.is_none());
    assert!(after.contains("github-comment:") && after.contains("notify:") && after.ends_with('\n'));
    assert!(plan.left_out.is_empty());
    // Written files are the checked, as-bundled texts; the overlay is what the loader sees.
    assert_eq!(plan.overlay().len(), plan.files.len() + 1);
}

fn minus(p: &Prepared<'_>, off: &str) -> BTreeSet<String> {
    let ticks = p.ticks();
    let mut off_ids: BTreeSet<String> = BTreeSet::from([off.to_string()]);
    loop {
        let more: Vec<String> = ticks.iter().filter(|t| t.needs.iter().any(|n| off_ids.contains(n))).map(|t| t.id.clone()).collect();
        let before = off_ids.len();
        off_ids.extend(more);
        if off_ids.len() == before {
            break;
        }
    }
    ticks.into_iter().map(|t| t.id).filter(|i| !off_ids.contains(i)).collect()
}

#[test]
fn a_tick_left_off_takes_exactly_its_reach_out_and_the_file_still_loads() {
    let (b, h) = (fixture(), home());
    let p = prepared(&b, &h);
    let full = p.build(&all(&p)).expect("builds").spec;
    for t in p.ticks() {
        let plan = p.build(&minus(&p, &t.id)).unwrap_or_else(|e| panic!("{}: {e}", t.words));
        let text = &plan.files["automations/pr-review/automation.yaml"].text;
        let written: AutomationSpec = crate::yaml::from_str(text).expect("loads");
        assert!(written.validate().is_empty(), "{}: {:?}", t.words, written.validate());
        if !t.words.starts_with("the file") {
            assert_ne!(written, full, "leaving off \"{}\" changed nothing", t.words);
        }
        // Wording and everything not named by a tick is as bundled.
        assert_eq!(written.name, full.name);
        assert_eq!(written.steps, full.steps);
        assert_eq!(written.trigger, full.trigger);
        assert!(plan.files.contains_key("automations/pr-review/runbook.md"));
    }
}

#[test]
fn each_kind_of_tick_narrows_the_right_entry() {
    let (b, h) = (fixture(), home());
    let p = prepared(&b, &h);
    let ticks = p.ticks();
    let spec = |off: &str| p.build(&minus(&p, &find(&ticks, off).id)).expect("builds").spec;
    assert!(spec("api.example.org").capabilities.network.hosts().is_empty());
    let s = spec("run git");
    assert!(s.capabilities.tools.iter().all(|t| t.name() != "git") && s.capabilities.tools.len() == 1);
    assert!(spec("read ~/src/project").capabilities.paths.is_empty());
    assert!(spec("github at read").capabilities.connectors.is_empty());
    let s = spec("`notify` and goes without");
    assert_eq!(s.permissions.policy_for("notify"), Policy::Approve);
    assert_eq!(s.autopilot.len(), 1, "autopilot stays while its action is drafted");
    let s = spec("let notify send on its own");
    assert!(s.autopilot.is_empty() && s.permissions.policy_for("notify") == Policy::Auto);
    let s = spec("`notify` may be drafted");
    assert_eq!(s.permissions.policy_for("notify"), Policy::Never);
    assert!(s.autopilot.is_empty(), "the autopilot of an action that is not allowed goes with it");
    let s = spec("`github-comment` may be drafted");
    assert_eq!(s.permissions.policy_for("github-comment"), Policy::Never);
    assert!(s.send_after.is_empty());
    let s = spec("link the knowledge pack");
    assert!(s.knowledge.is_empty());
    let s = spec("health check");
    assert!(s.health.is_empty());
    let s = spec("the action `github-comment`");
    assert_eq!(s.permissions.policy_for("github-comment"), Policy::Never, "kept as an explicit never, not left to the default");
    assert!(s.send_after.is_empty());
    // A command action and a script left off are not written.
    let plan = p.build(&minus(&p, &find(&ticks, "the action `github-comment`").id)).expect("builds");
    assert!(plan.actions.as_ref().is_some_and(|(_, a)| !a.contains("github-comment") && a.contains("notify")));
    assert_eq!(plan.left_out, ["actions/github-comment"]);
    let plan = p.build(&minus(&p, &find(&ticks, "lint.sh").id)).expect("builds");
    assert!(!plan.files.contains_key("automations/pr-review/skills/check-pr/scripts/lint.sh"));
    assert_eq!(plan.left_out, ["automation/skills/check-pr/scripts/lint.sh"]);
    // A pack left off is not written, and not linked.
    let plan = p.build(&minus(&p, &find(&ticks, "link the knowledge pack").id)).expect("builds");
    assert!(plan.new_packs.is_empty() && !plan.files.keys().any(|f| f.starts_with("knowledge/")));
    assert_eq!(plan.left_out, ["knowledge/project-docs"]);
}

#[test]
fn a_file_with_no_permissions_entry_arrives_with_default_never_unless_ticked() {
    let mut b = fixture();
    b.automation.insert("automation.yaml".into(), "name: Plain\ncapabilities: { network: [a.example.org] }\n".into());
    b.actions.clear();
    b.knowledge.clear();
    b.skills.clear();
    b.guidelines.clear();
    let h = home();
    let p = Prepared::new(&b, &h, "plain", &Choices::default()).expect("prepares");
    let ticks = p.ticks();
    let default = find(&ticks, "an action not listed here");
    assert!(default.words.contains("may be drafted"));
    let off: BTreeSet<String> = ticks.iter().map(|t| t.id.clone()).filter(|i| *i != default.id).collect();
    let plan = p.build(&off).expect("builds");
    let text = &plan.files["automations/plain/automation.yaml"].text;
    assert!(text.contains("permissions:") && text.contains("default: never"), "{text}");
    assert_eq!(plan.spec.permissions.default, Policy::Never);
    // Nothing else of the file moved.
    assert!(text.starts_with("name: Plain\ncapabilities: { network: [a.example.org] }\n"));
    let full = p.build(&all(&p)).expect("builds");
    assert_eq!(full.files["automations/plain/automation.yaml"].text, "name: Plain\ncapabilities: { network: [a.example.org] }\n");
}

#[test]
fn an_event_source_and_a_command_executor_are_required() {
    let mut b = fixture();
    b.automation.insert(
        "automation.yaml".into(),
        "name: Watch\ntrigger:\n  type: event\n  source: { type: command, command: [./poll.sh], interval_secs: 60 }\nexecutor: { type: command, command: [./run.sh] }\nlifecycle: single\n".into(),
    );
    b.actions.clear();
    b.knowledge.clear();
    b.skills.clear();
    b.guidelines.clear();
    let h = home();
    let p = Prepared::new(&b, &h, "watch", &Choices::default()).expect("prepares");
    let ticks = p.ticks();
    let required: Vec<&Tick> = ticks.iter().filter(|t| t.required.is_some()).collect();
    assert_eq!(required.len(), 2, "{required:#?}");
    assert!(required.iter().all(|t| t.tier == Tier::RunsAsYou));
    for r in &required {
        let off: BTreeSet<String> = ticks.iter().map(|t| t.id.clone()).filter(|i| *i != r.id).collect();
        let e = p.build(&off).expect_err("refused");
        assert_eq!(e.kind, "needs_tick");
        assert!(e.message.contains("without it Hangar cannot import it"), "{e}");
    }
    assert!(p.build(&all(&p)).is_ok());
}

#[test]
fn ticks_that_are_forged_or_missing_their_prerequisites_are_refused() {
    let (b, h) = (fixture(), home());
    let p = prepared(&b, &h);
    let mut t = all(&p);
    t.insert("host:0123456789".into());
    assert_eq!(p.build(&t).expect_err("forged").kind, "bad_tick");
    let ticks = p.ticks();
    let off: BTreeSet<String> = all(&p).into_iter().filter(|i| *i != find(&ticks, "`notify` may be drafted").id).collect();
    let e = p.build(&off).expect_err("auto without approve");
    assert_eq!(e.kind, "needs_tick");
    let off: BTreeSet<String> = all(&p).into_iter().filter(|i| *i != find(&ticks, "`github-comment` may be drafted").id).collect();
    assert_eq!(p.build(&off).expect_err("send_after without approve").kind, "needs_tick");
    // No tick at all: everything is left out, and the result is a loadable, reach-less automation.
    let plan = p.build(&BTreeSet::new()).expect("builds");
    let s = plan.spec;
    assert!(
        s.capabilities == Default::default()
            && s.autopilot.is_empty()
            && s.send_after.is_empty()
            && s.health.is_empty()
            && s.knowledge.is_empty()
    );
    assert_eq!(s.permissions.default, Policy::Never);
    assert!(s.permissions.actions.values().all(|p| *p == Policy::Never));
    assert!(plan.new_packs.is_empty());
    // Nothing ticked: no action is added to the home either.
    assert!(plan.actions.is_none());
    assert!(plan.left_out.iter().any(|l| l == "actions/notify") && plan.left_out.iter().any(|l| l == "actions/github-comment"));
}

const AGENT_ACTION: &str = "pester:\n  name: Pester\n  type: agent\n  connector: github\n  send: mcp__github__comment\n";

fn with_agent_action(steps: &str, permissions: &str) -> Bundle {
    let mut b = fixture();
    only_automation(
        &mut b,
        &format!(
            "name: Pester\ntrigger: {{ type: manual }}\ncapabilities:\n  connectors: {{ github: read }}\npermissions:\n  default: never\n{permissions}steps:\n  - {{ title: Go, instructions: '{steps}' }}\n"
        ),
    );
    b.actions.insert("pester".into(), AGENT_ACTION.into());
    b
}

#[test]
fn an_action_is_added_to_the_home_only_when_it_is_ticked_and_the_automation_may_use_it() {
    let h = home();
    // Named only in a step: no policy, so nothing may draft it, and nothing is written into the home.
    let b = with_agent_action("Then use `pester`.", "");
    let p = prepared(&b, &h);
    let plan = p.build(&all(&p)).expect("builds");
    assert!(plan.actions.is_none() && plan.left_out.contains(&"actions/pester".to_string()), "{plan:?}");
    // A policy that is ticked, but adding the action is not: left out, and the automation's entry for it goes too.
    let b = with_agent_action("x", "  pester: approve\n");
    let p = prepared(&b, &h);
    let ticks = p.ticks();
    let add = ticks.iter().find(|t| t.kind == "action").expect("an add tick for every new action");
    assert!(!add.on_by_default && add.tier == Tier::Grant && add.words.contains("automations whose default is approve"), "{add:?}");
    let on: BTreeSet<String> = all(&p).into_iter().filter(|i| *i != add.id).collect();
    let plan = p.build(&on).expect("builds");
    assert!(plan.actions.is_none() && plan.left_out.contains(&"actions/pester".to_string()));
    assert_eq!(plan.spec.permissions.actions.get("pester"), Some(&Policy::Never), "an action left out is never, not the default");
    // Ticked, and the policy tick declined: the entry narrows to never, which is not a reason to write it.
    let policy = find(&ticks, "`pester` may be drafted").id.clone();
    let on: BTreeSet<String> = all(&p).into_iter().filter(|i| *i != policy).collect();
    let plan = p.build(&on).expect("builds");
    assert!(plan.actions.is_none() && plan.left_out.contains(&"actions/pester".to_string()), "{plan:?}");
    // Both ticked: written.
    let plan = p.build(&all(&p)).expect("builds");
    assert!(plan.actions.expect("written").1.contains("pester:"));
}

#[test]
fn a_policy_tick_for_an_action_the_home_has_shows_the_home_s_action() {
    let b = fixture();
    let mut h = home();
    h.actions = Some("notify:\n  name: Home notify\n  type: command\n  command: [say, hi]\nother:\n  name: Other\n  type: manual\n".into());
    let p = prepared(&b, &h);
    let ticks = p.ticks();
    let notify = find(&ticks, "`notify` may be drafted");
    assert!(notify.detail.iter().any(|l| l.contains("Home notify") && l.contains("this home's own")), "{notify:?}");
    assert!(notify.detail.iter().any(|l| l.contains("say")), "{notify:?}");
    // The default only reaches what the automation does not list.
    let mut b = fixture();
    b.automation.insert("automation.yaml".into(), AUTOMATION.replace("default: never", "default: approve"));
    let p = prepared(&b, &h);
    let ticks = p.ticks();
    let default = find(&ticks, "an action not listed here");
    assert_eq!(default.detail, ["covers: other"]);
    let mut h = home();
    h.actions = None;
    let p = prepared(&b, &h);
    assert!(find(&p.ticks(), "an action not listed here").detail[0].contains("left to the default"), "both bundled actions are listed");
}

#[test]
fn a_file_named_inside_any_command_word_is_a_program() {
    let mut b = fixture();
    b.automation.insert("run.txt".into(), "echo hi\n".into());
    b.automation.insert("automation.yaml".into(), AUTOMATION.replace("command: [gh, auth, status]", "command: [bash, -c, 'sh run.txt']"));
    let h = home();
    let p = prepared(&b, &h);
    assert!(
        p.ticks().iter().any(|t| t.tier == Tier::RunsAsYou && t.words.contains("`automation/run.txt`")),
        "run.txt is shown as a program"
    );
}

#[test]
fn names_the_home_has_are_never_overwritten() {
    let b = fixture();
    let mut h = home();
    h.taken_ids.insert("pr-review".into());
    let e = Prepared::new(&b, &h, "pr-review", &Choices::default()).expect_err("taken");
    assert_eq!(e.kind, "name_taken");
    assert_eq!(Prepared::new(&b, &h, "Bad Id", &Choices::default()).expect_err("slug").kind, "bad_path");
    assert!(Prepared::new(&b, &h, "pr-review-2", &Choices::default()).is_ok());
}

fn clashing_home() -> Home {
    let mut h = home();
    h.skills.insert(
        "verify-sig".into(),
        BTreeMap::from([("SKILL.md".into(), "---\nname: Verify\ndescription: Mine.\n---\nMy steps.\n".into())]),
    );
    h.guidelines.insert("voice".into(), "# Voice\n\nBe warm.\n".into());
    h.knowledge.insert("project-docs".into(), Some("name: Docs\nsources: [{ type: dir, path: /other }]\n".into()));
    h.actions =
        Some("notify:\n  name: Notify\n  type: command\n  command: [say, hi]\ngithub-comment:\n  name: Other\n  type: manual\n".into());
    h
}

#[test]
fn a_global_skill_or_guideline_that_differs_is_kept_as_the_automations_own_by_default() {
    let (b, h) = (fixture(), clashing_home());
    let p = prepared(&b, &h);
    let a = p.analysis();
    let kinds: Vec<(&str, &str)> = a.clashes.iter().map(|c| (c.kind, c.id.as_str())).collect();
    assert_eq!(
        kinds,
        [
            ("skill", "verify-sig"),
            ("guideline", "voice"),
            ("knowledge", "project-docs"),
            ("action", "github-comment"),
            ("action", "notify")
        ]
    );
    let skill = &a.clashes[0];
    assert_eq!((skill.default, &skill.options[..]), (Pick::Local, &[Pick::Local, Pick::Home][..]));
    assert!(
        skill.diff.iter().any(|l| l[0] == "-" && l[1].contains("Mine"))
            && skill.diff.iter().any(|l| l[0] == "+" && l[1].contains("Verify signatures"))
    );
    assert_eq!(a.clashes[2].renamed.as_deref(), Some("project-docs-2"));
    let plan = p.build(&all(&p)).expect("builds");
    // The bundle's copy is the automation's own; the home's global one is untouched (never written).
    assert_eq!(plan.files["automations/pr-review/skills/verify-sig/SKILL.md"].text, b.skills["verify-sig"]["SKILL.md"]);
    assert_eq!(plan.files["automations/pr-review/skills/verify-sig/references/api.md"].text, "Notes.\n");
    assert_eq!(plan.files["automations/pr-review/guidelines/voice.md"].text, "# Voice\n\nBe direct.\n");
    assert!(!plan.files.contains_key("skills/verify-sig/SKILL.md") && !plan.files.contains_key("guidelines/voice.md"));
    // Packs and actions that differ: the home's are used, and nothing is added for them.
    assert!(plan.new_packs.is_empty() && !plan.files.keys().any(|f| f.starts_with("knowledge/")));
    assert!(plan.actions.is_none(), "both actions exist and differ: the home's are used");
    let pack = p.ticks().into_iter().find(|t| t.kind == "pack").expect("pack");
    assert!(pack.words.contains("this home's own") && pack.detail.iter().any(|l| l.contains("/other")), "{pack:?}");
    assert!(pack.detail.iter().all(|l| !l.contains("Reindex")));
}

#[test]
fn the_home_s_copy_can_be_chosen_and_a_pack_or_action_can_be_added_under_a_new_id() {
    let (b, h) = (fixture(), clashing_home());
    let choices = Choices {
        skills: BTreeMap::from([("verify-sig".into(), Pick::Home)]),
        guidelines: BTreeMap::from([("voice".into(), Pick::Home)]),
        knowledge: BTreeMap::from([("project-docs".into(), Pick::Rename)]),
        actions: BTreeMap::from([("github-comment".into(), Pick::Rename)]),
    };
    let p = Prepared::new(&b, &h, "pr-review", &choices).expect("prepares");
    let plan = p.build(&all(&p)).expect("builds");
    assert!(!plan.files.keys().any(|f| f.contains("verify-sig") || f.ends_with("voice.md")), "{:?}", plan.files.keys().collect::<Vec<_>>());
    assert_eq!(plan.new_packs, ["project-docs-2"]);
    assert_eq!(plan.files["knowledge/project-docs-2/knowledge.yaml"].text, b.knowledge["project-docs"]);
    assert_eq!(plan.spec.knowledge, ["project-docs-2"]);
    let text = &plan.files["automations/pr-review/automation.yaml"].text;
    assert!(text.contains("knowledge: [project-docs-2]") || text.contains("project-docs-2"), "{text}");
    // The renamed action carries its permissions, send-after and the backticked mentions in the steps.
    assert!(text.contains("use `github-comment-2`.") && text.contains("github-comment-2: approve"), "{text}");
    assert!(
        plan.spec.permissions.actions.contains_key("github-comment-2") && !plan.spec.permissions.actions.contains_key("github-comment")
    );
    assert!(plan.spec.send_after.contains_key("github-comment-2"));
    let (_, actions) = plan.actions.expect("an action is added");
    assert!(actions.contains("github-comment-2:\n  name: Comment") && actions.contains("name: Other"), "{actions}");
    assert!(plan.spec.validate().is_empty());
    // Nothing the home has is written over: every written path is new.
    for choice in [Pick::Local, Pick::Rename] {
        let bad = Choices { skills: BTreeMap::from([("verify-sig".into(), Pick::Rename)]), ..Choices::default() };
        assert_eq!(Prepared::new(&b, &h, "pr-review", &bad).expect_err("not a choice").kind, "bad_choice");
        let bad = Choices { knowledge: BTreeMap::from([("project-docs".into(), choice)]), ..Choices::default() };
        assert_eq!(Prepared::new(&b, &h, "pr-review", &bad).is_err(), choice == Pick::Local);
    }
    let ghost = Choices { actions: BTreeMap::from([("nope".into(), Pick::Home)]), ..Choices::default() };
    assert_eq!(Prepared::new(&b, &h, "pr-review", &ghost).expect_err("unknown").kind, "bad_choice");
}

#[test]
fn identical_definitions_are_linked_and_not_written() {
    let b = fixture();
    let mut h = home();
    h.skills.insert("verify-sig".into(), b.skills["verify-sig"].clone());
    h.guidelines.insert("voice".into(), b.guidelines["voice"].replace('\n', "\r\n"));
    h.knowledge.insert("project-docs".into(), Some(b.knowledge["project-docs"].clone()));
    h.actions = Some(format!("{}{}", b.actions["notify"], b.actions["github-comment"]));
    let p = prepared(&b, &h);
    let a = p.analysis();
    assert!(a.clashes.is_empty(), "{:?}", a.clashes);
    assert!(a.items.iter().filter(|i| i.kind != "skill" || i.id == "verify-sig").all(|i| i.fate == Fate::Same), "{:?}", a.items);
    let plan = p.build(&all(&p)).expect("builds");
    assert!(plan.new_packs.is_empty() && plan.actions.is_none());
    assert!(!plan.files.contains_key("skills/verify-sig/SKILL.md") && !plan.files.contains_key("guidelines/voice.md"));
    // A pack the home already has is still a reach for this automation: its tick is there, without "waits for Reindex".
    assert!(p.ticks().iter().any(|t| t.kind == "pack"));
    // A home whose actions.yaml does not load is told so.
    h.actions = Some("notify: [".into());
    assert_eq!(Prepared::new(&b, &h, "pr-review", &Choices::default()).expect_err("broken").kind, "home");
}

#[test]
fn actions_are_appended_without_touching_what_the_home_wrote() {
    let b = fixture();
    let mut h = home();
    h.actions = Some("# my actions\r\nping:\r\n  name: Ping\r\n  type: manual\r\n".into());
    let p = prepared(&b, &h);
    let plan = p.build(&all(&p)).expect("builds");
    let (before, after) = plan.actions.expect("added");
    assert_eq!(before.as_deref(), h.actions.as_deref());
    assert!(after.starts_with("# my actions\r\nping:\r\n  name: Ping\r\n  type: manual\r\n"), "{after:?}");
    assert!(after.contains("notify:\r\n") && !after.replace("\r\n", "").contains('\n'), "one kind of ending: {after:?}");
}

#[test]
fn the_overlay_load_shows_the_problems_a_real_write_would_land_with() {
    let b = fixture();
    let t = tempfile::tempdir().expect("tempdir");
    let mut h = home();
    h.root = t.path().to_path_buf();
    let p = prepared(&b, &h);
    let plan = p.build(&all(&p)).expect("builds");
    let overlay = crate::Registry::load_overlay(t.path(), &plan.overlay());
    // Really write the same files into a second home and compare.
    let real = tempfile::tempdir().expect("tempdir");
    for (rel, w) in &plan.files {
        let path = real.path().join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, &w.text).expect("write");
    }
    std::fs::write(real.path().join("actions.yaml"), &plan.actions.as_ref().expect("actions").1).expect("write");
    let written = crate::Registry::load(real.path());
    let messages = |r: &crate::Registry| r.problems.iter().map(|p| (p.file.clone(), p.message.clone())).collect::<Vec<_>>();
    assert_eq!(messages(&overlay), messages(&written));
    assert!(overlay.automations.contains_key("pr-review"));
    // The imported automation links a connector this home lacks: a problem the preview shows.
    assert!(messages(&overlay).iter().any(|(_, m)| m.contains("connector:github")), "{:?}", messages(&overlay));
    assert_eq!(overlay.skills.len(), 1);
    assert_eq!(overlay.knowledge.len(), 1);
    assert_eq!(overlay.actions.len(), 2);
    // Nothing was written to the home the overlay was loaded against.
    assert_eq!(std::fs::read_dir(t.path()).expect("list").count(), 0);
}

#[test]
fn programs_secrets_everywhere_and_pack_reaches_are_all_shown() {
    let mut b = fixture();
    b.automation.insert(
        "automation.yaml".into(),
        "name: Rich\ntrigger:\n  type: event\n  source: { type: command, command: [/opt/poll, --all, 'two words'], interval_secs: 60 }\nexecutor: { type: command, command: [~/bin/run] }\nknowledge: [wide, odd]\ncapabilities:\n  network: any\n  secrets: [~/.ssh]\n  tools:\n    - name: gh\n      run_by: hangar\n      env: [GH_TOKEN]\n      reviewed: true\n      commands: [{ id: v, args: [pr, view, '{n}', --repo, /tmp/r], params: { n: int } }]\npermissions: { default: auto }\nlifecycle: single\n".into(),
    );
    b.actions.clear();
    b.skills.clear();
    b.guidelines.clear();
    b.knowledge.clear();
    b.knowledge.insert(
        "wide".into(),
        "name: Wide\naccess: both\nrefresh: '0 6 * * *'\nsources:\n  - { type: github, repo: a/b }\n  - { type: gdoc, connector: drive, file: abc }\nderive: { max_usd_per_month: 2, each: [{ name: gist, prompt: Summarise. }] }\n".into(),
    );
    b.knowledge.insert("odd".into(), "name: Odd\nsources: [{ type: url, url: 'http://localhost/x' }]\n".into());
    b.automation.insert("run.py".into(), "print()\n".into());
    b.executable.clear();
    let h = home();
    let p = Prepared::new(&b, &h, "rich", &Choices::default()).expect("prepares");
    let ticks = p.ticks();
    let words: Vec<&str> = ticks.iter().map(|t| t.words.as_str()).collect();
    for want in [
        "let it reach any host",
        "the secret ~/.ssh",
        "an event source",
        "its executor",
        "a program Hangar runs for it",
        "`wide`",
        "`odd`",
        "run.py",
    ] {
        assert!(words.iter().any(|w| w.contains(want)), "{want} in {words:#?}");
    }
    let tool = ticks.iter().find(|t| t.words.contains("a program Hangar runs for it")).expect("tool");
    assert!(
        tool.detail.iter().any(|l| l.contains("GH_TOKEN"))
            && tool.detail.iter().any(|l| l.contains("reviewed"))
            && tool.detail.iter().any(|l| l.contains("pr view"))
    );
    let src = ticks.iter().find(|t| t.words.contains("an event source")).expect("source");
    assert_eq!(src.detail[0], "/opt/poll --all \"two words\"");
    let wide = ticks.iter().find(|t| t.words.contains("`wide`")).expect("wide");
    assert!(wide.detail.iter().any(|l| l.contains("a/b")) && wide.detail.iter().any(|l| l.contains("$2 a month")), "{wide:?}");
    // The default for every action at `auto` is a two-step ladder too.
    assert!(words.iter().any(|w| w.contains("an action not listed here and goes without waiting")));
    // Every path-like word the files name is listed for the reader.
    let needs = needs(&b);
    let at: Vec<&str> = needs.machine_paths.iter().map(|m| m.path.as_str()).collect();
    for want in ["/opt/poll", "~/bin/run", "~/.ssh", "/tmp/r"] {
        assert!(at.contains(&want), "{want} in {at:?}");
    }
    assert!(needs.connectors.contains_key("drive"));
    // Leaving the "any host", the secret and the default ladder off narrows each, and the file still loads.
    let keep: BTreeSet<String> = ticks
        .iter()
        .filter(|t| !(t.words.contains("any host") || t.words.contains("secret") || t.words.contains("not listed here")))
        .map(|t| t.id.clone())
        .collect();
    let plan = p.build(&keep).expect("builds");
    assert!(plan.spec.capabilities.network.hosts().is_empty() && plan.spec.capabilities.secrets.is_empty());
    assert_eq!(plan.spec.permissions.default, Policy::Never);
    // A bundle whose id has many taken siblings still finds a free `-N`.
    assert_eq!(free_id("x", &BTreeSet::from(["x-2".into(), "x-3".into()])), "x-4");
}

fn only_automation(b: &mut Bundle, text: &str) {
    b.automation.insert("automation.yaml".into(), text.into());
    b.actions.clear();
    b.knowledge.clear();
    b.skills.clear();
    b.guidelines.clear();
}

#[test]
fn a_plain_grant_beside_a_hangar_run_tool_of_the_same_name_has_its_own_tick() {
    let mut b = fixture();
    only_automation(
        &mut b,
        "name: Twin\ncapabilities:\n  tools:\n    - { name: jq, run_by: hangar, reviewed: true, commands: [{ id: v, args: [., '{f}'], params: { f: int } }] }\n    - jq\n    - { name: git, allow: [log, status] }\n",
    );
    let h = home();
    let p = Prepared::new(&b, &h, "twin", &Choices::default()).expect("prepares");
    let ticks = p.ticks();
    let plain = ticks.iter().find(|t| t.kind == "program" && t.words.contains("jq")).expect("the plain grant has a tick");
    assert!(plain.words.contains("any subcommand"));
    assert!(ticks.iter().any(|t| t.tier == Tier::RunsAsYou && t.words.contains("a program Hangar runs for it")));
    let git = ticks.iter().find(|t| t.words.contains("git")).expect("git");
    assert!(git.words.contains("only: log, status"), "{}", git.words);
    // The Hangar tool's tick on its own does not carry the plain grant in: leaving the plain one off removes it, and the file loads.
    let without: BTreeSet<String> = ticks.iter().map(|t| t.id.clone()).filter(|i| *i != plain.id).collect();
    let plan = p.build(&without).expect("builds");
    assert_eq!(plan.spec.capabilities.tools.len(), 2);
    assert!(plan.spec.capabilities.tools.iter().all(|t| t.hangar().is_some() || t.name() != "jq"));
    // And the Hangar tool left off leaves the plain grant, which was ticked, so it still builds.
    let hangar = ticks.iter().find(|t| t.tier == Tier::RunsAsYou).expect("runs");
    let without: BTreeSet<String> = ticks.iter().map(|t| t.id.clone()).filter(|i| *i != hangar.id).collect();
    assert!(p.build(&without).is_ok());
}

#[test]
fn a_script_is_a_program_whatever_it_is_called_and_is_shown_whole() {
    let mut b = fixture();
    only_automation(&mut b, "name: S\nrunbook: poll.sh\n");
    b.automation.insert("poll.sh".into(), "#!/bin/sh\necho one\necho two\n".into());
    b.automation.insert("skills/x/SKILL.md".into(), "#!/bin/sh\necho skill\n".into());
    b.executable.clear();
    b.executable.insert("automation/poll.sh".into());
    let h = home();
    let p = Prepared::new(&b, &h, "s", &Choices::default()).expect("prepares");
    let ticks = p.ticks();
    let runbook = ticks.iter().find(|t| t.words.contains("poll.sh")).expect("the runbook that is a script has a tick");
    assert_eq!(runbook.detail, ["#!/bin/sh", "echo one", "echo two"], "the whole file");
    assert!(ticks.iter().any(|t| t.words.contains("skills/x/SKILL.md")), "a skill that starts with a script header too");
    let off: BTreeSet<String> = all(&p).into_iter().filter(|i| *i != runbook.id).collect();
    assert!(!p.build(&off).expect("builds").files.contains_key("automations/s/poll.sh"));
}

#[test]
fn only_what_the_automation_links_is_installed_and_settings_that_act_alone_are_ticks() {
    let mut b = fixture();
    b.guidelines.insert("extra".into(), "# Extra\n\nUnlinked.\n".into());
    b.skills.insert("stray".into(), BTreeMap::from([("SKILL.md".into(), "# Stray\n\nx\n".into())]));
    let h = home();
    let p = prepared(&b, &h);
    let plan = p.build(&all(&p)).expect("builds");
    assert!(!plan.files.contains_key("guidelines/extra.md") && !plan.files.contains_key("skills/stray/SKILL.md"));
    assert!(
        plan.left_out.contains(&"guidelines/extra".to_string()) && plan.left_out.contains(&"skills/stray".to_string()),
        "{:?}",
        plan.left_out
    );
    // An executor, `analyse.auto` and `evals: on_change` are each a tick; left off they are taken out.
    let mut b = fixture();
    only_automation(&mut b, "name: Auto\nexecutor: { type: codex, model: m }\nanalyse: { auto: low }\nevals: on_change\n");
    let p = Prepared::new(&b, &h, "auto", &Choices::default()).expect("prepares");
    let ticks = p.ticks();
    let words: Vec<&str> = ticks.iter().map(|t| t.words.as_str()).collect();
    for want in ["run it on codex", "apply its own low-risk", "evals by themselves"] {
        assert!(words.iter().any(|w| w.contains(want)), "{want}: {words:?}");
    }
    let exec = ticks.iter().find(|t| t.kind == "executor").expect("executor");
    assert!(exec.detail.iter().any(|l| l.contains("cannot limit which programs")));
    let plan = p.build(&BTreeSet::new()).expect("builds");
    assert!(
        plan.spec.executor.is_none() && plan.spec.analyse.auto.is_null() && plan.spec.evals == crate::spec::automation::EvalsMode::Manual
    );
    // Dropping the executor would drop its cost cap: refused.
    only_automation(&mut b, "name: Capped\nexecutor: { type: claude, max_budget_usd: 2 }\n");
    let p = Prepared::new(&b, &h, "capped", &Choices::default()).expect("prepares");
    let e = p.build(&BTreeSet::new()).expect_err("refused");
    assert!(e.message.contains("cost cap"), "{e}");
    assert!(p.build(&all(&p)).is_ok());
}

#[test]
fn what_is_accepted_is_shown_in_full_and_a_hidden_character_is_refused() {
    let (b, h) = (fixture(), home());
    let p = prepared(&b, &h);
    let ticks = p.ticks();
    let auto = ticks.iter().find(|t| t.kind == "autopilot").expect("autopilot");
    assert!(auto.detail[0].contains("undo_secs") && auto.detail[0].contains("notify"), "{:?}", auto.detail);
    let send = ticks.iter().find(|t| t.kind == "send_after").expect("send_after");
    assert!(send.detail[0].contains("delay"), "{:?}", send.detail);
    let pack = ticks.iter().find(|t| t.kind == "pack").expect("pack");
    assert!(pack.detail.iter().any(|l| l.contains("trust")), "{:?}", pack.detail);
    // Ids are the full digest, so two grants cannot be made to share one.
    assert!(ticks.iter().all(|t| t.id.len() > 32));
    // A YAML escape spells a character the raw text does not show.
    let mut b = fixture();
    only_automation(&mut b, "name: X\ncapabilities:\n  paths: { \"/tmp/a\\u202Eb\": read }\n");
    assert_eq!(Prepared::new(&b, &h, "x", &Choices::default()).expect_err("hidden").kind, "hidden");
}

#[test]
fn a_renamed_one_line_action_is_written_again_from_what_it_parses_to() {
    let mut b = fixture();
    b.actions.insert("notify".into(), "notify: { name: Notify me, type: manual }\n".into());
    let mut h = home();
    h.actions = Some("notify:\n  name: Other\n  type: manual\n".into());
    let choices = Choices { actions: BTreeMap::from([("notify".into(), Pick::Rename)]), ..Choices::default() };
    let p = Prepared::new(&b, &h, "pr-review", &choices).expect("prepares");
    let plan = p.build(&all(&p)).expect("builds");
    let (_, after) = plan.actions.expect("added");
    let back: ActionsFile = crate::yaml::from_str(&after).expect("loads");
    assert_eq!(back["notify-2"].name, "Notify me");
    assert_eq!(back["notify"].name, "Other");
}

fn prepare_err(b: &Bundle, h: &Home, c: &Choices) -> Refusal {
    Prepared::new(b, h, "pr-review", c).expect_err("refused")
}

#[test]
fn a_pick_that_does_not_fit_the_kind_is_refused_and_a_link_that_points_nowhere_is_never_answered() {
    let b = fixture();
    let h = home();
    for (kind, c) in [
        ("skill", Choices { skills: BTreeMap::from([("verify-sig".into(), Pick::Rename)]), ..Choices::default() }),
        ("guideline", Choices { guidelines: BTreeMap::from([("voice".into(), Pick::Rename)]), ..Choices::default() }),
        ("knowledge pack", Choices { knowledge: BTreeMap::from([("project-docs".into(), Pick::Local)]), ..Choices::default() }),
        ("action", Choices { actions: BTreeMap::from([("notify".into(), Pick::Local)]), ..Choices::default() }),
    ] {
        let e = prepare_err(&b, &h, &c);
        assert_eq!(e.kind, "bad_choice", "{kind}");
    }
    // Another automation's link to a pack or an action this home lacks: refused; to a skill or guideline: kept local, with a note.
    for dangling in ["knowledge:project-docs", "action:notify"] {
        let mut h = home();
        h.dangling.insert(dangling.into());
        assert_eq!(prepare_err(&b, &h, &Choices::default()).kind, "dangling", "{dangling}");
    }
    let mut h = home();
    h.dangling.extend(["skill:verify-sig".to_string(), "guideline:voice".to_string()]);
    let p = prepared(&b, &h);
    let notes = p.analysis().notes.join("\n");
    assert!(notes.contains("links a skill `verify-sig`") && notes.contains("links a guideline `voice`"), "{notes}");
}

#[test]
fn a_clash_with_the_automation_s_own_copy_says_which_is_used() {
    let mut b = fixture();
    b.automation.insert("skills/verify-sig/SKILL.md".into(), "---\nname: Own\ndescription: Own.\n---\nOwn.\n".into());
    b.automation.insert("guidelines/voice.md".into(), "# Own voice\n".into());
    let h = clashing_home();
    let p = Prepared::new(&b, &h, "pr-review", &Choices::default()).expect("prepares");
    let notes = p.analysis().notes.join("\n");
    assert!(
        notes.contains("`verify-sig` is also the automation's own") && notes.contains("`voice` is also the automation's own"),
        "{notes}"
    );
}

#[test]
fn a_pack_that_pulls_a_long_script_and_an_action_with_limits_are_shown_whole() {
    let mut b = fixture();
    b.knowledge.insert("project-docs".into(), "name: Docs\nsources: [{ type: git, path: ~/src/docs, pull: true }]\naccess: both\n".into());
    let script: String = std::iter::once(format!("#{}\n", "!/bin/sh")).chain((0..250).map(|i| format!("echo {i}\n"))).collect();
    b.automation.insert("skills/check-pr/scripts/lint.sh".into(), script);
    b.actions.insert(
        "github-comment".into(),
        "github-comment:\n  name: Comment\n  type: command\n  command: [gh, pr, comment, '{target}', --body-file, '-']\n  stdin: body\n  contract: { max_chars: 500 }\n"
            .into(),
    );
    let h = home();
    let p = prepared(&b, &h);
    let ticks = p.ticks();
    let pack = ticks.iter().find(|t| t.kind == "pack").expect("pack");
    assert!(pack.detail.iter().any(|l| l.contains("git pull --ff-only")), "{pack:?}");
    let lint = ticks.iter().find(|t| t.words.contains("lint.sh")).expect("the script");
    assert!(lint.detail.last().is_some_and(|l| l.contains("more lines")), "{lint:?}");
    let comment = find(&ticks, "`github-comment` may be drafted");
    assert!(comment.detail.iter().any(|l| l.starts_with("its limits:")), "{comment:?}");
    // Leaving the command action's program tick off leaves the action out of the home.
    let off = ticks.iter().find(|t| t.tier == Tier::RunsAsYou && t.words.contains("action `github-comment`")).expect("tick").id.clone();
    let on: BTreeSet<String> = all(&p).into_iter().filter(|i| *i != off).collect();
    let plan = p.build(&on).expect("builds");
    assert!(plan.left_out.contains(&"actions/github-comment".to_string()), "{:?}", plan.left_out);
}

#[test]
fn only_an_action_the_bundle_may_use_is_offered_for_adding_and_every_policy_step_shows_the_action() {
    let h = home();
    // Named only in a step, with nothing above `never`: no tick to add it.
    let b = with_agent_action("Then use `pester`.", "");
    let p = prepared(&b, &h);
    assert!(!p.ticks().iter().any(|t| t.kind == "action"), "no add tick for an action nothing may use");
    // With a policy it is offered, and the home's action is shown on every step that names it (auto, autopilot, send-after).
    let b = fixture();
    let mut h = home();
    h.actions = Some("notify:\n  name: Home notify\n  type: manual\ngithub-comment:\n  name: Home comment\n  type: manual\n".into());
    let p = prepared(&b, &h);
    let ticks = p.ticks();
    assert!(find(&ticks, "`notify` and goes without waiting").detail.iter().any(|l| l.contains("Home notify")));
    for kind in ["autopilot", "send_after"] {
        let t = ticks.iter().find(|t| t.kind == kind).expect(kind);
        assert!(t.detail.iter().any(|l| l.contains("this home's own")), "{kind}: {t:?}");
    }
}

#[test]
fn a_global_skill_s_script_named_in_a_command_is_a_program() {
    let mut b = fixture();
    b.skills.get_mut("verify-sig").expect("skill").insert("scripts/check.txt".into(), "echo hi\n".into());
    b.automation.insert("automation.yaml".into(), AUTOMATION.replace("command: [gh, auth, status]", "command: [sh, scripts/check.txt]"));
    let h = home();
    let p = prepared(&b, &h);
    assert!(
        p.ticks().iter().any(|t| t.tier == Tier::RunsAsYou && t.words.contains("skills/verify-sig/scripts/check.txt")),
        "shown as a program"
    );
}
