//! App-wide routes: meta, overview, live events, health, audit, reload, pause.

use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::extract::{Query, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use hangar_core::model::HealthReport;
use hangar_engine::Engine;
use hangar_engine::overview::Overview;
use hangar_store::AuditFilter;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

use crate::error::ApiResult;

/// The version for anyone; the home path and the settings only with a live session
/// (#40 Y4-F06: the locked page needs only the version, and a loopback caller
/// without a session must not learn the owner's paths, budgets or `pass_env`).
pub async fn meta(State(e): State<Engine>, req: axum::extract::Request) -> Json<Value> {
    let version = env!("CARGO_PKG_VERSION");
    let signed_in = crate::guard::token_of(&req).is_some_and(|t| hangar_engine::authority::check(e.layout().root(), &t));
    if !signed_in {
        return Json(json!({ "version": version }));
    }
    let reg = e.registry();
    Json(json!({
        "version": version,
        // What the desktop notification target is called in the UI: "This Mac" on macOS, "This computer" elsewhere (#51).
        "os": std::env::consts::OS,
        "home": e.layout().root().display().to_string(),
        "settings": reg.settings,
    }))
}

pub async fn overview(State(e): State<Engine>) -> ApiResult<Overview> {
    Ok(Json(e.overview().await?))
}

/// Today (#49): now, since this browser last looked, next. Reads only; marking it seen is [`seen`].
pub async fn today(
    State(e): State<Engine>,
    headers: axum::http::HeaderMap,
    Query(q): Query<TodayQuery>,
) -> Json<hangar_engine::today::Today> {
    // `since` is the page keeping its own starting point across refreshes, so news it already shows
    // does not vanish when another refresh finds it seen.
    // What the page says about "since" comes from the browser's own stored last-seen, never from the query.
    let stored = crate::guard::token_in(&headers).and_then(|t| hangar_engine::authority::last_seen(e.layout().root(), &t));
    // A page that passes its starting point back says whether it was a stored last-seen: the stored one moves
    // mid-visit (once the page counts as seen), the starting point and its wording do not.
    let known = if q.since.is_some() { q.known.unwrap_or(false) } else { stored.is_some() };
    Json(e.today_since(q.since.or(stored), known).await)
}

#[derive(Deserialize)]
pub struct TodayQuery {
    since: Option<chrono::DateTime<chrono::Utc>>,
    /// With `since`: whether it was this browser's stored last-seen (the wording), as the first draw said.
    known: Option<bool>,
}

#[derive(Deserialize)]
pub struct SeenBody {
    /// The `generated_at` of the Today the owner was looking at: news that arrived after is not marked.
    through: chrono::DateTime<chrono::Utc>,
}

/// The owner has looked at Today up to `through` (the page says so after it was visible for a while,
/// never on a background refresh). Per session; only moves forward.
pub async fn seen(State(e): State<Engine>, headers: axum::http::HeaderMap, Json(b): Json<SeenBody>) -> ApiResult<Value> {
    let token = crate::guard::token_in(&headers).unwrap_or_default();
    Ok(Json(json!({ "last_seen": e.mark_today_seen(&token, b.through).await? })))
}

/// What waits on the owner besides drafts and suggestions (#28), critical first.
pub async fn needs(State(e): State<Engine>) -> ApiResult<Vec<hangar_core::needs::Need>> {
    Ok(Json(e.needs().await))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerBody {
    choice: String,
}

/// Answer a need row's question on the spot (#62), on the row as it was drawn (`X-Hangar-Seen`).
pub async fn answer_need(
    State(e): State<Engine>,
    axum::extract::Path(key): axum::extract::Path<String>,
    seen: crate::extract::Seen,
    Json(b): Json<AnswerBody>,
) -> ApiResult<Value> {
    Ok(Json(e.answer_need(&key, &b.choice, seen.as_deref()).await?))
}

/// Server-sent events: `{kind, id}` per change. Lagging clients get a `resync`.
/// Live connections open at once. The UI shares one across all its tabs, so
/// this only stops a runaway client from holding unbounded subscriptions.
/// Counted per engine, so two servers (or tests) in one process never share it.
const MAX_LIVE: usize = 32;

/// The feed ends at the first message after its session does (signed out everywhere).
pub async fn events(State(e): State<Engine>, req: axum::extract::Request) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    let Some(slot) = e.claim_live(MAX_LIVE) else {
        return (axum::http::StatusCode::SERVICE_UNAVAILABLE, "too many live connections").into_response();
    };
    // Inside the nested router the path is `/events`: read the query itself.
    let token = crate::guard::query_token(req.uri()).unwrap_or_default();
    let root = e.layout().root().to_path_buf();
    let live = BroadcastStream::new(e.bus().subscribe()).take_while(move |msg| {
        let stopping = matches!(msg, Ok(c) if c.kind == hangar_engine::bus::SHUTDOWN);
        !stopping && hangar_engine::authority::check(&root, &token)
    });
    let stream = live.map(move |msg| {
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
    problems: Vec<hangar_engine::fix::ProblemView>,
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
    Json(HealthView { reports, problems: e.problem_views(None) })
}

pub async fn recheck_health(State(e): State<Engine>) -> Json<HealthView> {
    let reports = e.health_all().await;
    Json(HealthView { reports, problems: e.problem_views(None) })
}

#[derive(Deserialize)]
pub struct AuditQuery {
    subject: Option<String>,
    actor: Option<String>,
    limit: Option<usize>,
    /// The id of the oldest entry already shown: the page continues with the entries before it.
    before: Option<String>,
}

pub async fn audit(State(e): State<Engine>, Query(q): Query<AuditQuery>) -> ApiResult<Vec<hangar_core::model::AuditEntry>> {
    Ok(Json(
        e.store()
            .list_audit(AuditFilter { subject: q.subject, actor: q.actor, limit: q.limit, action_prefix: None, before: q.before })
            .await?,
    ))
}

pub async fn reload(State(e): State<Engine>) -> Json<Value> {
    let reg = e.reload();
    Json(json!({ "automations": reg.automations.len(), "problems": reg.problems }))
}

#[derive(Deserialize)]
pub struct PauseBody {
    paused: bool,
}

pub async fn pause_all(
    State(e): State<Engine>,
    from: Option<axum::Extension<crate::guard::FromApp>>,
    Json(b): Json<PauseBody>,
) -> ApiResult<Value> {
    e.set_paused_all_via(b.paused, super::app::via(&from)).await?;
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

#[derive(serde::Deserialize)]
pub struct SessionBody {
    code: String,
}

/// Trade the one-time code from `hangar open` for a session token (#10).
pub async fn open_session(
    axum::extract::State(e): axum::extract::State<hangar_engine::Engine>,
    headers: axum::http::HeaderMap,
    axum::Json(b): axum::Json<SessionBody>,
) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    let agent = headers.get(axum::http::header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let label = ["Firefox", "Edg", "Chrome", "Safari"]
        .into_iter()
        .find(|b| agent.contains(b))
        .map_or("a browser", |b| if b == "Edg" { "Edge" } else { b });
    match e.open_session(b.code.trim(), label).await {
        Some(token) => axum::Json(serde_json::json!({ "token": token })).into_response(),
        None => (
            axum::http::StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({ "error": "That link has expired or was used. Run `hangar open` again.", "auth": true })),
        )
            .into_response(),
    }
}

/// Whether this page holds a session.
pub async fn session(
    axum::extract::State(e): axum::extract::State<hangar_engine::Engine>,
    headers: axum::http::HeaderMap,
) -> axum::Json<serde_json::Value> {
    let authed = headers
        .get(crate::guard::TOKEN_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| hangar_engine::authority::check(e.layout().root(), t));
    axum::Json(serde_json::json!({ "authed": authed }))
}

/// Every browser's session (never a token), last used first, marking the one asking.
pub async fn sessions(
    axum::extract::State(e): axum::extract::State<hangar_engine::Engine>,
    headers: axum::http::HeaderMap,
) -> axum::Json<Vec<serde_json::Value>> {
    let mine = headers.get(crate::guard::TOKEN_HEADER).and_then(|v| v.to_str().ok()).map(hangar_engine::authority::session_id);
    let mut list = hangar_engine::authority::sessions(e.layout().root());
    list.sort_by_key(|s| std::cmp::Reverse(s.last_used));
    axum::Json(
        list.into_iter()
            .map(|s| serde_json::json!({ "current": mine.as_deref() == Some(s.id.as_str()), "id": s.id, "label": s.label, "created_at": s.created_at, "last_used": s.last_used, "scope": s.scope }))
            .collect(),
    )
}

/// Sign every browser out, this one included.
pub async fn rotate_sessions(
    axum::extract::State(e): axum::extract::State<hangar_engine::Engine>,
) -> crate::error::ApiResult<serde_json::Value> {
    let n = e.rotate_sessions("me").await?;
    Ok(axum::Json(serde_json::json!({ "signed_out": n })))
}

/// Recompute the audit log's hash chain.
pub async fn verify_audit(
    axum::extract::State(e): axum::extract::State<hangar_engine::Engine>,
) -> crate::error::ApiResult<hangar_store::ChainCheck> {
    Ok(axum::Json(e.store().verify_audit().await.map_err(hangar_engine::EngineError::from)?))
}

/// Every definition problem, with its key and Hangar's own fix in words (#14 slice 16).
pub async fn problems(State(e): State<Engine>) -> Json<Vec<hangar_engine::fix::ProblemView>> {
    Json(e.problem_views(None))
}

#[derive(Debug, Deserialize)]
pub struct FixQuery {
    file: String,
    key: String,
}

/// Fix…: Hangar's own fix as the exact change, and what asking would send.
pub async fn fix_preview(State(e): State<Engine>, Query(q): Query<FixQuery>) -> ApiResult<hangar_engine::fix::FixView> {
    Ok(Json(e.fix_preview(&q.file, &q.key).await?))
}

/// Ask the default AI tool for a fix of the lines around the problem (a spend).
pub async fn fix_ask(State(e): State<Engine>, Json(b): Json<FixQuery>) -> ApiResult<hangar_engine::fix::FixView> {
    Ok(Json(e.ask_fix(&b.file, &b.key).await?))
}

#[derive(Debug, Deserialize)]
pub struct FixApply {
    file: String,
    key: String,
    hash: String,
    #[serde(default)]
    fix_id: Option<String>,
}

/// Fix all safe (#74): what it would apply now, and what stays out. Writes nothing to a definition; judging the pending
/// grant suggestions again can mark one stale, as every list of them does.
pub async fn fix_all(State(e): State<Engine>) -> ApiResult<hangar_engine::fixall::SafeFixes> {
    Ok(Json(e.safe_fixes().await?))
}

/// The same list, as the preview the owner confirms (the opening is counted for the friction log).
pub async fn fix_all_preview(State(e): State<Engine>) -> ApiResult<hangar_engine::fixall::SafeFixes> {
    Ok(Json(e.safe_fixes_preview().await?))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixAllApply {
    fixes: Vec<hangar_engine::fixall::Pick>,
}

/// Apply the fixes the owner confirmed, each on its own: one that is stale or would not load writes nothing.
pub async fn fix_all_apply(State(e): State<Engine>, Json(b): Json<FixAllApply>) -> ApiResult<hangar_engine::fixall::Applied> {
    Ok(Json(e.apply_safe_fixes(&b.fixes).await?))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixAllUndo {
    batch: String,
    /// One fix of the batch, or all of it.
    #[serde(default)]
    fix: Option<String>,
}

/// Undo a Fix all safe batch (or one fix of it): each file goes back exactly, only while it is as the fix left it.
pub async fn fix_all_undo(State(e): State<Engine>, Json(b): Json<FixAllUndo>) -> ApiResult<hangar_engine::fixall::Undone> {
    Ok(Json(e.undo_safe_fixes(&b.batch, b.fix.as_deref()).await?))
}

/// Apply the previewed fix; kept only if the problem goes and nothing else breaks.
pub async fn fix_apply(State(e): State<Engine>, Json(b): Json<FixApply>) -> ApiResult<hangar_engine::fix::FixView> {
    Ok(Json(e.apply_fix(&b.file, &b.key, &b.hash, b.fix_id.as_deref()).await?))
}
