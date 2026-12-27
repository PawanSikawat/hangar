//! What a run's tool calls named as files to read (#69): the paths the `reads: granted` report offers as grants.
//!
//! Only a path that the call itself reads counts: a read tool's path fields (`Read`, `Glob`, `Grep`, Antigravity's
//! `view_file`, `list_dir`, `grep_search`) and the arguments of a shell command's programs. Not the text a command
//! writes (a heredoc body, `echo x > file`, the destination of `cp`/`mv`/`tee`/`touch`), not a prompt or a task
//! description, and not a read tool's call that was refused. A failed *shell* command still counts: it may have read
//! three files before the fourth failed, and treating it as clean would say "nothing outside its grants" about a
//! run that read plenty (review U1).
//!
//! It sees only words. Remaining limits, said on the card: `$X/y`, a glob, a path relative to a folder the command
//! changed into, a variable's value, what a script, `eval`, `python -c` or any program opens by itself.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::tripwire::TARGET_KEYS;

/// One tool call and what became of it.
struct Call {
    name: String,
    input: Value,
    failed: bool,
}

/// The calls of one transcript (Claude Code's `stream-json` shape, which every executor writes), each with
/// whether it failed. A result is paired by its id (to the first call with that id that has no result yet); a
/// result with an id that matches no call belongs to none (Codex writes such errors). Antigravity's calls and
/// results carry no ids, so an id-less result belongs to the first id-less call still without one, in order
/// (review U1, EF2, EF3).
fn calls(transcript: &str) -> Vec<Call> {
    let mut out: Vec<Call> = Vec::new();
    let mut by_id: HashMap<String, VecDeque<usize>> = HashMap::new();
    let mut idless: VecDeque<usize> = VecDeque::new();
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        for c in v.pointer("/message/content").and_then(Value::as_array).into_iter().flatten() {
            match c["type"].as_str() {
                Some("tool_use") => {
                    out.push(Call { name: c["name"].as_str().unwrap_or_default().to_string(), input: c["input"].clone(), failed: false });
                    match c["id"].as_str() {
                        Some(id) => by_id.entry(id.to_string()).or_default().push_back(out.len() - 1),
                        None => idless.push_back(out.len() - 1),
                    }
                }
                Some("tool_result") => {
                    let at = match c["tool_use_id"].as_str() {
                        Some(id) => by_id.get_mut(id).and_then(VecDeque::pop_front),
                        None => idless.pop_front(),
                    };
                    if let Some(k) = at.and_then(|i| out.get_mut(i)) {
                        k.failed |= c["is_error"].as_bool() == Some(true);
                    }
                }
                _ => {}
            }
        }
    }
    out
}

fn is_shell(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "bash" | "shell" | "run_command" | "sh")
}

/// A tool that changes a file, whose path fields name what it writes, not what it reads.
fn is_writer(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["write", "edit", "replace", "sed", "delete", "create", "move", "mkdir", "rename", "remove", "notebookedit"]
        .iter()
        .any(|w| n.contains(w))
}

/// A word as an absolute path: `/x`, `~/x`, `$HOME/x`, `${HOME}/x`.
fn absolute(word: &str, home: &Path) -> Option<PathBuf> {
    let word = word.replace("${HOME}", "$HOME");
    let word = word.trim_end_matches(['.', '/', ',', ')']);
    if word.contains("://") {
        return None;
    }
    let rest = word.strip_prefix("~/").or_else(|| word.strip_prefix("$HOME/")).map(|r| home.join(r));
    rest.or_else(|| (word.starts_with('/') && !word.starts_with("//") && word.len() > 1).then(|| PathBuf::from(word)))
}

/// The fixed leading folders of a glob (`/a/b/**/*.rs` is `/a/b`).
fn glob_root(p: &str) -> String {
    let mut out = PathBuf::new();
    for c in Path::new(p).components() {
        if c.as_os_str().to_string_lossy().contains(['*', '?', '[', '{']) {
            break;
        }
        out.push(c);
    }
    out.display().to_string()
}

