//! What the operating system says about running processes, without needing a helper program (#88 R08-F001, T13-F008).
//!
//! Hangar asks four things about processes: which exist and when each started (to record what it starts and to
//! tell a reused pid from the recorded one), which carry a run's mark in their environment, and where each one's
//! working directory is (the sweep for what a run left running, [`crate::survivors`]). On Linux the kernel answers all
//! four from `/proc`, so a host with no `ps` or `lsof` (a minimal container image) loses nothing. Elsewhere, and when
//! `/proc` is not readable, `ps` and `lsof` answer, and a question neither can answer is `None`, never an empty
//! answer: a sweep that could not look says so ([`crate::survivors::Survivors::blind`]).
//!
//! Every reader takes the places to look ([`Procs`]), so a test points them at a made-up `/proc` and at programs that
//! do not exist.

use std::path::{Path, PathBuf};
use std::process::Stdio;

/// A process: its group, and when the kernel says it started, as `ps` prints it (`lstart`, local time, whole seconds)
/// whichever way it was read, so the two sources compare and order the same way ([`crate::process::start_time`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Proc {
    pub(crate) pid: u32,
    pub(crate) pgid: u32,
    pub(crate) started: String,
}

/// Where to ask: the `/proc` folder (Linux), and the programs to fall back on.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Procs<'a> {
    pub(crate) ps: &'a str,
    pub(crate) lsof: &'a str,
    /// `None` where there is no `/proc` (macOS), or in a test that wants the programs.
    pub(crate) proc_root: Option<&'a str>,
}

impl Procs<'static> {
    pub(crate) const SYSTEM: Procs<'static> =
        Procs { ps: "ps", lsof: "lsof", proc_root: if cfg!(target_os = "linux") { Some("/proc") } else { None } };
}

impl Procs<'_> {
    /// The readable `/proc`: the folder, with the boot time its start times are counted from.
    fn kernel(&self) -> Option<(&Path, u64)> {
        let root = Path::new(self.proc_root?);
        let boot =
            std::fs::read_to_string(root.join("stat")).ok()?.lines().find_map(|l| l.strip_prefix("btime ")?.trim().parse::<u64>().ok())?;
        Some((root, boot))
    }

    /// Every process; `Err` when neither `/proc` nor `ps` could say.
    pub(crate) fn all(&self) -> Result<Vec<Proc>, ()> {
        if let Some((root, boot)) = self.kernel() {
            let found: Vec<Proc> = numbered(root).into_iter().filter_map(|pid| read_proc(root, boot, pid)).collect();
            if !found.is_empty() {
                return Ok(found);
            }
        }
        ps_lines(self.ps, &["-A", "-o", "pid=,pgid=,lstart="]).and_then(|a| if a.is_empty() { Err(()) } else { Ok(a) })
    }

    /// One process; `Ok(None)` when there is none, `Err` when it could not be asked.
    pub(crate) fn one(&self, pid: u32) -> Result<Option<Proc>, ()> {
        if let Some((root, boot)) = self.kernel() {
            return Ok(read_proc(root, boot, pid));
        }
        Ok(ps_lines(self.ps, &["-o", "pid=,pgid=,lstart=", "-p", &pid.to_string()])?.into_iter().find(|p| p.pid == pid))
    }

    /// The processes whose environment holds `mark` (`NAME=value`); `None` when it could not be asked. A process whose
    /// environment cannot be read (another user's) is not the run's: a run's processes are this user's.
    pub(crate) fn marked(&self, mark: &str) -> Option<Vec<u32>> {
        if let Some((root, _)) = self.kernel() {
            let wanted = mark.as_bytes();
            return Some(
                numbered(root)
                    .into_iter()
                    .filter(|pid| {
                        std::fs::read(root.join(pid.to_string()).join("environ"))
                            .is_ok_and(|e| e.split(|b| *b == 0).any(|var| var == wanted))
                    })
                    .collect(),
            );
        }
        // `ps` prints the environment after the command line.
        let env_flag = if cfg!(target_os = "macos") { "-Eww" } else { "eww" };
        let listing = std::process::Command::new(self.ps)
            .env("LC_ALL", "C")
            .args([env_flag, "-A", "-o", "pid=,command="])
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let mut pids = Vec::new();
        for line in String::from_utf8_lossy(&listing.stdout).lines() {
            let mut words = line.split_whitespace();
            let Some(pid) = words.next().and_then(|w| w.parse::<u32>().ok()) else { continue };
            if words.any(|w| w == mark) {
                pids.push(pid);
            }
        }
        Some(pids)
    }

    /// The processes of this user that `/proc` lists but whose working folder it refuses to show (one that made itself
    /// not dumpable): neither marked nor found by folder. A process that is ending (its folder gone, or a zombie by the
    /// second look) and another user's do not count. `None` where there is no readable `/proc` (`ps` and `lsof` have
    /// their own limits, which [`Procs::cwds`] reports as a whole).
    pub(crate) fn hidden(&self) -> Option<Vec<u32>> {
        let (root, _) = self.kernel()?;
        let me = rustix::process::getuid().as_raw();
        Some(
            numbered(root)
                .into_iter()
                .filter(|pid| {
                    let dir = root.join(pid.to_string());
                    // `status` stays readable for a process that is not dumpable; a missing one is gone.
                    let live = || std::fs::read_to_string(dir.join("status")).is_ok_and(|s| is_live_and_ours(&s, me));
                    // A `cwd` that is not there belongs to a process that is ending, not to one that hides it; the
                    // second look at `status` drops one that ended between the two reads.
                    live() && std::fs::read_link(dir.join("cwd")).is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound) && live()
                })
                .collect(),
        )
    }

    /// Every process's working directory; `None` when it could not be asked.
    pub(crate) fn cwds(&self) -> Option<Vec<(u32, PathBuf)>> {
        if let Some((root, _)) = self.kernel() {
            return Some(
                numbered(root)
                    .into_iter()
                    .filter_map(|pid| Some((pid, std::fs::read_link(root.join(pid.to_string()).join("cwd")).ok()?)))
                    .collect(),
            );
        }
        let out = std::process::Command::new(self.lsof)
            .args(["-w", "-n", "-a", "-d", "cwd", "-F", "pn"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let mut found = Vec::new();
        let mut pid = None;
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            match line.split_at_checked(1) {
                Some(("p", n)) => pid = n.parse::<u32>().ok(),
                Some(("n", path)) => found.extend(pid.map(|p| (p, PathBuf::from(path)))),
                _ => {}
            }
        }
        // `lsof` that printed nothing at all cannot see anything (not even this process's own).
        (!found.is_empty()).then_some(found)
    }
}

