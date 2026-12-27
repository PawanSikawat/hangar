//! Programs Hangar itself starts, outside any sandbox, with the owner's
//! rights (`claude`, `codex`, `agy`, a command action, an event source, a
//! check, `git`, `gh`, Hangar's own binary), and the write grants that could replace one (#40
//! Y5-F06). Rule 5: never run anything an agent can write. A run that may
//! write the folder a program lives in, or a folder earlier on `PATH` than
//! the one it was found in, could plant its own copy and Hangar would run it.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::registry::Registry;
use crate::spec::automation::{EventSourceSpec, ExecutorSpec, TriggerSpec};

/// Programs Hangar starts by name through `PATH` for its own work (it stops processes by system call, so no `kill`; #88 R08-F001):
/// the browser opener (`open`, `xdg-open`; it is handed the one-time sign-in page), and on WSL the programs that open a
/// page in the Windows browser (#88 T13-F006).
fn helpers(wsl: bool) -> Vec<&'static str> {
    let mut v = if cfg!(target_os = "macos") { vec!["ps", "lsof", "osascript", "open"] } else { vec!["ps", "lsof", "xdg-open"] };
    if wsl {
        v.extend(["wslview", "wslpath", "explorer.exe", "setsid"]);
    }
    v
}

/// The folder a program is run from that `grant` (a folder a run may write)
/// covers, if any: the program's own path when it has a `/`, else the
/// `PATH` folders searched for it (up to the one holding it; all when it is
/// not found), so a copy planted in any of them could win. The program's file
/// is judged by where it really is (a link in a `PATH` folder into a grant is
/// covered), and so is the interpreter a script names on its first line (#40 Z3-F08).
pub fn covered_by(grant: &Path, program: &str, base: &Path, path_var: &OsStr) -> Option<PathBuf> {
    let (covered, found) = search(grant, program, base, path_var);
    if covered.is_some() {
        return covered;
    }
    let interpreter = interpreter_of(&found?)?;
    search(grant, &interpreter, base, path_var).0
}

/// Where `program` is looked for: the folder or file `grant` covers, and the file found.
fn search(grant: &Path, program: &str, base: &Path, path_var: &OsStr) -> (Option<PathBuf>, Option<PathBuf>) {
    if program.contains('/') {
        let p = crate::paths::resolve(program, base);
        return (crate::paths::within(&p, grant).then(|| p.clone()), is_executable(&p).then_some(p));
    }
    for dir in std::env::split_paths(path_var) {
        // An empty `PATH` entry means the current folder.
        let dir = if dir.as_os_str().is_empty() { base.to_path_buf() } else { dir };
        if crate::paths::within(&dir, grant) {
            return (Some(dir), None);
        }
        let file = dir.join(program);
        if is_executable(&file) {
            // `within` resolves the last component, so a link into the grant shows here.
            return (crate::paths::within(&file, grant).then(|| file.clone()), Some(file));
        }
    }
    (None, None)
}

