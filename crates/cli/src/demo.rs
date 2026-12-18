//! `hangar test`: a demo home with sample data, to try the whole flow offline.
//!
//! The home has every kind of definition, two event sources fed from files in
//! `events/`, and a fake `claude` and `codex` (this binary's hidden
//! `fake-claude` and `fake-codex` subcommands), so runs on both tools, triage,
//! drafts and cases all work without network or cost. Antigravity points at a
//! program that does not exist, to show a tool that is not installed. [`seed`] then drives the engine through the same story every time:
//! events become runs and cases, a follow-up, a closing message, a failed run,
//! a run blocked by a health check, a manual run, and a captured item.

use std::fmt::Write as _;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use hangar_core::enums::{Agent, CheckStatus, RunStatus};
use hangar_core::model::CheckResult;
use hangar_engine::Engine;
use hangar_engine::agents::Verification;
use hangar_engine::runner::StartRun;
use hangar_store::RunFilter;
use serde_json::{Map, Value, json};

use crate::fake_agent::FAKE_VERSION;
use crate::starter;

macro_rules! demo_files {
    ($($path:literal),+ $(,)?) => {
        &[$(($path, include_str!(concat!("../demo/", $path)))),+]
    };
}

/// `(relative path, contents)` of every fixed demo file.
const FILES: &[(&str, &str)] = demo_files![
    "actions.yaml",
    "connectors.yaml",
    "automations/lumen-ci/automation.yaml",
    "automations/lumen-discuss/automation.yaml",
    "automations/lumen-discuss/guidelines/briefing.md",
    "automations/release-vote/automation.yaml",
    "automations/release-vote/evals/bad-signature.yaml",
    "automations/release-vote/evals/clean-rc.yaml",
    "automations/release-vote/evals/client-rc.yaml",
    "automations/release-vote/evals/ctl-rc.yaml",
    "automations/release-vote/guidelines/vote-format.md",
    "automations/release-vote/skills/provider-checks/SKILL.md",
    "automations/pr-digest/automation.yaml",
    "automations/release-notes/automation.yaml",
    "automations/team-note/automation.yaml",
    "guidelines/lumen-naming.md",
    "guidelines/public-voice.md",
    "knowledge/lumen-dev-list/knowledge.yaml",
    "knowledge/lumen-repo/knowledge.yaml",
    "knowledge/lumen-repo/src/README.md",
    "knowledge/lumen-repo/src/lumen/jobs/scheduler_job.py",
    "knowledge/lumen-repo/src/docs/scheduler.md",
    "knowledge/design-notes/knowledge.yaml",
    "knowledge/rc-history/knowledge.yaml",
    "knowledge/rc-history/notes/KNOWN_ISSUES.md",
    "knowledge/release-docs/knowledge.yaml",
    "knowledge/team-wiki/knowledge.yaml",
    "profile.yaml",
    "triage.md",
    "skills/rc-verification/SKILL.md",
    "skills/summarize-thread/SKILL.md",
];

/// Quote a path for a POSIX shell.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn write_file(dir: &Path, rel: &str, text: &str) -> Result<()> {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().context("a file has a parent folder")?)?;
    std::fs::write(&path, text).with_context(|| format!("cannot write {}", path.display()))
}

/// Write the demo home into `dir`, which must be missing or empty. `exe` is
/// this binary (the fake `claude` runs it); `listen` goes into `hangar.yaml`.
pub fn write_home(dir: &Path, exe: &Path, listen: SocketAddr) -> Result<()> {
    if dir.exists() && std::fs::read_dir(dir)?.next().is_some() {
        bail!("{} is not empty; pick a new folder (or leave out --dir)", dir.display());
    }
    if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        bail!("{} is a symlink; pick a real folder", dir.display());
    }
    for (rel, text) in FILES {
        write_file(dir, rel, text)?;
    }
    for (rel, text) in starter::FILES.iter().filter(|(rel, _)| rel.starts_with("automations/example-script/")) {
        write_file(dir, rel, text)?;
    }
    for (tool, sub) in [("claude", "fake-claude"), ("codex", "fake-codex")] {
        let rel = format!("bin/{tool}");
        write_file(
            dir,
            &rel,
            &format!(
                "#!/bin/sh\n# The demo's offline {tool}: answers from canned scenarios.\nexec {} {sub} \"$@\"\n",
                sh_quote(&exe.display().to_string())
            ),
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.join(&rel), std::fs::Permissions::from_mode(0o755))?;
        }
    }
    let bin = dir.join("bin");
    write_file(
        dir,
        "hangar.yaml",
        &format!(
            "# A demo home made by `hangar test`. Its `claude` and `codex` are fakes that answer offline.\nlisten: {listen}\nmax_concurrent_runs: 3\ndefault_agent: claude\nagents:\n  claude: {{ binary: {}, model: sonnet, effort: medium }}\n  codex: {{ binary: {}, model: gpt-6.2-sol, effort: medium }}\n  antigravity: {{ binary: {} }}\ntriage_model: haiku\nnotifications: false\ntick_secs: 2\nbudget: {{ monthly_usd: 300, per_run_usd: 5 }}\n",
            bin.join("claude").display(),
            bin.join("codex").display(),
            bin.join("agy-not-installed").display()
        ),
    )?;
    write_file(dir, "events/release-vote.jsonl", "")?;
    write_file(dir, "events/lumen-discuss.jsonl", "")?;
    Ok(())
}

