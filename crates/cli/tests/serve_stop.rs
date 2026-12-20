//! `hangar serve` stops cleanly on Ctrl+C and on SIGTERM, even with a
//! browser tab's live feed open (#40 X1-F08). Always on a scratch home.

use std::io::{Read as _, Write as _};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn stops_with(signal: &str) {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    std::fs::write(home.join("hangar.yaml"), "notifications: false\ndescribe: off\n").expect("settings");
    let mut server = Command::new(BIN)
        .arg("--home")
        .arg(&home)
        .args(["serve", "--listen", "127.0.0.1:0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("serve");
    let addr = (0..200)
        .find_map(|_| {
            std::thread::sleep(Duration::from_millis(50));
            hangar_engine::authority::serving(&home)
        })
        .expect("serve says where it listens");
    // A signed-in browser tab with its live feed open.
    let code = hangar_engine::authority::new_code(&home).expect("code");
    let token = hangar_engine::authority::claim(&home, &code, "Safari").expect("session");
    let mut feed = std::net::TcpStream::connect(&addr).expect("connect");
    write!(feed, "GET /api/events?token={token} HTTP/1.1\r\nHost: {addr}\r\n\r\n").expect("send");
    let mut head = [0u8; 64];
    feed.read_exact(&mut head).expect("the feed answers");
    assert!(head.starts_with(b"HTTP/1.1 200"));

    let _ = Command::new("kill").args([signal, &server.id().to_string()]).status();
    let until = Instant::now() + Duration::from_secs(8);
    let status = loop {
        if let Some(s) = server.try_wait().expect("wait") {
            break s;
        }
        if Instant::now() > until {
            let _ = server.kill();
            panic!("serve is still running {signal} with a feed open");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "a clean exit, not a signal death: {status:?}");
    // #40 Y4-F05: a stopped Hangar leaves no address behind for `hangar open` to trust.
    assert!(hangar_engine::authority::serving(&home).is_none(), "serve.json is removed on a clean stop");
}

#[test]
fn ctrl_c_stops_serve_with_a_tab_open() {
    stops_with("-INT");
}

#[test]
fn sigterm_stops_serve_with_a_tab_open() {
    stops_with("-TERM");
}
