//! The owner's profile (#17): reading it with where each value is used, and
//! editing one value at a time. `profile.yaml` is edited as text, one
//! top-level entry, atomically; the home is reloaded and the edit undone if
//! any definition anywhere would gain a problem (a value of another type in a
//! contract, a reference that would break). Values are never audited, only
//! their keys and types.

use hangar_core::profile::{PROFILE_FILE, Use, ValueType, check_value};
use hangar_core::registry::Problem;
use hangar_core::tag_edit::set_top_entry;
use serde::Serialize;
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// One value with where it is used.
#[derive(Debug, Clone, Serialize)]
pub struct ProfileEntry {
    pub key: String,
    pub value: String,
    #[serde(rename = "type")]
    pub ty: ValueType,
    pub description: String,
    pub uses: Vec<Use>,
}

/// The Settings page's Profile card.
#[derive(Debug, Clone, Serialize)]
pub struct ProfileView {
    pub file: String,
    pub values: Vec<ProfileEntry>,
    /// Problems in `profile.yaml` itself.
    pub problems: Vec<Problem>,
    /// References to keys that are not in the profile, with where.
    pub missing: Vec<(String, Vec<Use>)>,
}

/// An address written out in more than one definition, or one the profile
/// already holds: a candidate for `{{profile.<key>}}` (`hangar profile suggest`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProfileHint {
    pub literal: String,
    /// Files that write it out, relative to the home.
    pub files: Vec<String>,
    /// The key that already holds it, if one does.
    pub key: Option<String>,
    /// A key to give it otherwise.
    pub suggested: String,
}

/// A key for an address: its local part and the first label of its host.
fn key_for(address: &str) -> String {
    let (local, host) = address.split_once('@').unwrap_or((address, ""));
    let host = host.split('.').next().unwrap_or_default();
    let k: String =
        format!("{local}_{host}").chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    let k = k.trim_matches('_').to_string();
    if k.chars().next().is_some_and(|c| c.is_ascii_lowercase()) { k } else { format!("a_{k}") }
}

/// The text of one entry, as Hangar writes it.
fn entry(key: &str, value: &str, ty: ValueType, description: &str) -> String {
    let q = hangar_core::yaml::quote;
    let mut parts = vec![format!("value: {}", q(value)), format!("type: {ty}")];
    if !description.trim().is_empty() {
        parts.push(format!("description: {}", q(description.trim())));
    }
    format!("{key}: {{ {} }}", parts.join(", "))
}

impl<S: crate::Scope> Engine<S> {
    /// Every value, where each is used, and what is wrong.
    pub fn profile(&self) -> ProfileView {
        let reg = self.registry();
        let values = reg
            .profile
            .values
            .iter()
            .map(|(k, v)| ProfileEntry {
                key: k.clone(),
                value: v.value.clone(),
                ty: v.ty,
                description: v.description.clone(),
                uses: reg.profile_uses.get(k).cloned().unwrap_or_default(),
            })
            .collect();
        let missing =
            reg.profile_uses.iter().filter(|(k, _)| !reg.profile.values.contains_key(*k)).map(|(k, u)| (k.clone(), u.clone())).collect();
        ProfileView {
            file: PROFILE_FILE.into(),
            values,
            problems: reg.problems.iter().filter(|p| p.kind == Some("profile")).cloned().collect(),
            missing,
        }
    }
}

