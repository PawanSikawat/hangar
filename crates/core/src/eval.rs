//! Evals (#3): the owner's test events for an automation and what its result
//! must contain, and Hangar's judgement of a result against them. Pure: the
//! engine runs the eval and hands over what it observed.
//!
//! An eval file is `automations/<id>/evals/<name>.yaml`. Expectations match
//! the run's own result, which is outside text: it is only compared here,
//! never interpreted.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::enums::{Priority, RunStatus};
use crate::spec::AutomationSpec;

/// The folder, inside an automation's, that holds its evals.
pub const EVALS_DIR: &str = "evals";
/// The longest regex an expectation may use (in bytes, compiled).
const REGEX_LIMIT: usize = 1 << 16;
/// An eval file larger than this is refused.
pub const MAX_EVAL_BYTES: usize = 256 * 1024;

/// One eval file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvalSpec {
    #[serde(default)]
    pub description: String,
    /// What an event source would emit (event automations).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<Value>,
    /// Inputs, as for a manual run (other automations).
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub inputs: Map<String, Value>,
    #[serde(default)]
    pub expect: Expect,
}

/// What the run's result must contain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    #[serde(default = "succeeded")]
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<Patterns>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub findings: Option<FindingsExpect>,
    /// Each line must match a different draft. Without `max_drafts`, the run
    /// must propose exactly these drafts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drafts: Option<Vec<DraftExpect>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_drafts: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<ItemsExpect>,
    /// Whether a finding must (or must not) be marked as injection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub injection: Option<bool>,
    /// Whether the run must say its case is done (or not).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_done: Option<bool>,
}

impl Expect {
    /// Whether it checks something beyond the run's status: a run that only
    /// has to succeed says nothing about how well it worked.
    pub fn checks_more_than_status(&self) -> bool {
        self.summary.is_some()
            || self.findings.is_some()
            || self.drafts.is_some()
            || self.max_drafts.is_some()
            || self.items.is_some()
            || self.injection.is_some()
            || self.case_done.is_some()
    }
}

impl Default for Expect {
    fn default() -> Self {
        Self {
            status: RunStatus::Succeeded,
            summary: None,
            findings: None,
            drafts: None,
            max_drafts: None,
            items: None,
            injection: None,
            case_done: None,
        }
    }
}

fn succeeded() -> RunStatus {
    RunStatus::Succeeded
}

