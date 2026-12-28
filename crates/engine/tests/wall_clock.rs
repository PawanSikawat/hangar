//! The engine reads time only through `Clock` (#66). This scans the engine's source for every
//! other way to read the wall clock or wait on real time, and fails on any not listed below with
//! its reason. A listed count that no longer matches fails too, so the list cannot go stale.

use std::path::Path;

/// What a line must not contain unless it is listed.
const PATTERNS: &[&str] = &["Utc::now", "Local::now", "Instant::now", "SystemTime::now", "tokio::time::", "thread::sleep", ".elapsed()"];

/// (file, how many lines, why those stay on the wall clock)
const ALLOWED: &[(&str, usize, &str)] = &[
    (
        "agents.rs",
        4,
        "the process-wide cache of failed `--version` looks, keyed by a binary's path and modified time: no engine owns it; the age of a leftover canary folder on disk (a file's own modified time against now, not a decision Hangar makes at a moment); and the deadline of the DNS lookup of Verify safety's loopback name, which runs on a real thread: real I/O",
    ),
    ("alerts.rs", 1, "the DNS lookup of an alert's host runs on a real thread: its deadline is real I/O"),
    ("alerts.rs", 1, "the age of a scratch file is the filesystem's modified time"),
    ("app.rs", 3, "the two-second limit on a `plutil` process reading a binary Info.plist is real time, not the engine's"),
    ("authority.rs", 10, "browser sessions and the one-time code are files read by `hangar open` and the server before any engine exists"),
    ("chat.rs", 3, "the chat stand-in's own long-poll pause, and the deadlines of real chat sockets"),
    ("evals.rs", 2, "a wake-or-poll fallback while waiting for a run's own task to end: it never decides anything by time"),
    ("friction.rs", 1, "`friction_flush` polls until the writer task has drained: real task progress, not a time rule"),
    (
        "hold.rs",
        1,
        "the moment a run's record of what to put back in git folders was written is compared with the disk's birth times of git folders (at startup it is the cutoff), so it is the disk's clock like `stopped_at`, never the engine's",
    ),
    (
        "hold.rs",
        1,
        "the pause before an operating-system lock held by another process (the gate of the look at git folders, the lock of a run's slot) is tried again also runs in real time: the lock is let go in real time whatever clock the engine reads; a test moves the engine's clock on instead",
    ),
    ("kindex.rs", 1, "the index walk compares a file's modified time with the filesystem's clock (the racy-timestamp rule)"),
    ("kindex.rs", 2, "the knowledge lookup server runs in its own process, with no engine and no clock"),
    (
        "knowledge.rs",
        5,
        "the limit on reading a pack folder's version on the blocking pool, on waiting for another look's read of it, and when that read is given up on: a stalled mount is real I/O, and the test moves a paused tokio clock",
    ),
    ("kremote.rs", 1, "the DNS lookup of a remote source's host runs on a real thread: its deadline is real I/O"),
    ("netcheck.rs", 1, "the DNS lookup of a granted host before a run runs on a real thread: its deadline is real I/O"),
    ("manifest.rs", 2, "the racy-timestamp rule compares against the filesystem's clock, and the retry waits for a real file to settle"),
    ("remote.rs", 1, "the silence deadline of a real chat socket"),
    ("windows.rs", 1, "the deadline of Hangar's own start of `cmd.exe` for Verify safety's Windows line: a real program's I/O"),
    (
        "runner.rs",
        1,
        "the moment the processes of a run were confirmed stopped is compared with the disk's birth times of git folders, which are the disk's clock, not the engine's",
    ),
    ("runner.rs", 3, "Stop waits on its own tasks leaving the table: a real poll, bounded by the caller's `wait`"),
];

/// The part of a source file before its test module, without comment lines.
fn production(src: &str) -> impl Iterator<Item = &str> {
    src.split("#[cfg(test)]").next().unwrap_or("").lines().filter(|l| !l.trim_start().starts_with("//"))
}

#[test]
fn the_engine_reads_time_only_through_the_clock() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found: Vec<(String, usize)> = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("src") {
        let path = entry.expect("entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        if !name.ends_with(".rs") || name == "clock.rs" || name == "quiet_tests.rs" || name == "away_tests.rs" {
            continue;
        }
        let src = std::fs::read_to_string(&path).expect("read");
        let n = production(&src).filter(|l| PATTERNS.iter().any(|p| l.contains(p))).count();
        if n > 0 {
            found.push((name, n));
        }
    }
    found.sort();
    let mut allowed: std::collections::BTreeMap<&str, usize> = Default::default();
    for (file, n, why) in ALLOWED {
        assert!(!why.is_empty());
        *allowed.entry(file).or_default() += n;
    }
    let want: Vec<(String, usize)> = allowed.into_iter().map(|(f, n)| (f.to_string(), n)).collect();
    assert_eq!(found, want, "a read of the wall clock outside `Clock`: use `self.inner.clock`, or list it here with its reason");
}
