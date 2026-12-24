//! Whether Hangar runs inside Windows Subsystem for Linux (#81), in one place.
//!
//! WSL1 has no Linux kernel (a translation layer under a Linux-looking userland), so no Linux
//! sandbox: it is not supported. WSL2 runs a real Linux kernel: supported. The kernel names itself
//! in `/proc/sys/kernel/osrelease` (by convention WSL1's says `Microsoft`, WSL2's
//! `microsoft-standard-WSL2`; an early WSL2 kernel had no `WSL2` suffix), and WSL sets
//! `WSL_DISTRO_NAME` in the distribution's processes. Both are read through [`Source`], so a test
//! can simulate WSL on any machine; nothing outside Linux is ever WSL.

use std::path::Path;

/// Where the kernel names itself.
const OSRELEASE: &str = "/proc/sys/kernel/osrelease";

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

/// What detection reads: the kernel's release text and `WSL_DISTRO_NAME`, each `None` when absent.
#[derive(Debug, Clone, Default)]
pub struct Source {
    pub osrelease: Option<String>,
    pub distro: Option<String>,
}

impl Source {
    /// This machine's own: only on Linux, `None`s elsewhere.
    pub fn real() -> Source {
        if !cfg!(target_os = "linux") {
            return Source::default();
        }
        Source::read(Path::new(OSRELEASE), std::env::var("WSL_DISTRO_NAME").ok())
    }

    /// The release text in the file `osrelease`, if it can be read, and `distro` as given.
    fn read(osrelease: &Path, distro: Option<String>) -> Source {
        Source { osrelease: std::fs::read_to_string(osrelease).ok(), distro }
    }
}

/// Which WSL, if any, `source` describes. A kernel naming `microsoft-standard` or `WSL2` is WSL2; any other
/// naming `Microsoft` is WSL1; a kernel that names neither (a custom WSL2 kernel) is WSL2 when
/// `WSL_DISTRO_NAME` is set, as WSL1 always runs Microsoft's kernel.
pub fn classify(source: &Source) -> Wsl {
    let release = source.osrelease.as_deref().unwrap_or_default().to_ascii_lowercase();
    if release.contains("microsoft-standard") || release.contains("wsl2") {
        Wsl::V2
    } else if release.contains("microsoft") {
        Wsl::V1
    } else if source.distro.as_deref().is_some_and(|d| !d.trim().is_empty()) {
        Wsl::V2
    } else {
        Wsl::No
    }
}

/// Which WSL this machine is.
pub fn detect() -> Wsl {
    classify(&Source::real())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(osrelease: Option<&str>, distro: Option<&str>) -> Source {
        Source { osrelease: osrelease.map(Into::into), distro: distro.map(Into::into) }
    }

    #[test]
    fn the_kernel_name_tells_wsl2_from_wsl1() {
        assert_eq!(classify(&src(Some("5.15.153.1-microsoft-standard-WSL2\n"), None)), Wsl::V2);
        assert_eq!(classify(&src(Some("4.19.84-microsoft-standard"), None)), Wsl::V2, "an early WSL2 kernel has no suffix");
        assert_eq!(classify(&src(Some("5.10.0-wsl2-custom"), None)), Wsl::V2);
        assert_eq!(classify(&src(Some("4.4.0-19041-Microsoft"), None)), Wsl::V1);
        assert_eq!(classify(&src(Some("4.4.0-19041-Microsoft"), Some("Ubuntu"))), Wsl::V1, "the kernel decides over the variable");
        assert!(Wsl::V1.unsupported() && Wsl::V1.is_wsl() && !Wsl::V2.unsupported() && Wsl::V2.is_wsl());
    }

    #[test]
    fn the_variable_alone_means_wsl2_and_nothing_means_not_wsl() {
        assert_eq!(classify(&src(Some("6.1.0-custom"), Some("Ubuntu-24.04"))), Wsl::V2);
        assert_eq!(classify(&src(None, Some("Debian"))), Wsl::V2);
        assert_eq!(classify(&src(Some("6.1.0-custom"), Some("  "))), Wsl::No, "an empty variable is none");
        assert_eq!(classify(&src(Some("6.8.0-31-generic\n"), None)), Wsl::No);
        assert_eq!(classify(&src(None, None)), Wsl::No);
        assert!(!Wsl::No.is_wsl() && !Wsl::No.unsupported());
    }

    /// The real source is empty off Linux, so the real answer there is never WSL, and detection is just
    /// classification of what was read.
    #[test]
    fn the_real_source_is_empty_off_linux_and_detection_is_its_classification() {
        if !cfg!(target_os = "linux") {
            let real = Source::real();
            assert!(real.osrelease.is_none() && real.distro.is_none());
            assert_eq!(detect(), Wsl::No);
        }
        assert_eq!(detect(), classify(&Source::real()));
    }

    /// Reading the kernel's file: what it holds is what detection sees; a file that is not there is `None`.
    #[test]
    fn the_release_file_is_read_as_it_is() {
        let d = tempfile::tempdir().expect("tempdir");
        let file = d.path().join("osrelease");
        std::fs::write(&file, "5.15.0-microsoft-standard-WSL2\n").expect("write");
        let wsl = Source::read(&file, None);
        assert_eq!(classify(&wsl), Wsl::V2);
        let none = Source::read(&d.path().join("missing"), Some("Ubuntu".into()));
        assert!(none.osrelease.is_none());
        assert_eq!(classify(&none), Wsl::V2);
    }
}