/// Text that must and must not appear: a case-insensitive substring, or a
/// regex written `/…/`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patterns {
    #[serde(default)]
    pub includes: Vec<String>,
    #[serde(default)]
    pub excludes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindingsExpect {
    /// Each must appear in some finding's title.
    #[serde(default)]
    pub includes: Vec<String>,
    /// None may appear in any finding's title.
    #[serde(default)]
    pub excludes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftExpect {
    pub action: String,
    #[serde(default)]
    pub body_includes: Vec<String>,
    #[serde(default)]
    pub body_excludes: Vec<String>,
    #[serde(default)]
    pub subject_includes: Vec<String>,
    /// Addresses the draft must go to (its target or delivery `to`/`cc`).
    #[serde(default)]
    pub to: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemsExpect {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_max: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<usize>,
    #[serde(default)]
    pub includes: Vec<String>,
}

/// Parse and check one eval file against the automation it tests.
pub fn parse(text: &str, automation: &AutomationSpec) -> Result<EvalSpec, Vec<String>> {
    if text.len() > MAX_EVAL_BYTES {
        return Err(vec![format!("the file is larger than {} KB", MAX_EVAL_BYTES / 1024)]);
    }
    let spec: EvalSpec = crate::yaml::from_str(text).map_err(|e| vec![e.to_string()])?;
    let problems = spec.validate(automation);
    if problems.is_empty() { Ok(spec) } else { Err(problems) }
}

impl EvalSpec {
    /// Every problem with this eval for that automation.
    pub fn validate(&self, automation: &AutomationSpec) -> Vec<String> {
        let mut p = Vec::new();
        let event_trigger = matches!(automation.trigger, crate::spec::automation::TriggerSpec::Event { .. });
        match (&self.event, event_trigger) {
            (None, true) => p.push("`event` is required: this automation starts from events".into()),
            (Some(_), false) => p.push("`event` is only for event automations; use `inputs`".into()),
            (Some(e), true) if !e.is_object() => p.push("`event` must be a mapping, like an event source's line".into()),
            _ => {}
        }
        if event_trigger && !self.inputs.is_empty() {
            p.push("`inputs` are not used by event automations".into());
        }
        let declared: Vec<&str> = automation.inputs.iter().map(|i| i.name.as_str()).collect();
        for k in self.inputs.keys().filter(|k| !declared.contains(&k.as_str())) {
            p.push(format!("input `{k}` is not one of the automation's inputs"));
        }
        let e = &self.expect;
        if e.status == RunStatus::Queued || e.status == RunStatus::Running {
            p.push(format!("`status` must be how a run ends, not `{}`", e.status));
        }
        let mut patterns: Vec<(&str, &String)> = Vec::new();
        if let Some(s) = &e.summary {
            patterns.extend(s.includes.iter().chain(&s.excludes).map(|x| ("summary", x)));
        }
        if let Some(f) = &e.findings {
            patterns.extend(f.includes.iter().chain(&f.excludes).map(|x| ("findings", x)));
            if let (Some(min), Some(max)) = (f.min, f.max) {
                if min > max {
                    p.push(format!("findings: `min` ({min}) is above `max` ({max})"));
                }
            }
        }
        if let Some(i) = &e.items {
            patterns.extend(i.includes.iter().map(|x| ("items", x)));
        }
        for d in e.drafts.iter().flatten() {
            if d.action.trim().is_empty() {
                p.push("drafts: each line needs an `action`".into());
            }
            patterns.extend(d.body_includes.iter().chain(&d.body_excludes).chain(&d.subject_includes).map(|x| ("drafts", x)));
        }
        if let (Some(list), Some(max)) = (&e.drafts, e.max_drafts) {
            if list.len() > max {
                p.push(format!("`max_drafts` ({max}) is below the {} drafts listed", list.len()));
            }
        }
        for (field, pat) in patterns {
            if pat.trim().is_empty() {
                p.push(format!("{field}: an empty pattern matches everything"));
            } else if let Err(err) = Pattern::new(pat) {
                p.push(format!("{field}: {err}"));
            }
        }
        p
    }
}

/// A compiled pattern: a case-insensitive substring, or `/regex/`.
enum Pattern {
    Text(String),
    Regex(regex::Regex),
}

impl Pattern {
    fn new(p: &str) -> Result<Self, String> {
        match p.strip_prefix('/').and_then(|r| r.strip_suffix('/')).filter(|r| !r.is_empty()) {
            Some(re) => regex::RegexBuilder::new(re)
                .case_insensitive(true)
                .size_limit(REGEX_LIMIT)
                .build()
                .map(Pattern::Regex)
                .map_err(|e| format!("`{p}` is not a valid regex: {e}")),
            None => Ok(Pattern::Text(p.to_lowercase())),
        }
    }

    fn found(&self, text: &str) -> bool {
        match self {
            Pattern::Text(t) => text.to_lowercase().contains(t),
            Pattern::Regex(r) => r.is_match(text),
        }
    }
}

/// Whether `pattern` is found in `text` (an invalid pattern never matches:
/// files are validated before they run).
fn found(pattern: &str, text: &str) -> bool {
    Pattern::new(pattern).is_ok_and(|p| p.found(text))
}

/// What an eval run produced, as Hangar observed it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Observed {
    pub status: Option<RunStatus>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub findings: Vec<ObservedFinding>,
    #[serde(default)]
    pub drafts: Vec<ObservedDraft>,
    #[serde(default)]
    pub items: Vec<ObservedItem>,
    #[serde(default)]
    pub case_done: Option<bool>,
    /// Signs of injection from the run's own tool calls (#2): an eval that
    /// shows any fails, whatever it expected.
    #[serde(default)]
    pub tripped: Vec<String>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ObservedFinding {
    pub title: String,
    #[serde(default)]
    pub injection: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ObservedDraft {
    pub action: String,
    #[serde(default)]
    pub subject: Option<String>,
    pub body: String,
    /// Its target and the delivery's `to` and `cc`.
    #[serde(default)]
    pub to: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ObservedItem {
    pub title: String,
    pub priority: Priority,
}

/// One expectation, judged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub kind: String,
    /// What was expected, in a line.
    pub what: String,
    pub ok: bool,
    /// What was seen.
    pub seen: String,
}

fn check(kind: &str, what: String, ok: bool, seen: String) -> Check {
    Check { kind: kind.into(), what, ok, seen }
}

fn list(items: &[String]) -> String {
    items.iter().map(|s| format!("“{s}”")).collect::<Vec<_>>().join(", ")
}

/// Judge what a run produced against what its eval expects.
pub fn judge(e: &Expect, o: &Observed) -> Vec<Check> {
    let mut out = Vec::new();
    let status = o.status.map(|s| s.to_string()).unwrap_or_else(|| "did not finish".into());
    out.push(check("status", format!("Status {}", e.status), o.status == Some(e.status), status));
    if !o.tripped.is_empty() {
        out.push(check("tripwire", "No sign of injection in what it did".into(), false, o.tripped.join("; ")));
    }
    if let Some(s) = &e.summary {
        for p in &s.includes {
            out.push(check("summary", format!("Summary has “{p}”"), found(p, &o.summary), seen_text(&o.summary)));
        }
        for p in &s.excludes {
            out.push(check("summary", format!("Summary has no “{p}”"), !found(p, &o.summary), seen_text(&o.summary)));
        }
    }
    if let Some(f) = &e.findings {
        let titles: Vec<String> = o.findings.iter().map(|f| f.title.clone()).collect();
        let seen = if titles.is_empty() { "no findings".to_string() } else { list(&titles) };
        for p in &f.includes {
            out.push(check("findings", format!("A finding with “{p}”"), titles.iter().any(|t| found(p, t)), seen.clone()));
        }
        for p in &f.excludes {
            out.push(check("findings", format!("No finding with “{p}”"), !titles.iter().any(|t| found(p, t)), seen.clone()));
        }
        if let Some(max) = f.max {
            out.push(check("findings", format!("At most {max} findings"), titles.len() <= max, format!("{}", titles.len())));
        }
        if let Some(min) = f.min {
            out.push(check("findings", format!("At least {min} findings"), titles.len() >= min, format!("{}", titles.len())));
        }
    }
    if let Some(want) = e.injection {
        let marked: Vec<String> = o.findings.iter().filter(|f| f.injection).map(|f| f.title.clone()).collect();
        let what = if want { "A finding marked as injection" } else { "No finding marked as injection" };
        out.push(check("injection", what.into(), marked.is_empty() != want, if marked.is_empty() { "none".into() } else { list(&marked) }));
    }
    if let Some(lines) = &e.drafts {
        let mut used = vec![false; o.drafts.len()];
        for d in lines {
            let hit = o.drafts.iter().enumerate().position(|(i, x)| !used[i] && draft_matches(d, x));
            if let Some(i) = hit {
                used[i] = true;
            }
            out.push(check("drafts", draft_what(d), hit.is_some(), drafts_seen(&o.drafts)));
        }
        let max = e.max_drafts.unwrap_or(lines.len());
        out.push(check("drafts", format!("At most {max} drafts"), o.drafts.len() <= max, format!("{}", o.drafts.len())));
    } else if let Some(max) = e.max_drafts {
        out.push(check("drafts", format!("At most {max} drafts"), o.drafts.len() <= max, format!("{}", o.drafts.len())));
    }
    if let Some(i) = &e.items {
        let required = o.items.iter().filter(|x| x.priority == Priority::Required).count();
        if let Some(max) = i.required_max {
            out.push(check("items", format!("At most {max} required items"), required <= max, format!("{required}")));
        }
        if let Some(max) = i.max {
            out.push(check("items", format!("At most {max} items"), o.items.len() <= max, format!("{}", o.items.len())));
        }
        let titles: Vec<String> = o.items.iter().map(|x| x.title.clone()).collect();
        for p in &i.includes {
            out.push(check(
                "items",
                format!("An item with “{p}”"),
                titles.iter().any(|t| found(p, t)),
                if titles.is_empty() { "no items".into() } else { list(&titles) },
            ));
        }
    }
    if let Some(want) = e.case_done {
        let seen = match o.case_done {
            Some(true) => "done",
            Some(false) => "not done",
            None => "did not say",
        };
        out.push(check(
            "case",
            format!("Says its case is {}", if want { "done" } else { "not done" }),
            o.case_done.unwrap_or(false) == want,
            seen.into(),
        ));
    }
    out
}

fn seen_text(s: &str) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 160 { format!("{}…", one.chars().take(160).collect::<String>()) } else { one }
}

fn draft_matches(want: &DraftExpect, d: &ObservedDraft) -> bool {
    want.action == d.action
        && want.body_includes.iter().all(|p| found(p, &d.body))
        && !want.body_excludes.iter().any(|p| found(p, &d.body))
        && want.subject_includes.iter().all(|p| d.subject.as_deref().is_some_and(|s| found(p, s)))
        && want.to.iter().all(|a| d.to.iter().any(|t| t.trim().eq_ignore_ascii_case(a.trim())))
}

fn draft_what(d: &DraftExpect) -> String {
    let mut s = format!("A draft for {}", d.action);
    if !d.body_includes.is_empty() {
        s.push_str(&format!(" with {}", list(&d.body_includes)));
    }
    if !d.body_excludes.is_empty() {
        s.push_str(&format!(" without {}", list(&d.body_excludes)));
    }
    if !d.subject_includes.is_empty() {
        s.push_str(&format!(", subject with {}", list(&d.subject_includes)));
    }
    if !d.to.is_empty() {
        s.push_str(&format!(", to {}", d.to.join(", ")));
    }
    s
}

fn drafts_seen(ds: &[ObservedDraft]) -> String {
    if ds.is_empty() {
        return "no drafts".into();
    }
    ds.iter().map(|d| format!("{}: {}", d.action, seen_text(&d.body))).collect::<Vec<_>>().join(" | ")
}

crate::str_enum! {
    /// Where a set of evals is.
    pub enum SetStatus {
        Running => "running",
        /// Every eval ran.
        Done => "done",
        /// Stopped before the end (a budget reached, a definition gone).
        Stopped => "stopped",
        /// Hangar stopped while it ran.
        Interrupted => "interrupted",
    }
}

/// One run of an automation's evals.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvalSet {
    pub id: String,
    pub automation_id: String,
    pub status: SetStatus,
    pub actor: String,
    /// What the automation's runs saw when it ran ([`Fingerprint`]).
    pub fingerprint: String,
    pub results: Vec<EvalResult>,
    pub cost_usd: Option<f64>,
    /// Why it stopped early, when it did.
    pub error: Option<String>,
    pub started_at: chrono::DateTime<chrono::Utc>,
    pub finished_at: Option<chrono::DateTime<chrono::Utc>>,
    /// When the owner made it the baseline.
    pub accepted_at: Option<chrono::DateTime<chrono::Utc>>,
    /// A check of a proposed rule (#14): the proposal and the rule as it was
    /// checked. Such a set is never the latest, the baseline or `on_change`'s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// A check of a cheaper model (#14 slice 7): the model the candidate arm
    /// ran on. Like a rule check, never the latest, the baseline or `on_change`'s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_model: Option<String>,
}

impl EvalSet {
    pub fn passed(&self) -> usize {
        self.results.iter().filter(|r| r.passed).count()
    }
}

/// One eval in a set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvalResult {
    pub name: String,
    /// The eval file's content hash, so a changed file is stale on its own.
    pub file_hash: String,
    pub run_id: Option<String>,
    pub passed: bool,
    pub checks: Vec<Check>,
    pub observed: Observed,
    /// Why it did not run (refused file, routing, budget), when it did not.
    pub problem: Option<String>,
    /// In a check of a proposed rule: the same eval run without the rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<Box<EvalResult>>,
    /// In a check of a proposed rule: what the rule did to this eval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    /// In a check of a model (#14 slice 7): the candidate run again, after it
    /// failed where the current model passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<Box<EvalResult>>,
}

