//! `hangar-stand-in`: the stand-in for an AI tool in the engine's tests (#66).
//!
//! A test copies this binary to wherever the tool should be (`bin/claude`) and writes what it
//! says next to it, in `<path>.says` (JSON). It behaves the same on every platform: no shell, so
//! no `/bin/sh` that differs between macOS and Linux. Never used outside tests.
//!
//! ```json
//! { "rules": [ { "args": "--version", "say": "tool 1.0.0\n" } ], "default": "", "sleep_ms": 0,
//!   "count_file": "/path", "ready_file": "/path", "say_ready": "tool 3.1.4\n" }
//! ```
//!
//! - `rules`: the first whose `args` is a prefix of the arguments joined by spaces (or whose
//!   `contains` is anywhere in them) prints `say`; otherwise `default` is printed. A rule may also
//!   print `stderr` (`{prog}` is the file name of the first argument after `--`, `{last}` the last
//!   argument), end with its own `exit`, or `run` the arguments after `--` as a program and end as
//!   it does (a sandbox that lets a command through).
//! - `sleep_ms`: waits first.
//! - `count_file`: one line is appended to it for every start.
//! - `ready_file`: when it exists, `say_ready` is printed instead of anything else.
//! - `exit`: the exit status (default 0).
//! - `args_file`: the arguments are written to it, joined by spaces.
//! - `config_file`: the file named after a `-K` argument is copied to it (what a `curl` was told).
//! - `output_body`: written to the file named after an `--output` argument.

use std::io::Write;
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args_os();
    let me = args.next().map(PathBuf::from).or_else(|| std::env::current_exe().ok()).unwrap_or_default();
    let args: Vec<String> = args.map(|a| a.to_string_lossy().into_owned()).collect();
    let joined = args.join(" ");
    let after = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let mut sidecar = me.clone().into_os_string();
    sidecar.push(".says");
    let says: serde_json::Value = std::fs::read_to_string(&sidecar).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let text = |key: &str| says.get(key).and_then(|v| v.as_str()).map(str::to_string);
    if let Some(ms) = says.get("sleep_ms").and_then(serde_json::Value::as_u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    if let Some(path) = text("count_file") {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "ran");
        }
    }
    if let Some(path) = text("args_file") {
        let _ = std::fs::write(path, format!("{joined}\n"));
    }
    if let (Some(path), Some(config)) = (text("config_file"), after("-K")) {
        let _ = std::fs::copy(config, path);
    }
    if let (Some(body), Some(out)) = (text("output_body"), after("--output")) {
        let _ = std::fs::write(out, body);
    }
    let code = says.get("exit").and_then(serde_json::Value::as_i64).unwrap_or(0) as i32;
    if let (Some(ready), Some(say)) = (text("ready_file"), text("say_ready")) {
        if std::path::Path::new(&ready).exists() {
            finish(&say, code);
        }
    }
    let rule = says.get("rules").and_then(|r| r.as_array()).and_then(|rules| {
        rules.iter().find(|r| {
            r.get("args").and_then(|a| a.as_str()).is_some_and(|a| joined.starts_with(a))
                || r.get("contains").and_then(|a| a.as_str()).is_some_and(|a| joined.contains(a))
        })
    });
    let after_dashes: Vec<&String> = args.iter().skip_while(|a| *a != "--").skip(1).collect();
    if rule.and_then(|r| r.get("run")).and_then(serde_json::Value::as_bool) == Some(true) {
        let Some((program, rest)) = after_dashes.split_first() else {
            let _ = writeln!(std::io::stderr(), "hangar-stand-in: `run` needs a program after `--` in: {joined}");
            std::process::exit(2);
        };
        let status = std::process::Command::new(program).args(rest).status().ok().and_then(|s| s.code()).unwrap_or(127);
        std::process::exit(status);
    }
    let stderr = rule.and_then(|r| r.get("stderr")).and_then(|s| s.as_str()).or_else(|| says.get("stderr").and_then(|s| s.as_str()));
    if let Some(err) = stderr {
        let prog = after_dashes.first().and_then(|p| std::path::Path::new(p).file_name()).map(|n| n.to_string_lossy().into_owned());
        let err = err.replace("{prog}", &prog.unwrap_or_default()).replace("{last}", args.last().map_or("", String::as_str));
        let _ = std::io::stderr().write_all(err.as_bytes());
    }
    let code = rule.and_then(|r| r.get("exit")).and_then(serde_json::Value::as_i64).map_or(code, |c| c as i32);
    let out = rule.and_then(|r| r.get("say")).and_then(|s| s.as_str()).map(str::to_string).or_else(|| text("default")).unwrap_or_default();
    finish(&out, code);
}

/// Say `out`, flushed, and exit with `code`.
fn finish(out: &str, code: i32) -> ! {
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(out.as_bytes());
    let _ = stdout.flush();
    std::process::exit(code);
}
