//! The friction log never leaves the machine (#41). A test that fails when any
//! of its sources gains a way to reach a network or start a program: it reads the
//! sources themselves (the event vocabulary in core, the table, the engine side,
//! the route and the page's `friction.js`) and checks what they import and call.
//! The page's own requests are held to the same origin by the content security
//! policy (`connect-src 'self'`, tested with the guard's headers), and the only
//! route that writes a file writes under the home's `exports/`.

use std::path::{Path, PathBuf};

/// Every source of the friction log, from this crate's folder.
const RUST: [&str; 4] = ["../core/src/friction.rs", "../store/src/friction.rs", "../engine/src/friction.rs", "src/api/friction.rs"];
const JS: &str = "ui/friction.js";

/// What these files may `use`: Hangar's own crates, the standard library's collections, paths, atomics,
/// clocks and file writing, and the serialisation, time, SQL and HTTP-server crates already in the tree.
const ALLOWED_USES: [&str; 15] = [
    "std::collections",
    "std::path",
    "std::sync::atomic",
    "std::time::Duration",
    "std::io::Write",
    "std::os::unix::fs::OpenOptionsExt",
    "chrono",
    "serde",
    "serde_json",
    "rusqlite",
    "axum",
    "hangar_core",
    "hangar_store",
    "hangar_engine",
    "crate",
];

/// Calls and names that reach a network, a socket or another program.
const FORBIDDEN: [&str; 24] = [
    "std::net",
    "tokio::net",
    "reqwest",
    "hyper",
    "ureq",
    "isahc",
    "curl",
    "TcpStream",
    "UdpSocket",
    "TcpListener",
    "http://",
    "https://",
    "std::process",
    "tokio::process",
    "Command::new",
    "fetch(",
    "XMLHttpRequest",
    "WebSocket",
    "sendBeacon",
    "EventSource",
    "import(",
    "navigator.",
    "mailto:",
    "ftp://",
];

fn read(rel: &str) -> String {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The source without its test module (tests may name anything).
fn code(src: &str) -> &str {
    src.split("#[cfg(test)]").next().unwrap_or(src)
}

#[test]
fn the_friction_sources_import_only_what_cannot_reach_a_network() {
    for rel in RUST {
        let src = read(rel);
        for line in code(&src).lines().map(str::trim).filter(|l| l.starts_with("use ")) {
            let path = line.trim_start_matches("use ").trim_start_matches("::");
            assert!(
                ALLOWED_USES.iter().any(|ok| path.starts_with(ok)),
                "{rel} imports `{line}`, which is not on the list of what the friction log may use"
            );
        }
    }
}

#[test]
fn the_friction_sources_name_no_network_or_program_call() {
    for rel in RUST.iter().copied().chain([JS]) {
        let src = read(rel);
        for token in FORBIDDEN {
            assert!(!code(&src).contains(token), "{rel} contains `{token}`: the friction log must have no network or program path");
        }
    }
}

#[test]
fn the_page_module_talks_only_to_hangars_own_api_through_api_js() {
    let src = read(JS);
    let imports: Vec<&str> = src.lines().map(str::trim).filter(|l| l.starts_with("import ")).collect();
    assert!(!imports.is_empty());
    assert!(imports.iter().all(|l| l.ends_with("from \"./api.js\";")), "friction.js may import only ./api.js: {imports:?}");
    assert!(src.contains("post(\"/friction/events\""), "it posts to the one local route");
    assert_eq!(src.matches("post(").count() + src.matches("api(").count(), 1, "and to nothing else");
}

#[test]
fn none_of_the_crates_that_hold_the_log_depends_on_an_http_client() {
    for manifest in ["../core/Cargo.toml", "../store/Cargo.toml", "../engine/Cargo.toml", "Cargo.toml"] {
        let toml = read(manifest);
        for client in ["reqwest", "ureq", "isahc", "surf", "attohttpc", "hyper-util", "curl"] {
            assert!(!toml.contains(client), "{manifest} depends on {client}");
        }
    }
}

#[test]
fn the_route_file_can_write_nothing_but_through_the_engine() {
    let src = read("src/api/friction.rs");
    assert!(
        !src.contains("std::fs") && !src.contains("File::"),
        "the route file opens no file itself: export goes through the engine, to exports/"
    );
}