impl Engine {
    /// Add (`create`) or change one value. Checked by type first; written
    /// atomically; undone if any definition would gain a problem.
    pub async fn set_profile_value(
        &self,
        key: &str,
        value: &str,
        ty: Option<ValueType>,
        description: Option<&str>,
        create: bool,
    ) -> Result<ProfileView> {
        let reg = self.registry();
        let current = reg.profile.values.get(key);
        match (create, current) {
            (true, Some(_)) => return Err(EngineError::Conflict(format!("`{key}` is already in {PROFILE_FILE}"))),
            (false, None) => return Err(EngineError::NotFound(format!("profile value `{key}`"))),
            _ => {}
        }
        let ty = ty.or(current.map(|c| c.ty)).unwrap_or(ValueType::Text);
        let value = value.trim();
        check_value(key, value, ty).map_err(EngineError::Invalid)?;
        let description = description.map(str::to_string).or_else(|| current.map(|c| c.description.clone())).unwrap_or_default();
        let line = entry(key, value, ty, &description);
        self.edit_profile(|text| Ok(set_top_entry(text, key, Some(&line), &[]))).await?;
        self.audit(
            "me",
            "profile.changed",
            format!("profile:{key}"),
            json!({ "key": key, "type": ty, "change": if create { "added" } else { "changed" } }),
        )
        .await;
        Ok(self.profile())
    }

