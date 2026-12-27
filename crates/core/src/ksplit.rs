//! Code files as symbol sections (#15 slice 5): a code file becomes a
//! document node (its preamble: imports, module docs) and one section per
//! top-level declaration, so a search finds the function, and a change to one
//! function changes only its node.
//!
//! A declaration is a line at column 0 that starts with one of the
//! language's declaration words. Its section starts at the comments,
//! attributes or decorators directly above it, and runs to the line before
//! the next section. Every line of the file is in exactly one node, so the
//! nodes joined in order are the file. Top-level code after a symbol ends
//! (`if __name__ == "__main__":`, `module.exports = …`) is its own section.
//! When splitting gains nothing (no symbol, or only one, or more than
//! [`MAX_SECTIONS`]), the file stays one document node.
//!
//! This is text splitting, never a gate: a declaration word inside a
//! multi-line string can start a section, and nothing depends on it.

use crate::kindex::{MAX_SECTIONS, Section};

/// A file from its nodes in order (the inverse of [`code_sections`]): an
/// empty preamble (a file that starts with a symbol) adds no line.
pub fn whole<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let mut it = parts.into_iter().peekable();
    if it.peek().is_some_and(|p| p.is_empty()) {
        it.next();
    }
    it.collect::<Vec<_>>().join("\n")
}

/// The splitter's version, stored with each document: a local file split by
/// an older one is split again, silently, when it is next walked.
pub const SPLIT_VERSION: i64 = 2;

/// The longest section title, in characters.
const MAX_TITLE: usize = 120;

/// A language Hangar splits by symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Rust,
    Python,
    Go,
    Js,
}

/// The language of a file, from its path (a query or fragment is ignored).
pub fn lang_of(path: &str) -> Option<Lang> {
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let ext = name.rsplit_once('.').map(|(_, e)| e)?;
    Some(match ext {
        "rs" => Lang::Rust,
        "py" | "pyi" => Lang::Python,
        "go" => Lang::Go,
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" => Lang::Js,
        _ => return None,
    })
}

/// Strip any of these prefixes (with what follows them up to a space), repeatedly.
pub(crate) fn strip_words<'a>(mut s: &'a str, words: &[&str]) -> &'a str {
    loop {
        let before = s;
        for w in words {
            if let Some(rest) = s.strip_prefix(w).and_then(|r| r.strip_prefix(' ')) {
                s = rest.trim_start();
            }
        }
        // `pub(crate)`, `pub(in x)`, `extern "C"`: a word with its argument.
        for open in ["pub(", "extern \""] {
            if let Some(rest) = s.strip_prefix(open) {
                let close = if open.ends_with('(') { ')' } else { '"' };
                if let Some(i) = rest.find(close) {
                    s = rest[i + 1..].trim_start();
                }
            }
        }
        if s == before {
            return s;
        }
    }
}

