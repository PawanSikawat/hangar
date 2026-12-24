//! `hangar open` (#10): a one-time sign-in link for the running app, and
//! signing every browser out.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn hangar(home: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(BIN).arg("--home").arg(home).args(args).output().expect("runs");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn open_prints_a_one_time_link_to_where_hangar_listens() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));

    // Not running: no link, no code, a non-zero exit (#40 Y4-F05), even with a stale serve.json.
    let (ok, out) = hangar(&home, &["open", "--print"]);
    assert!(!ok && out.contains("Hangar is not running: start it with `hangar serve`"), "{out}");
    hangar_engine::authority::started(&home, "127.0.0.1:7990").expect("started");
    let (ok, out) = hangar(&home, &["open", "--print"]);
    assert!(!ok && out.contains("not running"), "{out}");
    assert!(!home.join(hangar_engine::authority::CODE_FILE).exists(), "no code was written for nothing");
    hangar_engine::authority::stopped(&home);
    assert!(hangar_engine::authority::serving(&home).is_none(), "a stop forgets the address");

    // Running (this test holds the home's lock, as `serve` does): the address from hangar.yaml.
    let _serving = hangar_engine::authority::lock_home(&home).expect("lock");
    let (ok, out) = hangar(&home, &["open", "--print"]);
    assert!(ok, "{out}");
    let code = out.trim().strip_prefix("http://127.0.0.1:7878/#auth=").unwrap_or_else(|| panic!("{out}"));
    assert!(code.len() == 64 && code.chars().all(|c| c.is_ascii_hexdigit()), "{code}");
    use std::os::unix::fs::PermissionsExt as _;
    let file = home.join(hangar_engine::authority::CODE_FILE);
    assert_eq!(std::fs::metadata(&file).expect("the code file").permissions().mode() & 0o777, 0o600);
    assert!(!std::fs::read_to_string(&file).expect("read").contains(code), "only the code's hash is written");

    // Serving: the address the server said it listens on.
    hangar_engine::authority::started(&home, "127.0.0.1:7990").expect("started");
    let (ok, out) = hangar(&home, &["open", "--print"]);
    assert!(ok && out.starts_with("http://127.0.0.1:7990/#auth="), "{out}");

    // A session, then signing every browser out from the terminal.
    let code = out.trim().rsplit('=').next().expect("code").to_string();
    let token = hangar_engine::authority::claim(&home, &code, "Safari").expect("a session");
    let (ok, out) = hangar(&home, &["open", "--rotate"]);
    assert!(ok && out.contains("Signed 1 browser session(s) out."), "{out}");
    assert!(!hangar_engine::authority::check(&home, &token));
}

/// The sign-in link a page forwards to.
fn link_in(page: &str) -> String {
    let rest = page.split("location.replace(\"").nth(1).unwrap_or_default();
    rest.split('"').next().unwrap_or_default().to_string()
}

/// Whether `s` holds 64 hex characters in a row (a code, or a token).
fn has_hex64(s: &str) -> bool {
    let mut run = 0;
    for c in s.chars() {
        run = if c.is_ascii_hexdigit() { run + 1 } else { 0 };
        if run >= 64 {
            return true;
        }
    }
    false
}

/// A raw HTTP request to the served app (no client library in the tests).
fn http(addr: &str, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> String {
    use std::io::{Read as _, Write as _};
    let mut s = std::net::TcpStream::connect(addr).expect("connect");
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).expect("send");
    let mut out = String::new();
    s.read_to_string(&mut out).expect("read");
    out
}

