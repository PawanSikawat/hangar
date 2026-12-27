//! The Windows drives and the secret paths of the user profiles on them (#81).
//!
//! WSL mounts the Windows drives (`C:` as `/mnt/c` by default). Every run is denied the secret folders of every Windows
//! user profile found there, plus what `capabilities.secrets` may lift. Finding the drives reads
//! `/proc/self/mountinfo` (file system `drvfs`, or `9p` with the `aname=drvfs` option) and, on WSL, adds
//! `/mnt/<letter>`. The mounts are the evidence, not the detection of WSL: a Windows partition mounted on any Linux
//! (`ntfs`, `ntfs3`, `fuseblk`) is scanned too, and one with a `Users` folder gets the same denials (#88 R08-F003). A folder that cannot be listed is never "nothing to deny": it is named (Health shows it) and denied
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

/// File systems a Windows partition is mounted with on a Linux that is not WSL.
const NTFS: [&str; 5] = ["ntfs", "ntfs3", "ntfs-3g", "fuse.ntfs-3g", "fuseblk"];

/// The mount points of Windows drives in a `/proc/self/mountinfo` text: file system `drvfs`, or `9p` with `aname=drvfs`,
/// or an NTFS partition (a mount without a `Users` folder is skipped by [`scan`]).
pub fn mounts_in(mountinfo: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = mountinfo
        .lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let mount = before.split(' ').nth(4)?;
            let fstype = after.split(' ').next()?;
            let drvfs = fstype == "drvfs" || (fstype == "9p" && after.contains("aname=drvfs")) || NTFS.contains(&fstype);
            drvfs.then(|| PathBuf::from(unescape(mount)))
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// `/mnt/<letter>` (either case) folders under `mnt`: where WSL puts the drives, whatever mountinfo calls them.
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

/// The drives on WSL: those mountinfo names and the lettered folders under `mnt`, each once. Both, never one instead of
/// the other: an NTFS disk mounted elsewhere must not hide a `/mnt/c` that mountinfo names some other way (#88 review).
pub fn drives(mountinfo: Option<&str>, mnt: &Path) -> Vec<PathBuf> {
    let mut out = mountinfo.map(mounts_in).unwrap_or_default();
    out.extend(lettered_mounts(mnt));
    out.sort();
    out.dedup();
    out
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

/// [`scan`] of this machine's drives: on WSL those mountinfo names and the lettered folders under `/mnt`; elsewhere
/// the Windows partitions mountinfo names (none on a machine without `/proc`, macOS included).
pub fn scan_real(wsl: Wsl) -> Scan {
    let info = std::fs::read_to_string("/proc/self/mountinfo").ok();
    scan_of(wsl, info.as_deref(), Path::new("/mnt"))
}

/// [`scan_real`] over a mountinfo text and a `/mnt` folder that are given.
pub fn scan_of(wsl: Wsl, mountinfo: Option<&str>, mnt: &Path) -> Scan {
    if wsl.is_wsl() { scan(&drives(mountinfo, mnt)) } else { scan(&mountinfo.map(mounts_in).unwrap_or_default()) }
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
    fn the_lettered_folders_under_mnt_count_beside_the_named_drives() {
        let t = tempfile::tempdir().expect("tempdir");
        for d in ["c", "D", "wsl", "cc", "1"] {
            std::fs::create_dir_all(t.path().join(d)).expect("mkdir");
        }
        std::fs::write(t.path().join("e"), "a file").expect("file");
        let fallback = vec![t.path().join("D"), t.path().join("c")];
        assert_eq!(lettered_mounts(t.path()), fallback, "an uppercase letter counts; a file, a word and a digit do not");
        assert_eq!(drives(None, t.path()), fallback);
        assert_eq!(drives(Some("22 1 8:1 / / rw - ext4 /dev/sdc rw\n"), t.path()), fallback);
        let mut both = mounts_in(INFO);
        both.extend(fallback.clone());
        both.sort();
        assert_eq!(drives(Some(INFO), t.path()), both, "the named drives and the lettered folders, each once");
        // #88 review: an NTFS disk mounted elsewhere does not hide the lettered drives that mountinfo names some other way.
        let usb = "70 22 8:3 / /media/usb rw - fuseblk /dev/sdb1 rw\n";
        let mut with_usb = vec![t.path().join("D"), t.path().join("c"), PathBuf::from("/media/usb")];
        with_usb.sort();
        assert_eq!(drives(Some(usb), t.path()), with_usb);
        // A drive that is both named and lettered is listed once.
        let named_c = format!("60 22 0:50 / {} rw - drvfs C: rw\n", t.path().join("c").display());
        assert_eq!(drives(Some(&named_c), t.path()), fallback);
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
    fn without_a_wsl_kernel_the_mounts_are_still_the_evidence() {
        let t = tempfile::tempdir().expect("tempdir");
        let win = t.path().join("media/sam/Windows");
        std::fs::create_dir_all(win.join("Users/sam")).expect("mkdir");
        std::fs::create_dir_all(t.path().join("media/sam/Data")).expect("mkdir");
        std::fs::create_dir_all(t.path().join("mnt/c/Users/lee")).expect("mkdir");
        let info = format!(
            "22 1 8:1 / / rw - ext4 /dev/sda1 rw\n70 22 8:3 / {} rw - ntfs3 /dev/sda3 rw\n71 22 8:4 / {} rw - fuseblk /dev/sda4 rw\n",
            win.display(),
            t.path().join("media/sam/Data").display()
        );
        // On WSL `/mnt/c` counts beside the NTFS partition, which does not hide it (#88 review): two profiles there.
        for (wsl, profiles) in [(Wsl::No, 1), (Wsl::V2, 2)] {
            let s = scan_of(wsl, Some(&info), &t.path().join("mnt"));
            assert_eq!(s.profiles, profiles, "{wsl:?}: the NTFS partition with a Users folder is scanned");
            assert_eq!(s.paths.contains(&t.path().join("mnt/c/Users/lee/.ssh")), wsl.is_wsl(), "{wsl:?}: /mnt/c on WSL only");
            assert!(s.paths.contains(&win.join("Users/sam/.ssh")), "{wsl:?}: {:?}", s.paths);
            assert!(s.paths.contains(&win.join("Users/sam/AppData/Local/Google/Chrome/User Data")), "{wsl:?}");
            assert!(!s.paths.iter().any(|p| p.starts_with(t.path().join("media/sam/Data"))), "no Users folder: nothing to deny");
        }
        // The `/mnt/<letter>` fallback is WSL's only: a folder called `c` on another Linux is not a Windows drive.
        assert!(scan_of(Wsl::No, None, &t.path().join("mnt")).paths.is_empty());
        assert!(scan_of(Wsl::No, Some("22 1 8:1 / / rw - ext4 /dev/sda1 rw\n"), &t.path().join("mnt")).drives.is_empty());
        assert_eq!(scan_of(Wsl::V2, None, &t.path().join("mnt")).profiles, 1, "WSL keeps the fallback");
        assert_eq!(
            mounts_in("5 1 0:9 / /m rw - ntfs-3g x rw\n6 1 0:9 / /n rw - fuse.ntfs-3g x rw\n7 1 0:9 / /o rw - ntfs y rw\n").len(),
            3
        );
    }

    #[test]
    fn cmd_exe_is_found_on_the_first_drive_that_has_it() {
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
