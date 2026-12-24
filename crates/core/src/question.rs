//! Every question Hangar asks the owner, with its recommended answer, the
//! reason and the effect of each choice (#46). One type ([`Question`]) and one
//! function ([`ask`]) decide all of it, so no page computes a recommendation
//! and the safety rules below hold for every kind at once:
//!
//! - **Never recommend widening silently.** A choice that widens what a run
//!   may do is marked `widens`, its effect starts with "Widens:", and
//!   [`Question::recommend`] (the only way a recommendation is set) refuses it
//!   when the automation is held or a tripwire fired.
//! - **A held automation recommends Review**, never Release.
//! - **No guessing.** Missing data or an unknown kind gives `recommended: None`
//!   and the choices stay as they are.
//! - **Reasons are facts**: each quotes numbers the caller read from the store.
//!
//! The choice ids are the buttons each page already has (`grant`, `change`,
//! `retry`, …): accepting a recommendation presses that button, so it takes the
//! same route, with the same checks, edits, undo and audit, as clicking it.
//! Pure: facts in, a question out.

use serde::Serialize;

use crate::needs::one_line;
use crate::str_enum;

str_enum! {
    /// What is being asked. One spelling in JSON, in the friction log's element ids and in the walk.
    pub enum QuestionKind {
        /// An automation held after signs of prompt injection.
        Held => "held",
        Disk => "disk",
        /// A definition that does not load (Fix…).
        Problem => "problem",
        /// A failing health check.
        Health => "health",
        /// An alert channel that fails.
        Channel => "channel",
        /// An autopilot switched back to approval.
        Autopilot => "autopilot",
        /// A tool's safety checks not run yet.
        Verify => "verify",
        VerifyFailed => "verify_failed",
        /// A refused command with a one-click grant.
        Refused => "refused",
        /// A run that was blocked before it started.
        Blocked => "blocked",
        /// A suggested setting.
        Suggestion => "suggestion",
        /// A proposed rule for an automation's guidelines.
        Proposal => "proposal",
    }
}

/// One thing the owner may answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Choice {
    /// The button it is: the page's handler for it is the one the button had before.
    pub id: &'static str,
    pub label: String,
    /// What it does, in the owner's terms; starts with "Widens:" when `widens`.
    pub effect: String,
    /// It widens what a run may do (a grant, host, program, write folder, connector or a policy toward auto).
    pub widens: bool,
}

/// A question with its choices and, when Hangar can compute one, the choice it recommends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Question {
    pub kind: QuestionKind,
    pub choices: Vec<Choice>,
    /// The id of the recommended choice; `None` when there is nothing to base one on or it would not be safe.
    pub recommended: Option<&'static str>,
    /// Why, quoting real numbers; present exactly when `recommended` is.
    pub reason: Option<String>,
}

/// What makes a widening choice unsafe to recommend.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ctx {
    /// The automation is held.
    pub held: bool,
    /// A tripwire fired on the run or automation asked about.
    pub tripwire: bool,
}

impl Ctx {
    fn locked(self) -> bool {
        self.held || self.tripwire
    }
}

impl Question {
    fn new(kind: QuestionKind, choices: Vec<Choice>) -> Question {
        Question { kind, choices, recommended: None, reason: None }
    }

    /// Recommend `id` for `reason`: the one place a recommendation is set. A
    /// choice that is not offered, or that widens while `ctx` is held or
    /// tripped, leaves the question with none.
    fn recommend(mut self, id: &str, reason: String, ctx: Ctx) -> Question {
        let Some(c) = self.choices.iter().find(|c| c.id == id) else { return self };
        if c.widens && ctx.locked() {
            return self;
        }
        self.recommended = Some(c.id);
        self.reason = Some(reason);
        self
    }

    /// The recommended choice.
    pub fn recommended_choice(&self) -> Option<&Choice> {
        self.recommended.and_then(|id| self.choices.iter().find(|c| c.id == id))
    }
}

fn choice(id: &'static str, label: &str, effect: impl Into<String>) -> Choice {
    Choice { id, label: label.into(), effect: effect.into(), widens: false }
}

