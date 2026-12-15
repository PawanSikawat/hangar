//! Keeping knowledge packs fresh.

use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use hangar_core::registry::Knowledge;
use hangar_core::spec::knowledge::SourceSpec;
use hangar_store::KnowledgeState;

use crate::process;

/// How long one `git pull` may take.
const PULL_TIMEOUT: Duration = Duration::from_secs(180);

/// When a pack was last known fresh: the later of Hangar's own refresh and the
/// sources' own update times (a git clone's last fetch, a directory's mtime).
pub fn last_fresh(k: &Knowledge, state: &KnowledgeState) -> Option<DateTime<Utc>> {
    let from_sources = k.spec.sources.iter().filter_map(|s| source_time(k, s)).max();
    [state.refreshed_at, from_sources].into_iter().flatten().max()
}

fn source_time(k: &Knowledge, s: &SourceSpec) -> Option<DateTime<Utc>> {
    let path = hangar_core::paths::resolve(s.path()?, &k.dir);
    let probe = match s {
        SourceSpec::Git { .. } => [path.join(".git/FETCH_HEAD"), path.join(".git/HEAD")].into_iter().find(|p| p.exists())?,
        _ => path,
    };
    std::fs::metadata(probe).ok()?.modified().ok().map(DateTime::<Utc>::from)
}

/// Refresh every refreshable source. Returns a short report, or the first error.
pub async fn refresh(k: &Knowledge) -> Result<String, String> {
    let mut done = Vec::new();
    for s in &k.spec.sources {
        let SourceSpec::Git { path, pull: true } = s else { continue };
        let dir = hangar_core::paths::resolve(path, &k.dir);
        if !dir.join(".git").exists() {
            return Err(format!("{} is not a git clone", dir.display()));
        }
        let out = git_pull(&dir).await?;
        done.push(format!("{}: {}", dir.display(), out));
    }
    Ok(if done.is_empty() { "nothing to refresh".into() } else { done.join("; ") })
}

async fn git_pull(dir: &Path) -> Result<String, String> {
    let spec = process::Spec {
        program: "git".into(),
        args: ["-C", &dir.display().to_string(), "pull", "--ff-only", "--quiet"].iter().map(|s| (*s).to_string()).collect(),
        cwd: None,
        env: [("GIT_TERMINAL_PROMPT".to_string(), "0".to_string())].into(),
        stdin: None,
        timeout: PULL_TIMEOUT,
    };
    let out = process::run(spec, None).await.map_err(|e| format!("git: {e}"))?;
    if out.success() { Ok("pulled".into()) } else { Err(format!("git pull in {} failed: {}", dir.display(), out.summary())) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hangar_core::spec::KnowledgeSpec;

    fn pack(dir: &Path, sources: Vec<SourceSpec>) -> Knowledge {
        Knowledge {
            id: "k".into(),
            dir: dir.to_path_buf(),
            spec: KnowledgeSpec {
                name: "K".into(),
                description: String::new(),
                purpose: String::new(),
                sources,
                refresh: None,
                max_staleness_hours: None,
                trust: Default::default(),
                tags: vec![],
            },
        }
    }

    #[test]
    fn freshness_comes_from_sources_or_state() {
        let t = tempfile::tempdir().expect("tempdir");
        let k = pack(t.path(), vec![SourceSpec::Dir { path: t.path().display().to_string() }]);
        assert!(last_fresh(&k, &KnowledgeState::default()).is_some());
        let none = pack(t.path(), vec![SourceSpec::Url { url: "https://x".into() }]);
        assert!(last_fresh(&none, &KnowledgeState::default()).is_none());
        let later = Utc::now() + chrono::Duration::hours(1);
        assert_eq!(last_fresh(&none, &KnowledgeState { refreshed_at: Some(later), ..Default::default() }), Some(later));
    }

    #[tokio::test]
    async fn refreshing_a_non_clone_is_an_error_and_dirs_need_nothing() {
        let t = tempfile::tempdir().expect("tempdir");
        let p = t.path().display().to_string();
        assert!(refresh(&pack(t.path(), vec![SourceSpec::Git { path: p.clone(), pull: true }])).await.is_err());
        assert_eq!(refresh(&pack(t.path(), vec![SourceSpec::Dir { path: p }])).await, Ok("nothing to refresh".into()));
    }
}