/// Whether `s` starts with keyword `k` as a whole word.
pub(crate) fn starts_word(s: &str, k: &str) -> bool {
    s.strip_prefix(k).is_some_and(|r| r.is_empty() || !r.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
}

/// Whether a column-0 line declares a symbol.
pub(crate) fn is_decl(lang: Lang, line: &str) -> bool {
    match lang {
        Lang::Rust => {
            let s = strip_words(line, &["pub", "async", "unsafe", "default"]);
            let s = if starts_word(s, "const") && starts_word(s[5..].trim_start(), "fn") { s[5..].trim_start() } else { s };
            ["fn", "struct", "enum", "trait", "impl", "mod", "type", "const", "static", "union"].iter().any(|k| starts_word(s, k))
                || s.starts_with("macro_rules!")
        }
        Lang::Python => starts_word(line, "def") || starts_word(line, "class") || line.starts_with("async def "),
        Lang::Go => ["func", "type", "var", "const"].iter().any(|k| starts_word(line, k)),
        Lang::Js => {
            let s = strip_words(line, &["export", "default", "declare", "abstract", "async"]);
            ["function", "function*", "class", "interface", "enum", "namespace", "const", "let", "var"].iter().any(|k| starts_word(s, k))
                || (starts_word(s, "type") && s[4..].trim_start().starts_with(|c: char| c.is_alphabetic() || c == '_'))
        }
    }
}

/// Whether a column-0 line starts a comment, attribute or decorator that
/// may lead a declaration.
fn is_lead(lang: Lang, line: &str) -> bool {
    match lang {
        Lang::Rust => (line.starts_with("//") && !line.starts_with("//!")) || line.starts_with("#[") || line.starts_with("/*"),
        Lang::Python => line.starts_with('#') || line.starts_with('@'),
        Lang::Go => line.starts_with("//") || line.starts_with("/*"),
        Lang::Js => line.starts_with("//") || line.starts_with("/*") || line.starts_with('@'),
    }
}

/// Brackets opened minus closed on a line (strings are not parsed).
fn depth(line: &str) -> i64 {
    line.chars()
        .map(|c| match c {
            '(' | '[' | '{' => 1,
            ')' | ']' | '}' => -1,
            _ => 0,
        })
        .sum()
}

/// A section's title: the declaration's first line, without its opening
/// brace or colon, at most [`MAX_TITLE`] characters.
fn title(line: &str) -> String {
    let t = line.trim().trim_end_matches(['{', ':']).trim_end();
    let t = if t.is_empty() { line.trim() } else { t };
    if t.chars().count() > MAX_TITLE { t.chars().take(MAX_TITLE).collect() } else { t.to_string() }
}

/// What a line is, for the walk below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Decl,
    /// Top-level code after a symbol ended.
    Code,
}

