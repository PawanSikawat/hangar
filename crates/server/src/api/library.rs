//! The library: skills, guidelines, knowledge, connectors and actions.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use hangar_core::spec::Doc;
use hangar_engine::Engine;
use hangar_engine::catalog::CatalogEntry;
use hangar_engine::definitions::TagTarget;
use hangar_engine::describe::DescStatus;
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

/// A definition's view with where its description stands.
#[derive(Serialize)]
pub struct WithDesc<T: Serialize> {
    #[serde(flatten)]
    view: T,
    description_status: Option<DescStatus>,
}

pub(crate) async fn with_desc<T: Serialize>(e: &Engine, target: &TagTarget, view: T) -> WithDesc<T> {
    WithDesc { view, description_status: e.description_statuses().await.remove(&target.key()) }
}

pub async fn skill(State(e): State<Engine>, Path(id): Path<String>, Query(o): Query<Owner>) -> ApiResult<WithDesc<DocDetail>> {
    let reg = e.registry();
    let d = find_doc(&reg, "skill", &id, o.automation.as_deref()).ok_or_else(|| ApiError::not_found(format!("skill {id} not found")))?;
    let view = views::doc_detail(&reg, d);
    Ok(Json(with_desc(&e, &TagTarget::Skill { id, automation: o.automation }, view).await))
}