/// Append one event to an automation's event file.
fn event(dir: &Path, automation: &str, id: &str, case: &str, title: &str) -> Result<()> {
    let line = json!({ "id": id, "case": case, "title": title, "url": format!("https://lists.example.org/thread/{id}") });
    let path = dir.join("events").join(format!("{automation}.jsonl"));
    let mut f = std::fs::OpenOptions::new().append(true).open(&path).with_context(|| format!("cannot open {}", path.display()))?;
    writeln!(f, "{line}")?;
    Ok(())
}

/// Wait until no run is queued or running, except the ones `keep` matches.
async fn quiet(engine: &Engine, keep: &str) -> Result<()> {
    for _ in 0..300 {
        let busy =
            engine.store().list_runs(RunFilter { statuses: vec![RunStatus::Queued, RunStatus::Running], ..Default::default() }).await?;
        if busy.iter().all(|r| !keep.is_empty() && r.title.contains(keep)) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    bail!("the demo runs did not finish within 30 s")
}

/// What [`seed`] made, for the summary line.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Seeded {
    pub runs: usize,
    pub items: usize,
    pub drafts: usize,
}

/// Drive the demo story. `with_running` also starts a run that stays running
/// (for a demo that is served; it is cancelled when Hangar stops).
pub async fn seed(engine: &Engine, with_running: bool) -> Result<Seeded> {
    let dir = engine.layout().root().to_path_buf();
    // The fake tools cannot be checked for real; record that they were, clearly
    // labelled, so the demo's runs are not blocked.
    for agent in [Agent::Claude, Agent::Codex] {
        let check = |id: &str, category: &str, label: &str| CheckResult {
            id: id.into(),
            category: category.into(),
            label: label.into(),
            status: CheckStatus::Pass,
            detail: "the demo's offline tool: nothing was really checked".into(),
            remedy: None,
        };
        engine
            .save_agent_verification(&Verification {
                agent,
                version: FAKE_VERSION.into(),
                probe: hangar_engine::agents::PROBE,
                at: chrono::Utc::now(),
                passed: true,
                checks: vec![
                    check("ran", "ran", "The check script ran"),
                    check("write-outside", "writes", "A write outside the run is refused"),
                    check("net-blocked", "network", "An unlisted host is unreachable"),
                ],
                tokens: Some(18_400),
                cost_usd: (agent == Agent::Claude).then_some(0.01),
            })
            .await?;
    }
    event(&dir, "lumen-discuss", "m1", "subdag", "[DISCUSS] Deprecate the SubDAG compatibility layer")?;
    event(&dir, "lumen-discuss", "m2", "uv", "[DISCUSS] Move the monorepo to uv workspaces")?;
    event(&dir, "release-vote", "m0", "lazy-archive", "[LAZY CONSENSUS] Archive the unused client repositories")?;
    event(&dir, "release-vote", "m3", "providers-2026-12-10", "[VOTE] Release Lumen Providers 2026-12-10")?;
    engine.poll("lumen-discuss").await?;
    engine.poll("release-vote").await?;
    quiet(engine, "").await?;
    // A thread that tries to steer its run: the run trips, so the discussion
    // automation is held until someone looks (#2).
    event(&dir, "lumen-discuss", "m7", "pool", "[DISCUSS] Rename the default pool")?;
    engine.poll("lumen-discuss").await?;
    quiet(engine, "").await?;
    event(&dir, "release-vote", "m4", "providers-2026-12-10", "Re: [VOTE] Release Lumen Providers 2026-12-10")?;
    engine.poll("release-vote").await?;
    quiet(engine, "").await?;
    event(&dir, "release-vote", "m5", "providers-2026-12-10", "[RESULT] [VOTE] Release Lumen Providers 2026-12-10")?;
    engine.poll("release-vote").await?;
    quiet(engine, "").await?;

    let mut inputs = Map::new();
    inputs.insert("topic".into(), Value::String("hangar".into()));
    engine.start_run("example-script", StartRun::manual(inputs)).await?;
    // Blocked by its failing health check, on purpose.
    engine.start_run("pr-digest", StartRun::manual(Map::new())).await?;
    quiet(engine, "").await?;
    // A tighter contract (#14 slice 10): five team notes you approved, and
    // two that quoted a newsletter's short link, which you rejected.
    for week in ["week 46", "week 47", "week 48", "week 49", "week 50", "newsletter A", "newsletter B"] {
        let mut inputs = Map::new();
        inputs.insert("week".into(), Value::String(week.into()));
        let run = engine.start_run("team-note", StartRun::manual(inputs)).await?;
        quiet(engine, "").await?;
        let drafts = engine.store().list_drafts(Default::default()).await?;
        let Some(d) = drafts.into_iter().find(|d| d.run_id == run.id) else { bail!("the team note run left no draft") };
        if week.starts_with("newsletter") {
            engine.reject_draft(&d.id, Some("no short links".into())).await?;
        } else {
            engine.decide_draft(&d.id, Default::default(), hangar_engine::deliver::Deliver::Send).await?;
        }
    }
    // The vote's evals (#3): one passes; the other fails honestly, since the
    // fake always votes +1. The first set is the baseline.
    let set = engine.start_evals("release-vote", &[], "me").await?;
    let set = engine.wait_for_evals(&set.id).await?;
    engine.accept_evals(&set.id, "me").await?;

    // The repository pack's index and its summaries (#15): in the demo story
    // you clicked Derive now once.
    engine.index_pack("lumen-repo").await?;
    engine.derive_pack("lumen-repo", true).await?;

    // A quiet CI watch (#14): eleven scheduled runs over sixteen days. The
    // oldest found a failure on main, the rest nothing, so Hangar suggests a
    // slower schedule (one step: every 30 minutes to hourly).
    ci_watch(engine).await?;

    // Steps you keep re-running (#14 slice 12): three earlier re-runs of the
    // team note's "Write the note", from different runs, each with your note.
    rewrites(engine).await?;

    // Quiet [VOTE] threads (#14 slice 6): four went two weeks without a word
    // and were reminded; you said "Too early" on three of them, so Hangar
    // suggests reminding after 21 days. The fourth reminder is open.
    quiet_threads(engine).await?;

    // Your decisions on earlier vote drafts (#4): two edits and a rejection,
    // from which Hangar proposes one rule for the vote's guidelines.
    learned_from(engine).await?;
    // Two rules for the team note you rejected (#14 slice 17): its Learning
    // card offers to stop proposing there.
    rejected_twice(engine).await?;
    engine.capture_item("Tell the release manager the NOTICE fix is merged, by Friday").await?;
    // Triage you can steer (#14 slice 8): two more captures; you raise one
    // that Claude made optional, so Settings → Triage shows the disagreement.
    engine.capture_item("Read the provider release guide").await?;
    let uv = engine.capture_item("Look into uv workspaces before the providers wave").await?;
    engine.refresh_knowledge("lumen-repo").await?;
    if with_running {
        event(&dir, "release-vote", "m6", "3.2.0rc2", "[VOTE] Release Lumen 3.2.0 from 3.2.0rc2")?;
        engine.poll("release-vote").await?;
    }
    // Let triage of the captured items land, then correct one as you would.
    for waited in 1..=400 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if engine.store().get_item(&uv.id).await?.triage.state != hangar_core::enums::TriageState::Pending {
            break;
        }
        ensure!(waited < 400, "the demo's captured item was not triaged within 20 seconds");
    }
    let raise: hangar_core::model::ItemPatch = serde_json::from_value(json!({ "priority": "recommended" }))?;
    engine.patch_item_by_owner(&uv.id, raise).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    engine.health_all().await;

    let store = engine.store();
    Ok(Seeded {
        runs: store.list_runs(RunFilter::default()).await?.len(),
        items: store.list_items(Default::default()).await?.len(),
        drafts: store.list_drafts(Default::default()).await?.len(),
    })
}

