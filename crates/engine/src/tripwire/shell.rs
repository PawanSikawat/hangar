//! A reader for shell text, for the tripwires: a POSIX-style word lexer (quotes, backslashes, pieces joined into
//! one word, operators and line breaks split commands, `( )` open and close a subshell) and a normaliser that
//! finds the command a line really runs behind assignments, `builtin`/`command`/`exec`, `eval`, `sh -c` and the
//! programs that run another program (`timeout`, `sudo`, `env`, `xargs`, `find -exec`, ...).
//!
//! It is a detector, not a shell: it never expands anything it cannot read (a `$(...)`, a backtick or an unset
//! variable becomes [`DYN`]) and it is the sandbox, not this, that keeps a run out.

/// Stands for text a shell would compute (`$(...)`, a backtick, `$@`, a variable nobody set) in a word.
pub(super) const DYN: char = '\u{1}';
/// How deep shell text inside shell text (`eval`, `sh -c`, `$(...)`) is read; deeper is not read at all.
pub(super) const MAX_DEPTH: usize = 5;
/// How deep `${...}` inside `${...}` is read by one lexer before the whole text counts as unreadable.
const MAX_NEST: usize = 32;

/// The work one command text may cost, whatever it nests: every character any lexer reads (also in text read
/// again, `${...}` defaults, here-document bodies) and every copy of the shell's variables is charged to it. When it
/// runs out the text is [`Item::Unreadable`], for the lexer and for every reader of the same text after it.
pub(super) struct Budget {
    steps: usize,
    nest: usize,
    spent: bool,
}

impl Budget {
    /// The budget for a text of `len` characters and all that is read out of it.
    pub(super) fn new(len: usize) -> Self {
        Budget { steps: 200_000usize.saturating_add(len.saturating_mul(64)), nest: 0, spent: false }
    }

    /// Charges `n` steps; false (for good) when there are not that many left.
    pub(super) fn spend(&mut self, n: usize) -> bool {
        if self.spent {
            return false;
        }
        match self.steps.checked_sub(n) {
            Some(left) => self.steps = left,
            None => self.exhaust(),
        }
        !self.spent
    }

    pub(super) fn is_spent(&self) -> bool {
        self.spent
    }

    fn exhaust(&mut self) {
        self.steps = 0;
        self.spent = true;
    }

    fn enter(&mut self) -> bool {
        if self.nest >= MAX_NEST {
            self.exhaust();
            return false;
        }
        self.nest += 1;
        true
    }

    fn leave(&mut self) {
        self.nest = self.nest.saturating_sub(1);
    }
}

/// One piece of shell text.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Item {
    /// A simple command: its words, unquoted.
    Cmd(Vec<String>),
    /// `(`: a subshell starts; what it `cd`s does not outlast it.
    Enter,
    /// `)`.
    Leave,
    /// The text of a `$(...)`, backtick or `<(...)`, run by the shell where the word stands.
    Sub(String),
    /// Text the work budget ran out on: whatever follows in it is not known.
    Unreadable,
}

struct Lexer<'b> {
    b: &'b mut Budget,
    c: Vec<char>,
    i: usize,
    items: Vec<Item>,
    cmd: Vec<String>,
    word: String,
    has_word: bool,
    /// Here-documents opened on the current line: their bodies start after its line break.
    heredocs: Vec<Heredoc>,
    /// Inside `[[ ... ]]`, where `<` and `>` compare and are no redirects.
    in_test: bool,
    /// The commands ended on this line since a here-document was opened, and whether a pipe followed each.
    line_cmds: Vec<(Vec<String>, bool)>,
    recording: bool,
}

/// A `<<DELIM` whose body has not been read yet.
struct Heredoc {
    delim: String,
    /// The delimiter was quoted: the body is plain text, nothing in it runs.
    quoted: bool,
    /// `<<-`: leading tabs are dropped before a line is compared with the delimiter.
    strip_tabs: bool,
    /// Which of the line's recorded commands it is the input of.
    cmd_no: usize,
}

/// The commands in `src`; [`Item::Unreadable`] ends the list when `b` ran out.
pub(super) fn lex(src: &str, b: &mut Budget) -> Vec<Item> {
    let mut l = Lexer::new(src, b);
    l.run();
    if l.b.is_spent() {
        l.items.push(Item::Unreadable);
    }
    l.items
}

/// The substitutions (`$(...)`, backticks, those inside `${...}`) in text a shell expands but does not split into
/// commands: a here-document's body, a parameter's default.
fn expansions(text: &str, b: &mut Budget) -> Vec<Item> {
    let mut l = Lexer::new(text, b);
    while let Some(c) = l.next() {
        match c {
            '\\' => {
                l.next();
            }
            '$' => l.dollar(true),
            '`' => l.backtick(),
            _ => {}
        }
    }
    l.items.retain(|i| matches!(i, Item::Sub(_)));
    l.items
}

impl<'b> Lexer<'b> {
    fn new(src: &str, b: &'b mut Budget) -> Self {
        let c: Vec<char> = src.chars().collect();
        b.spend(c.len());
        Lexer {
            b,
            c,
            i: 0,
            items: Vec::new(),
            cmd: Vec::new(),
            word: String::new(),
            has_word: false,
            heredocs: Vec::new(),
            in_test: false,
            line_cmds: Vec::new(),
            recording: false,
        }
    }

    /// Reads one character, for a step of the budget; nothing once it is spent.
    fn next(&mut self) -> Option<char> {
        if !self.b.spend(1) {
            return None;
        }
        let c = self.c.get(self.i).copied();
        self.i += usize::from(c.is_some());
        c
    }

    fn peek(&self) -> Option<char> {
        if self.b.is_spent() {
            return None;
        }
        self.c.get(self.i).copied()
    }

    fn push(&mut self, c: char) {
        self.word.push(c);
        self.has_word = true;
    }

    fn end_word(&mut self) {
        if self.has_word {
            let w = std::mem::take(&mut self.word);
            if self.cmd.iter().all(|c| is_reserved(c)) {
                self.in_test |= w == "[[";
            }
            self.in_test &= w != "]]";
            self.cmd.push(w);
            self.has_word = false;
        }
    }

