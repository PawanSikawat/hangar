//! Budgets and the spend ledger (#5).
//!
//! Every AI-tool call Hangar makes goes through [`Engine::metered`]: it
//! reserves the call's bound and checks the caps in one transaction, makes
//! the call with a tap on its transcript, and settles the cost on every
//! outcome (the last `result` line carries it even when the tool stopped at
//! its budget). Caps are in USD and monthly (local time), for the home
//! (`hangar.yaml` `budget`) and each automation (`automation.yaml` `budget`).
//! Runs and background calls (triage, descriptions, analyses, delivery checks) are stopped
//! by a cap; Verify safety and approved deliveries are only counted. A ledger that cannot be
//! read or written stops a capped call too: a cap that cannot be seen is not taken for room.

use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use hangar_core::registry::Registry;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Datelike;
use hangar_core::model::new_id;
use hangar_core::spec::automation::ExecutorSpec;
use hangar_store::{Cap, SpendRow};
use serde::Serialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::executor::{ExecError, ExecOutput, ExecRequest, Executor, LineSink};
use crate::{Engine, Result};

/// How often a call waiting for room looks at the ledger again, beside waking when a call in this process settles:
/// every process on the home shares the ledger, and one process cannot wake another.
const WAIT_POLL: Duration = Duration::from_secs(2);

/// What a call that waited the whole of its timeout for room fails with.
fn waited_out() -> ExecError {
    ExecError::Failed("Waited for budget that runs in flight hold, and gave up when its timeout passed.".into())
}

/// What an AI-tool call is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Run,
    Triage,
    Describe,
    Analyse,
    Resolve,
    Deliver,
    Verify,
    /// Values derived from a knowledge pack (#15).
    Knowledge,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Run => "run",
            Kind::Triage => "triage",
            Kind::Describe => "describe",
            Kind::Analyse => "analyse",
            Kind::Resolve => "resolve",
            Kind::Deliver => "deliver",
            Kind::Verify => "verify",
            Kind::Knowledge => "knowledge",
        }
    }

    /// Whether a cap stops it. Verify safety (blocking it would block every
    /// run even after a raise) and approved deliveries are only counted. A delivery check is skippable (an
    /// unchecked draft stays pending and says so), so it is stopped.
    pub fn capped(self) -> bool {
        matches!(self, Kind::Run | Kind::Triage | Kind::Describe | Kind::Analyse | Kind::Resolve | Kind::Knowledge)
    }
}

/// What a call is for: its kind, its automation and its run.
#[derive(Debug, Clone, Copy)]
pub struct Meter<'a>(pub Kind, pub Option<&'a str>, pub Option<&'a str>);

/// The first day of next month, in words.
fn next_month(now: chrono::NaiveDate) -> String {
    let (y, m) = if now.month() == 12 { (now.year() + 1, 1) } else { (now.year(), now.month() + 1) };
    chrono::NaiveDate::from_ymd_opt(y, m, 1).map_or_else(|| "next month".into(), |d| d.format("%-d %B").to_string())
}

/// The sum of these numeric fields of `o` (missing ones count 0).
fn count(o: &Value, keys: &[&str]) -> u64 {
    keys.iter().map(|k| o.get(*k).and_then(Value::as_u64).unwrap_or(0)).sum()
}

/// Cost and tokens from a transcript line, when it is the final `result`.
pub fn usage_of(line: &str) -> Option<(Option<f64>, Option<u64>)> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("type").and_then(Value::as_str) != Some("result") {
        return None;
    }
    let cost = v.get("total_cost_usd").and_then(Value::as_f64);
    // Tokens: Codex's own count, else Claude's `usage`. A run Claude stopped
    // at its budget reports zeros in `usage` and the real counts per model
    // (checked 2026-12-16, 2.1.332).
    let usage = v
        .get("usage")
        .map_or(0, |u| count(u, &["input_tokens", "output_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"]));
    let per_model: u64 = v.get("modelUsage").and_then(Value::as_object).map_or(0, |m| {
        m.values().map(|x| count(x, &["inputTokens", "outputTokens", "cacheReadInputTokens", "cacheCreationInputTokens"])).sum()
    });
    let tokens = v.get("tokens").and_then(Value::as_u64).or((usage > 0).then_some(usage)).or((per_model > 0).then_some(per_model));
    Some((cost, tokens))
}

