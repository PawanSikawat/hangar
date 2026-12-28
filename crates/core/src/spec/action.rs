//! `actions.yaml`: outward actions a draft can carry out once approved.
//!
//! Automations never send anything themselves. They propose drafts naming an
//! action; the automation's `permissions` decide whether the draft runs at once,
//! waits for approval, or is refused. The action itself is deterministic: either
//! you do it by hand (`manual`), or a program runs with the approved text.
//!
//! ```yaml
//! github-comment:
//!   name: Comment on a GitHub PR
//!   type: command
//!   command: [gh, pr, comment, "{target}", --body-file, "-"]
//!   stdin: body
//! dev-list-email:
//!   name: Email to the dev list
//!   type: manual
//! dev-list-reply:
//!   name: Reply on the dev list
//!   type: agent                 # delivered by Claude Code with one connector tool
//!   connector: gmail
//!   find: [mcp__gmail__search_threads]   # read-only tools to find where it goes
//!   send: mcp__gmail__reply             # the one tool that sends
//!   draft: mcp__gmail__create_draft     # optional: "Create draft" instead of sending
//!   undo_secs: 60
//!   destination: [channel_id]   # no address: the target is this field's exact value
//!   never_remote: true          # optional: never offered in Telegram or Slack (#43)
//!   never_auto: true            # optional: never offered as an autopilot (#44)
//!   review_alone: true          # optional: never decided in a batch (#45)
//!   contract:                   # optional, on any kind: see `crate::contract`
//!     to: [dev@example.org]
//!     links: [github.com]
//! weekly-notes:
//!   name: Weekly notes in Notion
//!   type: page                  # kept as a page in Notion or Confluence (#90)
//!   provider: notion
//!   connector: notion
//!   undo_secs: 60
//!   contract:
//!     parents: [1f2e3d4c5b6a47989a0b1c2d3e4f5a6b]   # new pages directly under these only
//! ```
//!
//! Command arguments may use `{target}`, `{subject}`, `{body}`, `{run_id}` and
//! `{draft_id}`; each placeholder becomes exactly one argument value (no shell).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The whole `actions.yaml` file.
pub type ActionsFile = BTreeMap<String, ActionSpec>;

/// Placeholders a command action may use.
pub const PLACEHOLDERS: &[&str] = &["target", "subject", "body", "run_id", "draft_id"];

