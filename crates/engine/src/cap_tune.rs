//! Grants an automation's runs never used (#14 slice 11): the engine side.
//!
//! When a Claude Code or Codex run ends, [`Engine::record_usage`] reads its
//! transcript once and keeps what it was granted and what it used
//! (`RunContext.usage`). Judging then reads the store only. A connector
//! granted above the level its runs used is suggested lower (one value in
//! `automation.yaml`, Change / Keep as is / Undo); a program no run used is
//! only noted. No model is involved, and it only ever lowers.

use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use std::collections::BTreeMap;

use chrono::{Duration, Local, Utc};
use hangar_core::cap_tune::{self as core, Counted, Finding, Usage};
use hangar_core::enums::{AccessLevel, RunStatus};
use hangar_core::model::{Run, new_id};
use hangar_core::spec::automation::ToolSpec;
use hangar_core::tag_edit::{nested_value, set_nested_key};
use hangar_core::tune::{Suggestion, SuggestionStatus};
use serde_json::{Value, json};

use crate::{Engine, EngineError, Result};

/// The facet prefix of a connector level (`capabilities.connectors.github`).
pub const FACET: &str = "capabilities.connectors.";

/// The connector a suggestion lowers, if it is one.
pub fn connector_of(s: &Suggestion) -> Option<&str> {
    s.facet.strip_prefix(FACET)
}

/// Shell commands, tool names and refused calls in a transcript (Claude Code
/// stream-json or Codex's `exec --json`).
pub fn calls(transcript: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut commands, mut tools, mut refused) = (Vec::new(), Vec::new(), Vec::new());
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        for c in v.pointer("/message/content").and_then(Value::as_array).into_iter().flatten().filter(|c| c["type"] == "tool_use") {
            let name = c["name"].as_str().unwrap_or_default().to_string();
            if let Some(cmd) = c.pointer("/input/command").and_then(Value::as_str) {
                commands.push(cmd.to_string());
            }
            tools.push(name);
        }
        for d in v.get("permission_denials").and_then(Value::as_array).into_iter().flatten() {
            let name = d["tool_name"].as_str().unwrap_or_default();
            refused.push(d.pointer("/tool_input/command").and_then(Value::as_str).map_or_else(|| name.to_string(), str::to_string));
        }
        if let Some(item) = v.get("item") {
            match item["type"].as_str() {
                Some("command_execution") => commands.extend(item["command"].as_str().map(str::to_string)),
                Some("mcp_tool_call") => tools.push(format!(
                    "mcp__{}__{}",
                    item["server"].as_str().unwrap_or_default(),
                    item["tool"].as_str().unwrap_or_default()
                )),
                _ => {}
            }
        }
    }
    (commands, tools, refused)
}

/// A connector level in `automation.yaml` going `from` → `to`.
pub(crate) fn rewrite(connector: &str, text: &str, from: &str, to: &str, rel: &str) -> Result<String> {
    let now = nested_value(text, "capabilities", "connectors", connector).unwrap_or_default();
    if now != from {
        return Err(EngineError::Conflict(format!(
            "{rel}: {connector} is {} now, not {from}, so nothing was changed",
            if now.is_empty() { "not granted" } else { &now }
        )));
    }
    set_nested_key(text, "capabilities", "connectors", connector, to).map_err(|e| EngineError::Invalid(format!("{rel}: {e}")))
}

/// The level a connector has in `automation.yaml`.
pub(crate) fn value_in(connector: &str, text: &str) -> Option<String> {
    nested_value(text, "capabilities", "connectors", connector)
}

impl<S: crate::Scope> Engine<S> {
    /// Keep what a finished run was granted and used (any AI tool: each
    /// executor writes its calls in one shape; never an eval run).
    pub(crate) fn record_usage(&self, run: &mut Run) {
        if run.is_eval() || run.agent.is_none() {
            return;
        }
        let reg = self.registry();
        let Some(r) = reg.resolve(&run.automation_id) else { return };
        let programs: Vec<String> = r
            .automation
            .spec
            .capabilities
            .tools
            .iter()
            .filter(|t| !matches!(t, ToolSpec::Hangar(_)))
            .map(|t| t.name().to_string())
            .collect();
        let connectors: BTreeMap<String, (AccessLevel, &hangar_core::spec::connector::ConnectorSpec)> =
            r.connectors.iter().filter_map(|c| c.spec.map(|s| (c.id.to_string(), (c.level, s)))).collect();
        let path = self.layout().run_dir(&run.id).join(crate::workspace::TRANSCRIPT_FILE);
        // At most 32 MB of it: a runaway transcript is not read whole.
        let mut text = String::new();
        use std::io::Read as _;
        if std::fs::File::open(path).and_then(|f| f.take(32 * 1024 * 1024).read_to_string(&mut text)).is_err() {
            return;
        }
        let (commands, tools, refused) = calls(&text);
        run.context.usage = Some(core::usage(&commands, &tools, &programs, &connectors, refused));
    }

