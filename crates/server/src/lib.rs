//! Hangar's local HTTP server: the JSON API under `/api`, live updates as
//! server-sent events, and the web UI embedded in the binary.
//!
//! The server only adapts HTTP to the engine; behaviour lives in `hangar-engine`.
//! Handlers are grouped by area, one module each, mirroring the UI's sidebar.

mod api;
mod assets;
mod error;
mod extract;
pub mod guard;
mod views;

use std::net::SocketAddr;

use axum::Router;
use hangar_engine::Engine;

pub use error::ApiError;

/// Build the app's router.
pub fn router(engine: Engine) -> Router {
    Router::new()
        .nest("/api", api::routes())
        .fallback(assets::serve)
        .layer(axum::middleware::from_fn_with_state(engine.clone(), guard::local_only))
        .with_state(engine)
}

/// How long open connections get to end after a stop signal before the
/// server returns anyway.
const GRACE: std::time::Duration = std::time::Duration::from_secs(10);

/// Serve until Ctrl+C or SIGTERM (a service manager's stop).
pub async fn serve(engine: Engine, addr: SocketAddr) -> std::io::Result<()> {
    // Registered before the address is bound, not at the first poll.
    let first = signal();
    serve_until_signal(engine, tokio::net::TcpListener::bind(addr).await?, first).await
}

/// [`serve`] on a listener the caller already bound, so a start that cannot get its address fails before anything is
/// started (#88 A08-F005).
pub async fn serve_bound(engine: Engine, listener: tokio::net::TcpListener) -> std::io::Result<()> {
    serve_until_signal(engine, listener, signal()).await
}

async fn serve_until_signal(
    engine: Engine,
    listener: tokio::net::TcpListener,
    first: impl std::future::Future<Output = ()>,
) -> std::io::Result<()> {
    let stop = async {
        first.await;
        // The stop waits for connections and runs; a second Ctrl+C (or
        // SIGTERM) does not: it ends Hangar at once, and the next start
        // recovers what was left running.
        let second = signal();
        tokio::spawn(async {
            second.await;
            tracing::warn!("stopping at once");
            std::process::exit(130);
        });
    };
    serve_on(engine, listener, stop, GRACE).await
}

/// Serve until `stop` completes, then end the live feeds (an open browser tab
/// would otherwise hold a graceful shutdown for ever) and give connections
/// `grace` to close before returning regardless (#40 X1-F08).
pub async fn serve_until(
    engine: Engine,
    addr: SocketAddr,
    stop: impl std::future::Future<Output = ()>,
    grace: std::time::Duration,
) -> std::io::Result<()> {
    serve_on(engine, tokio::net::TcpListener::bind(addr).await?, stop, grace).await
}

/// [`serve_until`] on a listener already bound: a caller that must know the
/// port before serving (a test) binds it once, so nothing else can take the
/// port between choosing it and listening on it.
pub async fn serve_on(
    engine: Engine,
    listener: tokio::net::TcpListener,
    stop: impl std::future::Future<Output = ()>,
    grace: std::time::Duration,
) -> std::io::Result<()> {
    let bound = listener.local_addr()?;
    // `hangar open` reads where it listens; a code a stop left behind is gone (#10).
    hangar_engine::authority::started(engine.layout().root(), &bound.to_string())?;
    tracing::info!("Hangar is listening on http://{bound}");
    let bus = engine.bus().clone();
    // A sign-out made by another process (`hangar open --rotate`) ends the open feeds too.
    let watcher = tokio::spawn(watch_sessions(engine.layout().root().to_path_buf(), bus.clone(), SESSION_WATCH));
    let (drain, drained) = tokio::sync::oneshot::channel::<()>();
    let server = std::future::IntoFuture::into_future(axum::serve(listener, router(engine)).with_graceful_shutdown(async move {
        let _ = drained.await;
    }));
    tokio::pin!(server);
    let result = tokio::select! {
        r = &mut server => r,
        () = stop => {
            bus.publish(hangar_engine::bus::SHUTDOWN, None);
            let _ = drain.send(());
            match tokio::time::timeout(grace, &mut server).await {
                Ok(r) => r,
                Err(_) => {
                    tracing::warn!("open connections did not close within {grace:?}; stopping anyway");
                    Ok(())
                }
            }
        }
    };
    watcher.abort();
    result
}

