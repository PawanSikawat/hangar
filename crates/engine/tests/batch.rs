//! Deciding similar drafts as one batch (#45): which drafts group, that a batch
//! is many single decisions through the one per-draft gate, what it sends, how
//! it fails in part, what it does to the autopilot's record, undo, and the
//! friction log. Drafts are written to the store directly; the actions are a
//! command that appends to a file (it sends at once) and an agent reply (it waits
//! out an undo window).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use hangar_core::analyse::SignalKind;
use hangar_core::batch::Alone;
use hangar_core::enums::CaseStatus;
use hangar_core::enums::{Closure, DraftStatus, Policy, RunStatus, TriggerKind};
use hangar_core::friction::{How, Kind};
use hangar_core::model::{AuditEntry, Case, DeliveryTarget, Draft, Run, new_id};
use hangar_core::tune::SuggestionStatus;
use hangar_engine::batch::{Shown, Verb};
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::{Engine, EngineError};
use hangar_store::{AuditFilter, Store};
use serde_json::json;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn actions(file: &Path) -> String {
    ACTIONS.replace("FILE", &file.display().to_string())
}

const ACTIONS: &str = "\
reply:
  name: Reply
  type: agent
  connector: gmail
  find: [mcp__g__search]
  send: mcp__g__reply
  undo_secs: 30
  instructions: Reply.
log:
  name: Log
  type: command
  command: [sh, -c, 'test \"$0\" != fail && cat >> FILE && echo logged', '{target}']
  stdin: body
  contract: { max_chars: 120 }
solo:
  name: Solo
  type: command
  command: [sh, -c, 'test \"$0\" != fail && cat >> FILE && echo logged', '{target}']
  stdin: body
  review_alone: true
locked:
  name: Locked
  type: command
  command: [sh, -c, 'test \"$0\" != fail && cat >> FILE && echo logged', '{target}']
  stdin: body
  never_auto: true
hand:
  name: By hand
  type: manual
outbox:
  name: Outbox
  type: agent
  connector: gmail
  find: [mcp__g__search]
  draft: mcp__g__draft
  instructions: Draft.
purge_nr:
  name: Purge, never remote
  type: agent
  connector: gmail
  find: [mcp__g__search]
  send: mcp__g__delete
  never_remote: true
  instructions: Delete.
purge:
  name: Purge
  type: agent
  connector: gmail
  find: [mcp__g__search]
  send: mcp__g__delete
  instructions: Delete.
";
const CONNECTORS: &str = "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search]\n    draft: [mcp__g__draft]\n    write: [mcp__g__reply]\n    destructive: [mcp__g__delete]\n";
const AUTOMATION: &str = "name: Digest\npermissions: { default: approve }\n";

struct H {
    home: tempfile::TempDir,
    e: Engine,
    /// The file the `log` command appends to.
    file: PathBuf,
}

fn harness() -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\nfriction_log: true\n");
    let file = r.join("out.log");
    write(r, "actions.yaml", &actions(&file));
    write(r, "connectors.yaml", CONNECTORS);
    write(r, "automations/digest/automation.yaml", AUTOMATION);
    write(r, "automations/other/automation.yaml", AUTOMATION);
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, file }
}

/// What to make of one draft.
#[derive(Clone)]
struct P {
    automation: &'static str,
    action: &'static str,
    /// `None`: the file the `log` command appends to.
    target: Option<String>,
    to: Option<&'static str>,
    body: String,
    policy: Policy,
    status: DraftStatus,
    shadow: bool,
    case: Option<&'static str>,
    eval: bool,
    decided_days_ago: Option<i64>,
    message: Option<&'static str>,
    cc: Option<&'static str>,
    sender: Option<&'static str>,
}

impl P {
    fn new(action: &'static str, body: &str) -> P {
        P {
            automation: "digest",
            action,
            target: None,
            to: None,
            body: body.into(),
            policy: Policy::Approve,
            status: DraftStatus::Pending,
            shadow: false,
            case: None,
            eval: false,
            decided_days_ago: None,
            message: None,
            cc: None,
            sender: None,
        }
    }
}

