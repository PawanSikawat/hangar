//! Hangar-run tools: programs that need the owner's credentials (`gh`, `aws`,
//! `kubectl`), run by Hangar outside the agent's sandbox as a fixed list of
//! typed commands. The run calls a command with values; it never holds the
//! program, its flags or its token (#16).
//!
//! ```yaml
//! tools:
//!   - name: gh
//!     run_by: hangar
//!     env: [GH_TOKEN]                    # optional, from Hangar's environment
//!     commands:
//!       - id: pr_view
//!         description: A pull request's title, body and files.
//!         args: [pr, view, "{number}", --repo, "{repo}", --json, "title,body,files"]
//!         params: { repo: { type: repo, match: ["example/*"] }, number: int }
//! ```
//!
//! A command must be a known read-only one: each known program lists the
//! subcommands that only read (`gh pr view`, `git log`, ...), a few programs
//! cannot read credentials with any arguments (`uname`, `date`), and anything
//! else needs the owner's `reviewed: true` on the tool (#40 Z4-F02). Reviewing
//! never lifts the refusals below.
//!
//! Everything a value could abuse is refused when the definition loads:
//! placeholders only as a whole argument or after a literal `--flag=`, never
//! right after a flag that runs code or reads files (`--jq`, `-F`, …), no
//! command that reads credentials, and no command that writes (writes go
//! through actions and drafts, the only way anything leaves).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `run_by: hangar`, the only value: written out so the form is unmistakable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunBy {
    Hangar,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HangarTool {
    pub name: String,
    pub run_by: RunBy,
    /// Variables from Hangar's environment the program gets (its token).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
    /// The owner checked that no command here prints a credential: allows
    /// commands outside the known read-only list. It never lifts the refusals.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reviewed: bool,
    pub commands: Vec<ToolCommand>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolCommand {
    pub id: String,
    #[serde(default)]
    pub description: String,
    pub args: Vec<String>,
    #[serde(default)]
    pub params: BTreeMap<String, ParamSpec>,
}

/// A parameter's type: `int`, `word`, `repo`, `text`, or a table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamSpec {
    Kind(String),
    Table(ParamTable),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamTable {
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Exactly one of these values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub one_of: Vec<String>,
    /// Patterns the value must match (`*` is the only wildcard).
    #[serde(default, rename = "match", skip_serializing_if = "Vec::is_empty")]
    pub matches: Vec<String>,
}

/// The most argument lists checked for one command (the product of its listed values).
const MAX_VARIANTS: usize = 256;

/// The parameter kinds.
pub const KINDS: &[&str] = &["int", "word", "repo", "text"];

/// Flags whose value runs code or reads a file: no placeholder may follow one.
const DANGEROUS_FLAGS: &[&str] =
    &["--jq", "-q", "--template", "-t", "-F", "--field", "-f", "--raw-field", "--input", "--body-file", "--exec", "-e"];

/// Commands that read or hand out credentials, as sequences of non-flag words.
const REFUSED: &[&[&str]] = &[
    // Cloud commands that print a secret, refused even when reviewed (#40 Z4-F02 review).
    &["az", "acr", "credential"],
    &["az", "storage", "account", "keys"],
    &["az", "appsettings"],
    &["az", "connection-string"],
    &["az", "keys", "list"],
    &["gcloud", "auth", "print-access-token"],
    &["gcloud", "auth", "print-identity-token"],
    &["gcloud", "secrets", "versions", "access"],
    &["aws", "secretsmanager", "get-secret-value"],
    &["aws", "ssm", "get-parameter"],
    &["aws", "ssm", "get-parameters"],
    &["aws", "sts", "get-session-token"],
    &["aws", "ecr", "get-login-password"],
    &["gh", "api"],
    &["gh", "auth"],
    &["gh", "alias"],
    &["gh", "extension"],
    &["gh", "config"],
    &["gh", "secret"],
    &["gh", "ssh-key"],
    &["gh", "gpg-key"],
    &["gh", "codespace"],
    &["aws", "sts"],
    &["aws", "iam", "create-access-key"],
    &["aws", "ecr", "get-login-password"],
    &["aws", "secretsmanager"],
    &["aws", "ssm"],
    &["gcloud", "auth"],
    &["gcloud", "secrets"],
    &["kubectl", "config"],
    &["kubectl", "secret"],
    &["kubectl", "secrets"],
    &["kubectl", "exec"],
    &["kubectl", "cp"],
    &["kubectl", "proxy"],
    &["kubectl", "port-forward"],
    &["docker", "login"],
    &["docker", "exec"],
    &["docker", "run"],
    &["git", "credential"],
    &["git", "credential-osxkeychain"],
    &["git-credential-osxkeychain"],
    &["docker-credential-osxkeychain"],
    &["docker-credential-desktop"],
    &["git", "remote"],
    &["git", "config"],
    &["security"],
    &["op"],
    &["aws", "configure"],
    &["az", "account", "get-access-token"],
    &["az", "login"],
    &["az", "keyvault"],
    &["gcloud", "config"],
    &["docker", "inspect"],
    &["docker", "context"],
    &["docker", "config"],
    &["npm", "config"],
    &["npm", "token"],
    &["pip", "config"],
    &["stripe", "config"],
    &["heroku", "config"],
    &["heroku", "auth"],
    &["vault"],
    &["helm", "get", "values"],
];

/// What a known program may run without review: a command is read-only when
/// its leading words match a prefix, or any of its words is one of `verbs` or
/// starts with one of `verb_starts`.
struct ReadOnly {
    program: &'static str,
    prefixes: &'static [&'static [&'static str]],
    verbs: &'static [&'static str],
    verb_starts: &'static [&'static str],
}

