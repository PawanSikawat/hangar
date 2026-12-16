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