/// The most bytes of a draft's `{target}` or `{subject}` that go on a command line (#88 T11-F003): other programs of the
/// owner can read a command line, so only a short value goes there; a longer one is put on stdin (`stdin:`).
pub const MAX_ARGV_VALUE: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Machine-checked limits on every draft for this action
    /// ([`crate::contract`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<crate::contract::ContractSpec>,
    /// Never offered in Telegram or Slack (#43): every draft for this action
    /// is decided in the Inbox, whatever the owner enabled there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub never_remote: bool,
    /// Never offered as an autopilot (#44), and a draft of it never goes out on
    /// an `autopilot:` entry. A plain `auto` policy the owner wrote by hand is
    /// the owner's own decision and is not touched.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub never_auto: bool,
    /// Never decided as part of a batch (#45): every draft for this action is
    /// opened and decided on its own page, whatever else is waiting.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub review_alone: bool,
    /// What Hangar may suggest for it (#14 slice 13).
    #[serde(default, skip_serializing_if = "crate::analyse::AnalyseSpec::is_empty")]
    pub analyse: crate::analyse::AnalyseSpec,
    #[serde(flatten)]
    pub kind: ActionKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ActionKind {
    /// You carry it out yourself; approving marks the draft as sent.
    Manual,
    /// A program carries it out.
    Command {
        command: Vec<String>,
        /// A draft field written to the program's stdin.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stdin: Option<DraftField>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_secs: Option<u64>,
    },
    /// Claude Code delivers it with one connector tool (a mail reply, a
    /// Slack message), after an undo window.
    Agent {
        /// The connector whose tools deliver it (named in `connectors.yaml`).
        connector: String,
        /// The one tool that sends. Leave it out for an outbox that can only
        /// draft (Claude Code refuses some send tools unattended).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        send: Option<String>,
        /// A tool that creates a draft instead; offered as "Create draft".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        draft: Option<String>,
        /// Read-only tools to find where it goes (the thread, the channel).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        find: Vec<String>,
        /// A read-only tool that reads a sent message back by the id the send
        /// returned, so Hangar can check the outbox sent exactly the approved
        /// text (some rewrite links).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        verify: Option<String>,
        /// Send the approved text as simple HTML in this field of the send
        /// tool (Gmail: `htmlBody`) instead of plain text. Hangar renders it
        /// (escaped, line breaks kept, nothing added). Gmail rewrites links in
        /// plain text; in HTML the text readers see stays as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        html: Option<String>,
        /// For a message that goes to no address (a Slack channel, an issue,
        /// a page): the send tool's field(s) that name the place. The draft's
        /// target is their exact value, and the approver lets the call name
        /// nothing else there (#40 OUT-F07).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        destination: Vec<String>,
        /// How to deliver, in words (plain text, which thread to reply in).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        instructions: String,
        /// Seconds between Send and delivery, during which Undo works.
        #[serde(default = "default_undo_secs")]
        undo_secs: u64,
    },
    /// A page in Notion or Confluence (#90): a draft creates one under a parent, replaces a page's text or
    /// appends to it, written by Hangar itself through the owner's connector once approved. Where it may write is
    /// the contract's `parents` and `pages`.
    Page {
        provider: crate::page::Provider,
        /// The connector whose tools read and write the pages (named in `connectors.yaml`).
        connector: String,
        /// Notion: the workspace, when the connector's sign-in covers several.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace: Option<String>,
        /// Confluence: the site (`<name>.atlassian.net`) every page is on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        site: Option<String>,
        /// Confluence: the numeric id of the space a new page goes in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        /// Confluence: publish a new page (`current`, the default, which cannot be taken back through the
        /// connector) or leave it as an unpublished `draft`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        publish: Option<crate::page::Publish>,
        /// Seconds between Send and the write, during which Undo works.
        #[serde(default = "default_undo_secs")]
        undo_secs: u64,
    },
}

fn default_undo_secs() -> u64 {
    60
}

crate::str_enum! {
    pub enum DraftField {
        Body => "body",
        Subject => "subject",
        Target => "target",
    }
}

impl ActionSpec {
    /// A digest of the whole definition (kind, tools, contract and every flag): a draft keeps the one its
    /// action had when it was proposed (#45), so a later edit to the action is seen however Hangar was started.
    pub fn fingerprint(&self) -> String {
        use sha2::{Digest, Sha256};
        let json = serde_json::to_string(self).unwrap_or_default();
        Sha256::digest(json.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        if self.name.trim().is_empty() {
            p.push("`name` is empty".into());
        }
        if let Some(c) = &self.contract {
            p.extend(c.validate());
        }
        if let ActionKind::Agent { connector, send, draft, verify, undo_secs, destination, .. } = &self.kind {
            for f in destination {
                if f.is_empty() || !f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                    p.push(format!("`destination` field `{f}` must be a plain field name of the send tool"));
                }
            }
            if connector.trim().is_empty() {
                p.push("an agent action needs `connector`".into());
            }
            let named = |t: &Option<String>| t.as_deref().is_some_and(|t| !t.trim().is_empty());
            if !named(send) && !named(draft) {
                p.push("an agent action needs `send`, `draft` or both".into());
            }
            if verify.is_some() && (verify == send || verify == draft) {
                p.push("`verify` must be a read-only tool, not the send or draft tool".into());
            }
            if send.is_some() && draft == send {
                p.push("`draft` and `send` must be different tools".into());
            }
            if *undo_secs > 3600 {
                p.push("`undo_secs` must be at most 3600".into());
            }
        }
        if let ActionKind::Page { provider, connector, workspace, site, space, publish, undo_secs } = &self.kind {
            self.validate_page(*provider, connector, (workspace, site, space), *publish, *undo_secs, &mut p);
        } else if let Some(c) = &self.contract
            && (!c.parents.is_empty() || !c.pages.is_empty())
        {
            p.push("`contract.parents` and `contract.pages` belong to a page action (`type: page`)".into());
        }
        if let ActionKind::Command { command, .. } = &self.kind {
            if command.first().is_none_or(|c| c.trim().is_empty()) {
                p.push("`command` needs a program".into());
            }
            for arg in command {
                for name in placeholders(arg) {
                    if !PLACEHOLDERS.contains(&name) {
                        p.push(format!("`{{{name}}}` is not a placeholder ({})", PLACEHOLDERS.join(", ")));
                    } else if name == "body" {
                        p.push(
                            "`{body}` would put the draft's text on the command line, where other programs can read it: use `stdin: body`"
                                .into(),
                        );
                    }
                }
            }
        }
        p
    }
}

