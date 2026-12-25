//! Running external programs: health checks, event sources, actions, executors.
//!
//! Programs always run without a shell (arguments are passed as given), with a
//! timeout, and are killed if the caller gives up.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// The most output kept from a program, per stream.
pub const MAX_CAPTURE: usize = 256 * 1024;

/// The longest output line passed on whole. An AI tool's stream puts a whole
/// tool result on one line, so this is far above [`MAX_CAPTURE`]; it only
/// bounds memory.
pub const MAX_LINE: usize = 32 * 1024 * 1024;

/// The next line of `reader`, without its line ending, any bytes that are not
/// UTF-8 replaced. A line longer than `limit` is read to its end and dropped,
/// and a note stands in for it, never a fragment (which would read as broken
/// JSON). `None` at the end of the output or on a read error.
async fn next_line<R: tokio::io::AsyncBufRead + Unpin>(reader: &mut R, buf: &mut Vec<u8>, limit: usize) -> Option<String> {
    buf.clear();
    let n = (&mut *reader).take(limit as u64).read_until(b'\n', buf).await.ok()?;
    if n == 0 {
        return None;
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    } else if n == limit {
        let mut rest = Vec::new();
        let mut dropped = n;
        while let Ok(m) = (&mut *reader).take(limit as u64).read_until(b'\n', &mut rest).await {
            dropped += m;
            if m == 0 || rest.last() == Some(&b'\n') {
                break;
            }
            rest.clear();
        }
        return Some(format!("[Hangar dropped an output line of more than {limit} bytes ({dropped} bytes)]"));
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    Some(String::from_utf8_lossy(buf).into_owned())
}

/// What a program did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// `None` when it was killed (timeout or cancel) or died from a signal.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub cancelled: bool,
}

impl Output {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// The most useful line to show a person: the last stderr line, else stdout's.
    pub fn summary(&self) -> String {
        if self.timed_out {
            return "timed out".into();
        }
        if self.cancelled {
            return "cancelled".into();
        }
        let pick = |s: &str| s.lines().rev().find(|l| !l.trim().is_empty()).map(|l| l.trim().to_string());
        pick(&self.stderr)
            .or_else(|| pick(&self.stdout))
            .unwrap_or_else(|| self.code.map_or("killed by a signal".into(), |c| format!("exit status {c}")))
    }
}

/// A program to run.
#[derive(Debug, Clone)]
pub struct Spec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
    /// AI tools: start from an empty environment with only these variables
    /// (`hangar_core::secrets::tool_env`), then `env`. `None` (the owner's
    /// own programs) inherits Hangar's environment.
    pub clear_env: Option<Vec<(String, String)>>,
    pub stdin: Option<String>,
    pub timeout: Duration,
}

/// Set in the environment of every process Hangar starts (both spawn sites below), after the spec's own:
/// Python then never writes bytecode (`__pycache__`) into a folder a run reads in place, where it would
/// change what the run is given (#65). A program of the owner's that wants it back can still set
/// `sys.dont_write_bytecode` itself; the run's manifest would then show it.
pub const NO_BYTECODE: (&str, &str) = ("PYTHONDONTWRITEBYTECODE", "1");

impl Spec {
    /// A spec from `[program, args…]`. A program containing `/` is resolved
    /// against `base` (so `./poll.sh` means "in the automation folder").
    pub fn from_argv(argv: &[String], base: &Path, timeout: Duration) -> Result<Spec, String> {
        let (program, args) = argv.split_first().ok_or("the command is empty")?;
        Ok(Spec {
            program: resolve_program(program, base),
            args: args.to_vec(),
            cwd: Some(base.to_path_buf()),
            clear_env: None,
            env: BTreeMap::new(),
            stdin: None,
            timeout,
        })
    }
}

/// `./x` and `dir/x` resolve against `base`; bare names are looked up on `PATH`
/// when the program runs.
pub fn resolve_program(program: &str, base: &Path) -> PathBuf {
    if program.contains('/') { hangar_core::paths::resolve(program, base) } else { PathBuf::from(program) }
}

/// Whether a program can be found (on `PATH`, or as a file for paths).
pub fn locate(program: &Path) -> Option<PathBuf> {
    if program.components().count() > 1 { program.is_file().then(|| program.to_path_buf()) } else { which::which(program).ok() }
}

/// Run to completion and capture output.
pub async fn run(spec: Spec, cancel: Option<&CancellationToken>) -> std::io::Result<Output> {
    run_streaming(spec, cancel, |_| {}).await
}

/// Kills a child's whole process group (the agent and everything it started,
/// such as a background shell command) unless the child was seen to exit,
/// then drops its record (#21).
struct Group(Option<u32>, Option<PathBuf>);