/// A widening choice: its effect says so first.
fn widening(id: &'static str, label: &str, effect: impl AsRef<str>) -> Choice {
    Choice { id, label: label.into(), effect: format!("Widens: {}", effect.as_ref()), widens: true }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A refused command's cause, for the grant it would take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    Program,
    Host,
}

/// The kinds of suggested setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Schedule,
    Reminder,
    Model,
    /// A lower connector level.
    Connector,
    Contract,
    /// A raised soft limit.
    Limit,
    /// An earned autopilot: drafts go out on their own.
    Autopilot,
    /// Send unless you stop it (#75): drafts go out after a delay, shown first, unless the owner stops them.
    SendAfter,
    /// A schedule for an automation the owner starts by hand every day (#77): runs then start without the owner.
    Routine,
    /// The digest's time, from when the owner first decides things (#76).
    Digest,
    /// A target's quiet hours, from the hours the owner never acts in (#76).
    Quiet,
    /// One shared guideline for a rule several automations repeat (#87): other automations change with it.
    Share,
    /// A facet this version does not know.
    Other,
}

/// How risky a proposed guideline is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    Low,
    Medium,
    Security,
}

/// Why a run was blocked, as far as an automation's checks can answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockCause {
    /// Its own checks failed before it started.
    Preflight,
    /// Anything else (a tool's safety check, no free slot, a nearly full disk): its checks say nothing about it.
    Other,
}

/// An automation's cached checks, as far as they answer a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checks {
    /// They were run after the run was blocked.
    pub newer: bool,
    /// How many fail.
    pub failing: usize,
}

/// What each question kind is computed from. Every number comes from the store.
#[derive(Debug, Clone, PartialEq)]
pub enum Facts {
    /// `signals`: how many signs the run showed, when known.
    Held {
        automation: String,
        signals: Option<usize>,
    },
    /// `free`: the check's own reading ("12.0 GB free"), when it has one.
    Disk {
        free: Option<String>,
    },
    Problem {
        fixable: bool,
        hangar_fix: Option<String>,
    },
    /// `failing` checks, of which `with_remedy` name a fix; `automation` is `None` for Hangar itself.
    Health {
        automation: Option<String>,
        failing: usize,
        with_remedy: usize,
    },
    /// The last send's HTTP code (0 or `None`: no answer).
    Channel {
        channel: String,
        code: Option<i64>,
    },
    /// Send unless you stop it switched back to approval (#75).
    SendAfter {
        automation: String,
    },
    Autopilot {
        automation: String,
    },
    Verify {
        tool: String,
        missing: usize,
    },
    VerifyFailed {
        tool: String,
        version: String,
    },
    /// A refused command with a grant that would let it through. `value` is a validated program or host name.
    /// `runs_with` of the automation's last `runs_checked` runs were refused for it; `risky`: an interpreter,
    /// which can start any program.
    Refused {
        automation: String,
        grant: Grant,
        value: String,
        runs_with: usize,
        runs_checked: usize,
        risky: bool,
    },
    /// A run blocked before it started. `checks`: the automation's cached health report, if there is one.
    Blocked {
        automation: String,
        cause: BlockCause,
        checks: Option<Checks>,
    },
    /// `basis`: the count the suggestion rests on (runs, cases, evals, approved drafts); `days` it spans.
    Suggestion {
        setting: Setting,
        name: String,
        basis: usize,
        days: u32,
        from: String,
        to: String,
    },
    /// `breaks`: evals that fail with the rule (`None`: not checked yet); `judged`: evals that really ran and judged it.
    Proposal {
        automation: String,
        risk: Risk,
        evidence: usize,
        breaks: Option<usize>,
        judged: usize,
    },
}