    /// Remove one value; refused while any definition still uses it.
    pub async fn remove_profile_value(&self, key: &str) -> Result<ProfileView> {
        let reg = self.registry();
        if !reg.profile.values.contains_key(key) {
            return Err(EngineError::NotFound(format!("profile value `{key}`")));
        }
        if let Some(uses) = reg.profile_uses.get(key).filter(|u| !u.is_empty()) {
            let mut who: Vec<String> =
                uses.iter().map(|u| format!("{} ({})", u.owner.split_once(':').map_or(u.owner.as_str(), |x| x.1), u.field)).collect();
            who.dedup();
            return Err(EngineError::Conflict(format!("`{key}` is used by {}: remove those references first", who.join(", "))));
        }
        self.edit_profile(|text| Ok(set_top_entry(text, key, None, &[]))).await?;
        self.audit("me", "profile.changed", format!("profile:{key}"), json!({ "key": key, "change": "removed" })).await;
        Ok(self.profile())
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Addresses written out in definitions that a profile value could hold:
    /// ones in two or more files, and ones the profile already has. Reads the
    /// files as written; changes nothing.
    pub fn profile_hints(&self) -> Vec<ProfileHint> {
        let reg = self.registry();
        let root = self.layout().root();
        let mut files: Vec<std::path::PathBuf> = vec![self.layout().actions()];
        for a in reg.automations.values() {
            files.push(a.dir.join(hangar_core::layout::AUTOMATION_FILE));
            files.extend(a.local_skills.values().chain(a.local_guidelines.values()).map(|d| d.path.clone()));
        }
        files.extend(reg.skills.values().chain(reg.guidelines.values()).map(|d| d.path.clone()));
        let mut seen: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
        for f in files {
            let Ok(text) = std::fs::read_to_string(&f) else { continue };
            let rel = f.strip_prefix(root).unwrap_or(&f).to_string_lossy().into_owned();
            for address in hangar_core::names::addresses_in(&text) {
                let list = seen.entry(address).or_default();
                if !list.contains(&rel) {
                    list.push(rel.clone());
                }
            }
        }
        seen.into_iter()
            .filter_map(|(literal, files)| {
                let key = reg.profile.values.iter().find(|(_, v)| v.value.eq_ignore_ascii_case(&literal)).map(|(k, _)| k.clone());
                (key.is_some() || files.len() > 1).then(|| ProfileHint { suggested: key_for(&literal), literal, files, key })
            })
            .collect()
    }
}

impl Engine {
    /// Edit `profile.yaml` as text and keep it only if no definition gains a problem.
    async fn edit_profile(&self, edit: impl FnOnce(&str) -> Result<String>) -> Result<()> {
        let _one_at_a_time = self.inner.edits.lock().await;
        let path = self.layout().root().join(PROFILE_FILE);
        let io = |e: std::io::Error| crate::definitions::file_error(PROFILE_FILE, e);
        let original = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(io(e)),
        };
        // The edit sees `\n` endings; the file keeps its own (#24).
        let (text, shape) = crate::definitions::lf_text(PROFILE_FILE, &original)?;
        let edited = crate::definitions::in_shape(PROFILE_FILE, &edit(&text)?, shape)?;
        let before = self.registry();
        let key = |p: &Problem| (p.file.clone(), p.message.clone());
        let old: std::collections::BTreeSet<_> = before.problems.iter().map(key).collect();
        crate::definitions::write_atomic(&path, &edited, &original).map_err(io)?;
        let after = self.reload();
        if let Some(p) = after.problems.iter().find(|p| !old.contains(&key(p))) {
            let said = format!("{}: {}", p.file, p.message);
            return Err(self.put_back_file(&path, &original, &edited, format!("{said}; so nothing was changed"), &said));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    /// R04-F003: a profile edit that breaks a definition and cannot be put back says the file is left as edited.
    #[tokio::test]
    async fn a_profile_edit_that_cannot_be_put_back_says_the_file_is_left_as_edited() {
        use crate::definitions::{ON_STEP, Step};
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(root.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::write(root.join("profile.yaml"), "dev_list: { value: dev@example.org, type: email }\n").expect("profile");
        std::fs::write(root.join("actions.yaml"), "reply:\n  name: Reply\n  type: manual\n  contract: { to: ['{{profile.dev_list}}'] }\n")
            .expect("actions");
        let e = crate::Engine::builder(root).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
        let writes = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = writes.clone();
        let save = root.join("profile.yaml");
        ON_STEP.with(|h| {
            *h.borrow_mut() = Some(Box::new(move |step| {
                if step == Step::Written {
                    counted.set(counted.get() + 1);
                    if counted.get() == 2 {
                        std::fs::write(&save, "dev_list: { value: saved by the owner, type: text }\n").expect("save");
                    }
                }
            }));
        });
        let err = e
            .set_profile_value("dev_list", "the dev list", Some(hangar_core::profile::ValueType::Text), None, false)
            .await
            .expect_err("contract.to needs an email");
        ON_STEP.with(|h| *h.borrow_mut() = None);
        let msg = err.to_string();
        assert!(msg.contains("contract.to") && msg.contains("left as edited") && msg.contains("changed on disk meanwhile"), "{msg}");
        assert!(!msg.contains("so nothing was changed"), "{msg}");
        assert!(e.registry().problems.iter().any(|p| p.file == "actions.yaml"), "the registry shows what is on disk");
    }

    #[test]
    fn an_address_gets_a_plain_key() {
        assert_eq!(super::key_for("dev@lumen.example.org"), "dev_lumen");
        assert_eq!(super::key_for("1st+x@Example.org"), "a_1st_x_example");
    }

    #[test]
    fn an_entry_is_written_quoted_on_one_line() {
        assert_eq!(
            super::entry("name", "Sam: \"x\"", hangar_core::profile::ValueType::Text, ""),
            r#"name: { value: "Sam: \"x\"", type: text }"#
        );
        assert_eq!(
            super::entry("email", "you@example.org", hangar_core::profile::ValueType::Email, " Mine "),
            r#"email: { value: "you@example.org", type: email, description: "Mine" }"#
        );
    }

    #[test]
    fn a_description_or_value_with_a_yaml_line_break_is_read_back_as_typed() {
        // U+0085 is folded to a space by a YAML reader inside a quoted scalar; every character that is, or reads as, a break is written escaped (#88 A05-F003).
        let (v, d) = ("a\u{2028}b\u{85}c", "d\u{85}e\u{2029}f\u{7f}g");
        let text = super::entry("k", v, hangar_core::profile::ValueType::Text, d);
        let (profile, problems) = hangar_core::profile::Profile::parse(&text);
        assert!(problems.iter().all(|p| p.contains("line break")), "{problems:?}");
        let back: std::collections::BTreeMap<String, hangar_core::yaml::Value> = hangar_core::yaml::from_str(&text).expect("reads");
        let entry = &back["k"];
        assert_eq!(entry["value"].as_str(), Some(v), "{text}");
        assert_eq!(entry["description"].as_str(), Some(d), "{text}");
        let _ = profile;
    }
}
