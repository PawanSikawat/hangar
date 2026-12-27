//! Processes a run left alive when it ended (#40 Z3-F01).
//!
//! A run's processes are killed by their process group when the tool exits, but a helper that
//! called `setsid` is in no group of Hangar's, and it can keep changing the run's workspace
//! while Hangar settles it. So before a workspace is settled, [`sweep_run`] finds what is still
//! running for the run and kills it, and says what it could not stop: the caller then refuses to
//! settle. A process belongs to the run when
//!
//! - its environment carries `HANGAR_RUN_ID=<the run's id>` (set on every process the run starts,
//!   inherited by what they start, as long as nothing clears it), or
//! - its working directory is inside the run's workspace and it started after the run did (a
//!   shell the owner opened there earlier is not the run's).
//!
//! Neither is complete (a process can clear its environment and `chdir` away), which is why
//! settling does not rely on this alone: every step of it works through open directories and never
//! follows a link ([`crate::tree`]).

use std::path::Path;
use std::time::Duration;

use crate::process::{kill_pid, start_time};
use crate::proctable::{Proc, Procs};

/// The environment variable that names the run a process belongs to.
pub const RUN_ENV: &str = "HANGAR_RUN_ID";

/// What a sweep found and did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Survivors {
    /// Processes that were still running and were killed.
    pub killed: Vec<u32>,
    /// Processes still running after the sweep: the workspace must not be settled.
    pub remaining: Vec<u32>,
    /// Neither `/proc` nor `ps` and `lsof` could be asked, so the sweep did not look everywhere.
    pub blind: bool,
    /// Processes of this user that began after the run and whose environment and working folder `/proc` refuses to
    /// show (one that keeps itself private, like an `ssh-agent`), seen in any round. Nothing ties them to the run, so
    /// they are recorded, not counted as the run's or as blindness (#88 review confine-3).
    pub hidden: Vec<u32>,
}

impl Survivors {
    /// What to tell the owner, or `None` when nothing was running.
    pub fn describe(&self) -> Option<String> {
        if self.killed.is_empty() && self.remaining.is_empty() {
            return None;
        }
        let pids = |p: &[u32]| p.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
        let mut text = format!(
            "{} process(es) of the run were still running after it ended (they had left its process group) and were stopped before its workspace was settled (pid {}).",
            self.killed.len(),
            pids(&self.killed)
        );
        if !self.remaining.is_empty() {
            text.push_str(&format!(
                " Process(es) {} could not be stopped, so the workspace stays in `live/` and is not settled: stop them yourself; Hangar settles it when none is left.",
                pids(&self.remaining)
            ));
        }
        Some(text)
    }

    /// The workspace must not be settled: something of the run is still running.
    pub fn refuses_settling(&self) -> Option<std::io::Error> {
        (!self.remaining.is_empty()).then(|| {
            let pids: Vec<String> = self.remaining.iter().map(u32::to_string).collect();
            std::io::Error::other(format!("process(es) {} of the run are still running", pids.join(", ")))
        })
    }
}

/// What a sweep asks, how it stops a process, and how long it keeps trying.
struct Tools<'a> {
    procs: Procs<'a>,
    /// Stops one process (the system call; a test records or refuses).
    kill: fn(u32),
    /// Rounds of kill-and-look before what is left is reported.
    rounds: u32,
    pause: Duration,
}

impl Tools<'static> {
    const SYSTEM: Tools<'static> = Tools { procs: Procs::SYSTEM, kill: kill_pid, rounds: 30, pause: Duration::from_millis(100) };
}

/// Whether a sweep can look everywhere on this machine: the processes with their environments and their working
/// folders. Health says what is missing when it cannot (#88 T13-F008).
pub fn can_look() -> Result<(), String> {
    // Once it works it keeps working (the look runs `ps` and `lsof` where there is no `/proc`): a failure is asked again.
    static WORKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if WORKS.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    let result = look_problem(&Procs::SYSTEM);
    WORKS.store(result.is_ok(), std::sync::atomic::Ordering::Relaxed);
    result
}

fn look_problem(procs: &Procs<'_>) -> Result<(), String> {
    let linux = cfg!(target_os = "linux");
    let me = std::process::id();
    if procs.one(me).ok().flatten().is_none() {
        return Err(look_failure(linux, "which processes run", "ps"));
    }
    if procs.marked("HANGAR_LOOK_CHECK=1").is_none() {
        return Err(look_failure(linux, "the environment of processes", "ps"));
    }
    if procs.cwds().is_none() {
        return Err(look_failure(linux, "the working folders of processes", "lsof"));
    }
    Ok(())
}

