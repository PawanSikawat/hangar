//! A folder tree Hangar works in after a run, where a process of the run may still be changing
//! names (#40 Z3-F01).
//!
//! Settling a run (replacing links that lead out, trimming to the size cap, setting AI-tool config
//! aside, a re-run's copy) runs with the owner's rights over a tree the run controlled. A path
//! looked up twice can lead somewhere else the second time: a folder swapped for a symlink, a
//! removed link re-created pointing at an owner's file. So nothing here looks a path up from the
//! top twice. A [`Dir`] is an open directory; each step goes through it (`openat`, `fstatat`,
//! `unlinkat`, `renameat`, `readlinkat`) with `O_NOFOLLOW` on every name and `O_DIRECTORY` on every
//! folder: a swapped-in symlink is refused (`ELOOP`/`ENOTDIR`), never followed. New files are
//! made with `O_CREAT|O_EXCL|O_NOFOLLOW` under a unique name and renamed into place; a rename
//! replaces a symlink without following it.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Component, Path};
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::{AtFlags, FileType, Mode, OFlags, RenameFlags};
use rustix::io::Errno;

/// What a name is, as the folder holds it (a symlink is a symlink, never what it points at).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Symlink,
    /// A pipe, socket or device.
    Other,
}

impl Kind {
    fn of(t: FileType) -> Kind {
        match t {
            FileType::RegularFile => Kind::File,
            FileType::Directory => Kind::Dir,
            FileType::Symlink => Kind::Symlink,
            _ => Kind::Other,
        }
    }
}

/// One name in a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: OsString,
    pub kind: Kind,
}

/// An open folder. Every operation is relative to it and never follows a link.
#[derive(Debug)]
pub struct Dir {
    fd: OwnedFd,
}

fn io_err(e: Errno) -> io::Error {
    io::Error::from(e)
}

/// Give every folder under `path` (and `path`) its owner's full access, never following a link, so
/// a tree a run locked (`chmod 000`) can be listed and removed. Folders are opened one name at a
/// time; one that is a link is not changed (#40 Z3-F05).
pub fn unlock_tree(path: &Path) -> io::Result<()> {
    let root = match Dir::open_root(path) {
        Ok(root) => root,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return Err(e) };
            Dir::open_root(parent)?.unlock_sub(name)?;
            Dir::open_root(path)?
        }
        Err(e) => return Err(e),
    };
    unlock_below(&root)
}

fn unlock_below(dir: &Dir) -> io::Result<()> {
    // The folder itself too: one without write access cannot have its names removed. The owner's
    // bits are added; the rest of the mode (group, others, setgid) stays as it was.
    let mode = rustix::fs::fstat(&dir.fd).map_or(0, |st| st.st_mode & 0o7777);
    let _ = rustix::fs::fchmod(&dir.fd, Mode::from_raw_mode(mode as rustix::fs::RawMode) | Mode::RWXU);
    for e in dir.entries()? {
        if e.kind != Kind::Dir {
            continue;
        }
        let inner = match dir.sub(&e.name) {
            Ok(inner) => inner,
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                dir.unlock_sub(&e.name)?;
                dir.sub(&e.name)?
            }
            // Gone, or swapped for a link since the listing: nothing to open.
            Err(_) => continue,
        };
        unlock_below(&inner)?;
    }
    Ok(())
}

/// A single plain name: no separator, not `.` or `..`, not empty.
fn plain(name: &OsStr) -> io::Result<()> {
    let b = name.as_bytes();
    if b.is_empty() || b == b"." || b == b".." || b.contains(&b'/') || b.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a plain name"));
    }
    Ok(())
}

/// `chmod u=rwx` on the name `name` in the folder `parent`, never through a link. Where the
/// system's `fchmodat` takes no such flag (Linux) the name is opened as a path handle (which a
/// link cannot be) and changed through it.
#[cfg(not(target_os = "linux"))]
fn chmod_sub_no_follow(parent: &OwnedFd, name: &OsStr) -> io::Result<()> {
    rustix::fs::chmodat(parent, name, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW).map_err(io_err)
}

#[cfg(target_os = "linux")]
fn chmod_sub_no_follow(parent: &OwnedFd, name: &OsStr) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let handle = rustix::fs::openat(parent, name, flags, Mode::empty()).map_err(io_err)?;
    rustix::fs::chmod(format!("/proc/self/fd/{}", handle.as_raw_fd()), Mode::RWXU).map_err(io_err)
}

const DIR_FLAGS: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

impl Dir {
    /// Open `path` as a folder. Its last name is not followed (a symlink there is refused); the
    /// folders above it are Hangar's own (`live/`, `runs/`), so they may be links.
    pub fn open_root(path: &Path) -> io::Result<Dir> {
        let fd = rustix::fs::open(path, DIR_FLAGS, Mode::empty()).map_err(io_err)?;
        Ok(Dir { fd })
    }

