//! What waits on the owner besides drafts and suggestions (#28), built from
//! what Hangar already records, cheaply enough to count on every event: the
//! registry's problems, the cached health reports, two store queries. No
//! check is run and no file is read here. A row's text is Hangar's own words;
//! a problem's message and check labels are kept to one plain line, and a
//! check's detail (which can be a program's output) is never shown.

use hangar_core::enums::{Agent, CheckStatus};
use hangar_core::model::CheckResult;
use hangar_core::needs::{self as core, Need, NeedKind};
use hangar_core::question::{Ctx, Facts, ask};

use crate::Engine;

/// A channel as the page names it.
fn channel_name(c: &str) -> &str {
    match c {
        "slack" => "Slack",
        "teams" => "Microsoft Teams",
        "telegram" => "Telegram",
        "webhook" => "the webhook",
        other => other,
    }
}

fn labels(checks: &[&CheckResult]) -> String {
    core::one_line(&checks.iter().map(|c| c.label.as_str()).collect::<Vec<_>>().join("; "), 200)
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl<S: crate::Scope> Engine<S> {
    /// Everything besides drafts and suggestions that waits on the owner and is not snoozed (#50),
    /// critical first: the Inbox's list, and everything built on it (the Overview's Today). A snooze
    /// leaves a row out only while it runs; the cause is untouched, so a held automation stays blocked.
    pub async fn needs(&self) -> Vec<Need> {
        let mut all = self.needs_all().await;
        let keys: std::collections::HashSet<String> = self.snoozed_with(Some(&all)).await.into_iter().map(|s| s.key).collect();
        all.retain(|n| !keys.contains(&crate::snooze::key("need", &n.key)));
        all
    }

    /// Every need, snoozed or not. A source that cannot be read is a row that says so.
    pub async fn needs_all(&self) -> Vec<Need> {
        let reg = self.registry();
        let mut out = Vec::new();
        let row =
            |kind,
             key: String,
             critical,
             automation: Option<String>,
             subject: Option<String>,
             title: String,
             detail: String,
             href: String| Need { kind, key, critical, automation, subject, title, detail, href, since: None, question: None };

        let held_read = self.store().held_automations().await;
        // A source read that works is the authority that it is readable: its "could not read" episode is over.
        if let Ok(held) = &held_read {
            let _ = self.store().end_episode("health:unreadable-holds").await;
            // The holds read cleanly: a snooze of a hold that is no longer one is over (a new hold is a new cause).
            let _ = self.store().end_snoozes_outside("need:held:", &|k| held.iter().any(|(id, _)| k == format!("need:held:{id}")));
        }
        let held = or_unreadable(&mut out, "holds", held_read);
        for (id, run) in held.into_iter().filter(|(id, _)| reg.automations.contains_key(id)) {
            let signals = match self.store().get_run(&run).await {
                Ok(r) => self.run_trip(&r).await.ok().flatten().map(|t| t.signals.len()),
                Err(_) => None,
            };
            let mut n = row(
                NeedKind::Held,
                format!("held:{id}"),
                true,
                Some(id.clone()),
                Some(run.clone()),
                format!("{id} is held: a run showed signs of prompt injection"),
                "Nothing it triggers runs, and its auto drafts wait for you. Review the run; if it was not an attack, say so there.".into(),
                format!("#/runs/{run}"),
            );
            n.question = Some(ask(&Facts::Held { automation: id.clone(), signals }, Ctx { held: true, tripwire: true }));
            out.push(n);
        }

        let fix_keys: Vec<String> = reg.problems.iter().map(hangar_core::deffix::problem_key).collect();
        // Built from the one snapshot above and looked up by the problem's key, never by position.
        let views: std::collections::HashMap<String, crate::fix::ProblemView> =
            self.problem_views_in(&reg, None).into_iter().map(|v| (v.key.clone(), v)).collect();
        for ((p, key), url_key) in reg.problems.iter().zip(fix_keys.iter().cloned()).zip(core::problem_keys(&fix_keys)) {
            let automation = (p.kind == Some("automation")).then(|| p.id.clone()).flatten();
            let mut n = row(
                NeedKind::Problem,
                url_key,
                false,
                automation,
                Some(key.clone()),
                format!("{} does not load", core::one_line(&p.file, 120)),
                core::one_line(&p.message, 160),
                "#/health".into(),
            );
            let facts = match views.get(&key) {
                Some(view) => Facts::Problem { fixable: view.fixable, hangar_fix: view.fix.clone() },
                // A problem the snapshot does not know: nothing to base a recommendation on.
                None => Facts::Problem { fixable: false, hangar_fix: None },
            };
            n.question = Some(ask(&facts, Ctx::default()));
            out.push(n);
        }

        for id in reg.automations.keys() {
            let Some(report) = self.cached_health(&format!("automation:{id}")) else { continue };
            // A definition problem has its own row.
            let fails: Vec<&CheckResult> =
                report.checks.iter().filter(|c| c.status == CheckStatus::Fail && c.category != "definition").collect();
            if fails.is_empty() {
                continue;
            }
            let with_remedy = fails.iter().filter(|c| c.remedy.is_some()).count();
            let ctx = self.question_ctx(Some(id), None).await;
            let mut n = row(
                NeedKind::Health,
                format!("health:{id}"),
                false,
                Some(id.clone()),
                Some(id.clone()),
                format!(
                    "{id}: {} {}",
                    plural(fails.len(), "health check", "health checks"),
                    if fails.len() == 1 { "fails" } else { "fail" }
                ),
                labels(&fails),
                format!("#/automations/{id}"),
            );
            n.question = Some(ask(&Facts::Health { automation: Some(id.clone()), failing: fails.len(), with_remedy }, ctx));
            out.push(n);
        }

        out.extend(self.autopilot_notes().await);
        out.extend(self.send_after_notes().await);

        if let Some(app) = self.cached_health("app") {
            out.extend(app_needs(&app));
        }

        let channels_read = self.store().failing_channels().await;
        if let Ok(failing) = &channels_read {
            let _ = self.store().end_episode("health:unreadable-alert-channels").await;
            // Read cleanly: a channel that is not failing works, so the need (and its snooze) is over.
            let alive = |k: &str| failing.iter().any(|(c, _)| k.ends_with(&format!("channel:{c}")));
            let _ = self.store().end_snoozes_outside("need:channel:", &alive);
            let _ = self.store().end_episodes_outside("channel:", &|k| failing.iter().any(|(c, _)| k == format!("channel:{c}")), "");
        }
        for (channel, st) in or_unreadable(&mut out, "alert channels", channels_read) {
            let got = match st.last_code {
                Some(code) if code > 0 => format!("HTTP {code}"),
                _ => "no answer".into(),
            };
            let mut n = row(
                NeedKind::Channel,
                format!("channel:{channel}"),
                false,
                None,
                Some(channel.clone()),
                format!("Alerts to {} are failing", channel_name(&channel)),
                format!("The last send got {got}. Alerts to it wait; test it again once it is fixed."),
                "#/alerts".into(),
            );
            n.since = st.failing_since;
            n.question =
                Some(ask(&Facts::Channel { channel: channel_name(&channel).into(), code: st.last_code.map(i64::from) }, Ctx::default()));
            out.push(n);
        }

        // A tool in use whose passed check for this version predates newer
        // checks (#39). From the stored check and the cached detection only:
        // `needs` never starts a tool.
        for agent in Agent::ALL.iter().copied() {
            let used = reg.settings.default_agent == agent
                || reg.automations.values().any(|a| a.spec.enabled && reg.executor_of(&a.spec).agent() == Some(agent));
            let Some(info) = self.cached_detection(agent) else { continue };
            if !used || info.path.is_none() || info.signed_in == Some(false) || info.user_settings_problem.is_some() {
                continue;
            }
            let Some(v) = self.agent_verification(agent).await else { continue };
            if Some(&v.version) != info.version.as_ref() || !v.trusted() {
                continue;
            }
            let missing = crate::agents::unchecked_by(agent, &v);
            if missing.is_empty() {
                continue;
            }
            let mut n = row(
                NeedKind::Verify,
                format!("verify:{agent}"),
                false,
                None,
                Some(agent.to_string()),
                format!("{}: {} not run yet", agent.name(), plural(missing.len(), "safety check", "safety checks")),
                format!(
                    "Verify safety has gained {} since {} {} was verified: {}. Its runs are not blocked; verify it again to run them.",
                    plural(missing.len(), "check", "checks"),
                    agent.name(),
                    v.version,
                    missing.join("; ")
                ),
                "#/agents".into(),
            );
            n.since = Some(v.at);
            n.question = Some(ask(&Facts::Verify { tool: agent.name().to_string(), missing: missing.len() }, Ctx::default()));
            out.push(n);
        }

        // A safety check that failed or could not run for the installed version (#42): one row
        // per tool, whoever started the check, never one per blocked run.
        for agent in Agent::ALL.iter().copied() {
            if !self.agent_in_use(agent) {
                continue;
            }
            let binary = reg.settings.binary(agent);
            let Some(path) = hangar_confine::process::locate(&hangar_confine::process::resolve_program(&binary, std::path::Path::new("/")))
            else {
                continue;
            };
            let Some(current) = crate::agents::cached_version(&path) else { continue };
            let stored = self.agent_verification(agent).await;
            // A pass for this version replaces an earlier error of the automatic check.
            let passed = stored.as_ref().is_some_and(|v| crate::autoverify::verified_for(v, &current));
            let (why, since) = match (self.auto_error(agent, &current).filter(|_| !passed), stored) {
                (Some(why), _) => (format!("the check could not run: {why}"), None),
                (None, Some(v)) if v.version == current && v.probe >= crate::agents::PROBE && !v.trusted() => {
                    let why = v.reason();
                    (why, Some(v.at))
                }
                _ => continue,
            };
            let mut n = row(
                NeedKind::VerifyFailed,
                format!("verify:{agent}"),
                false,
                None,
                Some(agent.to_string()),
                format!("{} {current} did not pass its safety check", agent.name()),
                format!(
                    "{} Hangar will not run {} until a check passes: press Re-check once it is fixed.",
                    core::one_line(&why, 160),
                    agent.name()
                ),
                "#/agents".into(),
            );
            n.since = since;
            n.question = Some(ask(&Facts::VerifyFailed { tool: agent.name().to_string(), version: current.to_string() }, Ctx::default()));
            out.push(n);
        }

        // Every cause has an identity of its own (#50): the episode it began in. A hold's is its run; the rest
        // get the time the need was first seen waiting, kept until the check that knows says it is over.
        for n in out.iter_mut().filter(|n| n.kind != NeedKind::Held && n.since.is_none()) {
            n.since = self.inner.store.episode_since(&n.key, self.now()).await.ok();
        }
        core::sort(&mut out);
        out
    }
}

/// The app report's rows: its failing checks but disk as one row, and the
/// disk on its own when low (critical when runs wait).
fn app_needs(app: &hangar_core::model::HealthReport) -> Vec<Need> {
    let mut out = Vec::new();
    let fails: Vec<&CheckResult> = app.checks.iter().filter(|c| c.status == CheckStatus::Fail && c.id != "disk").collect();
    if !fails.is_empty() {
        out.push(Need {
            kind: NeedKind::Health,
            key: "health:app".into(),
            critical: false,
            automation: None,
            subject: Some("app".into()),
            title: format!(
                "Hangar: {} {}",
                plural(fails.len(), "health check", "health checks"),
                if fails.len() == 1 { "fails" } else { "fail" }
            ),
            detail: labels(&fails),
            href: "#/health".into(),
            since: None,
            question: Some(ask(
                &Facts::Health { automation: None, failing: fails.len(), with_remedy: fails.iter().filter(|c| c.remedy.is_some()).count() },
                Ctx::default(),
            )),
        });
    }
    if let Some(disk) = app.checks.iter().find(|c| c.id == "disk" && matches!(c.status, CheckStatus::Warn | CheckStatus::Fail)) {
        let full = disk.status == CheckStatus::Fail;
        out.push(Need {
            kind: NeedKind::Disk,
            key: "disk".into(),
            critical: full,
            automation: None,
            subject: None,
            title: if full { "The disk is nearly full: runs wait".into() } else { "Free disk space is low".into() },
            detail: core::one_line(&disk.detail, 120),
            href: "#/health".into(),
            since: None,
            question: Some(ask(&Facts::Disk { free: Some(core::one_line(&disk.detail, 60)).filter(|f| !f.is_empty()) }, Ctx::default())),
        });
    }
    out
}

/// The rows of a read, or none and a row saying it could not be read.
fn or_unreadable<T, E: std::fmt::Display>(out: &mut Vec<Need>, what: &str, r: std::result::Result<Vec<T>, E>) -> Vec<T> {
    r.unwrap_or_else(|e| {
        out.push(unreadable(what, &e.to_string()));
        Vec::new()
    })
}

/// A source that could not be read: said, never taken for "nothing to do".
fn unreadable(what: &str, error: &str) -> Need {
    Need {
        kind: NeedKind::Health,
        key: format!("health:unreadable-{}", what.replace(' ', "-")),
        critical: false,
        automation: None,
        subject: Some("app".into()),
        title: format!("Hangar could not read its {what}"),
        detail: core::one_line(error, 160),
        href: "#/health".into(),
        since: None,
        question: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(id: &str, label: &str, status: CheckStatus) -> CheckResult {
        CheckResult { id: id.into(), category: "app".into(), label: label.into(), status, detail: "12.0 GB free\n".into(), remedy: None }
    }

    #[test]
    fn the_app_report_gives_its_failing_checks_once_and_disk_on_its_own() {
        use hangar_core::model::HealthReport;
        let calm = HealthReport::new(
            "app",
            vec![check("agent", "Default AI tool", CheckStatus::Pass), check("disk", "Free disk", CheckStatus::Pass)],
        );
        assert!(app_needs(&calm).is_empty());
        let low = HealthReport::new(
            "app",
            vec![
                check("agent", "Default AI tool", CheckStatus::Fail),
                check("audit", "Audit log", CheckStatus::Fail),
                check("disk", "Free disk", CheckStatus::Warn),
            ],
        );
        let rows = app_needs(&low);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].key.as_str(), rows[0].title.as_str()), ("health:app", "Hangar: 2 health checks fail"));
        assert_eq!(rows[0].detail, "Default AI tool; Audit log");
        assert_eq!((rows[1].key.as_str(), rows[1].critical, rows[1].title.as_str()), ("disk", false, "Free disk space is low"));
        assert_eq!(rows[1].detail, "12.0 GB free");
        let full =
            HealthReport::new("app", vec![check("audit", "Audit log", CheckStatus::Fail), check("disk", "Free disk", CheckStatus::Fail)]);
        let rows = app_needs(&full);
        assert_eq!(rows[0].title, "Hangar: 1 health check fails");
        assert!(rows[1].critical);
    }

    #[test]
    fn names_and_counts() {
        assert_eq!(channel_name("teams"), "Microsoft Teams");
        assert_eq!(channel_name("webhook"), "the webhook");
        assert_eq!(channel_name("slack"), "Slack");
        assert_eq!(channel_name("telegram"), "Telegram");
        assert_eq!(channel_name("pager"), "pager");
        assert_eq!(plural(1, "check", "checks"), "1 check");
        assert_eq!(plural(2, "check", "checks"), "2 checks");
        let mut out = Vec::new();
        let rows: Vec<u8> = or_unreadable(&mut out, "alert channels", Err::<Vec<u8>, _>("database is locked\nretry"));
        assert!(rows.is_empty());
        let n = &out[0];
        assert_eq!((n.key.as_str(), n.detail.as_str()), ("health:unreadable-alert-channels", "database is locked retry"));
        assert_eq!(n.title, "Hangar could not read its alert channels");
        assert_eq!(or_unreadable(&mut out, "holds", Ok::<_, String>(vec![1u8])), [1], "a read that works adds no row");
        assert_eq!(out.len(), 1);
    }
}
