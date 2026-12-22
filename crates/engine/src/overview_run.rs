//! A run's overview: how each step went, what it missed, its warnings and
//! errors, the knowledge it read, its deadline, and the commands its AI tool
//! refused, grouped by cause with the fix for each.
//!
//! Built from the run record and its transcript (Claude Code's `stream-json`
//! shape, which every tool's transcript is written in), so it works for runs
//! of every tool, past ones included.

use std::collections::BTreeMap;

use hangar_core::model::{Deadline, KnowledgeRef, Run};
use hangar_core::result::{StepReport, StepStatus};
use serde::Serialize;
use serde_json::Value;

use crate::definitions::GrantKind;
use crate::health::INTERPRETERS;
use crate::{Engine, Result};

/// Why a command was refused.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum Cause {
    /// A program the automation does not grant.
    Program(String),
    /// A host its network list does not include.
    Host(String),
    /// A program called by its full path (rules match program names).
    ProgramPath(String),
    /// A shell loop, variable or `export`, which cannot be checked command by command.
    ShellConstruct,
    /// A write outside the run's folders and write grants.
    Write(String),
    /// Anything else (the tool's own message is in the examples).
    Other,
}

/// What fixes a cause in one click, when something can.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Fix {
    pub kind: GrantKind,
    pub value: String,
    /// What the fix costs in confinement, in a sentence (empty when nothing).
    pub warning: String,
}

/// Refused commands that share a cause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefusedGroup {
    pub cause: Cause,
    /// The cause for people ("Program not granted: bash").
    pub label: String,
    pub count: usize,
    /// Up to three of the refused commands.
    pub examples: Vec<String>,
    /// How to fix it when no one-click fix applies.
    pub advice: String,
    pub fix: Option<Fix>,
    /// Grant it or leave it, with Hangar's recommendation (#46); only when a one-click grant applies.
    pub question: Option<hangar_core::question::Question>,
}

/// Everything the run page's Overview card shows.
#[derive(Debug, Clone, Serialize)]
pub struct RunOverview {
    pub steps: Vec<StepReport>,
    /// Steps not done, and anything else left undone, in words.
    pub missed: Vec<String>,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    pub tool_calls: usize,
    pub failed_calls: usize,
    pub refused: Vec<RefusedGroup>,
    pub knowledge: Vec<KnowledgeRef>,
    pub deadline: Option<Deadline>,
    pub focus: Vec<String>,
    pub rerun_of: Option<String>,
}