/// What Health says when the look failed, in this platform's words: Linux reads `/proc` and falls back to the
/// `procps` and `lsof` packages; macOS has only the programs (#88 mcr-9).
fn look_failure(linux: bool, what: &str, program: &str) -> String {
    if linux {
        let package = if program == "ps" { "procps" } else { "lsof" };
        format!("Hangar cannot read {what} here (`/proc` is not readable and `{program}` is missing: install the `{package}` package)")
    } else {
        format!("Hangar cannot read {what} here (the `{program}` program did not answer)")
    }
}

/// Kill every process still running for the run `run_id` whose workspace is `live`; `since` is when
/// the run started (without it only the environment mark is used). Blocking: callers on async
/// workers run it with `spawn_blocking`.
pub fn sweep_run(run_id: &str, live: &Path, since: Option<chrono::DateTime<chrono::Utc>>) -> Survivors {
    sweep_with(&Tools::SYSTEM, run_id, live, since)
}

fn sweep_with(tools: &Tools<'_>, run_id: &str, live: &Path, since: Option<chrono::DateTime<chrono::Utc>>) -> Survivors {
    let mut out = Survivors::default();
    // A start a little before the run's own, so the second the run began in still counts.
    let since = since.map(|t| t.with_timezone(&chrono::Local).naive_local() - chrono::Duration::seconds(2));
    for round in 0..=tools.rounds {
        let Some((found, blind, hidden)) = find(tools, run_id, live, since) else {
            out.blind = true;
            return out;
        };
        out.blind |= blind;
        for pid in hidden {
            if !out.hidden.contains(&pid) {
                out.hidden.push(pid);
            }
        }
        if found.is_empty() {
            return out;
        }
        if round == tools.rounds {
            out.remaining = found;
            return out;
        }
        for pid in found {
            (tools.kill)(pid);
            if !out.killed.contains(&pid) {
                out.killed.push(pid);
            }
        }
        std::thread::sleep(tools.pause);
    }
    out
}

