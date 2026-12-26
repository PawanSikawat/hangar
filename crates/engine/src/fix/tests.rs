use super::*;

#[test]
fn a_window_diff_shows_only_what_differs() {
    let old = ["a", "b", "c", "d"];
    let new: Vec<String> = ["a", "B", "C", "c2", "d"].iter().map(|s| s.to_string()).collect();
    let (diff, gone, added) = window_diff(10, &old, &new);
    assert_eq!(diff[0], ["@".to_string(), "line 11".into()]);
    assert_eq!(diff.len(), 1 + 2 + 3);
    assert_eq!((gone, added), (vec![11, 12], vec![11, 12, 13]));
}

#[test]
fn the_chain_stops_at_a_fix_that_does_not_help() {
    let (text, fixes, left) = chain(FileKind::Automation, "name: A\ndescription: x: y\n");
    assert_eq!(fixes.len(), 1);
    assert!(text.contains("\"x: y\""));
    assert_eq!(left, None);
    let (_, fixes, left) = chain(FileKind::Automation, "name: [\n");
    assert!(fixes.is_empty() && left.is_some());
}

fn home(files: &[(&str, &str)]) -> (tempfile::TempDir, Registry) {
    let t = tempfile::tempdir().expect("tempdir");
    for (rel, text) in files {
        let p = t.path().join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }
    let reg = Registry::load(t.path());
    (t, reg)
}

const ACTIONS: &str = "a1:\n  name: One\n  type: manual\na2:\n  name: Two\n  type: manual\n";

#[test]
fn entries_are_counted_per_file() {
    let (_t, reg) = home(&[
        ("connectors.yaml", "c1:\n  name: C\n  levels: { read: [x] }\n"),
        ("actions.yaml", ACTIONS),
        ("profile.yaml", "name: Sam\n"),
        ("skills/s/SKILL.md", "---\nname: S\n---\nBody"),
        ("guidelines/g.md", "# G"),
        ("knowledge/k/knowledge.yaml", "name: K\nsources: [{ type: url, url: https://example.org }]\n"),
        ("automations/x/automation.yaml", "name: X\n"),
        ("automations/x/skills/ls/SKILL.md", "Local skill"),
        ("automations/x/guidelines/lg.md", "Local guideline"),
    ]);
    assert!(reg.problems.is_empty(), "{:#?}", reg.problems);
    let of = |f: &str| loaded_from(&reg, f).into_iter().collect::<Vec<_>>();
    assert_eq!(of("connectors.yaml"), ["connector:c1"]);
    assert_eq!(of("actions.yaml"), ["action:a1", "action:a2"]);
    assert_eq!(of("profile.yaml"), ["profile:name"]);
    assert_eq!(of("skills/s/SKILL.md"), ["doc:s"]);
    assert_eq!(of("guidelines/g.md"), ["doc:g"]);
    assert_eq!(of("knowledge/k/knowledge.yaml"), ["knowledge:k"]);
    assert_eq!(of("automations/x/automation.yaml"), ["automation:x"]);
    assert_eq!(of("automations/x/skills/ls/SKILL.md"), ["doc:ls"]);
    assert_eq!(of("automations/x/guidelines/lg.md"), ["doc:lg"]);
}

#[test]
fn a_fix_is_put_back_when_the_problem_stays_or_something_stops_loading() {
    let (_a, before) = home(&[("actions.yaml", ACTIONS)]);
    let (_b, lost) = home(&[("actions.yaml", "a1:\n  name: One\n  type: manual\na2:\n  name: Two\n  type: nope\n")]);
    assert!(
        put_back_reason(FileKind::Actions, "actions.yaml", "k", &before, &lost).is_some_and(|w| w.contains("action:a2 would stop loading"))
    );
    assert_eq!(put_back_reason(FileKind::Actions, "actions.yaml", "k", &before, &before), None);

    // Parse errors in a map file and a pack are problems with the loader's hint.
    let (_c, broken) = home(&[("actions.yaml", "a1: x: y\n"), ("knowledge/k/knowledge.yaml", "name: K: x\n")]);
    let key = deffix::problem_key(broken.problems.iter().find(|p| p.file == "actions.yaml").expect("problem"));
    assert!(put_back_reason(FileKind::Actions, "actions.yaml", &key, &broken, &broken).is_some_and(|w| w.contains("still")));
    assert!(broken.problems.iter().any(|p| p.file == "knowledge/k/knowledge.yaml" && p.message.contains("quoted")));

    let (_d, settings) = home(&[("hangar.yaml", "default_agent: nobody\n")]);
    assert!(put_back_reason(FileKind::Settings, "hangar.yaml", "k", &settings, &settings).is_some_and(|w| w.contains("nobody")));
}

/// R03-F002: a put-back that cannot be written says the file is left as the fix made it, and the registry is
/// reloaded onto what is on disk.
#[tokio::test]
async fn a_fix_that_cannot_be_put_back_says_the_file_is_left_as_edited() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::write(root.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
    let file = "automations/note/automation.yaml";
    std::fs::create_dir_all(root.join("automations/note")).expect("mkdir");
    let path = root.join(file);
    let broken = "name: Note\ndescription: Writes: a note\nsteps:\n  - { title: Read, instructions: Read it. }\n";
    std::fs::write(&path, broken).expect("write");
    let e = Engine::builder(root).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
    let problem = e.registry().problems.iter().find(|p| p.file == file).cloned().expect("a problem");
    let key = deffix::problem_key(&problem);
    // A fix that leaves the problem where it is, kept for Apply.
    let worse = &format!("{broken}# the model's note\n");
    let (id, hash) = ("kept".to_string(), sha(broken));
    e.inner.fixes.lock().expect("lock").push(Kept {
        id: id.clone(),
        key: key.clone(),
        hash: hash.clone(),
        text: worse.into(),
        tool: "Claude Code".into(),
        at: e.inner.clock.mono(),
    });
    let writes = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = writes.clone();
    let save = path.clone();
    crate::definitions::ON_STEP.with(|h| {
        *h.borrow_mut() = Some(Box::new(move |step| {
            if step == crate::definitions::Step::Written {
                counted.set(counted.get() + 1);
                if counted.get() == 2 {
                    std::fs::write(&save, "name: Saved by the owner\n").expect("save");
                }
            }
        }));
    });
    let err = e.apply_fix(file, &key, &hash, Some(&id)).await.expect_err("not kept");
    crate::definitions::ON_STEP.with(|h| *h.borrow_mut() = None);
    assert_eq!(writes.get(), 2, "the fix, then the put-back");
    let EngineError::Invalid(m) = &err else { panic!("{err:?}") };
    assert!(m.contains("left as edited") && m.contains("changed on disk meanwhile") && !m.contains("Nothing was changed"), "{m}");
    assert_eq!(std::fs::read_to_string(&path).expect("read"), "name: Saved by the owner\n", "the owner's save is kept");
    // The plain path still puts the file back and says nothing was changed.
    std::fs::write(&path, broken).expect("restore");
    e.reload();
    let id2 = "kept2".to_string();
    e.inner.fixes.lock().expect("lock").push(Kept {
        id: id2.clone(),
        key: key.clone(),
        hash: hash.clone(),
        text: worse.into(),
        tool: "Claude Code".into(),
        at: e.inner.clock.mono(),
    });
    let err = e.apply_fix(file, &key, &hash, Some(&id2)).await.expect_err("put back");
    assert!(err.to_string().contains("was put back") && err.to_string().contains("Nothing was changed"), "{err}");
    assert_eq!(std::fs::read_to_string(&path).expect("read"), broken);
}