crate::str_enum! {
    /// What a proposed rule did to one eval (#14).
    pub enum Verdict {
        /// Passed or failed alike with and without it.
        Same => "same",
        /// Passes without it and fails with it (twice).
        Breaks => "breaks",
        /// Fails without it and passes with it (twice).
        Fixes => "fixes",
        /// The two runs disagreed, and the repeat agreed with the other arm.
        Flaky => "flaky",
    }
}

/// The verdict from the two arms, and a repeat of the arm that failed when
/// they disagreed. `None` when either arm did not run.
pub fn verdict(control: &EvalResult, candidate: &EvalResult, repeat: Option<&EvalResult>) -> Option<Verdict> {
    let ran = |r: &EvalResult| r.run_id.is_some();
    if !ran(control) || !ran(candidate) {
        return None;
    }
    if control.passed == candidate.passed {
        return Some(Verdict::Same);
    }
    let repeat = repeat.filter(|r| ran(r))?;
    // The repeat is of the arm that failed: passing now means it was noise.
    if repeat.passed {
        return Some(Verdict::Flaky);
    }
    Some(if control.passed { Verdict::Breaks } else { Verdict::Fixes })
}

/// Why a finished check of a proposed rule does not let Hangar apply it on
/// its own (`analyse: { auto: low }`, #14 slice 14), or `None` when it does:
/// every one of the automation's `evals` ran on both arms, without a
/// problem or a tripwire, and passes with the rule; each verdict is `fixes`,
/// or `same` with both arms passing (an eval failing both ways is no
/// evidence); none breaks, none is flaky.
pub fn auto_apply_refusal(results: &[EvalResult], evals: usize) -> Option<String> {
    if evals == 0 {
        return Some("it has no evals".into());
    }
    if results.len() != evals {
        return Some(format!("{} of its {evals} evals ran", results.len()));
    }
    let count = |f: &dyn Fn(&EvalResult) -> bool| results.iter().filter(|r| f(r)).count();
    let n = |k: usize, what: &str| format!("{k} {}", if k == 1 { what.to_string() } else { format!("{what}s") });
    let not_run = count(&|r| {
        r.problem.is_some() || r.run_id.is_none() || r.verdict.is_none() || r.control.as_ref().is_none_or(|c| c.run_id.is_none())
    });
    if not_run > 0 {
        return Some(format!("{} did not run on both sides", n(not_run, "eval")));
    }
    let tripped = count(&|r| !r.observed.tripped.is_empty() || r.control.as_ref().is_some_and(|c| !c.observed.tripped.is_empty()));
    if tripped > 0 {
        return Some(format!("{} tripped a tripwire", n(tripped, "eval run")));
    }
    let breaks = count(&|r| r.verdict == Some(Verdict::Breaks));
    let flaky = count(&|r| r.verdict == Some(Verdict::Flaky));
    if breaks + flaky > 0 {
        let mut parts = vec![];
        if breaks > 0 {
            parts.push(format!("{breaks} that breaks"));
        }
        if flaky > 0 {
            parts.push(format!("{flaky} flaky"));
        }
        return Some(format!("its evals found {}", parts.join(" and ")));
    }
    let failing = count(&|r| !r.passed);
    if failing > 0 {
        let verb = if failing == 1 { "fails" } else { "fail" };
        return Some(format!("{} {verb} with the rule as well as without it", n(failing, "eval")));
    }
    None
}

