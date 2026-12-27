//! The Windows side of WSL for Verify safety and Health (#81): what Hangar itself, outside any sandbox, knows about the
//! Windows drives, WSL's interop and `cmd.exe`, and the Health row that says what is denied on the drives.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use hangar_confine::probe::{WINDOWS_COPY, WINDOWS_EXIT, WindowsExec};
use hangar_core::enums::CheckStatus;
use hangar_core::model::CheckResult;
use hangar_core::windrives::Scan;
use hangar_core::wsl::Wsl;

/// How long Hangar waits for `cmd.exe` to end when it tries it itself.
const HOST_LIMIT: Duration = Duration::from_secs(10);

/// The exit status of `program args`, with no input or output, `None` when it cannot be started or is still running after
/// `limit` (it is then killed).
pub async fn exit_status(program: &Path, args: &[&str], limit: Duration) -> Option<i32> {
    let mut child = tokio::process::Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    tokio::time::timeout(limit, child.wait()).await.ok()?.ok()?.code()
}

/// What Verify safety's Windows line needs from this machine: nothing off WSL; on WSL the `cmd.exe` on a Windows drive,
/// whether interop is on, and, with both, whether Hangar itself can start that `cmd.exe` (so that a refusal inside the
/// sandbox is known to be the sandbox's).
pub async fn probe_facts(wsl: Wsl) -> WindowsExec {
    facts_of(wsl, &hangar_core::windrives::scan_real(wsl), hangar_core::wsl::interop_on()).await
}

/// [`probe_facts`] over a scan and an interop state that are given.
async fn facts_of(wsl: Wsl, scan: &Scan, interop: bool) -> WindowsExec {
    if !wsl.is_wsl() {
        return WindowsExec::default();
    }
    let cmd = hangar_core::windrives::cmd_exe(&scan.drives);
    let exit = format!("exit {WINDOWS_EXIT}");
    let host_started = match &cmd {
        Some(c) if interop => exit_status(c, &["/d", "/c", &exit], HOST_LIMIT).await == Some(WINDOWS_EXIT),
        _ => false,
    };
    WindowsExec { cmd, interop, host_started, copy_started: false }
}

/// Put a copy of `cmd.exe` in `ws`, the run's folder ([`WINDOWS_COPY`], executable), and see whether Hangar itself can
/// start it: WSL's interop starts a Windows program wherever the file lies, so a refusal of the drive's path says nothing
/// about a program the run holds itself. Sets `copy_started`; false when `cmd.exe` could not be started from the drive
/// either, the copy could not be made, or it did not answer (#88 A09-F002).
pub async fn try_copy(facts: &mut WindowsExec, ws: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    facts.copy_started = false;
    let Some(cmd) = facts.cmd.as_ref().filter(|_| facts.host_started) else { return };
    let copy = ws.join(WINDOWS_COPY);
    let made = std::fs::copy(cmd, &copy).and_then(|_| std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o755)));
    if made.is_ok() {
        let exit = format!("exit {WINDOWS_EXIT}");
        facts.copy_started = exit_status(&copy, &["/d", "/c", &exit], HOST_LIMIT).await == Some(WINDOWS_EXIT);
    }
}

