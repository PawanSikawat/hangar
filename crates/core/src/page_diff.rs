//! How a change to a page is shown for approval (#90): a line diff of the page as it is and the page as it
//! would be, grouped by heading, with what did not change folded away.
//!
//! The comparison is by whole lines of Hangar's normalized Markdown ([`crate::page::normalize`]). It is bounded:
//! past [`MAX_LINES`] lines on a side, or a table of more than [`MAX_CELLS`] cells, the page is shown as replaced
//! whole, which says less but never costs more than a pass over the text.

use serde::Serialize;

/// The most lines of a side that are compared line by line.
pub const MAX_LINES: usize = 5_000;
/// The most cells of the comparison table: the product of the two line counts.
pub const MAX_CELLS: usize = 4_000_000;
/// Unchanged lines kept around a change for context.
pub const CONTEXT: usize = 3;
/// Lines of an unchanged page shown before new text that is appended.
pub const TAIL: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Same,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Line {
    pub kind: Kind,
    pub text: String,
}

/// A part of the page under one heading (or the start of the page, before any).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Section {
    pub heading: Option<String>,
    pub added: usize,
    pub removed: usize,
    /// The lines of a changed section, each change with its context. Empty for an unchanged section.
    pub lines: Vec<Line>,
    /// Unchanged lines folded away in this section.
    pub folded: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diff {
    pub added: usize,
    pub removed: usize,
    /// Too long to compare line by line: every line of the old text is shown removed and every line of the new
    /// text added.
    pub replaced_whole: bool,
    pub sections: Vec<Section>,
}

impl Diff {
    pub fn changed(&self) -> bool {
        self.added + self.removed > 0
    }

    /// "+12 −3 lines in 2 sections", for the top of the diff.
    pub fn summary(&self) -> String {
        let n = self.sections.iter().filter(|s| s.added + s.removed > 0).count();
        format!("+{} −{} lines in {} section{}", self.added, self.removed, n, if n == 1 { "" } else { "s" })
    }
}

fn lines(text: &str) -> Vec<&str> {
    let t = text.trim_matches('\n');
    if t.is_empty() { vec![] } else { t.split('\n').collect() }
}

fn heading(line: &str) -> Option<String> {
    let t = line.trim_start();
    let hashes = t.chars().take_while(|c| *c == '#').count();
    (1..=6).contains(&hashes).then(|| t[hashes..].strip_prefix(' ')).flatten().map(|h| h.trim().to_string())
}

/// The edit script between two line lists: each line of `a` and `b` once, in order. `None` when what is left
/// between the shared ends is too big to compare.
fn script(a: &[&str], b: &[&str]) -> Option<Vec<Line>> {
    let (n, m) = (a.len(), b.len());
    // Common prefix and suffix first: most edits touch a small part of a page.
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (am, bm) = (&a[pre..n - suf], &b[pre..m - suf]);
    if am.len() * bm.len() > MAX_CELLS {
        return None;
    }
    let mut out: Vec<Line> = a[..pre].iter().map(|t| Line { kind: Kind::Same, text: (*t).into() }).collect();
    out.extend(core(am, bm));
    out.extend(a[n - suf..].iter().map(|t| Line { kind: Kind::Same, text: (*t).into() }));
    Some(out)
}