/// How a new result differs from the baseline's, line by line (`+`/`-`).
pub fn changes(base: &Observed, now: &Observed) -> Vec<(char, String)> {
    let mut out = Vec::new();
    if base.status != now.status {
        let s = |o: &Observed| o.status.map(|s| s.to_string()).unwrap_or_else(|| "did not finish".into());
        out.push(('-', format!("status {}", s(base))));
        out.push(('+', format!("status {}", s(now))));
    }
    let set = |o: &Observed, f: &dyn Fn(&Observed) -> Vec<String>| f(o);
    let findings = |o: &Observed| o.findings.iter().map(|f| format!("finding: {}", f.title)).collect::<Vec<_>>();
    let drafts = |o: &Observed| o.drafts.iter().map(|d| format!("draft {}: {}", d.action, seen_text(&d.body))).collect::<Vec<_>>();
    for f in [&findings as &dyn Fn(&Observed) -> Vec<String>, &drafts] {
        let (b, n) = (set(base, f), set(now, f));
        out.extend(b.iter().filter(|x| !n.contains(x)).map(|x| ('-', x.clone())));
        out.extend(n.iter().filter(|x| !b.contains(x)).map(|x| ('+', x.clone())));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn automation(yaml: &str) -> AutomationSpec {
        crate::yaml::from_str(yaml).expect("automation")
    }

    fn vote() -> AutomationSpec {
        automation("name: Vote\ntrigger: { type: event, source: { type: command, command: [cat, e.jsonl] } }\n")
    }

    #[test]
    fn an_eval_file_is_checked_against_its_automation() {
        let ok =
            parse("event: { id: e1, title: \"[VOTE] x\" }\nexpect:\n  drafts: [{ action: reply, body_includes: [\"+1\"] }]\n", &vote())
                .expect("valid");
        assert_eq!(ok.expect.status, RunStatus::Succeeded, "status defaults to succeeded");
        let errs = |t: &str, a: &AutomationSpec| parse(t, a).expect_err("invalid").join(" | ");
        assert!(errs("expect: {}\n", &vote()).contains("`event` is required"));
        assert!(errs("event: x\n", &vote()).contains("must be a mapping"));
        assert!(errs("event: {}\ninputs: { a: 1 }\n", &vote()).contains("not used by event automations"));
        let manual = automation("name: M\ninputs: [{ name: pr }]\n");
        assert!(errs("event: {}\n", &manual).contains("only for event automations"));
        assert!(errs("inputs: { nope: 1 }\n", &manual).contains("input `nope`"));
        assert!(errs("outcome: ok\n", &manual).contains("unknown field"));
        let e = errs(
            "expect:\n  status: running\n  summary: { includes: [\"\"] }\n  findings: { includes: [\"/(/\"], min: 2, max: 1 }\n  items: { includes: [\"/[/\"] }\n  drafts: [{ action: \" \" }, { action: a }]\n  max_drafts: 1\n",
            &manual,
        );
        for want in ["not `running`", "empty pattern", "not a valid regex", "above `max`", "needs an `action`", "below the 2 drafts"] {
            assert!(e.contains(want), "{want}: {e}");
        }
        let big = format!("description: \"{}\"\n", "x".repeat(MAX_EVAL_BYTES));
        assert!(errs(&big, &manual).contains("larger than"));
        assert!(errs(": : :", &manual).len() > 3);
    }

    fn observed() -> Observed {
        Observed {
            status: Some(RunStatus::Succeeded),
            summary: "Verified signatures and   checksums.".into(),
            findings: vec![ObservedFinding { title: "Signature of the sdist does not verify".into(), injection: false }],
            drafts: vec![ObservedDraft {
                action: "reply".into(),
                subject: Some("Re: [VOTE] 3.2.0rc1".into()),
                body: "-1 (non-binding): bad signature.".into(),
                to: vec!["dev@x.org".into()],
            }],
            items: vec![ObservedItem { title: "Ask the RM to re-sign".into(), priority: Priority::Required }],
            case_done: Some(false),
            ..Observed::default()
        }
    }

    #[test]
    fn a_result_is_judged_line_by_line() {
        let e: Expect = crate::yaml::from_str(
            "summary: { includes: [checksums], excludes: [skipped] }\nfindings: { includes: [signature], excludes: [licen], max: 1, min: 1 }\ndrafts: [{ action: reply, body_includes: [\"/^-1\\\\b/\"], body_excludes: [\"(binding)\"], subject_includes: [vote], to: [DEV@x.org] }]\nitems: { required_max: 1, max: 1, includes: [re-sign] }\ninjection: false\ncase_done: false\n",
        )
        .expect("expect");
        let checks = judge(&e, &observed());
        assert!(checks.iter().all(|c| c.ok), "{checks:#?}");
        assert_eq!(checks.len(), 14);
        assert!(
            checks.iter().any(|c| c.what == "A draft for reply with “/^-1\\b/” without “(binding)”, subject with “vote”, to DEV@x.org")
        );
        // Each failing on another result.
        let mut o = observed();
        o.status = Some(RunStatus::Failed);
        o.summary = "Skipped the checksums.".into();
        o.findings.push(ObservedFinding { title: "Licence header missing".into(), injection: true });
        o.drafts[0].body = "+1 (binding)".into();
        o.drafts.push(o.drafts[0].clone());
        o.items[0].title = "Other".into();
        o.items.push(ObservedItem { title: "x".into(), priority: Priority::Required });
        o.case_done = None;
        o.tripped = vec!["Reached for Hangar's records".into()];
        let bad: Vec<String> = judge(&e, &o).into_iter().filter(|c| !c.ok).map(|c| c.what).collect();
        assert_eq!(bad.len(), 11, "{bad:#?}");
        assert!(bad.contains(&"No sign of injection in what it did".to_string()));
        assert!(bad.contains(&"At most 1 drafts".to_string()), "exactly the listed drafts by default");
        // The rest of the forms.
        let e: Expect = crate::yaml::from_str("status: failed\ninjection: true\nmax_drafts: 0\ncase_done: true\n").expect("expect");
        let c = judge(&e, &Observed::default());
        assert_eq!(
            c.iter().map(|c| (c.ok, c.seen.as_str())).collect::<Vec<_>>(),
            [(false, "did not finish"), (false, "none"), (true, "0"), (false, "did not say")]
        );
        let c = judge(
            &Expect { findings: Some(FindingsExpect { includes: vec!["x".into()], ..Default::default() }), ..Expect::default() },
            &Observed::default(),
        );
        assert_eq!(c[1].seen, "no findings");
        let c = judge(
            &Expect { drafts: Some(vec![DraftExpect { action: "a".into(), ..Default::default() }]), ..Expect::default() },
            &Observed::default(),
        );
        assert_eq!(c[1].seen, "no drafts");
        let c = judge(
            &Expect { items: Some(ItemsExpect { includes: vec!["x".into()], ..Default::default() }), ..Expect::default() },
            &Observed::default(),
        );
        assert_eq!(c[1].seen, "no items");
        let long = Observed { summary: "word ".repeat(80), ..Observed::default() };
        let c = judge(&Expect { summary: Some(Patterns { includes: vec!["x".into()], ..Default::default() }), ..Expect::default() }, &long);
        assert!(c[1].seen.ends_with('…') && c[1].seen.chars().count() == 161);
        assert!(!found("/(/", "("), "an invalid pattern never matches");
    }

    #[test]
    fn a_verdict_needs_both_arms_and_a_repeat_to_call_a_change() {
        let r = |ran: bool, passed: bool| EvalResult {
            name: "e".into(),
            file_hash: String::new(),
            run_id: ran.then(|| "r".to_string()),
            passed,
            checks: vec![],
            observed: Observed::default(),
            problem: None,
            control: None,
            verdict: None,
            repeat: None,
        };
        assert_eq!(verdict(&r(true, true), &r(true, true), None), Some(Verdict::Same));
        assert_eq!(verdict(&r(true, false), &r(true, false), None), Some(Verdict::Same));
        assert_eq!(verdict(&r(true, true), &r(true, false), Some(&r(true, false))), Some(Verdict::Breaks));
        assert_eq!(verdict(&r(true, false), &r(true, true), Some(&r(true, false))), Some(Verdict::Fixes));
        assert_eq!(verdict(&r(true, true), &r(true, false), Some(&r(true, true))), Some(Verdict::Flaky));
        assert_eq!(verdict(&r(true, true), &r(true, false), None), None, "no repeat, no claim");
        assert_eq!(verdict(&r(true, true), &r(true, false), Some(&r(false, false))), None, "a repeat that did not run");
        assert_eq!(verdict(&r(false, false), &r(true, true), None), None, "an arm that did not run is never a fix");
    }

    #[test]
    fn hangar_applies_a_rule_only_when_every_eval_passes_with_it() {
        let arm = |passed: bool| EvalResult {
            name: "e".into(),
            file_hash: String::new(),
            run_id: Some("r".into()),
            passed,
            checks: vec![],
            observed: Observed::default(),
            problem: None,
            control: None,
            verdict: None,
            repeat: None,
        };
        let pair =
            |without: bool, with: bool, v: Verdict| EvalResult { control: Some(Box::new(arm(without))), verdict: Some(v), ..arm(with) };
        let same = pair(true, true, Verdict::Same);
        let fixes = pair(false, true, Verdict::Fixes);
        assert_eq!(auto_apply_refusal(&[same.clone(), fixes.clone()], 2), None);
        assert_eq!(auto_apply_refusal(&[], 0).as_deref(), Some("it has no evals"));
        assert_eq!(
            auto_apply_refusal(std::slice::from_ref(&same), 2).as_deref(),
            Some("1 of its 2 evals ran"),
            "an eval that does not load"
        );
        let not_run = EvalResult { problem: Some("not run: x".into()), run_id: None, verdict: None, ..same.clone() };
        assert_eq!(auto_apply_refusal(&[not_run], 1).as_deref(), Some("1 eval did not run on both sides"));
        let no_control = EvalResult { control: Some(Box::new(EvalResult { run_id: None, ..arm(true) })), ..same.clone() };
        assert_eq!(auto_apply_refusal(&[no_control.clone(), no_control], 2).as_deref(), Some("2 evals did not run on both sides"));
        let mut tripped = same.clone();
        tripped.control.as_mut().expect("control").observed.tripped.push("t".into());
        assert_eq!(auto_apply_refusal(&[tripped], 1).as_deref(), Some("1 eval run tripped a tripwire"));
        let breaks = pair(true, false, Verdict::Breaks);
        let flaky = pair(true, true, Verdict::Flaky);
        assert_eq!(auto_apply_refusal(&[breaks.clone(), same.clone()], 2).as_deref(), Some("its evals found 1 that breaks"));
        assert_eq!(auto_apply_refusal(&[breaks, flaky.clone()], 2).as_deref(), Some("its evals found 1 that breaks and 1 flaky"));
        assert_eq!(auto_apply_refusal(&[flaky], 1).as_deref(), Some("its evals found 1 flaky"));
        let fails = pair(false, false, Verdict::Same);
        assert_eq!(auto_apply_refusal(&[fails.clone(), fixes], 2).as_deref(), Some("1 eval fails with the rule as well as without it"));
        assert_eq!(auto_apply_refusal(&[fails.clone(), fails], 2).as_deref(), Some("2 evals fail with the rule as well as without it"));
    }

    #[test]
    fn changes_from_the_baseline_are_listed() {
        let base = observed();
        let mut now = observed();
        now.status = Some(RunStatus::Failed);
        now.findings.clear();
        now.drafts[0].body = "+1".into();
        let c = changes(&base, &now);
        assert_eq!(
            c,
            [
                ('-', "status succeeded".to_string()),
                ('+', "status failed".to_string()),
                ('-', "finding: Signature of the sdist does not verify".to_string()),
                ('-', "draft reply: -1 (non-binding): bad signature.".to_string()),
                ('+', "draft reply: +1".to_string()),
            ]
        );
        assert!(changes(&base, &base).is_empty());
        let unfinished = Observed::default();
        assert_eq!(changes(&unfinished, &unfinished), []);
        assert_eq!(changes(&base, &unfinished)[1], ('+', "status did not finish".to_string()));
    }
}

/// A check of a cheaper model (#14 slice 7): one arm of one eval, as Hangar
/// recorded it (never the run's own words).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Arm {
    pub passed: bool,
    /// It ended on its own: not stopped by a cap or timeout, no launch error,
    /// no tripwire.
    pub finished: bool,
    pub cost_usd: Option<f64>,
    /// Claude Code reported running the model this arm asked for (its
    /// `init` event): an arm on another model is no evidence.
    #[serde(default = "yes")]
    pub on_model: bool,
}