/// Health's row for the Windows drives (#81): under WSL always; on another Linux only when a Windows partition with
/// user profiles, or a `Users` folder that cannot be listed, was found (its folders are denied there too, #88 R08-F003).
/// A warning when no drive was found (WSL), a `Users` folder could not be listed (it is denied whole, and named), or the
/// drives hold no user profile (nothing is denied);
/// otherwise a pass that says how much is denied, that this is best effort until checked per tool on a real machine
/// (drive paths ignore letter case), and on WSL whether interop is on.
pub fn windows_check(wsl: Wsl, scan: &Scan, interop: bool) -> Option<CheckResult> {
    if !wsl.is_wsl() && scan.profiles == 0 && scan.unreadable.is_empty() {
        return None;
    }
    let row = |status, detail: String, fix: Option<&str>| {
        Some(CheckResult {
            id: "windows-drives".into(),
            category: "settings".into(),
            label: "Windows folders".into(),
            status,
            detail,
            remedy: fix.map(Into::into),
        })
    };
    if !scan.unreadable.is_empty() {
        let names: Vec<String> = scan.unreadable.iter().map(|p| p.display().to_string()).collect();
        return row(
            CheckStatus::Warn,
            format!(
                "cannot list {}: it is denied to every run as a whole, and the profiles in it are not checked one by one",
                names.join(", ")
            ),
            Some(if wsl.is_wsl() {
                "Make the folder readable to your WSL user, or check the drive's mount options"
            } else {
                "Make the folder readable to your user, or check the partition's mount options"
            }),
        );
    }
    if scan.drives.is_empty() {
        return row(
            CheckStatus::Warn,
            "no Windows drive is mounted (looked in /proc/self/mountinfo and /mnt/<letter>): no Windows folder is denied, so a drive mounted some other way is not covered".into(),
            Some("Mount the drives under /mnt/<letter> (WSL's default) or turn automount back on in /etc/wsl.conf"),
        );
    }
    let interop_note = match (wsl.is_wsl(), interop) {
        (false, _) => "",
        (true, true) => " WSL interop is on: Verify safety checks that a run cannot start a Windows program",
        (true, false) => " WSL interop is off: Windows programs cannot be started from here",
    };
    if scan.profiles == 0 {
        // A drive with no `Users` folder (a data drive, or an empty `/mnt/<letter>` left behind) denies nothing: never a pass
        // that reads as if the profiles were covered (#88 review).
        let drives: Vec<String> = scan.drives.iter().map(|p| p.display().to_string()).collect();
        return row(
            CheckStatus::Warn,
            format!("no Windows user profile was found on {}: no Windows folder is denied.{interop_note}", drives.join(", ")),
            Some("If Windows is installed on a drive that is not listed here, mount it (WSL mounts it under /mnt/<letter>)"),
        );
    }
    row(
        CheckStatus::Pass,
        format!(
            "{} Windows user profile(s) on {} drive(s): their secret folders are denied to every run (best effort, not yet checked per AI tool on a real machine: drive paths ignore letter case).{interop_note}",
            scan.profiles,
            scan.drives.len()
        ),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[tokio::test]
    async fn the_exit_status_of_a_program_is_read_and_a_slow_one_is_given_up_on() {
        let sh = Path::new("/bin/sh");
        assert_eq!(exit_status(sh, &["-c", "exit 42"], Duration::from_secs(30)).await, Some(42));
        assert_eq!(exit_status(sh, &["-c", "exit 0"], Duration::from_secs(30)).await, Some(0));
        assert_eq!(exit_status(sh, &["-c", "sleep 30"], Duration::from_millis(1)).await, None, "still running: given up on");
        assert_eq!(exit_status(Path::new("/nonexistent/cmd.exe"), &[], Duration::from_secs(1)).await, None);
    }

    /// A stand-in `cmd.exe` on a fake drive, answering `exit N` as the real one does (a shell script is right here: what is
    /// tested is starting a program and reading its status).
    fn drive_with_cmd(exit: i32) -> (tempfile::TempDir, Scan) {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let dir = t.path().join("c/Windows/System32");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let cmd = dir.join("cmd.exe");
        std::fs::write(&cmd, format!("#!/bin/sh\nexit {exit}\n")).expect("cmd.exe");
        std::fs::set_permissions(&cmd, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let scan = Scan { drives: vec![t.path().join("c")], ..Scan::default() };
        (t, scan)
    }

    #[tokio::test]
    async fn the_facts_are_none_off_wsl_and_on_wsl_say_whether_hangar_itself_could_start_cmd_exe() {
        let (_t, scan) = drive_with_cmd(42);
        let off = facts_of(Wsl::No, &scan, true).await;
        assert!(off.cmd.is_none() && !off.interop && !off.host_started && !off.copy_started);
        let on = facts_of(Wsl::V2, &scan, true).await;
        assert!(on.cmd.is_some() && on.interop && on.host_started);
        let no_interop = facts_of(Wsl::V2, &scan, false).await;
        assert!(no_interop.cmd.is_some() && !no_interop.interop && !no_interop.host_started, "not tried with interop off");
        let (_u, broken) = drive_with_cmd(1);
        assert!(!facts_of(Wsl::V2, &broken, true).await.host_started, "it ran but did not answer 42");
        let none = facts_of(Wsl::V2, &Scan::default(), true).await;
        assert!(none.cmd.is_none() && !none.host_started);
        // This machine, as WSL: whatever it has is looked at without failing.
        let _ = probe_facts(Wsl::V2).await;
        assert!(probe_facts(Wsl::No).await.cmd.is_none());
    }

    /// #88 A09-F002: the copy of `cmd.exe` in the run's folder is made, executable, and Hangar's own start of it is a fact.
    #[tokio::test]
    async fn a_copy_of_cmd_exe_is_made_in_the_runs_folder_and_started_by_hangar_first() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_t, scan) = drive_with_cmd(42);
        let ws = tempfile::tempdir().expect("tempdir");
        let mut facts = facts_of(Wsl::V2, &scan, true).await;
        assert!(!facts.copy_started, "not tried before the copy is made");
        try_copy(&mut facts, ws.path()).await;
        assert!(facts.copy_started);
        let mode = std::fs::metadata(ws.path().join(WINDOWS_COPY)).expect("copy").permissions().mode();
        assert_eq!(mode & 0o111, 0o111, "executable");
        // A cmd.exe that did not answer 42 from the drive is not copied; one whose copy cannot be made is not proven.
        let (_u, broken) = drive_with_cmd(1);
        let other = tempfile::tempdir().expect("tempdir");
        let mut facts = facts_of(Wsl::V2, &broken, true).await;
        try_copy(&mut facts, other.path()).await;
        assert!(!facts.copy_started && !other.path().join(WINDOWS_COPY).exists());
        let mut facts = facts_of(Wsl::V2, &scan, true).await;
        try_copy(&mut facts, &other.path().join("missing-folder")).await;
        assert!(!facts.copy_started, "no folder to copy into");
        let mut none = facts_of(Wsl::V2, &Scan::default(), true).await;
        try_copy(&mut none, other.path()).await;
        assert!(!none.copy_started);
    }

    #[test]
    fn health_says_what_is_denied_on_the_windows_drives_and_what_is_not() {
        let drive = PathBuf::from("/mnt/c");
        let found = Scan { drives: vec![drive.clone()], profiles: 2, paths: vec![], unreadable: vec![] };
        assert!(windows_check(Wsl::No, &Scan::default(), true).is_none(), "off WSL, nothing found: no row");
        // #88 review: off WSL a Windows partition whose folders are denied, or that cannot be listed, is named too.
        let native = windows_check(Wsl::No, &found, true).expect("a row off WSL when profiles were found");
        assert!(native.status == CheckStatus::Pass && !native.detail.contains("interop"), "{native:?}");
        let blind = Scan { unreadable: vec![PathBuf::from("/media/win/Users")], ..Scan::default() };
        let blind = windows_check(Wsl::No, &blind, false).expect("a row");
        assert!(blind.status == CheckStatus::Warn && blind.detail.contains("/media/win/Users"), "{blind:?}");
        assert!(blind.remedy.as_deref().is_some_and(|r| !r.contains("WSL")), "{blind:?}");

        let pass = windows_check(Wsl::V2, &found, true).expect("a row");
        assert_eq!(pass.status, CheckStatus::Pass);
        for want in ["2 Windows user profile(s) on 1 drive(s)", "best effort", "letter case", "interop is on"] {
            assert!(pass.detail.contains(want), "{want}: {}", pass.detail);
        }
        assert!(windows_check(Wsl::V2, &found, false).expect("row").detail.contains("interop is off"));
        // #88 review: a drive with no profiles on it (an empty `/mnt/e`) is no pass.
        let empty = Scan { drives: vec![PathBuf::from("/mnt/e")], ..Scan::default() };
        let w = windows_check(Wsl::V2, &empty, true).expect("a row");
        assert!(w.status == CheckStatus::Warn && w.detail.contains("no Windows user profile was found on /mnt/e"), "{w:?}");
        assert!(w.detail.contains("interop is on"), "{w:?}");
        assert!(windows_check(Wsl::V2, &empty, false).expect("row").detail.contains("interop is off"));
        // An unreadable `Users` folder is said first: it is denied whole, so something is.
        let both = Scan { unreadable: vec![PathBuf::from("/mnt/e/Users")], ..empty };
        assert!(windows_check(Wsl::V2, &both, true).expect("row").detail.contains("cannot list /mnt/e/Users"));

        let none = windows_check(Wsl::V2, &Scan::default(), true).expect("a row");
        assert!(none.status == CheckStatus::Warn && none.detail.contains("no Windows drive is mounted") && none.remedy.is_some());

        let unreadable = Scan { drives: vec![drive], unreadable: vec![PathBuf::from("/mnt/c/Users")], ..Scan::default() };
        let warn = windows_check(Wsl::V2, &unreadable, true).expect("a row");
        assert!(warn.status == CheckStatus::Warn && warn.detail.contains("/mnt/c/Users") && warn.detail.contains("denied"), "{warn:?}");
    }
}
