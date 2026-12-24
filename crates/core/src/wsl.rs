//! Whether Hangar runs inside Windows Subsystem for Linux (#81), in one place.
//!
//! WSL1 has no Linux kernel (a translation layer under a Linux-looking userland), so no Linux
//! sandbox: it is not supported. WSL2 runs a real Linux kernel: supported. What says which:
//!
//! - the kernel's release text in `/proc/sys/kernel/osrelease`: by convention WSL1's has a capital
//!   `-Microsoft` after the build number, WSL2's is `…-microsoft-standard-WSL2` (a custom kernel may
//!   be named anything);
//! - two signals independent of that name: the interop entry `/proc/sys/fs/binfmt_misc/WSLInterop*`
//!   (also what lets Linux programs start Windows ones) and the folder `/run/WSL`;
//! - `WSL_DISTRO_NAME`, which WSL sets in the distribution's processes (not in every service started
//!   by systemd), and which counts only when the kernel's text is unreadable or empty.
//!
//! All of it is read through [`Source`], so a test can simulate WSL on any machine; nothing outside
//! Linux is ever WSL. None of it has been checked on a real Windows machine (docs/roadmap.md, #81).

use std::path::Path;

/// Where the kernel names itself.
const OSRELEASE: &str = "/proc/sys/kernel/osrelease";
/// Where WSL's interop entry is registered, as `WSLInterop` or `WSLInterop-late`.
const BINFMT_DIR: &str = "/proc/sys/fs/binfmt_misc";
const BINFMT_PREFIX: &str = "WSLInterop";
/// A folder WSL makes in a running distribution.
const RUN_WSL: &str = "/run/WSL";

/// What kind of Linux this is, as far as WSL goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wsl {
    /// Not WSL.
    No,
    /// WSL1: no Linux kernel, no Linux sandbox; not supported.
    V1,
    /// WSL2: a Linux kernel in a lightweight virtual machine; supported.
    V2,
}

impl Wsl {
    /// Whether this is WSL of either kind.
    pub fn is_wsl(self) -> bool {
        self != Wsl::No
    }

    /// Whether this is WSL1, which Hangar does not support.
    pub fn unsupported(self) -> bool {
        self == Wsl::V1
    }
}

/// What detection reads.
#[derive(Debug, Clone, Default)]
pub struct Source {
    /// The kernel's release text, `None` when it cannot be read.
    pub osrelease: Option<String>,
    /// `WSL_DISTRO_NAME`.
    pub distro: Option<String>,
    /// The interop entry is registered: Linux programs here can start Windows programs.
    pub interop: bool,
    /// `/run/WSL` exists.
    pub run_wsl: bool,
}

impl Source {
    /// This machine's own: only on Linux, empty elsewhere. A debug build (tests, never a release) reads the kernel text
    /// from `HANGAR_TEST_WSL_OSRELEASE` when that is set, so the binary can be run as WSL on any machine.
    pub fn real() -> Source {
        #[cfg(debug_assertions)]
        if let Some(text) = std::env::var_os("HANGAR_TEST_WSL_OSRELEASE") {
            return Source { osrelease: text.into_string().ok(), ..Source::default() };
        }
        if !cfg!(target_os = "linux") {
            return Source::default();
        }
        Source::read(Path::new(OSRELEASE), std::env::var("WSL_DISTRO_NAME").ok(), Path::new(BINFMT_DIR), Path::new(RUN_WSL))
    }

    /// What `osrelease` holds, `distro` as given, whether `binfmt_dir` has a `WSLInterop*` entry and whether
    /// `run_wsl` exists.
    pub fn read(osrelease: &Path, distro: Option<String>, binfmt_dir: &Path, run_wsl: &Path) -> Source {
        let interop = std::fs::read_dir(binfmt_dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(BINFMT_PREFIX));
        Source { osrelease: std::fs::read_to_string(osrelease).ok(), distro, interop, run_wsl: run_wsl.exists() }
    }

    /// Either independent signal of WSL.
    fn signal(&self) -> bool {
        self.interop || self.run_wsl
    }
}

/// Which WSL, if any, `source` describes.
///
/// When the kernel's text was read and is not empty it decides: `microsoft-standard` or `WSL2` in it is WSL2; a capital
/// `Microsoft` (as in `4.4.0-19041-Microsoft`) without those is WSL1; any other text is WSL2 when it says
/// `microsoft` in lower case (a custom WSL2 kernel) or when an independent signal (interop, `/run/WSL`) says WSL,
/// and not WSL otherwise. `WSL_DISTRO_NAME` is read only when the text is unreadable or empty, together with the
/// signals.
pub fn classify(source: &Source) -> Wsl {
    let release = source.osrelease.as_deref().map(str::trim).unwrap_or_default();
    if release.is_empty() {
        let named = source.distro.as_deref().is_some_and(|d| !d.trim().is_empty());
        return if named || source.signal() { Wsl::V2 } else { Wsl::No };
    }
    let lower = release.to_ascii_lowercase();
    if lower.contains("microsoft-standard") || lower.contains("wsl2") {
        Wsl::V2
    } else if release.contains("Microsoft") {
        Wsl::V1
    } else if lower.contains("microsoft") || source.signal() {
        Wsl::V2
    } else {
        Wsl::No
    }
}

/// Which WSL this machine is.
pub fn detect() -> Wsl {
    classify(&Source::real())
}