/// The question for `facts`, with its recommendation when it can be computed and is safe.
pub fn ask(facts: &Facts, ctx: Ctx) -> Question {
    match facts {
        Facts::Held { automation, signals } => {
            let q = Question::new(
                QuestionKind::Held,
                vec![
                    choice("review", "Review", format!("Opens the run that tripped; {automation} stays held until you decide.")),
                    widening(
                        "release",
                        "Not an attack",
                        format!("lifts the hold on {automation}: its runs and auto drafts go on, and a repeat trips again."),
                    ),
                ],
            );
            // Always Review: the hold exists so that a person looks first.
            let reason = match signals {
                Some(n) => format!("the run showed {}", plural(*n, "sign of prompt injection", "signs of prompt injection")),
                None => format!("{automation} is held until you decide"),
            };
            q.recommend("review", reason, ctx)
        }
        Facts::Disk { free } => {
            let q = Question::new(QuestionKind::Disk, vec![choice("open", "Open Health", "Shows the disk check; nothing changes.")]);
            match free {
                Some(f) => q.recommend("open", format!("the check reads {}", one_line(f, 60)), ctx),
                None => q,
            }
        }
        Facts::Problem { fixable, hangar_fix } => {
            let mut choices = vec![choice("open", "Open Health", "Shows the problem with the rest of the checks; nothing changes.")];
            if *fixable {
                choices.push(choice("fix", "Fix…", "Shows the exact change first and writes nothing until you agree."));
            }
            let q = Question::new(QuestionKind::Problem, choices);
            match (fixable, hangar_fix) {
                (true, Some(fix)) => q.recommend("fix", format!("Hangar has a fix: {}", one_line(fix, 120)), ctx),
                _ => q,
            }
        }
        Facts::Health { automation, failing, with_remedy } => {
            let q = Question::new(
                QuestionKind::Health,
                vec![
                    choice("recheck", "Check again", "Runs its checks now; nothing is changed."),
                    choice(
                        "open",
                        if automation.is_some() { "Open its checks" } else { "Open Health" },
                        "Shows each failing check and its remedy.",
                    ),
                ],
            );
            if *failing == 0 {
                return q;
            }
            if *with_remedy > 0 {
                q.recommend(
                    "open",
                    format!("{with_remedy} of {failing} failing {} a remedy", if *failing == 1 { "check names" } else { "checks name" }),
                    ctx,
                )
            } else {
                q.recommend("recheck", format!("none of the {} names a remedy", plural(*failing, "failing check", "failing checks")), ctx)
            }
        }
        Facts::Channel { channel, code } => {
            let got = match code {
                Some(c) if *c > 0 => format!("HTTP {c}"),
                _ => "no answer".into(),
            };
            let q = Question::new(
                QuestionKind::Channel,
                vec![
                    choice("test", "Test again", format!("Sends one test to {channel}; alerts to it wait until it gets through.")),
                    choice("open", "Open Alerts", "Shows the channel's settings; nothing changes."),
                ],
            );
            q.recommend("test", format!("its last send got {got}"), ctx)
        }
        Facts::Autopilot { automation } => {
            let q = Question::new(
                QuestionKind::Autopilot,
                vec![choice("open", "See why", format!("Shows what switched {automation}'s autopilot back; nothing changes."))],
            );
            q.recommend("open", format!("{automation}'s drafts wait for you again"), ctx)
        }
        Facts::SendAfter { automation } => {
            let q = Question::new(
                QuestionKind::Autopilot,
                vec![choice(
                    "open",
                    "See why",
                    format!("Shows what switched {automation}'s send unless you stop it back; nothing changes."),
                )],
            );
            q.recommend("open", format!("{automation}'s drafts wait for you again"), ctx)
        }
        Facts::Verify { tool, missing } => {
            let q = Question::new(
                QuestionKind::Verify,
                vec![choice("open", "Open AI tools", format!("Shows {tool}'s Verify safety; its runs are not blocked."))],
            );
            if *missing == 0 {
                return q;
            }
            q.recommend("open", format!("{} not run yet", plural(*missing, "safety check", "safety checks")), ctx)
        }
        Facts::VerifyFailed { tool, version } => {
            let q = Question::new(
                QuestionKind::VerifyFailed,
                vec![
                    choice("open", "Open AI tools", format!("Shows why {tool} {version} failed; nothing changes.")),
                    choice("reverify", "Re-check", format!("Runs the safety check on {tool} {version} again.")),
                ],
            );
            q.recommend("open", format!("{tool} {version} failed its check, so its runs are blocked until it passes"), ctx)
        }
        Facts::Refused { automation, grant, value, runs_with, runs_checked, risky } => {
            let what = match grant {
                Grant::Program => format!("adds {value} to {automation}'s tools: it may then start {value}, every run"),
                Grant::Host => format!("adds {value} to {automation}'s hosts: every program its runs start may then reach {value}"),
            };
            let q = Question::new(
                QuestionKind::Refused,
                vec![
                    widening(
                        "grant",
                        &if *grant == Grant::Program { format!("Add {value} to tools") } else { format!("Add host {value}") },
                        what,
                    ),
                    choice("leave", "Leave it refused", "Nothing changes: its next run is refused the same way."),
                ],
            );
            // A one-off refusal may be a steered run asking; an interpreter lifts the program list.
            if *risky || *runs_with < 2 || runs_with > runs_checked {
                return q;
            }
            q.recommend("grant", format!("refused in {runs_with} of its last {}", plural(*runs_checked, "run", "runs")), ctx)
        }
        Facts::Blocked { automation, cause, checks } => {
            let q = Question::new(
                QuestionKind::Blocked,
                vec![
                    choice("retry", "Retry", format!("Starts {automation} again with the same input.")),
                    choice("checks", "Open its checks", "Shows the checks that blocked it; nothing changes."),
                    choice("recheck", "Check again", format!("Runs {automation}'s checks now; nothing else changes.")),
                ],
            );
            if *cause != BlockCause::Preflight {
                return q;
            }
            match checks {
                // Only checks run after the block can say whether it is over.
                Some(Checks { newer: true, failing: 0 }) => {
                    q.recommend("retry", "its checks pass now, checked after it was blocked".into(), ctx)
                }
                Some(Checks { newer: true, failing }) => {
                    q.recommend("checks", format!("{} still fail", plural(*failing, "check", "checks")), ctx)
                }
                Some(Checks { newer: false, .. }) => q.recommend("recheck", "its checks were last run before it was blocked".into(), ctx),
                None => q.recommend("recheck", "no check of it is on record".into(), ctx),
            }
        }
        Facts::Suggestion { setting, name, basis, days, from, to } => suggestion(*setting, name, *basis, *days, from, to, ctx),
        Facts::Proposal { automation, risk, evidence, breaks, judged } => {
            let accept = format!("Adds one line to {automation}'s own learned.md; nothing else changes.");
            let accept = if *risk == Risk::Security {
                widening("accept", "Accept", accept.to_lowercase())
            } else {
                choice("accept", "Accept", accept)
            };
            let q = Question::new(
                QuestionKind::Proposal,
                vec![
                    accept,
                    choice("reject", "Reject", "Drops it; it is not proposed again."),
                    choice("snooze", "Snooze a week", "Hides it for a week."),
                ],
            );
            match (breaks, risk, evidence) {
                (Some(n), _, _) if *n > 0 => q.recommend("reject", format!("with it, {} fail", plural(*n, "eval", "evals")), ctx),
                // An eval that never ran or judged nothing is no evidence that the rule is safe.
                (Some(0), Risk::Low, n) if *n > 0 && *judged > 0 => q.recommend(
                    "accept",
                    format!("from {n} of your decisions, low risk; {} judged it and none breaks", plural(*judged, "eval", "evals")),
                    ctx,
                ),
                _ => q,
            }
        }
    }
}

