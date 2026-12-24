//! Hangar learns which suggestions you want (#14 slice 17).
//!
//! - **The tally:** what Hangar offered per family over 180 days and what
//!   you answered, from the proposals and suggestions tables only, for
//!   automations and actions that still exist.
//! - **Stop suggesting this here:** offered at the proposals' own pause (two
//!   rejected in a row), or after three contract rules (per action) or three
//!   connector levels (per automation) turned down in a row. Only ever adds
//!   words to the element's `analyse.skip` (`skip_edit`), shown first,
//!   written with the previewed hash under the edits lock, audited; Undo
//!   removes exactly those words while they are still there once.
//! - **`analyse.md`:** the owner's rules for proposals, read into every
//!   proposal call (`ask_rule`) as theirs. It steers nothing deterministic.
//!
//! Offers are made when the Learning card reads them (`skip_offers`): from
//! records only, once per streak (one open row per element and family), so
//! reading twice makes nothing new. A preview (`dry_run`) writes nothing.

use chrono::{Duration, Utc};
use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use hangar_core::answers::{
    self as core, Answer, PROPOSAL_FACETS, RULES_FILE, STREAK_FAMILIES, SkipOffer, SkipStatus, Tally, check_rules, streak, tally,
};
use hangar_core::layout;
use hangar_core::skip_edit::{self, Owner};
use hangar_core::tag_edit::line_diff;
use serde::Serialize;
use serde_json::json;

use crate::triage::RulesPreview;
use crate::{Engine, EngineError, Result};

/// The family name for the two proposal facets, stopped together.
pub const PROPOSALS: &str = "proposals";

fn sha(text: &str) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// The Settings card: the tally, your last reasons, and your rules.
#[derive(Debug, Clone, Serialize)]
pub struct AnswersView {
    pub tally: Vec<Tally>,
    /// Your last three reasons for turning something down, as you wrote them.
    pub reasons: Vec<String>,
    pub rules: Option<String>,
    pub hash: String,
    pub version: Option<String>,
    pub problem: Option<String>,
}

/// An offer as the Learning card shows it.
#[derive(Debug, Clone, Serialize)]
pub struct OfferView {
    #[serde(flatten)]
    pub offer: SkipOffer,
    /// Your reasons on the streak's decisions, as you wrote them.
    pub reasons: Vec<String>,
}

/// The exact change Stop or Undo makes.
#[derive(Debug, Clone, Serialize)]
pub struct SkipChange {
    pub file: String,
    pub diff: String,
    pub hash: String,
    pub words: Vec<String>,
}

impl<S: crate::Scope> Engine<S> {
    fn analyse_rules_path(&self) -> std::path::PathBuf {
        self.layout().root().join(RULES_FILE)
    }