/// Whether a `/proc/<pid>/status` is of a process that has not ended (a zombie has no folder to show) and is `uid`'s.
fn is_live_and_ours(status: &str, uid: u32) -> bool {
    let field = |name: &str| status.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(':')).map(str::trim);
    let live = field("State").is_some_and(|s| !s.starts_with(['Z', 'X']));
    live && field("Uid").and_then(|u| u.split_whitespace().next()?.parse::<u32>().ok()) == Some(uid)
}

/// The pids in a `/proc` folder: its all-digit entries.
fn numbered(root: &Path) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    entries.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).collect()
}

/// One process from its `stat` file; `None` when it is gone (or the file is not what the kernel writes).
fn read_proc(root: &Path, boot: u64, pid: u32) -> Option<Proc> {
    let text = std::fs::read_to_string(root.join(pid.to_string()).join("stat")).ok()?;
    let (read_pid, pgid, ticks) = parse_stat(&text)?;
    (read_pid == pid).then(|| Proc { pid, pgid, started: lstart(boot, ticks, ticks_per_second()) })
}

/// `pid`, process group and start (in clock ticks after boot) from a `/proc/<pid>/stat` line:
/// `pid (command) state ppid pgrp session …`. The command is in parentheses and may hold spaces and parentheses
/// itself, so the fields are counted from the last `)`.
fn parse_stat(text: &str) -> Option<(u32, u32, u64)> {
    let (head, rest) = text.rsplit_once(')')?;
    let pid = head.split_once(" (")?.0.trim().parse().ok()?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // After the command: state(0) ppid(1) pgrp(2) … starttime(19).
    Some((pid, fields.get(2)?.parse().ok()?, fields.get(19)?.parse().ok()?))
}

fn ticks_per_second() -> u64 {
    rustix::param::clock_ticks_per_second().max(1)
}

