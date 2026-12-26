//! Path helpers shared by definitions.

use std::path::{Path, PathBuf};

/// Expand a leading `~` to the user's home directory. Paths without one are
/// returned unchanged; relative paths are resolved against `base`.
pub fn resolve(raw: &str, base: &Path) -> PathBuf {
    let expanded = expand_home(raw);
    if expanded.is_absolute() { expanded } else { base.join(expanded) }
}

/// Expand a leading `~` (alone or followed by `/`) to `$HOME`.
pub fn expand_home(raw: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match (raw.strip_prefix('~'), home) {
        (Some(""), Some(h)) => h,
        (Some(rest), Some(h)) if rest.starts_with('/') => h.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(raw),
    }
}

/// The path the filesystem will actually use: `.` and `..` resolved, and the
/// deepest part that exists followed through symlinks (`/tmp` is
/// `/private/tmp` on macOS). What does not exist yet is kept as written.
pub fn real(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut lexical = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                lexical.pop();
            }
            Component::CurDir => {}
            other => lexical.push(other.as_os_str()),
        }
    }
    let mut missing = Vec::new();
    let mut base = lexical.as_path();
    loop {
        if let Ok(found) = std::fs::canonicalize(base) {
            return missing.iter().rev().fold(found, |acc: PathBuf, part| acc.join(part));
        }
        match (base.parent(), base.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name.to_os_string());
                base = parent;
            }
            _ => return lexical,
        }
    }
}

/// Whether `path` is inside a system temp folder (`$TMPDIR`, `/tmp`, `/var/folders`, `/var/tmp`,
/// `/dev/shm`), compared on real paths. Runs with tools are denied those folders as a whole, so a
/// grant or knowledge source there could not work, and opening the way to it would open the
/// folder around it (#40 Z3-F06).
pub fn in_system_temp(path: &Path) -> bool {
    let temp = std::env::temp_dir();
    let roots = [
        temp.as_path(),
        Path::new("/tmp"),
        Path::new("/private/tmp"),
        Path::new("/var/folders"),
        Path::new("/private/var/folders"),
        Path::new("/var/tmp"),
        Path::new("/dev/shm"),
    ];
    roots.iter().any(|r| r.exists() && within(path, r))
}

/// Whether `inner` is `outer` or inside it, on real paths. Folders are case-insensitive on macOS, so there `~/hangar`
/// is inside `~/Hangar`; on Linux the same holds under a mount that is case-insensitive (WSL's Windows drives, FAT,
/// exFAT, NTFS, SMB), see [`case_insensitive_mounts`].
pub fn within(inner: &Path, outer: &Path) -> bool {
    within_real(&real(inner), &real(outer))
}

/// [`within`] for paths that are already real (no filesystem calls): for a
/// walk that started at a real root and never follows a symlink.
pub fn within_real(inner: &Path, outer: &Path) -> bool {
    within_on(inner, outer, if cfg!(target_os = "macos") { &[] } else { insensitive_mounts() }, cfg!(target_os = "macos"))
}

/// [`within_real`] with the case-insensitive mounts given and whether every path folds (macOS): letter case is folded
/// when `all` is set or when either path is under one of `mounts`.
fn within_on(inner: &Path, outer: &Path, mounts: &[PathBuf], all: bool) -> bool {
    let fold = all || mounts.iter().any(|m| inner.starts_with(m) || outer.starts_with(m));
    let text = |p: &Path| {
        let t = p.to_string_lossy();
        PathBuf::from(if fold { t.to_lowercase() } else { t.into_owned() })
    };
    text(inner).starts_with(text(outer))
}

/// The mounts of this machine that treat letter case as the same, read once when first asked (Linux; none elsewhere).
/// Case-insensitivity belongs to the file system, not the operating system (#88 R08-F002): a grant spelled `/mnt/c/users/x`
/// is the folder `/mnt/c/Users/x`. A mount made after Hangar started is not seen until it restarts.
fn insensitive_mounts() -> &'static [PathBuf] {
    static MOUNTS: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    MOUNTS.get_or_init(|| {
        if cfg!(target_os = "linux") {
            std::fs::read_to_string("/proc/self/mountinfo").map(|t| case_insensitive_mounts(&t)).unwrap_or_default()
        } else {
            Vec::new()
        }
    })
}

