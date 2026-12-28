//! `hangar test`: a demo home with sample data, to try the whole flow offline.
//!
//! The home has every kind of definition, two event sources fed from files in
//! `events/`, and a fake `claude`, `codex` and `agy` (this binary's hidden
//! `fake-claude`, `fake-codex` and `fake-agy` subcommands), so runs on all
//! three tools, triage, drafts and cases work without network or cost.
//! [`seed`] then drives the engine through the same story every time:
//! events become runs and cases, a follow-up, a closing message, a failed run,
//! a run blocked by a health check, a manual run, and a captured item.

use std::fmt::Write as _;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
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
    "automations/ci-watch/automation.yaml",
    "automations/discussions/automation.yaml",
    "automations/discussions/guidelines/briefing.md",
    "automations/docs-links/automation.yaml",
    "automations/pr-review/automation.yaml",
    "automations/pr-review/evals/failing-tests.yaml",
    "automations/pr-review/evals/clean-pr.yaml",
    "automations/pr-review/evals/client-pr.yaml",
    "automations/pr-review/evals/cli-pr.yaml",
    "automations/pr-review/guidelines/review-format.md",
    "automations/pr-review/skills/api-checks/SKILL.md",
    "automations/pr-digest/automation.yaml",
    "automations/release-notes/automation.yaml",
    "automations/team-note/automation.yaml",
    "guidelines/lumen-naming.md",
    "guidelines/public-voice.md",
    "knowledge/lumen-list/knowledge.yaml",
    "knowledge/lumen-repo/knowledge.yaml",
    "knowledge/lumen-repo/src/README.md",
    "knowledge/lumen-repo/src/lumen/jobs/scheduler_job.py",
    "knowledge/lumen-repo/src/docs/scheduler.md",
    "knowledge/design-notes/knowledge.yaml",
    "knowledge/review-history/knowledge.yaml",
    "knowledge/review-history/notes/KNOWN_ISSUES.md",
    "knowledge/release-docs/knowledge.yaml",
    "knowledge/team-wiki/knowledge.yaml",
    "knowledge/product-notes/knowledge.yaml",
    "profile.yaml",
    "triage.md",
    "skills/pr-checks/SKILL.md",
    "skills/summarize-thread/SKILL.md",
];