/// A code file as nodes (see the module docs), or `None` when splitting
/// gains nothing and the file should stay one document node.
pub fn code_sections(doc_key: &str, text: &str, lang: Lang) -> Option<Vec<Section>> {
    let lines: Vec<&str> = text.split('\n').collect();
    // Starts of sections: (first line, declaration line, kind).
    let mut starts: Vec<(usize, usize, Part)> = Vec::new();
    let mut lead: Option<usize> = None;
    // Inside a symbol's body (brace languages: until a closing line at column 0).
    let mut open = false;
    let mut in_block = false; // inside `/* … */`
    let mut in_str: Option<&str> = None; // inside a multi-line string
    let mut attr = 0i64; // an attribute or decorator spanning lines
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some(q) = in_str {
            if line.matches(q).count() % 2 == 1 {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if in_block {
            if line.contains("*/") {
                in_block = false;
            }
            i += 1;
            continue;
        }
        if attr > 0 {
            attr += depth(line);
            i += 1;
            continue;
        }
        let col0 = !line.is_empty() && !line.starts_with([' ', '\t']);
        if col0 && is_lead(lang, line) {
            lead.get_or_insert(i);
            if line.starts_with("/*") && !line.contains("*/") {
                in_block = true;
            } else if line.starts_with("#[") || line.starts_with('@') {
                attr = depth(line).max(0);
            }
            i += 1;
            continue;
        }
        if col0 && is_decl(lang, line) {
            starts.push((lead.take().unwrap_or(i), i, Part::Decl));
            let t = line.trim_end();
            // Open until its body closes, or it ends on this line.
            open = lang == Lang::Python || !(t.ends_with(';') || t.ends_with('}'));
        } else if col0 && lang == Lang::Rust && (starts_word(line, "where") || line.starts_with('{')) {
            // A `where` clause or a body brace on its own line: still the declaration above.
            open = true;
        } else if col0 && line.starts_with(['}', ')', ']']) {
            open = false;
            lead = None;
        } else if col0 {
            let ended = lang == Lang::Python || !open;
            let after_symbol = starts.last().is_some_and(|s| s.2 == Part::Decl);
            if ended && after_symbol {
                starts.push((lead.take().unwrap_or(i), i, Part::Code));
            }
            lead = None;
            open = lang != Lang::Python && depth(line) > 0;
        } else if line.trim().is_empty() {
            lead = None;
        }
        // A multi-line string opened on this line (Python docstrings, JS templates, Go raw strings).
        let comment = {
            let t = line.trim_start();
            t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") || (lang == Lang::Python && t.starts_with('#'))
        };
        for q in match lang {
            Lang::Python => &["\"\"\"", "'''"][..],
            Lang::Js | Lang::Go => &["`"][..],
            Lang::Rust => &[][..],
        } {
            if !comment && line.matches(q).count() % 2 == 1 {
                in_str = Some(q);
                break;
            }
        }
        i += 1;
    }
    // A string, comment or attribute never closed: the split cannot be trusted.
    if in_str.is_some() || in_block || attr > 0 {
        return None;
    }
    let symbols = starts.iter().filter(|s| s.2 == Part::Decl).count();
    if symbols < 2 || starts.len() > MAX_SECTIONS {
        return None;
    }
    let file = doc_key.rsplit('/').next().unwrap_or(doc_key).to_string();
    let mut out = vec![Section { key: doc_key.to_string(), kind: "document", title: file, text: lines[..starts[0].0].join("\n") }];
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (n, (first, decl, part)) in starts.iter().enumerate() {
        let end = starts.get(n + 1).map_or(lines.len(), |s| s.0);
        let t = if *part == Part::Code { "(top-level code)".to_string() } else { title(lines[*decl]) };
        let key = crate::kindex::unique_key(&mut seen, format!("{doc_key}#{}", crate::kindex::key_part(&t)));
        out.push(Section { key, kind: "section", title: t, text: lines[*first..end].join("\n") });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kindex::MAX_KEY;

    fn titles(s: &[Section]) -> Vec<&str> {
        s.iter().map(|x| x.title.as_str()).collect()
    }

    fn lossless(s: &[Section], text: &str) {
        assert_eq!(whole(s.iter().map(|x| x.text.as_str())), text, "every line in exactly one node");
    }

    #[test]
    fn edge_cases_stay_lossless_or_whole() {
        // A `where` clause and a brace on their own lines stay with their item.
        let r = "use x;\n\nimpl<T> Foo for Bar<T>\nwhere\n    T: Clone,\n{\n    fn m(&self) {}\n}\n\npub fn g<T>(t: T) -> u8\nwhere\n    T: Copy,\n{\n    0\n}\n";
        let s = code_sections("0/a.rs", r, Lang::Rust).expect("split");
        assert_eq!(titles(&s), ["a.rs", "impl<T> Foo for Bar<T>", "pub fn g<T>(t: T) -> u8"]);
        assert!(s[1].text.contains("fn m(&self)"));
        lossless(&s, r);
        // A file that starts with a symbol: no empty line is added back.
        let py = "def a():\n    pass\n\ndef b():\n    pass\n";
        let s = code_sections("0/t.py", py, Lang::Python).expect("split");
        assert_eq!(s[0].text, "");
        lossless(&s, py);
        // A backtick in a comment opens no string; a Go raw string does.
        let ts = "function a() {\n  // use the ` key\n}\n\nfunction b() {}\n";
        assert_eq!(titles(&code_sections("0/a.ts", ts, Lang::Js).expect("split"))[1..], ["function a()", "function b() {}"]);
        let go = "package p\n\nvar q = `\nfunc nope() {}\n`\n\nfunc a() {}\n\nfunc b() {}\n";
        assert_eq!(titles(&code_sections("0/a.go", go, Lang::Go).expect("split"))[1..], ["var q = `", "func a() {}", "func b() {}"]);
        // Never closed: not split at all.
        assert!(code_sections("0/a.js", "function a() {}\nconst t = `\nfunction b() {}\n", Lang::Js).is_none());
        assert!(code_sections("0/a.rs", "fn a() {}\n#[doc = \"a ]\"]\nfn b() {}\n", Lang::Rust).is_some(), "balanced on its line");
        assert!(code_sections("0/a.rs", "fn a() {}\n#[cfg(\nfn b() {}\n", Lang::Rust).is_none());
        assert!(code_sections("0/a.rs", "fn a() {}\n/* open\nfn b() {}\n", Lang::Rust).is_none());
    }

    #[test]
    fn languages_come_from_the_path() {
        assert_eq!(lang_of("0/src/lib.rs"), Some(Lang::Rust));
        assert_eq!(lang_of("https://x.org/a/b.py?raw=1#L3"), Some(Lang::Python));
        assert_eq!(lang_of("0/a.TSX"), Some(Lang::Js));
        assert_eq!(lang_of("0/main.go"), Some(Lang::Go));
        assert_eq!(lang_of("0/A.java"), None);
        assert_eq!(lang_of("0/Makefile"), None);
    }

    #[test]
    fn rust_splits_at_top_level_items_with_their_docs_and_attributes() {
        let text = "//! The crate.\nuse std::fmt;\n\n/// Make one.\n#[derive(\n    Debug,\n)]\npub struct A;\n\nimpl fmt::Display for A {\n    fn fmt(&self) {}\n}\n\nimpl A {\n    pub fn new() -> Self { A }\n}\n\npub(crate) async fn run(x: &str) -> u8 {\n    let s = \"fn not_a_decl\";\n    0\n}\n\nmacro_rules! m { () => {} }\n\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n";
        let s = code_sections("0/a.rs", text, Lang::Rust).expect("split");
        assert_eq!(
            titles(&s),
            [
                "a.rs",
                "pub struct A;",
                "impl fmt::Display for A",
                "impl A",
                "pub(crate) async fn run(x: &str) -> u8",
                "macro_rules! m { () => {} }",
                "mod tests"
            ]
        );
        assert_eq!(s[0].text, "//! The crate.\nuse std::fmt;\n", "the preamble");
        assert!(
            s[1].text.starts_with("/// Make one.\n#[derive(\n    Debug,\n)]\npub struct A;"),
            "docs and a multi-line attribute lead it: {:?}",
            s[1].text
        );
        assert!(s[6].text.starts_with("#[cfg(test)]\nmod tests"));
        assert_eq!(s[2].key, "0/a.rs#impl fmt::Display for A");
        lossless(&s, text);
    }

    #[test]
    fn python_splits_defs_and_keeps_top_level_code_apart() {
        let text = "\"\"\"Module.\n\ndef not_this():\n\"\"\"\nimport os\n\n@cache\ndef a(x):\n    return x\n\n\nclass B:\n    def m(self):\n        pass\n\nVALUE = 3\n\n# The entry point.\nif __name__ == \"__main__\":\n    a(1)\n";
        let s = code_sections("0/m.py", text, Lang::Python).expect("split");
        assert_eq!(titles(&s), ["m.py", "def a(x)", "class B", "(top-level code)"]);
        assert!(s[0].text.contains("def not_this():"), "inside the module docstring: {:?}", s[0].text);
        assert!(s[1].text.starts_with("@cache\ndef a(x):"));
        assert!(s[3].text.starts_with("VALUE = 3"), "{:?}", s[3].text);
        assert!(s[3].text.contains("if __name__"));
        lossless(&s, text);
    }

    #[test]
    fn go_and_js_split_their_declarations() {
        let go = "package main\n\nimport \"fmt\"\n\n// Server serves.\ntype Server struct {\n\tn int\n}\n\nvar (\n\ta = 1\n)\n\nfunc (s *Server) Start() {\n\tfmt.Println(s)\n}\n";
        let s = code_sections("0/s.go", go, Lang::Go).expect("split");
        assert_eq!(titles(&s), ["s.go", "type Server struct", "var (", "func (s *Server) Start()"]);
        assert!(s[1].text.starts_with("// Server serves."));
        lossless(&s, go);
        let js = "import x from 'x';\n\n/**\n * Add.\n */\nexport function add(a, b) {\n  return a + b;\n}\n\nconst tpl = `\nfunction nope() {}\n`;\n\nexport default class Box {\n  get() {}\n}\n\nmodule.exports = { add };\n(function () {})();\n";
        let s = code_sections("0/a.js", js, Lang::Js).expect("split");
        assert_eq!(titles(&s), ["a.js", "export function add(a, b)", "const tpl = `", "export default class Box", "(top-level code)"]);
        assert!(s[1].text.starts_with("/**\n * Add.\n */\nexport function add"), "a block comment leads it");
        assert!(s[2].text.contains("function nope()"), "inside a template string");
        assert!(s[4].text.starts_with("module.exports") && s[4].text.contains("(function () {})();"));
        lossless(&s, js);
        let ts = "export abstract class A {}\ndeclare namespace N {}\nexport const enum E { X }\ntype T = string;\ninterface I {}\n";
        assert_eq!(
            titles(&code_sections("0/a.ts", ts, Lang::Js).expect("split"))[1..],
            ["export abstract class A {}", "declare namespace N {}", "export const enum E { X }", "type T = string;", "interface I {}"]
        );
    }

    #[test]
    fn a_split_that_gains_nothing_keeps_the_file_whole() {
        assert!(code_sections("0/a.rs", "use x;\n", Lang::Rust).is_none(), "no symbol");
        assert!(code_sections("0/a.rs", "fn main() {}\n", Lang::Rust).is_none(), "one symbol");
        let many: String = (0..MAX_SECTIONS + 1).map(|i| format!("const C{i}: u8 = 0;\n")).collect();
        assert!(code_sections("0/a.rs", &many, Lang::Rust).is_none(), "past the cap the file stays whole, never cut");
        // The same header twice gets `~2`; a long one is cut, and so is its key.
        let twice = "fn a() {}\nfn a() {}\n";
        let s = code_sections("0/a.rs", twice, Lang::Rust).expect("split");
        assert_eq!(s.iter().map(|x| x.key.as_str()).collect::<Vec<_>>(), ["0/a.rs", "0/a.rs#fn a() {}", "0/a.rs#fn a() {}~2"]);
        let long = format!("fn {}() {{}}\nfn b() {{}}\n", "x".repeat(600));
        let s = code_sections("0/a.rs", &long, Lang::Rust).expect("split");
        assert!(s[1].title.chars().count() == MAX_TITLE && s[1].key.len() <= MAX_KEY);
        let long_key = format!("0/{}.rs", "d".repeat(500));
        let s = code_sections(&long_key, "fn a() {}\nfn b() {}\n", Lang::Rust).expect("split");
        assert!(s.iter().all(|x| x.key.len() <= MAX_KEY));
    }

    #[test]
    fn a_title_that_looks_like_a_numbered_repeat_never_takes_another_sections_key() {
        let text = "fn x\nbody one\nfn x\nbody two\nfn x~2\nbody three\n";
        let s = code_sections("0/a.rs", text, Lang::Rust).expect("split");
        let keys: std::collections::HashSet<&str> = s.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(keys.len(), s.len(), "every section has its own key: {s:?}");
        assert_eq!(s.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join("\n").matches("body").count(), 3);
        // A key cut to the cap is recorded as cut, so two long repeats stay apart too.
        let long = format!("fn {}() {{}}\nfn {}() {{}}\nfn b() {{}}\n", "y".repeat(600), "y".repeat(600));
        let s = code_sections("0/a.rs", &long, Lang::Rust).expect("split");
        let keys: std::collections::HashSet<&str> = s.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(keys.len(), s.len());
    }
}