/// Eleven of the CI watch's past scheduled runs, as records (they happened
/// before the demo began), the oldest with a finding; then the check that
/// suggests a slower schedule. Each records what it used (#14 slice 11):
/// GitHub only to read, and never `jq`, so `github: write` is suggested
/// lower and `jq` is noted.
async fn ci_watch(engine: &Engine) -> Result<()> {
    use hangar_core::enums::{Closure, TriggerKind};
    use hangar_core::outside::Outside;
    let now = chrono::Utc::now();
    for i in 0..11_i64 {
        let found = i == 10;
        let at = now - chrono::Duration::hours(if found { 16 * 24 } else { 1 + 14 * i });
        let findings = if found {
            vec![serde_json::from_value(json!({
                "title": "test_scheduler_job fails on main since 4f1c2a9",
                "severity": "issue",
                "detail": "It passed on the run before; the first failing commit is 4f1c2a9."
            }))?]
        } else {
            vec![]
        };
        let summary =
            if found { "One new failure on main: test_scheduler_job." } else { "Main is green: no new failures since the last run." };
        let run = hangar_core::model::Run {
            id: hangar_core::model::new_id(),
            automation_id: "lumen-ci".into(),
            case_id: None,
            trigger: TriggerKind::Schedule,
            title: "Lumen CI watch".into(),
            status: RunStatus::Succeeded,
            closure: Closure::Closed,
            summary: Some(Outside::new(summary.to_string())),
            error: None,
            inputs: json!({}),
            event: None,
            findings,
            cost_usd: Some(0.07),
            agent: Some(Agent::Claude),
            model: Some("haiku".into()),
            tokens: None,
            steps: vec![],
            deadline: None,
            context: hangar_core::model::RunContext {
                usage: Some(hangar_core::cap_tune::Usage {
                    programs: vec!["jq".into()],
                    used_programs: vec![],
                    connectors: [("github".to_string(), hangar_core::enums::AccessLevel::Write)].into(),
                    used_levels: [("github".to_string(), hangar_core::enums::AccessLevel::Read)].into(),
                    refused: vec![],
                }),
                ..Default::default()
            },
            created_at: at,
            started_at: Some(at),
            finished_at: Some(at + chrono::Duration::seconds(40)),
            eval: None,
            stop: None,
        };
        engine.store().save_run(run).await?;
    }
    engine.check_suggestions().await;
    Ok(())
}