    /// Open the folder `name` in this one; a symlink (or a file) there is refused.
    pub fn sub(&self, name: &OsStr) -> io::Result<Dir> {
        plain(name)?;
        let fd = rustix::fs::openat(&self.fd, name, DIR_FLAGS, Mode::empty()).map_err(io_err)?;
        Ok(Dir { fd })
    }

    /// Open the folder at the relative path `rel`, one name at a time, each refused if it is a
    /// link. An empty path is this folder again.
    pub fn descend(&self, rel: &Path) -> io::Result<Dir> {
        let mut parts = rel.components().map(|c| match c {
            Component::Normal(n) => Ok(n),
            _ => Err(io::Error::new(io::ErrorKind::InvalidInput, "not a relative path inside the folder")),
        });
        let Some(first) = parts.next() else { return self.reopen() };
        let mut cur = self.sub(first?)?;
        for part in parts {
            cur = cur.sub(part?)?;
        }
        Ok(cur)
    }

    fn reopen(&self) -> io::Result<Dir> {
        let fd = rustix::fs::openat(&self.fd, ".", DIR_FLAGS, Mode::empty()).map_err(io_err)?;
        Ok(Dir { fd })
    }

    /// The names in this folder (not `.` or `..`), in the order the disk gives them.
    pub fn entries(&self) -> io::Result<Vec<Entry>> {
        let dir = rustix::fs::Dir::read_from(&self.fd).map_err(io_err)?;
        let mut out = Vec::new();
        for e in dir {
            let e = e.map_err(io_err)?;
            let name = OsStr::from_bytes(e.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            let kind = match e.file_type() {
                FileType::Unknown => self.stat(name)?.0,
                t => Kind::of(t),
            };
            out.push(Entry { name: name.to_os_string(), kind });
        }
        Ok(out)
    }

    /// What `name` is and its length, without following it.
    pub fn stat(&self, name: &OsStr) -> io::Result<(Kind, u64)> {
        plain(name)?;
        let st = rustix::fs::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW).map_err(io_err)?;
        Ok((Kind::of(FileType::from_raw_mode(st.st_mode)), u64::try_from(st.st_size).unwrap_or(0)))
    }

    /// The text of the symlink `name`.
    pub fn read_link(&self, name: &OsStr) -> io::Result<OsString> {
        plain(name)?;
        let target = rustix::fs::readlinkat(&self.fd, name, Vec::new()).map_err(io_err)?;
        Ok(OsString::from_vec(target.into_bytes()))
    }

    /// Give the folder `name` here its owner's full access (`rwx`), without following a link: a
    /// run may have taken it away (`chmod 000`) so Hangar cannot list or remove it (#40 Z3-F05).
    /// A name that is not a plain folder is refused.
    pub fn unlock_sub(&self, name: &OsStr) -> io::Result<()> {
        plain(name)?;
        if self.stat(name)?.0 != Kind::Dir {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a folder"));
        }
        chmod_sub_no_follow(&self.fd, name)
    }

    /// Remove the name `name` (a link is removed itself; a folder is refused).
    pub fn unlink(&self, name: &OsStr) -> io::Result<()> {
        plain(name)?;
        rustix::fs::unlinkat(&self.fd, name, AtFlags::empty()).map_err(io_err)
    }

    /// Rename `from` to `to` in this folder, replacing whatever `to` is without following it.
    pub fn rename(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        plain(from)?;
        plain(to)?;
        rustix::fs::renameat(&self.fd, from, &self.fd, to).map_err(io_err)
    }

