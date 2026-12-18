//! Which actions an automation may draft for without naming them (#23), and
//! the text edit that narrows it.
//!
//! A `permissions.default` of `approve` or `auto` lets a run draft for every
//! action in `actions.yaml`, including ones its automation has no business
//! with. Tighten sets the default to `never` and names each action the owner
//! keeps, with the policy it had. It only ever narrows: nothing here can widen
//! what an automation may do, and the engine checks the loaded result.

use crate::enums::Policy;
use crate::spec::automation::PermissionsSpec;
use crate::tag_edit;

/// How many unnamed actions a warning names before "and N more".
pub const NAME_LIMIT: usize = 5;

/// The actions in `actions` that `p` does not name, when its default lets a
/// run draft for them. A default of `never` leaves nothing unnamed.
pub fn unnamed<'a>(p: &PermissionsSpec, actions: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    if p.default == Policy::Never {
        return vec![];
    }
    actions.into_iter().filter(|a| !p.actions.contains_key(*a)).cloned().collect()
}

/// "a, b and c", or the first [`NAME_LIMIT`] "and N more".
pub fn names_text(ids: &[String]) -> String {
    let shown: Vec<&str> = ids.iter().take(NAME_LIMIT).map(String::as_str).collect();
    let more = ids.len().saturating_sub(NAME_LIMIT);
    match (shown.split_last(), more) {
        (None, _) => String::new(),
        (Some((last, [])), 0) => (*last).to_string(),
        (Some((last, rest)), 0) => format!("{} and {last}", rest.join(", ")),
        (Some(_), n) => format!("{} and {n} more", shown.join(", ")),
    }
}

/// Whether `text` names the action `id` as code: `` `id` ``. What a step or
/// runbook names this way is a path its runs may take. Prose does not count:
/// an id that is also a word (`note`, `reply`) would be found in any sentence.
pub fn mentions(text: &str, id: &str) -> bool {
    !id.is_empty() && text.contains(&format!("`{id}`"))
}

/// The policy a kept action gets: the one the old default gave it, but never
/// `auto`. An action only seen in drafts may have been one an injected run
/// reached for, so Tighten never writes that it may go out without the owner.
pub fn kept_policy(default: Policy) -> Policy {
    if default == Policy::Auto { Policy::Approve } else { default }
}

/// An id Hangar writes as a YAML key as it is: letters, digits, `-`, `_` and
/// `.`, not starting with a sign YAML reads otherwise, and not `default`.
pub fn plain_id(id: &str) -> bool {
    !id.is_empty()
        && id != "default"
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !matches!(id.to_ascii_lowercase().as_str(), "true" | "false" | "null" | "yes" | "no" | "on" | "off")
}

/// The `permissions:` block Hangar would write: `default: never` and each kept
/// action. Shown to the owner when the file cannot be edited.
pub fn block(keep: &[(String, Policy)], named: &[(String, Policy)]) -> String {
    let mut out = vec!["permissions:".to_string(), "  default: never".to_string()];
    out.extend(named.iter().chain(keep).map(|(id, p)| format!("  {id}: {}", p.as_str())));
    out.join("\n")
}

/// Rewrite `src` (an automation.yaml) so its permissions default to `never`
/// and name each of `keep` with [`kept_policy`] of its old default. The other keys of `permissions:`
/// stay as written. A one-line flow mapping is rewritten as a block, one key
/// per line; a file without `permissions:` gets one. Refused, with why, for an
/// id that is not plain, a key already named, or a form Hangar does not edit.
pub fn tighten(src: &str, keep: &[String]) -> Result<String, String> {
    if let Some(id) = keep.iter().find(|id| !plain_id(id)) {
        return Err(format!("the action id `{id}` needs quoting, which Hangar does not write"));
    }
    if src.contains('\r') {
        return Err("it has Windows line endings, which Hangar does not edit".into());
    }
    let before = permissions_of(src)?;
    if before.default == Policy::Never {
        return Err("its default is already never".into());
    }
    if let Some(id) = keep.iter().find(|id| before.actions.contains_key(*id)) {
        return Err(format!("`{id}` is already in permissions"));
    }
    let keep: Vec<(String, Policy)> = keep.iter().map(|id| (id.clone(), kept_policy(before.default))).collect();
    let keep = keep.as_slice();
    let out = if src.lines().any(|l| l.strip_prefix("permissions").is_some_and(|r| r.starts_with(':'))) {
        let mut out = tag_edit::flow_to_block(src, "permissions")?;
        out = tag_edit::set_entry_key(&out, "permissions", "default", Policy::Never.as_str())?;
        for (id, p) in keep {
            out = tag_edit::set_entry_key(&out, "permissions", id, p.as_str())?;
        }
        out
    } else {
        tag_edit::set_top_entry(src, "permissions", Some(&block(keep, &[])), &AFTER)
    };
    narrows(&before, &permissions_of(&out)?, keep)?;
    Ok(out)
}