/// The mount points in `mountinfo` (the text of `/proc/self/mountinfo`) whose file system is case-insensitive: FAT
/// (`vfat`, `msdos`), `exfat`, NTFS (`ntfs`, `ntfs3`, and `fuseblk`, which NTFS-3G and exFAT FUSE drivers use), SMB
/// (`cifs`, `smb3`) and WSL's Windows drives (`9p` with `aname=drvfs`, or a Windows drive letter as its source).
pub fn case_insensitive_mounts(mountinfo: &str) -> Vec<PathBuf> {
    let unescape = |s: &str| -> String {
        let (mut out, mut rest) = (Vec::new(), s.as_bytes());
        while let Some((&b, tail)) = rest.split_first() {
            rest = tail;
            let octal = (b == b'\\').then(|| rest.get(..3)).flatten().filter(|d| d.iter().all(|c| (b'0'..=b'7').contains(c)));
            match octal {
                Some(d) => {
                    out.push(d.iter().fold(0u32, |n, c| n * 8 + u32::from(c - b'0')) as u8);
                    rest = &rest[3..];
                }
                None => out.push(b),
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    let mut out = Vec::new();
    for line in mountinfo.lines() {
        let Some((left, right)) = line.split_once(" - ") else { continue };
        let (Some(point), mut tail) = (left.split_whitespace().nth(4), right.split_whitespace()) else { continue };
        let (fstype, source, options) = (tail.next().unwrap_or(""), tail.next().unwrap_or(""), tail.next().unwrap_or(""));
        let drive_letter = source.len() >= 2 && source.as_bytes()[0].is_ascii_alphabetic() && source.as_bytes()[1] == b':';
        let insensitive = match fstype {
            "vfat" | "msdos" | "exfat" | "ntfs" | "ntfs3" | "fuseblk" | "cifs" | "smb3" => true,
            "9p" => options.contains("aname=drvfs") || drive_letter,
            _ => false,
        };
        if insensitive {
            out.push(PathBuf::from(unescape(point)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_home_and_resolves_relative_paths() {
        let home = PathBuf::from(std::env::var("HOME").expect("HOME is set in tests"));
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("~/x/y"), home.join("x/y"));
        assert_eq!(expand_home("~other/x"), PathBuf::from("~other/x"));
        assert_eq!(resolve("scripts/a.sh", Path::new("/base")), PathBuf::from("/base/scripts/a.sh"));
        assert_eq!(resolve("/abs", Path::new("/base")), PathBuf::from("/abs"));
    }

    #[test]
    fn real_paths_see_through_dots_and_symlinks() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path().join("Hangar");
        std::fs::create_dir_all(home.join("automations")).expect("mkdir");
        std::fs::create_dir_all(t.path().join("work")).expect("mkdir");
        assert!(within(&t.path().join("work/../Hangar/automations"), &home), "`..` back into the home");
        std::os::unix::fs::symlink(&home, t.path().join("notes")).expect("symlink");
        assert!(within(&t.path().join("notes/automations/new"), &home), "a symlink into the home, to a folder not made yet");
        assert!(!within(&t.path().join("work"), &home));
        assert!(within(&home, &t.path().join("work/..")), "a grant of the parent contains the home");
        if cfg!(target_os = "macos") {
            assert!(within(&t.path().join("hangar/automations"), &home), "case-insensitive on macOS");
        }
    }

    /// #88 R08-F002: letter case is folded under the case-insensitive mounts of Linux, not only on macOS.
    #[test]
    fn case_is_folded_under_a_case_insensitive_mount_and_nowhere_else() {
        let mountinfo = "\
22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n\
40 22 0:35 / /mnt/c rw,noatime - 9p C:\\134 rw,dirsync,aname=drvfs;path=C:\\;uid=1000\n\
41 22 0:36 / /mnt/d rw,noatime - 9p D:\\134 rw,aname=drvfs\n\
42 22 8:17 / /media/usb\\040stick rw - vfat /dev/sdb1 rw,fmask=0022\n\
43 22 8:18 / /srv/x rw - exfat /dev/sdb2 rw\n\
44 22 0:40 / /share rw - cifs //nas/share rw\n\
45 22 0:41 / /plan9 rw - 9p other rw,trans=virtio\n\
not a mount line\n";
        let mounts = case_insensitive_mounts(mountinfo);
        let want: Vec<PathBuf> = ["/mnt/c", "/mnt/d", "/media/usb stick", "/srv/x", "/share"].iter().map(PathBuf::from).collect();
        assert_eq!(mounts, want, "an ext4 root and a plain 9p share are case-sensitive; an escaped space is read back");
        let yes = |a: &str, b: &str| within_on(Path::new(a), Path::new(b), &mounts, false);
        assert!(yes("/mnt/c/users/sam/hangar/automations", "/mnt/c/Users/Sam/Hangar"), "a lower-cased grant of the home");
        assert!(yes("/mnt/c/Users/Sam/AppData/x", "/mnt/c/users/sam/appdata"), "a secret folder spelled in lower case");
        assert!(yes("/mnt/c/users/sam", "/MNT/c"), "a path above the mount folds when the other is under it");
        assert!(!yes("/home/Sam/x", "/home/sam"), "a case-sensitive folder is not folded");
        assert!(!yes("/mnt/e/Users/sam", "/mnt/e/users"), "nor a drive that is not a case-insensitive mount");
        assert!(!yes("/Nowhere/Home/a", "/nowhere/home"), "outside every mount, case matters");
        assert!(within_on(Path::new("/Nowhere/Home/a"), Path::new("/nowhere/home"), &[], true), "and always on macOS");
    }

    #[test]
    fn within_real_compares_without_the_filesystem() {
        // Nothing here exists, and a symlink is not seen through: the caller resolved both.
        assert!(within_real(Path::new("/nowhere/home/state/x"), Path::new("/nowhere/home/state")));
        assert!(within_real(Path::new("/nowhere/home"), Path::new("/nowhere/home")));
        assert!(!within_real(Path::new("/nowhere/homestead"), Path::new("/nowhere/home")), "whole components only");
        assert_eq!(
            within_real(Path::new("/Nowhere/Home/a"), Path::new("/nowhere/home")),
            cfg!(target_os = "macos"),
            "case-insensitive on macOS only"
        );
    }
}