const READ_ONLY: &[ReadOnly] = &[
    ReadOnly {
        program: "gh",
        prefixes: &[
            &["pr", "view"],
            &["pr", "list"],
            &["pr", "diff"],
            &["pr", "checks"],
            &["pr", "status"],
            &["issue", "view"],
            &["issue", "list"],
            &["issue", "status"],
            &["repo", "view"],
            &["repo", "list"],
            &["run", "view"],
            &["run", "list"],
            &["release", "view"],
            &["release", "list"],
            &["workflow", "view"],
            &["workflow", "list"],
            &["label", "list"],
            &["search", "prs"],
            &["search", "issues"],
            &["search", "repos"],
            &["search", "commits"],
            &["search", "code"],
            &["status"],
        ],
        verbs: &[],
        verb_starts: &[],
    },
    ReadOnly {
        program: "git",
        prefixes: &[
            &["log"],
            &["show"],
            &["diff"],
            &["status"],
            &["blame"],
            &["ls-files"],
            &["ls-tree"],
            &["rev-parse"],
            &["describe"],
            &["shortlog"],
        ],
        verbs: &[],
        verb_starts: &[],
    },
    ReadOnly {
        program: "kubectl",
        prefixes: &[&["get"], &["describe"], &["logs"], &["top"], &["version"], &["api-resources"], &["explain"]],
        verbs: &[],
        verb_starts: &[],
    },
    // Cloud CLIs print credentials from `list`/`show`/`describe` commands too (`az acr credential
    // show`, `az storage account keys list`), so only a narrow prefix is known read-only; anything
    // else needs the owner's `reviewed: true` (#40 Z4-F02 review).
    ReadOnly { program: "aws", prefixes: &[&["s3", "ls"]], verbs: &[], verb_starts: &[] },
    ReadOnly {
        program: "docker",
        prefixes: &[&["ps"], &["images"], &["logs"], &["version"], &["info"], &["stats"]],
        verbs: &[],
        verb_starts: &[],
    },
    ReadOnly {
        program: "npm",
        prefixes: &[&["view"], &["info"], &["ls"], &["list"], &["outdated"], &["search"], &["audit"]],
        verbs: &[],
        verb_starts: &[],
    },
    ReadOnly { program: "pip", prefixes: &[&["list"], &["show"]], verbs: &[], verb_starts: &[] },
    ReadOnly { program: "helm", prefixes: &[&["list"], &["status"], &["history"]], verbs: &[], verb_starts: &[] },
];

/// Programs that read no credential whatever their arguments.
const HARMLESS: &[&str] = &["uname", "date", "echo", "seq", "uptime", "hostname"];

