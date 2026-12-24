//! Notification timing from your habits (#76): the digest's time and quiet hours, suggested from when the owner
//! actually decides.
//!
//! What keeps it safe (see `docs/definitions.md`, "Settings Hangar suggests"):
//! - no model is involved: the evidence is the owner's own times in the friction log (their draft decisions and
//!   other acts of theirs; `ACTIVITY`), read by `hangar_core::rhythm`. Nothing a run, an event or an automation
//!   writes counts: a notification's time only says there is something for quiet hours to hold, and never makes
//!   the owner's habit;
//! - with `friction_log: off` nothing is suggested (and a pending offer goes stale), and the page says why;
//! - a suggestion only moves two settings in `state/alerts.json` (the digest's time, one target's quiet window),
//!   each only on the owner's click, compare-and-set against the value it was made from, journalled like every
//!   other tuned setting (audit entry, History row) with an exact Undo;
//! - **a critical alert is never delayed**: critical alerts are sent at once whatever the digest time is, and a
//!   window Hangar writes lets them through (`critical_through: true`), which Apply refuses to write otherwise;
//! - a window is offered only for a target that has none (a window the owner set is never replaced), and the
//!   digest is moved only when the owner has set one (turning the digest on changes how every low alert is routed,
//!   which is the owner's own decision).

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Local, NaiveDateTime, Utc};
use hangar_core::alerts::{Alert, ChannelKind, Kind as AlertKind, Quiet, Rules, Settings};
use hangar_core::friction::Kind;
use hangar_core::rhythm::{self as core, HOME};
use hangar_core::tune::{Suggestion, SuggestionStatus};
use serde::Serialize;
use serde_json::json;

use crate::tune::{SuggestionView, TunePreview};
use crate::{Engine, EngineError, Result};

/// The owner's own acts: what they decided or answered, and what they clicked or typed in the app. A page that is
/// merely open posts none of them. A hold released counts only when the owner released it (no element): Hangar's own
/// safety check releasing a run says `verify`, at any hour.
const ACTIVITY: &[Kind] = &[
    Kind::DraftDecided,
    Kind::HoldReleased,
    Kind::SuggestionAccepted,
    Kind::SuggestionRejected,
    Kind::SuggestionReverted,
    Kind::FixApplied,
    Kind::FixAllApplied,
    Kind::ChangeApplied,
    Kind::QuestionResolved,
    Kind::DecisionInput,
    Kind::Click,
    Kind::Key,
];

/// A turned-down offer keeps a setting quiet this long, whatever it would be then (the same value never returns).
const QUIET_DAYS: i64 = 60;
/// A stale offer holds the facet back this long (a passing read error is not an offer to repeat at once).
const STALE_HOLD_HOURS: i64 = 24;
/// A pending offer is judged again after this long.
const REJUDGE_HOURS: i64 = 24;

fn local(t: DateTime<Utc>) -> NaiveDateTime {
    t.with_timezone(&Local).naive_local()
}

/// The target a quiet facet is for, as the channel kind it is (`None` for this Mac).
fn channel_of(target: &str) -> Option<ChannelKind> {
    target.parse().ok()
}

/// A setting as the facet stores it: the digest's `HH:MM`, or a target's quiet window as JSON. `None` when it
/// is not there (no digest set, a channel that is gone).
pub(crate) fn current(s: &Settings, facet: &str) -> Option<String> {
    if facet == core::DIGEST_FACET {
        return s.digest_at.clone();
    }
    let target = core::target_of(facet)?;
    let q = if target == "macos" { Some(&s.macos_quiet) } else { s.channels.get(&channel_of(target)?).map(|c| &c.quiet) }?;
    serde_json::to_string(q).ok()
}

/// Whether two stored values of a facet are the same setting.
fn same(facet: &str, a: &str, b: &str) -> bool {
    if facet == core::DIGEST_FACET {
        return a == b;
    }
    matches!((serde_json::from_str::<Quiet>(a), serde_json::from_str::<Quiet>(b)), (Ok(x), Ok(y)) if x == y)
}

