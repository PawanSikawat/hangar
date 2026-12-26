//! The terminal side of first-run setup (#47): `hangar init` finds what the owner already has, asks
//! once, checks the AI tool and tries the starters in shadow, then offers to switch each on.
//!
//! It drives the same engine calls as the first-run page (`hangar_engine::setup`), so the same rules
//! hold: finding writes nothing, the one confirmation writes the narrowest definitions (paused,
//! read-only), a tool that fails its check is passed over and the next one offered, nothing is sent,
//! and nothing is switched on without the owner saying so (`--yes` confirms setup, never switching on).

use std::io::{BufRead, Write};
use std::time::Duration;

use anyhow::Result;
use hangar_engine::Engine;
use hangar_engine::setup::Detection;

/// Text from a tool or a run, made safe for one terminal line: hidden and bidirectional characters
/// go (`strip_hidden`), then every control character (escape sequences) goes and line breaks become spaces.
fn safe(text: &str) -> String {
    hangar_core::kindex::strip_hidden(text)
        .chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect()
}

/// Ask `question`; an empty answer or the end of input is `default`.
fn ask(input: &mut dyn BufRead, out: &mut dyn Write, question: &str, default: bool) -> Result<bool> {
    write!(out, "{question} [{}] ", if default { "Y/n" } else { "y/N" })?;
    out.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    Ok(match line.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => true,
        "n" | "no" => false,
        _ => default,
    })
}

fn show_found(out: &mut dyn Write, d: &Detection) -> Result<()> {
    writeln!(out, "\nFound on this machine (nothing has been changed):")?;
    for t in &d.tools {
        let why = t.reason.as_deref().map(|r| format!(": {}", safe(r))).unwrap_or_default();
        writeln!(out, "  {:<12} {}{why}", t.name, t.state.replace('_', " "))?;
    }
    writeln!(out, "  {:<12} {}", "GitHub CLI", d.gh.replace('_', " "))?;
    for c in &d.connectors {
        writeln!(out, "  {:<12} connected in your Claude account (read only)", c.name)?;
    }
    Ok(())
}