#[test]
fn serve_open_signs_the_browser_in_on_the_port_it_bound() {
    // Inside WSL the opener is the Windows browser's (the next test): this one is for macOS and Linux.
    if hangar_core::wsl::detect().is_wsl() {
        return;
    }
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    std::fs::write(home.join("hangar.yaml"), "notifications: false\ndescribe: off\n").expect("settings");
    // A stand-in browser: `open` (or `xdg-open`) records its whole command line
    // (what `ps` shows other users), and reads the page it was given while that exists (#40 Z2-F02).
    let bin = t.path().join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    let (argv, pages, modes) = (t.path().join("argv.txt"), t.path().join("pages.txt"), t.path().join("modes.txt"));
    for name in ["open", "xdg-open"] {
        use std::os::unix::fs::PermissionsExt as _;
        let p = bin.join(name);
        // The modes are listed before the page is copied out: once the test has the page, it
        // spends the code and Hangar removes the page, which a slow `ls` would then miss.
        let script = format!(
            "#!/bin/sh\nfor page; do :; done\necho \"$0 $*\" >> '{}'\nls -ld \"$page\" \"$(dirname \"$page\")\" >> '{}'\ncat \"$page\" >> '{}'\n",
            argv.display(),
            modes.display(),
            pages.display()
        );
        std::fs::write(&p, script).expect("opener");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let opened = pages;
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let mut server = Command::new(BIN)
        .arg("--home")
        .arg(&home)
        .args(["serve", "--open", "--listen", "127.0.0.1:0"])
        .env("PATH", &path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("serve");
    let page = (0..200)
        .find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            std::fs::read_to_string(&opened).ok().filter(|s| s.contains("location.replace"))
        })
        .unwrap_or_default();
    let link = link_in(&page);
    let link = link.as_str();
    let (addr, code) = link.strip_prefix("http://").and_then(|r| r.split_once("/#auth=")).unwrap_or_else(|| panic!("{link:?}"));
    assert!(!addr.ends_with(":0"), "the link names the port it bound: {addr}");

    // The page trades the code for a session, which then reads.
    let res =
        http(addr, "POST", "/api/session", &[("X-Hangar", "1"), ("Content-Type", "application/json")], &format!("{{\"code\":\"{code}\"}}"));
    assert!(res.starts_with("HTTP/1.1 200"), "{res}");
    let token = res.split("\"token\":\"").nth(1).and_then(|r| r.split('"').next()).expect("a token").to_string();
    assert!(http(addr, "GET", "/api/runs", &[("X-Hangar-Token", &token)], "").starts_with("HTTP/1.1 200"));
    assert!(http(addr, "GET", "/api/runs", &[], "").starts_with("HTTP/1.1 403"));

    // `hangar open` later: another page, to the same address, opened in the default browser
    // (Safari when none was chosen); the page goes once the code is spent.
    let nobody = t.path().join("nobody");
    let child = Command::new(BIN)
        .arg("--home")
        .arg(&home)
        .arg("open")
        .env("PATH", &path)
        .env("HOME", &nobody)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("open");
    let links = (0..200)
        .find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let all = std::fs::read_to_string(&opened).unwrap_or_default();
            (all.matches("location.replace").count() == 2).then_some(all)
        })
        .expect("a second page was opened");
    let second = link_in(links.rsplit("<!doctype").next().expect("page"));
    let code2 = second.strip_prefix(&format!("http://{addr}/#auth=")).unwrap_or_else(|| panic!("{second}"));
    let res = http(
        addr,
        "POST",
        "/api/session",
        &[("X-Hangar", "1"), ("Content-Type", "application/json")],
        &format!("{{\"code\":\"{code2}\"}}"),
    );
    assert!(res.starts_with("HTTP/1.1 200"), "{res}");
    let out = child.wait_with_output().expect("open ended");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains(&format!("Opening Hangar at http://{addr}")), "{said}");
    assert!(
        std::fs::read_dir(home.join(hangar_engine::authority::OPEN_DIR)).expect("dir").next().is_none(),
        "the pages are gone once their codes are spent"
    );

    // What `ps` could show (the opener's command line) never holds a code, and the
    // page it was given is private (#40 Z2-F02).
    let seen = std::fs::read_to_string(&argv).expect("argv");
    assert!(!seen.contains("auth=") && !has_hex64(&seen), "no sign-in code in argv: {seen}");
    assert!(seen.lines().any(|l| l.contains("/state/open/") && l.ends_with(".html")), "{seen}");
    if cfg!(target_os = "macos") {
        assert!(seen.lines().any(|l| l.contains(" -b com.apple.Safari ")), "opened in the browser, not the .html handler: {seen}");
    }

    // No browser could be started: `hangar open` says how to sign in instead.
    let broken = t.path().join("broken");
    std::fs::create_dir_all(&broken).expect("broken");
    for name in ["open", "xdg-open"] {
        use std::os::unix::fs::PermissionsExt as _;
        let p = broken.join(name);
        std::fs::write(&p, "#!/bin/sh\nexit 1\n").expect("opener");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let out = Command::new(BIN)
        .arg("--home")
        .arg(&home)
        .arg("open")
        .env("PATH", format!("{}:/usr/bin:/bin", broken.display()))
        .env("HOME", &nobody)
        .output()
        .expect("open");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains("hangar open --print"), "{said}");
    let modes = std::fs::read_to_string(&modes).expect("modes");
    assert!(modes.lines().any(|l| l.starts_with("-rw-------") && l.contains(".html")), "{modes}");
    assert!(modes.lines().any(|l| l.starts_with("drwx------") && l.ends_with("state/open")), "{modes}");

    let _ = Command::new("kill").args(["-INT", &server.id().to_string()]).status();
    let _ = server.wait();
}