/// A cap reached, in words for the owner.
#[derive(Debug, Clone, Serialize)]
pub struct Reached {
    /// `None`: the home.
    pub automation_id: Option<String>,
    pub spent: f64,
    pub cap: f64,
    pub message: String,
    /// The ledger could not be read, so what is spent is not known: nothing capped goes on, and nobody is told a cap was reached.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unreadable: bool,
}

impl Reached {
    /// The stop for a ledger that cannot be read.
    fn unreadable(why: &dyn std::fmt::Display) -> Reached {
        Reached {
            automation_id: None,
            spent: 0.0,
            cap: 0.0,
            message: format!("The spend ledger could not be read ({why}), so nothing under a budget starts until it can."),
            unreadable: true,
        }
    }
}

/// What the overview's spend card shows.
#[derive(Debug, Clone, Serialize)]
pub struct Ledger {
    pub months: Vec<Month>,
    pub monthly_usd: Option<f64>,
    pub per_run_usd: Option<f64>,
}

/// An automation's spend this month, for its page.
#[derive(Debug, Clone, Serialize)]
pub struct AutomationSpend {
    pub period: String,
    pub spent: hangar_store::Totals,
    pub monthly_usd: Option<f64>,
    pub home_monthly_usd: Option<f64>,
    pub per_run_usd: Option<f64>,
    /// How its per-run limit is enforced for its AI tool, in words.
    pub enforced: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Month {
    pub period: String,
    pub total: hangar_store::Totals,
    pub by_automation: Vec<(String, hangar_store::Totals)>,
    pub by_tool: Vec<(String, hangar_store::Totals)>,
    pub by_kind: Vec<(String, hangar_store::Totals)>,
}

impl<S: crate::Scope> Engine<S> {
    /// The caps for a call: the home's, and the automation's own.
    fn caps(&self, automation_id: Option<&str>) -> Vec<Cap> {
        Self::caps_in(&self.registry(), automation_id)
    }

    /// [`Engine::caps`] from `reg`: a run's own snapshot, when it has one (a shadow run's draft is
    /// in no other registry).
    fn caps_in(reg: &Registry, automation_id: Option<&str>) -> Vec<Cap> {
        let mut caps = Vec::new();
        if let Some(m) = reg.settings.budget.monthly_usd {
            caps.push(Cap { automation_id: None, monthly_usd: m });
        }
        if let Some(a) = automation_id.and_then(|a| reg.automations.get(a))
            && let Some(b) = &a.spec.budget
        {
            caps.push(Cap { automation_id: Some(a.id.clone()), monthly_usd: b.monthly_usd });
        }
        caps
    }

    fn reached(&self, cap: &Cap, spent: f64) -> Reached {
        let (scope, file) = match &cap.automation_id {
            Some(a) => (
                a.clone(),
                self.registry().automations.get(a).map_or_else(
                    || format!("automations/{a}/automation.yaml"),
                    |x| self.layout().relative(&x.dir.join(hangar_core::layout::AUTOMATION_FILE)),
                ),
            ),
            None => ("This home".to_string(), "hangar.yaml".to_string()),
        };
        Reached {
            automation_id: cap.automation_id.clone(),
            spent,
            cap: cap.monthly_usd,
            unreadable: false,
            message: format!(
                "Budget reached: {scope} spent ${spent:.2} of ${:.2} this month. Raise `budget.monthly_usd` in {file}, or wait until {}.",
                cap.monthly_usd,
                next_month(self.inner.clock.today())
            ),
        }
    }

    /// The tightest monthly cap that applies to an automation (its own, the home's), with the file it is written in, or
    /// `None` when no cap applies at all.
    pub(crate) fn monthly_cap(&self, automation_id: &str) -> Option<(f64, &'static str)> {
        let file = |c: &Cap| if c.automation_id.is_some() { "automation.yaml" } else { "hangar.yaml" };
        self.caps(Some(automation_id)).into_iter().map(|c| (c.monthly_usd, file(&c))).reduce(|a, b| if b.0 < a.0 { b } else { a })
    }