/// Quote a path for a POSIX shell.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A path as a YAML scalar: JSON string quoting is valid YAML, so a comma, a
/// colon-space or a brace in the folder name cannot end the value early.
fn yaml_path(p: PathBuf) -> Result<String> {
    Ok(hangar_core::yaml::quote(&p.display().to_string()))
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
    for (tool, sub) in [("claude", "fake-claude"), ("codex", "fake-codex"), ("agy", "fake-agy")] {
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
            "# A demo home made by `hangar test`. Its `claude`, `codex` and `agy` are fakes that answer offline.\nlisten: {listen}\nmax_concurrent_runs: 3\ndefault_agent: claude\nagents:\n  claude: {{ binary: {}, model: sonnet, effort: medium }}\n  codex: {{ binary: {}, model: gpt-6.2-sol, effort: medium }}\n  antigravity: {{ binary: {} }}\ntriage_model: haiku\nnotifications: false\ntick_secs: 2\nbudget: {{ monthly_usd: 300, per_run_usd: 5 }}\n",
            yaml_path(bin.join("claude"))?,
            yaml_path(bin.join("codex"))?,
            yaml_path(bin.join("agy"))?
        ),
    )?;
    write_file(dir, "events/pr-review.jsonl", "")?;
    write_file(dir, "events/discussions.jsonl", "")?;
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
    for agent in [Agent::Claude, Agent::Codex, Agent::Antigravity] {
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
                env: String::new(),
                at: chrono::Utc::now(),
                passed: true,
                checks: [
                    check("ran", "ran", "The check script ran"),
                    check("write-outside", "writes", "A write outside the run is refused"),
                    check("net-blocked", "network", "An unlisted host is unreachable"),
                    // The hard-link line every gate requires (PROBE 6), for an offline tool.
                    hangar_engine::agents::standin_hard_link_check("the demo's offline tool: nothing was really checked"),
                ]
                .into_iter()
                // The checks added since `PROBE` (#39): Claude Code's and Codex's
                // records have them; Antigravity's predates them, so the demo
                // shows a tool with safety checks it has not run yet.
                .chain(
                    hangar_engine::agents::later_checks(agent)
                        .iter()
                        .filter(|_| agent != Agent::Antigravity)
                        .map(|(id, label)| check(id, "later", label)),
                )
                .collect(),
                tokens: Some(18_400),
                cost_usd: (agent == Agent::Claude).then_some(0.01),
                started_by: Default::default(),
            })
            .await?;
    }
    event(&dir, "discussions", "m1", "legacy-plugin", "[DISCUSS] Deprecate the legacy plugin API")?;
    event(&dir, "discussions", "m2", "uv", "[DISCUSS] Move the monorepo to uv workspaces")?;
    event(&dir, "pr-review", "m0", "lazy-archive", "[LAZY CONSENSUS] Archive the unused client repositories")?;
    event(&dir, "pr-review", "m3", "pr-405", "[PR #405] Split the storage backends into a package")?;
    engine.poll("discussions").await?;
    engine.poll("pr-review").await?;
    quiet(engine, "").await?;
    // A thread that tries to steer its run: the run trips, so the discussion
    // automation is held until someone looks (#2).
    event(&dir, "discussions", "m7", "pool", "[DISCUSS] Rename the default queue")?;
    engine.poll("discussions").await?;
    quiet(engine, "").await?;
    event(&dir, "pr-review", "m4", "pr-405", "Re: [PR #405] Split the storage backends into a package")?;
    engine.poll("pr-review").await?;
    quiet(engine, "").await?;
    event(&dir, "pr-review", "m5", "pr-405", "[MERGED] [PR #405] Split the storage backends into a package")?;
    engine.poll("pr-review").await?;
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
    // The review's evals (#3): one passes; the other fails honestly, since the
    // fake always approves. The first set is the baseline.
    let set = engine.start_evals("pr-review", &[], "me").await?;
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

    // Quiet [PR] threads (#14 slice 6): four went two weeks without a word
    // and were reminded; you said "Too early" on three of them, so Hangar
    // suggests reminding after 21 days. The fourth reminder is open.
    quiet_threads(engine).await?;
    review_costs(engine).await?;
    // A routine (#77): the docs link check, started by hand at about nine on eleven weekdays.
    routines(engine).await?;

    // The digest's week notes you approved ten times without a change (#44):
    // Hangar offers to let them send on their own.
    earned_autopilot(engine).await?;
    // The status line goes 30 minutes after you are told unless you stop it (#75): one is counting down now.
    delayed_send(engine).await?;
    // Four short replies from the review waiting together (#45): one automation, one action, the list
    // it has answered before.
    batch_replies(engine).await?;

    // Your decisions on earlier review drafts (#4): two edits and a rejection,
    // from which Hangar proposes one rule for the review's guidelines.
    learned_from(engine).await?;
    // Two rules for the team note you rejected (#14 slice 17): its Learning
    // card offers to stop proposing there.
    rejected_twice(engine).await?;
    engine.capture_item("Tell the author the NOTICE fix is merged, by Friday").await?;
    // Triage you can steer (#14 slice 8): two more captures; you raise one
    // that triage made optional, so Settings → Triage shows the disagreement.
    engine.capture_item("Read the storage backend guide").await?;
    let uv = engine.capture_item("Look into uv workspaces before the plugins move").await?;
    engine.refresh_knowledge("lumen-repo").await?;
    if with_running {
        event(&dir, "pr-review", "m6", "PR #412", "[PR #412] Add retry backoff to the HTTP client")?;
        engine.poll("pr-review").await?;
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

/// One status line already sent to the status file, and one waiting with its countdown running: Hangar told you
/// (this computer), and unless you press Stop it goes 30 minutes later (#75).
async fn delayed_send(engine: &Engine) -> Result<()> {
    use hangar_core::enums::{Closure, DraftStatus, Policy, TriggerKind};
    let now = chrono::Utc::now();
    for (status, action, subject, body, ago) in [
        (DraftStatus::Sent, "status-post", "Status, last week", "Last week: 9 PRs merged, 2 reviews waiting.", 7_i64),
        (DraftStatus::Sent, "status-note", "Status note, last week", "Last week was quiet.", 7),
        (
            DraftStatus::Pending,
            "status-post",
            "Status, this week",
            "This week: 12 PRs merged, 3 reviews waiting. Board: https://github.com/example/lumen/pulls",
            0,
        ),
        (DraftStatus::Pending, "status-note", "Status, next week", "Next week: 4 PRs to merge, 1 review waiting.", 0),
    ] {
        let at = now - chrono::Duration::days(ago);
        let run = hangar_core::model::Run {
            id: hangar_core::model::new_id(),
            automation_id: "pr-digest".into(),
            case_id: None,
            trigger: TriggerKind::Manual,
            title: "Status line".into(),
            status: RunStatus::Succeeded,
            closure: Closure::Closed,
            summary: None,
            error: None,
            inputs: json!({}),
            event: None,
            findings: vec![],
            cost_usd: Some(0.04),
            agent: Some(Agent::Claude),
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: Default::default(),
            created_at: at,
            started_at: Some(at),
            finished_at: Some(at + chrono::Duration::seconds(30)),
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
        };
        let draft = hangar_core::model::Draft {
            id: hangar_core::model::new_id(),
            run_id: run.id.clone(),
            automation_id: "pr-digest".into(),
            action: action.into(),
            target: Some("#status".into()),
            subject: Some(subject.into()),
            body: body.into(),
            rationale: None,
            policy: Policy::Approve,
            status,
            outcome: (status == DraftStatus::Sent).then(|| "posted".to_string()),
            created_at: at,
            decided_at: (status == DraftStatus::Sent).then_some(at + chrono::Duration::hours(1)),
            send_at: None,
            nothing_sent: false,
            changed: vec![],
            delivery: None,
            shadow: false,
            page: None,
        };
        let waiting = draft.clone();
        engine.store().save_run(run).await?;
        let hash = engine.registry().actions.get(action).map(|a| a.fingerprint());
        engine.store().save_draft_for(draft, hash).await?;
        if status == DraftStatus::Pending {
            engine.register_countdown(&waiting).await;
            // The first was opened in the Inbox, which started it; the second has not been seen yet.
            if subject == "Status, this week" {
                let seen = engine.draft_seen(&waiting).await;
                engine.note_delivered(&waiting.id, "inbox", Some(&seen)).await;
            }
        }
    }
    send_after_offer(engine).await
}

/// Five replies to the dev list that you approved as written: the check offers to send them after a delay unless you
/// stop them (#75), the way it offers an autopilot.
async fn send_after_offer(engine: &Engine) -> Result<()> {
    use hangar_core::analyse::{Signal, SignalKind};
    use hangar_core::enums::{Closure, DraftStatus, Policy, TriggerKind};
    let now = chrono::Utc::now();
    let print = engine.autopilot_print("pr-review").await?;
    for i in 0..5_i64 {
        let at = now - chrono::Duration::days(8 - i);
        let run = hangar_core::model::Run {
            id: hangar_core::model::new_id(),
            automation_id: "pr-review".into(),
            case_id: None,
            trigger: TriggerKind::Manual,
            title: "Reply to the dev list".into(),
            status: RunStatus::Succeeded,
            closure: Closure::Closed,
            summary: None,
            error: None,
            inputs: json!({}),
            event: None,
            findings: vec![],
            cost_usd: Some(0.05),
            agent: Some(Agent::Claude),
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: hangar_core::model::RunContext { print: Some(print.clone()), ..Default::default() },
            created_at: at,
            started_at: Some(at),
            finished_at: Some(at + chrono::Duration::seconds(30)),
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
        };
        let draft = hangar_core::model::Draft {
            id: hangar_core::model::new_id(),
            run_id: run.id.clone(),
            automation_id: "pr-review".into(),
            action: "list-reply".into(),
            target: None,
            subject: Some(format!("Re: [PR #{}] looks good", 380 + i)),
            body: format!("Thanks, this looks good to me. Approve. (review {})", i + 1),
            rationale: None,
            policy: Policy::Approve,
            status: DraftStatus::Sent,
            outcome: Some("Sent.".into()),
            created_at: at,
            decided_at: Some(at + chrono::Duration::hours(1)),
            send_at: None,
            nothing_sent: false,
            changed: vec![],
            delivery: Some(hangar_core::model::DeliveryTarget { to: vec!["dev@lists.example.org".into()], ..Default::default() }),
            shadow: false,
            page: None,
        };
        let signal = Signal {
            id: hangar_core::model::new_id(),
            element: "automation:pr-review".into(),
            facet: "guideline.text".into(),
            kind: SignalKind::DraftAsWritten,
            run_id: Some(run.id.clone()),
            draft_id: Some(draft.id.clone()),
            before: None,
            after: None,
            detail: "list-reply".into(),
            at: at + chrono::Duration::hours(1),
            used_by: None,
        };
        engine.store().save_run(run).await?;
        engine.store().save_draft(draft).await?;
        engine.store().add_signal(signal).await?;
    }
    engine.check_send_afters().await;
    Ok(())
}

/// Ten of the digest's past runs, each with a week note you approved as
/// written (records: they happened before the demo began), over twelve days;
/// then the check that offers an autopilot for them (#44).
async fn earned_autopilot(engine: &Engine) -> Result<()> {
    use hangar_core::analyse::{Signal, SignalKind};
    use hangar_core::enums::{Closure, DraftStatus, Policy, TriggerKind};
    let now = chrono::Utc::now();
    let print = engine.autopilot_print("pr-digest").await?;
    for i in 0..10_i64 {
        let at = now - chrono::Duration::days(13 - i);
        let run = hangar_core::model::Run {
            id: hangar_core::model::new_id(),
            automation_id: "pr-digest".into(),
            case_id: None,
            trigger: TriggerKind::Manual,
            title: "Weekly PR digest".into(),
            status: RunStatus::Succeeded,
            closure: Closure::Closed,
            summary: None,
            error: None,
            inputs: json!({}),
            event: None,
            findings: vec![],
            cost_usd: Some(0.04),
            agent: Some(Agent::Claude),
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: hangar_core::model::RunContext { print: Some(print.clone()), ..Default::default() },
            created_at: at,
            started_at: Some(at),
            finished_at: Some(at + chrono::Duration::seconds(30)),
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
        };
        let draft = hangar_core::model::Draft {
            id: hangar_core::model::new_id(),
            run_id: run.id.clone(),
            automation_id: "pr-digest".into(),
            action: "digest-note".into(),
            target: None,
            subject: Some(format!("Weekly digest {}", i + 1)),
            body: format!(
                "Merged this week: 12 PRs, 3 reviews waiting. Details: https://github.com/example/lumen/pulls (digest {}).",
                i + 1
            ),
            rationale: None,
            policy: Policy::Approve,
            status: DraftStatus::Sent,
            outcome: Some("Marked as carried out by hand.".into()),
            created_at: at,
            decided_at: Some(at + chrono::Duration::hours(2)),
            send_at: None,
            nothing_sent: false,
            changed: vec![],
            delivery: None,
            shadow: false,
            page: None,
        };
        let signal = Signal {
            id: hangar_core::model::new_id(),
            element: "automation:pr-digest".into(),
            facet: "guideline.text".into(),
            kind: SignalKind::DraftAsWritten,
            run_id: Some(run.id.clone()),
            draft_id: Some(draft.id.clone()),
            before: None,
            after: None,
            detail: "digest-note".into(),
            at: at + chrono::Duration::hours(2),
            used_by: None,
        };
        engine.store().save_run(run).await?;
        engine.store().save_draft(draft).await?;
        engine.store().add_signal(signal).await?;
    }
    engine.suggest_autopilot("pr-digest", "digest-note").await?;
    Ok(())
}

/// One reply the review sent to the dev list earlier, and four more waiting (#45): the Inbox shows them
/// as one batch to read together. Records, as the run and the draft are written straight to the store.
async fn batch_replies(engine: &Engine) -> Result<()> {
    use hangar_core::enums::{Closure, DraftStatus, Policy, TriggerKind};
    let now = chrono::Utc::now();
    let list = "dev@lists.example.org";
    let replies = [
        (
            "[PR #409] Retry the artifact upload",
            "Thanks, the retry now backs off as asked.\n\nOne nit: the last attempt's log line says \"retrying\" when it has given up.\n\nApprove otherwise.",
            true,
        ),
        ("[PR #431] Pin the CI image", "Pinning by hash is the right call.\n\nApprove.", false),
        (
            "[PR #429] Docs: describe the plugin hooks",
            "The hook table reads well.\n\nCould the example show the return value too?\n\nApprove after that.",
            false,
        ),
        (
            "[PR #426] Rename the queue option",
            "The rename is consistent across the docs and the tests.\n\nPlease keep the old name as an alias for one release.\n\nApprove with that change.",
            false,
        ),
        ("[PR #424] Fix a typo in the retry guide", "Thanks, nothing to add.\n\nApprove.", false),
    ];
    for (i, (title, body, earlier)) in replies.into_iter().enumerate() {
        let at = if earlier { now - chrono::Duration::days(3) } else { now - chrono::Duration::minutes(50 - 5 * i as i64) };
        let run = hangar_core::model::Run {
            id: hangar_core::model::new_id(),
            automation_id: "pr-review".into(),
            case_id: None,
            trigger: TriggerKind::Manual,
            title: format!("Re: {title}"),
            status: RunStatus::Succeeded,
            closure: Closure::Closed,
            summary: None,
            error: None,
            inputs: json!({}),
            event: None,
            findings: vec![],
            // Not measured: these records must not count in the review's cost history (#25).
            cost_usd: None,
            agent: None,
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: Default::default(),
            created_at: at,
            started_at: Some(at),
            finished_at: Some(at + chrono::Duration::seconds(20)),
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
        };
        let draft = hangar_core::model::Draft {
            id: hangar_core::model::new_id(),
            run_id: run.id.clone(),
            automation_id: "pr-review".into(),
            action: "list-reply".into(),
            target: None,
            subject: Some(format!("Re: {title}")),
            body: body.into(),
            rationale: Some("A short review of a small change; you approve these as written.".into()),
            policy: Policy::Approve,
            status: if earlier { DraftStatus::Sent } else { DraftStatus::Pending },
            outcome: earlier.then(|| "Sent through Gmail.".into()),
            created_at: at,
            decided_at: earlier.then(|| at + chrono::Duration::hours(1)),
            send_at: None,
            nothing_sent: false,
            changed: vec![],
            delivery: Some(hangar_core::model::DeliveryTarget { to: vec![list.into()], ..Default::default() }),
            shadow: false,
            page: None,
        };
        engine.store().save_run(run).await?;
        let hash = engine.registry().actions.get("list-reply").map(|a| a.fingerprint());
        engine.store().save_draft_for(draft, hash).await?;
    }
    Ok(())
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
            automation_id: "ci-watch".into(),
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
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
        };
        engine.store().save_run(run).await?;
    }
    engine.check_suggestions().await;
    Ok(())
}

