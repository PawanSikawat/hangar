//! Hangar's local HTTP server: the JSON API under `/api`, live updates as
//! server-sent events, and the web UI embedded in the binary.
//!
//! The server only adapts HTTP to the engine; behaviour lives in `hangar-engine`.
//! Handlers are grouped by area, one module each, mirroring the UI's sidebar.

mod api;
mod assets;
mod error;
mod extract;
mod guard;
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
    let stop = async {
        signal().await;
        // The stop waits for connections and runs; a second Ctrl+C (or
        // SIGTERM) does not: it ends Hangar at once, and the next start
        // recovers what was left running.
        tokio::spawn(async {
            signal().await;
            tracing::warn!("stopping at once");
            std::process::exit(130);
        });
    };
    serve_until(engine, addr, stop, GRACE).await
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

/// Ctrl+C or SIGTERM, whichever comes first (also what a foreground `hangar run` stops on).
pub async fn signal() {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
        Ok(mut term) => {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
        }
        Err(_) => {
            let _ = tokio::signal::ctrl_c().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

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