/// The `permissions:` of an automation file's text, as Hangar loads it.
fn permissions_of(text: &str) -> Result<PermissionsSpec, String> {
    #[derive(serde::Deserialize)]
    struct Only {
        #[serde(default)]
        permissions: PermissionsSpec,
    }
    serde_norway::from_str::<Only>(text).map(|o| o.permissions).map_err(|e| format!("its permissions do not read: {e}"))
}

/// The edited permissions only narrow: the default is `never`, every action
/// named before keeps its policy, each kept one has the policy it had through
/// the default, and nothing else is named.
fn narrows(before: &PermissionsSpec, after: &PermissionsSpec, keep: &[(String, Policy)]) -> Result<(), String> {
    let mut want = before.actions.clone();
    want.extend(keep.iter().cloned());
    if after.default != Policy::Never || after.actions != want {
        return Err("the edit would not leave exactly the actions kept, so nothing was changed".into());
    }
    Ok(())
}

/// Where a new `permissions:` block goes: after the first of these that exists.
const AFTER: [&str; 6] = ["guidelines", "knowledge", "skills", "capabilities", "runbook", "steps"];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::automation::AutomationSpec;

    fn perms(yaml: &str) -> PermissionsSpec {
        serde_norway::from_str::<AutomationSpec>(&format!("name: x\n{yaml}")).expect("spec").permissions
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_a_default_that_lets_runs_draft_leaves_actions_unnamed() {
        let all = ids(&["list-reply", "github-comment", "reply-by-hand"]);
        assert_eq!(unnamed(&perms("permissions: { default: approve, list-reply: auto }"), &all), ["github-comment", "reply-by-hand"]);
        assert_eq!(unnamed(&perms("permissions: { default: auto }"), &all), all);
        assert!(unnamed(&perms("permissions: { default: never, list-reply: approve }"), &all).is_empty());
        assert_eq!(unnamed(&perms(""), &all), all, "no permissions: the default is approve");
    }

    #[test]
    fn names_are_listed_up_to_the_limit() {
        assert_eq!(names_text(&[]), "");
        assert_eq!(names_text(&ids(&["a"])), "a");
        assert_eq!(names_text(&ids(&["a", "b", "c"])), "a, b and c");
        assert_eq!(names_text(&ids(&["a", "b", "c", "d", "e", "f", "g"])), "a, b, c, d, e and 2 more");
    }

    #[test]
    fn a_mention_is_the_id_as_code() {
        assert!(mentions("propose a `reply-by-hand` when unsure", "reply-by-hand"));
        assert!(!mentions("propose a `reply-by-hand`", "reply"), "inside a longer id");
        assert!(!mentions("leave a note in the summary", "note"), "prose");
        assert!(!mentions("anything", ""));
    }

    #[test]
    fn auto_is_never_written_for_a_kept_action() {
        assert_eq!((kept_policy(Policy::Auto), kept_policy(Policy::Approve)), (Policy::Approve, Policy::Approve));
        let out = tighten("name: x\npermissions: { default: auto, a: auto }\n", &["b".into()]).expect("edited");
        assert_eq!(out, "name: x\npermissions:\n  default: never\n  a: auto\n  b: approve\n", "a named auto stays as the owner wrote it");
        assert!(tighten("name: x\r\npermissions: { default: approve }\r\n", &[]).is_err(), "CRLF");
    }

    #[test]
    fn plain_ids_only() {
        assert!(plain_id("list-reply") && plain_id("a_b.c") && plain_id("x1"));
        for bad in ["", "default", "-x", "a b", "a:b", "yes", "Off", "\"q\""] {
            assert!(!plain_id(bad), "{bad}");
        }
    }

    #[test]
    fn a_flow_line_becomes_a_block_with_default_never_and_the_kept_actions() {
        let src = "name: x\npermissions: { default: approve, list-reply: auto }  # mine\nlifecycle: single\n";
        let out = tighten(src, &["github-comment".into(), "reply-by-hand".into()]).expect("edited");
        assert_eq!(
            out,
            "name: x\npermissions:  # mine\n  default: never\n  list-reply: auto\n  github-comment: approve\n  reply-by-hand: approve\nlifecycle: single\n"
        );
        let p = perms(&out.replacen("name: x\n", "", 1));
        assert_eq!((p.default, p.policy_for("list-reply"), p.policy_for("reply-by-hand")), (Policy::Never, Policy::Auto, Policy::Approve));
    }

    #[test]
    fn a_block_keeps_its_comments_and_order() {
        let src = "name: x\npermissions:\n  # outward\n  default: auto   # for now\n  list-reply: approve\n";
        let out = tighten(src, &["team-note".into()]).expect("edited");
        assert_eq!(out, "name: x\npermissions:\n  # outward\n  default: never   # for now\n  list-reply: approve\n  team-note: approve\n");
    }

    #[test]
    fn a_file_without_permissions_gets_a_block() {
        let src = "name: x\nsteps:\n  - title: Read\nlifecycle: single\n";
        let out = tighten(src, &["note".into()]).expect("edited");
        assert_eq!(out, "name: x\nsteps:\n  - title: Read\npermissions:\n  default: never\n  note: approve\nlifecycle: single\n");
        assert_eq!(tighten("name: x\n", &[]).expect("edited"), "name: x\npermissions:\n  default: never\n");
    }

    #[test]
    fn forms_it_cannot_edit_are_refused() {
        assert!(tighten("permissions: { default: approve,\n  a: auto }\n", &[]).is_err(), "a flow over several lines");
        assert!(tighten("permissions: { default: approve, a: { x: 1 } }\n", &[]).is_err(), "nested");
        assert!(tighten("permissions: approve\n", &[]).is_err(), "not a mapping");
        assert!(tighten("permissions:\n  default: approve\n", &["a b".into()]).is_err(), "an id that needs quoting");
        assert!(tighten("permissions:\n  default: approve\n  a: auto\n", &["a".into()]).is_err(), "already named");
        assert!(tighten("permissions: { default: never }\n", &[]).is_err(), "nothing to tighten");
    }

    #[test]
    fn an_edit_that_would_not_only_narrow_is_refused() {
        let before = perms("permissions: { default: approve, a: auto }");
        let ok = perms("permissions: { default: never, a: auto, b: approve }");
        assert!(narrows(&before, &ok, &[("b".into(), Policy::Approve)]).is_ok());
        assert!(
            narrows(&before, &perms("permissions: { default: approve, a: auto, b: approve }"), &[("b".into(), Policy::Approve)]).is_err()
        );
        assert!(
            narrows(&before, &perms("permissions: { default: never, a: approve, b: approve }"), &[("b".into(), Policy::Approve)]).is_err()
        );
        assert!(
            narrows(&before, &perms("permissions: { default: never, a: auto, b: approve, c: auto }"), &[("b".into(), Policy::Approve)])
                .is_err()
        );
        assert!(tighten("permissions: [a]\n", &[]).is_err(), "does not read");
        // A key the line edit would miss (quoted in the file) leaves a duplicate that does not read.
        assert!(tighten("permissions:\n  default: approve\n  \"a\": auto\n", &["a".into()]).is_err());
    }

    #[test]
    fn the_block_shown_when_it_cannot_edit() {
        let named = vec![("list-reply".to_string(), Policy::Auto)];
        assert_eq!(block(&[("x".into(), Policy::Approve)], &named), "permissions:\n  default: never\n  list-reply: auto\n  x: approve");
    }
}
