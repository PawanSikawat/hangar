//! Plain names that may reach a sandbox rule or an outward call: programs,
//! hosts and mail addresses. Each is one strict shape, so a value can never
//! smuggle in a wildcard, a list, an option or YAML.

/// A program name: letters, digits, `.`, `_`, `+`, `-`; not an option.
pub fn is_program_name(v: &str) -> bool {
    !v.is_empty() && v.len() <= 64 && !v.starts_with(['-', '.']) && v.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

/// A host name (`pypi.org`, `files.pythonhosted.org`), optionally with one
/// leading `*.` for its subdomains; never `*` alone or a bare word.
pub fn is_host_name(v: &str) -> bool {
    let name = v.strip_prefix("*.").unwrap_or(v);
    let labels: Vec<&str> = name.split('.').collect();
    labels.len() >= 2
        && name.len() <= 253
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// A host a run may be granted (`capabilities.network`, a knowledge page's host, a one-click grant): a [`is_host_name`]
/// that is a public name. Never an address (`127.0.0.1`, `169.254.169.254`, `127.1`, `0x7f.1`: a name's last label
/// starts with a letter, as every top-level domain does), private addresses included, and never a loopback name
/// (`localhost`, any `.localhost` name, which resolvers keep on loopback, and `localhost.localdomain`, the usual
/// `/etc/hosts` alias), so a grant cannot name loopback or the metadata address, which a run never reaches
/// (docs/security). A public name that merely starts with `localhost.` (`localhost.run`) is a name like any other.
pub fn is_grantable_host(v: &str) -> bool {
    let name = v.strip_prefix("*.").unwrap_or(v);
    let mut labels = name.rsplit('.');
    let tld = labels.next().unwrap_or_default();
    is_host_name(v)
        && tld.starts_with(|c: char| c.is_ascii_alphabetic())
        && !tld.eq_ignore_ascii_case("localhost")
        && !name.eq_ignore_ascii_case("localhost.localdomain")
}

/// Whether `host` matches `pattern`: exactly, or for `*.x.org` any subdomain
/// of `x.org` (not `x.org` itself). Both are compared in lowercase; a host
/// with any non-ASCII letter never matches (lookalike domains fail closed).
pub fn host_matches(host: &str, pattern: &str) -> bool {
    if !host.is_ascii() {
        return false;
    }
    let (host, pattern) = (host.to_ascii_lowercase(), pattern.to_ascii_lowercase());
    match pattern.strip_prefix('*') {
        Some(suffix) if suffix.starts_with('.') => host.len() > suffix.len() && host.ends_with(suffix),
        _ => host == pattern,
    }
}

/// One mail address, strictly: plain ASCII `local@host.tld`, lowercased. A
/// display name around it (`Dev <dev@x.org>`) is allowed; anything else
/// (two `@`, non-ASCII, a bare word) is `None`.
pub fn parse_address(value: &str) -> Option<String> {
    let v = value.trim();
    let v = match (v.rfind('<'), v.rfind('>')) {
        (Some(a), Some(b)) if a < b && b == v.len() - 1 => &v[a + 1..b],
        (None, None) => v,
        _ => return None,
    };
    let v = v.trim().strip_prefix("mailto:").unwrap_or(v.trim());
    let (local, host) = v.split_once('@')?;
    let local_ok = !local.is_empty() && local.len() <= 64 && local.chars().all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c));
    let tld_ok = host.rsplit('.').next().is_some_and(|t| t.len() >= 2 && t.chars().all(|c| c.is_ascii_alphabetic()));
    (local_ok && !host.starts_with("*.") && is_host_name(host) && tld_ok).then(|| v.to_ascii_lowercase())
}

/// Every address written anywhere in free text, lowercased and de-duplicated.
pub fn addresses_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = text
        .split(|c: char| !(c.is_ascii_alphanumeric() || "._%+-@".contains(c)))
        .map(|t| t.trim_matches('.'))
        .filter_map(parse_address)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Whether `address` matches `pattern`: the same address, or `*@x.org` for
/// any address at exactly that domain.
pub fn address_matches(address: &str, pattern: &str) -> bool {
    let (a, p) = (address.to_ascii_lowercase(), pattern.trim().to_ascii_lowercase());
    match p.strip_prefix("*@") {
        Some(domain) => a.rsplit_once('@').is_some_and(|(_, d)| d == domain),
        None => a == p,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_and_hosts_are_one_plain_name() {
        for ok in ["gpg", "python3.12", "g++"] {
            assert!(is_program_name(ok), "{ok}");
        }
        for bad in ["", "-rf", "git,sh", "*", "a b", ".hidden"] {
            assert!(!is_program_name(bad), "{bad}");
        }
        for ok in ["pypi.org", "*.githubusercontent.com", "a-b.example.io"] {
            assert!(is_host_name(ok), "{ok}");
        }
        for bad in ["*", "*.com", "localhost", "a.org,b.org", "-a.org", "a..org"] {
            assert!(!is_host_name(bad), "{bad}");
        }
    }

    /// #88 R06-F002: a host that may be granted is a public name, never an address or a loopback name.
    #[test]
    fn a_granted_host_is_never_an_address_or_a_loopback_name() {
        for ok in ["pypi.org", "*.githubusercontent.com", "a-b.example.io", "xn--80ak6aa92e.com", "localhost.run", "localhost.example.org"]
        {
            assert!(is_grantable_host(ok), "{ok}");
        }
        for bad in [
            "127.0.0.1",
            "169.254.169.254",
            "10.0.0.1",
            "0.0.0.0",
            "127.1",
            "2130706433.0",
            "0x7f.0.0.1",
            "*.127.0.0.1",
            "[::1]",
            "::1",
            "a.localhost",
            "*.localhost",
            "localhost.localdomain",
            "x.LOCALHOST",
            "localhost",
            "LocalHost.LocalDomain",
            "192.168.1.20",
            "a..org",
            "*",
            "*.com",
        ] {
            assert!(!is_grantable_host(bad), "{bad}");
        }
    }

    #[test]
    fn hosts_match_exactly_or_by_subdomain_and_lookalikes_never() {
        assert!(host_matches("GitHub.com", "github.com"));
        assert!(host_matches("dist.example.org", "*.example.org"));
        assert!(host_matches("a.b.example.org", "*.example.org"));
        assert!(!host_matches("example.org", "*.example.org"), "the subdomain pattern does not cover the domain itself");
        assert!(!host_matches("evilexample.org", "*.example.org"), "on a dot boundary");
        assert!(!host_matches("gіthub.com", "github.com"), "a Cyrillic і");
    }

    #[test]
    fn addresses_parse_strictly() {
        assert_eq!(parse_address("Dev <Dev@Lumen.Example.org>").as_deref(), Some("dev@lumen.example.org"));
        assert_eq!(parse_address("mailto:me@x.io").as_deref(), Some("me@x.io"));
        for bad in ["a@b@evil.com", "evil@münchen.de", "noat", "a@b", "a@b.c", "<a@b.org", "x <a@b.org> y"] {
            assert_eq!(parse_address(bad), None, "{bad}");
        }
        assert_eq!(addresses_in("to: [\"dev@lumen.example.org\"], cc Me <me@x.io>."), ["dev@lumen.example.org", "me@x.io"]);
        assert!(addresses_in("https://lists.example.org/thread/abc and @someone").is_empty());
        assert!(address_matches("Dev@Example.org", "*@example.org"));
        assert!(!address_matches("dev@sub.example.org", "*@example.org"));
        assert!(address_matches("dev@x.org", "DEV@x.org"));
    }
}