/// Split a command at its unquoted `&&`, `||`, `;`, `|` and newlines.
fn parts(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut single, mut double, mut escaped) = (false, false, false);
    for c in cmd.chars() {
        if escaped {
            cur.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\\' if !single => {
                escaped = true;
                cur.push(c);
            }
            '\'' if !double => {
                single = !single;
                cur.push(c);
            }
            '"' if !single => {
                double = !double;
                cur.push(c);
            }
            '&' | '|' | ';' | '\n' if !single && !double => {
                if !cur.trim().is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

/// The programs in a shell command (the first word of each part, skipping
/// `VAR=value` prefixes and redirections). `None` when it uses shell
/// constructs that cannot be read this way.
pub(crate) fn programs_in(cmd: &str) -> Option<Vec<String>> {
    let shell = ["for ", "while ", "until ", "$(", "${", "`", "export ", "function "];
    if shell.iter().any(|s| cmd.contains(s)) || cmd.trim_start().starts_with("if ") {
        return None;
    }
    let mut out = Vec::new();
    for part in parts(cmd) {
        let mut words = part.split_whitespace().skip_while(|w| w.contains('=') && !w.starts_with('-'));
        if let Some(w) = words.next() {
            let w = w.trim_matches(|c| c == '(' || c == ')');
            if !w.is_empty() && !w.starts_with('>') && !w.starts_with('<') && !w.chars().all(|c| c.is_ascii_digit()) {
                out.push(w.to_string());
            }
        }
    }
    Some(out)
}

/// Host names in a sandbox's network refusal.
pub(crate) fn refused_host(text: &str) -> Option<String> {
    if let Some(i) = text.find("deny network-outbound ") {
        let rest = &text[i + "deny network-outbound ".len()..];
        return rest.split([':', ' ', '\n', ')']).next().filter(|h| !h.is_empty()).map(String::from);
    }
    if let Some(i) = text.find("Network access to \"") {
        let rest = &text[i + "Network access to \"".len()..];
        return rest.split('"').next().filter(|h| !h.is_empty()).map(String::from);
    }
    None
}

/// Classify one refused tool call. `granted` holds the programs this
/// automation may run (its tools, the baseline and shell built-ins).
fn classify(tool: &str, input: &Value, granted: &[String]) -> Vec<Cause> {
    let s = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    match tool {
        "Edit" | "Write" | "NotebookEdit" => vec![Cause::Write(s("file_path"))],
        "Bash" => {
            let cmd = s("command");
            let Some(programs) = programs_in(&cmd) else { return vec![Cause::ShellConstruct] };
            let mut causes = Vec::new();
            for p in programs {
                if p.contains('/') {
                    causes.push(Cause::ProgramPath(p));
                } else if !granted.contains(&p) {
                    causes.push(Cause::Program(p));
                }
            }
            if causes.is_empty() {
                causes.push(Cause::Other);
            }
            causes
        }
        _ => vec![Cause::Other],
    }
}

fn describe(cause: &Cause) -> (String, String, Option<Fix>) {
    match cause {
        Cause::Program(p) => (
            format!("Program not granted: {p}"),
            format!("Add {p} to the automation's tools if the job needs it."),
            Some(Fix {
                kind: GrantKind::Tool,
                value: p.clone(),
                warning: if INTERPRETERS.contains(&p.as_str()) {
                    format!("{p} can start any program, so the list of programs stops being a limit; writes and hosts stay confined.")
                } else {
                    String::new()
                },
            }),
        ),
        Cause::Host(h) => (
            format!("Host not granted: {h}"),
            format!("Add {h} to the automation's network list if the job needs it."),
            Some(Fix { kind: GrantKind::Host, value: h.clone(), warning: format!("Every program the run may start can then reach {h}.") }),
        ),
        Cause::ProgramPath(p) => (
            format!("Program called by its path: {p}"),
            "Rules match program names: call it by name, with its folder on PATH (a skill note fixes this for next time).".into(),
            None,
        ),
        Cause::ShellConstruct => (
            "Shell loop or variable".into(),
            "Not allowed inline: put it in a script and run it with bash (granting bash, if needed).".into(),
            None,
        ),
        Cause::Write(p) => (
            format!("Write outside the run's folders: {p}"),
            "Grant the folder `write` in the automation's paths if the job must change it.".into(),
            None,
        ),
        Cause::Other => ("Refused for another reason".into(), "See the tool's message in the transcript.".into(), None),
    }
}

/// Read a transcript into tool-call counts, errors and refused calls.
pub(crate) fn scan(transcript: &str, granted: &[String]) -> (usize, usize, Vec<String>, BTreeMap<Cause, Vec<String>>) {
    let (mut calls, mut failed) = (0, 0);
    let mut errors: Vec<String> = Vec::new();
    let mut refused: BTreeMap<Cause, Vec<String>> = BTreeMap::new();
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let content = v.pointer("/message/content").and_then(Value::as_array).cloned().unwrap_or_default();
        match v.get("type").and_then(Value::as_str) {
            Some("assistant") => calls += content.iter().filter(|c| c.get("type").and_then(Value::as_str) == Some("tool_use")).count(),
            Some("user") => {
                for c in content.iter().filter(|c| c.get("type").and_then(Value::as_str) == Some("tool_result")) {
                    let text = match c.get("content") {
                        Some(Value::String(s)) => s.clone(),
                        Some(Value::Array(a)) => {
                            a.iter().filter_map(|x| x.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n")
                        }
                        _ => String::new(),
                    };
                    if let Some(h) = refused_host(&text) {
                        refused.entry(Cause::Host(h)).or_default().push(text.lines().next().unwrap_or_default().to_string());
                    }
                    let denied = text.contains("Permission to use")
                        || text.contains("blocked by a deny rule")
                        || text.contains("denied by your permission")
                        || text.contains("permission check failed");
                    if c.get("is_error").and_then(Value::as_bool) == Some(true) {
                        failed += 1;
                        let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim().to_string();
                        if !denied && refused_host(&text).is_none() && !first.is_empty() && errors.len() < 5 && !errors.contains(&first) {
                            errors.push(first.chars().take(200).collect());
                        }
                    }
                }
            }
            Some("result") => {
                for d in v.get("permission_denials").and_then(Value::as_array).into_iter().flatten() {
                    let tool = d.get("tool_name").and_then(Value::as_str).unwrap_or_default();
                    let input = d.get("tool_input").cloned().unwrap_or_default();
                    let shown = input
                        .get("command")
                        .or_else(|| input.get("file_path"))
                        .and_then(Value::as_str)
                        .map_or_else(|| tool.to_string(), |c| c.lines().next().unwrap_or_default().chars().take(160).collect());
                    for cause in classify(tool, &input, granted) {
                        refused.entry(cause).or_default().push(shown.clone());
                    }
                }
            }
            _ => {}
        }
    }
    (calls, failed, errors, refused)
}

/// The programs an automation's runs may start: its tools, the baseline and
/// shell built-ins.
pub(crate) fn granted_programs(reg: &hangar_core::Registry, automation_id: &str) -> Vec<String> {
    let mut granted: Vec<String> = reg.settings.baseline_tools.clone();
    if let Some(a) = reg.automations.get(automation_id) {
        // A tool Hangar runs is not a program the run may start.
        granted.extend(a.spec.capabilities.tools.iter().filter(|t| t.hangar().is_none()).map(|t| t.name().to_string()));
    }
    granted.extend(["cd", "echo", "true", "false", "test", "[", "exit", "source", "."].map(String::from));
    granted
}

impl<S: crate::Scope> Engine<S> {
    /// The overview of one run.
    pub async fn run_overview(&self, run_id: &str) -> Result<RunOverview> {
        let run: Run = self.inner.store.get_run(run_id).await?;
        let reg = self.registry();
        let granted = granted_programs(&reg, &run.automation_id);
        let transcript = std::fs::read_to_string(self.inner.layout.run_dir(&run.id).join("transcript.jsonl")).unwrap_or_default();
        let (tool_calls, failed_calls, mut errors, refused_map) = scan(&transcript, &granted);
        let mut refused: Vec<RefusedGroup> = refused_map
            .into_iter()
            .map(|(cause, cmds)| {
                let (label, advice, fix) = describe(&cause);
                let mut examples: Vec<String> = Vec::new();
                for c in &cmds {
                    if !examples.contains(c) && examples.len() < 3 {
                        examples.push(c.clone());
                    }
                }
                RefusedGroup { count: cmds.len(), label, advice, fix, examples, cause, question: None }
            })
            .collect();
        self.refused_questions(&run, &mut refused).await;
        let missed: Vec<String> = run
            .steps
            .iter()
            .filter(|s| s.status != StepStatus::Done)
            .map(|s| {
                if s.note.trim().is_empty() {
                    format!("{} ({})", s.title, s.status)
                } else {
                    format!("{} ({}): {}", s.title, s.status, s.note.trim())
                }
            })
            .collect();
        let mut warnings = Vec::new();
        let refused_n: usize = refused.iter().map(|g| g.count).sum();
        if refused_n > 0 {
            warnings.push(format!("{refused_n} command(s) refused, {} cause(s)", refused.len()));
        }
        if failed_calls > 0 {
            warnings.push(format!("{failed_calls} of {tool_calls} tool call(s) failed"));
        }
        if let Some(e) = &run.error {
            errors.insert(0, e.clone());
        }
        Ok(RunOverview {
            steps: run.steps.clone(),
            missed,
            warnings,
            errors,
            tool_calls,
            failed_calls,
            refused,
            knowledge: run.context.knowledge.clone(),
            deadline: run.deadline.clone(),
            focus: run.context.focus.clone(),
            rerun_of: run.context.rerun_of.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn programs_are_read_from_simple_commands_only() {
        assert_eq!(programs_in("cd x && git log -1 | head -3; FOO=1 make").expect("simple"), ["cd", "git", "head", "make"]);
        assert_eq!(programs_in("ls 2>/dev/null || echo none").expect("simple"), ["ls", "echo"]);
        assert_eq!(
            programs_in(r#"ls /opt | grep -i -E "jdk|java|temurin""#).expect("simple"),
            ["ls", "grep"],
            "a pipe inside quotes is not a pipe"
        );
        assert_eq!(programs_in("git grep -e 'a|b' -- x; echo done").expect("simple"), ["git", "echo"]);
        assert_eq!(programs_in("for f in *.asc; do gpg --verify $f; done"), None);
        assert_eq!(programs_in("W=$(pwd) && ls"), None);
    }

    #[test]
    fn refusals_are_grouped_by_cause_with_their_fix() {
        let granted: Vec<String> = ["git", "head", "cd", "ls"].map(String::from).to_vec();
        let transcript = [
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Bash", "input": {"command": "bash x.sh"}}]}}),
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "is_error": true, "content": "curl: (56) CONNECT tunnel failed, response 403\n<sandbox_violations>\ndeny network-outbound api.github.com:443 (user denied)"}]}}),
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "is_error": true, "content": "fatal: not a git repository"}]}}),
            json!({"type": "result", "permission_denials": [
                {"tool_name": "Bash", "tool_input": {"command": "bash scripts/a.sh > out.txt"}},
                {"tool_name": "Bash", "tool_input": {"command": "cd x && bash b.sh"}},
                {"tool_name": "Bash", "tool_input": {"command": "for a in *.asc; do gpg $a; done"}},
                {"tool_name": "Bash", "tool_input": {"command": "/opt/jdk/bin/java -version"}},
                {"tool_name": "Edit", "tool_input": {"file_path": "/etc/hosts"}}
            ]}),
        ]
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
        let (calls, failed, errors, refused) = scan(&transcript, &granted);
        assert_eq!((calls, failed), (1, 2));
        assert_eq!(errors, ["fatal: not a git repository"], "refusals are not errors");
        assert_eq!(refused[&Cause::Program("bash".into())].len(), 2);
        assert_eq!(refused[&Cause::Host("api.github.com".into())].len(), 1);
        assert!(refused.contains_key(&Cause::ShellConstruct));
        assert!(refused.contains_key(&Cause::ProgramPath("/opt/jdk/bin/java".into())));
        assert!(refused.contains_key(&Cause::Write("/etc/hosts".into())));
        let (_, _, fix) = describe(&Cause::Program("bash".into()));
        let fix = fix.expect("a one-click fix");
        assert_eq!((fix.kind, fix.value.as_str()), (GrantKind::Tool, "bash"));
        assert!(fix.warning.contains("any program"), "an interpreter is called out");
        assert!(describe(&Cause::ShellConstruct).2.is_none());
    }
}