    fn end_cmd(&mut self) {
        self.end_word();
        if !self.cmd.is_empty() {
            let words = std::mem::take(&mut self.cmd);
            if self.recording {
                self.line_cmds.push((words.clone(), false));
            }
            self.items.push(Item::Cmd(words));
        }
    }

    /// A substitution: its text runs elsewhere and its value is not known here.
    fn sub(&mut self, text: String) {
        self.items.push(Item::Sub(text));
        self.push(DYN);
    }

    /// The text up to the `close` that balances an `open` already read (quotes and backslashes respected).
    fn balanced(&mut self, open: char, close: char) -> String {
        let mut depth = 1;
        let mut out = String::new();
        while let Some(c) = self.next() {
            match c {
                '\\' => {
                    out.push(c);
                    out.extend(self.next());
                    continue;
                }
                '\'' | '"' => {
                    out.push(c);
                    while let Some(d) = self.next() {
                        out.push(d);
                        if d == '\\' && c == '"' {
                            out.extend(self.next());
                        } else if d == c {
                            break;
                        }
                    }
                    continue;
                }
                c if c == open => depth += 1,
                c if c == close => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            out.push(c);
        }
        out
    }

    fn backtick(&mut self) {
        let mut out = String::new();
        while let Some(c) = self.next() {
            match c {
                '`' => break,
                '\\' if matches!(self.peek(), Some('`' | '\\' | '$')) => out.extend(self.next()),
                c => out.push(c),
            }
        }
        self.sub(out);
    }

    /// At the second `(` of `((`: when it closes with `))` the text between is arithmetic, not commands (a `<<` in
    /// it is a shift, not a here-document); only its substitutions run. Otherwise nothing is consumed.
    fn arithmetic(&mut self) -> bool {
        let at = self.i;
        self.i += 1;
        let inner = self.balanced('(', ')');
        if self.peek() == Some(')') && !self.b.is_spent() {
            self.i += 1;
            if self.b.enter() {
                self.items.extend(expansions(&inner, self.b));
                self.b.leave();
            }
            return true;
        }
        self.i = at;
        false
    }

    /// After a `$`.
    fn dollar(&mut self, quoted: bool) {
        match self.peek() {
            Some('(') => {
                self.i += 1;
                // `$(( ... ))` is arithmetic: `<<` in it is a shift.
                if self.peek() == Some('(') && self.arithmetic() {
                    self.push(DYN);
                    return;
                }
                let inner = self.balanced('(', ')');
                self.sub(inner);
            }
            Some('{') => {
                self.i += 1;
                let inner = self.balanced('{', '}');
                // A default or a substring offset can hold `$(...)` or a backtick: it runs.
                if self.b.enter() {
                    self.items.extend(expansions(&inner, self.b));
                    self.b.leave();
                }
                self.word.push_str(&format!("${{{inner}}}"));
                self.has_word = true;
            }
            // `$'...'`: C-style escapes.
            Some('\'') if !quoted => {
                self.i += 1;
                while let Some(c) = self.next() {
                    match c {
                        '\'' => break,
                        '\\' => self.ansi_escape(),
                        c => self.push(c),
                    }
                }
                self.has_word = true;
            }
            // `$"..."`: the quote that follows does the work.
            Some('"') if !quoted => {}
            _ => self.push('$'),
        }
    }

    /// After the backslash in `$'...'`: what bash makes of it; one it does not know stays as written.
    fn ansi_escape(&mut self) {
        let Some(c) = self.next() else { return };
        match c {
            'n' => self.push('\n'),
            't' => self.push('\t'),
            'a' => self.push('\u{7}'),
            'b' => self.push('\u{8}'),
            'e' | 'E' => self.push('\u{1b}'),
            'f' => self.push('\u{c}'),
            'r' => self.push('\r'),
            'v' => self.push('\u{b}'),
            '\\' | '\'' | '"' | '?' => self.push(c),
            'c' => match self.next() {
                Some(x) if x.is_ascii() => self.push(char::from((x as u8) & 0x1f)),
                Some(x) => {
                    self.push_str("\\c");
                    self.push(x);
                }
                None => self.push_str("\\c"),
            },
            'x' | 'u' | 'U' => {
                let max = match c {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                match self.number(16, max) {
                    Some(v) => self.push(char::from_u32(v).unwrap_or(DYN)),
                    None => {
                        self.push('\\');
                        self.push(c);
                    }
                }
            }
            '0'..='7' => {
                self.i -= 1;
                let v = self.number(8, 3).unwrap_or_default();
                self.push(char::from_u32(v).unwrap_or(DYN));
            }
            c => {
                self.push('\\');
                self.push(c);
            }
        }
    }

    fn push_str(&mut self, s: &str) {
        self.word.push_str(s);
        self.has_word = true;
    }

    /// Up to `max` digits of `radix` as a number; none when there is not one digit.
    fn number(&mut self, radix: u32, max: usize) -> Option<u32> {
        let mut v: Option<u32> = None;
        for _ in 0..max {
            let Some(d) = self.peek().and_then(|c| c.to_digit(radix)) else { break };
            v = Some(v.unwrap_or_default().saturating_mul(radix).saturating_add(d));
            self.i += 1;
        }
        v
    }

    fn double(&mut self) {
        self.has_word = true;
        while let Some(c) = self.next() {
            match c {
                '"' => break,
                '\\' => match self.next() {
                    Some(c @ ('$' | '`' | '"' | '\\')) => self.push(c),
                    Some('\n') | None => {}
                    Some(c) => {
                        self.push('\\');
                        self.push(c);
                    }
                },
                '$' => self.dollar(true),
                '`' => self.backtick(),
                c => self.push(c),
            }
        }
    }

    fn redirect(&mut self) {
        // `2>file`: the 2 is a file descriptor, not a word.
        if self.has_word && self.word.chars().all(|d| d.is_ascii_digit()) {
            self.word.clear();
            self.has_word = false;
        } else {
            self.end_word();
        }
        if self.peek() == Some('(') {
            self.i += 1;
            let inner = self.balanced('(', ')');
            self.sub(inner);
            return;
        }
        if self.c.get(self.i.wrapping_sub(1)) == Some(&'<') && self.peek() == Some('<') && self.c.get(self.i + 1) != Some(&'<') {
            self.i += 1;
            self.heredoc();
            return;
        }
        let mut dup = false;
        while let Some(c @ ('>' | '<' | '&' | '|')) = self.peek() {
            dup = c == '&';
            self.i += 1;
        }
        // `>&2`, `>&-`: a file descriptor, not a word.
        while dup && self.peek().is_some_and(|c| c.is_ascii_digit() || c == '-') {
            self.i += 1;
        }
    }

    /// After `<<`: the delimiter word, whose body is read at the next line break.
    fn heredoc(&mut self) {
        let strip_tabs = self.peek() == Some('-');
        self.i += usize::from(strip_tabs);
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.i += 1;
        }
        let (mut delim, mut quoted) = (String::new(), false);
        while let Some(c) = self.peek() {
            if c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>') {
                break;
            }
            self.i += 1;
            match c {
                '\'' | '"' => {
                    quoted = true;
                    while let Some(d) = self.next() {
                        if d == c {
                            break;
                        }
                        delim.push(d);
                    }
                }
                '\\' => {
                    quoted = true;
                    delim.extend(self.next());
                }
                c => delim.push(c),
            }
        }
        self.recording = true;
        self.heredocs.push(Heredoc { delim, quoted, strip_tabs, cmd_no: self.line_cmds.len() });
    }