/// Put `value` in place. `None` when there is no such setting.
fn set(s: &mut Settings, facet: &str, value: &str) -> Option<()> {
    if facet == core::DIGEST_FACET {
        s.digest_at = Some(value.to_string());
        return Some(());
    }
    let q = serde_json::from_str::<Quiet>(value).ok()?;
    let target = core::target_of(facet)?;
    if target == "macos" {
        s.macos_quiet = q;
    } else {
        s.channels.get_mut(&channel_of(target)?)?.quiet = q;
    }
    Some(())
}

/// The settings file's value of `facet` as `value_in` reads it back after a stop: the stored `to` when the file holds it.
pub(crate) fn value_in(s: &Suggestion, text: &str) -> Option<String> {
    let settings: Settings = serde_json::from_str(text).ok()?;
    let now = current(&settings, &s.facet)?;
    same(&s.facet, &now, &s.to).then(|| s.to.clone())
}

/// A target in words.
pub fn target_name(target: &str) -> String {
    match target {
        "macos" => if cfg!(target_os = "macos") { "This Mac" } else { "This computer" }.into(),
        "slack" => "Slack".into(),
        "teams" => "Teams".into(),
        "telegram" => "Telegram".into(),
        "webhook" => "Webhook".into(),
        other => other.into(),
    }
}

/// What the card shows beyond the suggestion.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Facts {
    /// `digest` or `quiet`.
    pub kind: &'static str,
    /// The target of quiet hours (`macos`, `slack`, …).
    pub target: Option<String>,
    pub target_name: String,
    /// The evidence, in words, rebuilt from the counts the suggestion keeps.
    pub reason: String,
    /// For an applied one: whether the setting still holds what Hangar wrote (otherwise there is nothing to undo).
    pub holds: Option<bool>,
}

fn facts(s: &Suggestion) -> Option<Facts> {
    if s.facet == core::DIGEST_FACET {
        let at = chrono::NaiveTime::parse_from_str(&s.to, "%H:%M").ok()?;
        let pick = core::DigestPick { at, days: s.days as usize, fit: s.runs as usize };
        return Some(Facts { kind: "digest", target: None, target_name: "Digest".into(), reason: core::digest_reason(&pick), holds: None });
    }
    let target = core::target_of(&s.facet)?;
    let quiet: Quiet = serde_json::from_str(&s.to).ok()?;
    let name = target_name(target);
    let pick = core::QuietPick { quiet, nights: s.days as usize };
    Some(Facts {
        kind: "quiet",
        target: Some(target.into()),
        target_name: name.clone(),
        reason: core::quiet_reason(&pick, s.runs as usize, &name),
        holds: None,
    })
}

/// Whether a suggestion is one of these.
pub(crate) fn is_home(s: &Suggestion) -> bool {
    s.automation_id == HOME
}

/// What the Alerts page says about it: whether it is on, what is skipped and how much evidence there is.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    /// `friction_log` is on: without it Hangar has no evidence and suggests nothing.
    pub log_on: bool,
    /// The facets the owner told Hangar not to suggest (`analyse: skip` in `hangar.yaml`).
    pub skipped: Vec<&'static str>,
    /// The owner has set a digest time (the digest is only moved when they have).
    pub digest_set: bool,
    pub have: Option<core::Have>,
    pub need_digest_days: usize,
    pub need_quiet_days: usize,
    pub need_quiet_actions: usize,
}

struct Evidence {
    decisions: Vec<DateTime<Utc>>,
    actions: Vec<DateTime<Utc>>,
    /// When notifications arrived, by target.
    notes: BTreeMap<String, Vec<DateTime<Utc>>>,
}

impl<S: crate::Scope> Engine<S> {
    /// When the friction log was last turned on from the app or the API, if it was turned off and on: what was written
    /// before is not read (the owner's call: evidence starts from the moment the log was turned back on).
    pub(crate) async fn log_on_since(&self) -> Option<DateTime<Utc>> {
        let filter = hangar_store::AuditFilter { action_prefix: Some("settings.friction_log".into()), ..Default::default() };
        let latest = self.inner.store.list_audit(filter).await.ok()?.into_iter().next()?;
        // The time on Hangar's own clock when the entry has it (the friction log's times are on that clock), else the entry's.
        let since = latest.detail.get("since").and_then(|v| serde_json::from_value::<DateTime<Utc>>(v.clone()).ok()).unwrap_or(latest.at);
        (latest.detail.get("on").and_then(serde_json::Value::as_bool) == Some(true)).then_some(since)
    }