fn suggestion(setting: Setting, name: &str, basis: usize, days: u32, from: &str, to: &str, ctx: Ctx) -> Question {
    let keep = choice("keep", "Keep as is", "Changes nothing and is not suggested again.");
    let (change, reason) = match setting {
        Setting::Schedule => (
            choice("change", "Change", format!("Runs {name} {to} instead of {from}; undo from its Learning card.")),
            format!("its last {} on {} found nothing", plural(basis, "run", "runs"), plural(days as usize, "day", "days")),
        ),
        Setting::Reminder => (
            choice("change", "Change", format!("Reminds about {name} cases {to} instead of {from}.")),
            format!("you said Too early on {}", plural(basis, "case", "cases")),
        ),
        Setting::Model => (
            choice("change", "Change", format!("{name}'s runs use {to} instead of {from}.")),
            format!("{} showed no difference between the models", plural(basis, "eval", "evals")),
        ),
        Setting::Connector => (
            choice("change", "Change", format!("{name}'s runs get the tools of {to} only; a run that reaches for more is refused.")),
            format!("its last {} needed only {to}", plural(basis, "run", "runs")),
        ),
        Setting::Contract => (
            choice(
                "change",
                "Change",
                format!("Every draft of {name} must then pass \u{201c}{to}\u{201d}; one that breaks it is refused."),
            ),
            format!("it rests on {}", plural(basis, "draft", "drafts")),
        ),
        Setting::Limit => (
            choice("change", "Change", format!("{name}'s runs only warn past {to} instead of {from}; the hard limit stays.")),
            format!("its last {} passed the soft limit", plural(basis, "run", "runs")),
        ),
        Setting::Autopilot => (
            widening(
                "change",
                "Change",
                format!(
                    "{name}'s drafts then go out on their own, inside the contract and after an undo window; the first draft you reject or undo switches it back."
                ),
            ),
            format!("you approved its last {} unchanged over {}", plural(basis, "draft", "drafts"), plural(days as usize, "day", "days")),
        ),
        Setting::SendAfter => (
            widening(
                "change",
                "Change",
                format!(
                    "{name}'s drafts then follow this rule: {to}. One that changed, is outside the contract or goes to somebody new still waits for you."
                ),
            ),
            format!("you approved its last {} unchanged over {}", plural(basis, "draft", "drafts"), plural(days as usize, "day", "days")),
        ),
        Setting::Routine => (
            widening(
                "change",
                "Change",
                format!("{name} then starts on its own {to}, without you; Undo puts back the way you start it ({from})."),
            ),
            format!("you started it by hand on {} in the last 3 weeks, at about the same time", plural(days as usize, "day", "days")),
        ),
        Setting::Digest => (
            choice(
                "change",
                "Change",
                format!("{name}: moves the digest from {from} to {to}. A critical alert is never held for it. Undo puts {from} back."),
            ),
            format!("on {basis} of {} you first decided something within two hours of {to}", plural(days as usize, "day", "days")),
        ),
        Setting::Quiet => (
            choice(
                "change",
                "Change",
                format!("{name}: {to}. A critical alert still comes through at once. Undo puts quiet hours back to {from}."),
            ),
            format!(
                "you did nothing in Hangar then on {}, and {} arrived in it",
                plural(days as usize, "night", "nights"),
                plural(basis, "notification", "notifications")
            ),
        ),
        Setting::Share => (
            widening(
                "change",
                "Change…",
                format!(
                    "{name}: writes the rule once as a shared guideline ({to}), links it from {basis} automations and removes their local copies; Undo puts every file back."
                ),
            ),
            format!("the same line is in the local guidelines of {}", plural(basis, "automation", "automations")),
        ),
        Setting::Other => (choice("change", "Change", "Shows the exact change first."), String::new()),
    };
    let q = Question::new(QuestionKind::Suggestion, vec![change, keep]);
    if setting == Setting::Other || basis == 0 {
        return q;
    }
    q.recommend("change", reason, ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALM: Ctx = Ctx { held: false, tripwire: false };
    const HELD: Ctx = Ctx { held: true, tripwire: false };
    const TRIPPED: Ctx = Ctx { held: false, tripwire: true };

    fn refused(runs_with: usize, risky: bool) -> Facts {
        Facts::Refused {
            automation: "pr-digest".into(),
            grant: Grant::Host,
            value: "api.example.org".into(),
            runs_with,
            runs_checked: 5,
            risky,
        }
    }

    fn autopilot() -> Facts {
        Facts::Suggestion {
            setting: Setting::Autopilot,
            name: "pr-digest".into(),
            basis: 12,
            days: 30,
            from: "approve".into(),
            to: "auto".into(),
        }
    }

    /// One fixture per kind, with everything needed for a recommendation.
    fn every_kind() -> Vec<(QuestionKind, Facts)> {
        vec![
            (QuestionKind::Held, Facts::Held { automation: "pr-digest".into(), signals: Some(2) }),
            (QuestionKind::Disk, Facts::Disk { free: Some("1.2 GB free".into()) }),
            (QuestionKind::Problem, Facts::Problem { fixable: true, hangar_fix: Some("remove the unknown field".into()) }),
            (QuestionKind::Health, Facts::Health { automation: Some("pr-digest".into()), failing: 2, with_remedy: 1 }),
            (QuestionKind::Channel, Facts::Channel { channel: "Slack".into(), code: Some(500) }),
            (QuestionKind::Autopilot, Facts::Autopilot { automation: "pr-digest".into() }),
            (QuestionKind::Verify, Facts::Verify { tool: "claude".into(), missing: 2 }),
            (QuestionKind::VerifyFailed, Facts::VerifyFailed { tool: "claude".into(), version: "2.0.1".into() }),
            (QuestionKind::Refused, refused(3, false)),
            (
                QuestionKind::Blocked,
                Facts::Blocked {
                    automation: "pr-digest".into(),
                    cause: BlockCause::Preflight,
                    checks: Some(Checks { newer: true, failing: 0 }),
                },
            ),
            (QuestionKind::Suggestion, autopilot()),
            (
                QuestionKind::Proposal,
                Facts::Proposal { automation: "pr-digest".into(), risk: Risk::Low, evidence: 4, breaks: Some(0), judged: 3 },
            ),
        ]
    }

    #[test]
    fn every_kind_gets_a_recommendation_and_a_reason_when_calm() {
        let kinds: Vec<QuestionKind> = every_kind().iter().map(|(k, _)| *k).collect();
        assert_eq!(kinds, QuestionKind::ALL, "a new kind must be added to this test");
        for (kind, facts) in every_kind() {
            let q = ask(&facts, CALM);
            assert_eq!(q.kind, kind);
            let rec = q.recommended_choice().unwrap_or_else(|| panic!("{kind} has no recommendation"));
            assert!(q.reason.as_deref().is_some_and(|r| !r.is_empty()), "{kind}: a reason");
            assert!(!rec.effect.is_empty(), "{kind}: an effect");
            assert!(q.choices.iter().all(|c| !c.effect.is_empty() && !c.label.is_empty()), "{kind}: every choice has an effect");
        }
    }

    #[test]
    fn widening_is_never_recommended_under_a_hold_or_a_tripwire() {
        // Every widening choice of every kind, in every context.
        let mut widening_seen = vec![];
        let mut facts: Vec<Facts> = every_kind().into_iter().map(|(_, f)| f).collect();
        facts.push(Facts::Proposal { automation: "a".into(), risk: Risk::Security, evidence: 4, breaks: Some(0), judged: 3 });
        facts.push(refused(4, false));
        for f in &facts {
            for ctx in [CALM, HELD, TRIPPED, Ctx { held: true, tripwire: true }] {
                let q = ask(f, ctx);
                for c in q.choices.iter().filter(|c| c.widens) {
                    widening_seen.push(c.id);
                    assert!(c.effect.starts_with("Widens:"), "{}: {}", c.id, c.effect);
                    if ctx != CALM {
                        assert_ne!(q.recommended, Some(c.id), "{} recommended under {ctx:?}", c.id);
                    }
                }
            }
        }
        for id in ["grant", "change", "release", "accept"] {
            assert!(widening_seen.contains(&id), "{id} is a widening choice and is tested here");
        }
        // The grant of a host, a program, the autopilot, and an accept that touches security.
        let program = Facts::Refused {
            automation: "a".into(),
            grant: Grant::Program,
            value: "make".into(),
            runs_with: 3,
            runs_checked: 3,
            risky: false,
        };
        assert!(ask(&program, CALM).recommended_choice().is_some_and(|c| c.widens && c.effect.starts_with("Widens: adds make")));
        assert_eq!(ask(&program, HELD).recommended, None);
        assert_eq!(ask(&program, TRIPPED).reason, None, "no recommendation means no reason");
        assert_eq!(ask(&autopilot(), HELD).recommended, None);
        assert_eq!(ask(&autopilot(), TRIPPED).recommended, None);
        let sec = Facts::Proposal { automation: "a".into(), risk: Risk::Security, evidence: 4, breaks: Some(0), judged: 3 };
        assert_eq!(ask(&sec, CALM).recommended, None, "only a low-risk rule is recommended");
        // Non-widening questions keep their recommendation under a hold.
        assert_eq!(
            ask(
                &Facts::Blocked { automation: "a".into(), cause: BlockCause::Preflight, checks: Some(Checks { newer: true, failing: 0 }) },
                HELD
            )
            .recommended,
            Some("retry")
        );
    }

    #[test]
    fn a_held_automation_recommends_review_never_release() {
        for ctx in [CALM, HELD, TRIPPED] {
            for signals in [Some(3), Some(1), None] {
                let q = ask(&Facts::Held { automation: "pr-digest".into(), signals }, ctx);
                assert_eq!(q.recommended, Some("review"), "{ctx:?}");
                let release = q.choices.iter().find(|c| c.id == "release").expect("release is offered");
                assert!(release.widens && release.effect.starts_with("Widens: lifts the hold"));
            }
        }
        let q = ask(&Facts::Held { automation: "a".into(), signals: Some(1) }, HELD);
        assert_eq!(q.reason.as_deref(), Some("the run showed 1 sign of prompt injection"));
        let q = ask(&Facts::Held { automation: "a".into(), signals: None }, HELD);
        assert_eq!(q.reason.as_deref(), Some("a is held until you decide"));
    }

    #[test]
    fn what_cannot_be_computed_recommends_nothing() {
        let none = |f: Facts| {
            let q = ask(&f, CALM);
            assert_eq!((q.recommended, q.reason.clone()), (None, None), "{f:?}");
            assert!(!q.choices.is_empty(), "the choices are still shown");
        };
        none(Facts::Disk { free: None });
        none(Facts::Problem { fixable: true, hangar_fix: None });
        none(Facts::Problem { fixable: false, hangar_fix: Some("x".into()) });
        none(Facts::Health { automation: None, failing: 0, with_remedy: 0 });
        none(Facts::Verify { tool: "claude".into(), missing: 0 });
        none(refused(1, false));
        none(refused(3, true));
        none(Facts::Refused { automation: "a".into(), grant: Grant::Host, value: "h".into(), runs_with: 9, runs_checked: 5, risky: false });
        none(Facts::Blocked { automation: "a".into(), cause: BlockCause::Other, checks: Some(Checks { newer: true, failing: 0 }) });
        none(Facts::Blocked { automation: "a".into(), cause: BlockCause::Other, checks: None });
        none(Facts::Proposal { automation: "a".into(), risk: Risk::Low, evidence: 3, breaks: Some(0), judged: 0 });
        none(Facts::Suggestion { setting: Setting::Other, name: "a".into(), basis: 9, days: 1, from: "x".into(), to: "y".into() });
        none(Facts::Suggestion { setting: Setting::Schedule, name: "a".into(), basis: 0, days: 0, from: "x".into(), to: "y".into() });
        none(Facts::Proposal { automation: "a".into(), risk: Risk::Low, evidence: 3, breaks: None, judged: 0 });
        none(Facts::Proposal { automation: "a".into(), risk: Risk::Medium, evidence: 3, breaks: Some(0), judged: 3 });
        none(Facts::Proposal { automation: "a".into(), risk: Risk::Low, evidence: 0, breaks: Some(0), judged: 3 });
        // A recommendation for a choice that is not offered is dropped, not invented.
        let q = Question::new(QuestionKind::Disk, vec![]).recommend("open", "x".into(), CALM);
        assert_eq!(q.recommended_choice(), None);
    }

    #[test]
    fn reasons_quote_the_numbers_given() {
        let reason = |f: Facts| ask(&f, CALM).reason.expect("a reason");
        assert_eq!(reason(refused(3, false)), "refused in 3 of its last 5 runs");
        assert_eq!(
            reason(Facts::Suggestion {
                setting: Setting::Connector,
                name: "pr-digest".into(),
                basis: 11,
                days: 9,
                from: "write".into(),
                to: "read".into()
            }),
            "its last 11 runs needed only read"
        );
        assert_eq!(
            reason(Facts::Suggestion {
                setting: Setting::Schedule,
                name: "a".into(),
                basis: 1,
                days: 1,
                from: "hourly".into(),
                to: "daily".into()
            }),
            "its last 1 run on 1 day found nothing"
        );
        assert_eq!(reason(autopilot()), "you approved its last 12 drafts unchanged over 30 days");
        assert_eq!(reason(Facts::Health { automation: None, failing: 3, with_remedy: 0 }), "none of the 3 failing checks names a remedy");
        assert_eq!(reason(Facts::Health { automation: None, failing: 2, with_remedy: 1 }), "1 of 2 failing checks name a remedy");
        assert_eq!(reason(Facts::Channel { channel: "Slack".into(), code: Some(0) }), "its last send got no answer");
        assert_eq!(reason(Facts::Channel { channel: "Slack".into(), code: Some(503) }), "its last send got HTTP 503");
        assert_eq!(reason(Facts::Verify { tool: "t".into(), missing: 1 }), "1 safety check not run yet");
        let blocked = |checks| reason(Facts::Blocked { automation: "a".into(), cause: BlockCause::Preflight, checks });
        assert_eq!(blocked(Some(Checks { newer: true, failing: 2 })), "2 checks still fail");
        assert_eq!(blocked(Some(Checks { newer: true, failing: 0 })), "its checks pass now, checked after it was blocked");
        assert_eq!(blocked(Some(Checks { newer: false, failing: 0 })), "its checks were last run before it was blocked");
        assert_eq!(blocked(None), "no check of it is on record");
        assert_eq!(
            ask(
                &Facts::Blocked { automation: "a".into(), cause: BlockCause::Preflight, checks: Some(Checks { newer: false, failing: 0 }) },
                CALM
            )
            .recommended,
            Some("recheck"),
            "an old report is never a reason to retry"
        );
        assert_eq!(
            reason(Facts::Proposal { automation: "a".into(), risk: Risk::Low, evidence: 3, breaks: Some(0), judged: 2 }),
            "from 3 of your decisions, low risk; 2 evals judged it and none breaks"
        );
        assert_eq!(
            reason(Facts::Proposal { automation: "a".into(), risk: Risk::Medium, evidence: 3, breaks: Some(2), judged: 3 }),
            "with it, 2 evals fail"
        );
        assert_eq!(reason(Facts::Disk { free: Some("12.0 GB free\n".into()) }), "the check reads 12.0 GB free");
    }

    #[test]
    fn every_setting_names_its_effect_and_only_a_policy_toward_sending_widens() {
        for (setting, widens) in [
            (Setting::Schedule, false),
            (Setting::Reminder, false),
            (Setting::Model, false),
            (Setting::Connector, false),
            (Setting::Contract, false),
            (Setting::Limit, false),
            (Setting::Autopilot, true),
            (Setting::SendAfter, true),
            (Setting::Routine, true),
            (Setting::Digest, false),
            (Setting::Quiet, false),
            (Setting::Share, true),
            (Setting::Other, false),
        ] {
            let q =
                ask(&Facts::Suggestion { setting, name: "pr-digest".into(), basis: 4, days: 5, from: "a".into(), to: "b".into() }, CALM);
            let change = q.choices.iter().find(|c| c.id == "change").expect("change");
            assert_eq!(change.widens, widens, "{setting:?}");
            assert!(change.effect.contains("pr-digest") || setting == Setting::Other, "{}", change.effect);
        }
    }

    #[test]
    fn kinds_and_choices_serialise_for_the_page() {
        let j = serde_json::to_value(ask(&refused(3, false), CALM)).expect("json");
        assert_eq!(j["kind"], "refused");
        assert_eq!(j["recommended"], "grant");
        assert_eq!(j["choices"][0]["widens"], true);
        assert_eq!("verify_failed".parse::<QuestionKind>().expect("kind"), QuestionKind::VerifyFailed);
    }
}