/// Whether `words` (the program, then its non-flag fixed words) is a known read-only command.
fn known_read_only(words: &[&str]) -> bool {
    let Some((program, rest)) = words.split_first() else { return false };
    if HARMLESS.contains(program) {
        return true;
    }
    let Some(r) = READ_ONLY.iter().find(|r| r.program == *program) else { return false };
    r.prefixes.iter().any(|p| rest.len() >= p.len() && rest.iter().zip(p.iter()).all(|(a, b)| a == b))
        || rest.iter().any(|w| r.verbs.contains(w) || r.verb_starts.iter().any(|v| w.starts_with(v)))
}

/// Words that make a command write: writes go through actions and drafts.
const WRITE_WORDS: &[&str] = &[
    "comment", "create", "merge", "close", "edit", "delete", "push", "post", "apply", "put", "rm", "upload", "invoke", "install", "login",
    "cancel", "rerun", "approve", "review", "lock", "transfer", "archive", "fork", "sync", "deploy", "checkout", "clone", "set", "add",
    "remove", "update", "patch", "write", "send", "reopen", "ready",
];

impl HangarTool {
    /// The MCP tool name of a command: `<program>_<id>`.
    pub fn tool_name(&self, c: &ToolCommand) -> String {
        format!("{}_{}", self.name, c.id)
    }