async fn make(h: &H, p: P) -> Draft {
    let decided = Utc::now() - chrono::Duration::days(p.decided_days_ago.unwrap_or(0));
    let at = decided - chrono::Duration::hours(i64::from(p.decided_days_ago.is_some()));
    let run_id = new_id();
    let mut run = Run {
        id: run_id.clone(),
        automation_id: p.automation.into(),
        case_id: p.case.map(str::to_string),
        trigger: TriggerKind::Manual,
        title: "Digest".into(),
        status: RunStatus::Succeeded,
        closure: Closure::Closed,
        summary: None,
        error: None,
        inputs: json!({}),
        event: None,
        findings: vec![],
        cost_usd: None,
        agent: None,
        model: None,
        tokens: None,
        steps: vec![],
        deadline: None,
        context: Default::default(),
        created_at: at,
        started_at: Some(at),
        finished_at: Some(at),
        kind: if p.eval { hangar_core::model::RunKind::Eval } else { hangar_core::model::RunKind::Real },
        eval: p.eval.then(|| "set".to_string()),
        stop: None,
    };
    run.context.print = Some(h.e.autopilot_print("digest").await.expect("print"));
    h.e.store().save_run(run).await.expect("run");
    let target = p.target.clone().or_else(|| (p.action != "reply").then(|| "example/lumen#7".to_string()));
    let mut d = Draft {
        id: new_id(),
        run_id,
        automation_id: p.automation.into(),
        action: p.action.into(),
        target,
        subject: Some("Weekly digest".into()),
        body: p.body,
        rationale: None,
        policy: p.policy,
        status: p.status,
        outcome: None,
        created_at: at,
        decided_at: (p.status != DraftStatus::Pending).then_some(decided),
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow: p.shadow,
        page: None,
    };
    if p.to.is_some() || p.message.is_some() || p.cc.is_some() || p.sender.is_some() {
        d.delivery = Some(DeliveryTarget {
            to: p.to.map(|t| vec![t.to_string()]).unwrap_or_default(),
            cc: p.cc.map(|t| vec![t.to_string()]).unwrap_or_default(),
            message_id: p.message.map(str::to_string),
            resolved: p.sender.map(|s| hangar_core::model::ResolvedMessage {
                subject: "A thread".into(),
                sender: s.into(),
                to: vec![],
                cc: vec![],
                date: None,
                thread_id: None,
                url: None,
            }),
            ..Default::default()
        });
    }
    // As the runner saves one: with the digest of the action it was proposed against.
    let hash = h.e.registry().actions.get(p.action).map(|a| a.fingerprint());
    h.e.store().save_draft_for(d.clone(), hash).await.expect("draft");
    d
}

/// A draft that already went to the same place, so the place is known.
async fn known(h: &H, action: &'static str, to: Option<&'static str>) {
    make(h, P { status: DraftStatus::Sent, to, ..P::new(action, "earlier") }).await;
}

fn shown(h: &H, d: &Draft) -> Shown {
    Shown { id: d.id.clone(), seen: hangar_core::seen::draft(d, &hangar_core::seen::DraftShown::of(&h.e.registry(), d, false)) }
}

async fn groups(h: &H) -> Vec<(String, Vec<String>)> {
    h.e.draft_groups().await.expect("groups").into_iter().map(|g| (g.key, g.drafts.into_iter().map(|(d, _)| d.id).collect())).collect()
}

async fn status(h: &H, d: &Draft) -> Draft {
    h.e.store().get_draft(&d.id).await.expect("draft")
}

async fn audits(h: &H, action: &str) -> Vec<AuditEntry> {
    h.e.store().list_audit(AuditFilter { action_prefix: Some(action.into()), limit: Some(500), ..Default::default() }).await.expect("audit")
}

async fn friction(h: &H) -> Vec<hangar_core::friction::Event> {
    h.e.friction_flush().await;
    h.e.store().friction_since(Utc::now() - chrono::Duration::days(1)).await.expect("friction")
}

// ---- grouping ---------------------------------------------------------------------------