/// A start `ticks` after the boot at `boot` (seconds since the epoch), as `ps` prints `lstart`.
fn lstart(boot: u64, ticks: u64, per_second: u64) -> String {
    let at = i64::try_from(boot.saturating_add(ticks / per_second.max(1))).unwrap_or(0);
    chrono::DateTime::from_timestamp(at, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%a %b %e %H:%M:%S %Y").to_string())
        .unwrap_or_default()
}

/// `ps` lines of `pid pgid lstart`, in the C locale.
pub(crate) fn ps_lines(ps: &str, args: &[&str]) -> Result<Vec<Proc>, ()> {
    let out = std::process::Command::new(ps).env("LC_ALL", "C").args(args).stderr(Stdio::null()).output().map_err(|_| ())?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (pid, pgid) = (f.next()?.parse().ok()?, f.next()?.parse().ok()?);
            let started = f.collect::<Vec<_>>().join(" ");
            (!started.is_empty()).then_some(Proc { pid, pgid, started })
        })
        .collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// One made-up process: `(pid, command, pgid, start ticks, environment, cwd)`.
    pub(crate) type Fake<'a> = (u32, &'a str, u32, u64, &'a [&'a str], &'a Path);

    /// A made-up `/proc`: `stat` with a boot time, and for each `(pid, command, pgid, start ticks, environment, cwd)` a
    /// process folder as the kernel lays it out.
    pub(crate) fn fake_proc(root: &Path, boot: u64, procs: &[Fake<'_>]) {
        std::fs::write(root.join("stat"), format!("cpu  1 2 3\nbtime {boot}\nprocesses 9\n")).expect("stat");
        for (pid, command, pgid, ticks, env, cwd) in procs {
            let dir = root.join(pid.to_string());
            std::fs::create_dir_all(&dir).expect("mkdir");
            // `S ppid pgrp session tty tpgid flags minflt cminflt majflt cmajflt utime stime cutime cstime priority nice
            // threads itrealvalue starttime …`
            let after = format!("S 1 {pgid} {pgid} 0 -1 4194560 1 0 0 0 1 1 0 0 20 0 1 0 {ticks} 4096 100");
            std::fs::write(dir.join("stat"), format!("{pid} ({command}) {after}\n")).expect("stat");
            let environ: Vec<u8> = env.iter().flat_map(|v| v.bytes().chain(std::iter::once(0))).collect();
            std::fs::write(dir.join("environ"), environ).expect("environ");
            std::os::unix::fs::symlink(cwd, dir.join("cwd")).expect("cwd");
        }
        // Entries of /proc that are not processes.
        std::fs::create_dir_all(root.join("sys")).expect("mkdir");
        std::fs::write(root.join("version"), "Linux").expect("version");
    }

    /// Programs that do not exist, so only `/proc` can answer.
    pub(crate) fn only<'a>(root: &'a str) -> Procs<'a> {
        Procs { ps: "/nowhere/ps", lsof: "/nowhere/lsof", proc_root: Some(root) }
    }

    #[test]
    fn a_stat_line_is_read_from_the_last_bracket_whatever_the_command_is() {
        let line = "4242 (a (b) c) S 1 4200 4200 0 -1 4194560 1 0 0 0 1 1 0 0 20 0 1 0 987654 4096 100 18446744073709551615\n";
        assert_eq!(parse_stat(line), Some((4242, 4200, 987_654)));
        for bad in ["", "no bracket", "1 (x) S 1", "x (y) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20", "1 (x S 1 1 1"] {
            assert_eq!(parse_stat(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_start_is_boot_plus_ticks_in_the_format_ps_prints() {
        // 2026-12-26 10:00:00 UTC boot, 90 seconds (9000 ticks at 100 a second) later.
        let boot = 1_798_279_200;
        let at = |t| crate::process::start_time(&lstart(boot, t, 100)).expect("parses as an lstart");
        assert_eq!((at(9_000) - at(0)).num_seconds(), 90);
        assert_eq!((at(9_099) - at(9_000)).num_seconds(), 0, "whole seconds, as `ps` prints them");
        assert_eq!(lstart(boot, 1, 0), lstart(boot, 1, 1), "no division by zero");
    }

    #[test]
    fn the_kernels_folders_answer_without_ps_or_lsof() {
        let d = tempfile::tempdir().expect("tempdir");
        let (work, elsewhere) = (d.path().join("work"), d.path().join("elsewhere"));
        for p in [&work, &elsewhere] {
            std::fs::create_dir_all(p).expect("mkdir");
        }
        let root = d.path().join("proc");
        std::fs::create_dir_all(&root).expect("mkdir");
        fake_proc(
            &root,
            1_798_279_200,
            &[
                (10, "sleep", 10, 100, &["PATH=/bin", "HANGAR_RUN_ID=r1"], &work),
                (11, "my cmd (x)", 10, 200, &["HANGAR_RUN_ID=r10"], &elsewhere),
                (12, "sh", 12, 300, &["HANGAR_RUN_ID=r1x", "A=B"], &elsewhere),
            ],
        );
        let r = root.display().to_string();
        let p = only(&r);
        let all = p.all().expect("read from /proc");
        assert_eq!(all.iter().map(|p| (p.pid, p.pgid)).collect::<std::collections::BTreeSet<_>>(), [(10, 10), (11, 10), (12, 12)].into());
        let one = p.one(11).expect("asked").expect("there");
        assert_eq!((one.pid, one.pgid), (11, 10));
        assert!(crate::process::start_time(&one.started) > crate::process::start_time(&p.one(10).expect("asked").expect("there").started));
        assert_eq!(p.one(99), Ok(None), "no folder: no process, and not a failure to ask");
        // An environment variable is matched whole: `r1` is not `r10` or `r1x`.
        assert_eq!(p.marked("HANGAR_RUN_ID=r1"), Some(vec![10]));
        let mut cwds = p.cwds().expect("read from /proc");
        cwds.sort();
        assert_eq!(cwds, [(10, work.clone()), (11, elsewhere.clone()), (12, elsewhere.clone())]);
        // A process that cannot be looked at (no cwd link, no environ: another user's) is left out, not a failure.
        std::fs::remove_file(root.join("12/cwd")).expect("rm");
        std::fs::remove_file(root.join("12/environ")).expect("rm");
        assert_eq!(p.cwds().expect("still answers").len(), 2);
        assert_eq!(p.marked("HANGAR_RUN_ID=r1"), Some(vec![10]));
        // With no readable `/proc`, and no program either, nothing is answered: never an empty answer.
        let none = only("/nowhere/proc");
        assert_eq!((none.all(), none.one(1), none.marked("A=B"), none.cwds()), (Err(()), Err(()), None, None));
    }

    /// #88 review confine-3: a process of this user whose working folder cannot be read (not dumpable) is named as
    /// hidden, and another user's, a finished one and a plain one are not.
    #[test]
    fn a_process_of_this_user_that_cannot_be_looked_into_is_named_hidden() {
        let d = tempfile::tempdir().expect("tempdir");
        let work = d.path().join("work");
        std::fs::create_dir_all(&work).expect("mkdir");
        let root = d.path().join("proc");
        std::fs::create_dir_all(&root).expect("mkdir");
        fake_proc(
            &root,
            1_798_279_200,
            &[
                (20, "plain", 20, 100, &[], &work),
                (21, "hidden", 21, 100, &[], &work),
                (22, "theirs", 22, 100, &[], &work),
                (23, "zombie", 23, 100, &[], &work),
            ],
        );
        let status = |pid: u32, uid: u32, state: char| {
            std::fs::write(
                root.join(format!("{pid}/status")),
                format!("Name:\tx\nState:\t{state} (x)\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n"),
            )
            .expect("status");
        };
        let me = rustix::process::getuid().as_raw();
        status(20, me, 'S');
        status(21, me, 'S');
        status(22, me.wrapping_add(1), 'S');
        status(23, me, 'Z');
        // A `cwd` that cannot be read as a link stands for one the kernel refuses to show.
        for pid in [21, 22, 23] {
            std::fs::remove_file(root.join(format!("{pid}/cwd"))).expect("rm");
            std::fs::write(root.join(format!("{pid}/cwd")), "").expect("refused cwd");
        }
        // One whose `cwd` is gone is ending, not hiding.
        fake_proc(&root, 1_798_279_200, &[(24, "ending", 24, 100, &[], &work)]);
        status(24, me, 'S');
        std::fs::remove_file(root.join("24/cwd")).expect("rm");
        let r = root.display().to_string();
        assert_eq!(only(&r).hidden(), Some(vec![21]));
        // No readable `/proc`: the programs answer, and they have no such notion.
        assert_eq!(only("/nowhere/proc").hidden(), None);
    }

    #[test]
    fn the_real_proc_or_ps_names_this_process() {
        let me = std::process::id();
        let p = Procs::SYSTEM.one(me).expect("asked").expect("this process runs");
        assert_eq!(p.pid, me);
        assert!(Procs::SYSTEM.all().expect("all").iter().any(|q| q.pid == me && q.started == p.started));
        let here = std::env::current_dir().expect("cwd");
        assert!(
            Procs::SYSTEM
                .cwds()
                .expect("cwds")
                .iter()
                .any(|(pid, dir)| *pid == me && std::fs::canonicalize(dir).ok() == std::fs::canonicalize(&here).ok())
        );
        // On Linux the kernel's answer and `ps`'s name the same start (a second apart at most, they round differently).
        if cfg!(target_os = "linux") {
            let ps = Procs { proc_root: None, ..Procs::SYSTEM };
            if let Ok(Some(by_ps)) = ps.one(me) {
                let (a, b) = (crate::process::start_time(&p.started), crate::process::start_time(&by_ps.started));
                assert!(a.zip(b).is_some_and(|(a, b)| (a - b).num_seconds().abs() <= 1), "{p:?} {by_ps:?}");
            }
        }
    }
}