impl ActionSpec {
    fn validate_page(
        &self,
        provider: crate::page::Provider,
        connector: &str,
        (workspace, site, space): (&Option<String>, &Option<String>, &Option<String>),
        publish: Option<crate::page::Publish>,
        undo_secs: u64,
        p: &mut Vec<String>,
    ) {
        use crate::page::Provider;
        if connector.trim().is_empty() {
            p.push("a page action needs `connector`".into());
        }
        if undo_secs > 3600 {
            p.push("`undo_secs` must be at most 3600".into());
        }
        match provider {
            Provider::Notion => {
                for (field, v) in [("site", site), ("space", space)] {
                    if v.is_some() {
                        p.push(format!("`{field}` is for Confluence; a Notion action has no {field}"));
                    }
                }
                if publish.is_some() {
                    p.push("`publish` is for Confluence".into());
                }
                if workspace.as_deref().is_some_and(|w| w.trim().is_empty() || w.chars().any(|c| c.is_control() || c.is_whitespace())) {
                    p.push("`workspace` is a workspace id, without spaces".into());
                }
            }
            Provider::Confluence => {
                if workspace.is_some() {
                    p.push("`workspace` is for Notion".into());
                }
                match site {
                    None => p.push("a Confluence page action needs `site` (<name>.atlassian.net)".into()),
                    Some(s) => p.extend(crate::kconfluence::site(s).err()),
                }
                match space {
                    None => p.push("a Confluence page action needs `space` (the numeric id of the space)".into()),
                    Some(s) => p.extend(crate::kconfluence::page_id(s).err().map(|_| format!("`space` `{s}` must be a numeric space id"))),
                }
            }
        }
        match &self.contract {
            None => p.push("a page action needs a `contract` with `parents` (where new pages go) or `pages` (which may be changed): nothing else pins where a page goes".into()),
            Some(c) => {
                if c.parents.is_empty() && c.pages.is_empty() {
                    p.push("a page action's contract needs `parents` or `pages`: nothing else pins where a page goes".into());
                }
                if !c.to.is_empty() || !c.targets.is_empty() {
                    p.push("`contract.to` and `contract.targets` do not apply to a page action: use `parents` and `pages`".into());
                }
                for (field, ids) in [("parents", &c.parents), ("pages", &c.pages)] {
                    for id in ids {
                        if let Err(e) = crate::page::parse_id(provider, id) {
                            p.push(format!("contract.{field}: {e}"));
                        }
                    }
                }
            }
        }
    }

    /// For a page action, the provider, else `None`.
    pub fn page_provider(&self) -> Option<crate::page::Provider> {
        match &self.kind {
            ActionKind::Page { provider, .. } => Some(*provider),
            _ => None,
        }
    }
}

/// The `{name}` placeholders in an argument.
pub fn placeholders(arg: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = arg;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) if after[..end].chars().all(|c| c.is_ascii_lowercase() || c == '_') && end > 0 => {
                out.push(&after[..end]);
                rest = &after[end + 1..];
            }
            _ => rest = after,
        }
    }
    out
}