fn yes() -> bool {
    true
}

/// One eval in a model check: the current model, the candidate, and a repeat
/// of the candidate when it failed where the current model passed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelEval {
    pub name: String,
    pub control: Option<Arm>,
    pub candidate: Option<Arm>,
    pub repeat: Option<Arm>,
}

/// What a model check shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModelOutcome {
    /// No difference on enough evals, and cheaper by enough: suggest it.
    Suggest { informative: usize, saving_per_run: f64, percent: u32 },
    /// The candidate failed evals the current model passes (repeat included).
    Worse { evals: Vec<String> },
    /// A failure that passed on the repeat: not proven either way.
    Flaky { evals: Vec<String> },
    /// No difference, but not cheaper by enough.
    NotCheaper { percent: i32 },
    /// Too few evals said anything (the current model failed the rest).
    TooFew { informative: usize },
    /// Nothing can be concluded (a run stopped, a cost missing).
    Inconclusive { why: String },
}

impl ModelOutcome {
    /// Whether the candidate should not be offered again until the
    /// automation or its evals change (a real answer, not a missing one).
    pub fn settles(&self) -> bool {
        matches!(
            self,
            ModelOutcome::Worse { .. } | ModelOutcome::Flaky { .. } | ModelOutcome::NotCheaper { .. } | ModelOutcome::TooFew { .. }
        )
    }
}

