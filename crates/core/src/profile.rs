//! The owner's profile (#17): named values (an address, a name, a handle, a
//! list they post to) kept once in `profile.yaml` and referenced from
//! definitions as `{{profile.<key>}}`, instead of copied into each file.
//!
//! Rules that keep it safe:
//! - values are typed and checked at load; a value is one line, without `{`
//!   or `}` (it can never become a `{target}` placeholder or another
//!   reference), control or hidden characters, at most [`MAX_VALUE`] bytes;
//! - substitution is one pass over **parsed** strings, never raw file text, so
//!   a value can never change YAML structure or be expanded twice;
//! - a reference to a missing key, or of the wrong type where a type is
//!   required, is a load problem, never an empty string at run time;
//! - only definitions are filled in: events, agent output and anything else
//!   from outside never are (they never pass through here);
//! - secrets do not belong here: a key or value that looks like one is refused.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

/// The file, at the home's root.
pub const PROFILE_FILE: &str = "profile.yaml";
/// The longest value, in bytes.
pub const MAX_VALUE: usize = 1024;
/// The most keys a profile may hold.
pub const MAX_KEYS: usize = 64;

crate::str_enum! {
    /// What a profile value is, checked when it loads.
    pub enum ValueType {
        /// One line of plain text.
        Text => "text",
        /// One mail address (`names::parse_address`, fails closed).
        Email => "email",
        /// An `http(s)` link.
        Url => "url",
        /// A user name or id: letters, digits, `.`, `_`, `-`, never a leading `-`.
        Handle => "handle",
    }
}

/// One named value.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ProfileValue {
    pub value: String,
    #[serde(rename = "type")]
    pub ty: ValueType,
    pub description: String,
}

/// Every value, by key.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Profile {
    pub values: BTreeMap<String, ProfileValue>,
}

/// A value as written: `email: you@example.org` or `email: { value, type, description }`.
#[derive(Deserialize)]
#[serde(untagged)]
enum Written {
    Short(String),
    Long {
        value: String,
        #[serde(default, rename = "type")]
        ty: Option<String>,
        #[serde(default)]
        description: String,
    },
}

static REFERENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{\s*profile\.([A-Za-z0-9_]*)\s*\}\}").expect("the reference pattern"));

