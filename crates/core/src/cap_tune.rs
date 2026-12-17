//! Grants an automation's runs never used (#14 slice 11): the pure parts.
//!
//! Each run records, when it ends, what it was granted and what it used
//! ([`Usage`]): a program counts as used when its name is a substring of any
//! shell command (generous: a used grant is never called unused), and a
//! connector's level by the highest level whose own rules a call matched.
//! [`judge`] then finds connector levels above what the runs used (a
//! suggestion: lower it) and programs no run used (a note only: programs
//! are a weak boundary, and Hangar never edits them). No model is involved.

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::enums::AccessLevel;
use crate::spec::connector::ConnectorSpec;

/// Runs that had a grant, needed before judging it.
pub const MIN_RUNS: usize = 10;
/// Different days those runs were on.
pub const MIN_DAYS: usize = 5;
/// How far back runs count.
pub const WINDOW_DAYS: i64 = 30;
/// Programs that can start any other (health warns about them too).
pub const WIDE: &[&str] = &["sh", "bash", "zsh", "python", "python3", "node", "perl", "ruby", "awk", "xargs", "env", "curl", "wget"];

/// What one run was granted and used, recorded when it ends.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Program names granted (plain and limited; never Hangar-run tools).
    #[serde(default)]
    pub programs: Vec<String>,
    /// Those of them a shell command named.
    #[serde(default)]
    pub used_programs: Vec<String>,
    /// Connector → the level granted.
    #[serde(default)]
    pub connectors: BTreeMap<String, AccessLevel>,
    /// Connector → the highest level whose own rules a call matched.
    #[serde(default)]
    pub used_levels: BTreeMap<String, AccessLevel>,
    /// Calls the AI tool refused (tool names and shell commands).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<String>,
}

/// Whether a permission rule (`Bash(gh pr view *)`, `mcp__x__y`, `mcp__x__*`)
/// matches any of a run's shell commands or tool calls. Generous: the rule's
/// literal part anywhere in a command counts.
/// A rule whose literal part cannot be read (`Bash(* --version)`, `*`)
/// counts as used: judging must never err towards taking a tool away.
pub fn rule_used(rule: &str, commands: &[String], tools: &[String]) -> bool {
    if let Some(inner) = rule.strip_prefix("Bash(").and_then(|r| r.strip_suffix(')')) {
        // The legacy `cmd:*` form names `cmd`.
        let lit = inner.split('*').next().unwrap_or_default().trim().trim_end_matches(':').trim();
        return lit.is_empty() || commands.iter().any(|c| c.contains(lit));
    }
    match rule.split_once('*') {
        Some((prefix, _)) => prefix.is_empty() || tools.iter().any(|t| t.starts_with(prefix)),
        None => tools.iter().any(|t| t == rule),
    }
}

/// The most refused calls a run keeps, and their longest length.
pub const MAX_REFUSED: usize = 20;
pub const MAX_REFUSED_CHARS: usize = 200;

/// A run's usage of what it was granted.
pub fn usage(
    commands: &[String],
    tools: &[String],
    programs: &[String],
    connectors: &BTreeMap<String, (AccessLevel, &ConnectorSpec)>,
    refused: Vec<String>,
) -> Usage {
    let used_programs = programs.iter().filter(|p| commands.iter().any(|c| c.contains(p.as_str()))).cloned().collect();
    let mut used_levels = BTreeMap::new();
    for (id, (granted, spec)) in connectors {
        let top = spec
            .levels
            .iter()
            .filter(|(level, _)| *level <= granted)
            .filter(|(_, rules)| rules.iter().any(|r| rule_used(r, commands, tools)))
            .map(|(level, _)| *level)
            .max();
        if let Some(l) = top {
            used_levels.insert(id.clone(), l);
        }
    }
    // Refused calls are kept short and few: judging needs only their start.
    let refused = refused.into_iter().take(MAX_REFUSED).map(|r| r.chars().take(MAX_REFUSED_CHARS).collect()).collect();
    Usage {
        programs: programs.to_vec(),
        used_programs,
        connectors: connectors.iter().map(|(id, (l, _))| (id.clone(), *l)).collect(),
        used_levels,
        refused,
    }
}

/// One counted run.
#[derive(Debug, Clone)]
pub struct Counted {
    pub run_id: String,
    /// When it was created, and the local day of that.
    pub at: chrono::DateTime<chrono::Utc>,
    pub day: NaiveDate,
    /// It found something, left an item or a draft.
    pub output: bool,
    pub usage: Usage,
}

/// What the runs show about one grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Finding {
    /// A connector granted above what its runs used: lower it.
    Lower { connector: String, from: AccessLevel, to: AccessLevel, runs: usize, days: usize, used: Option<AccessLevel> },
    /// A program no run used: a note (`wide`: it can start any program).
    Unused { program: String, runs: usize, days: usize, wide: bool },
}

/// The runs that had a grant (as `had` says), when there are enough of them.
fn enough(runs: &[Counted], had: impl Fn(&Usage) -> bool) -> Option<(Vec<&Counted>, usize)> {
    let with: Vec<&Counted> = runs.iter().filter(|r| had(&r.usage)).collect();
    let days = with.iter().map(|r| r.day).collect::<BTreeSet<_>>().len();
    (with.len() >= MIN_RUNS && days >= MIN_DAYS && with.iter().any(|r| r.output)).then_some((with, days))
}