/// Whether WSL's interop is on here: Linux programs can start Windows ones. Always false off WSL.
pub fn interop_on() -> bool {
    let s = Source::real();
    s.interop && classify(&s).is_wsl()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(osrelease: Option<&str>, distro: Option<&str>, interop: bool, run_wsl: bool) -> Source {
        Source { osrelease: osrelease.map(Into::into), distro: distro.map(Into::into), interop, run_wsl }
    }
    fn kernel(text: &str) -> Source {
        src(Some(text), None, false, false)
    }

    #[test]
    fn the_kernel_name_tells_wsl2_from_wsl1() {
        assert_eq!(classify(&kernel("5.15.153.1-microsoft-standard-WSL2\n")), Wsl::V2);
        assert_eq!(classify(&kernel("4.19.84-microsoft-standard")), Wsl::V2, "an early WSL2 kernel has no suffix");
        assert_eq!(classify(&kernel("5.10.0-wsl2-custom")), Wsl::V2);
        assert_eq!(classify(&kernel("4.4.0-19041-Microsoft")), Wsl::V1, "WSL1: a capital M after the build number");
        assert_eq!(classify(&kernel("4.4.0-19041-Microsoft\n")), Wsl::V1);
        assert!(Wsl::V1.unsupported() && Wsl::V1.is_wsl() && !Wsl::V2.unsupported() && Wsl::V2.is_wsl());
    }

    #[test]
    fn a_kernel_that_was_read_decides_over_the_variable() {
        assert_eq!(classify(&src(Some("4.4.0-19041-Microsoft"), Some("Ubuntu"), false, false)), Wsl::V1);
        assert_eq!(classify(&src(Some("6.8.0-31-generic"), Some("Ubuntu"), false, false)), Wsl::No, "the variable is not read");
        assert_eq!(classify(&src(Some("6.1.0-custom"), Some("Ubuntu-24.04"), false, false)), Wsl::No);
    }

    #[test]
    fn the_variable_counts_only_when_the_kernel_text_is_unreadable_or_empty() {
        assert_eq!(classify(&src(None, Some("Debian"), false, false)), Wsl::V2);
        assert_eq!(classify(&src(Some(" \n"), Some("Debian"), false, false)), Wsl::V2);
        assert_eq!(classify(&src(Some(""), Some("  "), false, false)), Wsl::No, "an empty variable is none");
        assert_eq!(classify(&src(None, None, false, false)), Wsl::No);
    }

    #[test]
    fn the_interop_entry_and_run_wsl_are_signals_that_do_not_depend_on_a_name_or_a_variable() {
        // A custom WSL2 kernel name, started by systemd with no variable.
        assert_eq!(classify(&src(Some("6.6.0-custom"), None, true, false)), Wsl::V2);
        assert_eq!(classify(&src(Some("6.6.0-custom"), None, false, true)), Wsl::V2);
        // A custom `microsoft` name alone, or with the signals, is WSL2.
        assert_eq!(classify(&kernel("6.6.0-microsoft-custom")), Wsl::V2);
        assert_eq!(classify(&src(Some("6.6.0-microsoft-custom"), None, true, true)), Wsl::V2);
        // The signals do not turn the capital WSL1 name into WSL2.
        assert_eq!(classify(&src(Some("4.4.0-19041-Microsoft"), None, true, true)), Wsl::V1);
        // Unreadable kernel text: the signals count.
        assert_eq!(classify(&src(None, None, true, false)), Wsl::V2);
        assert_eq!(classify(&src(None, None, false, true)), Wsl::V2);
        // A machine with none of it.
        assert_eq!(classify(&kernel("6.8.0-31-generic\n")), Wsl::No);
        assert!(!Wsl::No.is_wsl() && !Wsl::No.unsupported());
    }

    /// Reading the files: what they hold is what detection sees; a file that is not there is `None`/false; an interop entry is any
    /// `WSLInterop*` name (also `-late`).
    #[test]
    fn the_files_are_read_as_they_are() {
        let d = tempfile::tempdir().expect("tempdir");
        let file = d.path().join("osrelease");
        std::fs::write(&file, "5.15.0-microsoft-standard-WSL2\n").expect("write");
        let binfmt = d.path().join("binfmt_misc");
        std::fs::create_dir_all(&binfmt).expect("dir");
        std::fs::write(binfmt.join("status"), "1").expect("w");
        let none = d.path().join("missing");

        let wsl = Source::read(&file, None, &binfmt, &none);
        assert_eq!((classify(&wsl), wsl.interop, wsl.run_wsl), (Wsl::V2, false, false));
        std::fs::write(binfmt.join("WSLInterop-late"), "enabled").expect("w");
        let run = d.path().join("run-WSL");
        std::fs::create_dir_all(&run).expect("dir");
        let signals = Source::read(&none, None, &binfmt, &run);
        assert!(signals.osrelease.is_none() && signals.interop && signals.run_wsl);
        assert_eq!(classify(&signals), Wsl::V2);
        let named = Source::read(&none, Some("Ubuntu".into()), &none, &none);
        assert_eq!(classify(&named), Wsl::V2);
    }

    /// The real source is empty off Linux, so the real answer there is never WSL; detection is just classification of
    /// what was read, and interop is never on outside WSL.
    #[test]
    fn the_real_source_is_empty_off_linux_and_detection_is_its_classification() {
        if !cfg!(target_os = "linux") {
            let real = Source::real();
            assert!(real.osrelease.is_none() && real.distro.is_none() && !real.interop && !real.run_wsl);
            assert_eq!(detect(), Wsl::No);
        }
        assert_eq!(detect(), classify(&Source::real()));
        assert_eq!(interop_on(), Source::real().interop && detect().is_wsl());
    }
}