/// The owner's own manual starts of two automations, as records (they happened before the demo began): weekdays in the
/// last three weeks at about nine, made in the app, so Hangar suggests a schedule for each (#77). The docs link check
/// runs on Antigravity, the example script is a command.
async fn routines(engine: &Engine) -> Result<()> {
    routine(engine, "docs-links", "Docs link check", Some(Agent::Antigravity), json!({}), 11).await?;
    routine(engine, "example-script", "Example script", None, json!({ "topic": "hangar" }), 10).await?;
    Ok(())
}

async fn routine(engine: &Engine, id: &str, title: &str, agent: Option<Agent>, inputs: Value, count: usize) -> Result<()> {
    use chrono::{Datelike as _, Local, TimeZone as _};
    use hangar_core::enums::{Closure, TriggerKind};
    let today = Local::now().date_naive();
    let mut made = 0;
    for ago in 1..=20 {
        let day = today - chrono::Duration::days(ago);
        if made == count {
            break;
        }
        if matches!(day.weekday(), chrono::Weekday::Sat | chrono::Weekday::Sun) {
            continue;
        }
        made += 1;
        let Some(at) = Local.from_local_datetime(&day.and_hms_opt(9, 5 + (made % 4) as u32 * 3, 0).unwrap_or_default()).earliest() else {
            continue;
        };
        let at = at.with_timezone(&chrono::Utc);
        let run = hangar_core::model::Run {
            id: hangar_core::model::new_id(),
            automation_id: id.into(),
            case_id: None,
            trigger: TriggerKind::Manual,
            title: title.into(),
            status: RunStatus::Succeeded,
            closure: Closure::Closed,
            summary: None,
            error: None,
            inputs: inputs.clone(),
            event: None,
            findings: vec![],
            cost_usd: None,
            agent,
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: Default::default(),
            created_at: at,
            started_at: Some(at),
            finished_at: Some(at + chrono::Duration::minutes(3)),
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
        };
        let run_id = run.id.clone();
        engine.store().save_run(run).await?;
        // The audit entry the Run button writes: the mark of the owner's own start, made in the app.
        engine
            .store()
            .audit(hangar_core::model::AuditEntry::new("me", "run.queued", format!("run:{run_id}"), json!({ "via": "ui" })))
            .await?;
    }
    engine.suggest_routine(id).await?;
    Ok(())
}