#[tokio::test]
async fn similar_drafts_group_by_automation_and_action_and_a_lone_one_does_not() {
    let h = harness();
    known(&h, "log", None).await;
    known(&h, "reply", Some("dev@example.org")).await;
    let a = make(&h, P::new("log", "one")).await;
    let b = make(&h, P::new("log", "two")).await;
    let c = make(&h, P::new("log", "three")).await;
    let r1 = make(&h, P { to: Some("dev@example.org"), ..P::new("reply", "x") }).await;
    // One alone is just a row, not a group; another automation's drafts are another group.
    let other_a = make(&h, P { automation: "other", ..P::new("log", "o1") }).await;
    let got = groups(&h).await;
    // Newest first, as the Inbox lists drafts.
    assert_eq!(got, [("group:digest:log".to_string(), vec![c.id.clone(), b.id.clone(), a.id.clone()])], "{got:?}; {} alone", r1.id);
    // Another automation sends this action to nobody it has sent to before: never in a group, however many.
    make(&h, P { automation: "other", ..P::new("log", "o2") }).await;
    assert_eq!(groups(&h).await.len(), 1);
    let out = h.e.decide_batch(Verb::Approve, vec![shown(&h, &other_a)], None).await.expect("batch");
    assert_eq!(out.skipped.len(), 1);
    assert!(out.skipped[0].why.contains(Alone::NewRecipient.reason()), "{}", out.skipped[0].why);
    // The hash a group gives is the hash of exactly that text.
    let g = h.e.draft_groups().await.expect("groups");
    assert!(
        g[0].drafts
            .iter()
            .all(|(d, hash)| *hash == hangar_core::seen::draft(d, &hangar_core::seen::DraftShown::of(&h.e.registry(), d, false)))
    );
}

/// T02-F001: the owner switched the action to never after the drafts were proposed.
#[tokio::test]
async fn a_waiting_draft_of_an_action_switched_to_never_cannot_be_approved_or_batched() {
    let h = harness();
    known(&h, "log", None).await;
    let drafts = [make(&h, P::new("log", "one")).await, make(&h, P::new("log", "two")).await, make(&h, P::new("log", "three")).await];
    assert_eq!(groups(&h).await.len(), 1, "a group while the action is approve");
    write(h.home.path(), "automations/digest/automation.yaml", "name: Digest\npermissions: { default: approve, log: never }\n");
    h.e.reload();
    assert!(h.e.registry().problems.is_empty(), "{:#?}", h.e.registry().problems);
    // Part one: the groups no longer offer them, and a batch that names them skips them.
    assert!(groups(&h).await.is_empty());
    let out = h.e.decide_batch(Verb::Approve, drafts.iter().map(|d| shown(&h, d)).collect(), None).await.expect("batch");
    assert!(out.decided.is_empty() && out.skipped.len() == 3, "{out:?}");
    // Part two: the single approve (the Inbox, a chat and the countdown end in the same gate) refuses too.
    let one = h.e.approve_draft(&drafts[0].id, Default::default()).await;
    assert!(matches!(one, Err(EngineError::Conflict(ref m)) if m.contains("never")), "{one:?}");
    for d in &drafts {
        assert_eq!(status(&h, d).await.status, DraftStatus::Pending);
    }
    assert!(!h.file.exists(), "nothing was sent");
    // Rejecting stays possible.
    h.e.reject_draft(&drafts[0].id, None).await.expect("rejected");
}

/// One draft that must stay alone next to a clean group: it is out of the group, and a batch that names it skips it, with the reason.
async fn stays_alone(h: &H, odd: Draft, why: Alone) {
    let clean = groups(h).await;
    assert_eq!(clean.len(), 1, "the clean group stays");
    assert!(!clean[0].1.contains(&odd.id), "{why:?}: left out of the group");
    let out = h.e.decide_batch(Verb::Approve, vec![shown(h, &odd)], None).await.expect("batch");
    assert!(out.decided.is_empty(), "{why:?}: nothing decided: {out:?}");
    assert_eq!(out.skipped.len(), 1);
    assert!(out.skipped[0].why.contains(why.reason()), "{why:?}: {}", out.skipped[0].why);
    assert_eq!(status(h, &odd).await.status, odd.status, "{why:?}: nothing was decided");
}