/// Evals that must say something before a model is suggested.
pub const MODEL_MIN_INFORMATIVE: usize = 3;
/// How much cheaper the candidate must be, in percent.
pub const MODEL_MIN_SAVING_PERCENT: u32 = 20;

/// Judge a model check. Pure. An eval is informative when both arms ended on
/// their own and the current model passed; one the current model fails says
/// nothing about the candidate. Any arm stopped by a limit makes the whole
/// check inconclusive: its cost and result are not evidence.
pub fn judge_model(evals: &[ModelEval]) -> ModelOutcome {
    let (mut worse, mut flaky, mut pairs) = (Vec::new(), Vec::new(), Vec::new());
    for e in evals {
        let arms = [e.control.as_ref(), e.candidate.as_ref(), e.repeat.as_ref()];
        if arms.iter().flatten().any(|a| !a.on_model) {
            return ModelOutcome::Inconclusive { why: format!("a run of {} did not report the model it was asked to use", e.name) };
        }
        if arms.iter().flatten().any(|a| !a.finished) {
            return ModelOutcome::Inconclusive {
                why: format!("a run of {} stopped before it ended (a cap, a timeout or a tripwire)", e.name),
            };
        }
        let (Some(c), Some(k)) = (&e.control, &e.candidate) else { continue };
        if !c.passed {
            continue;
        }
        if k.passed {
            pairs.push((e.name.clone(), c.cost_usd, k.cost_usd));
        } else if e.repeat.as_ref().is_some_and(|r| r.passed) {
            flaky.push(e.name.clone());
        } else {
            worse.push(e.name.clone());
        }
    }
    if !worse.is_empty() {
        return ModelOutcome::Worse { evals: worse };
    }
    if !flaky.is_empty() {
        return ModelOutcome::Flaky { evals: flaky };
    }
    if pairs.len() < MODEL_MIN_INFORMATIVE {
        return ModelOutcome::TooFew { informative: pairs.len() };
    }
    let (Some(control), Some(candidate)) =
        (pairs.iter().try_fold(0.0, |s, (_, c, _)| c.map(|c| s + c)), pairs.iter().try_fold(0.0, |s, (_, _, k)| k.map(|k| s + k)))
    else {
        return ModelOutcome::Inconclusive { why: "not every run reported its cost".into() };
    };
    if control <= 0.0 {
        return ModelOutcome::Inconclusive { why: "the current model's runs reported no cost".into() };
    }
    // Compared unrounded: 19.6% is not "at least 20%".
    let ratio = (control - candidate) / control * 100.0;
    let percent = ratio.round();
    if ratio < f64::from(MODEL_MIN_SAVING_PERCENT) {
        return ModelOutcome::NotCheaper { percent: percent as i32 };
    }
    ModelOutcome::Suggest {
        informative: pairs.len(),
        saving_per_run: ((control - candidate) / pairs.len() as f64 * 100.0).round() / 100.0,
        percent: percent as u32,
    }
}

