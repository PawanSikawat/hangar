//! Talk it through (#86): the conversation behind New… when the owner has only a rough idea. Every call is the engine's;
//! nothing here writes to the home. Save is `POST /automations/describe/save`, with the draft the conversation ended in.

use axum::Json;
use axum::extract::{Path, State};
use hangar_engine::Engine;
use hangar_engine::talk::{TalkReply, TalkSummary, TalkView};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::ApiResult;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartBody {
    text: String,
    /// "Talk it through": start the conversation even when nothing is missing.
    #[serde(default)]
    talk: bool,
    #[serde(default)]
    flow: Option<String>,
}

pub async fn start(State(e): State<Engine>, Json(b): Json<StartBody>) -> ApiResult<TalkView> {
    Ok(Json(e.talk_start(&b.text, b.talk, b.flow.as_deref()).await?))
}

pub async fn list(State(e): State<Engine>) -> ApiResult<Vec<TalkSummary>> {
    Ok(Json(e.talk_list().await?))
}

pub async fn get(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<TalkView> {
    Ok(Json(e.talk_get(&id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplyBody {
    #[serde(default)]
    answers: Vec<String>,
    #[serde(default)]
    confirmed: bool,
    #[serde(default)]
    say: String,
    #[serde(default)]
    decline_extends: bool,
}

pub async fn reply(State(e): State<Engine>, Path(id): Path<String>, Json(b): Json<ReplyBody>) -> ApiResult<TalkView> {
    Ok(Json(
        e.talk_reply(&id, TalkReply { answers: b.answers, confirmed: b.confirmed, say: b.say, decline_extends: b.decline_extends }).await?,
    ))
}

pub async fn draft(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<TalkView> {
    Ok(Json(e.talk_draft_now(&id).await?))
}

pub async fn discard(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Value> {
    e.talk_discard(&id).await?;
    Ok(Json(json!({ "discarded": id })))
}