#[tokio::test]
async fn every_draft_that_must_stay_alone_does() {
    let h = harness();
    for action in ["log", "solo", "locked"] {
        known(&h, action, None).await;
    }
    known(&h, "reply", Some("dev@example.org")).await;
    make(&h, P::new("log", "one")).await;
    make(&h, P::new("log", "two")).await;
    let log = |body: &str| P::new("log", body);

    // From a flagged case.
    let case = Case {
        id: "case-1".into(),
        automation_id: "digest".into(),
        key: "k".into(),
        title: "A thread".into(),
        url: None,
        status: CaseStatus::Active,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        closed: None,
        deadline: None,
        flag: None,
    };
    h.e.store().save_case(case).await.expect("case");
    h.e.store().set_case_flag("case-1", Some("tripped".into())).await.expect("flag");
    stays_alone(&h, make(&h, P { case: Some("case-1"), ..log("flagged") }).await, Alone::Flagged).await;
    // From an eval.
    stays_alone(&h, make(&h, P { eval: true, ..log("eval") }).await, Alone::Flagged).await;
    // Over its contract (max_chars: 120).
    stays_alone(&h, make(&h, log(&"x".repeat(200))).await, Alone::Contract).await;
    // With text the owner could not see.
    stays_alone(&h, make(&h, log("hid\u{200b}den")).await, Alone::Contract).await;
    // A place it has never gone to.
    stays_alone(&h, make(&h, P { target: Some("example/other#1".into()), ..log("new") }).await, Alone::NewRecipient).await;
    // Nobody and nowhere to check.
    let mut none = make(&h, log("nowhere")).await;
    none.target = None;
    h.e.store().update_draft(none.clone(), DraftStatus::Pending).await.expect("saved");
    stays_alone(&h, none, Alone::NoRecipient).await;
    // Shadow mode, and any policy but approve (Hangar held it for the owner).
    stays_alone(&h, make(&h, P { shadow: true, policy: Policy::Auto, ..log("shadow") }).await, Alone::Shadow).await;
    stays_alone(&h, make(&h, P { policy: Policy::Auto, ..log("held for you") }).await, Alone::Policy).await;
    // Not waiting any more.
    stays_alone(&h, make(&h, P { status: DraftStatus::Rejected, ..log("decided") }).await, Alone::NotPending).await;
    // The action is gone.
    stays_alone(&h, make(&h, P::new("ghost", "ghost")).await, Alone::Unknown).await;
    // Each of these is an action: two drafts of it still never group, so no second group appears.
    for (action, why) in [("solo", Alone::ReviewAlone), ("locked", Alone::NeverAuto)] {
        let one = make(&h, P::new(action, "a")).await;
        make(&h, P::new(action, "b")).await;
        stays_alone(&h, one, why).await;
    }
    // By hand, draft-only outbox, destructive send, a reply whose destination is not checked yet.
    for (action, why) in
        [("hand", Alone::Manual), ("outbox", Alone::DraftOnly), ("purge", Alone::Destructive), ("purge_nr", Alone::Destructive)]
    {
        known(&h, action, Some("dev@example.org")).await;
        let one = make(&h, P { to: Some("dev@example.org"), target: Some("t".into()), ..P::new(action, "a") }).await;
        make(&h, P { to: Some("dev@example.org"), target: Some("t".into()), ..P::new(action, "b") }).await;
        stays_alone(&h, one, why).await;
    }
    stays_alone(&h, make(&h, P { to: Some("dev@example.org"), message: Some("m1"), ..P::new("reply", "x") }).await, Alone::Unchecked).await;

    // A held automation: its drafts are alone, all of them.
    h.e.store().trip("digest", "some-run").await.expect("trip");
    assert!(groups(&h).await.is_empty(), "held: the whole group goes");
    let d = h.e.store().list_drafts(Default::default()).await.expect("drafts").into_iter().find(|d| d.body == "one").expect("one");
    let out = h.e.decide_batch(Verb::Approve, vec![shown(&h, &d)], None).await.expect("batch");
    assert!(out.skipped[0].why.contains(Alone::Held.reason()), "{out:?}");
}

#[tokio::test]
async fn an_action_that_is_not_the_one_a_draft_was_proposed_against_keeps_it_alone_even_across_a_restart() {
    let h = harness();
    known(&h, "log", None).await;
    let a = make(&h, P::new("log", "one")).await;
    make(&h, P::new("log", "two")).await;
    assert_eq!(groups(&h).await.len(), 1);
    // Another action's edit changes nothing for these drafts.
    write(
        h.home.path(),
        "actions.yaml",
        &actions(&h.file).replace("name: Purge it", "name: Purge").replace(
            "name: Purge
",
            "name: Purge it
",
        ),
    );
    h.e.reload();
    assert_eq!(groups(&h).await.len(), 1);
    // This action's contract is tightened while Hangar is stopped: a new engine over the same records and the
    // edited file has seen no edit happen, and still finds the draft proposed against another action.
    write(h.home.path(), "actions.yaml", &actions(&h.file).replace("max_chars: 120", "max_chars: 100"));
    let fresh = Engine::builder(h.home.path())
        .store(h.e.store().clone())
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert!(fresh.draft_groups().await.expect("groups").is_empty());
    let out = fresh.decide_batch(Verb::Approve, vec![shown(&h, &a)], None).await.expect("batch");
    assert!(out.skipped[0].why.contains(Alone::ContractEdited.reason()), "{out:?}");
    // A draft proposed after the edit is as good as ever; one with no record of its action (from before) is alone.
    h.e.reload();
    let later = (make(&h, P::new("log", "later")).await, make(&h, P::new("log", "later still")).await);
    assert_eq!(groups(&h).await.len(), 1, "the two proposed against the edited action group");
    let mut bare = later.0.clone();
    bare.id = new_id();
    h.e.store().save_draft(bare.clone()).await.expect("saved without a digest");
    let out = h.e.decide_batch(Verb::Approve, vec![shown(&h, &bare)], None).await.expect("batch");
    assert!(out.skipped[0].why.contains(Alone::ContractEdited.reason()), "no record of the action: {out:?}");
}