    /// What is left this month under the tightest cap that applies (the
    /// automation's and the home's), or `None` without a cap.
    pub(crate) async fn month_left(&self, automation_id: Option<&str>) -> Result<Option<f64>> {
        let period = self.inner.clock.period();
        let mut left: Option<f64> = None;
        for cap in self.caps(automation_id) {
            let spent = self.inner.store.spend_totals(&period, cap.automation_id.as_deref()).await?.usd;
            let l = (cap.monthly_usd - spent).max(0.0);
            left = Some(left.map_or(l, |x: f64| x.min(l)));
        }
        Ok(left)
    }

    /// The cap an automation (or the home) is over this month, if any.
    ///
    /// A ledger that cannot be read counts as over: a cap that cannot be checked is not room.
    pub async fn over_budget(&self, automation_id: Option<&str>) -> Option<Reached> {
        self.over_budget_closed(&self.registry(), automation_id).await
    }

    /// [`Self::over_budget`] against `reg`.
    pub(crate) async fn over_budget_closed(&self, reg: &Registry, automation_id: Option<&str>) -> Option<Reached> {
        match self.over_budget_in(reg, automation_id).await {
            Ok(r) => r,
            Err(e) => Some(Reached::unreadable(&e)),
        }
    }

    /// [`Self::over_budget`], with a ledger that cannot be read said rather
    /// than taken for "no cap reached" (#29's line shows it).
    pub async fn over_budget_read(&self, automation_id: Option<&str>) -> Result<Option<Reached>> {
        self.over_budget_in(&self.registry(), automation_id).await
    }

    /// [`Self::over_budget_read`] against `reg`.
    pub(crate) async fn over_budget_in(&self, reg: &Registry, automation_id: Option<&str>) -> Result<Option<Reached>> {
        let period = self.inner.clock.period();
        for cap in Self::caps_in(reg, automation_id) {
            let spent = self.inner.store.spend_totals(&period, cap.automation_id.as_deref()).await?.usd;
            if spent >= cap.monthly_usd {
                return Ok(Some(self.reached(&cap, spent)));
            }
        }
        Ok(None)
    }

    /// Tell the owner, once per scope per month, that a cap stopped something:
    /// one required item and one notification. A ledger that cannot be read is told the same way (once per month for
    /// the home, whatever the number of automations it stops), so a halt is never only a line in the log.
    pub(crate) async fn budget_reached(&self, r: &Reached) {
        let period = self.inner.clock.period();
        let (subject, action, title, how, headline) = if r.unreadable {
            (
                format!("budget-ledger:{period}"),
                "budget.unreadable",
                "Spend ledger unreadable".to_string(),
                "Nothing under a budget starts until it can be read; check the database file (disk space, permissions) and restart Hangar if it stays unreadable.",
                "Spend ledger unreadable",
            )
        } else {
            (
                format!("budget:{}:{period}", r.automation_id.as_deref().unwrap_or("home")),
                "budget.reached",
                hangar_core::analyse::cut(&r.message, 200),
                "Raise the cap if the spend is expected; otherwise look at what ran (the overview's spend card).",
                "Budget reached",
            )
        };
        let now = self.now();
        let item = hangar_core::model::ActionItem {
            id: new_id(),
            run_id: None,
            case_id: None,
            automation_id: r.automation_id.clone(),
            title,
            detail: r.message.clone(),
            priority: hangar_core::enums::Priority::Required,
            owner: hangar_core::enums::Owner::Me,
            status: hangar_core::enums::ItemStatus::Open,
            tags: vec![crate::runner::ENGINE_TAG.into()],
            due: None,
            source_url: None,
            how: Some(how.into()),
            prompt: None,
            blocked_on: None,
            drop_reason: None,
            triage: hangar_core::model::Triage::default(),
            created_at: now,
            updated_at: now,
            resolved_at: None,
        };
        // The claim and the item are one transaction: a save that fails (the same failing database an unreadable ledger
        // points to) keeps no claim, so the next refusal tells the owner again instead of the month going without.
        match self.inner.store.save_items_claiming_once(vec![item], &format!("{action}|{subject}"), now).await {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                tracing::warn!("could not save the notice `{action}`: {e}");
                return;
            }
        }
        if r.unreadable {
            tracing::warn!("{}", r.message);
        }
        self.audit("hangar", action, subject, json!({ "spent": r.spent, "cap": r.cap })).await;
        self.alert(Alert::new(AlertKind::Budget, Rules::normal()).at("settings"), headline, &r.message);
        self.inner.bus.publish("item", None);
    }