    /// At the start of a line after a command that opened here-documents: read each body up to its delimiter. Fed
    /// to a shell (or never closed) a body is a script, read as commands; otherwise it is data, where an unquoted
    /// one can still run `$(...)` and backticks and nothing else is a command.
    fn heredoc_bodies(&mut self) {
        let docs = std::mem::take(&mut self.heredocs);
        for h in docs {
            let (mut body, mut closed) = (String::new(), false);
            while self.i < self.c.len() && !self.b.is_spent() {
                let start = self.i;
                while self.peek().is_some_and(|c| c != '\n') {
                    self.i += 1;
                    self.b.spend(1);
                }
                let line: String = self.c[start..self.i].iter().collect();
                self.i += usize::from(self.peek().is_some());
                let line_cmp = if h.strip_tabs { line.trim_start_matches('\t') } else { line.as_str() };
                if line_cmp == h.delim {
                    closed = true;
                    break;
                }
                body.push_str(&line);
                body.push('\n');
            }
            if !closed || self.feeds_shell(h.cmd_no) {
                self.items.push(Item::Sub(body));
            } else if !h.quoted {
                self.items.extend(expansions(&body, self.b));
            }
        }
        self.line_cmds.clear();
        self.recording = false;
    }

    /// Whether the here-document of the line's `n`th command is that command's input and it is a shell, or is piped
    /// into one (`cat <<E | bash`).
    fn feeds_shell(&mut self, n: usize) -> bool {
        let Some((words, piped)) = self.line_cmds.get(n) else { return false };
        let piped = *piped;
        let mut cands = vec![words.clone()];
        if piped && let Some((next, _)) = self.line_cmds.get(n + 1) {
            cands.push(next.clone());
        }
        cands.iter().any(|w| {
            steps(w, 0).iter().any(|s| match s {
                Step::Cmd(e) => matches!(e.prog.as_str(), "sh" | "bash" | "zsh" | "dash" | "ksh" | "ash" | "ssh"),
                Step::Script { scoped, .. } => !scoped,
                Step::Unreadable => true,
            })
        })
    }

    fn run(&mut self) {
        while let Some(c) = self.next() {
            match c {
                ' ' | '\t' | '\r' => self.end_word(),
                '\n' => {
                    self.end_cmd();
                    self.in_test = false;
                    self.heredoc_bodies();
                }
                '#' if !self.has_word => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.i += 1;
                    }
                }
                '\\' => match self.next() {
                    Some('\n') | None => {}
                    Some(c) => self.push(c),
                },
                '\'' => {
                    self.has_word = true;
                    while let Some(c) = self.next() {
                        if c == '\'' {
                            break;
                        }
                        self.push(c);
                    }
                }
                '"' => self.double(),
                '$' => self.dollar(false),
                '`' => self.backtick(),
                ';' => self.end_cmd(),
                '|' => {
                    self.end_cmd();
                    // `a | b` pipes; the halves of `||` do not.
                    let or = self.peek() == Some('|') || self.i >= 2 && self.c.get(self.i - 2) == Some(&'|');
                    if let (false, Some(last)) = (or, self.line_cmds.last_mut()) {
                        last.1 = true;
                    }
                }
                '&' if self.peek() == Some('>') => {
                    self.i += 1;
                    self.redirect();
                }
                '&' => self.end_cmd(),
                '>' | '<' if self.in_test => self.push(c),
                '>' | '<' => self.redirect(),
                // `(( ... ))` as a command, after `for`, `if`, `while`: arithmetic.
                '(' if !self.has_word && self.peek() == Some('(') && self.cmd.iter().all(|w| is_reserved(w)) && self.arithmetic() => {}
                '(' => {
                    self.end_cmd();
                    self.items.push(Item::Enter);
                }
                ')' => {
                    self.end_cmd();
                    self.items.push(Item::Leave);
                }
                c => self.push(c),
            }
        }
        self.end_cmd();
    }
}

/// Words that start a command without being it.
const RESERVED: &[&str] =
    &["if", "then", "else", "elif", "fi", "while", "until", "do", "done", "for", "select", "case", "esac", "!", "{", "}", "function"];

pub(super) fn is_reserved(w: &str) -> bool {
    RESERVED.contains(&w)
}

/// `NAME=value` (or `NAME+=value`) as the start of a command.
pub(super) fn is_assign(w: &str) -> bool {
    let Some((name, _)) = w.split_once('=') else { return false };
    let name = name.strip_suffix('+').unwrap_or(name);
    name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Builtins that set variables.
pub(super) fn is_decl(w: &str) -> bool {
    matches!(w, "export" | "declare" | "local" | "readonly" | "typeset")
}

/// A program as the shell finds it: without its folder, in lowercase (volumes without case tell `GIT` from `git` no
/// better than the shell does).
fn program(w: &str) -> String {
    w.rsplit('/').next().unwrap_or(w).to_lowercase()
}

/// A simple command with its program and arguments, unquoted.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Eff {
    pub prog: String,
    pub args: Vec<String>,
    /// Some other program started it (`timeout 30 x`), so it does not act on the shell itself (`cd`).
    pub via_runner: bool,
}