/// The run's processes running now, whether the working folders could not be asked, and the processes that could not be
/// looked into. `None` when the processes could not.
fn find(tools: &Tools<'_>, run_id: &str, live: &Path, since: Option<chrono::NaiveDateTime>) -> Option<(Vec<u32>, bool, Vec<u32>)> {
    let all = tools.procs.all().ok()?;
    let me = std::process::id();
    // The environment mark.
    let mut pids: Vec<u32> = tools.procs.marked(&format!("{RUN_ENV}={run_id}"))?;
    // The working directory: only for a run whose start is known, and only a process that began after it.
    let mut blind = false;
    let mut hidden = Vec::new();
    if let Some(since) = since {
        let started = |pid: u32| all.iter().find(|p: &&Proc| p.pid == pid).and_then(|p| start_time(&p.started));
        let real = std::fs::canonicalize(live).unwrap_or_else(|_| live.to_path_buf());
        match tools.procs.cwds() {
            Some(cwds) => pids.extend(
                cwds.into_iter()
                    .filter(|(pid, cwd)| cwd.starts_with(&real) && started(*pid).is_some_and(|t| t >= since))
                    .map(|(pid, _)| pid),
            ),
            None => blind = true,
        }
        // A process of this user that began after the run and cannot be looked into is neither marked nor found by
        // folder: it is said, so its absence from what was stopped is not silent (#88 review confine-3).
        hidden = tools.procs.hidden().unwrap_or_default().into_iter().filter(|pid| started(*pid).is_some_and(|t| t >= since)).collect();
    }
    pids.retain(|p| *p > 1 && *p != me);
    pids.sort_unstable();
    pids.dedup();
    hidden.retain(|p| *p > 1 && *p != me && !pids.contains(p));
    Some((pids, blind, hidden))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    /// A helper that leaves its process group (`setsid`), goes to `cwd` and sleeps; `mark` is the
    /// run id put in its environment, or none.
    /// This test binary, as [`helper`] starts it and [`ready`] looks for it.
    fn exe() -> String {
        std::env::current_exe().expect("exe").display().to_string()
    }

    fn helper(cwd: &Path, mark: Option<&str>, clear_env: bool) -> Child {
        // It runs this test binary's `sleeper`: a program of ours, whose environment `ps` shows
        // (macOS hides it for Apple's own programs).
        let exe = exe();
        let mut c = Command::new("perl");
        c.args(["-e", "use POSIX; POSIX::setsid(); chdir shift @ARGV; exec @ARGV", &cwd.display().to_string()]);
        c.args([&exe, "survivors::tests::sleeper", "--exact", "--ignored"]);
        c.env("HANGAR_SURVIVORS_SLEEPER", "1");
        if clear_env {
            c.env_clear().env("HANGAR_SURVIVORS_SLEEPER", "1");
        }
        if let Some(id) = mark {
            c.env(RUN_ENV, id);
        }
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("perl starts")
    }

    /// Wait until the helper is the `sleeper` (it has done its `setsid` and `chdir`).
    fn ready(child: &Child) {
        let pid = child.id().to_string();
        let exe = exe();
        // A positive wait, with a hang guard: a loaded machine can take more than a few seconds to start the helper,
        // and a sweep before it is there finds nothing (seen on a CI runner). It waits for the sleeper itself, not the
        // perl that starts it (whose line names the sleeper too): while perl hands over, Linux shows no environment,
        // and a sweep then finds no mark.
        for _ in 0..60_000 {
            let out = Command::new("ps").args(["-o", "command=", "-p", &pid]).output().expect("ps");
            let line = String::from_utf8_lossy(&out.stdout);
            if line.trim_start().starts_with(&exe) && line.contains("survivors::tests::sleeper") {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the helper {pid} never started");
    }

    /// What [`helper`] runs: it sleeps for a minute, or is stopped first.
    #[test]
    #[ignore = "only runs as a helper of the sweep tests"]
    fn sleeper() {
        if std::env::var_os("HANGAR_SURVIVORS_SLEEPER").is_some() {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    /// A run id no other test process on this machine uses: a sweep looks at every process, so
    /// two test suites running at once (two worktrees, say) must not share marks (2026-12-21).
    fn unique(prefix: &str) -> String {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        format!("{prefix}-{}-{nanos}", std::process::id())
    }

    fn alive(pid: u32) -> bool {
        Command::new("kill").args(["-0", &pid.to_string()]).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    }

    fn since_a_minute_ago() -> Option<chrono::DateTime<chrono::Utc>> {
        Some(chrono::Utc::now() - chrono::Duration::seconds(60))
    }

    /// #40 Z3-F01: a helper that left the group is found by the run's mark in its environment, or by
    /// its working directory in the workspace, and killed; a process that is neither is left alone.
    #[test]
    fn a_helper_that_left_the_group_is_found_by_its_mark_or_its_directory_and_killed() {
        let t = tempfile::tempdir().expect("tempdir");
        let (r1, r2) = (unique("r1"), unique("r2"));
        let (live, elsewhere) = (t.path().join("live").join(&r1), t.path().join("elsewhere"));
        std::fs::create_dir_all(&live).expect("mkdir");
        std::fs::create_dir_all(&elsewhere).expect("mkdir");
        // Marked, working elsewhere, no start known: the mark alone.
        let mut marked = helper(&elsewhere, Some(&r1), false);
        // In the workspace without a mark (the environment cleared).
        let mut inside = helper(&live, None, true);
        // Another run's mark, elsewhere, and a bystander: both stay.
        let mut other_run = helper(&elsewhere, Some(&r2), false);
        let mut bystander = helper(&elsewhere, None, false);
        for c in [&marked, &inside, &other_run, &bystander] {
            ready(c);
        }
        let (m, i, o, b) = (marked.id(), inside.id(), other_run.id(), bystander.id());
        let got = sweep_with(&Tools::SYSTEM, &r1, &live, since_a_minute_ago());
        assert!(got.killed.contains(&m) && got.killed.contains(&i), "{got:?}");
        assert!(!got.killed.contains(&o) && !got.killed.contains(&b), "{got:?}");
        assert!(got.remaining.is_empty() && !got.blind, "{got:?}");
        marked.wait().expect("reaped");
        inside.wait().expect("reaped");
        assert!(alive(o) && alive(b), "what is not the run's is not touched");
        other_run.kill().expect("stops");
        bystander.kill().expect("stops");
        other_run.wait().expect("reaped");
        bystander.wait().expect("reaped");
        // Without a start time the directory is not used: a shell the owner opened there is safe.
        let mut shell = helper(&live, None, true);
        ready(&shell);
        let got = sweep_with(&Tools::SYSTEM, &r1, &live, None);
        assert!(got.killed.is_empty() && got.remaining.is_empty(), "{got:?}");
        // Nor one that started before the run did.
        let got = sweep_with(&Tools::SYSTEM, &r1, &live, Some(chrono::Utc::now() + chrono::Duration::seconds(3600)));
        assert!(got.killed.is_empty(), "{got:?}");
        assert!(alive(shell.id()));
        shell.kill().expect("stops");
        shell.wait().expect("reaped");
        // Nothing running for a run: nothing done.
        assert_eq!(sweep_with(&Tools::SYSTEM, &r1, &live, since_a_minute_ago()), Survivors::default());
    }

    /// #40 Z3-F01: what cannot be stopped is reported, never ignored; a sweep that cannot look says so.
    #[test]
    fn what_cannot_be_stopped_is_reported_and_a_sweep_that_cannot_look_says_so() {
        let t = tempfile::tempdir().expect("tempdir");
        let r9 = unique("r9");
        let live = t.path().join("live").join(&r9);
        std::fs::create_dir_all(&live).expect("mkdir");
        let mut stubborn = helper(&live, Some(&r9), false);
        ready(&stubborn);
        // A stop that does nothing: the process outlives every round.
        let tools = Tools { kill: |_| {}, rounds: 2, pause: Duration::from_millis(10), ..Tools::SYSTEM };
        let got = sweep_with(&tools, &r9, &live, None);
        assert_eq!(got.remaining, [stubborn.id()], "{got:?}");
        assert_eq!(got.killed, [stubborn.id()]);
        stubborn.kill().expect("stops");
        stubborn.wait().expect("reaped");
        // No `/proc` and a `ps` that cannot be run: blind, nothing claimed.
        let blind = Tools { procs: Procs { ps: "/no/such/ps", proc_root: None, ..Procs::SYSTEM }, ..Tools::SYSTEM };
        assert_eq!(sweep_with(&blind, &r9, &live, None), Survivors { blind: true, ..Survivors::default() });
        // No `/proc` and an `lsof` that cannot be run: the mark still works, and the sweep says it did not look at directories.
        let no_lsof = Tools { procs: Procs { lsof: "/no/such/lsof", proc_root: None, ..Procs::SYSTEM }, ..Tools::SYSTEM };
        let got = sweep_with(&no_lsof, &r9, &live, since_a_minute_ago());
        assert!(got.blind && got.remaining.is_empty(), "{got:?}");
    }

    static STOPPED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

    /// #88 R08-F001, T13-F008: on a host with no `ps`, `kill` or `lsof` (a minimal Linux image) the sweep reads the
    /// kernel's `/proc`, finds the run's processes by mark and by working folder, stops them by system call, and is
    /// not blind; a host that has neither says so, and Health says what to install.
    #[test]
    fn with_no_ps_or_lsof_the_sweep_reads_the_kernel_and_is_not_blind() {
        use crate::proctable::tests::{fake_proc, only};
        let d = tempfile::tempdir().expect("tempdir");
        let base = std::fs::canonicalize(d.path()).expect("real");
        let (live, elsewhere) = (base.join("live/r1"), base.join("elsewhere"));
        for p in [&live, &elsewhere] {
            std::fs::create_dir_all(p).expect("mkdir");
        }
        let root = base.join("proc");
        std::fs::create_dir_all(&root).expect("mkdir");
        // The boot a minute before "now", and starts a few ticks after it.
        let boot = u64::try_from(chrono::Utc::now().timestamp()).expect("positive") - 60;
        fake_proc(
            &root,
            boot,
            &[
                (501, "marked", 501, 100, &["HANGAR_RUN_ID=r1"], &elsewhere),
                (502, "inside", 502, 200, &[], &live),
                (503, "early", 503, 1, &[], &live),
                (504, "other", 504, 200, &["HANGAR_RUN_ID=r2"], &elsewhere),
            ],
        );
        let r = root.display().to_string();
        let tools =
            Tools { procs: only(&r), kill: |pid| STOPPED.lock().expect("lock").push(pid), rounds: 0, pause: Duration::from_millis(1) };
        // `since` is the boot plus 1.5 s: "early" (tick 1) began before the run, "inside" after it.
        let since =
            chrono::DateTime::from_timestamp(i64::try_from(boot).expect("fits") + 1, 0).map(|t| t + chrono::Duration::milliseconds(2500));
        let got = sweep_with(&tools, "r1", &live, since);
        assert!(!got.blind, "{got:?}");
        assert_eq!(got.remaining, [501, 502], "round 0 of 0 reports what it found without stopping it: {got:?}");
        let tools = Tools { rounds: 1, ..tools };
        let got = sweep_with(&tools, "r1", &live, since);
        assert_eq!(got.killed, [501, 502], "{got:?}");
        assert_eq!(*STOPPED.lock().expect("lock"), [501, 502], "stopped by the system call, not another run's or an early one");
        // A process of this user that began after the run and cannot be looked into (not dumpable) is named, and does
        // not make the sweep blind: nothing ties it to the run (#88 review confine-3).
        let me = rustix::process::getuid().as_raw();
        std::fs::write(root.join("502/status"), format!("State:\tS (sleeping)\nUid:\t{me}\t{me}\t{me}\t{me}\n")).expect("status");
        std::fs::remove_file(root.join("502/cwd")).expect("rm");
        std::fs::write(root.join("502/cwd"), "").expect("refused cwd");
        std::fs::remove_file(root.join("502/environ")).expect("rm");
        let got = sweep_with(&Tools { rounds: 0, ..tools }, "r1", &live, since);
        assert!(!got.blind && got.remaining == [501] && got.hidden == [502], "{got:?}");
        // One that began before the run is not named.
        let early = chrono::DateTime::from_timestamp(i64::try_from(boot).expect("fits") + 1, 0).map(|t| t + chrono::Duration::seconds(60));
        assert!(sweep_with(&Tools { rounds: 0, ..tools }, "r1", &live, early).hidden.is_empty());
        // Nothing to read at all: blind, never "nothing found".
        let nothing = Tools { procs: only("/nowhere/proc"), ..tools };
        assert!(sweep_with(&nothing, "r1", &live, since).blind);
        // What Health says: this process in a readable `/proc` is everything it needs.
        let me = std::process::id();
        fake_proc(&root, boot, &[(me, "test", me, 5, &[], &live)]);
        assert_eq!(look_problem(&only(&r)), Ok(()));
        let why = look_problem(&only("/nowhere/proc")).expect_err("nothing to read");
        assert_eq!(why.contains("/proc") && why.contains("procps"), cfg!(target_os = "linux"), "{why}");
        assert_eq!(why.contains("apt") || why.contains("package"), cfg!(target_os = "linux"), "no package advice on macOS: {why}");
        let no_lsof = Procs { lsof: "/no/such/lsof", proc_root: None, ..Procs::SYSTEM };
        assert!(look_problem(&no_lsof).expect_err("no working folders").contains("`lsof`"));
        // Each platform's words, whichever this is.
        let (linux, other) = (look_failure(true, "x", "ps"), look_failure(false, "x", "lsof"));
        assert!(linux.contains("`/proc`") && linux.contains("`procps`"), "{linux}");
        assert!(!other.contains("/proc") && !other.contains("package") && other.contains("`lsof`"), "{other}");
        assert_eq!(can_look().is_ok(), look_problem(&Procs::SYSTEM).is_ok());
    }

    #[test]
    fn what_the_owner_is_told_and_when_settling_is_refused() {
        assert_eq!((Survivors::default().describe(), Survivors::default().refuses_settling().is_none()), (None, true));
        let stopped = Survivors { killed: vec![41, 42], ..Survivors::default() };
        let text = stopped.describe().expect("said");
        assert!(text.starts_with("2 process(es)") && text.contains("41, 42") && !text.contains("could not be stopped"), "{text}");
        assert!(stopped.refuses_settling().is_none(), "stopped: settle goes on");
        let stuck = Survivors { killed: vec![41], remaining: vec![43], ..Survivors::default() };
        let text = stuck.describe().expect("said");
        assert!(text.contains("Process(es) 43 could not be stopped") && text.contains("stays in `live/`"), "{text}");
        assert!(stuck.refuses_settling().expect("refused").to_string().contains("43"));
    }
}