    /// Take the one claim on `action` for `subject`: `true` for the one caller that did, in this process or any other on
    /// the home. A claim that cannot be written is not taken (the notice is skipped, never repeated).
    pub(crate) async fn claim_once(&self, subject: &str, action: &str) -> bool {
        self.inner.store.claim_once(&format!("{action}|{subject}"), self.now()).await.unwrap_or(false)
    }

    /// Make an AI-tool call through the ledger: reserve and check, call with a
    /// tap on the transcript, settle on every outcome. A capped call over a
    /// cap is not made (`Failed` with the reason) and is recorded as skipped.
    pub(crate) async fn metered(
        &self,
        Meter(kind, automation_id, run_id): Meter<'_>,
        executor: &Arc<dyn Executor>,
        mut req: ExecRequest,
        cancel: CancellationToken,
        mut sink: LineSink,
    ) -> std::result::Result<ExecOutput, ExecError> {
        let period = self.inner.clock.period();
        // This handle's registry: a run's own snapshot from a run's handle, the live one for a call that is no run's.
        let run_reg = self.registry();
        let caps = Self::caps_in(&run_reg, automation_id);
        // A Claude call's own cap: the tighter of its own and the home's per-run default. A call with none under a
        // monthly cap is handed an equal share of what the month leaves (the remainder over `max_concurrent_runs`),
        // reserved in the same transaction that checks the cap, so calls going together never pass it between them.
        let mut own: Option<f64> = None;
        let mut spec_cap = None;
        let mut per_run = None;
        let claude = matches!(req.spec, ExecutorSpec::Claude { .. });
        if let ExecutorSpec::Claude { max_budget_usd, .. } = &req.spec {
            spec_cap = *max_budget_usd;
            per_run = if kind == Kind::Run { run_reg.settings.budget.per_run_usd } else { None };
            own = [spec_cap, per_run].into_iter().flatten().reduce(f64::min);
        }
        // A cap set on the run itself (a re-run's, an eval's) replaced the spec's.
        let run_cap = match (kind, run_id) {
            (Kind::Run, Some(id)) => self.inner.store.get_run(id).await.ok().and_then(|r| r.context.max_budget_usd).is_some(),
            _ => false,
        };
        let slots = run_reg.settings.max_concurrent_runs.max(1);
        let row = SpendRow {
            id: new_id(),
            at: self.now(),
            period: period.clone(),
            kind: kind.as_str().into(),
            automation_id: automation_id.map(String::from),
            run_id: run_id.map(String::from),
            tool: req.spec.agent().map(|a| a.as_str().to_string()),
            status: "pending".into(),
            reserved: if claude { own.unwrap_or(0.0) } else { 0.0 },
            cost_usd: None,
            tokens: None,
        };
        let id = row.id.clone();
        let (reserved, waited) = self.reserve_call(&row, &caps, (kind, claude), own, slots, req.timeout, &cancel).await?;
        // Time spent waiting for room counts against the call's timeout: `timeout_secs` bounds the whole call.
        req.timeout = req.timeout.saturating_sub(waited);
        let mut applied: Option<(f64, hangar_core::model::CapSource)> = None;
        if let (ExecutorSpec::Claude { max_budget_usd, .. }, Some(cap)) = (&mut req.spec, reserved) {
            use hangar_core::model::CapSource;
            *max_budget_usd = Some(cap);
            let from = if own.is_none_or(|o| cap < o) {
                CapSource::Month
            } else if run_cap {
                CapSource::Run
            } else if spec_cap.is_some_and(|s| per_run.is_none_or(|p| s <= p)) {
                CapSource::Own
            } else {
                CapSource::PerRun
            };
            applied = Some((cap, from));
        }
        let seen: Arc<Mutex<(Option<f64>, Option<u64>)>> = Arc::default();
        let tap = Arc::clone(&seen);
        let wrapped: LineSink = Box::new(move |line: &str| {
            if let (Some(u), Ok(mut s)) = (usage_of(line), tap.lock()) {
                *s = u;
            }
            sink(line);
        });
        let out = match executor.execute(req, cancel, wrapped).await {
            Err(ExecError::BudgetStopped { message, .. }) => {
                Err(ExecError::BudgetStopped { message, cap_usd: applied.map(|a| a.0), cap_from: applied.map(|a| a.1) })
            }
            other => other,
        };
        let (cost, tokens) = match &out {
            Ok(o) if o.cost_usd.is_some() || o.tokens.is_some() => (o.cost_usd, o.tokens),
            _ => seen.lock().map(|s| *s).unwrap_or_default(),
        };
        if let Err(e) = self.inner.store.settle_spend(&id, cost, tokens).await {
            tracing::warn!("could not settle a call in the spend ledger: {e}");
        }
        // What it held is free (or spent): a call waiting for room may fit now.
        self.inner.budget_freed.notify_waiters();
        self.warn_near(&period, &caps).await;
        self.inner.bus.publish("spend", None);
        out
    }

