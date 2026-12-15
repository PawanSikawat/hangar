//! The library: skills, guidelines, knowledge, connectors and actions.

use axum::Json;
use axum::extract::{Path, Query, State};
use hangar_core::spec::Doc;
use hangar_engine::Engine;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::ApiError;
use crate::error::ApiResult;
use crate::views::{self, ActionView, ConnectorView, DocBrief, DocDetail, KnowledgeView};

/// Optional `?automation=<id>` selecting a local document.
#[derive(Deserialize)]
pub struct Owner {
    automation: Option<String>,
}

/// Global documents followed by every automation's local ones.
fn all_docs<'a>(globals: impl Iterator<Item = &'a Doc>, locals: impl Iterator<Item = &'a Doc>) -> Vec<DocBrief> {
    globals.chain(locals).map(DocBrief::from).collect()
}

pub async fn skills(State(e): State<Engine>) -> Json<Vec<DocBrief>> {
    let reg = e.registry();
    Json(all_docs(reg.skills.values(), reg.automations.values().flat_map(|a| a.local_skills.values())))
}

pub async fn guidelines(State(e): State<Engine>) -> Json<Vec<DocBrief>> {
    let reg = e.registry();
    Json(all_docs(reg.guidelines.values(), reg.automations.values().flat_map(|a| a.local_guidelines.values())))
}

fn find_doc<'a>(reg: &'a hangar_core::Registry, kind: &str, id: &str, owner: Option<&str>) -> Option<&'a Doc> {
    match owner {
        Some(a) => {
            let a = reg.automations.get(a)?;
            if kind == "skill" { a.local_skills.get(id) } else { a.local_guidelines.get(id) }
        }
        None => {
            if kind == "skill" {
                reg.skills.get(id)
            } else {
                reg.guidelines.get(id)
            }
        }
    }
}

pub async fn skill(State(e): State<Engine>, Path(id): Path<String>, Query(o): Query<Owner>) -> ApiResult<DocDetail> {
    let reg = e.registry();
    find_doc(&reg, "skill", &id, o.automation.as_deref())
        .map(|d| Json(views::doc_detail(&reg, d)))
        .ok_or_else(|| ApiError::not_found(format!("skill {id} not found")))
}

pub async fn guideline(State(e): State<Engine>, Path(id): Path<String>, Query(o): Query<Owner>) -> ApiResult<DocDetail> {
    let reg = e.registry();
    find_doc(&reg, "guideline", &id, o.automation.as_deref())
        .map(|d| Json(views::doc_detail(&reg, d)))
        .ok_or_else(|| ApiError::not_found(format!("guideline {id} not found")))
}

pub async fn knowledge_list(State(e): State<Engine>) -> ApiResult<Vec<KnowledgeView>> {
    let reg = e.registry();
    let mut out = Vec::new();
    for k in reg.knowledge.values() {
        let state = e.store().knowledge_state(&k.id).await?;
        out.push(views::knowledge_view(&reg, k, state));
    }
    Ok(Json(out))
}

pub async fn knowledge(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<KnowledgeView> {
    let reg = e.registry();
    let k = reg.knowledge.get(&id).ok_or_else(|| ApiError::not_found(format!("knowledge {id} not found")))?;
    let state = e.store().knowledge_state(&id).await?;
    Ok(Json(views::knowledge_view(&reg, k, state)))
}

pub async fn refresh_knowledge(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Value> {
    let detail = e.refresh_knowledge(&id).await?;
    Ok(Json(json!({ "detail": detail })))
}

pub async fn connectors(State(e): State<Engine>) -> Json<Vec<ConnectorView>> {
    let reg = e.registry();
    Json(
        reg.connectors
            .iter()
            .map(|(id, c)| ConnectorView {
                id: id.clone(),
                name: c.name.clone(),
                description: c.description.clone(),
                levels: c.levels.clone(),
                check: c.check.clone(),
                used_by: reg.used_by("connector", id).into_iter().map(String::from).collect(),
            })
            .collect(),
    )
}

pub async fn actions(State(e): State<Engine>) -> Json<Vec<ActionView>> {
    let reg = e.registry();
    Json(reg.actions.iter().map(|(id, a)| views::action_view(&reg, id, a)).collect())
}