    /// Problems with the definition (each is a load error).
    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        let at = |c: &ToolCommand| format!("tools `{}` command `{}`", self.name, c.id);
        if !crate::names::is_program_name(&self.name) {
            p.push(format!("tools: `{}` is not a program name", self.name));
        }
        for v in &self.env {
            if v.is_empty() || !v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                p.push(format!("tools `{}`: env `{v}` is not a variable name", self.name));
            }
        }
        if self.commands.is_empty() {
            p.push(format!("tools `{}`: a Hangar-run tool needs at least one command", self.name));
        }
        let mut names = std::collections::BTreeSet::new();
        for c in &self.commands {
            if crate::slug::validate(&c.id).is_err() || c.id.contains('-') {
                p.push(format!("{}: `id` must be lowercase letters, digits and `_`", at(c)));
            }
            let name = self.tool_name(c);
            if name.len() > 64 || !names.insert(name.clone()) {
                p.push(format!("{}: `{name}` is too long or not unique", at(c)));
            }
            match c.args.first() {
                None => p.push(format!("{}: `args` is empty", at(c))),
                Some(first) if first.contains('{') => p.push(format!("{}: the first argument must be fixed, not a placeholder", at(c))),
                Some(_) => {}
            }
            let mut used = std::collections::BTreeSet::new();
            for (i, a) in c.args.iter().enumerate() {
                let ph = crate::spec::action::placeholders(a);
                if ph.is_empty() {
                    continue;
                }
                let whole = ph.len() == 1 && a == &format!("{{{}}}", ph[0]);
                let after_eq = ph.len() == 1
                    && a.starts_with("--")
                    && a.ends_with(&format!("={{{}}}", ph[0]))
                    && !a[..a.len() - ph[0].len() - 2].contains('{');
                if !(whole || after_eq) {
                    p.push(format!("{}: `{a}`: a placeholder must be a whole argument or follow a literal `--flag=`", at(c)));
                }
                let flag = if after_eq {
                    a.split('=').next().unwrap_or_default()
                } else {
                    c.args.get(i.wrapping_sub(1)).map(String::as_str).unwrap_or_default()
                };
                if i > 0 && DANGEROUS_FLAGS.contains(&flag) || after_eq && DANGEROUS_FLAGS.contains(&flag) {
                    p.push(format!("{}: `{flag}` takes code or a file; no value may follow it", at(c)));
                }
                for name in ph {
                    if !c.params.contains_key(name) {
                        p.push(format!("{}: `{{{name}}}` is not in `params`", at(c)));
                    }
                    used.insert(name.to_string());
                }
            }
            for (name, spec) in &c.params {
                if !used.contains(name) {
                    p.push(format!("{}: param `{name}` is not used in `args`", at(c)));
                }
                if let Some(problem) = spec.problem() {
                    p.push(format!("{}: param `{name}`: {problem}", at(c)));
                }
            }
            // A placeholder that is a whole argument could name a subcommand or
            // resource (`merge`, `secrets`): only a number, an `owner/name`, or
            // one of listed values that pass the same checks below may stand
            // there (#40 OUT-F14). That holds after a bare flag too, since
            // Hangar cannot tell `--label {x}` from `--paginate {x}`: a free
            // word that is a flag's value is written `--flag={x}`.
            let mut variants: Vec<Vec<String>> = vec![c.args.clone()];
            for (i, a) in c.args.iter().enumerate() {
                let ph = crate::spec::action::placeholders(a);
                let positional = ph.len() == 1 && a == &format!("{{{}}}", ph[0]);
                let (true, Some(spec)) = (positional, c.params.get(ph.first().copied().unwrap_or_default())) else { continue };
                let listed = match spec {
                    ParamSpec::Table(t) if !t.one_of.is_empty() => Some(&t.one_of),
                    _ => None,
                };
                match listed {
                    Some(values) if values.iter().any(|v| v.starts_with('-')) => {
                        p.push(format!("{}: `{a}` stands where a subcommand goes, so its listed values may not start with `-`", at(c)));
                    }
                    Some(values) if variants.len() * values.len() > MAX_VARIANTS => {
                        p.push(format!("{}: `{a}` stands where a subcommand goes and lists too many values to check", at(c)));
                    }
                    Some(values) => {
                        variants = variants
                            .iter()
                            .flat_map(|v| {
                                values.iter().map(move |val| {
                                    let mut n = v.clone();
                                    n[i] = val.clone();
                                    n
                                })
                            })
                            .collect();
                    }
                    None if matches!(spec.kind(), Some("int" | "repo")) => {}
                    None => {
                        let flag = i.checked_sub(1).and_then(|j| c.args.get(j)).filter(|f| f.starts_with('-') && !f.contains('='));
                        let hint = flag.map(|f| format!("; if it is the value of `{f}`, write `{f}={a}`")).unwrap_or_default();
                        p.push(format!(
                            "{}: `{a}` stands where a subcommand or resource goes, so its param must be an `int`, a `repo` or list its values with `one_of` (a free word could be `merge` or `secrets`){hint}",
                            at(c)
                        ));
                    }
                }
            }
            let mut found = std::collections::BTreeSet::new();
            for args in &variants {
                let words: Vec<&str> = std::iter::once(self.name.as_str())
                    .chain(args.iter().map(String::as_str).filter(|a| !a.starts_with('-') && !a.contains('{')))
                    .collect();
                if let Some(r) = REFUSED.iter().find(|r| contains_in_order(&words, r)) {
                    found.insert(format!("{}: `{}` reads or hands out credentials; Hangar never runs it for a run", at(c), r.join(" ")));
                } else if !self.reviewed && !known_read_only(&words) {
                    found.insert(format!(
                        "{}: `{}` is not a known read-only command; if you checked that it cannot print a credential, add `reviewed: true` to the tool",
                        at(c),
                        words.join(" ")
                    ));
                }
                let workflow_run = contains_in_order(&words, &["workflow", "run"]);
                if let Some(w) = words.iter().skip(1).find(|w| WRITE_WORDS.contains(w)).copied().or(workflow_run.then_some("workflow run"))
                {
                    found.insert(format!(
                        "{}: `{w}` writes; anything that leaves goes through an action and a draft, never a Hangar-run tool",
                        at(c)
                    ));
                }
            }
            p.extend(found);
        }
        p
    }
}

fn contains_in_order(words: &[&str], seq: &[&str]) -> bool {
    let mut it = words.iter();
    seq.iter().all(|s| it.any(|w| w == s))
}

impl ParamSpec {
    fn kind(&self) -> Option<&str> {
        match self {
            ParamSpec::Kind(k) => Some(k),
            ParamSpec::Table(t) => t.kind.as_deref(),
        }
    }