/// What a command line comes down to.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    Cmd(Eff),
    /// Shell text to read again; `scoped` when it runs in a child shell (`sh -c`), not this one (`eval`).
    Script {
        text: String,
        scoped: bool,
    },
    /// The program is a variable or a substitution: nothing says what runs.
    Unreadable,
}

/// A program that runs the command after its own flags.
struct Runner {
    name: &'static str,
    /// A word after the program that must come first (`uv run`, `docker exec`).
    sub: &'static [&'static str],
    /// Flags that take the next word as their value.
    values: &'static [&'static str],
    /// Words before the command that are not flags (`timeout 30`, `flock lock`).
    positional: usize,
    /// Flags that cancel `positional` (`taskset -c 0 cmd` has no mask).
    no_positional_if: &'static [&'static str],
    /// Flags whose value is shell text to run (`env -S`, `su -c`).
    script: &'static [&'static str],
    /// `NAME=value` words come before the command (`env`).
    assigns: bool,
}

const fn r(name: &'static str, values: &'static [&'static str], positional: usize) -> Runner {
    Runner { name, sub: &[], values, positional, no_positional_if: &[], script: &[], assigns: false }
}

const RUNNERS: &[Runner] = &[
    r("sudo", &["-u", "-g", "-h", "-p", "-U", "-C", "-D", "-r", "-t", "-T", "--user", "--group", "--host", "--prompt", "--chdir"], 0),
    r("doas", &["-u", "-C"], 0),
    Runner { script: &["-S", "--split-string"], assigns: true, ..r("env", &["-u", "--unset", "-C", "--chdir"], 0) },
    r("nohup", &[], 0),
    r("nice", &["-n", "--adjustment"], 0),
    r("ionice", &["-c", "-n", "-p", "-P", "-u"], 0),
    r("timeout", &["-k", "--kill-after", "-s", "--signal"], 1),
    r("stdbuf", &["-i", "-o", "-e", "--input", "--output", "--error"], 0),
    r("setsid", &[], 0),
    r("chronic", &[], 0),
    r("time", &["-f", "-o", "--format", "--output"], 0),
    r("caffeinate", &["-t", "-w"], 0),
    r("unbuffer", &[], 0),
    r("watch", &["-n", "--interval"], 0),
    r("flock", &["-w", "--timeout", "-E", "--conflict-exit-code"], 1),
    r("chroot", &["--userspec", "--groups"], 1),
    r("runuser", &["-u", "-g", "-G", "-s", "-l"], 0),
    Runner { script: &["-c", "--command"], ..r("su", &["-g", "-G", "-s", "-w"], 0) },
    Runner { script: &["-c", "--command"], ..r("script", &["-I", "-O", "-B", "-T", "-E", "-m", "-o"], 0) },
    r("parallel", &["-j", "-n", "-N", "-S", "-a", "--jobs", "--sshlogin", "--arg-file"], 0),
    r(
        "xargs",
        &[
            "-n",
            "-P",
            "-I",
            "-L",
            "-s",
            "-d",
            "-E",
            "-a",
            "-R",
            "-S",
            "--max-args",
            "--max-procs",
            "--max-lines",
            "--max-chars",
            "--delimiter",
            "--arg-file",
            "--eof",
        ],
        0,
    ),
    r("arch", &["-e", "-arch"], 0),
    Runner { no_positional_if: &["-c", "--cpu-list", "-p"], ..r("taskset", &["-c", "--cpu-list"], 1) },
    r("numactl", &["-N", "--cpunodebind", "-m", "--membind", "-C", "--physcpubind", "-p", "--preferred", "-i", "--interleave"], 0),
    r("strace", &["-e", "-o", "-p", "-s", "-u", "-E", "-P", "-b", "-I", "-a", "-O", "-S", "-D"], 0),
    r("busybox", &[], 0),
    Runner { sub: &["run"], ..r("uv", &["--with", "--project", "--directory", "--python", "-p", "--env-file", "--package", "--extra"], 0) },
    r("uvx", &["--from", "--with", "-p", "--python", "--index"], 0),
    Runner { script: &["-c", "--call"], ..r("npx", &["-p", "--package"], 0) },
    r(
        "systemd-run",
        &[
            "-p",
            "--property",
            "-u",
            "--unit",
            "-E",
            "--setenv",
            "-H",
            "--host",
            "-M",
            "--machine",
            "--working-directory",
            "--slice",
            "-d",
            "--description",
            "--uid",
            "--gid",
            "--nice",
        ],
        0,
    ),
    Runner { sub: &["exec"], ..r("direnv", &[], 1) },
    Runner { sub: &["exec", "run"], ..r("docker", DOCKER_VALUES, 1) },
    Runner { sub: &["exec", "run"], ..r("podman", DOCKER_VALUES, 1) },
];

const DOCKER_VALUES: &[&str] = &[
    "-e",
    "--env",
    "-u",
    "--user",
    "-w",
    "--workdir",
    "--name",
    "-v",
    "--volume",
    "-p",
    "--publish",
    "--network",
    "--env-file",
    "-l",
    "--label",
    "-h",
    "--hostname",
    "--mount",
    "--platform",
    "--entrypoint",
    "-H",
    "--host",
    "--context",
];

/// What follows a runner: the command, or shell text it runs.
enum Peeled<'a> {
    Rest(&'a [String]),
    Script(String),
    NotRunner,
}

fn peel<'a>(r: &Runner, args: &'a [String]) -> Peeled<'a> {
    let mut i = 0;
    let mut cancelled = false;
    // Flags and the words the runner takes before the command: only the first word that is neither is the command.
    let flags = |i: &mut usize, cancelled: &mut bool| -> Option<String> {
        while let Some(w) = args.get(*i) {
            if w == "--" {
                *i += 1;
                break;
            }
            if r.assigns && is_assign(w) {
                *i += 1;
                continue;
            }
            if !w.starts_with('-') || w.len() == 1 {
                break;
            }
            let (key, attached) = w.split_once('=').map_or((w.as_str(), None), |(k, v)| (k, Some(v)));
            *cancelled |= r.no_positional_if.contains(&key);
            if r.script.contains(&key) {
                return match attached {
                    Some(v) => Some(v.to_string()),
                    None => args.get(*i + 1).cloned().or(Some(String::new())),
                };
            }
            *i += if attached.is_none() && r.values.contains(&key) { 2 } else { 1 };
        }
        None
    };
    // Flags, then (for `uv run`, `docker exec`) the word that names the runner's mode, then flags again.
    let mut before_mode = !r.sub.is_empty();
    loop {
        if let Some(text) = flags(&mut i, &mut cancelled) {
            return Peeled::Script(text);
        }
        if !before_mode {
            break;
        }
        if !args.get(i).is_some_and(|w| r.sub.contains(&w.as_str())) {
            return Peeled::NotRunner;
        }
        i += 1;
        before_mode = false;
    }
    i += if cancelled { 0 } else { r.positional };
    Peeled::Rest(args.get(i..).unwrap_or_default())
}

