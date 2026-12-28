//! The menu bar app (#91): the counts it shows, and the shortcut the console sets for it.
//!
//! The app's own session may call `status`, `items::capture` and `system::pause_all` and nothing else
//! (`crate::guard::APP_ROUTES`); `set_hotkey` is the console's.

use axum::Json;
use axum::extract::State;
use hangar_engine::Engine;
use hangar_engine::app::AppStatus;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::ApiResult;

/// `GET /api/app/status`: the Inbox's count (the one the console's badge shows), the critical ones, whether everything
/// is paused or away, and the capture shortcut. Never the text of anything.
pub async fn status(State(e): State<Engine>, from: Option<axum::Extension<crate::guard::FromApp>>) -> ApiResult<AppStatus> {
    Ok(Json(e.app_status(from.is_some()).await?))
}

/// `GET /api/app/info`: the menu bar app as Settings shows it (a browser's session only).
pub async fn info(State(e): State<Engine>) -> Json<hangar_engine::app::MenuBarView> {
    Json(e.menubar_view())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HotkeyBody {
    hotkey: String,
}

/// `PUT /api/app/hotkey`: the `capture_hotkey` line of `hangar.yaml`. The app picks it up from its next status.
pub async fn set_hotkey(State(e): State<Engine>, Json(b): Json<HotkeyBody>) -> ApiResult<Value> {
    e.set_capture_hotkey(&b.hotkey).await?;
    Ok(Json(json!({ "hotkey": e.registry().settings.capture_hotkey })))
}

/// Which way a request came, for the audit entry: `menu-bar` when the guard let it through as the app's session, nothing
/// for a browser's.
pub fn via(from: &Option<axum::Extension<crate::guard::FromApp>>) -> Option<&'static str> {
    from.as_ref().map(|_| "menu-bar")
}