/// Find, confirm once, check, try. `yes` confirms setup without asking; it never switches anything on.
pub async fn run(engine: &Engine, input: &mut dyn BufRead, out: &mut dyn Write, yes: bool) -> Result<()> {
    // Each pass either ends or passes one tool over, so it is bounded by the number of tools.
    for _ in 0..hangar_core::enums::Agent::ALL.len() {
        let d = engine.setup_detect().await;
        show_found(out, &d)?;
        let Some(tool) = d.proposed else {
            writeln!(
                out,
                "\nNo AI tool is signed in here. Try Hangar offline on a demo home with `hangar test`, then run `hangar init` again once you have one."
            )?;
            return Ok(());
        };
        let name = d.tools.iter().find(|t| t.id == tool).map_or("the tool", |t| t.name);
        let ids: Vec<String> = d.starters.iter().map(|s| s.id.to_string()).collect();
        if d.starters.is_empty() {
            writeln!(out, "\nNo starter fits yet: starters read GitHub (`gh auth login`) or a connector of your Claude account.")?;
        } else {
            writeln!(
                out,
                "\nStarters (read only, paused, capped at $5 a month on Claude Code, by timeout on Codex and Antigravity; each is tried on your real data in shadow first, nothing is sent):"
            )?;
            for s in &d.starters {
                writeln!(out, "  {}: {}", s.name, s.summary)?;
            }
        }
        let q = if ids.is_empty() {
            format!("\nUse {name} as the default?")
        } else {
            format!("\nUse {name} and set up {} starter(s)?", ids.len())
        };
        if !yes && !ask(input, out, &q, true)? {
            writeln!(out, "Nothing was changed. Run `hangar init` again, or use the first-run page in the app.")?;
            return Ok(());
        }
        engine.setup_start(tool, ids).await?;
        let mut shown = String::new();
        let view = loop {
            let v = engine.setup_view().await;
            if shown != v.step.as_str() {
                shown = v.step.as_str().to_string();
                writeln!(
                    out,
                    "  {}…",
                    match v.step.as_str() {
                        "check" => "checking the tool's safety",
                        "write" => "writing the starters (paused)",
                        "try" => "trying the starters in shadow, on your real data",
                        _ => "finishing",
                    }
                )?;
            }
            if !v.running {
                break v;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        if let Some(k) = view.skipped.iter().find(|k| k.tool == tool) {
            writeln!(out, "\n{name} was passed over: {}. Nothing was written. Offering the next tool.", safe(&k.reason))?;
            continue;
        }
        let mut good = Vec::new();
        for s in &view.starters {
            writeln!(out, "\n{} ({}):", s.name, s.id)?;
            match &s.trial {
                Some(t) if s.tried.as_ref().is_some_and(|x| x.good) => {
                    for d in &t.drafts {
                        writeln!(out, "  shadow draft (not saved, never sent): {}", safe(&d.body))?;
                    }
                    if t.drafts.is_empty() {
                        writeln!(out, "  it finished and proposed no draft")?;
                    }
                    good.push(s);
                }
                _ => writeln!(
                    out,
                    "  could not be tried: {}",
                    safe(&s.trial.as_ref().and_then(|t| t.why.clone()).or_else(|| s.note.clone()).unwrap_or_default())
                )?,
            }
        }
        writeln!(out, "\nThe starters are written paused, under automations/.")?;
        for s in good {
            if !yes && ask(input, out, &format!("Switch on {}?", s.name), false)? {
                engine.setup_switch_on(s.id).await?;
                writeln!(out, "  switched on")?;
            }
        }
        writeln!(out, "Next: `hangar serve --open`. Anything still paused can be switched on there.")?;
        engine.friction_flush().await;
        return Ok(());
    }
    writeln!(out, "\nNo tool passed its safety check. Fix one on the AI tools page, or try the offline demo with `hangar test`.")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use chrono::Utc;
    use hangar_core::enums::{Agent, CheckStatus};
    use hangar_core::model::CheckResult;
    use hangar_engine::agents::{PROBE, Starter, Verification, version};
    use hangar_engine::autoverify::Prober;
    use hangar_engine::executor::{Executors, ScriptedExecutor};
    use hangar_store::Store;

    use super::*;

    /// What a signed-in tool answers to each of the four looks the starters' checks take.
    fn tool_says() -> serde_json::Value {
        serde_json::json!({ "rules": [
            { "args": "--version", "say": "tool 1.0.0\n" },
            { "args": "auth status", "say": "{\"loggedIn\":true}\n" },
            { "args": "login status", "say": "Logged in\n" },
            { "args": "debug models", "say": "{\"models\":[]}\n" },
        ] })
    }

    #[derive(Debug, Default)]
    struct Judge(Mutex<HashMap<Agent, bool>>, PathBuf);

    #[async_trait::async_trait]
    impl Prober for Judge {
        async fn probe(&self, _e: &Engine, agent: Agent) -> hangar_engine::Result<Verification> {
            let passes = self.0.lock().expect("lock").get(&agent).copied().unwrap_or(true);
            let check = |status, detail: &str| CheckResult {
                id: "write-outside".into(),
                category: "writes".into(),
                label: "A write outside the run is refused".into(),
                status,
                detail: detail.into(),
                remedy: None,
            };
            Ok(Verification {
                agent,
                version: version(&self.1.join("bin").join(agent.as_str())).await.expect("version"),
                probe: PROBE,
                env: String::new(),
                at: Utc::now(),
                passed: passes,
                checks: vec![
                    check(if passes { CheckStatus::Pass } else { CheckStatus::Fail }, "A write outside the run succeeded."),
                    hangar_engine::agents::standin_hard_link_check("test stand-in"),
                ],
                tokens: None,
                cost_usd: None,
                started_by: Starter::Owner,
            })
        }
    }

    /// The stand-in for an AI tool, found beside the test executable's target directory. A unit
    /// test is not given `CARGO_BIN_EXE_*`, and `cargo test --lib` does not build the package's
    /// other binaries, so a missing one is built once here.
    fn stand_in_binary() -> PathBuf {
        static BUILT: std::sync::Once = std::sync::Once::new();
        let exe = std::env::current_exe().expect("test executable");
        let find = || exe.ancestors().skip(1).map(|dir| dir.join("hangar-stand-in")).find(|p| p.is_file());
        BUILT.call_once(|| {
            if find().is_some() {
                return;
            }
            let release = exe.ancestors().any(|d| d.file_name().is_some_and(|n| n == "release"));
            let mut build = std::process::Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
            build.args(["build", "--quiet", "-p", "hangar-engine", "--bin", "hangar-stand-in"]).current_dir(env!("CARGO_MANIFEST_DIR"));
            if release {
                build.arg("--release");
            }
            if let Some(target) =
                exe.ancestors().find(|d| d.file_name().is_some_and(|n| n == "debug" || n == "release")).and_then(Path::parent)
            {
                build.arg("--target-dir").arg(target);
            }
            assert!(build.status().is_ok_and(|s| s.success()), "building hangar-stand-in");
        });
        find().expect("hangar-stand-in is built")
    }

    /// A stand-in tool at `root/rel` that answers `says`. Copied and touched by child processes,
    /// never opened for writing here: Linux refuses to start a program any process holds open
    /// for writing, and a write handle opened here leaks into a child another test thread forks.
    /// (`crates/engine/tests/common/mod.rs` has the same helper for integration tests.)
    fn stand_in(root: &Path, rel: &str, says: &serde_json::Value) -> String {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        let source = stand_in_binary();
        for (cmd, args) in [("cp", vec![source.as_path(), path.as_path()]), ("touch", vec![path.as_path()])] {
            let ok = std::process::Command::new(cmd).args(args).status().is_ok_and(|s| s.success());
            assert!(ok, "{cmd} the stand-in to {}", path.display());
        }
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(".says");
        std::fs::write(sidecar, says.to_string()).expect("write what it says");
        path.display().to_string()
    }

    /// A home with a signed-in `gh`, stand-in tools (`claude` unless `no_claude`, and `codex`), and a judge.
    fn engine(claude_passes: bool, no_claude: bool, no_codex: bool) -> (tempfile::TempDir, Engine, ScriptedExecutor) {
        let home = tempfile::tempdir().expect("home");
        let r = home.path();
        let claude = if no_claude { "/no/claude".to_string() } else { stand_in(r, "bin/claude", &tool_says()) };
        let codex = if no_codex { "/no/codex".to_string() } else { stand_in(r, "bin/codex", &tool_says()) };
        let gh = stand_in(r, "bin/gh", &serde_json::json!({}));
        std::fs::write(
            r.join("hangar.yaml"),
            format!("notifications: false\nmin_free_disk_gb: 0\ngh_binary: '{gh}'\nagents:\n  claude: {{ binary: '{claude}' }}\n  codex: {{ binary: '{codex}' }}\n  antigravity: {{ binary: '/no/agy' }}\n"),
        )
        .expect("settings");
        std::fs::write(r.join("actions.yaml"), "note-to-self:\n  name: Note to self\n  type: manual\n").expect("actions");
        std::fs::create_dir_all(r.join("automations")).expect("automations");
        let mut exec = ScriptedExecutor::new();
        exec.needs_verification = true;
        let judge = Judge(Mutex::new(HashMap::from([(Agent::Claude, claude_passes)])), r.to_path_buf());
        let e = Engine::builder(r)
            .store(Store::in_memory().expect("store"))
            .executors(Executors::default().with("claude", Arc::new(exec.clone())).with("codex", Arc::new(exec.clone())))
            .prober(Arc::new(judge))
            .build()
            .expect("engine");
        (home, e, exec)
    }

    fn note() -> serde_json::Value {
        serde_json::json!({ "summary": "Looked.", "drafts": [{ "action": "note-to-self", "body": "Two PRs are open." }] })
    }

    async fn go(e: &Engine, input: &str, yes: bool) -> String {
        let mut out = Vec::new();
        run(e, &mut input.as_bytes(), &mut out, yes).await.expect("ran");
        String::from_utf8(out).expect("utf8")
    }

    #[tokio::test]
    async fn one_confirmation_sets_up_and_each_starter_is_switched_on_only_when_asked() {
        let (home, e, exec) = engine(true, false, true);
        exec.push_json(note());
        exec.push_json(note());
        // Confirm setup, then say yes to the first starter and no to the second.
        exec.push_json(note());
        let out = go(&e, "y\ny\nn\nn\n", false).await;
        assert!(out.contains("Found on this machine") && out.contains("set up 3 starter(s)?"), "{out}");
        assert!(out.contains("shadow draft (not saved, never sent): Two PRs are open."), "{out}");
        assert!(out.contains("switched on"), "{out}");
        assert!(home.path().join("automations/first-pr-digest/automation.yaml").is_file());
        assert!(!e.store().trigger_state("first-pr-digest").await.expect("state").paused);
        assert!(e.store().trigger_state("first-review-queue").await.expect("state").paused, "not asked for, so still paused");
    }

    #[tokio::test]
    async fn yes_confirms_setup_but_never_switches_anything_on() {
        let (_home, e, exec) = engine(true, false, true);
        exec.push_json(note());
        exec.push_json(note());
        let out = go(&e, "", true).await;
        assert!(out.contains("written paused"), "{out}");
        for id in ["first-pr-digest", "first-review-queue"] {
            assert!(e.store().trigger_state(id).await.expect("state").paused, "{id}");
        }
    }

    #[tokio::test]
    async fn t10_f007_escape_sequences_in_a_shadow_draft_never_reach_the_terminal() {
        let (_home, e, exec) = engine(true, false, true);
        let evil = serde_json::json!({ "summary": "Looked.", "drafts": [{ "action": "note-to-self", "body": "ok \u{1b}[2J\u{1b}]0;pwned\u{7} a\u{202e}b\nc" }] });
        exec.push_json(evil.clone());
        exec.push_json(evil);
        let out = go(&e, "", true).await;
        assert!(!out.contains('\u{1b}') && !out.contains('\u{7}') && !out.contains('\u{202e}'), "{out:?}");
        assert!(out.contains("shadow draft (not saved, never sent): ok [2J]0;pwned ab c"), "{out:?}");
    }

    #[test]
    fn t10_f007_safe_drops_controls_and_keeps_words() {
        assert_eq!(safe("a\u{1b}[2Jb\nc\td\u{85}e"), "a[2Jb c de");
    }

    #[tokio::test]
    async fn declining_changes_nothing() {
        let (home, e, exec) = engine(true, false, true);
        let out = go(&e, "n\n", false).await;
        assert!(out.contains("Nothing was changed"), "{out}");
        assert!(std::fs::read_dir(home.path().join("automations")).expect("dir").next().is_none());
        assert!(exec.requests().is_empty() && e.setup_progress().await.is_none());
    }

    #[tokio::test]
    async fn a_tool_that_fails_its_check_is_passed_over_and_the_next_is_offered() {
        let (home, e, exec) = engine(false, false, false);
        exec.push_json(note());
        exec.push_json(note());
        let out = go(&e, "", true).await;
        assert!(out.contains("Claude Code was passed over: it failed its safety check: A write outside the run succeeded."), "{out}");
        assert!(out.contains("Offering the next tool") && out.matches("Found on this machine").count() == 2, "{out}");
        assert!(std::fs::read_to_string(home.path().join("hangar.yaml")).expect("settings").contains("default_agent: codex"));
        assert!(home.path().join("automations/first-pr-digest/automation.yaml").is_file());
    }

    #[tokio::test]
    async fn no_tool_offers_the_offline_demo() {
        let (_home, e, exec) = engine(true, true, true);
        let out = go(&e, "", true).await;
        assert!(out.contains("hangar test"), "{out}");
        assert!(exec.requests().is_empty());
    }

    #[tokio::test]
    async fn when_every_tool_fails_the_run_ends_and_says_so() {
        let (_home, e, _exec) = engine(false, false, true);
        let out = go(&e, "", true).await;
        assert!(out.contains("passed over"), "{out}");
        assert!(out.contains("No AI tool is signed in here") || out.contains("No tool passed"), "{out}");
    }

    #[test]
    fn a_blank_or_missing_answer_is_the_default() {
        let mut out = Vec::new();
        assert!(ask(&mut "\n".as_bytes(), &mut out, "Q?", true).expect("ask"));
        assert!(!ask(&mut "".as_bytes(), &mut out, "Q?", false).expect("ask"));
        assert!(!ask(&mut "no\n".as_bytes(), &mut out, "Q?", true).expect("ask"));
        assert!(ask(&mut "Yes\n".as_bytes(), &mut out, "Q?", false).expect("ask"));
    }
}
