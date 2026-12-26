//! The starter home `hangar init` writes: generic examples of every kind of
//! definition, so a new home loads cleanly and shows the whole flow.

use std::path::Path;

macro_rules! starter_files {
    ($($path:literal),+ $(,)?) => {
        &[$(($path, include_str!(concat!("../starter/", $path)))),+]
    };
}

/// `(relative path, contents)` of every starter file.
pub const FILES: &[(&str, &str)] = starter_files![
    "hangar.yaml",
    "connectors.yaml",
    "actions.yaml",
    "guidelines/public-voice.md",
    "skills/summarize-thread/SKILL.md",
    "knowledge/example-notes/knowledge.yaml",
    "knowledge/example-notes/notes/README.md",
    "automations/example-script/automation.yaml",
    "automations/example-script/run.sh",
    "automations/example-review/automation.yaml",
    "automations/example-review/guidelines/review-tone.md",
    "automations/hangar-tour/automation.yaml",
    "automations/hangar-tour/guidelines/tour-style.md",
];

/// Write every starter file that does not exist yet. Returns what was written.
pub fn write(home: &Path) -> std::io::Result<Vec<String>> {
    let mut written = Vec::new();
    for (rel, text) in FILES {
        let path = home.join(rel);
        if path.exists() {
            continue;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, text)?;
        written.push((*rel).to_string());
    }
    if hangar_core::layout::write_gitignore(home)? {
        written.push(".gitignore".to_string());
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hangar_engine::Engine;
    use hangar_engine::runner::StartRun;

    #[test]
    fn the_github_comment_contract_hint_matches_a_target_gh_accepts() {
        let text = FILES.iter().find(|(rel, _)| *rel == "actions.yaml").expect("actions.yaml").1;
        let hint = text.lines().find(|l| l.contains("#   targets:")).expect("a commented targets hint");
        let pattern = hint.split_once('[').and_then(|(_, r)| r.split_once(']')).expect("a list").0.trim().trim_matches('"');
        let contract = hangar_core::contract::ContractSpec { targets: vec![pattern.to_string()], ..Default::default() };
        let draft = |target| hangar_core::contract::DraftText { automation: "a", target: Some(target), body: "x", ..Default::default() };
        // `gh pr comment` takes a number, a URL or a branch, not `owner/repo#7`.
        assert!(contract.violations(&draft("https://github.com/your-org/your-repo/pull/7")).is_empty());
        assert!(!contract.violations(&draft("your-org/your-repo#7")).is_empty());
    }

    #[test]
    fn writing_twice_keeps_existing_files() {
        let t = tempfile::tempdir().expect("tempdir");
        assert_eq!(write(t.path()).expect("writes").len(), FILES.len() + 1, "the starter files and the .gitignore");
        std::fs::write(t.path().join("hangar.yaml"), "tick_secs: 30\n").expect("edit");
        assert!(write(t.path()).expect("writes").is_empty());
        assert_eq!(std::fs::read_to_string(t.path().join("hangar.yaml")).expect("read"), "tick_secs: 30\n");
    }

    /// Runs `git` in `dir`; the repository is the home an owner keeps in git (README).
    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git").args(args).current_dir(dir).output().expect("git runs");
        String::from_utf8(out.stdout).expect("utf8")
    }

    #[test]
    fn t10_f004_a_fresh_home_keeps_its_runtime_folders_out_of_git() {
        let t = tempfile::tempdir().expect("tempdir");
        write(t.path()).expect("writes");
        for dir in ["state", "runs", "live", "exports"] {
            std::fs::create_dir_all(t.path().join(dir)).expect("dir");
            std::fs::write(t.path().join(dir).join("secret"), "token").expect("file");
        }
        git(t.path(), &["init", "-q"]);
        git(t.path(), &["add", "-A"]);
        let staged = git(t.path(), &["ls-files"]);
        assert!(!staged.contains("secret") && staged.contains("hangar.yaml"), "{staged}");
    }

    #[test]
    fn t10_f004_an_owners_own_gitignore_is_kept_and_a_serving_home_gets_one() {
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::write(t.path().join(".gitignore"), "mine\n").expect("own");
        write(t.path()).expect("writes");
        assert_eq!(std::fs::read_to_string(t.path().join(".gitignore")).expect("read"), "mine\n");
        let served = tempfile::tempdir().expect("tempdir");
        Engine::builder(served.path()).build().expect("engine");
        assert_eq!(std::fs::read_to_string(served.path().join(".gitignore")).expect("read"), hangar_core::layout::GITIGNORE_TEXT);
        assert!(hangar_core::layout::RUNTIME_DIRS.contains(&"live"));
    }

    #[test]
    fn the_starter_home_loads_without_problems() {
        let t = tempfile::tempdir().expect("tempdir");
        write(t.path()).expect("writes");
        let reg = hangar_core::Registry::load(t.path());
        assert!(reg.problems.is_empty(), "{:#?}", reg.problems);
        assert_eq!(reg.automations.len(), 3);
        let review = reg.resolve("example-review").expect("resolves");
        assert!(review.missing.is_empty());
        assert_eq!(review.guidelines.len(), 2);
        let served: Vec<String> = review
            .automation
            .spec
            .capabilities
            .tools
            .iter()
            .filter_map(|t| t.hangar())
            .flat_map(|h| h.commands.iter().map(|c| h.tool_name(c)))
            .collect();
        assert_eq!(served, ["gh_pr_view", "gh_pr_diff"], "the review reads PRs through gh run by Hangar, never with gh's token");
        // The tour reads the home itself, through grants relative to its folder.
        let tour = reg.resolve("hangar-tour").expect("resolves");
        assert!(tour.missing.is_empty());
        let grants = hangar_engine::confinement::grants(&tour, &[]);
        assert!(grants.read_only().any(|p| p.ends_with("skills")), "{:?}", grants.dirs);
        assert_eq!(grants.writable().count(), 0, "the tour only reads");
        for a in reg.automations.values() {
            assert!(a.spec.lifecycle.is_some(), "{} describes its lifecycle", a.id);
            // Drafts only for its own actions (#23): Health has nothing to warn about.
            let check = hangar_engine::health::scope_check(&a.spec.permissions, &reg);
            assert_eq!(check.status, hangar_core::enums::CheckStatus::Pass, "{}: {}", a.id, check.detail);
        }
    }

    #[tokio::test]
    async fn the_example_script_runs_end_to_end_offline() {
        let t = tempfile::tempdir().expect("tempdir");
        write(t.path()).expect("writes");
        std::fs::write(t.path().join("hangar.yaml"), "notifications: false\n").expect("settings");
        let engine = Engine::builder(t.path()).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        let run = engine.start_run("example-script", StartRun::manual(Default::default())).await.expect("starts");
        let run = loop {
            let r = engine.store().get_run(&run.id).await.expect("run");
            if r.status.is_terminal() && !engine.is_active(&r.id) {
                break r;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        assert_eq!(run.status, hangar_core::enums::RunStatus::Succeeded, "{:?}", run.error);
        assert_eq!(run.summary, Some(hangar_core::outside::Outside::new("Looked at hangar. Everything is in order.".to_string())));
        assert_eq!(run.closure, hangar_core::enums::Closure::ClosedWithOpenItems);
        let drafts = engine.store().list_drafts(Default::default()).await.expect("drafts");
        assert_eq!(drafts[0].status, hangar_core::enums::DraftStatus::Pending);
        assert_eq!(drafts[0].policy, hangar_core::enums::Policy::Approve, "its permissions name the action it drafts");
    }
}