pub async fn guideline(State(e): State<Engine>, Path(id): Path<String>, Query(o): Query<Owner>) -> ApiResult<WithDesc<DocDetail>> {
    let reg = e.registry();
    let d = find_doc(&reg, "guideline", &id, o.automation.as_deref())
        .ok_or_else(|| ApiError::not_found(format!("guideline {id} not found")))?;
    let view = views::doc_detail(&reg, d);
    Ok(Json(with_desc(&e, &TagTarget::Guideline { id, automation: o.automation }, view).await))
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

pub async fn knowledge(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<WithDesc<KnowledgeView>> {
    let reg = e.registry();
    let k = reg.knowledge.get(&id).ok_or_else(|| ApiError::not_found(format!("knowledge {id} not found")))?;
    let state = e.store().knowledge_state(&id).await?;
    let mut view = views::knowledge_view(&reg, k, state);
    // How many recent runs read each remembered version.
    let runs = e.store().list_runs(hangar_store::RunFilter { limit: Some(300), ..Default::default() }).await?;
    for v in &view.state.versions {
        let n = runs
            .iter()
            .filter(|r| r.context.knowledge.iter().any(|kr| kr.id == id && kr.version.as_deref() == Some(v.version.as_str())))
            .count();
        view.read_by.insert(v.version.clone(), n);
    }
    Ok(Json(with_desc(&e, &TagTarget::Knowledge(id), view).await))
}

/// Which definition a describe request is about.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescTarget {
    kind: String,
    id: String,
    #[serde(default)]
    automation: Option<String>,
}

impl DescTarget {
    fn target(self) -> Result<TagTarget, ApiError> {
        Ok(match self.kind.as_str() {
            "automation" => TagTarget::Automation(self.id),
            "skill" => TagTarget::Skill { id: self.id, automation: self.automation },
            "guideline" => TagTarget::Guideline { id: self.id, automation: self.automation },
            "knowledge" => TagTarget::Knowledge(self.id),
            other => return Err(ApiError::bad_request(format!("unknown kind `{other}`"))),
        })
    }
}

/// "Describe again" / "Describe it for me": the default AI tool writes it now.
pub async fn describe(State(e): State<Engine>, Json(b): Json<DescTarget>) -> ApiResult<Value> {
    let d = e.describe(&b.target()?).await?;
    Ok(Json(json!({ "description": d })))
}

/// "Keep mine": your description still fits the changed file.
pub async fn keep_description(State(e): State<Engine>, Json(b): Json<DescTarget>) -> ApiResult<Value> {
    e.keep_description(&b.target()?).await?;
    Ok(Json(json!({ "kept": true })))
}

/// Every definition with what it is for.
pub async fn catalog(State(e): State<Engine>) -> Json<Vec<CatalogEntry>> {
    Json(e.catalog().await)
}

pub async fn refresh_knowledge(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Value> {
    let detail = e.refresh_knowledge(&id).await?;
    Ok(Json(json!({ "detail": detail })))
}

/// The pack's index (#15): counts, skipped files, what changed last.
pub async fn knowledge_index(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::kindex::IndexView> {
    Ok(Json(e.knowledge_index(&id)?))
}

pub async fn reindex_knowledge(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::kindex::IndexReport> {
    // The owner's click: remote sources are fetched and approved (#15 slice 3a).
    Ok(Json(e.reindex_pack(&id).await?))
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
pub struct EntityQuery {
    name: String,
}

/// How many names a pack's code declares (#15 slice 6).
pub async fn knowledge_entities(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::kentity::EntityCount> {
    // A first count scans the pack's code: off the async workers.
    let count =
        tokio::task::spawn_blocking(move || e.entity_count(&id)).await.map_err(|err| hangar_engine::EngineError::Io(err.to_string()))?;
    Ok(Json(count?))
}

/// Where a name is declared in a pack's code, and where the pack mentions it.
pub async fn knowledge_entity(
    State(e): State<Engine>,
    Path(id): Path<String>,
    Query(q): Query<EntityQuery>,
) -> ApiResult<hangar_engine::kentity::Entity> {
    let found = tokio::task::spawn_blocking(move || e.knowledge_entity(&id, &q.name))
        .await
        .map_err(|err| hangar_engine::EngineError::Io(err.to_string()))?;
    Ok(Json(found?))
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
pub struct SearchQuery {
    q: String,
}

pub async fn search_knowledge(
    State(e): State<Engine>,
    Path(id): Path<String>,
    Query(q): Query<SearchQuery>,
) -> ApiResult<Vec<hangar_store::Hit>> {
    Ok(Json(e.search_knowledge(&id, &q.q)?))
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
pub struct NodeQuery {
    key: String,
}

/// A node, with its document's derived values (#15 slice 2).
#[derive(serde::Serialize)]
pub struct NodeView {
    #[serde(flatten)]
    node: hangar_store::Node,
    derived: Vec<hangar_store::Derived>,
    /// Its links inside the pack (#15 slice 4); `None` for a removed node.
    links: Option<hangar_engine::klinks::Links>,
}

pub async fn knowledge_node(State(e): State<Engine>, Path(id): Path<String>, Query(q): Query<NodeQuery>) -> ApiResult<NodeView> {
    let node = e.knowledge_node(&id, &q.key)?;
    let derived = e.derived_of(&id, &node.doc);
    // A removed node has no links; any other failure is shown, never hidden.
    let links = match e.knowledge_links(&id, &q.key) {
        Ok(l) => Some(l),
        Err(hangar_engine::EngineError::NotFound(_)) => None,
        Err(err) => return Err(err.into()),
    };
    Ok(Json(NodeView { node, derived, links }))
}

pub async fn knowledge_derived(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::derive::DeriveView> {
    Ok(Json(e.derived(&id)?))
}

/// Derive now: the owner's click, which approves the prompt and model as they are.
pub async fn derive_knowledge(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::derive::DeriveReport> {
    Ok(Json(e.derive_pack(&id, true).await?))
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
    let mut out = Vec::new();
    for (id, a) in &reg.actions {
        let mut v = views::action_view(&reg, id, a);
        v.page = e.page_action_view(id).await;
        out.push(v);
    }
    Json(out)
}

// ---- tags ---------------------------------------------------------------------------

/// The body of every `PUT …/tags`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagsBody {
    tags: Vec<String>,
    /// The tags the page drew: the save is refused when the file holds others now.
    #[serde(default)]
    expected: Option<Vec<String>>,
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
    Ok(Json(json!({ "tags": e.set_tags_if(&target, body.tags, body.expected).await? })))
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