/// The script of `sh -c script` (any cluster of flags with a `c`, `-o name` and long flags skipped).
fn shell_script(args: &[String]) -> Option<String> {
    let mut i = 0;
    let mut c = false;
    while let Some(w) = args.get(i) {
        if w == "-o" || w == "+o" || w == "--rcfile" || w == "--init-file" {
            i += 2;
        } else if w.starts_with("--") {
            i += 1;
        } else if (w.starts_with('-') || w.starts_with('+')) && w.len() > 1 {
            c |= w.starts_with('-') && w.contains('c');
            i += 1;
        } else {
            break;
        }
    }
    c.then(|| args.get(i).cloned().unwrap_or_default())
}

/// A word that names a program by something the shell computes.
fn computed(w: &str) -> bool {
    w.contains([DYN, '$', '`'])
}

/// The commands a simple command comes down to: itself, or what it runs behind assignments, prefixes
/// (`builtin`, `command`, `exec`), `eval`, `sh -c` and runners.
pub(super) fn steps(words: &[String], depth: usize) -> Vec<Step> {
    steps_in(words, depth, false)
}

fn steps_in(words: &[String], depth: usize, via_runner: bool) -> Vec<Step> {
    if depth > MAX_DEPTH {
        return vec![Step::Unreadable];
    }
    let start = words.iter().take_while(|w| is_reserved(w) || is_assign(w)).count();
    let Some(first) = words.get(start) else { return vec![] };
    if computed(first) {
        return vec![Step::Unreadable];
    }
    let prog = program(first);
    let args = &words[start + 1..];
    match prog.as_str() {
        "builtin" | "command" | "exec" => {
            let mut i = 0;
            while let Some(w) = args.get(i).filter(|w| w.starts_with('-') && w.len() > 1) {
                i += if prog == "exec" && w == "-a" { 2 } else { 1 };
            }
            return steps_in(args.get(i..).unwrap_or_default(), depth + 1, via_runner);
        }
        "eval" => return vec![Step::Script { text: args.join(" "), scoped: false }],
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "ash" => {
            if let Some(text) = shell_script(args) {
                return vec![Step::Script { text, scoped: true }];
            }
        }
        _ => {}
    }
    if let Some(r) = RUNNERS.iter().find(|r| r.name == prog) {
        match peel(r, args) {
            Peeled::Rest(rest) => return steps_in(rest, depth + 1, true),
            Peeled::Script(text) => return vec![Step::Script { text, scoped: true }],
            Peeled::NotRunner => {}
        }
    }
    let mut out = vec![Step::Cmd(Eff { prog: prog.clone(), args: args.to_vec(), via_runner })];
    if prog == "find" {
        let mut i = 0;
        while let Some(at) =
            args.get(i..).and_then(|a| a.iter().position(|w| matches!(w.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir")))
        {
            let from = i + at + 1;
            let len = args[from..].iter().position(|w| w == ";" || w == "+").unwrap_or(args.len() - from);
            out.extend(steps_in(&args[from..from + len], depth + 1, true));
            i = from + len;
        }
    }
    out
}

/// The folder a command is told to work in (`env -C d`, `tar -C d`, `make --directory=d`, `direnv exec d`), if it is.
pub(super) fn dir_arg(words: &[String]) -> Option<String> {
    for (i, w) in words.iter().enumerate() {
        if program(w) == "direnv"
            && let Some(at) = words[i + 1..].iter().position(|w| w == "exec")
        {
            return words[i + 1 + at + 1..].iter().find(|w| !w.starts_with('-')).cloned();
        }
        if matches!(w.as_str(), "-C" | "-D" | "--chdir" | "--directory" | "--working-directory") {
            return words.get(i + 1).cloned();
        }
        for long in ["--chdir=", "--directory=", "--working-directory="] {
            if let Some(v) = w.strip_prefix(long) {
                return Some(v.to_string());
            }
        }
        if let Some(v) = w.strip_prefix("-C").filter(|v| v.starts_with(['/', '~'])) {
            return Some(v.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lex(src: &str) -> Vec<Item> {
        super::lex(src, &mut Budget::new(src.len()))
    }

    fn cmds(src: &str) -> Vec<Vec<String>> {
        lex(src)
            .into_iter()
            .filter_map(|i| match i {
                Item::Cmd(w) => Some(w),
                _ => None,
            })
            .collect()
    }

    fn one(src: &str) -> Vec<String> {
        let mut c = cmds(src);
        assert_eq!(c.len(), 1, "{src}: {c:?}");
        c.remove(0)
    }

    fn ws(s: &[&str]) -> Vec<String> {
        s.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn quotes_and_backslashes_join_into_one_word() {
        assert_eq!(one("git pu\"\"sh"), ws(&["git", "push"]));
        assert_eq!(one(r"g\it 'pu'sh"), ws(&["git", "push"]));
        assert_eq!(one("cat ~/Hangar/'st'ate/x"), ws(&["cat", "~/Hangar/state/x"]));
        assert_eq!(one(r#"echo "a b" 'c d' e\ f"#), ws(&["echo", "a b", "c d", "e f"]));
        assert_eq!(one(r#"echo "a\$b\"c\d""#), ws(&["echo", r#"a$b"c\d"#]));
        assert_eq!(one("echo \"a\\\nb\" x\\\ny"), ws(&["echo", "ab", "xy"]));
        assert_eq!(one("echo ''"), ws(&["echo", ""]));
        assert_eq!(one("echo $'a\\tb\\x41\\101\\n'"), ws(&["echo", "a\tbAA\n"]));
        assert_eq!(one("echo $\"x y\""), ws(&["echo", "x y"]));
        assert_eq!(one("echo ${HOME}/x ${A:-b}"), ws(&["echo", "${HOME}/x", "${A:-b}"]));
        assert_eq!(one("echo $ a$"), ws(&["echo", "$", "a$"]));
        assert_eq!(one("echo a\\"), ws(&["echo", "a"]));
        assert_eq!(one("echo 'unterminated"), ws(&["echo", "unterminated"]));
        assert_eq!(one("echo $'\\x' $'\\1z' $'\\q' $'a\\"), ws(&["echo", "\\x", "\u{1}z", "\\q", "a"]));
        // r3 tripwire3-5: every escape bash knows; one it does not stays as written.
        assert_eq!(
            one("echo $'\\u0070\\U00000071\\u41\\a\\b\\e\\E\\f\\r\\v\\\\\\'\\\"\\?\\cA\\ud800'"),
            vec!["echo".to_string(), format!("pqA\u{7}\u{8}\u{1b}\u{1b}\u{c}\r\u{b}\\'\"?\u{1}{DYN}")]
        );
        assert_eq!(one("echo $'\\u' $'\\q'"), ws(&["echo", "\\u", "\\q"]));
        assert_eq!(one("echo $'\\cé' $'\\c"), ws(&["echo", "\\cé", "\\c"]));
    }

    #[test]
    fn a_here_document_body_is_data_and_the_lines_after_it_are_commands() {
        assert_eq!(cmds("cat <<'E'\n'\nE\nls x"), [ws(&["cat"]), ws(&["ls", "x"])]);
        assert_eq!(cmds("cat <<-E >o\n\t'\n\tE\nls"), [ws(&["cat", "o"]), ws(&["ls"])]);
        assert_eq!(cmds("cat <<-E\n  E\nE\nls"), [ws(&["cat"]), ws(&["ls"])], "only tabs are dropped");
        assert_eq!(cmds("cat <<A; cat <<\"B\"\na\nA\nb\nB\nls"), [ws(&["cat"]), ws(&["cat"]), ws(&["ls"])]);
        assert_eq!(cmds("cat <<  E\nx\nE"), [ws(&["cat"])]);
        assert_eq!(cmds("cat <<<E\nls"), [ws(&["cat", "E"]), ws(&["ls"])], "a here-string is not a here-document");
        // Never closed: what it swallowed is read as commands too.
        assert_eq!(lex("cat <<E\nnever ends\nls"), [Item::Cmd(ws(&["cat"])), Item::Sub("never ends\nls\n".into())]);
        assert_eq!(cmds("cat <<"), [ws(&["cat"])]);
        assert_eq!(lex("cat <<E\n$(a) `b` \\$(c) ${X:-$(d)}\nE\nls").len(), 5);
        assert_eq!(
            lex("cat <<E\n$(a) `b` \\$(c) ${X:-$(d)}\nE\nls"),
            [Item::Cmd(ws(&["cat"])), Item::Sub("a".into()), Item::Sub("b".into()), Item::Sub("d".into()), Item::Cmd(ws(&["ls"]))]
        );
        assert_eq!(lex("cat <<'E'\n$(a)\nE"), [Item::Cmd(ws(&["cat"]))]);
    }

    /// r4 tripwire4-1: `<<` in arithmetic and in `[[ ]]` is a shift and a comparison.
    #[test]
    fn a_shift_is_not_a_here_document() {
        for src in [
            "(( x = 1<<2 ))\ngit push",
            "((x=1<<2))\ngit push",
            "for ((i=1<<2;;)) do :; done\ngit push",
            "if (( 1<<2 )); then :; fi\ngit push",
            "x=$((1<<2))\ngit push",
            "echo $(( 1 << 2 ))\ngit push",
            "[[ a<<b ]]\ngit push",
            "[[ a << b && c >> d ]]\ngit push",
        ] {
            let last = cmds(src).pop().unwrap_or_default();
            assert_eq!(last, ws(&["git", "push"]), "{src}");
        }
        // Their substitutions still run; `((` that is not arithmetic is two subshells.
        assert_eq!(lex("(( x = $(a) ))"), [Item::Sub("a".into())]);
        assert_eq!(lex("echo $(( $(a) ))"), [Item::Sub("a".into()), Item::Cmd(vec!["echo".into(), DYN.to_string()])]);
        assert_eq!(lex("((a); b)"), [Item::Enter, Item::Enter, Item::Cmd(ws(&["a"])), Item::Leave, Item::Cmd(ws(&["b"])), Item::Leave]);
        assert_eq!(lex("((a) )"), [Item::Enter, Item::Enter, Item::Cmd(ws(&["a"])), Item::Leave, Item::Leave]);
        assert_eq!(lex("echo $((a)"), [Item::Sub("(a)".into()), Item::Cmd(vec!["echo".into(), DYN.to_string()])]);
        // A real here-document after them still is one.
        assert_eq!(cmds("(( 1 )); cat <<E\ngit push\nE\nls"), [ws(&["cat"]), ws(&["ls"])]);
        assert_eq!(cmds("[[ a ]]; cat <<E\nx\nE\nls"), [ws(&["[[", "a", "]]"]), ws(&["cat"]), ws(&["ls"])]);
    }

    /// r4 tripwire4-3: a here-document fed to a shell is a script.
    #[test]
    fn a_here_document_fed_to_a_shell_is_read_as_commands() {
        for src in [
            "bash <<'EOF'\ngit push\nEOF",
            "sh -s <<E\ngit push\nE",
            "sudo zsh <<E\ngit push\nE",
            "xargs sh <<E\ngit push\nE",
            "eval <<E\ngit push\nE",
            "cat <<'E' | bash\ngit push\nE",
            "cat <<E | sudo sh -s\ngit push\nE",
            "ssh h <<E\ngit push\nE",
            "$SH <<E\ngit push\nE",
            "cat <<A <<B | dash\nx\nA\ngit push\nB",
        ] {
            assert!(lex(src).iter().any(|i| matches!(i, Item::Sub(t) if t.contains("git push"))), "{src}");
        }
        for src in [
            "cat <<'E'\ngit push\nE",
            "git commit -F - <<E\ngit push\nE",
            "bash -c 'x' <<E\ngit push\nE",
            "cat <<E || bash\ngit push\nE",
            "cat <<E | cat\ngit push\nE\nbash",
            "python3 - <<E\ngit push\nE",
        ] {
            assert!(!lex(src).iter().any(|i| matches!(i, Item::Sub(t) if t.contains("git push"))), "{src}");
        }
    }

    /// r4 tripwire4-2: nothing a text nests costs more than its budget.
    #[test]
    fn the_work_one_text_may_cost_is_bounded() {
        let mut texts: Vec<String> = vec![
            format!("echo {}x{}", "${X:-".repeat(100_000), "}".repeat(100_000)),
            format!("echo {}x{}", "${${".repeat(50_000), "}}".repeat(50_000)),
            format!("echo {}x{}", "$((".repeat(50_000), "))".repeat(50_000)),
            "((".repeat(100_000),
            "(".repeat(300_000),
            "$(".repeat(100_000),
            "`".repeat(100_000),
            "'".repeat(100_000),
            "\"${".repeat(100_000),
            "cat <<E\n".repeat(50_000),
            "[".repeat(300_000),
        ];
        // A megabyte of random-looking shell.
        let (mut x, alphabet) = (0x2545_f491_4f6c_dd1du64, "ab $()`{}\"'\\;|&<>\n#[]=*".chars().collect::<Vec<_>>());
        texts.push(
            (0..1_000_000)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    alphabet[(x % alphabet.len() as u64) as usize]
                })
                .collect(),
        );
        for t in &texts {
            let mut b = Budget::new(t.len());
            let total = b.steps;
            let items = super::lex(t, &mut b);
            assert!(b.steps <= total, "work is only ever charged");
            // Read or not, it ends in work bounded by the budget; a text that ran out says so.
            assert_eq!(items.last() == Some(&Item::Unreadable), b.is_spent(), "{}", &t[..t.len().min(20)]);
        }
        assert!(super::lex(&texts[0], &mut Budget::new(texts[0].len())).contains(&Item::Unreadable));
        // Once spent, everything after it is unreadable at once.
        let mut b = Budget::new(0);
        assert!(!b.spend(usize::MAX));
        assert!(b.is_spent() && !b.spend(0));
        assert_eq!(super::lex("ls", &mut b), [Item::Unreadable]);
        // Nesting has its own limit, below the text's budget.
        let mut b = Budget::new(10_000);
        super::lex(&format!("{}x{}", "${X:-".repeat(MAX_NEST + 1), "}".repeat(MAX_NEST + 1)), &mut b);
        assert!(b.is_spent());
        let mut b = Budget::new(10_000);
        super::lex(&format!("{}x{}", "${X:-".repeat(MAX_NEST - 1), "}".repeat(MAX_NEST - 1)), &mut b);
        assert!(!b.is_spent());
    }

    #[test]
    fn a_parameter_expansion_can_run_a_command() {
        assert_eq!(lex("echo ${X:-$(a b)}"), [Item::Sub("a b".into()), Item::Cmd(vec!["echo".into(), "${X:-$(a b)}".into()])]);
        assert_eq!(lex("echo \"${X:-`a`}\""), [Item::Sub("a".into()), Item::Cmd(vec!["echo".into(), "${X:-`a`}".into()])]);
        assert_eq!(lex("echo ${X:-${Y:-$(a)}}"), [Item::Sub("a".into()), Item::Cmd(vec!["echo".into(), "${X:-${Y:-$(a)}}".into()])]);
        assert_eq!(lex("echo ${X:-\\$(a)}"), [Item::Cmd(vec!["echo".into(), "${X:-\\$(a)}".into()])]);
    }

    #[test]
    fn operators_newlines_and_redirects_split_commands() {
        assert_eq!(cmds("a; b && c || d | e & f\ng"), [ws(&["a"]), ws(&["b"]), ws(&["c"]), ws(&["d"]), ws(&["e"]), ws(&["f"]), ws(&["g"])]);
        assert_eq!(cmds("a;b"), [ws(&["a"]), ws(&["b"])]);
        assert_eq!(cmds("echo hi # not a command; x\nb a#c"), [ws(&["echo", "hi"]), ws(&["b", "a#c"])]);
        assert_eq!(cmds("cat <in >out 2>&1 &>all >>log <<<x arg"), [ws(&["cat", "in", "out", "all", "log", "x", "arg"])]);
        assert_eq!(cmds("echo 2>err a"), [ws(&["echo", "err", "a"])]);
        assert_eq!(cmds("a 'b;c'"), [ws(&["a", "b;c"])]);
        assert_eq!(cmds("a \"b|c\" d\\;e"), [ws(&["a", "b|c", "d;e"])]);
    }

    #[test]
    fn subshells_and_substitutions_are_items() {
        assert_eq!(lex("(cd x); ls"), [Item::Enter, Item::Cmd(ws(&["cd", "x"])), Item::Leave, Item::Cmd(ws(&["ls"]))]);
        assert_eq!(lex("cat $(echo hi)"), [Item::Sub("echo hi".into()), Item::Cmd(vec!["cat".into(), DYN.to_string()])]);
        assert_eq!(
            lex("echo \"a `x \\` y` b\" $(f \")\" (g))"),
            [
                Item::Sub("x ` y".into()),
                Item::Sub("f \")\" (g)".into()),
                Item::Cmd(vec!["echo".into(), format!("a {DYN} b"), DYN.to_string()])
            ]
        );
        assert_eq!(
            lex("diff <(a) >(b)"),
            [Item::Sub("a".into()), Item::Sub("b".into()), Item::Cmd(vec!["diff".into(), DYN.to_string(), DYN.to_string()])]
        );
        assert_eq!(lex("echo $(unterminated"), [Item::Sub("unterminated".into()), Item::Cmd(vec!["echo".into(), DYN.to_string()])]);
        assert_eq!(lex("echo $(a 'b)' c\\)d)"), [Item::Sub("a 'b)' c\\)d".into()), Item::Cmd(vec!["echo".into(), DYN.to_string()])]);
        assert_eq!(lex("echo $(a \"b\\\"c\")"), [Item::Sub("a \"b\\\"c\"".into()), Item::Cmd(vec!["echo".into(), DYN.to_string()])]);
        assert_eq!(lex("echo ${a}"), [Item::Cmd(ws(&["echo", "${a}"]))]);
        assert_eq!(lex(")"), [Item::Leave]);
        assert_eq!(lex(""), []);
    }

    fn progs(src: &str) -> Vec<String> {
        let mut out = vec![];
        for c in cmds(src) {
            for s in steps(&c, 0) {
                out.push(match s {
                    Step::Cmd(e) => format!("{} {}", e.prog, e.args.join(" ")).trim().to_string(),
                    Step::Script { text, scoped } => format!("script{}:{text}", if scoped { "(sub)" } else { "" }),
                    Step::Unreadable => "?".into(),
                });
            }
        }
        out
    }

    #[test]
    fn a_command_is_read_through_what_runs_it() {
        for (src, want) in [
            ("GIT push", "git push"),
            (r"\git push", "git push"),
            ("FOO=1 git push", "git push"),
            ("then git push", "git push"),
            ("/usr/bin/git push", "git push"),
            ("builtin cd /x", "cd /x"),
            ("command -p git push", "git push"),
            ("exec -a x git push", "git push"),
            ("exec git push", "git push"),
            ("timeout 30 git push", "git push"),
            ("timeout -k 5 --signal=KILL 30 git push", "git push"),
            ("timeout -- 30 git push", "git push"),
            ("sudo -n -u root git push", "git push"),
            ("sudo -n timeout 30 nice -n 5 git push", "git push"),
            ("env -i A=b -u X git push", "git push"),
            ("env -C ~/Hangar git push", "git push"),
            ("xargs -n1 -I{} git push", "git push"),
            ("xargs -I {} git push", "git push"),
            ("stdbuf -oL -e L git push", "git push"),
            ("arch -arm64 git push", "git push"),
            ("taskset 1 git push", "git push"),
            ("taskset -c 0,1 git push", "git push"),
            ("numactl -N 0 git push", "git push"),
            ("strace -f -o out git push", "git push"),
            ("busybox git push", "git push"),
            ("uv run --with x git push", "git push"),
            ("uv --offline run git push", "git push"),
            ("npx -p y git push", "git push"),
            ("systemd-run -p X=y --unit u git push", "git push"),
            ("direnv exec . git push", "git push"),
            ("docker exec -it -e A=b c git push", "git push"),
            ("docker -H h exec c git push", "git push"),
            ("podman run -v a:b img git push", "git push"),
            ("flock -w 5 lock git push", "git push"),
            ("time -p git push", "git push"),
            ("nohup git push", "git push"),
            ("watch -n 5 git push", "git push"),
            ("find . -exec git push {} \\;", "find . -exec git push {} ;\ngit push {}"),
            ("find . -execdir git push {} + -ok ls {} \\;", "find . -execdir git push {} + -ok ls {} ;\ngit push {}\nls {}"),
            ("find . -exec", "find . -exec"),
        ] {
            assert_eq!(progs(src).join("\n"), want, "{src}");
        }
        assert_eq!(progs("eval 'git push'"), ["script:git push"]);
        assert_eq!(progs("eval git push"), ["script:git push"]);
        assert_eq!(progs("bash -c 'git push' x"), ["script(sub):git push"]);
        assert_eq!(progs("/bin/zsh -lc 'git push'"), ["script(sub):git push"]);
        assert_eq!(progs("sh -o pipefail -c 'x' --norc"), ["script(sub):x"]);
        assert_eq!(progs("sudo bash --login -c x"), ["script(sub):x"]);
        assert_eq!(progs("env -S 'git push'"), ["script(sub):git push"]);
        assert_eq!(progs("env --split-string='git push'"), ["script(sub):git push"]);
        assert_eq!(progs("su -c 'git push' bob"), ["script(sub):git push"]);
        assert_eq!(progs("env -S"), ["script(sub):"]);
        assert_eq!(progs("bash script.sh"), ["bash script.sh"]);
        assert_eq!(progs("bash -c"), ["script(sub):"]);
        assert_eq!(progs("$GIT push"), ["?"]);
        assert_eq!(progs("$(which git) push"), ["?"]);
        assert_eq!(progs("sudo $X push"), ["?"]);
        assert_eq!(progs("sudo"), Vec::<String>::new());
        assert_eq!(progs("A=1"), Vec::<String>::new());
        assert_eq!(progs("docker ps"), ["docker ps"]);
        assert_eq!(progs("uv pip install"), ["uv pip install"]);
        assert_eq!(progs("git push -c x"), ["git push -c x"]);
        assert_eq!(progs("ls -"), ["ls -"]);
        assert_eq!(progs("env A=b"), Vec::<String>::new());
        // Too deep to read.
        let deep = (0..8).fold("git push".to_string(), |s, _| format!("sudo {s}"));
        assert_eq!(progs(&deep), ["?"]);
    }

    #[test]
    fn a_folder_flag_is_found_in_any_spelling() {
        for (cmd, want) in [
            ("env -C ~/Hangar cat x", Some("~/Hangar")),
            ("tar -C d -cf x", Some("d")),
            ("make --directory=d", Some("d")),
            ("make --directory d", Some("d")),
            ("sudo --chdir=/a ls", Some("/a")),
            ("x --working-directory /w", Some("/w")),
            ("tar -C/d", Some("/d")),
            ("tar -C~/d", Some("~/d")),
            ("tar -Cache", None),
            ("direnv exec /d git push", Some("/d")),
            ("direnv exec -v /d git push", Some("/d")),
            ("direnv reload", None),
            ("ls -la", None),
        ] {
            let w: Vec<String> = cmds(cmd).remove(0);
            assert_eq!(dir_arg(&w).as_deref(), want, "{cmd}");
        }
        assert_eq!(dir_arg(&ws(&["tar", "-C"])), None);
    }

    #[test]
    fn assignments_and_declarations_are_told_apart() {
        assert!(is_assign("A=b") && is_assign("_a1+=b") && is_assign("A="));
        assert!(!is_assign("=b") && !is_assign("1A=b") && !is_assign("a-b=c") && !is_assign("ab"));
        assert!(is_decl("export") && !is_decl("echo"));
        assert!(is_reserved("then") && !is_reserved("thence"));
    }
}