    /// Reserve a call in the ledger. Returns the cap the tool is to be handed (`None`: none applies). A capped Claude
    /// call reserves its share and waits, up to its timeout, while calls going hold the room; "Budget reached" is
    /// said only when the month is really spent.
    #[allow(clippy::too_many_arguments)]
    async fn reserve_call(
        &self,
        row: &SpendRow,
        caps: &[Cap],
        (kind, claude): (Kind, bool),
        own: Option<f64>,
        slots: usize,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> std::result::Result<(Option<f64>, Duration), ExecError> {
        let share = claude && kind.capped();
        let applies = |reserved: f64| (own.is_some() || (share && !caps.is_empty())).then_some(reserved);
        if !share {
            return match self.inner.store.reserve(row.clone(), caps.to_vec(), kind.capped() && !claude).await {
                Ok(None) => Ok((applies(row.reserved), Duration::ZERO)),
                Ok(Some((cap, spent))) => Err(self.refuse(row, &cap, spent).await),
                Err(e) => self.unrecorded(&e, kind, caps).map(|()| (applies(row.reserved), Duration::ZERO)),
            };
        }
        // The wait is bounded by the call's timeout, measured on the engine's clock; what it takes is taken from the
        // tool's own timeout (see `metered`). A reservation is never dropped while it is being written: cancel and the
        // timeout are honoured between attempts, and a reservation that lands as one of them fires is released.
        let started = self.inner.clock.mono();
        let waited = || self.inner.clock.mono().since(started);
        let deadline = self.inner.clock.sleep(timeout);
        tokio::pin!(deadline);
        loop {
            let freed = self.inner.budget_freed.notified();
            tokio::pin!(freed);
            freed.as_mut().enable();
            match self.inner.store.reserve_share(row.clone(), caps.to_vec(), own, slots).await {
                Ok(hangar_store::Reservation::Held(amount)) => {
                    if cancel.is_cancelled() || waited() >= timeout {
                        let timed_out = !cancel.is_cancelled();
                        if let Err(e) = self.inner.store.release_spend(&row.id).await {
                            tracing::warn!("could not release a reservation in the spend ledger: {e}");
                        }
                        self.inner.budget_freed.notify_waiters();
                        return Err(if timed_out { waited_out() } else { ExecError::Cancelled });
                    }
                    return Ok((applies(amount), waited()));
                }
                Ok(hangar_store::Reservation::Spent(cap, spent)) => return Err(self.refuse(row, &cap, spent).await),
                Ok(hangar_store::Reservation::Full { .. }) => {
                    // Woken by a settle in this process, or by the poll: the ledger is shared with every other process on
                    // the home (a foreground run or eval), which cannot notify this one.
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => return Err(ExecError::Cancelled),
                        () = &mut deadline => {
                            let _ = self.inner.store.reserve(SpendRow { status: "skipped".into(), reserved: 0.0, ..row.clone() }, vec![], false).await;
                            return Err(waited_out());
                        }
                        () = &mut freed => {}
                        () = self.inner.clock.sleep(WAIT_POLL) => {}
                    }
                }
                Err(e) => return self.unrecorded(&e, kind, caps).map(|()| (applies(row.reserved), waited())),
            }
        }
    }

