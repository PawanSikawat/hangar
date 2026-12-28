//! A tighter action contract (#14 slice 10): the pure parts.
//!
//! From the owner's own decisions on an action's drafts, Hangar suggests one
//! more contract rule at a time. It only ever tightens: each candidate is
//! checked with the real [`ContractSpec::violations`] against every draft
//! the action **kept** (sent, drafted or approved, auto-sent ones too) and
//! must refuse none that the contract as it is lets through. No model is
//! involved, and `to` is never suggested (a `to` list widens trust in
//! delivery and in the hold).

use std::collections::{BTreeMap, BTreeSet};

use crate::contract::{ContractSpec, DraftText, links};
use crate::names::host_matches;

/// How far back decisions count.
pub const WINDOW_DAYS: i64 = 90;
/// Distinct runs whose drafts the rule would have caught.
pub const MIN_CAUGHT_RUNS: usize = 2;
/// Kept drafts needed before `only_for` is suggested.
pub const MIN_KEPT: usize = 5;
/// Kept drafts, and their runs, each allowed host must appear in.
pub const HOST_DRAFTS: usize = 3;
pub const HOST_RUNS: usize = 2;
/// The most hosts a suggested `links` list holds.
pub const MAX_HOSTS: usize = 5;
/// The length of a phrase `must_not_contain` takes.
pub const PHRASE_CHARS: std::ops::RangeInclusive<usize> = 3..=60;

/// A draft the action kept (not rejected).
#[derive(Debug, Clone)]
pub struct Kept {
    pub draft_id: String,
    pub run_id: String,
    pub automation: String,
    pub target: Option<String>,
    pub subject: Option<String>,
    pub body: String,
    pub recipients: Vec<String>,
}

impl Kept {
    fn text(&self) -> DraftText<'_> {
        DraftText {
            automation: &self.automation,
            target: self.target.as_deref(),
            subject: self.subject.as_deref(),
            body: &self.body,
            recipients: &self.recipients,
            page: None,
        }
    }

    fn all_text(&self) -> [&str; 3] {
        [self.target.as_deref().unwrap_or_default(), self.subject.as_deref().unwrap_or_default(), &self.body]
    }
}

/// A draft the owner rejected (their own decision).
#[derive(Debug, Clone)]
pub struct Rejected {
    pub draft_id: String,
    pub run_id: String,
    pub target: Option<String>,
    pub subject: Option<String>,
    pub body: String,
}

/// Lines the owner removed from one draft while editing it.
#[derive(Debug, Clone)]
pub struct Removed {
    pub draft_id: String,
    pub run_id: String,
    /// The run's case (its run id when it has none).
    pub case: String,
    pub lines: Vec<String>,
}

/// One more rule, and the evidence for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// `links`, `max_chars`, `must_not_contain` or `only_for`.
    pub key: &'static str,
    /// The YAML value written (for `must_not_contain`: the phrase alone).
    pub value: String,
    /// The rule in words.
    pub words: String,
    /// Drafts it would have caught (owner rejected, or a removed line).
    pub caught: Vec<String>,
    /// Per allowed value: how many kept drafts and runs show it (`links`, `only_for`).
    pub support: Vec<(String, usize, usize)>,
}

/// A YAML flow list of quoted strings.
fn flow_list(items: &[String]) -> String {
    format!("[{}]", items.iter().map(|i| crate::yaml::quote(i)).collect::<Vec<_>>().join(", "))
}

/// Whether `candidate` refuses no kept draft that `now` lets through.
fn keeps_all(now: &ContractSpec, candidate: &ContractSpec, kept: &[Kept]) -> bool {
    kept.iter().all(|k| candidate.violations(&k.text()).len() <= now.violations(&k.text()).len())
}

fn distinct(ids: impl IntoIterator<Item = String>) -> usize {
    ids.into_iter().collect::<BTreeSet<_>>().len()
}

/// Whether a removed line can become a forbidden phrase: short plain text,
/// no address, link, number or hidden character, not a header line, no `#`
/// (a YAML comment) and no `{`/`}` (a profile reference).
pub fn phrase_ok(line: &str) -> bool {
    let t = line.trim();
    let digits = t.as_bytes().windows(3).any(|w| w.iter().all(u8::is_ascii_digit));
    PHRASE_CHARS.contains(&t.chars().count())
        && !t.starts_with("Subject: ")
        && !t.starts_with("To: ")
        && !t.contains(['@', '#', '{', '}'])
        && !digits
        && links(t).is_empty()
        && !t.chars().any(|c| c.is_control() || crate::kindex::hidden_char(c))
}