    /// The owner's own times, from the friction log; nothing else. One read, of only the kinds judged and four columns.
    async fn rhythm_evidence(&self) -> Result<Evidence> {
        let mut since = self.now() - Duration::days(core::WINDOW_DAYS + 2);
        if let Some(on) = self.log_on_since().await {
            since = since.max(on);
        }
        let mut kinds = ACTIVITY.to_vec();
        kinds.extend([Kind::NotificationSent, Kind::NotificationHeld]);
        let mut ev = Evidence { decisions: vec![], actions: vec![], notes: BTreeMap::new() };
        for e in self.inner.store.friction_kinds_since(since, &kinds).await? {
            match e.kind {
                Kind::NotificationSent | Kind::NotificationHeld => {
                    // A critical alert is never held by quiet hours: it is nothing for a window to hold.
                    if e.flag == Some(true) {
                        continue;
                    }
                    if let Some(target) = e.element.as_ref().and_then(|t| t.as_str().split('.').next()) {
                        ev.notes.entry(target.to_string()).or_default().push(e.at);
                    }
                }
                Kind::HoldReleased if e.element.is_some() => {}
                k => {
                    ev.actions.push(e.at);
                    if k == Kind::DraftDecided {
                        ev.decisions.push(e.at);
                    }
                }
            }
        }
        Ok(ev)
    }

    /// The targets quiet hours can be offered for: this Mac, and each channel that is set up.
    fn rhythm_targets(&self, s: &Settings) -> Vec<String> {
        let mut out = Vec::new();
        if self.registry().settings.notifications {
            out.push("macos".to_string());
        }
        out.extend(s.channels.keys().map(|k| k.as_str().to_string()));
        out
    }

    /// Whether an offer of `facet` for `to` may not be made: one is open, the same value was turned down, or any was
    /// turned down within [`QUIET_DAYS`].
    fn rhythm_held_back(&self, past: &[Suggestion], facet: &str, to: &str) -> bool {
        let now = self.now();
        past.iter().filter(|s| s.facet == facet).any(|s| match s.status {
            SuggestionStatus::Pending | SuggestionStatus::Applying => true,
            SuggestionStatus::Dismissed | SuggestionStatus::Undone => {
                same(facet, &s.to, to) || s.decided_at.is_none_or(|d| now - d < Duration::days(QUIET_DAYS))
            }
            // A pending offer that went stale on a passing read error is not offered again at once.
            SuggestionStatus::Stale => s.decided_at.is_none_or(|d| now - d < Duration::hours(STALE_HOLD_HOURS)),
            _ => false,
        })
    }

    /// Suggest the digest's time and each target's quiet hours where the owner's own times show them.
    pub async fn suggest_rhythm(&self) -> Result<Vec<Suggestion>> {
        // Without the log there is no evidence.
        if !self.friction_on() {
            return Ok(vec![]);
        }
        let ev = self.rhythm_evidence().await?;
        self.suggest_with(&ev).await
    }