/// Substitute placeholders in one argument, in one pass: a value that itself
/// contains `{target}` stays as written. Unknown placeholders are left as is.
/// An argument that is a whole placeholder may not start with `-`, or the
/// program would take a draft's text as an option.
pub fn render_arg(arg: &str, values: &BTreeMap<&str, String>) -> Result<String, String> {
    if let Some(k) = arg.strip_prefix('{').and_then(|a| a.strip_suffix('}'))
        && let Some(v) = values.get(k)
        && v.starts_with('-')
    {
        return Err(format!("the draft's {k} starts with `-`, which the program would take as an option"));
    }
    let mut out = String::new();
    let mut rest = arg;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('}').map(|end| (&after[..end], end)) {
            Some((k, end)) if values.contains_key(k) => {
                if matches!(k, "target" | "subject" | "body") && values[k].len() > MAX_ARGV_VALUE {
                    return Err(format!("the draft's {k} is too long for a command line: put it on stdin (`stdin: {k}`)"));
                }
                out.push_str(&values[k]);
                rest = &after[end + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_actions_name_their_tools_and_an_undo_window() {
        let f: ActionsFile = crate::yaml::from_str(
            "r:\n  name: Reply\n  type: agent\n  connector: gmail\n  send: mcp__g__reply\n  draft: mcp__g__draft\n  find: [mcp__g__search]\n",
        )
        .expect("parses");
        let ActionKind::Agent { undo_secs, draft, .. } = &f["r"].kind else { panic!("agent") };
        assert_eq!((*undo_secs, draft.as_deref()), (60, Some("mcp__g__draft")));
        assert!(f["r"].validate().is_empty());
        let bad: ActionsFile =
            crate::yaml::from_str("r:\n  name: R\n  type: agent\n  connector: g\n  send: x\n  draft: x\n  undo_secs: 9999\n")
                .expect("parses");
        assert_eq!(bad["r"].validate().len(), 2);
        let draft_only: ActionsFile = crate::yaml::from_str("r:\n  name: R\n  type: agent\n  connector: g\n  draft: d\n").expect("parses");
        assert!(draft_only["r"].validate().is_empty(), "an outbox may only draft");
        let slack: ActionsFile =
            crate::yaml::from_str("s:\n  name: S\n  type: agent\n  connector: slack\n  send: x\n  destination: [channel_id, thread_ts]\n")
                .expect("parses");
        assert!(slack["s"].validate().is_empty());
        assert!(matches!(&slack["s"].kind, ActionKind::Agent { destination, .. } if destination == &["channel_id", "thread_ts"]));
        let odd: ActionsFile =
            crate::yaml::from_str("s:\n  name: S\n  type: agent\n  connector: slack\n  send: x\n  destination: ['a b', '']\n")
                .expect("parses");
        assert_eq!(odd["s"].validate().len(), 2, "a destination is a plain field name");
        let neither: ActionsFile = crate::yaml::from_str("r:\n  name: R\n  type: agent\n  connector: g\n").expect("parses");
        assert_eq!(neither["r"].validate(), ["an agent action needs `send`, `draft` or both".to_string()]);
    }
    use crate::yaml;

    #[test]
    fn both_kinds_parse() {
        let file: ActionsFile = yaml::from_str(
            "comment:\n  name: Comment\n  type: command\n  command: [gh, pr, comment, '{target}', --body-file, '-']\n  stdin: body\nmail:\n  name: Mail\n  type: manual\n",
        )
        .expect("parses");
        assert!(file.values().all(|a| a.validate().is_empty()));
        assert_eq!(file["mail"].kind, ActionKind::Manual);
        assert!(matches!(file["comment"].kind, ActionKind::Command { stdin: Some(DraftField::Body), .. }));
    }

    #[test]
    fn unknown_placeholders_are_reported() {
        let a: ActionSpec = yaml::from_str("name: x\ntype: command\ncommand: [x, '{token}']").expect("parses");
        assert!(a.validate().iter().any(|p| p.contains("{token}")));
    }

    #[test]
    fn placeholders_render_to_single_values() {
        let values = BTreeMap::from([("target", "#12".to_string()), ("subject", "a b; rm -rf /".to_string())]);
        assert_eq!(render_arg("pr-{target}", &values).as_deref(), Ok("pr-#12"));
        assert_eq!(render_arg("{subject}", &values).as_deref(), Ok("a b; rm -rf /"));
        let tricky = BTreeMap::from([("body", "see {target}".to_string()), ("target", "--exec=x".to_string())]);
        assert_eq!(render_arg("{body}", &tricky).as_deref(), Ok("see {target}"), "values are not expanded again");
        assert!(render_arg("{target}", &tricky).is_err(), "a whole-argument value cannot be an option");
        assert_eq!(render_arg("--repo={target}", &tricky).as_deref(), Ok("--repo=--exec=x"), "inside a flag it is only a value");
        assert_eq!(render_arg("{x} {", &tricky).as_deref(), Ok("{x} {"));
        assert_eq!(placeholders("{a}-{b_c} {X} {}"), vec!["a", "b_c"]);
    }

    /// T11-F003: a draft's text is not put on a command line, where other programs can read it.
    #[test]
    fn a_drafts_text_stays_off_the_command_line() {
        let a: ActionSpec = yaml::from_str("name: x\ntype: command\ncommand: [x, '--text={body}']").expect("parses");
        assert!(a.validate().iter().any(|p| p.contains("stdin: body")), "{:?}", a.validate());
        let long = BTreeMap::from([("subject", "s".repeat(MAX_ARGV_VALUE + 1)), ("target", "t".repeat(MAX_ARGV_VALUE))]);
        assert!(render_arg("{subject}", &long).expect_err("too long").contains("stdin: subject"));
        assert_eq!(render_arg("{target}", &long).map(|t| t.len()), Ok(MAX_ARGV_VALUE), "a short value goes");
        assert!(render_arg("-m {subject}", &long).is_err(), "inside a longer argument too");
    }

    fn page(yaml: &str) -> ActionSpec {
        yaml::from_str(yaml).expect("parses")
    }

    #[test]
    fn a_page_action_must_pin_where_pages_go_and_name_what_its_provider_needs() {
        let ok = page(
            "name: N\ntype: page\nprovider: notion\nconnector: n\ncontract: { parents: ['1f2e3d4c5b6a47989a0b1c2d3e4f5a6b'], pages: ['https://www.notion.so/x-9a8b7c6d5e4f43218a9b0c1d2e3f4a5b'] }",
        );
        assert!(ok.validate().is_empty(), "{:?}", ok.validate());
        assert_eq!(ok.page_provider(), Some(crate::page::Provider::Notion));
        assert_eq!(page("name: M\ntype: manual").page_provider(), None);
        let problems = |y: &str| page(y).validate().join(" | ");
        assert!(problems("name: N\ntype: page\nprovider: notion\nconnector: n").contains("nothing else pins where a page goes"));
        assert!(
            problems("name: N\ntype: page\nprovider: notion\nconnector: n\ncontract: { links: [] }").contains("needs `parents` or `pages`")
        );
        assert!(
            problems("name: N\ntype: page\nprovider: notion\nconnector: n\ncontract: { parents: [abc] }").contains("not a Notion page id")
        );
        let mixed = problems(
            "name: N\ntype: page\nprovider: notion\nconnector: ' '\nundo_secs: 9999\nsite: x.atlassian.net\nspace: '1'\npublish: draft\nworkspace: 'a b'\ncontract: { parents: ['1f2e3d4c5b6a47989a0b1c2d3e4f5a6b'], to: [a@x.org] }",
        );
        for want in [
            "needs `connector`",
            "at most 3600",
            "no site",
            "no space",
            "`publish` is for Confluence",
            "workspace id",
            "do not apply to a page action",
        ] {
            assert!(mixed.contains(want), "{want}: {mixed}");
        }
        let wiki = |extra: &str| {
            problems(&format!("name: C\ntype: page\nprovider: confluence\nconnector: a\ncontract: {{ parents: ['5767501'] }}\n{extra}"))
        };
        assert!(wiki("").contains("needs `site`") && wiki("").contains("needs `space`"));
        assert!(wiki("site: bad\nspace: x").contains("not a Confluence site") && wiki("site: bad\nspace: x").contains("numeric space id"));
        assert!(wiki("site: example.atlassian.net\nspace: '131073'\npublish: draft").is_empty());
        assert!(wiki("site: example.atlassian.net\nspace: '1'\nworkspace: w").contains("`workspace` is for Notion"));
        // The page rules belong to a page action.
        assert!(problems("name: M\ntype: manual\ncontract: { parents: ['1'] }").contains("belong to a page action"));
        assert_eq!(
            page("name: N\ntype: page\nprovider: notion\nconnector: n\ncontract: { parents: ['1f2e3d4c5b6a47989a0b1c2d3e4f5a6b'] }")
                .fingerprint()
                .len(),
            64
        );
    }
}