/// What the counted runs show, for the grants an automation has now.
/// `named`: a grant its steps, runbook or skills name (a path not yet taken).
pub fn judge(
    runs: &[Counted],
    programs: &[String],
    connectors: &BTreeMap<String, AccessLevel>,
    named: impl Fn(&str) -> bool,
) -> Vec<Finding> {
    let mut out = Vec::new();
    for (id, granted) in connectors.iter().filter(|(_, l)| **l > AccessLevel::Read) {
        if named(id) {
            continue;
        }
        let Some((with, days)) = enough(runs, |u| u.connectors.get(id) == Some(granted)) else { continue };
        let used = with.iter().filter_map(|r| r.usage.used_levels.get(id)).max().copied();
        let to = used.unwrap_or(AccessLevel::Read).max(AccessLevel::Read);
        if to < *granted {
            out.push(Finding::Lower { connector: id.clone(), from: *granted, to, runs: with.len(), days, used });
        }
    }
    for p in programs {
        if named(p) {
            continue;
        }
        let Some((with, days)) = enough(runs, |u| u.programs.contains(p)) else { continue };
        if !with.iter().any(|r| r.usage.used_programs.contains(p)) {
            out.push(Finding::Unused { program: p.clone(), runs: with.len(), days, wide: WIDE.contains(&p.as_str()) });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn github() -> ConnectorSpec {
        serde_norway::from_str(
            "name: GitHub\nlevels:\n  read: [\"Bash(gh pr view *)\"]\n  write: [\"Bash(gh pr comment *)\"]\n  destructive: [\"mcp__gh__delete_*\"]\n",
        )
        .expect("spec")
    }

    #[test]
    fn rules_and_programs_count_generously() {
        let cmds = vec!["cd x && /usr/bin/gpg --verify a.asc".to_string(), "for f in *; do gh pr view $f; done".to_string()];
        assert!(rule_used("Bash(gh pr view *)", &cmds, &[]));
        assert!(!rule_used("Bash(gh pr comment *)", &cmds, &[]));
        assert!(rule_used("mcp__gh__delete_*", &[], &["mcp__gh__delete_branch".into()]));
        assert!(rule_used("mcp__x__y", &[], &["mcp__x__y".into()]) && !rule_used("mcp__x__y", &[], &["mcp__x__z".into()]));
        assert!(rule_used("Bash(* --version)", &cmds, &[]) && rule_used("*", &[], &[]), "unreadable rules count as used");
        assert!(rule_used("Bash(gh pr view:*)", &cmds, &[]), "the legacy form names the command");
        let gh = github();
        let conns = BTreeMap::from([("github".to_string(), (AccessLevel::Destructive, &gh))]);
        let u = usage(&cmds, &[], &["gpg".into(), "jq".into()], &conns, vec![]);
        assert_eq!(u.used_programs, ["gpg"]);
        assert_eq!(u.used_levels.get("github"), Some(&AccessLevel::Read));
    }

    fn runs(n: usize, used: Option<AccessLevel>, output_at: Option<usize>) -> Vec<Counted> {
        (0..n)
            .map(|i| Counted {
                run_id: format!("r{i}"),
                at: chrono::Utc::now(),
                day: NaiveDate::from_ymd_opt(2026, 12, 1 + (i % 7) as u32).expect("day"),
                output: output_at == Some(i),
                usage: Usage {
                    programs: vec!["jq".into(), "python3".into(), "gpg".into()],
                    used_programs: vec!["gpg".into()],
                    connectors: BTreeMap::from([("github".into(), AccessLevel::Write)]),
                    used_levels: used.map(|l| BTreeMap::from([("github".into(), l)])).unwrap_or_default(),
                    refused: vec![],
                },
            })
            .collect()
    }

    #[test]
    fn a_level_above_what_runs_used_is_lowered_and_unused_programs_are_noted() {
        let conns = BTreeMap::from([("github".to_string(), AccessLevel::Write)]);
        let progs = ["jq".to_string(), "python3".into(), "gpg".into()];
        let f = judge(&runs(12, Some(AccessLevel::Read), Some(3)), &progs, &conns, |_| false);
        assert_eq!(
            f[0],
            Finding::Lower {
                connector: "github".into(),
                from: AccessLevel::Write,
                to: AccessLevel::Read,
                runs: 12,
                days: 7,
                used: Some(AccessLevel::Read)
            }
        );
        assert_eq!(f.iter().filter(|x| matches!(x, Finding::Unused { .. })).count(), 2, "jq and python3, never gpg");
        assert!(f.iter().any(|x| matches!(x, Finding::Unused { program, wide: true, .. } if program == "python3")));
        // Not enough runs, no real output, a used write level, or a named grant: nothing.
        assert!(judge(&runs(9, None, Some(1)), &progs, &conns, |_| false).is_empty());
        assert!(judge(&runs(12, None, None), &progs, &conns, |_| false).is_empty());
        assert!(
            !judge(&runs(12, Some(AccessLevel::Write), Some(1)), &[], &conns, |_| false).iter().any(|x| matches!(x, Finding::Lower { .. }))
        );
        assert!(judge(&runs(12, None, Some(1)), &progs, &conns, |_| true).is_empty());
        // Never used at all: down to read, never removed.
        let f = judge(&runs(12, None, Some(1)), &[], &conns, |_| false);
        assert!(matches!(&f[0], Finding::Lower { to: AccessLevel::Read, used: None, .. }));
        // Granted at another level in those runs: they do not count.
        let read = BTreeMap::from([("github".to_string(), AccessLevel::Destructive)]);
        assert!(judge(&runs(12, None, Some(1)), &[], &read, |_| false).is_empty());
    }
}
