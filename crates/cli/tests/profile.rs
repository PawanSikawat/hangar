//! `hangar profile` (#17): list values and their users, set and unset one,
//! and suggest keys for addresses written out more than once.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn hangar(home: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(BIN).arg("--home").arg(home).args(args).output().expect("runs");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn hangar_profile_lists_sets_unsets_and_suggests() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    let (ok, out) = hangar(&home, &["profile"]);
    assert!(ok && out.contains("No profile values yet"), "{out}");

    let (ok, out) = hangar(&home, &["profile", "set", "email", "you@example.org", "--type", "email", "--description", "Mine"]);
    assert!(ok && out.contains("Added email in profile.yaml."), "{out}");
    let (ok, out) = hangar(&home, &["profile", "set", "email", "not an address"]);
    assert!(!ok && out.contains("one plain address"), "{out}");
    let (ok, out) = hangar(&home, &["profile", "set", "x", "y", "--type", "number"]);
    assert!(!ok && out.contains("--type"), "{out}");
    let (ok, out) = hangar(&home, &["profile", "set", "email", "me@example.org"]);
    assert!(ok && out.contains("Changed email"), "{out}");

    // Two definitions write the same address; one uses the profile.
    let a = home.join("automations/example-script/automation.yaml");
    let text = std::fs::read_to_string(&a).expect("read");
    let described = text
        .lines()
        .map(|l| if l.starts_with("description:") { "description: 'Mails {{profile.email}} and ops@example.org.'" } else { l })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&a, described).expect("write");
    std::fs::create_dir_all(home.join("guidelines")).expect("dir");
    std::fs::write(home.join("guidelines/cc.md"), "# Cc\n\nCopy ops@example.org and me@example.org.\n{{profile.signature}}\n")
        .expect("write");
    let (ok, out) = hangar(&home, &["profile"]);
    assert!(ok && out.contains("me@example.org") && out.contains("automation:example-script (description)"), "{out}");
    assert!(out.contains("missing: {{profile.signature}} is used by guideline:cc"), "{out}");
    let (ok, out) = hangar(&home, &["profile", "suggest"]);
    assert!(
        ok && out.contains("ops@example.org: written out in")
            && out.contains("hangar profile set ops_example ops@example.org --type email"),
        "{out}"
    );
    assert!(out.contains("me@example.org: already {{profile.email}}"), "{out}");

    let (ok, out) = hangar(&home, &["profile", "unset", "email"]);
    assert!(!ok && out.contains("is used by example-script (description)"), "{out}");
    std::fs::write(&a, text).expect("restore");
    std::fs::remove_file(home.join("guidelines/cc.md")).expect("rm");
    let (ok, out) = hangar(&home, &["profile", "suggest"]);
    assert!(ok && out.contains("No address is written out"), "{out}");
    let (ok, out) = hangar(&home, &["profile", "unset", "email"]);
    assert!(ok && out.contains("Removed email"), "{out}");
    // A key that is not there is said once, without a doubled "not found" (R12-F006).
    let (ok, out) = hangar(&home, &["profile", "unset", "nokey"]);
    assert!(!ok && out.contains("profile value `nokey` not found") && !out.contains("not in profile.yaml"), "{out}");
    std::fs::write(home.join("profile.yaml"), "a: { value: x, type: nope }\n").expect("broken");
    let (ok, out) = hangar(&home, &["profile"]);
    assert!(ok && out.contains("problem: profile.yaml: `a`: type must be"), "{out}");
}