    /// Your rules for proposals: `Ok(None)` when there are none, `Err` when
    /// `analyse.md` cannot be used (proposals then fail, saying why).
    pub(crate) fn analyse_rules(&self) -> std::result::Result<Option<String>, String> {
        match std::fs::read_to_string(self.analyse_rules_path()) {
            Ok(t) => {
                let t = hangar_core::endings::normalized(&t);
                check_rules(&t).map_err(|why| format!("{RULES_FILE} cannot be used: {why}"))?;
                // Usable again: a later problem is told again, even the same one.
                *self.inner.rules_told.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                Ok(Some(t).filter(|t| !t.trim().is_empty()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                *self.inner.rules_told.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                Ok(None)
            }
            Err(e) => Err(format!("{RULES_FILE} cannot be read: {e}")),
        }
    }

    /// Tell the owner once that `analyse.md` cannot be used (proposals fail).
    pub(crate) fn notify_once_rules(&self, why: &str) {
        let mut told = self.inner.rules_told.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if told.as_deref() != Some(why) {
            *told = Some(why.to_string());
            self.alert(
                Alert::new(AlertKind::Learning, Rules::low()).at("settings"),
                "Proposals are failing",
                &format!("{why}. Fix it in Settings → What Hangar suggests."),
            );
        }
    }

    /// An element's name as the owner wrote it.
    fn element_name(&self, element: &str) -> String {
        let reg = self.registry();
        match element.split_once(':') {
            Some(("automation", id)) => reg.automations.get(id).map_or_else(|| id.to_string(), |a| a.spec.name.clone()),
            Some(("action", id)) => reg.actions.get(id).map_or_else(|| id.to_string(), |a| a.name.clone()),
            Some(("home", "guidelines")) => "Guidelines".to_string(),
            Some(("home", _)) => "Alerts".to_string(),
            _ => element.to_string(),
        }
    }

    /// Whether an element still exists: `automation:<id>` or `action:<id>`.
    fn element_exists(&self, element: &str) -> bool {
        let reg = self.registry();
        match element.split_once(':') {
            Some(("automation", id)) => reg.automations.contains_key(id),
            Some(("action", id)) => reg.actions.contains_key(id),
            Some(("home", id)) => id == "alerts" || id == "guidelines",
            _ => false,
        }
    }

    /// What Hangar offered and what you answered, and your rules.
    pub async fn answers_view(&self) -> Result<AnswersView> {
        let mut ds = self.inner.store.answers(self.now() - Duration::days(core::TALLY_DAYS)).await?;
        ds.retain(|d| self.element_exists(&d.element));
        ds.sort_by_key(|d| std::cmp::Reverse(d.at));
        let reasons = ds
            .iter()
            .filter(|d| matches!(d.answer, Answer::TurnedDown | Answer::PutBack))
            .filter_map(|d| d.reason.clone().filter(|r| !r.trim().is_empty()))
            .take(3)
            .collect();
        let (rules, problem) = match self.analyse_rules() {
            Ok(r) => (r, None),
            Err(why) => (std::fs::read_to_string(self.analyse_rules_path()).ok(), Some(why)),
        };
        let hash = sha(&hangar_core::endings::normalized(&std::fs::read_to_string(self.analyse_rules_path()).unwrap_or_default()));
        let version = rules.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(hangar_core::triage::rules_version);
        Ok(AnswersView { tally: tally(&ds), reasons, rules, hash, version, problem })
    }

    /// Save your rules for proposals: `dry_run` shows the change and the
    /// file's hash; otherwise `hash` must be that hash.
    pub async fn set_analyse_rules(&self, text: &str, hash: Option<&str>, dry_run: bool) -> Result<RulesPreview> {
        let text = format!("{}\n", crate::definitions::typed(text).trim_end());
        check_rules(&text).map_err(|why| EngineError::Invalid(format!("not saved: {why}")))?;
        let _one_at_a_time = self.inner.edits.lock().await;
        let path = self.analyse_rules_path();
        let current = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let version = Some(text.trim()).filter(|t| !t.is_empty()).map(hangar_core::triage::rules_version);
        let preview = RulesPreview {
            diff: line_diff(&hangar_core::endings::normalized(&current), &text),
            hash: sha(&hangar_core::endings::normalized(&current)),
            version: version.clone(),
        };
        // A file no one shape would keep is refused before it is shown as savable (#24).
        let written = crate::definitions::keep_endings(RULES_FILE, &text, &current)?;
        if dry_run {
            return Ok(preview);
        }
        if hash != Some(preview.hash.as_str()) {
            return Err(EngineError::Conflict(format!("{RULES_FILE} changed since this was shown: look at the change again")));
        }
        crate::definitions::write_atomic(&path, &written, &current).map_err(|e| crate::definitions::file_error(RULES_FILE, e))?;
        self.audit("me", "analyse.rules", RULES_FILE.to_string(), json!({ "version": version })).await;
        self.inner.bus.publish("analyse", None);
        Ok(preview)
    }

    /// The words Stop would write for `family` on `element`, without those
    /// already skipped (by hand, or by a family).
    fn skip_words(&self, element: &str, family: &str) -> Vec<String> {
        let words: Vec<&str> = if family == PROPOSALS { PROPOSAL_FACETS.to_vec() } else { vec![family] };
        words.into_iter().filter(|w| !self.skipped(element, w)).map(String::from).collect()
    }

    /// Make the offers the records call for on `element`, and mark stale the
    /// pending ones the owner made moot by hand. Notifies once per new offer.
    pub(crate) async fn refresh_skip_offers(&self, element: &str) -> Result<()> {
        if !self.element_exists(element) {
            return Ok(());
        }
        let offers = self.inner.store.skip_offers(Some(element)).await?;
        for o in offers.iter().filter(|o| o.status == SkipStatus::Pending) {
            if self.skip_words(element, &o.family) != o.words {
                self.inner
                    .store
                    .transition_skip_offer(&o.id, SkipStatus::Pending, SkipStatus::Stale, Some("the skip list changed".into()))
                    .await?;
            }
        }
        let last = |family: &str| offers.iter().filter(|o| o.family == family).map(|o| o.upto).max();
        let mut found: Vec<(&str, chrono::DateTime<Utc>)> = Vec::new();
        if element.starts_with("automation:") {
            // Only answers after the last offer count: Keep suggesting waits for a new pause.
            let mut proposals = self.inner.store.proposals(Some(element), &[]).await?;
            if let Some(l) = last(PROPOSALS) {
                proposals.retain(|p| p.decided_at.is_some_and(|d| d > l) || p.status == hangar_core::analyse::ProposalStatus::Pending);
            }
            if let Some(upto) = crate::analyse::pause_point(&proposals)
                && last(PROPOSALS).is_none_or(|l| upto > l)
            {
                found.push((PROPOSALS, upto));
            }
        }
        let ds = self.inner.store.answers(self.now() - Duration::days(core::TALLY_DAYS)).await?;
        for family in STREAK_FAMILIES {
            let fits = if element.starts_with("action:") {
                *family == "action.contract"
            } else if element == hangar_core::rhythm::HOME {
                family.starts_with("alerts.")
            } else if element == hangar_core::share::HOME {
                *family == hangar_core::share::FACET
            } else {
                *family != "action.contract" && !family.starts_with("alerts.") && *family != hangar_core::share::FACET
            };
            if fits && let Some(upto) = streak(&ds, element, family, last(family)) {
                found.push((family, upto));
            }
        }
        for (family, upto) in found {
            let words = self.skip_words(element, family);
            if words.is_empty() {
                continue;
            }
            let o = SkipOffer {
                id: hangar_core::model::new_id(),
                element: element.to_string(),
                family: family.to_string(),
                words,
                status: SkipStatus::Pending,
                upto,
                reason: None,
                created_at: self.now(),
                decided_at: None,
            };
            if self.inner.store.save_skip_offer(o.clone()).await? {
                let what = if family == PROPOSALS { "proposing rules" } else { "suggesting these" };
                let name = self.element_name(element);
                self.alert(Alert::new(AlertKind::Learning, Rules::low()).at("inbox"), "Stop suggesting this?", &format!("You turned down Hangar's suggestions for {name} several times in a row. Its Learning card offers to stop {what} there."));
                self.audit("hangar", "skip.offered", element.to_string(), json!({ "family": family, "words": o.words })).await;
                self.friction_suggestion(hangar_core::friction::Kind::SuggestionOffered, &format!("skip.{family}"));
                self.inner.bus.publish("proposal", None);
            }
        }
        Ok(())
    }

    /// The offers on `element`: pending ones, and applied ones (with Undo).
    pub async fn skip_offers(&self, element: &str) -> Result<Vec<OfferView>> {
        self.refresh_skip_offers(element).await?;
        let ds = self.inner.store.answers(self.now() - Duration::days(core::TALLY_DAYS)).await?;
        let offers = self.inner.store.skip_offers(Some(element)).await?;
        Ok(offers
            .into_iter()
            .filter(|o| matches!(o.status, SkipStatus::Pending | SkipStatus::Applied))
            .map(|o| {
                let fam = |f: &str| if o.family == PROPOSALS { PROPOSAL_FACETS.contains(&f) } else { core::family(f) == o.family };
                let mut mine: Vec<_> = ds.iter().filter(|d| d.element == o.element && fam(&d.facet) && d.at <= o.upto).collect();
                mine.sort_by_key(|d| std::cmp::Reverse(d.at));
                let reasons = mine.iter().filter_map(|d| d.reason.clone().filter(|r| !r.trim().is_empty())).take(3).collect();
                OfferView { offer: o, reasons }
            })
            .collect())
    }

    /// The offers on every action (the Actions page), one refresh each.
    pub async fn action_skip_offers(&self) -> Result<Vec<OfferView>> {
        let ids: Vec<String> = self.registry().actions.keys().cloned().collect();
        let mut out = Vec::new();
        for id in ids {
            out.extend(self.skip_offers(&format!("action:{id}")).await?);
        }
        Ok(out)
    }

    /// The text of the file a skip is written to. A home with no `hangar.yaml` has none yet, which is an empty one
    /// (`edit_definition` writes it); any other file must exist.
    fn read_for_skip(&self, path: &std::path::Path, rel: &str) -> Result<String> {
        if rel == layout::SETTINGS_FILE && !path.exists() {
            return Ok(String::new());
        }
        crate::definitions::read_lf(path, rel)
    }

    /// The file and the `analyse` owner for an element.
    fn skip_target(&self, element: &str) -> Result<(std::path::PathBuf, String)> {
        let reg = self.registry();
        match element.split_once(':') {
            Some(("automation", id)) => {
                let a = reg.automations.get(id).ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
                Ok((a.dir.join(layout::AUTOMATION_FILE), id.to_string()))
            }
            Some(("action", id)) if reg.actions.contains_key(id) => Ok((self.layout().actions(), id.to_string())),
            Some(("home", "alerts")) => Ok((self.layout().settings(), "alerts".to_string())),
            Some(("home", "guidelines")) => Ok((self.layout().settings(), "guidelines".to_string())),
            _ => Err(EngineError::NotFound(format!("{element} no longer exists"))),
        }
    }
}

impl Engine {
    /// Stop suggesting: with `dry_run`, the exact change; otherwise written
    /// with `hash` (the file as previewed), compare-and-set on the offer.
    pub async fn apply_skip(&self, id: &str, dry_run: bool, hash: Option<&str>) -> Result<SkipChange> {
        let o = self.inner.store.get_skip_offer(id).await?;
        if o.status != SkipStatus::Pending {
            return Err(EngineError::Conflict(format!("this offer is already {}", o.status)));
        }
        let (path, entry) = self.skip_target(&o.element)?;
        let owner = if o.element.starts_with("action:") { Owner::Entry(&entry) } else { Owner::Top };
        if self.skip_words(&o.element, &o.family) != o.words {
            // A preview changes nothing; only Stop itself settles the offer.
            if !dry_run {
                self.inner
                    .store
                    .transition_skip_offer(id, SkipStatus::Pending, SkipStatus::Stale, Some("the skip list changed".into()))
                    .await?;
            }
            return Err(EngineError::Conflict("the skip list changed since: nothing was written".into()));
        }
        let rel = self.layout().relative(&path);
        let text = self.read_for_skip(&path, &rel)?;
        let new = skip_edit::add_skip(&text, owner, &o.words).map_err(EngineError::Invalid)?;
        let change = SkipChange { file: rel.clone(), diff: line_diff(&text, &new), hash: sha(&text), words: o.words.clone() };
        if dry_run {
            return Ok(change);
        }
        if !self.inner.store.transition_skip_offer(id, SkipStatus::Pending, SkipStatus::Applying, None).await? {
            return Err(EngineError::Conflict("this offer was just decided".into()));
        }
        let want = hash.map(String::from);
        let words = o.words.clone();
        let written = self
            .edit_definition(
                &path,
                |t| {
                    if want.as_deref() != Some(sha(t).as_str()) {
                        return Err(EngineError::Conflict(format!("{rel} changed since this was shown: look at the change again")));
                    }
                    skip_edit::add_skip(t, owner, &words).map_err(EngineError::Invalid)
                },
                "this skip",
            )
            .await;
        match written {
            Ok(_) => {
                self.inner.store.transition_skip_offer(id, SkipStatus::Applying, SkipStatus::Applied, None).await?;
                self.audit(
                    "me",
                    "definition.tuned",
                    o.element.clone(),
                    json!({ "facet": "analyse.skip", "words": o.words, "file": change.file }),
                )
                .await;
                self.friction_suggestion(hangar_core::friction::Kind::SuggestionAccepted, &format!("skip.{}", o.family));
                self.inner.bus.publish("registry", None);
                Ok(change)
            }
            Err(e) => {
                self.inner.store.transition_skip_offer(id, SkipStatus::Applying, SkipStatus::Pending, None).await?;
                Err(e)
            }
        }
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Keep suggesting: the offer comes back only after a new streak.
    pub async fn keep_suggesting(&self, id: &str) -> Result<()> {
        if !self.inner.store.transition_skip_offer(id, SkipStatus::Pending, SkipStatus::Kept, None).await? {
            let o = self.inner.store.get_skip_offer(id).await?;
            return Err(EngineError::Conflict(format!("this offer is already {}", o.status)));
        }
        self.audit("me", "skip.kept", id.to_string(), json!({})).await;
        self.friction(hangar_core::friction::Kind::SuggestionRejected, |e| e.element = hangar_core::friction::Tag::new("skip").ok());
        Ok(())
    }
}

impl Engine {
    /// Undo a skip Hangar wrote: removes exactly its words, refused when the
    /// owner changed the list since.
    pub async fn undo_skip(&self, id: &str) -> Result<SkipChange> {
        let o = self.inner.store.get_skip_offer(id).await?;
        if o.status != SkipStatus::Applied {
            return Err(EngineError::Conflict(format!("this offer is {}, not applied", o.status)));
        }
        let (path, entry) = self.skip_target(&o.element)?;
        let owner = if o.element.starts_with("action:") { Owner::Entry(&entry) } else { Owner::Top };
        let rel = self.layout().relative(&path);
        let text = crate::definitions::read_lf(&path, &rel)?;
        let words = o.words.clone();
        let new = skip_edit::remove_skip(&text, owner, &words).map_err(EngineError::Conflict)?;
        self.edit_definition(&path, |t| skip_edit::remove_skip(t, owner, &words).map_err(EngineError::Conflict), "this undo").await?;
        self.inner.store.transition_skip_offer(id, SkipStatus::Applied, SkipStatus::Undone, None).await?;
        self.audit("me", "definition.untuned", o.element.clone(), json!({ "facet": "analyse.skip", "words": o.words, "file": rel })).await;
        self.friction_suggestion(hangar_core::friction::Kind::SuggestionReverted, &format!("skip.{}", o.family));
        self.inner.bus.publish("registry", None);
        Ok(SkipChange { file: rel, diff: line_diff(&text, &new), hash: sha(&new), words: o.words })
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Settle offers a stop left `applying`: applied when every word is in
    /// the skip list, else back to pending.
    pub async fn settle_applying_skips(&self) -> usize {
        let Ok(offers) = self.inner.store.skip_offers(None).await else { return 0 };
        let mut n = 0;
        for o in offers.into_iter().filter(|o| o.status == SkipStatus::Applying) {
            let to = if o.words.iter().all(|w| self.skipped(&o.element, w)) { SkipStatus::Applied } else { SkipStatus::Pending };
            if self.inner.store.transition_skip_offer(&o.id, SkipStatus::Applying, to, None).await.unwrap_or(false) {
                n += 1;
            }
        }
        n
    }
}

#[cfg(test)]
mod tests;