/// Whether a key is well formed.
pub fn valid_key(key: &str) -> bool {
    key.len() <= 64
        && key.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Check one value against its type. `Err` says why, in a sentence fragment.
pub fn check_value(key: &str, value: &str, ty: ValueType) -> Result<(), String> {
    if !valid_key(key) {
        return Err(format!("`{key}` is not a key: use lowercase letters, digits and _, starting with a letter"));
    }
    if crate::secrets::looks_secret(key) || looks_like_token(value) {
        return Err(format!(
            "`{key}` looks like a credential. A profile is read into prompts; give a credential to a Hangar-run tool instead"
        ));
    }
    if value.trim().is_empty() {
        return Err(format!("`{key}` is empty"));
    }
    if value.len() > MAX_VALUE {
        return Err(format!("`{key}` is longer than {MAX_VALUE} bytes"));
    }
    if value.contains(['{', '}']) {
        return Err(format!("`{key}` contains {{ or }}, which a value may not"));
    }
    if value
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'))
    {
        return Err(format!("`{key}` has a line break or a hidden character"));
    }
    // A value is read into prompts and run records: a link that carries a credential does not belong in one (#88 R07-F005).
    if let Some(why) = value.split_whitespace().find_map(crate::kindex::credential_in_link) {
        return Err(format!(
            "`{key}` has a link with {why}, which can carry a credential. A profile is read into prompts; use a link that needs none"
        ));
    }
    let ok = match ty {
        ValueType::Text => true,
        ValueType::Email => crate::names::parse_address(value).is_some_and(|a| a == value.trim().to_ascii_lowercase()),
        ValueType::Url => crate::outside::WebUrl::parse(value.trim()).is_some(),
        ValueType::Handle => !value.starts_with('-') && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')),
    };
    if ok {
        Ok(())
    } else {
        Err(format!(
            "`{key}` must be {}: `{value}` is not",
            match ty {
                ValueType::Text => "text",
                ValueType::Email => "one plain address",
                ValueType::Url => "an http(s) link",
                ValueType::Handle => "a handle (letters, digits, ., _ and -; not starting with -)",
            }
        ))
    }
}

/// A value shaped like an API token: long, no spaces, mixing letters and digits,
/// or one of the well-known token prefixes.
fn looks_like_token(v: &str) -> bool {
    let v = v.trim();
    const PREFIXES: &[&str] = &["ghp_", "gho_", "ghs_", "github_pat_", "sk-", "xoxb-", "xoxp-", "AKIA", "AIza", "glpat-"];
    if PREFIXES.iter().any(|p| v.starts_with(p)) {
        return true;
    }
    v.len() >= 32
        && !v.contains([' ', '@', '/', '.'])
        && v.chars().any(|c| c.is_ascii_digit())
        && v.chars().any(|c| c.is_ascii_alphabetic())
}

impl Profile {
    /// Parse `profile.yaml`. Values that do not check are left out, each with
    /// a problem; the rest load.
    pub fn parse(text: &str) -> (Profile, Vec<String>) {
        let mut problems = Vec::new();
        let raw: BTreeMap<String, Written> = match crate::yaml::from_str::<Option<BTreeMap<String, Written>>>(text) {
            Ok(m) => m.unwrap_or_default(),
            Err(e) => return (Profile::default(), vec![e.to_string()]),
        };
        if raw.len() > MAX_KEYS {
            problems.push(format!("it has {} values; at most {MAX_KEYS}", raw.len()));
        }
        let mut values = BTreeMap::new();
        for (key, w) in raw.into_iter().take(MAX_KEYS) {
            let (value, ty, description) = match w {
                Written::Short(v) => (v, None, String::new()),
                Written::Long { value, ty, description } => (value, ty, description),
            };
            let ty = match ty.as_deref().map(str::parse::<ValueType>) {
                None => ValueType::Text,
                Some(Ok(t)) => t,
                Some(Err(_)) => {
                    problems.push(format!("`{key}`: type must be text, email, url or handle"));
                    continue;
                }
            };
            let value = value.trim().to_string();
            match check_value(&key, &value, ty) {
                Ok(()) => {
                    values.insert(key, ProfileValue { value, ty, description: description.trim().to_string() });
                }
                Err(why) => problems.push(why),
            }
        }
        (Profile { values }, problems)
    }

    /// The keys a text refers to, in order, with repeats.
    pub fn references(text: &str) -> Vec<String> {
        REFERENCE.captures_iter(text).map(|c| c[1].to_string()).collect()
    }

    /// Fill in every reference in one string, in one pass. `need`: the type
    /// every value must have here (`None`: any). `Err` lists each problem.
    pub fn fill(&self, text: &str, need: Option<ValueType>) -> Result<String, Vec<String>> {
        if !text.contains("{{") {
            return Ok(text.to_string());
        }
        let mut problems = Vec::new();
        let out = REFERENCE.replace_all(text, |c: &regex::Captures<'_>| match self.values.get(&c[1]) {
            Some(v) if need.is_none_or(|t| t == v.ty) => v.value.clone(),
            Some(v) => {
                problems.push(format!("{{{{profile.{}}}}} is {}, where {} is needed", &c[1], v.ty, need.map_or("", |t| t.as_str())));
                c[0].to_string()
            }
            None => {
                problems.push(format!("{{{{profile.{}}}}} is not in {PROFILE_FILE}", &c[1]));
                c[0].to_string()
            }
        });
        if problems.is_empty() { Ok(out.into_owned()) } else { Err(problems) }
    }

    /// Fill in a program's arguments. A whole argument that is one reference
    /// must not become a value starting with `-` (it would be read as a flag).
    pub fn fill_args(&self, args: &[String]) -> Result<Vec<String>, Vec<String>> {
        let mut problems = Vec::new();
        let mut out = Vec::new();
        for a in args {
            match self.fill(a, None) {
                Ok(v) if v.starts_with('-') && !a.starts_with('-') => {
                    problems.push(format!("the argument `{a}` would start with -, which reads as a flag"));
                }
                Ok(v) => out.push(v),
                Err(p) => problems.extend(p),
            }
        }
        if problems.is_empty() { Ok(out) } else { Err(problems) }
    }
}