impl Group {
    /// A group just started, recorded when this process records its children.
    async fn started(pid: Option<u32>) -> Group {
        let record = match (pid, CHILDREN.get()) {
            (Some(pid), Some(c)) => tokio::task::spawn_blocking(move || record_child(c, "ps", pid)).await.ok().flatten(),
            _ => None,
        };
        Group(pid, record)
    }

    fn kill(&mut self) {
        if let Some(pid) = self.0.take() {
            // Before the leader is reaped its pid cannot be reused; after a
            // normal exit the group id stays taken while any member lives.
            kill_group(pid);
        }
        if let Some(record) = self.1.take() {
            let _ = std::fs::remove_file(record);
        }
    }
}

fn kill_group(pid: u32) {
    group_kill_args(pid).into_iter().for_each(|args| {
        let _ = std::process::Command::new("kill").args(args).stderr(Stdio::null()).stdout(Stdio::null()).status();
    });
}

/// `kill`'s arguments for the process group `pid` leads. The `--` is needed: Ubuntu 22.04's
/// procps `kill` reads `kill -KILL -<pgid>` as `kill(0, SIGKILL)`, which kills the caller's own
/// group (Hangar, its shell, a CI runner), found 2026-12-21 when the release's smoke test took
/// its runner down. No group for 0 or 1, which would mean this group or every process.
fn group_kill_args(pid: u32) -> Option<[String; 3]> {
    (pid > 1).then(|| ["-KILL".to_string(), "--".to_string(), format!("-{pid}")])
}

/// Where this process records the programs it starts (#21), and who it is.
#[derive(Debug, Clone)]
struct Children {
    dir: PathBuf,
    me: u32,
    /// When the kernel says this process started (`ps`'s `lstart`).
    me_started: String,
}

static CHILDREN: std::sync::OnceLock<Children> = std::sync::OnceLock::new();

/// Record every program this process starts from now on in `dir` (a
/// long-lived Hangar: `serve`, a foreground `run`, the served demo), so
/// that if it dies without stopping them the next start can
/// ([`reap_orphans`]). The first call wins.
pub fn record_children_in(dir: &Path) -> std::io::Result<()> {
    let c = children(dir, "ps")?;
    let _ = CHILDREN.set(c);
    Ok(())
}

fn children(dir: &Path, ps: &str) -> std::io::Result<Children> {
    crate::private_dir(dir)?;
    let me = std::process::id();
    // Without its own start, a record could make this Hangar look dead to
    // the next one while it lives: then nothing is recorded.
    let Ok(Some(p)) = process(ps, me) else {
        return Err(std::io::Error::other("`ps` could not tell when Hangar started"));
    };
    Ok(Children { dir: dir.to_path_buf(), me, me_started: p.started })
}

/// Write a child's record (0600), four lines: its pid, when it started, its
/// Hangar's pid, when that started. `None` when it cannot be told or written.
fn record_child(c: &Children, ps: &str, pid: u32) -> Option<PathBuf> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let p = process(ps, pid).ok().flatten()?;
    let path = c.dir.join(pid.to_string());
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path).ok()?;
    f.write_all(format!("{pid}\n{}\n{}\n{}\n", p.started, c.me, c.me_started).as_bytes()).ok()?;
    Some(path)
}

/// A process as `ps` sees it: its group and when the kernel says it started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Proc {
    pub(crate) pid: u32,
    pub(crate) pgid: u32,
    pub(crate) started: String,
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

/// One process; `Ok(None)` when there is none, `Err` when `ps` could not be asked.
fn process(ps: &str, pid: u32) -> Result<Option<Proc>, ()> {
    Ok(ps_lines(ps, &["-o", "pid=,pgid=,lstart=", "-p", &pid.to_string()])?.into_iter().find(|p| p.pid == pid))
}

/// `lstart` as a time, to order two starts.
pub(crate) fn start_time(lstart: &str) -> Option<chrono::NaiveDateTime> {
    chrono::NaiveDateTime::parse_from_str(lstart, "%a %b %e %H:%M:%S %Y").ok()
}

/// What [`reap_orphans`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Reaped {
    /// Groups stopped: their Hangar had died without stopping them.
    pub stopped: usize,
    /// Records kept: `ps` could not be asked.
    pub unknown: usize,
}

/// Stop what a Hangar that died left running (#21). For each record in
/// `dir` whose Hangar no longer runs (no process with its pid and start):
/// the group is killed when its leader still runs with the recorded start,
/// or when the leader ended but members it left in its group, all started
/// since, still run. A pid that now names another program is left alone,
/// and nothing is killed when `ps` cannot be asked. Call it before
/// recording children.
pub fn reap_orphans(dir: &Path) -> Reaped {
    reap_with(dir, "ps")
}