    /// The counted runs of an automation, or `None` when nothing may be
    /// judged now (a run failed, or the latest evals did not all pass).
    async fn counted_runs(&self, automation_id: &str) -> Result<Option<Vec<Counted>>> {
        let since = Utc::now() - Duration::days(core::WINDOW_DAYS);
        let ys = self.inner.store.run_yields(automation_id, since).await?;
        if ys.iter().any(|y| matches!(y.run.status, RunStatus::Failed | RunStatus::Blocked)) {
            return Ok(None);
        }
        let sets = self.inner.store.list_eval_sets(automation_id, 20).await?;
        if sets.iter().find(|s| s.proposal.is_none() && s.candidate_model.is_none()).is_some_and(|s| s.results.iter().any(|r| !r.passed)) {
            return Ok(None);
        }
        let suspect = self.inner.store.suspect_runs(since).await?;
        let flagged = self.inner.store.flagged_case_ids(Some(automation_id)).await?;
        Ok(Some(
            ys.into_iter()
                .filter(|y| y.run.status == RunStatus::Succeeded && y.run.context.rerun_of.is_none() && y.run.context.note.is_none())
                .filter(|y| !suspect.contains(&y.run.id) && !y.run.case_id.as_ref().is_some_and(|c| flagged.contains(c)))
                .filter_map(|y| {
                    let usage = y.run.context.usage.clone()?;
                    Some(Counted {
                        output: !y.is_empty(),
                        day: y.run.created_at.with_timezone(&Local).date_naive(),
                        at: y.run.created_at,
                        run_id: y.run.id,
                        usage,
                    })
                })
                .collect(),
        ))
    }

