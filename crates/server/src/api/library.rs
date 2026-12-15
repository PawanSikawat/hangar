//! The library: skills, guidelines, knowledge, connectors and actions.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use hangar_core::spec::Doc;
use hangar_engine::Engine;
use hangar_engine::definitions::TagTarget;
use serde::{Deserialize, Serialize};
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

// ---- tags ---------------------------------------------------------------------------

/// The body of every `PUT …/tags`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagsBody {
    tags: Vec<String>,
}

/// One tag and how many definitions of each kind carry it.
#[derive(Serialize, Default)]
pub struct TagCount {
    tag: String,
    automations: usize,
    skills: usize,
    guidelines: usize,
    knowledge: usize,
    total: usize,
}

/// Every tag used under Build, most used first.
pub async fn tags(State(e): State<Engine>) -> Json<Vec<TagCount>> {
    let reg = e.registry();
    let mut counts: BTreeMap<String, TagCount> = BTreeMap::new();
    let mut add = |tags: &[String], field: fn(&mut TagCount) -> &mut usize| {
        for t in tags {
            let c = counts.entry(t.clone()).or_insert_with(|| TagCount { tag: t.clone(), ..Default::default() });
            *field(c) += 1;
            c.total += 1;
        }
    };
    for a in reg.automations.values() {
        add(&a.spec.tags, |c| &mut c.automations);
        a.local_skills.values().for_each(|d| add(&d.tags, |c| &mut c.skills));
        a.local_guidelines.values().for_each(|d| add(&d.tags, |c| &mut c.guidelines));
    }
    reg.skills.values().for_each(|d| add(&d.tags, |c| &mut c.skills));
    reg.guidelines.values().for_each(|d| add(&d.tags, |c| &mut c.guidelines));
    reg.knowledge.values().for_each(|k| add(&k.spec.tags, |c| &mut c.knowledge));
    let mut out: Vec<TagCount> = counts.into_values().collect();
    out.sort_by(|a, b| b.total.cmp(&a.total).then_with(|| a.tag.cmp(&b.tag)));
    Json(out)
}

async fn set_tags(e: &Engine, target: TagTarget, body: TagsBody) -> ApiResult<Value> {
    Ok(Json(json!({ "tags": e.set_tags(&target, body.tags).await? })))
}

pub async fn set_skill_tags(
    State(e): State<Engine>,
    Path(id): Path<String>,
    Query(o): Query<Owner>,
    Json(b): Json<TagsBody>,
) -> ApiResult<Value> {
    set_tags(&e, TagTarget::Skill { id, automation: o.automation }, b).await
}

pub async fn set_guideline_tags(
    State(e): State<Engine>,
    Path(id): Path<String>,
    Query(o): Query<Owner>,
    Json(b): Json<TagsBody>,
) -> ApiResult<Value> {
    set_tags(&e, TagTarget::Guideline { id, automation: o.automation }, b).await
}

pub async fn set_knowledge_tags(State(e): State<Engine>, Path(id): Path<String>, Json(b): Json<TagsBody>) -> ApiResult<Value> {
    set_tags(&e, TagTarget::Knowledge(id), b).await
}

pub async fn set_automation_tags(State(e): State<Engine>, Path(id): Path<String>, Json(b): Json<TagsBody>) -> ApiResult<Value> {
    set_tags(&e, TagTarget::Automation(id), b).await
}