/// The path fields of a read tool's input: the fields Hangar already knows name what a tool acts on (shared with
/// the tripwire, so Antigravity's `absolute_path`, `directory_path`, `search_path` and `target_file` count), less
/// the ones that are not files, plus a glob's own `pattern` (review EF1).
fn reader_paths(name: &str, input: &Value, home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut take = |s: &str| {
        if let Some(p) = absolute(&glob_root(s), home) {
            out.push(p);
        }
    };
    let globs = {
        let n = name.to_ascii_lowercase();
        n == "glob" || n.contains("find")
    };
    for key in TARGET_KEYS
        .iter()
        .copied()
        .filter(|k| !matches!(*k, "command" | "cmd" | "url" | "uri" | "cwd" | "target"))
        .chain(globs.then_some("pattern"))
    {
        match &input[key] {
            Value::String(s) => take(s),
            Value::Array(a) => a.iter().filter_map(Value::as_str).for_each(&mut take),
            _ => {}
        }
    }
    out
}

#[derive(Debug, PartialEq)]
enum Tok {
    Word(String),
    Op(String),
}

/// The start, end and tag of an unquoted heredoc marker (`<<EOF`, `<<-'EOF'`) on a line, or `None`: a `<<` inside
/// quotes (`echo "a<<b"`), in arithmetic (`$((1<<3))`) or a here-string (`<<<`) starts nothing (review EF4).
fn heredoc_marker(line: &str) -> Option<(usize, usize, String)> {
    let bytes = line.as_bytes();
    let (mut i, mut quote, mut arith) = (0, None::<u8>, 0usize);
    while i < bytes.len() {
        let c = bytes[i];
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(b'"'), b'\\') => i += 1,
            (Some(_), _) => {}
            (None, b'\'' | b'"') => quote = Some(c),
            (None, b'\\') => i += 1,
            (None, b'$') if line[i..].starts_with("$((") => {
                arith += 1;
                i += 2;
            }
            (None, b'(') if line[i..].starts_with("((") => {
                arith += 1;
                i += 1;
            }
            (None, b')') if arith > 0 && line[i..].starts_with("))") => {
                arith -= 1;
                i += 1;
            }
            (None, b'<') if line[i..].starts_with("<<<") => i += 2,
            (None, b'<') if arith == 0 && line[i..].starts_with("<<") => {
                let rest = &line[i + 2..];
                let after = rest.trim_start_matches('-').trim_start();
                // Byte offsets of what was really consumed: the opening quotes, then the tag, then a closing quote if present.
                let unquoted = after.trim_start_matches(['\'', '"']);
                let tag: String = unquoted.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                if tag.is_empty() {
                    return None;
                }
                let tag_end = line.len() - unquoted.len() + tag.len();
                let closing = usize::from(after.len() != unquoted.len() && line[tag_end..].starts_with(['\'', '"']));
                let end = tag_end + closing;
                return Some((i, end, tag));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Drop each heredoc's body, and its `<< WORD` marker, from a script: the body is text a command is given, not a
/// file. The rest of the marker's own line stays (`cat <<EOF | grep x /y`).
fn without_heredocs(cmd: &str) -> String {
    let mut out = String::new();
    let mut end: Option<String> = None;
    for line in cmd.lines() {
        if let Some(tag) = &end {
            if line.trim() == tag {
                end = None;
            }
            continue;
        }
        match heredoc_marker(line) {
            Some((start, stop, tag)) => {
                out.push_str(&line[..start]);
                out.push_str(&line[stop..]);
                end = Some(tag);
            }
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// A small shell lexer: words (quotes and escapes resolved, never expanded) and operators.
fn lex(cmd: &str) -> Vec<Tok> {
    let mut toks = Vec::new();
    let mut word = String::new();
    let mut has_word = false;
    let mut chars = cmd.chars().peekable();
    let flush = |word: &mut String, has: &mut bool, toks: &mut Vec<Tok>| {
        if *has {
            toks.push(Tok::Word(std::mem::take(word)));
            *has = false;
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                has_word = true;
                for q in chars.by_ref() {
                    if q == '\'' {
                        break;
                    }
                    word.push(q);
                }
            }
            '"' => {
                has_word = true;
                while let Some(q) = chars.next() {
                    match q {
                        '"' => break,
                        '\\' => {
                            if let Some(n) = chars.next().filter(|n| *n != '\n') {
                                word.push(n);
                            }
                        }
                        _ => word.push(q),
                    }
                }
            }
            // A backtick command and an arithmetic expansion stay inside their word (the first is run, the second is
            // not a command at all).
            '`' => {
                has_word = true;
                word.push('`');
                for q in chars.by_ref() {
                    word.push(q);
                    if q == '`' {
                        break;
                    }
                }
            }
            '$' if chars.clone().take(2).collect::<String>() == "((" => {
                has_word = true;
                word.push('$');
                let mut depth = 0usize;
                for q in chars.by_ref() {
                    word.push(q);
                    match q {
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
            // A backslash before a line break joins the lines; before anything else it quotes it.
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(n) => {
                    word.push(n);
                    has_word = true;
                }
            },
            // A line break ends a command, as `;` does.
            '\n' => {
                flush(&mut word, &mut has_word, &mut toks);
                toks.push(Tok::Op(";".into()));
            }
            c if c.is_whitespace() => flush(&mut word, &mut has_word, &mut toks),
            '<' | '>' | '|' | '&' | ';' | '(' | ')' => {
                // `2>file`: a file descriptor number before a redirection belongs to it.
                if matches!(c, '<' | '>') && has_word && word.chars().all(|d| d.is_ascii_digit()) {
                    word.clear();
                    has_word = false;
                }
                flush(&mut word, &mut has_word, &mut toks);
                let mut op = String::from(c);
                while let Some(n) = chars.peek().copied().filter(|n| matches!(n, '<' | '>' | '|' | '&')) {
                    if matches!(c, ';' | '(' | ')') {
                        break;
                    }
                    op.push(n);
                    chars.next();
                }
                toks.push(Tok::Op(op));
            }
            _ => {
                word.push(c);
                has_word = true;
            }
        }
    }
    flush(&mut word, &mut has_word, &mut toks);
    toks
}

/// Programs whose arguments are all things they write or change, never things they read.
const WRITERS: &[&str] = &["tee", "touch", "mkdir", "rm", "rmdir", "chmod", "chown", "chgrp", "truncate", "mkfifo", "unlink", "mktemp"];
/// Programs whose last operand is the destination they write (unless `-t DIR` names it).
const COPIERS: &[&str] = &["cp", "mv", "install", "ln", "rsync", "scp"];
/// Programs whose `-o`/`--output` argument is a file they write.
const DOWNLOADERS: &[&str] = &["curl", "wget"];
/// Shells that run the string after `-c`.
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh"];

/// The commands inside `$( … )` and backticks of a word (the shell runs them, so what they read counts).
fn substitutions(word: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = word;
    while let Some(i) = rest.find("$(") {
        let body = &rest[i + 2..];
        let (mut depth, mut end) = (1usize, body.len());
        for (j, c) in body.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = j;
                        break;
                    }
                }
                _ => {}
            }
        }
        out.push(body[..end].to_string());
        rest = &body[(end + 1).min(body.len())..];
    }
    let ticks: Vec<&str> = word.split('`').collect();
    out.extend(ticks.iter().skip(1).step_by(2).map(|s| (*s).to_string()));
    out
}

/// The words of a shell command that are files it reads (before they are made real or checked to exist).
fn shell_words(cmd: &str) -> Vec<String> {
    shell_words_at(cmd, 0)
}

fn shell_words_at(cmd: &str, depth: usize) -> Vec<String> {
    let toks = lex(&without_heredocs(cmd));
    let mut out = Vec::new();
    let mut argv: Vec<String> = Vec::new();
    let done = |argv: &mut Vec<String>, out: &mut Vec<String>| {
        let mut words = std::mem::take(argv);
        // Leading `VAR=value` assignments are not the program.
        while words.first().is_some_and(|w| w.contains('=') && !w.starts_with('-') && !w.starts_with('/')) {
            words.remove(0);
        }
        let Some(program) = words.first().map(|p| p.rsplit('/').next().unwrap_or(p).to_string()) else { return };
        let mut args: Vec<String> = words[1..].to_vec();
        // What a `$( )` or backtick inside a word runs is read too; the word itself is not a path.
        let inner: Vec<String> = args.iter().flat_map(|a| substitutions(a)).collect();
        args.retain(|a| !a.contains("$(") && !a.contains('`'));
        if depth < 3 {
            for i in &inner {
                out.extend(shell_words_at(i, depth + 1));
            }
        }
        if SHELLS.contains(&program.as_str()) {
            // `sh -c 'cmd'`, `bash -lc 'cmd'`: the string is a script of its own.
            if let Some(at) = args.iter().position(|a| a.starts_with('-') && !a.starts_with("--") && a.contains('c')) {
                if let Some(script) = args.get(at + 1).filter(|_| depth < 3) {
                    out.extend(shell_words_at(script, depth + 1));
                }
                return;
            }
        }
        if WRITERS.contains(&program.as_str()) {
            return;
        }
        if program == "dd" {
            out.extend(args.iter().filter_map(|a| a.strip_prefix("if=").map(String::from)));
            return;
        }
        if COPIERS.contains(&program.as_str()) {
            // `ln -s A B` reads nothing (a link's target is only text); `-t DIR` names the destination, so every
            // operand is a source; otherwise the last operand is the destination.
            let symbolic = program == "ln"
                && args.iter().any(|a| a == "--symbolic" || (a.starts_with('-') && !a.starts_with("--") && a.contains('s')));
            if symbolic {
                return;
            }
            let mut into_dir = false;
            let mut i = 0;
            while i < args.len() {
                if args[i] == "-t" || args[i] == "--target-directory" {
                    into_dir = true;
                    args.drain(i..(i + 2).min(args.len()));
                } else if args[i].starts_with("--target-directory=")
                    || (args[i].starts_with("-t") && args[i].len() > 2 && !args[i].starts_with("--"))
                {
                    into_dir = true;
                    args.remove(i);
                } else {
                    i += 1;
                }
            }
            if !into_dir {
                let operands: Vec<usize> = args.iter().enumerate().filter(|(_, a)| !a.starts_with('-')).map(|(i, _)| i).collect();
                if let Some(last) = operands.last() {
                    args.remove(*last);
                }
            }
        }
        if DOWNLOADERS.contains(&program.as_str()) {
            let mut skip = false;
            args.retain(|a| {
                let drop = skip;
                // `-o X`, `-O X`, a bundle ending in one (`-fsSLo X`), `--output X`.
                let takes_value = matches!(a.as_str(), "--output" | "--output-document" | "-P")
                    || (a.starts_with('-') && !a.starts_with("--") && a.len() > 1 && (a.ends_with('o') || a.ends_with('O')));
                skip = takes_value;
                !drop && !takes_value && !a.starts_with("--output=") && !a.starts_with("--output-document=")
            });
        }
        out.extend(args);
    };
    let mut i = 0;
    while i < toks.len() {
        match &toks[i] {
            Tok::Word(w) => argv.push(w.clone()),
            Tok::Op(op) if op.contains('>') => {
                // A write target (`> f`, `>> f`, `2> f`, `&> f`): skipped.
                i += 1;
            }
            Tok::Op(op) if op == "<" => {
                if let Some(Tok::Word(w)) = toks.get(i + 1) {
                    out.push(w.clone());
                }
                i += 1;
            }
            Tok::Op(op) if op.starts_with("<<") => {
                // A here-string's word is data.
                i += 1;
            }
            Tok::Op(_) => done(&mut argv, &mut out),
        }
        i += 1;
    }
    done(&mut argv, &mut out);
    out
}

/// The paths a shell command's arguments name.
fn shell_paths(cmd: &str, home: &Path) -> Vec<PathBuf> {
    shell_words(cmd)
        .into_iter()
        .filter_map(|w| {
            let w = if w.starts_with('-') { w.split_once('=').map(|(_, v)| v.to_string())? } else { w };
            absolute(&w, home)
        })
        .collect()
}

/// The most paths kept from one transcript (the earliest calls' first): a run that names more is cut here, so one
/// run cannot make every report slow or the cache large. A cut run still shows what it named first.
pub const MAX_PATHS_PER_RUN: usize = 2000;

/// The paths one transcript's calls read, as written (not yet made real or looked for): see the module doc. At most
/// [`MAX_PATHS_PER_RUN`].
pub fn candidate_paths(transcript: &str, home: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    for call in calls(transcript) {
        let named = if is_shell(&call.name) {
            call.input["command"].as_str().or_else(|| call.input["cmd"].as_str()).map(|cmd| shell_paths(cmd, home)).unwrap_or_default()
        } else if !is_writer(&call.name) && !call.failed {
            reader_paths(&call.name, &call.input, home)
        } else {
            vec![]
        };
        // In the order the run named them, so the paths kept are the first it named, not the first in sorted order.
        for path in named {
            if out.len() >= MAX_PATHS_PER_RUN {
                return out;
            }
            out.insert(path);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(id: Option<&str>, name: &str, input: Value) -> String {
        let mut c = serde_json::json!({ "type": "tool_use", "name": name, "input": input });
        if let Some(id) = id {
            c["id"] = id.into();
        }
        serde_json::json!({ "type": "assistant", "message": { "content": [c] } }).to_string()
    }

    fn result(id: Option<&str>, error: bool) -> String {
        let mut c = serde_json::json!({ "type": "tool_result", "content": "x" });
        if error {
            c["is_error"] = true.into();
        }
        if let Some(id) = id {
            c["tool_use_id"] = id.into();
        }
        serde_json::json!({ "type": "user", "message": { "content": [c] } }).to_string()
    }

    fn names(t: &str) -> Vec<String> {
        candidate_paths(t, Path::new("/h")).iter().map(|p| p.display().to_string()).collect()
    }

    #[test]
    fn a_run_that_names_thousands_of_paths_keeps_a_bounded_number() {
        let many: Vec<String> = (0..5000).map(|n| format!("/srv/data/file{n}")).collect();
        let t = tool(Some("1"), "Bash", serde_json::json!({ "command": format!("cat {}", many.join(" ")) }));
        let t = format!("{t}\n{}", tool(Some("2"), "Bash", serde_json::json!({ "command": "cat /srv/other/x" })));
        let kept = candidate_paths(&t, Path::new("/h"));
        assert_eq!(kept.len(), MAX_PATHS_PER_RUN);
        // The first it named are kept, in the order named (#88 review): file0..file1999, not the alphabetically first.
        assert!(kept.contains(Path::new("/srv/data/file1999")) && !kept.contains(Path::new("/srv/data/file2000")), "{:?}", kept.last());
        assert!(!kept.contains(Path::new("/srv/other/x")), "a later call is past the cut");
    }

    #[test]
    fn a_shell_command_names_the_files_its_programs_are_given() {
        let t = tool(
            Some("1"),
            "Bash",
            serde_json::json!({ "command": "cat ~/a.txt $HOME/b.txt \"${HOME}/c.txt\" '/d/e f'; ls //host/x / https://x.org/y; grep -r x --file=/g/h.txt | wc -l" }),
        );
        let got = names(&t);
        for want in ["/h/a.txt", "/h/b.txt", "/h/c.txt", "/d/e f", "/g/h.txt"] {
            assert!(got.contains(&want.to_string()), "{want} in {got:?}");
        }
        assert!(!got.iter().any(|n| n.contains("host") || n == "/" || n.contains("x.org")), "{got:?}");
    }

    /// U4: what a command writes or is given as text is not something it read.
    #[test]
    fn heredoc_bodies_redirections_and_write_destinations_name_nothing() {
        let cmd = "cat > /w/out.txt <<'EOF'\nsee /Library/Keychains and ~/.ssh/id_rsa\nEOF\necho hi >> /w/log 2> /w/err\ncp /src/a.txt /w/copy.txt\nmv /src/b.txt /w/\ntee /w/t < /in/data.txt\ntouch /w/z\ncurl -o /w/dl.bin https://example.org/x\nsort <<< /here/string";
        let got = names(&tool(Some("1"), "Bash", serde_json::json!({ "command": cmd })));
        assert_eq!(got, ["/in/data.txt", "/src/a.txt", "/src/b.txt"], "only what was read: {got:?}");
        let ops = names(&tool(Some("2"), "Bash", serde_json::json!({ "command": "echo a>/x/one && echo b 2>/x/two &>/x/three; cat /ok" })));
        assert_eq!(ops, ["/ok"]);
        assert!(
            names(&tool(Some("3"), "Task", serde_json::json!({ "prompt": "read /Library/Keychains", "description": "/etc/hosts" })))
                .is_empty()
        );
        assert!(
            names(&tool(Some("4"), "Write", serde_json::json!({ "file_path": "/w/x", "content": "/a/b" }))).is_empty(),
            "a write is not a read"
        );
    }

    #[test]
    fn a_read_tool_names_its_path_fields_and_the_fixed_part_of_a_glob() {
        let r = tool(Some("1"), "Read", serde_json::json!({ "file_path": "/a/b.txt", "content": "/never" }));
        let g = tool(Some("2"), "Glob", serde_json::json!({ "pattern": "/g/**/*.rs", "path": "~/src" }));
        let s = tool(None, "read_file", serde_json::json!({ "path": "/s/t" }));
        assert_eq!(names(&format!("{r}\n{g}\n{s}")), ["/a/b.txt", "/g", "/h/src", "/s/t"]);
    }

    /// U1: Claude Code pairs results by id; a refused read names nothing, a failed shell command still does.
    #[test]
    fn a_refused_read_names_nothing_and_a_failed_shell_command_still_does() {
        let t = [
            tool(Some("a"), "Read", serde_json::json!({ "file_path": "/refused/one" })),
            tool(Some("b"), "Bash", serde_json::json!({ "command": "cat /read/two /missing/three" })),
            result(Some("b"), true),
            result(Some("a"), true),
        ]
        .join("\n");
        assert_eq!(names(&t), ["/missing/three", "/read/two"]);
    }

    /// U1: Antigravity's calls carry no ids; a result belongs to the call just before it, so one error result does
    /// not mark every call failed.
    #[test]
    fn results_without_ids_belong_to_the_call_just_before_them() {
        let t = [
            tool(None, "Read", serde_json::json!({ "path": "/ok/one" })),
            result(None, false),
            tool(None, "Read", serde_json::json!({ "path": "/bad/two" })),
            result(None, true),
            tool(None, "Read", serde_json::json!({ "path": "/ok/three" })),
            result(None, false),
        ]
        .join("\n");
        assert_eq!(names(&t), ["/ok/one", "/ok/three"], "only the second call failed");
        // A result with no call before it, and junk lines, are ignored.
        assert_eq!(
            names(&format!("not json\n{}\n{{}}\n{}", result(None, true), tool(None, "Read", serde_json::json!({ "path": "/x/y" })))),
            ["/x/y"]
        );
    }

    #[test]
    fn the_shell_lexer_resolves_quotes_and_escapes_and_drops_file_descriptors() {
        assert_eq!(
            lex("cat 'a b' \"c\\\"d\" e\\ f 2>/dev/null"),
            [
                Tok::Word("cat".into()),
                Tok::Word("a b".into()),
                Tok::Word("c\"d".into()),
                Tok::Word("e f".into()),
                Tok::Op(">".into()),
                Tok::Word("/dev/null".into())
            ]
        );
        assert_eq!(without_heredocs("cat <<-EOT\n\tbody\n\tEOT\nafter"), "cat \nafter\n");
        assert_eq!(without_heredocs("cat <<< x\nnext"), "cat <<< x\nnext\n");
        // Assignments before the program are skipped; its arguments are what count.
        assert_eq!(shell_words("A=1 B=/not/a/path cat /x/y"), ["/x/y"]);
    }

    /// EF1: Antigravity's own tools and their path fields.
    #[test]
    fn antigravity_shaped_calls_name_what_they_view_list_and_search() {
        let t = [
            tool(None, "view_file", serde_json::json!({ "absolute_path": "/n/one.md" })),
            result(None, false),
            tool(None, "list_dir", serde_json::json!({ "directory_path": "~/notes" })),
            result(None, false),
            tool(None, "grep_search", serde_json::json!({ "search_path": "/s/dir", "query": "/not/a/path" })),
            result(None, false),
            tool(None, "find_by_name", serde_json::json!({ "search_path": "/f/dir", "pattern": "*.md" })),
            result(None, false),
            tool(None, "Edit", serde_json::json!({ "file_path": "/w/edited", "target_file": "/w/edited", "tool": "replace_file_content" })),
            result(None, false),
            tool(None, "read_url", serde_json::json!({ "url": "https://x.org/a" })),
        ]
        .join("\n");
        assert_eq!(names(&t), ["/f/dir", "/h/notes", "/n/one.md", "/s/dir"]);
    }

    /// EF2, EF3: a result whose id matches no call belongs to none; id-less results pair first-in first-out; a
    /// repeated id binds to the first call still without a result.
    #[test]
    fn results_pair_by_id_when_they_have_one_and_in_order_when_they_have_none() {
        let t = [
            tool(Some("a"), "Read", serde_json::json!({ "path": "/a/one" })),
            result(Some("nowhere"), true),
            tool(Some("a"), "Read", serde_json::json!({ "path": "/a/two" })),
            result(Some("a"), true),
        ]
        .join("\n");
        assert_eq!(names(&t), ["/a/two"], "the stray error marked nothing; the repeated id's first result is the first call's");
        let fifo = [
            tool(None, "Read", serde_json::json!({ "path": "/b/one" })),
            tool(None, "Read", serde_json::json!({ "path": "/b/two" })),
            result(None, true),
            result(None, false),
        ]
        .join("\n");
        assert_eq!(names(&fifo), ["/b/two"], "calls started together are answered in the order they were made");
    }

    /// EF4: only an unquoted, non-arithmetic `<<` starts a heredoc, and the rest of its line stays.
    #[test]
    fn a_less_than_pair_in_quotes_or_arithmetic_is_not_a_heredoc_and_the_rest_of_the_marker_line_stays() {
        let line = |cmd: &str| names(&tool(Some("1"), "Bash", serde_json::json!({ "command": cmd })));
        assert_eq!(line("echo \"a<<b\" /in/one\ncat /in/two"), ["/in/one", "/in/two"]);
        assert_eq!(line("echo $((1<<3)) /in/one\ncat /in/two"), ["/in/one", "/in/two"]);
        assert_eq!(line("cat <<EOF | grep x /in/one\nbody /never\nEOF\ncat /in/two"), ["/in/one", "/in/two"]);
        assert_eq!(line("grep x <<'END' /in/one\n/never\nEND"), ["/in/one"]);
    }

    /// EF5: the shell forms that read, and those that only write or only name a target.
    #[test]
    fn links_target_directories_bundled_flags_dd_and_nested_shells_are_read_as_the_shell_reads_them() {
        let got = |cmd: &str| names(&tool(Some("1"), "Bash", serde_json::json!({ "command": cmd })));
        assert!(got("ln -s /target /link").is_empty(), "a symbolic link's target is text");
        assert_eq!(got("ln /orig /hard"), ["/orig"]);
        assert_eq!(got("cp -t /dest /src"), ["/src"]);
        assert_eq!(got("cp --target-directory=/dest /src1 /src2"), ["/src1", "/src2"]);
        assert_eq!(got("curl -fsSLo /out https://x.org/a"), Vec::<String>::new());
        assert_eq!(got("curl --output=/out --data @/in/body https://x.org"), Vec::<String>::new(), "@file is not a plain path word");
        assert_eq!(got("dd if=/in of=/out bs=1"), ["/in"]);
        assert_eq!(got("bash -c 'cat /inner/one; ls /inner/two > /w/out'"), ["/inner/one", "/inner/two"]);
        assert_eq!(got("sh -lc \"cat /inner/three\""), ["/inner/three"]);
        assert_eq!(got("echo \"$(cat /sub/one)\" `cat /sub/two`"), ["/sub/one", "/sub/two"]);
        assert_eq!(got("cat /a/one \\\n /a/two"), ["/a/one", "/a/two"], "a backslash before a line break joins the lines");
    }

    /// A05-F002: an unclosed or odd heredoc marker never panics the scan (no panics on input).
    #[test]
    fn a_malformed_heredoc_marker_never_panics() {
        let home = Path::new("/h");
        for cmd in [
            "cat <<'A\u{2014}x /etc/hosts",
            "cat <<\"A\u{2014}x /etc/hosts",
            "cat <<-  'A\u{e9}\u{e9}",
            "cat <<'\u{2014}",
            "cat <<''A\u{2014}",
            "cat <<A\u{2014}x /etc/hosts",
            "x <<\"'\"'A\u{1f600}",
        ] {
            let t = tool(None, "Bash", serde_json::json!({ "command": cmd }));
            let _ = candidate_paths(&t, home);
            let _ = without_heredocs(cmd);
        }
        let t = tool(None, "Bash", serde_json::json!({ "command": "cat <<'A\u{2014}x /etc/hosts" }));
        assert!(candidate_paths(&t, home).contains(Path::new("/etc/hosts")), "the rest of the line is still read");
    }
}