    /// What is wrong with the type itself, if anything.
    fn problem(&self) -> Option<String> {
        match self {
            ParamSpec::Kind(k) if !KINDS.contains(&k.as_str()) => Some(format!("`{k}` is not one of {}", KINDS.join(", "))),
            ParamSpec::Table(t) => match (&t.kind, t.one_of.is_empty(), t.matches.is_empty()) {
                (None, true, _) => Some("needs `type` or `one_of`".into()),
                (Some(k), _, _) if !KINDS.contains(&k.as_str()) => Some(format!("`{k}` is not one of {}", KINDS.join(", "))),
                (Some(k), _, false) if k != "word" && k != "repo" => Some("`match` applies to `word` and `repo`".into()),
                _ => None,
            },
            ParamSpec::Kind(_) => None,
        }
    }

    /// The value as one argument, or why it is refused. Strict: a JSON integer
    /// or digits for `int`, a string for the rest.
    pub fn check(&self, value: &Value) -> Result<String, String> {
        if let ParamSpec::Table(t) = self
            && !t.one_of.is_empty()
        {
            let v = value.as_str().ok_or("must be one of the listed values")?;
            return if t.one_of.iter().any(|o| o == v) {
                Ok(v.to_string())
            } else {
                Err(format!("must be one of {}", t.one_of.join(", ")))
            };
        }
        let kind = self.kind().unwrap_or("text");
        let s = match (kind, value) {
            ("int", Value::Number(n)) => n.as_u64().map(|n| n.to_string()).ok_or("must be a whole number")?,
            (_, Value::String(s)) => s.clone(),
            _ => return Err(format!("must be a {kind}")),
        };
        let word = |w: &str| {
            !w.is_empty()
                && w.len() <= 128
                && !w.starts_with('-')
                && !w.chars().all(|c| c == '.')
                && w.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        };
        let ok = match kind {
            "int" => !s.is_empty() && s.len() <= 18 && s.chars().all(|c| c.is_ascii_digit()),
            "word" => word(&s),
            "repo" => s.split_once('/').is_some_and(|(o, r)| word(o) && word(r)),
            "text" => !s.is_empty() && s.len() <= 500 && !s.starts_with(['-', '@']) && s.chars().all(|c| (' '..='~').contains(&c)),
            _ => false,
        };
        if !ok {
            return Err(format!("is not a valid {kind}"));
        }
        if let ParamSpec::Table(t) = self
            && !t.matches.is_empty()
            && !t.matches.iter().any(|m| glob(m, &s))
        {
            return Err(format!("must match {}", t.matches.join(", ")));
        }
        Ok(s)
    }
}

/// `*` matches any run of characters.
fn glob(pattern: &str, text: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == text,
        Some((pre, rest)) => text.starts_with(pre) && (0..=text.len() - pre.len()).any(|i| glob(rest, &text[pre.len() + i..])),
    }
}