    /// Rename `from` to `to` only when nothing is named `to`: an existing name is never replaced
    /// (`AlreadyExists`). Where the disk cannot do that in one step, a look first (the name is
    /// then at most one a run made in this folder, which a rename cannot take out of it).
    pub fn rename_new(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        plain(from)?;
        plain(to)?;
        match rustix::fs::renameat_with(&self.fd, from, &self.fd, to, RenameFlags::NOREPLACE) {
            Ok(()) => Ok(()),
            Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => match self.stat(to) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => self.rename(from, to),
                _ => Err(io::Error::from(io::ErrorKind::AlreadyExists)),
            },
            Err(e) => Err(io_err(e)),
        }
    }

    /// Create the file `name` for writing; it must not exist (`O_EXCL` also refuses a symlink
    /// there, even a dangling one). Mode 0644.
    pub fn create_new(&self, name: &OsStr) -> io::Result<File> {
        plain(name)?;
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = rustix::fs::openat(&self.fd, name, flags, Mode::RUSR | Mode::WUSR | Mode::RGRP | Mode::ROTH).map_err(io_err)?;
        Ok(File::from(fd))
    }

    /// The folder `name` in this one, made with mode 0700 when it is missing and set to 0700 through the open
    /// handle, never through a name: a link (or a file) there is refused, and a name swapped for a link after the
    /// open changes nothing (`fchmod` is on the folder that was opened) (#69 review CF5).
    pub fn sub_private(&self, name: &OsStr) -> io::Result<Dir> {
        plain(name)?;
        match rustix::fs::mkdirat(&self.fd, name, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(e) => return Err(io_err(e)),
        }
        // A folder an earlier run left unopenable (`chmod 000`) is given its owner's access back, without following a
        // link, and opened again.
        let sub = match self.sub(name) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                self.unlock_sub(name)?;
                self.sub(name)?
            }
            other => other?,
        };
        rustix::fs::fchmod(&sub.fd, Mode::RWXU).map_err(io_err)?;
        Ok(sub)
    }

    /// Open the regular file `name` for reading. A link, pipe or device is refused, and opening
    /// never waits on one.
    pub fn open_file(&self, name: &OsStr) -> io::Result<File> {
        plain(name)?;
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let fd = rustix::fs::openat(&self.fd, name, flags, Mode::empty()).map_err(io_err)?;
        let st = rustix::fs::fstat(&fd).map_err(io_err)?;
        if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
        }
        Ok(File::from(fd))
    }

    /// Make `name` a plain file holding `text`, replacing what is there (a symlink included)
    /// without following it: written whole to a unique new name, then renamed over `name`.
    pub fn replace_with_text(&self, name: &OsStr, text: &str) -> io::Result<()> {
        use io::Write as _;
        plain(name)?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut made = None;
        for _ in 0..100 {
            let tmp = OsString::from(format!(".hangar-new-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            match self.create_new(&tmp) {
                Ok(f) => {
                    made = Some((tmp, f));
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        let (tmp, mut file) = made.ok_or_else(|| io::Error::from(io::ErrorKind::AlreadyExists))?;
        let done = file.write_all(text.as_bytes()).and_then(|()| file.flush()).and_then(|()| self.rename(&tmp, name));
        if done.is_err() {
            let _ = self.unlink(&tmp);
        }
        done
    }

    /// The device, inode and birth ([`birth`]) of this folder, from the open handle.
    pub fn id(&self) -> io::Result<(u64, u64, u64)> {
        use std::os::unix::fs::MetadataExt as _;
        let meta = File::from(self.fd.try_clone()?).metadata()?;
        Ok((meta.dev(), meta.ino(), birth(&meta)))
    }

    /// Make the folder `name` here (mode 0755); an existing name is refused (`AlreadyExists`).
    pub fn make_dir(&self, name: &OsStr) -> io::Result<()> {
        plain(name)?;
        rustix::fs::mkdirat(&self.fd, name, Mode::RWXU | Mode::RGRP | Mode::XGRP | Mode::ROTH | Mode::XOTH).map_err(io_err)
    }

    /// Remove the empty folder `name` here.
    pub fn remove_dir(&self, name: &OsStr) -> io::Result<()> {
        plain(name)?;
        rustix::fs::unlinkat(&self.fd, name, AtFlags::REMOVEDIR).map_err(io_err)
    }

    /// Remove `name` and everything under it, through open folders, never following a link (a link is removed itself).
    /// A folder that was locked is given its owner's access back first. At most [`TREE_DEPTH`] folders deep. It goes on past
    /// an error (one name it cannot remove, a folder too deep) and removes everything else it can; the error it returns
    /// names every failure (the first kind of error is kept, so a caller can tell a name that was gone) (#88 review, snap-5).
    pub fn remove_tree(&self, name: &OsStr) -> io::Result<()> {
        let mut failed = Vec::new();
        self.remove_tree_at(name, 0, &mut failed);
        let Some((kind, _)) = failed.first() else { return Ok(()) };
        let shown: Vec<&str> = failed.iter().take(REMOVE_SHOWN).map(|(_, why)| why.as_str()).collect();
        let more = failed.len().saturating_sub(REMOVE_SHOWN);
        let more = if more > 0 { format!(" (and {more} more)") } else { String::new() };
        Err(io::Error::new(*kind, format!("{}{more}", shown.join("; "))))
    }

    fn remove_tree_at(&self, name: &OsStr, depth: usize, failed: &mut Vec<(io::ErrorKind, String)>) {
        let shown = name.to_string_lossy();
        let mut fail = |e: io::Error| failed.push((e.kind(), format!("{shown}: {e}")));
        if let Err(e) = plain(name) {
            return fail(e);
        }
        match self.stat(name) {
            Err(e) => return fail(e),
            Ok((kind, _)) if kind != Kind::Dir => return self.unlink(name).unwrap_or_else(fail),
            Ok(_) => {}
        }
        if depth > TREE_DEPTH {
            return fail(io::Error::other("too deep to remove"));
        }
        let inner = match self.sub(name) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => self.unlock_sub(name).and_then(|()| self.sub(name)),
            other => other,
        };
        let inner = match inner {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        let entries = match inner.entries() {
            Ok(e) => e,
            Err(e) => return fail(e),
        };
        let before = failed.len();
        for e in entries {
            inner.remove_tree_at(&e.name, depth + 1, failed);
        }
        drop(inner);
        // A folder with something left in it cannot be removed: its own error would only repeat the cause.
        if failed.len() == before {
            if let Err(e) = self.remove_dir(name) {
                failed.push((e.kind(), format!("{shown}: {e}")));
            }
        }
    }

    /// Make `name` a plain file holding `bytes` with permission bits `mode`, replacing what is there (a link included)
    /// without following it: written whole to a unique new name, then renamed over `name`. A folder in the way is refused.
    pub fn replace_with_file(&self, name: &OsStr, bytes: &[u8], mode: u32) -> io::Result<()> {
        use io::Write as _;
        use std::os::unix::fs::PermissionsExt as _;
        plain(name)?;
        let (tmp, mut file) = self.unique_new()?;
        let done = file
            .write_all(bytes)
            .and_then(|()| file.set_permissions(std::fs::Permissions::from_mode(mode & 0o7777)))
            .and_then(|()| file.flush())
            .and_then(|()| self.rename(&tmp, name));
        if done.is_err() {
            let _ = self.unlink(&tmp);
        }
        done
    }

    /// Make `name` a symlink to `target`, replacing what is there (not a folder) without following it.
    pub fn replace_with_link(&self, name: &OsStr, target: &OsStr) -> io::Result<()> {
        plain(name)?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..100 {
            let tmp = OsString::from(format!(".hangar-link-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            match rustix::fs::symlinkat(target, &self.fd, &tmp) {
                Ok(()) => {
                    let done = self.rename(&tmp, name);
                    if done.is_err() {
                        let _ = self.unlink(&tmp);
                    }
                    return done;
                }
                Err(Errno::EXIST) => {}
                Err(e) => return Err(io_err(e)),
            }
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists))
    }

    /// A new file under a unique name, for [`Dir::replace_with_file`].
    fn unique_new(&self) -> io::Result<(OsString, File)> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..100 {
            let tmp = OsString::from(format!(".hangar-new-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            match self.create_new(&tmp) {
                Ok(f) => return Ok((tmp, f)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists))
    }
}

/// How many folders deep [`Dir::remove_tree`] goes.
pub const TREE_DEPTH: usize = 256;
/// The most failures [`Dir::remove_tree`] names in its error.
const REMOVE_SHOWN: usize = 6;

/// When an entry was made, in nanoseconds since 1970, or 0 where the file system does not say. Linux hands a deleted
/// folder's inode to the next one made, so the inode alone would take a folder made again at the same path for the old
/// one; a rename keeps the birth (#88: a git folder's identity).
pub fn birth(m: &std::fs::Metadata) -> u64 {
    m.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).and_then(|d| u64::try_from(d.as_nanos()).ok()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    /// CF5: a private folder is made and kept 0700 through its handle; a link or a file in its place is refused,
    /// and nothing behind the link is touched.
    #[test]
    fn a_private_sub_folder_is_made_through_the_handle_and_a_link_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let root = Dir::open_root(t.path()).expect("open");
        let made = root.sub_private(OsStr::new("p")).expect("made");
        assert_eq!(std::fs::metadata(t.path().join("p")).expect("meta").permissions().mode() & 0o777, 0o700);
        std::fs::set_permissions(t.path().join("p"), std::fs::Permissions::from_mode(0o755)).expect("widen");
        root.sub_private(OsStr::new("p")).expect("again");
        assert_eq!(std::fs::metadata(t.path().join("p")).expect("meta").permissions().mode() & 0o777, 0o700, "set back");
        drop(made);
        let target = t.path().join("elsewhere");
        std::fs::create_dir(&target).expect("mkdir");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::os::unix::fs::symlink(&target, t.path().join("l")).expect("link");
        assert!(root.sub_private(OsStr::new("l")).is_err(), "a link is refused");
        assert_eq!(std::fs::metadata(&target).expect("meta").permissions().mode() & 0o777, 0o755, "untouched");
        std::fs::write(t.path().join("f"), "x").expect("w");
        assert!(root.sub_private(OsStr::new("f")).is_err());
        assert!(root.sub_private(OsStr::new("a/b")).is_err(), "one plain name");
        // Info: a folder an earlier run left at mode 000 is repaired, not refused.
        std::fs::create_dir(t.path().join("locked")).expect("mkdir");
        std::fs::set_permissions(t.path().join("locked"), std::fs::Permissions::from_mode(0o000)).expect("lock");
        if std::fs::read_dir(t.path().join("locked")).is_err() {
            root.sub_private(OsStr::new("locked")).expect("repaired and opened");
            assert_eq!(std::fs::metadata(t.path().join("locked")).expect("meta").permissions().mode() & 0o777, 0o700);
        }
    }

    use super::*;
    use std::os::unix::fs::symlink;

    fn names(d: &Dir) -> Vec<String> {
        let mut v: Vec<String> = d.entries().expect("entries").into_iter().map(|e| e.name.to_string_lossy().to_string()).collect();
        v.sort();
        v
    }

    fn setup() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let t = tempfile::tempdir().expect("tempdir");
        let (ws, out) = (t.path().join("ws"), t.path().join("outside"));
        std::fs::create_dir_all(ws.join("sub/deep")).expect("mkdir");
        std::fs::create_dir_all(&out).expect("mkdir");
        std::fs::write(out.join("secret"), "owner's").expect("w");
        (t, ws, out)
    }

    /// #40 Z3-F01: a folder swapped for a symlink is refused at every step, never followed.
    #[test]
    fn a_link_is_refused_where_a_folder_is_expected_and_nothing_follows_it() {
        let (_t, ws, out) = setup();
        let root = Dir::open_root(&ws).expect("opens");
        assert_eq!(names(&root.descend(Path::new("sub")).expect("a folder")), ["deep"]);
        assert_eq!(names(&root.descend(Path::new("")).expect("itself")), ["sub"]);
        symlink(&out, ws.join("swapped")).expect("link");
        assert!(root.sub(OsStr::new("swapped")).is_err(), "a symlink to a folder is not a folder here");
        assert!(root.descend(Path::new("swapped")).is_err());
        symlink(&out, ws.join("sub/deep2")).expect("link");
        assert!(root.descend(Path::new("sub/deep2")).is_err(), "any component, not only the last");
        // The root itself is not followed either.
        assert!(Dir::open_root(&ws.join("swapped")).is_err());
        assert!(Dir::open_root(&ws.join("missing")).is_err());
        // Only plain names inside the folder.
        for bad in ["..", ".", "", "a/b"] {
            assert!(root.sub(OsStr::new(bad)).is_err(), "{bad:?}");
            assert!(root.unlink(OsStr::new(bad)).is_err());
            assert!(root.stat(OsStr::new(bad)).is_err());
        }
        assert!(root.descend(Path::new("../outside")).is_err());
        assert!(root.descend(Path::new("/tmp")).is_err());
        assert_eq!(std::fs::read_to_string(out.join("secret")).expect("r"), "owner's");
    }

    #[test]
    fn names_kinds_links_and_removal_are_the_folders_own() {
        let (_t, ws, out) = setup();
        std::fs::write(ws.join("f.txt"), "12345").expect("w");
        symlink(out.join("secret"), ws.join("link")).expect("link");
        assert!(std::process::Command::new("mkfifo").arg(ws.join("pipe")).status().expect("mkfifo").success());
        let root = Dir::open_root(&ws).expect("opens");
        let kind = |n: &str| root.stat(OsStr::new(n)).expect("stat");
        assert_eq!(kind("f.txt"), (Kind::File, 5));
        assert_eq!(kind("sub").0, Kind::Dir);
        assert_eq!(kind("link").0, Kind::Symlink, "a link is a link, not its target");
        assert_eq!(kind("pipe").0, Kind::Other);
        assert_eq!(names(&root), ["f.txt", "link", "pipe", "sub"]);
        assert_eq!(root.read_link(OsStr::new("link")).expect("read"), out.join("secret").as_os_str());
        assert!(root.read_link(OsStr::new("f.txt")).is_err());
        assert!(root.open_file(OsStr::new("link")).is_err(), "a link is never opened");
        assert!(root.open_file(OsStr::new("pipe")).is_err(), "a pipe is refused without waiting");
        assert!(root.open_file(OsStr::new("sub")).is_err());
        let mut text = String::new();
        std::io::Read::read_to_string(&mut root.open_file(OsStr::new("f.txt")).expect("opens"), &mut text).expect("read");
        assert_eq!(text, "12345");
        root.unlink(OsStr::new("link")).expect("unlinks the link itself");
        assert!(out.join("secret").exists());
        assert!(root.unlink(OsStr::new("sub")).is_err(), "a folder is not unlinked as a file");
        assert!(root.stat(OsStr::new("gone")).is_err());
    }

    #[test]
    fn a_new_file_never_replaces_a_name_or_follows_a_link_and_a_rename_replaces_a_link_whole() {
        let (_t, ws, out) = setup();
        let root = Dir::open_root(&ws).expect("opens");
        symlink(out.join("secret"), ws.join("link")).expect("link");
        symlink(out.join("nowhere"), ws.join("dangling")).expect("link");
        std::fs::write(ws.join("there"), "mine").expect("w");
        for n in ["link", "dangling", "there"] {
            let e = root.create_new(OsStr::new(n)).expect_err("a name that exists is refused");
            assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{n}");
        }
        assert!(!out.join("nowhere").exists() && std::fs::read_to_string(out.join("secret")).expect("r") == "owner's");
        root.replace_with_text(OsStr::new("link"), "note\n").expect("replaces");
        assert_eq!(std::fs::read_to_string(ws.join("link")).expect("r"), "note\n");
        assert!(!ws.join("link").is_symlink() && std::fs::read_to_string(out.join("secret")).expect("r") == "owner's");
        root.replace_with_text(OsStr::new("fresh"), "x").expect("a new name too");
        assert!(names(&root).iter().all(|n| !n.starts_with(".hangar-new-")), "no temporary file is left");
        // A folder in the way cannot be replaced: refused, no temporary file left behind.
        assert!(root.replace_with_text(OsStr::new("sub"), "x").is_err());
        assert!(names(&root).iter().all(|n| !n.starts_with(".hangar-new-")));
        // rename_new keeps what is there.
        std::fs::write(ws.join("a"), "a").expect("w");
        assert_eq!(root.rename_new(OsStr::new("a"), OsStr::new("there")).expect_err("taken").kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(ws.join("there")).expect("r"), "mine");
        root.rename_new(OsStr::new("a"), OsStr::new("b")).expect("free");
        assert!(ws.join("b").is_file() && !ws.join("a").exists());
        assert!(root.rename_new(OsStr::new("missing"), OsStr::new("c")).is_err());
    }

    /// #88 (Linux CI): a folder made again at a path keeps no identity of the one before it, even where the inode is
    /// handed on, a rename keeps the identity, and the open handle and the path give the same one. Where the file
    /// system tells no birth (0) the identity is device and inode, as before.
    #[test]
    fn a_folder_made_again_is_another_and_a_renamed_one_is_the_same() {
        let (_t, ws, _out) = setup();
        let first = ws.join("repo");
        std::fs::create_dir(&first).expect("mkdir");
        let meta = std::fs::symlink_metadata(&first).expect("meta");
        let id = Dir::open_root(&first).expect("opens").id().expect("id");
        assert_eq!(id, crate::gitguard::folder_identity(&first).expect("there"), "the handle and the path agree");
        let born = birth(&meta);
        // Renamed away and back: the same folder.
        std::fs::rename(&first, ws.join("aside")).expect("mv");
        std::fs::rename(ws.join("aside"), &first).expect("mv back");
        assert_eq!(crate::gitguard::folder_identity(&first), Some(id));
        // Removed and made again: another one, whatever inode it gets, wherever births are told.
        std::fs::remove_dir(&first).expect("rm");
        std::fs::create_dir(&first).expect("mkdir again");
        let again = crate::gitguard::folder_identity(&first).expect("there");
        if born == 0 {
            eprintln!("SKIPPED part: this file system tells no birth time, so identity is device and inode only");
        } else {
            assert_ne!(again, id, "a folder made again is another one");
        }
    }

    /// r7: the folder tools of the restore after a run: identity from the handle, making and removing names, a whole tree
    /// removed without following a link, and a file or a link put in place of whatever was there.
    #[test]
    fn a_folder_is_identified_filled_and_emptied_without_following_a_link() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let (_t, ws, out) = setup();
        let root = Dir::open_root(&ws).expect("opens");
        let meta = std::fs::metadata(&ws).expect("meta");
        assert_eq!(root.id().expect("id"), (meta.dev(), meta.ino(), birth(&meta)));
        root.make_dir(OsStr::new("made")).expect("made");
        assert_eq!(root.make_dir(OsStr::new("made")).expect_err("taken").kind(), io::ErrorKind::AlreadyExists);
        assert!(root.make_dir(OsStr::new("a/b")).is_err());
        root.remove_dir(OsStr::new("made")).expect("removed");
        assert!(root.remove_dir(OsStr::new("sub")).is_err(), "not empty");
        // A file replaced whole with its mode; a link replaced without following it; a folder refused.
        symlink(out.join("secret"), ws.join("l")).expect("link");
        root.replace_with_file(OsStr::new("l"), b"text", 0o750).expect("replaced");
        assert_eq!(
            (std::fs::read_to_string(ws.join("l")).expect("r"), std::fs::metadata(ws.join("l")).expect("m").permissions().mode() & 0o777),
            ("text".to_string(), 0o750)
        );
        assert_eq!(std::fs::read_to_string(out.join("secret")).expect("r"), "owner's");
        assert!(root.replace_with_file(OsStr::new("sub"), b"x", 0o600).is_err());
        root.replace_with_link(OsStr::new("l"), OsStr::new("elsewhere")).expect("linked");
        assert_eq!(std::fs::read_link(ws.join("l")).expect("l"), Path::new("elsewhere"));
        root.replace_with_link(OsStr::new("fresh"), OsStr::new("x")).expect("new name");
        assert!(root.replace_with_link(OsStr::new("sub"), OsStr::new("x")).is_err(), "a folder is not replaced by a link");
        assert!(names(&root).iter().all(|n| !n.starts_with(".hangar-")), "no temporary name is left: {:?}", names(&root));
        // A whole tree goes, a link in it is removed itself, a locked folder is opened to be emptied.
        std::fs::create_dir_all(ws.join("t/a/b/c")).expect("mkdir");
        std::fs::write(ws.join("t/a/b/c/f"), "x").expect("w");
        symlink(&out, ws.join("t/a/link")).expect("link");
        std::fs::set_permissions(ws.join("t/a/b/c"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        std::fs::set_permissions(ws.join("t/a/b"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let locked_here = std::fs::read_dir(ws.join("t/a/b")).is_err();
        root.remove_tree(OsStr::new("t")).expect("removed");
        assert!(!ws.join("t").exists() && out.join("secret").exists(), "nothing behind the link is touched (locked: {locked_here})");
        root.remove_tree(OsStr::new("l")).expect("a plain name too");
        assert!(root.remove_tree(OsStr::new("missing")).is_err());
        // Too deep to remove.
        let mut deep = ws.join("deep");
        for _ in 0..=TREE_DEPTH + 1 {
            deep = deep.join("d");
        }
        let mut at = ws.join("deep");
        std::fs::create_dir(&at).expect("mkdir");
        for _ in 0..=TREE_DEPTH + 1 {
            let d = Dir::open_root(&at).expect("open");
            d.make_dir(OsStr::new("d")).expect("deeper");
            at = at.join("d");
        }
        assert!(root.remove_tree(OsStr::new("deep")).is_err_and(|e| e.to_string().contains("too deep")));
        assert!(deep.exists());
        // snap-5: it goes on past the folder it cannot remove: two too-deep chains and plain names beside them, all of
        // which are removed but the chains, and every failure is named.
        let top = ws.join("wide");
        std::fs::create_dir(&top).expect("mkdir");
        for n in ["x", "y"] {
            let mut at = top.join(n);
            std::fs::create_dir(&at).expect("mkdir");
            for _ in 0..=TREE_DEPTH + 1 {
                Dir::open_root(&at).expect("open").make_dir(OsStr::new("d")).expect("deeper");
                at = at.join("d");
            }
        }
        for n in ["a", "b", "c"] {
            std::fs::write(top.join(n), "x").expect("w");
        }
        let e = root.remove_tree(OsStr::new("wide")).expect_err("not all removed");
        assert_eq!(e.to_string().matches("too deep").count(), 2, "every failure is named: {e}");
        let mut left: Vec<String> =
            std::fs::read_dir(&top).expect("ls").map(|f| f.expect("e").file_name().to_string_lossy().to_string()).collect();
        left.sort();
        assert_eq!(left, ["x", "y"], "the plain names beside the deep folders are gone");
        // Many failures are counted, not all listed.
        let many = ws.join("many");
        std::fs::create_dir(&many).expect("mkdir");
        for n in 0..=REMOVE_SHOWN {
            let mut at = many.join(n.to_string());
            std::fs::create_dir(&at).expect("mkdir");
            for _ in 0..=TREE_DEPTH + 1 {
                Dir::open_root(&at).expect("open").make_dir(OsStr::new("d")).expect("deeper");
                at = at.join("d");
            }
        }
        let e = root.remove_tree(OsStr::new("many")).expect_err("not all removed");
        assert!(e.to_string().contains("(and 1 more)"), "{e}");
    }

    /// #40 Z3-F05: a folder a run locked (or made read-only) gets its owner's access back, through
    /// open folders; a link is never chmod-ed and the tree behind it is not touched.
    #[test]
    fn unlock_tree_gives_back_access_without_following_a_link() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| std::fs::metadata(p).expect("meta").permissions().mode() & 0o777;
        let (_t, ws, out) = setup();
        std::fs::create_dir_all(ws.join("a/b/c")).expect("mkdir");
        std::fs::write(ws.join("a/b/c/f"), "x").expect("w");
        symlink(&out, ws.join("a/link")).expect("link");
        std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o750)).expect("chmod");
        for (p, m) in [("a/b/c", 0o000), ("a/b", 0o500), ("a", 0o100)] {
            std::fs::set_permissions(ws.join(p), std::fs::Permissions::from_mode(m)).expect("chmod");
        }
        std::fs::set_permissions(&ws, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        if std::fs::read_dir(&ws).is_ok() {
            return; // permissions are not enforced for this user
        }
        unlock_tree(&ws).expect("unlocks");
        for p in ["", "a", "a/b", "a/b/c"] {
            assert_eq!(mode(&ws.join(p)), 0o700, "{p}");
        }
        assert_eq!(mode(&out), 0o750, "the folder behind a link is not changed");
        std::fs::remove_dir_all(&ws).expect("now removable");
        // A name that is a link or a file is refused, and a missing root is an error.
        let (_t2, ws2, out2) = setup();
        symlink(&out2, ws2.join("l")).expect("link");
        std::fs::write(ws2.join("f"), "x").expect("w");
        let root = Dir::open_root(&ws2).expect("opens");
        assert!(root.unlock_sub(OsStr::new("l")).is_err() && root.unlock_sub(OsStr::new("f")).is_err());
        assert!(unlock_tree(&ws2.join("missing")).is_err());
    }

    /// Whether this user is kept out of writing a read-only folder (not root).
    fn read_only_works(p: &std::path::Path) -> bool {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        let works = std::fs::File::create(p.join("probe")).is_err();
        if !works {
            eprintln!("skipped: folder permissions are not enforced for this user (root)");
        }
        works
    }

    /// A name with a slash is no name: removing it is refused and nothing is touched.
    #[test]
    fn a_tree_is_removed_by_one_plain_name_only() {
        let (_t, ws, _out) = setup();
        let root = Dir::open_root(&ws).expect("opens");
        let e = root.remove_tree(OsStr::new("sub/deep")).expect_err("not a plain name");
        assert!(e.to_string().contains("sub/deep"), "the name is said: {e}");
        assert!(ws.join("sub/deep").exists());
    }

    /// An empty folder in a folder the run cannot write cannot be removed, and the error says so.
    #[test]
    fn a_folder_that_cannot_be_unlinked_from_its_parent_is_an_error_not_a_silent_success() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_t, ws, _out) = setup();
        let held = ws.join("held");
        std::fs::create_dir_all(held.join("empty")).expect("mkdir");
        if read_only_works(&held) {
            let root = Dir::open_root(&held).expect("opens");
            let e = root.remove_tree(OsStr::new("empty")).expect_err("cannot be removed");
            assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
            assert!(held.join("empty").exists());
            // A link or a file cannot be put in a folder that cannot be written to either.
            assert!(root.replace_with_link(OsStr::new("l"), OsStr::new("x")).is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied));
            assert!(root.replace_with_file(OsStr::new("f"), b"x", 0o600).is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied));
        }
        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    /// When every unique name for a temporary link or file is taken, the call fails with `AlreadyExists` instead of
    /// replacing anything or looping on.
    #[test]
    fn when_every_temporary_name_is_taken_a_replace_fails_and_changes_nothing() {
        let (_t, ws, _out) = setup();
        let full = ws.join("full");
        std::fs::create_dir(&full).expect("mkdir");
        let pid = std::process::id();
        // The counters are per call site and only grow: every name either could try within a run of tests is taken.
        for n in 0..5000 {
            std::fs::write(full.join(format!(".hangar-new-{pid}-{n}")), "").expect("w");
            std::os::unix::fs::symlink("x", full.join(format!(".hangar-link-{pid}-{n}"))).expect("link");
        }
        std::fs::write(full.join("keep"), "mine").expect("w");
        let root = Dir::open_root(&full).expect("opens");
        let e = root.replace_with_file(OsStr::new("keep"), b"new", 0o600).expect_err("no free name");
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        let e = root.replace_with_link(OsStr::new("keep"), OsStr::new("t")).expect_err("no free name");
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(full.join("keep")).expect("read"), "mine", "what was there is untouched");
    }
}