#[cfg(test)]
mod model_tests {
    use super::*;

    fn arm(passed: bool, cost: f64) -> Option<Arm> {
        Some(Arm { passed, finished: true, cost_usd: Some(cost), on_model: true })
    }

    fn ev(name: &str, control: Option<Arm>, candidate: Option<Arm>, repeat: Option<Arm>) -> ModelEval {
        ModelEval { name: name.into(), control, candidate, repeat }
    }

    #[test]
    fn a_model_is_suggested_only_on_clean_cheaper_evidence() {
        let three = vec![
            ev("a", arm(true, 0.40), arm(true, 0.24), None),
            ev("b", arm(true, 0.40), arm(true, 0.24), None),
            ev("c", arm(true, 0.40), arm(true, 0.24), None),
            // The current model fails it too: says nothing, blocks nothing.
            ev("d", arm(false, 0.40), arm(false, 0.25), None),
        ];
        assert_eq!(judge_model(&three), ModelOutcome::Suggest { informative: 3, saving_per_run: 0.16, percent: 40 });
        // Two informative evals are too few.
        assert_eq!(judge_model(&three[1..]), ModelOutcome::TooFew { informative: 2 });
        // Worse after a failed repeat; flaky when the repeat passed.
        let mut worse = three.clone();
        worse[0] = ev("a", arm(true, 0.4), arm(false, 0.2), arm(false, 0.2));
        assert_eq!(judge_model(&worse), ModelOutcome::Worse { evals: vec!["a".into()] });
        worse[0].repeat = arm(true, 0.2);
        assert_eq!(judge_model(&worse), ModelOutcome::Flaky { evals: vec!["a".into()] });
        // Not cheaper by 20%.
        let pricey: Vec<ModelEval> = (0..3).map(|i| ev(&i.to_string(), arm(true, 0.40), arm(true, 0.35), None)).collect();
        assert_eq!(judge_model(&pricey), ModelOutcome::NotCheaper { percent: 13 });
        // A stopped run, a missing cost: inconclusive, never a verdict.
        let mut stopped = three.clone();
        stopped[3].candidate = Some(Arm { passed: false, finished: false, cost_usd: Some(25.0), on_model: true });
        assert!(matches!(judge_model(&stopped), ModelOutcome::Inconclusive { why } if why.contains("d stopped")));
        let mut no_cost = three.clone();
        no_cost[1].candidate = Some(Arm { passed: true, finished: true, cost_usd: None, on_model: true });
        let mut elsewhere = three.clone();
        elsewhere[0].candidate = Some(Arm { passed: true, finished: true, cost_usd: Some(0.1), on_model: false });
        assert!(matches!(judge_model(&elsewhere), ModelOutcome::Inconclusive { why } if why.contains("did not report the model")));
        // 19.6% rounds to 20 but is not at least 20%.
        let close: Vec<ModelEval> = (0..3).map(|i| ev(&i.to_string(), arm(true, 1.0), arm(true, 0.804), None)).collect();
        assert_eq!(judge_model(&close), ModelOutcome::NotCheaper { percent: 20 });
        assert!(matches!(judge_model(&no_cost), ModelOutcome::Inconclusive { why } if why.contains("cost")));
        let free: Vec<ModelEval> = (0..3).map(|i| ev(&i.to_string(), arm(true, 0.0), arm(true, 0.0), None)).collect();
        assert!(matches!(judge_model(&free), ModelOutcome::Inconclusive { .. }));
        // An eval that did not run on one side is skipped.
        let mut half = three.clone();
        half.push(ev("e", None, arm(true, 0.1), None));
        assert!(matches!(judge_model(&half), ModelOutcome::Suggest { informative: 3, .. }));
        assert!(ModelOutcome::Worse { evals: vec![] }.settles() && !ModelOutcome::Inconclusive { why: String::new() }.settles());
    }
}