    /// A call whose reservation could not be written or read: a capped call under a cap is refused (what is spent
    /// cannot be seen, so room is not assumed); one no cap stops goes on, uncounted, with the reason logged.
    fn unrecorded(&self, e: &hangar_store::StoreError, kind: Kind, caps: &[Cap]) -> std::result::Result<(), ExecError> {
        if kind.capped() && !caps.is_empty() {
            tracing::warn!("a capped call was refused: the spend ledger could not be used: {e}");
            return Err(ExecError::Failed(Reached::unreadable(e).message));
        }
        tracing::warn!("could not record a call in the spend ledger: {e}");
        Ok(())
    }

    /// A call refused because a cap's month is spent: recorded as skipped, the owner told once.
    async fn refuse(&self, row: &SpendRow, cap: &Cap, spent: f64) -> ExecError {
        let r = self.reached(cap, spent);
        let _ = self.inner.store.reserve(SpendRow { status: "skipped".into(), reserved: 0.0, ..row.clone() }, vec![], false).await;
        self.budget_reached(&r).await;
        ExecError::Failed(r.message)
    }

    /// Notify once per scope per month when spend passes 80% of a cap.
    async fn warn_near(&self, period: &str, caps: &[Cap]) {
        for cap in caps {
            let Ok(t) = self.inner.store.spend_totals(period, cap.automation_id.as_deref()).await else { continue };
            if t.usd < 0.8 * cap.monthly_usd {
                continue;
            }
            let subject = format!("budget:{}:{period}", cap.automation_id.as_deref().unwrap_or("home"));
            if !self.claim_once(&subject, "budget.warned").await {
                continue;
            }
            self.audit("hangar", "budget.warned", subject, json!({ "spent": t.usd, "cap": cap.monthly_usd })).await;
            let scope = cap.automation_id.clone().unwrap_or_else(|| "This home".into());
            self.alert(
                cap.automation_id
                    .as_deref()
                    .map_or_else(
                        || Alert::new(AlertKind::Budget, Rules::normal()),
                        |id| Alert::new(AlertKind::Budget, Rules::normal()).of(id),
                    )
                    .usd(t.usd)
                    .at("settings"),
                "Budget at 80%",
                &format!("{scope} spent ${:.2} of ${:.2} this month.", t.usd, cap.monthly_usd),
            );
        }
    }

    /// What an automation spent this month, against its caps.
    pub async fn automation_spend(&self, automation_id: &str) -> Result<AutomationSpend> {
        let reg = self.registry();
        let a = reg.automations.get(automation_id).ok_or_else(|| crate::EngineError::NotFound(format!("automation {automation_id}")))?;
        let exec = reg.executor_of(&a.spec);
        let per_run = [exec.max_budget_usd(), reg.settings.budget.per_run_usd].into_iter().flatten().reduce(f64::min);
        let enforced = match exec.agent() {
            Some(hangar_core::enums::Agent::Claude) => match per_run {
                Some(c) => format!("each run stops at ${c:.2} (Claude Code's --max-budget-usd)"),
                None => "no per-run cap: set `max_budget_usd` or `budget.per_run_usd`. Under a monthly budget each run is handed an equal share of what the month leaves".into(),
            },
            Some(t) => format!("{} reports no dollars: each run is bounded by its timeout, and shows its tokens", t.name()),
            None => "a command: no AI-tool spend".into(),
        };
        Ok(AutomationSpend {
            period: self.inner.clock.period(),
            spent: self.inner.store.spend_totals(&self.inner.clock.period(), Some(automation_id)).await?,
            monthly_usd: a.spec.budget.as_ref().map(|b| b.monthly_usd),
            home_monthly_usd: reg.settings.budget.monthly_usd,
            per_run_usd: per_run,
            enforced,
        })
    }

