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
    Router::new().nest("/api", api::routes()).fallback(assets::serve).layer(axum::middleware::from_fn(guard::local_only)).with_state(engine)
}

/// Serve until the process is stopped.
pub async fn serve(engine: Engine, addr: SocketAddr) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("Hangar is listening on http://{}", listener.local_addr()?);
    axum::serve(listener, router(engine)).with_graceful_shutdown(shutdown()).await
}

async fn shutdown() {
    let _ = tokio::signal::ctrl_c().await;
}