    /// What an automation's runs show about its grants now.
    pub async fn grant_findings(&self, automation_id: &str) -> Result<Vec<Finding>> {
        let reg = self.registry();
        let r = reg.resolve(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        if r.executor.agent().is_none() {
            return Ok(vec![]);
        }
        let Some(mut runs) = self.counted_runs(automation_id).await? else { return Ok(vec![]) };
        // A level you changed or put back is judged only on runs since then.
        for s in self.inner.store.suggestions(Some(automation_id), &[SuggestionStatus::Applied, SuggestionStatus::Undone]).await? {
            if let (Some(c), Some(at)) = (connector_of(&s), s.decided_at) {
                for r in runs.iter_mut().filter(|r| r.at < at) {
                    r.usage.connectors.remove(c);
                }
            }
        }
        let a = &r.automation;
        // What its steps, runbook and skills say: a grant named there is a path not taken yet.
        let mut text = a.spec.steps.iter().map(|s| format!("{} {}", s.title, s.instructions)).collect::<Vec<_>>().join("\n");
        text.push_str(a.runbook.as_deref().unwrap_or_default());
        for s in &r.skills {
            text.push('\n');
            text.push_str(&s.body);
        }
        let programs: Vec<String> =
            a.spec.capabilities.tools.iter().filter(|t| !matches!(t, ToolSpec::Hangar(_))).map(|t| t.name().to_string()).collect();
        let levels: BTreeMap<String, AccessLevel> = r.connectors.iter().map(|c| (c.id.to_string(), c.level)).collect();
        let specs: BTreeMap<&str, &hangar_core::spec::connector::ConnectorSpec> =
            r.connectors.iter().filter_map(|c| c.spec.map(|s| (c.id, s))).collect();
        let named = |grant: &str| match specs.get(grant) {
            // A connector: any rule above read that the text names.
            Some(spec) => spec
                .levels
                .iter()
                .filter(|(l, _)| **l > AccessLevel::Read)
                .flat_map(|(_, rules)| rules)
                .any(|rule| core::rule_used(rule, std::slice::from_ref(&text), &[]) || text.contains(rule.as_str())),
            None => text.contains(grant),
        };
        Ok(core::judge(&runs, &programs, &levels, named))
    }

    /// Suggest a lower level for each connector its runs used less than granted.
    pub async fn suggest_grants(&self, automation_id: &str) -> Result<Vec<Suggestion>> {
        if self.inner.store.trigger_state(automation_id).await?.tripped_by.is_some() {
            return Ok(vec![]);
        }
        let findings = self.grant_findings(automation_id).await?;
        let past = self.inner.store.suggestions(Some(automation_id), &[]).await?;
        let mut made = Vec::new();
        for f in findings {
            let Finding::Lower { connector, from, to, runs, days, .. } = f else { continue };
            let facet = format!("{FACET}{connector}");
            if self.skipped(automation_id, &facet) {
                continue;
            }
            let (from, to) = (from.to_string(), to.to_string());
            if past.iter().any(|s| {
                s.facet == facet
                    && (matches!(s.status, SuggestionStatus::Pending | SuggestionStatus::Applying)
                        || (matches!(s.status, SuggestionStatus::Dismissed | SuggestionStatus::Undone) && s.to == to && s.from == from))
            }) {
                continue;
            }
            let s = Suggestion {
                id: new_id(),
                automation_id: automation_id.to_string(),
                facet: facet.clone(),
                from: from.clone(),
                to: to.clone(),
                runs: u32::try_from(runs).unwrap_or(u32::MAX),
                evidence: vec![],
                days: u32::try_from(days).unwrap_or(u32::MAX),
                cost_usd: None,
                status: SuggestionStatus::Pending,
                reason: None,
                created_at: Utc::now(),
                decided_at: None,
            };
            if !self.inner.store.add_suggestion(s.clone()).await? {
                continue;
            }
            self.audit(
                "hangar",
                "suggestion.made",
                format!("suggestion:{}", s.id),
                json!({ "automation": automation_id, "facet": facet, "from": from, "to": to, "runs": runs, "days": days }),
            )
            .await;
            self.alert(
                Alert::new(AlertKind::Learning, Rules::learning_suggestion(&s.id)).of(automation_id).at(format!("inbox/{}", s.id)),
                &format!("Lower {connector} for {automation_id}?"),
                &format!("Its last {runs} runs on {days} days used {connector} at {to} at most. Hangar suggests {to} instead of {from}."),
            );
            self.inner.bus.publish("suggestion", Some(&s.id));
            made.push(s);
        }
        Ok(made)
    }

    /// Why a pending grant suggestion no longer holds, if it does not.
    pub(crate) async fn grant_no_longer(&self, s: &Suggestion) -> Option<String> {
        let connector = connector_of(s)?;
        let path = self.registry().automations.get(&s.automation_id).map(|a| a.dir.join(hangar_core::layout::AUTOMATION_FILE))?;
        let now = std::fs::read_to_string(path).ok().and_then(|t| value_in(connector, &t)).unwrap_or_default();
        if now != s.from {
            return Some(format!("{connector} is {} now", if now.is_empty() { "not granted" } else { &now }));
        }
        if self.inner.store.trigger_state(&s.automation_id).await.ok()?.tripped_by.is_some() {
            return Some("it is held after a possible prompt injection".into());
        }
        match self.grant_findings(&s.automation_id).await {
            Ok(f) if f.iter().any(|f| matches!(f, Finding::Lower { connector: c, to, .. } if c == connector && to.as_str() == s.to)) => {
                None
            }
            Ok(_) => Some(format!("a later run used {connector} at a higher level, or there is no longer enough to judge")),
            Err(e) => Some(format!("it could not be checked again ({e})")),
        }
    }

    /// After a change: runs since, and how many were refused a tool above the new level.
    pub(crate) async fn grant_measure(&self, s: &Suggestion) -> Option<(usize, usize)> {
        let (connector, at) = (connector_of(s)?, s.decided_at?);
        let reg = self.registry();
        let spec = reg.connectors.get(connector)?;
        let to: AccessLevel = s.to.parse().ok()?;
        let above: Vec<&String> = spec.levels.iter().filter(|(l, _)| **l > to).flat_map(|(_, r)| r).collect();
        let ys = self.inner.store.run_yields(&s.automation_id, at).await.ok()?;
        let runs: Vec<&Run> = ys.iter().map(|y| &y.run).filter(|r| !r.is_eval() && r.created_at >= at).collect();
        let refused = runs
            .iter()
            .filter(|r| {
                r.context.usage.as_ref().is_some_and(|u: &Usage| above.iter().any(|rule| core::rule_used(rule, &u.refused, &u.refused)))
            })
            .count();
        Some((runs.len(), refused))
    }

    /// After a run: judge its automation's grants again, and tell the owner
    /// once when a run was refused a tool of a level they lowered.
    pub(crate) async fn after_run_grants(&self, run: &Run) {
        if run.is_eval() {
            return;
        }
        let _ = self.suggest_grants(&run.automation_id).await;
        let applied = self.inner.store.suggestions(Some(&run.automation_id), &[SuggestionStatus::Applied]).await.unwrap_or_default();
        for s in applied.iter().filter(|s| connector_of(s).is_some()) {
            let Some((_, refused)) = self.grant_measure(s).await else { continue };
            let told = self
                .inner
                .store
                .list_audit(hangar_store::AuditFilter { subject: Some(format!("suggestion:{}", s.id)), ..Default::default() })
                .await
                .is_ok_and(|a| a.iter().any(|e| e.action == "grant.needed"));
            if refused > 0 && !told {
                let c = connector_of(s).unwrap_or_default();
                self.audit("hangar", "grant.needed", format!("suggestion:{}", s.id), json!({ "run": run.id, "connector": c })).await;
                self.alert(Alert::new(AlertKind::Learning, Rules::low()).of(&run.automation_id).at(format!("runs/{}", run.id)), 
                    &format!("{} was refused {c} at {}", run.automation_id, s.from),
                    &format!("A run tried a tool you took away when you lowered {c} to {}. Undo it from the automation's Learning card if it needs it.", s.to),
                );
            }
        }
    }

    /// The notes: programs its runs never used (never edited by Hangar).
    /// (Never skipped: `capabilities.connectors` skips connector levels, and
    /// a note changes nothing.)
    pub async fn grant_notes(&self, automation_id: &str) -> Result<Vec<Finding>> {
        Ok(self.grant_findings(automation_id).await?.into_iter().filter(|f| matches!(f, Finding::Unused { .. })).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_are_read_from_claude_and_codex_transcripts() {
        let t = [
            json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "name": "Bash", "input": { "command": "gh pr view 1" } }, { "type": "tool_use", "name": "mcp__claude_ai_Gmail__search_threads", "input": {} }] } }),
            json!({ "type": "item.completed", "item": { "type": "command_execution", "command": "/bin/zsh -lc 'jq . x.json'" } }),
            json!({ "type": "item.completed", "item": { "type": "mcp_tool_call", "server": "hangar_tools_ab", "tool": "run_list" } }),
            json!({ "type": "result", "permission_denials": [{ "tool_name": "Bash", "tool_input": { "command": "gh pr comment 1" } }, { "tool_name": "mcp__x__send" }] }),
        ]
        .map(|v| v.to_string())
        .join("\n");
        let (commands, tools, refused) = calls(&format!("{t}\nnot json\n"));
        assert_eq!(commands, ["gh pr view 1", "/bin/zsh -lc 'jq . x.json'"]);
        assert_eq!(tools, ["Bash", "mcp__claude_ai_Gmail__search_threads", "mcp__hangar_tools_ab__run_list"]);
        assert_eq!(refused, ["gh pr comment 1", "mcp__x__send"]);
    }

    #[test]
    fn a_level_changes_only_from_what_the_suggestion_saw() {
        let text = "name: A\ncapabilities:\n  connectors: { github: write }\n";
        assert!(rewrite("github", text, "write", "read", "x").expect("lower").contains("connectors: { github: read }"));
        assert!(
            matches!(rewrite("github", text, "destructive", "read", "x"), Err(EngineError::Conflict(m)) if m.contains("github is write now"))
        );
        assert!(matches!(rewrite("gmail", text, "write", "read", "x"), Err(EngineError::Conflict(m)) if m.contains("not granted")));
        assert_eq!(value_in("github", text).as_deref(), Some("write"));
    }
}
