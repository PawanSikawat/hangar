//! A definition's line endings survive Hangar's edits (#24): a file saved with
//! Windows endings, or with a byte-order mark, keeps them on every line after
//! a one-click change, and a file whose endings no one form would keep (mixed,
//! or a stray carriage return) is refused before anything is written.

use std::path::Path;
use std::sync::Arc;

use chrono::Utc;
use hangar_core::analyse::{Proposal, ProposalStatus, Risk};
use hangar_engine::definitions::{GrantKind, TagTarget};
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::{Engine, EngineError};
use hangar_store::Store;

const AUTO: &str = "name: Vote\r\ndescription: Votes\r\nsteps:\r\n  - { title: Read, instructions: Read it. }\r\ncapabilities:\r\n  tools: [git]\r\nlifecycle: single\r\n";
const MIXED: &str = "name: Vote\r\ndescription: Votes\nlifecycle: single\n";
const FILE: &str = "automations/vote/automation.yaml";

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).expect("read")
}

/// Every line break is `\r\n`.
fn all_crlf(t: &str) -> bool {
    t.matches('\n').count() == t.matches("\r\n").count() && t.contains("\r\n")
}

fn engine(home: &Path, auto: &str) -> Engine {
    write(home, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(home, "actions.yaml", "note:\r\n  name: Note\r\n  type: manual\r\n");
    write(home, "profile.yaml", "name: Sam Example\r\nspare: { value: unused, type: handle }\r\n");
    write(home, FILE, auto);
    write(home, "skills/verify/SKILL.md", "\u{feff}---\r\nname: Verify\r\ndescription: Check it.\r\n---\r\nSteps.\r\n");
    Engine::builder(home)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine")
}

#[tokio::test]
async fn one_click_edits_keep_windows_endings_and_a_bom() {
    let t = tempfile::tempdir().expect("tempdir");
    let e = engine(t.path(), AUTO);
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);

    // A grant: the preview and the file agree, and every line keeps `\r\n`.
    let (diff, _) = e.add_grant("vote", GrantKind::Tool, "jq", true).await.expect("preview");
    assert!(diff.contains("+   tools: [git, jq]") && !diff.contains('\r'), "{diff}");
    e.add_grant("vote", GrantKind::Tool, "jq", false).await.expect("granted");
    let after = read(t.path(), FILE);
    assert!(all_crlf(&after) && after.contains("tools: [git, jq]\r\n"), "{after:?}");

    // Tags, on the automation and on a skill with front matter and a BOM.
    e.set_tags(&TagTarget::Automation("vote".into()), vec!["oss".into()]).await.expect("tags");
    assert!(all_crlf(&read(t.path(), FILE)));
    e.set_tags(&TagTarget::Skill { id: "verify".into(), automation: None }, vec!["checks".into()]).await.expect("skill tags");
    let skill = read(t.path(), "skills/verify/SKILL.md");
    assert!(skill.starts_with("\u{feff}---\r\n") && all_crlf(&skill) && skill.contains("tags: [checks]\r\n"), "{skill:?}");
    assert_eq!(e.registry().skills["verify"].tags, ["checks"], "the front matter after a BOM is read");

    // The profile.
    e.set_profile_value("spare", "other", None, None, false).await.expect("changed");
    assert!(all_crlf(&read(t.path(), "profile.yaml")));

    // A learned rule appended to a Windows-saved learned.md.
    let learned = "automations/vote/guidelines/learned.md";
    write(t.path(), learned, "---\r\nname: Learned\r\ndescription: Rules.\r\n---\r\n\r\n- Be brief.\r\n");
    let id = pending(&e, "Say which checks ran.").await;
    e.accept_proposal(&id, None).await.expect("accepted");
    let text = read(t.path(), learned);
    assert!(all_crlf(&text) && text.ends_with("- Say which checks ran.\r\n"), "{text:?}");

    // The owner's triage rules, saved from the page with `\n` endings.
    write(t.path(), "triage.md", "# Mine\r\n\r\nWork items are required.\r\n");
    let view = e.triage_view().await.expect("view");
    let p = e.set_triage_rules("# Mine\n\nWork items are recommended.\n", Some(&view.hash), true).await.expect("preview");
    assert_eq!(p.hash, view.hash, "the page's hash and the save's agree on a Windows-saved file");
    e.set_triage_rules("# Mine\n\nWork items are recommended.\n", Some(&p.hash), false).await.expect("saved");
    assert_eq!(read(t.path(), "triage.md"), "# Mine\r\n\r\nWork items are recommended.\r\n");
}

#[tokio::test]
async fn a_file_no_one_form_would_keep_is_refused_and_left_as_it_was() {
    let t = tempfile::tempdir().expect("tempdir");
    let e = engine(t.path(), MIXED);
    for (what, r) in [
        ("preview", e.add_grant("vote", GrantKind::Tool, "jq", true).await.map(|_| ())),
        ("grant", e.add_grant("vote", GrantKind::Tool, "jq", false).await.map(|_| ())),
        ("tags", e.set_tags(&TagTarget::Automation("vote".into()), vec!["oss".into()]).await.map(|_| ())),
    ] {
        let err = r.expect_err(what);
        assert!(matches!(&err, EngineError::Invalid(m) if m.contains(FILE) && m.contains("mixes Windows and Unix")), "{what}: {err}");
    }
    assert_eq!(read(t.path(), FILE), MIXED, "nothing was written");

    // A stray carriage return, in a learned.md a check would use: refused before any check runs.
    let learned = "automations/vote/guidelines/learned.md";
    write(t.path(), learned, "---\nname: Learned\ndescription: Rules.\n---\n\n- Be\rbrief.\n");
    let id = pending(&e, "Say which checks ran.").await;
    let err = e.check_proposal(&id, "me").await.expect_err("refused");
    assert!(
        matches!(&err, EngineError::Invalid(m) if m.contains("an accept would be refused") && m.contains("carriage return that ends no line")),
        "{err}"
    );

    // A description is never asked for when it could not be written back.
    let err = e.describe(&TagTarget::Automation("vote".into())).await.expect_err("refused");
    assert!(err.to_string().contains("mixes Windows and Unix"), "{err}");
    let rec = e.store().description("automation:vote").await.expect("record").expect("recorded");
    assert!(rec.error.is_some_and(|m| m.contains("mixes")), "the Catalog shows why");
}

async fn pending(e: &Engine, rule: &str) -> String {
    let p = Proposal {
        id: hangar_core::model::new_id(),
        element: "automation:vote".into(),
        facet: "guideline.text".into(),
        file: "automations/vote/guidelines/learned.md".into(),
        rule: rule.into(),
        rationale: "r".into(),
        expected: "e".into(),
        evidence: vec![],
        risk: Risk::Low,
        status: ProposalStatus::Pending,
        reason: None,
        created_at: Utc::now(),
        decided_at: None,
        snooze_until: None,
        accepted_at: None,
        applied_by: None,
    };
    let id = p.id.clone();
    e.store().save_proposal(p).await.expect("saved");
    id
}
