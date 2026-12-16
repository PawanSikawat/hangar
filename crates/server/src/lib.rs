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

/// Serve until the process is stopped.
pub async fn serve(engine: Engine, addr: SocketAddr) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let bound = listener.local_addr()?;
    // `hangar open` reads where it listens; a code a stop left behind is gone (#10).
    hangar_engine::authority::started(engine.layout().root(), &bound.to_string())?;
    tracing::info!("Hangar is listening on http://{bound}");
    axum::serve(listener, router(engine)).with_graceful_shutdown(shutdown()).await
}

async fn shutdown() {
    let _ = tokio::signal::ctrl_c().await;
}