/// How often the sessions file is looked at for a sign-out another process made.
const SESSION_WATCH: std::time::Duration = std::time::Duration::from_secs(2);

/// Tell the live feeds when a session disappears from `state/authority` without this process
/// having removed it: `hangar open --rotate` runs in the CLI, whose own bus no feed listens
/// to (#40 Y4-F04). The feeds then check their session and end.
async fn watch_sessions(home: std::path::PathBuf, bus: hangar_engine::bus::Bus, every: std::time::Duration) {
    let ids = |home: &std::path::Path| -> std::collections::HashSet<String> {
        hangar_engine::authority::sessions(home).into_iter().map(|s| s.id).collect()
    };
    let mut known = ids(&home);
    let mut tick = tokio::time::interval(every);
    loop {
        tick.tick().await;
        let now = ids(&home);
        if known.iter().any(|id| !now.contains(id)) {
            bus.publish("session", None);
        }
        known = now;
    }
}

/// Ctrl+C, SIGTERM or SIGHUP (a closed terminal, a dropped SSH session), whichever comes first (also what a
/// foreground `hangar run` stops on): all three stop the run cleanly instead of leaving its AI tool unsupervised.
/// A process started with SIGHUP ignored (`nohup hangar serve &`) keeps ignoring it: that is how its owner asked it to
/// outlive the terminal.
///
/// The handlers are registered when this is *called*, not when the future is first polled: a caller takes it before it
/// starts anything, so no signal meets the default action while a run's tool already works (#88 review, life3-1).
pub fn signal() -> impl std::future::Future<Output = ()> {
    Stop::install().wait()
}

/// The stop signals, registered. Split from the waiting so that a caller (a test) can know they are in place.
#[derive(Debug)]
pub struct Stop {
    term: Option<tokio::signal::unix::Signal>,
    hup: Option<tokio::signal::unix::Signal>,
}

impl Stop {
    /// Register SIGTERM, and SIGHUP unless it was ignored when this process started. Nothing is waited for here: what was
    /// ignored at the start is read by [`note_startup_signals`], which a process calls before it starts anything (#88
    /// review, lifecycle2-4), so a signal is never left to its default action while a child is being run to find out.
    pub fn install() -> Self {
        use tokio::signal::unix::{SignalKind, signal};
        let hup = if hangup_ignored() { None } else { signal(SignalKind::hangup()).ok() };
        Self { term: signal(SignalKind::terminate()).ok(), hup }
    }

    /// Return when Ctrl+C or a registered signal arrives.
    pub async fn wait(mut self) {
        async fn arrives(s: &mut Option<tokio::signal::unix::Signal>) {
            match s {
                Some(s) => {
                    s.recv().await;
                }
                None => std::future::pending().await,
            }
        }
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            () = arrives(&mut self.term) => {}
            () = arrives(&mut self.hup) => {}
        }
    }
}

/// Read, once and before anything is started, whether SIGHUP is ignored in this process (`nohup hangar serve &`):
/// registering a handler replaces that, and after the first registration the answer would always be no. A process calls
/// this first thing, so no run is under way while the answer is found; [`Stop::install`] then only reads it.
pub fn note_startup_signals() {
    let _ = hangup_ignored();
}

/// Whether the startup answer has been taken (what a test asks to know the probe came before the registration).
pub fn startup_signals_noted() -> bool {
    HANGUP_IGNORED.get().is_some()
}

/// The shell the probe runs: by its absolute path, never one found through `PATH`.
const PROBE_SHELL: &str = "/bin/sh";

/// How often the probe is tried when the shell cannot be started (a process table full under load), and how long it
/// waits between tries.
const PROBE_TRIES: u32 = 5;
const PROBE_PAUSE: std::time::Duration = std::time::Duration::from_millis(100);

static HANGUP_IGNORED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Whether SIGHUP was ignored when this process started (asked at the first call, which is [`note_startup_signals`]).
fn hangup_ignored() -> bool {
    *HANGUP_IGNORED.get_or_init(|| {
        let known = if cfg!(target_os = "linux") { ignored_in_proc_status() } else { None }
            .or_else(|| retried(PROBE_TRIES, PROBE_PAUSE, || hangup_ignored_by_child(PROBE_SHELL)));
        known.unwrap_or_else(|| {
            // Unknown is handled like a terminal that was not told otherwise: SIGHUP stops the run. Said, never silent.
            tracing::warn!(
                "could not tell whether SIGHUP is ignored (a started-under-nohup Hangar would stop on a closed terminal): treating it as not ignored"
            );
            false
        })
    })
}