    /// [`Engine::suggest_rhythm`] on evidence already read (one read serves the offers and the page's status).
    async fn suggest_with(&self, ev: &Evidence) -> Result<Vec<Suggestion>> {
        if !self.friction_on() {
            return Ok(vec![]);
        }
        // Fail closed: what cannot be read is not written over.
        let Ok(settings) = self.alert_settings() else { return Ok(vec![]) };
        let skip = |facet: &str| self.skipped(HOME, facet);
        let digest_wanted = settings.digest_time().filter(|_| !skip(core::DIGEST_FACET));
        let targets: Vec<String> = self
            .rhythm_targets(&settings)
            .into_iter()
            .filter(|t| {
                !skip(&format!("{}.{t}", core::QUIET_FACET))
                    && current(&settings, &format!("{}.{t}", core::QUIET_FACET))
                        // Nothing there at all: a window the owner wrote by hand, even a broken one, is theirs.
                        .is_some_and(|q| serde_json::from_str::<Quiet>(&q).is_ok_and(|q| q.days.is_empty()))
            })
            .collect();
        if digest_wanted.is_none() && targets.is_empty() {
            return Ok(vec![]);
        }
        let past = self.inner.store.suggestions(Some(HOME), &[]).await?;
        let now = self.now();
        let today = local(now).date();
        let mut made = Vec::new();
        if let Some(cur) = digest_wanted
            && let Some(p) = core::judge_digest(&ev.decisions, today, cur, &local)
        {
            let to = p.at.format("%H:%M").to_string();
            if !self.rhythm_held_back(&past, core::DIGEST_FACET, &to) {
                let from = cur.format("%H:%M").to_string();
                let s = self
                    .rhythm_offer(
                        core::DIGEST_FACET,
                        from.clone(),
                        to.clone(),
                        p.fit,
                        p.days,
                        "Move the digest?",
                        &format!("{}. Hangar suggests {to} instead of {from}.", capital(&core::digest_reason(&p))),
                    )
                    .await?;
                made.extend(s);
            }
        }
        for target in targets {
            let facet = format!("{}.{target}", core::QUIET_FACET);
            let notes = ev.notes.get(&target).map(Vec::as_slice).unwrap_or_default();
            let Some(p) = core::judge_quiet(&ev.actions, notes, today, &local) else { continue };
            let (Some(from), Ok(to)) = (current(&settings, &facet), serde_json::to_string(&p.quiet)) else { continue };
            if self.rhythm_held_back(&past, &facet, &to) {
                continue;
            }
            let (n, _) = core::notified_in(&p, notes, today, &local);
            let name = target_name(&target);
            let body = format!(
                "{}. Hangar suggests quiet hours {}; critical alerts still come through at once.",
                capital(&core::quiet_reason(&p, n, &name)),
                core::quiet_words(&p.quiet)
            );
            let s = self.rhythm_offer(&facet, from, to, n, p.nights, &format!("Quiet hours for {name}?"), &body).await?;
            made.extend(s);
        }
        Ok(made)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn rhythm_offer(
        &self,
        facet: &str,
        from: String,
        to: String,
        runs: usize,
        days: usize,
        title: &str,
        body: &str,
    ) -> Result<Option<Suggestion>> {
        let s = Suggestion {
            id: hangar_core::model::new_id(),
            automation_id: HOME.into(),
            facet: facet.into(),
            from,
            to,
            runs: u32::try_from(runs).unwrap_or(u32::MAX),
            evidence: vec![],
            days: u32::try_from(days).unwrap_or(u32::MAX),
            cost_usd: None,
            status: SuggestionStatus::Pending,
            reason: None,
            created_at: self.now(),
            decided_at: None,
        };
        if !self.inner.store.add_suggestion(s.clone()).await? {
            return Ok(None);
        }
        self.audit(
            "hangar",
            "suggestion.made",
            format!("suggestion:{}", s.id),
            json!({ "automation": HOME, "facet": s.facet, "to": s.to, "runs": s.runs, "days": s.days }),
        )
        .await;
        self.friction_suggestion(Kind::SuggestionOffered, &s.facet);
        self.alert(Alert::new(AlertKind::Learning, Rules::learning_suggestion(&s.id)).at(format!("inbox/{}", s.id)), title, body);
        self.inner.bus.publish("suggestion", Some(&s.id));
        Ok(Some(s))
    }

    /// At startup: an applied suggestion whose setting holds the old value again (an Undo that stopped between the write
    /// and the record, or the owner putting it back by hand) is recorded as undone. Returns how many.
    pub(crate) async fn settle_rhythm_undone(&self, cutoff: DateTime<Utc>) -> usize {
        let Ok(applied) = self.inner.store.suggestions(Some(HOME), &[SuggestionStatus::Applied]).await else { return 0 };
        let Ok(settings) = self.alert_settings() else { return 0 };
        let mut n = 0;
        for s in applied.into_iter().filter(|s| s.decided_at.is_none_or(|d| d <= cutoff)) {
            let Some(now) = current(&settings, &s.facet) else { continue };
            if same(&s.facet, &now, &s.from) && !same(&s.facet, &now, &s.to) {
                let note = Some("The old value is back (an Undo that was cut short, or put back by hand).".to_string());
                if self
                    .inner
                    .store
                    .transition_suggestion(&s.id, SuggestionStatus::Applied, SuggestionStatus::Undone, note)
                    .await
                    .unwrap_or(false)
                {
                    self.audit(
                        "hangar",
                        "definition.untuned",
                        format!("suggestion:{}", s.id),
                        json!({ "automation": HOME, "facet": s.facet, "file": core::FILE, "from": s.to, "to": s.from, "after_stop": true }),
                    )
                    .await;
                    self.inner.bus.publish("suggestion", Some(&s.id));
                    n += 1;
                }
            }
        }
        n
    }

    /// The page's view of this: on or off, skipped, and how much evidence there is.
    pub async fn rhythm_status(&self) -> Result<Status> {
        // Read like the Learning card's skip offers: looking at the page is when an offer the times now show is made.
        let log_on = self.friction_on();
        let skipped = [core::DIGEST_FACET, core::QUIET_FACET].into_iter().filter(|f| self.skipped(HOME, f)).collect();
        let have = if log_on {
            let ev = self.rhythm_evidence().await?;
            let _ = self.suggest_with(&ev).await;
            Some(core::have(&ev.decisions, &ev.actions, local(self.now()).date(), &local))
        } else {
            None
        };
        Ok(Status {
            log_on,
            skipped,
            digest_set: self.alert_settings().is_ok_and(|s| s.digest_time().is_some()),
            have,
            need_digest_days: core::DIGEST_MIN_DAYS,
            need_quiet_days: core::QUIET_MIN_DAYS,
            need_quiet_actions: core::QUIET_MIN_ACTIONS,
        })
    }

    /// The card of a pending suggestion of this kind.
    pub(crate) fn rhythm_card(&self, s: Suggestion) -> SuggestionView {
        let mut facts = facts(&s);
        if let (Some(f), SuggestionStatus::Applied) = (facts.as_mut(), s.status) {
            f.holds = Some(self.alert_settings().ok().and_then(|now| current(&now, &s.facet)).is_some_and(|c| same(&s.facet, &c, &s.to)));
        }
        let name = match &facts {
            Some(f) if f.kind == "quiet" => format!("Quiet hours for {}", f.target_name),
            _ => "Digest time".into(),
        };
        SuggestionView {
            name,
            file: core::FILE.into(),
            from_words: core::value_words(&s.facet, &s.from),
            to_words: core::value_words(&s.facet, &s.to),
            per_day: [0.0, 0.0],
            measure: None,
            model_measure: None,
            contract: None,
            grant_measure: None,
            autopilot: None,
            send_after: None,
            routine: None,
            rhythm: facts,
            share: None,
            question: None,
            seen: String::new(),
            suggestion: s,
        }
    }

    /// Why a pending suggestion of this kind no longer holds, if it does not.
    pub(crate) async fn rhythm_no_longer(&self, s: &Suggestion) -> Option<String> {
        if !self.friction_on() {
            return Some("the friction log is off".into());
        }
        let settings = match self.alert_settings() {
            Ok(settings) => settings,
            // Fail closed: what cannot be checked again is no longer suggested.
            Err(e) => return Some(format!("the alert settings could not be read ({e})")),
        };
        match current(&settings, &s.facet) {
            None if s.facet == core::DIGEST_FACET => return Some("no digest time is set".into()),
            None => return Some("that channel is no longer set up".into()),
            Some(now) if !same(&s.facet, &now, &s.from) => return Some("it was changed since".into()),
            Some(_) => {}
        }
        // Judged again once a day: a habit that no longer shows is no longer suggested.
        if self.now() - s.created_at >= Duration::hours(REJUDGE_HOURS) {
            let ev = self.rhythm_evidence().await.ok()?;
            let today = local(self.now()).date();
            let holds = if s.facet == core::DIGEST_FACET {
                let cur = chrono::NaiveTime::parse_from_str(&s.from, "%H:%M").ok()?;
                core::judge_digest(&ev.decisions, today, cur, &local).is_some()
            } else {
                let target = core::target_of(&s.facet)?;
                let notes = ev.notes.get(target).map(Vec::as_slice).unwrap_or_default();
                core::judge_quiet(&ev.actions, notes, today, &local).is_some()
            };
            if !holds {
                return Some("your own times no longer show it".into());
            }
        }
        None
    }

    /// Set a setting only while it still holds `expect`: compare-and-set under the edit lock, audited as the owner's.
    async fn swap_rhythm(&self, facet: &str, expect: &str, new: &str) -> Result<()> {
        let _one = self.inner.edits.lock().await;
        let mut s = self.alert_settings()?;
        match current(&s, facet) {
            Some(now) if same(facet, &now, expect) => {}
            _ => return Err(EngineError::Conflict("the setting changed since this was shown, so nothing was changed".into())),
        }
        set(&mut s, facet, new).ok_or_else(|| EngineError::Conflict("that setting is no longer there".into()))?;
        self.save_alert_settings(&s)?;
        let subject = core::target_of(facet).map_or("digest".to_string(), String::from);
        let (action, detail) = if facet == core::DIGEST_FACET {
            ("alert.digest.at", json!({ "at": new, "via": "suggestion" }))
        } else {
            ("alert.channel.quiet", json!({ "quiet": serde_json::from_str::<Quiet>(new).ok(), "via": "suggestion" }))
        };
        self.audit("me", action, format!("alerts:{subject}"), detail).await;
        self.inner.bus.publish("alert", None);
        Ok(())
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().collect::<String>() + c.as_str())
}

/// The exact lines Change writes.
fn diff(facet: &str, from: &str, to: &str) -> String {
    let key =
        if facet == core::DIGEST_FACET { "digest_at".to_string() } else { format!("{}_quiet", core::target_of(facet).unwrap_or("home")) };
    format!("- {key}: {}\n+ {key}: {}", core::value_words(facet, from), core::value_words(facet, to))
}

impl Engine {
    /// Look at the owner's times, and suggest where they show something.
    pub async fn check_rhythm(&self) -> usize {
        self.suggest_rhythm()
            .await
            .inspect_err(|e| tracing::warn!("could not judge the notification timing: {e}"))
            .map_or(0, |made| made.len())
    }

