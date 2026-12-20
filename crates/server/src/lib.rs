//! Hangar's local HTTP server: the JSON API under `/api`, live updates as
//! server-sent events, and the web UI embedded in the binary.
//!
//! The server only adapts HTTP to the engine; behaviour lives in `hangar-engine`.
//! Handlers are grouped by area, one module each, mirroring the UI's sidebar.

mod api;
mod assets;
mod error;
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
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let bound = listener.local_addr()?;
    // `hangar open` reads where it listens; a code a stop left behind is gone (#10).
    hangar_engine::authority::started(engine.layout().root(), &bound.to_string())?;
    tracing::info!("Hangar is listening on http://{bound}");
    let bus = engine.bus().clone();
    let (drain, drained) = tokio::sync::oneshot::channel::<()>();
    let server = std::future::IntoFuture::into_future(axum::serve(listener, router(engine)).with_graceful_shutdown(async move {
        let _ = drained.await;
    }));
    tokio::pin!(server);
    tokio::select! {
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