#[tokio::test]
async fn who_a_send_reaches_is_one_list_for_the_new_recipient_check_and_for_who_is_known() {
    let h = harness();
    // An earlier reply went to dev@, copying cc@, answering a message from rm@.
    make(
        &h,
        P {
            status: DraftStatus::Sent,
            to: Some("dev@example.org"),
            cc: Some("cc@example.org"),
            sender: Some("RM <rm@example.org>"),
            ..P::new("reply", "earlier")
        },
    )
    .await;
    let same = |to: &'static str, cc: Option<&'static str>| P { to: Some(to), cc, ..P::new("reply", "x") };
    make(&h, same("dev@example.org", Some("cc@example.org"))).await;
    make(&h, same("cc@example.org", None)).await;
    assert_eq!(groups(&h).await.len(), 1, "the people it was sent to are known");
    // The sender of a message it answered was never sent to: not known, however the earlier draft named it.
    let odd = make(&h, same("rm@example.org", None)).await;
    stays_alone(&h, odd, Alone::NewRecipient).await;
    // A copy to someone new is a new recipient.
    let odd = make(&h, same("dev@example.org", Some("new@example.org"))).await;
    stays_alone(&h, odd, Alone::NewRecipient).await;
}

// ---- deciding ------------------------------------------------------------------------------

#[tokio::test]
async fn a_batch_sends_exactly_the_shown_texts_and_skips_one_that_changed_or_was_decided_meanwhile() {
    let h = harness();
    known(&h, "log", None).await;
    let ds = [
        make(&h, P::new("log", "first")).await,
        make(&h, P::new("log", "second")).await,
        make(&h, P::new("log", "third")).await,
        make(&h, P::new("log", "fourth")).await,
    ];
    // What the owner saw.
    let seen: Vec<Shown> = h.e.draft_groups().await.expect("groups")[0]
        .drafts
        .iter()
        .map(|(d, hash)| Shown { id: d.id.clone(), seen: hash.clone() })
        .collect();
    assert_eq!(seen.len(), 4);
    // The second is changed after it was shown, the third is decided somewhere else.
    let mut changed = status(&h, &ds[1]).await;
    changed.body = "second, but now asking for something else".into();
    h.e.store().update_draft(changed, DraftStatus::Pending).await.expect("changed");
    h.e.reject_draft(&ds[2].id, None).await.expect("rejected meanwhile");
    // And one the page never showed is named with a made-up hash.
    let mut ask = seen.clone();
    ask.push(Shown { id: "no-such-draft".into(), seen: "0".repeat(64) });

    let out = h.e.decide_batch(Verb::Approve, ask, None).await.expect("batch");
    let decided: Vec<&str> = out.decided.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(decided, [ds[3].id.as_str(), ds[0].id.as_str()], "{out:?}");
    assert!(out.decided.iter().all(|d| d.status == DraftStatus::Sent), "{out:?}");
    let why = |id: &str| out.skipped.iter().find(|s| s.id == id).map(|s| s.why.clone()).unwrap_or_default();
    assert!(why(&ds[1].id).contains("changed since you looked"), "{}", why(&ds[1].id));
    assert!(why(&ds[2].id).contains(Alone::NotPending.reason()), "{}", why(&ds[2].id));
    assert!(why("no-such-draft").contains("not there"), "{}", why("no-such-draft"));
    // Exactly the shown texts went out, in the order shown, and nothing else did.
    assert_eq!(std::fs::read_to_string(&h.file).expect("log"), "fourthfirst");
    assert_eq!(status(&h, &ds[1]).await.status, DraftStatus::Pending, "the changed one still waits for the owner");
    // Asking again decides nothing twice.
    let again = h.e.decide_batch(Verb::Approve, seen, None).await.expect("batch");
    assert!(again.decided.is_empty() && again.skipped.len() == 4, "{again:?}");
    assert_eq!(std::fs::read_to_string(&h.file).expect("log"), "fourthfirst");
    // The record says each was the owner's own decision, in a batch.
    let approved = audits(&h, "draft.approved").await;
    assert_eq!(approved.iter().filter(|a| a.detail["batch"] == json!(5)).count(), 2, "{approved:?}");
    assert_eq!(audits(&h, "draft.batch").await.len(), 2);
}

