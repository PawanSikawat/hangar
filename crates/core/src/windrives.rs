//! The Windows drives under WSL and the secret paths of the user profiles on them (#81).
//!
//! WSL mounts the Windows drives (`C:` as `/mnt/c` by default). Every run is denied the secret folders of every Windows
//! user profile found there, plus what `capabilities.secrets` may lift. Finding the drives reads
//! `/proc/self/mountinfo` (file system `drvfs`, or `9p` with the `aname=drvfs` option) and falls back to
//! `/mnt/<letter>`. A folder that cannot be listed is never "nothing to deny": it is named (Health shows it) and denied
//! as a whole. The drive file system ignores letter case, which a deny rule matched on text may not: the denials are best
//! effort until checked per tool on a real machine (docs/roadmap.md, #81).

use std::path::{Path, PathBuf};

use crate::wsl::Wsl;

/// What was found on the Windows drives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan {
    /// The drive mounts (`/mnt/c`, …).
    pub drives: Vec<PathBuf>,
    /// How many user profiles were found.
    pub profiles: usize,
    /// Every path to deny: each profile's secrets, and a `Users` folder that could not be listed, whole.
    pub paths: Vec<PathBuf>,
    /// The `Users` folders that could not be listed.
    pub unreadable: Vec<PathBuf>,
}

/// A mount point as `/proc/self/mountinfo` writes it: a space, tab, newline or backslash is `\040`, `\011`, `\012`, `\134`.
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octal = (bytes[i] == b'\\')
            .then(|| bytes.get(i + 1..i + 4))
            .flatten()
            .and_then(|d| u8::from_str_radix(std::str::from_utf8(d).ok()?, 8).ok());
        match octal {
            Some(b) => {
                out.push(b);
                i += 4;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The mount points of Windows drives in a `/proc/self/mountinfo` text: file system `drvfs`, or `9p` with `aname=drvfs`.
pub fn mounts_in(mountinfo: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = mountinfo
        .lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let mount = before.split(' ').nth(4)?;
            let fstype = after.split(' ').next()?;
            let drvfs = fstype == "drvfs" || (fstype == "9p" && after.contains("aname=drvfs"));
            drvfs.then(|| PathBuf::from(unescape(mount)))
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// `/mnt/<letter>` (either case) folders under `mnt`: where the drives are when mountinfo names none.
pub fn lettered_mounts(mnt: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(mnt)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.len() == 1 && name.chars().all(|c| c.is_ascii_alphabetic()) && e.file_type().is_ok_and(|t| t.is_dir())
        })
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

/// The drives: those mountinfo names, else the lettered folders under `mnt`.
pub fn drives(mountinfo: Option<&str>, mnt: &Path) -> Vec<PathBuf> {
    let named = mountinfo.map(mounts_in).unwrap_or_default();
    if named.is_empty() { lettered_mounts(mnt) } else { named }
}

/// Look at each drive's `Users` folder. A drive with none is not a system drive. A folder that cannot be listed
/// (or an entry in it that cannot be read) is named in `unreadable` and denied whole. A user folder that is a link is
/// not followed (only real folders are profiles).
pub fn scan(drives: &[PathBuf]) -> Scan {
    let mut s = Scan { drives: drives.to_vec(), ..Scan::default() };
    for drive in drives {
        let users = drive.join("Users");
        let entries = match std::fs::read_dir(&users) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                s.unreadable.push(users);
                continue;
            }
        };
        let mut failed = false;
        for entry in entries {
            match entry {
                Ok(e) if e.file_type().is_ok_and(|t| t.is_dir()) => {
                    s.profiles += 1;
                    s.paths.extend(crate::secrets::windows_profile_secrets(&e.path()));
                }
                Ok(_) => {}
                Err(_) => failed = true,
            }
        }
        if failed {
            s.unreadable.push(users);
        }
    }
    // A folder that could not be listed is denied whole.
    s.paths.extend(s.unreadable.iter().cloned());
    s.paths.sort();
    s.paths.dedup();
    s
}

/// [`scan`] of this machine's drives; empty unless this is WSL.
pub fn scan_real(wsl: Wsl) -> Scan {
    if !wsl.is_wsl() {
        return Scan::default();
    }
    let info = std::fs::read_to_string("/proc/self/mountinfo").ok();
    scan(&drives(info.as_deref(), Path::new("/mnt")))
}

