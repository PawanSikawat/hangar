//! `/api` routes, one module per area.

mod agents;
mod automations;
mod drafts;
mod items;
mod library;
mod profile;
mod proposals;
mod runs;
mod suggestions;
mod system;

use axum::Router;
use axum::routing::{get, patch, post, put};
use hangar_engine::Engine;

pub fn routes() -> Router<Engine> {
    Router::new()
        // system
        .route("/meta", get(system::meta))
        .route("/overview", get(system::overview))
        .route("/events", get(system::events))
        .route("/health", get(system::health).post(system::recheck_health))
        .route("/audit", get(system::audit))
        .route("/definitions/problems", get(system::problems))
        .route("/definitions/fix", get(system::fix_preview))
        .route("/definitions/fix/ask", post(system::fix_ask))
        .route("/definitions/fix/apply", post(system::fix_apply))
        .route("/audit/verify", get(system::verify_audit))
        .route("/session", get(system::session).post(system::open_session))
        .route("/profile", get(profile::get).post(profile::add))
        .route("/profile/{key}", axum::routing::put(profile::set).delete(profile::remove))
        .route("/sessions", get(system::sessions))
        .route("/sessions/rotate", post(system::rotate_sessions))
        .route("/costs", get(system::costs))
        .route("/reload", post(system::reload))
        .route("/pause", post(system::pause_all))
        // automations
        .route("/agents", get(agents::list))
        .route("/agents/default", put(agents::set_default))
        .route("/agents/{id}", put(agents::set_defaults))
        .route("/agents/{id}/verify", post(agents::verify))
        .route("/automations", get(automations::list))
        .route("/automations/{id}", get(automations::detail))
        .route("/automations/{id}/runs", post(automations::start))
        .route("/automations/{id}/health", post(automations::health))
        .route("/automations/{id}/pause", post(automations::pause))
        .route("/automations/{id}/poll", post(automations::poll))
        .route("/automations/{id}/tags", put(library::set_automation_tags))
        .route("/automations/{id}/agent", put(automations::set_agent))
        .route("/automations/{id}/events", get(automations::events))
        .route("/automations/{id}/events/{eid}/run", post(automations::run_event))
        .route("/automations/{id}/grants", post(automations::grant))
        // library: skills, guidelines, knowledge, connectors, actions
        .route("/skills", get(library::skills))
        .route("/skills/{id}", get(library::skill))
        .route("/skills/{id}/tags", put(library::set_skill_tags))
        .route("/guidelines", get(library::guidelines))
        .route("/guidelines/{id}", get(library::guideline))
        .route("/guidelines/{id}/tags", put(library::set_guideline_tags))
        .route("/knowledge", get(library::knowledge_list))
        .route("/knowledge/{id}", get(library::knowledge))
        .route("/knowledge/{id}/refresh", post(library::refresh_knowledge))
        .route("/knowledge/{id}/index", get(library::knowledge_index))
        .route("/knowledge/{id}/reindex", post(library::reindex_knowledge))
        .route("/knowledge/{id}/search", get(library::search_knowledge))
        .route("/knowledge/{id}/node", get(library::knowledge_node))
        .route("/knowledge/{id}/derived", get(library::knowledge_derived))
        .route("/knowledge/{id}/derive", post(library::derive_knowledge))
        .route("/knowledge/{id}/tags", put(library::set_knowledge_tags))
        .route("/tags", get(library::tags))
        .route("/catalog", get(library::catalog))
        .route("/describe", post(library::describe))
        .route("/describe/keep", post(library::keep_description))
        .route("/connectors", get(library::connectors))
        .route("/actions", get(library::actions))
        // runs and cases
        .route("/runs", get(runs::list))
        .route("/runs/{id}", get(runs::detail))
        .route("/runs/{id}/transcript", get(runs::transcript))
        .route("/runs/{id}/prompt", get(runs::prompt))
        .route("/runs/{id}/cancel", post(runs::cancel))
        .route("/runs/{id}/retry", post(runs::retry))
        .route("/runs/{id}/not-an-attack", post(runs::not_an_attack))
        .route("/runs/{id}/rerun", post(runs::rerun))
        .route("/runs/{id}/raise", post(runs::raise))
        .route("/runs/{id}/overview", get(runs::overview))
        .route("/cases", get(runs::cases))
        .route("/cases/{id}", get(runs::case))
        .route("/cases/{id}/close", post(runs::close_case))
        .route("/cases/{id}/reopen", post(runs::reopen_case))
        // action items
        .route("/items", get(items::list).post(items::create))
        .route("/items/tags", get(items::tags))
        .route("/items/capture", post(items::capture))
        .route("/items/bulk", post(items::bulk))
        .route("/items/{id}", patch(items::update).delete(items::delete).get(items::get))
        .route("/items/{id}/triage", post(items::triage))
        .route("/items/{id}/too-early", post(items::too_early))
        .route("/triage", get(items::triage_view))
        .route("/triage/rules", post(items::triage_rules))
        .route("/analyse/answers", get(proposals::answers))
        .route("/analyse/rules", post(proposals::analyse_rules))
        .route("/skip-offers", get(proposals::skip_offers))
        .route("/skip-offers/{id}/apply", post(proposals::apply_skip))
        .route("/skip-offers/{id}/keep", post(proposals::keep_suggesting))
        .route("/skip-offers/{id}/undo", post(proposals::undo_skip))
        // drafts (the inbox)
        .route("/proposals", get(proposals::list))
        .route("/proposals/{id}", get(proposals::get))
        .route("/proposals/{id}/accept", post(proposals::accept))
        .route("/proposals/{id}/reject", post(proposals::reject))
        .route("/proposals/{id}/snooze", post(proposals::snooze))
        .route("/proposals/{id}/revert", post(proposals::revert))
        .route("/proposals/{id}/check", get(proposals::check).post(proposals::start_check))
        .route("/automations/{id}/learning", get(proposals::learning))
        .route("/suggestions", get(suggestions::list))
        .route("/suggestions/{id}", get(suggestions::get))
        .route("/suggestions/{id}/apply", post(suggestions::apply))
        .route("/suggestions/{id}/dismiss", post(suggestions::dismiss))
        .route("/suggestions/{id}/undo", post(suggestions::undo))
        .route("/automations/{id}/spend", get(automations::spend))
        .route("/automations/{id}/evals", get(automations::evals))
        .route("/automations/{id}/evals/run", post(automations::run_evals))
        .route("/automations/{id}/model", get(automations::model))
        .route("/automations/{id}/model/check", post(automations::check_model))
        .route("/automations/{id}/model/trial", post(automations::start_trial))
        .route("/automations/{id}/model/trial/stop", post(automations::stop_trial))
        .route("/automations/{id}/gaps", get(automations::gaps))
        .route("/automations/{id}/grants", get(automations::grant_notes))
        .route("/automations/{id}/steps", get(automations::steps))
        .route("/automations/{id}/steps/propose", post(automations::propose_step))
        .route("/automations/{id}/gaps/check", post(automations::check_gaps))
        .route("/automations/{id}/gaps/{key}/dismiss", post(automations::dismiss_gap))
        .route("/eval-sets/{set}/accept", post(automations::accept_evals))
        .route("/automations/{id}/learn", post(proposals::learn))
        .route("/drafts", get(drafts::list))
        .route("/drafts/{id}/approve", post(drafts::approve))
        .route("/drafts/{id}/reject", post(drafts::reject))
        .route("/drafts/{id}/undo", post(drafts::undo))
        .route("/drafts/{id}/send-now", post(drafts::send_now))
        .route("/drafts/{id}/reopen", post(drafts::reopen))
        .route("/drafts/{id}/sent-by-hand", post(drafts::sent_by_hand))
}

/// Split a comma-separated query value and parse each part.
pub(crate) fn parse_list<T: std::str::FromStr>(raw: Option<&str>) -> Result<Vec<T>, crate::ApiError>
where
    T::Err: std::fmt::Display,
{
    raw.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<T>().map_err(|e| crate::ApiError::bad_request(e.to_string())))
        .collect()
}