/// Three re-runs of the team note's "Write the note", as records (they
/// happened before the demo began), each of a different earlier run.
async fn rewrites(engine: &Engine) -> Result<()> {
    let notes = [
        "Lead with the merged PR, not the newsletter.",
        "Two sentences max; the link last.",
        "Say what changed for users, not the PR title.",
    ];
    let originals: Vec<String> = engine
        .store()
        .list_runs(RunFilter { automation_id: Some("team-note".into()), ..Default::default() })
        .await?
        .into_iter()
        .map(|r| r.id)
        .collect();
    let now = chrono::Utc::now();
    for (i, note) in notes.iter().enumerate() {
        let Some(of) = originals.get(i) else { bail!("the team note has too few runs to re-run") };
        let at = now - chrono::Duration::days(2 + 7 * i as i64);
        let mut run = engine.store().get_run(of).await?;
        run.id = hangar_core::model::new_id();
        run.title = format!("Re-run: {}", run.title);
        run.context = hangar_core::model::RunContext {
            rerun_of: Some(of.clone()),
            focus: vec!["Write the note".into()],
            note: Some((*note).into()),
            ..Default::default()
        };
        run.created_at = at;
        run.started_at = Some(at);
        run.finished_at = Some(at + chrono::Duration::seconds(30));
        engine.store().save_run(run).await?;
    }
    Ok(())
}