#[tokio::test]
async fn a_failure_in_the_middle_is_listed_beside_what_went_out() {
    let h = harness();
    known(&h, "log", None).await;
    let bad_target = "fail";
    known_at(&h, bad_target).await;
    let ok1 = make(&h, P::new("log", "kept")).await;
    let bad = make(&h, P { target: Some(bad_target.into()), ..P::new("log", "never lands") }).await;
    let ok2 = make(&h, P::new("log", "also kept")).await;
    let ghost = Shown { id: "gone".into(), seen: "0".into() };
    // One that is not in the same state any more: decided somewhere else.
    let gone = make(&h, P::new("log", "gone meanwhile")).await;
    h.e.reject_draft(&gone.id, None).await.expect("rejected");
    let out =
        h.e.decide_batch(Verb::Approve, vec![shown(&h, &ok1), shown(&h, &bad), shown(&h, &ok2), ghost, shown(&h, &gone)], None)
            .await
            .expect("batch");
    let by_id = |id: &str| out.decided.iter().find(|d| d.id == id).map(|d| d.status);
    assert_eq!(by_id(&ok1.id), Some(DraftStatus::Sent));
    assert_eq!(by_id(&ok2.id), Some(DraftStatus::Sent));
    assert_eq!(by_id(&bad.id), Some(DraftStatus::Failed), "decided, and it failed: listed with its outcome");
    assert!(out.decided.iter().find(|d| d.id == bad.id).is_some_and(|d| d.outcome.is_some()));
    assert_eq!(out.skipped.len(), 2, "{out:?}");
    assert_eq!(std::fs::read_to_string(&h.file).expect("log"), "keptalso kept");
}

async fn known_at(h: &H, target: &str) {
    make(h, P { status: DraftStatus::Sent, target: Some(target.into()), ..P::new("log", "earlier") }).await;
}

#[tokio::test]
async fn a_batch_names_one_automations_one_action_and_a_sensible_number_of_drafts() {
    let h = harness();
    known(&h, "log", None).await;
    let a = make(&h, P::new("log", "one")).await;
    let r = make(&h, P { to: Some("x@example.org"), ..P::new("reply", "r") }).await;
    let o = make(&h, P { automation: "other", ..P::new("log", "o") }).await;
    for bad in [vec![], vec![shown(&h, &a), shown(&h, &a)], vec![shown(&h, &a), shown(&h, &r)], vec![shown(&h, &a), shown(&h, &o)]] {
        let err = h.e.decide_batch(Verb::Approve, bad, None).await.expect_err("refused");
        assert!(matches!(err, EngineError::Invalid(_)), "{err:?}");
    }
    let many: Vec<Shown> = (0..51).map(|i| Shown { id: format!("d{i}"), seen: "0".into() }).collect();
    assert!(matches!(h.e.decide_batch(Verb::Approve, many, None).await, Err(EngineError::Invalid(_))));
    assert_eq!(status(&h, &a).await.status, DraftStatus::Pending, "a refused request decides nothing");
}

#[tokio::test]
async fn a_batch_rejects_the_drafts_shown_with_one_reason_and_skips_the_changed() {
    let h = harness();
    known(&h, "log", None).await;
    let a = make(&h, P::new("log", "one")).await;
    let b = make(&h, P::new("log", "two")).await;
    let c = make(&h, P::new("log", "three")).await;
    let ask = vec![shown(&h, &a), shown(&h, &b), shown(&h, &c)];
    let mut changed = status(&h, &b).await;
    changed.body.push('!');
    h.e.store().update_draft(changed, DraftStatus::Pending).await.expect("changed");
    let out = h.e.decide_batch(Verb::Reject, ask, Some("not this week".into())).await.expect("batch");
    assert_eq!(out.decided.iter().map(|d| d.status).collect::<Vec<_>>(), [DraftStatus::Rejected, DraftStatus::Rejected]);
    assert_eq!(out.skipped.len(), 1);
    assert_eq!(status(&h, &a).await.outcome.as_deref(), Some("Rejected: not this week"));
    assert_eq!(status(&h, &b).await.status, DraftStatus::Pending);
    assert!(!h.file.exists(), "nothing was sent");
    let ev: Vec<_> = friction(&h).await.into_iter().filter(|e| e.kind == Kind::DraftDecided).collect();
    assert_eq!(ev.len(), 2);
    assert!(ev.iter().all(|e| e.how == Some(How::Reject) && e.flag == Some(true) && e.count == Some(3)), "{ev:?}");
}