/// The program a script's `#!` line names (`/usr/bin/env node` names `node`), if it has one.
/// Only the first line is read, as bytes, so text further on (in any encoding) never hides it.
fn interpreter_of(file: &Path) -> Option<String> {
    use std::io::Read as _;
    let mut head = [0u8; 512];
    let n = std::fs::File::open(file).ok()?.read(&mut head).ok()?;
    let first_line = head[..n].split(|b| *b == b'\n').next()?;
    let line = String::from_utf8_lossy(first_line.strip_prefix(b"#!")?).into_owned();
    let mut words = line.split_whitespace();
    let first = words.next()?;
    if Path::new(first).file_name() != Some(OsStr::new("env")) {
        return Some(first.to_string());
    }
    // `env`'s own options: those that take the next word, `-S` (whose string's first word is
    // the program, attached or not), `--` and assignments.
    loop {
        let w = words.next()?;
        match w {
            "-u" | "-C" | "-P" | "--unset" | "--chdir" => {
                words.next()?;
            }
            "--" => return words.next().map(str::to_string),
            w if w.len() > 2 && w.starts_with("-S") => return Some(w[2..].to_string()),
            w if w.starts_with("--split-string=") => return w.split_once('=').map(|(_, p)| p.to_string()).filter(|p| !p.is_empty()),
            w if w.starts_with('-') || w.contains('=') => {}
            w => return Some(w.to_string()),
        }
    }
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Every program the home has Hangar start outside a sandbox, with the
/// folder its relative path is read from: the AI tools, command actions,
/// executors, event sources, checks, `git` / `gh` / `curl` for knowledge sources, and the browser opener.
pub fn programs(reg: &Registry) -> Vec<(String, PathBuf)> {
    use crate::enums::Agent;
    let root = reg.layout.root().to_path_buf();
    let mut out: Vec<(String, PathBuf)> = Agent::ALL.iter().map(|a| (reg.settings.binary(*a), root.clone())).collect();
    // Hangar's own binary is the approver and tool server Claude Code starts
    // outside its sandbox, and the helpers Hangar starts by name for process
    // and notification work (#40 Z3-F04).
    if let Some(me) = std::env::current_exe().ok().and_then(|p| p.to_str().map(str::to_string)) {
        out.push((me, root.clone()));
    }
    out.extend(helpers(crate::wsl::detect().is_wsl()).into_iter().map(|h| (h.to_string(), root.clone())));
    fn add(out: &mut Vec<(String, PathBuf)>, c: &[String], base: &Path) {
        if let Some(first) = c.first() {
            out.push((first.clone(), base.to_path_buf()));
        }
    }
    for a in reg.actions.values() {
        if let crate::spec::action::ActionKind::Command { command, .. } = &a.kind {
            add(&mut out, command, &root);
        }
    }
    for c in reg.connectors.values() {
        if let Some(check) = &c.check {
            add(&mut out, &check.command, &root);
        }
    }
    for a in reg.automations.values() {
        if let Some(ExecutorSpec::Command { command }) = &a.spec.executor {
            add(&mut out, command, &a.dir);
        }
        if let TriggerSpec::Event { source: EventSourceSpec::Command { command, .. }, .. } = &a.spec.trigger {
            add(&mut out, command, &a.dir);
        }
        for check in &a.spec.health {
            add(&mut out, &check.command, &a.dir);
        }
        // Hangar-run tools (`run_by: hangar`) are started by Hangar, not the run.
        for t in &a.spec.capabilities.tools {
            if let crate::spec::automation::ToolSpec::Hangar(h) = t {
                out.push((h.name.clone(), root.clone()));
            }
        }
    }
    for k in reg.knowledge.values() {
        for s in &k.spec.sources {
            match s {
                crate::spec::knowledge::SourceSpec::Git { .. } => out.push(("git".into(), root.clone())),
                crate::spec::knowledge::SourceSpec::Github { .. } => out.push(("gh".into(), root.clone())),
                // A URL source is fetched with the configured `curl`.
                crate::spec::knowledge::SourceSpec::Url { .. } => out.push((reg.settings.curl_binary.clone(), root.clone())),
                _ => {}
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn exe(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir).expect("mkdir");
        std::fs::write(dir.join(name), "#!/bin/sh\n").expect("write");
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    #[test]
    fn a_grant_that_covers_where_a_program_is_found_or_searched_is_caught() {
        let t = tempfile::tempdir().expect("tempdir");
        let (early, late, other, project) = (t.path().join("early"), t.path().join("late"), t.path().join("other"), t.path().join("proj"));
        exe(&late, "gh");
        std::fs::create_dir_all(&early).expect("mkdir");
        std::fs::create_dir_all(&other).expect("mkdir");
        exe(&project.join(".venv/bin"), "tool");
        let path = std::env::join_paths([&early, &late]).expect("PATH");
        let cov = |grant: &Path, prog: &str| covered_by(grant, prog, t.path(), &path);
        // A folder searched before the one holding `gh` could shadow it.
        assert_eq!(cov(&early, "gh"), Some(early.clone()));
        assert_eq!(cov(t.path(), "gh"), Some(early.clone()), "a parent of PATH folders covers them");
        // The folder holding it, and nothing after it.
        assert_eq!(cov(&late, "gh"), Some(late.clone()));
        assert_eq!(cov(&other, "gh"), None);
        // Not found anywhere: every PATH folder was searched.
        assert_eq!(cov(&late, "nothing"), Some(late.clone()));
        // Found in the first folder: later ones are never reached.
        exe(&early, "git");
        assert_eq!(cov(&late, "git"), None);
        assert_eq!(cov(&early, "git"), Some(early.clone()));
        // A program given by path is covered by a grant over it, at `..` spellings too.
        let tool = project.join(".venv/bin/tool");
        assert_eq!(cov(&project, tool.to_str().expect("utf8")), Some(tool.clone()));
        assert!(cov(&project, "./proj/.venv/bin/../bin/tool").is_some());
        assert_eq!(cov(&other, tool.to_str().expect("utf8")), None);
        // An empty PATH entry is the working folder.
        let cwd_path = std::env::join_paths([PathBuf::new()]).expect("PATH");
        assert_eq!(covered_by(&other, "gh", &other, &cwd_path), Some(other.clone()));
    }

    #[test]
    fn a_link_in_a_path_folder_into_a_grant_and_a_script_interpreter_in_one_are_caught() {
        let t = tempfile::tempdir().expect("tempdir");
        let (bin, tools, other) = (t.path().join("bin"), t.path().join("work/tools"), t.path().join("other"));
        exe(&tools, "codex");
        std::fs::create_dir_all(&bin).expect("mkdir");
        std::fs::create_dir_all(&other).expect("mkdir");
        std::os::unix::fs::symlink(tools.join("codex"), bin.join("codex")).expect("link");
        let path = std::env::join_paths([&bin]).expect("PATH");
        let cov = |grant: &Path, prog: &str| covered_by(grant, prog, t.path(), &path);
        // The folder is not granted, but the file the link leads to is.
        assert_eq!(cov(&t.path().join("work"), "codex"), Some(bin.join("codex")));
        assert_eq!(cov(&other, "codex"), None);
        // A script's interpreter: `env node` and a direct path, found through PATH or given whole.
        exe(&tools, "node");
        std::fs::write(bin.join("tool"), "#!/usr/bin/env -S node --flag\n").expect("script");
        std::fs::set_permissions(bin.join("tool"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let path = std::env::join_paths([&bin, &tools]).expect("PATH");
        assert_eq!(covered_by(&other, "tool", t.path(), &path), None);
        let p = format!("#!{}/node\n", tools.display());
        std::fs::write(bin.join("direct"), p).expect("script");
        std::fs::set_permissions(bin.join("direct"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert_eq!(covered_by(&tools, "direct", t.path(), &path), Some(tools.join("node")), "a granted interpreter is reported");
        assert_eq!(covered_by(&tools, "tool", t.path(), &path), Some(tools.clone()), "env's program is searched in PATH");
        // Not a script, not executable, unreadable: nothing to follow.
        std::fs::write(bin.join("binary"), "ELF").expect("binary");
        assert_eq!(interpreter_of(&bin.join("binary")), None);
        assert_eq!(interpreter_of(&bin.join("missing")), None);
        std::fs::write(bin.join("env"), "#!/usr/bin/env\n").expect("env");
        assert_eq!(interpreter_of(&bin.join("env")), None);
        // Text after the first line in any encoding, cut mid-character, hides nothing.
        let mut odd = b"#!/usr/bin/env node\n# caf".to_vec();
        odd.extend([0xc3, 0xa9, 0xff, 0xfe]);
        odd.resize(600, b'x');
        std::fs::write(bin.join("odd"), odd).expect("odd");
        assert_eq!(interpreter_of(&bin.join("odd")).as_deref(), Some("node"));
        // env's options that take a word, `-S` attached or not, `--` and assignments.
        for (line, want) in [
            ("#!/usr/bin/env -u NAME node", Some("node")),
            ("#!/usr/bin/env -C /tmp -i A=1 python3 -u", Some("python3")),
            ("#!/usr/bin/env -P /opt/bin ruby", Some("ruby")),
            ("#!/usr/bin/env -Snode --flag", Some("node")),
            ("#!/usr/bin/env --split-string=perl -w", Some("perl")),
            ("#!/usr/bin/env --split-string=", None),
            ("#!/usr/bin/env --unset NAME -- deno run", Some("deno")),
            ("#!/usr/bin/env --unset=NAME bun", Some("bun")),
            ("#!/usr/bin/env -u", None),
        ] {
            std::fs::write(bin.join("s"), format!("{line}\n")).expect("script");
            assert_eq!(interpreter_of(&bin.join("s")).as_deref(), want, "{line}");
        }
    }

    #[test]
    fn the_browser_opener_is_listed_and_the_windows_ones_on_wsl() {
        assert!(helpers(false).contains(if cfg!(target_os = "macos") { &"open" } else { &"xdg-open" }));
        assert!(!helpers(false).contains(&"wslview"));
        for p in ["wslview", "wslpath", "explorer.exe", "setsid"] {
            assert!(helpers(true).contains(&p), "{p}");
        }
    }
}
