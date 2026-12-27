//! The words that depend on the operating system the server runs on (#88 T13-F009). The same names the UI uses
//! for `os` in `GET /api/meta` (Rust's `std::env::consts::OS`): `macos` is the Mac, every other value is worded as
//! Linux. Pure functions of `os`, so a test can say either without being on that machine.

/// Whether `os` is macOS (`std::env::consts::OS`).
pub fn is_mac(os: &str) -> bool {
    os == "macos"
}

/// The platform's own store for secrets, as it is called.
pub fn keychain_name(os: &str) -> &'static str {
    if is_mac(os) { "macOS keychain" } else { "GNOME Keyring or KWallet" }
}

/// The system keychain with the platform's name in brackets, for a sentence ("it could read the system keychain (...)").
pub fn keychain_phrase(os: &str) -> String {
    format!("the system keychain ({})", keychain_name(os))
}

/// What to do about a program a check could not find: a command on macOS, the package manager elsewhere.
pub fn program_remedy(os: &str, name: &str) -> String {
    if is_mac(os) { format!("brew install {name}") } else { format!("install {name} with your package manager") }
}

/// [`program_remedy`] for the machine this process runs on.
pub fn program_remedy_here(name: &str) -> String {
    program_remedy(std::env::consts::OS, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_keeps_brew_and_the_mac_keychain() {
        assert_eq!(program_remedy("macos", "jq"), "brew install jq");
        assert_eq!(keychain_name("macos"), "macOS keychain");
        assert_eq!(keychain_phrase("macos"), "the system keychain (macOS keychain)");
    }

    #[test]
    fn every_other_system_gets_the_linux_words() {
        for os in ["linux", "freebsd", "windows"] {
            assert_eq!(program_remedy(os, "jq"), "install jq with your package manager", "{os}");
            assert_eq!(keychain_phrase(os), "the system keychain (GNOME Keyring or KWallet)", "{os}");
        }
    }
}