/// The program's arguments for a call, or why it is refused: every declared
/// parameter given, nothing else, each checked, rendered in one pass.
pub fn render(c: &ToolCommand, args: &serde_json::Map<String, Value>) -> Result<Vec<String>, String> {
    if let Some(k) = args.keys().find(|k| !c.params.contains_key(*k)) {
        return Err(format!("`{k}` is not a parameter of this command"));
    }
    let mut values: BTreeMap<&str, String> = BTreeMap::new();
    for (name, spec) in &c.params {
        let v = args.get(name).ok_or_else(|| format!("`{name}` is missing"))?;
        values.insert(name.as_str(), spec.check(v).map_err(|e| format!("`{name}` {e}"))?);
    }
    c.args.iter().map(|a| crate::spec::action::render_arg(a, &values)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool(yaml: &str) -> HangarTool {
        crate::yaml::from_str(yaml).expect("parses")
    }

    #[test]
    fn a_safe_tool_passes_and_renders_one_argument_per_value() {
        let t = tool(
            "name: gh\nrun_by: hangar\ncommands:\n  - id: pr_view\n    args: [pr, view, '{number}', --repo, '{repo}', '--json=title']\n    params: { repo: { type: repo, match: ['example/*'] }, number: int }\n",
        );
        assert!(t.validate().is_empty(), "{:?}", t.validate());
        assert_eq!(t.tool_name(&t.commands[0]), "gh_pr_view");
        let ok = render(&t.commands[0], json!({ "number": 4711, "repo": "example/lumen" }).as_object().expect("obj"));
        assert_eq!(ok.expect("renders"), ["pr", "view", "4711", "--repo", "example/lumen", "--json=title"]);
        for (bad, why) in [
            (json!({ "number": 1, "repo": "evil/x" }), "must match"),
            (json!({ "number": "1e5", "repo": "example/a" }), "valid int"),
            (json!({ "number": 1, "repo": "example/.." }), "valid repo"),
            (json!({ "number": 1, "repo": "example/a --web" }), "valid repo"),
            (json!({ "number": 1 }), "missing"),
            (json!({ "number": 1, "repo": "example/a", "extra": 1 }), "not a parameter"),
        ] {
            let e = render(&t.commands[0], bad.as_object().expect("obj")).expect_err("refused");
            assert!(e.contains(why), "{bad}: {e}");
        }
    }

    #[test]
    fn values_cannot_become_flags_code_files_or_writes() {
        let problems = |args: &str, params: &str| {
            tool(&format!("name: gh\nrun_by: hangar\ncommands:\n  - id: c\n    args: {args}\n    params: {params}\n")).validate()
        };
        let has = |p: Vec<String>, what: &str| assert!(p.iter().any(|m| m.contains(what)), "{what}: {p:?}");
        has(problems("['{x}', view]", "{ x: word }"), "first argument must be fixed");
        has(problems("[pr, 'pre{x}']", "{ x: word }"), "whole argument");
        has(problems("[pr, view, --jq, '{x}']", "{ x: text }"), "takes code or a file");
        has(problems("[pr, view, '--template={x}']", "{ x: text }"), "takes code or a file");
        has(problems("[api, 'repos/{x}']", "{ x: word }"), "whole argument");
        has(problems("[api, x]", "{}"), "credentials");
        has(problems("[auth, token]", "{}"), "credentials");
        has(problems("[pr, comment, '{x}']", "{ x: int }"), "writes");
        has(problems("[workflow, run, x]", "{}"), "writes");
        has(problems("[pr, view, '{x}']", "{}"), "not in `params`");
        has(problems("[pr, view]", "{ x: int }"), "not used");
        has(problems("[pr, view, '{x}']", "{ x: path }"), "not one of");
        assert!(
            crate::yaml::from_str::<HangarTool>("name: gh\nrun_by: hangar\ncommands: []\nallow: [x]\n").is_err(),
            "unknown fields are refused"
        );
        let t = tool("name: gh\nrun_by: hangar\ncommands:\n  - id: t\n    args: [search, '{q}']\n    params: { q: text }\n");
        let c = &t.commands[0];
        for bad in ["@/etc/passwd", "-x", "a\nb", "\u{1b}[31m"] {
            assert!(render(c, json!({ "q": bad }).as_object().expect("obj")).is_err(), "{bad:?}");
        }
        let e = tool(
            "name: x\nrun_by: hangar\nreviewed: true\ncommands:\n  - id: c\n    args: [list, '{k}']\n    params: { k: { one_of: [pods, services] } }\n",
        );
        assert!(e.validate().is_empty());
        assert!(render(&e.commands[0], json!({ "k": "secrets" }).as_object().expect("obj")).is_err());
        assert!(glob("a*c", "abbc") && !glob("a*c", "abd") && glob("*", ""));
    }

    #[test]
    fn only_known_read_only_commands_load_unless_reviewed() {
        // #40 Z4-F02: safe by construction, not a list of what is bad.
        let problems = |name: &str, extra: &str, args: &str| {
            tool(&format!("name: {name}\nrun_by: hangar\n{extra}commands:\n  - id: c\n    args: {args}\n")).validate()
        };
        for (name, args) in [
            ("git", "[remote, -v]"),
            ("git", "[config, --list]"),
            ("aws", "[configure, get, aws_access_key_id]"),
            ("az", "[account, get-access-token]"),
            ("gcloud", "[config, config-helper]"),
            ("docker", "[inspect, web]"),
            ("npm", "[config, list]"),
            ("stripe", "[config, --list]"),
            ("somecli", "[whoami]"),
            ("gh", "[pr, ready]"),
            ("git", "[-C, x, log]"),
        ] {
            let p = problems(name, "", args);
            assert!(!p.is_empty(), "{name} {args} loads");
            // Reviewing lifts the allowlist only, never a credential refusal or a write.
            let r = problems(name, "reviewed: true\n", args);
            assert_eq!(r.is_empty(), p.iter().all(|m| m.contains("not a known read-only")), "{name} {args}: {r:?}");
        }
        for (name, args) in [
            ("git", "[log, --oneline]"),
            ("git", "[diff, HEAD]"),
            ("gh", "[pr, view, --json, 'title,body']"),
            ("kubectl", "[get, pods, -o, wide]"),
            ("aws", "[s3, ls]"),
            ("docker", "[ps]"),
            ("npm", "[view, left-pad]"),
            ("uname", "[-sm]"),
            ("date", "[-u]"),
        ] {
            let p = problems(name, "", args);
            assert!(p.is_empty(), "{name} {args}: {p:?}");
        }
        let p = problems("somecli", "", "[whoami]").join("\n");
        assert!(p.contains("reviewed: true"), "{p}");
        // A cloud CLI's `list`/`show`/`describe` is no proof of reading only (#40 Z4-F02 review):
        // it needs the owner's review, and a credential command is refused even then.
        for (name, args) in [("aws", "[ec2, describe-instances]"), ("gcloud", "[compute, instances, list]"), ("az", "[vm, list]")] {
            assert!(problems(name, "", args).iter().any(|m| m.contains("reviewed: true")), "{name} {args}");
            assert!(problems(name, "reviewed: true\n", args).is_empty(), "{name} {args} once reviewed");
        }
        for (name, args) in [
            ("az", "[acr, credential, show]"),
            ("az", "[storage, account, keys, list]"),
            ("az", "[webapp, config, appsettings, list]"),
            ("gcloud", "[auth, print-access-token]"),
            ("aws", "[secretsmanager, get-secret-value]"),
            ("aws", "[ssm, get-parameter]"),
        ] {
            let p = problems(name, "reviewed: true\n", args);
            assert!(p.iter().any(|m| m.contains("reads or hands out credentials")), "{name} {args}: {p:?}");
        }
    }

    #[test]
    fn every_credential_command_is_refused_as_a_tool_command_too() {
        // #40 Z4-F02: the two lists must not drift apart, even with `reviewed: true`.
        for cmd in crate::secrets::CREDENTIAL_COMMANDS {
            let mut words = cmd.split(' ');
            let program = words.next().expect("a program");
            let args: Vec<&str> = words.collect();
            // A bare program (`security`, `op`) still needs a fixed first argument.
            let args = if args.is_empty() { vec!["x"] } else { args };
            let t =
                tool(&format!("name: {program}\nrun_by: hangar\nreviewed: true\ncommands:\n  - id: c\n    args: [{}]\n", args.join(", ")));
            let p = t.validate();
            assert!(p.iter().any(|m| m.contains("reads or hands out credentials")), "{cmd}: {p:?}");
        }
    }

    #[test]
    fn a_value_never_stands_where_a_subcommand_or_resource_goes() {
        // #40 OUT-F14
        let problems = |program: &str, args: &str, params: &str| {
            tool(&format!("name: {program}\nrun_by: hangar\ncommands:\n  - id: c\n    args: {args}\n    params: {params}\n")).validate()
        };
        let has = |p: Vec<String>, what: &str| assert!(p.iter().any(|m| m.contains(what)), "{what}: {p:?}");
        let free = "stands where a subcommand or resource goes";
        has(problems("gh", "[pr, '{verb}', '{n}']", "{ verb: word, n: int }"), free);
        has(problems("kubectl", "[get, '{resource}']", "{ resource: word }"), free);
        has(problems("gh", "[search, '{q}']", "{ q: text }"), free);
        has(problems("gh", "[pr, '{verb}']", "{ verb: { type: word, match: ['v*'] } }"), free);
        // The first argument, and one after a bare flag (which may take no value: `--paginate`).
        has(problems("gh", "['{verb}', status]", "{ verb: word }"), free);
        has(problems("gh", "[pr, --paginate, '{verb}']", "{ verb: word }"), "write `--paginate={verb}`");
        // Listed values are each checked like literal words.
        has(problems("gh", "[pr, '{verb}', '{n}']", "{ verb: { one_of: [view, merge] }, n: int }"), "`merge` writes");
        has(problems("kubectl", "[get, secrets]", "{}"), "reads or hands out credentials");
        has(problems("kubectl", "[get, '{resource}']", "{ resource: { one_of: [pods, secrets] } }"), "reads or hands out credentials");
        has(problems("kubectl", "[get, '{resource}']", "{ resource: { one_of: ['-o', pods] } }"), "may not start with `-`");
        let many = (0..300).map(|n| format!("v{n}")).collect::<Vec<_>>().join(", ");
        has(problems("kubectl", "[get, '{resource}']", &format!("{{ resource: {{ one_of: [{many}] }} }}")), "too many values");
        // What is safe stays allowed: a flag's value, numbers, repositories, safe listed values.
        for (program, args, params) in [
            ("gh", "[pr, list, '--state={s}']", "{ s: word }"),
            ("gh", "[pr, list, --limit, '{n}']", "{ n: int }"),
            ("gh", "[pr, list, '--author={a}']", "{ a: text }"),
            ("gh", "[pr, view, '{n}', --repo, '{r}']", "{ n: int, r: repo }"),
            ("gh", "[repo, view, '{r}']", "{ r: repo }"),
            ("kubectl", "[get, '{resource}']", "{ resource: { one_of: [pods, services] } }"),
        ] {
            let p = problems(program, args, params);
            assert!(p.is_empty(), "{args}: {p:?}");
        }
    }

    #[test]
    fn a_malformed_tool_lists_every_problem() {
        let joined = |yaml: &str| tool(yaml).validate().join("\n");
        let p = joined("name: 'g h'\nrun_by: hangar\nenv: ['A-B', '']\ncommands: []\n");
        for want in ["is not a program name", "env `A-B` is not a variable name", "env `` is not", "needs at least one command"] {
            assert!(p.contains(want), "{want}: {p}");
        }
        let long = "x".repeat(70);
        let p = joined(&format!(
            "name: gh\nrun_by: hangar\ncommands:\n  - {{ id: Pr-View, args: [pr] }}\n  - {{ id: v, args: [] }}\n  - {{ id: v, args: [pr] }}\n  - {{ id: {long}, args: [pr] }}\n  - {{ id: t, args: [pr, '{{n}}'], params: {{ n: {{ match: ['a*'] }} }} }}\n"
        ));
        for want in
            ["`id` must be lowercase", "`args` is empty", "`gh_v` is too long or not unique", "is too long", "needs `type` or `one_of`"]
        {
            assert!(p.contains(want), "{want}: {p}");
        }
    }

    #[test]
    fn each_parameter_type_takes_only_its_own_values() {
        let p = |yaml: &str| -> ParamSpec { crate::yaml::from_str(yaml).expect("parses") };
        let state = p("{ one_of: [open, closed] }");
        assert_eq!(state.check(&json!("open")), Ok("open".into()));
        assert!(state.check(&json!("merged")).is_err() && state.check(&json!(1)).is_err());
        let int = p("int");
        assert_eq!(int.check(&json!(42)), Ok("42".into()));
        assert_eq!(int.check(&json!("42")), Ok("42".into()), "digits as a string are fine");
        assert!(int.check(&json!(-1)).is_err() && int.check(&json!(true)).is_err() && int.check(&json!("4a")).is_err());
        assert!(p("word").check(&json!(7)).is_err(), "a word is a string");
        assert!(p("text").check(&json!("--force")).is_err() && p("text").check(&json!("@file")).is_err());
        assert_eq!(p("text").check(&json!("a title")), Ok("a title".into()));
        assert!(p("repo").check(&json!("a/b/c")).is_err() && p("repo").check(&json!("../b")).is_err());
        assert_eq!(p("nonsense").check(&json!("x")), Err("is not a valid nonsense".into()), "an unknown kind (a load error) never passes");
    }
}
