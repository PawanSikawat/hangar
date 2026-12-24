//! What a run's tool calls named as files to read (#69): the paths the `reads: granted` report offers as grants.
//!
//! Only a path that the call itself reads counts: a read tool's path fields (`Read`, `Glob`, `Grep`, Antigravity's
//! `read_file`) and the arguments of a shell command's programs. Not the text a command writes (a heredoc body,
//! `echo x > file`, the destination of `cp`/`mv`/`tee`/`touch`), not a prompt or a task description, and not a
//! call that was refused (a failed read tool) (review U4). A failed *shell* command still counts: it may have read
//! three files before the fourth failed, and treating it as clean would say "nothing outside its grants" about a
//! run that read plenty (review U1).
//!
//! It sees only words: `$X/y`, a glob, a path relative to a folder the command changed into, or what a program
//! opens by itself are invisible here, and the report says so.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// One tool call and what became of it.
struct Call {
    id: Option<String>,
    name: String,
    input: Value,
    answered: bool,
    failed: bool,
}

/// The calls of one transcript (Claude Code's `stream-json` shape, which every executor writes), each with
/// whether it failed. A result is paired by id where it has one; Antigravity's calls and results carry no ids, so a
/// result belongs to the call just before it that has no result yet (review U1).
fn calls(transcript: &str) -> Vec<Call> {
    let mut out: Vec<Call> = Vec::new();
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        for c in v.pointer("/message/content").and_then(Value::as_array).into_iter().flatten() {
            match c["type"].as_str() {
                Some("tool_use") => out.push(Call {
                    id: c["id"].as_str().map(String::from),
                    name: c["name"].as_str().unwrap_or_default().to_string(),
                    input: c["input"].clone(),
                    answered: false,
                    failed: false,
                }),
                Some("tool_result") => {
                    let failed = c["is_error"].as_bool() == Some(true);
                    let by_id = c["tool_use_id"].as_str().and_then(|id| out.iter().position(|k| k.id.as_deref() == Some(id)));
                    let at = by_id.or_else(|| out.iter().rposition(|k| !k.answered));
                    if let Some(k) = at.and_then(|i| out.get_mut(i)) {
                        k.answered = true;
                        k.failed |= failed;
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

fn is_reader(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "read" | "glob" | "grep" | "ls" | "notebookread" | "read_file" | "view_file" | "list_dir" | "list_directory" | "search_files"
    )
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

/// The path fields of a read tool's input.
fn reader_paths(input: &Value, home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut take = |s: &str| {
        if let Some(p) = absolute(&glob_root(s), home) {
            out.push(p);
        }
    };
    for key in ["file_path", "path", "notebook_path", "directory", "dir", "pattern"] {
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

/// Drop each heredoc's body, and its `<< WORD` marker, from a script: the body is text a command is given, not a file.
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
        let mut kept = line.to_string();
        if let Some(i) = line.find("<<") {
            if !line[i..].starts_with("<<<") {
                let rest = line[i + 2..].trim_start_matches('-').trim_start();
                let tag: String = rest.trim_start_matches(['\'', '"']).chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                if !tag.is_empty() {
                    end = Some(tag);
                    kept = line[..i].to_string();
                }
            }
        }
        out.push_str(&kept);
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
                            if let Some(n) = chars.next() {
                                word.push(n);
                            }
                        }
                        _ => word.push(q),
                    }
                }
            }
            '\\' => {
                if let Some(n) = chars.next() {
                    word.push(n);
                    has_word = true;
                }
            }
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
/// Programs whose last argument is the destination they write.
const COPIERS: &[&str] = &["cp", "mv", "install", "ln", "rsync", "scp"];
/// Programs whose `-o`/`--output` argument is a file they write.
const DOWNLOADERS: &[&str] = &["curl", "wget"];

/// The words of a shell command that are files it reads (before they are made real or checked to exist).
fn shell_words(cmd: &str) -> Vec<String> {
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
        if WRITERS.contains(&program.as_str()) {
            return;
        }
        if COPIERS.contains(&program.as_str()) {
            let operands: Vec<usize> = args.iter().enumerate().filter(|(_, a)| !a.starts_with('-')).map(|(i, _)| i).collect();
            if let Some(last) = operands.last() {
                args.remove(*last);
            }
        }
        if DOWNLOADERS.contains(&program.as_str()) {
            let mut skip = false;
            args.retain(|a| {
                let drop = skip;
                skip = matches!(a.as_str(), "-o" | "-O" | "--output" | "-P" | "--output-document");
                !drop && !skip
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

/// The paths one transcript's calls read, as written (not yet made real or looked for): see the module doc.
pub fn candidate_paths(transcript: &str, home: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    for call in calls(transcript) {
        if is_shell(&call.name) {
            if let Some(cmd) = call.input["command"].as_str() {
                out.extend(shell_paths(cmd, home));
            }
        } else if is_reader(&call.name) && !call.failed {
            out.extend(reader_paths(&call.input, home));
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
}
