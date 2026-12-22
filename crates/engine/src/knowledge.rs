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
///
/// `git pull` runs outside any sandbox, and a clone's own `.git/config` and
/// hooks can run programs. So a clone that an automation may write (inside, or
/// containing, a `write` grant) is never pulled: an agent could plant code
/// there that Hangar would then run as you.
pub async fn refresh(k: &Knowledge, writable: &[std::path::PathBuf]) -> Result<String, String> {
    let mut done = Vec::new();
    for s in &k.spec.sources {
        let SourceSpec::Git { path, pull: true } = s else { continue };
        let dir = hangar_core::paths::resolve(path, &k.dir);
        if !dir.join(".git").exists() {
            return Err(format!("{} is not a git clone", dir.display()));
        }
        if let Some(w) = writable.iter().find(|w| dir.starts_with(w) || w.starts_with(&dir)) {
            return Err(format!(
                "{} is not pulled: an automation may write {}, and git would run what is written into the clone's config or hooks. Pull it yourself, or drop that write grant.",
                dir.display(),
                w.display()
            ));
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

/// The clone's current commit, read from its files: running git here would
/// run whatever the clone's own config asks for.
async fn git_head(dir: &Path) -> Option<String> {
    let git = dir.join(".git");
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    let full = match head.strip_prefix("ref: ") {
        None => head.to_string(),
        Some(r) if r.starts_with("refs/") && !r.contains("..") => match std::fs::read_to_string(git.join(r)) {
            Ok(id) => id.trim().to_string(),
            Err(_) => std::fs::read_to_string(git.join("packed-refs"))
                .ok()?
                .lines()
                .find_map(|l| l.strip_suffix(r).map(|id| id.trim().to_string()))?,
        },
        Some(_) => return None,
    };
    let ok = full.len() >= 12 && full.chars().all(|c| c.is_ascii_hexdigit());
    ok.then(|| full[..12].to_string())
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
            // Editor and OS junk (and `.git`) is no part of what the pack holds.
            if hangar_core::registry::is_junk(&e.file_name()) {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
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
        clear_env: None,
        program: "git".into(),
        // No hooks, no fsmonitor, no `ext::` transport, no submodules.
        args: [
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "protocol.ext.allow=never",
            "-C",
            &dir.display().to_string(),
            "pull",
            "--ff-only",
            "--quiet",
            "--no-recurse-submodules",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect(),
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
                access: Default::default(),
                derive: None,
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
        assert!(refresh(&pack(t.path(), vec![SourceSpec::Git { path: p.clone(), pull: true }]), &[]).await.is_err());
        assert_eq!(refresh(&pack(t.path(), vec![SourceSpec::Dir { path: p.clone() }]), &[]).await, Ok("nothing to refresh".into()));
        std::fs::create_dir_all(t.path().join(".git/refs/heads")).expect("mkdir");
        let writable = [t.path().join("notes")];
        let refused = refresh(&pack(t.path(), vec![SourceSpec::Git { path: p, pull: true }]), &writable).await.expect_err("not pulled");
        assert!(refused.contains("is not pulled"), "{refused}");
    }

    #[tokio::test]
    async fn a_clone_is_pulled_with_hooks_off() {
        let t = tempfile::tempdir().expect("tempdir");
        let git = |dir: &Path, args: &[&str]| {
            let ok = std::process::Command::new("git").current_dir(dir).args(args).output().map(|o| o.status.success()).unwrap_or(false);
            assert!(ok, "git {args:?}");
        };
        let (origin, clone) = (t.path().join("origin"), t.path().join("clone"));
        std::fs::create_dir_all(&origin).expect("mkdir");
        git(&origin, &["init", "-q", "-b", "main"]);
        git(&origin, &["-c", "user.name=t", "-c", "user.email=t@example.org", "commit", "-q", "--allow-empty", "-m", "one"]);
        git(t.path(), &["clone", "-q", origin.to_str().expect("utf8"), "clone"]);
        // A hook planted in the clone must not run during the pull.
        std::fs::write(clone.join(".git/hooks/post-merge"), "#!/bin/sh\ntouch planted\n").expect("hook");
        std::process::Command::new("chmod")
            .args(["+x", clone.join(".git/hooks/post-merge").to_str().expect("utf8")])
            .status()
            .expect("chmod");
        git(&origin, &["-c", "user.name=t", "-c", "user.email=t@example.org", "commit", "-q", "--allow-empty", "-m", "two"]);
        let k = pack(t.path(), vec![SourceSpec::Git { path: clone.display().to_string(), pull: true }]);
        let out = refresh(&k, &[]).await.expect("pulls");
        assert!(out.contains("pulled"), "{out}");
        assert!(!clone.join("planted").exists(), "the clone's own hook did not run");
    }

    #[tokio::test]
    async fn the_commit_is_read_from_the_clone_without_running_git() {
        let t = tempfile::tempdir().expect("tempdir");
        let git = t.path().join(".git");
        std::fs::create_dir_all(git.join("refs/heads")).expect("mkdir");
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").expect("write");
        std::fs::write(git.join("refs/heads/main"), "0123456789abcdef0123456789abcdef01234567\n").expect("write");
        assert_eq!(git_head(t.path()).await.as_deref(), Some("0123456789ab"));
        std::fs::remove_file(git.join("refs/heads/main")).expect("rm");
        std::fs::write(git.join("packed-refs"), "# pack-refs\nfedcba9876543210fedcba9876543210fedcba98 refs/heads/main\n").expect("write");
        assert_eq!(git_head(t.path()).await.as_deref(), Some("fedcba987654"));
        std::fs::write(git.join("HEAD"), "ref: ../../etc/passwd\n").expect("write");
        assert_eq!(git_head(t.path()).await, None);
    }
}