// ---- the autopilot's record ----------------------------------------------------------------

#[tokio::test]
async fn each_batched_approval_counts_in_the_autopilot_streak_as_an_unchanged_approval() {
    let h = harness();
    known(&h, "log", None).await;
    // Five clean decisions over the last weeks, from before this feature.
    for days in [20, 17, 14, 11, 8] {
        let d = make(&h, P { status: DraftStatus::Sent, decided_days_ago: Some(days), ..P::new("log", "old") }).await;
        h.e.store()
            .add_signal(hangar_core::analyse::Signal {
                id: new_id(),
                element: "automation:digest".into(),
                facet: "guideline.text".into(),
                kind: SignalKind::DraftAsWritten,
                run_id: Some(d.run_id.clone()),
                draft_id: Some(d.id.clone()),
                before: None,
                after: None,
                detail: "log".into(),
                at: Utc::now() - chrono::Duration::days(days),
                used_by: None,
            })
            .await
            .expect("signal");
    }
    assert!(h.e.suggest_autopilot("digest", "log").await.expect("judged").is_none(), "five is not enough");
    let ds: Vec<Draft> = {
        let mut v = vec![];
        for i in 0..5 {
            v.push(make(&h, P::new("log", &format!("fresh {i}"))).await);
        }
        v
    };
    let ask: Vec<Shown> = ds.iter().map(|d| shown(&h, d)).collect();
    let out = h.e.decide_batch(Verb::Approve, ask, None).await.expect("batch");
    assert_eq!(out.decided.len(), 5, "{out:?}");
    // Five batched approvals make ten in a row: each was the owner's own unchanged approval.
    // The offer is made by the decision that completes the record, the last one of the batch.
    let offers: Vec<_> = h.e.suggestions(Some("digest"), &[SuggestionStatus::Pending]).await.expect("suggestions");
    let offer = offers.iter().find(|s| s.suggestion.facet == "autopilot.log").expect("offered");
    assert_eq!((offer.suggestion.runs, offer.suggestion.evidence.len()), (10, 10));
    let batched: Vec<&String> = ds.iter().map(|d| &d.id).collect();
    assert!(batched.iter().all(|id| offer.suggestion.evidence.contains(id)), "all five are in the record it shows");
}

#[tokio::test]
async fn a_batch_carries_no_edits_so_it_only_ever_records_approvals_as_written() {
    // A draft the owner wants to change is decided alone, where an edit is recorded as one.
    let h = harness();
    known(&h, "log", None).await;
    let a = make(&h, P::new("log", "one")).await;
    make(&h, P::new("log", "two")).await;
    let out = h.e.decide_batch(Verb::Approve, vec![shown(&h, &a)], None).await.expect("batch");
    let signals = h.e.store().signals("automation:digest", Utc::now() - chrono::Duration::days(1)).await.expect("signals");
    assert!(signals.iter().all(|s| s.kind == SignalKind::DraftAsWritten), "{signals:?}");
    assert_eq!(out.decided.len(), 1);
}

// ---- undo and the windows ------------------------------------------------------------------

