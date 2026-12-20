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
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    std::fs::write(home.join("hangar.yaml"), "notifications: false\ndescribe: off\n").expect("settings");
    // A stand-in browser: `open` (or `xdg-open`) records the link it was given.
    let bin = t.path().join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    let opened = t.path().join("opened.txt");
    for name in ["open", "xdg-open"] {
        use std::os::unix::fs::PermissionsExt as _;
        let p = bin.join(name);
        std::fs::write(&p, format!("#!/bin/sh\necho \"$1\" >> '{}'\n", opened.display())).expect("opener");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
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
    let link = (0..200)
        .find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            std::fs::read_to_string(&opened).ok().filter(|s| s.contains("#auth="))
        })
        .unwrap_or_default();
    let link = link.trim();
    let (addr, code) = link.strip_prefix("http://").and_then(|r| r.split_once("/#auth=")).unwrap_or_else(|| panic!("{link:?}"));
    assert!(!addr.ends_with(":0"), "the link names the port it bound: {addr}");

    // The page trades the code for a session, which then reads.
    let res =
        http(addr, "POST", "/api/session", &[("X-Hangar", "1"), ("Content-Type", "application/json")], &format!("{{\"code\":\"{code}\"}}"));
    assert!(res.starts_with("HTTP/1.1 200"), "{res}");
    let token = res.split("\"token\":\"").nth(1).and_then(|r| r.split('"').next()).expect("a token").to_string();
    assert!(http(addr, "GET", "/api/runs", &[("X-Hangar-Token", &token)], "").starts_with("HTTP/1.1 200"));
    assert!(http(addr, "GET", "/api/runs", &[], "").starts_with("HTTP/1.1 403"));

    // `hangar open` later: another link, to the same address, opened in the browser.
    let out = Command::new(BIN).arg("--home").arg(&home).arg("open").env("PATH", &path).output().expect("open");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains(&format!("Opening Hangar at http://{addr}")), "{said}");
    let links = std::fs::read_to_string(&opened).expect("opened");
    assert_eq!(links.lines().filter(|l| l.starts_with(&format!("http://{addr}/#auth="))).count(), 2, "{links}");

    let _ = Command::new("kill").args(["-INT", &server.id().to_string()]).status();
    let _ = server.wait();
}