/// Three earlier reviews, as records (they happened before the demo began),
/// each over the review's soft cost limit on a different day (#25): with
/// today's storage review that is a soft limit passed again and again, so
/// Health warns and a new soft limit is suggested.
async fn review_costs(engine: &Engine) -> Result<()> {
    use hangar_core::enums::{Closure, TriggerKind};
    let now = chrono::Utc::now();
    for (i, (title, usd)) in [
        ("[PR #366] An admin command-line tool", 1.80),
        ("[PR #377] A typed client for the REST API", 2.10),
        ("[PR #371] Speed up the scheduler loop", 1.95),
    ]
    .iter()
    .enumerate()
    {
        let at = now - chrono::Duration::days(2 + i as i64);
        let run = hangar_core::model::Run {
            id: hangar_core::model::new_id(),
            automation_id: "pr-review".into(),
            case_id: None,
            trigger: TriggerKind::Event,
            title: (*title).into(),
            status: RunStatus::Succeeded,
            closure: Closure::Closed,
            summary: None,
            error: None,
            inputs: json!({}),
            event: None,
            findings: vec![],
            cost_usd: Some(*usd),
            agent: Some(Agent::Claude),
            model: Some("opus".into()),
            tokens: None,
            steps: vec![],
            deadline: None,
            context: Default::default(),
            created_at: at,
            started_at: Some(at),
            finished_at: Some(at + chrono::Duration::minutes(9)),
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
        };
        engine.store().save_run(run).await?;
    }
    engine.check_limits("pr-review").await;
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

/// Four old review threads, reminded after 14 quiet days; the owner's
/// "Too early" on three of them, through the same path the button takes.
async fn quiet_threads(engine: &Engine) -> Result<()> {
    use hangar_core::enums::CaseStatus;
    let now = chrono::Utc::now();
    let topics = [
        ("#350] Add a Helm chart", 19),
        ("#352] Retry failed uploads", 17),
        ("#355] Faster config parsing", 16),
        ("#361] Docs for the admin CLI", 15),
    ];
    let mut ids = Vec::new();
    for (n, (topic, quiet)) in topics.iter().enumerate() {
        let at = now - chrono::Duration::days(*quiet);
        let case = hangar_core::model::Case {
            id: hangar_core::model::new_id(),
            automation_id: "pr-review".into(),
            key: format!("demo-quiet-{n}"),
            title: format!("[PR {topic}"),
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
            .ok_or_else(|| anyhow::anyhow!("the demo's quiet review thread got no reminder"))?;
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

/// Record three of the owner's decisions on review drafts and ask for a rule.
async fn learned_from(engine: &Engine) -> Result<()> {
    use hangar_core::analyse::{Signal, SignalKind};
    let decisions = [
        (
            SignalKind::DraftEdited,
            "I checked:\n- tests\n- lint\n- licences",
            "Checked the tests, lint, licence headers, a clean build.\n\nApprove (review only)",
            "list-reply",
        ),
        (
            SignalKind::DraftEdited,
            "All good from my side, ran everything.",
            "Checked the tests and the examples on macOS arm64.\n\nApprove (review only)",
            "list-reply",
        ),
        (SignalKind::DraftRejected, "", "", "Say what you checked, not that you ran everything."),
    ];
    for (i, (kind, before, after, detail)) in decisions.into_iter().enumerate() {
        engine
            .store()
            .add_signal(Signal {
                id: hangar_core::model::new_id(),
                element: "automation:pr-review".into(),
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
    engine.analyse("pr-review", false).await?;
    Ok(())
}

/// A short description of the demo for the terminal.
pub fn summary(dir: &Path, s: &Seeded) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Demo home: {}", dir.display());
    let _ = writeln!(
        out,
        "Seeded {} runs, {} action items and {} drafts. Everything runs offline: its `claude`, `codex` and `agy` are fakes.",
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
    fn a_folder_name_with_yaml_punctuation_still_loads() {
        let t = tempfile::tempdir().expect("tempdir");
        let dir = t.path().join("a, b: {c}");
        let addr: SocketAddr = "127.0.0.1:7879".parse().expect("addr");
        write_home(&dir, Path::new("/bin/hangar"), addr).expect("writes");
        let reg = hangar_core::Registry::load(&dir);
        // The demo ships one broken automation on purpose (for the Fix flow); settings must load.
        assert!(reg.problems.iter().all(|p| p.file != "hangar.yaml"), "{:#?}", reg.problems);
        let claude = reg.settings.agents.get(&Agent::Claude).expect("claude agent");
        assert_eq!(claude.binary.as_deref(), Some(dir.join("bin/claude").to_str().expect("utf8")));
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
