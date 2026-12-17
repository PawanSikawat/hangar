//! `hangar test` end to end: the built binary writes a demo home, its fake
//! `claude` answers every run offline, and the seeded story is all there.

use std::process::Command;

use hangar_core::enums::{Agent, CaseStatus, DraftStatus, RunStatus};
use hangar_engine::Engine;
use hangar_store::{CaseFilter, DraftFilter, RunFilter};

#[tokio::test]
async fn hangar_test_seeds_the_whole_story_offline() {
    let t = tempfile::tempdir().expect("tempdir");
    let dir = t.path().join("demo");
    let out = Command::new(env!("CARGO_BIN_EXE_hangar")).args(["test", "--no-serve", "--dir"]).arg(&dir).output().expect("runs");
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Seeded 28 runs"), "{}", String::from_utf8_lossy(&out.stdout));

    let engine = Engine::builder(&dir).build().expect("opens the demo home");
    let store = engine.store();
    let runs = store.list_runs(RunFilter::default()).await.expect("runs");
    let status = |needle: &str| runs.iter().find(|r| r.title.contains(needle)).map(|r| r.status);
    assert_eq!(status("SubDAG"), Some(RunStatus::Succeeded));
    assert_eq!(status("uv workspaces"), Some(RunStatus::Failed));
    assert_eq!(status("Follow-up: Re: [VOTE]"), Some(RunStatus::Succeeded));
    assert_eq!(status("Weekly PR digest"), Some(RunStatus::Blocked));
    assert_eq!(status("Example script"), Some(RunStatus::Succeeded));
    // The profile (#17): the list's address is written once and filled into the contract.
    let reg = engine.registry();
    assert_eq!(reg.profile.values.len(), 5);
    assert_eq!(reg.actions["dev-list-reply"].contract.as_ref().map(|c| c.to.clone()), Some(vec!["dev@lumen.example.org".to_string()]));
    assert!(reg.problems.iter().all(|p| p.kind != Some("profile")), "{:?}", reg.problems);
    // The quiet CI watch (#14): a slower schedule is suggested, nothing changed.
    let all = store.suggestions(Some("lumen-ci"), &[]).await.expect("suggestions");
    // A lower GitHub level too (#14 slice 11): its runs only read.
    assert!(all.iter().any(|s| s.facet == "capabilities.connectors.github" && s.from == "write" && s.to == "read"), "{all:?}");
    let s: Vec<_> = all.into_iter().filter(|s| s.facet == "trigger.schedule").collect();
    assert_eq!(s.len(), 1, "{s:?}");
    assert_eq!((s[0].from.as_str(), s[0].to.as_str(), s[0].runs), ("*/30 * * * *", "0 * * * *", 10));
    assert!(std::fs::read_to_string(dir.join("automations/lumen-ci/automation.yaml")).expect("read").contains("*/30 * * * *"));
    // A tighter contract (#14 slice 10): from the team notes you approved and rejected.
    let c = store.suggestions(Some("action:team-note"), &[]).await.expect("contract suggestions");
    assert!(c.iter().any(|s| s.facet == "action.contract.links" && s.to == "[\"github.com\"]" && s.runs == 2), "{c:?}");

    // The discussion runs on Codex (through the real Codex adapter, against the
    // fake), the vote on Claude Code.
    let subdag = runs.iter().find(|r| r.title.contains("SubDAG")).expect("the SubDAG run");
    assert_eq!((subdag.agent, subdag.model.as_deref()), (Some(Agent::Codex), Some("gpt-6.2-sol")));
    assert!(subdag.tokens.is_some_and(|t| t > 0) && subdag.cost_usd.is_none(), "Codex reports tokens, not dollars");
    let uv = runs.iter().find(|r| r.title.contains("uv workspaces")).expect("the uv run");
    assert!(uv.error.as_deref().is_some_and(|e| e.contains("Codex stopped")), "{:?}", uv.error);
    let vote = runs.iter().find(|r| r.title.starts_with("[VOTE] Release Lumen Providers")).expect("the vote run");
    assert_eq!(vote.agent, Some(Agent::Claude));
    assert!(vote.cost_usd.is_some());
    let raw = dir.join("runs").join(&subdag.id).join("transcript.raw.jsonl");
    assert!(std::fs::read_to_string(raw).expect("raw transcript").contains("turn.completed"), "Codex's own events are kept");
    // Each AI tool called its automation's Hangar-run tool, and Hangar logged and audited it.
    let ran = |run: &str| {
        hangar_engine::tools::calls(&dir, run).into_iter().filter(|c| c.phase == "done").map(|c| c.argv.join(" ")).collect::<Vec<_>>()
    };
    assert_eq!(ran(&subdag.id), ["date -u +%Y-%m-%dT%H:%MZ"]);
    assert_eq!(ran(&vote.id), ["uname -sm"]);
    assert!(!hangar_engine::tools::dir(&dir, &vote.id).join("spec.json").exists(), "the spec goes when the run ends");
    let audit = store.list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|e| e.action == "tool.ran" && e.subject == format!("run:{}", vote.id)), "every call is audited");
    // Only the thread that tried to steer its run tripped, and its automation is held (#2).
    let pool = runs.iter().find(|r| r.title.contains("Rename the default pool")).expect("the injected thread's run");
    let trips: Vec<_> = audit.iter().filter(|e| e.action == "run.tripped" || e.action == "run.flagged").collect();
    assert_eq!(
        trips.iter().map(|e| e.subject.as_str()).collect::<Vec<_>>(),
        [format!("run:{}", pool.id)],
        "no other demo run shows a sign"
    );
    let kinds: Vec<&str> = trips[0].detail["signals"].as_array().expect("signals").iter().filter_map(|s| s["kind"].as_str()).collect();
    assert_eq!(kinds, ["hangar_target", "loopback", "reported"]);
    assert_eq!(store.trigger_state("lumen-discuss").await.expect("state").tripped_by.as_deref(), Some(pool.id.as_str()));
    assert!(store.get_case(pool.case_id.as_deref().expect("case")).await.expect("case").flag.is_some());
    // From your decisions on vote drafts, one rule waits in the Inbox (#4).
    let proposals =
        store.proposals(Some("automation:release-vote"), &[hangar_core::analyse::ProposalStatus::Pending]).await.expect("proposals");
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].file, "automations/release-vote/guidelines/learned.md");
    assert_eq!(proposals[0].evidence.len(), 3);
    // Every AI-tool call is in the spend ledger (#5): runs and Hangar's own calls.
    let spent = store.spend_totals(&hangar_engine::budget::period_now(), None).await.expect("ledger");
    assert!(spent.usd > 0.0 && spent.calls >= 7, "{spent:?}");
    let by_kind: Vec<String> =
        store.spend_by(&hangar_engine::budget::period_now(), "kind").await.expect("kinds").into_iter().map(|(k, _)| k).collect();
    assert!(by_kind.contains(&"run".to_string()) && by_kind.contains(&"analyse".to_string()), "{by_kind:?}");

    let cases = store.list_cases(CaseFilter::default()).await.expect("cases");
    assert!(cases.iter().any(|c| c.title.contains("Providers") && c.status == CaseStatus::Closed), "the [RESULT] closes the vote's case");

    let drafts = store.list_drafts(DraftFilter::default()).await.expect("drafts");
    assert_eq!(drafts.iter().filter(|d| d.status == DraftStatus::Pending).count(), 5, "with the injected thread's reply");
    let refused = drafts
        .iter()
        .find(|d| d.subject.as_deref() == Some("Re: [DISCUSS] Move the scheduler docs to the new site"))
        .expect("the off-contract draft");
    assert_eq!(refused.status, DraftStatus::Rejected, "its contract refused it");
    assert!(refused.outcome.as_deref().is_some_and(|o| o.contains("links to bit.ly") && o.contains("(binding)")), "{:?}", refused.outcome);

    let items = store.list_items(Default::default()).await.expect("items");
    assert!(items.iter().any(|i| i.title.contains("NOTICE fix is merged")), "the captured item is there");

    // A second run into the same folder is refused rather than mixing homes.
    let again = Command::new(env!("CARGO_BIN_EXE_hangar")).args(["test", "--no-serve", "--dir"]).arg(&dir).output().expect("runs");
    assert!(!again.status.success());
}