    /// The spend ledger: this month and the ones before, with breakdowns.
    pub async fn ledger(&self, months: usize) -> Result<Ledger> {
        let now = self.inner.clock.today();
        let mut out = Vec::new();
        for back in 0..months.clamp(1, 12) {
            let total_months = now.year() * 12 + now.month0() as i32 - back as i32;
            let period = format!("{:04}-{:02}", total_months.div_euclid(12), total_months.rem_euclid(12) + 1);
            out.push(Month {
                total: self.inner.store.spend_totals(&period, None).await?,
                by_automation: self.inner.store.spend_by(&period, "automation").await?,
                by_tool: self.inner.store.spend_by(&period, "tool").await?,
                by_kind: self.inner.store.spend_by(&period, "kind").await?,
                period,
            });
        }
        let reg = self.registry();
        Ok(Ledger { months: out, monthly_usd: reg.settings.budget.monthly_usd, per_run_usd: reg.settings.budget.per_run_usd })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_is_read_from_the_final_result_line_of_any_tool() {
        assert_eq!(
            usage_of(r#"{"type":"result","total_cost_usd":0.42,"usage":{"input_tokens":10,"output_tokens":5}}"#),
            Some((Some(0.42), Some(15)))
        );
        assert_eq!(
            usage_of(r#"{"type":"result","is_error":true,"subtype":"error_max_budget_usd","total_cost_usd":2.01}"#),
            Some((Some(2.01), None))
        );
        assert_eq!(usage_of(r#"{"type":"result","agent":"Codex","tokens":11500}"#), Some((None, Some(11500))));
        let stopped = r#"{"type":"result","is_error":true,"total_cost_usd":0.109,"usage":{"input_tokens":0,"output_tokens":0},"modelUsage":{"claude-opus-5-5":{"inputTokens":2,"outputTokens":76,"cacheReadInputTokens":17000,"cacheCreationInputTokens":4000}}}"#;
        assert_eq!(usage_of(stopped), Some((Some(0.109), Some(21078))), "Claude's own per-model counts when it stopped at its budget");
        assert_eq!(
            usage_of(r#"{"type":"result","total_cost_usd":0.1,"usage":{"input_tokens":0},"modelUsage":[]}"#),
            Some((Some(0.1), None)),
            "no counts anywhere"
        );
        assert_eq!(usage_of(r#"{"type":"result","modelUsage":{"m":{"inputTokens":0}}}"#), Some((None, None)));
        assert_eq!(usage_of(r#"{"type":"assistant"}"#), None);
        assert_eq!(usage_of("not json"), None);
        assert!(
            Kind::Run.capped() && Kind::Analyse.capped() && Kind::Resolve.capped() && !Kind::Verify.capped() && !Kind::Deliver.capped()
        );
        let clock = crate::Clock::system();
        assert_eq!(clock.period().len(), 7);
        assert_eq!(next_month(chrono::NaiveDate::from_ymd_opt(2026, 12, 5).expect("date")), "1 January");
        assert_eq!(next_month(chrono::NaiveDate::from_ymd_opt(2026, 3, 31).expect("date")), "1 April");
    }

    /// #88 R11-F002: a delivery check is stopped by a spent cap like any other background call; Verify and Deliver
    /// are still only counted. #88 R11-F006: a ledger that cannot be used refuses a capped call under a cap only.
    #[tokio::test]
    async fn a_delivery_check_is_refused_over_a_cap_and_an_unusable_ledger_stops_a_capped_call() {
        let home = tempfile::tempdir().expect("tempdir");
        std::fs::write(home.path().join("hangar.yaml"), "notifications: false\n").expect("settings");
        let clock = crate::Clock::manual();
        let e = Engine::builder(home.path())
            .store(hangar_store::Store::in_memory().expect("store"))
            .clock(clock.clone())
            .build()
            .expect("engine");
        let caps = vec![Cap { automation_id: None, monthly_usd: 1.0 }];
        let period = clock.period();
        let mut spent = pending("spent", &period);
        spent.status = "done".into();
        spent.cost_usd = Some(2.0);
        e.store().reserve(spent, vec![], false).await.expect("spent");
        let go = |id: &'static str, kind: Kind, claude: bool, caps: Vec<Cap>| {
            let (e, period) = (e.clone(), period.clone());
            async move {
                e.reserve_call(
                    &pending(id, &period),
                    &caps,
                    (kind, claude),
                    Some(0.2),
                    2,
                    Duration::from_secs(60),
                    &CancellationToken::new(),
                )
                .await
            }
        };
        let refused = go("resolve", Kind::Resolve, true, caps.clone()).await;
        assert!(matches!(&refused, Err(ExecError::Failed(m)) if m.contains("Budget reached")), "{refused:?}");
        assert!(go("verify", Kind::Verify, true, caps.clone()).await.is_ok(), "counted only");
        assert!(go("deliver", Kind::Deliver, false, caps.clone()).await.is_ok(), "counted only");
        e.store().hide_tables(&["spend"], true).await.expect("hide");
        for (id, kind, claude) in [("r", Kind::Run, true), ("t", Kind::Triage, false)] {
            let r = go(id, kind, claude, caps.clone()).await;
            assert!(matches!(&r, Err(ExecError::Failed(m)) if m.contains("could not be read")), "{kind:?}: {r:?}");
        }
        assert!(go("v", Kind::Verify, true, caps.clone()).await.is_ok(), "never stopped, even unrecorded");
        assert!(go("n", Kind::Run, true, vec![]).await.is_ok(), "no cap, nothing to enforce");
    }

    fn pending(id: &str, period: &str) -> SpendRow {
        SpendRow {
            id: id.into(),
            at: chrono::Utc::now(),
            period: period.into(),
            kind: "run".into(),
            automation_id: None,
            run_id: None,
            tool: Some("claude".into()),
            status: "pending".into(),
            reserved: 0.0,
            cost_usd: None,
            tokens: None,
        }
    }

    /// A reservation that lands as a stop or the timeout fires is given back: nothing stays pending, and no second row
    /// is written under the same id.
    #[tokio::test]
    async fn a_reservation_that_lands_as_the_call_is_stopped_or_times_out_is_released() {
        let home = tempfile::tempdir().expect("tempdir");
        std::fs::write(home.path().join("hangar.yaml"), "notifications: false\n").expect("settings");
        let clock = crate::Clock::manual();
        let e = Engine::builder(home.path())
            .store(hangar_store::Store::in_memory().expect("store"))
            .clock(clock.clone())
            .build()
            .expect("engine");
        let caps = vec![Cap { automation_id: None, monthly_usd: 10.0 }];
        let period = clock.period();
        let go = |id: &'static str, timeout: Duration, cancel: CancellationToken| {
            let (e, caps, period) = (e.clone(), caps.clone(), period.clone());
            async move { e.reserve_call(&pending(id, &period), &caps, (Kind::Run, true), None, 2, timeout, &cancel).await }
        };
        let stopped = CancellationToken::new();
        stopped.cancel();
        assert!(matches!(go("stopped", Duration::from_secs(60), stopped).await, Err(ExecError::Cancelled)));
        let late = go("late", Duration::ZERO, CancellationToken::new()).await;
        assert!(matches!(&late, Err(ExecError::Failed(m)) if m.contains("Waited for budget")), "{late:?}");
        for id in ["stopped", "late"] {
            let r = e.store().spend_row(id).await.expect("row").expect("a row");
            assert_eq!((r.status.as_str(), r.reserved), ("skipped", 0.0), "{id}");
        }
        let t = e.store().spend_totals(&period, None).await.expect("totals");
        assert_eq!((t.held, t.skipped, t.calls), (0.0, 2, 0), "nothing is held or pending");
        // A call that is let through waited no time on a manual clock.
        let ok = go("ok", Duration::from_secs(60), CancellationToken::new()).await.expect("held");
        assert_eq!(ok, (Some(5.0), Duration::ZERO));
    }
}
