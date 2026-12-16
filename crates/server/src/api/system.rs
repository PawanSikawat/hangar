//! App-wide routes: meta, overview, live events, health, audit, reload, pause.

use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::extract::{Query, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use hangar_core::Problem;
use hangar_core::model::HealthReport;
use hangar_engine::Engine;
use hangar_engine::overview::Overview;
use hangar_store::AuditFilter;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

use crate::error::ApiResult;

pub async fn meta(State(e): State<Engine>) -> Json<Value> {
    let reg = e.registry();
    Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "home": e.layout().root().display().to_string(),
        "settings": reg.settings,
    }))
}

pub async fn overview(State(e): State<Engine>) -> ApiResult<Overview> {
    Ok(Json(e.overview().await?))
}

/// Server-sent events: `{kind, id}` per change. Lagging clients get a `resync`.
/// Live connections open at once. The UI shares one across all its tabs, so
/// this only stops a runaway client from holding unbounded subscriptions.
const MAX_LIVE: usize = 32;
static LIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One open live connection; closing it frees the slot.
struct LiveSlot;

impl Drop for LiveSlot {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

pub async fn events(State(e): State<Engine>) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    if LIVE.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= MAX_LIVE {
        LIVE.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        return (axum::http::StatusCode::SERVICE_UNAVAILABLE, "too many live connections").into_response();
    }
    let slot = LiveSlot;
    let stream = BroadcastStream::new(e.bus().subscribe()).map(move |msg| {
        let _held = &slot;
        Ok::<_, Infallible>(match msg {
            Ok(change) => Event::default().event("change").json_data(change).unwrap_or_else(|_| Event::default().event("resync")),
            Err(_) => Event::default().event("resync").data("{}"),
        })
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))).into_response()
}

#[derive(Serialize)]
pub struct HealthView {
    reports: Vec<HealthReport>,
    problems: Vec<Problem>,
}

/// Cached reports, computing any that are missing.
pub async fn health(State(e): State<Engine>) -> Json<HealthView> {
    let reg = e.registry();
    let subjects: Vec<String> =
        std::iter::once("app".to_string()).chain(reg.automations.keys().map(|id| format!("automation:{id}"))).collect();
    let reports = if subjects.iter().all(|s| e.cached_health(s).is_some()) {
        subjects.iter().filter_map(|s| e.cached_health(s)).collect()
    } else {
        e.health_all().await
    };
    Json(HealthView { reports, problems: reg.problems.clone() })
}

pub async fn recheck_health(State(e): State<Engine>) -> Json<HealthView> {
    let reports = e.health_all().await;
    Json(HealthView { reports, problems: e.registry().problems.clone() })
}

#[derive(Deserialize)]
pub struct AuditQuery {
    subject: Option<String>,
    actor: Option<String>,
    limit: Option<usize>,
}

pub async fn audit(State(e): State<Engine>, Query(q): Query<AuditQuery>) -> ApiResult<Vec<hangar_core::model::AuditEntry>> {
    Ok(Json(e.store().list_audit(AuditFilter { subject: q.subject, actor: q.actor, limit: q.limit }).await?))
}

pub async fn reload(State(e): State<Engine>) -> Json<Value> {
    let reg = e.reload();
    Json(json!({ "automations": reg.automations.len(), "problems": reg.problems }))
}

#[derive(Deserialize)]
pub struct PauseBody {
    paused: bool,
}

pub async fn pause_all(State(e): State<Engine>, Json(b): Json<PauseBody>) -> ApiResult<Value> {
    e.set_paused_all(b.paused).await?;
    Ok(Json(json!({ "paused": b.paused })))
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
pub struct CostsQuery {
    months: Option<usize>,
}

/// The spend ledger (#5): this month and the ones before.
pub async fn costs(
    axum::extract::State(e): axum::extract::State<hangar_engine::Engine>,
    axum::extract::Query(q): axum::extract::Query<CostsQuery>,
) -> crate::error::ApiResult<hangar_engine::budget::Ledger> {
    Ok(axum::Json(e.ledger(q.months.unwrap_or(3)).await?))
}
