//! The menu bar app (#91) built for real: compiled, bundled, ad-hoc signed and checked, in a scratch folder. macOS only, and
//! skipped without a Swift compiler unless `HANGAR_REQUIRE_SWIFTC=1` (CI sets it, so a missing compiler fails the job).
#![cfg(target_os = "macos")]

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn have_swiftc() -> bool {
    Command::new("xcrun").args(["--find", "swiftc"]).output().is_ok_and(|o| o.status.success())
}

#[test]
fn the_app_builds_signs_and_verifies_into_a_scratch_folder_and_nothing_else_is_touched() {
    if !have_swiftc() {
        assert!(std::env::var_os("HANGAR_REQUIRE_SWIFTC").is_none(), "HANGAR_REQUIRE_SWIFTC is set but there is no Swift compiler");
        return;
    }
    let t = tempfile::tempdir().expect("tempdir");
    let (home, out, fake_home) = (t.path().join("home"), t.path().join("out"), t.path().join("user"));
    std::fs::create_dir_all(&fake_home).expect("home");
    let run = Command::new(BIN)
        .arg("--home")
        .arg(&home)
        .args(["app", "install", "--out"])
        .arg(&out)
        .env("HOME", &fake_home)
        .output()
        .expect("runs");
    let said = format!("{}{}", String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
    assert!(run.status.success(), "{said}");
    let app = out.join("Hangar.app");
    let verify = Command::new("codesign").args(["--verify", "--strict"]).arg(&app).output().expect("codesign");
    assert!(verify.status.success(), "{}", String::from_utf8_lossy(&verify.stderr));
    let lint = Command::new("plutil").arg("-lint").arg(app.join("Contents/Info.plist")).output().expect("plutil");
    assert!(lint.status.success(), "{}", String::from_utf8_lossy(&lint.stderr));
    let shown = Command::new("codesign").args(["-dv", "--verbose=2"]).arg(&app).output().expect("codesign -dv");
    let shown = String::from_utf8_lossy(&shown.stderr).into_owned();
    assert!(shown.contains("Identifier=io.github.pawansikawat.hangar") && shown.contains("runtime"), "{shown}");
    let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).expect("plist");
    assert!(
        plist.contains(&home.display().to_string()) && plist.contains(&std::fs::canonicalize(BIN).expect("binary").display().to_string()),
        "the plist names this home and this program"
    );
    assert!(!fake_home.join("Applications").exists(), "a scratch build installs nothing");
}