/// Try `attempt` up to `tries` times, `pause` apart, until it gives an answer.
fn retried(tries: u32, pause: std::time::Duration, mut attempt: impl FnMut() -> Option<bool>) -> Option<bool> {
    for n in 0..tries {
        if n > 0 {
            std::thread::sleep(pause);
        }
        if let Some(answer) = attempt() {
            return Some(answer);
        }
    }
    None
}

/// On Linux the kernel says it: `SigIgn` in `/proc/self/status` is the mask of ignored signals (bit 0 is SIGHUP). No
/// process is started, so nothing can fail for want of one.
fn ignored_in_proc_status() -> Option<bool> {
    sighup_ignored_in(&std::fs::read_to_string("/proc/self/status").ok()?)
}

/// The `SigIgn:` line of a `/proc/<pid>/status` text: whether bit 0 (SIGHUP) is set. `None` when there is no such line.
fn sighup_ignored_in(status: &str) -> Option<bool> {
    let mask = status.lines().find_map(|l| l.strip_prefix("SigIgn:"))?;
    Some(u64::from_str_radix(mask.trim(), 16).ok()? & 1 == 1)
}

/// A child inherits what its parent ignores and nothing else, so a shell that hangs up on itself survives exactly when
/// SIGHUP is ignored here (outside Linux there is no safe way to read a signal's disposition directly). `None` when `sh`
/// cannot run.
fn hangup_ignored_by_child(sh: &str) -> Option<bool> {
    let status = std::process::Command::new(sh).args(["-c", "kill -HUP $$"]).status().ok()?;
    Some(status.success())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    fn hang_up_on_self() {
        let sent = std::process::Command::new("kill").args(["-HUP", &std::process::id().to_string()]).status().expect("kill");
        assert!(sent.success());
    }

    /// T06-F002: a closed terminal (SIGHUP) ends the wait for a stop like SIGTERM does. The signals are in place before
    /// it is sent, so there is nothing to wait for first.
    #[tokio::test]
    async fn a_hangup_is_a_stop_like_sigterm() {
        let stop = super::Stop::install();
        if stop.hup.is_none() {
            return; // this test run itself was started with SIGHUP ignored (nohup): the probe below covers that case
        }
        hang_up_on_self();
        tokio::time::timeout(Duration::from_secs(10), stop.wait()).await.expect("stopped by the hangup");
    }

    /// What the helper process of the two tests below says about itself.
    #[test]
    #[ignore = "only runs as the helper of the hangup tests"]
    fn hangup_probe() {
        if std::env::var_os("HANGAR_HANGUP_PROBE").is_none() {
            return;
        }
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        rt.block_on(async {
            let stop = super::Stop::install();
            hang_up_on_self();
            // Still here: either nothing handles it (ignored) or the handler took it.
            println!("probe ignored={} handler={}", super::hangup_ignored(), stop.hup.is_some());
        });
    }

    fn probe(through: Option<&str>) -> String {
        let exe = std::env::current_exe().expect("exe");
        let mut cmd = match through {
            Some(program) => {
                let mut c = std::process::Command::new(program);
                c.arg(&exe);
                c
            }
            None => std::process::Command::new(&exe),
        };
        let out = cmd
            .args(["tests::hangup_probe", "--exact", "--ignored", "--nocapture"])
            .env("HANGAR_HANGUP_PROBE", "1")
            .stdin(std::process::Stdio::null())
            .output()
            .expect("helper");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// A process takes a hangup as a stop, unless it was started ignoring it: as this test run may have been, and its
    /// children with it.
    #[tokio::test]
    async fn a_process_that_does_not_ignore_sighup_handles_it() {
        let ignored = super::hangup_ignored();
        let said = probe(None);
        assert!(said.contains(&format!("probe ignored={ignored} handler={}", !ignored)), "{said}");
    }

    /// `nohup hangar serve &`: SIGHUP stays ignored, so the process survives a closed terminal and its runs go on.
    #[test]
    fn a_process_started_with_sighup_ignored_keeps_ignoring_it() {
        let said = probe(Some("nohup"));
        assert!(said.contains("probe ignored=true handler=false"), "{said}");
    }

    #[test]
    fn the_child_that_hangs_up_on_itself_says_whether_it_is_ignored_and_nothing_when_it_cannot_run() {
        // Not ignored here unless this test run was started with nohup: either way the child agrees with the probe.
        assert_eq!(super::hangup_ignored_by_child(super::PROBE_SHELL), Some(super::hangup_ignored()));
        assert_eq!(super::hangup_ignored_by_child("hangar-no-such-shell"), None);
        assert!(std::path::Path::new(super::PROBE_SHELL).is_absolute(), "never a shell found on PATH");
    }

    #[test]
    fn the_ignored_mask_of_a_status_text_is_read_for_sighup() {
        assert_eq!(super::sighup_ignored_in("Name:\tx\nSigIgn:\t0000000000000001\nSigCgt:\t0\n"), Some(true));
        assert_eq!(super::sighup_ignored_in("SigIgn:\t0000000000001000\n"), Some(false));
        assert_eq!(super::sighup_ignored_in("SigIgn:\tzz\n"), None);
        assert_eq!(super::sighup_ignored_in("Name:\tx\n"), None);
    }

    /// On Linux the answer comes from the kernel's own record, the same one the shell probe finds.
    #[cfg(target_os = "linux")]
    #[test]
    fn on_linux_the_proc_status_agrees_with_the_shell_probe() {
        // The same retried probe the product uses, so a shell that cannot start for a moment (a full process table) is not a failure.
        let shell = super::retried(super::PROBE_TRIES, super::PROBE_PAUSE, || super::hangup_ignored_by_child(super::PROBE_SHELL));
        assert_eq!(super::ignored_in_proc_status(), shell);
    }

    /// A probe that cannot start the shell is tried again, and gives up (unknown) only after the last try.
    #[test]
    fn a_probe_that_fails_to_start_is_tried_again_and_gives_up_after_the_last_try() {
        let pause = Duration::ZERO;
        let mut calls = 0;
        let answer = super::retried(5, pause, || {
            calls += 1;
            (calls == 3).then_some(true)
        });
        assert_eq!((answer, calls), (Some(true), 3), "stops at the first answer");
        let mut calls = 0;
        let answer = super::retried(5, pause, || {
            calls += 1;
            None
        });
        assert_eq!((answer, calls), (None, 5), "unknown after every try failed");
    }

    /// lifecycle2-4: the startup answer is taken by the time the stop signals are registered, never while a run's tool
    /// works (checked on the state, not on how long it took).
    #[tokio::test]
    async fn the_stop_signals_are_registered_after_the_startup_answer_is_taken() {
        let stop = super::Stop::install();
        assert!(super::startup_signals_noted(), "registering takes the answer first");
        assert!(stop.term.is_some(), "SIGTERM is registered");
    }

    /// life3-1: `signal()` registers when it is called, so a signal that arrives before the future is first polled
    /// (while a run starts) is a stop, not the default action.
    #[tokio::test]
    async fn the_stop_is_registered_when_signal_is_called_not_when_it_is_polled() {
        let stop = super::signal();
        if super::hangup_ignored() {
            return; // started with SIGHUP ignored: the case is covered by the nohup test
        }
        hang_up_on_self();
        tokio::time::timeout(Duration::from_secs(10), stop).await.expect("stopped by a hangup sent before the first poll");
    }

    #[tokio::test]
    async fn a_sign_out_from_another_process_reaches_the_live_feeds() {
        let t = tempfile::tempdir().expect("tempdir");
        let code = hangar_engine::authority::new_code(t.path()).expect("code");
        hangar_engine::authority::claim(t.path(), &code, "Safari").expect("session");
        let bus = hangar_engine::bus::Bus::default();
        let mut feed = bus.subscribe();
        let watcher = tokio::spawn(super::watch_sessions(t.path().to_path_buf(), bus, Duration::from_millis(20)));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(feed.try_recv().is_err(), "nothing changed, nothing said");
        // What `hangar open --rotate` does, in its own process.
        hangar_engine::authority::rotate(t.path()).expect("rotated");
        let change = tokio::time::timeout(Duration::from_secs(5), feed.recv()).await.expect("told in time").expect("change");
        assert_eq!(change.kind, "session");
        watcher.abort();
    }
}