    /// Change the setting as suggested (see [`Engine::apply_suggestion`]): `dry_run` only shows it.
    pub(crate) async fn apply_rhythm(&self, s: Suggestion, hash: Option<&str>, dry_run: bool) -> Result<TunePreview> {
        // What is written is checked as it is read back: a time of day, or a window that validates.
        let valid = if s.facet == core::DIGEST_FACET {
            s.to.len() == 5 && chrono::NaiveTime::parse_from_str(&s.to, "%H:%M").is_ok()
        } else {
            serde_json::from_str::<Quiet>(&s.to).is_ok_and(|q| q.validate().is_ok())
        };
        if !valid {
            return Err(EngineError::Invalid("Hangar writes only a time of day like 08:00, or a quiet window that validates".into()));
        }
        let settings = self.alert_settings()?;
        let held = current(&settings, &s.facet)
            .ok_or_else(|| EngineError::Conflict("that setting is no longer there, so nothing was changed".into()))?;
        if !same(&s.facet, &held, &s.from) {
            return Err(EngineError::Conflict(format!("{} changed since this was shown: look at the change again", core::FILE)));
        }
        let seal = crate::tune::sha(&core::value_words(&s.facet, &held));
        let lines = diff(&s.facet, &s.from, &s.to);
        let preview =
            |suggestion| TunePreview { file: core::FILE.into(), diff: lines.clone(), hash: seal.clone(), suggestion, widening: vec![] };
        if dry_run {
            return Ok(preview(s));
        }
        if hash != Some(seal.as_str()) {
            return Err(EngineError::Conflict(format!("{} changed since this was shown: look at the change again", core::FILE)));
        }
        // Never shortens a critical alert's path: a window Hangar writes always lets them through.
        if s.facet != core::DIGEST_FACET && !serde_json::from_str::<Quiet>(&s.to).is_ok_and(|q| q.critical_through && q.validate().is_ok())
        {
            return Err(EngineError::Invalid("Hangar writes only a quiet window that lets critical alerts through".into()));
        }
        if !self.inner.store.transition_suggestion(&s.id, SuggestionStatus::Pending, SuggestionStatus::Applying, None).await? {
            return Err(EngineError::Conflict("this suggestion was just decided".into()));
        }
        if let Err(e) = self.swap_rhythm(&s.facet, &s.from, &s.to).await {
            self.inner
                .store
                .transition_suggestion(&s.id, SuggestionStatus::Applying, SuggestionStatus::Pending, Some(e.to_string()))
                .await?;
            self.inner.bus.publish("suggestion", Some(&s.id));
            return Err(e);
        }
        self.inner.store.transition_suggestion(&s.id, SuggestionStatus::Applying, SuggestionStatus::Applied, None).await?;
        self.audit(
            "me",
            "definition.tuned",
            format!("suggestion:{}", s.id),
            json!({ "automation": HOME, "facet": s.facet, "file": core::FILE, "from": s.from, "to": s.to }),
        )
        .await;
        self.friction_suggestion(Kind::SuggestionAccepted, &s.facet);
        self.inner.bus.publish("suggestion", Some(&s.id));
        Ok(preview(self.inner.store.get_suggestion(&s.id).await?))
    }

