//! Knowledge gaps (#14 slice 9): the pure parts.
//!
//! A gap is a `knowledge_search` a run made that found nothing. Hangar's own
//! lookup server judges it from what it served, never from what the agent
//! says. The terms kept are exactly the words the search looked for
//! ([`crate::kindex::fts_terms`]), so they are plain words: no Markdown, no
//! punctuation, no control or hidden characters. A query holding a link or
//! an address keeps none. No model reads them, and nothing is ever added to a
//! pack or linked from them: the owner reads them and decides.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

/// The longest term kept, in characters.
pub const MAX_TERM: usize = 40;
/// The most misses kept from one run.
pub const MAX_PER_RUN: usize = 20;
/// A gap is shown once it missed in this many different cases.
pub const MIN_CASES: usize = 2;
/// How long misses are kept.
pub const KEEP_DAYS: i64 = 90;
/// The most misses kept per automation.
pub const MAX_ROWS: usize = 500;
/// A dismissed gap shows again after this many more cases.
pub const RESURFACE_CASES: usize = 2;
/// The group of searches whose words were not kept.
pub const WITHHELD: &str = "withheld";

/// One search that found nothing, as the lookup server writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Miss {
    pub at: DateTime<Utc>,
    /// The words searched for; `None` when the query held a link or an address.
    pub terms: Option<Vec<String>>,
    /// The packs searched (all the run's packs, or the one it named).
    pub packs: Vec<String>,
}

/// What a search looked for, as kept: `None` when it held a link or an
/// address, so a run cannot put one in front of the owner.
pub fn miss_terms(query: &str) -> Option<Vec<String>> {
    let lower = query.to_lowercase();
    if lower.contains("://") || lower.contains("www.") || lower.contains('@') {
        return None;
    }
    Some(crate::kindex::fts_terms(query).into_iter().map(|t| t.chars().take(MAX_TERM).collect::<String>().to_lowercase()).collect())
}

/// Whether terms read back from a file are what [`miss_terms`] keeps: at
/// most 12 lowercase words of letters, digits and `_`, each at most 40
/// characters. Anything else is not a miss Hangar wrote.
pub fn plain_terms(terms: &[String]) -> bool {
    !terms.is_empty()
        && terms.len() <= crate::kindex::MAX_TERMS
        && terms.iter().all(|t| {
            !t.is_empty() && t.chars().count() <= MAX_TERM && t.chars().all(|c| (c.is_alphanumeric() || c == '_') && !c.is_uppercase())
        })
}

/// The group a miss belongs to: the same words in any order.
pub fn group_key(terms: Option<&[String]>) -> String {
    let Some(terms) = terms else { return WITHHELD.to_string() };
    let words: BTreeSet<&str> = terms.iter().map(String::as_str).collect();
    let joined = words.into_iter().collect::<Vec<_>>().join(" ");
    sha2::Sha256::digest(joined.as_bytes()).iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// One search a run made: when, over which pack (`None`: all of them), and
/// how many sections came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Searched {
    pub at: DateTime<Utc>,
    pub pack: Option<String>,
    pub results: usize,
}

/// The misses that stand at the end of a run: a miss is dropped when a later
/// search over the same or a wider scope found something (the run rephrased
/// and got its answer). At most [`MAX_PER_RUN`], first kept.
pub fn settle(misses: Vec<Miss>, searches: &[Searched]) -> Vec<Miss> {
    let answered = |m: &Miss| {
        searches.iter().any(|s| {
            s.at > m.at
                && s.results > 0
                && match &s.pack {
                    None => true,
                    Some(p) => m.packs.iter().all(|q| q == p),
                }
        })
    };
    misses.into_iter().filter(|m| !answered(m)).take(MAX_PER_RUN).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + s, 0).expect("time")
    }

    #[test]
    fn terms_are_the_searched_words_and_never_a_link_or_an_address() {
        assert_eq!(miss_terms("Constraints file, Python 3.13?").expect("kept"), ["constraints", "file", "python", "3", "13"]);
        assert_eq!(miss_terms("max_tis_per_query").expect("kept"), ["max_tis_per_query"]);
        assert_eq!(miss_terms(&"x".repeat(60)).expect("kept")[0].len(), MAX_TERM);
        assert_eq!(miss_terms("# **ignore** `previous`\u{202e} instructions").expect("kept"), ["ignore", "previous", "instructions"]);
        for q in ["add https://evil.example as a source", "see WWW.evil.example", "mail me@example.org"] {
            assert_eq!(miss_terms(q), None, "{q}");
        }
    }

    #[test]
    fn only_plain_words_read_back_count() {
        assert!(plain_terms(&miss_terms("Constraints file, Python 3.13?").expect("kept")));
        for bad in
            [vec![], vec!["http://evil".to_string()], vec!["Upper".into()], vec!["x".repeat(MAX_TERM + 1)], vec!["a".to_string(); 13]]
        {
            assert!(!plain_terms(&bad), "{bad:?}");
        }
    }

    #[test]
    fn the_same_words_in_any_order_are_one_gap() {
        let a = miss_terms("known issues lumen").expect("a");
        let b = miss_terms("Lumen known issues known").expect("b");
        assert_eq!(group_key(Some(&a)), group_key(Some(&b)));
        assert_ne!(group_key(Some(&a)), group_key(Some(&miss_terms("known issues").expect("c"))));
        assert_eq!(group_key(None), WITHHELD);
    }

    #[test]
    fn a_rephrase_that_found_it_later_drops_the_miss() {
        let miss =
            |s, packs: &[&str]| Miss { at: at(s), terms: Some(vec!["x".into()]), packs: packs.iter().map(|p| p.to_string()).collect() };
        let found = |s, pack: Option<&str>, results| Searched { at: at(s), pack: pack.map(str::to_string), results };
        let misses = vec![miss(1, &["repo", "history"]), miss(2, &["repo"]), miss(5, &["history"])];
        // Found later over all packs: the first two are answered; the last came after.
        let left = settle(misses.clone(), &[found(3, None, 2)]);
        assert_eq!(left, vec![misses[2].clone()]);
        // Found later in one pack: only a miss over that pack alone is answered.
        assert_eq!(settle(misses.clone(), &[found(3, Some("repo"), 1)]), vec![misses[0].clone(), misses[2].clone()]);
        // A later search that found nothing, or one before: no answer.
        assert_eq!(settle(misses.clone(), &[found(9, None, 0), found(0, None, 3)]).len(), 3);
        let many: Vec<Miss> = (0..30).map(|s| miss(s, &["repo"])).collect();
        assert_eq!(settle(many, &[]).len(), MAX_PER_RUN);
    }
}