/// A process of a run that is still alive while its workspace settles, as a test thread (#40
/// Z3-F01): it keeps swapping what Hangar is about to use.
#[cfg(test)]
pub(crate) mod race {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::thread::JoinHandle;

    /// A racing thread that stops when dropped or told to.
    pub struct Racer {
        stop: Arc<AtomicBool>,
        wins: Arc<AtomicU64>,
        handle: Option<JoinHandle<u64>>,
    }

    impl Racer {
        /// Wait until it has got a swap in once, so the work under test meets it.
        pub fn warm_up(&self) {
            while self.wins.load(Ordering::Relaxed) == 0 {
                std::thread::yield_now();
            }
        }

        /// Stop it; how many times it got a swap in.
        pub fn finish(mut self) -> u64 {
            self.stop.store(true, Ordering::SeqCst);
            self.handle.take().map_or(0, |h| h.join().unwrap_or(0))
        }
    }

    impl Drop for Racer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
        }
    }

    /// Whenever `names[i]` in `dir` is missing, put a symlink to `victim` there (what a survivor
    /// does in the gap between a removal and a write).
    pub fn relink_when_missing(dir: PathBuf, names: Vec<String>, victim: PathBuf) -> Racer {
        spawn(move |stop, wins| {
            let mut won = 0;
            while !stop.load(Ordering::Relaxed) {
                for n in &names {
                    let p = dir.join(n);
                    if matches!(std::fs::symlink_metadata(&p), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
                        && std::os::unix::fs::symlink(&victim, &p).is_ok()
                    {
                        won += 1;
                        wins.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            won
        })
    }

    /// Over and over: move the folder `parent/name` aside, put a symlink to `bait` in its place,
    /// then put the folder back.
    pub fn swap_folder_for_link(parent: &Path, name: &str, bait: &Path) -> Racer {
        let (real, away, bait) = (parent.join(name), parent.join(format!("{name}.away")), bait.to_path_buf());
        spawn(move |stop, wins| {
            let mut won = 0;
            while !stop.load(Ordering::Relaxed) {
                if std::fs::rename(&real, &away).is_err() {
                    continue;
                }
                if std::os::unix::fs::symlink(&bait, &real).is_ok() {
                    won += 1;
                    wins.fetch_add(1, Ordering::Relaxed);
                    std::thread::yield_now();
                    let _ = std::fs::remove_file(&real);
                }
                let _ = std::fs::rename(&away, &real);
                for _ in 0..20 {
                    std::thread::yield_now();
                }
            }
            won
        })
    }

    fn spawn(f: impl FnOnce(&AtomicBool, &AtomicU64) -> u64 + Send + 'static) -> Racer {
        let (stop, wins) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        let (flag, count) = (Arc::clone(&stop), Arc::clone(&wins));
        Racer { stop, wins, handle: Some(std::thread::spawn(move || f(&flag, &count))) }
    }
}