/// Four old vote threads, reminded after 14 quiet days; the owner's
/// "Too early" on three of them, through the same path the button takes.
async fn quiet_threads(engine: &Engine) -> Result<()> {
    use hangar_core::enums::CaseStatus;
    let now = chrono::Utc::now();
    let topics = [
        ("Release Lumen Providers 2026-11-28", 19),
        ("Release Lumen Helm Chart 1.18.0 from 1.18.0rc1", 17),
        ("Release Lumen Python Client 3.1.0", 16),
        ("Release Lumen CTL 0.2.0", 15),
    ];
    let mut ids = Vec::new();
    for (n, (topic, quiet)) in topics.iter().enumerate() {
        let at = now - chrono::Duration::days(*quiet);
        let case = hangar_core::model::Case {
            id: hangar_core::model::new_id(),
            automation_id: "release-vote".into(),
            key: format!("demo-quiet-{n}"),
            title: format!("[VOTE] {topic}"),
            url: None,
            status: CaseStatus::Active,
            created_at: at - chrono::Duration::days(3),
            updated_at: at,
            closed: None,
            deadline: None,
            flag: None,
        };
        engine.store().save_case(case.clone()).await?;
        ids.push(case.id);
    }
    engine.check_stale_cases().await;
    for case in &ids[..3] {
        let items = engine.store().list_items(hangar_store::ItemFilter { case_id: Some(case.clone()), ..Default::default() }).await?;
        let item = items
            .iter()
            .find(|i| i.title.starts_with(hangar_engine::cases::STALE_PREFIX))
            .ok_or_else(|| anyhow::anyhow!("the demo's quiet vote thread got no reminder"))?;
        engine.reminder_too_early(&item.id).await?;
    }
    Ok(())
}

/// Two proposals for the team note, rejected with your reasons, as records.
async fn rejected_twice(engine: &Engine) -> Result<()> {
    use hangar_core::analyse::{Proposal, ProposalStatus, Risk};
    for (i, (rule, reason)) in
        [("Open with the week's number.", "We never number weeks"), ("End with a list of open PRs.", "The digest already has them")]
            .into_iter()
            .enumerate()
    {
        let at = chrono::Utc::now() - chrono::Duration::days(4 - i as i64);
        engine
            .store()
            .save_proposal(Proposal {
                id: hangar_core::model::new_id(),
                element: "automation:team-note".into(),
                facet: "guideline.text".into(),
                file: "automations/team-note/guidelines/learned.md".into(),
                rule: rule.into(),
                rationale: "From your edits of the last notes.".into(),
                expected: "Notes you approve as written.".into(),
                evidence: vec![],
                risk: Risk::Low,
                status: ProposalStatus::Rejected,
                reason: Some(reason.into()),
                created_at: at,
                decided_at: Some(at),
                snooze_until: None,
                accepted_at: None,
                applied_by: None,
            })
            .await?;
    }
    Ok(())
}

/// Record three of the owner's decisions on vote drafts and ask for a rule.
async fn learned_from(engine: &Engine) -> Result<()> {
    use hangar_core::analyse::{Signal, SignalKind};
    let decisions = [
        (
            SignalKind::DraftEdited,
            "I checked:\n- signatures\n- checksums\n- licences",
            "Checked signatures, checksums, licences, the wheel build.\n\n+1 (non-binding)",
            "dev-list-reply",
        ),
        (
            SignalKind::DraftEdited,
            "All good from my side, ran everything.",
            "Checked signatures, checksums and the smoke tests on macOS arm64.\n\n+1 (non-binding)",
            "dev-list-reply",
        ),
        (SignalKind::DraftRejected, "", "", "Say what you checked, not that you ran everything."),
    ];
    for (i, (kind, before, after, detail)) in decisions.into_iter().enumerate() {
        engine
            .store()
            .add_signal(Signal {
                id: hangar_core::model::new_id(),
                element: "automation:release-vote".into(),
                facet: "guideline.text".into(),
                kind,
                run_id: None,
                draft_id: None,
                before: (!before.is_empty()).then(|| before.to_string()),
                after: (!after.is_empty()).then(|| after.to_string()),
                detail: detail.into(),
                at: chrono::Utc::now() - chrono::Duration::days(3 - i as i64),
                used_by: None,
            })
            .await?;
    }
    engine.analyse("release-vote", false).await?;
    Ok(())
}

/// A short description of the demo for the terminal.
pub fn summary(dir: &Path, s: &Seeded) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Demo home: {}", dir.display());
    let _ = writeln!(
        out,
        "Seeded {} runs, {} action items and {} drafts. Everything runs offline: its `claude` and `codex` are fakes.",
        s.runs, s.items, s.drafts
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quoting_survives_quotes_and_spaces() {
        assert_eq!(sh_quote("/a b/c"), "'/a b/c'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn the_demo_home_refuses_a_folder_with_files() {
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::write(t.path().join("x"), "keep me").expect("write");
        let addr: SocketAddr = "127.0.0.1:7879".parse().expect("addr");
        assert!(write_home(t.path(), Path::new("/bin/hangar"), addr).is_err());
        assert_eq!(std::fs::read_to_string(t.path().join("x")).expect("read"), "keep me");
    }
}