/// The Windows command interpreter on a drive (`Windows/System32/cmd.exe`): what Verify safety tries to start. The first
/// drive that has it.
pub fn cmd_exe(drives: &[PathBuf]) -> Option<PathBuf> {
    drives.iter().map(|d| d.join("Windows/System32/cmd.exe")).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = "\
22 1 8:1 / / rw,relatime - ext4 /dev/sdc rw
60 22 0:50 / /mnt/c rw,noatime - 9p C:\\134 rw,dirsync,aname=drvfs;path=C:\\;uid=1000;gid=1000
61 22 0:51 / /mnt/d\\040data rw,noatime - drvfs D:\\134 rw,uid=1000
62 22 0:52 / /usr/lib/wsl/drivers ro,nosuid - 9p drivers ro,aname=drivers;fmask=222
63 22 0:53 / /mnt/wsl rw - tmpfs tmpfs rw
64 22 0:50 / /also/c rw - 9p C:\\134 rw,aname=drvfs;path=C:\\
64 22 0:50 / /mnt/c rw - 9p C:\\134 rw,aname=drvfs;path=C:\\
";

    #[test]
    fn drives_are_the_drvfs_mounts_in_mountinfo_with_their_escapes_undone() {
        let got = mounts_in(INFO);
        assert_eq!(got, vec![PathBuf::from("/also/c"), PathBuf::from("/mnt/c"), PathBuf::from("/mnt/d data")]);
        assert!(mounts_in("not a mountinfo line\n\n22 1 8:1 / / rw - ext4 /dev/sdc rw\n").is_empty());
        assert_eq!(unescape(r"a\134b\040c\zzz"), "a\\b c\\zzz");
        assert_eq!(unescape("tail\\04"), "tail\\04", "a cut escape is left as it is");
    }

    #[test]
    fn without_a_named_drive_the_lettered_folders_under_mnt_are_the_fallback() {
        let t = tempfile::tempdir().expect("tempdir");
        for d in ["c", "D", "wsl", "cc", "1"] {
            std::fs::create_dir_all(t.path().join(d)).expect("mkdir");
        }
        std::fs::write(t.path().join("e"), "a file").expect("file");
        let fallback = vec![t.path().join("D"), t.path().join("c")];
        assert_eq!(lettered_mounts(t.path()), fallback, "an uppercase letter counts; a file, a word and a digit do not");
        assert_eq!(drives(None, t.path()), fallback);
        assert_eq!(drives(Some("22 1 8:1 / / rw - ext4 /dev/sdc rw\n"), t.path()), fallback);
        assert_eq!(drives(Some(INFO), t.path()).len(), 3, "mountinfo first");
        assert!(lettered_mounts(&t.path().join("nothing")).is_empty());
    }

    #[test]
    fn every_profile_on_every_drive_is_denied_every_secret_and_nothing_is_skipped_for_being_absent() {
        let t = tempfile::tempdir().expect("tempdir");
        let mnt = t.path();
        for d in ["c/Users/sam", "c/Users/kim", "C2/Users/lee", "d/Data"] {
            std::fs::create_dir_all(mnt.join(d)).expect("mkdir");
        }
        std::fs::write(mnt.join("c/Users/desktop.ini"), "x").expect("a file is no profile");
        // A user folder that is a link is not followed.
        std::os::unix::fs::symlink(mnt.join("c/Users/sam"), mnt.join("c/Users/linked")).expect("link");
        let s = scan(&[mnt.join("c"), mnt.join("d"), mnt.join("e-missing")]);
        assert_eq!((s.profiles, s.drives.len(), s.unreadable.len()), (2, 3, 0));
        for user in ["sam", "kim"] {
            // Absent paths are denied too, as in the home folder's list: a browser installed later is covered.
            for p in [".ssh", "AppData/Local/Google/Chrome/User Data", "NTUSER.DAT", "AppData/Local/Packages"] {
                assert!(s.paths.contains(&mnt.join("c/Users").join(user).join(p)), "{user}/{p}");
            }
        }
        assert!(!s.paths.iter().any(|p| p.starts_with(mnt.join("c/Users/linked"))), "a linked user folder is not followed");
        assert!(!s.paths.iter().any(|p| p.starts_with(mnt.join("C2"))), "only the drives given");
        assert_eq!(s.paths.len(), 2 * crate::secrets::windows_profile_secrets(Path::new("/x")).len());
    }

    /// A `Users` folder that cannot be listed is named and denied whole, never taken for "nothing to deny".
    #[test]
    fn a_users_folder_that_cannot_be_listed_is_named_and_denied_whole() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let users = t.path().join("c/Users");
        std::fs::create_dir_all(users.join("sam")).expect("mkdir");
        std::fs::set_permissions(&users, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let readable = std::fs::read_dir(&users).is_ok();
        let s = scan(&[t.path().join("c")]);
        std::fs::set_permissions(&users, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        if readable {
            return; // a user the permission does not stop (root): nothing to show
        }
        assert_eq!(s.unreadable, vec![users.clone()]);
        assert_eq!(s.paths, vec![users], "the folder itself is denied");
        assert_eq!(s.profiles, 0);
    }

    #[test]
    fn nothing_is_scanned_off_wsl_and_cmd_exe_is_found_on_the_first_drive_that_has_it() {
        assert_eq!(scan_real(Wsl::No), Scan::default());
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(t.path().join("d/Windows/System32")).expect("mkdir");
        std::fs::create_dir_all(t.path().join("c/Windows/System32")).expect("mkdir");
        assert_eq!(cmd_exe(&[t.path().join("c"), t.path().join("d")]), None, "no file yet");
        std::fs::write(t.path().join("d/Windows/System32/cmd.exe"), "MZ").expect("file");
        assert_eq!(cmd_exe(&[t.path().join("c"), t.path().join("d")]), Some(t.path().join("d/Windows/System32/cmd.exe")));
        assert_eq!(cmd_exe(&[]), None);
        // This machine, as WSL: whatever it has is scanned without failing.
        let _ = scan_real(Wsl::V2);
    }
}
