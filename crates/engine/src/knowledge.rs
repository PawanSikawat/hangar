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

/// The most files a folder version looks at (beyond that it is "large").
const VERSION_FILE_LIMIT: usize = 20_000;

/// A pack's version: each path source's (the git commit, or a hash of the
/// folder's file names, sizes and times), joined. `None` for URL-only packs.
/// Cheap enough to take at the start of every run.
pub async fn version(k: &Knowledge) -> Option<String> {
    let mut parts = Vec::new();
    for s in &k.spec.sources {
        let Some(p) = s.path() else { continue };
        let dir = hangar_core::paths::resolve(p, &k.dir);
        let part = match s {
            SourceSpec::Git { .. } => git_head(&dir).await.or_else(|| folder_hash(&dir)),
            _ => folder_hash(&dir),
        };
        parts.push(part.unwrap_or_else(|| "missing".into()));
    }
    match parts.len() {
        0 => None,
        1 => parts.pop(),
        _ => Some(fnv(&parts.join("+"))[..12].to_string()),
    }
}

async fn git_head(dir: &Path) -> Option<String> {
    let spec = process::Spec {
        program: "git".into(),
        args: ["-C", &dir.display().to_string(), "rev-parse", "--short=12", "HEAD"].iter().map(|s| (*s).to_string()).collect(),
        cwd: None,
        env: Default::default(),
        stdin: None,
        timeout: Duration::from_secs(10),
    };
    let out = process::run(spec, None).await.ok().filter(|o| o.success())?;
    let head = out.stdout.trim().to_string();
    (!head.is_empty()).then_some(head)
}

/// A hash of every file's relative path, size and modification time.
fn folder_hash(dir: &Path) -> Option<String> {
    if !dir.exists() {
        return None;
    }
    let mut entries = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                if path.file_name().is_some_and(|n| n == ".git") {
                    continue;
                }
                stack.push(path);
            } else {
                let rel = path.strip_prefix(dir).map(|r| r.display().to_string()).unwrap_or_default();
                let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                entries.push(format!("{rel}\t{}\t{mtime}", meta.len()));
                if entries.len() > VERSION_FILE_LIMIT {
                    return Some(format!("large-{}", &fnv(&entries.join("\n"))[..8]));
                }
            }
        }
    }
    entries.sort();
    Some(fnv(&entries.join("\n"))[..12].to_string())
}

fn fnv(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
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

    #[tokio::test]
    async fn folder_versions_change_with_the_files_and_url_packs_have_none() {
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::write(t.path().join("a.md"), "one").expect("write");
        let k = pack(t.path(), vec![SourceSpec::Dir { path: t.path().display().to_string() }]);
        let v1 = version(&k).await.expect("a version");
        assert_eq!(version(&k).await.as_deref(), Some(v1.as_str()), "stable");
        std::fs::write(t.path().join("b.md"), "two").expect("write");
        assert_ne!(version(&k).await.expect("a version"), v1);
        let url = pack(t.path(), vec![SourceSpec::Url { url: "https://x.org".into() }]);
        assert_eq!(version(&url).await, None);
    }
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