fn reap_with(dir: &Path, ps: &str) -> Reaped {
    let mut out = Reaped::default();
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    let records: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    if records.is_empty() {
        return out;
    }
    let Ok(all) = ps_lines(ps, &["-A", "-o", "pid=,pgid=,lstart="]).and_then(|a| if a.is_empty() { Err(()) } else { Ok(a) }) else {
        out.unknown = records.len();
        return out;
    };
    for path in records {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let named = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let parsed = match lines.as_slice() {
            [pid, started, parent, parent_started] if *pid == named => {
                pid.parse::<u32>().ok().zip(parent.parse::<u32>().ok()).map(|(p, q)| (p, *started, q, *parent_started))
            }
            _ => None,
        };
        let Some((pid, started, parent, parent_started)) = parsed.filter(|(pid, ..)| *pid > 1 && *pid != std::process::id()) else {
            let _ = std::fs::remove_file(&path);
            continue;
        };
        // Its Hangar runs (this one, or another on this home): its own.
        if all.iter().any(|p| p.pid == parent && p.started == parent_started) {
            continue;
        }
        let orphaned = match all.iter().find(|p| p.pid == pid) {
            Some(leader) => leader.started == started && leader.pgid == pid,
            // The leader ended; what it left in its group keeps the group.
            None => {
                let since = start_time(started);
                let members: Vec<&Proc> = all.iter().filter(|p| p.pgid == pid).collect();
                !members.is_empty() && members.iter().all(|m| since.is_some_and(|s| start_time(&m.started).is_some_and(|t| t >= s)))
            }
        };
        if orphaned {
            kill_group(pid);
            out.stopped += 1;
        }
        let _ = std::fs::remove_file(&path);
    }
    out
}

/// Run to completion, calling `on_line` for each stdout line as it arrives.
pub async fn run_streaming(
    spec: Spec,
    cancel: Option<&CancellationToken>,
    mut on_line: impl FnMut(&str) + Send,
) -> std::io::Result<Output> {
    let mut cmd = Command::new(&spec.program);
    if let Some(passed) = &spec.clear_env {
        cmd.env_clear().envs(passed.iter().map(|(k, v)| (k, v)));
    }
    cmd.args(&spec.args)
        .envs(&spec.env)
        .env(NO_BYTECODE.0, NO_BYTECODE.1)
        .stdin(if spec.stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        // Its own process group, so a stop reaches what it started too.
        .process_group(0);
    if let Some(cwd) = &spec.cwd {
        cmd.current_dir(cwd);
    }
    let mut child = cmd.spawn()?;
    let mut group = Group::started(child.id()).await;

    if let (Some(text), Some(mut stdin)) = (spec.stdin, child.stdin.take()) {
        tokio::spawn(async move {
            // A program that exits without reading its input is not an error here.
            let _ = stdin.write_all(text.as_bytes()).await;
        });
    }
    let err_task = read_stderr(child.stderr.take());

    let mut stdout_text = String::new();
    let never = CancellationToken::new();
    let cancel = cancel.unwrap_or(&never);
    let mut timed_out = false;
    let mut cancelled = false;

    let stdout = child.stdout.take();
    let mut read_all = Box::pin(async {
        if let Some(out) = stdout {
            // Bytes, not `lines()`: a line that is not UTF-8 (a latin-1 mail subject)
            // must not end the reading and drop every line after it (#40 X3-F01).
            let mut reader = BufReader::new(out);
            let mut buf = Vec::new();
            while let Some(line) = next_line(&mut reader, &mut buf, MAX_LINE).await {
                on_line(&line);
                if stdout_text.len() < MAX_CAPTURE {
                    stdout_text.push_str(&line);
                    stdout_text.push('\n');
                }
            }
        }
    });
    let mut exited = None;
    tokio::select! {
        () = &mut read_all => {}
        () = tokio::time::sleep(spec.timeout) => timed_out = true,
        () = cancel.cancelled() => cancelled = true,
        status = child.wait() => exited = Some(status),
    }
    let code = if let Some(status) = exited {
        // It ended while stdout was still open: a helper that left the group
        // (`setsid`) may hold the pipe. Kill what is left, give the reader a
        // moment for what is already written, keep what it got (#40 Y1-F01).
        group.kill();
        let _ = tokio::time::timeout(STDERR_GRACE, &mut read_all).await;
        status?.code()
    } else if timed_out || cancelled {
        group.kill();
        let _ = child.kill().await;
        None
    } else {
        tokio::select! {
            status = child.wait() => {
                let code = status?.code();
                // Exited by itself; anything it left running in the background
                // goes with it.
                group.kill();
                code
            }
            () = tokio::time::sleep(Duration::from_secs(5)) => {
                group.kill();
                let _ = child.kill().await;
                None
            }
        }
    };
    drop(read_all);
    let stderr = stderr_after_exit(err_task).await;
    Ok(Output { code, stdout: stdout_text, stderr, timed_out, cancelled })
}

/// The program has ended and its group is killed: its stderr reader is given a
/// moment to see the end of the pipe, then dropped. A helper that left the
/// group (`setsid`) and kept the pipe open would otherwise hold the run, and
/// its slot, forever (#40 CONF-F10).
async fn stderr_after_exit((mut task, got): (tokio::task::JoinHandle<()>, Arc<Mutex<Vec<u8>>>)) -> String {
    if tokio::time::timeout(STDERR_GRACE, &mut task).await.is_err() {
        task.abort();
    }
    // What was read so far, also when the pipe was still open: the reason a
    // run failed is usually in it.
    got.lock().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

/// Read stderr into a shared buffer (at most [`MAX_CAPTURE`], the rest is
/// drained so the program never blocks on a full pipe).
fn read_stderr(stderr: Option<tokio::process::ChildStderr>) -> (tokio::task::JoinHandle<()>, Arc<Mutex<Vec<u8>>>) {
    let got = Arc::new(Mutex::new(Vec::new()));
    let buf = got.clone();
    let task = tokio::spawn(async move {
        let Some(mut s) = stderr else { return };
        let mut chunk = [0u8; 8192];
        loop {
            match s.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Ok(mut b) = buf.lock() {
                        let room = MAX_CAPTURE.saturating_sub(b.len());
                        b.extend_from_slice(&chunk[..n.min(room)]);
                    }
                }
            }
        }
    });
    (task, got)
}

