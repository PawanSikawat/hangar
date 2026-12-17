//! The owner's profile (#17): values with where each is used; add, change,
//! remove one at a time (checked by type, undone if a definition would break).

use axum::Json;
use axum::extract::{Path, State};
use hangar_core::profile::ValueType;
use hangar_engine::Engine;
use hangar_engine::profile::ProfileView;
use serde::Deserialize;

use crate::error::ApiResult;

pub async fn get(State(e): State<Engine>) -> ApiResult<ProfileView> {
    Ok(Json(e.profile()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddBody {
    key: String,
    value: String,
    #[serde(default, rename = "type")]
    ty: Option<ValueType>,
    #[serde(default)]
    description: Option<String>,
}

pub async fn add(State(e): State<Engine>, Json(b): Json<AddBody>) -> ApiResult<ProfileView> {
    Ok(Json(e.set_profile_value(&b.key, &b.value, b.ty, b.description.as_deref(), true).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetBody {
    value: String,
    #[serde(default, rename = "type")]
    ty: Option<ValueType>,
    #[serde(default)]
    description: Option<String>,
}

pub async fn set(State(e): State<Engine>, Path(key): Path<String>, Json(b): Json<SetBody>) -> ApiResult<ProfileView> {
    Ok(Json(e.set_profile_value(&key, &b.value, b.ty, b.description.as_deref(), false).await?))
}

pub async fn remove(State(e): State<Engine>, Path(key): Path<String>) -> ApiResult<ProfileView> {
    Ok(Json(e.remove_profile_value(&key).await?))
}
