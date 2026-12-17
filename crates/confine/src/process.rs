//! Running external programs: health checks, event sources, actions, executors.
//!
//! Programs always run without a shell (arguments are passed as given), with a
//! timeout, and are killed if the caller gives up.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// The most output kept from a program, per stream.
pub const MAX_CAPTURE: usize = 256 * 1024;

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
/// such as a background shell command) unless the child was seen to exit.
struct Group(Option<u32>);

impl Group {
    fn kill(&mut self) {
        if let Some(pid) = self.0.take() {
            // Before the leader is reaped its pid cannot be reused; after a
            // normal exit the group id stays taken while any member lives.
            let _ =
                std::process::Command::new("kill").args(["-KILL", &format!("-{pid}")]).stderr(Stdio::null()).stdout(Stdio::null()).status();
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.kill();
    }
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
    let mut group = Group(child.id());

    if let (Some(text), Some(mut stdin)) = (spec.stdin, child.stdin.take()) {
        tokio::spawn(async move {
            // A program that exits without reading its input is not an error here.
            let _ = stdin.write_all(text.as_bytes()).await;
        });
    }
    let stderr = child.stderr.take();
    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr {
            let _ = (&mut s).take(MAX_CAPTURE as u64).read_to_end(&mut buf).await;
            // Drain the rest so the child never blocks on a full pipe.
            let _ = tokio::io::copy(&mut s, &mut tokio::io::sink()).await;
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let mut stdout_text = String::new();
    let never = CancellationToken::new();
    let cancel = cancel.unwrap_or(&never);
    let mut timed_out = false;
    let mut cancelled = false;

    let read_all = async {
        if let Some(out) = child.stdout.take() {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                on_line(&line);
                if stdout_text.len() < MAX_CAPTURE {
                    stdout_text.push_str(&line);
                    stdout_text.push('\n');
                }
            }
        }
    };
    tokio::select! {
        () = read_all => {}
        () = tokio::time::sleep(spec.timeout) => timed_out = true,
        () = cancel.cancelled() => cancelled = true,
    }
    let code = if timed_out || cancelled {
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
    let stderr = err_task.await.unwrap_or_default();
    Ok(Output { code, stdout: stdout_text, stderr, timed_out, cancelled })
}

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
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    if let Some(cwd) = &spec.cwd {
        cmd.current_dir(cwd);
    }
    let mut child = cmd.spawn()?;
    let mut group = Group(child.id());
    let stderr = child.stderr.take();
    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr {
            let _ = (&mut s).take(MAX_CAPTURE as u64).read_to_end(&mut buf).await;
            let _ = tokio::io::copy(&mut s, &mut tokio::io::sink()).await;
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let mut out = Vec::new();
    let mut exceeded = false;
    let read = async {
        if let Some(mut so) = child.stdout.take() {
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
    };
    let timed_out = tokio::time::timeout(spec.timeout, read).await.is_err();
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
    let stderr = err_task.await.unwrap_or_default();
    Ok(Captured { code, stdout: out, stderr, timed_out, exceeded })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(std::env::vars().any(|(k, _)| k.starts_with("CARGO")), "cargo sets these for tests");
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
        let script = format!("sleep 30 >/dev/null 2>&1 & echo $! > '{}'; sleep 30", pidfile.display());
        let out = run(sh(&script, 300), None).await.expect("runs");
        assert!(out.timed_out);
        let pid = std::fs::read_to_string(&pidfile).expect("pid").trim().to_string();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let alive = std::process::Command::new("kill").args(["-0", &pid]).stderr(Stdio::null()).status().expect("kill").success();
        assert!(!alive, "the background sleep was left running");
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
}