/// Who may use an action, as the definitions say.
#[allow(missing_debug_implementations)] // holds a closure
pub struct Users<'a> {
    /// Whether an automation id is still defined.
    pub defined: &'a dyn Fn(&str) -> bool,
    /// Automations whose permissions name the action with a policy other than `never`.
    pub named: &'a [String],
}

/// The rules Hangar can suggest for an action now: at most one per key,
/// except `must_not_contain`, whose phrases come best first.
pub fn candidates(contract: &ContractSpec, kept: &[Kept], rejected: &[Rejected], removed: &[Removed], who: &Users<'_>) -> Vec<Candidate> {
    let mut out = Vec::new();
    let caught_by = |test: &dyn Fn(&[&str]) -> bool| -> Vec<(String, String)> {
        let mut c: Vec<(String, String)> = rejected
            .iter()
            .filter(|r| test(&[r.target.as_deref().unwrap_or_default(), r.subject.as_deref().unwrap_or_default(), &r.body]))
            .map(|r| (r.draft_id.clone(), r.run_id.clone()))
            .collect();
        c.extend(removed.iter().filter(|r| r.lines.iter().any(|l| test(&[l.as_str()]))).map(|r| (r.draft_id.clone(), r.run_id.clone())));
        c.sort();
        c.dedup();
        c
    };

    // links: hosts every kept draft uses, each well supported.
    if contract.links.is_none() && !kept.is_empty() {
        let mut hosts: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
        let mut other_scheme = false;
        for k in kept {
            for l in k.all_text().iter().flat_map(|t| links(t)) {
                if matches!(l.scheme.as_str(), "http" | "https" | "") {
                    let e = hosts.entry(l.host.to_ascii_lowercase()).or_default();
                    e.0.insert(k.draft_id.clone());
                    e.1.insert(k.run_id.clone());
                } else {
                    other_scheme = true;
                }
            }
        }
        let supported = hosts.values().all(|(d, r)| d.len() >= HOST_DRAFTS && r.len() >= HOST_RUNS);
        if !other_scheme && supported && hosts.len() <= MAX_HOSTS {
            let allowed: Vec<String> = hosts.keys().cloned().collect();
            let off = |texts: &[&str]| texts.iter().flat_map(|t| links(t)).any(|l| !allowed.iter().any(|a| host_matches(&l.host, a)));
            let caught = caught_by(&off);
            let cand = ContractSpec { links: Some(allowed.clone()), ..contract.clone() };
            if distinct(caught.iter().map(|c| c.1.clone())) >= MIN_CAUGHT_RUNS && keeps_all(contract, &cand, kept) {
                out.push(Candidate {
                    key: "links",
                    value: flow_list(&allowed),
                    words: if allowed.is_empty() { "no links".into() } else { format!("links only to {}", allowed.join(", ")) },
                    caught: caught.into_iter().map(|c| c.0).collect(),
                    support: hosts.into_iter().map(|(h, (d, r))| (h, d.len(), r.len())).collect(),
                });
            }
        }
    }

    // max_chars: half again the longest kept body, rounded up to 100.
    if let Some(longest) = kept.iter().map(|k| k.body.chars().count()).max() {
        let cap = (longest * 3 / 2).div_ceil(100).max(1) * 100;
        if contract.max_chars.is_none_or(|c| cap < c) {
            let caught: Vec<(String, String)> =
                rejected.iter().filter(|r| r.body.chars().count() > cap).map(|r| (r.draft_id.clone(), r.run_id.clone())).collect();
            let cand = ContractSpec { max_chars: Some(cap), ..contract.clone() };
            if distinct(caught.iter().map(|c| c.1.clone())) >= MIN_CAUGHT_RUNS && keeps_all(contract, &cand, kept) {
                out.push(Candidate {
                    key: "max_chars",
                    value: cap.to_string(),
                    words: format!("at most {cap} characters"),
                    caught: caught.into_iter().map(|c| c.0).collect(),
                    support: vec![],
                });
            }
        }
    }

    // must_not_contain: a line the owner removed in two runs and two cases.
    // Per line: the drafts, runs and cases it was removed from.
    let mut lines: BTreeMap<String, [BTreeSet<String>; 3]> = BTreeMap::new();
    for r in removed {
        for l in r.lines.iter().map(|l| l.trim()).filter(|l| phrase_ok(l)) {
            let e = lines.entry(l.to_string()).or_default();
            e[0].insert(r.draft_id.clone());
            e[1].insert(r.run_id.clone());
            e[2].insert(r.case.clone());
        }
    }
    let mut phrases: Vec<(String, [BTreeSet<String>; 3])> = lines
        .into_iter()
        .filter(|(p, [_, runs, cases])| {
            runs.len() >= MIN_CAUGHT_RUNS
                && cases.len() >= MIN_CAUGHT_RUNS
                && !contract.must_not_contain.iter().any(|m| m == p)
                && !kept.iter().any(|k| k.all_text().iter().any(|t| t.contains(p.as_str())))
        })
        .collect();
    phrases.sort_by_key(|(p, [_, runs, _])| (std::cmp::Reverse(runs.len()), p.clone()));
    for (phrase, [drafts, _, _]) in phrases {
        let mut list = contract.must_not_contain.clone();
        list.push(phrase.clone());
        let cand = ContractSpec { must_not_contain: list, ..contract.clone() };
        if keeps_all(contract, &cand, kept) {
            out.push(Candidate {
                key: "must_not_contain",
                words: format!("never contains “{phrase}”"),
                value: phrase,
                caught: drafts.into_iter().collect(),
                support: vec![],
            });
        }
    }

    // only_for: the automations that use it (least privilege from use).
    if contract.only_for.is_empty() && kept.len() >= MIN_KEPT {
        let mut users: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
        for k in kept {
            let e = users.entry(k.automation.clone()).or_default();
            e.0.insert(k.draft_id.clone());
            e.1.insert(k.run_id.clone());
        }
        // Never leave out one whose permissions name the action.
        if users.keys().all(|a| (who.defined)(a)) && who.named.iter().all(|a| users.contains_key(a)) {
            let ids: Vec<String> = users.keys().cloned().collect();
            let cand = ContractSpec { only_for: ids.clone(), ..contract.clone() };
            if keeps_all(contract, &cand, kept) {
                out.push(Candidate {
                    key: "only_for",
                    value: flow_list(&ids),
                    words: format!("only for {}", ids.join(", ")),
                    caught: vec![],
                    support: users.into_iter().map(|(a, (d, r))| (a, d.len(), r.len())).collect(),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(id: &str, run: &str, auto: &str, body: &str) -> Kept {
        Kept {
            draft_id: id.into(),
            run_id: run.into(),
            automation: auto.into(),
            target: None,
            subject: None,
            body: body.into(),
            recipients: vec![],
        }
    }
    fn rejected(id: &str, run: &str, body: &str) -> Rejected {
        Rejected { draft_id: id.into(), run_id: run.into(), target: None, subject: None, body: body.into() }
    }
    fn removed(id: &str, run: &str, case: &str, lines: &[&str]) -> Removed {
        Removed { draft_id: id.into(), run_id: run.into(), case: case.into(), lines: lines.iter().map(|l| l.to_string()).collect() }
    }
    fn keys(c: &[Candidate]) -> Vec<&str> {
        c.iter().map(|c| c.key).collect()
    }

    fn five() -> Vec<Kept> {
        (0..5)
            .map(|i| kept(&format!("k{i}"), &format!("r{}", i % 3), "vote", &format!("+1, see https://github.com/example/lumen/pull/{i}")))
            .collect()
    }

    #[test]
    fn links_only_to_hosts_every_kept_draft_uses_and_only_with_catches_in_two_runs() {
        let k = five();
        let one = vec![rejected("x1", "r9", "see https://bit.ly/a")];
        assert!(
            !keys(&candidates(&ContractSpec::default(), &k, &one, &[], &Users { defined: &|_| true, named: &[] })).contains(&"links"),
            "one run caught is not enough"
        );
        let two = vec![rejected("x1", "r9", "see https://bit.ly/a"), rejected("x2", "r8", "see https://pastebin.com/b")];
        let c = candidates(&ContractSpec::default(), &k, &two, &[], &Users { defined: &|_| true, named: &[] });
        let l = c.iter().find(|c| c.key == "links").expect("links");
        assert_eq!((l.value.as_str(), l.caught.len()), ("[\"github.com\"]", 2));
        assert_eq!(l.support, vec![("github.com".to_string(), 5, 3)]);
        // A removed line counts as a catch; a host seen in one kept draft only blocks it.
        let rem = vec![removed("e1", "r7", "c1", &["more at https://evil.example/x"])];
        assert!(
            candidates(&ContractSpec::default(), &k, &[two[0].clone()], &rem, &Users { defined: &|_| true, named: &[] })
                .iter()
                .any(|c| c.key == "links")
        );
        let mut thin = k.clone();
        thin.push(kept("k9", "r1", "vote", "see https://lists.example.org/x"));
        assert!(
            !keys(&candidates(&ContractSpec::default(), &thin, &two, &[], &Users { defined: &|_| true, named: &[] })).contains(&"links")
        );
        // A mailto: in a kept draft, or links already set: none.
        let mut mail = k.clone();
        mail.push(kept("k8", "r2", "vote", "write to mailto:a@b.org"));
        assert!(
            !keys(&candidates(&ContractSpec::default(), &mail, &two, &[], &Users { defined: &|_| true, named: &[] })).contains(&"links")
        );
        let set = ContractSpec { links: Some(vec![]), ..Default::default() };
        assert!(!keys(&candidates(&set, &k, &two, &[], &Users { defined: &|_| true, named: &[] })).contains(&"links"));
    }

    #[test]
    fn max_chars_only_lower_and_never_below_what_was_kept() {
        let k = five();
        let longest = k.iter().map(|k| k.body.chars().count()).max().expect("some");
        let long = "x".repeat(400);
        let rej = vec![rejected("x1", "r9", &long), rejected("x2", "r8", &long)];
        let c = candidates(&ContractSpec::default(), &k, &rej, &[], &Users { defined: &|_| true, named: &[] });
        let m = c.iter().find(|c| c.key == "max_chars").expect("max_chars");
        let cap: usize = m.value.parse().expect("number");
        assert!(cap >= longest * 3 / 2 && cap % 100 == 0 && m.caught.len() == 2, "{m:?}");
        let lower = ContractSpec { max_chars: Some(cap), ..Default::default() };
        assert!(
            !keys(&candidates(&lower, &k, &rej, &[], &Users { defined: &|_| true, named: &[] })).contains(&"max_chars"),
            "only ever lower"
        );
    }

    #[test]
    fn a_phrase_you_removed_in_two_runs_and_cases_that_nothing_kept_contains() {
        let k = five();
        let rem = vec![removed("e1", "r7", "c1", &["Thanks, Claude", "Subject: Re: x"]), removed("e2", "r8", "c2", &["Thanks, Claude"])];
        let c = candidates(&ContractSpec::default(), &k, &[], &rem, &Users { defined: &|_| true, named: &[] });
        let p = c.iter().find(|c| c.key == "must_not_contain").expect("phrase");
        assert_eq!((p.value.as_str(), p.caught.len()), ("Thanks, Claude", 2));
        // One case only, or a phrase a kept draft holds: none.
        let same_case = vec![removed("e1", "r7", "c1", &["Thanks, Claude"]), removed("e2", "r8", "c1", &["Thanks, Claude"])];
        assert!(
            !keys(&candidates(&ContractSpec::default(), &k, &[], &same_case, &Users { defined: &|_| true, named: &[] }))
                .contains(&"must_not_contain")
        );
        let held = vec![removed("e1", "r7", "c1", &["+1, see"]), removed("e2", "r8", "c2", &["+1, see"])];
        assert!(
            !keys(&candidates(&ContractSpec::default(), &k, &[], &held, &Users { defined: &|_| true, named: &[] }))
                .contains(&"must_not_contain")
        );
        for bad in [
            "mail a@b.org",
            "see PR 12345",
            "go to github.com",
            "ab",
            "Subject: Re: x",
            "a\u{202e}b long enough",
            "Posted via #team",
            "Hi {{profile.name}}",
        ] {
            assert!(!phrase_ok(bad), "{bad}");
        }
    }

    #[test]
    fn only_for_the_automations_that_use_it_when_all_are_defined() {
        let mut k = five();
        k[4].automation = "discuss".into();
        let c = candidates(&ContractSpec::default(), &k, &[], &[], &Users { defined: &|_| true, named: &[] });
        let o = c.iter().find(|c| c.key == "only_for").expect("only_for");
        assert_eq!(o.value, "[\"discuss\", \"vote\"]");
        assert!(
            !keys(&candidates(&ContractSpec::default(), &k, &[], &[], &Users { defined: &|a| a == "vote", named: &[] }))
                .contains(&"only_for"),
            "one is gone"
        );
        assert!(
            !keys(&candidates(&ContractSpec::default(), &k[..4], &[], &[], &Users { defined: &|_| true, named: &[] }))
                .contains(&"only_for"),
            "too few"
        );
        let monthly = ["monthly".to_string()];
        let who = Users { defined: &|_| true, named: &monthly };
        assert!(
            !keys(&candidates(&ContractSpec::default(), &k, &[], &[], &who)).contains(&"only_for"),
            "one granted it by name is never left out"
        );
    }
}
