//! The Windows side of WSL for Verify safety and Health (#81): what Hangar itself, outside any sandbox, knows about the
//! Windows drives, WSL's interop and `cmd.exe`, and the Health row that says what is denied on the drives.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use hangar_confine::probe::{WINDOWS_EXIT, WindowsExec};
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
    WindowsExec { cmd, interop, host_started }
}

/// Health's row for the Windows drives under WSL (#81); none elsewhere. A warning when no drive was found or a `Users`
/// folder could not be listed (it is denied whole, and named); otherwise a pass that says how much is denied, that this is
/// best effort until checked per tool on a real machine (drive paths ignore letter case), and whether interop is on.
pub fn windows_check(wsl: Wsl, scan: &Scan, interop: bool) -> Option<CheckResult> {
    if !wsl.is_wsl() {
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
            Some("Make the folder readable to your WSL user, or check the drive's mount options"),
        );
    }
    if scan.drives.is_empty() {
        return row(
            CheckStatus::Warn,
            "no Windows drive is mounted (looked in /proc/self/mountinfo and /mnt/<letter>): no Windows folder is denied, so a drive mounted some other way is not covered".into(),
            Some("Mount the drives under /mnt/<letter> (WSL's default) or turn automount back on in /etc/wsl.conf"),
        );
    }
    let interop_note = if interop {
        "WSL interop is on: Verify safety checks that a run cannot start a Windows program"
    } else {
        "WSL interop is off: Windows programs cannot be started from here"
    };
    row(
        CheckStatus::Pass,
        format!(
            "{} Windows user profile(s) on {} drive(s): their secret folders are denied to every run (best effort, not yet checked per AI tool on a real machine: drive paths ignore letter case). {interop_note}",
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
        assert!(off.cmd.is_none() && !off.interop && !off.host_started);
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

    #[test]
    fn health_says_what_is_denied_on_the_windows_drives_and_what_is_not() {
        let drive = PathBuf::from("/mnt/c");
        let found = Scan { drives: vec![drive.clone()], profiles: 2, paths: vec![], unreadable: vec![] };
        assert!(windows_check(Wsl::No, &found, true).is_none(), "nothing off WSL");

        let pass = windows_check(Wsl::V2, &found, true).expect("a row");
        assert_eq!(pass.status, CheckStatus::Pass);
        for want in ["2 Windows user profile(s) on 1 drive(s)", "best effort", "letter case", "interop is on"] {
            assert!(pass.detail.contains(want), "{want}: {}", pass.detail);
        }
        assert!(windows_check(Wsl::V2, &found, false).expect("row").detail.contains("interop is off"));

        let none = windows_check(Wsl::V2, &Scan::default(), true).expect("a row");
        assert!(none.status == CheckStatus::Warn && none.detail.contains("no Windows drive is mounted") && none.remedy.is_some());

        let unreadable = Scan { drives: vec![drive], unreadable: vec![PathBuf::from("/mnt/c/Users")], ..Scan::default() };
        let warn = windows_check(Wsl::V2, &unreadable, true).expect("a row");
        assert!(warn.status == CheckStatus::Warn && warn.detail.contains("/mnt/c/Users") && warn.detail.contains("denied"), "{warn:?}");
    }
}