/// One place a definition refers to a profile value, for "used by".
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Use {
    /// The file, relative to the home.
    pub file: String,
    /// The definition (`automation:release-vote`, `action:dev-list-reply`, `skill:x`, `guideline:y`).
    pub owner: String,
    /// Which field.
    pub field: String,
}

/// Problems and uses found while filling one definition.
struct Filler<'a> {
    profile: &'a Profile,
    file: String,
    owner: String,
    problems: Vec<String>,
    uses: Vec<Use>,
}

impl Filler<'_> {
    /// Record which keys a field refers to (deduplicated once all are in).
    fn note(&mut self, field: &str, text: &str) {
        for key in Profile::references(text) {
            self.uses.push(Use { file: self.file.clone(), owner: self.owner.clone(), field: format!("{key}\u{1}{field}") });
        }
    }

    /// Fill one owner-written text field.
    fn text(&mut self, field: &str, text: &mut String, need: Option<ValueType>) {
        self.note(field, text);
        match self.profile.fill(text, need) {
            Ok(v) => *text = v,
            Err(p) => self.problems.extend(p.into_iter().map(|m| format!("{field}: {m}"))),
        }
    }

    /// Fill a program's arguments.
    fn args(&mut self, field: &str, args: &mut Vec<String>) {
        for a in args.iter() {
            self.note(field, a);
        }
        match self.profile.fill_args(args) {
            Ok(v) => *args = v,
            Err(p) => self.problems.extend(p.into_iter().map(|m| format!("{field}: {m}"))),
        }
    }

    /// A field where profile values are not allowed.
    fn refuse(&mut self, field: &str, text: &str) {
        if !Profile::references(text).is_empty() {
            self.problems.push(format!("{field}: profile values are not allowed here"));
        }
    }

    fn doc(&mut self, d: &mut crate::spec::Doc) {
        self.text("name", &mut d.name, None);
        self.text("description", &mut d.description, None);
        self.text("body", &mut d.body, None);
    }
}