    /// Put the old value back, if the setting still holds the one Hangar wrote.
    pub(crate) async fn undo_rhythm(&self, s: Suggestion) -> Result<Suggestion> {
        self.swap_rhythm(&s.facet, &s.to, &s.from).await?;
        if !self
            .inner
            .store
            .transition_suggestion(&s.id, SuggestionStatus::Applied, SuggestionStatus::Undone, Some("Undone by you.".into()))
            .await?
        {
            return Err(EngineError::Conflict("this change was just undone".into()));
        }
        self.audit(
            "me",
            "definition.untuned",
            format!("suggestion:{}", s.id),
            json!({ "automation": HOME, "facet": s.facet, "file": core::FILE, "from": s.to, "to": s.from }),
        )
        .await;
        self.friction_suggestion(Kind::SuggestionReverted, &s.facet);
        self.inner.bus.publish("suggestion", Some(&s.id));
        self.inner.store.get_suggestion(&s.id).await.map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_is_read_compared_and_written_by_its_facet() {
        let mut s = Settings { digest_at: Some("09:00".into()), ..Settings::default() };
        assert_eq!(current(&s, core::DIGEST_FACET).as_deref(), Some("09:00"));
        assert!(set(&mut s, core::DIGEST_FACET, "08:00").is_some() && s.digest_at.as_deref() == Some("08:00"));
        let q = Quiet { days: vec![0, 1], start: "22:00".into(), end: "07:00".into(), critical_through: true };
        let json = serde_json::to_string(&q).expect("json");
        assert!(set(&mut s, "alerts.quiet.macos", &json).is_some() && s.macos_quiet == q);
        assert!(same("alerts.quiet.macos", &current(&s, "alerts.quiet.macos").expect("now"), &json));
        // A channel that is not set up has no setting to read or write; a value that is not a window is refused.
        assert_eq!(current(&s, "alerts.quiet.slack"), None);
        assert!(
            set(&mut s, "alerts.quiet.slack", &json).is_none()
                && set(&mut s, "alerts.quiet.macos", "nope").is_none()
                && set(&mut s, "alerts.quiet", &json).is_none()
        );
        assert!(!same("alerts.quiet.macos", "nope", &json));
        assert_eq!(current(&s, "alerts.quiet"), None);
        assert_eq!(capital("on 12 days"), "On 12 days");
        assert_eq!(capital(""), "");
        assert_eq!(["slack", "teams", "telegram", "webhook"].map(target_name), ["Slack", "Teams", "Telegram", "Webhook"]);
        assert_eq!(target_name("other"), "other");
        assert!(["This Mac", "This computer"].contains(&target_name("macos").as_str()));
        // #81: WSL is Linux here, so the desktop target is "This computer" there; only macOS says "This Mac".
        assert_eq!(target_name("macos"), if cfg!(target_os = "macos") { "This Mac" } else { "This computer" });
    }
}
