//! No test writes a shell script to stand in for an AI tool (#66). Such a script behaves one way
//! on macOS and another on Linux (`/bin/sh` is bash on one and dash on the other), and the
//! stand-in binary (`src/bin/hangar-stand-in.rs`) does not. This scans every `.rs` file under
//! `crates/`, whole, for a written script (a `#!/` line) and fails on any not listed below with
//! its reason. A listed count that no longer matches fails too, so the list cannot go stale.
//! Shipped code that writes a script is listed too (the demo's wrapper, the confinement probe).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// (file relative to `crates/`, how many lines, why a script is the thing under test)
const ALLOWED: &[(&str, usize, &str)] = &[
    ("cli/src/demo.rs", 1, "shipped, not a test: the offline demo's own wrapper around the demo tool"),
    ("confine/src/probe.rs", 3, "shipped, not a test: scripts the safety check runs inside the confinement it probes"),
    ("core/src/exposed.rs", 13, "parses the first line of a script to find its interpreter: the shebang text is the input"),
    ("cli/tests/run.rs", 4, "the script is an automation's own `run.sh` step, and the test is what the owner's terminal sees of it"),
    ("cli/tests/eval.rs", 1, "an automation's own `run.sh` step that a stop must kill"),
    (
        "cli/tests/init_setup.rs",
        1,
        "a wrapper that records it was started and runs the `hangar` binary as the tool (to be moved to the stand-in)",
    ),
    ("cli/tests/open.rs", 3, "stand-ins for the platform's browser opener, not an AI tool"),
    ("engine/tests/remote.rs", 2, "stand-ins for `curl` and `gh`, not an AI tool"),
    ("engine/tests/flows.rs", 7, "an automation's own `poll.sh` trigger script is the thing run"),
    ("engine/src/triggers.rs", 1, "an automation's own `poll.sh` trigger script is the thing run"),
    ("engine/tests/example.rs", 1, "a stand-in for `gh`, not an AI tool"),
    ("engine/src/windows.rs", 1, "a stand-in for `cmd.exe` on a fake Windows drive, not an AI tool: starting it is what is tested"),
    ("engine/src/opener.rs", 5, "stand-ins for `wslview`, `wslpath` and `explorer.exe`, not an AI tool: starting them is what is tested"),
    ("engine/src/notify.rs", 1, "a stand-in for `osascript`, not an AI tool"),
    ("engine/src/agents.rs", 1, "a script is not a foreign binary: the file's first bytes are the input, it is never run"),
    ("engine/src/hold.rs", 4, "git hook files a clone plants: their presence is what is checked, they are never run"),
    ("engine/src/workspace.rs", 1, "an executable file a workspace copy must keep: it is never run"),
    ("engine/src/knowledge.rs", 1, "a git hook a clone plants, which a refresh must not run"),
    ("core/src/bundle/tests.rs", 2, "bundle file contents: a script that travels as text and is never run"),
    ("core/src/bundle/plan/tests.rs", 3, "bundle file contents: a script whose text a tick shows and that is never run"),
    ("engine/tests/bundle_export.rs", 2, "bundle file contents: a script that is exported as text and never run"),
    ("engine/tests/bundle_import.rs", 1, "bundle file contents: a script that is imported as text and never run"),
];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "target" && n != "node_modules" && n != ".git") {
                sources(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_test_writes_a_shell_script_as_a_stand_in() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("crates");
    let mut files = Vec::new();
    sources(crates, &mut files);
    let mut found: BTreeMap<String, usize> = BTreeMap::new();
    for path in &files {
        let rel = path.strip_prefix(crates).expect("under crates").to_string_lossy().replace('\\', "/");
        if rel == "engine/tests/no_shell_stand_ins.rs" {
            continue; // this file names the marker it looks for
        }
        let n = std::fs::read_to_string(path).expect("read").lines().filter(|l| l.contains("#!/")).count();
        if n > 0 {
            found.insert(rel, n);
        }
    }
    let mut want: BTreeMap<String, usize> = BTreeMap::new();
    for (file, n, why) in ALLOWED {
        assert!(!why.is_empty());
        *want.entry((*file).to_string()).or_default() += n;
    }
    assert_eq!(
        found, want,
        "a test writes a script: use the stand-in binary (`tests/common/mod.rs` `stand_in()`), or list it here with its reason"
    );
}