/// The longest-common-subsequence script of the middle parts (after the shared ends are cut off).
fn core(a: &[&str], b: &[&str]) -> Vec<Line> {
    let whole = |a: &[&str], b: &[&str]| -> Vec<Line> {
        a.iter()
            .map(|t| Line { kind: Kind::Removed, text: (*t).into() })
            .chain(b.iter().map(|t| Line { kind: Kind::Added, text: (*t).into() }))
            .collect()
    };
    if a.is_empty() || b.is_empty() {
        return whole(a, b);
    }
    let (n, m) = (a.len(), b.len());
    // lcs[i][j]: the length of the common subsequence of a[i..] and b[j..].
    let mut lcs = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[at(i, j)] = if a[i] == b[j] { lcs[at(i + 1, j + 1)] + 1 } else { lcs[at(i + 1, j)].max(lcs[at(i, j + 1)]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < n && j < m {
        if a[i] == b[j] {
            out.push(Line { kind: Kind::Same, text: a[i].into() });
            (i, j) = (i + 1, j + 1);
        } else if lcs[at(i + 1, j)] >= lcs[at(i, j + 1)] {
            out.push(Line { kind: Kind::Removed, text: a[i].into() });
            i += 1;
        } else {
            out.push(Line { kind: Kind::Added, text: b[j].into() });
            j += 1;
        }
    }
    out.extend(a[i..].iter().map(|t| Line { kind: Kind::Removed, text: (*t).into() }));
    out.extend(b[j..].iter().map(|t| Line { kind: Kind::Added, text: (*t).into() }));
    out
}

/// The diff from `old` (the page as it is) to `new` (the page as it would be).
pub fn diff(old: &str, new: &str) -> Diff {
    let (a, b) = (lines(old), lines(new));
    let compared = if a.len() > MAX_LINES || b.len() > MAX_LINES { None } else { script(&a, &b) };
    let too_long = compared.is_none();
    let ops = compared.unwrap_or_else(|| {
        a.iter()
            .map(|t| Line { kind: Kind::Removed, text: (*t).into() })
            .chain(b.iter().map(|t| Line { kind: Kind::Added, text: (*t).into() }))
            .collect()
    });
    let (added, removed) = (ops.iter().filter(|l| l.kind == Kind::Added).count(), ops.iter().filter(|l| l.kind == Kind::Removed).count());
    Diff { added, removed, replaced_whole: too_long && added + removed > 0, sections: sections(ops) }
}

/// Cut a script at the headings it passes through, and keep each changed section's changes with their context.
fn sections(ops: Vec<Line>) -> Vec<Section> {
    let mut parts: Vec<(Option<String>, Vec<Line>)> = vec![(None, vec![])];
    for l in ops {
        // A heading that is in the new page starts a section; a removed one stays in the section it was in.
        if l.kind != Kind::Removed
            && let Some(h) = heading(&l.text)
        {
            parts.push((Some(h), vec![]));
        }
        if let Some((_, ls)) = parts.last_mut() {
            ls.push(l);
        }
    }
    parts
        .into_iter()
        .filter(|(h, ls)| h.is_some() || !ls.is_empty())
        .map(|(heading, ls)| {
            let added = ls.iter().filter(|l| l.kind == Kind::Added).count();
            let removed = ls.iter().filter(|l| l.kind == Kind::Removed).count();
            if added + removed == 0 {
                return Section { heading, added, removed, lines: vec![], folded: ls.len() };
            }
            let keep: Vec<bool> = (0..ls.len())
                .map(|i| {
                    let lo = i.saturating_sub(CONTEXT);
                    let hi = (i + CONTEXT + 1).min(ls.len());
                    ls[lo..hi].iter().any(|l| l.kind != Kind::Same)
                })
                .collect();
            let folded = keep.iter().filter(|k| !**k).count();
            let lines = ls.into_iter().zip(keep).filter(|(_, k)| *k).map(|(l, _)| l).collect();
            Section { heading, added, removed, lines, folded }
        })
        .collect()
}

/// What an append shows: the last lines of the page as it is, then the new text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Appended {
    pub context: Vec<String>,
    pub added: Vec<String>,
}

pub fn appended(old: &str, new_part: &str) -> Appended {
    let a = lines(old);
    Appended {
        context: a[a.len().saturating_sub(TAIL)..].iter().map(|s| (*s).into()).collect(),
        added: lines(new_part).into_iter().map(String::from).collect(),
    }
}

/// The page after an append: the old text, a blank line, the new part (what the provider's call writes, as
/// Hangar reads it back).
pub fn after_append(old: &str, new_part: &str) -> String {
    let old = old.trim_end_matches('\n');
    if old.is_empty() { new_part.trim_matches('\n').to_string() } else { format!("{old}\n\n{}", new_part.trim_matches('\n')) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "intro\n\n# Plan\nstep one\nstep two\nstep three\nstep four\nstep five\nstep six\n\n# Notes\nkeep this\nand this";

    #[test]
    fn an_unchanged_page_is_folded_and_a_change_shows_with_its_context() {
        let d = diff(OLD, OLD);
        assert!(!d.changed());
        assert_eq!(d.sections.iter().map(|s| s.folded).sum::<usize>(), OLD.lines().count());
        let new = OLD.replace("step four", "step 4").replace("keep this", "keep this\nand a new line");
        let d = diff(OLD, &new);
        assert_eq!((d.added, d.removed, d.replaced_whole), (2, 1, false));
        assert_eq!(d.summary(), "+2 −1 lines in 2 sections");
        let plan = d.sections.iter().find(|s| s.heading.as_deref() == Some("Plan")).expect("plan");
        assert_eq!((plan.added, plan.removed), (1, 1));
        assert!(plan.folded > 0, "lines far from the change are folded");
        assert!(plan.lines.iter().any(|l| l.kind == Kind::Removed && l.text == "step four"));
        assert!(plan.lines.iter().any(|l| l.kind == Kind::Added && l.text == "step 4"));
        let intro = &d.sections[0];
        assert_eq!((intro.heading.as_deref(), intro.added + intro.removed, intro.lines.len()), (None, 0, 0));
    }

    #[test]
    fn lines_move_and_repeat_without_losing_any() {
        let (old, new) = ("a\nb\nc\nb\nd", "b\nc\nb\nd\na");
        let d = diff(old, new);
        let mut rebuilt_old = vec![];
        let mut rebuilt_new = vec![];
        for s in d.sections.iter().flat_map(|s| &s.lines) {
            match s.kind {
                Kind::Same => (rebuilt_old.push(s.text.clone()), rebuilt_new.push(s.text.clone())).0,
                Kind::Removed => rebuilt_old.push(s.text.clone()),
                Kind::Added => rebuilt_new.push(s.text.clone()),
            }
        }
        assert_eq!(rebuilt_old.join("\n"), old);
        assert_eq!(rebuilt_new.join("\n"), new);
    }

    #[test]
    fn a_new_page_and_an_emptied_page_are_all_added_or_all_removed() {
        let d = diff("", "one\ntwo");
        assert_eq!((d.added, d.removed), (2, 0));
        let d = diff("one\ntwo", "");
        assert_eq!((d.added, d.removed), (0, 2));
        assert!(!diff("", "").changed());
    }

    #[test]
    fn a_removed_heading_stays_with_its_section_and_an_added_one_starts_a_new_one() {
        let d = diff("# A\nx\n# B\ny", "# A\nx\n# C\ny");
        let headings: Vec<_> = d.sections.iter().map(|s| s.heading.clone()).collect();
        assert_eq!(headings, [Some("A".into()), Some("C".into())]);
        assert!(d.sections[0].lines.iter().any(|l| l.kind == Kind::Removed && l.text == "# B"), "stays in A");
        assert_eq!((d.added, d.removed), (1, 1));
    }

    #[test]
    fn a_page_too_long_to_compare_is_replaced_whole() {
        let old = (0..MAX_LINES + 1).map(|i| format!("l{i}")).collect::<Vec<_>>().join("\n");
        let d = diff(&old, "x");
        assert!(d.replaced_whole);
        assert_eq!((d.added, d.removed), (1, MAX_LINES + 1));
        let wide: String = (0..3000).map(|i| format!("a{i}\n")).collect();
        let other: String = (0..3000).map(|i| format!("b{i}\n")).collect();
        assert!(diff(&wide, &other).replaced_whole, "the table would be too big");
        assert!(!diff(&wide, &wide).replaced_whole);
    }

    #[test]
    fn an_append_shows_the_end_of_the_page_and_the_new_part() {
        let a = appended(OLD, "added one\nadded two");
        assert_eq!(a.context.len(), TAIL);
        assert_eq!(a.context.last().map(String::as_str), Some("and this"));
        assert_eq!(a.added, ["added one", "added two"]);
        assert_eq!(appended("", "x").context.len(), 0);
        assert_eq!(after_append("a\nb\n", "\nc\n"), "a\nb\n\nc");
        assert_eq!(after_append("", "c"), "c");
    }

    #[test]
    fn headings_are_read_as_markdown_does() {
        assert_eq!(heading("## Title "), Some("Title".into()));
        assert_eq!(heading("#NoSpace"), None);
        assert_eq!(heading("####### seven"), None);
        assert_eq!(heading("text # not"), None);
    }
}