/// How long stdout and stderr may stay open after the program and its group are gone.
const STDERR_GRACE: Duration = Duration::from_secs(2);

/// What [`run_capped`] got: stdout as bytes, at most the cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
    pub timed_out: bool,
    /// The program wrote more than the cap: it was stopped, and `stdout` is cut.
    pub exceeded: bool,
}

/// Run to completion keeping stdout as bytes, at most `max`; a program that
/// writes more is stopped with its whole group (#15: a fetch Hangar caps
/// itself, whatever the server says about its length).
pub async fn run_capped(spec: Spec, max: usize) -> std::io::Result<Captured> {
    let mut cmd = Command::new(&spec.program);
    if let Some(passed) = &spec.clear_env {
        cmd.env_clear().envs(passed.iter().map(|(k, v)| (k, v)));
    }
    cmd.args(&spec.args)
        .envs(&spec.env)
        .env(NO_BYTECODE.0, NO_BYTECODE.1)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    if let Some(cwd) = &spec.cwd {
        cmd.current_dir(cwd);
    }
    let mut child = cmd.spawn()?;
    let mut group = Group::started(child.id()).await;
    let err_task = read_stderr(child.stderr.take());
    let mut out = Vec::new();
    let mut exceeded = false;
    let stdout = child.stdout.take();
    let mut read = Box::pin(async {
        if let Some(mut so) = stdout {
            let mut chunk = vec![0u8; 64 * 1024];
            loop {
                match so.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if out.len() + n > max {
                            out.extend_from_slice(&chunk[..max - out.len()]);
                            exceeded = true;
                            break;
                        }
                        out.extend_from_slice(&chunk[..n]);
                    }
                }
            }
        }
    });
    let mut exited = None;
    let mut timed_out = false;
    tokio::select! {
        () = &mut read => {}
        () = tokio::time::sleep(spec.timeout) => timed_out = true,
        status = child.wait() => exited = Some(status),
    }
    if let Some(status) = exited {
        // As in `run_streaming`: a helper holding stdout open does not hold the run.
        group.kill();
        let _ = tokio::time::timeout(STDERR_GRACE, &mut read).await;
        drop(read);
        let stderr = stderr_after_exit(err_task).await;
        return Ok(Captured { code: status?.code(), stdout: out, stderr, timed_out: false, exceeded });
    }
    drop(read);
    let code = if timed_out || exceeded {
        group.kill();
        let _ = child.kill().await;
        None
    } else {
        match tokio::time::timeout(Duration::from_secs(5), child.wait()).await {
            Ok(status) => {
                let code = status?.code();
                group.kill();
                code
            }
            Err(_) => {
                group.kill();
                let _ = child.kill().await;
                None
            }
        }
    };
    let stderr = stderr_after_exit(err_task).await;
    Ok(Captured { code, stdout: out, stderr, timed_out, exceeded })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The group is passed after `--`, never as an option `kill` could misread (2026-12-21).
    #[test]
    fn a_group_is_killed_after_a_double_dash_and_never_group_0_or_1() {
        assert_eq!(group_kill_args(4242), Some(["-KILL".to_string(), "--".to_string(), "-4242".to_string()]));
        assert_eq!(group_kill_args(0), None);
        assert_eq!(group_kill_args(1), None);
    }

    #[test]
    fn start_times_from_ps_order_two_starts() {
        let a = start_time("Fri Dec 18 08:42:43 2026").expect("parsed");
        let b = start_time("Tue Dec 8 08:42:43 2026").expect("a one-digit day");
        assert!(a > b);
        assert_eq!(start_time("yesterday"), None);
    }

    /// A program in its own group, as Hangar starts them, that runs until killed.
    fn victim() -> std::process::Child {
        use std::os::unix::process::CommandExt as _;
        std::process::Command::new("sleep").arg("30").process_group(0).spawn().expect("spawn")
    }

    /// A pid nothing uses now: a program that already ended.
    fn dead_pid() -> u32 {
        let mut c = std::process::Command::new("true").spawn().expect("spawn");
        let pid = c.id();
        c.wait().expect("wait");
        pid
    }

    fn ended(c: &mut std::process::Child) -> bool {
        for _ in 0..100 {
            if c.try_wait().expect("wait").is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn lstart(pid: u32) -> String {
        process("ps", pid).expect("ps").expect("running").started
    }

    fn write(dir: &Path, pid: u32, started: &str, parent: u32, parent_started: &str) {
        std::fs::write(dir.join(pid.to_string()), format!("{pid}\n{started}\n{parent}\n{parent_started}\n")).expect("record");
    }

    #[test]
    fn what_a_dead_hangar_left_running_is_stopped_and_nothing_else() {
        let dir = tempfile::tempdir().expect("tempdir");
        let d = dir.path();
        let me = std::process::id();
        let gone_hangar = dead_pid();
        // Its Hangar died: stopped, with its group.
        let mut orphan = victim();
        write(d, orphan.id(), &lstart(orphan.id()), gone_hangar, "Thu Jan 1 00:00:00 2026");
        // Its Hangar runs (this process): left alone, record kept.
        let mut mine = victim();
        write(d, mine.id(), &lstart(mine.id()), me, &lstart(me));
        // The pid names a program that started at another time: never killed.
        let mut reused = victim();
        write(d, reused.id(), "Thu Jan 1 00:00:00 2026", gone_hangar, "Thu Jan 1 00:00:00 2026");
        // Not a record, or one for a program long gone with nothing left in its group: removed.
        std::fs::write(d.join("42"), "garbage").expect("write");
        let gone = dead_pid();
        write(d, gone, "Thu Jan 1 00:00:00 2026", gone_hangar, "Thu Jan 1 00:00:00 2026");

        assert_eq!(reap_with(d, "/nowhere/ps"), Reaped { stopped: 0, unknown: 5 }, "nothing killed when ps cannot be asked");
        assert!(orphan.try_wait().expect("wait").is_none());
        assert_eq!(reap_orphans(d), Reaped { stopped: 1, unknown: 0 });
        assert!(ended(&mut orphan), "the orphan was stopped");
        assert!(mine.try_wait().expect("wait").is_none() && reused.try_wait().expect("wait").is_none(), "nothing else was");
        let left: Vec<String> = std::fs::read_dir(d).expect("dir").map(|e| e.expect("e").file_name().to_string_lossy().into()).collect();
        assert_eq!(left, [mine.id().to_string()], "only the live Hangar's record stays");
        for mut c in [mine, reused] {
            c.kill().expect("kill");
            c.wait().expect("wait");
        }
        assert_eq!(reap_orphans(&d.join("missing")), Reaped::default());
    }

    #[test]
    fn what_an_ended_leader_left_in_its_group_is_stopped() {
        use std::os::unix::process::CommandExt as _;
        let dir = tempfile::tempdir().expect("tempdir");
        // The leader starts a background job and ends (its record says when it started).
        let leader = std::process::Command::new("sh")
            .args(["-c", "sleep 30 >/dev/null 2>&1 & echo $!"])
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()
            .expect("spawn");
        let pgid = leader.id();
        let started = lstart(pgid);
        let out = leader.wait_with_output().expect("ended");
        let job: u32 = String::from_utf8_lossy(&out.stdout).trim().parse().expect("job pid");
        write(dir.path(), pgid, &started, dead_pid(), "Thu Jan 1 00:00:00 2026");
        assert_eq!(reap_orphans(dir.path()), Reaped { stopped: 1, unknown: 0 });
        let mut alive = true;
        for _ in 0..100 {
            alive = process("ps", job).expect("ps").is_some();
            if !alive {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!alive, "the background job went with its group");
    }

    /// #40 X3-F01: a line that is not UTF-8 does not end the output; one over-long
    /// line is cut, and the lines after it are still read.
    #[tokio::test]
    async fn output_after_a_line_that_is_not_utf8_is_still_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let argv: Vec<String> = ["sh", "-c", "printf 'one\\n\\351two\\n'; head -c 300000 /dev/zero | tr '\\0' x; printf '\\nlast\\r\\n'"]
            .map(String::from)
            .to_vec();
        let spec = Spec::from_argv(&argv, dir.path(), Duration::from_secs(10)).expect("spec");
        let mut seen = Vec::new();
        let out = run_streaming(spec, None, |l| seen.push(l.to_string())).await.expect("runs");
        let lines: Vec<&str> = out.stdout.lines().collect();
        assert_eq!(lines[0], "one");
        assert_eq!(lines[1], "\u{fffd}two", "the bad byte is replaced, the line kept");
        // A line longer than the capture (a big tool result) is still passed on whole.
        assert!(seen[2].chars().all(|c| c == 'x') && seen[2].len() == 300_000, "passed on whole");
        assert!(lines[2].starts_with("xxx"), "the capture keeps what fits");
        // The capture is full by then, but every line was still read and streamed on.
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[3], "last", "a trailing CR goes too");
    }

    /// A line over the limit is dropped whole, with a note in its place, and
    /// the next line is read as itself.
    #[tokio::test]
    async fn a_line_over_the_limit_becomes_a_note_never_a_fragment() {
        let input = b"{\"a\":1}\n0123456789abcdef-tail\n{\"b\":2}\nend";
        let mut reader = BufReader::new(&input[..]);
        let mut buf = Vec::new();
        let mut got = Vec::new();
        while let Some(l) = next_line(&mut reader, &mut buf, 8).await {
            got.push(l);
        }
        assert_eq!(got, ["{\"a\":1}", "[Hangar dropped an output line of more than 8 bytes (22 bytes)]", "{\"b\":2}", "end"]);
    }

    #[tokio::test]
    async fn a_program_is_recorded_while_it_runs_and_not_after() {
        let dir = tempfile::tempdir().expect("tempdir");
        let c = children(dir.path(), "ps").expect("recording");
        assert_eq!((c.me, c.me_started.clone()), (std::process::id(), lstart(std::process::id())));
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(dir.path()).expect("dir").permissions().mode() & 0o777, 0o700);
        assert!(children(dir.path(), "/nowhere/ps").is_err(), "no start, no records");
        let mut v = victim();
        let record = record_child(&c, "ps", v.id()).expect("recorded");
        assert_eq!(std::fs::metadata(&record).expect("record").permissions().mode() & 0o777, 0o600);
        let text = std::fs::read_to_string(&record).expect("read");
        assert_eq!(text, format!("{}\n{}\n{}\n{}\n", v.id(), lstart(v.id()), c.me, c.me_started));
        assert_eq!(record_child(&c, "/nowhere/ps", v.id()), None);
        // Stopping the group drops the record.
        let mut g = Group(Some(v.id()), Some(record.clone()));
        g.kill();
        assert!(ended(&mut v) && !record.exists());
        // The process-wide recorder, as `serve` sets it: a program's record exists while it runs.
        record_children_in(dir.path()).expect("set");
        // (The record is written just after the program starts: it looks a moment later.)
        let out = run(sh(&format!("echo $$; sleep 0.5; ls {}", dir.path().display()), 5000), None).await.expect("ran");
        let mut lines = out.stdout.lines();
        let pid = lines.next().expect("pid").to_string();
        assert!(lines.any(|l| l == pid), "{out:?}");
        assert!(!dir.path().join(&pid).exists(), "removed once it ended");
    }

    fn sh(script: &str, timeout_ms: u64) -> Spec {
        Spec {
            program: "sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: None,
            clear_env: None,
            env: BTreeMap::new(),
            stdin: None,
            timeout: Duration::from_millis(timeout_ms),
        }
    }

    #[tokio::test]
    async fn captures_output_and_status() {
        let out = run(sh("echo out; echo err >&2; exit 3", 5000), None).await.expect("runs");
        assert_eq!(out.code, Some(3));
        assert_eq!(out.stdout, "out\n");
        assert_eq!(out.summary(), "err");
    }

    #[tokio::test]
    async fn stdin_reaches_the_program_and_lines_stream() {
        let mut spec = sh("cat; echo two", 5000);
        spec.stdin = Some("one\n".into());
        let mut seen = Vec::new();
        let out = run_streaming(spec, None, |l| seen.push(l.to_string())).await.expect("runs");
        assert!(out.success());
        assert_eq!(seen, ["one", "two"]);
    }

    #[tokio::test]
    async fn slow_programs_time_out_and_are_killed() {
        let out = run(sh("sleep 5", 100), None).await.expect("runs");
        assert!(out.timed_out && out.code.is_none());
        assert_eq!(out.summary(), "timed out");
    }

    #[tokio::test]
    async fn cancelling_kills_the_program() {
        let token = CancellationToken::new();
        let t = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            t.cancel();
        });
        let out = run(sh("sleep 5", 10_000), Some(&token)).await.expect("runs");
        assert!(out.cancelled);
    }

    #[tokio::test]
    async fn an_ai_tool_starts_from_only_the_variables_it_is_given() {
        assert!(hangar_core::secrets::env_vars().iter().any(|(k, _)| k.starts_with("CARGO")), "cargo sets these for tests");
        let mut spec = sh("env", 5_000);
        spec.clear_env = Some(vec![("KEEP_ME".into(), "1".into()), ("PATH".into(), std::env::var("PATH").unwrap_or_default())]);
        spec.env.insert("HANGAR_RUN".into(), "r1".into());
        let out = run(spec, None).await.expect("runs");
        assert!(out.stdout.contains("KEEP_ME=1") && out.stdout.contains("HANGAR_RUN=r1"), "{}", out.stdout);
        assert!(!out.stdout.contains("CARGO"), "Hangar's own environment is not passed on: {}", out.stdout);
        let inherited = run(sh("env", 5_000), None).await.expect("runs");
        assert!(inherited.stdout.contains("CARGO"), "the owner's own programs still inherit it");
    }

    #[tokio::test]
    async fn a_stop_also_ends_what_the_program_started() {
        let t = tempfile::tempdir().expect("tempdir");
        let pidfile = t.path().join("bg.pid");
        // The pid lands whole (written aside, then renamed), so a stop mid-write leaves no file, never an empty one.
        let script = format!("sleep 30 >/dev/null 2>&1 & echo $! > '{p}.tmp' && mv '{p}.tmp' '{p}'; sleep 30", p = pidfile.display());
        // Long enough for the shell to start its helper and write its pid on a loaded machine, before the stop.
        let out = run(sh(&script, 2000), None).await.expect("runs");
        assert!(out.timed_out);
        let pid = std::fs::read_to_string(&pidfile).expect("the shell wrote its helper's pid before the stop").trim().to_string();
        assert!(pid.parse::<u32>().is_ok(), "a pid, not {pid:?}");
        // Killed, it can still answer `kill -0` until it is reaped: give that a moment on a loaded machine.
        let alive = || std::process::Command::new("kill").args(["-0", &pid]).stderr(Stdio::null()).status().expect("kill").success();
        let gone = (0..250).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            !alive()
        });
        assert!(gone, "the background sleep was left running");
    }

    #[test]
    fn programs_resolve_relative_to_the_base_only_when_they_are_paths() {
        assert_eq!(resolve_program("./poll.sh", Path::new("/a")), PathBuf::from("/a/./poll.sh"));
        assert_eq!(resolve_program("git", Path::new("/a")), PathBuf::from("git"));
        assert!(locate(Path::new("sh")).is_some());
        assert!(locate(Path::new("/definitely/not/here")).is_none());
    }

    #[tokio::test]
    async fn a_capped_run_keeps_bytes_and_stops_a_program_past_the_cap() {
        let ok = run_capped(sh("printf 'a\\0b'", 5000), 100).await.expect("ran");
        assert_eq!((ok.code, ok.stdout.as_slice(), ok.exceeded), (Some(0), &b"a\0b"[..], false), "bytes, not lines");
        let big = run_capped(sh("yes x", 5000), 1000).await.expect("ran");
        assert!(big.exceeded && big.stdout.len() == 1000 && big.code.is_none(), "stopped at the cap");
        let slow = run_capped(sh("sleep 5", 100), 1000).await.expect("ran");
        assert!(slow.timed_out && slow.code.is_none());
        let err = run_capped(sh("echo oops >&2; exit 3", 5000), 10).await.expect("ran");
        assert_eq!((err.code, err.stderr.trim()), (Some(3), "oops"));
        assert!(run_capped(Spec { program: "/no/such/program".into(), ..sh("", 100) }, 1).await.is_err());
    }

    /// #40 CONF-F10: a helper that leaves the group and keeps stderr open does
    /// not hold a timed-out run (or a run that exited) past the grace period.
    #[tokio::test]
    async fn a_detached_helper_holding_stderr_does_not_hold_the_run() {
        let script = "perl -e 'use POSIX; POSIX::setsid(); exec \"sleep\", \"30\"' >/dev/null & sleep 60";
        let t = std::time::Instant::now();
        let out = run(sh(script, 1000), None).await.expect("runs");
        assert!(out.timed_out, "{out:?}");
        assert!(t.elapsed() < Duration::from_secs(8), "returned after {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let capped = run_capped(sh("perl -e 'use POSIX; POSIX::setsid(); exec \"sleep\", \"30\"' >/dev/null & echo hi", 5000), 100)
            .await
            .expect("runs");
        assert_eq!(capped.stdout, b"hi\n");
        assert!(t.elapsed() < Duration::from_secs(10), "capped run returned after {:?}", t.elapsed());
        // What the program said before it went is kept, though the pipe stayed open.
        let said =
            run(sh("echo the reason >&2; perl -e 'use POSIX; POSIX::setsid(); exec \"sleep\", \"30\"' >/dev/null & exit 3", 5000), None)
                .await
                .expect("runs");
        assert_eq!(said.code, Some(3), "{said:?}");
        assert!(said.stderr.contains("the reason"), "{said:?}");
    }

    /// #40 Y1-F01: a helper that leaves the group and keeps stdout open does not
    /// turn a run that exited 0 into a timed-out one.
    #[tokio::test]
    async fn a_detached_helper_holding_stdout_does_not_hold_the_run() {
        let script = "perl -e 'use POSIX; POSIX::setsid(); exec \"sleep\", \"20\"' & echo hi; exit 0";
        let t = std::time::Instant::now();
        let out = run(sh(script, 8000), None).await.expect("runs");
        assert_eq!(out.code, Some(0), "{out:?}");
        assert!(!out.timed_out, "{out:?}");
        assert_eq!(out.stdout, "hi\n");
        assert!(t.elapsed() < Duration::from_secs(6), "returned after {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let capped = run_capped(sh(script, 8000), 100).await.expect("runs");
        assert_eq!(capped.code, Some(0), "{capped:?}");
        assert!(!capped.timed_out && !capped.exceeded, "{capped:?}");
        assert_eq!(capped.stdout, b"hi\n");
        assert!(t.elapsed() < Duration::from_secs(6), "capped run returned after {:?}", t.elapsed());
    }
    /// Every process Hangar starts is told never to write Python bytecode (#65): the spawn sites set it
    /// after the spec's own environment, so not even a spec that says otherwise starts without it.
    #[tokio::test]
    async fn every_process_is_told_never_to_write_bytecode() {
        let show = "echo \"[$PYTHONDONTWRITEBYTECODE]\"";
        assert_eq!(run(sh(show, 5000), None).await.expect("runs").stdout, "[1]\n");
        let mut with_env = sh(show, 5000);
        with_env.env.insert("PYTHONDONTWRITEBYTECODE".into(), "".into());
        assert_eq!(run(with_env, None).await.expect("runs").stdout, "[1]\n", "after the spec's own environment");
        let mut cleared = sh(show, 5000);
        cleared.clear_env = Some(vec![("PATH".into(), std::env::var("PATH").unwrap_or_default())]);
        assert_eq!(run(cleared, None).await.expect("runs").stdout, "[1]\n", "an AI tool's or a Hangar-run tool's cleared environment too");
        let capped = run_capped(sh(show, 5000), 100).await.expect("runs");
        assert_eq!(capped.stdout, b"[1]\n", "the capped runner (fetches, tools) as well");
    }

    #[tokio::test]
    async fn a_poll_that_imports_a_sibling_module_leaves_no_pycache() {
        if std::process::Command::new("python3").arg("--version").output().is_err() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("sibling.py"), "X = 1\n").expect("write");
        std::fs::write(dir.path().join("poll.py"), "import sibling\nprint(sibling.X)\n").expect("write");
        let argv = ["python3".to_string(), "poll.py".to_string()];
        let spec = Spec::from_argv(&argv, dir.path(), Duration::from_secs(10)).expect("spec");
        let out = run(spec, None).await.expect("runs");
        assert_eq!(out.stdout, "1\n", "{out:?}");
        assert!(!dir.path().join("__pycache__").exists(), "it wrote bytecode beside what it reads");
    }
}