/// Load `profile.yaml` into the registry and fill every owner-written field
/// that may hold a reference; anything else that names one is a problem. A
/// definition that fails to fill keeps its text as written and gets the
/// problem, which blocks the runs it is part of.
pub(crate) fn apply(reg: &mut crate::registry::Registry) {
    use crate::registry::Problem;
    use crate::spec::automation::{EventSourceSpec, ExecutorSpec, LifecycleSpec, TriggerSpec};
    let path = reg.layout.root().join(PROFILE_FILE);
    let (profile, problems) = match std::fs::read_to_string(&path) {
        Ok(text) => Profile::parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Profile::default(), vec![]),
        Err(e) => (Profile::default(), vec![e.to_string()]),
    };
    for message in problems {
        reg.problems.push(Problem { file: PROFILE_FILE.into(), kind: Some("profile"), id: None, message });
    }
    let mut uses: Vec<Use> = Vec::new();
    let mut found: Vec<Problem> = Vec::new();
    let root = reg.layout.root().to_path_buf();
    let rel = |p: &std::path::Path| p.strip_prefix(&root).unwrap_or(p).to_string_lossy().into_owned();
    let mut broken_docs: BTreeMap<String, String> = BTreeMap::new();
    let finish = |f: Filler<'_>, kind: &'static str, id: &str, found: &mut Vec<Problem>, uses: &mut Vec<Use>| {
        let failed = !f.problems.is_empty();
        for message in f.problems {
            found.push(Problem { file: f.file.clone(), kind: Some(kind), id: Some(id.to_string()), message });
        }
        uses.extend(f.uses);
        failed
    };

    for (kind, docs) in [("skill", &mut reg.skills), ("guideline", &mut reg.guidelines)] {
        for (id, d) in docs.iter_mut() {
            let mut f = Filler { profile: &profile, file: rel(&d.path), owner: format!("{kind}:{id}"), problems: vec![], uses: vec![] };
            f.doc(d);
            if finish(f, kind, id, &mut found, &mut uses) {
                broken_docs.insert(format!("{kind}:{id}"), rel(&d.path));
            }
        }
    }

    let mut broken_actions: BTreeMap<String, ()> = BTreeMap::new();
    let actions_file = rel(&reg.layout.actions());
    for (id, a) in reg.actions.iter_mut() {
        let mut f = Filler { profile: &profile, file: actions_file.clone(), owner: format!("action:{id}"), problems: vec![], uses: vec![] };
        f.text("name", &mut a.name, None);
        f.text("description", &mut a.description, None);
        match &mut a.kind {
            crate::spec::action::ActionKind::Command { command, .. } => f.args("command", command),
            crate::spec::action::ActionKind::Agent { instructions, .. } => f.text("instructions", instructions, None),
            crate::spec::action::ActionKind::Manual | crate::spec::action::ActionKind::Page { .. } => {}
        }
        if let Some(c) = &mut a.contract {
            for t in c.to.iter_mut() {
                f.text("contract.to", t, Some(ValueType::Email));
            }
            for t in c.must_contain.iter_mut() {
                f.text("contract.must_contain", t, None);
            }
            for t in c.must_not_contain.iter_mut() {
                f.text("contract.must_not_contain", t, None);
            }
            let rest: Vec<String> = c.targets.iter().chain(c.links.iter().flatten()).chain(c.only_for.iter()).cloned().collect();
            for t in rest {
                f.refuse("contract (targets, links, only_for)", &t);
            }
        }
        if finish(f, "action", id, &mut found, &mut uses) {
            broken_actions.insert(id.clone(), ());
        }
    }

    for (id, a) in reg.automations.iter_mut() {
        let file = rel(&a.dir.join(crate::layout::AUTOMATION_FILE));
        let mut f = Filler { profile: &profile, file: file.clone(), owner: format!("automation:{id}"), problems: vec![], uses: vec![] };
        let s = &mut a.spec;
        f.text("description", &mut s.description, None);
        for (i, step) in s.steps.iter_mut().enumerate() {
            f.text(&format!("steps[{}]", i + 1), &mut step.title, None);
            f.text(&format!("steps[{}]", i + 1), &mut step.instructions, None);
        }
        for (i, r) in s.on_finding.iter_mut().enumerate() {
            f.text(&format!("on_finding[{}]", i + 1), &mut r.when, None);
            f.text(&format!("on_finding[{}]", i + 1), &mut r.then, None);
        }
        if let Some(LifecycleSpec::Case(l)) = &mut s.lifecycle {
            f.text("lifecycle.case", &mut l.case, None);
            f.text("lifecycle.done_when", &mut l.done_when, None);
        }
        if let TriggerSpec::Event { source: EventSourceSpec::Command { command, .. }, .. } = &mut s.trigger {
            f.args("event source", command);
        }
        if let Some(ExecutorSpec::Command { command }) = &mut s.executor {
            f.args("executor", command);
        }
        for (i, h) in s.health.iter_mut().enumerate() {
            f.args(&format!("health[{}]", i + 1), &mut h.command);
        }
        for t in s.capabilities.tools.iter_mut() {
            if let crate::spec::automation::ToolSpec::Hangar(tool) = t {
                for c in tool.commands.iter_mut() {
                    f.args(&format!("tool {} · {}", tool.name, c.id), &mut c.args);
                    f.text(&format!("tool {} · {}", tool.name, c.id), &mut c.description, None);
                }
            }
        }
        if let Some(rb) = &mut a.runbook {
            f.text("runbook", rb, None);
        }
        for (did, d) in a.local_skills.iter_mut().chain(a.local_guidelines.iter_mut()) {
            let mut g = Filler { profile: &profile, file: rel(&d.path), owner: format!("automation:{id}"), problems: vec![], uses: vec![] };
            g.doc(d);
            f.problems.extend(g.problems.into_iter().map(|m| format!("{did}: {m}")));
            f.uses.extend(g.uses);
        }
        // Anything else that still names a profile value is in a field that
        // does not take one (its name, inputs, match patterns, paths, hosts…).
        if f.problems.is_empty() && serde_json::to_string(&a.spec).is_ok_and(|j| j.contains("{{profile.") || j.contains("{{ profile.")) {
            f.problems.push("a profile value is used in a field that does not take one (it works in description, steps, on_finding, lifecycle, commands and tool arguments)".into());
        }
        // Linked global skills and guidelines that could not be filled.
        for sid in &a.spec.skills {
            if let Some(file) = broken_docs.get(&format!("skill:{sid}")) {
                f.problems.push(format!("its skill `{sid}` refers to a profile value that is missing or wrong ({file})"));
            }
        }
        for gid in &a.spec.guidelines {
            if let Some(file) = broken_docs.get(&format!("guideline:{gid}")) {
                f.problems.push(format!("its guideline `{gid}` refers to a profile value that is missing or wrong ({file})"));
            }
        }
        for aid in a.spec.permissions.actions.keys() {
            if broken_actions.contains_key(aid) {
                f.problems.push(format!("its action `{aid}` refers to a profile value that is missing or wrong (actions.yaml)"));
            }
        }
        finish(f, "automation", id, &mut found, &mut uses);
    }
    // Knowledge packs and connectors take no profile values.
    for (id, k) in &reg.knowledge {
        if serde_json::to_string(&k.spec).is_ok_and(|j| j.contains("{{profile.")) {
            found.push(Problem {
                file: rel(&k.dir.join(crate::layout::KNOWLEDGE_FILE)),
                kind: Some("knowledge"),
                id: Some(id.clone()),
                message: "profile values are not allowed in a knowledge pack".into(),
            });
        }
    }
    reg.problems.extend(found);
    let mut by_key: BTreeMap<String, Vec<Use>> = BTreeMap::new();
    for u in uses {
        let (key, field) = u.field.split_once('\u{1}').map(|(k, f)| (k.to_string(), f.to_string())).unwrap_or_default();
        let u = Use { field, ..u };
        let list = by_key.entry(key).or_default();
        if !list.contains(&u) {
            list.push(u);
        }
    }
    reg.profile = profile;
    reg.profile_uses = by_key;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> Profile {
        let (p, problems) = Profile::parse(
            "email: { value: you@example.org, type: email, description: The address I send from }\nname: Sam Example\nproject_id: { value: samexample, type: handle }\nhome: { value: 'https://example.org', type: url }\ndash: -rf\n",
        );
        assert!(problems.is_empty(), "{problems:?}");
        p
    }

    #[test]
    fn values_load_typed_and_fill_in_one_pass() {
        let p = profile();
        assert_eq!(p.values["email"].ty, ValueType::Email);
        assert_eq!(p.values["name"].ty, ValueType::Text, "the default");
        assert_eq!(p.values["email"].description, "The address I send from");
        assert_eq!(
            p.fill("Sign as {{profile.name}} <{{ profile.email }}>.", None).expect("filled"),
            "Sign as Sam Example <you@example.org>."
        );
        assert_eq!(p.fill("no references", None).expect("same"), "no references");
        assert_eq!(p.fill("{{other.x}} and {{profile}}", None).expect("not ours"), "{{other.x}} and {{profile}}");
        assert_eq!(Profile::references("{{profile.a}} {{profile.b}} {{profile.a}}"), ["a", "b", "a"]);
    }

    #[test]
    fn a_missing_key_or_a_wrong_type_is_a_problem_never_empty() {
        let p = profile();
        let err = p.fill("to {{profile.nope}}", None).expect_err("missing");
        assert_eq!(err, ["{{profile.nope}} is not in profile.yaml"]);
        let err = p.fill("{{profile.name}}", Some(ValueType::Email)).expect_err("text where an email is needed");
        assert!(err[0].contains("is text, where email is needed"), "{err:?}");
        assert_eq!(p.fill("{{profile.email}}", Some(ValueType::Email)).expect("an email"), "you@example.org");
    }

    #[test]
    fn a_whole_argument_never_becomes_a_flag() {
        let p = profile();
        assert_eq!(
            p.fill_args(&["--ignore-from".into(), "{{profile.project_id}}".into(), "--to={{profile.email}}".into()]).expect("args"),
            ["--ignore-from", "samexample", "--to=you@example.org"]
        );
        assert!(p.fill_args(&["{{profile.dash}}".into()]).expect_err("a flag")[0].contains("would start with -"));
        assert!(p.fill_args(&["{{profile.gone}}".into()]).is_err());
    }

    #[test]
    fn bad_values_are_refused_with_the_reason_and_the_rest_load() {
        let (p, problems) = Profile::parse(
            "ok: fine\nBad: x\nbraces: '{target}'\nmail: { value: not an address, type: email }\nlink: { value: 'javascript:x', type: url }\nhandle: { value: -x, type: handle }\ngithub_token: abc\ngh: ghp_0123456789abcdef\nodd: { value: x, type: number }\nempty: ''\nhidden: \"a\\u202eb\"\n",
        );
        assert_eq!(p.values.keys().collect::<Vec<_>>(), ["ok"]);
        for needle in [
            "`Bad` is not a key",
            "{ or }",
            "one plain address",
            "http(s) link",
            "a handle",
            "`github_token` looks like a credential",
            "`gh` looks like a credential",
            "type must be",
            "`empty` is empty",
            "hidden character",
        ] {
            assert!(problems.iter().any(|p| p.contains(needle)), "{needle}: {problems:?}");
        }
        let (_, problems) = Profile::parse("[1, 2]");
        assert_eq!(problems.len(), 1, "not a mapping");
        let (p, problems) = Profile::parse("");
        assert!(p.values.is_empty() && problems.is_empty(), "an empty file is an empty profile");
        let long = format!("k: {}\n", "a ".repeat(600));
        assert!(Profile::parse(&long).1[0].contains("longer than"));
        let many: String = (0..70).map(|i| format!("k{i}: v\n")).collect();
        let (p, problems) = Profile::parse(&many);
        assert!(p.values.len() == MAX_KEYS && problems[0].contains("at most 64"), "{problems:?}");
        assert!(check_value("x", "AKIAIOSFODNN7EXAMPLE", ValueType::Text).is_err());
        assert!(check_value("x", "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6", ValueType::Text).is_err(), "a long token-like value");
        assert!(check_value("x", "Sam Example, Lumen maintainer since 2021", ValueType::Text).is_ok());
    }

    fn write(root: &std::path::Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    #[test]
    fn a_home_is_filled_at_load_and_every_use_is_listed() {
        let t = tempfile::tempdir().expect("tempdir");
        let r = t.path();
        write(
            r,
            "profile.yaml",
            "email: { value: you@example.org, type: email }\nname: Sam Example\nproject_id: { value: samexample, type: handle }\ndev_list: { value: dev@example.org, type: email }\n",
        );
        write(r, "skills/sign/SKILL.md", "---\nname: Sign\ndescription: Sign as {{profile.name}}.\n---\nEnd with {{profile.name}}.\n");
        write(r, "guidelines/voice.md", "# Voice\n\nWrite as {{profile.name}}.\n");
        write(
            r,
            "actions.yaml",
            "reply:\n  name: Reply to {{profile.dev_list}}\n  type: agent\n  connector: mail\n  send: mcp__mail__send\n  instructions: Send from {{profile.email}}.\n  contract: { to: ['{{profile.dev_list}}'], must_not_contain: ['{{profile.project_id}}-secret'] }\nlog:\n  name: Log\n  type: command\n  command: [echo, '--from={{profile.email}}', '{target}']\n",
        );
        write(r, "connectors.yaml", "mail:\n  name: Mail\n  levels: { write: [mcp__mail__send] }\n");
        write(
            r,
            "automations/vote/automation.yaml",
            "name: Vote\ndescription: Votes on {{profile.dev_list}}.\nskills: [sign]\nguidelines: [voice]\nsteps:\n  - { title: Read, instructions: 'Skip mail from {{profile.email}}.' }\non_finding:\n  - { when: a problem, then: 'tell {{profile.name}}' }\ntrigger: { type: event, source: { type: command, command: [cat, --ignore-from, '{{profile.project_id}}'] } }\nhealth:\n  - { name: ok, command: [echo, '{{profile.project_id}}'] }\nlifecycle: { case: 'a thread on {{profile.dev_list}}', done_when: 'the result' }\npermissions: { reply: approve }\n",
        );
        write(r, "automations/vote/guidelines/local.md", "# Local\n\nCc nobody but {{profile.email}}.\n");
        let reg = crate::registry::Registry::load(r);
        assert!(reg.problems.is_empty(), "{:#?}", reg.problems);
        let a = &reg.automations["vote"].spec;
        assert_eq!(a.description, "Votes on dev@example.org.");
        assert_eq!(a.steps[0].instructions, "Skip mail from you@example.org.");
        assert_eq!(a.on_finding[0].then, "tell Sam Example");
        let crate::spec::automation::TriggerSpec::Event {
            source: crate::spec::automation::EventSourceSpec::Command { command, .. }, ..
        } = &a.trigger
        else {
            panic!("event")
        };
        assert_eq!(command, &["cat", "--ignore-from", "samexample"]);
        assert_eq!(a.health[0].command, ["echo", "samexample"]);
        assert_eq!(reg.skills["sign"].description, "Sign as Sam Example.");
        assert_eq!(reg.skills["sign"].body.trim(), "End with Sam Example.");
        assert!(reg.guidelines["voice"].body.trim().ends_with("Write as Sam Example."));
        assert!(reg.automations["vote"].local_guidelines["local"].body.contains("you@example.org"));
        let reply = &reg.actions["reply"];
        assert_eq!(reply.contract.as_ref().map(|c| c.to.clone()), Some(vec!["dev@example.org".to_string()]));
        assert_eq!(reply.contract.as_ref().map(|c| c.must_not_contain[0].clone()).as_deref(), Some("samexample-secret"));
        let crate::spec::action::ActionKind::Command { command, .. } = &reg.actions["log"].kind else { panic!("command") };
        assert_eq!(command, &["echo", "--from=you@example.org", "{target}"], "a placeholder stays for the draft");
        // The raw file is unchanged: editors keep working on what the owner wrote.
        assert!(std::fs::read_to_string(r.join("automations/vote/automation.yaml")).expect("read").contains("{{profile.dev_list}}"));
        let uses = |k: &str| {
            reg.profile_uses.get(k).map(|u| u.iter().map(|u| format!("{} {}", u.owner, u.field)).collect::<Vec<_>>()).unwrap_or_default()
        };
        assert_eq!(
            uses("project_id"),
            ["action:reply contract.must_not_contain", "automation:vote event source", "automation:vote health[1]"]
        );
        assert!(
            uses("name").contains(&"skill:sign description".to_string()) && uses("name").contains(&"guideline:voice body".to_string()),
            "{:?}",
            uses("name")
        );
        assert!(uses("email").contains(&"automation:vote body".to_string()), "a local guideline: {:?}", uses("email"));
    }

    #[test]
    fn missing_or_misplaced_values_are_problems_where_they_are_used() {
        let t = tempfile::tempdir().expect("tempdir");
        let r = t.path();
        write(r, "profile.yaml", "name: Sam Example\ndash: { value: '-x', type: text }\nbad: { value: x, type: email }\n");
        write(r, "skills/sign/SKILL.md", "---\nname: Sign\ndescription: d\n---\n{{profile.signature}}\n");
        write(r, "guidelines/voice.md", "# Voice\n\n{{profile.tone}}\n");
        write(
            r,
            "actions.yaml",
            "reply:\n  name: Reply\n  type: manual\n  contract: { to: ['{{profile.name}}'], targets: ['{{profile.name}}'] }\n",
        );
        write(
            r,
            "automations/a/automation.yaml",
            "name: A\nskills: [sign]\nguidelines: [voice]\npermissions: { reply: approve }\nsteps: [{ title: '{{profile.missing}}' }]\n",
        );
        write(
            r,
            "automations/b/automation.yaml",
            "name: '{{profile.name}}'\ntrigger: { type: event, source: { type: command, command: [cat, '{{profile.dash}}'] } }\n",
        );
        write(
            r,
            "knowledge/k/knowledge.yaml",
            "name: K\npurpose: p\nsources: [{ type: url, url: 'https://example.org/{{profile.name}}' }]\n",
        );
        let reg = crate::registry::Registry::load(r);
        let has = |kind: &str, needle: &str| reg.problems.iter().any(|p| p.kind == Some(kind) && p.message.contains(needle));
        assert!(has("profile", "one plain address"), "{:#?}", reg.problems);
        assert!(has("skill", "{{profile.signature}} is not in profile.yaml"));
        assert!(has("guideline", "{{profile.tone}} is not in profile.yaml"));
        assert!(has("action", "contract.to: {{profile.name}} is text, where email is needed"));
        assert!(has("action", "contract (targets, links, only_for): profile values are not allowed here"));
        assert!(has("automation", "steps[1]: {{profile.missing}} is not in profile.yaml"));
        assert!(has("automation", "its skill `sign` refers to a profile value"));
        assert!(has("automation", "its guideline `voice` refers to a profile value"));
        assert!(has("automation", "its action `reply` refers to a profile value"));
        assert!(has("automation", "would start with -"));
        assert!(has("knowledge", "not allowed in a knowledge pack"));
        let b: Vec<_> = reg.problems_for("automation", "b").iter().map(|p| p.message.clone()).collect();
        assert_eq!(b.len(), 1, "one problem at a time: {b:?}");
        write(r, "automations/b/automation.yaml", "name: '{{profile.name}}'\n");
        let reg = crate::registry::Registry::load(r);
        assert!(
            reg.problems_for("automation", "b").iter().any(|p| p.message.contains("a field that does not take one")),
            "{:#?}",
            reg.problems
        );
    }

    #[test]
    fn a_home_without_a_profile_loads_and_a_broken_one_is_a_home_problem() {
        let t = tempfile::tempdir().expect("tempdir");
        let r = t.path();
        write(r, "automations/a/automation.yaml", "name: A\n");
        let reg = crate::registry::Registry::load(r);
        assert!(reg.problems.is_empty() && reg.profile.values.is_empty());
        let before = crate::registry::fingerprint(r);
        write(r, "profile.yaml", "name: [unclosed\n");
        assert_ne!(crate::registry::fingerprint(r), before, "editing profile.yaml reloads");
        let reg = crate::registry::Registry::load(r);
        assert_eq!(reg.problems.iter().filter(|p| p.kind == Some("profile")).count(), 1, "{:#?}", reg.problems);
        std::fs::create_dir_all(r.join("profile.yaml.d")).expect("dir");
    }

    #[test]
    fn a_value_with_a_link_that_carries_a_credential_is_refused() {
        // A profile value is read into prompts and run records (#88 R07-F005).
        for (ty, v) in [
            (ValueType::Url, "https://cal.example/feed.ics?token=abc123"),
            (ValueType::Url, "https://cal.example/feed.ics?x=1&api_key=abc"),
            (ValueType::Text, "my feed is https://cal.example/feed.ics?sig=abc123 today"),
            (ValueType::Text, "clone https://bot:pw@git.example.com/wiki"),
        ] {
            assert!(check_value("feed", v, ty).is_err_and(|e| e.contains("credential")), "{v}");
        }
        assert!(check_value("feed", "https://cal.example/feed.ics?month=12", ValueType::Url).is_ok());
        assert!(check_value("feed", "see https://cal.example/docs for mail me@example.org", ValueType::Text).is_ok());
    }
}