/// A stand-in program that records what it was started with, and exits `exit`.
fn stand_in(dir: &std::path::Path, name: &str, exit: i32, record: &std::path::Path) {
    stand_in_saying(dir, name, exit, record, "");
}

/// [`stand_in`] that also prints `says` (what `wslpath` answers).
fn stand_in_saying(dir: &std::path::Path, name: &str, exit: i32, record: &std::path::Path, says: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    let p = dir.join(name);
    std::fs::write(
        &p,
        format!(
            "#!/bin/sh\necho \"$0 $*\" >> '{}'\n{}exit {exit}\n",
            record.display(),
            if says.is_empty() { String::new() } else { format!("echo '{says}'\n") }
        ),
    )
    .expect("stand-in");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

/// #81: under WSL (simulated with the debug build's `HANGAR_TEST_WSL_OSRELEASE`) `serve --open` and `hangar open` give the
/// Windows browser's opener the page's path and nothing else: no link, no code, on any command line. `wslview` first;
/// when it fails, `explorer.exe` with the Windows path, and `hangar open` says what to do if no browser appeared.
#[test]
fn on_wsl_the_windows_browser_is_given_the_pages_path_and_never_the_link() {
    const WSL: &str = "5.15.0-microsoft-standard-WSL2";
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    std::fs::write(home.join("hangar.yaml"), "notifications: false\ndescribe: off\n").expect("settings");
    let (view, argv) = (t.path().join("view"), t.path().join("argv.txt"));
    std::fs::create_dir_all(&view).expect("dir");
    stand_in(&view, "wslview", 0, &argv);
    let path = format!("{}:/usr/bin:/bin", view.display());
    let mut server = Command::new(BIN)
        .arg("--home")
        .arg(&home)
        .args(["serve", "--open", "--listen", "127.0.0.1:0"])
        .env("PATH", &path)
        .env("HANGAR_TEST_WSL_OSRELEASE", WSL)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("serve");
    let seen = (0..200)
        .find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            std::fs::read_to_string(&argv).ok().filter(|s| s.ends_with('\n'))
        })
        .unwrap_or_default();
    assert!(seen.lines().count() == 1 && seen.contains("/state/open/") && seen.trim_end().ends_with(".html"), "{seen}");
    assert!(!seen.contains("auth=") && !seen.contains("http") && !has_hex64(&seen), "no link on the command line: {seen}");

    // `hangar open`, with a `wslview` that fails: `explorer.exe` gets the Windows path (from `wslpath`), and since it cannot
    // say whether a browser opened, the owner is told what to do if none did.
    let fallback = t.path().join("fallback");
    std::fs::create_dir_all(&fallback).expect("dir");
    let argv2 = t.path().join("argv2.txt");
    stand_in(&fallback, "wslview", 3, &argv2);
    stand_in(&fallback, "explorer.exe", 1, &argv2);
    stand_in_saying(&fallback, "wslpath", 0, &argv2, "C:\\x\\page.html");
    let out = Command::new(BIN)
        .arg("--home")
        .arg(&home)
        .arg("open")
        .env("PATH", format!("{}:/usr/bin:/bin", fallback.display()))
        .env("HANGAR_TEST_WSL_OSRELEASE", WSL)
        .output()
        .expect("open");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains("If no browser opened, run `hangar open --print`"), "{said}");
    let seen = std::fs::read_to_string(&argv2).expect("argv");
    assert!(seen.lines().any(|l| l.contains("wslview ")) && seen.lines().any(|l| l.contains("explorer.exe ")), "{seen}");
    assert!(!seen.contains("auth=") && !seen.contains("http") && !has_hex64(&seen), "no link on any command line: {seen}");

    let _ = Command::new("kill").args(["-INT", &server.id().to_string()]).status();
    let _ = server.wait();
}