#[tokio::test]
async fn every_batched_draft_gets_its_full_undo_window_and_each_can_be_undone_alone() {
    let h = harness();
    known(&h, "reply", Some("dev@example.org")).await;
    let mut ds = vec![];
    for i in 0..8 {
        ds.push(make(&h, P { to: Some("dev@example.org"), ..P::new("reply", &format!("reply {i}")) }).await);
    }
    let start = Utc::now();
    let out = h.e.decide_batch(Verb::Approve, ds.iter().map(|d| shown(&h, d)).collect(), None).await.expect("batch");
    assert!(out.decided.iter().all(|d| d.status == DraftStatus::Sending), "{out:?}");
    let waiting = |h: &H, d: &Draft| {
        let (e, id) = (h.e.clone(), d.id.clone());
        async move { e.store().get_draft(&id).await.expect("draft") }
    };
    // Never less than a single approval gives (30 s from the claim): each window starts at its own claim, so
    // a later draft's ends later, never at the moment of the first.
    let mut ends = vec![];
    for d in &ds {
        let end = waiting(&h, d).await.send_at.expect("in a window");
        assert!(end >= start + chrono::Duration::seconds(30), "no draft has less than the full window");
        ends.push(end);
    }
    assert!(ends.windows(2).all(|w| w[1] > w[0]), "each window starts at its own claim: {ends:?}");
    assert_eq!(out.send_at, ends.last().copied(), "the result names the last end");
    let window = ends[2];

    // One is undone on its own: exactly as a single draft's undo.
    let undone = h.e.undo_send(&ds[1].id).await.expect("undone");
    assert_eq!((undone.status, undone.send_at, undone.decided_at), (DraftStatus::Pending, None, None));
    assert_eq!(waiting(&h, &ds[0]).await.status, DraftStatus::Sending, "the others still wait out their windows");
    assert_eq!(waiting(&h, &ds[2]).await.send_at, Some(window));
    assert_eq!(audits(&h, "draft.undone").await.len(), 1);
    // The same undo of a draft approved on its own leaves the same trace.
    let single = make(&h, P { to: Some("dev@example.org"), ..P::new("reply", "alone") }).await;
    h.e.approve_draft(&single.id, Default::default()).await.expect("approved");
    let back = h.e.undo_send(&single.id).await.expect("undone");
    assert_eq!(
        (back.status, back.send_at, back.decided_at, back.outcome),
        (undone.status, undone.send_at, undone.decided_at, undone.outcome)
    );
    assert_eq!(audits(&h, "draft.undone").await.iter().map(|a| a.detail.clone()).collect::<Vec<_>>(), [json!({}), json!({})]);
    // The autopilot was not touched by either: they were the owner's decisions.
    assert!(h.e.store().autopilot_stops().await.expect("stops").is_empty());
    // The undone one is the owner's again, and can be decided in a later batch with the rest of its kind.
    assert!(groups(&h).await.iter().any(|(_, ids)| ids.contains(&ds[1].id) || ids.contains(&single.id)));
}

// ---- the friction log ---------------------------------------------------------------------

#[tokio::test]
async fn drafts_decided_in_a_batch_are_marked_in_the_friction_log_and_others_are_not() {
    let h = harness();
    known(&h, "log", None).await;
    let ds = [make(&h, P::new("log", "a")).await, make(&h, P::new("log", "b")).await, make(&h, P::new("log", "c")).await];
    let lone = make(&h, P::new("log", "alone")).await;
    h.e.approve_draft(&lone.id, Default::default()).await.expect("approved alone");
    h.e.decide_batch(Verb::Approve, ds.iter().map(|d| shown(&h, d)).collect(), None).await.expect("batch");
    let ev: Vec<_> = friction(&h).await.into_iter().filter(|e| e.kind == Kind::DraftDecided).collect();
    assert_eq!(ev.len(), 4);
    let batched: Vec<_> = ev.iter().filter(|e| e.flag == Some(true)).collect();
    assert_eq!(batched.len(), 3);
    assert!(batched.iter().all(|e| e.count == Some(3)
        && e.how == Some(How::Approve)
        && e.element.as_ref().is_some_and(|t| t.as_str() == "inbox")
        && e.duration_ms.is_some()));
    let alone = ev.iter().find(|e| e.entity.as_ref().is_some_and(|t| t.as_str() == lone.id)).expect("alone");
    assert_eq!((alone.flag, alone.count), (None, None), "a draft decided on its own is as it was");
}

// ---- the lists --------------------------------------------------------------------------

#[tokio::test]
async fn groups_are_computed_each_time_and_one_left_is_no_group() {
    let h = harness();
    known(&h, "log", None).await;
    let a = make(&h, P::new("log", "one")).await;
    let b = make(&h, P::new("log", "two")).await;
    assert_eq!(groups(&h).await.len(), 1);
    h.e.reject_draft(&b.id, None).await.expect("rejected");
    assert!(groups(&h).await.is_empty(), "one left is no group");
    assert_eq!(status(&h, &a).await.status, DraftStatus::Pending);
}
